//! Loads the model that an app asks for. Off until an admin turns it on.
//!
//! One model runs at a time, so a request for another one waits here. Answers that are being
//! written are finished first. While others use the loaded model it keeps its place, but not for
//! longer than the time the admin set, so nobody waits forever and two people can't make the
//! machine swap without end. A model that doesn't start gives way to the one before.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::config::Choice;
use halos::engine::{Engine, Model};
use halos::remember::{self, Remembered, Setup};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, Fail, blocking, lock, now, refuse};
use crate::auth::{Admin, Caller, Role};
use crate::recall::{self, Fallback};
use crate::{Body, Shared, accept, engines, estimate, idle, machine, models, selftest, speed};

/// How long a loaded model keeps its place while others use it, unless the admin says otherwise.
const KEEP: u64 = 5;
/// The longest that can be set: an hour.
const LONGEST: u64 = 60;
/// Somebody else who used the model this long ago still counts as using it, in seconds: an app
/// that works on a task pauses between its requests.
const QUIET: u64 = 60;
/// How long a model that didn't start isn't tried again, in seconds.
const SULK: u64 = 600;
/// As long as a request waits for a sleeping model.
const PATIENCE: Duration = Duration::from_secs(45 * 60);

/// What the admin chose. Kept with the other settings of the web service.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub on: bool,
    /// Only requests of admins load another model.
    pub admins_only: bool,
    /// Minutes.
    pub keep: u64,
    /// Models that no request may load, by id. New downloads may be.
    pub off: BTreeSet<String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            on: false,
            admins_only: false,
            keep: KEEP,
            off: BTreeSet::new(),
        }
    }
}

/// What is known of a model that ran here.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Known {
    /// What the engine called it.
    name: String,
    /// The settings it last ran with. Kept for an older halOS, which reads them from here.
    choice: Choice,
}

impl Known {
    pub fn choice(&self) -> &Choice {
        &self.choice
    }
}

struct Waiter {
    id: u64,
    /// "engine/model". None: whatever is loaded next will do.
    key: Option<String>,
    who: String,
    /// The lowest is next: the time of arrival, earlier for higher presets.
    order: u64,
    since: u64,
    /// Whether its model may be loaded for it. Not for a standard user where only admins load.
    loads: bool,
    /// It came while its model was there, and waits so that another gets its turn.
    held: bool,
}

#[derive(Default)]
struct Now {
    /// Requests that use the loaded model.
    using: usize,
    /// Who used it, and when their last request ended.
    used: HashMap<String, u64>,
    waiting: Vec<Waiter>,
    last: u64,
    /// The model that is being loaded.
    to: Option<String>,
    /// Models that didn't start, and when.
    failed: HashMap<String, u64>,
}

#[derive(Default)]
pub struct Switcher {
    now: Mutex<Now>,
    /// Whether an engine's container is here, by image.
    images: Mutex<HashMap<String, (Instant, bool)>>,
}

/// A request that uses the loaded model, until this goes.
pub struct Using {
    app: Arc<App>,
    who: String,
}

impl Drop for Using {
    fn drop(&mut self) {
        let mut n = lock(&self.app.switch.now);
        n.using -= 1;
        n.used.insert(std::mem::take(&mut self.who), now());
    }
}

fn take(app: &Arc<App>, n: &mut Now, who: &str) -> Using {
    n.using += 1;
    Using {
        app: app.clone(),
        who: who.to_owned(),
    }
}

/// A place among those who wait, which is given up when this goes.
pub struct Ticket {
    app: Arc<App>,
    id: u64,
    key: Option<String>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        lock(&self.app.switch.now)
            .waiting
            .retain(|w| w.id != self.id);
    }
}

/// The name an app gave a model of this machine, to be put into the request as the engine's own.
#[derive(Clone)]
pub struct Asked(pub String);

/// What to do with a request that writes.
pub enum Way {
    /// The loaded model answers it.
    Go(Option<Using>, Option<Asked>),
    /// It waits for a model.
    Wait(Ticket, Option<Asked>),
    Refused(Response),
}

