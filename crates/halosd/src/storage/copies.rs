//! Brings in models from a share: finds the ones an engine here can run, and copies them with the
//! same checks as a download. What halOS itself put there comes back as what it was, if Hugging
//! Face or halOS's own lists confirm every file. See sends.rs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use halos::engine::{Engine, Model, ModelFile, refusals_removed};
use halos::model::{self, Watch, bytes_in, fetch, folder_in, free_bytes, marker};
use halos::system::{as_owner, hex};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app::{Answer, App, bad, blocking, refuse};
use crate::auth::Admin;
use crate::hub::{Entry, Hub, Tree, Variant, is_repo};
use crate::jobs::{What, add_model, sizes};
use crate::models::{hub, installed};
use crate::sends::{self, NOTE, Note};
use crate::shares::{self, Mounted};
use crate::{Body, Shared, newer};

/// Stands where the maker's name is for others: this model has no page to look at.
pub const FROM_SHARE: &str = "_share/";
/// More than any model has. A share can hold a whole archive.
const MOST_FILES: usize = 3000;
const DEPTH: usize = 3;
/// How far the whole share is looked through for models.
const LOOK_DEPTH: usize = 5;
const MOST_FOLDERS: usize = 1500;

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
                // halOS's own note about the model isn't part of it.
                if i.name != NOTE {
                    files.insert(name, entry);
                }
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
        mirror: None,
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
                .find(|m| m.format == v.format && e.checkpoint(m).is_some_and(|c| c.1 == v.main()));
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

