//! A second model that stays loaded beside the first (see halos::second). The first one comes
//! first: this one is stopped before the first one starts, and is started again once that one
//! answers and there is room for both.

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::config::Worked;
use halos::engine::{Engine, Model};
use halos::{second, unit};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, refuse};
use crate::auth::Admin;
use crate::usage::Named;
use crate::{Body, Shared, accept, bench, engines, estimate, machine, models, selftest, speed};

/// Memory left free beside the two models, in GiB, where the engine files don't ask for more.
const SPARE_GIB: f64 = 6.0;

#[derive(Default)]
pub struct Second {
    /// Held by whoever starts or stops its container.
    turn: Mutex<()>,
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    /// What the container was started for, and when.
    up: Option<(Worked, Instant)>,
    /// What apps may call it, once it answers.
    names: Vec<String>,
    state: &'static str,
    why: String,
    /// What didn't start: it isn't tried again until it is chosen again.
    failed: Option<Worked>,
}

/// The second model, when it answers.
pub struct Serving {
    pub engine: Arc<Engine>,
    pub model: Named,
    /// What the engine calls it.
    pub name: String,
}

/// The engine with the second one's port, for what asks its container.
fn placed(e: &Engine) -> Engine {
    let mut at = e.clone();
    at.port = second::PORT;
    at
}

/// Whether the second place can hold it: a model that chats, or one that makes or writes down
/// sound, where the engine can run it.
fn holds(app: &App, e: &Engine, m: &Model) -> bool {
    m.writes() || (m.makes_audio() && engines::can_make_audio(app, e))
}

fn chosen<'a>(app: &App, want: &Worked, e: &'a Engine) -> Option<&'a Model> {
    let m = e.model(want.choice.model.as_deref()?).ok()?;
    (models::installed(app, e, m) && holds(app, e, m)).then_some(m)
}

/// What a model takes with these settings, and what its engine wants left free, in GiB.
fn takes(app: &App, e: &Engine, m: &Model, choice: &halos::config::Choice) -> (f64, f64) {
    match estimate::need(e, m, choice, app.memory_gib()) {
        Some(n) => (n.used(), n.reserve()),
        // Nobody knows what it takes: its files, and a fifth more.
        None => (m.download_gib as f64 * 1.2 + 2.0, 0.0),
    }
}

/// The memory of the first model and of the second, and whether both fit.
fn room(app: &App, e: &Engine, m: &Model, choice: &halos::config::Choice) -> (f64, f64, bool) {
    let conf = app.config().unwrap_or_default();
    let first = conf.active.as_deref().and_then(|id| app.engine(id).ok());
    let (first, reserve) = first
        .as_ref()
        .and_then(|e| {
            let choice = conf.engines.get(&e.id)?;
            let m = e.model(choice.model.as_deref()?).ok()?;
            Some(takes(app, e, m, choice))
        })
        .unwrap_or_default();
    let (mine, own) = takes(app, e, m, choice);
    let left = app.memory_gib() as f64 - first - mine;
    (first, mine, left >= reserve.max(own).max(SPARE_GIB) - 0.5)
}

/// Whether the first model is there for it to stand beside.
fn first_is_up(app: &App) -> bool {
    if engines::start_under_way(app) {
        return false;
    }
    let Some(id) = app.config().ok().and_then(|c| c.active) else {
        return false;
    };
    app.engine(&id)
        .is_ok_and(|e| matches!(engines::summary(app, &e).state, "running" | "asleep"))
}

fn container_is_up(app: &App) -> bool {
    if !app.env.dev() {
        return second::is_running();
    }
    let state = engines::podman(app)
        .args([
            "inspect",
            "--format",
            "{{.State.Status}}",
            second::CONTAINER,
        ])
        .output();
    state.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "running")
}

/// With the turn held.
fn halt(app: &App) {
    let was = {
        let mut n = lock(&app.second.now);
        n.names.clear();
        n.up.take()
    };
    let stopped = if app.env.dev() {
        if was.is_none() {
            return;
        }
        let mut c = engines::podman(app);
        halos::system::run(c.args(["rm", "-f", "-t", "5", second::CONTAINER])).map(|_| ())
    } else {
        // Also one that an earlier run of this service started.
        second::stop()
    };
    crate::app::logged("stopping the second model", stopped);
}

/// Gives its memory to the first model, which is about to load. It comes back afterwards.
pub fn release(app: &App) {
    let _turn = lock(&app.second.turn);
    halt(app);
}

fn set_state(app: &App, state: &'static str, why: impl Into<String>) {
    let mut n = lock(&app.second.now);
    (n.state, n.why) = (state, why.into());
}

