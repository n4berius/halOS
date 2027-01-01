//! Updates of halOS and its engines: look, read what's new, download, and restart now or later.

use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, ensure};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use halos::engine::Engine;
use halos::system::{self, ADMIN, run, write_file};
use halos::update::newer;
use halos::versions::{self, EngineFile as Offer};
pub use halos::versions::{Tried, beside, write_with_approval};
use halos::{power, unit, update};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app::{Answer, App, bad, blocking, lock, now, refuse, sentence};
use crate::auth::{Admin, Role, Someone};
use crate::{Body, Shared, engines, installed};

/// The public keys that approve updates. See signing/README.md.
const KEYS: &str = "/usr/share/halos/keys";

/// The newest engine files. A new version of an engine needs no new halOS.
const FEED: &str = "https://raw.githubusercontent.com/n4berius/halOS/main/engines";
const HALOS: &str = "halos";

#[derive(Default)]
pub struct Updates {
    /// Newer engine files found at the last look, by engine.
    found: Mutex<BTreeMap<String, Offer>>,
    /// What is going on or went wrong, by engine or "halos".
    busy: Mutex<BTreeMap<String, (bool, String)>>,
    checked: Mutex<Option<u64>>,
    /// The versions of each engine that halOS's maker approved, as of the last look, newest first.
    versions: Mutex<BTreeMap<String, Vec<String>>>,
    /// The newer halOS found at the last look.
    system: Mutex<Option<String>>,
    /// While developing there is no systemd to wait for the time.
    later: Mutex<BTreeMap<String, u64>>,
    pretend_downloaded: Mutex<bool>,
}

/// Whether `new` is `here` with security fixes only. Such a version has a fourth number.
pub fn is_patch(new: &str, here: &str) -> bool {
    let release = |v: &str| v.split('.').take(3).collect::<Vec<_>>().join(".");
    new.split('.').count() == 4 && release(new) == release(here) && newer(new, here)
}

fn job(id: &str) -> update::Job {
    if id == HALOS {
        update::Job::System
    } else {
        update::Job::Engine
    }
}

/// halOS's own state. A computer of a developer pretends that 9.9.9 is out, or $HALOS_PRETEND_UPDATE.
fn system_status(app: &App, ask: bool) -> Result<update::Status> {
    if !app.env.dev() {
        return update::status(ask);
    }
    let here = *lock(&app.updates.pretend_downloaded);
    let next = || {
        std::env::var("HALOS_PRETEND_UPDATE")
            .ok()
            .or(Some("9.9.9".into()))
    };
    Ok(update::Status {
        version: halos::version().into(),
        available: if here { None } else { next() },
        downloaded: if here { next() } else { None },
        previous: Some("0.0.0".into()),
        ..update::Status::default()
    })
}

fn keys() -> Vec<String> {
    let dir = std::env::var("HALOS_KEYS_DIR").unwrap_or_else(|_| KEYS.into());
    ["main", "spare"]
        .iter()
        .filter_map(|k| std::fs::read_to_string(format!("{dir}/{k}.pem")).ok())
        .collect()
}

#[derive(Deserialize)]
struct Approval {
    text: String,
    signature: String,
}

#[derive(Deserialize)]
struct Approved {
    #[serde(rename = "type")]
    kind: String,
    sha256: String,
}

/// Checks that halOS's maker approved exactly this engine file. It says which program runs here.
pub(crate) fn approved(keys: &[String], file: &str, approval: &str) -> Result<()> {
    let a: Approval = serde_json::from_str(approval)?;
    let signature = halos::system::unhex(&a.signature).context("the approval can't be read")?;
    let known = keys.iter().any(|pem| {
        let Ok((_, key)) = x509_parser::pem::parse_x509_pem(pem.as_bytes()) else {
            return false;
        };
        // The key itself is at the end, after what kind of key it is.
        let Some(point) = key.contents.last_chunk::<65>() else {
            return false;
        };
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, point)
            .verify(a.text.as_bytes(), &signature)
            .is_ok()
    });
    ensure!(known, "the approval isn't by halOS's key");
    let what: Approved = serde_json::from_str(&a.text)?;
    let hash: String = Sha256::digest(file.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    ensure!(
        what.kind == "halOS engine file" && what.sha256 == hash,
        "the approval is for another file"
    );
    Ok(())
}

