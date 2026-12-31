//! What halOS remembers of each model, as the web service uses it: the settings a model comes back
//! with, what it last worked with, setups saved under a name, and what starts instead when a start
//! doesn't work.

use std::sync::Arc;

use anyhow::{Result, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use halos::adapters::{self, Adapter};
use halos::config::Choice;
use halos::engine::{Engine, Kind, Model};
use halos::fallback::{self, Step};
use halos::remember::{self, LONGEST_NAME, MOST_SAVES, Remembered, Report, Save, Setup};
use halos::system::random_hex;
use halos::unit;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, now, refuse};
use crate::auth::Admin;
use crate::engines::{Op, WebConfig};
use crate::{
    Body, Shared, accept, engines, installed, models, newer, selftest, switch, tune, updates,
};

/// What is tried when a start doesn't work.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fallback {
    /// Nothing: whoever started it decides what happens then.
    Off,
    /// Only the same model, the way it last worked: whoever started it goes on from there.
    Own,
    /// That, and then the model that worked before.
    Full,
}

/// Changes what is remembered, with what an older halOS noted taken over first.
pub fn change<T>(app: &App, f: impl FnOnce(&mut Remembered) -> T) -> Result<T> {
    let conf = app.config()?;
    let known = app.web(|w| {
        w.known_models
            .iter()
            .map(|(k, v)| (k.clone(), v.choice().clone()))
            .collect::<Vec<_>>()
    });
    remember::change(&app.env.secure, |r| {
        if let Ok(known) = known {
            r.adopt(known);
        }
        r.sync(&conf, now());
        f(r)
    })
}

/// What is remembered, to read. A file that can't be read counts as nothing, and says so in the log.
pub fn read(app: &App) -> Remembered {
    change(app, |r| r.clone()).unwrap_or_else(|e| {
        eprintln!("halosd: {e:#}");
        Remembered::default()
    })
}

fn note(app: &App, f: impl FnOnce(&mut Remembered)) {
    if let Err(e) = change(app, f) {
        eprintln!("halosd: {e:#}");
    }
}

/// Keeps the settings of the model an engine is set to, before the engine is set to another. A
/// choice the self-test made for a moment isn't anybody's settings.
pub fn keep(app: &App, engine: &str, was: &Choice) {
    if was.model.is_some() && !selftest::sets(app, engine, was) && !tune::sets(app, engine, was) {
        note(app, |r| r.stash(engine, was));
    }
}

/// The settings a person gets when they pick `m` for an engine that is set to `current`: the ones
/// the model had, else the recommended ones.
pub fn picked(app: &App, e: &Engine, m: &Model, current: &Choice) -> Result<Choice> {
    let conf = app.config()?;
    if let Some(c) = read(app).settings(&conf, &e.id, &m.id) {
        let mut c = remember::still_good(e, c);
        c.npu_models
            .retain(|id| e.npu_model(id).is_ok_and(|n| models::installed(app, e, n)));
        if unit::variables(e, Some(m), &c, "", app.memory_gib()).is_ok() {
            return Ok(c);
        }
    }
    Ok(engines::fresh_choice(app, e, m, current.npu_models.clone()))
}

/// Notes that the engine runs what it is set to.
pub fn worked(app: &App, e: &Engine, version: &str) {
    let (Ok(conf), Ok(all)) = (app.config(), adapters::load(&app.env.secure)) else {
        return;
    };
    let setup = fallback::current(&conf, &all, &e.id);
    note(app, |r| {
        r.worked(&setup, version, now());
        // It starts after all, so what was said about it no longer holds.
        r.report
            .take_if(|report| report.no_longer_holds(&setup, version));
    });
}

/// A model that a request asked for didn't start, and the one before runs again: says so.
pub fn the_one_before_runs(app: &App, engine: &str, model: &str) {
    let (Ok(conf), Ok(all)) = (app.config(), adapters::load(&app.env.secure)) else {
        return;
    };
    let Some(active) = &conf.active else { return };
    let runs = fallback::current(&conf, &all, active);
    note(app, |r| {
        if let Some(report) = &mut r.report
            && report.running.is_none()
            && report.failed.engine == engine
            && report.failed.choice.model.as_deref() == Some(model)
        {
            report.running = Some(runs);
        }
    });
}

/// Before halOS itself sets `engine` up with `runs`: settings somebody chose for that model, and
/// that would be lost by it, are saved under Setups.
pub fn set_aside(app: &App, engine: &str, runs: &Choice) {
    let (Ok(conf), Ok(id)) = (app.config(), random_hex(6)) else {
        return;
    };
    note(app, |r| {
        r.set_aside(&conf, engine, runs, id, now());
    });
}

