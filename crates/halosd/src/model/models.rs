//! Models: what halOS recommends, what is on this machine, and what Hugging Face has.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::sync::Arc;

use anyhow::Result;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use halos::config::{Choice, Config};
use halos::engine::{Engine, Model};
use halos::model::{bytes_in, folder_in, free_bytes, is_here};
use halos::run;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, refuse};
use crate::auth::{self, Admin};
use crate::estimate::estimate_here;
use crate::family::Families;
pub use crate::hub::Tree;
use crate::hub::{Hub, TYPE_BYTES, is_repo};
use crate::jobs::What;
use crate::{Body, Shared};

type Json_ = Answer<Json<Value>>;

pub fn hub(app: &Shared) -> Hub {
    Hub::new(&app.env.hugging_face, auth::token(app))
}

/// Why the engine can't load a model that is here. Looked at anew each time, so that it goes away
/// once an engine version that knows the model is installed.
fn cant_load(app: &App, e: &Engine, m: &Model) -> Option<String> {
    e.gguf.as_ref().filter(|g| !g.architectures.is_empty())?;
    let file = folder_in(&app.env.models, e, m).join(e.checkpoint(m)?.1);
    let mut start = Vec::new();
    let file = fs::File::open(file).ok()?;
    file.take(TYPE_BYTES).read_to_end(&mut start).ok()?;
    e.cant_run(&crate::gguf::architecture(&start)?)
}

pub fn installed(app: &App, e: &Engine, m: &Model) -> bool {
    is_here(&folder_in(&app.env.models, e, m), m)
}

/// Whether the engine is set to run it.
pub fn in_use(e: &Engine, choice: &Choice, id: &str) -> bool {
    choice.model.as_deref() == Some(id)
        || e.npu_files_for(&choice.npu_models)
            .is_ok_and(|n| n.iter().any(|x| x.id == id))
}

pub fn disk(app: &App) -> Value {
    let (mut total, mut free) = space(&app.env.models);
    let cache = bytes_in(&app.env.models.join(".cache"));
    let models = bytes_in(&app.env.models) - cache;
    if app.env.fake_files {
        // The pretend machine has a 2 TB drive too, or its small downloads would seem not to fit.
        total = 2_000_000_000_000;
        free = total - models - cache;
    }
    let room = crate::drives::room(app, free);
    json!({ "total": total, "free": free, "models": models, "cache": cache, "room": room })
}

pub fn space(path: &std::path::Path) -> (u64, u64) {
    let total = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .ok()
        .and_then(|c| {
            // SAFETY: c is a valid C string and st is large enough for the call to fill.
            unsafe {
                let mut st: libc::statvfs = std::mem::zeroed();
                (libc::statvfs(c.as_ptr(), &mut st) == 0).then_some(st.f_blocks * st.f_frsize)
            }
        });
    (total.unwrap_or(0), free_bytes(path).unwrap_or(0))
}

