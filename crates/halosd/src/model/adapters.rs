//! LoRA adapters: finding them, getting them, and turning them on for a model. An app calls one as
//! the model's name, a colon and the adapter's name. Halogen knows that form itself. llama.cpp is
//! told in each request which to use, which halOS does on the way through.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use halos::adapters::{
    self as store, Adapter, GGUF_FILE, GgufIndex, NoRules, PEFT_CONFIG, PEFT_WEIGHTS,
};
use halos::engine::{
    AdapterFormat, Adapters as Rules, Engine, Format, Model, ModelFile, refusals_removed,
};
use halos::model::{self, bytes_in, folder_in, free_bytes};
use halos::system::as_owner;
use halos::unit;
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, refuse, sentence};
use crate::auth::{self, Admin};
use crate::hub::{Hub, Tree, is_repo};
use crate::{Body, Shared, engines, idle, models};

type Json_ = Answer<Json<Value>>;

/// No adapter is larger than this, and a larger "adapter" is a model.
const LARGEST: u64 = 8 << 30;
/// As far into a file as its list of tensors goes.
const HEADER: u64 = 8 << 20;

#[derive(Default)]
pub struct Adapters {
    /// Held while the list changes.
    list: Mutex<()>,
    getting: Mutex<Vec<Arc<Getting>>>,
}

/// An adapter on its way here.
struct Getting {
    id: String,
    name: String,
    total: u64,
    done: AtomicI64,
    stop: AtomicBool,
    failed: Mutex<Option<String>>,
}

