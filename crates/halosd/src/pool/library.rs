//! Models that halOS Nexus keeps and gives to this machine. Nexus sends only the bytes: which
//! files a model has, where they go and what they must hash to all come from this machine's own
//! engine files, so a file that isn't the model's never stays.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::Json;
use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use futures_util::StreamExt;
use halos::engine::{Engine, Model, ModelFile};
use halos::model::{folder_in, free_bytes, is_complete, is_here, marker, sha256_of};
use halos::system::as_owner;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::Shared;
use crate::app::{Answer, App, bad, blocking, lock, refuse};

/// Where what hasn't arrived whole waits: beside the models, so that it never counts as one.
const PARTS: &str = ".nexus";
/// An upload that sends nothing for this long is given up.
const SILENT: Duration = Duration::from_secs(60);

fn waiting(models: &Path) -> PathBuf {
    models.join(PARTS)
}

/// Deletes what arrived of one model, or of all: it was deleted, or Nexus was disconnected.
pub fn forget(app: &App, model: Option<&str>) {
    let mut dir = waiting(&app.env.models);
    if let Some(m) = model {
        dir.push(m);
    }
    let _ = as_owner(&app.env.models, || fs::remove_dir_all(dir));
}

/// The models being received, so that two can't write one file.
static RECEIVING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

struct Receiving(String);

impl Receiving {
    fn hold(model: &str) -> Answer<Receiving> {
        if !lock(&RECEIVING).insert(model.into()) {
            return refuse(StatusCode::CONFLICT, "It is being copied here already.");
        }
        Ok(Receiving(model.into()))
    }
}

impl Drop for Receiving {
    fn drop(&mut self) {
        lock(&RECEIVING).remove(&self.0);
    }
}

/// Whether Nexus can give this model: one of the engine file's, made of files as they are.
fn offered(m: &Model) -> bool {
    !m.borrowed && m.files.iter().all(|f| f.convert.is_none())
}

/// The models of this machine's engines, and where each file is published.
pub async fn list(State(app): State<Shared>) -> Answer<Json<Value>> {
    blocking(move || {
        let mut models = Vec::new();
        for e in app.engines() {
            for m in e.models.iter().filter(|m| offered(m)) {
                let files: Vec<Value> = m.files.iter().map(|f| published(m, f)).collect();
                models.push(json!({
                    "engine": e.id,
                    "engine_name": e.name,
                    "id": m.id,
                    "name": m.name,
                    "revision": m.revision,
                    "gib": m.download_gib,
                    "here": is_here(&folder_in(&app.env.models, &e, m), m),
                    "files": files,
                }));
            }
        }
        Ok(Json(json!({ "models": models })))
    })
    .await
}

fn published(m: &Model, f: &ModelFile) -> Value {
    let (repo, revision, path, github) = match &f.from {
        Some(s) => (&s.repo, &s.revision, &s.path, s.github),
        None => (&m.repo, &m.revision, &f.path, false),
    };
    json!({
        "sha256": f.sha256,
        "repo": repo,
        "revision": revision,
        "path": path,
        "github": github,
    })
}

/// The engine and the model Nexus names, if this machine may take it.
fn find(app: &App, engine: &str, id: &str) -> Answer<(Arc<Engine>, Model)> {
    let Some(e) = app.engines().into_iter().find(|e| e.id == engine) else {
        return refuse(StatusCode::NOT_FOUND, "This halOS has no such engine.");
    };
    let Some(m) = e.models.iter().find(|m| m.id == id && offered(m)).cloned() else {
        return refuse(
            StatusCode::NOT_FOUND,
            "This halOS doesn't have that model in its list. Update it first.",
        );
    };
    m.check(&e).map_err(bad)?;
    // The same warnings and terms as a download.
    crate::accept::check(app, &m)?;
    if app.jobs.downloading(&m.id) {
        return refuse(StatusCode::CONFLICT, "It is downloading here already.");
    }
    // An update keeps the version it replaces, to go back to. Writing over it wouldn't.
    let dir = folder_in(&app.env.models, &e, &m);
    if marker(&dir).is_file() && !is_complete(&dir, &m) {
        return refuse(
            StatusCode::CONFLICT,
            "Another version of it is on this machine. Update it under Models instead.",
        );
    }
    Ok((e, m))
}

/// Where a file goes, and where what has arrived of it waits.
fn places(app: &App, e: &Engine, m: &Model, n: usize) -> Answer<(PathBuf, PathBuf, String)> {
    let Some(f) = m.files.get(n) else {
        return refuse(StatusCode::NOT_FOUND, "The model has no such file.");
    };
    let to = folder_in(&app.env.models, e, m).join(&f.path);
    let part = waiting(&app.env.models).join(&m.id).join(n.to_string());
    Ok((to, part, f.sha256.clone()))
}