/// The paths that are answered by the model a request names.
pub fn writes(path: &str) -> bool {
    matches!(
        path,
        "/v1/chat/completions" | "/v1/completions" | "/v1/messages" | "/v1/responses"
    )
}

pub fn settings(app: &App) -> Settings {
    app.web(|w| w.switching.clone()).unwrap_or_default()
}

/// The minutes and seconds of real life are shorter while developing.
fn minutes(app: &App, m: u64) -> u64 {
    m * if app.env.dev() { 1 } else { 60 }
}

fn quiet_for(app: &App) -> u64 {
    if app.env.dev() { 2 } else { QUIET }
}

// ---- The models ---------------------------------------------------------------------------------

fn key(engine: &str, model: &str) -> String {
    format!("{engine}/{model}")
}

/// A model on this machine that writes.
struct Offer {
    key: String,
    engine: Arc<Engine>,
    model: Model,
    /// What the engine calls it, if halOS knows. Else its id.
    name: String,
    /// Why no request can load it.
    why_not: Option<&'static str>,
}

/// An engine came or went: looks at the drive again next time.
pub fn forget_images(app: &App) {
    lock(&app.switch.images).clear();
}

fn has_image(app: &App, e: &Engine) -> bool {
    let mut kept = lock(&app.switch.images);
    match kept.get(&e.image) {
        Some((at, here)) if at.elapsed() < Duration::from_secs(30) => *here,
        _ => {
            let here = engines::has_image(app, e);
            kept.insert(e.image.clone(), (Instant::now(), here));
            here
        }
    }
}

/// The name in the engine file, for an engine that is told what to call its model.
fn told_name<'a>(e: &Engine, m: &'a Model) -> Option<&'a String> {
    m.env.get(&e.gguf.as_ref()?.name)
}

/// The settings a model is loaded with: the ones its engine is set to, else the ones it last
/// worked with, else the recommended ones. Never ones that didn't start. The NPU stays as it is:
/// apps that use its models didn't ask for a change.
fn choice_for(app: &App, r: &Remembered, e: &Engine, m: &Model) -> Answer<Choice> {
    let conf = app.config()?;
    let saved = conf.engines.get(&e.id).cloned().unwrap_or_default();
    let known = r.for_request(&conf, &e.id, &m.id);
    if known.as_ref() == Some(&saved) {
        return Ok(saved);
    }
    Ok(match known {
        Some(c) => Choice {
            npu_models: saved.npu_models,
            ..remember::still_good(e, c)
        },
        None => engines::fresh_choice(app, e, m, saved.npu_models),
    })
}

fn offers(app: &App, set: &Settings) -> Answer<Vec<Offer>> {
    let known = app.web(|w| w.known_models.clone())?;
    let remembered = recall::read(app);
    let mut all = Vec::new();
    for e in app.engines() {
        for m in &e.models {
            if m.makes_audio() || !models::installed(app, &e, m) {
                continue;
            }
            let key = key(&e.id, &m.id);
            let name = told_name(&e, m)
                .or_else(|| known.get(&key).map(|k| &k.name))
                .unwrap_or(&m.id)
                .clone();
            let why_not = if set.off.contains(&m.id) {
                Some("off")
            } else if accept::check(app, m).is_err() {
                Some("accept")
            } else if !has_image(app, &e) {
                Some("engine")
            } else if !known.contains_key(&key)
                && estimate::verdict(
                    &e,
                    m,
                    &choice_for(app, &remembered, &e, m)?,
                    app.memory_gib(),
                ) == "too_big"
            {
                Some("too_big")
            } else {
                None
            };
            all.push(Offer {
                key,
                engine: e.clone(),
                model: m.clone(),
                name,
                why_not,
            });
        }
    }
    once(app, &mut all)?;
    // A name that means two models is no name: each goes by its id then.
    let shared: Vec<bool> = all
        .iter()
        .map(|a| {
            all.iter().any(|b| {
                b.key != a.key
                    && (b.name.eq_ignore_ascii_case(&a.name)
                        || b.model.id.eq_ignore_ascii_case(&a.name))
            })
        })
        .collect();
    for (o, shared) in all.iter_mut().zip(shared) {
        if shared {
            o.name = o.model.id.clone();
        }
    }
    Ok(all)
}

