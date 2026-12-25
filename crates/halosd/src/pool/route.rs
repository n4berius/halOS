//! Which machine a request goes to: one that runs the model it names, and for a conversation the
//! one that had it before, which still holds it in its cache.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::StatusCode;
use futures_util::StreamExt;
use serde_json::Value;

use super::{PROTOCOL, client_for, kept, lock};
use crate::app::App;
use crate::usage::Named;

/// The lead itself, among the workers.
const HERE: &str = "";
/// Conversations remembered. When full, all are forgotten.
const REMEMBERED: usize = 4000;

/// The largest request that is read to see its model. A larger one goes to the lead's own engine.
pub const LARGEST: usize = 32 << 20;
/// What the requests being read may hold together, and those of one caller.
const TOGETHER: usize = 256 << 20;
const EACH: usize = 64 << 20;
const PATIENCE: Duration = Duration::from_secs(60);

/// Bytes held while requests are read, by caller.
#[derive(Default)]
struct Held {
    all: usize,
    by: HashMap<String, usize>,
}

struct Room<'a> {
    held: &'a Mutex<Held>,
    who: &'a str,
    bytes: usize,
}

impl Room<'_> {
    fn take(&mut self, more: usize) -> bool {
        let mut h = lock(self.held);
        let mine = h.by.get(self.who).copied().unwrap_or(0);
        if self.bytes + more > LARGEST || mine + more > EACH || h.all + more > TOGETHER {
            return false;
        }
        h.all += more;
        h.by.insert(self.who.into(), mine + more);
        self.bytes += more;
        true
    }
}

impl Drop for Room<'_> {
    fn drop(&mut self) {
        let mut h = lock(self.held);
        h.all -= self.bytes;
        if let Some(mine) = h.by.get_mut(self.who) {
            *mine -= self.bytes;
            if *mine == 0 {
                h.by.remove(self.who);
            }
        }
    }
}

#[derive(Default)]
pub struct Routes {
    held: Mutex<Held>,
    going: Mutex<HashMap<String, usize>>,
    chats: Mutex<HashMap<u64, String>>,
}

impl Routes {
    pub fn going(&self, machine: &str) -> usize {
        lock(&self.going).get(machine).copied().unwrap_or(0)
    }

    /// The whole request, so that its model can be read. The room is free again once it is here:
    /// from then on it is only passed on.
    pub async fn read(&self, who: &str, body: Body) -> Result<Bytes, (StatusCode, &'static str)> {
        let mut room = Room {
            held: &self.held,
            who,
            bytes: 0,
        };
        let reading = async {
            let mut parts = body.into_data_stream();
            let mut all = Vec::new();
            while let Some(part) = parts.next().await {
                let broke = (StatusCode::BAD_REQUEST, "The request didn't arrive whole.");
                let part = part.map_err(|_| broke)?;
                if !room.take(part.len()) {
                    let full = "Too much is being sent at once. Try again.";
                    return Err((StatusCode::PAYLOAD_TOO_LARGE, full));
                }
                all.extend_from_slice(&part);
            }
            Ok(Bytes::from(all))
        };
        let late = (
            StatusCode::REQUEST_TIMEOUT,
            "The request took too long to arrive.",
        );
        tokio::time::timeout(PATIENCE, reading)
            .await
            .map_err(|_| late)?
    }

    /// The one that had the conversation, else the least busy.
    fn pick(&self, chat: u64, candidates: &[String]) -> Option<String> {
        let mut chats = lock(&self.chats);
        let had = chats.get(&chat).filter(|m| candidates.contains(m)).cloned();
        let chosen = had.or_else(|| candidates.iter().min_by_key(|m| self.going(m)).cloned())?;
        if chats.len() >= REMEMBERED {
            chats.clear();
        }
        chats.insert(chat, chosen.clone());
        Some(chosen)
    }
}

/// A request on a worker, while its answer comes.
pub struct Going {
    app: crate::Shared,
    machine: String,
}

impl Drop for Going {
    fn drop(&mut self) {
        let mut going = lock(&self.app.pool.routes.going);
        if let Some(n) = going.get_mut(&self.machine) {
            *n = n.saturating_sub(1);
        }
    }
}

pub struct Far {
    pub client: reqwest::Client,
    pub base: String,
    pub name: String,
    pub model: Named,
    pub going: Going,
}

pub enum To {
    Here,
    Worker(Box<Far>),
    /// The model is one a worker has, and it doesn't answer.
    Off(String),
}

/// Whether there is anywhere else to send a request.
pub fn elsewhere(app: &App) -> bool {
    super::has_workers(app)
}

