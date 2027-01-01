//! Downloads: each in its own thread, to follow, pause, resume and cancel. Unfinished ones go on
//! after a restart.

use std::collections::VecDeque;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use halos::engine::{Engine, Model, ModelFile};
use halos::model::{self, Watch, fetch, folder_in, free_bytes, is_complete, is_here, marker};
use halos::run;
use halos::system::{self, ENGINE_ID, as_owner, random_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, blocking, lock, now, refuse, sentence};
use crate::auth::Admin;
use crate::convert;
use crate::hub::Hub;
use crate::models::hub;
use crate::sources;

/// What was asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    /// A model of an engine file.
    Known { engine: String, model: String },
    /// A program of the Loom catalog.
    Loom { program: String },
    /// Something else from Hugging Face. No files: the first version that runs.
    Repo { repo: String, files: Vec<String> },
    /// A model in a folder of a share. An earlier halOS doesn't know this one: see save().
    Share {
        share: String,
        path: String,
        name: String,
    },
    /// A model of this machine, to a folder of a share.
    Send { share: String, model: String },
}

/// An unfinished download, as kept over a restart.
#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    id: String,
    title: String,
    what: What,
    paused: bool,
    /// Worked out once, so a repository that changes meanwhile doesn't mix two versions.
    plan: Option<Plan>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Plan {
    pub engine: String,
    pub models: Vec<Model>,
    /// The last one isn't in the engine's file.
    pub added: bool,
    pub total: u64,
    /// The last one replaces the version that is here, once it is whole.
    #[serde(default)]
    pub update: bool,
    /// When the engine restarts into it, if it runs with it: 0 is at once.
    #[serde(default)]
    pub restart_at: Option<u64>,
}

impl Plan {
    /// Where a model is while it downloads.
    fn folder(&self, app: &Shared, e: &Engine, m: &Model) -> PathBuf {
        if self.update && self.models.last().is_some_and(|l| l.id == m.id) {
            crate::newer::staged(app, &m.id)
        } else {
            folder_in(&app.env.models, e, m)
        }
    }
}

const GO: u8 = 0;
const PAUSE: u8 = 1;
const CANCEL: u8 = 2;

struct Job {
    id: String,
    kind: &'static str,
    what: Option<What>,
    info: Mutex<Info>,
    done: AtomicI64,
    total: AtomicU64,
    order: AtomicU8,
    /// The last few (time, bytes), to tell the speed.
    speed: Mutex<VecDeque<(Instant, i64)>>,
}

struct Info {
    /// For an engine's container: the engine or add-on it is for.
    engine: Option<String>,
    title: String,
    state: &'static str,
    message: String,
    model: Option<String>,
    updated: u64,
    plan: Option<Plan>,
}

impl Watch for Job {
    fn moved(&self, bytes: i64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
    }
    fn stop(&self) -> bool {
        self.order.load(Ordering::Relaxed) != GO
    }
}

impl Job {
    fn new(id: String, kind: &'static str, what: Option<What>, title: String) -> Job {
        Job {
            id,
            kind,
            what,
            info: Mutex::new(Info {
                engine: None,
                title,
                state: "running",
                message: String::new(),
                model: None,
                updated: now(),
                plan: None,
            }),
            done: AtomicI64::new(0),
            total: AtomicU64::new(0),
            order: AtomicU8::new(GO),
            speed: Default::default(),
        }
    }

    fn set(&self, state: &'static str, message: impl Into<String>) {
        let mut i = lock(&self.info);
        i.state = state;
        i.message = message.into();
        i.updated = now();
    }