/// A model that two engines run from one folder is one model: on the engine that runs now, else on
/// one that can load it, the proven one first.
fn once(app: &App, all: &mut Vec<Offer>) -> Answer<()> {
    let active = app.config()?.active;
    let rank = |o: &Offer| {
        let other = active.as_deref() != Some(o.engine.id.as_str());
        (other, o.why_not.is_some(), o.engine.experimental)
    };
    let keep: Vec<bool> = all
        .iter()
        .enumerate()
        .map(|(i, a)| {
            !all.iter().enumerate().any(|(j, b)| {
                i != j
                    && a.model.id == b.model.id
                    && (a.model.borrowed || b.model.borrowed)
                    && (rank(b), j) < (rank(a), i)
            })
        })
        .collect();
    let mut keep = keep.into_iter();
    all.retain(|_| keep.next().unwrap_or(true));
    Ok(())
}

/// The name, and what stands behind a colon after it: an adapter of the model.
fn split(wanted: &str) -> [&str; 2] {
    match wanted.rsplit_once(':') {
        Some((base, _)) => [wanted, base],
        None => [wanted, wanted],
    }
}

/// The model a request means: by its id, else by the engine's name for it. Of two, the one of the
/// engine that runs.
fn find<'a>(all: &'a [Offer], wanted: &str, running: &str) -> Option<&'a Offer> {
    split(wanted).into_iter().find_map(|w| {
        let by = |name: fn(&Offer) -> &str| {
            let mut found = all.iter().filter(move |o| name(o).eq_ignore_ascii_case(w));
            let first = found.next()?;
            Some(
                std::iter::once(first)
                    .chain(found)
                    .find(|o| o.engine.id == running)
                    .unwrap_or(first),
            )
        };
        by(|o| &o.model.id).or_else(|| by(|o| &o.name))
    })
}

/// The model that runs or would: its key, and all that apps may call it.
struct Loaded {
    engine: String,
    key: String,
    names: Vec<String>,
    state: &'static str,
}

fn loaded(app: &App) -> Option<Loaded> {
    let conf = app.config().ok()?;
    let e = app.engine(conf.active.as_deref()?).ok()?;
    let choice = conf.engines.get(&e.id)?;
    let m = e.model(choice.model.as_deref()?).ok()?;
    let key = key(&e.id, &m.id);
    let summary = engines::summary(app, &e);
    let known = app.web(|w| w.known_models.get(&key).map(|k| k.name.clone()));
    let mut names = vec![m.id.clone(), summary.model_name.clone()];
    names.extend(told_name(&e, m).cloned());
    names.extend(known.ok().flatten());
    names.retain(|n| !n.is_empty());
    Some(Loaded {
        engine: e.id.clone(),
        key,
        names,
        state: summary.state,
    })
}

impl Loaded {
    fn is(&self, wanted: &str) -> bool {
        split(wanted)
            .iter()
            .any(|w| self.names.iter().any(|n| n.eq_ignore_ascii_case(w)))
    }
}

/// The engine calls the loaded model `name`: what to send in place of what the app wrote, if it
/// wrote something else.
pub fn engines_name(app: &App, asked: &Asked) -> Option<String> {
    let l = loaded(app)?;
    let name = lock(&app.engine.live).model_name.clone();
    if name.is_empty() || !l.is(&asked.0) || asked.0 == name {
        return None;
    }
    match asked.0.rsplit_once(':') {
        // All of it is a name of the model.
        _ if l.names.iter().any(|n| n.eq_ignore_ascii_case(&asked.0)) => Some(name),
        Some((base, adapter)) if base != name => Some(format!("{name}:{adapter}")),
        _ => None,
    }
}

// ---- Which way a request goes -------------------------------------------------------------------

