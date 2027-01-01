//! Folding@home while nobody uses the machine (see halos::folding). Off until an admin turns it on:
//! before that nothing is downloaded or run.
//!
//! halOS comes first. The client runs only after the machine has been quiet for a while, and its
//! container is stopped, not asked, the moment somebody wants the graphics chip. A request never
//! waits for that: it goes on while the client stops. Only loading a model waits, since it needs
//! the memory.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::folding;
use halos::system::{run, write_file};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::Admin;
use crate::{Body, Shared, bench, comfyui, engines, idle, installed, machine, selftest, speed};

/// How long it can be told to wait: at most a day.
const LONGEST: u64 = 24 * 60;

#[derive(Default)]
pub struct Folding {
    /// One start or stop at a time.
    turn: Mutex<()>,
    /// The container was started and not stopped since.
    up: AtomicBool,
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    /// When somebody last wanted the graphics chip, or halosd started.
    last_use: u64,
    /// What the client last said.
    progress: Option<f64>,
    ppd: Option<u64>,
    /// It reports no graphics chip that it can use.
    no_gpu: bool,
    /// Its science program doesn't start here. See `program_failed`.
    no_program: bool,
    /// See `gives_up`.
    tried: HashMap<String, bool>,
    failures: u32,
    /// Why it couldn't start the last time.
    failed: String,
    /// Units that were about finished when last seen, by their id.
    nearly: Vec<String>,
    /// When its use of power was last counted.
    counted: Option<Instant>,
    /// When this client was given the account token.
    link_sent: Option<Instant>,
    /// When its container was last asked for, and how often without getting it.
    fetched: Option<(Instant, u32)>,
}

/// What is kept, in the encrypted area.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    on: bool,
    /// Start once nobody has used the machine for this long.
    minutes: u64,
    user: String,
    team: u32,
    /// Folding@home's passkey. It never leaves halOS but for the client.
    passkey: String,
    /// Not before this time.
    paused_until: u64,
    /// The month that the two counts are of, as 202612.
    month: u64,
    watt_hours: f64,
    units: u64,
    /// The container in which piece after piece of work failed. It isn't started again until an
    /// admin asks, or an update brings another.
    gave_up: String,
    /// Folding@home's account token, only until the client has linked with it. Anyone who has it
    /// can link machines to the account, so it never leaves halOS but for the client.
    account_token: String,
    /// What the account should call this machine.
    machine_name: String,
    /// The name the account shows, once the client says it is linked. Empty: it isn't.
    linked: String,
    /// The client had the token and didn't link.
    link_failed: bool,
    /// The client was given a token and hasn't linked: it keeps it, and asks Folding@home with it
    /// again and again, until it is told to forget it.
    client_has: bool,
}

impl Default for Saved {
    fn default() -> Saved {
        Saved {
            on: false,
            minutes: 15,
            user: String::new(),
            team: 0,
            passkey: String::new(),
            paused_until: 0,
            month: 0,
            watt_hours: 0.0,
            units: 0,
            gave_up: String::new(),
            account_token: String::new(),
            machine_name: String::new(),
            linked: String::new(),
            link_failed: false,
            client_has: false,
        }
    }
}

fn file(app: &App) -> PathBuf {
    app.env.secure.join("folding.json")
}

