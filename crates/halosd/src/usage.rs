//! Tokens since the first day, by person, key and model, and the energy it took. In a file of its own in the encrypted area: an
//! older halOS that goes over web.json would drop what it doesn't know.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use halos::system::{self, ADMIN};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, Fail, lock, now, refuse};
use crate::auth::{Admin, Caller, Web};

const DAY_S: u64 = 86400;
/// Days that are kept apart: a whole month, and the last 7 and 30.
const DAYS: u64 = 31;

#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sum {
    pub input: u64,
    pub output: u64,
    #[serde(default)]
    pub requests: u64,
    /// Those of the input that the engine still knew. Since 0.0.7.
    #[serde(default)]
    pub cached: u64,
}

impl Sum {
    /// Without another one that is a part of it.
    pub fn less(self, o: Sum) -> Sum {
        Sum {
            input: self.input.saturating_sub(o.input),
            output: self.output.saturating_sub(o.output),
            requests: self.requests.saturating_sub(o.requests),
            cached: self.cached.saturating_sub(o.cached),
        }
    }
    /// The numbers come from the engine, and one that is wrong must not end the counting.
    pub fn add(&mut self, o: Sum) {
        self.input = self.input.saturating_add(o.input);
        self.output = self.output.saturating_add(o.output);
        self.requests = self.requests.saturating_add(o.requests);
        self.cached = self.cached.saturating_add(o.cached);
    }

