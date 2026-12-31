//! "Tune for me": tries a few speed settings of the running model on this machine, and keeps the
//! fastest that fits.
//!
//! Only settings that change speed are tried, never how long a conversation can be or how good the
//! answers are. The model is restarted for each try. What the person had is written down before the
//! first change, so that a test cut off by a power cut is put right, and halOS never takes a try
//! for something the person chose.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::config::Choice;
use halos::engine::{Engine, Format, Kind, Model};
use halos::remember::Save;
use halos::system::{self, random_hex};
use halos::unit;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, now, refuse, sentence};
use crate::auth::Admin;
use crate::measure::{self, Measured, Stopped};
use crate::recall::Fallback;
use crate::{Shared, engines, idle, recall};

/// The question that times are given for: what the model reads and what it writes.
const READS: f64 = 4000.0;
const WRITES: f64 = 500.0;
/// A try has to be this much faster to be kept: two runs of the same settings differ a little.
const GAIN: f64 = 0.05;
/// The longest a start is waited for.
const LONGEST_START: u64 = 20 * 60;
/// The name the person's own settings are saved under.
const BEFORE: &str = "Before tuning";

/// One setting and the values worth trying, by engine.
const KNOBS: [(&str, &str, &[&str]); 5] = [
    ("llama", "LLAMA_ARG_UBATCH", &["1024", "2048"]),
    ("llama", "LLAMA_ARG_SPEC_TYPE", &["draft-mtp", "none"]),
    ("llama", "LLAMA_ARG_SPEC_DRAFT_N_MAX", &["2", "4", "8"]),
    ("halogen", "HALOGEN_DRAFTER_DEFAULT", &["on", "off"]),
    ("halogen", "HALOGEN_MAX_TOK", &["32768"]),
];

#[derive(Default)]
pub struct Tune {
    now: Mutex<Option<Progress>>,
    cancel: AtomicBool,
    error: Mutex<String>,
}

#[derive(Debug, Clone, Serialize)]
struct Progress {
    engine: String,
    model: String,
    /// What it does now.
    step: String,
    /// The try under way, from 1, and how many there are at most.
    at: usize,
    of: usize,
    seconds_left: u64,
    rows: Vec<Row>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Start,
    Testing,
    Kept,
    NoGain,
    Slower,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Row {
    label: String,
    /// For the typical question. None: it isn't known.
    seconds: Option<f64>,
    outcome: Outcome,
}

/// What the last tuning found.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Found {
    at: u64,
    engine: String,
    model: String,
    before: Choice,
    after: Choice,
    rows: Vec<Row>,
    /// Why not everything was tried. Empty: it was.
    stopped: String,
}

/// Written before something is changed.
#[derive(Debug, Serialize, Deserialize)]
struct Note {
    engine: String,
    before: Choice,
    /// What tuning put in the place of `before`.
    set: Choice,
}

fn note_file(app: &App) -> PathBuf {
    app.env.secure.join("tune.json")
}

fn found_file(app: &App) -> PathBuf {
    app.env.secure.join("tune-result.json")
}

fn save<T: Serialize>(path: PathBuf, value: &T) -> Result<()> {
    system::write_file(&path, &serde_json::to_vec(value)?, 0o600)
}

fn load<T: for<'de> Deserialize<'de>>(path: PathBuf) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub fn runs(app: &App) -> bool {
    lock(&app.tune.now).is_some()
}

/// Whether the engine is set to something tuning is only trying.
pub fn holds_the_engine(app: &App) -> bool {
    note_file(app).exists()
}

/// Whether `choice` is what tuning put there for a moment.
pub fn sets(app: &App, engine: &str, choice: &Choice) -> bool {
    load::<Note>(note_file(app)).is_some_and(|n| n.engine == engine && n.set == *choice)
}

/// Seconds for the typical question. Less is faster.
fn seconds(m: &Measured) -> f64 {
    READS / m.read_tps + WRITES / m.write_tps
}

fn faster(new: f64, than: f64) -> bool {
    new < than * (1.0 - GAIN)
}

/// The value a setting has when the engine starts with `c`. Empty: the engine's own.
fn value(app: &App, e: &Engine, m: &Model, c: &Choice, env: &str) -> String {
    c.settings
        .get(env)
        .cloned()
        .or_else(|| m.defaults_for(app.memory_gib()).remove(env))
        .or_else(|| m.env.get(env).cloned())
        .or_else(|| {
            let s = e.setting(env).ok()?;
            s.start.clone().or_else(|| s.default.clone())
        })
        .unwrap_or_default()
}