fn saved(app: &App) -> Saved {
    let read = fs::read(file(app)).ok();
    read.and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(app: &App, s: &Saved) -> Result<()> {
    write_file(&file(app), &serde_json::to_vec(s)?, 0o600)
}

/// Whether there is a client to offer. With stand-ins it always is.
pub fn offered(app: &App) -> bool {
    app.env.dev() || folding::published()
}

pub fn is_on(app: &App) -> bool {
    saved(app).on
}

fn data(app: &App) -> PathBuf {
    app.env.models.join(folding::HOME)
}

/// Its folder with stand-ins. On an installed system it is `folding::VOLUME`.
fn folder(app: &App) -> Result<PathBuf> {
    let data = data(app);
    fs::create_dir_all(&data)?;
    Ok(data)
}

fn remove_folder(app: &App) {
    if let Err(e) = fs::remove_dir_all(data(app))
        && e.kind() != io::ErrorKind::NotFound
    {
        eprintln!("halosd: Folding@home's folder: {e}");
    }
}

/// Removes the work in progress and what the client downloaded, when it is uninstalled.
pub fn forget(app: &App) {
    // The client's own key goes with its folder, and with it the link to an account.
    let mut s = saved(app);
    s.account_token.clear();
    s.linked.clear();
    (s.link_failed, s.client_has) = (false, false);
    if let Err(e) = save(app, &s) {
        eprintln!("halosd: Folding@home: {e:#}");
    }
    remove_folder(app);
    if !app.env.dev() {
        let args = ["volume", "rm", "--force", folding::VOLUME];
        if let Err(e) = run(engines::podman(app).args(args)) {
            // There is none if it never started.
            eprintln!("halosd: Folding@home's volume: {e:#}");
        }
    }
}

pub fn is_running(app: &App) -> bool {
    if !app.env.dev() {
        return folding::is_running();
    }
    let format = [
        "inspect",
        "--format",
        "{{.State.Status}}",
        folding::CONTAINER,
    ];
    run(engines::podman(app).args(format))
        .is_ok_and(|s| matches!(s.trim(), "running" | "created" | "restarting"))
}

fn start_container(app: &App) -> Result<()> {
    if !app.env.dev() {
        // What an older halOS kept there couldn't be used.
        remove_folder(app);
        return folding::start();
    }
    let data = folder(app)?;
    let e = folding::engine();
    let port = folding::PORT;
    let mut args: Vec<String> = ["run", "--detach", "--replace", "--name", folding::CONTAINER]
        .map(String::from)
        .into();
    args.push(format!("--publish=127.0.0.1:{port}:{port}"));
    args.extend(["--cap-drop=all", "--read-only"].map(String::from));
    args.push(format!("--volume={}:/data:rw", data.display()));
    args.push(e.image.clone());
    run(engines::podman(app).args(&args))?;
    Ok(())
}

fn stop_container(app: &App) -> Result<()> {
    if !app.env.dev() {
        return folding::stop();
    }
    let args = ["rm", "--force", "--ignore", folding::CONTAINER];
    run(engines::podman(app).args(args))?;
    Ok(())
}

/// How far its piece of work is, 0 to 1, while it folds. None: it doesn't just now. Cheap: it asks
/// nothing of the client or the container.
pub fn working(app: &App) -> Option<f64> {
    let up = app.folding.up.load(Ordering::SeqCst);
    let progress = lock(&app.folding.now).progress;
    progress.filter(|_| up)
}

/// Stops the client, and returns once it is gone. Call it before something that needs the graphics
/// chip's memory, such as loading a model.
pub fn release(app: &App) {
    lock(&app.folding.now).last_use = now();
    let _turn = lock(&app.folding.turn);
    halt(app);
}

/// With the turn held.
fn halt(app: &App) {
    if !app.folding.up.load(Ordering::SeqCst) {
        return;
    }
    match stop_container(app) {
        Ok(()) => app.folding.up.store(false, Ordering::SeqCst),
        // The next look tries again.
        Err(e) => eprintln!("halosd: Folding@home didn't stop: {e:#}"),
    }
    let mut n = lock(&app.folding.now);
    n.progress = None;
    n.ppd = None;
    n.counted = None;
    n.link_sent = None;
    // A unit that is cut off here didn't fail.
    n.tried.clear();
}

/// A request is there. It doesn't wait: the client is stopped beside it.
pub fn interrupt(app: &Shared) {
    lock(&app.folding.now).last_use = now();
    if app.folding.up.load(Ordering::SeqCst) {
        let app = app.clone();
        std::thread::spawn(move || release(&app));
    }
}

/// At the start of halosd: a client that was left running is taken over, so that it can be stopped.
pub fn load(app: &App) {
    lock(&app.folding.now).last_use = now();
    if offered(app) && is_running(app) {
        app.folding.up.store(true, Ordering::SeqCst);
    }
}

/// Why it shouldn't run now, in words for the page. None: nothing is in its way.
fn in_the_way(app: &App, s: &Saved) -> Option<&'static str> {
    if crate::pool::closed::is_closed(app) {
        return Some("offline");
    }
    if s.paused_until > now() {
        return Some("paused");
    }
    if s.gave_up == folding::engine().image {
        return Some("broken");
    }
    let id = folding::ID;
    if installed::progress(app, id).0 || !engines::has_image(app, &folding::engine()) {
        return Some("downloading");
    }
    if engines::start_under_way(app)
        || idle::waking(app)
        || comfyui::is_running(app)
        || idle::in_use(app)
        || speed::runs(app)
        || bench::runs(app)
        || selftest::runs(app)
        || crate::audio::making(app)
    {
        return Some("busy");
    }
    // While developing nobody waits for minutes.
    let time = s.minutes * if app.env.dev() { 1 } else { 60 };
    let since = lock(&app.folding.now).last_use;
    if !idle::quiet(app, time) || now().saturating_sub(since) < time {
        return Some("waiting");
    }
    None
}

