//! The community's Loom programs, from github.com/peonist-ai/textiles. A program's own files are on
//! GitHub; its weights are on Hugging Face, sometimes in more than one version.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use halos::engine::{
    Engine, Format, MemoryDefaults, Model, ModelFile, ModelMemory, REFUSALS_REMOVED, Source,
    refusals_removed,
};
use halos::system::hex;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::Shared;
use crate::app::lock;
use crate::hub::{Tree, checkpoint_env, is_repo};
use crate::models::hub;
use crate::sounds;

const CATALOG: &str = "peonist-ai/textiles";
const MOST: u64 = 100 << 20;

#[derive(Default)]
pub struct Programs {
    all: Mutex<Vec<Program>>,
    /// The packages that make 3D models, which halOS names itself. See `mesh`.
    mesh: Mutex<Vec<Program>>,
    /// The folders already said to be left out.
    left_out: Mutex<HashSet<String>>,
}

/// One program with one version of its weights.
#[derive(Clone)]
pub struct Program {
    /// As it is listed. Its files get their hashes when somebody downloads it.
    pub model: Model,
    pub size: u64,
    /// Files on GitHub: path in the model's folder.
    pub own: Vec<String>,
    pub folder: String,
    pub commit: String,
}

fn get(url: &str) -> Result<Vec<u8>> {
    let mut r = halos::model::agent().get(url).call()?;
    Ok(r.body_mut().with_config().limit(MOST).read_to_vec()?)
}

fn plain_path(p: &str) -> bool {
    p.split('/').all(|s| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    })
}

/// The files a program needs beside its weights. Tools to make the weights stay behind.
fn belongs(path: &str) -> bool {
    let root = !path.contains('/');
    path.starts_with("program/")
        || path.starts_with("motif/")
        || path.starts_with("tekken/")
        || (root && !path.ends_with(".md") && path != "provenance.json")
        || (root && path.contains("LICENSE"))
}

/// Weight files that the chat preset names: the model's, and those of whatever the package runs
/// beside it, such as a part that reads pictures or a small model that drafts the answer.
fn weights(card: &Value) -> Result<Vec<String>> {
    let preset = &card["presets"]["chat"];
    let (v, s) = (&preset["variant"], &preset["service"]);
    let (Some(v), Some(s)) = (v.as_str(), s.as_str()) else {
        anyhow::bail!("no chat preset");
    };
    let groups = &card["variants"][v]["services"][s]["parameters"];
    ensure!(!groups["model"].is_null(), "no weights");
    let mut out = Vec::new();
    for g in groups.as_object().into_iter().flatten().map(|g| g.1) {
        ensure!(
            g["origin"].is_null() || g["origin"] == "@prepared/",
            "its weights need work before they run"
        );
        for f in g["files"].as_array().context("no weights")? {
            let p = f["path"].as_str().context("no path")?;
            ensure!(plain_path(p), "bad path {p:?}");
            if !out.iter().any(|o| o == p) {
                out.push(p.to_owned());
            }
        }
    }
    ensure!(!out.is_empty(), "no weights");
    Ok(out)
}

/// Reads the catalog again. What was found before stays if that doesn't work.
pub fn look(app: &Shared) -> Result<()> {
    let Some(e) = app
        .engines()
        .into_iter()
        .find(|e| checkpoint_env(e).is_some())
    else {
        return Ok(());
    };
    // On its own: it doesn't need the catalog on GitHub.
    let found = crate::mesh::look(app, &e, &app.programs.mesh_found());
    *lock(&app.programs.mesh) = found;
    let (api, raw) = (&app.env.github_api, &app.env.github_raw);
    let json = |url: &str| -> Result<Value> { Ok(serde_json::from_slice(&get(url)?)?) };
    let head = json(&format!("{api}/repos/{CATALOG}/commits/main"))?;
    let commit = head["sha"].as_str().context("no commit")?;
    ensure!(
        commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit()),
        "bad commit"
    );
    let tree = json(&format!(
        "{api}/repos/{CATALOG}/git/trees/{commit}?recursive=1"
    ))?;
    let files: BTreeMap<&str, u64> = tree["tree"]
        .as_array()
        .context("no files")?
        .iter()
        .filter(|f| f["type"] == "blob" && f["mode"] != "120000")
        .filter_map(|f| Some((f["path"].as_str()?, f["size"].as_u64()?)))
        .collect();
    let mut all = Vec::new();
    for path in files.keys() {
        let Some(folder) = path
            .strip_suffix("/model.json")
            .filter(|f| f.starts_with("programs/") && f.split('/').count() == 3 && plain_path(f))
        else {
            continue;
        };
        let found = json(&format!("{raw}/{CATALOG}/{commit}/{path}"))
            .and_then(|card| programs(app, &e, &card, folder, commit, &files));
        match found {
            Ok(p) => all.extend(p),
            Err(err) => eprintln!("halosd: {folder}: {err:#}"),
        }
    }
    let beside = [halos::audio::engine(), halos::images::engine()];
    let mut signed = halos::engine::load_all(&app.env.engine_dirs);
    signed.extend(beside);
    keep_own_folders(&mut all, signed.iter().flat_map(|e| &e.models));
    *lock(&app.programs.all) = all;
    Ok(())
}