/// The same container as halos::second describes, for a machine without systemd user services.
fn start_here(app: &App, e: &Engine, m: &Model, want: &Worked, key: &str) -> anyhow::Result<()> {
    let env = second::variables(e, m, &want.choice, key, app.memory_gib())?;
    let file = app.env.secure.join("second.env");
    halos::system::write_file(&file, unit::env_file(&env).as_bytes(), 0o600)?;
    let env_file = format!("--env-file={}", file.display());
    let mut args = engines::podman_args(app, e, &want.choice, &env_file);
    let place = format!("--publish={}:{}", second::PORT, e.port);
    for a in &mut args {
        if a == unit::NAME {
            *a = second::CONTAINER.into();
        } else if a.starts_with("--publish=") {
            a.clone_from(&place);
        }
    }
    args.extend(unit::command(e, Some(m), &env, &[])?);
    let mut c: Command = engines::podman(app);
    halos::system::run(c.args(args)).map(|_| ())
}

/// Looks at it now and then: starts it, stops it, and notes how it is.
pub fn look(app: &Shared) {
    let _turn = lock(&app.second.turn);
    let Ok(conf) = app.config() else { return };
    let Some(want) = conf.second.clone() else {
        halt(app);
        set_state(app, "off", "");
        return;
    };
    // Settings that were changed are a new start.
    if lock(&app.second.now)
        .up
        .as_ref()
        .is_some_and(|u| u.0 != want)
    {
        halt(app);
    }
    let found = app.engine(&want.engine).ok();
    let model = found.as_deref().and_then(|e| chosen(app, &want, e));
    let (Some(e), Some(m)) = (&found, model) else {
        halt(app);
        set_state(
            app,
            "failed",
            "Its model isn't on this machine any more. Choose another.",
        );
        return;
    };
    let first_is_this = conf.active.as_deref() == Some(e.id.as_str())
        && conf.engines.get(&e.id).and_then(|c| c.model.as_deref()) == Some(m.id.as_str());
    if first_is_this {
        halt(app);
        set_state(app, "waiting", "It is the first model now.");
        return;
    }
    // Tests of speed and of the machine need the memory to themselves.
    if machine::busy(app) || speed::runs(app) || bench::runs(app) || selftest::runs(app) {
        halt(app);
        set_state(app, "waiting", "It waits until the test is over.");
        return;
    }
    if !first_is_up(app) {
        halt(app);
        set_state(app, "waiting", "It starts once the first model runs.");
        return;
    }
    if !engines::has_image(app, e) || accept::check(app, m).is_err() {
        halt(app);
        let why = if engines::has_image(app, e) {
            format!(
                "An admin has to accept {}'s warning or terms under Models.",
                m.name
            )
        } else {
            format!("Install {} under Engines first.", e.name)
        };
        set_state(app, "failed", why);
        return;
    }
    let (_, mine, fits) = room(app, e, m, &want.choice);
    if !fits {
        halt(app);
        set_state(
            app,
            "no_room",
            "There isn't room for it beside the first model.",
        );
        return;
    }
    let at = placed(e);
    let since = lock(&app.second.now).up.as_ref().map(|u| u.1);
    if let Some(since) = since {
        if !container_is_up(app) || since.elapsed() > Duration::from_secs(e.health.timeout_s) {
            let log = engines::container_log(app, second::CONTAINER, 40);
            let why = match engines::reason(&log) {
                Some(why) => format!("It didn't start. Its last words: {why}"),
                None => "It stopped, and didn't say why.".to_owned(),
            };
            lock(&app.second.now).failed = Some(want.clone());
            halt(app);
            set_state(app, "failed", why);
        } else if !halos::run::healthy(&at) {
            set_state(app, "starting", "");
        } else {
            if lock(&app.second.now).names.is_empty() {
                let served = engines::models_list(app, &at).and_then(|v| engines::name_in(&v));
                let mut names = vec![m.id.clone()];
                names.extend(served);
                lock(&app.second.now).names = names;
            }
            set_state(app, "running", "");
        }
        return;
    }
    if lock(&app.second.now).failed.as_ref() == Some(&want) {
        return;
    }
    // What is free now counts too: other programs may hold some of it.
    let free = if app.env.dev() {
        None
    } else {
        crate::audio::free_gib()
    };
    if free.is_some_and(|free| (free as f64) < mine) {
        set_state(
            app,
            "no_room",
            "Not enough memory is free for it right now.",
        );
        return;
    }
    crate::folding::release(app);
    let started = if app.env.dev() {
        start_here(app, e, m, &want, &conf.api_key)
    } else {
        second::start(e, m, &want.choice, &conf.api_key, app.memory_gib())
    };
    match started {
        Ok(()) => {
            lock(&app.second.now).up = Some((want, Instant::now()));
            set_state(app, "starting", "");
        }
        Err(err) => {
            eprintln!("halosd: the second model: {err:#}");
            lock(&app.second.now).failed = Some(want);
            set_state(app, "failed", crate::app::sentence(&err));
        }
    }
}

