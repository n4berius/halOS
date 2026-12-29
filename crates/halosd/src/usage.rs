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
use crate::limits::{Every, Limit, Plans, Saved, Unit};

const DAY_S: u64 = 86400;
/// Days that are kept apart: a whole month, and the last 7 and 30.
const DAYS: u64 = 31;
/// Use is also kept by the half hour for a week, because a week starts at midnight where the admin
/// is.
const HALF_S: u64 = 1800;
const FIVE_S: u64 = 5 * 3600;

#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sum {
    pub input: u64,
    pub output: u64,
    #[serde(default)]
    pub requests: u64,
    /// Those of the input that the engine still knew. Since 0.0.7.
    #[serde(default)]
    pub cached: u64,
    /// What it is worth in millionths of a US dollar, at the prices when it was counted. Since
    /// 0.1.0.
    #[serde(default)]
    pub worth: u64,
    /// What the input and the output cost in millionths of a US dollar, at the model's price then.
    /// 0: it has none. Unlike `worth`, which a limit counts, nothing is assumed here. Since 0.1.5.
    #[serde(default)]
    pub input_cost: u64,
    #[serde(default)]
    pub output_cost: u64,
}

impl Sum {
    /// Without another one that is a part of it.
    pub fn less(self, o: Sum) -> Sum {
        Sum {
            input: self.input.saturating_sub(o.input),
            output: self.output.saturating_sub(o.output),
            requests: self.requests.saturating_sub(o.requests),
            cached: self.cached.saturating_sub(o.cached),
            worth: self.worth.saturating_sub(o.worth),
            input_cost: self.input_cost.saturating_sub(o.input_cost),
            output_cost: self.output_cost.saturating_sub(o.output_cost),
        }
    }
    /// The numbers come from the engine, and one that is wrong must not end the counting.
    pub fn add(&mut self, o: Sum) {
        self.input = self.input.saturating_add(o.input);
        self.output = self.output.saturating_add(o.output);
        self.requests = self.requests.saturating_add(o.requests);
        self.cached = self.cached.saturating_add(o.cached);
        self.worth = self.worth.saturating_add(o.worth);
        self.input_cost = self.input_cost.saturating_add(o.input_cost);
        self.output_cost = self.output_cost.saturating_add(o.output_cost);
    }

    /// Tokens read and written together.
    pub fn tokens(&self) -> u64 {
        self.input.saturating_add(self.output)
    }
}

/// Tokens, and what they are worth.
#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Amount(u64, u64);

impl Amount {
    fn of(s: &Sum) -> Amount {
        Amount(s.tokens(), s.worth)
    }

    fn and(self, o: Amount) -> Amount {
        Amount(self.0.saturating_add(o.0), self.1.saturating_add(o.1))
    }

    fn less(self, o: Amount) -> Amount {
        Amount(self.0.saturating_sub(o.0), self.1.saturating_sub(o.1))
    }

    fn max(self, o: Amount) -> Amount {
        Amount(self.0.max(o.0), self.1.max(o.1))
    }

    fn by(self, unit: Unit) -> u64 {
        match unit {
            Unit::Tokens => self.0,
            Unit::Credits => self.1,
        }
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    all: Sum,
    /// By the day since 1970, in UTC.
    days: BTreeMap<u64, Sum>,
    last: Option<u64>,
    /// By the half hour since 1970. Only for people and keys, since 0.1.0.
    halves: BTreeMap<u64, Amount>,
    /// The 5 hours that began with the first request after the 5 before: since when, and how much.
    five: Option<(u64, Amount)>,
    /// An admin let the limits start again before their time. Since 0.1.2.
    given: Option<Given>,
}

/// What was used by then in each stretch of time, which no longer counts.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Given {
    at: u64,
    day: Amount,
    week: Amount,
    month: Amount,
    all: Amount,
}

impl Entry {
    /// For the limits of a week and of 5 hours.
    fn recent(&mut self, s: Sum, at: u64) {
        let s = Amount::of(&s);
        let half = self.halves.entry(at / HALF_S).or_default();
        *half = half.and(s);
        let old = at.saturating_sub(8 * DAY_S) / HALF_S;
        self.halves.retain(|h, _| *h >= old);
        let (since, used) = self.five_at(at).unwrap_or((at, Amount::default()));
        self.five = Some((since, used.and(s)));
    }

    /// The 5 hours that are going on, if any.
    fn five_at(&self, at: u64) -> Option<(u64, Amount)> {
        self.five
            .filter(|(since, _)| (*since..since + FIVE_S).contains(&at))
    }