fn list(app: &Shared) -> Answer<Value> {
    let conf = app.config()?;
    let families = Families::new(app, &app.engines());
    let mut recommended = Vec::new();
    let mut here = Vec::new();
    for e in app.engines() {
        let choice = conf.engines.get(&e.id).cloned().unwrap_or_default();
        // The other engine keeps its choice for when it is back, but doesn't use it now.
        let current = conf.current().is_none_or(|id| id == e.id);
        let in_use = |m: &Model| current && in_use(&e, &choice, &m.id);
        for m in e.all_models() {
            let ready = installed(app, &e, m);
            let npu = e.is_npu_model(&m.id);
            let from_user = run::added_models(&app.env.secure, &e.id)
                .iter()
                .any(|a| a.id == m.id);
            if ready {
                // A file taken from another model says what this one is a version of.
                let from = m
                    .files
                    .iter()
                    .filter_map(|f| Some(f.from.as_ref()?.repo.as_str()));
                let names = [m.name.as_str(), &m.repo].into_iter().chain(from);
                let family = if npu { "" } else { families.find(names) };
                here.push(json!({
                    "id": m.id, "name": m.name, "source": source_of(m), "repo": m.repo, "engine": e.id,
                    "size": bytes_in(&folder_in(&app.env.models, &e, m)), "in_use": in_use(m),
                    "family": family, "kind": if npu { "npu" } else { "main" }, "format": m.format, "tags": m.tags,
                    "update": crate::newer::offer(app, &m.id), "updating": app.jobs.downloading(&m.id),
                    "previous": crate::newer::previous_size(app, &m.id),
                    "refusals_removed": m.refusals_removed(), "accepted": crate::accept::accepted(app, &m.repo)?,
                    "makes": m.makes(), "context": m.reach.map(|r| r.most), "fixed": crate::sends::stays(m),
                    "cant_run": cant_load(app, &e, m),
                }));
            }
            if npu || from_user {
                continue;
            }
            let plain = Choice {
                model: Some(m.id.clone()),
                ..Default::default()
            };
            let state = if in_use(m) && ready {
                "in_use"
            } else if ready {
                "installed"
            } else if app.jobs.downloading(&m.id) {
                "downloading"
            } else {
                "available"
            };
            recommended.push(json!({
                "id": m.id, "name": m.name, "text": m.about, "engine": e.id, "format": m.format,
                "repo": m.repo, "download": m.download_gib << 30, "speed": m.speed, "tags": m.tags,
                "refusals_removed": m.refusals_removed(), "makes": m.makes(), "terms": null,
                "best": false, "estimate": estimate_here(app, &e, Some(m), &plain), "state": state,
                "family": families.find([m.name.as_str(), &m.repo].into_iter()), "context": m.reach.map(|r| r.most),
            }));
        }
    }
    for p in app.programs.all() {
        let Some(e) = app
            .engines()
            .into_iter()
            .find(|e| crate::hub::checkpoint_env(e).is_some())
        else {
            break;
        };
        let m = &p.model;
        let here = e.model(&m.id).is_ok_and(|x| installed(app, &e, x));
        // Not offered where the engine can't run it. One that is here stays, to be deleted.
        if m.makes_audio() && !here && !crate::engines::can_make_audio(app, &e) {
            continue;
        }
        if m.makes_mesh() && !here && !crate::mesh::serves(&e) {
            continue;
        }
        let used = conf.engines.get(&e.id).and_then(|c| c.model.as_deref()) == Some(&m.id);
        let state = match (here, used) {
            (true, true) => "in_use",
            (true, false) => "installed",
            _ if app.jobs.downloading(&m.id) => "downloading",
            _ => "available",
        };
        recommended.push(json!({
            "id": m.id, "name": m.name, "text": m.about, "engine": e.id, "format": m.format,
            "repo": m.repo, "download": p.size, "speed": "", "tags": m.tags, "best": false,
            "refusals_removed": m.refusals_removed(), "makes": m.makes(),
            "terms": unaccepted(app, &m.repo)?,
            "family": families.find([m.name.as_str(), &m.repo].into_iter()), "context": m.reach.map(|r| r.most),
            "estimate": estimate_here(app, &e, Some(m), &Choice::default()), "state": state,
        }));
    }
    // A model for text is the better first choice, whatever else fits.
    recommended.sort_by_key(|m| !m["makes"].is_null());
    // The engine file has them best first; those that don't fit this machine go last.
    recommended.sort_by_key(|m| match m["estimate"]["verdict"].as_str() {
        Some("fits") => 0,
        Some("tight") => 1,
        _ => 2,
    });
    // An experimental engine's models come after all others, and are never the suggestion.
    let experimental = |m: &Value| {
        let id = m["engine"].as_str().unwrap_or_default();
        app.engine(id).is_ok_and(|e| e.experimental)
    };
    recommended.sort_by_key(experimental);
    if let Some(m) = recommended.first_mut()
        && !experimental(m)
        && m["estimate"]["verdict"] != "too_big"
    {
        m["best"] = json!(true);
    }
    once(app, &conf, &mut recommended, false)?;
    once(app, &conf, &mut here, true)?;
    crate::costs::tag(app, recommended.iter_mut().chain(here.iter_mut()));
    crate::facts::tag(recommended.iter_mut().chain(here.iter_mut()));
    Ok(json!({ "recommended": recommended, "installed": here, "disk": disk(app) }))
}