/// Drops programs that would use the folder of another model: a program's id names its folder,
/// and the catalog doesn't get to write into the folder of a model that an engine file names.
fn keep_own_folders<'a>(all: &mut Vec<Program>, signed: impl Iterator<Item = &'a Model>) {
    let signed: BTreeMap<&str, &str> = signed.map(|m| (m.id.as_str(), m.repo.as_str())).collect();
    let mut seen = HashSet::new();
    all.retain(|p| {
        let id = p.model.id.as_str();
        signed.get(id).is_none_or(|repo| *repo == p.model.repo) && seen.insert(id.to_owned())
    });
}

fn programs(
    app: &Shared,
    e: &Engine,
    card: &Value,
    folder: &str,
    commit: &str,
    files: &BTreeMap<&str, u64>,
) -> Result<Vec<Program>> {
    // Packages halOS has no way to run are not errors: they aren't offered, and halOS says so once.
    if sounds::is_speech(card) {
        if !sounds::offers(card) {
            return Ok(left_out(app, folder));
        }
        return Ok(vec![speech(app, e, card, folder, commit, files)?]);
    }
    if card["presets"]["chat"].is_null() {
        return Ok(left_out(app, folder));
    }
    let wanted = weights(card)?;
    let prefix = format!("{folder}/");
    let own: Vec<(String, u64)> = files
        .iter()
        .filter_map(|(p, n)| Some((p.strip_prefix(&prefix)?.to_owned(), *n)))
        .filter(|(p, _)| belongs(p) && plain_path(p))
        .collect();
    let author = folder.split('/').nth(1).unwrap_or_default();
    let name = card["model"]["name"]
        .as_str()
        .or(card["model"]["id"].as_str());
    let name = name.context("no name")?;
    let id = card["model"]["id"].as_str().unwrap_or(name);
    let origins = card["origins"].as_object().context("no origins")?;
    let mut out = Vec::new();
    for (key, origin) in origins {
        let Some(rest) = key.strip_prefix("prepared") else {
            continue;
        };
        let version = rest.trim_start_matches('_');
        let (Some(repo), Some(revision)) =
            (origin["repository"].as_str(), origin["revision"].as_str())
        else {
            continue;
        };
        ensure!(is_repo(repo), "bad repository {repo:?}");
        // Not there or not open to everyone: nothing to offer.
        let t = match hub(app).tree(repo, Some(revision)) {
            Ok(t) => t,
            Err(err) => {
                eprintln!("halosd: {folder}: {err:#}");
                continue;
            }
        };
        let size = own.iter().map(|o| o.1).sum::<u64>()
            + wanted
                .iter()
                .map(|w| {
                    let f = t.files.get(w);
                    f.map(|f| f.size)
                        .with_context(|| format!("{repo} has no {w}"))
                })
                .sum::<Result<u64>>()?;
        out.push(Program {
            model: model(e, name, id, author, version, &t, &wanted, size)?,
            size,
            own: own.iter().map(|o| o.0.clone()).collect(),
            folder: folder.into(),
            commit: commit.into(),
        });
    }
    Ok(out)
}

fn left_out(app: &Shared, folder: &str) -> Vec<Program> {
    if lock(&app.programs.left_out).insert(folder.to_owned()) {
        eprintln!("halosd: {folder} isn't offered: this version of halOS can't run it yet.");
    }
    Vec::new()
}