/// What `engine` is set to now didn't start.
pub fn did_not_start(app: &App, engine: &str) {
    let Some(c) = app.config().ok().and_then(|mut c| c.engines.remove(engine)) else {
        return;
    };
    // The self-test's own choices are nobody's settings.
    if !selftest::sets(app, engine, &c) && !tune::sets(app, engine, &c) {
        note(app, |r| r.did_not_start(engine, &c));
    }
}

/// Somebody chose what runs: what halOS said about an earlier start is old news.
pub fn dismiss(app: &App) {
    note(app, |r| r.report = None);
}

/// What halOS said about a start of `engine` that didn't work is old news.
pub fn forget_report(app: &App, engine: &str) {
    note(app, |r| {
        r.report.take_if(|report| report.failed.engine == engine);
    });
}

// ---- When a start doesn't work ----------------------------------------------------------------------

/// What to try if a start doesn't work, worked out before it begins.
pub struct Plan {
    tried: Setup,
    steps: Vec<Step>,
    /// The earlier engine version the model worked with, if this one can go back to it.
    back_to: Option<String>,
    /// Whether another version of the model or the engine may be taken for this start. Not for one
    /// that an app's request caused.
    files: bool,
}

impl Plan {
    /// Whether there is anything to try.
    pub fn any(&self) -> bool {
        !self.steps.is_empty()
    }
}

/// None: nothing is tried. `was_up` says whether an engine ran, or had failed, when this start was
/// asked for: one that somebody stopped on purpose isn't replaced by another model.
pub fn plan(app: &App, id: &str, fallback: Fallback, was_up: bool) -> Option<Plan> {
    if fallback == Fallback::Off || selftest::runs(app) {
        return None;
    }
    let e = app.engine(id).ok()?;
    let conf = app.config().ok()?;
    let all = adapters::load(&app.env.secure).ok()?;
    let tried = fallback::current(&conf, &all, id);
    let model = tried.choice.model.clone()?;
    let r = read(app);
    let files = fallback != Fallback::Own;
    let back_to = fallback::back_to(&r, id, &model, &e.version)
        .filter(|v| files && updates::previous_is(app, id, v));
    let old = back_to
        .as_ref()
        .and_then(|_| updates::previous_engine(app, id));
    let other_files = files && (back_to.is_some() || newer::can_take_back(app, &e, &model));
    let mut steps = fallback::plan(&r, &tried, &e.version, other_files, |s| {
        match &old {
            // The same model is started with the version before.
            Some(old) if s.engine == id && s.choice.model == tried.choice.model => {
                usable(app, old, s)
            }
            _ => app.engine(&s.engine).is_ok_and(|e| usable(app, &e, s)),
        }
    });
    if fallback == Fallback::Own {
        steps = fallback::settings_only(steps, &tried);
    } else {
        steps.retain(|s| s.own || was_up);
    }
    Some(Plan {
        tried,
        steps,
        back_to,
        files,
    })
}

/// Whether a setup can be started now, without downloading anything.
fn usable(app: &App, e: &Engine, s: &Setup) -> bool {
    // What an admin uninstalled doesn't come back by itself.
    if installed::uninstalled(app, &e.id) {
        return false;
    }
    let Ok(Some(m)) = unit::chosen_model(e, &s.choice) else {
        return false;
    };
    let Ok(npu) = e.npu_files_for(&s.choice.npu_models) else {
        return false;
    };
    std::iter::once(m)
        .chain(npu)
        .all(|m| models::installed(app, e, m))
        && accept::check(app, m).is_ok()
        && engines::has_image(app, e)
        && unit::variables(e, Some(m), &s.choice, "", app.memory_gib()).is_ok()
}

fn names(app: &App, s: &Setup) -> (String, String) {
    let e = app.engine(&s.engine).ok();
    let model = s.choice.model.clone().unwrap_or_default();
    let name = e
        .as_ref()
        .and_then(|e| e.any_model(&model).ok())
        .map_or(model, |m| m.name.clone());
    (e.map_or_else(|| s.engine.clone(), |e| e.name.clone()), name)
}