    /// Tokens read and written together.
    pub fn tokens(&self) -> u64 {
        self.input.saturating_add(self.output)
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

/// A model that answered. Its name is kept, because the model can be deleted later.
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Named {
    pub id: String,
    pub name: String,
    pub repo: String,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct OfModel {
    #[serde(flatten)]
    pub model: Named,
    used: Entry,
}

/// What the chip used, apart for the time an answer was being written and the rest.
#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Energy {
    pub busy_wh: f64,
    pub busy_s: f64,
    pub idle_wh: f64,
    pub idle_s: f64,
}

impl Energy {
    fn add(&mut self, o: Energy) {
        self.busy_wh += o.busy_wh;
        self.busy_s += o.busy_s;
        self.idle_wh += o.idle_wh;
        self.idle_s += o.idle_s;
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Power {
    since: Option<u64>,
    all: Energy,
    days: BTreeMap<u64, Energy>,
}

/// The most tokens a key or a person may use.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    pub tokens: u64,
    pub every: Every,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Every {
    Day,
    Month,
    /// Once and for all.
    Total,
}

impl Limit {
    pub fn check(&self) -> Answer<()> {
        if (1..=1_000_000_000_000_000).contains(&self.tokens) {
            return Ok(());
        }
        refuse(
            StatusCode::BAD_REQUEST,
            "Choose a limit of at least one token.",
        )
    }
}

/// The first day of the month that this day is in, both since 1970 and in UTC.
fn month_start(day: u64) -> u64 {
    // After Howard Hinnant's civil_from_days.
    let doe = (day + 719_468) % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    day - (doy - (153 * mp + 2) / 5)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Totals {
    since: u64,
    total: Entry,
    /// By "user:name", "key:id" and "service:id". What was removed is together in "user:", "key:"
    /// and "service:", so that the rows still add up.
    by: BTreeMap<String, Entry>,
    /// Since 0.0.7. What was counted before is only in the total.
    #[serde(default)]
    models: BTreeMap<String, OfModel>,
    #[serde(default)]
    power: Power,
}

impl Totals {
    fn new() -> Totals {
        Totals {
            since: now(),
            total: Entry::default(),
            by: BTreeMap::new(),
            models: BTreeMap::new(),
            power: Power::default(),
        }
    }

    /// Tokens toward a limit, and when they start from nothing again.
    fn toward(&self, id: &str, every: Every, at: u64) -> (u64, Option<u64>) {
        let today = at / DAY_S;
        let Some(e) = self.by.get(id) else {
            return (0, None);
        };
        let from = |first: u64| {
            let days = e.days.range(first..);
            days.fold(0, |all: u64, (_, s)| all.saturating_add(s.tokens()))
        };
        match every {
            Every::Day => (from(today), Some((today + 1) * DAY_S)),
            Every::Month => {
                let first = month_start(today);
                (from(first), Some(month_start(first + 31) * DAY_S))
            }
            Every::Total => (e.all.tokens(), None),
        }
    }

    fn burn(&mut self, e: Energy, at: u64) {
        self.power.since.get_or_insert(at);
        self.power.all.add(e);
        self.power.days.entry(at / DAY_S).or_default().add(e);
        self.power.days.retain(|d, _| d + DAYS > at / DAY_S);
    }

    fn count(&mut self, who: &Caller, model: &Named, s: Sum, at: u64) {
        self.total.add(s, at);
        let m = self.models.entry(model.id.clone()).or_default();
        m.model = model.clone();
        m.used.add(s, at);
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
    /// Requests that are being answered now, by the ids of `Totals::by`.
    going: Mutex<BTreeMap<String, usize>>,
}

/// The most requests that one key or one person may have going at once. The engine answers a
/// few at a time, and the others would only wait in its line.
const AT_ONCE: usize = 8;

/// A request that is being answered. It counts until this goes.
pub struct Turn {
    app: Arc<App>,
    ids: Vec<String>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut going = lock(&self.app.usage.going);
        for id in &self.ids {
            if let Some(n) = going.get_mut(id) {
                *n -= 1;
                if *n == 0 {
                    going.remove(id);
                }
            }
        }
    }
}

/// Lets a request in, unless its key or its owner has enough of them going. A key counts for its
/// owner too, as with tokens.
pub fn turn(app: &Shared, who: &Caller) -> Answer<Turn> {
    let mut ids = Vec::new();
    if let Some(k) = &who.key {
        ids.push(("key", format!("key:{k}")));
    }
    if who.kind != "service" {
        ids.push(("account", format!("user:{}", who.name)));
    }
    let mut going = lock(&app.usage.going);
    let full = |(_, id): &&(&str, String)| going.get(id).is_some_and(|n| *n >= AT_ONCE);
    if let Some((what, _)) = ids.iter().find(full) {
        return refuse(
            StatusCode::TOO_MANY_REQUESTS,
            format!("Too many requests at once from this {what}. Wait until one of them is over."),
        );
    }
    let ids: Vec<String> = ids.into_iter().map(|i| i.1).collect();
    for id in &ids {
        *going.entry(id.clone()).or_default() += 1;
    }
    let app = app.clone();
    Ok(Turn { app, ids })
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

pub fn count(app: &App, who: &Caller, model: &Named, s: Sum) {
    if let Err(e) = with(app, |t| (t.count(who, model, s, now()), true)) {
        eprintln!("halosd: can't count tokens: {e:#}");
    }
}

/// Watts over the seconds since the last reading.
pub fn burn(app: &App, watts: f64, seconds: f64, busy: bool) {
    let wh = watts * seconds / 3600.0;
    let e = if busy {
        Energy {
            busy_wh: wh,
            busy_s: seconds,
            ..Default::default()
        }
    } else {
        Energy {
            idle_wh: wh,
            idle_s: seconds,
            ..Default::default()
        }
    };
    if app.env.open()
        && let Err(e) = with(app, |t| (t.burn(e, now()), true))
    {
        eprintln!("halosd: can't count the energy: {e:#}");
    }
}

/// A limit and how much of it is used, for the lists. The id is as in `Totals::by`.
pub fn limit_json(app: &App, id: &str, limit: Option<Limit>) -> Value {
    let Some(l) = limit else { return Value::Null };
    let (used, resets) = with(app, |t| (t.toward(id, l.every, now()), false)).unwrap_or_default();
    json!({ "tokens": l.tokens, "every": l.every, "used": used, "resets": resets })
}

/// Whether this key and its owner may use more. An answer that is being written goes on to its end.
pub fn allowed(app: &App, who: &Caller) -> Answer<()> {
    let limits = app.web(|w| {
        let mut all = Vec::new();
        if let Some(k) = w.keys.iter().find(|k| who.key.as_ref() == Some(&k.id)) {
            let kind = if k.kind == "service" {
                "service"
            } else {
                "key"
            };
            all.extend(k.limit.map(|l| ("This key", format!("{kind}:{}", k.id), l)));
        }
        if who.kind != "service"
            && let Some(l) = w.limits.get(&who.name)
        {
            all.push(("This account", format!("user:{}", who.name), *l));
        }
        all
    })?;
    for (what, id, l) in limits {
        let (used, _) = with(app, |t| (t.toward(&id, l.every, now()), false))?;
        if used >= l.tokens {
            let when = match l.every {
                Every::Day => "for today. It starts again at midnight UTC",
                Every::Month => "for this month. It starts again on the first of the next month",
                Every::Total => "for good",
            };
            let most = l.tokens;
            return Err(Fail(
                StatusCode::TOO_MANY_REQUESTS,
                format!(
                    "{what} has used its {most} tokens {when}. An admin can raise the limit in halOS."
                ),
            ));
        }
    }
    Ok(())
}

/// What the costs are worked out from.
pub struct Spent {
    pub since: u64,
    pub total: Sum,
    pub models: Vec<(Named, Sum)>,
    pub power_since: Option<u64>,
    pub energy: Energy,
    pub by_day: Vec<Day>,
}

#[derive(Serialize)]
pub struct Day {
    /// Since 1970, in UTC.
    day: u64,
    energy: Energy,
    /// By model. An empty id: from before halOS noted it.
    models: BTreeMap<String, Sum>,
}

pub fn spent(app: &App, days: Option<u64>) -> Result<Spent> {
    let at = now();
    with(app, |t| {
        let mut energy = t.power.all;
        if let Some(n) = days {
            energy = Energy::default();
            for (_, e) in t.power.days.range((at / DAY_S + 1).saturating_sub(n)..) {
                energy.add(*e);
            }
        }
        let today = at / DAY_S;
        let first = (today + 1).saturating_sub(days.unwrap_or(30));
        let by_day = (first..=today)
            .map(|day| {
                let mut left = t.total.days.get(&day).copied().unwrap_or_default();
                let mut models = BTreeMap::new();
                for (id, m) in &t.models {
                    if let Some(s) = m.used.days.get(&day) {
                        left = left.less(*s);
                        models.insert(id.clone(), *s);
                    }
                }
                if left.requests > 0 {
                    models.insert(String::new(), left);
                }
                Day {
                    day,
                    energy: t.power.days.get(&day).copied().unwrap_or_default(),
                    models,
                }
            })
            .collect();
        let models = t.models.values();
        let s = Spent {
            since: t.since,
            total: t.total.over(days, at),
            models: models
                .map(|m| (m.model.clone(), m.used.over(days, at)))
                .collect(),
            power_since: t.power.since,
            energy,
            by_day,
        };
        (s, false)
    })
}

/// By the name of a range in an address. None is all of it.
pub fn days(range: &str) -> Option<u64> {
    match range {
        "7d" => Some(7),
        "30d" => Some(30),
        _ => None,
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
        let sum = |t: &Totals| t.total.all.tokens();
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
    pub range: String,
}

pub async fn get(State(app): State<Shared>, _: Admin, Query(q): Query<Ask>) -> Answer<Json<Value>> {
    let days = days(&q.range);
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

    #[test]
    fn only_so_many_requests_of_one_caller_at_once() {
        let app = crate::idle::test_app("turns");
        let caller = |name: &str, key: Option<&str>, kind: &str| Caller {
            name: name.into(),
            role: crate::auth::Role::User,
            key: key.map(str::to_owned),
            kind: kind.into(),
            scope: String::new(),
        };
        let (sam, app_key) = (
            caller("sam", None, "user"),
            caller("sam", Some("k1"), "user"),
        );
        let mut going: Vec<Turn> = (0..AT_ONCE)
            .map(|_| turn(&app, &app_key).unwrap())
            .collect();
        let e = turn(&app, &app_key).err().unwrap();
        assert_eq!(e.0, StatusCode::TOO_MANY_REQUESTS);
        assert!(e.1.contains("this key"), "{}", e.1);
        // The key's requests are its owner's too, in the browser and with another key.
        let e = turn(&app, &sam).err().unwrap();
        assert!(e.1.contains("this account"), "{}", e.1);
        assert!(turn(&app, &caller("sam", Some("k2"), "user")).is_err());
        // Others aren't held up, and a service token stands for nobody.
        assert!(turn(&app, &caller("kim", None, "user")).is_ok());
        assert!(turn(&app, &caller("sam", Some("s1"), "service")).is_ok());
        going.pop();
        going.push(turn(&app, &sam).unwrap());
        drop(going);
        assert!(lock(&app.usage.going).is_empty());
    }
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
    fn a_number_that_is_too_large_doesnt_end_the_counting() {
        let huge = Sum {
            input: u64::MAX - 1,
            output: 5,
            requests: 1,
            cached: u64::MAX,
        };
        let mut e = Entry::default();
        e.add(huge, 86400);
        e.add(huge, 86400);
        assert_eq!(
            (e.all.input, e.all.output, e.all.cached),
            (u64::MAX, 10, u64::MAX)
        );
        assert_eq!(e.all.tokens(), u64::MAX);
        let mut t = Totals::new();
        t.by.insert("key:k".into(), e);
        assert_eq!(t.toward("key:k", Every::Day, 86400).0, u64::MAX);
        assert_eq!(t.toward("key:k", Every::Total, 86400).0, u64::MAX);
    }

    #[test]
    fn people_and_service_tokens_add_up() {
        let mut t = Totals::new();
        let s = |input, output| Sum {
            input,
            output,
            requests: 1,
            cached: 0,
        };
        let m = Named::default();
        let day = 20_000 * DAY_S;
        t.count(&who("sam", None, "user"), &m, s(10, 1), day);
        t.count(
            &who("sam", Some("k1"), "user"),
            &m,
            s(20, 2),
            day + 10 * DAY_S,
        );
        t.count(
            &who(ADMIN, Some("p"), "service"),
            &m,
            s(40, 4),
            day + 41 * DAY_S,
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
        assert_eq!(t.total.over(Some(7), day + 41 * DAY_S).input, 40);
        assert_eq!(t.total.days.len(), 1, "old days go");

        assert!(t.sweep(|kind, _| kind == "service"));
        assert_eq!(t.by["user:"].all.input, 30);
        assert_eq!(t.by["key:"].all.input, 20);
        assert!(!t.by.contains_key("user:sam"));
        assert!(!t.sweep(|kind, _| kind == "service"), "once is enough");
        assert_eq!(t.total.all.input, 70);
    }

    #[test]
    fn limits_count_the_day_the_month_or_everything() {
        let day = |y: i64, m: i64, d: i64| {
            let y = if m <= 2 { y - 1 } else { y };
            let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
            let yoe = y % 400;
            ((y / 400) * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468) as u64
        };
        assert_eq!(day(1970, 1, 1), 0);
        for (y, m) in [(2026, 12), (2027, 1), (2028, 2), (2028, 3), (2100, 2)] {
            for d in 1..=28 {
                assert_eq!(month_start(day(y, m, d)), day(y, m, 1), "{y}-{m}-{d}");
            }
        }
        assert_eq!(month_start(day(2026, 12, 31)), day(2026, 12, 1));

        let mut t = Totals::new();
        let sam = who("sam", None, "user");
        let s = Sum {
            input: 10,
            output: 1,
            ..Default::default()
        };
        for d in [day(2026, 11, 30), day(2026, 12, 1), day(2026, 12, 31)] {
            t.count(&sam, &Named::default(), s, d * DAY_S + 5);
        }
        let now = day(2026, 12, 31) * DAY_S + 9;
        let next_year = Some(day(2027, 1, 1) * DAY_S);
        assert_eq!(t.toward("user:sam", Every::Day, now), (11, next_year));
        assert_eq!(t.toward("user:sam", Every::Month, now), (22, next_year));
        assert_eq!(t.toward("user:sam", Every::Total, now), (33, None));
        assert_eq!(t.toward("user:max", Every::Total, now), (0, None));
    }
}