/// Whether halOS's maker approved exactly this engine file, by the keys of this machine.
pub fn is_approved(file: &str, approval: &str) -> bool {
    approved(&keys(), file, approval).is_ok()
}

/// Where the engine files are: on GitHub, or passed on by halOS Nexus. Their approval is checked
/// the same way from both.
fn feed(app: &App) -> String {
    crate::pool::closed::engine_feed(app)
        .unwrap_or_else(|| std::env::var("HALOS_ENGINE_FEED").unwrap_or_else(|_| FEED.into()))
}

/// What is at an address of the feed. Its host answers now and then that it is busy, or the line
/// drops. That passes in a moment, and is no reason to say that nothing could be looked up, so
/// halOS asks up to three times. A file that isn't there is an answer, and isn't asked for again.
fn read(agent: &ureq::Agent, url: &str) -> Result<String, ureq::Error> {
    let once = || {
        agent
            .get(url)
            .call()
            .and_then(|mut r| r.body_mut().read_to_string())
    };
    let mut got = once();
    for wait in [1, 3] {
        match got {
            Ok(_) | Err(ureq::Error::StatusCode(..500)) => break,
            Err(_) => std::thread::sleep(std::time::Duration::from_secs(wait)),
        }
        got = once();
    }
    got
}

/// Asks for newer versions of everything. One at a time: the page's button and the look that
/// halOS takes by itself would otherwise ask bootc at the same moment.
pub fn look(app: &Shared) -> Result<()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = lock(&ONE);
    let feed = feed(app);
    let agent = halos::model::agent();
    let mut failed = None;
    let keys = keys();
    let read = |url: String| read(&agent, &url);
    for e in app.engines() {
        // Which older ones can be chosen. Without the list, that is none.
        if let Ok(list) = read(format!("{feed}/versions/{}.list", e.id)) {
            lock(&app.updates.versions).insert(e.id.clone(), versions_in(&list));
        }
        let address = format!("{feed}/{}.json", e.id);
        let text = read(address.clone());
        match text {
            Ok(t) => {
                let new = Engine::parse(&t).ok();
                // The file can be there before its approval, so this is no error for the user.
                let checked = || -> Result<String> {
                    let a = read(format!("{address}.sig"))?;
                    approved(&keys, &t, &a).map(|()| a)
                };
                if !new.is_some_and(|n| n.id == e.id && newer(&n.version, &e.version)) {
                    lock(&app.updates.found).remove(&e.id);
                    if let Some(file) = lacks_approval(app, &e.id, &t)
                        && let Ok(a) = checked()
                        && let Err(err) = write_file(&beside(&file), a.as_bytes(), 0o644)
                    {
                        eprintln!("halosd: {err:#}");
                    }
                    continue;
                }
                match checked() {
                    Ok(a) => {
                        let offer = Offer {
                            text: t,
                            approval: Some(a),
                        };
                        lock(&app.updates.found).insert(e.id.clone(), offer);
                    }
                    // What an earlier look found stays until here, so that an install that
                    // somebody starts during this look still finds it.
                    Err(err) => {
                        lock(&app.updates.found).remove(&e.id);
                        eprintln!("halosd: a newer {} isn't offered: {err:#}", e.id);
                    }
                }
            }
            // An engine the user added has no newer file there.
            Err(ureq::Error::StatusCode(404)) => {}
            Err(err) => failed = Some(anyhow::Error::from(err)),
        }
    }
    match system_status(app, true) {
        Ok(s) => *lock(&app.updates.system) = s.available,
        Err(e) => failed = Some(e),
    }
    *lock(&app.updates.checked) = Some(now());
    match failed {
        Some(e) if e.is::<update::NotApproved>() => Err(update::NotApproved.into()),
        Some(e) if crate::pool::closed::is_closed(app) => Err(e.context(
            "halOS couldn't look for updates. Check that halOS Nexus is running and reaches the internet",
        )),
        Some(e) => Err(e.context("halOS couldn't look for updates. Check the internet connection")),
        None => Ok(()),
    }
}