/// After a start didn't work: tries what the plan says, one after the other. It runs as part of the
/// same start, so that whoever waits for it sees one start. Ok: something runs.
pub fn recover(app: &Shared, op: &Op, plan: Plan, why: anyhow::Error) -> Result<()> {
    let Plan {
        tried,
        steps,
        back_to,
        files,
    } = plan;
    let (_, name) = names(app, &tried);
    eprintln!("halosd: {name} didn't start: {why:#}");
    // Its settings stay with it, whatever runs next. A request chose none of its own.
    if files {
        keep(app, &tried.engine, &tried.choice);
    }
    crate::app::logged("stopping the engine", engines::stop_container(app));
    let mut report = Report {
        at: now(),
        failed: tried.clone(),
        why: crate::app::sentence(&why),
        running: None,
        went_back_to: None,
    };
    let count = steps.len();
    let mut only_update = false;
    for (n, step) in steps.into_iter().enumerate() {
        if op.was_cancelled() {
            break;
        }
        let engine = step.setup.engine.clone();
        let other = if step.own {
            "the way it last worked".to_owned()
        } else {
            names(app, &step.setup).1
        };
        op.tries(
            &engine,
            format!("{name} didn't start. halOS is trying {other} now."),
        );
        // What the step's engine is set to now stays with that model.
        let current = app
            .config()
            .ok()
            .and_then(|c| c.engines.get(&engine).cloned());
        if let Some(c) = current.filter(|_| files) {
            keep(app, &engine, &c);
        }
        if !step.own {
            set_aside(app, &engine, &step.setup.choice);
        }
        // Noted before it is tried: a machine that is turned off meanwhile still knows.
        note(app, |r| {
            r.report = Some(Report {
                running: Some(step.setup.clone()),
                ..report.clone()
            });
        });

        // Other files for the same model: the update or the engine version before.
        let mut swapped = None;
        let mut taken_back = false;
        // No version is removed from the drive while another one is being tried.
        let _changing = back_to.as_ref().map(|_| installed::changing(app));
        if step.own && files {
            if let Ok(e) = app.engine(&tried.engine) {
                match newer::take_back(app, &e, &report.why) {
                    Ok(done) => taken_back = done,
                    Err(e) => eprintln!("halosd: going back after an update: {e:#}"),
                }
            }
            if let Some(version) = &back_to {
                match updates::try_previous(app, &tried.engine) {
                    Ok(s) => swapped = Some((s, version.clone())),
                    Err(e) => eprintln!("halosd: {e:#}"),
                }
            }
        }
        let undo = crate::adapters::change_all(app, |all| {
            Ok(app.change_config(|c| fallback::apply(c, all, &step.setup))?)
        });
        let started = match &undo {
            Ok(_) => engines::start(app, &engine, op, n + 1 < count),
            Err(f) => Err(anyhow::anyhow!("{}", f.1)),
        };
        if started.is_ok() && !op.was_cancelled() {
            if let Some((s, version)) = swapped {
                updates::keep_previous(app, &tried.engine, s);
                report.went_back_to = Some(version);
            }
            // Only the files of an update were taken back: the bell says that already.
            only_update = taken_back && report.went_back_to.is_none() && step.setup == tried;
            report.running = Some(step.setup);
            break;
        }
        if let Err(e) = started {
            eprintln!("halosd: {engine}: {e:#}");
        }
        crate::app::logged("stopping the engine", engines::stop_container(app));
        if let Ok(undo) = undo {
            let back = crate::adapters::change_all(app, |all| {
                Ok(app.change_config(|c| fallback::undo(c, all, undo))?)
            });
            if let Err(f) = back {
                eprintln!("halosd: {}", f.1);
            }
        }
        if let Some((s, _)) = swapped {
            updates::undo_previous(app, &tried.engine, s);
        }
    }
    // Stopped, or something else was asked for: there is nothing to tell.
    if op.was_cancelled() {
        dismiss(app);
        return Err(why);
    }
    if report
        .running
        .as_ref()
        .is_some_and(|s| s.key() != tried.key())
    {
        switch::hold_off(app, &tried);
    }
    let ran = report.running.is_some();
    note(app, |r| r.report = (!only_update).then_some(report));
    if ran { Ok(()) } else { Err(why) }
}

// ---- What the pages show ----------------------------------------------------------------------------

/// A setting's value as the page words it. None: the recommended one.
fn worded(e: &Engine, env: &str, v: Option<&String>) -> String {
    let Some(v) = v else {
        return "recommended".into();
    };
    let Ok(s) = e.setting(env) else {
        return v.clone();
    };
    match s.kind {
        Kind::Bool if v == "1" || v == "on" => "on".into(),
        Kind::Bool if v == "0" || v == "off" => "off".into(),
        Kind::Choice => s
            .choices
            .iter()
            .position(|c| c == v)
            .and_then(|i| s.labels.get(i))
            .unwrap_or(v)
            .clone(),
        _ => s
            .presets
            .iter()
            .find(|p| p.value == *v)
            .map_or_else(|| numbered(v), |p| p.label.clone()),
    }
}

