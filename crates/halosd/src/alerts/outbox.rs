//! Which alerts still have to go out, for each way they are sent: email, phone and webhook.

use std::collections::BTreeMap;
use std::sync::Mutex;

use anyhow::Error;
use serde_json::Value;

use crate::app::{App, lock, now, sentence};
use crate::auth::Web;

/// After a failed try, so that a wrong password doesn't lock an account.
const AGAIN_S: u64 = 15 * 60;
/// An alert that comes and goes is sent once in this time.
const QUIET_S: u64 = 86400;

/// The alerts that went out, with the time. Kept in the encrypted area.
pub type Sent = BTreeMap<String, u64>;

#[derive(Default)]
pub struct Outbox(Mutex<State>);

#[derive(Default)]
struct State {
    /// The alerts of the look before. One that lasts for two looks is sent.
    seen: Vec<String>,
    /// Why the last try didn't go out, and when to try again.
    error: String,
    again: u64,
}

pub fn id(alert: &Value) -> &str {
    alert["id"].as_str().unwrap_or("")
}

/// What an alert counts as when it goes out. Those that count as the same are sent once, such as
/// what one person asks for in an hour.
fn counts_as(alert: &Value) -> &str {
    alert["once"].as_str().unwrap_or_else(|| id(alert))
}

/// Those that are there now, when a way is set up: they were seen on the page.
pub fn known(alerts: &[Value]) -> Sent {
    alerts
        .iter()
        .map(|a| (counts_as(a).to_owned(), now()))
        .collect()
}

fn old(alerts: &[Value], sent: &str, at: u64) -> bool {
    !alerts.iter().any(|a| counts_as(a) == sent) && at + QUIET_S < now()
}

