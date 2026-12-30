//! Asking for more once most of a limit is used. An admin's yes starts the limit again from nothing,
//! its week and its 5 hours. The next week begins when it would have anyway.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, now, refuse};
use crate::auth::{Admin, Someone, Web};
use crate::limits::Limit;
use crate::{Body, Shared, usage};

/// How much of a limit is used before halOS warns, and before somebody can ask for more.
pub const MOST_OF_IT: f64 = 0.8;
/// How long a no holds before the same can be asked again.
const NO_S: u64 = 3600;

/// By the ids of `usage::Totals::by`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Asked {
    pub at: u64,
    /// When an admin said no.
    #[serde(default)]
    pub no: Option<u64>,
}

impl Asked {
    /// What the page of whoever asked shows.
    pub fn json(self) -> Value {
        json!(if self.no.is_some() { "no" } else { "waiting" })
    }
}

/// A key's or a person's limit, and in words whose it is. None: it is gone.
fn find<'a>(w: &'a Web, id: &str) -> Option<(&'a Limit, String)> {
    let (kind, name) = id.split_once(':')?;
    if kind == "user" {
        return Some((&w.limits.get(name)?.0, name.to_owned()));
    }
    let k = w.keys.iter().find(|k| k.id == name)?;
    let whose = format!("{} (key {})", k.owner, k.name);
    Some((&k.limit.as_ref()?.0, whose))
}

/// The account behind such a limit.
fn account(w: &Web, id: &str) -> String {
    let name = id.split_once(':').map_or("", |(_, name)| name);
    let key = w
        .keys
        .iter()
        .find(|k| id.starts_with("key:") && k.id == name);
    key.map_or(name, |k| &k.owner).to_owned()
}

#[derive(Deserialize)]
pub struct Ask {
    /// None: for the account.
    key: Option<String>,
}

pub async fn ask(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(b): Body<Ask>,
) -> Answer<Json<Value>> {
    let id = match &b.key {
        Some(k) => format!("key:{k}"),
        None => format!("user:{}", me.name),
    };
    let (mine, plans) = app.web(|w| {
        let own = b.key.as_ref().is_none_or(|id| {
            let mut keys = w.keys.iter();
            keys.any(|k| k.id == *id && k.owner == me.name && k.kind != "service")
        });
        let l = find(w, &id).filter(|_| own).map(|f| f.0.clone());
        (l, w.plans.clone())
    })?;
    let Some(l) = mine else {
        return refuse(StatusCode::NOT_FOUND, "There is no limit to ask about.");
    };
    if usage::part(&app, &id, &l, &plans)?.0 < MOST_OF_IT {
        return refuse(
            StatusCode::CONFLICT,
            "Most of this limit is still left. Ask once 80% is used.",
        );
    }
    app.change_web(|w| {
        match w.asks.get(&id) {
            Some(a) if a.no.is_some_and(|t| t + NO_S > now()) => {
                return refuse(
                    StatusCode::TOO_MANY_REQUESTS,
                    "An admin just said no. You can ask again in an hour.",
                );
            }
            // Asking twice makes no second alert.
            Some(a) if a.no.is_none() => {}
            _ => {
                w.asks.insert(
                    id,
                    Asked {
                        at: now(),
                        no: None,
                    },
                );
            }
        }
        Ok(Json(json!({})))
    })
}

#[derive(Deserialize)]
pub struct Said {
    id: String,
    yes: bool,
}

pub async fn answer(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<Said>,
) -> Answer<Json<Value>> {
    let plans = app.change_web(|w| {
        let Some(a) = w.asks.get_mut(&b.id).filter(|a| a.no.is_none()) else {
            return refuse(StatusCode::NOT_FOUND, "This was answered already.");
        };
        a.no = Some(now());
        if b.yes {
            w.asks.remove(&b.id);
        }
        Ok(w.plans.clone())
    })?;
    if b.yes {
        usage::start_again(&app, &b.id, &plans)?;
    }
    Ok(Json(json!({})))
}

/// For the list of alerts: who waits for an answer. One whose limit started again by itself, or
/// that is gone, needs none.
pub fn alerts(app: &App) -> Vec<Value> {
    let Ok((asks, plans)) = app.web(|w| {
        let open = w.asks.iter().filter(|a| a.1.no.is_none());
        let open = open.filter_map(|(id, a)| {
            let (l, whose) = find(w, id)?;
            Some((id.clone(), a.at, l.clone(), whose, account(w, id)))
        });
        (open.collect::<Vec<_>>(), w.plans.clone())
    }) else {
        return vec![];
    };
    asks.into_iter()
        .filter_map(|(id, at, l, whose, account)| {
            let (part, _) = usage::part(app, &id, &l, &plans).ok()?;
            let link = if id.starts_with("user:") { "users" } else { "keys" };
            (part >= MOST_OF_IT).then(|| {
                // The page shows each. Mail and the like hear of one person once an hour, or
                // new keys would send any number of them.
                json!({ "id": format!("more-{id}-{at}"), "level": "info", "ask": id,
                        "once": format!("more-{account}-{}", at / NO_S),
                        "title": format!("{whose} asks for more"),
                        "text": format!("{:.0}% of the limit is used. A yes starts it again from nothing, for this time only.", (part * 100.0).min(100.0).floor()),
                        "link": format!("/credentials/{link}") })
            })
        })
        .collect()
}
