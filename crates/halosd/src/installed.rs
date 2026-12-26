//! Which engines and add-ons are on this machine, and taking them off it again.
//!
//! halOS comes with none of them: a container is downloaded when it is first used, or with Install.
//! Uninstall removes every version of it from the system drive. Its models and settings stay, and
//! nothing halOS does by itself downloads it again: see `Config::uninstalled`.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use halos::engine::Engine;
use halos::system::run;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, refuse, sentence};
use crate::auth::Admin;
use crate::{Shared, bench, engines, idle, models, selftest, switch, updates};

/// What the pages call the containers that run benchmarks. They are no engine, and come back the
/// next time somebody starts one.
pub const BENCH: &str = "bench";

/// How long a look at the drive is good for. halOS's own downloads and removals ask again at once.
const FRESH: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Installed {
    look: Mutex<Option<Look>>,
    /// Installs that go on, by id. Set to call one off.
    installing: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Why the last install failed, by id.
    failed: Mutex<HashMap<String, String>>,
}

/// What Podman had, and what that means for each engine asked about since.
struct Look {
    at: Instant,
    images: Arc<Vec<Image>>,
    found: HashMap<String, Presence>,
}

/// An image as `podman images --format json` lists it.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Image {
    id: String,
    #[serde(default)]
    names: Option<Vec<String>>,
    #[serde(default)]
    repo_digests: Option<Vec<String>>,
    #[serde(default)]
    size: u64,
}

impl Image {
    fn refs(&self) -> impl Iterator<Item = &str> {
        let all = self.names.iter().chain(&self.repo_digests);
        all.flatten().map(String::as_str)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize)]
pub struct Presence {
    /// Its container is on the drive, in some version.
    pub installed: bool,
    /// What its versions take together, at most: they can share parts.
    pub disk: u64,
    pub versions: usize,
}

// ---- What is on the drive ---------------------------------------------------------------------------

/// "ghcr.io/x/y" of "ghcr.io/x/y@sha256:..." or "ghcr.io/x/y:tag".
fn repo(name: &str) -> &str {
    let name = name.split_once('@').map_or(name, |n| n.0);
    match name.rsplit_once(':') {
        Some((repo, tag)) if !tag.contains('/') => repo,
        _ => name,
    }
}

/// The images of these repositories, without any that somebody else needs.
fn theirs<'a>(
    images: &'a [Image],
    repos: &BTreeSet<&str>,
    needed: &BTreeSet<String>,
) -> Vec<&'a Image> {
    images
        .iter()
        .filter(|i| i.refs().any(|r| repos.contains(repo(r))))
        .filter(|i| !i.refs().any(|r| needed.contains(r)))
        .collect()
}

/// What to hand `podman rmi` so that these go: their names in these repositories, or the id of one
/// that has no name. A name elsewhere stays, and the image with it.
fn names(images: &[&Image], repos: &BTreeSet<&str>) -> Vec<String> {
    let mut all = Vec::new();
    for i in images {
        match i.names.as_deref() {
            None | Some([]) => all.push(i.id.clone()),
            Some(names) => all.extend(names.iter().filter(|n| repos.contains(repo(n))).cloned()),
        }
    }
    all
}

/// Every container an engine or add-on has had a name for on this machine.
fn known_as(app: &App, id: &str) -> Vec<String> {
    match id {
        halos::audio::ID => vec![halos::audio::engine().image],
        halos::images::ID => vec![halos::images::engine().image],
        BENCH => bench::IMAGES.map(String::from).to_vec(),
        _ => {
            let mut all: Vec<String> = app
                .env
                .engine_dirs
                .iter()
                .flat_map(|d| halos::engine::load_all(std::slice::from_ref(d)))
                .filter(|e| e.id == id)
                .map(|e| e.image)
                .collect();
            all.extend(updates::previous_image(app, id));
            all
        }
    }
}

/// What the others still use, should two ever use the same container.
fn needed_by_others(app: &App, id: &str, gone: &BTreeSet<String>) -> BTreeSet<String> {
    let engines = app.engines();
    let own = engines.iter().map(|e| e.id.as_str());
    own.chain([halos::audio::ID, halos::images::ID, BENCH])
        .filter(|other| *other != id && !gone.contains(*other))
        .flat_map(|other| match engines.iter().find(|e| e.id == other) {
            Some(e) => {
                let previous = updates::previous_image(app, other);
                [Some(e.image.clone()), previous]
                    .into_iter()
                    .flatten()
                    .collect()
            }
            None => known_as(app, other),
        })
        .collect()
}