/// Copies one file, or the rest of it, and returns its hash. No more than the size that the free
/// space was checked for.
fn copy(mut f: File, to: &Path, size: u64, watch: &dyn Watch) -> Result<String> {
    ensure!(
        f.metadata()?.len() == size,
        "the file changed. Look at the share again"
    );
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
    let mut f = f.take(size.saturating_sub(done));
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

/// What halOS noted about the model in this folder. The share isn't trusted: it only says where to
/// look, and every file has to match what that place says.
fn note(m: &Mounted, path: &str) -> Option<Note> {
    let text = m.read(&format!("{path}/{NOTE}"), 1 << 20).ok()?;
    let mut n: Note = serde_json::from_slice(&text).ok()?;
    n.name = n
        .name
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    Some(n)
}

impl Note {
    /// The repository it came from, if it came from Hugging Face.
    fn origin(&self) -> Option<&str> {
        let repo = self.repo.as_str();
        let commit =
            self.revision.len() == 40 && self.revision.bytes().all(|b| b.is_ascii_hexdigit());
        (is_repo(repo) && commit && !repo.starts_with(FROM_SHARE.trim_end_matches('/')))
            .then_some(repo)
    }
}

/// What to accept, and whether there is anything to accept, before it is copied. `hub`: also ask
/// Hugging Face, which a look through a whole share doesn't.
fn warned(hub: Option<&Hub>, t: &Tree, c: &Candidate, note: Option<&Note>) -> (String, bool) {
    let origin = note.and_then(Note::origin);
    let removed = c.refusals_removed(t)
        || note.is_some_and(|n| n.refusals_removed)
        // Its tags may say it, which neither the folder nor the note has to.
        || origin.zip(hub).is_some_and(|(r, h)| h.tree(r, None).is_ok_and(|x| x.refusals_removed));
    (origin.unwrap_or(&t.repo).to_owned(), removed)
}

/// The model as it was before it went to the share: from halOS's own lists or from Hugging Face,
/// and only if what was copied is exactly that. With it, whether the engine's file lacks it.
fn original(
    app: &Shared,
    hub: &Hub,
    e: &Engine,
    note: &Note,
    sha: &dyn Fn(&str) -> Option<String>,
) -> Option<(Model, bool)> {
    let repo = note.origin()?;
    // Every copied file is the one named, and at least one was copied.
    let same = |m: &Model| {
        m.files.iter().any(|f| sha(&f.path).is_some())
            && m.files
                .iter()
                .all(|f| sha(&f.path).is_none_or(|s| s == f.sha256))
    };
    let at = |m: &&Model| m.repo == repo && m.revision == note.revision;
    if let Some(m) = e.models.iter().filter(at).find(|m| same(m)) {
        return Some((m.clone(), false));
    }
    let taken = crate::jobs::taken(app);
    let free = is_plain(&note.id) && !taken(&note.id);
    let id = |variant: &str| match free {
        true => note.id.clone(),
        false => crate::jobs::new_id(repo, variant, &taken),
    };
    let program = app
        .programs
        .all()
        .into_iter()
        .find(|p| at(&&p.model) && p.model.name == note.name);
    if let Some(p) = program
        && let Ok(m) = crate::loom::ready(app, &p)
        && same(&m)
    {
        return Some((m, true));
    }
    let removed = hub.tree(repo, None).ok()?.refusals_removed;
    let mut t = hub.tree(repo, Some(&note.revision)).ok()?;
    t.refusals_removed |= removed;
    for v in hub.variants(e, &t).ok()? {
        if let Ok(m) = hub.model(e, &t, &v, &id(&v.name))
            && same(&m)
        {
            return Some((m, true));
        }
    }
    None
}

/// A name that is safe for a folder.
fn is_plain(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && !crate::jobs::RESERVED.contains(&id)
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
    let note = note(&from, path);
    let (accept_as, removed) = warned(Some(&hub), &t, &c, note.as_ref());
    let e = &c.engine;
    let missing = c.missing(&hub)?;
    (job.total)(c.size() + missing);
    let stage = newer::staged(app, job.id);
    // The engine's account can write in the models area: root does no more there than it could.
    let owner = &app.env.models;
    as_owner(owner, || fs::create_dir_all(&stage))?;
    let need = (c.size() + missing).saturating_sub(bytes_in(&stage));
    let free = free_bytes(&stage)?;
    ensure!(
        free > need + (2 << 30),
        "there isn't enough space. This needs {} GB more and {} GB is free. Delete a model you don't use",
        (need + (2 << 30)) / 1_000_000_000,
        free / 1_000_000_000
    );
    for (n, (file, listed)) in c.own.iter().enumerate() {
        ensure!(
            file.split('/')
                .all(|p| !p.is_empty() && p != "." && p != ".."),
            "{file:?} isn't a name halOS trusts"
        );
        (job.say)(format!("Copying file {} of {}", n + 1, c.own.len()));
        let there = format!("{path}/{file}");
        // Opened as root, which may read all of the share.
        let got = from.open(&there).and_then(|source| {
            as_owner(owner, || {
                copy(source, &stage.join(file), *listed, job.watch)
            })
        });
        let sha = got.with_context(|| format!("{file} couldn't be copied"))?;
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
        Kind::Files(v, _)
            if let Some(found) = note.as_ref().and_then(|n| {
                (job.say)("Checking where it came from".into());
                original(app, &hub, e, n, &|p| {
                    t.files.get(p).and_then(|f| f.sha256.clone())
                })
            }) =>
        {
            found
        }
        Kind::Files(v, _) => {
            // What was copied counts, not what is on the share by now.
            t.on_share = None;
            t.commit = commit(&t);
            t.refusals_removed |= removed;
            let id = crate::jobs::new_id(&t.repo, &v.name, crate::jobs::taken(app));
            // Only the start says what matters, and a model file can be bigger than the memory.
            let card = |p: &str| -> Result<Vec<u8>> {
                let mut start = Vec::new();
                File::open(stage.join(p))?
                    .take(4 << 20)
                    .read_to_end(&mut start)?;
                Ok(start)
            };
            let mut m = hub.model_with(e, &t, v, &id, &card)?;
            m.about = "Copied from a share.".into();
            if let Some(n) = note.as_ref().filter(|n| !n.name.is_empty()) {
                m.name = n.name.clone();
            }
            (m, true)
        }
    };
    m.check(e)
        .with_context(|| format!("{} can't be used safely", m.name))?;
    // Accepted before the copy began, under the name known then.
    if m.refusals_removed() && !removed {
        crate::accept::needed(app, &m.repo).map_err(|f| anyhow::anyhow!(f.1))?;
    } else if m.refusals_removed() && m.repo != accept_as {
        crate::accept::carry(app, &accept_as, &m.repo).map_err(|f| anyhow::anyhow!(f.1))?;
    }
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
        let (url, token) = crate::jobs::source_of(app, &m, f, token.as_deref());
        as_owner(owner, || {
            fetch(&agent, &url, token, f, &stage.join(&f.path), job.watch)
        })
        .with_context(|| f.path.clone())?;
    }
    let dir = folder_in(&app.env.models, e, &m);
    ensure!(
        !crate::jobs::anothers(app, &dir, &m.repo),
        "Another model is kept under the name of {}. Delete that one first",
        m.name
    );
    if dir.exists() {
        // Left by a download that didn't finish.
        crate::drives::delete(app, &dir)?;
    }
    halos::drives::forget_missing(&dir)?;
    let parent = dir.parent().context("no folder")?;
    as_owner(owner, || {
        fs::create_dir_all(parent)?;
        // Whatever else is there, such as from an earlier try, isn't part of it.
        keep_only(&stage, &stage, &m)
    })?;
    if added {
        add_model(app, e, &m)?;
    }
    as_owner(owner, || {
        fs::write(marker(&stage), &m.revision)?;
        fs::rename(&stage, &dir)
    })?;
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

/// What a share holds: each folder, with the files directly in it and their sizes.
#[derive(Default)]
pub struct Index {
    pub folders: BTreeMap<String, BTreeMap<String, u64>>,
    /// There was more than halOS looks through.
    pub more: bool,
}

pub fn index(m: &Mounted) -> Result<Index> {
    let mut index = Index::default();
    let mut todo = std::collections::VecDeque::from([(String::new(), 0)]);
    while let Some((folder, depth)) = todo.pop_front() {
        let items = match m.list(&folder) {
            Ok(i) => i,
            // The top has to open. A folder inside that doesn't is left out.
            Err(e) if folder.is_empty() => return Err(e),
            Err(_) => continue,
        };
        let mut files = BTreeMap::new();
        for i in items {
            if !i.folder {
                files.insert(i.name, i.size);
            } else if depth < LOOK_DEPTH && index.folders.len() + todo.len() < MOST_FOLDERS {
                todo.push_back((join(&folder, &i.name), depth + 1));
            } else {
                index.more = true;
            }
        }
        index.folders.insert(folder, files);
    }
    Ok(index)
}

pub fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

impl Index {
    /// Whether one folder holds all of these files, with these sizes.
    pub fn holds(&self, files: &[(String, u64)]) -> bool {
        let Some((first, size)) = files.first() else {
            return false;
        };
        let has = |folder: &str, path: &str, size: u64| {
            let path = join(folder, path);
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", &path));
            self.folders.get(dir).and_then(|f| f.get(name)) == Some(&size)
        };
        self.folders.keys().any(|folder| {
            has(folder, first, *size) && files.iter().all(|(p, n)| has(folder, p, *n))
        })
    }

    /// The folders that may be a model. What is inside a package is part of it.
    fn models(&self) -> Vec<&str> {
        let package =
            |f: &BTreeMap<String, u64>| f.contains_key("model.json") || f.contains_key(NOTE);
        let inside_one = |path: &str| {
            let mut at = path;
            while let Some((up, _)) = at.rsplit_once('/') {
                if self.folders.get(up).is_some_and(package) {
                    return true;
                }
                at = up;
            }
            !path.is_empty() && self.folders.get("").is_some_and(package)
        };
        let weights = |n: &String| [".hgn", ".hnpw", ".gguf"].iter().any(|e| n.ends_with(e));
        self.folders
            .iter()
            .filter(|(path, f)| (package(f) || f.keys().any(weights)) && !inside_one(path))
            .map(|(path, _)| path.as_str())
            .collect()
    }
}

/// The models on a share that an engine here can run.
fn on_share(app: &Shared, m: &Arc<Mounted>, index: &Index) -> (Vec<Value>, String) {
    let hub = hub(app);
    let mut note_text = String::new();
    // One entry for each main file. A folder and the one it is in may both show it: the one with
    // more of its files is better, and then the nearer one.
    let mut all: BTreeMap<String, ((usize, usize), Value)> = BTreeMap::new();
    for path in index.models() {
        let t = match tree(m, path) {
            Ok(t) => t,
            Err(e) => {
                note_text = crate::app::sentence(&e);
                continue;
            }
        };
        let found = match find(app, &hub, &t) {
            Ok(f) => f,
            Err(e) => {
                note_text = crate::app::sentence(&e);
                continue;
            }
        };
        let note = note(m, path);
        for c in found {
            let (repo, removed) = warned(None, &t, &c, note.as_ref());
            let main = match &c.what {
                Kind::Files(v, _) if !v.main().is_empty() => join(path, v.main()),
                _ => join(path, &c.name),
            };
            let label = match note.as_ref().filter(|n| !n.name.is_empty()) {
                Some(n) => n.name.clone(),
                None if c.name.contains(' ') || c.name == "model" => title(path),
                None => c.name.clone(),
            };
            let rank = (c.own.len(), path.len());
            if all.get(&main).is_some_and(|(r, _)| *r >= rank) {
                continue;
            }
            let value = json!({
                "path": path, "name": c.name, "label": label, "engine": c.engine.id, "format": c.format,
                "size": c.size(), "missing": c.missing(&hub).unwrap_or(0), "here": c.here(app),
                "npu": matches!(c.what, Kind::Npu(_)), "repo": repo, "refusals_removed": removed,
                "cant_run": match &c.what {
                    Kind::Files(v, _) => hub.cant_run(&c.engine, &t, v),
                    Kind::Npu(_) => None,
                },
            });
            all.insert(main, (rank, value));
        }
    }
    let mut list: Vec<Value> = all.into_values().map(|x| x.1).collect();
    list.sort_by_key(|m| m["label"].as_str().unwrap_or_default().to_lowercase());
    (list, note_text)
}

/// Both sides of the SMB/NFS page: the models on the share, and which of this machine's are there.
pub async fn models(State(app): State<Shared>, _: Admin, UrlPath(id): UrlPath<String>) -> Json_ {
    blocking(move || {
        let share = shares::find(&app, &id)?;
        // Looked at afresh: the other machine may have changed, and so may halOS have.
        app.shares.close(&id);
        let m = shares::reading(&app, &id).map_err(bad)?;
        let index = index(&m).map_err(bad)?;
        let (models, note) = on_share(&app, &m, &index);
        let mut present = BTreeSet::new();
        for (_, model, dir) in sends::local(&app) {
            let files: Option<Vec<(String, u64)>> = model
                .files
                .iter()
                .map(|f| Some((f.path.clone(), fs::metadata(dir.join(&f.path)).ok()?.len())))
                .collect();
            if files.is_some_and(|f| index.holds(&f)) {
                present.insert(model.id);
            }
        }
        Ok(Json(json!({
            "write": share.write, "free": m.free().ok(), "models": models, "present": present,
            "note": note, "more": index.more,
        })))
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
        let note = note(&from, &w.path);
        let (repo, removed) = warned(Some(&hub(&app)), &t, c, note.as_ref());
        if removed {
            crate::accept::needed(&app, &repo)?;
        }
        let title = match note.filter(|n| !n.name.is_empty()) {
            Some(n) => n.name,
            None if w.name.contains(' ') || w.name == "model" => title(&w.path),
            None => w.name.clone(),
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
        let size = data.len() as u64;
        // A file that isn't the size that was listed is left alone.
        let all = Until(0.into(), i64::MAX);
        assert!(copy(from.open("model").unwrap(), &to, size - 1, &all).is_err());
        assert!(!to.exists() && !part.exists());
        assert!(copy(from.open("model").unwrap(), &to, size, &Until(0.into(), 1)).is_err());
        assert_eq!(fs::metadata(&part).unwrap().len(), 1 << 20);
        for _ in 0..2 {
            let all = Until(0.into(), i64::MAX);
            let hash = copy(from.open("model").unwrap(), &to, size, &all).unwrap();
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