/// A program that makes audio: its weights are the maker's own, converted after the download, or
/// someone's prepared copy of them.
fn speech(
    app: &Shared,
    e: &Engine,
    card: &Value,
    folder: &str,
    commit: &str,
    files: &BTreeMap<&str, u64>,
) -> Result<Program> {
    let prefix = format!("{folder}/");
    let script = get(&format!(
        "{}/{CATALOG}/{commit}/{folder}/prepare_weights.py",
        app.env.github_raw
    ))?;
    let r = sounds::recipe(card, &hex(&Sha256::digest(&script)))?;
    // The script stays behind, like every tool to make weights.
    let own: Vec<(String, u64)> = files
        .iter()
        .filter_map(|(p, n)| Some((p.strip_prefix(&prefix)?.to_owned(), *n)))
        .filter(|(p, _)| belongs(p) && plain_path(p) && !p.ends_with(".py"))
        .filter(|(p, _)| !r.files.iter().any(|f| f.0 == p))
        .collect();
    let hub = hub(app);
    let (repo, revision) = r.prepared.unwrap_or((r.repo, r.revision));
    let t = hub.tree(repo, Some(revision))?;
    let mut size = own.iter().map(|o| o.1).sum::<u64>();
    let mut weights = Vec::new();
    for (path, from, convert) in r.files {
        size += t
            .files
            .get(*from)
            .with_context(|| format!("{repo} has no {from}"))?
            .size;
        weights.push(ModelFile {
            path: (*path).into(),
            sha256: hub.sha256(&t, from)?,
            from: (repo != r.repo || path != from || convert.is_some()).then(|| Source {
                repo: repo.into(),
                revision: revision.into(),
                path: (*from).into(),
                github: false,
            }),
            convert: convert.map(Into::into),
        });
    }
    let name = card["model"]["name"].as_str().context("no name")?;
    let author = folder.split('/').nth(1).unwrap_or_default();
    let mut settings = BTreeMap::new();
    if e.setting("HALOGEN_LOOM_PRESET").is_ok() {
        settings.insert("HALOGEN_LOOM_PRESET".into(), "default".into());
    }
    let slug: String = format!("loom-{}", r.id)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let model = Model {
        borrowed: false,
        id: slug,
        name: name.to_owned(),
        about: r.about.into(),
        min_memory_gib: 0,
        download_gib: size.div_ceil(1 << 30),
        repo: r.repo.into(),
        revision: r.revision.into(),
        env: BTreeMap::from([(
            checkpoint_env(e).context("no Loom here")?,
            "{dir}".to_owned(),
        )]),
        memory_defaults: vec![MemoryDefaults {
            max_memory_gib: 1 << 20,
            settings,
        }],
        needs: vec![],
        format: Format::Loom,
        memory: Some(loom_memory(size as f64 / (1u64 << 30) as f64)),
        speed: String::new(),
        reach: None,
        tags: vec![r.makes.into(), format!("By {author}")],
        files: weights,
    };
    Ok(Program {
        model,
        size,
        own: own.into_iter().map(|o| o.0).collect(),
        folder: folder.into(),
        commit: commit.into(),
    })
}