fn ask_podman(app: &App) -> Result<Vec<Image>> {
    let out = run(engines::podman(app).args(["images", "--format", "json"]))?;
    serde_json::from_str(&out).context("podman's list of images couldn't be read")
}

/// Whether it is on the drive, and what it takes there. Where Podman can't say, halOS takes it to be
/// there, and offers no download of what may be there already.
pub fn presence(app: &App, id: &str) -> Presence {
    let unknown = Presence {
        installed: true,
        ..Default::default()
    };
    let mut look = lock(&app.installed.look);
    if look.as_ref().is_none_or(|l| l.at.elapsed() >= FRESH) {
        let Ok(images) = ask_podman(app) else {
            return unknown;
        };
        *look = Some(Look {
            at: Instant::now(),
            images: Arc::new(images),
            found: HashMap::new(),
        });
    }
    let Some(look) = look.as_mut() else {
        return unknown;
    };
    if let Some(p) = look.found.get(id) {
        return *p;
    }
    let known = known_as(app, id);
    let repos: BTreeSet<&str> = known.iter().map(|r| repo(r)).collect();
    let all = theirs(&look.images, &repos, &BTreeSet::new());
    let p = Presence {
        installed: !all.is_empty(),
        disk: all.iter().map(|i| i.size).sum(),
        versions: all.len(),
    };
    look.found.insert(id.into(), p);
    p
}

/// Looks again next time.
pub fn forget(app: &App) {
    *lock(&app.installed.look) = None;
    switch::forget_images(app);
}

/// The drive the engines are on: its size and what is free, in bytes.
pub fn drive(app: &App) -> (u64, u64) {
    if app.env.fake_files {
        // The pretend machine has a system drive of its own too.
        let total = 100_000_000_000;
        let taken: u64 = ask_podman(app).map_or(0, |all| all.iter().map(|i| i.size).sum());
        return (total, total.saturating_sub(18_000_000_000 + taken));
    }
    let home = match app.env.dev() {
        true => app.env.secure.as_path(),
        false => Path::new(halos::live::ENGINE_HOME),
    };
    models::space(home)
}

/// For the Engines page: the drive the engines are on.
pub fn drive_json(app: &App) -> Value {
    let (total, free) = drive(app);
    json!({ "total": total, "free": free })
}

/// The benchmarks' containers, while they are on the drive.
pub fn bench_tools(app: &App) -> Value {
    let p = presence(app, BENCH);
    // Without an answer from Podman there is nothing to name.
    if p.installed && p.versions > 0 {
        json!({ "disk": p.disk })
    } else {
        Value::Null
    }
}

// ---- Whether it is wanted ---------------------------------------------------------------------------

/// Whether an admin uninstalled it and it is still gone. Then nothing downloads it by itself.
pub fn uninstalled(app: &App, id: &str) -> bool {
    app.config().is_ok_and(|c| c.uninstalled.contains(id))
}

/// Somebody asked for it, so it may be downloaded again.
pub fn wanted(app: &App, id: &str) -> Result<()> {
    if uninstalled(app, id) {
        app.change_config(|c| c.uninstalled.remove(id))?;
    }
    lock(&app.installed.failed).remove(id);
    Ok(())
}

/// Adds to what the pages show about an add-on whether it is here.
pub fn describe(app: &App, id: &str, out: &mut Value) {
    let p = presence(app, id);
    let (installing, install_error) = progress(app, id);
    out["installed"] = json!(p.installed);
    out["uninstalled"] = json!(!p.installed && uninstalled(app, id));
    out["disk"] = json!(p.disk);
    out["installing"] = json!(installing);
    out["install_error"] = json!(install_error);
}

/// What an add-on shows to somebody: why an install failed quotes Podman, which is for admins.
pub fn for_viewer(mut out: Value, admin: bool) -> Value {
    if !admin {
        out["install_error"] = json!("");
    }
    out
}

/// A download of its container ended.
pub fn pulled(app: &App, id: &str, came: bool) {
    if came {
        lock(&app.installed.failed).remove(id);
    }
    forget(app);
}