/// Called every few seconds: starts the client once the machine is quiet, tells it what to do,
/// and reads what it did.
pub fn look(app: &Shared) {
    if !offered(app) {
        return;
    }
    let s = saved(app);
    let blocked = if !s.on || installed::uninstalled(app, folding::ID) {
        Some("off")
    } else {
        in_the_way(app, &s)
    };
    if blocked == Some("downloading") {
        fetch(app);
    }
    let _turn = lock(&app.folding.turn);
    if blocked.is_some() {
        return halt(app);
    }
    let asked = lock(&app.folding.now).last_use;
    if !app.folding.up.load(Ordering::SeqCst) || !is_running(app) {
        // Set first: a request that comes during the start must stop it.
        app.folding.up.store(true, Ordering::SeqCst);
        let started = start_container(app);
        let mut n = lock(&app.folding.now);
        n.link_sent = None;
        n.failed = match &started {
            Ok(()) => String::new(),
            Err(e) => format!("{e:#}"),
        };
        if let Err(e) = started {
            drop(n);
            eprintln!("halosd: Folding@home: {e:#}");
            app.folding.up.store(false, Ordering::SeqCst);
        }
        return;
    }
    // The token is given to a client once: saying it again would only ask their server again.
    let mut tell = s.clone();
    if lock(&app.folding.now).link_sent.is_some() {
        tell.account_token.clear();
        tell.client_has = false;
    }
    let said = talk(&tell);
    // Somebody came while the client was answering.
    if lock(&app.folding.now).last_use != asked {
        return halt(app);
    }
    match said {
        Ok(state) => {
            if !linked(&state) && (!tell.account_token.is_empty() || tell.client_has) {
                let given = !tell.account_token.is_empty();
                lock(&app.folding.now).link_sent = given.then(Instant::now);
                let mut kept = saved(app);
                kept.client_has = given;
                if let Err(e) = save(app, &kept) {
                    eprintln!("halosd: Folding@home: {e:#}");
                }
            }
            note(app, s, &state);
        }
        // It takes a moment to answer after its start.
        Err(e) => eprintln!("halosd: Folding@home doesn't answer yet: {e:#}"),
    }
}

/// How long after a download that didn't work it is tried again: a minute, then twice as long each
/// time, up to an hour.
fn retry_wait(app: &App, tries: u32) -> Duration {
    // While developing nobody waits for minutes.
    let first = if app.env.dev() { 2 } else { 60 };
    Duration::from_secs((first << tries.saturating_sub(1).min(6)).min(3600))
}

/// A new halOS can name a newer container than the machine has. It is turned on, so it is fetched.
/// A download that didn't work is tried again by itself: right after a restart the network may not
/// be there yet.
fn fetch(app: &Shared) {
    let (going, failed) = installed::progress(app, folding::ID);
    if going {
        return;
    }
    let engine = folding::engine();
    if engines::has_image(app, &engine) {
        lock(&app.folding.now).fetched = None;
        return;
    }
    {
        let mut n = lock(&app.folding.now);
        let tries = match n.fetched {
            Some((at, tries)) if !failed.is_empty() && at.elapsed() < retry_wait(app, tries) => {
                return;
            }
            Some((_, tries)) => tries,
            None => 0,
        };
        n.fetched = Some((Instant::now(), tries + 1));
    }
    if let Err(e) = installed::install(app, Arc::new(engine)) {
        eprintln!("halosd: Folding@home: {e:#}");
    }
}

/// How long the client has to link with a token before halOS drops it.
fn link_wait(app: &App) -> Duration {
    Duration::from_secs(if app.env.dev() { 15 } else { 120 })
}

/// For a report: what the log says about the two ways to the graphics, HIP and OpenCL. None of it
/// is trouble, so a report would leave it out.
pub fn computes_with(log: &str) -> String {
    let last = |wanted: fn(&str) -> bool| log.lines().rev().find(|l| wanted(l));
    let said = last(|l| {
        ["HIP is ", "HIP works", "HIP does not"]
            .iter()
            .any(|w| l.contains(w))
    });
    let used = last(|l| l.contains("Configuring platform "));
    [said, used]
        .iter()
        .flatten()
        .map(|l| format!("{l}\n"))
        .collect()
}

/// Whether the client says it belongs to an account.
fn linked(state: &Value) -> bool {
    state["info"]["account"]
        .as_str()
        .is_some_and(|a| !a.is_empty())
}