#[allow(clippy::too_many_arguments)]
fn model(
    e: &Engine,
    name: &str,
    served: &str,
    author: &str,
    version: &str,
    t: &Tree,
    wanted: &[String],
    size: u64,
) -> Result<Model> {
    let drive: u64 = wanted
        .iter()
        .filter(|p| stays_on_drive(p))
        .filter_map(|p| t.files.get(p))
        .map(|f| f.size)
        .sum();
    let gib = (size - drive) as f64 / (1u64 << 30) as f64;
    let removed = refusals_removed(version) || t.refusals_removed || refusals_removed(name);
    let mut slug: String = format!("loom-{served}-{version}")
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(60)
        .collect();
    slug.truncate(slug.trim_end_matches('-').len());
    let name = match (removed, version) {
        // The tag tells it apart, and the name stays its maker's.
        (true, _) | (_, "") => name.to_owned(),
        _ => format!("{name} ({version})"),
    };
    let mut settings = BTreeMap::new();
    if e.setting("HALOGEN_LOOM_PRESET").is_ok() {
        settings.insert("HALOGEN_LOOM_PRESET".into(), "chat".into());
    }
    if removed && e.setting("HALOGEN_MODEL_ID").is_ok() {
        // Apps can tell the versions apart too.
        settings.insert("HALOGEN_MODEL_ID".into(), format!("{served}-{version}"));
    }
    let mut tags = vec![format!("By {author}")];
    if removed {
        tags.push(REFUSALS_REMOVED.into());
    }
    let hash = |path: &String| t.files.get(path).and_then(|f| f.sha256.clone());
    let files = wanted
        .iter()
        .map(|p| {
            Ok(ModelFile {
                path: p.clone(),
                sha256: hash(p).with_context(|| format!("{p} has no published hash"))?,
                from: None,
                convert: None,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Model {
        borrowed: false,
        id: slug,
        name,
        about: format!(
            "A Loom program made by {author}. It brings its own model and is built on this machine \
             at each start. halOS hasn't tested it."
        ),
        min_memory_gib: 0,
        download_gib: size.div_ceil(1 << 30),
        repo: t.repo.clone(),
        revision: t.commit.clone(),
        env: BTreeMap::from([(
            checkpoint_env(e).context("no Loom here")?,
            "{dir}".to_owned(),
        )]),
        memory_defaults: vec![MemoryDefaults {
            max_memory_gib: 1 << 20,
            settings,
        }],
        needs: vec![],
        format: Format::Loom,
        memory: Some(loom_memory(gib)),
        speed: String::new(),
        reach: None,
        tags,
        files,
    })
}

/// A table a package reads off the drive while it runs: Engram tables (DeepSeek-V4.1-Flash,
/// Hy4.1-Flash) and the per-layer embeddings, PLE, of Agnes-3.1-Pro. It is downloaded like the
/// weights and takes no memory. The package card doesn't say which files these are, so halOS goes by
/// the name their maker gives them.
pub fn stays_on_drive(path: &str) -> bool {
    ["parameter/engram_", "parameter/ple_ngram_"]
        .iter()
        .any(|start| path.starts_with(start))
        && path.ends_with(".safetensors")
}

/// A model added by an earlier halOS can have counted such a table as memory. Counts it again, from
/// the files in its folder. It stays as it was while one of them isn't there.
pub fn measure_again(folder: &Path, m: &mut Model) {
    if m.format != Format::Loom || !m.files.iter().any(|f| stays_on_drive(&f.path)) {
        return;
    }
    let size: Option<u64> = m
        .files
        .iter()
        .filter(|f| !stays_on_drive(&f.path))
        .map(|f| fs::metadata(folder.join(&f.path)).ok().map(|d| d.len()))
        .sum();
    if let (Some(size), Some(memory)) = (size, m.memory.as_mut()) {
        memory.weights_gib = loom_memory(size as f64 / (1u64 << 30) as f64).weights_gib;
    }
}

/// A package says how large its weights are, and little else. Ten GiB more is what nemochonk, the
/// first one, was measured to take.
pub fn loom_memory(weights: f64) -> ModelMemory {
    ModelMemory {
        weights_gib: (weights * 10.0).round() / 10.0,
        position_bytes: 0.0,
        position_bytes_compact: 0.0,
        work_gib: 10.0,
        work_small_gib: 10.0,
        reserve_gib: 16.0,
        slots: 4,
    }
}

impl Programs {
    pub fn all(&self) -> Vec<Program> {
        let mut all = lock(&self.all).clone();
        all.extend(self.mesh_found());
        all
    }

    fn mesh_found(&self) -> Vec<Program> {
        lock(&self.mesh).clone()
    }

    pub fn find(&self, id: &str) -> Option<Program> {
        self.all().into_iter().find(|p| p.model.id == id)
    }
}

/// The model with the hash of every file, ready to download.
pub fn ready(app: &Shared, p: &Program) -> Result<Model> {
    if p.model.makes_mesh() {
        return crate::mesh::ready(app, p);
    }
    let mut m = p.model.clone();
    for path in &p.own {
        let there = format!("{}/{path}", p.folder);
        let url = format!("{}/{CATALOG}/{}/{there}", app.env.github_raw, p.commit);
        let data = get(&url).with_context(|| format!("{there} can't be read"))?;
        m.files.push(ModelFile {
            path: path.clone(),
            sha256: hex(&Sha256::digest(&data)),
            from: Some(Source {
                repo: CATALOG.into(),
                revision: p.commit.clone(),
                path: there,
                github: true,
            }),
            convert: None,
        });
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_what_runs_is_downloaded() {
        for yes in [
            "model.json",
            "weights.loom",
            "program/llm.loom",
            "MISTRAL-LICENSE.md",
            "tokenizer.json",
        ] {
            assert!(belongs(yes), "{yes}");
        }
        for no in [
            "README.md",
            "packing/prep.py",
            "variants/a/b.loom",
            "provenance.json",
        ] {
            assert!(!belongs(no), "{no}");
        }
        assert!(!plain_path("../x") && !plain_path("a//b") && plain_path("a/b.c"));
    }

    #[test]
    fn a_program_cant_take_the_folder_of_another_model() {
        let model = |id: &str, repo: &str| -> Model {
            serde_json::from_value(json!({
                "id": id, "name": id, "about": "", "min_memory_gib": 0, "download_gib": 1,
                "repo": repo, "revision": "0".repeat(40), "files": [],
            }))
            .unwrap()
        };
        let program = |id: &str, repo: &str| Program {
            model: model(id, repo),
            size: 0,
            own: vec![],
            folder: "programs/a/b".into(),
            commit: String::new(),
        };
        let signed = [model("loom-one", "a/one"), model("loom-two", "a/two")];
        let mut all = vec![
            program("loom-one", "a/one"),
            program("loom-two", "evil/two"),
            program("loom-new", "a/new"),
            program("loom-new", "evil/new"),
        ];
        keep_own_folders(&mut all, signed.iter());
        let kept: Vec<_> = all.iter().map(|p| (&*p.model.id, &*p.model.repo)).collect();
        assert_eq!(kept, [("loom-one", "a/one"), ("loom-new", "a/new")]);
    }

    #[test]
    fn tables_read_from_the_drive_take_no_memory() {
        assert!(stays_on_drive("parameter/engram_11.safetensors"));
        assert!(stays_on_drive("parameter/ple_ngram_3.safetensors"));
        for no in ["parameter/experts_01_10.safetensors", "program/engram.loom"] {
            assert!(!stays_on_drive(no), "{no}");
        }
    }

    #[test]
    fn a_model_added_earlier_is_counted_again() {
        let dir = std::env::temp_dir().join(format!("halos-drive-{}", std::process::id()));
        fs::create_dir_all(dir.join("parameter")).unwrap();
        let sizes = [
            ("parameter/a", 2u64),
            ("parameter/ple_ngram_0.safetensors", 100),
        ];
        let files = sizes.map(|(path, gib)| {
            let f = fs::File::create(dir.join(path)).unwrap();
            f.set_len(gib << 30).unwrap();
            json!({ "path": path, "sha256": "0".repeat(64) })
        });
        let mut m: Model = serde_json::from_value(json!({ "id": "a", "name": "A", "about": "",
            "min_memory_gib": 0, "download_gib": 102, "repo": "a/b", "revision": "0".repeat(40),
            "format": "loom", "files": files }))
        .unwrap();
        m.memory = Some(loom_memory(102.0));
        measure_again(&dir, &mut m);
        assert_eq!(m.memory.as_ref().unwrap().weights_gib, 2.0);
        fs::remove_file(dir.join("parameter/a")).unwrap();
        m.memory = Some(loom_memory(102.0));
        measure_again(&dir, &mut m);
        assert_eq!(m.memory.unwrap().weights_gib, 102.0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn weights_come_from_the_chat_preset() {
        let mut card = json!({ "presets": { "chat": { "variant": "n", "service": "c" } }, "variants": { "n":
            { "services": { "c": { "parameters": { "model": { "origin": "@prepared/", "files": [{ "path": "parameter/a" }] },
              "vision": { "files": [{ "path": "parameter/v" }] } } } } } } });
        assert_eq!(weights(&card).unwrap(), ["parameter/a", "parameter/v"]);
        card["variants"]["n"]["services"]["c"]["parameters"]["model"]["origin"] =
            json!("@checkpoint/");
        assert!(weights(&card).is_err());
    }
}
