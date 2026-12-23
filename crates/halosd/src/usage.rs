//! Tokens since the first day, by person and by key. In a file of its own in the encrypted area: an
//! older halOS that goes over web.json would drop what it doesn't know.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result};
use axum::Json;
use axum::extract::{Query, State};
use halos::system::{self, ADMIN};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, lock, now};
use crate::auth::{Admin, Caller, Web};

const DAY_S: u64 = 86400;
/// Days that are kept apart, for the last 7 and the last 30.
const DAYS: u64 = 30;

#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sum {
    pub input: u64,
    pub output: u64,
    #[serde(default)]
    pub requests: u64,
}

impl Sum {
    fn add(&mut self, o: Sum) {
        self.input += o.input;
        self.output += o.output;
        self.requests += o.requests;
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    all: Sum,
    /// By the day since 1970, in UTC.
    days: BTreeMap<u64, Sum>,
    last: Option<u64>,
}

impl Entry {
    fn add(&mut self, s: Sum, at: u64) {
        self.all.add(s);
        self.days.entry(at / DAY_S).or_default().add(s);
        self.days.retain(|d, _| d + DAYS > at / DAY_S);
        self.last = Some(at);
    }
    fn take_in(&mut self, o: Entry) {
        self.all.add(o.all);
        for (d, s) in o.days {
            self.days.entry(d).or_default().add(s);
        }
        self.last = self.last.max(o.last);
    }
    /// None for all of it.
    fn over(&self, days: Option<u64>, at: u64) -> Sum {
        let Some(n) = days else { return self.all };
        let mut sum = Sum::default();
        for (d, s) in &self.days {
            if d + n > at / DAY_S {
                sum.add(*s);
            }
        }
        sum
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Totals {
    since: u64,
    total: Entry,
    /// By "user:name", "key:id" and "service:id". What was removed is together in "user:", "key:"
    /// and "service:", so that the rows still add up.
    by: BTreeMap<String, Entry>,
}

impl Totals {
    fn new() -> Totals {
        Totals {
            since: now(),
            total: Entry::default(),
            by: BTreeMap::new(),
        }
    }

    fn count(&mut self, who: &Caller, s: Sum, at: u64) {
        self.total.add(s, at);
        let mut ids = Vec::new();
        if who.kind != "service" {
            ids.push(format!("user:{}", who.name));
        }
        if let Some(k) = &who.key {
            let kind = if who.kind == "service" {
                "service"
            } else {
                "key"
            };
            ids.push(format!("{kind}:{k}"));
        }
        for id in ids {
            self.by.entry(id).or_default().add(s, at);
        }
    }

    /// Whoever gets a removed person's name later doesn't get their numbers.
    fn sweep(&mut self, there: impl Fn(&str, &str) -> bool) -> bool {
        let gone: Vec<String> = self
            .by
            .keys()
            .filter(|id| {
                id.split_once(':')
                    .is_some_and(|(kind, name)| !name.is_empty() && !there(kind, name))
            })
            .cloned()
            .collect();
        for id in &gone {
            if let (Some(e), Some((kind, _))) = (self.by.remove(id), id.split_once(':')) {
                self.by.entry(format!("{kind}:")).or_default().take_in(e);
            }
        }
        !gone.is_empty()
    }
}

#[derive(Default)]
pub struct Usage {
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    totals: Option<Totals>,
    changed: bool,
}

fn file(app: &App) -> PathBuf {
    app.env.secure.join("usage.json")
}

fn read(app: &App) -> Result<Totals> {
    let path = file(app);
    let text = match fs::read(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Totals::new()),
        Err(e) => return Err(e).context(path.display().to_string()),
    };
    serde_json::from_slice(&text).or_else(|e| {
        // Counting goes on, and the file stays for whoever wants to repair it.
        eprintln!("halosd: {} is damaged: {e}", path.display());
        fs::rename(&path, path.with_extension("damaged"))?;
        Ok(Totals::new())
    })
}

/// Only while the encrypted area is open, as whoever asks has checked.
fn with<T>(app: &App, f: impl FnOnce(&mut Totals) -> (T, bool)) -> Result<T> {
    let mut k = lock(&app.usage.kept);
    if k.totals.is_none() {
        k.totals = Some(read(app)?);
        // The day it starts from is known from now on.
        k.changed = true;
    }
    let (out, changed) = f(k.totals.as_mut().context("no totals")?);
    k.changed |= changed;
    Ok(out)
}

pub fn count(app: &App, who: &Caller, s: Sum) {
    if let Err(e) = with(app, |t| (t.count(who, s, now()), true)) {
        eprintln!("halosd: can't count tokens: {e:#}");
    }
}

fn is_there(w: &Web, kind: &str, name: &str) -> bool {
    match kind {
        "user" => name == ADMIN || w.users.contains_key(name),
        _ => w.keys.iter().any(|k| k.id == name),
    }
}

/// After people or keys were removed.
pub fn sweep(app: &App) -> Answer<()> {
    let web = app.web(Web::clone)?;
    with(app, |t| {
        ((), t.sweep(|kind, name| is_there(&web, kind, name)))
    })?;
    Ok(())
}

/// Now and then: writes the numbers, or forgets them while the encrypted area is locked.
pub fn tidy(app: &App) {
    if !app.env.open() {
        *lock(&app.usage.kept) = Kept::default();
        return;
    }
    if let Err(e) = sweep(app) {
        eprintln!("halosd: {}", e.1);
    }
    let mut k = lock(&app.usage.kept);
    if !k.changed {
        return;
    }
    let Some(t) = &k.totals else { return };
    let saved = serde_json::to_vec(t)
        .map_err(anyhow::Error::from)
        .and_then(|text| system::write_file(&file(app), &text, 0o600));
    match saved {
        Ok(()) => k.changed = false,
        Err(e) => eprintln!("halosd: can't save the token totals: {e:#}"),
    }
}

/// For a settings backup.
pub fn to_keep(app: &App) -> Result<Totals> {
    with(app, |t| (t.clone(), false))
}

/// A backup from this machine is behind what was counted since, so the larger one stays.
pub fn put_back(app: &App, old: Totals) -> Result<()> {
    with(app, |t| {
        let sum = |t: &Totals| t.total.all.input + t.total.all.output;
        let take = sum(&old) > sum(t);
        if take {
            *t = old;
        }
        ((), take)
    })
}

#[derive(Deserialize)]
pub struct Ask {
    #[serde(default)]
    range: String,
}

pub async fn get(State(app): State<Shared>, _: Admin, Query(q): Query<Ask>) -> Answer<Json<Value>> {
    let days = match q.range.as_str() {
        "7d" => Some(7),
        "30d" => Some(30),
        _ => None,
    };
    let web = app.web(Web::clone)?;
    let t = to_keep(&app)?;
    let at = now();
    let row = |kind: &str, id: &str, name: &str, owner: &str| {
        let e = t.by.get(&format!("{kind}:{id}"));
        let s = e.map(|e| e.over(days, at)).unwrap_or_default();
        json!({ "kind": kind, "id": id, "name": name, "owner": owner, "removed": id.is_empty(),
                "input": s.input, "output": s.output, "requests": s.requests, "last_used": e.and_then(|e| e.last) })
    };
    let mut rows = vec![row("user", ADMIN, ADMIN, "")];
    rows.extend(web.users.keys().map(|n| row("user", n, n, "")));
    rows.extend(web.keys.iter().map(|k| {
        let kind = if k.kind == "service" {
            "service"
        } else {
            "key"
        };
        row(kind, &k.id, &k.name, &k.owner)
    }));
    for kind in ["user", "key", "service"] {
        let left = t.by.get(&format!("{kind}:"));
        if left.is_some_and(|e| e.over(days, at).requests > 0) {
            rows.push(row(kind, "", "", ""));
        }
    }
    Ok(Json(
        json!({ "since": t.since, "total": t.total.over(days, at), "rows": rows }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Role;

    fn who(name: &str, key: Option<&str>, kind: &str) -> Caller {
        Caller {
            name: name.into(),
            role: Role::User,
            key: key.map(Into::into),
            kind: kind.into(),
            scope: "all".into(),
        }
    }

    #[test]
    fn people_and_service_tokens_add_up() {
        let mut t = Totals::new();
        let s = |input, output| Sum {
            input,
            output,
            requests: 1,
        };
        let day = 20_000 * DAY_S;
        t.count(&who("sam", None, "user"), s(10, 1), day);
        t.count(&who("sam", Some("k1"), "user"), s(20, 2), day + 10 * DAY_S);
        t.count(
            &who(ADMIN, Some("p"), "service"),
            s(40, 4),
            day + 40 * DAY_S,
        );
        assert_eq!((t.total.all.input, t.total.all.output), (70, 7));
        assert_eq!(t.by["user:sam"].all.input, 30);
        assert_eq!(t.by["key:k1"].all.input, 20);
        // A service token isn't a person's use.
        assert!(!t.by.contains_key("user:halos_admin"));
        assert_eq!(t.by["service:p"].all.output, 4);
        let at = day + 12 * DAY_S;
        assert_eq!(t.by["user:sam"].over(Some(7), at).input, 20);
        assert_eq!(t.by["user:sam"].over(Some(30), at).input, 30);
        assert_eq!(t.total.over(Some(7), day + 40 * DAY_S).input, 40);
        assert_eq!(t.total.days.len(), 1, "old days go");

        assert!(t.sweep(|kind, _| kind == "service"));
        assert_eq!(t.by["user:"].all.input, 30);
        assert_eq!(t.by["key:"].all.input, 20);
        assert!(!t.by.contains_key("user:sam"));
        assert!(!t.sweep(|kind, _| kind == "service"), "once is enough");
        assert_eq!(t.total.all.input, 70);
    }
}