    fn state(&self) -> &'static str {
        lock(&self.info).state
    }

    fn json(&self) -> Value {
        let i = lock(&self.info);
        let total = self.total.load(Ordering::Relaxed);
        let done = (self.done.load(Ordering::Relaxed).max(0) as u64).min(total);
        let rate = if i.state == "running" { self.rate() } else { 0 };
        let repo = match &self.what {
            Some(What::Repo { repo, .. }) => Some(repo),
            _ => i.plan.as_ref().and_then(|p| Some(&p.models.last()?.repo)),
        };
        // What the SMB/NFS page marks while it is on its way.
        let (share, sends, fetches) = match &self.what {
            Some(What::Send { share, model }) => (Some(share), Some(model), None),
            Some(What::Share { share, path, name }) => (Some(share), None, Some((path, name))),
            _ => (None, None, None),
        };
        let fetches = fetches.map(|(path, name)| json!({ "path": path, "name": name }));
        json!({ "id": self.id, "kind": self.kind, "engine": i.engine, "copy": share.is_some(), "share": share, "sends": sends, "fetches": fetches, "title": i.title, "state": i.state, "done": done,
                "total": total, "rate": rate, "message": i.message, "model": i.model, "repo": repo, "updated": i.updated })
    }

    /// Bytes per second over the last ten seconds.
    fn rate(&self) -> u64 {
        let s = lock(&self.speed);
        let (Some(a), Some(b)) = (s.front(), s.back()) else {
            return 0;
        };
        let t = b.0.duration_since(a.0).as_secs_f64();
        if t < 0.5 {
            return 0;
        }
        ((b.1 - a.1).max(0) as f64 / t) as u64
    }
}

#[derive(Default)]
pub struct Jobs {
    all: Mutex<Vec<Arc<Job>>>,
}

impl Jobs {
    /// Everything that isn't over first, then the newest.
    pub fn json(&self) -> Vec<Value> {
        let mut all: Vec<Value> = lock(&self.all).iter().rev().map(|j| j.json()).collect();
        all.sort_by_key(|j| !matches!(j["state"].as_str(), Some("running" | "paused")));
        all.truncate(50);
        all
    }

    pub fn copying_with(&self, id: &str) -> bool {
        let is = |w: &Option<What>| matches!(w, Some(What::Share { share, .. } | What::Send { share, .. }) if share == id);
        lock(&self.all)
            .iter()
            .any(|j| is(&j.what) && matches!(j.state(), "running" | "paused"))
    }

    /// Whether this model is on its way to a share, so its files have to stay.
    pub fn sending(&self, id: &str) -> bool {
        let is = |w: &Option<What>| matches!(w, Some(What::Send { model, .. }) if model == id);
        lock(&self.all)
            .iter()
            .any(|j| is(&j.what) && matches!(j.state(), "running" | "paused"))
    }

    pub fn downloading(&self, model: &str) -> bool {
        lock(&self.all).iter().any(|j| {
            let i = lock(&j.info);
            matches!(i.state, "running" | "paused") && i.model.as_deref() == Some(model)
        })
    }

    /// The names of the models that downloads which aren't over are for.
    fn planned(&self) -> Vec<String> {
        let all = lock(&self.all);
        let plans = all.iter().filter_map(|j| {
            let i = lock(&j.info);
            let under_way = matches!(i.state, "running" | "paused" | "failed");
            i.plan.clone().filter(|_| under_way)
        });
        plans.flat_map(|p| p.models).map(|m| m.id).collect()
    }

    /// Notes how far each one is. Called every second.
    pub fn measure(&self) {
        for j in lock(&self.all).iter() {
            let mut s = lock(&j.speed);
            if j.state() == "running" {
                s.push_back((Instant::now(), j.done.load(Ordering::Relaxed)));
                if s.len() > 10 {
                    s.pop_front();
                }
            } else {
                s.clear();
            }
        }
    }

    fn find(&self, id: &str) -> Option<Arc<Job>> {
        lock(&self.all).iter().find(|j| j.id == id).cloned()
    }

    pub fn image(&self, engine: &str, title: &str) -> String {
        let j = Job::new(
            random_hex(6).unwrap_or_default(),
            "image",
            None,
            title.into(),
        );
        lock(&j.info).engine = Some(engine.into());
        j.set(
            "running",
            "Downloading the engine. This is several gigabytes, once for each version.",
        );
        let id = j.id.clone();
        lock(&self.all).push(Arc::new(j));
        id
    }

    pub fn image_done(&self, id: &str, result: &Result<()>, cancelled: bool) {
        let Some(j) = self.find(id) else { return };
        match result {
            Ok(()) => j.set("done", ""),
            Err(_) if cancelled => j.set("cancelled", ""),
            Err(e) => j.set("failed", sentence(e)),
        }
    }

    pub fn add(&self, app: &Shared, what: What, title: String) -> Answer<String> {
        self.start(app, what, title, None)
    }