/// Takes in what the client says, and counts the power it used since the last look.
fn note(app: &App, mut s: Saved, state: &Value) {
    let month = month_of(now());
    if s.month != month {
        (s.month, s.watt_hours, s.units) = (month, 0.0, 0);
    }
    let units = state["units"].as_array().cloned().unwrap_or_default();
    let running = units.iter().find(|u| u["state"] == "RUN");
    let watts = running.and_then(|_| machine::watts(app, true));
    let mut n = lock(&app.folding.now);
    let passed = n.counted.map_or(0.0, |t| t.elapsed().as_secs_f64());
    n.counted = Some(Instant::now());
    // After a long gap nobody knows what it used meanwhile.
    s.watt_hours += watts.unwrap_or(0.0) * passed.min(30.0) / 3600.0;
    // Only a unit that runs counts as folding: one that is still being fetched has a progress too.
    n.progress = running.map(|u| u["wu_progress"].as_f64().unwrap_or(0.0));
    n.ppd = running.and_then(|u| u["ppd"].as_u64());
    n.no_program = running.is_none() && units.iter().any(program_failed);
    let failing = {
        let Now {
            tried, failures, ..
        } = &mut *n;
        gives_up(tried, failures, &units)
    };
    n.no_gpu = state["info"]["gpus"]
        .as_object()
        .is_some_and(|g| g.is_empty());
    let id = |u: &Value| u["id"].as_str().map(String::from);
    // A unit that was about done and is gone, or on its way back, was finished.
    let working: Vec<String> = units
        .iter()
        .filter(|u| u["state"] == "RUN")
        .filter_map(id)
        .collect();
    let nearly: Vec<String> = units
        .iter()
        .filter(|u| u["wu_progress"].as_f64().is_some_and(|p| p >= 0.99))
        .filter_map(id)
        .collect();
    let gone = |i: &&String| !working.contains(i) && !nearly.contains(i);
    s.units += n.nearly.iter().filter(gone).count() as u64;
    n.nearly = nearly;
    let too_long = n.link_sent.is_some_and(|t| t.elapsed() > link_wait(app));
    drop(n);
    // The settings may have changed meanwhile: only the counts are written back.
    let mut kept = saved(app);
    (kept.month, kept.watt_hours, kept.units) = (s.month, s.watt_hours, s.units);
    // A token that was typed meanwhile is for the next look.
    let same = kept.account_token == s.account_token;
    if linked(state) {
        kept.client_has = false;
        let name = state["info"]["mach_name"].as_str().unwrap_or_default();
        kept.linked = [name, &kept.machine_name, "this machine"]
            .into_iter()
            .find(|n| !n.is_empty())
            .unwrap_or_default()
            .into();
        kept.link_failed = false;
        if same {
            kept.account_token.clear();
        }
    } else {
        kept.linked.clear();
        if same && too_long && !kept.account_token.is_empty() {
            kept.account_token.clear();
            kept.link_failed = true;
            // The client is told to forget it at the next look.
            lock(&app.folding.now).link_sent = None;
        }
    }
    if failing {
        eprintln!("halosd: Folding@home: piece after piece of work failed, so it stops");
        kept.gave_up = folding::engine().image;
    }
    if let Err(e) = save(app, &kept) {
        eprintln!("halosd: Folding@home: {e:#}");
    }
}

/// So many pieces of work in a row, gone before any of them was worked on, are a machine that
/// can't do them. Taking more would only waste Folding@home's work.
const FAILURES: u32 = 5;

/// Takes in the units the client has now. `tried`: those seen before, and whether work on each
/// got anywhere. `failures`: how many in a row didn't.
fn gives_up(tried: &mut HashMap<String, bool>, failures: &mut u32, units: &[Value]) -> bool {
    let there: HashMap<&str, bool> = units
        .iter()
        .filter_map(|u| {
            let id = u["id"].as_str().filter(|i| !i.is_empty())?;
            Some((id, u["wu_progress"].as_f64().is_some_and(|p| p > 0.0)))
        })
        .collect();
    tried.retain(|id, worked| {
        let still = there.contains_key(id.as_str());
        if !still && !*worked {
            *failures += 1;
        }
        still
    });
    for (id, worked) in there {
        if worked {
            *failures = 0;
        }
        *tried.entry(id.into()).or_default() |= worked;
    }
    *failures >= FAILURES
}

/// The client fetched the science program and couldn't start it. It doesn't try again: the unit
/// waits at "CORE", its program done with, until the client is started anew.
fn program_failed(unit: &Value) -> bool {
    unit["state"] == "CORE"
        && unit["retries"].as_u64().is_some_and(|r| r > 0)
        && unit["progress"].as_f64().is_some_and(|p| p >= 1.0)
}

/// The year and month of a time in Unix seconds, in UTC, as 202612.
fn month_of(at: u64) -> u64 {
    // Howard Hinnant's days-to-civil.
    let z = at / 86_400 + 719_468;
    let era = z / 146_097;
    let day = z - era * 146_097;
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let part = (5 * of_year + 2) / 153;
    let month = if part < 10 { part + 3 } else { part - 9 };
    (year + era * 400 + u64::from(month <= 2)) * 100 + month
}

