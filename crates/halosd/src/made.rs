//! What people and apps made beside text: how many of what, how long it took and what electricity
//! it used. In a file of its own in the encrypted area, without any of what was asked for.

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context, Result};
use axum::Json;
use axum::extract::{Query, State};
use halos::system;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, blocking, lock, now};
use crate::auth::{Admin, Caller, Someone, Web};

const DAY_S: u64 = 86400;
/// Days that are kept apart, for the last 7 and 30.
const DAYS: u64 = 31;
/// The chip's power is read, not the wall's. As on the Costs page: a tenth for the power supply,
/// and this many watts for memory, drive and fans where nobody measured it.
const LOSS: f64 = 1.1;
const REST: f64 = 10.0;
/// A reading older than this says nothing about now.
const STALE_S: f64 = 15.0;

#[derive(Default)]
pub struct Made {
    /// One change to the file at a time.
    file: Mutex<()>,
    meter: Mutex<Meter>,
}

/// What the chip used since halosd started, from the reading that is taken every two seconds.
#[derive(Default)]
struct Meter {
    wh: f64,
    watts: f64,
    at: Option<Instant>,
}

/// A reading of the chip's power, over the seconds since the one before.
pub fn meter(app: &App, watts: f64, seconds: f64) {
    let mut m = lock(&app.made.meter);
    m.wh += watts * seconds / 3600.0;
    m.watts = watts;
    m.at = Some(Instant::now());
}

/// The count so far, up to this moment. None: this machine doesn't tell its power.
fn metered(app: &App) -> Option<f64> {
    let m = lock(&app.made.meter);
    let since = m.at?.elapsed().as_secs_f64().min(STALE_S);
    Some(m.wh + m.watts * since / 3600.0)
}

/// What one thing took. Kept with its artifact.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Took {
    pub seconds: f64,
    /// What the chip used meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wh: Option<f64>,
    /// Its size or length, in words.
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Picture,
    Music,
    Sound,
    Speech,
    /// A recording written down.
    Transcript,
    Mesh,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum End {
    Made(u64),
    Failed,
    /// Cancelled, or whoever asked went away.
    Stopped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    made: u64,
    failed: u64,
    stopped: u64,
    /// Of all of them, whatever came of it: chip energy, and the time.
    seconds: f64,
    wh: f64,
    /// Of those that were made and timed, for the average.
    timed: u64,
    timed_s: f64,
}

impl Tally {
    fn add(&mut self, o: Tally) {
        self.made = self.made.saturating_add(o.made);
        self.failed = self.failed.saturating_add(o.failed);
        self.stopped = self.stopped.saturating_add(o.stopped);
        self.seconds += o.seconds;
        self.wh += o.wh;
        self.timed = self.timed.saturating_add(o.timed);
        self.timed_s += o.timed_s;
    }