    /// With a plan, exactly that is downloaded.
    pub fn start(
        &self,
        app: &Shared,
        what: What,
        title: String,
        plan: Option<Plan>,
    ) -> Answer<String> {
        // Asking twice for the same is asking once.
        let same = lock(&self.all)
            .iter()
            .find(|j| {
                matches!(j.state(), "running" | "paused" | "failed")
                    && j.what.as_ref() == Some(&what)
            })
            .cloned();
        if let Some(j) = same {
            if j.state() != "running" {
                if plan.is_some() {
                    lock(&j.info).plan = plan;
                }
                go_on(app, &j);
            }
            return Ok(j.id.clone());
        }
        let j = Arc::new(Job::new(random_hex(6)?, "model", Some(what.clone()), title));
        if let What::Known { model: id, .. } | What::Loom { program: id } = what {
            lock(&j.info).model = Some(id);
        }
        if let Some(p) = plan {
            let mut i = lock(&j.info);
            i.model = p.models.last().map(|m| m.id.clone());
            i.plan = Some(p);
        }
        lock(&self.all).push(j.clone());
        save(app)?;
        go_on(app, &j);
        Ok(j.id.clone())
    }
}

fn save(app: &Shared) -> Answer<()> {
    let list: Vec<Saved> = lock(&app.jobs.all)
        .iter()
        .filter_map(|j| {
            let i = lock(&j.info);
            matches!(i.state, "running" | "paused" | "failed").then_some(())?;
            Some(Saved {
                id: j.id.clone(),
                title: i.title.clone(),
                what: j.what.clone()?,
                paused: i.state != "running",
                plan: i.plan.clone(),
            })
        })
        .collect();
    // Apart, so that halOS still reads its settings after going back to a version without shares,
    // or without copying to them.
    let (sends, rest): (Vec<_>, Vec<_>) = list
        .into_iter()
        .partition(|s| matches!(s.what, What::Send { .. }));
    let (copies, downloads) = rest
        .into_iter()
        .partition(|s| matches!(s.what, What::Share { .. }));
    app.change_web(|w| {
        w.sends = sends;
        w.copies = copies;
        w.downloads = downloads;
        Ok(())
    })
}

/// Goes on with what wasn't finished before a restart or while the settings were locked.
pub fn load(app: &Shared) {
    let Ok(saved) = app.web(|w| [&w.downloads[..], &w.copies[..], &w.sends[..]].concat()) else {
        return;
    };
    for s in saved {
        if app.jobs.find(&s.id).is_some() {
            continue;
        }
        let j = Arc::new(Job::new(s.id, "model", Some(s.what.clone()), s.title));
        {
            let mut i = lock(&j.info);
            i.model = match (&s.plan, s.what) {
                (Some(p), _) => p.models.last().map(|m| m.id.clone()),
                (None, What::Known { model: id, .. } | What::Loom { program: id }) => Some(id),
                _ => None,
            };
            i.plan = s.plan;
            if s.paused {
                i.state = "paused";
            }
        }
        if let Some(p) = &lock(&j.info).plan {
            j.total.store(p.total, Ordering::Relaxed);
            if s.paused
                && let Ok(e) = app.downloads_for(&p.engine)
            {
                let have: u64 = p
                    .models
                    .iter()
                    .map(|m| model::bytes_in(&p.folder(app, &e, m)))
                    .sum();
                j.done.store(have as i64, Ordering::Relaxed);
            }
        }
        lock(&app.jobs.all).push(j.clone());
        if !s.paused {
            go_on(app, &j);
        }
    }
}

fn go_on(app: &Shared, j: &Arc<Job>) {
    j.order.store(GO, Ordering::Relaxed);
    j.set("running", "Getting ready");
    let (app, j) = (app.clone(), j.clone());
    std::thread::spawn(move || {
        let result = work(&app, &j);
        let order = j.order.load(Ordering::Relaxed);
        match result {
            Ok(()) => {
                let total = j.total.load(Ordering::Relaxed);
                j.done.store(total as i64, Ordering::Relaxed);
                j.set("done", "");
            }
            Err(_) if order == CANCEL => {
                clean(&app, &j);
                j.set("cancelled", "");
            }
            Err(_) if order == PAUSE => j.set("paused", ""),
            Err(e) => {
                eprintln!("halosd: {}: {e:#}", lock(&j.info).title);
                j.set("failed", sentence(&e));
            }
        }
        if let Err(f) = save(&app) {
            eprintln!("halosd: can't save the list of downloads: {}", f.1);
        }
    });
}