/// The engines that have a model, the one to offer first. An experimental one comes after the rest.
fn engines_of(app: &App, id: &str) -> Vec<Arc<Engine>> {
    let mut all = app.engines();
    all.retain(|e| e.any_model(id).is_ok());
    all.sort_by_key(|e| e.experimental);
    all
}

/// Lists a model once, though several engines can run it: "engine" is the one that uses it now, or
/// else the one to offer, and "engines" names them all in that order.
fn once(app: &Shared, conf: &Config, list: &mut Vec<Value>, here: bool) -> Answer<()> {
    let id_of = |m: &Value| m["id"].as_str().unwrap_or_default().to_owned();
    // What is left is each model's own entry.
    list.retain(|m| {
        let e = app.engine(m["engine"].as_str().unwrap_or_default());
        !e.is_ok_and(|e| e.any_model(&id_of(m)).is_ok_and(|x| x.borrowed))
    });
    for entry in list {
        let id = id_of(entry);
        let home = entry["engine"].as_str().unwrap_or_default().to_owned();
        let mut all = engines_of(app, &id);
        // One from the community's catalog that isn't here yet is in no engine's list.
        if all.is_empty() {
            all = app.engines();
            let loom = entry["makes"].is_null() && entry["format"] == "loom";
            all.retain(|e| e.id == home || (loom && e.runs_loom()));
            all.sort_by_key(|e| (e.experimental, e.id != home));
        }
        let uses = |e: &Arc<Engine>| {
            let current = conf.current().is_none_or(|x| x == e.id);
            let choice = conf.engines.get(&e.id).cloned().unwrap_or_default();
            current && in_use(e, &choice, &id)
        };
        let used = all.iter().position(uses);
        if let Some(i) = used {
            all[..=i].rotate_right(1);
        }
        let ids: Vec<&str> = all.iter().map(|e| e.id.as_str()).collect();
        entry["engines"] = json!(ids);
        if here {
            entry["in_use"] = json!(used.is_some());
        } else if used.is_some() && entry["state"] == "installed" {
            entry["state"] = json!("in_use");
        }
        let Some(first) = all.first().filter(|e| e.id != home) else {
            continue;
        };
        entry["engine"] = json!(first.id);
        // What fits and what it takes depends on the engine.
        if !here && let Ok(m) = first.any_model(&id) {
            let plain = Choice {
                model: Some(id.clone()),
                ..Default::default()
            };
            entry["estimate"] = json!(estimate_here(app, first, Some(m), &plain));
        }
    }
    Ok(())
}

/// The repository whose terms still have to be read and accepted.
fn unaccepted(app: &App, repo: &str) -> Answer<Option<String>> {
    let needed = (crate::sounds::has_terms(repo) || crate::mesh::has_terms(repo))
        && crate::accept::accepted(app, &crate::accept::terms_key(repo))?.is_none();
    Ok(needed.then(|| repo.to_owned()))
}

/// The terms a model's maker set, as they are in its repository.
pub async fn terms(State(app): State<Shared>, _: Admin, Query(q): Query<Search>) -> Json_ {
    blocking(move || {
        let repo = q.repo.unwrap_or_default();
        if crate::mesh::has_terms(&repo) {
            return Ok(Json(crate::mesh::terms(&repo)));
        }
        let Some(revision) = crate::sounds::terms_at(&repo) else {
            return refuse(StatusCode::NOT_FOUND, "That model has no terms to accept.");
        };
        let hub = hub(&app);
        let t = hub.tree(&repo, Some(revision)).map_err(bad)?;
        let file = |start: &str| t.files.keys().find(|p| p.to_lowercase().starts_with(start));
        let Some(path) = file("license")
            .or_else(|| file("licence"))
            .or_else(|| file("readme"))
        else {
            return refuse(StatusCode::NOT_FOUND, "Its terms aren't in its repository.");
        };
        let text = hub.read(&t, path, 200_000).map_err(bad)?;
        Ok(Json(json!({
            "text": String::from_utf8_lossy(&text),
            "url": format!("https://huggingface.co/{repo}/blob/{revision}/{path}"),
        })))
    })
    .await
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || list(&app).map(Json)).await
}

#[derive(Deserialize)]
pub struct Search {
    source: Option<String>,
    q: Option<String>,
    repo: Option<String>,
}