    fn of(end: End, took: Option<&Took>) -> Tally {
        let mut t = Tally::default();
        match end {
            End::Made(n) => t.made = n,
            End::Failed => t.failed = 1,
            End::Stopped => t.stopped = 1,
        }
        if let Some(took) = took {
            t.seconds = took.seconds;
            t.wh = took.wh.unwrap_or(0.0);
            if let End::Made(n) = end {
                (t.timed, t.timed_s) = (n, took.seconds);
            }
        }
        t
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Row {
    kind: Kind,
    model: String,
    /// "user:name", "key:id" or "service:id". "user:" and so on: those that were removed.
    who: String,
    #[serde(flatten)]
    tally: Tally,
}

fn put(rows: &mut Vec<Row>, row: Row) {
    let same = rows
        .iter_mut()
        .find(|r| r.kind == row.kind && r.model == row.model && r.who == row.who);
    match same {
        Some(r) => r.tally.add(row.tally),
        None => rows.push(row),
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Totals {
    since: Option<u64>,
    all: Vec<Row>,
    /// By the day since 1970, in UTC.
    days: BTreeMap<u64, Vec<Row>>,
}

impl Totals {
    fn add(&mut self, row: Row, at: u64) {
        self.since.get_or_insert(at);
        put(&mut self.all, row.clone());
        put(self.days.entry(at / DAY_S).or_default(), row);
        self.days.retain(|d, _| d + DAYS > at / DAY_S);
    }

    /// Whoever gets a removed person's name later doesn't get their numbers.
    fn sweep(&mut self, there: impl Fn(&str, &str) -> bool) -> bool {
        let mut changed = false;
        for rows in std::iter::once(&mut self.all).chain(self.days.values_mut()) {
            let gone = |r: &Row| {
                let who = r.who.split_once(':');
                who.is_some_and(|(kind, name)| !name.is_empty() && !there(kind, name))
            };
            if !rows.iter().any(gone) {
                continue;
            }
            changed = true;
            for mut r in std::mem::take(rows) {
                if gone(&r) {
                    r.who.truncate(r.who.find(':').map_or(0, |i| i + 1));
                }
                put(rows, r);
            }
        }
        changed
    }

    /// The rows of the last `days`, or all of them.
    fn over(&self, days: Option<u64>, at: u64) -> Vec<&Row> {
        match days {
            None => self.all.iter().collect(),
            Some(n) => self
                .days
                .range((at / DAY_S + 1).saturating_sub(n)..)
                .flat_map(|d| d.1)
                .collect(),
        }
    }
}

/// Reads the file, lets `f` change it, and writes it if it did. Only while the encrypted area is
/// open.
fn with<T>(app: &App, f: impl FnOnce(&mut Totals) -> (T, bool)) -> Result<T> {
    anyhow::ensure!(app.env.open(), "the settings are locked");
    let _one = lock(&app.made.file);
    let path = app.env.secure.join("made.json");
    let mut totals = match fs::read(&path) {
        Ok(text) => serde_json::from_slice(&text).or_else(|e| {
            // Counting goes on, and the file stays for whoever wants to repair it.
            eprintln!("halosd: {} is damaged: {e}", path.display());
            fs::rename(&path, path.with_extension("damaged")).map(|_| Totals::default())
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Totals::default(),
        Err(e) => return Err(e).context(path.display().to_string()),
    };
    let (out, changed) = f(&mut totals);
    if changed {
        system::write_file(&path, &serde_json::to_vec(&totals)?, 0o600)?;
    }
    Ok(out)
}

fn record(app: &App, who: &str, kind: Kind, model: &str, end: End, took: Option<&Took>) {
    let row = Row {
        kind,
        model: model.to_owned(),
        who: who.to_owned(),
        tally: Tally::of(end, took),
    };
    let at = now();
    let done = with(app, |t| {
        t.add(row, at);
        ((), true)
    });
    if let Err(e) = done {
        eprintln!("halosd: can't count what was made: {e:#}");
    }
}

/// Something ComfyUI made: halOS sees only the finished file, so there is no time.
pub fn found(app: &App, user: &str, kind: Kind, model: &str) {
    record(
        app,
        &format!("user:{user}"),
        kind,
        model,
        End::Made(1),
        None,
    );
}

/// Takes the time of one request. One that began and is dropped before `end` was stopped.
pub struct Timer {
    app: Shared,
    who: String,
    kind: Kind,
    model: String,
    detail: String,
    began: Option<(Instant, Option<f64>)>,
}

impl Timer {
    pub fn new(app: &Shared, who: &Caller, kind: Kind, model: &str, detail: String) -> Timer {
        let who = match &who.key {
            Some(k) if who.kind == "service" => format!("service:{k}"),
            Some(k) => format!("key:{k}"),
            None => format!("user:{}", who.name),
        };
        Timer {
            app: app.clone(),
            who,
            kind,
            model: model.to_owned(),
            detail,
            began: None,
        }
    }

    /// What is only known once it is under way.
    pub fn detail(&mut self, detail: String) {
        self.detail = detail;
    }

    /// The making begins: waiting in line is over.
    pub fn begin(&mut self) {
        self.began = Some((Instant::now(), metered(&self.app)));
    }

    fn close(&mut self, end: End) -> Option<Took> {
        let (since, from) = self.began.take()?;
        let took = Took {
            seconds: since.elapsed().as_secs_f64(),
            wh: from.zip(metered(&self.app)).map(|(a, b)| (b - a).max(0.0)),
            detail: std::mem::take(&mut self.detail),
        };
        record(
            &self.app,
            &self.who,
            self.kind,
            &self.model,
            end,
            Some(&took),
        );
        Some(took)
    }

    /// Counts it, and gives what one of the things made took. Nothing if it never began.
    pub fn end(mut self, end: End) -> Option<Took> {
        let mut took = self.close(end)?;
        if let End::Made(n @ 2..) = end {
            took.seconds /= n as f64;
            took.wh = took.wh.map(|w| w / n as f64);
            let together = format!("one of {n} made together");
            took.detail = match took.detail.as_str() {
                "" => together,
                d => format!("{d}, {together}"),
            };
        }
        Some(took)
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.close(End::Stopped);
    }
}

/// After people or keys were removed.
pub fn sweep(app: &App) -> Answer<()> {
    if !app.env.open() {
        return Ok(());
    }
    let web = app.web(Web::clone)?;
    with(app, |t| {
        let changed = t.sweep(|kind, name| crate::usage::is_there(&web, kind, name));
        ((), changed)
    })?;
    Ok(())
}

/// What the wall gave for it, in kWh, and what that cost in halOS's currency.
struct Priced {
    extra_watts: f64,
    per_kwh: Option<f64>,
}

impl Priced {
    fn read(app: &App) -> Answer<Priced> {
        let (extra_watts, per_kwh) = app.web(|w| (w.costs.extra_watts, w.costs.per_kwh))?;
        Ok(Priced {
            extra_watts: if extra_watts > 0.0 { extra_watts } else { REST },
            per_kwh,
        })
    }

    fn kwh(&self, wh: f64, seconds: f64) -> f64 {
        (wh * LOSS + seconds / 3600.0 * self.extra_watts) / 1000.0
    }

    fn json(&self, t: Tally) -> Value {
        // No energy: this machine doesn't tell, or ComfyUI made it.
        let kwh = (t.wh > 0.0).then(|| self.kwh(t.wh, t.seconds));
        json!({
            "made": t.made, "failed": t.failed, "stopped": t.stopped, "seconds": t.seconds,
            "average_s": (t.timed > 0).then(|| t.timed_s / t.timed as f64),
            "kwh": kwh, "cost": kwh.zip(self.per_kwh).map(|(k, p)| k * p),
        })
    }
}

/// For an artifact: what it took, as the page shows it.
pub fn shown(app: &App) -> Answer<impl Fn(&Took) -> Value + use<>> {
    let p = Priced::read(app)?;
    Ok(move |t: &Took| {
        let kwh = t.wh.map(|wh| p.kwh(wh, t.seconds));
        json!({
            "seconds": t.seconds, "detail": t.detail,
            "kwh": kwh, "cost": kwh.zip(p.per_kwh).map(|(k, price)| k * price),
        })
    })
}

fn sum<K: Ord>(rows: &[&Row], by: impl Fn(&Row) -> K) -> Vec<(K, Tally)> {
    let mut all: BTreeMap<K, Tally> = BTreeMap::new();
    for r in rows {
        all.entry(by(r)).or_default().add(r.tally);
    }
    let mut all: Vec<(K, Tally)> = all.into_iter().collect();
    all.sort_by_key(|x| std::cmp::Reverse(x.1.made));
    all
}

fn total(rows: &[&Row]) -> Tally {
    rows.iter().fold(Tally::default(), |mut t, r| {
        t.add(r.tally);
        t
    })
}

#[derive(Deserialize)]
pub struct Ask {
    #[serde(default)]
    range: String,
}

/// Everybody's, for Reporting.
pub async fn get(State(app): State<Shared>, _: Admin, Query(q): Query<Ask>) -> Answer<Json<Value>> {
    blocking(move || {
        let price = Priced::read(&app)?;
        let web = app.web(Web::clone)?;
        let at = now();
        let range = crate::usage::days(&q.range);
        let out = with(&app, |t| {
            let rows = t.over(range, at);
            let today = at / DAY_S;
            let days: Vec<Value> = ((today + 1).saturating_sub(range.unwrap_or(30))..=today)
                .map(|day| {
                    let made: u64 = t
                        .days
                        .get(&day)
                        .map_or(0, |rows| rows.iter().map(|r| r.tally.made).sum());
                    json!({ "day": day, "made": made })
                })
                .collect();
            let with_tally = |mut head: Value, tally: Tally| {
                if let (Value::Object(head), Value::Object(more)) = (&mut head, price.json(tally)) {
                    head.extend(more);
                }
                head
            };
            let kinds: Vec<Value> = sum(&rows, |r| json!(r.kind).to_string())
                .into_iter()
                .map(|(k, t)| with_tally(json!({ "kind": k.trim_matches('"') }), t))
                .collect();
            let models: Vec<Value> = sum(&rows, |r| r.model.clone())
                .into_iter()
                .map(|(m, t)| with_tally(json!({ "model": m }), t))
                .collect();
            let people: Vec<Value> = sum(&rows, |r| r.who.clone())
                .into_iter()
                .map(|(who, t)| {
                    let (kind, id) = who.split_once(':').unwrap_or(("user", &who));
                    let name = match kind {
                        "user" => id.to_owned(),
                        _ => web
                            .keys
                            .iter()
                            .find(|k| k.id == id)
                            .map_or_else(String::new, |k| k.name.clone()),
                    };
                    let head =
                        json!({ "id": who, "kind": kind, "name": name, "removed": id.is_empty() });
                    with_tally(head, t)
                })
                .collect();
            let out = json!({
                "since": t.since, "total": price.json(total(&rows)), "days": days,
                "kinds": kinds, "models": models, "people": people,
            });
            (out, false)
        })?;
        Ok(Json(out))
    })
    .await
}

/// The signed-in person's own last 30 days, for Artifacts.
pub async fn mine(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        let price = Priced::read(&app)?;
        let who = format!("user:{}", me.name);
        let at = now();
        let out = with(&app, |t| {
            let mut rows = t.over(Some(30), at);
            rows.retain(|r| r.who == who);
            (price.json(total(&rows)), false)
        })?;
        Ok(Json(out))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use halos::system::ADMIN;

    fn who(name: &str) -> Caller {
        Caller {
            name: name.into(),
            role: crate::auth::Role::User,
            key: None,
            kind: String::new(),
            scope: String::new(),
        }
    }

    fn all(app: &App) -> Vec<Row> {
        with(app, |t| (t.all.clone(), false)).unwrap()
    }

    #[test]
    fn a_request_counts_once_whatever_comes_of_it() {
        let app = crate::idle::test_app("made");
        let timer = |app: &Shared| Timer::new(app, &who(ADMIN), Kind::Picture, "m", "s".into());

        // Refused before it began: nothing happened.
        assert_eq!(timer(&app).end(End::Failed), None);
        assert!(all(&app).is_empty());

        meter(&app, 3600.0, 1.0);
        let mut t = timer(&app);
        t.begin();
        meter(&app, 3600.0, 4.0);
        let took = t.end(End::Made(2)).unwrap();
        // Each of the two has half of the 4 Wh of the reading in between.
        assert!((took.wh.unwrap() - 2.0).abs() < 0.1, "{took:?}");
        assert_eq!(took.detail, "s, one of 2 made together");

        let mut t = timer(&app);
        t.begin();
        t.end(End::Failed);
        let mut t = timer(&app);
        t.begin();
        drop(t);

        let rows = all(&app);
        assert_eq!(rows.len(), 1);
        let t = rows[0].tally;
        assert_eq!((t.made, t.failed, t.stopped, t.timed), (2, 1, 1, 2));
        assert!((t.wh - 4.0).abs() < 0.1, "{t:?}");
    }

    #[test]
    fn what_a_removed_person_made_is_nobodys() {
        let mut t = Totals::default();
        for (name, n) in [("user:sam", 1), ("user:kim", 2), ("user:halos_admin", 4)] {
            let row = Row {
                kind: Kind::Sound,
                model: "m".into(),
                who: name.into(),
                tally: Tally::of(End::Made(n), None),
            };
            t.add(row, 100 * DAY_S);
        }
        assert!(t.sweep(|_, name| name == ADMIN));
        for rows in [&t.all, &t.days[&100]] {
            assert_eq!(rows.len(), 2);
            let removed = rows.iter().find(|r| r.who == "user:").unwrap();
            assert_eq!(removed.tally.made, 3);
        }
        assert!(!t.sweep(|_, name| name == ADMIN));
    }

    #[test]
    fn only_the_last_days_are_kept_apart() {
        let mut t = Totals::default();
        for day in [1, 40, 46] {
            let row = Row {
                kind: Kind::Mesh,
                model: "m".into(),
                who: "user:a".into(),
                tally: Tally::of(End::Made(1), None),
            };
            t.add(row, day * DAY_S);
        }
        assert_eq!(total(&t.over(None, 46 * DAY_S)).made, 3);
        assert_eq!(total(&t.over(Some(30), 46 * DAY_S)).made, 2);
        assert_eq!(total(&t.over(Some(7), 46 * DAY_S)).made, 2);
        assert_eq!(total(&t.over(Some(1), 46 * DAY_S)).made, 1);
        assert_eq!(t.days.len(), 2);
    }

    #[test]
    fn the_wall_gives_more_than_the_chip_takes() {
        let p = Priced {
            extra_watts: REST,
            per_kwh: Some(0.5),
        };
        let v = p.json(Tally {
            made: 1,
            seconds: 3600.0,
            wh: 100.0,
            ..Default::default()
        });
        assert!((v["kwh"].as_f64().unwrap() - 0.12).abs() < 1e-9);
        assert!((v["cost"].as_f64().unwrap() - 0.06).abs() < 1e-9);
        assert_eq!(v["average_s"], Value::Null);
    }
}
