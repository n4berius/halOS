//! Starts and stops engines, watches them, and keeps their settings.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use halos::config::{Choice, Worked};
use halos::engine::{Engine, Format, Kind, Model, Reach};
use halos::said::stopped;
pub(crate) use halos::said::{own_words, reason, start_reason};
use halos::system::{self, as_engine_user, random_hex, run};
use halos::{adapters, loom, model, run as engine_run, unit};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, Fail, bad, blocking, lock, now, refuse, sentence};
use crate::auth::Admin;
use crate::estimate::{default_value, estimate_here};
use crate::recall::{self, Fallback};
use crate::{Body, Shared, idle, installed, models};

/// What the watcher last saw of the container.
#[derive(Debug, Default, Clone, PartialEq)]
pub enum Seen {
    #[default]
    Nothing,
    Loading,
    Running,
    /// It ended by itself.
    Ended,
}

#[derive(Default, Clone)]
pub struct Live {
    pub seen: Seen,
    /// What apps send as "model".
    pub model_name: String,
    /// The most tokens that one conversation can hold, as the engine itself says.
    context: Option<u64>,
    pub since: Option<u64>,
    pub why: String,
}

/// A start that is going on.
pub struct Op {
    engine: String,
    cancelled: AtomicBool,
    done: AtomicBool,
    /// The container from before is gone, so what the watcher sees is this start's.
    own: AtomicBool,
    /// The engine's container was started. A start that fails before that says nothing about the
    /// settings or the files.
    ran: AtomicBool,
    /// "installing" or "starting"
    phase: Mutex<(&'static str, String)>,
    /// When the model began to load.
    began: Mutex<Option<Instant>>,
    /// If it doesn't work, something else is tried: a crash isn't the end of this start.
    guarded: AtomicBool,
    /// What is tried since it didn't work: the engine, and what to tell.
    trying: Mutex<Option<(String, String)>>,
}

#[derive(Default)]
pub struct Runtime {
    op: Mutex<Option<Arc<Op>>>,
    /// Why the last start failed, by engine.
    failed: Mutex<Option<(String, String)>>,
    pub live: Mutex<Live>,
    /// Goes up with each start, so that a look at the container before it isn't taken for its own.
    round: AtomicU64,
    /// (engine, version) of the container that is there now.
    version: Mutex<Option<(String, String)>>,
    /// Held by whoever starts or stops the container.
    turn: Mutex<()>,
    /// The last start here failed, or still is, before its container ran.
    pub(crate) unstarted: AtomicBool,
}

// ---- The container --------------------------------------------------------------------------------

/// The engine's program, on this machine as the engine account or while developing as it is.
pub fn podman(app: &App) -> Command {
    match &app.env.podman {
        Some(p) => Command::new(p),
        None => as_engine_user("podman"),
    }
}

fn is_up(app: &App) -> Seen {
    if app.env.dev() {
        let state = run(podman(app).args(["inspect", "--format", "{{.State.Status}}", unit::NAME]));
        return match state.as_deref().map(str::trim) {
            Ok("running" | "created" | "restarting") => Seen::Loading,
            Ok(_) => Seen::Ended,
            Err(_) => Seen::Nothing,
        };
    }
    let service = format!("{}.service", unit::NAME);
    let shown = run(as_engine_user("systemctl").args([
        "--user",
        "show",
        &service,
        "-p",
        "ActiveState,SubState",
    ]))
    .unwrap_or_default();
    // Between a crash and the next try it is "activating" too.
    if shown.contains("SubState=auto-restart") || shown.contains("ActiveState=failed") {
        Seen::Ended
    } else if shown.contains("ActiveState=active") || shown.contains("ActiveState=activating") {
        Seen::Loading
    } else {
        Seen::Nothing
    }
}

/// Whether an engine is being started, by this service or by halOS at power-on or at a set time.
pub fn start_under_way(app: &App) -> bool {
    lock(&app.engine.op).is_some() || starting_elsewhere(app)
}

/// halOS's own starts: at power-on, and at the time picked for an update.
fn starting_elsewhere(app: &App) -> bool {
    !app.env.dev()
        && ["halos-engine.service", "halos-engine-later.service"]
            .iter()
            .any(|s| run(Command::new("systemctl").args(["is-active", "--quiet", s])).is_ok())
}

pub fn log_text(app: &App, lines: usize) -> String {
    container_log(app, unit::NAME, lines)
}

/// The last lines a container wrote.
pub fn container_log(app: &App, name: &str, lines: usize) -> String {
    let n = lines.to_string();
    if app.env.dev() {
        let out = podman(app)
            .args(["logs", "--tail", &n, name])
            .stdin(Stdio::null())
            .output();
        return out.map_or(String::new(), |o| {
            String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
        });
    }
    let service = format!("_SYSTEMD_USER_UNIT={name}.service");
    // Podman's notes share the journal with the engine, so look further back than asked.
    let far = (lines * 3).to_string();
    let log =
        run(Command::new("journalctl").args(["--no-pager", "-o", "cat", "-n", &far, &service]))
            .unwrap_or_default();
    own_words(&log, name, lines)
}

/// What to say when the engine of an add-on wouldn't start. Why can hold a line of its log, which
/// only admins see.
pub fn wouldnt_start(app: &App, e: &Engine, err: &anyhow::Error, admin: bool) -> Fail {
    let text = if admin || crate::installed::uninstalled(app, &e.id) {
        sentence(err)
    } else {
        format!("{} didn't start. An admin can see why under Logs.", e.name)
    };
    Fail(StatusCode::SERVICE_UNAVAILABLE, text)
}

fn why(app: &App, e: &Engine) -> String {
    // The end can be seen before the last lines have reached the log.
    for _ in 0..8 {
        if let Some(said) = stopped(&e.name, &log_text(app, 40)) {
            return said;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    format!("{} stopped without saying why.", e.name)
}

/// What the engine answers to apps that ask for its models.
/// What the engine says about itself.
pub fn health_of(e: &Engine) -> Option<Value> {
    let agent: ureq::Agent = halos::run::to_container(Duration::from_secs(5))
        .build()
        .into();
    let text = agent
        .get(format!("http://127.0.0.1:{}{}", e.port, e.health.path))
        .call()
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()?;
    serde_json::from_str(&text).ok()
}

pub fn models_list(app: &App, e: &Engine) -> Option<Value> {
    let key = app.config().ok()?.api_key;
    let agent: ureq::Agent = halos::run::to_container(Duration::from_secs(5))
        .build()
        .into();
    let text = agent
        .get(format!("http://127.0.0.1:{}/v1/models", e.port))
        .header("Authorization", format!("Bearer {key}"))
        .call()
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()?;
    serde_json::from_str(&text).ok()
}

/// The model's name as apps send it.
pub fn name_in(models: &Value) -> Option<String> {
    Some(models["data"][0]["id"].as_str()?.to_owned())
}

pub fn context_in(models: &Value) -> Option<u64> {
    let first = &models["data"][0];
    ["context_length", "max_model_len"]
        .iter()
        .find_map(|k| first[k].as_u64())
        .or_else(|| first["meta"]["n_ctx"].as_u64())
}

fn served(app: &App, e: &Engine) -> Option<(String, Option<u64>)> {
    let v = models_list(app, e)?;
    Some((name_in(&v)?, context_in(&v)))
}

/// Keeps what a look at the container found, unless a start or stop came in between, or halOS is
/// putting it to sleep. This holds `live` while it asks idle.rs, which is the one order of the two
/// locks: see `idle::Idle`.
pub(crate) fn keep(app: &App, round: u64, live: &Live) -> bool {
    let mut kept = lock(&app.engine.live);
    if app.engine.round.load(Ordering::SeqCst) != round || idle::stopping(app) {
        return false;
    }
    *kept = live.clone();
    true
}

/// Looks at the container again. Called every two seconds, and after each change.
pub fn watch(app: &App) {
    let round = app.engine.round.load(Ordering::SeqCst);
    let Ok(conf) = app.config() else {
        *lock(&app.engine.live) = Live::default();
        return;
    };
    let engine = conf.active.as_deref().and_then(|id| app.engine(id).ok());
    let Some(e) = engine else {
        *lock(&app.engine.live) = Live::default();
        // Stopped: no version runs, and the next start takes the one in use.
        *lock(&app.engine.version) = None;
        return;
    };
    let before = lock(&app.engine.live).clone();
    let was = before.seen.clone();
    let mut seen = is_up(app);
    if seen == Seen::Ended && idle::asleep(app) {
        // halOS stopped it, whatever its container made of that.
        seen = Seen::Nothing;
    }
    if seen == Seen::Loading && engine_run::healthy(&e) {
        seen = Seen::Running;
    } else if seen == Seen::Nothing && starting_elsewhere(app) {
        seen = Seen::Loading;
    }
    let same = before.seen == seen;
    let (model_name, context) = match seen {
        Seen::Running if same && !before.model_name.is_empty() => {
            (before.model_name, before.context)
        }
        Seen::Running => served(app, &e).unwrap_or_default(),
        _ => Default::default(),
    };
    let live = Live {
        model_name,
        context,
        since: match seen {
            Seen::Running if same => before.since,
            Seen::Running => Some(now()),
            _ => None,
        },
        why: match seen {
            Seen::Ended if same => before.why,
            Seen::Ended => why(app, &e),
            _ => String::new(),
        },
        seen,
    };
    if !keep(app, round, &live) {
        return;
    }
    crate::newer::seen(app, &e, was, live.seen.clone());
    if live.seen == Seen::Running && !same {
        crate::switch::learn(app, &e, &live.model_name);
    }
    if matches!(live.seen, Seen::Loading | Seen::Running) && idle::asleep(app) {
        // Started without this service, such as for an update at a set time.
        idle::over(app, false);
    }
    if live.seen == Seen::Running {
        *lock(&app.engine.failed) = None;
        if !same {
            let version = image_version(app, &e);
            *lock(&app.engine.version) = Some((e.id.clone(), version.clone()));
            remember(app, &e, &version);
            if runs_the_file(app, &e) {
                crate::updates::note_ran(app, &e.id);
            }
        }
    } else if live.seen == Seen::Nothing {
        *lock(&app.engine.version) = None;
    }
}

/// The engine runs: keeps what it runs with.
pub(crate) fn remember(app: &App, e: &Engine, version: &str) {
    if crate::selftest::holds_the_engine(app) || crate::tune::holds_the_engine(app) {
        return;
    }
    let Ok(mut conf) = app.config() else { return };
    let Some(choice) = conf.engines.remove(&e.id) else {
        return;
    };
    let now = Some(Worked {
        engine: e.id.clone(),
        choice,
    });
    if conf.last_worked != now
        && let Err(e) = app.change_config(|c| c.last_worked = now)
    {
        eprintln!("halosd: {e:#}");
    }
    recall::worked(app, e, version);
}

/// What to offer in place of a start that failed: what ran last, unless that is what failed.
fn go_back_to(app: &App, failed: &str) -> Option<Back> {
    let conf = app.config().ok()?;
    let last = conf.last_worked?;
    if last.engine == failed && conf.engines.get(failed) == Some(&last.choice) {
        return None;
    }
    let e = app.engine(&last.engine).ok()?;
    let m = e.model(last.choice.model.as_deref()?).ok()?;
    models::installed(app, &e, m).then(|| Back {
        model: m.name.clone(),
        engine: e.name.clone(),
    })
}

#[derive(Serialize)]
pub struct Back {
    model: String,
    engine: String,
}

/// Why the engine stays down, when it does and nobody is starting or stopping it right now.
pub fn down_for_good(app: &App) -> Option<String> {
    let _turn = app.engine.turn.try_lock().ok()?;
    if lock(&app.engine.op).is_some() {
        return None;
    }
    let live = lock(&app.engine.live);
    (live.seen == Seen::Ended).then(|| live.why.clone())
}

/// Whether the container runs the program the engine file in use names, and not one from before.
fn runs_the_file(app: &App, e: &Engine) -> bool {
    let id = |what: [&str; 4], of: &str| {
        let out = run(podman(app).args(what).arg(of)).ok()?;
        Some(out.trim().to_owned()).filter(|id| !id.is_empty())
    };
    let held = id(
        ["container", "inspect", "--format", "{{.Image}}"],
        unit::NAME,
    );
    held.is_some() && held == id(["image", "inspect", "--format", "{{.Id}}"], &e.image)
}

/// Tells by the image which version runs: the newest file, or the one it came with.
fn image_version(app: &App, e: &Engine) -> String {
    let digest = run(podman(app).args(["inspect", "--format", "{{.ImageDigest}}", unit::NAME]));
    let digest = digest.unwrap_or_default().trim().to_owned();
    if !digest.is_empty() && !e.image.ends_with(&digest) {
        let older = app
            .env
            .engine_dirs
            .iter()
            .flat_map(|d| halos::engine::load_all(std::slice::from_ref(d)))
            .find(|x| x.id == e.id && x.image.ends_with(&digest));
        if let Some(o) = older {
            return o.version;
        }
    }
    e.version.clone()
}

// ---- Starting and stopping -------------------------------------------------------------------------

pub(crate) fn stop_container(app: &App) -> Result<()> {
    if app.env.dev() {
        run(podman(app).args(["rm", "-f", "-t", "10", unit::NAME])).map(|_| ())
    } else {
        engine_run::stop_running()
    }
}

/// Waits until whoever starts or stops the container is done. While that one loads a model, stopping
/// the container is what makes it let go. None: a newer request took over meanwhile.
fn take_turn<'a>(app: &'a App, op: Option<&Op>) -> Option<std::sync::MutexGuard<'a, ()>> {
    loop {
        if op.is_some_and(|o| o.cancelled.load(Ordering::Relaxed)) {
            return None;
        }
        match app.engine.turn.try_lock() {
            Ok(g) => return Some(g),
            Err(std::sync::TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(_) => {}
        }
        // Tried again in a moment, so a failure isn't written down each time.
        let _ = stop_container(app);
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Keeps anybody from starting or stopping the container, if nobody is doing so now.
pub fn hold(app: &App) -> Option<std::sync::MutexGuard<'_, ()>> {
    app.engine.turn.try_lock().ok()
}

/// Whether a start of this engine goes on.
pub fn has_op(app: &App, id: &str) -> bool {
    lock(&app.engine.op)
        .as_ref()
        .is_some_and(|o| o.engine == id)
}

/// Whether a start of another engine goes on. Its download or load holds the container.
pub fn starting_another(app: &App, id: &str) -> bool {
    lock(&app.engine.op)
        .as_ref()
        .is_some_and(|o| o.engine != id)
}

/// Drops what was said about its last start.
pub fn forget_failure(app: &App, id: &str) {
    lock(&app.engine.failed).take_if(|f| f.0 == id);
    recall::forget_report(app, id);
}

impl Op {
    /// The start has ended, well or not.
    pub fn over(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    /// Somebody stopped the engine or started it anew before this start was over.
    pub fn was_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// It didn't work, and now `engine` is tried.
    pub fn tries(&self, engine: &str, note: String) {
        *lock(&self.trying) = Some((engine.into(), note));
    }

    /// Whether this start is of that engine, or now tries it.
    fn concerns(&self, engine: &str) -> bool {
        self.engine == engine || lock(&self.trying).as_ref().is_some_and(|t| t.0 == engine)
    }
}

/// Starts the engine, or starts it again with its newest settings. Returns at once.
pub fn launch(app: &Shared, id: &str) -> Answer<()> {
    begin_as(app, id, true, Fallback::Full).map(|_| ())
}

/// The same, with the start to follow, for what starts an engine by itself: that downloads nothing
/// that was uninstalled.
pub fn begin(app: &Shared, id: &str) -> Answer<Arc<Op>> {
    begin_as(app, id, false, Fallback::Full)
}

/// The same as [`begin`], where `fallback` says what else is tried if it doesn't work.
pub fn begin_with(app: &Shared, id: &str, fallback: Fallback) -> Answer<Arc<Op>> {
    begin_as(app, id, false, fallback)
}

fn begin_as(app: &Shared, id: &str, asked: bool, fallback: Fallback) -> Answer<Arc<Op>> {
    let e = app.engine(id).map_err(bad)?;
    let conf = app.config()?;
    let choice = conf.engines.get(id).cloned().unwrap_or_default();
    if choice.model.is_none() && e.model_required {
        return refuse(StatusCode::BAD_REQUEST, "Choose a model first.");
    }
    if asked {
        installed::wanted(app, id)?;
    }
    println!(
        "halosd: {id} is to start with {}",
        choice.model.as_deref().unwrap_or("its own model")
    );
    // A model needs the memory that Folding@home may hold.
    crate::folding::release(app);
    let op = Arc::new(Op {
        engine: id.into(),
        cancelled: AtomicBool::new(false),
        done: AtomicBool::new(false),
        own: AtomicBool::new(false),
        ran: AtomicBool::new(false),
        phase: Mutex::new(("starting", String::new())),
        began: Mutex::new(None),
        guarded: AtomicBool::new(false),
        trying: Mutex::new(None),
    });
    // Whether something ran, or had failed: not one that somebody stopped on purpose.
    let up = lock(&app.engine.live).seen != Seen::Nothing
        || idle::asleep(app)
        // A request just woke it.
        || idle::waking(app)
        || lock(&app.engine.failed).is_some();
    let old = lock(&app.engine.op).replace(op.clone());
    let up = up || old.is_some();
    *lock(&app.engine.failed) = None;
    idle::over(app, true);
    let app = app.clone();
    let id = id.to_owned();
    let followed = op.clone();
    std::thread::spawn(move || {
        if let Some(o) = old {
            o.cancelled.store(true, Ordering::Relaxed);
        }
        let done = (|| {
            let Some(_turn) = take_turn(&app, Some(&op)) else {
                return Ok(());
            };
            // Worked out now, before anything is stopped or changed.
            let plan = recall::plan(&app, &id, fallback, up).filter(recall::Plan::any);
            op.guarded.store(plan.is_some(), Ordering::Relaxed);
            let mut r = start(&app, &id, &op, plan.is_some());
            // What ran and didn't come up isn't loaded by a request by itself again.
            if r.is_err()
                && !op.cancelled.load(Ordering::Relaxed)
                && op.ran.load(Ordering::Relaxed)
                && !still_loading(&app)
            {
                recall::did_not_start(&app, &id);
            }
            // Slow is not failed: one that still loads is left alone.
            if let (Err(why), Some(plan)) = (&r, plan)
                && !op.cancelled.load(Ordering::Relaxed)
                && op.ran.load(Ordering::Relaxed)
                && !still_loading(&app)
            {
                let why = anyhow::anyhow!("{why:#}");
                r = recall::recover(&app, &op, plan, why);
            }
            if op.cancelled.load(Ordering::Relaxed) {
                if op.own.load(Ordering::Relaxed) {
                    crate::app::logged("stopping the engine", stop_container(&app));
                }
            } else if r.is_ok()
                && let Some(model) = app.config().ok().and_then(|mut c| {
                    let active = c.active.take()?;
                    c.engines.remove(&active)?.model
                })
                && let Some(began) = *lock(&op.began)
            {
                let took = began.elapsed().as_secs().max(1);
                let noted = app.change_web(|w| {
                    w.load_seconds.insert(model, took);
                    Ok(())
                });
                crate::app::logged("noting how long the model took to load", noted);
            }
            r
        })();
        watch(&app);
        let mut current = lock(&app.engine.op);
        if current.as_ref().is_some_and(|c| Arc::ptr_eq(c, &op)) {
            if let Err(e) = done {
                eprintln!("halosd: {id}: {e:#}");
                *lock(&app.engine.failed) = Some((id, sentence(&e)));
            }
            *current = None;
            idle::awake(&app);
        }
        op.done.store(true, Ordering::SeqCst);
    });
    Ok(followed)
}

/// Whether the container is there and still at work: then a start that takes long isn't a failed one.
pub(crate) fn still_loading(app: &App) -> bool {
    is_up(app) == Seen::Loading
}

/// Whether the engine's container never ran in the last start, by this service or by halOS at
/// power-on. Then its being down is not the fault of the engine or the model.
pub fn never_ran(app: &App) -> bool {
    app.engine.unstarted.load(Ordering::Relaxed) || (!app.env.dev() && engine_run::never_ran())
}

/// `once`: a crash ends it, because there is something else to try.
pub(crate) fn start(app: &Shared, id: &str, op: &Op, once: bool) -> Result<()> {
    app.engine.unstarted.store(true, Ordering::Relaxed);
    let e = app.engine(id)?;
    // Asked for by an app's request, say: that brings back nothing somebody uninstalled.
    ensure!(
        !installed::uninstalled(app, id),
        "{} was uninstalled. An admin can install it again under Engines",
        e.name
    );
    // The chat model gets the memory first.
    crate::audio::release(app);
    crate::images::release(app);
    crate::second::release(app);
    let say = |state, text: String| *lock(&op.phase) = (state, text);
    if run(podman(app).args(["image", "exists", &e.image])).is_err() {
        say(
            "installing",
            format!("Downloading {} {}", e.name, e.version),
        );
        pull(app, &e, &op.cancelled)?;
    }
    if op.cancelled.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    say("starting", starting(app, &e));
    stop_container(app)?;
    {
        let mut live = lock(&app.engine.live);
        app.engine.round.fetch_add(1, Ordering::SeqCst);
        live.seen = Seen::Loading;
    }
    op.own.store(true, Ordering::Relaxed);
    op.ran.store(false, Ordering::Relaxed);
    *lock(&op.began) = Some(Instant::now());
    if app.env.dev() {
        return start_here(app, &e, op);
    }
    let started = engine_run::start_with(id, once, &op.ran);
    if op.ran.load(Ordering::Relaxed) {
        app.engine.unstarted.store(false, Ordering::Relaxed);
    }
    if started.is_err() && !op.cancelled.load(Ordering::Relaxed) && is_up(app) != Seen::Loading {
        // Only then is what the log ends with about this start.
        if op.ran.load(Ordering::Relaxed)
            && let Some(said) = stopped(&e.name, &log_text(app, 40))
        {
            bail!("{said}");
        }
    }
    started
}

/// Whether podman has its container image already.
pub fn has_image(app: &App, e: &Engine) -> bool {
    run(podman(app).args(["image", "exists", &e.image])).is_ok()
}

/// Downloads the container image, shown among the downloads.
pub fn pull(app: &Shared, e: &Engine, cancelled: &AtomicBool) -> Result<()> {
    let job = app.jobs.image(&e.id, &format!("{} {}", e.name, e.version));
    let result = (|| {
        let mut child = podman(app)
            .args(["pull", &e.image])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let err = child.stderr.take().context("no output")?;
        let last = Arc::new(Mutex::new(String::new()));
        let keep = last.clone();
        let reader = std::thread::spawn(move || {
            for l in BufReader::new(err).lines().map_while(Result::ok) {
                *lock(&keep) = l;
            }
        });
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break s;
            }
            if cancelled.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                bail!("cancelled");
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let _ = reader.join();
        ensure!(
            status.success(),
            "{} couldn't be downloaded. Check the internet connection. ({})",
            e.name,
            lock(&last).trim_start_matches("Error: ")
        );
        Ok(())
    })();
    app.jobs
        .image_done(&job, &result, cancelled.load(Ordering::Relaxed));
    installed::pulled(app, &e.id, result.is_ok());
    result
}

/// The same container as unit::quadlet describes, for a machine without systemd user services.
fn start_here(app: &App, e: &Engine, op: &Op) -> Result<()> {
    let conf = app.change_config(|c| {
        if c.api_key.is_empty() {
            c.api_key = format!("halos-{}", random_hex(24).unwrap_or_default());
        }
        c.active = Some(e.id.clone());
        c.clone()
    })?;
    let choice = conf.engines.get(&e.id).cloned().unwrap_or_default();
    let m = unit::chosen_model(e, &choice)?;
    for m in m.into_iter().chain(e.npu_files_for(&choice.npu_models)?) {
        ensure!(
            model::is_here(&model::folder_in(&app.env.models, e, m), m),
            "{} isn't on this machine yet. Download it first",
            m.name
        );
    }
    let mut env = unit::variables(e, m, &choice, &conf.api_key, app.memory_gib())?;
    if let Some(m) = m {
        let folder = model::folder_in(&app.env.models, e, m);
        loom::name_preset(&mut env, e, Some(m), &choice, &folder);
    }
    let all = adapters::load(&app.env.secure)?;
    let on = adapters::on_for(&all, e, m);
    unit::check_adapters(e, m, &env, &on)?;
    if let Some(m) = m {
        let folder = model::folder_in(&app.env.models, e, m);
        adapters::place(&app.env.models, &folder, e, m, &on)?;
    }
    model::prepare_cache(&app.env.models, &e.id, unit::keeps_cache(e, &choice))?;
    let file = app.env.secure.join("engine.env");
    system::write_file(&file, unit::env_file(&env).as_bytes(), 0o600)?;
    let mut args = podman_args(app, e, &choice, &format!("--env-file={}", file.display()));
    args.extend(unit::command(e, m, &env, &on)?);
    run(podman(app).args(args))?;
    op.ran.store(true, Ordering::Relaxed);
    app.engine.unstarted.store(false, Ordering::Relaxed);
    let end = std::time::Instant::now() + Duration::from_secs(e.health.timeout_s);
    while std::time::Instant::now() < end {
        if engine_run::healthy(e) {
            return Ok(());
        }
        if is_up(app) != Seen::Loading {
            bail!("{}", why(app, e));
        }
        if op.cancelled.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    bail!("{} is still not answering", e.name)
}

pub(crate) fn podman_args(app: &App, e: &Engine, choice: &Choice, env: &str) -> Vec<String> {
    let mut a: Vec<String> = ["run", "--detach", "--replace", "--name", unit::NAME]
        .map(String::from)
        .into();
    a.push(format!("--publish={0}:{0}", e.port));
    a.extend(
        [
            "--cap-drop=all",
            "--security-opt=no-new-privileges",
            "--read-only",
        ]
        .map(String::from),
    );
    a.extend(
        unit::devices(e, choice)
            .iter()
            .map(|d| format!("--device={d}")),
    );
    if e.host_ipc {
        a.push("--ipc=host".into());
    }
    if e.unlimited_memlock {
        a.push("--ulimit=memlock=-1:-1".into());
    }
    a.extend(e.writable.iter().map(|w| format!("--volume={w}")));
    let models = app.env.models.display();
    if let Some(id) = &choice.model {
        a.push(format!("--volume={models}/{id}:/models/{id}:ro"));
    }
    if unit::keeps_cache(e, choice) {
        let dir = model::cache_dir(&app.env.models, &e.id);
        a.push(format!(
            "--volume={}:{}:rw",
            dir.display(),
            halos::engine::CACHE
        ));
    }
    if !choice.npu_models.is_empty() {
        a.push(format!("--volume={models}/npu:/models/npu:ro"));
    }
    a.extend(env.split('\n').map(String::from));
    a.push(e.image.clone());
    a
}

pub fn stop_now(app: &App, id: &str) -> Answer<()> {
    let other = app.config()?.active.is_some_and(|a| a != id);
    let mut own = false;
    if let Some(op) = lock(&app.engine.op).take_if(|op| !other || op.concerns(id)) {
        op.cancelled.store(true, Ordering::Relaxed);
        own = op.own.load(Ordering::Relaxed);
    }
    // Another engine is the one that runs, such as while this one's download goes on.
    if other && !own {
        lock(&app.engine.failed).take_if(|f| f.0 == id);
        return Ok(());
    }
    *lock(&app.engine.failed) = None;
    // Said, so that a log tells a stopped start from one that failed.
    match &lock(&app.engine.live).seen {
        Seen::Nothing => {}
        Seen::Loading => println!("halosd: {id} is stopped while it was still loading"),
        _ => println!("halosd: {id} is stopped"),
    }
    idle::over(app, false);
    idle::awake(app);
    let _turn = take_turn(app, None);
    if app.env.dev() {
        stop_container(app)?;
        app.change_config(|c| c.stop())?;
    } else {
        engine_run::stop().with_context(|| format!("{id} couldn't be stopped"))?;
    }
    watch(app);
    Ok(())
}

// ---- What the pages show ----------------------------------------------------------------------------

#[derive(Serialize)]
pub struct Summary {
    pub id: String,
    name: String,
    description: String,
    pub version: String,
    /// New and not proven here.
    experimental: bool,
    /// Where problems with the engine itself are reported, or empty.
    issues_url: String,
    /// It can run models that make audio.
    pub audio: bool,
    pub state: &'static str,
    /// The one that is set to run. Only one is at a time.
    active: bool,
    pub message: String,
    /// After a failed start: what ran last, to go back to.
    pub go_back: Option<Back>,
    pub model: Option<Value>,
    pub model_name: String,
    /// Whether the model reads pictures that are sent along.
    images: bool,
    /// It doesn't, and the engine has a setting that turns that on.
    images_off: bool,
    /// The most tokens that one conversation can hold. None while nothing runs, or if it doesn't say.
    context: Option<u64>,
    /// When it was ready, or fell asleep.
    since: Option<u64>,
    /// How long this model's last start took.
    load_seconds: Option<u64>,
    /// Its container is on the drive.
    installed: bool,
    /// What its versions take on the system drive, at most.
    disk: u64,
    /// An install goes on.
    installing: bool,
    /// Why the last install failed.
    install_error: String,
}

impl Summary {
    pub fn context(&self) -> Option<u64> {
        self.context
    }

    pub fn images(&self) -> bool {
        self.images
    }

    /// For someone who isn't an admin. Why an engine failed can hold a line of its log, and that
    /// is for admins.
    pub fn for_everyone(mut self) -> Summary {
        if self.state == "failed" {
            self.go_back = None;
            self.message = format!(
                "{} isn't running. An admin can see why in halOS.",
                self.name
            );
        }
        self.install_error = String::new();
        // Who accepted a model's removed refusals is for admins too. When stays.
        if let Some(a) = self
            .model
            .as_mut()
            .and_then(|m| m["accepted"].as_object_mut())
        {
            a.remove("by");
        }
        self
    }
}

/// None: this model wasn't started yet, or by a halOS that didn't measure it.
fn load_seconds(app: &App, id: &str) -> Option<u64> {
    let model = app.config().ok()?.engines.get(id)?.model.clone()?;
    app.web(|w| w.load_seconds.get(&model).copied()).ok()?
}

fn loading(took: Option<u64>) -> String {
    match took {
        Some(s) if s < 90 => format!("Loading the model. The last start took {s} seconds."),
        Some(s) => format!(
            "Loading the model. The last start took {} minutes.",
            (s + 30) / 60
        ),
        None => "Loading the model. A large one takes a few minutes.".into(),
    }
}

fn starting(app: &App, e: &Engine) -> String {
    let took = load_seconds(app, &e.id);
    if took.is_none() && unit::keeps_built_code(e) {
        return "Loading the model. The first start also builds code for your GPU, which can take \
                five minutes or more. Later starts reuse it."
            .into();
    }
    loading(took)
}

/// Stops the container and keeps the engine active, if `agree` still wants it once no start or stop
/// can come in between.
pub fn put_to_sleep(app: &App, agree: impl FnOnce() -> bool) {
    let Ok(_turn) = app.engine.turn.try_lock() else {
        return;
    };
    if lock(&app.engine.op).is_some() || !agree() {
        return;
    }
    {
        let mut live = lock(&app.engine.live);
        app.engine.round.fetch_add(1, Ordering::SeqCst);
        *live = Live::default();
    }
    if let Err(e) = stop_container(app) {
        // The next look finds it running, and then it isn't asleep.
        eprintln!("halosd: the engine couldn't be put to sleep: {e:#}");
    }
    app.engine.round.fetch_add(1, Ordering::SeqCst);
}

/// For the sign-in page: whether a model is ready, loading, asleep or off, its name, and how many
/// billion parameters it has, where halOS knows.
pub fn at_a_glance(app: &App) -> (&'static str, Option<String>, Option<f64>) {
    let now = app.config().ok().and_then(|c| {
        let e = app.engine(c.current()?).ok()?;
        Some(summary(app, &e))
    });
    let state = match now.as_ref().map(|s| s.state) {
        Some("running") => "ready",
        Some("starting") => "loading",
        Some("asleep") => "asleep",
        _ => "off",
    };
    let model = now.filter(|_| state != "off").and_then(|s| s.model);
    let text = |k: &str| model.as_ref()?.get(k)?.as_str().map(str::to_owned);
    let name = text("name");
    let size = name.as_deref().and_then(|n| {
        let repo = text("repo").unwrap_or_default();
        let repo = repo.split('/').next_back().unwrap_or_default();
        crate::facts::parameters(&[n, repo], n, None).0
    });
    (state, name, size)
}

pub fn summary(app: &App, e: &Engine) -> Summary {
    let conf = app.config().unwrap_or_default();
    let choice = conf.engines.get(&e.id);
    let model = choice
        .and_then(|c| c.model.as_deref())
        .and_then(|id| e.model(id).ok());
    let live = lock(&app.engine.live).clone();
    let nap = idle::nap(app, &e.id);
    let op = lock(&app.engine.op).clone().filter(|o| o.concerns(&e.id));
    let failed = lock(&app.engine.failed).clone().filter(|f| f.0 == e.id);
    let active = conf.active.as_deref() == Some(e.id.as_str());
    let current = conf.current() == Some(e.id.as_str());
    let (state, message) = if let Some(op) = op {
        let guarded = op.guarded.load(Ordering::Relaxed);
        let trying = lock(&op.trying).clone();
        match &*lock(&op.phase) {
            // Something else is tried since it didn't work.
            _ if trying.is_some() => ("starting", trying.map(|t| t.1).unwrap_or_default()),
            // It crashed, and systemd will try again.
            ("starting", _)
                if !guarded && op.own.load(Ordering::Relaxed) && live.seen == Seen::Ended =>
            {
                ("failed", live.why.clone())
            }
            (state, text) => (*state, text.clone()),
        }
    } else if let Some((_, text)) = failed {
        ("failed", text)
    } else if model.is_none() && e.model_required {
        ("not_set_up", String::new())
    } else if !active {
        ("stopped", String::new())
    } else {
        match live.seen {
            Seen::Running => ("running", String::new()),
            Seen::Loading => ("starting", starting(app, e)),
            Seen::Ended => ("failed", live.why.clone()),
            Seen::Nothing if nap.is_some() => ("asleep", String::new()),
            // Woken, and the start has not begun. Without this it looks stopped for a moment.
            Seen::Nothing if idle::waking(app) => ("starting", starting(app, e)),
            Seen::Nothing => ("stopped", String::new()),
        }
    };
    let running = state == "running";
    let nap = nap.filter(|_| state == "asleep");
    let on_drive = installed::presence(app, &e.id);
    let (installing, install_error) = installed::progress(app, &e.id);
    let images = model
        .zip(choice)
        .map(|(m, c)| crate::estimate::reads_images(e, m, c, app.memory_gib()));
    Summary {
        id: e.id.clone(),
        name: e.name.clone(),
        description: e.about.clone(),
        version: e.version.clone(),
        experimental: e.experimental,
        issues_url: e.issues_url(),
        audio: can_make_audio(app, e),
        state,
        active: current,
        message,
        go_back: (state == "failed").then(|| go_back_to(app, &e.id)).flatten(),
        model: model.map(|m| {
            let removed = m.refusals_removed();
            let accepted = crate::accept::accepted(app, &m.repo).ok().flatten().filter(|_| removed);
            json!({ "id": m.id, "name": m.name, "repo": m.repo, "refusals_removed": removed, "accepted": accepted,
                "makes": m.makes() })
        }),
        model_name: match &nap {
            Some(n) => n.model_name.clone(),
            None if running => live.model_name,
            None => String::new(),
        },
        images: images.unwrap_or(false),
        images_off: images == Some(false) && e.memory.as_ref().is_some_and(|m| m.images.is_some()),
        context: match &nap {
            Some(n) => n.context,
            None => live.context.filter(|_| running),
        },
        since: match &nap {
            Some(n) => Some(n.since),
            None => live.since.filter(|_| running),
        },
        load_seconds: load_seconds(app, &e.id),
        installed: on_drive.installed,
        disk: on_drive.disk,
        installing,
        install_error,
    }
}

/// The version whose container runs now. A newer one may wait for a restart.
pub fn running_version(app: &App, id: &str) -> Option<String> {
    lock(&app.engine.version)
        .clone()
        .filter(|v| v.0 == id)
        .map(|v| v.1)
}

/// When the engine that runs now was ready.
pub fn running_since(app: &App) -> Option<u64> {
    lock(&app.engine.live).since
}

/// The main model that is chosen, whether it runs or not.
pub fn chosen(app: &App) -> Option<crate::usage::Named> {
    let conf = app.config().ok()?;
    let e = app.engine(conf.active.as_deref()?).ok()?;
    let m = e.model(conf.engines.get(&e.id)?.model.as_deref()?).ok()?;
    Some(crate::usage::Named {
        id: m.id.clone(),
        name: m.name.clone(),
        repo: m.repo.clone(),
    })
}

/// Whether the engine can run models that make audio. The stand-ins say for themselves.
pub fn can_make_audio(app: &App, e: &Engine) -> bool {
    app.env.fake_audio.unwrap_or(e.audio || serves_speech(e))
}

/// Halogen serves packages that make audio from 0.25.0 on. This isn't the engine file's `audio`:
/// older halOS would offer the packages on seeing that, and has no page that can use them.
fn serves_speech(e: &Engine) -> bool {
    let mut parts = e.version.split('.').map_while(|p| p.parse::<u32>().ok());
    e.id == "halogen" && (parts.next(), parts.next()) >= (Some(0), Some(25))
}

/// What to say about audio where the engine can't make it.
pub fn no_audio(e: &Engine) -> String {
    format!(
        "{} {} can't make music or sound effects. A newer version may: look under Engines.",
        e.name, e.version
    )
}

/// Refuses a model that makes audio where the engine can't run it.
fn must_be_able(app: &App, e: &Engine, m: &Model) -> Answer<()> {
    if m.makes_audio() && !can_make_audio(app, e) {
        return refuse(StatusCode::CONFLICT, no_audio(e));
    }
    if m.makes_mesh() && !crate::mesh::serves(e) {
        return refuse(StatusCode::CONFLICT, crate::mesh::no_mesh(e));
    }
    Ok(())
}

/// Why no request for audio can work now: the chosen model makes it, and the engine can't.
pub fn audio_stuck(app: &App) -> Option<String> {
    if !makes_audio(app) {
        return None;
    }
    let e = app.engine(app.config().ok()?.active.as_deref()?).ok()?;
    (!can_make_audio(app, &e)).then(|| no_audio(&e))
}

/// How many answers the engine writes at a time, as it is set. None: nobody knows.
pub fn slots(app: &App) -> Option<usize> {
    let conf = app.config().ok()?;
    let e = app.engine(conf.active.as_deref()?).ok()?;
    let choice = conf.engines.get(&e.id)?;
    let m = e.model(choice.model.as_deref()?).ok()?;
    crate::estimate::slots(&e, m, choice, app.memory_gib())
}

/// What the model the engine is set to makes, when that isn't text.
pub fn makes_other(app: &App) -> Option<&'static str> {
    let conf = app.config().ok()?;
    let e = app.engine(conf.active.as_deref()?).ok()?;
    let m = e.model(conf.engines.get(&e.id)?.model.as_deref()?).ok()?;
    m.makes()
}

/// Whether the model the engine is set to makes audio.
pub fn makes_audio(app: &App) -> bool {
    matches!(
        makes_other(app),
        Some(halos::engine::MUSIC | halos::engine::SOUND_EFFECTS | halos::engine::SPEECH)
    )
}

/// Whether the model the engine is set to writes down recordings.
pub fn writes_down(app: &App) -> bool {
    makes_other(app) == Some(halos::engine::TRANSCRIPTION)
}

/// The engine that answers requests, if one does.
pub fn running(app: &App) -> Option<(Arc<Engine>, String)> {
    if lock(&app.engine.live).seen != Seen::Running {
        return None;
    }
    let conf = app.config().ok()?;
    let e = app.engine(conf.active.as_deref()?).ok()?;
    Some((e, conf.api_key))
}

/// What the browser sends and gets: switches are "1" and "0".
#[derive(Serialize, Deserialize)]
pub struct WebConfig {
    model: Option<String>,
    #[serde(default)]
    values: BTreeMap<String, String>,
    #[serde(default)]
    extra: BTreeMap<String, String>,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    npu_models: Vec<String>,
}

fn is_switch(e: &Engine, env: &str) -> bool {
    e.setting(env).is_ok_and(|s| s.kind == Kind::Bool)
}

fn to_web(e: &Engine, env: &str, v: &str) -> String {
    match v {
        "on" if is_switch(e, env) => "1".into(),
        "off" if is_switch(e, env) => "0".into(),
        _ => v.into(),
    }
}

pub(crate) fn web_config(e: &Engine, c: &Choice) -> WebConfig {
    let values = c
        .settings
        .iter()
        .map(|(k, v)| (k.clone(), to_web(e, k, v)))
        .collect();
    WebConfig {
        model: c.model.clone(),
        values,
        extra: c.extra.clone(),
        mode: if c.npu_models.is_empty() {
            "gpu"
        } else {
            "both"
        }
        .into(),
        npu_models: c.npu_models.clone(),
    }
}

/// Checks everything the browser sent.
pub(crate) fn choice(e: &Engine, w: WebConfig) -> Result<Choice> {
    if let Some(m) = &w.model {
        e.model(m)?;
    }
    let mut settings = BTreeMap::new();
    for (k, v) in w.values {
        if v.is_empty() {
            continue;
        }
        let v = match v.as_str() {
            "1" if is_switch(e, &k) => "on".into(),
            "0" if is_switch(e, &k) => "off".into(),
            _ => v,
        };
        e.setting(&k)?.check_value(&v)?;
        settings.insert(k, v);
    }
    let mut extra = BTreeMap::new();
    for (k, v) in w.extra {
        ensure!(
            e.setting(&k).is_err(),
            "{k} has its own field on this page. Change it there"
        );
        e.check_extra(&k, &v)?;
        extra.insert(k, v);
    }
    let npu_models = if w.mode == "both" {
        w.npu_models
    } else {
        vec![]
    };
    e.npu_files_for(&npu_models)?;
    Ok(Choice {
        model: w.model,
        npu_models,
        settings,
        extra,
    })
}

fn saved(app: &App, id: &str) -> Result<Choice> {
    Ok(app.config()?.engines.remove(id).unwrap_or_default())
}

fn setting_json(e: &Engine, m: Option<&Model>, s: &halos::engine::Setting, memory: u64) -> Value {
    let default = default_value(e, m, &s.env, memory);
    let mut choices: Vec<(String, String)> = match s.kind {
        Kind::Choice => s
            .choices
            .iter()
            .enumerate()
            .map(|(i, c)| (c.clone(), s.labels.get(i).unwrap_or(c).clone()))
            .collect(),
        _ => s
            .presets
            .iter()
            .map(|p| (p.value.clone(), p.label.clone()))
            .collect(),
    };
    let reach = m.and_then(|m| m.reach).unwrap_or_default();
    let is_context = e.memory.as_ref().is_some_and(|x| x.context == s.env);
    let loom = m.is_some_and(|m| m.format == Format::Loom);
    let mut most = s.max;
    let mut note = Value::Null;
    if is_context && loom {
        note = json!({ "above": 0, "text": "This package chooses the longest conversation it was made for. Set this only to make it shorter." });
    } else if is_context {
        choices.retain(|c| c.0.parse().is_ok_and(|n: u64| n <= reach.most));
        most = Some(reach.most as f64);
        if reach.most > reach.native {
            note = json!({ "above": reach.native, "text": format!(
                "Longer than {} tokens, this model works outside what it was trained for (YaRN). Halogen \
                 measured slightly worse answers, in short conversations too, and about 10% slower writing \
                 from 8,000 tokens on. Use it only if you need it. Reading a million tokens the first time \
                 takes about 18 minutes.", with_commas(&reach.native.to_string())) });
        }
    }
    if !choices.is_empty() && !default.is_empty() && !choices.iter().any(|c| c.0 == default) {
        // A number between the common ones, such as what just fits in memory.
        let at = choices
            .iter()
            .position(|c| c.0.parse::<u64>().ok() > default.parse().ok())
            .unwrap_or(choices.len());
        let label = if default.len() > 3 {
            format!("{} tokens", with_commas(&default))
        } else {
            default.clone()
        };
        choices.insert(at, (default.clone(), label));
    }
    let kind = match s.kind {
        Kind::Bool => "toggle",
        Kind::Text => "text",
        _ if !choices.is_empty() => "choice",
        _ => "number",
    };
    let choices: Vec<Value> = choices
        .into_iter()
        .map(|(value, label)| json!({ "value": value, "label": label }))
        .collect();
    json!({
        "key": s.env, "group": s.group, "label": s.label, "help": s.help, "kind": kind,
        "default": to_web(e, &s.env, &default), "choices": choices, "min": s.min, "max": most, "note": note,
        "advanced": s.advanced, "only": s.only,
    })
}

/// A Loom package's card says how long a conversation it was made for, so that is what the page
/// offers and calls the usual one. False: the saved value isn't one of them, and doesn't run.
fn offer_context(
    setting: &mut Value,
    e: &Engine,
    s: &halos::engine::Setting,
    presets: &[loom::Preset],
    usual: Option<&str>,
    saved: Option<&str>,
) -> bool {
    let Some(pick) = loom::pick(presets, &[usual]) else {
        return true;
    };
    let Some(own) = presets
        .iter()
        .find(|p| p.name == pick)
        .and_then(|p| p.context)
    else {
        return true;
    };
    // Another of its setups may take longer ones.
    let longest = presets
        .iter()
        .filter(|p| p.there && !loom::for_other_hardware(&p.name))
        .filter_map(|p| p.context)
        .fold(own, u64::max);
    // Halogen takes its own models' usual length to mean "as the package says", so a package made
    // for longer ones can't be held to that one length.
    let halogen = e.memory.as_ref().is_some_and(|m| m.stretch.is_some());
    let native = Reach::default().native;
    let runs = |n: u64| n <= longest && !(halogen && n == native && own > native);
    let mut lengths: Vec<u64> = s
        .presets
        .iter()
        .filter_map(|p| p.value.parse().ok())
        .filter(|n| runs(*n))
        .chain([own])
        .collect();
    lengths.sort_unstable();
    lengths.dedup();
    let choices: Vec<Value> = lengths
        .iter()
        .map(|n| {
            let n = n.to_string();
            json!({ "value": n, "label": format!("{} tokens", with_commas(&n)) })
        })
        .collect();
    setting["kind"] = json!("choice");
    setting["choices"] = json!(choices);
    setting["default"] = json!(own.to_string());
    setting["max"] = json!(longest);
    saved.and_then(|v| v.parse().ok()).is_none_or(runs)
}

/// The preset of a Loom package is a choice between the ones its card holds, said in plain words.
/// Only those whose files are here: a download from the catalog has the recommended one's alone.
/// The entries are short, to fit a phone, and the line above them says what the recommended one does.
fn offer_presets(setting: &mut Value, presets: &[loom::Preset], usual: Option<&str>) {
    let Some(pick) = loom::pick(presets, &[usual]) else {
        return;
    };
    let Some(main) = presets.iter().find(|p| p.name == pick) else {
        return;
    };
    let tokens = |n: u64| format!("{} tokens", with_commas(&n.to_string()));
    let choices: Vec<Value> = presets
        .iter()
        .filter(|p| p.loads == main.loads || p.there)
        .map(|p| {
            let label = match p.context {
                _ if p.name == pick => format!("{} (recommended)", p.name),
                _ if loom::for_other_hardware(&p.name) => format!("{}: other hardware", p.name),
                Some(n) => format!("{}: {}", p.name, tokens(n)),
                None => p.name.clone(),
            };
            json!({ "value": p.name, "label": label })
        })
        .collect();
    let mut help = "The setups this package's maker made ready.".to_owned();
    let mut says = Vec::new();
    if let Some(n) = main.context {
        says.push(format!("conversations up to {}", tokens(n)));
    }
    match main.requests {
        Some(1) => says.push("1 request at once".into()),
        Some(n) => says.push(format!("{n} requests at once")),
        None => {}
    }
    if !says.is_empty() {
        help += &format!(" The recommended one takes {}.", says.join(", "));
    }
    setting["kind"] = json!("choice");
    setting["choices"] = json!(choices);
    setting["default"] = json!(pick);
    setting["help"] = json!(help);
}

/// The ready-made setups for the chosen model, each with whether it fits this machine.
fn setups_json(e: &Engine, m: &Model, c: &Choice, memory: u64) -> Vec<Value> {
    crate::setups::for_model(e, m)
        .into_iter()
        .map(|s| {
            let tried = Choice {
                settings: s.settings.clone(),
                npu_models: c.npu_models.clone(),
                ..c.clone()
            };
            let values: BTreeMap<&str, String> = s
                .settings
                .iter()
                .map(|(k, v)| (k.as_str(), to_web(e, k, v)))
                .collect();
            json!({
                "id": s.id, "name": s.name, "about": s.about, "values": values, "source": s.source,
                "verdict": crate::estimate::verdict(e, m, &tried, memory),
            })
        })
        .collect()
}

pub(crate) fn with_commas(n: &str) -> String {
    let mut out = String::new();
    for (i, c) in n.chars().enumerate() {
        if i > 0 && (n.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn detail(app: &App, id: &str) -> Answer<Value> {
    let e = app.engine(id).map_err(bad)?;
    let mut c = saved(app, id)?;
    let memory = app.memory_gib();
    let m = c.model.as_deref().and_then(|m| e.model(m).ok());
    let mut settings: Vec<Value> = e
        .settings
        .iter()
        .map(|s| setting_json(&e, m, s, memory))
        .collect();
    if let Some(m) = m.filter(|m| m.format == Format::Loom)
        && let Some(variable) = e.loom_preset_variable()
        && let Some(presets) = loom::presets(&model::folder_in(&app.env.models, &e, m))
    {
        let mut usual = m.env.get(&variable).cloned();
        usual = usual.or_else(|| m.defaults_for(memory).remove(&variable));
        if let Some(setting) = settings.iter_mut().find(|s| s["key"] == variable.as_str()) {
            offer_presets(setting, &presets, usual.as_deref());
        }
        // One the package doesn't have isn't what runs, so it isn't shown as chosen.
        let there = |v: &String| presets.iter().any(|p| &p.name == v);
        if c.settings.get(&variable).is_some_and(|v| !there(v)) {
            c.settings.remove(&variable);
        }
        if let Some(context) = e.memory.as_ref().map(|x| &x.context)
            && let Some(s) = e.settings.iter().find(|s| &s.env == context)
            && let Some(setting) = settings.iter_mut().find(|v| v["key"] == context.as_str())
        {
            let chosen = c.settings.get(&variable).or(usual.as_ref());
            let saved = c.settings.get(context).map(String::as_str);
            if !offer_context(setting, &e, s, &presets, chosen.map(String::as_str), saved) {
                c.settings.remove(context);
            }
        }
    }
    let mut modes = vec![
        json!({ "id": "gpu", "name": "Graphics chip only", "npu": false,
        "text": "The whole engine runs on the GPU. Right for most people." }),
    ];
    let npu: Vec<Value> = e
        .npu
        .iter()
        .flat_map(|n| &n.models)
        .map(|m| {
            let (job, one) = crate::makers::helper_job(&e, &m.id).unwrap_or(("other", false));
            json!({
                "id": m.id,
                "name": m.name,
                "about": m.about,
                "job": job,
                "one": one,
                "memory_gib": m.download_gib,
                "installed": models::installed(app, &e, m),
            })
        })
        .collect();
    if let Some(n) = &e.npu {
        modes.push(
            json!({ "id": "both", "name": "Graphics chip and NPU", "text": n.about, "npu": true }),
        );
    }
    let mut out = serde_json::to_value(summary(app, &e)).map_err(anyhow::Error::from)?;
    out["config"] = json!(web_config(&e, &c));
    out["settings"] = json!(settings);
    out["modes"] = json!(modes);
    out["npu_models"] = json!(npu);
    out["estimate"] = estimate_here(app, &e, m, &c);
    out["setups"] = json!(m.map_or_else(Vec::new, |m| setups_json(&e, m, &c, memory)));
    out["shareable"] = json!(crate::setups::shareable(&e));
    // Settings that decide memory: a setup that leaves one out means the recommended value.
    out["sizing"] = json!(e.memory.as_ref().map_or_else(Vec::new, |s| {
        let more = [&s.compact, &s.batch];
        [&s.context, &s.pool, &s.slots]
            .into_iter()
            .chain(more.into_iter().flatten())
            .collect()
    }));
    out["model_repo"] = json!(m.map(|m| &m.repo));
    out["memory_gib"] = json!(crate::estimate::installed_gib(memory));
    out["recommended"] = json!(m.map(|m| recall::recommended(app, &e, m, &c)));
    out["remembered"] = recall::remembered(app, &e, m);
    Ok(out)
}

// ---- Routes --------------------------------------------------------------------------------------------

type Json_ = Answer<Json<Value>>;

pub async fn get(State(app): State<Shared>, _: Admin, UrlPath(id): UrlPath<String>) -> Json_ {
    blocking(move || detail(&app, &id).map(Json)).await
}

pub async fn estimate_route(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
    Body(w): Body<WebConfig>,
) -> Json_ {
    blocking(move || {
        let e = app.engine(&id).map_err(bad)?;
        let c = choice(&e, w).map_err(bad)?;
        let m = c.model.as_deref().and_then(|m| e.model(m).ok());
        Ok(Json(estimate_here(&app, &e, m, &c)))
    })
    .await
}

pub(crate) fn must_be_here(app: &App, e: &Engine, c: &Choice) -> Answer<()> {
    let main = c.model.as_deref().and_then(|m| e.model(m).ok());
    let npu = e.npu_files_for(&c.npu_models).map_err(bad)?;
    for m in main.into_iter().chain(npu) {
        if !models::installed(app, e, m) {
            return refuse(
                StatusCode::BAD_REQUEST,
                format!("{} isn't on this machine yet. Download it first.", m.name),
            );
        }
    }
    Ok(())
}

pub async fn set_config(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
    Body(w): Body<WebConfig>,
) -> Json_ {
    blocking(move || {
        let e = app.engine(&id).map_err(bad)?;
        let c = choice(&e, w).map_err(bad)?;
        must_be_here(&app, &e, &c)?;
        // Such as a conversation longer than this model can take.
        let m = c.model.as_deref().and_then(|m| e.model(m).ok());
        unit::variables(&e, m, &c, "", app.memory_gib()).map_err(bad)?;
        let cache = unit::keeps_cache(&e, &c);
        if let Some(m) = c.model.as_deref().and_then(|m| e.model(m).ok())
            && saved(&app, &id)?.model != c.model
        {
            must_be_able(&app, &e, m)?;
            crate::accept::check(&app, m)?;
        }
        let current = saved(&app, &id)?;
        if current.model != c.model {
            recall::keep(&app, &id, &current);
        }
        recall::dismiss(&app);
        let active = app.change_config(|conf| {
            conf.engines.insert(id.clone(), c);
            conf.active.as_deref() == Some(id.as_str())
        })?;
        let busy = lock(&app.engine.op)
            .as_ref()
            .is_some_and(|o| o.engine == id);
        let restarted = active || busy;
        if restarted {
            launch(&app, &id)?;
        } else if !cache {
            // Turned off means gone, not gone at the next start.
            model::prepare_cache(&app.env.models, &id, false)?;
        }
        Ok(Json(json!({ "restarted": restarted })))
    })
    .await
}

/// The recommended settings for a model on this machine.
pub fn fresh_choice(app: &App, e: &Engine, m: &Model, npu_models: Vec<String>) -> Choice {
    let mut c = Choice {
        model: Some(m.id.clone()),
        npu_models,
        ..Default::default()
    };
    fit(app, e, m, &mut c);
    c
}

/// The settings that make a model fit this machine, where the usual ones don't.
pub(crate) fn fit(app: &App, e: &Engine, m: &Model, c: &mut Choice) {
    let est = estimate_here(app, e, Some(m), c);
    if m.format == Format::Native
        && let Some(fix) = est["fix"].as_object()
    {
        c.settings = fix
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect();
    }
}

#[derive(Deserialize)]
pub struct Use {
    model: String,
}

pub async fn use_model(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
    Body(b): Body<Use>,
) -> Json_ {
    blocking(move || {
        let e = app.engine(&id).map_err(bad)?;
        let m = e.model(&b.model).map_err(bad)?;
        must_be_able(&app, &e, m)?;
        let current = saved(&app, &id)?;
        // The settings this model had, else the recommended ones.
        let c = recall::picked(&app, &e, m, &current)?;
        must_be_here(&app, &e, &c)?;
        crate::accept::check(&app, m)?;
        recall::keep(&app, &id, &current);
        recall::dismiss(&app);
        crate::mesh::note_chat_model(&app, m)?;
        app.change_config(|conf| conf.engines.insert(id.clone(), c))?;
        launch(&app, &id)?;
        Ok(Json(json!({})))
    })
    .await
}

/// Starts what ran last again, with the settings it ran with.
pub async fn go_back(State(app): State<Shared>, _: Admin, UrlPath(_id): UrlPath<String>) -> Json_ {
    blocking(move || {
        let Some(last) = app.config()?.last_worked else {
            return refuse(StatusCode::NOT_FOUND, "No model has run here yet.");
        };
        let e = app.engine(&last.engine).map_err(bad)?;
        must_be_here(&app, &e, &last.choice)?;
        if let Some(m) = last.choice.model.as_deref().and_then(|m| e.model(m).ok()) {
            crate::accept::check(&app, m)?;
        }
        recall::keep(&app, &e.id, &saved(&app, &e.id)?);
        recall::dismiss(&app);
        app.change_config(|conf| conf.engines.insert(e.id.clone(), last.choice))?;
        launch(&app, &e.id)?;
        Ok(Json(json!({})))
    })
    .await
}

pub async fn act(
    State(app): State<Shared>,
    _: Admin,
    UrlPath((id, action)): UrlPath<(String, String)>,
) -> Json_ {
    blocking(move || {
        let e = app.engine(&id).map_err(bad)?;
        if matches!(action.as_str(), "start" | "restart")
            && let Some(m) = saved(&app, &id)?.model
            && let Ok(m) = e.model(&m)
        {
            crate::accept::check(&app, m)?;
        }
        match action.as_str() {
            "start" | "restart" => {
                recall::dismiss(&app);
                launch(&app, &id)?;
            }
            "stop" => stop_now(&app, &id)?,
            _ => return refuse(StatusCode::NOT_FOUND, "halOS doesn't know that action."),
        }
        Ok(Json(json!({})))
    })
    .await
}

#[derive(Deserialize)]
pub struct Lines {
    lines: Option<usize>,
}

pub async fn logs(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(_id): UrlPath<String>,
    Query(q): Query<Lines>,
) -> Json_ {
    blocking(move || {
        let text = crate::logs::engine_page(&app, q.lines.unwrap_or(300).min(5000));
        Ok(Json(json!({ "text": text })))
    })
    .await
}

/// The command that would start the same container, to read. The API key isn't in it.
pub async fn command(State(app): State<Shared>, _: Admin, UrlPath(id): UrlPath<String>) -> Json_ {
    blocking(move || {
        let e = app.engine(&id).map_err(bad)?;
        let c = saved(&app, &id)?;
        let m = c.model.as_deref().and_then(|m| e.model(m).ok());
        let mut env = unit::variables(&e, m, &c, "(kept secret)", app.memory_gib()).map_err(bad)?;
        if let Some(m) = m {
            let folder = model::folder_in(&app.env.models, &e, m);
            loom::name_preset(&mut env, &e, Some(m), &c, &folder);
        }
        let env: Vec<String> = env
            .iter()
            .map(|(k, v)| format!("--env={k}={}", quoted(v)))
            .collect();
        let args = podman_args(&app, &e, &c, &env.join("\n"));
        Ok(Json(
            json!({ "text": format!("podman {}", args.join(" \\\n  ")) }),
        ))
    })
    .await
}

fn quoted(v: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._:,@+-".contains(c);
    if !v.is_empty() && v.chars().all(plain) {
        v.into()
    } else {
        format!("'{}'", v.replace('\'', "'\\''"))
    }
}

/// At the start of the service: nothing is known yet, so look before the first page asks.
pub fn first_look(app: &App) {
    if app.env.dev() && !Path::new(&app.env.secure).exists() {
        let _ = std::fs::create_dir_all(&app.env.secure);
    }
    watch(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_words_are_the_engines_own() {
        let id = "c".repeat(64);
        let log = format!(
            "flash_serve-loom: prepare failed: executable.c:304: UNIMPLEMENTED\n\
             halogen: the engine exited after 10s without listening.\n\
             container died {id} (image=ghcr.io/x, name=halos-engine-main)\n\
             volume remove {id}\n\
             halos-engine-main\n\
             volume create {id}\n\
             image pull {id} ghcr.io/x\n\
             {id}\n"
        );
        let own = own_words(&log, "halos-engine-main", 40);
        assert_eq!(own.lines().count(), 2, "{own}");
        assert!(reason(&own).unwrap().contains("prepare failed"));
        assert_eq!(own_words("a\nb\nc\n", "x", 2), "b\nc\n");
    }

    #[test]
    fn says_in_plain_words_what_it_knows() {
        let log = "0.00.141.767 E llama_model_load: error loading model: unknown model architecture: 'dory2'\n\
                   0.00.141.788 E srv    load_model: failed to load model\n\
                   0.00.142.894 E srv  server_run_i: exiting due to model loading error\n";
        let said = stopped("llama.cpp", log).unwrap();
        assert!(
            said.contains("can't run this kind of model (dory2)"),
            "{said}"
        );
        // Another engine's own lines since: that older one says nothing about it.
        let later = format!("{log}{}", "loading\n".repeat(8));
        assert_eq!(
            stopped("Halogen", &later).unwrap(),
            "Halogen stopped. Its last words: loading"
        );
    }

    #[test]
    fn a_package_that_cant_be_opened_says_what_to_do() {
        let says = |line: &str| stopped("Halogen", line).unwrap();
        let preset = says(
            "flash_serve-loom: package load failed: card.c:226: INVALID_ARGUMENT; select a preset explicitly (3 choices)",
        );
        assert!(preset.contains("pick one under Preset"), "{preset}");
        assert!(preset.ends_with("(3 choices)"), "{preset}");
        let memory = says("flash_serve-loom: prepare failed: RESOURCE_EXHAUSTED; out of memory");
        assert!(memory.contains("Choose a smaller model"), "{memory}");
        let other = says("loom: Qwen can't run here: UNIMPLEMENTED");
        assert!(
            other.contains("go back to the one that ran before"),
            "{other}"
        );
        for plain in ["halogen: no checkpoint", "loom: loom-serve stopped with 1"] {
            assert!(says(plain).starts_with("Halogen stopped."), "{plain}");
        }
    }

    #[test]
    fn only_admins_read_why_an_engine_failed() {
        let failed = |state| Summary {
            id: "halogen".into(),
            name: "Halogen".into(),
            description: String::new(),
            version: String::new(),
            experimental: false,
            issues_url: String::new(),
            audio: false,
            state,
            active: true,
            message: "Halogen stopped. Its last words: key=abc at /secret/path".into(),
            model: None,
            model_name: String::new(),
            images: false,
            images_off: false,
            context: None,
            since: None,
            load_seconds: None,
            installed: true,
            disk: 0,
            installing: false,
            install_error: String::new(),
            go_back: None,
        };
        let shown = failed("failed").for_everyone().message;
        assert_eq!(
            shown,
            "Halogen isn't running. An admin can see why in halOS."
        );
        // What it does while it starts is for everyone.
        assert!(
            failed("starting")
                .for_everyone()
                .message
                .contains("last words")
        );
    }

    #[test]
    fn the_log_line_that_matters() {
        let log = "halogen: starting\nhalogen: HALOGEN_X=1 is not a mode: use off\n  a detail\nhalogen: the engine exited after 0s without listening.\n";
        assert_eq!(
            reason(log).unwrap(),
            "halogen: HALOGEN_X=1 is not a mode: use off"
        );
        assert_eq!(reason(""), None);
    }

    #[test]
    fn each_engine_has_its_own_projects_issues() {
        let halogen = Engine::parse(include_str!("../../../../engines/halogen.json")).unwrap();
        let llama = Engine::parse(include_str!("../../../../engines/llama.json")).unwrap();
        for (e, repo) in [
            (halogen, "peonist-ai/halogen-flash-server"),
            (llama, "ggml-org/llama.cpp"),
            (halos::audio::engine(), "0xShug0/audio.cpp"),
            (halos::images::engine(), "leejet/stable-diffusion.cpp"),
        ] {
            assert_eq!(e.issues_url(), format!("https://github.com/{repo}/issues"));
        }
    }

    #[test]
    fn switches_and_unknown_names() {
        let e = Engine::parse(include_str!("../../../../engines/halogen.json")).unwrap();
        let web = |values: &[(&str, &str)], extra: &[(&str, &str)]| WebConfig {
            model: Some("qwen3.8-27b".into()),
            values: values
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            extra: extra
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            mode: "gpu".into(),
            npu_models: vec!["decider-0.8b".into()],
        };
        let c = choice(&e, web(&[("HALOGEN_KV8", "1"), ("HALOGEN_CTX", "")], &[])).unwrap();
        assert_eq!(c.settings["HALOGEN_KV8"], "on");
        assert!(c.settings.len() == 1 && c.npu_models.is_empty());
        assert_eq!(web_config(&e, &c).values["HALOGEN_KV8"], "1");
        assert!(choice(&e, web(&[], &[("HALOGEN_ROPE_YARN", "2")])).is_ok());
        for bad in [
            "PATH",
            "HALOGEN_CTX",
            "HALOGEN_API_KEY",
            "HALOGEN_CHECKPOINT",
        ] {
            assert!(choice(&e, web(&[], &[(bad, "1")])).is_err(), "{bad}");
        }
        assert_eq!(with_commas("1048576"), "1,048,576");
    }

    #[test]
    fn a_loom_package_is_offered_the_lengths_it_was_made_for() {
        let e = Engine::parse(include_str!("../../../../engines/halogen.json")).unwrap();
        let context = e.setting("HALOGEN_CTX").unwrap();
        let offered = |capacity: u64, saved: Option<&str>| {
            let preset = loom::Preset {
                name: "chat".into(),
                context: Some(capacity),
                requests: None,
                loads: Default::default(),
                there: false,
            };
            let mut s = setting_json(&e, None, context, 128);
            let kept = offer_context(&mut s, &e, context, &[preset], None, saved);
            let values: Vec<String> = s["choices"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["value"].as_str().unwrap().to_owned())
                .collect();
            (
                values.join(" "),
                s["default"].as_str().unwrap().to_owned(),
                kept,
            )
        };
        // Halogen would start a package made for more at its full length if told 262144.
        let (values, usual, kept) = offered(1048576, Some("262144"));
        assert_eq!(values, "32768 65536 131072 524288 1048576");
        assert_eq!((usual.as_str(), kept), ("1048576", false));
        assert!(offered(1048576, Some("524288")).2);
        // Nothing longer than the package was made for.
        let (values, usual, kept) = offered(40960, Some("1048576"));
        assert_eq!((values.as_str(), usual.as_str()), ("32768 40960", "40960"));
        assert!(!kept);
        assert_eq!(
            offered(262144, Some("262144")),
            ("32768 65536 131072 262144".into(), "262144".into(), true)
        );
    }
}