fn only_hugging_face(source: Option<&str>) -> Answer<()> {
    match source {
        None | Some("huggingface") => Ok(()),
        _ => refuse(
            StatusCode::NOT_IMPLEMENTED,
            "halOS can't download from there yet. Hugging Face works.",
        ),
    }
}

pub async fn search(State(app): State<Shared>, _: Admin, Query(q): Query<Search>) -> Json_ {
    blocking(move || {
        only_hugging_face(q.source.as_deref())?;
        let engines = app.engines();
        let families = Families::new(&app, &engines);
        let found = hub(&app).search(&engines, &families, &q.q.unwrap_or_default());
        let mut found = found.map_err(bad)?;
        crate::costs::tag(&app, &mut found);
        crate::facts::tag(&mut found);
        crate::facts::about(&engines, &mut found);
        Ok(Json(json!({ "results": found })))
    })
    .await
}

pub async fn popular(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || {
        let engines = app.engines();
        let families = Families::new(&app, &engines);
        let found = hub(&app).popular(&engines, &families, app.memory_gib());
        let mut found = found.map_err(bad)?;
        crate::costs::tag(&app, &mut found);
        crate::facts::tag(&mut found);
        crate::facts::about(&engines, &mut found);
        Ok(Json(json!({ "models": found })))
    })
    .await
}

/// Where an installed model is from, as far as halOS could check.
fn source_of(m: &Model) -> &'static str {
    if m.repo.starts_with(crate::copies::FROM_SHARE) {
        return "local";
    }
    crate::hub::mirror_of(&m.about).unwrap_or("huggingface")
}

/// Makers of models for Halogen that halOS points to.
const MAKERS: [&str; 2] = ["johnlockejrr", "Quat3rnion"];

pub async fn makers(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || {
        let (hub, engines) = (hub(&app), app.engines());
        let families = Families::new(&app, &engines);
        let programs = app.programs.all();
        let mut all = Vec::new();
        for m in MAKERS {
            let mut models = hub.by(&engines, &families, m).map_err(bad)?;
            // Weights of a Loom program don't run alone. The program is under Recommended.
            models.retain(|h| programs.iter().all(|p| h["repo"] != p.model.repo.as_str()));
            crate::costs::tag(&app, &mut models);
            crate::facts::tag(&mut models);
            crate::facts::about(&engines, &mut models);
            all.push(json!({ "maker": m, "models": models }));
        }
        Ok(Json(json!({ "makers": all })))
    })
    .await
}