// ---- Talking to the client -------------------------------------------------------------------------

/// The client's answer is a few kilobytes: this is for one gone wrong.
const LARGEST: u64 = 4 << 20;

/// Reads one text message. The client sends each in one frame.
fn read_message(c: &mut impl Read) -> io::Result<Value> {
    let wrong = || io::Error::from(io::ErrorKind::InvalidData);
    loop {
        let mut head = [0; 2];
        c.read_exact(&mut head)?;
        let length = match head[1] & 127 {
            126 => {
                let mut b = [0; 2];
                c.read_exact(&mut b)?;
                u64::from(u16::from_be_bytes(b))
            }
            127 => {
                let mut b = [0; 8];
                c.read_exact(&mut b)?;
                u64::from_be_bytes(b)
            }
            n => u64::from(n),
        };
        if length > LARGEST || head[1] & 128 != 0 {
            return Err(wrong());
        }
        let mut body = vec![0; length as usize];
        c.read_exact(&mut body)?;
        match head[0] & 15 {
            1 => return serde_json::from_slice(&body).map_err(|_| wrong()),
            8 => return Err(io::ErrorKind::UnexpectedEof.into()),
            _ => continue,
        }
    }
}

/// Sends one text message, masked as a client must. The mask needn't be secret: nobody between
/// this program and the client's port could be fooled by it.
fn send_message(c: &mut impl Write, value: &Value) -> io::Result<()> {
    let body = value.to_string().into_bytes();
    let mut frame = vec![0x81];
    match body.len() {
        n @ 0..126 => frame.push(0x80 | n as u8),
        n => {
            frame.push(0x80 | 126);
            let n = u16::try_from(n).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            frame.extend(n.to_be_bytes());
        }
    }
    let mask = (now() as u32).to_be_bytes();
    frame.extend(mask);
    frame.extend(body.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    c.write_all(&frame)
}

/// What an account is to call this machine.
fn name_of(s: &Saved) -> String {
    if s.machine_name.is_empty() {
        machine::hostname()
    } else {
        s.machine_name.clone()
    }
}

/// What the client should be told, if its answer shows it isn't so yet.
fn orders(s: &Saved, state: &Value) -> Vec<Value> {
    let mut all = Vec::new();
    let user = if s.user.is_empty() {
        "Anonymous"
    } else {
        &s.user
    };
    let group = &state["groups"][""]["config"];
    let wanted: Vec<&String> = state["info"]["gpus"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, g)| g["supported"] != false)
        .map(|(id, _)| id)
        .collect();
    let enabled = |id: &&&String| group["gpus"][id.as_str()]["enabled"] == true;
    let config = &state["config"];
    // An account can add groups of its own, which could fold on the processor too.
    let others = state["groups"]
        .as_object()
        .is_some_and(|g| g.keys().any(|name| !name.is_empty()));
    if others
        || config["user"] != user
        || config["team"] != s.team
        || config["passkey"] != s.passkey.as_str()
        || group["cpus"] != 0
        || !wanted.iter().all(|id| enabled(&id))
    {
        let gpus: serde_json::Map<String, Value> = wanted
            .iter()
            .map(|id| ((*id).clone(), json!({ "enabled": true })))
            .collect();
        all.push(json!({ "cmd": "config", "config": {
            "user": user, "team": s.team, "passkey": s.passkey,
            "groups": { "": { "cpus": 0, "on_idle": false, "gpus": gpus } },
        } }));
    }
    if group["paused"] != false || group["finish"] == true {
        all.push(json!({ "cmd": "state", "state": "fold" }));
    }
    // An empty token makes it forget one that was refused or taken back.
    if !linked(state) && (!s.account_token.is_empty() || s.client_has) {
        all.push(json!({ "cmd": "link", "token": s.account_token, "name": name_of(s) }));
    }
    all
}

/// The longest that one whole talk with the client may take. The turn is held meanwhile, and a model
/// that wants to load waits for it, so a client that answers slowly, or keeps sending, is cut off.
const TALK: Duration = Duration::from_secs(5);

/// A connection that stops working at one time, however much or little came through it.
struct Until {
    c: TcpStream,
    end: Instant,
}

impl Until {
    fn left(&self) -> io::Result<Duration> {
        let left = self.end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(left)
    }
}

impl Read for Until {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.c.set_read_timeout(Some(self.left()?))?;
        self.c.read(buf)
    }
}

impl Write for Until {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.c.set_write_timeout(Some(self.left()?))?;
        self.c.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.c.flush()
    }
}

/// Asks the client how it is, and tells it what is missing.
fn talk(s: &Saved) -> Result<Value> {
    talk_at(SocketAddr::from(([127, 0, 0, 1], folding::PORT)), s, TALK)
}