    /// Since a moment of the last week. An older halOS drops the half hours, so whole days count
    /// when they say more.
    fn since(&self, from: u64) -> Amount {
        let halves = self.halves.range(from / HALF_S..).map(|h| *h.1);
        halves
            .fold(Amount::default(), Amount::and)
            .max(self.since_day(from.div_ceil(DAY_S)))
    }

    fn since_day(&self, first: u64) -> Amount {
        let days = self.days.range(first..).map(|d| Amount::of(d.1));
        days.fold(Amount::default(), Amount::and)
    }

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
    /// What was counted before halOS noted costs has its estimate. Since 0.1.5.
    #[serde(default)]
    priced: bool,
}

impl Totals {
    fn new() -> Totals {
        Totals {
            since: now(),
            total: Entry::default(),
            by: BTreeMap::new(),
            models: BTreeMap::new(),
            power: Power::default(),
            priced: false,
        }
    }

    /// Gives what was counted before halOS noted costs the price of its model today. Once, so that
    /// past numbers don't move with the price. `rates`: dollars for a token read and written, by
    /// model. What no model is known for gets the average.
    fn price_old(&mut self, rates: &BTreeMap<String, (f64, f64)>) {
        let cost = |tokens: u64, rate: f64| (tokens as f64 * rate).round() as u64;
        let fill = |s: &mut Sum, (input, output): (f64, f64)| {
            s.input_cost = s.input_cost.max(cost(s.input, input));
            s.output_cost = s.output_cost.max(cost(s.output, output));
        };
        let mut known = Sum::default();
        for (id, m) in &mut self.models {
            let Some(&r) = rates.get(id) else { continue };
            fill(&mut m.used.all, r);
            m.used.days.values_mut().for_each(|s| fill(s, r));
            known.add(m.used.all);
        }
        let per = |cost: u64, tokens: u64| cost as f64 / tokens.max(1) as f64;
        let average = (
            per(known.input_cost, known.input),
            per(known.output_cost, known.output),
        );
        for e in std::iter::once(&mut self.total).chain(self.by.values_mut()) {
            fill(&mut e.all, average);
            e.days.values_mut().for_each(|s| fill(s, average));
        }
        self.priced = true;
    }

    /// What counts toward a limit, and when that starts from nothing again.
    fn toward(&self, id: &str, l: &Limit, plans: &Plans, at: u64) -> (u64, Option<u64>) {
        let today = at / DAY_S;
        let nothing = Entry::default();
        let e = self.by.get(id).unwrap_or(&nothing);
        // What an admin gave counts in the stretch it was given in.
        let less = |used: Amount, from: u64, of: fn(&Given) -> Amount| {
            let given = e.given.as_ref().filter(|g| g.at >= from);
            given.map_or(used, |g| used.less(of(g)))
        };
        let (used, resets) = match l.every {
            Every::Week => {
                let (first, next) = plans.week(at);
                (less(e.since(first), first, |g| g.week), Some(next))
            }
            Every::Day => (
                less(e.since_day(today), today * DAY_S, |g| g.day),
                Some((today + 1) * DAY_S),
            ),
            Every::Month => {
                let first = month_start(today);
                let used = less(e.since_day(first), first * DAY_S, |g| g.month);
                (used, Some(month_start(first + 31) * DAY_S))
            }
            Every::Total => (less(Amount::of(&e.all), 0, |g| g.all), None),
        };
        (used.by(l.unit), resets)
    }

    /// Lets every limit of this key or person start from nothing now.
    fn start_again(&mut self, id: &str, plans: &Plans, at: u64) {
        let e = self.by.entry(id.to_owned()).or_default();
        let today = at / DAY_S;
        e.given = Some(Given {
            at,
            day: e.since_day(today),
            week: e.since(plans.week(at).0),
            month: e.since_day(month_start(today)),
            all: Amount::of(&e.all),
        });
        e.five = None;
    }

    /// How much of a limit is used, 1 for all, and when that starts again. Of the week and the 5
    /// hours, the one that is further along.
    fn part(&self, id: &str, l: &Limit, plans: &Plans, at: u64) -> (f64, Option<u64>) {
        let part = |used: u64, most: u64| used as f64 / most.max(1) as f64;
        let (used, resets) = self.toward(id, l, plans, at);
        let all = (part(used, l.most), resets);
        let Some(most) = l.five_hours else { return all };
        let (used, resets) = self.in_five(id, l.unit, at);
        let five = (part(used, most), resets);
        // A used-up week is what matters, however the 5 hours stand.
        if all.0 >= 1.0 || all.0 >= five.0 {
            all
        } else {
            five
        }
    }

