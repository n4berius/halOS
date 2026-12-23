//! Updates of halOS and its engines: look, read what's new, download, and restart now or later.

use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, ensure};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use halos::engine::Engine;
use halos::system::{self, run, write_file};
use halos::{power, unit, update};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, now, refuse, sentence};
use crate::auth::Admin;
use crate::{Body, Shared, engines};

/// The newest engine files. A new version of an engine needs no new halOS.
const FEED: &str = "https://raw.githubusercontent.com/n4berius/halOS/main/engines";
const HALOS: &str = "halos";

#[derive(Default)]
pub struct Updates {
    /// Newer engine files found at the last look, by engine.
    found: Mutex<BTreeMap<String, String>>,
    /// What is going on or went wrong, by engine or "halos".
    busy: Mutex<BTreeMap<String, (bool, String)>>,
    checked: Mutex<Option<u64>>,
    /// While developing there is no systemd to wait for the time.
    later: Mutex<BTreeMap<String, u64>>,
    pretend_downloaded: Mutex<bool>,
}

pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parts(a) > parts(b)
}

fn job(id: &str) -> update::Job {
    if id == HALOS {
        update::Job::System
    } else {
        update::Job::Engine
    }
}

/// halOS's own state. A computer of a developer pretends that 9.9.9 is out.
fn system_status(app: &App, ask: bool) -> Result<update::Status> {
    if !app.env.dev() {
        return update::status(ask);
    }
    let here = *lock(&app.updates.pretend_downloaded);
    let next = || Some("9.9.9".to_owned());
    Ok(update::Status {
        version: env!("CARGO_PKG_VERSION").into(),
        available: if here { None } else { next() },
        downloaded: if here { next() } else { None },
        previous: None,
    })
}

/// Asks for newer versions of everything.
pub fn look(app: &Shared) -> Result<()> {
    let feed = std::env::var("HALOS_ENGINE_FEED").unwrap_or_else(|_| FEED.into());
    let agent = halos::model::agent();
    let mut failed = None;
    for e in app.engines() {
        let text = agent
            .get(format!("{feed}/{}.json", e.id))
            .call()
            .and_then(|mut r| r.body_mut().read_to_string());
        match text {
            Ok(t) => {
                let new = Engine::parse(&t).ok();
                let mut found = lock(&app.updates.found);
                found.remove(&e.id);
                if new.is_some_and(|n| n.id == e.id && newer(&n.version, &e.version)) {
                    found.insert(e.id.clone(), t);
                }
            }
            // An engine the user added has no newer file there.
            Err(ureq::Error::StatusCode(404)) => {}
            Err(err) => failed = Some(anyhow::Error::from(err)),
        }
    }
    if let Err(e) = system_status(app, true) {
        failed = Some(e);
    }
    *lock(&app.updates.checked) = Some(now());
    match failed {
        Some(e) => Err(e.context("halOS couldn't look for updates. Check the internet connection")),
        None => Ok(()),
    }
}

/// (id, name, version) of engines with something newer, for the bell. halOS itself is asked for
/// only on its page, since that starts another program.
pub fn news(app: &App) -> Vec<(String, String, String)> {
    let found = lock(&app.updates.found);
    found
        .values()
        .filter_map(|t| Engine::parse(t).ok())
        .map(|e| (e.id, e.name, e.version))
        .collect()
}

fn to_machine_time(at: u64) -> Result<String> {
    let t = run(Command::new("date").args(["-d", &format!("@{at}"), "+%Y-%m-%d %H:%M"]))?;
    Ok(t.trim().to_owned())
}

fn waits_until(app: &App, id: &str) -> Option<u64> {
    if app.env.dev() {
        return lock(&app.updates.later).get(id).copied();
    }
    let when = update::scheduled(job(id))?;
    let t = run(Command::new("date").args(["-d", &when, "+%s"])).ok()?;
    t.trim().parse().ok().filter(|t| *t > now())
}

fn row(app: &App, id: &str, name: &str, version: &str) -> Value {
    let busy = lock(&app.updates.busy).get(id).cloned();
    json!({
        "id": id, "name": name, "version": version, "available": null, "downloaded": null, "previous": null,
        "notes_url": "", "restart_at": waits_until(app, id),
        "busy": busy.as_ref().is_some_and(|b| b.0),
        "message": busy.map_or(String::new(), |b| b.1),
    })
}

