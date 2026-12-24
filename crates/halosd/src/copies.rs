//! Brings in models from a share: finds the ones an engine here can run, and copies them with the
//! same checks as a download.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use halos::engine::{Engine, Model, ModelFile, refusals_removed};
use halos::model::{self, Watch, bytes_in, fetch, folder_in, free_bytes, marker};
use halos::system::hex;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app::{Answer, App, bad, blocking, refuse};
use crate::auth::Admin;
use crate::hub::{Entry, Hub, Tree, Variant, checkpoint_file};
use crate::jobs::{What, add_model, give_to_engine, sizes};
use crate::models::{hub, installed};
use crate::shares::{self, Mounted};
use crate::{Body, Shared, newer};

/// Stands where the maker's name is for others: this model has no page to look at.
pub const FROM_SHARE: &str = "_share/";
/// More than any model has. A share can hold a whole archive.
const MOST_FILES: usize = 3000;
const DEPTH: usize = 3;

/// A model on a share.
struct Candidate {
    engine: Arc<Engine>,
    name: String,
    format: Value,
    /// Files that are on the share: path and size.
    own: Vec<(String, u64)>,
    what: Kind,
}

enum Kind {
    /// Halogen or Loom files. The model of the engine's file that has the same main file, if one has:
    /// their hashes tell whether it really is that one.
    Files(Variant, Option<Model>),
    /// A helper for the NPU, which is always one of the engine's file.
    Npu(Model),
}

/// The folder as if it were a repository.
fn tree(m: &Arc<Mounted>, path: &str) -> Result<Tree> {
    let mut files = std::collections::BTreeMap::new();
    let mut todo = vec![(String::new(), 0)];
    while let Some((sub, depth)) = todo.pop() {
        for i in m.list(&format!("{path}/{sub}"))? {
            let name = format!("{sub}{}", i.name);
            if !i.folder {
                let entry = Entry {
                    size: i.size,
                    sha256: None,
                };
                files.insert(name, entry);
            } else if depth < DEPTH {
                todo.push((name + "/", depth + 1));
            }
        }
        ensure!(
            files.len() <= MOST_FILES,
            "this folder holds too many files for one model"
        );
    }
    let name: String = title(path)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name = name.trim_start_matches('.');
    // The folders it is in may say so too, and so may the title of its page.
    let card = files.contains_key("README.md").then(|| {
        let card = m.read(&format!("{path}/README.md"), 1 << 20);
        String::from_utf8_lossy(&card.unwrap_or_default()).into_owned()
    });
    let removed = refusals_removed(path)
        || card
            .as_deref()
            .and_then(crate::hub::title)
            .is_some_and(refusals_removed);
    Ok(Tree {
        repo: format!(
            "{FROM_SHARE}{}",
            if name.is_empty() { "model" } else { name }
        ),
        commit: String::new(),
        files,
        on_share: Some((m.clone(), path.trim_matches('/').to_owned())),
        refusals_removed: removed,
    })
}

/// What to call what is in this folder. Hugging Face's own tools keep a model in
/// models--maker--name/snapshots/commit.
fn title(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let cached = parts.iter().rev().find_map(|p| p.strip_prefix("models--"));
    let name = match cached {
        Some(p) => p.rsplit("--").next(),
        None => parts.last().copied(),
    };
    name.unwrap_or("model").to_owned()
}

fn find(app: &Shared, hub: &Hub, t: &Tree) -> Result<Vec<Candidate>> {
    let mut all = Vec::new();
    let mut problem = None;
    for e in app.engines() {
        for m in e.npu.iter().flat_map(|n| &n.models) {
            let mut mains = m
                .files
                .iter()
                .filter(|f| f.path.ends_with(".hnpw"))
                .peekable();
            if mains.peek().is_none() || !mains.all(|f| t.files.contains_key(&f.path)) {
                continue;
            }
            let own = m.files.iter();
            let own = own.filter_map(|f| Some((f.path.clone(), t.files.get(&f.path)?.size)));
            all.push(Candidate {
                engine: e.clone(),
                name: m.name.clone(),
                format: json!(m.format),
                own: own.collect(),
                what: Kind::Npu(m.clone()),
            });
        }
        let found = match hub.variants(&e, t) {
            Ok(v) => v,
            Err(err) => {
                problem = Some(err);
                continue;
            }
        };
        for v in found {
            let known = e
                .models
                .iter()
                .find(|m| m.format == v.format && checkpoint_file(m).as_deref() == Some(v.main()));
            all.push(Candidate {
                engine: e.clone(),
                name: v.name.clone(),
                format: json!(v.format),
                own: v.own(),
                what: Kind::Files(v, known.cloned()),
            });
        }
    }
    match problem {
        Some(e) if all.is_empty() => Err(e),
        _ => Ok(all),
    }
}