/// The second model, when it answers.
pub fn serving(app: &App) -> Option<Serving> {
    let (want, name) = {
        let n = lock(&app.second.now);
        let want = n.up.as_ref()?.0.clone();
        (want, n.names.last()?.clone())
    };
    let e = app.engine(&want.engine).ok()?;
    let m = e.model(want.choice.model.as_deref()?).ok()?;
    let model = Named {
        id: m.id.clone(),
        name: m.name.clone(),
        repo: m.repo.clone(),
    };
    Some(Serving {
        engine: Arc::new(placed(&e)),
        model,
        name,
    })
}

/// The second model, when it answers and makes or writes down sound.
pub fn package(app: &App) -> Option<(Arc<Engine>, Model, String)> {
    let s = serving(app)?;
    let m = s.engine.model(&s.model.id).ok()?.clone();
    m.makes_audio().then_some((s.engine, m, s.name))
}

/// Whether an app that writes `wanted` means the second model: while it answers, or while it
/// loads.
pub fn means(app: &App, wanted: &str) -> Option<bool> {
    let n = lock(&app.second.now);
    let model = n.up.as_ref()?.0.choice.model.clone()?;
    let named = model.eq_ignore_ascii_case(wanted)
        || n.names.iter().any(|x| x.eq_ignore_ascii_case(wanted));
    named.then_some(!n.names.is_empty())
}

// ---- Routes ---------------------------------------------------------------------------------------

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(view(&app)?))).await
}

fn view(app: &App) -> Answer<Value> {
    let conf = app.config()?;
    let want = conf.second.as_ref();
    let memory = app.memory_gib();
    let mut choices = Vec::new();
    for e in app.engines() {
        for m in &e.models {
            if !holds(app, &e, m) || !models::installed(app, &e, m) || !engines::has_image(app, &e)
            {
                continue;
            }
            let context = want
                .filter(|w| w.engine == e.id && w.choice.model.as_ref() == Some(&m.id))
                .and_then(|w| second::context(&e, &w.choice))
                .unwrap_or(second::CONTEXTS[0]);
            let choice = second::choice(&e, m, context);
            let (_, mine, fits) = room(app, &e, m, &choice);
            let reach = m.reach.unwrap_or_default().most;
            let contexts: Vec<u64> = second::CONTEXTS
                .into_iter()
                .filter(|c| m.writes() && *c <= reach)
                .collect();
            choices.push(json!({
                "engine": e.id, "engine_name": e.name, "model": m.id, "name": m.name,
                "gib": mine.ceil(), "fits": fits, "contexts": contexts, "makes": m.makes(),
            }));
        }
    }
    let chosen = want.and_then(|w| {
        let e = app.engine(&w.engine).ok()?;
        let id = w.choice.model.clone()?;
        let m = e.model(&id).ok()?;
        let (first, mine, _) = room(app, &e, m, &w.choice);
        let context = second::context(&e, &w.choice);
        Some((
            json!({ "engine": e.id, "model": id, "context": context }),
            json!({ "first": first.ceil(), "second": mine.ceil(), "total": memory }),
        ))
    });
    let (chosen, used) = chosen.unzip();
    let n = lock(&app.second.now);
    Ok(json!({
        "chosen": chosen, "memory": used, "choices": choices,
        "state": if want.is_none() { "off" } else { n.state }, "why": n.why,
        "call": n.names.last(),
    }))
}

#[derive(Deserialize)]
pub struct Set {
    /// None turns it off.
    model: Option<String>,
    #[serde(default)]
    engine: String,
    #[serde(default)]
    context: u64,
}

pub async fn set(State(app): State<Shared>, _: Admin, Body(b): Body<Set>) -> Answer<Json<Value>> {
    blocking(move || {
        let want = match &b.model {
            None => None,
            Some(id) => {
                let e = app.engine(&b.engine).map_err(crate::app::bad)?;
                let m = e.model(id).map_err(crate::app::bad)?;
                accept::check(&app, m)?;
                if !holds(&app, &e, m) || !models::installed(&app, &e, m) {
                    return refuse(
                        StatusCode::BAD_REQUEST,
                        "Download that model first: one that chats, speaks, listens or makes \
                         music and sounds.",
                    );
                }
                if m.writes() && !second::CONTEXTS.contains(&b.context) {
                    return refuse(StatusCode::BAD_REQUEST, "Choose a length from the list.");
                }
                let choice = second::choice(&e, m, b.context);
                if !room(&app, &e, m, &choice).2 {
                    return refuse(
                        StatusCode::CONFLICT,
                        "There isn't room for it beside the first model. Choose a smaller model, \
                         a shorter conversation length, or a smaller first model.",
                    );
                }
                Some(Worked {
                    engine: e.id.clone(),
                    choice,
                })
            }
        };
        app.change_config(|c| c.second = want)?;
        lock(&app.second.now).failed = None;
        look(&app);
        view(&app).map(Json)
    })
    .await
}