fn list(app: &App) -> Value {
    let mut all = Vec::new();
    match system_status(app, false) {
        Ok(s) => {
            let mut r = row(app, HALOS, "halOS", &s.version);
            if let Some(v) = s.downloaded.as_ref().or(s.available.as_ref()) {
                r["notes_url"] = json!(format!("{}{v}", update::NOTES));
            }
            r["available"] = json!(s.available);
            r["downloaded"] = json!(s.downloaded);
            r["previous"] = json!(s.previous);
            all.push(r);
        }
        Err(e) => {
            let mut r = row(app, HALOS, "halOS", env!("CARGO_PKG_VERSION"));
            r["message"] = json!(sentence(&e));
            all.push(r);
        }
    }
    let found = lock(&app.updates.found).clone();
    for e in app.engines() {
        let running = engines::running_version(app, &e.id);
        let version = running.clone().unwrap_or_else(|| e.version.clone());
        let mut r = row(app, &e.id, &e.name, &version);
        r["notes_url"] = json!(e.notes_url);
        if version != e.version {
            // Downloaded, while the version before still runs.
            r["downloaded"] = json!(e.version);
        }
        if let Some(n) = found.get(&e.id).and_then(|t| Engine::parse(t).ok())
            && newer(&n.version, &e.version)
        {
            r["available"] = json!(n.version);
            r["notes_url"] = json!(n.notes_url);
        }
        all.push(r);
    }
    json!({ "checked": *lock(&app.updates.checked), "items": all, "live": crate::live::is_live(app) })
}

fn download_engine(app: &Shared, id: &str) -> Result<()> {
    let text = lock(&app.updates.found)
        .get(id)
        .cloned()
        .context("there is nothing newer to download")?;
    let new = Engine::parse(&text)?;
    // The user's settings must mean something to the new version too.
    let conf = app.config()?;
    if let Some(c) = conf.engines.get(id) {
        let with = new
            .clone()
            .with_models(halos::run::added_models(&app.env.secure, id));
        let m = c.model.as_deref().map(|m| with.model(m)).transpose()?;
        unit::variables(&with, m, c, "", app.memory_gib())
            .context("your settings don't work with the new version. Change this one first")?;
    }
    engines::pull(app, &new, &AtomicBool::new(false))?;
    let file = app.env.secure.join("engines").join(format!("{id}.json"));
    write_file(&file, text.as_bytes(), 0o644)?;
    lock(&app.updates.found).remove(id);
    Ok(())
}

/// Restarts into what is downloaded: at once, or at a time.
fn restart(app: &Shared, id: &str, at: Option<u64>) -> Result<()> {
    if let Some(at) = at {
        ensure!(at > now(), "that time is in the past");
        if app.env.dev() {
            lock(&app.updates.later).insert(id.into(), at);
            return Ok(());
        }
        return update::schedule(job(id), &to_machine_time(at)?);
    }
    lock(&app.updates.later).remove(id);
    if id == HALOS {
        if app.env.dev() {
            println!("halosd: would restart into the update");
            return Ok(());
        }
        return update::apply();
    }
    if !app.env.dev() {
        update::cancel(update::Job::Engine)?;
    }
    if app.config()?.active.as_deref() == Some(id) {
        engines::launch(app, id).map_err(|f| anyhow::anyhow!(f.1))?;
    }
    Ok(())
}

/// For machines without systemd timers. Called every two seconds.
pub fn due(app: &Shared) {
    let ready: Vec<String> = lock(&app.updates.later)
        .iter()
        .filter(|(_, at)| **at <= now())
        .map(|(id, _)| id.clone())
        .collect();
    for id in ready {
        if let Err(e) = restart(app, &id, None) {
            eprintln!("halosd: {id}: {e:#}");
        }
    }
}

/// Remembers the most power each mode used, for machines that don't tell their limit.
pub fn note_power(app: &App) {
    let s = power::status();
    let (Some(mode), Some(w)) = (s.mode, s.watts) else {
        return;
    };
    let known = app
        .web(|x| x.peak_watts.get(mode.name()).copied().unwrap_or(0.0))
        .unwrap_or(f64::MAX);
    // Not for every watt more: each one is a write to the disk.
    if w > known + 2.0 {
        let _ = app.change_web(|x| {
            x.peak_watts.insert(mode.name().into(), w.round());
            Ok(())
        });
    }
}

// ---- Routes ------------------------------------------------------------------------------------------

type Json_ = Answer<Json<Value>>;

pub async fn get(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || Ok(Json(list(&app)))).await
}