impl Outbox {
    /// What is new. None: there is nothing to do, or the last try failed a short while ago.
    pub fn due<'a>(&self, alerts: &'a [Value], sent: &Sent) -> Option<Vec<&'a Value>> {
        let mut s = lock(&self.0);
        let ids = alerts.iter().map(|a| id(a).to_owned()).collect();
        let before = std::mem::replace(&mut s.seen, ids);
        if now() < s.again {
            return None;
        }
        let new: Vec<&Value> = alerts
            .iter()
            .filter(|a| before.iter().any(|b| b == id(a)) && !sent.contains_key(counts_as(a)))
            .collect();
        let forget = sent.iter().any(|(i, at)| old(alerts, i, *at));
        (!new.is_empty() || forget).then_some(new)
    }

    /// Keeps what went out, and drops what is long gone.
    pub fn remember(sent: &mut Sent, alerts: &[Value], new: &[&Value]) {
        sent.retain(|i, at| !old(alerts, i, *at));
        sent.extend(new.iter().map(|a| (counts_as(a).to_owned(), now())));
    }

    /// What every way does once a minute: finds what is new, sends the part this way wants, and
    /// notes what went out. `way` names it in the log, such as "email".
    pub fn deliver(
        &self,
        app: &App,
        way: &str,
        sent: &Sent,
        wants: impl Fn(&Value) -> bool,
        send: impl FnOnce(&[&Value]) -> anyhow::Result<()>,
        kept: impl FnOnce(&mut Web) -> &mut Sent,
    ) {
        let alerts = crate::machine::alerts(app);
        self.deliver_of(app, way, &alerts, sent, wants, send, kept);
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_of(
        &self,
        app: &App,
        way: &str,
        alerts: &[Value],
        sent: &Sent,
        wants: impl Fn(&Value) -> bool,
        send: impl FnOnce(&[&Value]) -> anyhow::Result<()>,
        kept: impl FnOnce(&mut Web) -> &mut Sent,
    ) {
        let Some(new) = self.due(alerts, sent) else {
            return;
        };
        let wanted: Vec<&Value> = new.iter().copied().filter(|a| wants(a)).collect();
        if !wanted.is_empty() {
            if let Err(e) = send(&wanted) {
                eprintln!("halosd: no {way}: {e:#}");
                self.failed(&e, app.env.dev());
                return;
            }
            self.worked();
        }
        // Also those this way doesn't want, so that wanting them later doesn't send old news.
        let noted = app.change_web(|w| {
            Outbox::remember(kept(w), alerts, &new);
            Ok(())
        });
        crate::app::logged("noting which alerts were sent", noted);
    }

    pub fn failed(&self, e: &Error, dev: bool) {
        let mut s = lock(&self.0);
        s.error = sentence(e);
        s.again = now() + if dev { 2 } else { AGAIN_S };
    }

    pub fn worked(&self) {
        lock(&self.0).error.clear();
    }

    /// After the settings changed.
    pub fn reset(&self) {
        *lock(&self.0) = State::default();
    }

    /// Why the last try didn't go out.
    pub fn problem(&self) -> Option<String> {
        let e = lock(&self.0).error.clone();
        (!e.is_empty()).then_some(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_alert_goes_out_once_and_only_if_it_lasts() {
        let outbox = Outbox::default();
        let alerts = [json!({ "id": "a" })];
        let mut sent = Sent::new();
        assert!(outbox.due(&alerts, &sent).is_none(), "seen once");
        let new = outbox.due(&alerts, &sent).unwrap();
        assert_eq!(new.len(), 1);
        Outbox::remember(&mut sent, &alerts, &new);
        assert!(outbox.due(&alerts, &sent).is_none(), "sent already");
        sent.insert("gone".into(), 0);
        let new = outbox.due(&alerts, &sent).unwrap();
        Outbox::remember(&mut sent, &alerts, &new);
        assert_eq!(sent.keys().collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn a_way_sends_what_it_wants_and_notes_all_that_is_new() {
        let app = crate::idle::test_app("outbox-deliver");
        let outbox = Outbox::default();
        let alerts = [json!({ "id": "drive" }), json!({ "id": "mail-broken" })];
        let wants = |a: &Value| !id(a).starts_with("mail-");
        let mailed = || app.web(|w| w.mailed.clone()).unwrap();
        let went = std::cell::RefCell::new(Vec::new());
        let send = |wanted: &[&Value]| {
            went.borrow_mut()
                .extend(wanted.iter().map(|a| id(a).to_owned()));
            Ok(())
        };
        fn kept(w: &mut Web) -> &mut Sent {
            &mut w.mailed
        }
        // Seen once: nothing goes out yet.
        outbox.deliver_of(&app, "email", &alerts, &mailed(), wants, send, kept);
        assert!(went.borrow().is_empty());
        // A try that fails notes nothing, and says why.
        let fails = |_: &[&Value]| anyhow::bail!("no line");
        outbox.deliver_of(&app, "email", &alerts, &mailed(), wants, fails, kept);
        assert!(mailed().is_empty());
        assert!(outbox.problem().is_some());
        outbox.reset();
        outbox.deliver_of(&app, "email", &alerts, &mailed(), wants, send, kept);
        outbox.deliver_of(&app, "email", &alerts, &mailed(), wants, send, kept);
        assert_eq!(*went.borrow(), ["drive"]);
        // What this way doesn't want is noted too, so it isn't looked at every minute.
        assert_eq!(
            mailed().keys().collect::<Vec<_>>(),
            ["drive", "mail-broken"]
        );
        outbox.deliver_of(&app, "email", &alerts, &mailed(), wants, send, kept);
        assert_eq!(went.borrow().len(), 1);
        assert!(outbox.problem().is_none());
    }

    #[test]
    fn alerts_that_count_as_the_same_go_out_once() {
        let outbox = Outbox::default();
        let mut sent = Sent::new();
        let alerts = [json!({ "id": "a-1", "once": "a" })];
        outbox.due(&alerts, &sent);
        let new = outbox.due(&alerts, &sent).unwrap();
        Outbox::remember(&mut sent, &alerts, &new);
        let again = [json!({ "id": "a-2", "once": "a" })];
        outbox.due(&again, &sent);
        assert!(outbox.due(&again, &sent).is_none());
    }
}