/// Whether the model has a small helper model that guesses ahead.
fn has_helper(app: &App, m: &Model) -> bool {
    let mut all = m.env.clone();
    all.extend(m.defaults_for(app.memory_gib()));
    all.get("LLAMA_ARG_SPEC_TYPE")
        .is_some_and(|v| v.starts_with("draft-mtp"))
}

/// The settings worth trying for this model, as (setting, value). Which of them are tried depends
/// on what the ones before them found.
fn candidates(app: &App, e: &Engine, m: &Model) -> Vec<(&'static str, &'static str)> {
    let native = m.format == Format::Native;
    KNOBS
        .iter()
        .filter(|(id, env, _)| *id == e.id && native && e.setting(env).is_ok())
        // Without a helper model, asking for one keeps the model from starting.
        .filter(|(_, env, _)| !env.starts_with("LLAMA_ARG_SPEC_") || has_helper(app, m))
        .flat_map(|(_, env, values)| values.iter().map(|v| (*env, *v)))
        .collect()
}

/// `best` with one setting changed. None: there is nothing to try, or it wouldn't fit.
fn trial(app: &App, e: &Engine, m: &Model, best: &Choice, env: &str, v: &str) -> Option<Choice> {
    let now = value(app, e, m, best, env);
    let is_switch = e.setting(env).is_ok_and(|s| s.kind == Kind::Bool);
    // A switch that was never set is as the engine has it, which for these is on.
    let now = match now.as_str() {
        "" | "1" if is_switch => "on",
        "0" if is_switch => "off",
        other => other,
    };
    if now == v {
        return None;
    }
    // Words guessed ahead mean nothing without a helper that guesses.
    if env == "LLAMA_ARG_SPEC_DRAFT_N_MAX"
        && !value(app, e, m, best, "LLAMA_ARG_SPEC_TYPE").starts_with("draft-mtp")
    {
        return None;
    }
    let mut c = best.clone();
    c.settings.insert(env.into(), v.into());
    unit::variables(e, Some(m), &c, "", app.memory_gib()).ok()?;
    let fits = |c: &Choice| crate::estimate::verdict(e, m, c, app.memory_gib());
    match fits(&c).as_str() {
        "too_big" => None,
        "tight" if fits(best) == "fits" => None,
        _ => Some(c),
    }
}

/// How many tries there are from these settings, about: what one finds can add or leave out another.
fn tries(app: &App, e: &Engine, m: &Model, c: &Choice) -> usize {
    candidates(app, e, m)
        .iter()
        .filter(|(env, v)| trial(app, e, m, c, env, v).is_some())
        .count()
}

/// A setting and its value in the page's words.
fn worded(e: &Engine, env: &str, v: &str) -> String {
    let Ok(s) = e.setting(env) else {
        return format!("{env}: {v}");
    };
    let said = match s.kind {
        Kind::Choice => s
            .choices
            .iter()
            .position(|c| c == v)
            .and_then(|i| s.labels.get(i))
            .map_or(v, String::as_str)
            .to_lowercase(),
        _ => s
            .presets
            .iter()
            .find(|p| p.value == v)
            .map_or_else(|| v.to_owned(), |p| p.label.clone()),
    };
    format!("{}: {said}", s.label)
}

/// Waits for a start to end.
fn ready(app: &App, e: &Engine) -> Result<bool> {
    let end = Instant::now() + Duration::from_secs(LONGEST_START.min(e.health.timeout_s + 120));
    while Instant::now() < end && !app.tune.cancel.load(Ordering::Relaxed) {
        match engines::summary(app, e).state {
            "running" => return Ok(true),
            "failed" => return Ok(false),
            "stopped" | "not_set_up" => return Err(anyhow!("somebody stopped the model")),
            _ => std::thread::sleep(Duration::from_millis(300)),
        }
    }
    Ok(false)
}

/// Whether the engine is still as tuning left it: nobody changed or stopped it meanwhile.
fn ours(app: &App, engine: &str, left: &Choice) -> bool {
    app.config()
        .is_ok_and(|c| c.active.as_deref() == Some(engine) && c.engines.get(engine) == Some(left))
}

/// Sets the engine to `c` and starts it.
fn start_with(app: &Shared, engine: &str, c: &Choice) -> Result<()> {
    app.change_config(|conf| conf.engines.insert(engine.into(), c.clone()))?;
    engines::begin_with(app, engine, Fallback::Off).map_err(|e| anyhow!(e.1))?;
    Ok(())
}