/// Deletes what a cancelled download left, except models that were whole before.
fn clean(app: &Shared, j: &Job) {
    if matches!(j.what, Some(What::Share { .. })) {
        let stage = crate::newer::staged(app, &j.id);
        let _ = as_owner(&app.env.models, || fs::remove_dir_all(stage));
        return;
    }
    if let Some(What::Send { share, model }) = &j.what {
        crate::sends::clean(app, share, model);
        return;
    }
    let Some(p) = lock(&j.info).plan.clone() else {
        return;
    };
    let Ok(e) = app.downloads_for(&p.engine) else {
        return;
    };
    for m in &p.models {
        let dir = p.folder(app, &e, m);
        if (p.update || !is_complete(&dir, m)) && !anothers(app, &dir, &m.repo) {
            let _ = crate::drives::delete(app, &dir);
        }
    }
}

/// Folders in the models area that aren't a model's own: the NPU's models are in one, and the
/// benchmarks keep theirs in another.
pub const RESERVED: [&str; 2] = ["npu", "benchmarks"];

/// The ids of these engines' models.
fn ids<'a>(engines: impl Iterator<Item = &'a Engine>) -> HashSet<String> {
    engines
        .flat_map(|e| {
            let small = e.npu.iter().flat_map(|n| &n.models);
            e.models.iter().chain(small).map(|m| m.id.clone())
        })
        .collect()
}

/// Whether a model of this folder's name is listed there that comes from somewhere else: its files
/// are not this download's to delete.
pub fn anothers(app: &App, dir: &Path, repo: &str) -> bool {
    let engines = app.engines();
    let beside = [halos::audio::engine(), halos::images::engine()];
    engines.iter().map(|e| &**e).chain(&beside).any(|e| {
        let small = e.npu.iter().flat_map(|n| &n.models);
        let mut all = e.models.iter().chain(small);
        all.any(|m| m.repo != repo && halos::model::folder_in(&app.env.models, e, m) == dir)
    })
}

/// Whether another model has this id. All engines and add-ons keep their models side by side, so
/// a name that one of them uses is taken for all, and so is one in the Loom catalog.
pub fn taken(app: &App) -> impl Fn(&str) -> bool {
    let engines = app.engines();
    let beside = [halos::audio::engine(), halos::images::engine()];
    let mut all = ids(engines.iter().map(|e| &**e).chain(&beside));
    all.extend(app.programs.all().into_iter().map(|p| p.model.id));
    // A download that isn't over holds its names too: its model is listed only at its end.
    all.extend(app.jobs.planned());
    move |id| all.contains(id)
}

/// A name for the model's folder that nothing else has.
pub fn new_id(repo: &str, variant: &str, taken: impl Fn(&str) -> bool) -> String {
    let short = repo.split('/').next_back().unwrap_or(repo);
    let text = if variant == "model" || variant.contains(' ') {
        short.to_owned()
    } else {
        format!("{short}-{variant}")
    };
    let id: String = text
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' {
                c
            } else {
                '-'
            }
        })
        .take(56)
        .collect();
    let id = match id.trim_matches(['-', '.']) {
        "" => "model".to_owned(),
        // Names that start like this are the Loom catalog's.
        id if id.starts_with("loom-") => format!("repo-{id}"),
        id => id.to_owned(),
    };
    (1..)
        .map(|n| {
            if n == 1 {
                id.clone()
            } else {
                format!("{id}-{n}")
            }
        })
        .find(|i| !RESERVED.contains(&i.as_str()) && !taken(i))
        .unwrap_or(id)
}

/// Where a file of a model comes from, and the token to send there. The Hugging Face token is
/// only for Hugging Face.
pub fn source_of<'a>(
    app: &App,
    m: &Model,
    f: &ModelFile,
    token: Option<&'a str>,
) -> (String, Option<&'a str>) {
    match &f.from {
        Some(s) if s.github => {
            let raw = &app.env.github_raw;
            (format!("{raw}/{}/{}/{}", s.repo, s.revision, s.path), None)
        }
        _ => (model::url(&app.env.hugging_face, m, f), token),
    }
}

