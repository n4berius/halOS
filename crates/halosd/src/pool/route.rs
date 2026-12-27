//! Which machine a request goes to: one that runs the model it names, and for a conversation the
//! one that had it before, which still holds it in its cache.

use std::collections::HashMap;
use std::fmt::Formatter;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::marker::PhantomData;
use std::sync::Mutex;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::StatusCode;
use futures_util::StreamExt;
use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde_json::Value;
use serde_json::value::RawValue;

use super::{PROTOCOL, client_for, kept, lock};
use crate::app::App;
use crate::room::Rooms;
use crate::usage::Named;

/// The lead itself, among the workers.
const HERE: &str = "";
/// Conversations remembered. When full, all are forgotten.
const REMEMBERED: usize = 4000;

/// The largest request that is read to see its model. A larger one goes to the lead's own engine.
pub const LARGEST: usize = 32 << 20;
const PATIENCE: Duration = Duration::from_secs(60);
/// How much of one part of a request tells conversations apart.
const TELLS: usize = 64 << 10;
/// The messages looked at, at most, for the first of the user's.
const BEFORE_THE_USER: usize = 32;

#[derive(Default)]
pub struct Routes {
    held: Rooms,
    going: Mutex<HashMap<String, usize>>,
    chats: Mutex<HashMap<u64, String>>,
}

impl Routes {
    pub fn going(&self, machine: &str) -> usize {
        lock(&self.going).get(machine).copied().unwrap_or(0)
    }

    /// The whole request, so that its model can be read. It keeps its room until it is let go.
    pub async fn read(&self, who: &str, body: Body) -> Result<Bytes, (StatusCode, &'static str)> {
        let mut room = self.held.room(Some(who));
        let reading = async {
            let mut parts = body.into_data_stream();
            let mut all = Vec::new();
            while let Some(part) = parts.next().await {
                let broke = (StatusCode::BAD_REQUEST, "The request didn't arrive whole.");
                let part = part.map_err(|_| broke)?;
                if all.len() + part.len() > LARGEST {
                    return Err((StatusCode::PAYLOAD_TOO_LARGE, "That request is too long."));
                }
                // Apps try this again, unlike a request that is too long.
                if !room.take(part.len()) {
                    let full = "Too much is being sent at once. Try again.";
                    return Err((StatusCode::SERVICE_UNAVAILABLE, full));
                }
                all.extend_from_slice(&part);
            }
            Ok(all)
        };
        let late = (
            StatusCode::REQUEST_TIMEOUT,
            "The request took too long to arrive.",
        );
        let all = tokio::time::timeout(PATIENCE, reading)
            .await
            .map_err(|_| late)??;
        Ok(room.with(all))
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

/// What of a request says where it goes. The rest is skipped, however much of it there is.
#[derive(Deserialize)]
struct Start<'a> {
    model: Option<String>,
    #[serde(borrow)]
    system: Option<&'a RawValue>,
    #[serde(borrow)]
    messages: Option<&'a RawValue>,
    #[serde(borrow)]
    prompt: Option<&'a RawValue>,
    #[serde(borrow)]
    input: Option<&'a RawValue>,
}

/// The messages up to the first of the user's.
struct Opening<'a>(Vec<&'a RawValue>);

fn from_the_user(message: &RawValue) -> bool {
    #[derive(Deserialize)]
    struct Said {
        role: Option<String>,
    }
    serde_json::from_str::<Said>(message.get()).is_ok_and(|s| s.role.as_deref() == Some("user"))
}

impl<'de: 'a, 'a> Deserialize<'de> for Opening<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Look<'a>(PhantomData<&'a ()>);
        impl<'de: 'a, 'a> Visitor<'de> for Look<'a> {
            type Value = Opening<'a>;

            fn expecting(&self, f: &mut Formatter) -> std::fmt::Result {
                f.write_str("messages")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut all: A) -> Result<Self::Value, A::Error> {
                let mut seen = Vec::new();
                while let Some(m) = all.next_element::<&'de RawValue>()? {
                    seen.push(m);
                    if seen.len() == BEFORE_THE_USER || from_the_user(m) {
                        break;
                    }
                }
                while all.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Opening(seen))
            }
        }
        d.deserialize_seq(Look(PhantomData))
    }
}

/// A part of a request as JSON always writes it, or as it came if it is long.
fn written(part: Option<&RawValue>) -> String {
    let Some(raw) = part.map(RawValue::get) else {
        return "null".into();
    };
    if raw.len() <= TELLS
        && let Ok(v) = serde_json::from_str::<Value>(raw)
    {
        return v.to_string();
    }
    raw[..raw.floor_char_boundary(TELLS)].into()
}

/// How a conversation starts: the same for each of its turns.
fn start_of(body: &Start) -> u64 {
    let mut h = DefaultHasher::new();
    body.model.hash(&mut h);
    written(body.system).hash(&mut h);
    let messages = body
        .messages
        .and_then(|m| serde_json::from_str::<Opening>(m.get()).ok());
    if let Some(Opening(messages)) = messages {
        for m in messages {
            written(Some(m)).hash(&mut h);
        }
    } else {
        let text = written(body.prompt.or(body.input));
        text.chars().take(2000).collect::<String>().hash(&mut h);
    }
    h.finish()
}

/// Where a request with this body goes. `here` is what apps call the model on this machine, if it
/// has one that runs or sleeps.
pub fn choose(app: &crate::Shared, body: &[u8], here: &str) -> To {
    let Ok(body) = serde_json::from_slice::<Start>(body) else {
        return To::Here;
    };
    let Some(wanted) = body.model.as_deref().filter(|m| !m.is_empty()) else {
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

    fn start(body: &Value) -> u64 {
        let body = body.to_string();
        start_of(&serde_json::from_str(&body).unwrap())
    }

    #[test]
    fn each_turn_of_a_conversation_starts_the_same() {
        let turn = |more: &[Value]| {
            let mut m = vec![
                json!({"role": "system", "content": "s"}),
                json!({"role": "user", "content": "hi"}),
            ];
            m.extend_from_slice(more);
            start(&json!({ "model": "m", "messages": m }))
        };
        assert_eq!(
            turn(&[]),
            turn(&[json!({"role": "assistant", "content": "yes"})])
        );
        assert_ne!(
            turn(&[]),
            start(&json!({ "model": "m", "messages": [{"role": "user", "content": "other"}] }))
        );
    }

    #[test]
    fn a_long_request_still_says_where_it_goes() {
        // Far more than is looked at, and nothing of it is kept.
        let many = vec![0; 100_000];
        let long = json!({ "model": "m", "messages": many, "tools": [[[0]]] });
        assert_eq!(start(&long), start(&long));
        let said = json!({ "model": "m", "system": "é".repeat(TELLS), "prompt": "p" });
        assert_eq!(start(&said), start(&said));
        assert_ne!(start(&said), start(&json!({ "model": "m", "prompt": "p" })));
    }
}