impl Candidate {
    fn size(&self) -> u64 {
        self.own.iter().map(|o| o.1).sum()
    }

    fn refusals_removed(&self, t: &Tree) -> bool {
        match &self.what {
            Kind::Files(..) => t.refusals_removed || refusals_removed(&self.name),
            Kind::Npu(_) => false,
        }
    }

    /// Bytes that aren't on the share and come from Hugging Face.
    fn missing(&self, hub: &Hub) -> Result<u64> {
        match &self.what {
            Kind::Files(v, _) => Ok(v.size.saturating_sub(self.size())),
            Kind::Npu(m) => {
                let mut rest = m.clone();
                rest.files
                    .retain(|f| self.own.iter().all(|o| o.0 != f.path));
                Ok(sizes(hub, &rest)?.values().sum())
            }
        }
    }

    /// A model here with files of the same names and sizes.
    fn here(&self, app: &App) -> bool {
        self.engine.all_models().any(|m| {
            let dir = folder_in(&app.env.models, &self.engine, m);
            let same =
                |(p, n): &(String, u64)| fs::metadata(dir.join(p)).is_ok_and(|x| x.len() == *n);
            installed(app, &self.engine, m) && self.own.iter().all(same)
        })
    }
}

// ---- Copying ---------------------------------------------------------------------------------------

/// Copies one file, or the rest of it, and returns its hash.
fn copy(from: &Mounted, there: &str, to: &Path, watch: &dyn Watch) -> Result<String> {
    let mut f = from.open(there)?;
    let size = f.metadata()?.len();
    fs::create_dir_all(to.parent().context("no folder")?)?;
    let name = to.file_name().context("no name")?.to_string_lossy();
    let part = to.with_file_name(format!("{name}.part"));
    let whole = to.exists();
    let mut out = OpenOptions::new()
        .read(true)
        .append(true)
        .create(!whole)
        .open(if whole { to } else { &part })?;
    if out.metadata()?.len() > size {
        out.set_len(0)?;
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    let mut done = 0;
    // What an earlier try brought. Its hash is of what is on this machine, like the rest.
    loop {
        let n = out.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        done += n as u64;
        watch.moved(n as i64);
        ensure!(!watch.stop(), "stopped");
    }
    use std::io::{Seek, SeekFrom};
    f.seek(SeekFrom::Start(done))?;
    loop {
        let n = f
            .read(&mut buf)
            .context("the connection to the share broke")?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        done += n as u64;
        watch.moved(n as i64);
        ensure!(!watch.stop(), "stopped");
    }
    ensure!(
        done == size,
        "the file changed or the connection to the share broke"
    );
    out.sync_all()?;
    if !whole {
        fs::rename(part, to)?;
    }
    Ok(hex(&hash.finalize()))
}

/// What the job that copies tells along the way.
pub struct Told<'a> {
    pub id: &'a str,
    pub watch: &'a dyn Watch,
    pub total: &'a dyn Fn(u64),
    pub say: &'a dyn Fn(String),
}

