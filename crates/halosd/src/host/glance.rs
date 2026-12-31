//! What the sign-in page shows of the machine at work. Nobody has signed in there, so it says
//! little: the model and its size, its speed and how many requests there are. Never who asks, or what.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::Admin;
use crate::visitor::Visitor;

/// Who sees it. The local network, unless an admin chose otherwise.
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    #[default]
    Local,
    Everyone,
    Nobody,
}

impl Show {
    fn to(self, near: bool) -> bool {
        match self {
            Show::Local => near,
            Show::Everyone => true,
            Show::Nobody => false,
        }
    }
}

/// How often one address may ask in a minute. The page asks every two seconds, so this leaves room
/// for a few open tabs.
const PER_MINUTE: u32 = 120;

#[derive(Default)]
struct Asked {
    minute: u64,
    by: HashMap<IpAddr, u32>,
}

impl Asked {
    fn allows(&mut self, from: IpAddr, at: u64) -> bool {
        if self.minute != at / 60 {
            self.minute = at / 60;
            self.by.clear();
        }
        let n = self.by.entry(from).or_default();
        *n = n.saturating_add(1);
        *n <= PER_MINUTE
    }
}

static ASKED: Mutex<Option<Asked>> = Mutex::new(None);
/// The last answer and its second, so that many visitors cost no more than one.
static LAST: Mutex<Option<(u64, usize, Value)>> = Mutex::new(None);

fn reading(app: &App) -> Value {
    let (state, model, size) = crate::engines::at_a_glance(app);
    // Numbers only of a model that runs. An engine that doesn't count gives none.
    let m = app.machine.now().filter(|_| state == "ready");
    let running = m.as_ref().and_then(|m| m.requests);
    // The engine's figure stays at the last reply's speed while nothing is asked.
    let tps = m
        .as_ref()
        .and_then(|m| m.decode_tps)
        .map(|t| if running == Some(0.0) { 0.0 } else { t });
    json!({
        "shown": true,
        "state": state,
        "model": model,
        "size": size,
        "tps": tps,
        "running": running,
        "waiting": m.and_then(|m| m.queued),
        "folding": crate::folding::working(app).is_some(),
    })
}

pub async fn get(
    State(app): State<Shared>,
    ConnectInfo(visitor): ConnectInfo<Visitor>,
) -> Answer<Json<Value>> {
    let at = now();
    let allowed = lock(&ASKED)
        .get_or_insert_with(Asked::default)
        .allows(visitor.from, at);
    if !allowed {
        return refuse(StatusCode::TOO_MANY_REQUESTS, "Too many requests.");
    }
    blocking(move || {
        // Locked, halOS can't tell who may see it.
        let shown = app.web(|w| w.glance.to(visitor.near)).unwrap_or(false);
        if !shown {
            return Ok(Json(json!({ "shown": false })));
        }
        let key = std::sync::Arc::as_ptr(&app) as usize;
        let mut last = lock(&LAST);
        if let Some((_, _, v)) = last.as_ref().filter(|l| l.0 == at && l.1 == key) {
            return Ok(Json(v.clone()));
        }
        let v = reading(&app);
        *last = Some((at, key, v.clone()));
        Ok(Json(v))
    })
    .await
}

#[derive(Deserialize)]
pub struct Set {
    show: Show,
}

pub async fn setting(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    Ok(Json(json!({ "show": app.web(|w| w.glance)? })))
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    crate::Body(b): crate::Body<Set>,
) -> Answer<Json<Value>> {
    app.change_web(|w| {
        w.glance = b.show;
        Ok(())
    })?;
    Ok(Json(json!({ "show": b.show })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_network_sees_it_unless_an_admin_says_otherwise() {
        assert_eq!(Show::default(), Show::Local);
        assert!(Show::Local.to(true) && !Show::Local.to(false));
        assert!(Show::Everyone.to(false));
        assert!(!Show::Nobody.to(true));
    }

    #[test]
    fn one_address_may_ask_only_so_often() {
        let (mut a, one) = (Asked::default(), IpAddr::from([192, 168, 1, 5]));
        assert!((0..PER_MINUTE).all(|_| a.allows(one, 600)));
        assert!(!a.allows(one, 601));
        assert!(a.allows(IpAddr::from([192, 168, 1, 6]), 601));
        assert!(a.allows(one, 660), "a new minute");
    }
}