fn talk_at(at: SocketAddr, s: &Saved, limit: Duration) -> Result<Value> {
    let end = Instant::now() + limit;
    let c = TcpStream::connect_timeout(&at, limit.min(Duration::from_secs(2)))?;
    let mut c = Until { c, end };
    c.write_all(
        b"GET /api/websocket HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\n\
          Connection: Upgrade\r\nSec-WebSocket-Key: aGFsT1MgYXNrcyBGQUghIQ==\r\n\
          Sec-WebSocket-Version: 13\r\n\r\n",
    )?;
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        c.read_exact(&mut byte)?;
        head.push(byte[0]);
        ensure!(head.len() < 4096, "its answer makes no sense");
    }
    ensure!(head.starts_with(b"HTTP/1.1 101"), "it refused");
    let state = read_message(&mut c).context("its state")?;
    for order in orders(s, &state) {
        send_message(&mut c, &order)?;
    }
    Ok(state)
}

// ---- Routes ---------------------------------------------------------------------------------------

fn page(app: &App) -> Answer<Value> {
    let s = saved(app);
    let up = app.folding.up.load(Ordering::SeqCst);
    let why = if !s.on || installed::uninstalled(app, folding::ID) {
        Some("off")
    } else {
        in_the_way(app, &s)
    };
    let n = lock(&app.folding.now);
    let state = match why {
        Some(why) => why,
        None if up && n.progress.is_some() => "folding",
        None => "starting",
    };
    let settings = app.web(|w| w.costs.clone())?;
    let this_month = s.month == month_of(now());
    let (account, name) = if !s.linked.is_empty() {
        ("linked", s.linked.clone())
    } else if !s.account_token.is_empty() {
        ("waiting", name_of(&s))
    } else if s.link_failed {
        ("failed", name_of(&s))
    } else {
        ("no", name_of(&s))
    };
    let mut out = json!({
        "account": account, "machine_name": name,
        "offered": offered(app), "on": s.on, "state": state, "minutes": s.minutes,
        "user": s.user, "team": s.team, "has_passkey": !s.passkey.is_empty(),
        "paused_until": s.paused_until, "progress": n.progress, "ppd": n.ppd,
        "watts": if state == "folding" { machine::watts(app, true) } else { None },
        "month_wh": if this_month { s.watt_hours } else { 0.0 },
        "month_units": if this_month { s.units } else { 0 },
        "per_kwh": settings.per_kwh, "currency": settings.currency,
        "no_gpu": n.no_gpu, "no_program": n.no_program, "failed": n.failed,
        "sleeps": app.web(|w| w.sleep_minutes)? > 0,
        "agent_world": crate::agentworld::is_on(app),
    });
    drop(n);
    installed::describe(app, folding::ID, &mut out);
    Ok(out)
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(page(&app)?))).await
}

#[derive(Deserialize)]
pub struct Change {
    on: bool,
    minutes: u64,
    user: String,
    team: u32,
    /// None: as it is. Empty: none.
    passkey: Option<String>,
}

fn right(b: &Change) -> Result<(), &'static str> {
    if !(1..=LONGEST).contains(&b.minutes) {
        return Err("Choose a time between a minute and a day.");
    }
    let odd = |c: char| c.is_control() || "<>;&'\"".contains(c);
    if b.user.chars().count() > 64 || b.user.chars().any(odd) {
        return Err("A name has at most 64 characters, and none of < > ; & ' \"");
    }
    if b.team > i32::MAX as u32 {
        return Err("That isn't a team number.");
    }
    let hex = |p: &str| p.len() == 32 && p.chars().all(|c| c.is_ascii_hexdigit());
    if b.passkey
        .as_deref()
        .is_some_and(|p| !p.is_empty() && !hex(p))
    {
        return Err("A passkey has 32 characters, each a digit or a letter from a to f.");
    }
    Ok(())
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(mut b): Body<Change>,
) -> Answer<Json<Value>> {
    b.user = b.user.trim().into();
    b.passkey = b.passkey.map(|p| p.trim().into());
    blocking(move || {
        if !offered(&app) {
            return refuse(StatusCode::NOT_FOUND, "This halOS has no Folding@home yet.");
        }
        if let Err(why) = right(&b) {
            return refuse(StatusCode::BAD_REQUEST, why);
        }
        if b.on && crate::live::in_memory(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "halOS is running without being installed. Install it to use Folding@home.",
            );
        }
        if b.on && crate::pool::closed::is_closed(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "Folding@home needs the internet, and this machine is on a network without it.",
            );
        }
        let mut s = saved(&app);
        s.gave_up.clear();
        let turned_on = b.on && !s.on;
        (s.on, s.minutes, s.user, s.team) = (b.on, b.minutes, b.user, b.team);
        if let Some(p) = b.passkey {
            s.passkey = p;
        }
        if turned_on {
            s.paused_until = 0;
        }
        save(&app, &s)?;
        // Said again if it is still so.
        {
            let mut n = lock(&app.folding.now);
            (n.no_program, n.failures) = (false, 0);
        }
        if !s.on {
            release(&app);
        } else if turned_on || !engines::has_image(&app, &folding::engine()) {
            installed::install(&app, Arc::new(folding::engine()))?;
        }
        Ok(Json(page(&app)?))
    })
    .await
}