/// A version is numbers and dots, since it goes into an address.
fn is_version(v: &str) -> bool {
    v.split('.')
        .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The list of approved versions, newest first. The list itself isn't signed: it only says what to
/// ask for, and each file that comes has its own approval.
fn versions_in(list: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for v in list.lines().map(str::trim).filter(|v| is_version(v)) {
        if !all.iter().any(|x| x == v) {
            all.push(v.into());
        }
    }
    all.sort_by(|a, b| match (newer(a, b), newer(b, a)) {
        (true, _) => std::cmp::Ordering::Less,
        (_, true) => std::cmp::Ordering::Greater,
        _ => std::cmp::Ordering::Equal,
    });
    all.truncate(30);
    all
}

/// Fetches one approved version of an engine.
fn fetch_version(app: &App, id: &str, version: &str) -> Result<Offer> {
    ensure!(is_version(version), "that isn't a version");
    let feed = feed(app);
    let address = format!("{feed}/versions/{id}/{version}.json");
    let agent = halos::model::agent();
    let read = |url: &str| {
        read(&agent, url).context("halOS couldn't get that version. Check the internet connection")
    };
    let text = read(&address)?;
    let approval = read(&format!("{address}.sig"))?;
    approved(&keys(), &text, &approval)?;
    let new = Engine::parse(&text)?;
    ensure!(
        new.id == id && new.version == version,
        "that file is for another version"
    );
    Ok(Offer {
        text,
        approval: Some(approval),
    })
}

/// (id, name, version) of what has something newer, for the bell.
pub fn news(app: &App) -> Vec<(String, String, String)> {
    let gone = app.config().unwrap_or_default().uninstalled;
    let system = lock(&app.updates.system).clone();
    let found = lock(&app.updates.found);
    system
        .map(|v| (HALOS.into(), "halOS".into(), v))
        .into_iter()
        .chain(
            found
                .values()
                .filter_map(|o| Engine::parse(&o.text).ok())
                .filter(move |e| !gone.contains(&e.id))
                .map(|e| (e.id, e.name, e.version)),
        )
        .collect()
}

/// Installs a security patch that the last look found, if an admin turned that on: it downloads now,
/// and the machine restarts at three in the night.
pub fn install_patch(app: &Shared) -> Result<()> {
    if !app.web(|w| w.auto_patches).unwrap_or(false) || crate::live::is_live(app) {
        return Ok(());
    }
    let s = system_status(app, false)?;
    let Some(new) = s.available.filter(|v| is_patch(v, &s.version)) else {
        return Ok(());
    };
    // Somebody went back from this one, or chose a time already.
    if s.previous.as_ref() == Some(&new) || waits_until(app, HALOS).is_some() {
        return Ok(());
    }
    let night = run(Command::new("date").args(["-d", "tomorrow 03:00", "+%s"]))?;
    let night: u64 = night.trim().parse()?;
    println!("halosd: installing the security patch {new}");
    // A refusal means that somebody is installing it right now.
    let _ = in_background(app.clone(), HALOS.into(), "Downloading", move |app, id| {
        download_system(app)?;
        // The download takes the newest there is, which may be a whole new version by now: nobody
        // on this machine chose that one. It stays downloaded, for an admin to install.
        let s = system_status(app, false)?;
        if !s.downloaded.is_some_and(|v| is_patch(&v, &s.version)) {
            return Ok(());
        }
        restart(app, id, Some(night))
    });
    Ok(())
}

fn download_system(app: &App) -> Result<()> {
    if app.env.dev() {
        *lock(&app.updates.pretend_downloaded) = true;
        return Ok(());
    }
    update::download(false)
}

pub fn to_machine_time(at: u64) -> Result<String> {
    let t = run(Command::new("date").args(["-d", &format!("@{at}"), "+%Y-%m-%d %H:%M"]))?;
    Ok(t.trim().to_owned())
}

fn waits_until(app: &App, id: &str) -> Option<u64> {
    if app.env.dev() {
        return lock(&app.updates.later).get(id).copied();
    }
    time_of(job(id))
}

/// When a job is set to run, in Unix seconds.
pub fn time_of(job: update::Job) -> Option<u64> {
    let when = update::scheduled(job)?;
    let t = run(Command::new("date").args(["-d", &when, "+%s"])).ok()?;
    t.trim().parse().ok().filter(|t| *t > now())
}

fn row(app: &App, id: &str, name: &str, version: &str) -> Value {
    let busy = lock(&app.updates.busy).get(id).cloned();
    json!({
        "id": id, "name": name, "version": version, "available": null, "downloaded": null, "previous": null, "patch": false,
        "notes_url": "", "restart_at": waits_until(app, id), "versions": [],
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
                r["patch"] = json!(is_patch(v, &s.version));
            }
            r["available"] = json!(s.available);
            r["downloaded"] = json!(s.downloaded);
            // After going back, the newer one is an update again.
            r["previous"] = json!(s.previous.filter(|p| newer(&s.version, p)));
            all.push(r);
        }
        Err(e) => {
            let mut r = row(app, HALOS, "halOS", halos::version());
            r["message"] = json!(sentence(&e));
            all.push(r);
        }
    }
    let found = lock(&app.updates.found).clone();
    for e in app.engines() {
        let running = engines::running_version(app, &e.id);
        let version = running.clone().unwrap_or_else(|| e.version.clone());
        let mut r = row(app, &e.id, &e.name, &version);
        r["uninstalled"] =
            json!(installed::uninstalled(app, &e.id) && !installed::presence(app, &e.id).installed);
        r["notes_url"] = json!(e.notes_url);
        r["versions"] = json!(
            lock(&app.updates.versions)
                .get(&e.id)
                .cloned()
                .unwrap_or_default()
        );
        if version != e.version {
            // Downloaded, while the version before still runs.
            r["downloaded"] = json!(e.version);
        }
        r["previous"] = json!(
            previous(app, &e.id)
                .map(|(p, _)| p.version)
                .filter(|p| newer(&e.version, p))
        );
        if let Some(n) = found.get(&e.id).and_then(|o| Engine::parse(&o.text).ok())
            && newer(&n.version, &e.version)
        {
            r["available"] = json!(n.version);
            r["notes_url"] = json!(n.notes_url);
        }
        all.push(r);
    }
    json!({
        "checked": *lock(&app.updates.checked), "items": all, "live": crate::live::is_live(app),
        "auto_patches": app.web(|w| w.auto_patches).unwrap_or(false),
    })
}