/// Copies a model and returns its id. Its files wait in a folder of their own until all is right.
pub fn work(app: &Shared, share: &str, path: &str, name: &str, job: &Told) -> Result<String> {
    let from = shares::reading(app, share)?;
    let hub = hub(app);
    let mut t = tree(&from, path)?;
    let c = find(app, &hub, &t)?
        .into_iter()
        .find(|c| c.name == name)
        .context("this model isn't on the share any more")?;
    let e = &c.engine;
    let missing = c.missing(&hub)?;
    (job.total)(c.size() + missing);
    let stage = newer::staged(app, job.id);
    fs::create_dir_all(&stage)?;
    let need = (c.size() + missing).saturating_sub(bytes_in(&stage));
    let free = free_bytes(&stage)?;
    ensure!(
        free > need + (2 << 30),
        "there isn't enough space. This needs {} GB more and {} GB is free. Delete a model you don't use",
        (need + (2 << 30)) / 1_000_000_000,
        free / 1_000_000_000
    );
    for (n, (file, _)) in c.own.iter().enumerate() {
        ensure!(
            file.split('/')
                .all(|p| !p.is_empty() && p != "." && p != ".."),
            "{file:?} isn't a name halOS trusts"
        );
        (job.say)(format!("Copying file {} of {}", n + 1, c.own.len()));
        let there = format!("{path}/{file}");
        let sha = copy(&from, &there, &stage.join(file), job.watch)
            .with_context(|| format!("{file} couldn't be copied"))?;
        if let Some(f) = t.files.get_mut(file) {
            f.sha256 = Some(sha);
        }
    }
    let sha = |f: &ModelFile| t.files.get(&f.path).and_then(|x| x.sha256.clone());
    // The engine's file says what it should be. A file it lacks is fetched.
    let same = |m: &Model| m.files.iter().all(|f| sha(f).is_none_or(|s| s == f.sha256));
    let (m, added) = match &c.what {
        Kind::Npu(m) => {
            ensure!(
                same(m),
                "this isn't the version of {} that {} {} runs, or a file is damaged",
                m.name,
                e.name,
                e.version
            );
            (m.clone(), false)
        }
        Kind::Files(_, Some(m)) if same(m) => (m.clone(), false),
        Kind::Files(v, _) => {
            // What was copied counts, not what is on the share by now.
            t.on_share = None;
            t.commit = commit(&t);
            let id = crate::jobs::new_id(e, &t.repo, &v.name);
            let card = |p: &str| fs::read(stage.join(p)).map_err(Into::into);
            let mut m = hub.model_with(e, &t, v, &id, &card)?;
            m.about = "Copied from a share.".into();
            (m, true)
        }
    };
    m.check(e)
        .with_context(|| format!("{} can't be used safely", m.name))?;
    ensure!(
        !installed(app, e, &m),
        "{} is on this machine already",
        m.name
    );
    if app.jobs.downloading(&m.id) {
        bail!("{} is downloading already", m.name);
    }
    for n in &m.needs {
        let other = e.npu_model(n)?;
        ensure!(
            installed(app, e, other),
            "{} uses files of {}. Bring in or download that one first",
            m.name,
            other.name
        );
    }
    let agent = model::agent();
    let token = crate::auth::token(app);
    for f in m.files.iter().filter(|f| sha(f).is_none()) {
        (job.say)(format!("Downloading {}, which the share lacks", f.path));
        let url = model::url(&app.env.hugging_face, &m, f);
        fetch(
            &agent,
            &url,
            token.as_deref(),
            f,
            &stage.join(&f.path),
            job.watch,
        )
        .with_context(|| f.path.clone())?;
    }
    let dir = folder_in(&app.env.models, e, &m);
    if dir.exists() {
        // Left by a download that didn't finish.
        crate::drives::delete(app, &dir)?;
    }
    halos::drives::forget_missing(&dir)?;
    fs::create_dir_all(dir.parent().context("no folder")?)?;
    // Whatever else is there, such as from an earlier try, isn't part of it.
    keep_only(&stage, &stage, &m)?;
    if added {
        add_model(app, e, &m)?;
    }
    fs::write(marker(&stage), &m.revision)?;
    give_to_engine(app, &stage)?;
    fs::rename(&stage, &dir)?;
    Ok(m.id)
}

fn keep_only(root: &Path, dir: &Path, m: &Model) -> Result<()> {
    for f in fs::read_dir(dir)? {
        let p = f?.path();
        let name = p.strip_prefix(root)?;
        if p.is_dir() {
            keep_only(root, &p, m)?;
        } else if m.files.iter().all(|f| Path::new(&f.path) != name) {
            fs::remove_file(p)?;
        }
    }
    Ok(())
}

/// Stands for the commit: the same files give the same one.
fn commit(t: &Tree) -> String {
    let all: Vec<_> = t
        .files
        .iter()
        .filter_map(|(p, f)| Some((p, f.sha256.as_ref()?)))
        .collect();
    hex(&Sha256::digest(format!("{all:?}")))[..40].to_owned()
}

// ---- Routes ----------------------------------------------------------------------------------------

type Json_ = Answer<Json<Value>>;

#[derive(Deserialize)]
pub struct Place {
    #[serde(default)]
    path: String,
}