#[derive(Deserialize)]
pub struct Link {
    /// Empty: forget one that is waiting.
    token: String,
    name: String,
}

fn right_link(token: &str, name: &str) -> Result<(), &'static str> {
    let part = |c: char| c.is_ascii_alphanumeric() || "-_+/=".contains(c);
    if !token.is_empty() && !((10..=200).contains(&token.len()) && token.chars().all(part)) {
        return Err("That doesn't look like an account token. Copy all of it, and nothing else.");
    }
    let odd = |c: char| c.is_control() || "<>;&'\"".contains(c);
    if name.chars().count() > 64 || name.chars().any(odd) {
        return Err("A name has at most 64 characters, and none of < > ; & ' \"");
    }
    Ok(())
}

/// Takes a token to link the client to an account with, the next time it runs.
pub async fn link(State(app): State<Shared>, _: Admin, Body(b): Body<Link>) -> Answer<Json<Value>> {
    let (token, name) = (b.token.trim().to_owned(), b.name.trim().to_owned());
    blocking(move || {
        if let Err(why) = right_link(&token, &name) {
            return refuse(StatusCode::BAD_REQUEST, why);
        }
        let mut s = saved(&app);
        if !s.on {
            return refuse(StatusCode::CONFLICT, "Turn Folding@home on first.");
        }
        (s.account_token, s.machine_name, s.link_failed) = (token, name, false);
        save(&app, &s)?;
        lock(&app.folding.now).link_sent = None;
        Ok(Json(page(&app)?))
    })
    .await
}

#[derive(Deserialize)]
pub struct Pause {
    /// A time in Unix seconds, at most two days away. 0: no pause.
    until: u64,
}