fn download_engine(app: &Shared, id: &str) -> Result<()> {
    let new = lock(&app.updates.found)
        .get(id)
        .cloned()
        .context("there is nothing newer to download")?;
    change_to(app, id, &new)?;
    lock(&app.updates.found).remove(id);
    Ok(())
}

/// Downloads the version in this file and takes it into use at the next restart. The one before is
/// kept. It stays until somebody chooses another: engines never update by themselves.
fn change_to(app: &Shared, id: &str, new: &Offer) -> Result<()> {
    let engine = Engine::parse(&new.text)?;
    fits(app, &engine)?;
    installed::wanted(app, id)?;
    let changing = installed::changing(app);
    engines::pull(app, &engine, &AtomicBool::new(false))?;
    keep_before(app, id, &engine.version)?;
    use_file(app, id, new)?;
    drop(changing);
    if let Err(e) = installed::trim(app, id) {
        eprintln!("halosd: {id}: old versions stay: {e:#}");
    }
    Ok(())
}

/// The engine file of the version that last ran.
fn ran_file(app: &App, id: &str) -> std::path::PathBuf {
    app.env
        .secure
        .join("engines/ran")
        .join(format!("{id}.json"))
}

/// An engine file in one of halOS's own folders, with the approval beside it.
fn saved_file(file: &std::path::Path) -> Option<(Engine, Offer)> {
    let text = std::fs::read_to_string(file).ok()?;
    let approval = std::fs::read_to_string(beside(file)).ok();
    Some((Engine::parse(&text).ok()?, Offer { text, approval }))
}

