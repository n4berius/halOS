//! Newer versions of the models on this machine: find them, and put one in place of the other. The
//! version that is here keeps working until the new one is whole, and stays for going back.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use halos::engine::{Engine, Model};
use halos::model::{folder_in, is_complete};
use halos::system::as_owner;
use halos::{run, system};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, now, refuse};
use crate::auth::Admin;
use crate::engines::Seen;
use crate::hub::Hub;
use crate::jobs::{Plan, What, add_model, sizes};
use crate::models::{hub, in_use, installed};
use crate::{Body, Shared, engines, updates};

/// Folders beside the models: for what isn't whole yet, and for the versions before.
pub const NEW: &str = ".new";
const OLD: &str = ".old";

#[derive(Default)]
pub struct Newer {
    found: Mutex<BTreeMap<String, Found>>,
    /// A start of the engine failed, and it hasn't run since.
    failing: AtomicBool,
    /// Looks in a row that found it down.
    down: AtomicU8,
}

#[derive(Clone)]
struct Found {
    plan: Plan,
    what: What,
    download: u64,
    /// Where the maker's changes are listed.
    changes: String,
}

/// What an update did, to go back. It is with the settings, where no engine can write.
#[derive(Serialize, Deserialize)]
struct Swap {
    before: Model,
    after: Model,
    /// Whether the engine has run with the new one. None: swapped by a halOS that didn't note it,
    /// and then nothing goes back by itself.
    #[serde(default)]
    ran: Option<bool>,
}

/// A newer version that didn't start here, and was taken back.
#[derive(Serialize, Deserialize)]
struct Failed {
    version: String,
    /// The engine version it didn't start with. Another one may run it.
    engine: String,
    engine_id: String,
    name: String,
    why: String,
}

impl Newer {
    pub fn found(&self, id: &str) -> Option<Model> {
        lock(&self.found).get(id)?.plan.models.last().cloned()
    }

    /// Names of the models with a newer version, for the bell.
    fn all(&self) -> Vec<Model> {
        let found = lock(&self.found);
        let last = |f: &Found| f.plan.models.last().cloned();
        found.values().filter_map(last).collect()
    }
}

/// What a page shows about the newer version of a model, if there is one.
pub fn offer(app: &App, id: &str) -> Value {
    let Some(new) = app.newer.found(id) else {
        return Value::Null;
    };
    let why = failed(app, id)
        .filter(|f| f.version == version(&new))
        .map(|f| f.why);
    lock(&app.newer.found).get(id).map_or(
        Value::Null,
        |f| json!({ "download": f.download, "changes": f.changes, "failed": why }),
    )
}

/// Models with a newer version to tell about. One that didn't start here is left out until there is
/// yet another, or another engine version.
pub fn news(app: &App) -> Vec<(String, String)> {
    app.newer
        .all()
        .into_iter()
        .filter(|m| !failed(app, &m.id).is_some_and(|f| f.version == version(m)))
        .map(|m| (format!("{}-{}", m.id, &version(&m)[..12]), m.name))
        .collect()
}

/// Changes with any file.
fn version(m: &Model) -> String {
    use sha2::{Digest, Sha256};
    let mut all: Vec<_> = m.files.iter().map(|f| (&f.path, &f.sha256)).collect();
    all.sort();
    system::hex(&Sha256::digest(format!("{all:?}")))
}

pub fn staged(app: &App, id: &str) -> PathBuf {
    app.env.models.join(NEW).join(id)
}

fn kept(app: &App, id: &str) -> PathBuf {
    app.env.models.join(OLD).join(id)
}

fn swap_file(app: &App, id: &str) -> PathBuf {
    app.env
        .secure
        .join("models/previous")
        .join(format!("{id}.json"))
}