pub async fn pause(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<Pause>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let mut s = saved(&app);
        s.paused_until = b.until.min(now() + 48 * 3600);
        s.gave_up.clear();
        lock(&app.folding.now).failures = 0;
        save(&app, &s)?;
        if s.paused_until > now() {
            let _turn = lock(&app.folding.turn);
            halt(&app);
        }
        Ok(Json(page(&app)?))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_is_linked_once_and_keeps_to_halos() {
        let s = Saved {
            account_token: "abcDEF123-_456".into(),
            machine_name: "den".into(),
            ..Saved::default()
        };
        let link = json!({ "cmd": "link", "token": "abcDEF123-_456", "name": "den" });
        let mut state = json!({ "info": {}, "config": {}, "groups": { "": { "config": {} } } });
        assert!(orders(&s, &state).contains(&link));
        // Refused or taken back: the client is told to forget it.
        let forget = json!({ "cmd": "link", "token": "", "name": "den" });
        let held = Saved {
            client_has: true,
            account_token: String::new(),
            ..s.clone()
        };
        assert!(orders(&held, &state).contains(&forget));
        state["info"]["account"] = "someone".into();
        assert!(!orders(&s, &state).contains(&link));
        // As halOS wants it, so nothing to say, until the account adds a group of its own.
        let group = json!({ "cpus": 0, "paused": false, "finish": false, "gpus": {} });
        state["groups"][""]["config"] = group;
        state["config"] = json!({ "user": "Anonymous", "team": 0, "passkey": "" });
        assert!(orders(&Saved::default(), &state).is_empty());
        state["groups"]["extra"] = json!({ "config": { "cpus": 8 } });
        let again = orders(&Saved::default(), &state);
        assert_eq!(again[0]["cmd"], "config");
        assert!(again[0]["config"]["groups"].get("extra").is_none());
    }

    #[test]
    fn only_a_whole_token_is_taken() {
        assert!(right_link("", "").is_ok());
        assert!(right_link("abcDEF123-_456", "den").is_ok());
        assert!(right_link("short", "den").is_err());
        assert!(right_link("token: abcDEF123456", "den").is_err());
        assert!(right_link("abcDEF123456", "a<b").is_err());
    }

    #[test]
    fn a_month_is_told_from_a_time() {
        assert_eq!(month_of(0), 197001);
        assert_eq!(month_of(951_782_400), 200002); // 29 February 2000
        assert_eq!(month_of(1_798_761_599), 202612);
        assert_eq!(month_of(1_798_761_600), 202701);
    }

    #[test]
    fn the_client_is_told_only_what_isnt_so_yet() {
        let s = Saved {
            team: 7,
            ..Saved::default()
        };
        let mut state = json!({
            "info": { "gpus": { "gpu:01:00:00": { "supported": true } } },
            "config": { "user": "Anonymous", "team": 0, "passkey": "" },
            "groups": { "": { "config": { "cpus": 3, "paused": true, "gpus": {} } } },
        });
        let told = orders(&s, &state);
        assert_eq!(told[0]["config"]["team"], 7);
        assert_eq!(told[0]["config"]["groups"][""]["cpus"], 0);
        assert_eq!(
            told[0]["config"]["groups"][""]["gpus"]["gpu:01:00:00"]["enabled"],
            true
        );
        assert_eq!(told[1]["state"], "fold");
        state["config"]["team"] = json!(7);
        state["groups"][""]["config"] = json!({ "cpus": 0, "paused": false,
            "gpus": { "gpu:01:00:00": { "enabled": true } } });
        assert!(orders(&s, &state).is_empty());
    }

    #[test]
    fn a_message_reads_as_it_was_written() {
        let value = json!({ "cmd": "state", "state": "fold", "long": "x".repeat(300) });
        let mut wire = Vec::new();
        send_message(&mut wire, &value).unwrap();
        // The client's own are not masked.
        let mask = [wire[4], wire[5], wire[6], wire[7]];
        let body: Vec<u8> = wire[8..]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        let mut plain = vec![0x81, 126];
        plain.extend((body.len() as u16).to_be_bytes());
        plain.extend(body);
        assert_eq!(read_message(&mut plain.as_slice()).unwrap(), value);
    }

    #[test]
    fn a_client_that_drips_is_cut_off() {
        // It sends its answer a byte at a time, then messages of no use without end.
        for upgraded in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let at = listener.local_addr().unwrap();
            std::thread::spawn(move || {
                let (mut c, _) = listener.accept().unwrap();
                if upgraded {
                    c.write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r\n")
                        .unwrap();
                }
                // A ping of no length, or one more byte of a header that never ends.
                let drip: &[u8] = if upgraded { &[0x89, 0] } else { b"x" };
                while c.write_all(drip).is_ok() {
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            let began = Instant::now();
            let said = talk_at(at, &Saved::default(), Duration::from_millis(500));
            assert!(said.is_err());
            assert!(began.elapsed() < Duration::from_secs(2), "{upgraded}");
        }
    }

    #[test]
    fn a_program_that_doesnt_start_is_told_from_one_being_fetched() {
        // As the client has it after "Core test failed": the unit waits to try again, for ever.
        let failed = json!({ "state": "CORE", "retries": 1, "progress": 1.0 });
        assert!(program_failed(&failed));
        for other in [
            json!({ "state": "CORE", "progress": 1.0 }),
            json!({ "state": "CORE", "retries": 1, "progress": 0.7 }),
            json!({ "state": "RUN", "retries": 1, "wu_progress": 0.1, "progress": 1.0 }),
        ] {
            assert!(!program_failed(&other), "{other}");
        }
    }

    #[test]
    fn work_that_fails_again_and_again_is_given_up() {
        let unit = |id: u32, done: f64| json!({ "id": id.to_string(), "wu_progress": done });
        let (mut tried, mut failures) = (HashMap::new(), 0);
        let mut see = |u: Value| gives_up(&mut tried, &mut failures, &[u]);
        // Each is gone before it got anywhere, and the next is there.
        for id in 1..=5 {
            assert!(!see(unit(id, 0.0)), "{id}");
        }
        assert!(see(unit(6, 0.0)));
        // One that is worked on starts the count anew, and one that is finished is no failure.
        assert!(!see(unit(7, 0.5)));
        for id in 8..=12 {
            assert!(!see(unit(id, 0.0)), "{id}");
        }
        // The same one looked at again isn't counted twice.
        assert!(!see(unit(12, 0.0)));
        assert!(see(unit(13, 0.0)));
    }

    #[test]
    fn what_is_typed_is_checked() {
        let b = |user: &str, passkey: &str| Change {
            on: true,
            minutes: 15,
            user: user.into(),
            team: 0,
            passkey: Some(passkey.into()),
        };
        assert!(right(&b("Ada", &"a1".repeat(16))).is_ok());
        assert!(right(&b("", "")).is_ok());
        assert!(right(&b("a<b", "")).is_err());
        assert!(right(&b("Ada", "tooshort")).is_err());
    }
}