fn save_file(file: &std::path::Path, offer: &Offer) -> Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_with_approval(file, &offer.text, offer.approval.as_deref())
}

/// The engine file in use runs: keeps it, so that a later change knows which version worked.
pub fn note_ran(app: &App, id: &str) {
    let Some(now) = file_in_use(app, id) else {
        return;
    };
    let file = ran_file(app, id);
    if std::fs::read_to_string(&file).is_ok_and(|t| t == now.text) {
        return;
    }
    if let Err(e) = save_file(&file, &now) {
        eprintln!("halosd: {e:#}");
    }
}

/// Keeps the version to go back to, before `new` is taken into use: the one that last ran, also
/// when others were chosen since and never did. Otherwise the one in use.
pub fn keep_before(app: &App, id: &str, new: &str) -> Result<()> {
    let ran = saved_file(&ran_file(app, id)).filter(|(e, _)| e.version != new);
    let Some(old) = ran.map(|r| r.1).or_else(|| file_in_use(app, id)) else {
        return Ok(());
    };
    save_file(&previous_file(app, id), &old)
}

/// Where an engine file that came after the system image is.
pub fn added_file(app: &App, id: &str) -> std::path::PathBuf {
    versions::added_file(&app.env.secure, id)
}

fn use_file(app: &App, id: &str, new: &Offer) -> Result<()> {
    write_with_approval(&added_file(app, id), &new.text, new.approval.as_deref())
}

/// The engine file in use, as it is on the disk, with the approval beside it.
fn file_in_use(app: &App, id: &str) -> Option<Offer> {
    versions::in_use(&app.env.engine_dirs, id)
}

/// The file of an engine that was updated before halOS kept approvals, if it is `text`. Then the
/// approval can still be fetched.
fn lacks_approval(app: &App, id: &str, text: &str) -> Option<std::path::PathBuf> {
    let file = added_file(app, id);
    let same = std::fs::read_to_string(&file).is_ok_and(|here| here == text);
    (same && !beside(&file).exists()).then_some(file)
}

fn previous_file(app: &App, id: &str) -> std::path::PathBuf {
    versions::previous_file(&app.env.secure, id)
}

/// The container of the version before the last update.
pub fn previous_image(app: &App, id: &str) -> Option<String> {
    Some(previous(app, id)?.0.image)
}

/// Whether an update of it is going on.
pub fn busy(app: &App, id: &str) -> bool {
    lock(&app.updates.busy).get(id).is_some_and(|b| b.0)
}

/// The version before the last update.
fn previous(app: &App, id: &str) -> Option<(Engine, Offer)> {
    versions::previous(&app.env.secure, id)
}

fn engine_back(app: &Shared, id: &str) -> Result<()> {
    let (old, file) = previous(app, id).context("there is no earlier version on this machine")?;
    fits(app, &old)?;
    installed::wanted(app, id)?;
    let changing = installed::changing(app);
    // It is mostly still here, so this works without the internet too.
    if !engines::has_image(app, &old) {
        engines::pull(app, &old, &AtomicBool::new(false))?;
    }
    let newer_file = file_in_use(app, id);
    use_file(app, id, &file)?;
    std::fs::remove_file(previous_file(app, id))?;
    let _ = std::fs::remove_file(beside(&previous_file(app, id)));
    if let Some(f) = newer_file {
        lock(&app.updates.found).insert(id.into(), f);
    }
    drop(changing);
    restart(app, id, None)
}

/// The version before the last update, to look at.
pub fn previous_engine(app: &App, id: &str) -> Option<Engine> {
    let (old, _) = previous(app, id)?;
    let added = halos::run::added_models(&app.env.secure, id);
    Some(old.with_models(added))
}

/// Whether the version before is this one and is still on this machine.
pub fn previous_is(app: &App, id: &str, version: &str) -> bool {
    previous(app, id)
        .is_some_and(|(old, _)| old.version == version && engines::has_image(app, &old))
}

/// Takes the version before into use, so that [`keep_previous`] or [`undo_previous`] can follow.
pub fn try_previous(app: &App, id: &str) -> Result<Tried> {
    versions::try_previous(&app.env.secure, &app.env.engine_dirs, id)
}