impl model::Watch for Getting {
    fn moved(&self, bytes: i64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
    }
    fn stop(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

fn all(app: &App) -> Result<Vec<Adapter>> {
    store::load(&app.env.secure)
}

fn change<T>(app: &App, f: impl FnOnce(&mut Vec<Adapter>) -> Answer<T>) -> Answer<T> {
    let _one = lock(&app.adapters.list);
    let mut list = all(app)?;
    let out = f(&mut list)?;
    store::save(&app.env.secure, &list)?;
    Ok(out)
}

/// Changes which adapters are on, from elsewhere in halOS.
pub(crate) fn change_all<T>(
    app: &App,
    f: impl FnOnce(&mut Vec<Adapter>) -> Answer<T>,
) -> Answer<T> {
    change(app, f)
}

/// The engine and the model on this machine by the model's name.
fn target(app: &App, id: &str) -> Answer<(Arc<Engine>, Model)> {
    for e in app.engines() {
        if e.adapters.is_none() {
            continue;
        }
        let found = e.all_models().find(|m| m.id == id);
        if let Some(m) = found.filter(|m| models::installed(app, &e, m)).cloned() {
            return Ok((e, m));
        }
    }
    refuse(
        StatusCode::NOT_FOUND,
        "That model isn't on this machine, or its engine takes no adapters.",
    )
}

/// Engines that take adapters in some version, so that a model says why it has none.
const WITH_ADAPTERS: [&str; 2] = ["halogen", "llama"];

/// Whether the engine can put adapters on this model at all.
fn takes(app: &App, e: &Engine, m: &Model) -> bool {
    why_not(app, e, m).is_none()
}

/// Why it can't, in words for the model's details.
fn why_not(app: &App, e: &Engine, m: &Model) -> Option<String> {
    let Some(spec) = &e.adapters else {
        return Some(format!(
            "{} {} takes no adapters. A newer version on the Engines page may.",
            e.name, e.version
        ));
    };
    if m.format == Format::Loom {
        let folder = folder_in(&app.env.models, e, m);
        return store::rules(e, m, &folder).err().map(|why| match why {
            NoRules::Engine => format!(
                "{} {} can't put adapters on a Loom package. A newer version on the Engines page may.",
                e.name, e.version
            ),
            NoRules::Kind => "Adapters can't be put on this kind of model.".into(),
            NoRules::ItsOwn => "This Loom package brings its own adapters, so no others can be added. Apps find them in the list of models while it runs.".into(),
            NoRules::Built => "This Loom package wasn't built in a way that takes added adapters.".into(),
        });
    }
    let checkpoint = e.checkpoint(m);
    let (false, false, Some((_, file))) = (e.is_npu_model(&m.id), !m.writes(), checkpoint) else {
        return Some("Adapters can't be put on this kind of model.".into());
    };
    if spec.checkpoint.is_empty() {
        return None;
    }
    // A Halogen file carries the model's name in bytes 40 to 104.
    let mut head = [0; 104];
    let path = folder_in(&app.env.models, e, m).join(file);
    let read = fs::File::open(path).and_then(|mut f| f.read_exact(&mut head));
    // The stand-in's files have no such name.
    let inside = match read {
        Ok(()) if head.starts_with(b"HGN1") => String::from_utf8_lossy(&head[40..]).into_owned(),
        _ if app.env.fake_files => m.id.clone(),
        _ => return Some("halOS can't read the model's name from its file.".into()),
    };
    // Makers write it "qwen3.8-27b-ht4" and "Qwen3.8-27B-p1-d2" alike.
    let fits = inside
        .to_ascii_lowercase()
        .starts_with(&spec.checkpoint.to_ascii_lowercase());
    (!fits).then(|| {
        let only = spec.base.first().and_then(|b| b.rsplit('/').next());
        format!(
            "{} takes adapters for {} only.",
            e.name,
            only.unwrap_or(&spec.checkpoint)
        )
    })
}

/// What the engine takes for this model, where it takes anything.
fn rules_for(app: &App, e: &Engine, m: &Model) -> Result<Rules> {
    store::rules(e, m, &folder_in(&app.env.models, e, m))
        .ok()
        .with_context(|| format!("{} takes no adapters", m.name))
}

/// What the model's GGUF files say, which each adapter is compared with.
fn base_of(app: &App, e: &Engine, m: &Model) -> Result<GgufIndex> {
    let (_, first) = e.checkpoint(m).context("the model has no file")?;
    let folder = folder_in(&app.env.models, e, m);
    let first = folder.join(first);
    let beside = first.parent().context("no folder")?;
    let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_owned();
    let stem = |p: &str| {
        p.rsplit_once("-of-")
            .and_then(|x| x.0.rsplit_once('-'))
            .map(|x| x.0.to_owned())
    };
    let own = first.file_name().and_then(|n| n.to_str()).and_then(stem);
    let parts: BTreeSet<String> = m
        .files
        .iter()
        .map(|f| name(&f.path))
        .filter(|f| own.is_some() && stem(f) == own && beside.join(f).is_file())
        .collect();
    store::base_index(&first, &parts)
}

#[derive(Default)]
struct Bases(HashMap<String, Option<Arc<GgufIndex>>>);

impl Bases {
    fn get(&mut self, app: &App, e: &Engine, m: &Model) -> Option<Arc<GgufIndex>> {
        self.0
            .entry(m.id.clone())
            .or_insert_with(|| base_of(app, e, m).ok().map(Arc::new))
            .clone()
    }
}

/// Whether an adapter on this machine fits a model, and if not, why.
fn fits(app: &App, bases: &mut Bases, a: &Adapter, e: &Engine, m: &Model) -> Result<()> {
    let spec = &rules_for(app, e, m)?;
    ensure!(
        takes(app, e, m) && spec.format == a.format,
        "{} doesn't take this kind of adapter",
        m.name
    );
    let dir = store::dir(&app.env.models, &a.id);
    match a.format {
        AdapterFormat::Peft => {
            let config = serde_json::from_slice(&fs::read(dir.join(PEFT_CONFIG))?)?;
            let header = store::safetensors_header(&dir.join(PEFT_WEIGHTS))?;
            store::check_peft(spec, &config, &header)
        }
        AdapterFormat::Gguf => {
            let adapter = store::gguf_index(fs::File::open(dir.join(GGUF_FILE))?)?;
            let base = bases
                .get(app, e, m)
                .context("the model's file can't be read")?;
            store::check_gguf(&adapter, &base)
        }
    }
}

/// The adapters on this machine, and the models that could take one.
pub async fn get(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || {
        let list = all(&app)?;
        let mut bases = Bases::default();
        let mut able = Vec::new();
        let mut unable = Vec::new();
        for e in app.engines() {
            if !WITH_ADAPTERS.contains(&e.id.as_str()) && e.adapters.is_none() {
                continue;
            }
            for m in e.all_models() {
                // Helpers on the NPU, sounds and 3D models have no part for it. A Loom package is
                // listed once, under the engine that takes adapters, whichever engine's it is.
                let other = m.borrowed && m.format != Format::Loom;
                if other || e.is_npu_model(&m.id) || !m.writes() {
                    continue;
                }
                if models::installed(&app, &e, m) {
                    match why_not(&app, &e, m) {
                        None => able.push((e.clone(), m.clone())),
                        Some(why) => unable.push(json!({ "id": m.id, "engine": e.id, "why": why })),
                    }
                }
            }
        }
        let refused = refused_by_engine(&app);
        let mut out = Vec::new();
        for a in &list {
            let fit: Vec<&str> = able
                .iter()
                .filter(|(e, m)| fits(&app, &mut bases, a, e, m).is_ok())
                .map(|(_, m)| m.id.as_str())
                .collect();
            out.push(json!({
                "id": a.id, "name": a.name, "repo": a.repo, "base": a.base, "format": a.format,
                "size": a.size, "on": a.on, "fits": fit, "refusals_removed": a.refusals_removed,
                "accepted": crate::accept::accepted(&app, &a.repo)?,
                "problem": refused.get(&a.id),
            }));
        }
        let mut models: Vec<Value> = able
            .iter()
            .map(|(e, m)| {
                let strength = e.adapters.as_ref().is_some_and(|s| s.flag.is_some());
                json!({ "id": m.id, "engine": e.id, "strength": strength })
            })
            .collect();
        models.append(&mut unable);
        let getting: Vec<Value> = lock(&app.adapters.getting)
            .iter()
            .map(|g| {
                json!({ "id": g.id, "name": g.name, "total": g.total,
                        "done": g.done.load(Ordering::Relaxed), "failed": *lock(&g.failed) })
            })
            .collect();
        Ok(Json(
            json!({ "adapters": out, "models": models, "getting": getting }),
        ))
    })
    .await
}

/// What Halogen says about the adapters it couldn't load, by name.
fn refused_by_engine(app: &App) -> BTreeMap<String, String> {
    let Some((e, _)) = engines::running(app) else {
        return BTreeMap::new();
    };
    if e.adapters
        .as_ref()
        .is_none_or(|s| s.format != AdapterFormat::Peft)
    {
        return BTreeMap::new();
    }
    let health = crate::engines::health_of(&e).unwrap_or_default();
    let refused = health["adapters"]["refused"].as_array();
    refused
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some((
                r["name"].as_str()?.to_owned(),
                r["why"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

// ---- Finding and getting one -----------------------------------------------------------------------

fn hub(app: &Shared) -> Hub {
    Hub::new(&app.env.hugging_face, auth::token(app))
}

/// "owner/name" from the address of a repository.
fn repo_in(url: &str) -> Option<String> {
    let path = url.split("huggingface.co/").nth(1)?;
    let repo: Vec<&str> = path.trim_end_matches('/').split('/').take(2).collect();
    let repo = repo.join("/");
    is_repo(&repo).then_some(repo)
}

/// The model on Hugging Face that adapters for this one name as theirs.
fn made_on(app: &Shared, e: &Engine, m: &Model) -> Option<String> {
    let spec = rules_for(app, e, m).ok()?;
    if let Some(base) = spec.base.first().filter(|b| is_repo(b)) {
        return Some(base.clone());
    }
    let index = base_of(app, e, m).ok()?;
    let named = index.text.get("general.base_model.0.repo_url");
    if let Some(repo) = named.and_then(|u| repo_in(u)) {
        return Some(repo);
    }
    hub(app).made_from(&m.repo).ok().filter(|r| is_repo(r))
}

#[derive(Deserialize)]
pub struct Search {
    model: String,
    #[serde(default)]
    q: String,
}

pub async fn search(State(app): State<Shared>, _: Admin, Query(q): Query<Search>) -> Json_ {
    blocking(move || {
        let (e, m) = target(&app, &q.model)?;
        let Some(base) = made_on(&app, &e, &m) else {
            return Ok(Json(json!({ "base": null, "found": [] })));
        };
        let gguf = e
            .adapters
            .as_ref()
            .is_some_and(|s| s.format == AdapterFormat::Gguf);
        let found = hub(&app)
            .adapters_of(&base, gguf, q.q.trim())
            .map_err(bad)?;
        Ok(Json(json!({ "base": base, "found": found })))
    })
    .await
}

/// One adapter in a repository: the file or folder, and what it holds here.
struct Offer {
    path: String,
    /// (name here, path there)
    files: Vec<(&'static str, String)>,
    size: u64,
}

fn offers(t: &Tree, format: AdapterFormat) -> Vec<Offer> {
    let size = |p: &str| t.files.get(p).map_or(0, |f| f.size);
    match format {
        AdapterFormat::Gguf => t
            .files
            .keys()
            .filter(|p| p.ends_with(".gguf") && size(p) <= LARGEST)
            .map(|p| Offer {
                path: p.clone(),
                files: vec![(GGUF_FILE, p.clone())],
                size: size(p),
            })
            .collect(),
        AdapterFormat::Peft => t
            .files
            .keys()
            .filter_map(|p| {
                let folder = p.strip_suffix(PEFT_CONFIG)?;
                (folder.is_empty() || folder.ends_with('/')).then_some(folder)
            })
            .filter_map(|folder| {
                let config = format!("{folder}{PEFT_CONFIG}");
                let weights = format!("{folder}{PEFT_WEIGHTS}");
                let size = size(&config) + size(&weights);
                (t.files.contains_key(&weights) && size <= LARGEST).then(|| Offer {
                    path: folder.trim_end_matches('/').to_owned(),
                    files: vec![(PEFT_CONFIG, config), (PEFT_WEIGHTS, weights)],
                    size,
                })
            })
            .collect(),
    }
}

/// The same check as fits(), before anything is downloaded: from the starts of the files.
fn check_there(
    hub: &Hub,
    t: &Tree,
    spec: &Rules,
    base: Option<&GgufIndex>,
    offer: &Offer,
) -> Result<String> {
    let path = |name: &str| {
        let found = offer.files.iter().find(|f| f.0 == name);
        found.map(|f| f.1.as_str()).context("a file is missing")
    };
    match spec.format {
        AdapterFormat::Peft => {
            let config: Value =
                serde_json::from_slice(&hub.read(t, path(PEFT_CONFIG)?, 1 << 20)?)?;
            let weights = path(PEFT_WEIGHTS)?;
            let head = hub.read(t, weights, 8)?;
            let length = u64::from_le_bytes(
                head.get(..8)
                    .context("its weights are cut off")?
                    .try_into()?,
            );
            ensure!(length <= HEADER, "its weights can't be read");
            let whole = hub.read(t, weights, 8 + length)?;
            let header =
                serde_json::from_slice(whole.get(8..).context("its weights are cut off")?)?;
            store::check_peft(spec, &config, &header)?;
            Ok(config["base_model_name_or_path"]
                .as_str()
                .unwrap_or_default()
                .to_owned())
        }
        AdapterFormat::Gguf => {
            let file = path(GGUF_FILE)?;
            let start = hub.read(t, file, HEADER)?;
            let adapter = store::gguf_index(&start[..])?;
            store::check_gguf(&adapter, base.context("the model's file can't be read")?)?;
            Ok(adapter
                .text
                .get("general.base_model.0.name")
                .cloned()
                .unwrap_or_default())
        }
    }
}

#[derive(Deserialize)]
pub struct Repo {
    repo: String,
    model: String,
}

/// What of a repository fits a model.
pub async fn repo(State(app): State<Shared>, _: Admin, Query(q): Query<Repo>) -> Json_ {
    blocking(move || {
        let (e, m) = target(&app, &q.model)?;
        let format = e.adapters.as_ref().map(|s| s.format);
        let Some(format) = format.filter(|_| takes(&app, &e, &m)) else {
            return refuse(
                StatusCode::BAD_REQUEST,
                format!("{} takes no adapters.", m.name),
            );
        };
        let hub = hub(&app);
        let t = hub.tree(&q.repo, None).map_err(bad)?;
        let base = base_of(&app, &e, &m).ok();
        let spec = rules_for(&app, &e, &m).map_err(bad)?;
        let found: Vec<Value> = offers(&t, format)
            .iter()
            .take(20)
            .map(|o| {
                let why = check_there(&hub, &t, &spec, base.as_ref(), o).err();
                json!({ "path": o.path, "size": o.size, "why": why.map(|w| sentence(&w)) })
            })
            .collect();
        let removed = t.refusals_removed || refusals_removed(&q.repo);
        Ok(Json(json!({ "found": found, "refusals_removed": removed,
                        "accepted": crate::accept::accepted(&app, &q.repo)? })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Add {
    /// The model it is for, which it has to fit.
    model: String,
    /// A file or a folder in the repository or on the share. Empty: the repository itself.
    #[serde(default)]
    path: String,
    #[serde(default)]
    repo: Option<String>,
}

pub async fn add(State(app): State<Shared>, _: Admin, Body(w): Body<Add>) -> Json_ {
    blocking(move || {
        let (e, m) = target(&app, &w.model)?;
        let format = e.adapters.as_ref().map(|s| s.format);
        let Some(format) = format.filter(|_| takes(&app, &e, &m)) else {
            return refuse(
                StatusCode::BAD_REQUEST,
                format!("{} takes no adapters.", m.name),
            );
        };
        let repo = w.repo.unwrap_or_default();
        let hub = hub(&app);
        let t = hub.tree(&repo, None).map_err(bad)?;
        let Some(offer) = offers(&t, format).into_iter().find(|o| o.path == w.path) else {
            return refuse(StatusCode::NOT_FOUND, "There is no such adapter there.");
        };
        let base = base_of(&app, &e, &m).ok();
        let spec = rules_for(&app, &e, &m).map_err(bad)?;
        let trained_on = check_there(&hub, &t, &spec, base.as_ref(), &offer).map_err(bad)?;
        let removed =
            t.refusals_removed || refusals_removed(&repo) || refusals_removed(&trained_on);
        if removed {
            crate::accept::needed(&app, &repo)?;
        }
        let mut files = Vec::new();
        for (name, path) in &offer.files {
            let file = ModelFile {
                path: (*name).to_owned(),
                sha256: hub.sha256(&t, path).map_err(bad)?,
                from: None,
                convert: None,
            };
            let url = format!(
                "{}/{repo}/resolve/{}/{path}",
                app.env.hugging_face, t.commit
            );
            files.push((url, file));
        }
        if free_bytes(&app.env.models)? < offer.size + (2 << 30) {
            return refuse(StatusCode::INSUFFICIENT_STORAGE, "There isn't room for it.");
        }
        let stem = offer.path.rsplit('/').next().unwrap_or_default();
        let name = match stem.strip_suffix(".gguf") {
            Some(s) => s.to_owned(),
            None if stem.is_empty() => repo.rsplit('/').next().unwrap_or(&repo).to_owned(),
            None => stem.to_owned(),
        };
        let getting = {
            let mut all_getting = lock(&app.adapters.getting);
            let mut taken = all(&app)?;
            // Those on their way have their names already.
            taken.extend(all_getting.iter().map(|g| Adapter {
                id: g.id.clone(),
                format,
                name: String::new(),
                repo: String::new(),
                revision: String::new(),
                base: String::new(),
                refusals_removed: false,
                size: 0,
                on: BTreeMap::new(),
            }));
            let getting = Arc::new(Getting {
                id: store::id_for(&name, &taken),
                name: name.clone(),
                total: offer.size,
                done: AtomicI64::new(0),
                stop: AtomicBool::new(false),
                failed: Mutex::new(None),
            });
            all_getting.push(getting.clone());
            getting
        };
        let id = getting.id.clone();
        let new = Adapter {
            id: id.clone(),
            format,
            name,
            repo,
            revision: t.commit.clone(),
            base: trained_on,
            refusals_removed: removed,
            size: offer.size,
            on: BTreeMap::new(),
        };
        let app = app.clone();
        let token = auth::token(&app);
        std::thread::spawn(move || fetch(&app, &getting, new, &files, token.as_deref()));
        Ok(Json(json!({ "id": id })))
    })
    .await
}

fn part_of(app: &App, id: &str) -> PathBuf {
    store::dir(&app.env.models, &format!(".{id}.part"))
}

fn fetch(
    app: &Shared,
    getting: &Arc<Getting>,
    new: Adapter,
    files: &[(String, ModelFile)],
    token: Option<&str>,
) {
    let part = part_of(app, &new.id);
    let result = (|| -> Result<()> {
        let agent = model::agent();
        // The engine's account can write in the models area: root does no more there than it could.
        as_owner(&app.env.models, || -> Result<()> {
            for (url, file) in files {
                let to = part.join(&file.path);
                model::fetch(&agent, url, token, file, &to, getting.as_ref())?;
            }
            Ok(())
        })?;
        keep(app, &part, new.clone()).map_err(|f| anyhow::anyhow!(f.1))
    })();
    match result {
        Ok(()) => lock(&app.adapters.getting).retain(|g| g.id != getting.id),
        Err(e) => {
            let _ = as_owner(&app.env.models, || fs::remove_dir_all(&part));
            if getting.stop.load(Ordering::Relaxed) {
                lock(&app.adapters.getting).retain(|g| g.id != getting.id);
            } else {
                *lock(&getting.failed) = Some(sentence(&e));
            }
        }
    }
}

/// Puts a finished one in its place and on the list.
fn keep(app: &Shared, part: &Path, new: Adapter) -> Answer<()> {
    let to = store::dir(&app.env.models, &new.id);
    as_owner(&app.env.models, || {
        let _ = fs::remove_dir_all(&to);
        fs::rename(part, &to)
    })
    .map_err(anyhow::Error::from)?;
    crate::jobs::give_to_engine(app, &to)?;
    change(app, |list| {
        list.retain(|a| a.id != new.id);
        list.push(new);
        Ok(())
    })
}

// ---- Turning one on and off ------------------------------------------------------------------------

/// The engine starts again with what is on now, if it runs that model.
fn restart_for(app: &Shared, model: &str) -> Answer<bool> {
    let conf = app.config()?;
    let Some(id) = conf.active.as_deref() else {
        return Ok(false);
    };
    // Another engine can run the same Loom package, and takes none.
    let runs = conf.engines.get(id).and_then(|c| c.model.as_deref()) == Some(model)
        && app
            .engines()
            .iter()
            .any(|e| e.id == id && e.adapters.is_some());
    // A sleeping engine takes them when it wakes.
    if !runs || idle::asleep(app) {
        return Ok(false);
    }
    engines::launch(app, id)?;
    Ok(true)
}

#[derive(Deserialize)]
pub struct Set {
    model: String,
    on: bool,
    #[serde(default)]
    strength: Option<f64>,
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
    Body(w): Body<Set>,
) -> Json_ {
    blocking(move || {
        let strength = w.strength.unwrap_or(1.0);
        if !(0.0..=2.0).contains(&strength) {
            return refuse(StatusCode::BAD_REQUEST, "The strength goes from 0 to 2.");
        }
        let changed = change(&app, |list| {
            let Some(i) = list.iter().position(|a| a.id == id) else {
                return refuse(StatusCode::NOT_FOUND, "There is no such adapter.");
            };
            let was = list[i].on.contains_key(&w.model);
            if !w.on {
                list[i].on.remove(&w.model);
                return Ok(was);
            }
            let (e, m) = target(&app, &w.model)?;
            fits(&app, &mut Bases::default(), &list[i], &e, &m).map_err(bad)?;
            if list[i].refusals_removed {
                crate::accept::needed(&app, &list[i].repo)?;
            }
            let spec = e.adapters.as_ref().context("no adapters")?;
            let on = store::on_for(list, &e, Some(&m)).len();
            if !was && on >= spec.most {
                return refuse(
                    StatusCode::CONFLICT,
                    format!(
                        "{} takes {} adapters at once. Turn one off first.",
                        e.name, spec.most
                    ),
                );
            }
            let mut choice = app
                .config()?
                .engines
                .get(&e.id)
                .cloned()
                .unwrap_or_default();
            choice.model = Some(m.id.clone());
            let env = unit::variables(&e, Some(&m), &choice, "", app.memory_gib()).map_err(bad)?;
            unit::check_adapters(&e, Some(&m), &env, &[&list[i]]).map_err(bad)?;
            // Where the engine takes no strength, there is none to keep.
            let strength = if spec.flag.is_some() { strength } else { 1.0 };
            list[i].on.insert(m.id.clone(), strength);
            // A new strength goes with the next request: no start is needed.
            Ok(!was)
        })?;
        let restarted = changed && restart_for(&app, &w.model)?;
        Ok(Json(json!({ "restarted": restarted })))
    })
    .await
}

/// Also stops a download.
pub async fn remove(State(app): State<Shared>, _: Admin, UrlPath(id): UrlPath<String>) -> Json_ {
    blocking(move || {
        {
            let mut getting = lock(&app.adapters.getting);
            if let Some(g) = getting.iter().find(|g| g.id == id) {
                g.stop.store(true, Ordering::Relaxed);
                if lock(&g.failed).is_some() {
                    getting.retain(|g| g.id != id);
                }
                return Ok(Json(json!({})));
            }
        }
        let on = change(&app, |list| {
            let Some(i) = list.iter().position(|a| a.id == id) else {
                return refuse(StatusCode::NOT_FOUND, "There is no such adapter.");
            };
            Ok(list.remove(i).on)
        })?;
        let gone = store::dir(&app.env.models, &id);
        as_owner(&app.env.models, || fs::remove_dir_all(gone)).map_err(anyhow::Error::from)?;
        for model in on.keys() {
            restart_for(&app, model)?;
        }
        Ok(Json(json!({})))
    })
    .await
}

// ---- One of the user's own, from a share or a USB drive --------------------------------------------

/// The adapters in a folder of a share, a few folders deep.
fn on_share(from: &crate::shares::Mounted) -> Result<Vec<(String, AdapterFormat, u64)>> {
    let mut found = Vec::new();
    let mut folders = vec![(String::new(), 0)];
    let mut looked = 0;
    while let Some((folder, depth)) = folders.pop() {
        looked += 1;
        if looked > 500 || found.len() >= 100 {
            break;
        }
        let Ok(items) = from.list(&folder) else {
            continue;
        };
        let size = |name: &str| items.iter().find(|i| i.name == name).map(|i| i.size);
        if let (Some(a), Some(b)) = (size(PEFT_CONFIG), size(PEFT_WEIGHTS)) {
            found.push((folder.clone(), AdapterFormat::Peft, a + b));
        }
        for i in &items {
            let path = crate::copies::join(&folder, &i.name);
            if i.folder && depth < 3 && !i.name.starts_with('.') {
                folders.push((path, depth + 1));
            } else if !i.folder && i.name.ends_with(".gguf") && i.size <= LARGEST {
                // Only the adapters among them.
                let index = from.open(&path).and_then(store::gguf_index);
                if index.is_ok_and(|x| x.text.get("general.type").is_some_and(|t| t == "adapter")) {
                    found.push((path, AdapterFormat::Gguf, i.size));
                }
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

#[derive(Deserialize)]
pub struct Folder {
    #[serde(default)]
    path: String,
}

fn reading(app: &App, share: &str, path: &str) -> Answer<Arc<crate::shares::Mounted>> {
    crate::shares::find(app, share)?;
    if path.split('/').any(|p| p == "..") {
        return refuse(StatusCode::BAD_REQUEST, "That folder doesn't work here.");
    }
    crate::shares::reading(app, share).map_err(bad)
}

pub async fn on_a_share(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(share): UrlPath<String>,
    Query(q): Query<Folder>,
) -> Json_ {
    blocking(move || {
        let from = reading(&app, &share, &q.path)?;
        let found: Vec<Value> = on_share(&from)
            .map_err(bad)?
            .into_iter()
            .map(|(path, format, size)| json!({ "path": path, "format": format, "size": size }))
            .collect();
        Ok(Json(json!({ "found": found })))
    })
    .await
}

/// Copies one from a share. An adapter is small, so the request waits for it.
pub async fn copy(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(share): UrlPath<String>,
    Body(w): Body<Add>,
) -> Json_ {
    blocking(move || {
        let from = reading(&app, &share, &w.path)?;
        let (e, m) = target(&app, &w.model)?;
        if !takes(&app, &e, &m) {
            return refuse(
                StatusCode::BAD_REQUEST,
                format!("{} takes no adapters.", m.name),
            );
        }
        let spec = &rules_for(&app, &e, &m).map_err(bad)?;
        let format = spec.format;
        let Some((path, _, size)) = on_share(&from)
            .map_err(bad)?
            .into_iter()
            .find(|f| f.0 == w.path && f.1 == format)
        else {
            return refuse(StatusCode::NOT_FOUND, "There is no such adapter there.");
        };
        let stem = path.rsplit('/').next().unwrap_or_default();
        let name = match stem.trim_end_matches(".gguf") {
            "" => "adapter".to_owned(),
            s => s.to_owned(),
        };
        let id = store::id_for(&name, &all(&app)?);
        let files: Vec<(&str, String)> = match format {
            AdapterFormat::Gguf => vec![(GGUF_FILE, path.clone())],
            AdapterFormat::Peft => [PEFT_CONFIG, PEFT_WEIGHTS]
                .map(|f| (f, crate::copies::join(&path, f)))
                .into(),
        };
        if free_bytes(&app.env.models)? < size + (2 << 30) {
            return refuse(StatusCode::INSUFFICIENT_STORAGE, "There isn't room for it.");
        }
        let part = part_of(&app, &id);
        // Opened as root, which may read all of the share.
        let sources = files
            .iter()
            .map(|(here, there)| Ok((*here, from.open(there)?)))
            .collect::<Result<Vec<_>>>()
            .map_err(bad)?;
        let copied = as_owner(&app.env.models, || -> Result<Adapter> {
            fs::create_dir_all(&part)?;
            for (here, source) in sources {
                // The settings file is read into memory whole.
                if here == PEFT_CONFIG {
                    ensure!(
                        source.metadata()?.len() <= 1 << 20,
                        "{PEFT_CONFIG} is too large to be an adapter's settings"
                    );
                }
                let mut source = source.take(LARGEST);
                std::io::copy(&mut source, &mut fs::File::create(part.join(here))?)?;
            }
            // What it says about its base, which the warning goes by.
            let trained_on = match format {
                AdapterFormat::Peft => {
                    let config: Value = serde_json::from_slice(&fs::read(part.join(PEFT_CONFIG))?)?;
                    let header = store::safetensors_header(&part.join(PEFT_WEIGHTS))?;
                    store::check_peft(spec, &config, &header)?;
                    config["base_model_name_or_path"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned()
                }
                AdapterFormat::Gguf => {
                    let adapter = store::gguf_index(fs::File::open(part.join(GGUF_FILE))?)?;
                    store::check_gguf(&adapter, &base_of(&app, &e, &m)?)?;
                    let said = adapter.text.get("general.base_model.0.name");
                    said.cloned().unwrap_or_default()
                }
            };
            let repo = format!("{}{name}", crate::copies::FROM_SHARE);
            Ok(Adapter {
                id: id.clone(),
                format,
                name: name.clone(),
                refusals_removed: refusals_removed(&path) || refusals_removed(&trained_on),
                repo,
                revision: String::new(),
                base: trained_on,
                size: bytes_in(&part),
                on: BTreeMap::new(),
            })
        });
        let new = match copied {
            Ok(new) => new,
            Err(e) => {
                let _ = as_owner(&app.env.models, || fs::remove_dir_all(&part));
                return Err(bad(e));
            }
        };
        keep(&app, &part, new)?;
        Ok(Json(json!({ "id": id })))
    })
    .await
}

// ---- llama.cpp, which is told in each request -----------------------------------------------------

/// The adapters the running engine was given with its model, in order, with their strength, if it
/// is one that is told in each request. None: it needs no help.
pub fn told_per_request(app: &App, e: &Engine) -> Option<Vec<(String, f64)>> {
    e.adapters.as_ref()?.flag.as_ref()?;
    let conf = app.config().ok()?;
    let m = e.model(conf.engines.get(&e.id)?.model.as_deref()?).ok()?;
    let list = all(app).ok()?;
    // The model's own adapters are given first, so llama.cpp counts them first. They have no name
    // here: every request gets them.
    let own = e.arguments.iter();
    let own = own.filter(|(name, flag)| *flag == "--lora" && m.env.contains_key(*name));
    let mut on = vec![(String::new(), 1.0); own.count()];
    on.extend(
        store::on_for(&list, e, Some(m))
            .iter()
            .map(|a| (a.id.clone(), a.on.get(&m.id).copied().unwrap_or(1.0))),
    );
    (!on.is_empty()).then_some(on)
}

/// The request with the adapter's name turned into what llama.cpp takes. `chat` is whether the path
/// is one where it takes it.
pub fn rewrite(body: &[u8], on: &[(String, f64)], chat: bool) -> Result<Option<Vec<u8>>> {
    // Each value is kept as it came: a request of many small ones would take far more memory
    // than it is long.
    let Ok(mut request) = serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(body) else {
        return Ok(None);
    };
    // Which adapters answer goes by the name, never by what a request says beside it.
    let had = request.remove("lora").is_some();
    let model = request.get("model");
    let model = model.and_then(|m| serde_json::from_str::<String>(m.get()).ok());
    let named = model.and_then(|m| {
        let (base, name) = m.rsplit_once(':')?;
        let at = on.iter().position(|a| !a.0.is_empty() && a.0 == name)?;
        Some((base.to_owned(), at))
    });
    let Some((base, at)) = named else {
        return Ok(had.then(|| serde_json::to_vec(&request)).transpose()?);
    };
    if !chat {
        bail!("With this engine an adapter works with chat completions and completions only");
    }
    // llama.cpp leaves out whatever a request doesn't list.
    let lora: Vec<Value> = on
        .iter()
        .enumerate()
        .filter(|(i, a)| *i == at || a.0.is_empty())
        .map(|(id, a)| json!({ "id": id, "scale": a.1 }))
        .collect();
    request.insert("model".into(), serde_json::value::to_raw_value(&base)?);
    request.insert("lora".into(), serde_json::value::to_raw_value(&lora)?);
    Ok(Some(serde_json::to_vec(&request)?))
}

/// The list of models, with each adapter as a model of its own.
pub fn listed(mut list: Value, on: &[(String, f64)]) -> Value {
    let Some(data) = list["data"].as_array_mut() else {
        return list;
    };
    if let Some(first) = data.first().cloned()
        && let Some(base) = first["id"].as_str()
    {
        for (name, _) in on.iter().filter(|a| !a.0.is_empty()) {
            let mut entry = first.clone();
            entry["id"] = format!("{base}:{name}").into();
            data.push(entry);
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_is_called_by_its_name_and_no_other_way() {
        let on = [("a".to_owned(), 1.0), ("b".to_owned(), 0.5)];
        let out = |body: &str, chat| {
            let new = rewrite(body.as_bytes(), &on, chat).unwrap()?;
            Some(serde_json::from_slice::<Value>(&new).unwrap())
        };
        let b = out(r#"{"model":"m:b","lora":[{"id":0,"scale":9}]}"#, true).unwrap();
        assert_eq!(b, json!({"model": "m", "lora": [{"id": 1, "scale": 0.5}]}));
        assert_eq!(
            out(r#"{"model":"m","lora":[{"id":0}]}"#, true),
            Some(json!({"model": "m"}))
        );
        assert_eq!(out(r#"{"model":"m"}"#, true), None);
        assert!(rewrite(br#"{"model":"m:a"}"#, &on, false).is_err());
        let list = listed(json!({"data": [{"id": "m"}]}), &on);
        assert_eq!(list["data"][2]["id"], "m:b");
    }

    #[test]
    fn a_models_own_adapter_stays_on_beside_a_chosen_one() {
        let on = [(String::new(), 1.0), ("a".to_owned(), 0.5)];
        let out = |body: &str| {
            let new = rewrite(body.as_bytes(), &on, true).unwrap()?;
            Some(serde_json::from_slice::<Value>(&new).unwrap())
        };
        let both = json!([{"id": 0, "scale": 1.0}, {"id": 1, "scale": 0.5}]);
        assert_eq!(
            out(r#"{"model":"m:a"}"#),
            Some(json!({"model": "m", "lora": both}))
        );
        // A request can't take it away, and it has no name to ask for.
        assert_eq!(
            out(r#"{"model":"m","lora":[{"id":0,"scale":0}]}"#),
            Some(json!({"model": "m"}))
        );
        assert_eq!(out(r#"{"model":"m:"}"#), None);
        let list = listed(json!({"data": [{"id": "m"}]}), &on);
        assert_eq!(list["data"].as_array().unwrap().len(), 2);
    }
}