pub async fn check(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || {
        look(&app).map_err(bad)?;
        Ok(Json(list(&app)))
    })
    .await
}

#[derive(Deserialize)]
pub struct When {
    /// Unix seconds. None: restart as soon as it is ready.
    at: Option<u64>,
}

fn known(app: &App, id: &str) -> Answer<()> {
    if id != HALOS {
        app.engine(id).map_err(bad)?;
    }
    Ok(())
}

/// Downloads if that is still to do, then restarts now or at the time.
pub async fn install(
    State(app): State<Shared>,
    _: Admin,
    Path(id): Path<String>,
    Body(w): Body<When>,
) -> Json_ {
    blocking(move || {
        known(&app, &id)?;
        if w.at.is_some_and(|at| at <= now()) {
            return refuse(StatusCode::BAD_REQUEST, "That time is in the past.");
        }
        {
            let mut busy = lock(&app.updates.busy);
            if busy.get(&id).is_some_and(|b| b.0) {
                return refuse(StatusCode::CONFLICT, "This update is downloading already.");
            }
            busy.insert(id.clone(), (true, "Downloading".into()));
        }
        std::thread::spawn(move || {
            let done = (|| {
                if id == HALOS {
                    if system_status(&app, false)?.downloaded.is_none() {
                        if app.env.dev() {
                            *lock(&app.updates.pretend_downloaded) = true;
                        } else {
                            update::download()?;
                        }
                    }
                } else if lock(&app.updates.found).contains_key(&id) {
                    download_engine(&app, &id)?;
                }
                restart(&app, &id, w.at)
            })();
            let mut busy = lock(&app.updates.busy);
            match done {
                Ok(()) => busy.remove(&id),
                Err(e) => busy.insert(id, (false, sentence(&e))),
            };
        });
        Ok(Json(json!({})))
    })
    .await
}

/// Not at that time after all. The download stays.
pub async fn cancel(State(app): State<Shared>, _: Admin, Path(id): Path<String>) -> Json_ {
    blocking(move || {
        known(&app, &id)?;
        lock(&app.updates.later).remove(&id);
        if !app.env.dev() {
            update::cancel(job(&id))?;
        }
        Ok(Json(json!({})))
    })
    .await
}

const MODES: [(power::Mode, &str, &str); 3] = [
    (
        power::Mode::LowPower,
        "Quiet",
        "Least heat and noise. Replies are slower.",
    ),
    (
        power::Mode::Balanced,
        "Balanced",
        "Good speed without running hot. Right for most people.",
    ),
    (
        power::Mode::Performance,
        "Performance",
        "The most speed, with more heat and noise.",
    ),
];

pub async fn power_modes(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || {
        let mut s = power::status();
        if app.env.dev() {
            s.modes = MODES.map(|m| m.0).into();
            s.mode = Some(app.config()?.power_mode);
        }
        let peaks = app.web(|w| w.peak_watts.clone())?;
        let modes: Vec<Value> = MODES
            .iter()
            .filter(|m| s.modes.contains(&m.0))
            .map(|(m, name, text)| {
                json!({ "id": m, "name": name, "text": text, "recommended": *m == power::Mode::Balanced,
                    // The machine tells the limit only of the mode it is in.
                    "limit_watts": s.limit_watts.filter(|_| s.mode == Some(*m)),
                    "measured_watts": peaks.get(m.name()) })
            })
            .collect();
        Ok(Json(json!({ "modes": modes, "mode": s.mode, "watts": s.watts })))
    })
    .await
}

#[derive(Deserialize)]
pub struct SetMode {
    mode: power::Mode,
}

pub async fn set_power_mode(State(app): State<Shared>, _: Admin, Body(b): Body<SetMode>) -> Json_ {
    blocking(move || {
        if !app.env.dev() {
            power::set(b.mode).map_err(bad)?;
        }
        app.change_config(|c| c.power_mode = b.mode)?;
        Ok(Json(json!({})))
    })
    .await
}

/// Engine files that came with an update, before those of the system image.
pub fn engine_dirs(secure: &std::path::Path) -> Vec<std::path::PathBuf> {
    match std::env::var("HALOS_ENGINES_DIR") {
        Ok(d) if !d.is_empty() => vec![secure.join("engines"), d.into()],
        _ => system::engine_dirs(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_by_number() {
        assert!(newer("0.24.10", "0.24.9") && newer("0.25.0", "0.24.9"));
        assert!(!newer("0.24.1", "0.24.1") && !newer("0.9.0", "0.10.0"));
    }
}