/// A folder of a share: what is in it, and which models an engine here can run.
pub async fn browse(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Place>,
) -> Json_ {
    blocking(move || {
        let m = shares::reading(&app, &id).map_err(bad)?;
        let items = m.list(&q.path).map_err(bad)?;
        let file = |ends: &str| items.iter().any(|i| !i.folder && i.name.ends_with(ends));
        let mut models = Vec::new();
        let mut note = String::new();
        if file(".hgn") || file(".hnpw") || items.iter().any(|i| i.name == "model.json") {
            let hub = hub(&app);
            match tree(&m, &q.path).and_then(|t| Ok((find(&app, &hub, &t)?, t))) {
                Ok((found, t)) => {
                    for c in found {
                        models.push(json!({
                            "name": c.name, "engine": c.engine.id, "format": c.format, "size": c.size(),
                            "missing": c.missing(&hub).unwrap_or(0), "here": c.here(&app),
                            "npu": matches!(c.what, Kind::Npu(_)),
                            "repo": t.repo, "refusals_removed": c.refusals_removed(&t),
                        }));
                    }
                }
                Err(e) => note = crate::app::sentence(&e),
            }
        } else if file(".gguf") || file(".safetensors") {
            note = "No engine on this halOS can run these files. Halogen runs .hgn files and Loom packages.".into();
        }
        let folders: Vec<_> = items.iter().filter(|i| i.folder).map(|i| &i.name).collect();
        let files: Vec<_> = items
            .iter()
            .filter(|i| !i.folder)
            .map(|i| json!({ "name": i.name, "size": i.size }))
            .collect();
        Ok(Json(json!({ "folders": folders, "files": files, "models": models, "note": note })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Wanted {
    #[serde(default)]
    path: String,
    name: String,
}

pub async fn begin(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(share): UrlPath<String>,
    Body(w): Body<Wanted>,
) -> Json_ {
    blocking(move || {
        shares::find(&app, &share)?;
        if w.path.split('/').any(|p| p == "..") {
            return refuse(StatusCode::BAD_REQUEST, "That folder doesn't work here.");
        }
        let from = shares::reading(&app, &share).map_err(bad)?;
        let t = tree(&from, &w.path).map_err(bad)?;
        let found = find(&app, &hub(&app), &t).map_err(bad)?;
        let Some(c) = found.iter().find(|c| c.name == w.name) else {
            return refuse(
                StatusCode::NOT_FOUND,
                "This model isn't on the share any more.",
            );
        };
        if c.refusals_removed(&t) {
            crate::accept::needed(&app, &t.repo)?;
        }
        let title = if w.name.contains(' ') || w.name == "model" {
            title(&w.path)
        } else {
            w.name.clone()
        };
        let what = What::Share {
            share,
            path: w.path,
            name: w.name,
        };
        let job = app.jobs.add(&app, what, title)?;
        Ok(Json(json!({ "job": job })))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stops once this much is copied.
    struct Until(std::sync::atomic::AtomicI64, i64);
    impl Watch for Until {
        fn moved(&self, n: i64) {
            self.0.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        }
        fn stop(&self) -> bool {
            self.0.load(std::sync::atomic::Ordering::Relaxed) >= self.1
        }
    }

    #[test]
    fn a_copy_goes_on_where_it_stopped() {
        let dir = std::env::temp_dir().join(format!("halos-copy-{}", std::process::id()));
        fs::create_dir_all(dir.join("share")).unwrap();
        let data: Vec<u8> = (0..3_500_000u32).map(|n| (n / 7) as u8).collect();
        fs::write(dir.join("share/model"), &data).unwrap();
        let from = Mounted::of_folder(&dir.join("share"));
        let (to, part) = (dir.join("to/model"), dir.join("to/model.part"));
        assert!(copy(&from, "model", &to, &Until(0.into(), 1)).is_err());
        assert_eq!(fs::metadata(&part).unwrap().len(), 1 << 20);
        for _ in 0..2 {
            let all = Until(0.into(), i64::MAX);
            let hash = copy(&from, "model", &to, &all).unwrap();
            assert_eq!(hash, hex(&Sha256::digest(&data)));
            assert_eq!(all.0.into_inner(), data.len() as i64);
        }
        assert!(fs::read(&to).unwrap() == data && !part.exists());
        std::mem::forget(from);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_gives_the_model_its_name() {
        assert_eq!(title("/llm/My model/"), "My model");
        assert_eq!(
            title("hub/models--Quat3rnion--Some-HGN/snapshots/0a1b"),
            "Some-HGN"
        );
        assert_eq!(title(""), "model");
    }
}