/// Whether the one who has waited for another model since `since` has waited long enough.
fn turn_over(app: &App, since: u64, keep: u64, at: u64) -> bool {
    // The loaded model has its time from when it was ready.
    let from = engines::running_since(app).map_or(since, |r| r.max(since));
    at >= from + minutes(app, keep)
}

/// The next to get the model they asked for, among those who wait for another than the loaded one.
fn head<'a>(n: &'a Now, loaded: &str) -> Option<&'a Waiter> {
    n.waiting
        .iter()
        .filter(|w| w.loads && w.key.as_deref().is_some_and(|k| k != loaded))
        .min_by_key(|w| (w.order, w.id))
}

fn join(
    app: &Arc<App>,
    n: &mut Now,
    key: Option<String>,
    who: &str,
    rank: u64,
    (loads, held): (bool, bool),
) -> Ticket {
    n.last += 1;
    let since = now();
    n.waiting.push(Waiter {
        id: n.last,
        key: key.clone(),
        who: who.to_owned(),
        order: since.saturating_sub(rank * 60),
        since,
        loads,
        held,
    });
    Ticket {
        app: app.clone(),
        id: n.last,
        key,
    }
}

pub fn said(status: StatusCode, text: String) -> Response {
    let code = if status == StatusCode::SERVICE_UNAVAILABLE {
        "server_error"
    } else {
        "invalid_request_error"
    };
    let error = json!({ "type": "error", "error": { "message": text, "type": code } });
    (status, Json(error)).into_response()
}

fn why_refused(name: &str, why: &str) -> (StatusCode, String) {
    match why {
        "off" => (
            StatusCode::FORBIDDEN,
            format!("An admin doesn't let requests load {name}."),
        ),
        "accept" => (
            StatusCode::FORBIDDEN,
            format!("An admin has to accept {name}'s warning or terms in halOS first."),
        ),
        "too_big" => (
            StatusCode::FORBIDDEN,
            format!("{name} doesn't fit this machine with its settings."),
        ),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("The engine for {name} isn't installed. An admin has to start it once."),
        ),
    }
}