/// The version before works: it stays in use, as when somebody goes back to it.
pub fn keep_previous(app: &App, id: &str, tried: Tried) {
    versions::keep_previous(&app.env.secure, id);
    if let Some(newer) = tried.newer {
        lock(&app.updates.found).insert(id.into(), newer);
    }
}

/// The version before didn't work either: the newer one is in use again.
pub fn undo_previous(app: &App, id: &str, tried: Tried) {
    if let Err(e) = versions::undo_previous(&app.env.secure, id, tried) {
        eprintln!("halosd: {id}: {e:#}");
    }
}

/// The user's settings must mean something to the other version too.
fn fits(app: &App, new: &Engine) -> Result<()> {
    let id = &new.id;
    let conf = app.config()?;
    if let Some(c) = conf.engines.get(id) {
        let with = new
            .clone()
            .with_models(halos::run::added_models(&app.env.secure, id));
        let m = c.model.as_deref().map(|m| with.model(m)).transpose()?;
        unit::variables(&with, m, c, "", app.memory_gib()).with_context(|| {
            format!(
                "your settings don't work with version {}. Change this one first",
                new.version
            )
        })?;
    }
    Ok(())
}

/// Restarts into what is downloaded: at once, or at a time.
pub fn restart(app: &Shared, id: &str, at: Option<u64>) -> Result<()> {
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
        // The page is about halOS and its engines. Models have their own button for problems.
        if let Err(e) = crate::newer::look(&app) {
            eprintln!("halosd: {e:#}");
        }
        Ok(Json(list(&app)))
    })
    .await
}

#[derive(Deserialize)]
pub struct When {
    /// Unix seconds. None: restart as soon as it is ready.
    at: Option<u64>,
    /// An approved version of an engine, older ones included. None: the newest.
    version: Option<String>,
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
        in_background(app, id, "Downloading", move |app, id| {
            if id == HALOS {
                if !newest_is_here(app)? {
                    download_system(app)?;
                }
            } else if let Some(v) = &w.version {
                if app.engine(id)?.version != *v {
                    change_to(app, id, &fetch_version(app, id, v)?)?;
                }
            } else if lock(&app.updates.found).contains_key(id) {
                download_engine(app, id)?;
            }
            if id != HALOS {
                test_before_the_switch(app, id)?;
            }
            restart(app, id, w.at)
        })
    })
    .await
}

/// While the version before still runs, to compare the new one with it.
fn test_before_the_switch(app: &App, id: &str) -> Result<()> {
    let e = app.engine(id)?;
    lock(&app.updates.busy).insert(id.into(), (true, "Testing how the model does now".into()));
    crate::check::before(app, Some((id, &e.version)), None);
    Ok(())
}

/// Takes an engine back to the version before its last update.
pub fn go_back(app: Shared, id: String) -> Answer<()> {
    let _ = in_background(app, id, "Going back", engine_back)?;
    Ok(())
}

/// Whether the newest halOS is downloaded. It asks again: a newer one may be out since the last look,
/// and then the page has to name that one.
fn newest_is_here(app: &App) -> Result<bool> {
    let s = match system_status(app, true) {
        Ok(s) => {
            *lock(&app.updates.checked) = Some(now());
            s
        }
        // Without the internet, what is on the drive already will do.
        Err(e) => {
            let s = system_status(app, false)?;
            return if s.downloaded.is_some() {
                Ok(true)
            } else {
                Err(e)
            };
        }
    };
    ensure!(
        s.available.is_some() || s.downloaded.is_some(),
        "this is the newest version already"
    );
    Ok(s.available.is_none())
}