/// A model for an add-on is on its way again: its program comes along, as it did the first time.
pub fn with_model(app: &Shared, engine: &str) -> Result<()> {
    match engine {
        halos::audio::ID => install(app, Arc::new(halos::audio::engine())),
        halos::images::ID => install(app, Arc::new(halos::images::engine())),
        _ => Ok(()),
    }
}

/// Whether an install goes on, and why the last one failed.
pub fn progress(app: &App, id: &str) -> (bool, String) {
    let going = lock(&app.installed.installing).contains_key(id);
    let failed = lock(&app.installed.failed).get(id).cloned();
    (going, failed.unwrap_or_default())
}

// ---- Installing -----------------------------------------------------------------------------------

/// Downloads its container, unless it is here. Returns at once; the download shows among the others.
pub fn install(app: &Shared, e: Arc<Engine>) -> Result<()> {
    let id = e.id.clone();
    let was_uninstalled = uninstalled(app, &id);
    wanted(app, &id)?;
    if engines::has_image(app, &e) {
        forget(app);
        return Ok(());
    }
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut installing = lock(&app.installed.installing);
        if installing.contains_key(&id) {
            return Ok(());
        }
        installing.insert(id.clone(), stop.clone());
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let done = engines::pull(&app, &e, &stop);
        if let Err(err) = done {
            // It didn't come, so it is as it was before.
            if was_uninstalled
                && let Err(err) = app.change_config(|c| c.uninstalled.insert(id.clone()))
            {
                eprintln!("halosd: {err:#}");
            }
            if !stop.load(Ordering::Relaxed) {
                eprintln!("halosd: {id}: {err:#}");
                lock(&app.installed.failed).insert(id.clone(), sentence(&err));
            }
        }
        lock(&app.installed.installing).remove(&id);
        forget(&app);
    });
    Ok(())
}

// ---- Uninstalling ---------------------------------------------------------------------------------

/// What can be installed and uninstalled.
enum Program {
    Chat(Arc<Engine>),
    Sounds,
    Pictures,
    Bench,
}

fn program(app: &App, id: &str) -> Answer<Program> {
    Ok(match id {
        halos::audio::ID => Program::Sounds,
        halos::images::ID => Program::Pictures,
        BENCH => Program::Bench,
        _ => match app.engine(id) {
            Ok(e) => Program::Chat(e),
            Err(_) => return refuse(StatusCode::NOT_FOUND, "halOS has no engine of that name."),
        },
    })
}

/// Why it can't be uninstalled right now.
fn blocked(app: &Shared, id: &str, p: &Program) -> Option<&'static str> {
    if selftest::running(app) {
        return Some("The self-test is running. Uninstall it once that is done.");
    }
    if lock(&app.installed.installing).contains_key(id) {
        return Some("It is being installed. Cancel that first.");
    }
    let downloading = |e: Engine| e.models.iter().any(|m| app.jobs.downloading(&m.id));
    let making = "It is making something right now. Uninstall it once that is done.";
    let model = "A model for it is still downloading. Cancel that first, under Models.";
    match p {
        Program::Chat(e) => {
            if updates::busy(app, id) {
                return Some("An update for it is downloading. Uninstall it once that is done.");
            }
            if engines::has_op(app, id) {
                return Some("It is starting. Stop it first.");
            }
            if engines::starting_another(app, id) {
                return Some("Another engine is starting. Uninstall this one once that is done.");
            }
            match engines::summary(app, e).state {
                "running" => Some("It is running. Stop it first."),
                "starting" | "installing" => Some("It is starting. Stop it first."),
                "asleep" => {
                    Some("It is asleep, and would wake for the next request. Stop it first.")
                }
                _ => None,
            }
        }
        Program::Sounds if app.audio.turn.try_lock().is_err() => Some(making),
        Program::Sounds => downloading(halos::audio::engine()).then_some(model),
        Program::Pictures if app.images.turn.try_lock().is_err() => Some(making),
        Program::Pictures => downloading(halos::images::engine()).then_some(model),
        Program::Bench => bench::runs(app).then_some("A benchmark is running. Stop it first."),
    }
}