/// Which way a request goes. Call it only while switching is on.
pub fn way(app: &Shared, who: &Caller, rank: u64, body: &[u8]) -> Answer<Way> {
    #[derive(Deserialize)]
    struct Names {
        model: Option<String>,
    }
    let set = settings(app);
    let wanted = serde_json::from_slice::<Names>(body)
        .ok()
        .and_then(|n| n.model)
        .filter(|m| !m.is_empty());
    let asked = wanted.clone().map(Asked);
    let me = who.key.clone().unwrap_or_else(|| who.name.clone());
    // Stopped is what an admin wanted: no request starts an engine then.
    if app.config()?.active.is_none() {
        return Ok(Way::Go(None, None));
    }
    let now_loaded = loaded(app);
    let running = now_loaded.as_ref().map_or("", |l| &l.engine);
    // Looked up outside the lock: it asks podman and the disk.
    let is_loaded = |w: &str| now_loaded.as_ref().is_some_and(|l| l.is(w));
    let switching = lock(&app.switch.now).to.is_some();
    let all = if switching || wanted.as_deref().is_some_and(|w| !is_loaded(w)) {
        offers(app, &set)?
    } else {
        Vec::new()
    };
    let other = wanted.as_deref().and_then(|w| find(&all, w, running));
    let loads = !set.admins_only || who.role == Role::Admin;
    let mut n = lock(&app.switch.now);
    // A load began while the models weren't looked up: once more, with them.
    if n.to.is_some() && !switching && wanted.is_some() {
        drop(n);
        return way(app, who, rank, body);
    }
    if n.to.is_none() {
        // The loaded one, or a name that means nothing here, which the loaded one answers.
        let Some(o) = other.filter(|_| !wanted.as_deref().is_some_and(is_loaded)) else {
            // One with no name, or with one that means nothing here, keeps the model busy too.
            let waits = now_loaded.as_ref().is_some_and(|l| {
                head(&n, &l.key).is_some_and(|h| turn_over(app, h.since, set.keep, now()))
            });
            let asked = asked.filter(|a| is_loaded(&a.0));
            return Ok(if waits {
                let key = asked
                    .as_ref()
                    .and(now_loaded.as_ref())
                    .map(|l| l.key.clone());
                Way::Wait(join(app, &mut n, key, &me, rank, (loads, true)), asked)
            } else {
                Way::Go(Some(take(app, &mut n, &me)), asked)
            });
        };
        if let Some(why) = o.why_not {
            let (status, text) = why_refused(&o.model.name, why);
            return Ok(Way::Refused(said(status, text)));
        }
    }
    let Some(o) = other else {
        return Ok(Way::Wait(
            join(app, &mut n, None, &me, rank, (loads, false)),
            asked,
        ));
    };
    if let Some(why) = o.why_not {
        let (status, text) = why_refused(&o.model.name, why);
        return Ok(Way::Refused(said(status, text)));
    }
    if set.admins_only && who.role != Role::Admin && n.to.as_deref() != Some(&o.key) {
        let text = format!(
            "{} isn't loaded, and only an admin's requests load another model here.",
            o.model.name
        );
        return Ok(Way::Refused(said(StatusCode::FORBIDDEN, text)));
    }
    let sulk = if app.env.dev() { 5 } else { SULK };
    if n.failed.get(&o.key).is_some_and(|at| now() < at + sulk) {
        let text = format!(
            "{} didn't start a moment ago. An admin can see why in halOS.",
            o.model.name
        );
        let mut r = said(StatusCode::SERVICE_UNAVAILABLE, text);
        r.headers_mut().insert(header::RETRY_AFTER, sulk.into());
        return Ok(Way::Refused(r));
    }
    n.failed.remove(&o.key);
    Ok(Way::Wait(
        join(app, &mut n, Some(o.key.clone()), &me, rank, (loads, false)),
        asked,
    ))
}

/// One look of a waiting request. It loads its model when the time has come. None: it waits on.
fn step(app: &Shared, ticket: &Ticket) -> Answer<Option<Using>> {
    let keep = settings(app).keep;
    let Some(l) = loaded(app) else {
        if lock(&app.switch.now).to.is_some() {
            return Ok(None);
        }
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "The engine was stopped. Start one in halOS.",
        );
    };
    let busy =
        machine::busy(app) || speed::runs(app) || crate::bench::runs(app) || selftest::runs(app);
    let mut n = lock(&app.switch.now);
    let Some(me) = n.waiting.iter().position(|w| w.id == ticket.id) else {
        return Ok(None);
    };
    if let Some(k) = &ticket.key
        && n.failed.contains_key(k)
        && n.to.as_ref() != Some(k)
    {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "The model couldn't start, and the one before is back. An admin can see why in halOS.",
        );
    }
    if n.to.is_some() {
        return Ok(None);
    }
    let at = now();
    let first = head(&n, &l.key).map(|h| (h.key.clone(), h.who.clone(), h.since));
    let here = ticket.key.as_ref().is_none_or(|k| *k == l.key);
    if here {
        // Behind the one whose turn has come.
        let behind = n.waiting[me].held
            && first.is_some_and(|(_, _, since)| turn_over(app, since, keep, at));
        return match l.state {
            _ if behind => Ok(None),
            "running" | "asleep" => {
                let who = n.waiting[me].who.clone();
                n.waiting.remove(me);
                Ok(Some(take(app, &mut n, &who)))
            }
            "starting" | "installing" => Ok(None),
            _ => refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "The model couldn't start. An admin can see why in halOS.",
            ),
        };
    }
    // It came while its model was there, which only an admin's requests can bring back.
    if !n.waiting[me].loads {
        return refuse(
            StatusCode::FORBIDDEN,
            "That model isn't loaded any more, and only an admin's requests load another model here.",
        );
    }
    let Some((Some(key), who, since)) = first else {
        return Ok(None);
    };
    if ticket.key.as_ref() != Some(&key) || n.using > 0 || busy {
        return Ok(None);
    }
    let others = n
        .used
        .iter()
        .any(|(w, last)| *w != who && at < last + quiet_for(app));
    if others && !turn_over(app, since, keep, at) {
        return Ok(None);
    }
    n.to = Some(key.clone());
    drop(n);
    let app = app.clone();
    std::thread::spawn(move || load(&app, &key));
    Ok(None)
}