/// Runs the work of one update, which the page follows in the list.
fn in_background(
    app: Shared,
    id: String,
    what: &str,
    work: impl FnOnce(&Shared, &str) -> Result<()> + Send + 'static,
) -> Json_ {
    {
        let mut busy = lock(&app.updates.busy);
        if busy.get(&id).is_some_and(|b| b.0) {
            return refuse(StatusCode::CONFLICT, "This is being updated already.");
        }
        busy.insert(id.clone(), (true, what.into()));
    }
    std::thread::spawn(move || {
        let done = work(&app, &id);
        let mut busy = lock(&app.updates.busy);
        match done {
            Ok(()) => busy.remove(&id),
            Err(e) => busy.insert(id, (false, sentence(&e))),
        };
    });
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct Patches {
    on: bool,
}

/// Whether security patches install by themselves.
pub async fn set_patches(State(app): State<Shared>, _: Admin, Body(b): Body<Patches>) -> Json_ {
    blocking(move || {
        app.change_web(|w| {
            w.auto_patches = b.on;
            Ok(())
        })?;
        // One may be waiting already.
        install_patch(&app).map_err(bad)?;
        Ok(Json(json!({})))
    })
    .await
}

/// To the version before the last update, at once.
pub async fn back(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Json_ {
    if me.role != Role::Admin {
        return refuse(StatusCode::FORBIDDEN, "Only an admin can do this.");
    }
    // Going back halOS brings the old halos_admin password back.
    if id == HALOS && me.name != ADMIN {
        return refuse(
            StatusCode::FORBIDDEN,
            "Only halos_admin can go back to an earlier halOS.",
        );
    }
    blocking(move || {
        known(&app, &id)?;
        in_background(app, id, "Going back", |app, id| {
            if id != HALOS {
                return engine_back(app, id);
            }
            if app.env.dev() {
                println!("halosd: would restart into the version before");
                return Ok(());
            }
            update::back()
        })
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

    /// The files and keys of a test that signing/approval.py made with OpenSSL.
    const PEM: &str = include_str!("../../testdata/key.pem");
    const FILE: &str = include_str!("../../testdata/engine.json");
    const APPROVAL: &str = include_str!("../../testdata/engine.json.sig");

    #[test]
    fn the_list_of_versions_is_sorted_and_holds_only_versions() {
        let list = "0.9.0\n0.24.2\n\n../x\n0.24.2\n1.\n{\"id\": 1}\n0.10.0\n";
        assert_eq!(versions_in(list), ["0.24.2", "0.10.0", "0.9.0"]);
    }

    #[test]
    fn a_patch_has_the_same_release() {
        assert!(is_patch("0.0.7.1", "0.0.7") && is_patch("0.0.7.12", "0.0.7.9"));
        assert!(!is_patch("0.0.7.1", "0.0.6") && !is_patch("0.0.8", "0.0.7"));
        assert!(!is_patch("0.0.7.1", "0.0.7.1") && !is_patch("0.0.7.1", "0.0.7.2"));
        assert!(newer("0.0.8", "0.0.7.3") && newer("0.0.7.10", "0.0.7.9"));
    }

    #[test]
    fn an_approval_stays_beside_its_own_file_only() {
        let name = format!("halos-u-{}", system::random_hex(6).unwrap());
        let dir = std::env::temp_dir().join(name);
        let file = dir.join("some-engine.json");
        assert_eq!(beside(&file), dir.join("some-engine.json.sig"));
        write_with_approval(&file, FILE, Some(APPROVAL)).unwrap();
        let read = |f: &std::path::Path| std::fs::read_to_string(f).ok();
        assert_eq!(read(&file).as_deref(), Some(FILE));
        assert_eq!(read(&beside(&file)).as_deref(), Some(APPROVAL));
        // The next file has none, so the one of the file before must not vouch for it.
        write_with_approval(&file, "{}", None).unwrap();
        assert_eq!(read(&file).as_deref(), Some("{}"));
        assert_eq!(read(&beside(&file)), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_engine_file_needs_an_approval_for_exactly_it() {
        let keys = [PEM.to_owned()];
        approved(&keys, FILE, APPROVAL).unwrap();
        assert!(approved(&[], FILE, APPROVAL).is_err());
        assert!(approved(&keys, &FILE.replace("1.2.3", "1.2.4"), APPROVAL).is_err());
        assert!(approved(&keys, FILE, &APPROVAL.replace("1.2.3", "1.2.4")).is_err());
        assert!(approved(&keys, FILE, "{}").is_err() && approved(&keys, FILE, "").is_err());
    }
}