/// A large number as the rest of the page writes it.
fn numbered(v: &str) -> String {
    if v.len() >= 4 && v.bytes().all(|b| b.is_ascii_digit()) {
        engines::with_commas(v)
    } else {
        v.to_owned()
    }
}

/// How the settings that failed differ from the ones that worked: what, then, and before.
fn changes(e: &Engine, all: &[Adapter], failed: &Setup, worked: &remember::Worked) -> Vec<Value> {
    let (a, b) = (&failed.choice, &worked.choice);
    let mut out = Vec::new();
    let mut add = |label: String, tried: String, worked: String| {
        if tried != worked {
            out.push(json!({ "label": label, "tried": tried, "worked": worked }));
        }
    };
    let keys: std::collections::BTreeSet<&String> =
        a.settings.keys().chain(b.settings.keys()).collect();
    for k in keys {
        let label = e.setting(k).map_or_else(|_| k.clone(), |s| s.label.clone());
        add(
            label,
            worded(e, k, a.settings.get(k)),
            worded(e, k, b.settings.get(k)),
        );
    }
    let keys: std::collections::BTreeSet<&String> = a.extra.keys().chain(b.extra.keys()).collect();
    for k in keys {
        let said = |c: &Choice| c.extra.get(k).cloned().unwrap_or_else(|| "not set".into());
        add(k.clone(), said(a), said(b));
    }
    let npu = |c: &Choice| {
        if c.npu_models.is_empty() {
            "off".to_owned()
        } else {
            c.npu_models.join(", ")
        }
    };
    add("Models on the NPU".into(), npu(a), npu(b));
    if let (Some(a), Some(b)) = (&failed.adapters, &worked.adapters) {
        let said = |on: &std::collections::BTreeMap<String, f64>| {
            let each: Vec<String> = on
                .iter()
                .map(|(id, strength)| {
                    let name = all.iter().find(|a| a.id == *id).map_or(id, |a| &a.name);
                    format!("{name} at {strength}")
                })
                .collect();
            if each.is_empty() {
                "none".to_owned()
            } else {
                each.join(", ")
            }
        };
        add("Adapters".into(), said(a), said(b));
    }
    out
}

/// The last start that didn't work, and what halOS did. Null: nothing to tell.
pub fn failed_start(app: &App) -> Value {
    let r = read(app);
    let Some(report) = &r.report else {
        return Value::Null;
    };
    let Report {
        at,
        failed,
        why,
        running,
        went_back_to,
    } = report;
    let e = app.engine(&failed.engine).ok();
    let (engine_name, model_name) = names(app, failed);
    let outcome = match running {
        None => "nothing",
        Some(s) if s.key() == failed.key() => "same_model",
        Some(_) => "model_before",
    };
    let worked = failed
        .choice
        .model
        .as_deref()
        .and_then(|m| r.of(&failed.engine, m))
        .and_then(|m| m.worked.as_ref());
    let all = adapters::load(&app.env.secure).unwrap_or_default();
    let differs = e
        .as_ref()
        .zip(worked)
        .map_or_else(Vec::new, |(e, w)| changes(e, &all, failed, w));
    json!({
        "at": at,
        "engine": failed.engine,
        "engine_name": engine_name,
        "model": failed.choice.model,
        "model_name": model_name,
        "why": why,
        "outcome": outcome,
        "running": running.as_ref().map(|s| {
            let (engine_name, model_name) = names(app, s);
            json!({ "engine": s.engine, "engine_name": engine_name, "model": s.choice.model, "model_name": model_name })
        }),
        "changes": differs,
        "went_back_to": went_back_to,
    })
}

/// A model's last working setup and its saved ones, for its engine's page.
pub fn remembered(app: &App, e: &Engine, m: Option<&Model>) -> Value {
    let r = read(app);
    let memory = m.and_then(|m| r.of(&e.id, &m.id));
    let fits = |c: &Choice| {
        let c = remember::still_good(e, c.clone());
        m.map(|m| crate::estimate::verdict(e, m, &c, app.memory_gib()))
    };
    json!({
        "worked": memory.and_then(|x| x.worked.as_ref()).map(|w| json!({
            "config": engines::web_config(e, &remember::still_good(e, w.choice.clone())),
            "engine_version": w.engine_version,
            "at": w.at,
        })),
        "saves": memory.map_or_else(Vec::new, |x| x.saves.iter().map(|s| json!({
            "id": s.id,
            "name": s.name,
            "config": engines::web_config(e, &remember::still_good(e, s.choice.clone())),
            "verdict": fits(&s.choice),
            "at": s.at,
            "by_halos": s.by_halos,
        })).collect()),
    })
}