/// Waits until the model of a ticket is loaded.
pub async fn wait(app: Shared, ticket: Ticket) -> Answer<Using> {
    let end = tokio::time::Instant::now() + PATIENCE;
    let ticket = Arc::new(ticket);
    while tokio::time::Instant::now() < end {
        let (a, t) = (app.clone(), ticket.clone());
        if let Some(using) = blocking(move || step(&a, &t)).await? {
            return Ok(using);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    refuse(
        StatusCode::SERVICE_UNAVAILABLE,
        "The model couldn't be loaded in time. Try again later.",
    )
}

// ---- Loading ------------------------------------------------------------------------------------

/// Waits for a start. False: somebody stopped it or started something else meanwhile.
fn follow(op: &engines::Op) -> bool {
    while !op.over() {
        std::thread::sleep(Duration::from_millis(250));
    }
    !op.was_cancelled()
}

/// Loads a model in place of the one that is there, and brings that one back if it can't.
fn load(app: &Shared, key_: &str) {
    if let Err(e) = swap(app, key_) {
        eprintln!("halosd: {key_} couldn't be loaded on request: {}", e.1);
        lock(&app.switch.now).failed.insert(key_.to_owned(), now());
    }
    let mut n = lock(&app.switch.now);
    n.to = None;
    n.used.clear();
    // Whoever waits for the model that is there now has waited long enough.
    n.waiting.iter_mut().for_each(|w| w.held = false);
}

fn swap(app: &Shared, wanted: &str) -> Answer<()> {
    let (engine, model) = wanted.split_once('/').unwrap_or_default();
    let e = app.engine(engine).map_err(crate::app::bad)?;
    let m = e.model(model).map_err(crate::app::bad)?;
    accept::check(app, m)?;
    let conf = app.config()?;
    let Some(before) = conf.active.clone() else {
        return Ok(());
    };
    let old = conf.engines.get(&before).cloned().unwrap_or_default();
    // Loaded meanwhile.
    if before == e.id && old.model.as_ref() == Some(&m.id) && engines::running(app).is_some() {
        return Ok(());
    }
    let mine = conf.engines.get(&e.id).cloned();
    let choice = choice_for(app, &recall::read(app), &e, m)?;
    if let Some(mine) = &mine {
        recall::keep(app, &e.id, mine);
    }
    recall::set_aside(app, &e.id, &choice);
    app.change_config(|c| c.engines.insert(e.id.clone(), choice.clone()))?;
    println!("halosd: a request loads {} on {}", m.id, e.id);
    // The model that was asked for may be tried the way it last worked. Which one runs instead is
    // decided here: the one that was there.
    let started = engines::begin_with(app, &e.id, Fallback::Own);
    let why = match started {
        Ok(op) => {
            if !follow(&op) {
                return Ok(());
            }
            let conf = app.config()?;
            if conf.active.as_deref() == Some(e.id.as_str()) && engines::running(app).is_some() {
                return Ok(());
            }
            Fail(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("{} didn't start", m.name),
            )
        }
        Err(f) => f,
    };
    // Back to how it was. Not to an engine that was uninstalled meanwhile.
    let back = app.change_config(|c| {
        match mine {
            Some(mine) => c.engines.insert(e.id.clone(), mine),
            None => c.engines.remove(&e.id),
        };
        c.engines.insert(before.clone(), old);
        c.choose(&before)
    })?;
    // Still the request's doing: it changes no files or adapters.
    if back
        && let Ok(op) = engines::begin_with(app, &before, Fallback::Own)
        && follow(&op)
        && engines::running(app).is_some()
    {
        recall::the_one_before_runs(app, &e.id, &m.id);
    }
    Err(why)
}

/// A start of `tried` didn't work and another model runs. If a request for that model would load
/// just what failed, requests for it are held off for a while, as after a load that one of them
/// caused.
pub fn hold_off(app: &App, tried: &Setup) {
    let Ok(e) = app.engine(&tried.engine) else {
        return;
    };
    let Some(Ok(m)) = tried.choice.model.as_deref().map(|m| e.model(m)) else {
        return;
    };
    let Ok(again) = choice_for(app, &recall::read(app), &e, m) else {
        return;
    };
    if again.settings == tried.choice.settings && again.extra == tried.choice.extra {
        lock(&app.switch.now)
            .failed
            .insert(key(&e.id, &m.id), now());
    }
}

/// The engine runs: keeps what it calls its model, and the settings, for the next request that
/// asks for it.
pub fn learn(app: &App, e: &Engine, name: &str) {
    if name.is_empty() {
        return;
    }
    let Some(choice) = app.config().ok().and_then(|mut c| c.engines.remove(&e.id)) else {
        return;
    };
    let Some(model) = &choice.model else { return };
    let key = key(&e.id, model);
    lock(&app.switch.now).failed.remove(&key);
    let known = Known {
        name: name.to_owned(),
        choice,
    };
    if app
        .web(|w| w.known_models.get(&key) == Some(&known))
        .unwrap_or(true)
    {
        return;
    }
    if let Err(f) = app.change_web(|w| {
        w.known_models.insert(key, known);
        Ok(())
    }) {
        eprintln!("halosd: {}", f.1);
    }
}

// ---- The list of models ---------------------------------------------------------------------------

/// The engine's list with the models a request of this caller can load added. None: as always.
pub fn list(app: &App, who: &Caller) -> Answer<Option<Value>> {
    let set = settings(app);
    if !set.on || (set.admins_only && who.role != Role::Admin) {
        return Ok(None);
    }
    if app.config()?.active.is_none() {
        return Ok(None);
    }
    let l = loaded(app);
    let conf = app.config()?;
    let engine = conf.active.as_deref().and_then(|id| app.engine(id).ok());
    let own = engine.as_ref().and_then(|e| match idle::nap(app, &e.id) {
        Some(nap) => Some(nap.models),
        None => engines::running(app).and_then(|(e, _)| engines::models_list(app, &e)),
    });
    let mut list = own.unwrap_or_else(|| json!({ "object": "list", "data": [] }));
    // The loaded model's adapters, where the engine doesn't list them itself.
    if let Some(e) = &engine
        && let Some(on) = crate::adapters::told_per_request(app, e)
    {
        list = crate::adapters::listed(list, &on);
    }
    let Some(data) = list["data"].as_array_mut() else {
        return Ok(None);
    };
    for o in offers(app, &set)? {
        let here = l.as_ref().is_some_and(|l| l.key == o.key) && !data.is_empty();
        if o.why_not.is_none() && !here && !data.iter().any(|m| m["id"] == o.name.as_str()) {
            data.push(json!({ "id": o.name, "object": "model", "owned_by": "halos" }));
        }
    }
    Ok(Some(list))
}

// ---- Routes ---------------------------------------------------------------------------------------

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let set = settings(&app);
        let all = offers(&app, &set)?;
        let models: Vec<Value> = all
            .iter()
            .map(|o| {
                json!({ "key": o.model.id, "name": o.model.name, "call": o.name, "engine": o.engine.name,
                    "allowed": !set.off.contains(&o.model.id), "why_not": o.why_not.filter(|w| *w != "off") })
            })
            .collect();
        let n = lock(&app.switch.now);
        let loading = n.to.as_ref().and_then(|k| all.iter().find(|o| o.key == *k));
        Ok(Json(json!({
            "on": set.on, "admins_only": set.admins_only, "keep": set.keep, "models": models,
            "waiting": n.waiting.len(), "loading": loading.map(|o| &o.model.name),
        })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Set {
    on: bool,
    admins_only: bool,
    keep: u64,
    off: BTreeMap<String, bool>,
}

pub async fn set(State(app): State<Shared>, _: Admin, Body(b): Body<Set>) -> Answer<Json<Value>> {
    if b.keep > LONGEST {
        return refuse(StatusCode::BAD_REQUEST, "Choose an hour at most.");
    }
    blocking(move || {
        app.change_web(|w| {
            let s = &mut w.switching;
            (s.on, s.admins_only, s.keep) = (b.on, b.admins_only, b.keep);
            // Only what the page changed, so that models it didn't show stay as they were.
            for (key, off) in b.off.into_iter().take(1000) {
                if off {
                    s.off.insert(key);
                } else {
                    s.off.remove(&key);
                }
            }
            Ok(())
        })?;
        lock(&app.switch.now).failed.clear();
        Ok(Json(json!({})))
    })
    .await
}

/// The request with another name under "model", and nothing else changed: engines keep what they
/// read before, which only works while the rest stays byte for byte.
pub fn renamed(body: &[u8], name: &str) -> Option<Vec<u8>> {
    let name = serde_json::to_vec(name).ok()?;
    // Where the string that starts at `i` ends.
    let end = |mut i: usize| {
        i += 1;
        while i < body.len() {
            match body[i] {
                b'\\' => i += 2,
                b'"' => return Some(i + 1),
                _ => i += 1,
            }
        }
        None
    };
    let next = |mut i: usize| {
        while body.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        i
    };
    let (mut out, mut copied, mut i, mut depth) = (Vec::new(), 0, 0, 0u32);
    while i < body.len() {
        match body[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b'"' => {
                let after = end(i)?;
                let colon = next(after);
                let key = depth == 1 && body.get(colon) == Some(&b':');
                if key
                    && serde_json::from_slice::<String>(&body[i..after]).is_ok_and(|k| k == "model")
                {
                    let value = next(colon + 1);
                    if body.get(value) == Some(&b'"') {
                        out.extend_from_slice(&body[copied..value]);
                        out.extend_from_slice(&name);
                        copied = end(value)?;
                        i = copied;
                        continue;
                    }
                }
                i = after;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    (copied > 0).then(|| {
        out.extend_from_slice(&body[copied..]);
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_models_name_changes() {
        let new = |b: &str| renamed(b.as_bytes(), "a\"b").map(|v| String::from_utf8(v).unwrap());
        assert_eq!(
            new(r#"{ "z": {"model": "in"}, "model" : "x\"y", "m": ["model", "}"], "a": 1.50}"#)
                .as_deref(),
            Some(r#"{ "z": {"model": "in"}, "model" : "a\"b", "m": ["model", "}"], "a": 1.50}"#)
        );
        assert_eq!(
            new(r#"{"messages": [{"content": "\"model\": \"x\""}]}"#),
            None
        );
        assert_eq!(new(r#"{"model": null}"#), None);
        assert_eq!(new(r#"{"model": "x"#), None);
    }

    #[test]
    fn a_colon_may_name_an_adapter() {
        assert_eq!(split("m:a"), ["m:a", "m"]);
        assert_eq!(split("m"), ["m", "m"]);
    }

    #[test]
    fn the_first_to_ask_is_next_and_higher_presets_go_ahead() {
        let app = idle::test_app("switch-head");
        let mut n = Now::default();
        let loads = (true, false);
        let a = join(&app, &mut n, Some("e/a".into()), "one", 0, loads);
        let b = join(&app, &mut n, Some("e/b".into()), "two", 2, loads);
        let any = join(&app, &mut n, None, "three", 9, loads);
        // Its model may not be loaded for it, so nobody waits for its turn.
        let not = join(&app, &mut n, Some("e/d".into()), "four", 9, (false, true));
        assert_eq!(head(&n, "e/c").map(|w| w.id), Some(b.id));
        assert_eq!(head(&n, "e/b").map(|w| w.id), Some(a.id));
        std::mem::forget((a, b, any, not));
    }
}