fn make_plan(app: &Shared, what: &What) -> Result<Plan> {
    let hub = hub(app);
    let (engine, models, added) = match what {
        What::Known { engine, model } => {
            let e = app.downloads_for(engine)?;
            let m = e.any_model(model)?;
            ensure!(
                !m.repo.starts_with(crate::copies::FROM_SHARE),
                "{} came from a share. Copy it from there again",
                m.name
            );
            let mut all: Vec<Model> = m
                .needs
                .iter()
                .map(|n| e.npu_model(n).cloned())
                .collect::<Result<_>>()?;
            all.push(m.clone());
            (e.id.clone(), all, false)
        }
        What::Loom { program } => {
            let p = app
                .programs
                .find(program)
                .context("this program isn't in the catalog any more")?;
            let env = crate::hub::checkpoint_env;
            let e = app.engines().into_iter().find(|e| env(e).is_some());
            return Ok(Plan {
                engine: e.context("no engine here runs Loom programs")?.id.clone(),
                models: vec![crate::loom::ready(app, &p)?],
                added: true,
                total: p.size,
                update: false,
                restart_at: None,
            });
        }
        What::Share { .. } | What::Send { .. } => bail!("a share has no list to download"),
        What::Repo { repo, files } => {
            let t = sources::tree(app, &hub, repo)?;
            let mut found = None;
            for e in app.engines() {
                // A model for the NPU is always one of the engine file's.
                if let Some(m) = e
                    .npu
                    .iter()
                    .flat_map(|n| &n.models)
                    .find(|m| m.repo == *repo)
                {
                    let known = What::Known {
                        engine: e.id.clone(),
                        model: m.id.clone(),
                    };
                    return make_plan(app, &known);
                }
                let mut all = hub.variants(&e, &t)?;
                let at = all
                    .iter()
                    .position(|v| {
                        !files.is_empty() && v.files().iter().all(|f| files.iter().any(|x| x == f))
                    })
                    .or_else(|| all.iter().position(|v| hub.known(&e, &t, v).is_some()))
                    .unwrap_or(0);
                if !all.is_empty() {
                    found = Some((e.clone(), all.swap_remove(at)));
                    break;
                }
            }
            let (e, v) =
                found.with_context(|| format!("no engine on this halOS can run {repo}"))?;
            match hub.known(&e, &t, &v) {
                Some(m) => {
                    let added = run::added_models(&app.env.secure, &e.id);
                    (
                        e.id.clone(),
                        vec![m.clone()],
                        added.iter().any(|a| a.id == m.id),
                    )
                }
                None => {
                    let id = new_id(repo, &v.name, taken(app));
                    (e.id.clone(), vec![hub.model(&e, &t, &v, &id)?], true)
                }
            }
        }
    };
    let mut total = 0;
    for m in &models {
        total += match sizes(&hub, m) {
            Ok(s) => s.values().sum(),
            // Hugging Face can't say. The site the files come from can.
            Err(e) => sources::sizes(app, m).ok_or(e)?,
        };
    }
    Ok(Plan {
        engine,
        models,
        added,
        total,
        update: false,
        restart_at: None,
    })
}

/// Sizes come from the site: engine files only have the hashes. Files on GitHub are left out.
pub fn sizes(hub: &Hub, m: &Model) -> Result<BTreeMap<String, u64>> {
    let mut trees = BTreeMap::new();
    let mut out = BTreeMap::new();
    for f in &m.files {
        if f.from.as_ref().is_some_and(|s| s.github) {
            continue;
        }
        let (repo, revision, path) = match &f.from {
            Some(s) => (&s.repo, &s.revision, &s.path),
            None => (&m.repo, &m.revision, &f.path),
        };
        let key = (repo.clone(), revision.clone());
        if !trees.contains_key(&key) {
            trees.insert(key.clone(), hub.tree(repo, Some(revision))?);
        }
        let size = trees[&key].files.get(path).map(|x| x.size);
        out.insert(
            f.path.clone(),
            size.with_context(|| format!("{repo} has no {path} any more"))?,
        );
    }
    Ok(out)
}

pub(crate) fn on_models_disk(app: &Shared) -> Result<()> {
    fs::create_dir_all(&app.env.models)?;
    ensure!(
        app.env.dev() || halos::system::is_mounted(halos::system::MODELS),
        "the disk for models isn't ready. Restart the machine"
    );
    Ok(())
}