    /// The same as `toward` for the 5 hours that are going on. No time: the next request begins them.
    fn in_five(&self, id: &str, unit: Unit, at: u64) -> (u64, Option<u64>) {
        let five = self.by.get(id).and_then(|e| e.five_at(at));
        five.map_or((0, None), |(since, used)| {
            (used.by(unit), Some(since + FIVE_S))
        })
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
            let e = self.by.entry(id).or_default();
            e.add(s, at);
            e.recent(s, at);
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

/// Once after an update from a halOS that didn't note costs. Waits until there is a price.
pub fn price_old(app: &App) {
    if !app.env.open() {
        return;
    }
    // The prices are looked up before the totals are held: both take locks.
    let todo = with(app, |t| {
        let todo = (!t.priced).then(|| {
            t.models
                .values()
                .map(|m| m.model.clone())
                .collect::<Vec<_>>()
        });
        (todo, false)
    });
    let Ok(Some(models)) = todo else { return };
    let rates: BTreeMap<String, (f64, f64)> = models
        .iter()
        .filter_map(|m| {
            let p = crate::costs::known(app, m)?;
            Some((m.id.clone(), (p.input, p.output)))
        })
        .collect();
    if rates.is_empty() {
        return;
    }
    let _ = with(app, |t| (t.price_old(&rates), true));
}

/// What a key or a person cost this month, in millionths of a dollar.
pub fn month_cost(app: &App, id: &str) -> u64 {
    let first = month_start(now() / DAY_S);
    let cost = with(app, |t| {
        let days = t.by.get(id).map(|e| e.days.range(first..));
        let cost = days.into_iter().flatten();
        (cost.map(|(_, s)| s.input_cost + s.output_cost).sum(), false)
    });
    cost.unwrap_or(0)
}

pub fn count(app: &App, who: &Caller, model: &Named, mut s: Sum) {
    price_old(app);
    s.worth = crate::costs::worth(app, model, &s);
    (s.input_cost, s.output_cost) =
        crate::costs::known(app, model).map_or((0, 0), |p| crate::costs::split(p, &s));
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
pub fn limit_json(app: &App, w: &Web, id: &str, limit: Option<&Saved>) -> Value {
    let Some(Saved(l)) = limit else {
        return Value::Null;
    };
    let plans = &w.plans;
    let asked = w.asks.get(id).map(|a| a.json());
    let at = now();
    let read = |t: &mut Totals| {
        let all = (t.toward(id, l, plans, at), t.in_five(id, l.unit, at));
        (all, false)
    };
    let ((used, resets), five) = with(app, read).unwrap_or_default();
    json!({ "unit": l.unit, "most": l.most, "every": l.every, "five_hours": l.five_hours,
            "preset": l.preset, "used": used, "resets": resets, "asked": asked,
            "five": l.five_hours.map(|_| json!({ "used": five.0, "resets": five.1 })) })
}

/// Why a request is refused, and when that is over. None: only an admin can change it.
pub struct Over {
    pub why: Fail,
    pub resets: Option<u64>,
}

/// A limit that is used up, in words.
fn over(t: &Totals, what: &str, id: &str, l: &Limit, plans: &Plans, at: u64) -> Option<Over> {
    let (used, resets) = t.toward(id, l, plans, at);
    let (in_five, five_ends) = t.in_five(id, l.unit, at);
    let (most, when, resets) = if used >= l.most {
        let when = match l.every {
            Every::Day => " for today",
            Every::Week => " for this week",
            Every::Month => " for this month",
            Every::Total => "",
        };
        (l.most, when, resets)
    } else {
        let most = l.five_hours.filter(|n| in_five >= *n)?;
        (most, " for these 5 hours", five_ends)
    };
    let next = resets.map_or(String::new(), |r| {
        format!(" It starts again on {}.", plans.moment(r))
    });
    let most = l.amount(most);
    let why =
        format!("{what} has used its {most}{when}.{next} An admin can raise the limit in halOS.");
    Some(Over {
        why: Fail(StatusCode::TOO_MANY_REQUESTS, why),
        resets,
    })
}

/// How much of this limit is used, and when that starts again. The id is as in `Totals::by`.
pub fn part(app: &App, id: &str, l: &Limit, plans: &Plans) -> Result<(f64, Option<u64>)> {
    with(app, |t| (t.part(id, l, plans, now()), false))
}

/// Lets the limits of this key or person start from nothing.
pub fn start_again(app: &App, id: &str, plans: &Plans) -> Result<()> {
    with(app, |t| (t.start_again(id, plans, now()), true))
}

type Held = (&'static str, String, Saved);

/// The limits that hold for this caller: the key's own and its owner's.
fn limits_of(app: &App, who: &Caller) -> Answer<(Vec<Held>, Plans)> {
    app.web(|w| {
        let mut all = Vec::new();
        if let Some(k) = w.keys.iter().find(|k| who.key.as_ref() == Some(&k.id))
            && let Some(l) = &k.limit
        {
            let kind = if k.kind == "service" {
                "service"
            } else {
                "key"
            };
            all.push(("This key", format!("{kind}:{}", k.id), l.clone()));
        }
        if who.kind != "service"
            && let Some(l) = w.limits.get(&who.name)
        {
            all.push(("This account", format!("user:{}", who.name), l.clone()));
        }
        (all, w.plans.clone())
    })
}

/// How far ahead this caller goes when the engine is busy. A key's own limit says it, or else its
/// owner's. A limit that the owner put on their own key can hold them back, never move them ahead.
pub fn rank(app: &App, who: &Caller) -> u64 {
    let Ok((limits, plans)) = limits_of(app, who) else {
        return 0;
    };
    let by_owner = app
        .web(|w| {
            let key = w.keys.iter().find(|k| who.key.as_ref() == Some(&k.id));
            key.is_some_and(|k| !k.limit_by_admin)
        })
        .unwrap_or(true);
    let rank = |l: Option<&Held>| plans.rank(l.map(|l| &l.2.0));
    match &limits[..] {
        [key, account] if by_owner => rank(Some(key)).min(rank(Some(account))),
        _ => rank(limits.first()),
    }
}

/// Of the limits of this caller, the one that is furthest along: how much of it is used, and when
/// it starts again.
pub fn nearest(app: &App, who: &Caller) -> Answer<Option<(f64, Option<u64>)>> {
    let (limits, plans) = limits_of(app, who)?;
    if limits.is_empty() {
        return Ok(None);
    }
    let at = now();
    let all = with(app, |t| {
        let all = limits.iter();
        let all = all.map(|(_, id, l)| t.part(id, &l.0, &plans, at));
        (all.max_by(|a, b| a.0.total_cmp(&b.0)), false)
    })?;
    Ok(all)
}

/// The limit that keeps this key or its owner from using more, if one does. An answer that is being
/// written goes on to its end. Of several, the one that lasts longest is the answer.
pub fn used_up(app: &App, who: &Caller) -> Answer<Option<Over>> {
    let (limits, plans) = limits_of(app, who)?;
    if limits.is_empty() {
        return Ok(None);
    }
    let at = now();
    let longest = with(app, |t| {
        let all = limits.iter();
        let all = all.filter_map(|(what, id, l)| over(t, what, id, &l.0, &plans, at));
        (all.max_by_key(|o| o.resets.unwrap_or(u64::MAX)), false)
    })?;
    Ok(longest)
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

pub(crate) fn is_there(w: &Web, kind: &str, name: &str) -> bool {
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
    crate::made::sweep(app)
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
    price_old(app);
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
    price_old(&app);
    let t = to_keep(&app)?;
    let at = now();
    let row = |kind: &str, id: &str, name: &str, owner: &str| {
        let e = t.by.get(&format!("{kind}:{id}"));
        let s = e.map(|e| e.over(days, at)).unwrap_or_default();
        json!({ "kind": kind, "id": id, "name": name, "owner": owner, "removed": id.is_empty(),
                "input": s.input, "output": s.output, "requests": s.requests,
                "input_cost": s.input_cost, "output_cost": s.output_cost, "last_used": e.and_then(|e| e.last) })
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
            worth: u64::MAX,
            input_cost: u64::MAX,
            output_cost: 0,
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
        assert_eq!(toward(&t, "key:k", Every::Day, 86400).0, u64::MAX);
        assert_eq!(toward(&t, "key:k", Every::Total, 86400).0, u64::MAX);
    }

    #[test]
    fn people_and_service_tokens_add_up() {
        let mut t = Totals::new();
        let s = |input, output| Sum {
            input,
            output,
            requests: 1,
            cached: 0,
            worth: 0,
            ..Default::default()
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

    fn plain(every: Every) -> Limit {
        Limit {
            most: 100,
            every,
            ..Default::default()
        }
    }

    fn toward(t: &Totals, id: &str, every: Every, at: u64) -> (u64, Option<u64>) {
        t.toward(id, &plain(every), &Plans::default(), at)
    }

    #[test]
    fn five_hours_begin_with_a_request_and_never_give_more_than_the_week() {
        let at = |text: &str| {
            let t: jiff::Timestamp = text.parse().unwrap();
            t.as_second() as u64
        };
        let mut t = Totals::new();
        let ask = |t: &mut Totals, n, when: &str| {
            let s = Sum {
                input: n,
                requests: 1,
                worth: n / 10,
                ..Default::default()
            };
            t.count(&who("sam", None, "user"), &Named::default(), s, at(when));
        };
        let l = Limit {
            five_hours: Some(40),
            ..plain(Every::Week)
        };
        let p = Plans::default();
        let refused = |t: &Totals, l: &Limit, when: &str| {
            over(t, "This account", "user:sam", l, &p, at(when))
        };
        ask(&mut t, 90, "2026-12-20T23:59:00Z"); // the week before
        ask(&mut t, 30, "2026-12-21T10:00:00Z");
        assert!(refused(&t, &l, "2026-12-21T10:01:00Z").is_none());
        ask(&mut t, 15, "2026-12-21T14:00:00Z");
        let o = refused(&t, &l, "2026-12-21T14:01:00Z").unwrap();
        assert_eq!(o.resets, Some(at("2026-12-21T15:00:00Z")));
        let why = "This account has used its 40 tokens for these 5 hours. It starts again on \
                   Monday, December 21 at 15:00 (UTC time).";
        assert!(o.why.1.starts_with(why), "{}", o.why.1);
        assert!(refused(&t, &l, "2026-12-21T15:00:00Z").is_none());
        let five = t.in_five("user:sam", Unit::Tokens, at("2026-12-21T15:00:00Z"));
        assert_eq!(five, (0, None), "the next request begins them");
        ask(&mut t, 39, "2026-12-22T08:00:00Z");
        ask(&mut t, 20, "2026-12-22T14:00:00Z");
        // 104 this week: a fresh 5 hours don't help.
        let o = refused(&t, &l, "2026-12-23T08:00:00Z").unwrap();
        assert_eq!(o.resets, Some(at("2026-12-28T00:00:00Z")));
        let why = "its 100 tokens for this week";
        assert!(o.why.1.contains(why), "{}", o.why.1);
        assert!(refused(&t, &l, "2026-12-28T00:00:00Z").is_none());
        // Credits count apart from tokens: 9 of them by now.
        let credits = |most| Limit {
            unit: Unit::Credits,
            most,
            ..plain(Every::Week)
        };
        assert!(refused(&t, &credits(9), "2026-12-23T08:00:00Z").is_some());
        assert!(refused(&t, &credits(10), "2026-12-23T08:00:00Z").is_none());
        // An admin lets it start again: the week, the 5 hours and the rest.
        let when = "2026-12-23T08:00:00Z";
        assert!(t.part("user:sam", &l, &p, at(when)).0 > 1.0);
        let before = t.clone();
        t.start_again("user:sam", &p, at(when));
        let fresh = t.part("user:sam", &l, &p, at(when));
        assert_eq!(fresh, (0.0, Some(at("2026-12-28T00:00:00Z"))));
        ask(&mut t, 30, "2026-12-23T09:00:00Z");
        let five = t.part("user:sam", &l, &p, at("2026-12-23T09:01:00Z"));
        assert_eq!(five, (0.75, Some(at("2026-12-23T14:00:00Z"))));
        for every in [Every::Day, Every::Week, Every::Month, Every::Total] {
            let used = toward(&t, "user:sam", every, at("2026-12-23T10:00:00Z")).0;
            assert_eq!(used, 30, "{every:?}");
        }
        // What was given is only for that week.
        ask(&mut t, 50, "2026-12-29T09:00:00Z");
        let next = toward(&t, "user:sam", Every::Week, at("2026-12-29T10:00:00Z"));
        assert_eq!(next.0, 50);
        t = before;
        // An older halOS drops the half hours. The whole days still count.
        let e = t.by.get_mut("user:sam").unwrap();
        e.halves.clear();
        assert_eq!(e.since(at("2026-12-21T00:00:00Z")).0, 104);
        assert_eq!(e.since(at("2026-12-21T05:00:00Z")).0, 59);
        ask(&mut t, 1, "2027-01-20T00:00:00Z");
        assert_eq!(t.by["user:sam"].halves.len(), 1, "old ones go");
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
        assert_eq!(toward(&t, "user:sam", Every::Day, now), (11, next_year));
        assert_eq!(toward(&t, "user:sam", Every::Month, now), (22, next_year));
        assert_eq!(toward(&t, "user:sam", Every::Total, now), (33, None));
        assert_eq!(toward(&t, "user:max", Every::Total, now), (0, None));
    }
}