/// How a conversation starts: the same for each of its turns.
fn start_of(body: &Value) -> u64 {
    let mut h = DefaultHasher::new();
    body["model"].as_str().hash(&mut h);
    body["system"].to_string().hash(&mut h);
    if let Some(messages) = body["messages"].as_array() {
        for m in messages {
            m.to_string().hash(&mut h);
            if m["role"] == "user" {
                break;
            }
        }
    } else {
        let text = match &body["prompt"] {
            Value::Null => body["input"].to_string(),
            p => p.to_string(),
        };
        text.chars().take(2000).collect::<String>().hash(&mut h);
    }
    h.finish()
}

/// Where a request with this body goes. `here` is what apps call the model on this machine, if it
/// has one that runs or sleeps.
pub fn choose(app: &crate::Shared, body: &[u8], here: &str) -> To {
    let Ok(body) = serde_json::from_slice::<Value>(body) else {
        return To::Here;
    };
    let Some(wanted) = body["model"].as_str().filter(|m| !m.is_empty()) else {
        return To::Here;
    };
    let is = |name: &str| name.eq_ignore_ascii_case(wanted);
    let workers = kept(app).workers;
    let mut candidates = Vec::new();
    let mut off = None;
    if is(here) {
        candidates.push(HERE.to_owned());
    }
    {
        let seen = lock(&app.pool.seen);
        for w in &workers {
            let Some(s) = seen.get(&w.id) else { continue };
            match &s.status {
                Some(s)
                    if s.protocol == PROTOCOL
                        && is(&s.model_name)
                        && matches!(s.state.as_str(), "running" | "asleep" | "starting") =>
                {
                    candidates.push(w.id.clone());
                }
                None if is(&s.last.model_name) => off = Some(w.name.clone()),
                _ => {}
            }
        }
    }
    // A name nobody knows goes to the lead's own model, as it did before there were workers.
    let Some(id) = app.pool.routes.pick(start_of(&body), &candidates) else {
        return off.map_or(To::Here, To::Off);
    };
    let Some(w) = workers.iter().find(|w| w.id == id) else {
        return To::Here;
    };
    let Ok(client) = client_for(app, w) else {
        return To::Here;
    };
    let model = lock(&app.pool.seen)
        .get(&w.id)
        .and_then(|s| s.last.model.clone())
        .unwrap_or_default();
    *lock(&app.pool.routes.going).entry(id.clone()).or_default() += 1;
    To::Worker(Box::new(Far {
        client,
        base: super::base(&w.address),
        name: w.name.clone(),
        model: Named {
            id: model.0,
            name: model.1,
            repo: model.2,
        },
        going: Going {
            app: app.clone(),
            machine: id,
        },
    }))
}

/// The workers' models, added to the list of this machine's.
pub fn with_workers(app: &App, mut list: Value) -> Value {
    if !list["data"].is_array() {
        list = serde_json::json!({ "object": "list", "data": [] });
    }
    for name in super::worker_models(app).into_keys() {
        if let Some(data) = list["data"].as_array_mut()
            && !data.iter().any(|m| m["id"] == name.as_str())
        {
            data.push(serde_json::json!({ "id": name, "object": "model", "owned_by": "halos" }));
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_conversation_stays_and_a_new_one_goes_to_the_least_busy() {
        let r = Routes::default();
        let all = ["a".to_owned(), "b".to_owned()];
        lock(&r.going).insert("a".into(), 2);
        assert_eq!(r.pick(1, &all).as_deref(), Some("b"));
        lock(&r.going).insert("b".into(), 3);
        assert_eq!(r.pick(1, &all).as_deref(), Some("b"));
        assert_eq!(r.pick(2, &all).as_deref(), Some("a"));
        // Its machine is gone.
        assert_eq!(r.pick(1, &all[..1]).as_deref(), Some("a"));
        assert_eq!(r.pick(3, &[]), None);
    }

    #[test]
    fn one_caller_holds_only_so_much() {
        let held = Mutex::new(Held::default());
        let room = |who| Room {
            held: &held,
            who,
            bytes: 0,
        };
        let (mut a, mut b, mut c) = (room("a"), room("a"), room("a"));
        assert!(a.take(LARGEST));
        assert!(!a.take(1));
        assert!(b.take(LARGEST));
        assert!(!c.take(1));
        assert!(room("other").take(1));
        drop(a);
        assert!(c.take(1));
    }

    #[test]
    fn each_turn_of_a_conversation_starts_the_same() {
        let turn = |more: &[Value]| {
            let mut m = vec![
                json!({"role": "system", "content": "s"}),
                json!({"role": "user", "content": "hi"}),
            ];
            m.extend_from_slice(more);
            start_of(&json!({ "model": "m", "messages": m }))
        };
        assert_eq!(
            turn(&[]),
            turn(&[json!({"role": "assistant", "content": "yes"})])
        );
        assert_ne!(
            turn(&[]),
            start_of(&json!({ "model": "m", "messages": [{"role": "user", "content": "other"}] }))
        );
    }
}