/// Tells the engine about a model that isn't in its file.
pub fn add_model(app: &Shared, e: &Engine, m: &Model) -> Result<()> {
    let mut added = run::added_models(&app.env.secure, &e.id);
    added.retain(|a| a.id != m.id);
    added.push(m.clone());
    run::save_added_models(&app.env.secure, &e.id, &added)
}

fn work(app: &Shared, j: &Job) -> Result<()> {
    let what = j.what.as_ref().context("nothing to download")?;
    if let What::Send { share, model } = what {
        j.done.store(0, Ordering::Relaxed);
        return crate::sends::work(
            app,
            share,
            model,
            &crate::copies::Told {
                id: &j.id,
                watch: j,
                total: &|n| j.total.store(n, Ordering::Relaxed),
                say: &|text| j.set("running", text),
            },
        );
    }
    if let What::Share { share, path, name } = what {
        on_models_disk(app)?;
        j.set("running", "Reading the files on the share");
        j.done.store(0, Ordering::Relaxed);
        let id = crate::copies::work(
            app,
            share,
            path,
            name,
            &crate::copies::Told {
                id: &j.id,
                watch: j,
                total: &|n| j.total.store(n, Ordering::Relaxed),
                say: &|text| j.set("running", text),
            },
        )?;
        lock(&j.info).model = Some(id);
        return Ok(());
    }
    // One at a time from choosing the names to holding them, so that two can't choose the same.
    static PLANNING: Mutex<()> = Mutex::new(());
    // A list made without the hash of every file is made again, not tried again.
    let hashed = |p: &Plan| {
        let mut files = p.models.iter().flat_map(|m| &m.files);
        files.all(|f| f.sha256.len() == 64 && f.sha256.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let ready = lock(&j.info).plan.clone().filter(hashed);
    let plan = match ready {
        Some(p) => p,
        None => {
            j.set("running", "Reading the list of files");
            let _one = lock(&PLANNING);
            ensure!(!j.stop(), "stopped");
            let p = make_plan(app, what)?;
            for m in &p.models {
                crate::accept::check(app, m).map_err(|f| anyhow::anyhow!(f.1))?;
            }
            let mut i = lock(&j.info);
            i.model = p.models.last().map(|m| m.id.clone());
            i.plan = Some(p.clone());
            p
        }
    };
    if let Err(f) = save(app) {
        bail!(f.1);
    }
    ensure!(!j.stop(), "stopped");
    j.total.store(plan.total, Ordering::Relaxed);
    j.done.store(0, Ordering::Relaxed);
    let e = app.downloads_for(&plan.engine)?;
    for m in &plan.models {
        m.check(&e)
            .with_context(|| format!("{} can't be downloaded safely", m.name))?;
    }
    let hub = hub(app);
    let token = crate::auth::token(app);
    let models = &app.env.models;

    on_models_disk(app)?;
    if plan.update
        && let Some(m) = plan.models.last()
    {
        if crate::newer::swapped(app, &e, m) {
            return crate::newer::finish(app, &plan);
        }
        crate::newer::reuse(app, &e, m)?;
    }
    for m in &plan.models {
        let dir = plan.folder(app, &e, m);
        // Its drive isn't here: it comes again, on one that is.
        halos::drives::forget_missing(&dir)?;
        // A new model goes where there is the most room. Helper models stay on the first drive.
        if !plan.update
            && !e.is_npu_model(&m.id)
            && !dir.exists()
            && let Some(drive) = crate::drives::roomiest(app)
        {
            halos::drives::place(&dir, &drive)?;
        }
        crate::newer::borrow(app, &e, m, &dir)?;
    }
    let have: u64 = plan
        .models
        .iter()
        .map(|m| model::bytes_in(&plan.folder(app, &e, m)))
        .sum();
    // Where the model itself goes. Helper models are small next to it.
    let place = plan.models.last().map(|m| plan.folder(app, &e, m));
    let place = place.filter(|p| p.exists()).unwrap_or(models.clone());
    let (need, free) = (plan.total.saturating_sub(have), free_bytes(&place)?);
    // Converting needs both the published file and the new one for a while.
    let spare: u64 = if plan
        .models
        .iter()
        .any(|m| m.files.iter().any(|f| f.convert.is_some()))
    {
        8 << 30
    } else {
        2 << 30
    };
    ensure!(
        free > need + spare,
        "there isn't enough space. This needs {} GB more and {} GB is free. Delete a model you don't use",
        (need + spare) / 1_000_000_000,
        free / 1_000_000_000
    );

    let agent = model::agent();
    let mut torrents = sources::Torrents::new(app)?;
    for m in &plan.models {
        let dir = plan.folder(app, &e, m);
        // A helper that is here works, even if there is a newer one.
        let helper = plan.models.last().is_some_and(|l| l.id != m.id);
        if is_complete(&dir, m) || (helper && is_here(&dir, m)) {
            j.moved(
                m.files
                    .iter()
                    .filter_map(|f| fs::metadata(dir.join(&f.path)).ok())
                    .map(|x| x.len() as i64)
                    .sum(),
            );
            continue;
        }
        // The engine's account can write here: root does no more than it could.
        let owner = &app.env.models;
        as_owner(owner, || {
            let made = fs::create_dir_all(&dir);
            let _ = fs::remove_file(marker(&dir));
            made
        })?;
        let here = match &mut torrents {
            Some(t) => {
                j.set("running", format!("Downloading from {}", t.site.name()));
                t.fetch(app, m, &dir, j)?
            }
            None => Default::default(),
        };
        for (n, f) in m.files.iter().enumerate() {
            if here.contains(&f.path) {
                continue;
            }
            j.set("running", format!("File {} of {}", n + 1, m.files.len()));
            let (url, token) = source_of(app, m, f, token.as_deref());
            let to = dir.join(&f.path);
            let got = as_owner(owner, || match &f.convert {
                None => fetch(&agent, &url, token, f, &to, j),
                Some(_) if convert::is_made(&to, &f.sha256) => {
                    j.moved(fs::metadata(&to)?.len() as i64);
                    Ok(())
                }
                Some(recipe) => {
                    let source = convert::source(&to);
                    fetch(&agent, &url, token, f, &source, j).and_then(|()| {
                        j.set(
                            "running",
                            format!("Converting file {} of {}", n + 1, m.files.len()),
                        );
                        convert::make(recipe, &f.sha256, &source, &to)
                    })
                }
            });
            if let Err(err) = got {
                return Err(match err.downcast::<ureq::Error>() {
                    Ok(u) => hub.explain(u, &m.repo),
                    Err(other) => other.context(f.path.clone()),
                });
            }
        }
        give_to_engine(app, &dir)?;
        // Known to the engine before it counts as whole.
        if plan.added && !plan.update && Some(&m.id) == plan.models.last().map(|l| &l.id) {
            add_model(app, &e, m)?;
        }
        as_owner(owner, || fs::write(marker(&dir), &m.revision))?;
    }
    if plan.update {
        j.set("running", "Putting the new version in place");
        return crate::newer::finish(app, &plan);
    }
    Ok(())
}

/// The engine's account owns the models, so that its container may read them. halOS writes them
/// as that account; this is for files that come from elsewhere, and from an earlier halOS.
pub fn give_to_engine(app: &App, path: &Path) -> Result<()> {
    if app.env.dev() {
        return Ok(());
    }
    // On another drive: through halOS's own link to it, and no other link.
    let there = halos::drives::target(path, &app.env.drives);
    let (root, path) = match &there {
        Some(there) => (&app.env.drives, there.as_path()),
        None => (&app.env.models, path),
    };
    system::give(root, path, ENGINE_ID, ENGINE_ID, &[])?;
    Ok(())
}

/// Run at each start, before anything writes: halOS before 0.2.0 left some files as root's.
pub fn own_folders(app: &App) {
    if app.env.dev() {
        return;
    }
    // What engines keep is theirs already, under ids of their own. So are their containers on a
    // network start that keeps them on the models' disk.
    let engines = [".cache", halos::live::ALLOWED];
    let all: [(&Path, &[&str]); 2] = [(&app.env.models, &engines), (&app.env.drives, &[])];
    for (root, keep) in all {
        if root.is_dir()
            && let Err(e) = system::give(root, root, ENGINE_ID, ENGINE_ID, keep)
        {
            eprintln!("halosd: {}: {e}", root.display());
        }
    }
}

pub async fn act(
    State(app): State<Shared>,
    _: Admin,
    UrlPath((id, action)): UrlPath<(String, String)>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let Some(j) = app.jobs.find(&id).filter(|j| j.kind == "model") else {
            return refuse(StatusCode::NOT_FOUND, "That download is gone.");
        };
        let state = j.state();
        match (action.as_str(), state) {
            ("pause", "running") => j.order.store(PAUSE, Ordering::Relaxed),
            ("resume", "paused" | "failed") => {
                if let Some(What::Known { engine, .. }) = &j.what {
                    crate::installed::with_model(&app, engine)?;
                }
                go_on(&app, &j)
            }
            ("cancel", "running") => j.order.store(CANCEL, Ordering::Relaxed),
            ("cancel", "paused" | "failed") => {
                clean(&app, &j);
                j.set("cancelled", "");
                save(&app)?;
            }
            ("pause" | "resume" | "cancel", _) => {
                return refuse(StatusCode::CONFLICT, "The download is past that already.");
            }
            _ => return refuse(StatusCode::NOT_FOUND, "halOS doesn't know that action."),
        }
        Ok(Json(json!({})))
    })
    .await
}