/// Keeps the person's settings under Setups, in the place of what was saved by an earlier tuning.
fn save_before(app: &App, engine: &str, model: &str, c: &Choice) -> Result<()> {
    let new = Save {
        id: random_hex(6)?,
        name: BEFORE.into(),
        choice: c.clone(),
        at: now(),
        by_halos: true,
    };
    recall::change(app, |r| {
        let saves = &mut r.entry(engine, model).saves;
        saves.retain(|s| !(s.by_halos && s.name == BEFORE));
        saves.push(new);
    })
}

struct Run<'a> {
    app: &'a Shared,
    engine: std::sync::Arc<Engine>,
    before: Choice,
    /// What the engine was last set to by this.
    set: Choice,
}

impl Run<'_> {
    fn note(&self, f: impl FnOnce(&mut Progress)) {
        if let Some(p) = lock(&self.app.tune.now).as_mut() {
            f(p);
        }
    }

    fn cancelled(&self) -> bool {
        self.app.tune.cancel.load(Ordering::Relaxed)
    }

    /// Starts `c` and measures it. None: it didn't start.
    fn measure(&mut self, c: &Choice) -> Result<Option<Measured>, Stopped> {
        let id = self.engine.id.clone();
        if !ours(self.app, &id, &self.set) {
            return Err(anyhow!("the model or its settings were changed").into());
        }
        save(
            note_file(self.app),
            &Note {
                engine: id.clone(),
                before: self.before.clone(),
                set: c.clone(),
            },
        )?;
        self.set = c.clone();
        start_with(self.app, &id, c)?;
        if !ready(self.app, &self.engine)? {
            return Ok(None);
        }
        measure::quick(self.app, &self.app.tune.cancel).map(Some)
    }

    /// Leaves the engine with `c`, running. False: it didn't start with it, or was changed.
    fn leave(&mut self, c: &Choice) -> Result<bool> {
        let id = self.engine.id.clone();
        if !ours(self.app, &id, &self.set) {
            return Ok(false);
        }
        let up = engines::running(self.app).is_some();
        if *c != self.set || !up {
            save(
                note_file(self.app),
                &Note {
                    engine: id.clone(),
                    before: self.before.clone(),
                    set: c.clone(),
                },
            )?;
            self.set = c.clone();
            start_with(self.app, &id, c)?;
            // Waited for even after "Stop": that is what stops the tries, not this.
            self.app.tune.cancel.store(false, Ordering::Relaxed);
            if !ready(self.app, &self.engine)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// How long one try takes: the model loads, and is measured.
fn each_seconds(app: &App, model: &str) -> u64 {
    let load = app
        .web(|w| w.load_seconds.get(model).copied())
        .ok()
        .flatten();
    load.unwrap_or(120) + 45
}

fn run(app: &Shared, engine: &str, model: &str) -> Result<()> {
    let e = app.engine(engine)?;
    let m = e.model(model)?;
    let before = app
        .config()?
        .engines
        .get(engine)
        .cloned()
        .unwrap_or_default();
    let list = candidates(app, &e, m);
    let each = each_seconds(app, model);
    let of = tries(app, &e, m, &before);
    let mut r = Run {
        app,
        engine: e.clone(),
        before: before.clone(),
        set: before.clone(),
    };
    r.note(|p| {
        p.of = of + 1;
        p.seconds_left = each * of as u64 + 60;
        p.step = "Measuring your settings".into();
        p.rows = vec![Row {
            label: "Your settings".into(),
            seconds: None,
            outcome: Outcome::Testing,
        }];
    });
    // Gone before the first measurement, so that every one runs alike.
    crate::second::release(app);
    let first = match measure::quick(app, &app.tune.cancel) {
        Ok(m) => m,
        Err(Stopped::Cancelled) => return Ok(()),
        Err(Stopped::Busy) => {
            return Err(anyhow!(
                "somebody is using the model. Try again when it is free"
            ));
        }
        Err(Stopped::Failed(e)) => return Err(e),
    };
    save_before(app, engine, model, &before)?;
    let start = seconds(&first);
    r.note(|p| {
        p.rows[0] = Row {
            label: "Your settings".into(),
            seconds: Some(start),
            outcome: Outcome::Start,
        }
    });

    let (mut best, mut best_s) = (before.clone(), start);
    let mut stopped = String::new();
    let mut tried = vec![before.clone()];
    for (env, v) in list {
        if r.cancelled() {
            break;
        }
        // Settings that were measured already aren't measured again.
        let Some(c) = trial(app, &e, m, &best, env, v).filter(|c| !tried.contains(c)) else {
            continue;
        };
        tried.push(c.clone());
        let label = worded(&e, env, v);
        r.note(|p| {
            p.at = p.rows.len() + 1;
            p.of = p.of.max(p.at);
            p.seconds_left = each * (p.of - p.at + 1) as u64;
            p.step = format!("Trying {label}");
            p.rows.push(Row {
                label: label.clone(),
                seconds: None,
                outcome: Outcome::Testing,
            });
        });
        let (took, outcome) = match r.measure(&c) {
            Ok(Some(found)) => {
                let s = seconds(&found);
                let outcome = if faster(s, best_s) {
                    (best, best_s) = (c, s);
                    Outcome::Kept
                } else if faster(best_s, s) {
                    Outcome::Slower
                } else {
                    Outcome::NoGain
                };
                (Some(s), outcome)
            }
            Ok(None) if !r.cancelled() => (None, Outcome::Failed),
            Err(Stopped::Failed(e)) => {
                eprintln!("halosd: tuning: {e:#}");
                stopped = sentence(&e);
                r.note(|p| drop(p.rows.pop()));
                break;
            }
            Err(Stopped::Busy) => {
                stopped = "Somebody used the model, so halOS stopped trying.".into();
                r.note(|p| drop(p.rows.pop()));
                break;
            }
            Ok(None) | Err(Stopped::Cancelled) => {
                r.note(|p| drop(p.rows.pop()));
                break;
            }
        };
        r.note(|p| {
            if let Some(row) = p.rows.last_mut() {
                row.seconds = took;
                row.outcome = outcome;
            }
        });
    }
    // "Stop" means: keep my settings.
    if r.cancelled() {
        best = before.clone();
        stopped = "You stopped it. Your settings are as they were.".into();
        app.tune.cancel.store(false, Ordering::Relaxed);
    }
    r.note(|p| p.step = "Starting the model".into());
    let mut after = best.clone();
    let mut left = r.leave(&best)?;
    if !left && best != before && ours(app, engine, &r.set) {
        stopped = "The fastest settings didn't start a second time, so yours are back.".into();
        after = before.clone();
        left = r.leave(&before)?;
    }
    if !ours(app, engine, &r.set) {
        // Somebody else decides now.
        return Err(anyhow!(
            "the model was stopped or changed meanwhile, so halOS stopped tuning"
        ));
    }
    if !left {
        stopped = "The model didn't start again. Start it on this page.".into();
    }
    let _ = fs::remove_file(note_file(app));
    if left && let Some(version) = engines::running_version(app, engine) {
        engines::remember(app, &e, &version);
    }
    let rows = lock(&app.tune.now)
        .as_ref()
        .map_or_else(Vec::new, |p| p.rows.clone());
    save(
        found_file(app),
        &Found {
            at: now(),
            engine: engine.into(),
            model: model.into(),
            before,
            after,
            rows,
            stopped,
        },
    )
}

/// After a start of halOS: a tuning that was cut off has left a try in place.
pub fn recover(app: &Shared) {
    if runs(app) || !app.env.open() {
        return;
    }
    let Some(note) = load::<Note>(note_file(app)) else {
        return;
    };
    println!("halosd: tuning was cut off; putting the settings back");
    let still = app
        .config()
        .is_ok_and(|c| c.engines.get(&note.engine) == Some(&note.set));
    if still {
        let active = app
            .config()
            .is_ok_and(|c| c.active.as_deref() == Some(&note.engine));
        let done = if active {
            start_with(app, &note.engine, &note.before)
        } else {
            app.change_config(|c| c.engines.insert(note.engine.clone(), note.before.clone()))
                .map(drop)
        };
        if let Err(e) = done {
            eprintln!("halosd: tuning: {e:#}");
            return;
        }
    }
    let _ = fs::remove_file(note_file(app));
}

/// What the engine's page shows: whether there is something to tune, what runs, what was found.
fn view(app: &App) -> Value {
    let running = engines::running(app).and_then(|(e, _)| {
        let id = app.config().ok()?.engines.get(&e.id)?.model.clone()?;
        let c = app.config().ok()?.engines.get(&e.id)?.clone();
        let tries = tries(app, &e, e.model(&id).ok()?, &c);
        (tries > 0).then(|| {
            json!({ "engine": e.id, "model": id,
                "minutes": (each_seconds(app, &id) * tries as u64).div_ceil(60) })
        })
    });
    // What was found for a model says nothing about another one the engine was set to since.
    let found = load::<Found>(found_file(app)).filter(|f| {
        app.config().is_ok_and(|c| {
            c.engines.get(&f.engine).and_then(|c| c.model.as_ref()) == Some(&f.model)
        })
    });
    let found = found.map(|f| {
        let in_use = app
            .config()
            .is_ok_and(|c| c.engines.get(&f.engine) == Some(&f.after));
        let start = f.rows.first().and_then(|r| r.seconds);
        let end = f
            .rows
            .iter()
            .rfind(|r| r.outcome == Outcome::Kept)
            .filter(|_| f.after != f.before)
            .and_then(|r| r.seconds)
            .or(start);
        json!({
            "at": f.at, "engine": f.engine, "model": f.model, "rows": f.rows,
            "stopped": f.stopped, "before_s": start, "after_s": end,
            "changed": f.after != f.before, "in_use": in_use,
        })
    });
    json!({
        "can": running,
        "running": *lock(&app.tune.now),
        "found": found,
        "error": *lock(&app.tune.error),
    })
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(view(&app)))).await
}