pub async fn repo(State(app): State<Shared>, _: Admin, Query(q): Query<Search>) -> Json_ {
    blocking(move || {
        only_hugging_face(q.source.as_deref())?;
        let hub = hub(&app);
        let t = crate::sources::tree(&app, &hub, &q.repo.unwrap_or_default()).map_err(bad)?;
        let files: Vec<Value> = t
            .files
            .iter()
            .map(|(p, f)| json!({ "path": p, "size": f.size }))
            .collect();
        let size: u64 = t.files.values().map(|f| f.size).sum();
        let mut problem = None;
        for e in app.engines() {
            match hub.variants(&e, &t) {
                Ok(v) if !v.is_empty() => {
                    // The versions of one repository are nearly always of one type: each is looked
                    // at only where the first can't run.
                    let first = hub.cant_run(&e, &t, &v[0]);
                    let found: Vec<Value> = v
                        .iter()
                        .enumerate()
                        .map(|(i, v)| {
                            let here = hub.known(&e, &t, v).filter(|m| installed(&app, &e, m));
                            let cant_run = match (&first, i) {
                                (Some(_), 1..) => hub.cant_run(&e, &t, v),
                                _ => first.clone(),
                            };
                            json!({ "name": v.name, "files": v.files(), "size": v.size, "here": here.is_some(), "cant_run": cant_run })
                        })
                        .collect();
                    // Said before the download, when Hugging Face couldn't be asked.
                    let note = t.mirror.map(|_| t.about()).unwrap_or_default();
                    return Ok(Json(json!({ "repo": t.repo, "files": files, "variants": found,
                        "size": size, "engine": e.id, "note": note, "refusals_removed": t.refusals_removed })));
                }
                Ok(_) => {}
                Err(e) => problem = Some(e),
            }
        }
        // Such as terms to accept first. Whether an engine can run it isn't known then.
        if let Some(e) = problem {
            return Err(bad(e));
        }
        let note = "No engine on this halOS can run these files. halOS runs GGUF files, .hgn files and Loom packages.";
        Ok(Json(json!({ "repo": t.repo, "files": files, "variants": [], "size": size,
            "engine": null, "note": note, "refusals_removed": t.refusals_removed })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Download {
    catalog: Option<String>,
    source: Option<String>,
    repo: Option<String>,
    files: Option<Vec<String>>,
}

pub async fn download(State(app): State<Shared>, _: Admin, Body(b): Body<Download>) -> Json_ {
    blocking(move || {
        if crate::pool::closed::is_closed(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "This machine is on a network without internet. Copy the model to it from the Library in halOS Nexus.",
            );
        }
        let program = b.catalog.as_deref().and_then(|id| app.programs.find(id));
        if let Some(p) = &program
            && p.model.makes_audio()
            && let Some(e) = app
                .engines()
                .into_iter()
                .find(|e| crate::hub::checkpoint_env(e).is_some())
            && !crate::engines::can_make_audio(&app, &e)
        {
            return refuse(StatusCode::CONFLICT, crate::engines::no_audio(&e));
        }
        // Said at once, not by a job that fails: the account may not have access yet.
        if let Some(p) = &program
            && p.model.makes_mesh()
        {
            crate::mesh::can_download(&app, p)?;
        }
        let (what, title) = if let Some(p) = program {
            crate::accept::check(&app, &p.model)?;
            (
                What::Loom {
                    program: p.model.id,
                },
                p.model.name,
            )
        } else if let Some(id) = b.catalog {
            let found = app
                .engines()
                .into_iter()
                .find_map(|e| Some((e.id.clone(), e.any_model(&id).ok()?.clone())));
            let Some((engine, m)) = found else {
                return refuse(StatusCode::NOT_FOUND, "halOS doesn't know that model.");
            };
            crate::accept::check(&app, &m)?;
            let name = m.name;
            (What::Known { engine, model: id }, name)
        } else {
            only_hugging_face(b.source.as_deref())?;
            let repo = b.repo.unwrap_or_default().trim().to_owned();
            if !is_repo(&repo) {
                return refuse(StatusCode::BAD_REQUEST, "Write the model as owner/name.");
            }
            // What only its tags say is checked once the list of files is here.
            if halos::engine::refusals_removed(&repo) {
                crate::accept::needed(&app, &repo)?;
            }
            let title = repo.split('/').next_back().unwrap_or_default().to_owned();
            (
                What::Repo {
                    repo,
                    files: b.files.unwrap_or_default(),
                },
                title,
            )
        };
        let job = app.jobs.add(&app, what, title)?;
        Ok(Json(json!({ "job": job })))
    })
    .await
}

pub async fn remove(State(app): State<Shared>, _: Admin, Path(id): Path<String>) -> Json_ {
    blocking(move || {
        let all = engines_of(&app, &id);
        let own = |e: &&Arc<Engine>| e.any_model(&id).is_ok_and(|m| !m.borrowed);
        let Some(e) = all.iter().find(own) else {
            return refuse(StatusCode::NOT_FOUND, "That model is gone already.");
        };
        let m = e.any_model(&id).map_err(bad)?;
        if app.jobs.downloading(&id) {
            return refuse(
                StatusCode::CONFLICT,
                "It is still downloading. Cancel the download instead.",
            );
        }
        if app.jobs.sending(&id) {
            return refuse(
                StatusCode::CONFLICT,
                "It is being copied to a share. Wait or cancel that first.",
            );
        }
        let conf = app.config()?;
        let uses = |e: &Arc<Engine>| {
            let choice = conf.engines.get(&e.id).cloned().unwrap_or_default();
            in_use(e, &choice, &id)
        };
        let current = |e: &Arc<Engine>| conf.current().is_none_or(|x| x == e.id);
        if let Some(by) = all.iter().find(|e| current(e) && uses(e)) {
            return refuse(
                StatusCode::CONFLICT,
                format!(
                    "{} is set to use {}. Choose another model first.",
                    by.name, m.name
                ),
            );
        }
        let second = conf.second.as_ref();
        if second.is_some_and(|s| s.choice.model.as_ref() == Some(&id)) {
            return refuse(
                StatusCode::CONFLICT,
                format!(
                    "{} is the second model. Turn that off first, under Engines.",
                    m.name
                ),
            );
        }
        if let Some(other) = e
            .all_models()
            .find(|o| o.needs.contains(&id) && installed(&app, e, o))
        {
            return refuse(
                StatusCode::CONFLICT,
                format!("{} uses its files. Delete that one first.", other.name),
            );
        }
        let dir = folder_in(&app.env.models, e, m);
        // First, so a delete that stops halfway doesn't leave a model that looks whole.
        let _ = fs::remove_file(halos::model::marker(&dir));
        crate::drives::delete(&app, &dir).map_err(anyhow::Error::from)?;
        crate::pool::library::forget(&app, Some(&m.id));
        for e in &all {
            if uses(e) {
                // Its settings stay, for when it is downloaded again.
                if let Some(c) = app.config()?.engines.get(&e.id) {
                    crate::recall::keep(&app, &e.id, c);
                }
                app.change_config(|conf| {
                    if let Some(c) = conf.engines.get_mut(&e.id) {
                        c.model = c.model.take().filter(|m| *m != id);
                        c.npu_models.retain(|m| *m != id);
                    }
                })?;
            }
        }
        crate::newer::forget_model(&app, &id)?;
        for e in &all {
            let mut added = run::added_models(&app.env.secure, &e.id);
            if added.iter().any(|a| a.id == id) {
                added.retain(|a| a.id != id);
                run::save_added_models(&app.env.secure, &e.id, &added)?;
            }
        }
        Ok(Json(json!({})))
    })
    .await
}

// ---- The stand-in for Hugging Face -----------------------------------------------------------------

/// The stand-in has files of a few megabytes, so their hashes aren't those of the engine file.
pub fn fake_trees(app: &App) -> Result<HashMap<String, Tree>> {
    let hub = Hub::new(&app.env.hugging_face, None);
    let mut out = HashMap::new();
    let beside = [halos::audio::engine(), halos::images::engine()].map(Arc::new);
    for e in app.engines().into_iter().chain(beside) {
        for m in e.all_models() {
            let Ok(mut t) = hub.tree(&m.repo, None) else {
                continue;
            };
            // Files from another repository are learnt there.
            for f in m.files.iter().filter(|f| f.from.is_some()) {
                let Some(from) = &f.from else { continue };
                let Ok(mut other) = hub.tree(&from.repo, None) else {
                    continue;
                };
                if let Ok(sha) = hub.sha256(&other, &from.path)
                    && let Some(x) = other.files.get_mut(&from.path)
                {
                    x.sha256 = Some(sha);
                }
                let known = out
                    .entry(from.repo.clone())
                    .or_insert_with(|| other.clone());
                if let Some(x) = other.files.remove(&from.path) {
                    known.files.insert(from.path.clone(), x);
                }
            }
            for f in &m.files {
                if let Ok(sha) = hub.sha256(&t, &f.path)
                    && let Some(x) = t.files.get_mut(&f.path)
                {
                    x.sha256 = Some(sha);
                }
            }
            out.insert(m.repo.clone(), t);
        }
    }
    Ok(out)
}

pub fn use_files_of(e: &mut Engine, trees: &HashMap<String, Tree>) {
    let npu = e.npu.iter_mut().flat_map(|n| &mut n.models);
    for m in e.models.iter_mut().chain(npu) {
        let Some(t) = trees.get(&m.repo) else {
            continue;
        };
        m.revision = t.commit.clone();
        m.files.retain_mut(|f| {
            let sha = match &mut f.from {
                Some(from) => trees.get(&from.repo).and_then(|other| {
                    from.revision = other.commit.clone();
                    other.files.get(&from.path).and_then(|x| x.sha256.clone())
                }),
                None => t.files.get(&f.path).and_then(|x| x.sha256.clone()),
            };
            f.sha256 = sha.clone().unwrap_or_default();
            sha.is_some()
        });
    }
}