fn last_swap(app: &App, id: &str) -> Option<Swap> {
    let text = fs::read_to_string(swap_file(app, id)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_swap(app: &App, id: &str, swap: &Swap) -> Result<()> {
    system::write_file(&swap_file(app, id), &serde_json::to_vec(swap)?, 0o600)
}

fn failed_file(app: &App, id: &str) -> PathBuf {
    swap_file(app, id).with_extension("failed")
}

/// The note about a version that didn't start, while the engine is the same.
fn failed(app: &App, id: &str) -> Option<Failed> {
    let text = fs::read_to_string(failed_file(app, id)).ok()?;
    let f: Failed = serde_json::from_str(&text).ok()?;
    let e = app.engine(&f.engine_id).ok()?;
    (e.version == f.engine).then_some(f)
}

fn is_added(app: &App, e: &Engine, id: &str) -> bool {
    run::added_models(&app.env.secure, &e.id)
        .iter()
        .any(|a| a.id == id)
}

// ---- Looking ---------------------------------------------------------------------------------------

/// Looks at the source of every model here. What can't be read is skipped, unless that is all.
pub fn look(app: &Shared) -> Result<()> {
    look_at(app, None)
}

fn look_at(app: &Shared, only: Option<&str>) -> Result<()> {
    let hub = hub(app);
    let mut problem = None;
    let mut worked = false;
    for e in app.engines() {
        for m in e.all_models() {
            // One that is another engine's is looked at there.
            if m.borrowed || only.is_some_and(|id| id != m.id) {
                continue;
            }
            let from_share = m.repo.starts_with(crate::copies::FROM_SHARE);
            if from_share || !installed(app, &e, m) || app.jobs.downloading(&m.id) {
                continue;
            }
            match newest(app, &hub, &e, m) {
                Ok(found) => {
                    worked = true;
                    let mut all = lock(&app.newer.found);
                    match found {
                        Some(f) => all.insert(m.id.clone(), f),
                        None => all.remove(&m.id),
                    };
                }
                Err(err) => {
                    eprintln!("halosd: a newer {}: {err:#}", m.id);
                    problem = Some(err);
                }
            }
        }
    }
    lock(&app.newer.found).retain(|id, _| {
        let has = |e: &Arc<Engine>| e.any_model(id).is_ok_and(|m| installed(app, e, m));
        app.engines().iter().any(has)
    });
    match problem {
        Some(e) if !worked => Err(e),
        _ => Ok(()),
    }
}

fn newest(app: &Shared, hub: &Hub, e: &Arc<Engine>, m: &Model) -> Result<Option<Found>> {
    let added = is_added(app, e, &m.id);
    let dir = folder_in(&app.env.models, e, m);
    let mut changes = format!("https://huggingface.co/{}/commits/main", m.repo);
    let (new, what, total) = if !added {
        // The engine's own file says which version it wants.
        if is_complete(&dir, m) {
            return Ok(None);
        }
        let what = What::Known {
            engine: e.id.clone(),
            model: m.id.clone(),
        };
        (m.clone(), what, None)
    } else if let Some(p) = app.programs.find(&m.id) {
        // halOS names these at one version of their files, and moves it itself.
        if p.model.makes_mesh() && p.model.revision == m.revision {
            return Ok(None);
        }
        changes = format!(
            "https://github.com/peonist-ai/textiles/commits/main/{}",
            p.folder
        );
        let what = What::Loom {
            program: m.id.clone(),
        };
        (crate::loom::ready(app, &p)?, what, Some(p.size))
    } else {
        let t = hub.tree(&m.repo, None)?;
        if t.commit == m.revision {
            return Ok(None);
        }
        let Some(new) = same_variant(hub, e, m, &t)? else {
            return Ok(None);
        };
        let what = What::Repo {
            repo: m.repo.clone(),
            files: m.files.iter().map(|f| f.path.clone()).collect(),
        };
        (new, what, None)
    };
    if added && version(&new) == version(m) {
        return Ok(None);
    }
    let sizes = sizes(hub, &new)?;
    let all: u64 = sizes.values().sum();
    let total = total.unwrap_or(all);
    // A file with another hash is new. Which hashes an engine's file had before isn't known.
    let here = |path: &String, size: u64| {
        let sha = |m: &Model| {
            let f = m.files.iter().find(|f| f.path == *path);
            f.map(|f| f.sha256.clone())
        };
        // A converted file has another size than the published one.
        let converted = new
            .files
            .iter()
            .any(|f| f.path == *path && f.convert.is_some());
        fs::metadata(dir.join(path)).is_ok_and(|x| converted || x.len() == size)
            && (!added || sha(m) == sha(&new))
    };
    let same: u64 = sizes
        .iter()
        .filter(|(p, n)| here(p, **n))
        .map(|(_, n)| n)
        .sum();
    Ok(Some(Found {
        plan: Plan {
            engine: e.id.clone(),
            models: vec![new],
            added,
            total,
            update: true,
            restart_at: None,
        },
        what,
        download: total.saturating_sub(same),
        changes,
    }))
}

/// The same version of the model, such as the same size, in the newest state of its repository.
fn same_variant(hub: &Hub, e: &Engine, m: &Model, t: &crate::hub::Tree) -> Result<Option<Model>> {
    // Without itself, or it would be taken for its own family.
    let mut others = e.clone();
    others.models.retain(|x| x.id != m.id);
    for v in hub.variants(&others, t)? {
        if v.format != m.format {
            continue;
        }
        let mut new = hub.model(&others, t, &v, &m.id)?;
        if new.env == m.env {
            new.name = m.name.clone();
            return Ok(Some(new));
        }
    }
    Ok(None)
}

// ---- Putting it in place ---------------------------------------------------------------------------

/// Files that may not have changed don't download again. Both versions share them on the drive, and
/// each one's hash is checked like that of a download.
pub fn reuse(app: &App, e: &Engine, m: &Model) -> Result<()> {
    let (from, to) = (folder_in(&app.env.models, e, m), staged(app, &m.id));
    let before = run::added_models(&app.env.secure, &e.id);
    let before = before.iter().find(|a| a.id == m.id);
    for f in &m.files {
        let (old, new) = (from.join(&f.path), to.join(&f.path));
        let changed = before.is_some_and(|b| {
            b.files
                .iter()
                .any(|x| x.path == f.path && x.sha256 != f.sha256)
        });
        let plain = fs::symlink_metadata(&old).is_ok_and(|x| x.is_file());
        if changed || !plain || new.exists() {
            continue;
        }
        let folder = new.parent().context("no folder")?;
        as_owner(&app.env.models, || {
            fs::create_dir_all(folder)?;
            if f.convert.is_some() {
                // Without its note it would be made again.
                let _ = fs::hard_link(crate::convert::note(&old), crate::convert::note(&new));
            }
            // Not across two drives: then the file downloads again.
            let _ = fs::hard_link(&old, &new);
            std::io::Result::Ok(())
        })?;
    }
    Ok(())
}

/// Files that another model here has too, such as a lookup table both versions of a model read. They
/// are on the drive once, and each hash is checked like that of a download.
pub fn borrow(app: &App, e: &Engine, m: &Model, to: &Path) -> Result<()> {
    for f in &m.files {
        let new = to.join(&f.path);
        if new.exists() {
            continue;
        }
        let twin = e
            .all_models()
            .filter(|o| o.id != m.id && installed(app, e, o))
            .find_map(|o| {
                // A converted file isn't the one its hash names.
                let same = o
                    .files
                    .iter()
                    .find(|x| x.sha256 == f.sha256 && x.convert == f.convert)?;
                let old = folder_in(&app.env.models, e, o).join(&same.path);
                fs::symlink_metadata(&old)
                    .is_ok_and(|x| x.is_file())
                    .then_some(old)
            });
        if let Some(old) = twin {
            let folder = new.parent().context("no folder")?;
            as_owner(&app.env.models, || {
                fs::create_dir_all(folder)?;
                // Not across two drives: then the file downloads again.
                let _ = fs::hard_link(&old, &new);
                std::io::Result::Ok(())
            })?;
        }
    }
    Ok(())
}

/// Whether the new version is in place already, after a stop in the middle.
pub fn swapped(app: &App, e: &Engine, m: &Model) -> bool {
    !staged(app, &m.id).exists()
        && kept(app, &m.id).exists()
        && is_complete(&folder_in(&app.env.models, e, m), m)
        && last_swap(app, &m.id).is_some_and(|s| version(&s.after) == version(m))
}

/// The new version is whole: it takes the place of the other, which stays for going back. An engine
/// that runs keeps the files it has open until it restarts.
pub fn finish(app: &Shared, plan: &Plan) -> Result<()> {
    let e = app.engine(&plan.engine)?;
    let m = plan.models.last().context("no model")?;
    let dir = folder_in(&app.env.models, &e, m);
    if !swapped(app, &e, m) {
        let old = kept(app, &m.id);
        if dir.exists() {
            // While the version before still runs, to compare the new one with it.
            crate::check::before(app, None, Some(&m.id));
            if old.exists() {
                crate::drives::delete(app, &old)?;
            }
            let before = e.any_model(&m.id)?.clone();
            let after = m.clone();
            fs::create_dir_all(app.env.secure.join("models/previous"))?;
            let swap = Swap {
                before,
                after,
                ran: Some(false),
            };
            write_swap(app, &m.id, &swap)?;
            as_owner(&app.env.models, || {
                fs::create_dir_all(app.env.models.join(OLD))?;
                fs::rename(&dir, &old)
            })?;
        }
        as_owner(&app.env.models, || fs::rename(staged(app, &m.id), &dir))?;
    }
    if plan.added {
        add_model(app, &e, m)?;
    }
    lock(&app.newer.found).remove(&m.id);
    let used = used_by(app, &e, &m.id)?;
    if let (Some(e), Some(at)) = (used, plan.restart_at) {
        // The download may have taken longer than until then.
        updates::restart(app, &e.id, Some(at).filter(|at| *at > now()))?;
    }
    Ok(())
}

/// Which engine is set to run a model: the one in charge now, when several have it.
fn used_by(app: &App, own: &Engine, id: &str) -> Result<Option<Arc<Engine>>> {
    let conf = app.config()?;
    let uses = |e: &Arc<Engine>| {
        let current = conf.current().is_none_or(|x| x == e.id) || e.id == own.id;
        current && conf.engines.get(&e.id).is_some_and(|c| in_use(e, c, id))
    };
    let mut all = app.engines();
    all.retain(|e| e.any_model(id).is_ok() && uses(e));
    all.sort_by_key(|e| conf.current() != Some(e.id.as_str()));
    Ok(all.into_iter().next())
}

fn go_back(app: &Shared, e: &Engine, id: &str) -> Result<()> {
    let old = kept(app, id);
    ensure!(old.exists(), "the version before isn't here any more");
    let swap = last_swap(app, id).context("halOS doesn't know the version before any more")?;
    let m = e.any_model(id)?;
    let (dir, aside) = (folder_in(&app.env.models, e, m), staged(app, id));
    if aside.exists() {
        crate::drives::delete(app, &aside)?;
    }
    as_owner(&app.env.models, || {
        fs::create_dir_all(app.env.models.join(NEW))?;
        fs::rename(&dir, &aside)?;
        fs::rename(&old, &dir)
    })?;
    if is_added(app, e, id) {
        swap.before.check(e)?;
        add_model(app, e, &swap.before)?;
    }
    crate::drives::delete(app, &aside)?;
    fs::remove_file(swap_file(app, id))?;
    Ok(())
}

// ---- When the new one doesn't start ----------------------------------------------------------------

/// The model the engine is set to, if an update to it hasn't run yet.
fn untried(app: &App, e: &Engine) -> Option<(String, Swap)> {
    let conf = app.config().ok()?;
    let id = conf.engines.get(&e.id)?.model.clone()?;
    let swap = last_swap(app, &id).filter(|s| s.ran == Some(false))?;
    Some((id, swap))
}

/// Told of each look at the engine's container: what it was before, and what it is now.
pub fn seen(app: &App, e: &Engine, was: Seen, now: Seen) {
    // A process that was running all along read the files from before the swap.
    if was == Seen::Running {
        if now != Seen::Loading {
            app.newer.failing.store(false, Ordering::Relaxed);
        }
        return;
    }
    match now {
        // A start that failed before the container ran didn't try the new files.
        Seen::Ended if !engines::never_ran(app) => app.newer.failing.store(true, Ordering::Relaxed),
        Seen::Running => {
            app.newer.failing.store(false, Ordering::Relaxed);
            if let Some((id, mut swap)) = untried(app, e) {
                swap.ran = Some(true);
                if let Err(e) = write_swap(app, &id, &swap) {
                    eprintln!("halosd: {id}: {e:#}");
                }
                let _ = fs::remove_file(failed_file(app, &id));
            }
        }
        _ => {}
    }
}

/// An update that the engine can't start with is taken back, and the engine started again. Only a
/// model the user added can be: an engine's own file says which version it wants. Called every two
/// seconds.
pub fn revert_failed(app: &Shared) {
    let down = app
        .newer
        .failing
        .load(Ordering::Relaxed)
        .then(|| engines::down_for_good(app))
        .flatten();
    let Some(why) = down else {
        app.newer.down.store(0, Ordering::Relaxed);
        return;
    };
    // Twice in a row, so that a stop that is under way isn't taken for a failure.
    if app.newer.down.fetch_add(1, Ordering::Relaxed) < 1 {
        return;
    }
    app.newer.failing.store(false, Ordering::Relaxed);
    if let Err(e) = revert(app, why) {
        eprintln!("halosd: going back after an update: {e:#}");
    }
}

fn revert(app: &Shared, why: String) -> Result<()> {
    let conf = app.config()?;
    let e = app.engine(conf.active.as_deref().context("no engine")?)?;
    // halOS does this by itself, so it brings back no engine that was uninstalled meanwhile.
    if take_back(app, &e, &why)? && !crate::installed::uninstalled(app, &e.id) {
        engines::begin(app, &e.id).map_err(|f| anyhow::anyhow!(f.1))?;
    }
    Ok(())
}

/// Whether an update of `model` that never ran can be taken back.
pub fn can_take_back(app: &App, e: &Engine, model: &str) -> bool {
    untried(app, e).is_some_and(|(id, _)| {
        // It may be another engine's model that this one runs too.
        let added = owner(app, &id).is_ok_and(|own| is_added(app, &own, &id));
        id == model && added && kept(app, &id).exists()
    })
}

/// Puts the version before in place of an update that the engine didn't start with. False: there is
/// none to take back.
pub fn take_back(app: &Shared, e: &Engine, why: &str) -> Result<bool> {
    let Some((id, swap)) = untried(app, e) else {
        return Ok(false);
    };
    if !can_take_back(app, e, &id) {
        return Ok(false);
    }
    let own = owner(app, &id).map_err(|f| anyhow::anyhow!(f.1))?;
    let note = Failed {
        version: version(&swap.after),
        engine: e.version.clone(),
        engine_id: e.id.clone(),
        name: swap.after.name.clone(),
        why: why.into(),
    };
    go_back(app, &own, &id)?;
    system::write_file(&failed_file(app, &id), &serde_json::to_vec(&note)?, 0o600)?;
    // The newer one stays on offer.
    if let Err(e) = look_at(app, Some(&id)) {
        eprintln!("halosd: {e:#}");
    }
    Ok(true)
}

/// Updates that were taken back, for the bell: an id, the model's name, and why.
pub fn taken_back(app: &App) -> Vec<(String, String, String)> {
    let dir = app.env.secure.join("models/previous");
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    files
        .filter_map(|f| {
            let path = f.path();
            let id = path.file_name()?.to_str()?.strip_suffix(".failed")?;
            let note = failed(app, id)?;
            Some((
                format!("{id}-{}", note.version.get(..12)?),
                note.name,
                note.why,
            ))
        })
        .collect()
}

pub fn forget_previous(app: &App, id: &str) -> Result<()> {
    let old = kept(app, id);
    if old.exists() {
        crate::drives::delete(app, &old)?;
    }
    let _ = fs::remove_file(swap_file(app, id));
    Ok(())
}

/// The model is deleted, and everything about its versions with it.
pub fn forget_model(app: &App, id: &str) -> Result<()> {
    let _ = fs::remove_file(failed_file(app, id));
    forget_previous(app, id)
}

/// What deleting the version before would free. Files that both versions share stay.
pub fn previous_size(app: &App, id: &str) -> Option<u64> {
    fn own(dir: &Path) -> u64 {
        let files = fs::read_dir(dir).into_iter().flatten().flatten();
        files
            .filter_map(|f| Some((f.path(), f.metadata().ok()?)))
            .map(|(p, m)| match m.is_dir() {
                true => own(&p),
                false if m.nlink() > 1 => 0,
                false => m.len(),
            })
            .sum()
    }
    let old = kept(app, id);
    old.exists().then(|| own(&old))
}

// ---- Routes ----------------------------------------------------------------------------------------

type Json_ = Answer<Json<Value>>;

pub async fn check(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || {
        if let Err(e) = crate::loom::look(&app) {
            eprintln!("halosd: {e:#}");
        }
        look(&app).map_err(bad)?;
        Ok(Json(json!({ "found": lock(&app.newer.found).len() })))
    })
    .await
}

#[derive(Deserialize)]
pub struct When {
    /// When an engine that runs with it restarts, in Unix seconds. None: as soon as it is here.
    at: Option<u64>,
}

pub async fn update(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
    Body(w): Body<When>,
) -> Json_ {
    blocking(move || {
        if w.at.is_some_and(|at| at <= now()) {
            return refuse(StatusCode::BAD_REQUEST, "That time is in the past.");
        }
        let Some(mut f) = lock(&app.newer.found).get(&id).cloned() else {
            return refuse(StatusCode::NOT_FOUND, "There is no newer version of it.");
        };
        f.plan.restart_at = Some(w.at.unwrap_or(0));
        let name = f.plan.models.last().map(|m| m.name.clone());
        let title = format!("{}, newer version", name.unwrap_or_default());
        let job = app.jobs.start(&app, f.what, title, Some(f.plan))?;
        Ok(Json(json!({ "job": job })))
    })
    .await
}

fn owner(app: &App, id: &str) -> Answer<Arc<Engine>> {
    // The engine whose model it is, not one that only runs it too.
    let own = |e: &Arc<Engine>| e.any_model(id).is_ok_and(|m| !m.borrowed);
    let e = app.engines().into_iter().find(own);
    if app.jobs.downloading(id) {
        return refuse(
            StatusCode::CONFLICT,
            "It is being updated. Wait or cancel that first.",
        );
    }
    match e {
        Some(e) => Ok(e),
        None => refuse(StatusCode::NOT_FOUND, "That model isn't here."),
    }
}

/// To the version before the update. An engine that runs with it restarts at once.
pub async fn back(State(app): State<Shared>, _: Admin, UrlPath(id): UrlPath<String>) -> Json_ {
    blocking(move || {
        back_to_before(&app, &id)?;
        Ok(Json(json!({})))
    })
    .await
}

pub fn back_to_before(app: &Shared, id: &str) -> Answer<()> {
    let e = owner(app, id)?;
    go_back(app, &e, id).map_err(bad)?;
    let conf = app.config()?;
    if let Some(e) = used_by(app, &e, id)?
        && conf.active.as_deref() == Some(&e.id)
    {
        engines::launch(app, &e.id)?;
    }
    // The newer one is on offer again.
    if let Err(e) = look_at(app, Some(id)) {
        eprintln!("halosd: {e:#}");
    }
    Ok(())
}

/// Deletes the version before the update.
pub async fn forget(State(app): State<Shared>, _: Admin, UrlPath(id): UrlPath<String>) -> Json_ {
    blocking(move || {
        let e = owner(&app, &id)?;
        let used = used_by(&app, &e, &id)?;
        let swapped = fs::metadata(swap_file(&app, &id))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |t| t.as_secs());
        if let Some(e) = used
            && engines::running_since(&app).is_some_and(|t| t < swapped)
        {
            return refuse(
                StatusCode::CONFLICT,
                format!("{} still runs with it. Restart {0} first.", e.name),
            );
        }
        forget_previous(&app, &id)?;
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_the_engine_never_ran_is_not_called_failing() {
        let app = crate::idle::test_app("never-ran");
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../engines");
        let engine = halos::engine::load_all(&[shipped]).remove(0);
        let failing = |app: &App| app.newer.failing.load(Ordering::Relaxed);
        app.engine.unstarted.store(true, Ordering::Relaxed);
        seen(&app, &engine, Seen::Loading, Seen::Ended);
        assert!(!failing(&app));
        app.engine.unstarted.store(false, Ordering::Relaxed);
        seen(&app, &engine, Seen::Loading, Seen::Ended);
        assert!(failing(&app));
    }
}