pub async fn start(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let Some((e, _)) = engines::running(&app) else {
            return refuse(
                StatusCode::CONFLICT,
                "No model is running. Start one first.",
            );
        };
        let model = app
            .config()?
            .engines
            .get(&e.id)
            .and_then(|c| c.model.clone())
            .filter(|id| {
                let c = app.config().ok().and_then(|mut c| c.engines.remove(&e.id));
                e.model(id)
                    .is_ok_and(|m| c.is_some_and(|c| tries(&app, &e, m, &c) > 0))
            });
        let Some(model) = model else {
            return refuse(
                StatusCode::CONFLICT,
                "This model has no speed settings to try.",
            );
        };
        if engines::makes_other(&app).is_some() {
            return refuse(
                StatusCode::CONFLICT,
                "Tuning is for models that write text.",
            );
        }
        if idle::in_use(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "The model is answering someone right now. Try again when it is free.",
            );
        }
        if holds_the_engine(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "halOS is still putting settings back. Try again in a moment.",
            );
        }
        let Some(claim) = measure::claim(&app) else {
            return refuse(
                StatusCode::CONFLICT,
                "A test or benchmark runs. Try again when it is done.",
            );
        };
        // The thread below lets go of it.
        std::mem::forget(claim);
        app.tune.cancel.store(false, Ordering::Relaxed);
        lock(&app.tune.error).clear();
        let _ = fs::remove_file(found_file(&app));
        *lock(&app.tune.now) = Some(Progress {
            engine: e.id.clone(),
            model: model.clone(),
            step: "Starting".into(),
            at: 1,
            of: 1,
            seconds_left: 0,
            rows: Vec::new(),
        });
        let engine = e.id.clone();
        std::thread::spawn(move || {
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run(&app, &engine, &model)
            }))
            .unwrap_or_else(|_| Err(anyhow!("something went wrong inside halOS")));
            if let Err(e) = done {
                eprintln!("halosd: tuning: {e:#}");
                *lock(&app.tune.error) = sentence(&e);
            }
            // Where it stopped halfway, the person's settings come back.
            *lock(&app.tune.now) = None;
            recover(&app);
            measure::release(&app);
        });
        Ok(Json(json!({})))
    })
    .await
}