/// The downloaded models that no other installed engine can run.
fn left_alone(app: &App, p: &Program) -> Vec<String> {
    let here = |e: &Engine| {
        let mut all: Vec<(String, String)> = e
            .all_models()
            .filter(|m| models::installed(app, e, m))
            .map(|m| (m.id.clone(), m.name.clone()))
            .collect();
        all.dedup();
        all
    };
    match p {
        Program::Chat(e) => {
            let others: Vec<Arc<Engine>> = app
                .engines()
                .into_iter()
                .filter(|o| o.id != e.id && presence(app, &o.id).installed)
                .collect();
            here(e)
                .into_iter()
                .filter(|(id, _)| !others.iter().any(|o| o.any_model(id).is_ok()))
                .map(|m| m.1)
                .collect()
        }
        Program::Sounds => here(&halos::audio::engine())
            .into_iter()
            .map(|m| m.1)
            .collect(),
        Program::Pictures => here(&halos::images::engine())
            .into_iter()
            .map(|m| m.1)
            .collect(),
        Program::Bench => Vec::new(),
    }
}

/// Takes every version of it off the drive, and returns how much that freed.
fn uninstall(app: &Shared, id: &str) -> Answer<u64> {
    let p = program(app, id)?;
    if let Some(why) = blocked(app, id, &p) {
        return refuse(StatusCode::CONFLICT, why);
    }
    let meanwhile = "halOS is busy with it. Try again in a moment.";
    // Held until it is gone, so that nothing starts it meanwhile.
    let (_engine, _sounds, _pictures) = match &p {
        Program::Chat(_) => {
            // One that didn't start is still the one set to run.
            if app.config()?.active.as_deref() == Some(id) {
                engines::stop_now(app, id)?;
            }
            let Some(turn) = engines::hold(app).filter(|_| !engines::has_op(app, id)) else {
                return refuse(StatusCode::CONFLICT, meanwhile);
            };
            (Some(turn), None, None)
        }
        Program::Sounds => {
            let Ok(turn) = app.audio.turn.try_lock() else {
                return refuse(StatusCode::CONFLICT, meanwhile);
            };
            crate::audio::stop(app)?;
            (None, Some(turn), None)
        }
        Program::Pictures => {
            let Ok(turn) = app.images.turn.try_lock() else {
                return refuse(StatusCode::CONFLICT, meanwhile);
            };
            crate::images::stop(app)?;
            (None, None, Some(turn))
        }
        Program::Bench => (None, None, None),
    };
    let free = drive(app).1;
    // First, so that nothing downloads it again while it goes.
    if !matches!(p, Program::Bench) {
        app.change_config(|c| c.uninstall(id))?;
    }
    engines::forget_failure(app, id);
    lock(&app.installed.failed).remove(id);
    // Asleep, but no longer the one that is set to run, such as after `halos engine stop`: it
    // must not wake.
    if idle::nap(app, id).is_some() {
        idle::over(app, false);
    }
    let removed = remove(app, id);
    forget(app);
    removed?;
    Ok(drive(app).1.saturating_sub(free))
}

fn remove(app: &Shared, id: &str) -> Result<()> {
    let images = ask_podman(app).context("halOS couldn't ask what is on the drive")?;
    let known = known_as(app, id);
    let repos: BTreeSet<&str> = known.iter().map(|r| repo(r)).collect();
    let gone = app.config()?.uninstalled;
    let needed = needed_by_others(app, id, &gone);
    // A container that was left behind, such as by a power cut, holds on to its image. Podman
    // refuses to remove one that runs.
    let container = match id {
        halos::audio::ID => Some(halos::audio::CONTAINER),
        halos::images::ID => Some(halos::images::CONTAINER),
        BENCH => None,
        // All chat engines' containers have this one name. Another's is left alone.
        _ => app
            .config()
            .is_ok_and(|c| c.active.is_none())
            .then_some(halos::unit::NAME),
    };
    if let Some(c) = container {
        let _ = run(engines::podman(app).args(["rm", "--ignore", c]));
    }
    for name in names(&theirs(&images, &repos, &needed), &repos) {
        run(engines::podman(app).args(["rmi", "--ignore", &name]))
            .context("Podman couldn't remove it")?;
    }
    Ok(())
}

// ---- Routes ---------------------------------------------------------------------------------------

type Json_ = Answer<Json<Value>>;