/// The recommended settings of the chosen model, as the page's form has them.
pub fn recommended(app: &App, e: &Engine, m: &Model, c: &Choice) -> WebConfig {
    let fresh = engines::fresh_choice(app, e, m, c.npu_models.clone());
    engines::web_config(e, &fresh)
}

// ---- Routes --------------------------------------------------------------------------------------------

type Json_ = Answer<Json<Value>>;

#[derive(Deserialize)]
pub struct Named {
    name: String,
    config: WebConfig,
}

/// Saves the settings in the page's form under a name, for the model they are for.
pub async fn save(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
    Body(b): Body<Named>,
) -> Json_ {
    blocking(move || {
        let e: Arc<Engine> = app.engine(&id).map_err(bad)?;
        let choice = engines::choice(&e, b.config).map_err(bad)?;
        let name = b.name.trim().to_owned();
        check_name(&name).map_err(bad)?;
        let Some(model) = choice.model.clone() else {
            return refuse(StatusCode::BAD_REQUEST, "Choose a model first.");
        };
        let new = Save {
            id: random_hex(6)?,
            name,
            choice,
            at: now(),
            by_halos: false,
        };
        let full = change(&app, |r| {
            let saves = &mut r.entry(&e.id, &model).saves;
            let same = saves
                .iter()
                .position(|s| remember::same_name(&s.name, &new.name));
            match same {
                Some(at) => saves[at] = new,
                None if saves.iter().filter(|s| !s.by_halos).count() >= MOST_SAVES => return true,
                None => saves.push(new),
            }
            false
        })?;
        if full {
            return refuse(
                StatusCode::CONFLICT,
                format!("A model holds {MOST_SAVES} saved setups. Delete one first."),
            );
        }
        Ok(Json(json!({})))
    })
    .await
}

fn check_name(name: &str) -> Result<()> {
    ensure!(!name.is_empty(), "give it a name");
    ensure!(
        name.chars().count() <= LONGEST_NAME,
        "that name is too long"
    );
    ensure!(
        !name.chars().any(char::is_control),
        "that name has a character halOS can't keep"
    );
    Ok(())
}

pub async fn forget(
    State(app): State<Shared>,
    _: Admin,
    UrlPath((id, save)): UrlPath<(String, String)>,
) -> Json_ {
    blocking(move || {
        let found = change(&app, |r| {
            let mine = r
                .models
                .iter_mut()
                .filter(|(k, _)| k.split_once('/').is_some_and(|(e, _)| e == id));
            let mut found = false;
            for (_, m) in mine {
                let before = m.saves.len();
                m.saves.retain(|s| s.id != save);
                found |= m.saves.len() < before;
            }
            found
        })?;
        if !found {
            return refuse(StatusCode::NOT_FOUND, "That saved setup is gone already.");
        }
        Ok(Json(json!({})))
    })
    .await
}

/// Starts what didn't work once more: the model with those settings and adapters.
pub async fn retry(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || {
        let Some(report) = read(&app).report else {
            return refuse(StatusCode::NOT_FOUND, "There is nothing to try again.");
        };
        let failed = report.failed;
        let e = app.engine(&failed.engine).map_err(bad)?;
        let m = unit::chosen_model(&e, &failed.choice).map_err(bad)?;
        engines::must_be_here(&app, &e, &failed.choice)?;
        if let Some(m) = m {
            accept::check(&app, m)?;
        }
        let current = app.config()?.engines.get(&e.id).cloned();
        if let Some(c) = current {
            keep(&app, &e.id, &c);
        }
        if let (Some(model), Some(on)) = (&failed.choice.model, &failed.adapters) {
            crate::adapters::change_all(&app, |all| {
                adapters::set_strengths(all, model, on);
                Ok(())
            })?;
        }
        app.change_config(|c| c.engines.insert(e.id.clone(), failed.choice.clone()))?;
        dismiss(&app);
        engines::launch(&app, &e.id)?;
        Ok(Json(json!({})))
    })
    .await
}

pub async fn seen(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || {
        change(&app, |r| r.report = None)?;
        Ok(Json(json!({})))
    })
    .await
}