pub async fn stop(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    if runs(&app) {
        app.tune.cancel.store(true, Ordering::Relaxed);
    }
    Ok(Json(json!({})))
}

/// Back to the settings from before the tuning.
pub async fn undo(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let Some(f) = load::<Found>(found_file(&app)).filter(|_| !runs(&app)) else {
            return refuse(StatusCode::CONFLICT, "There is nothing to go back to.");
        };
        let conf = app.config()?;
        if conf.engines.get(&f.engine) != Some(&f.after) {
            return refuse(
                StatusCode::CONFLICT,
                "The settings were changed since. Your old ones are under Setups.",
            );
        }
        app.change_config(|c| c.engines.insert(f.engine.clone(), f.before.clone()))?;
        if conf.active.as_deref() == Some(&f.engine) {
            engines::launch(&app, &f.engine)?;
        }
        let _ = fs::remove_file(found_file(&app));
        Ok(Json(json!({})))
    })
    .await
}

/// "Done": the result is put away.
pub async fn dismiss(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    let _ = fs::remove_file(found_file(&app));
    lock(&app.tune.error).clear();
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_gain_counts() {
        assert!(faster(9.0, 10.0));
        assert!(!faster(9.6, 10.0));
        assert!(!faster(11.0, 10.0));
    }

    #[test]
    fn every_knob_is_a_setting_of_its_engine_and_takes_its_values() {
        for (engine, env, values) in KNOBS {
            let path = format!("{}/../../engines/{engine}.json", env!("CARGO_MANIFEST_DIR"));
            let e: Engine = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            let s = e.setting(env).unwrap();
            for v in values {
                s.check_value(v).unwrap();
            }
        }
    }
}