pub async fn install_route(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
) -> Json_ {
    blocking(move || {
        let e = match program(&app, &id)? {
            Program::Chat(e) => e,
            Program::Sounds => Arc::new(halos::audio::engine()),
            Program::Pictures => Arc::new(halos::images::engine()),
            Program::Bench => {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "The next benchmark downloads what it needs.",
                );
            }
        };
        if updates::busy(&app, &id) {
            return refuse(StatusCode::CONFLICT, "It is being updated already.");
        }
        install(&app, e)?;
        Ok(Json(json!({})))
    })
    .await
}

/// Calls off an install.
pub async fn cancel_route(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
) -> Json_ {
    if let Some(stop) = lock(&app.installed.installing).get(&id) {
        stop.store(true, Ordering::Relaxed);
    }
    Ok(Json(json!({})))
}

/// What uninstalling would do, to ask before doing it.
pub async fn preview(State(app): State<Shared>, _: Admin, UrlPath(id): UrlPath<String>) -> Json_ {
    blocking(move || {
        let p = program(&app, &id)?;
        let now = presence(&app, &id);
        Ok(Json(json!({
            "blocked": blocked(&app, &id, &p),
            "disk": now.disk,
            "versions": now.versions,
            "models": left_alone(&app, &p),
        })))
    })
    .await
}

pub async fn uninstall_route(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
) -> Json_ {
    blocking(move || {
        let freed = uninstall(&app, &id)?;
        Ok(Json(json!({ "freed": freed })))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(id: &str, names: &[&str]) -> Image {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        Image {
            id: id.into(),
            repo_digests: Some(names.clone()),
            names: Some(names),
            size: 1,
        }
    }

    #[test]
    fn a_repository_is_a_name_without_its_tag_or_digest() {
        assert_eq!(repo("ghcr.io/a/b@sha256:00"), "ghcr.io/a/b");
        assert_eq!(repo("ghcr.io/a/b:1.0"), "ghcr.io/a/b");
        assert_eq!(repo("ghcr.io/a/b:1.0@sha256:00"), "ghcr.io/a/b");
        assert_eq!(repo("localhost:5000/a"), "localhost:5000/a");
        assert_eq!(repo("localhost:5000/a@sha256:00"), "localhost:5000/a");
    }

    #[test]
    fn every_version_goes_and_what_another_needs_stays() {
        let all = [
            image("1", &["ghcr.io/a/llama@sha256:new"]),
            image("2", &["ghcr.io/a/llama@sha256:old"]),
            image("3", &["ghcr.io/a/llama@sha256:shared"]),
            image("4", &["ghcr.io/a/halogen@sha256:x"]),
            image(
                "5",
                &["ghcr.io/a/llama@sha256:both", "ghcr.io/a/other@sha256:both"],
            ),
        ];
        let repos = BTreeSet::from(["ghcr.io/a/llama"]);
        let needed = BTreeSet::from(["ghcr.io/a/llama@sha256:shared".to_owned()]);
        let gone = theirs(&all, &repos, &needed);
        assert_eq!(
            gone.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["1", "2", "5"]
        );
        // Of the one under two names, only the one here goes.
        assert_eq!(
            names(&gone, &repos),
            [
                "ghcr.io/a/llama@sha256:new",
                "ghcr.io/a/llama@sha256:old",
                "ghcr.io/a/llama@sha256:both"
            ]
        );
    }

    #[test]
    fn one_without_a_name_goes_by_its_id() {
        let one = Image {
            id: "9".into(),
            names: None,
            repo_digests: Some(vec!["ghcr.io/a/llama@sha256:old".into()]),
            size: 1,
        };
        let repos = BTreeSet::from(["ghcr.io/a/llama"]);
        let all = [one];
        assert_eq!(
            names(&theirs(&all, &repos, &BTreeSet::new()), &repos),
            ["9"]
        );
    }

    #[test]
    fn what_podman_says_is_understood() {
        // As Podman 4.9 lists an image that was downloaded by its digest.
        let said = r#"[{"Id":"d4ff","RepoTags":null,"RepoDigests":["ghcr.io/x/y@sha256:17"],
            "Size":5868000,"Containers":0,"Names":["ghcr.io/x/y@sha256:17"],"Created":1}]"#;
        let all: Vec<Image> = serde_json::from_str(said).unwrap();
        assert_eq!(all[0].size, 5868000);
        assert_eq!(all[0].refs().count(), 2);
    }
}