pub async fn clear(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        if let Some(j) = app.jobs.find(&id) {
            match j.state() {
                "running" | "paused" => {
                    return refuse(StatusCode::CONFLICT, "It isn't finished. Cancel it first.");
                }
                "failed" => clean(&app, &j),
                _ => {}
            }
            lock(&app.jobs.all).retain(|x| x.id != id);
            save(&app)?;
        }
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_are_plain_and_free() {
        let e = Engine::parse(include_str!("../../../../engines/halogen.json")).unwrap();
        let used = |id: &str| e.any_model(id).is_ok();
        assert_eq!(
            new_id("Some_One/My Model_HGN", "model", used),
            "my-model-hgn"
        );
        assert_eq!(new_id("a/B", "x-ht4", used), "b-x-ht4");
        assert_eq!(new_id("a/qwen3.8-27b", "model", used), "qwen3.8-27b-2");
        // Never the folder of the NPU's models, the benchmarks' or the models area itself.
        assert_eq!(new_id("x/npu", "model", used), "npu-2");
        assert_eq!(new_id("x/NPU.", "model", used), "npu-2");
        assert_eq!(new_id("x/Benchmarks", "model", used), "benchmarks-2");
        assert_eq!(new_id("x/...", "model", used), "model");
        assert_eq!(new_id("x/npu", "ht4", used), "npu-ht4");
        assert_eq!(new_id("x/Loom-Thing", "model", used), "repo-loom-thing");
    }

    #[test]
    fn a_download_that_is_not_over_holds_its_names_and_no_other_models_folder() {
        let app = crate::idle::test_app("names");
        let audio = halos::audio::engine();
        let listed = &audio.models[0];
        let dir = halos::model::folder_in(&app.env.models, &audio, listed);
        assert!(anothers(&app, &dir, "x/y"));
        assert!(!anothers(&app, &dir, &listed.repo));
        assert!(!anothers(&app, &app.env.models.join("free"), "x/y"));

        let mut m = listed.clone();
        m.id = "not-there-yet".into();
        let j = Arc::new(Job::new("1".into(), "model", None, "x".into()));
        lock(&j.info).plan = Some(Plan {
            engine: audio.id.clone(),
            models: vec![m],
            added: true,
            total: 0,
            update: false,
            restart_at: None,
        });
        lock(&app.jobs.all).push(j.clone());
        assert!(taken(&app)("not-there-yet"));
        for over in ["done", "cancelled"] {
            lock(&j.info).state = over;
            assert!(!taken(&app)("not-there-yet"));
        }
    }

    #[test]
    fn a_folder_name_of_one_engine_is_taken_for_all() {
        let halogen = Engine::parse(include_str!("../../../../engines/halogen.json")).unwrap();
        let llama = Engine::parse(include_str!("../../../../engines/llama.json")).unwrap();
        let all = ids([&halogen, &llama, &halos::audio::engine()].into_iter());
        for m in llama.models.iter().chain(&halos::audio::engine().models) {
            let id = new_id(&format!("x/{}", m.id), "Loom package", |i| all.contains(i));
            assert_ne!(id, m.id);
        }
    }
}