/// How much of a file is here. `done`: all of it, and it is the right one.
pub async fn have(
    State(app): State<Shared>,
    UrlPath((engine, id, n)): UrlPath<(String, String, usize)>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let (e, m) = find(&app, &engine, &id)?;
        let (to, part, sha256) = places(&app, &e, &m, n)?;
        // An installed model is left as it is: an update of it has its own way.
        if is_here(&folder_in(&app.env.models, &e, &m), &m)
            || (to.is_file() && sha256_of(&to)? == sha256)
        {
            return Ok(Json(json!({ "done": true, "have": 0 })));
        }
        let have = fs::symlink_metadata(&part).map_or(0, |x| x.len());
        Ok(Json(json!({ "done": false, "have": have })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Piece {
    /// Where in the file these bytes start: what `have` said.
    at: u64,
    /// The size of the whole file.
    size: u64,
}

/// Takes the rest of a file, and keeps it only when its hash is right.
pub async fn receive(
    State(app): State<Shared>,
    UrlPath((engine, id, n)): UrlPath<(String, String, usize)>,
    Query(q): Query<Piece>,
    body: Body,
) -> Answer<Json<Value>> {
    let (to_write, mut pieces) = mpsc::channel::<bytes::Bytes>(8);
    let writer = blocking(move || {
        let (e, m) = find(&app, &engine, &id)?;
        let _one = Receiving::hold(&m.id)?;
        let (to, part, sha256) = places(&app, &e, &m, n)?;
        let dir = folder_in(&app.env.models, &e, &m);
        if is_here(&dir, &m) {
            return refuse(StatusCode::CONFLICT, "It is on this machine already.");
        }
        if q.size > (m.download_gib + 2) << 30 || q.at > q.size {
            return refuse(StatusCode::BAD_REQUEST, "That is larger than the model.");
        }
        crate::jobs::on_models_disk(&app)?;
        let take = || -> Result<()> {
            let folder = to.parent().context("no folder")?;
            fs::create_dir_all(folder)?;
            fs::create_dir_all(part.parent().context("no folder")?)?;
            ensure!(
                free_bytes(folder)? > (q.size - q.at) + (2 << 30),
                "not enough space for {}",
                m.name
            );
            let there = fs::symlink_metadata(&part).map_or(0, |x| x.len());
            ensure!(q.at == 0 || q.at == there, "the copy lost its place");
            // The folder doesn't count as complete while anything in it may change.
            let _ = fs::remove_file(marker(&dir));
            let mut out = OpenOptions::new()
                .create(true)
                .write(true)
                .append(q.at > 0)
                .truncate(q.at == 0)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&part)?;
            let mut got = q.at;
            while let Some(piece) = pieces.blocking_recv() {
                got += piece.len() as u64;
                ensure!(got <= q.size, "more arrived than the file holds");
                out.write_all(&piece)?;
            }
            // Not all of it: kept, and continued the next time.
            ensure!(got == q.size, "the copy stopped early");
            out.sync_all()?;
            if sha256_of(&part)? != sha256 {
                fs::remove_file(&part)?;
                anyhow::bail!("the file isn't the model's own, so it was deleted");
            }
            fs::rename(&part, &to)?;
            Ok(())
        };
        as_owner(&app.env.models, take)?;
        Ok(Json(json!({ "done": true })))
    });
    let reader = async move {
        let mut body = body.into_data_stream();
        while let Ok(Some(Ok(piece))) = tokio::time::timeout(SILENT, body.next()).await {
            // Nobody takes it any more: the writer says why.
            if to_write.send(piece).await.is_err() {
                break;
            }
        }
    };
    let (answer, ()) = tokio::join!(writer, reader);
    answer
}

/// All files are here: the model counts as downloaded from now on.
pub async fn finish(
    State(app): State<Shared>,
    UrlPath((engine, id)): UrlPath<(String, String)>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let (e, m) = find(&app, &engine, &id)?;
        let _one = Receiving::hold(&m.id)?;
        let dir = folder_in(&app.env.models, &e, &m);
        if !is_here(&dir, &m) {
            // Each is read again: one may be left from another version of the model.
            for f in &m.files {
                let to = dir.join(&f.path);
                if !to.is_file() || sha256_of(&to)? != f.sha256 {
                    return refuse(StatusCode::CONFLICT, "Not all of its files are here yet.");
                }
            }
            as_owner(&app.env.models, || fs::write(marker(&dir), &m.revision))
                .map_err(anyhow::Error::from)?;
        }
        Ok(Json(json!({ "done": true })))
    })
    .await
}
