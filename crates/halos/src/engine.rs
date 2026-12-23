//! Engine files: everything halOS needs to know to run an engine, as data.
//!
//! A new engine is a new JSON file. Nothing in this program names an engine.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Engine {
    pub id: String,
    pub name: String,
    pub about: String,
    pub version: String,
    /// Always by digest, so every machine runs the same container.
    pub image: String,
    #[serde(default)]
    pub licence_url: String,
    #[serde(default)]
    pub docs_url: String,
    /// What changed in this version, for people to read.
    #[serde(default)]
    pub notes_url: String,
    /// The port the engine's API answers on, inside the container and on the machine.
    pub port: u16,
    pub health: Health,
    /// The variable that makes the engine ask for an API key. Without one, halOS keeps the engine
    /// on this machine only.
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub devices: Vec<String>,
    #[serde(default)]
    pub host_ipc: bool,
    #[serde(default)]
    pub unlimited_memlock: bool,
    /// Folders the engine may write to. They are emptied when it stops; the rest is read-only.
    #[serde(default)]
    pub writable: Vec<String>,
    /// Arguments after the image name. Empty: the image's own command.
    #[serde(default)]
    pub command: Vec<String>,
    /// Fixed variables users can't change.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub settings: Vec<Setting>,
    #[serde(default)]
    pub model_required: bool,
    #[serde(default)]
    pub models: Vec<Model>,
    /// Small models that can run on the NPU while the main model runs on the GPU. Picking one or
    /// more is what turns the NPU on.
    #[serde(default)]
    pub npu: Option<Npu>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Npu {
    pub about: String,
    pub devices: Vec<String>,
    /// The variable that takes the picked models, with commas between them.
    pub models_env: String,
    /// The picked ones for somebody who only wants it to work.
    #[serde(default)]
    pub suggested: Vec<String>,
    /// Strix Halo can hang when the GPU and the NPU work together while this clock changes.
    #[serde(default)]
    pub hold_fabric_clock: bool,
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Health {
    pub path: String,
    pub timeout_s: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Int,
    Number,
    Bool,
    Choice,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub env: String,
    pub label: String,
    pub help: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub choices: Vec<String>,
    /// What the engine does when the setting is left alone, in words.
    #[serde(default)]
    pub default: Option<String>,
    /// For a switch: the value that turns it off. Without one, off leaves the variable unset.
    #[serde(default)]
    pub off_value: Option<String>,
    #[serde(default)]
    pub advanced: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub about: String,
    pub min_memory_gib: u64,
    pub download_gib: u64,
    /// The Hugging Face repository, at one commit.
    pub repo: String,
    pub revision: String,
    /// `{dir}` becomes the model's folder inside the container.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Better starting settings for machines with less memory.
    #[serde(default)]
    pub memory_defaults: Vec<MemoryDefaults>,
    /// Other models whose files this one uses too. Only for NPU models.
    #[serde(default)]
    pub needs: Vec<String>,
    pub files: Vec<ModelFile>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryDefaults {
    pub max_memory_gib: u64,
    pub settings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelFile {
    pub path: String,
    pub sha256: String,
}

fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
}

fn is_env_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_uppercase())
        && s.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn is_repo_part(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// One line of printable text: safe in a unit file and in an environment file.
fn is_line(s: &str) -> bool {
    !s.chars().any(char::is_control)
}

fn is_device(s: &str) -> bool {
    s.starts_with("/dev/")
        && !s.contains("..")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/_-".contains(c))
}

/// Text systemd and Podman read as it stands, with nothing to escape.
fn is_plain_word(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_graphic() && !"\"'\\$%".contains(c))
}

impl Engine {
    pub fn parse(text: &str) -> Result<Engine> {
        let engine: Engine = serde_json::from_str(text)?;
        engine.check()?;
        Ok(engine)
    }

    fn check(&self) -> Result<()> {
        ensure!(is_name(&self.id), "bad engine id {:?}", self.id);
        ensure!(
            is_line(&self.name) && is_line(&self.version),
            "the name and version must be one line"
        );
        let (repo, digest) = self
            .image
            .split_once("@sha256:")
            .context("the image must be named by digest (@sha256:...)")?;
        ensure!(is_hex(digest, 64), "bad image digest");
        ensure!(
            repo.split_once('/').is_some_and(|(host, path)| {
                host.contains('.')
                    && !path.is_empty()
                    && repo
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "./_-:".contains(c))
            }),
            "the image must name its registry"
        );
        ensure!(
            self.port >= 1024,
            "port {} is reserved for the system",
            self.port
        );
        ensure!(
            self.health.path.starts_with('/')
                && self.health.path.chars().all(|c| c.is_ascii_graphic()),
            "bad health path"
        );
        for d in &self.devices {
            ensure!(is_device(d), "bad device {d:?}");
        }
        ensure!(
            self.command.iter().all(|a| is_plain_word(a)),
            "command arguments can't have spaces, quotes, $, % or \\"
        );
        for w in &self.writable {
            ensure!(
                w.len() > 1
                    && w.starts_with('/')
                    && !w.contains("..")
                    && is_plain_word(w)
                    && !w.contains(':'),
                "bad folder {w:?}"
            );
        }
        for (k, v) in &self.env {
            ensure!(is_env_name(k) && is_line(v), "bad variable {k:?}");
        }
        if let Some(k) = &self.api_key_env {
            ensure!(is_env_name(k), "bad API key variable");
        }

        let mut seen = BTreeSet::new();
        for s in &self.settings {
            ensure!(is_env_name(&s.env), "bad setting {:?}", s.env);
            ensure!(seen.insert(&s.env), "setting {} is there twice", s.env);
            ensure!(
                !self.env.contains_key(&s.env) && self.api_key_env.as_ref() != Some(&s.env),
                "setting {} is fixed by the engine file",
                s.env
            );
            ensure!(
                (s.kind == Kind::Choice) != s.choices.is_empty(),
                "setting {}: only a choice has choices",
                s.env
            );
            ensure!(
                s.choices.iter().chain(&s.off_value).all(|c| is_line(c)),
                "setting {}: values must be one line",
                s.env
            );
        }

        if let Some(npu) = &self.npu {
            ensure!(
                is_env_name(&npu.models_env) && !self.env.contains_key(&npu.models_env),
                "bad NPU variable"
            );
            ensure!(npu.devices.iter().all(|d| is_device(d)), "bad NPU device");
            for id in npu
                .suggested
                .iter()
                .chain(npu.models.iter().flat_map(|m| &m.needs))
            {
                self.npu_model(id)?;
            }
        }

        let mut ids = BTreeSet::new();
        for m in self.all_models() {
            m.check(self).with_context(|| format!("model {:?}", m.id))?;
            ensure!(ids.insert(&m.id), "model {} is there twice", m.id);
        }
        ensure!(
            !self.model_required || !self.models.is_empty(),
            "a model is required but none is listed"
        );
        Ok(())
    }

    pub fn setting(&self, env: &str) -> Result<&Setting> {
        self.settings
            .iter()
            .find(|s| s.env == env)
            .with_context(|| format!("{} has no setting {env}", self.name))
    }

    pub fn all_models(&self) -> impl Iterator<Item = &Model> {
        self.models
            .iter()
            .chain(self.npu.iter().flat_map(|n| &n.models))
    }

    pub fn npu_model(&self, id: &str) -> Result<&Model> {
        self.npu
            .iter()
            .flat_map(|n| &n.models)
            .find(|m| m.id == id)
            .with_context(|| format!("{} has no NPU model {id}", self.name))
    }

    pub fn any_model(&self, id: &str) -> Result<&Model> {
        self.model(id)
            .or_else(|e| self.npu_model(id).map_err(|_| e))
    }

    pub fn is_npu_model(&self, id: &str) -> bool {
        self.npu_model(id).is_ok()
    }

    /// The picked NPU models and the ones whose files they use.
    pub fn npu_files_for(&self, picked: &[String]) -> Result<Vec<&Model>> {
        let mut all: Vec<&Model> = Vec::new();
        for id in picked {
            let m = self.npu_model(id)?;
            for n in std::iter::once(m.id.as_str()).chain(m.needs.iter().map(String::as_str)) {
                if !all.iter().any(|x| x.id == n) {
                    all.push(self.npu_model(n)?);
                }
            }
        }
        Ok(all)
    }

    pub fn model(&self, id: &str) -> Result<&Model> {
        self.models
            .iter()
            .find(|m| m.id == id)
            .with_context(|| format!("{} has no model {id}", self.name))
    }
}

impl Model {
    fn check(&self, engine: &Engine) -> Result<()> {
        ensure!(is_name(&self.id), "bad id");
        ensure!(
            self.repo
                .split_once('/')
                .is_some_and(|(a, b)| is_repo_part(a) && is_repo_part(b)),
            "bad repository"
        );
        ensure!(is_hex(&self.revision, 40), "the revision must be a commit");
        ensure!(!self.files.is_empty(), "no files");
        for (k, v) in &self.env {
            ensure!(
                is_env_name(k) && is_line(v) && !engine.env.contains_key(k),
                "bad variable {k:?}"
            );
        }
        for d in &self.memory_defaults {
            for (k, v) in &d.settings {
                engine.setting(k)?.check_value(v)?;
            }
        }
        let mut paths = BTreeSet::new();
        for f in &self.files {
            ensure!(
                f.path.split('/').all(is_repo_part),
                "bad file name {:?}",
                f.path
            );
            ensure!(is_hex(&f.sha256, 64), "{}: bad sha256", f.path);
            ensure!(paths.insert(&f.path), "{} is there twice", f.path);
        }
        Ok(())
    }

    /// The starting settings for this much memory, before the user changes anything.
    pub fn defaults_for(&self, memory_gib: u64) -> BTreeMap<String, String> {
        self.memory_defaults
            .iter()
            .filter(|d| memory_gib <= d.max_memory_gib)
            .min_by_key(|d| d.max_memory_gib)
            .map(|d| d.settings.clone())
            .unwrap_or_default()
    }
}

impl Setting {
    pub fn check_value(&self, value: &str) -> Result<()> {
        let range = |n: f64| -> Result<()> {
            if self.min.is_some_and(|m| n < m) || self.max.is_some_and(|m| n > m) {
                bail!(
                    "{} must be from {} to {}",
                    self.label,
                    self.min.map_or("any".into(), |m| m.to_string()),
                    self.max.map_or("any".into(), |m| m.to_string())
                );
            }
            Ok(())
        };
        match self.kind {
            Kind::Int => {
                let n: i64 = value
                    .parse()
                    .with_context(|| format!("{} must be a whole number", self.label))?;
                range(n as f64)
            }
            Kind::Number => {
                let n: f64 = value
                    .parse()
                    .with_context(|| format!("{} must be a number", self.label))?;
                ensure!(n.is_finite(), "{} must be a number", self.label);
                range(n)
            }
            Kind::Bool => {
                ensure!(
                    matches!(value, "on" | "off"),
                    "{} must be on or off",
                    self.label
                );
                Ok(())
            }
            Kind::Choice => {
                ensure!(
                    self.choices.iter().any(|c| c == value),
                    "{} must be one of: {}",
                    self.label,
                    self.choices.join(", ")
                );
                Ok(())
            }
        }
    }

    /// What the engine is given for this value, or nothing when the variable stays unset.
    pub fn env_value(&self, value: &str) -> Option<String> {
        match (self.kind, value) {
            (Kind::Bool, "on") => Some("1".into()),
            (Kind::Bool, _) => self.off_value.clone(),
            _ => Some(value.into()),
        }
    }
}

/// Every engine in these folders. A broken file is reported and skipped, so it can't take the
/// others down. The first file with an id wins.
pub fn load_all(dirs: &[PathBuf]) -> Vec<Engine> {
    let mut engines: Vec<Engine> = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
        {
            let parsed = fs::read_to_string(path)
                .map_err(Into::into)
                .and_then(|t| Engine::parse(&t));
            match parsed {
                Ok(e) if engines.iter().any(|x| x.id == e.id) => {
                    eprintln!(
                        "halos: {}: engine {} is already there",
                        path.display(),
                        e.id
                    )
                }
                Ok(e) => engines.push(e),
                Err(err) => eprintln!("halos: {}: {err:#}", path.display()),
            }
        }
    }
    engines
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn halogen() -> Engine {
        Engine::parse(include_str!("../../../engines/halogen.json")).unwrap()
    }

    fn changed(from: &str, to: &str) -> Result<Engine> {
        let text = include_str!("../../../engines/halogen.json");
        assert!(text.contains(from), "{from} is not in the engine file");
        Engine::parse(&text.replacen(from, to, 1))
    }

    #[test]
    fn halogen_file_is_valid() {
        let e = halogen();
        assert_eq!(e.id, "halogen");
        assert!(e.model_required && e.models.len() == 3);
        // Each checkpoint named in a model's variables is one of its files.
        for m in &e.models {
            for v in m.env.values() {
                let file = v.strip_prefix("{dir}/").unwrap();
                assert!(m.files.iter().any(|f| f.path == file), "{file}");
            }
            assert!(m.files.iter().any(|f| f.path == "tokenizer/tokenizer.json"));
        }
    }

    #[test]
    fn unsafe_files_are_refused() {
        assert!(changed("@sha256:", ":latest-").is_err());
        assert!(changed("\"/dev/kfd\"", "\"/dev/../etc/shadow\"").is_err());
        assert!(changed("\"id\": \"halogen\"", "\"id\": \"../halogen\"").is_err());
        assert!(changed("tokenizer/vocab.json", "../../vocab.json").is_err());
        assert!(changed("\"port\": 8731", "\"port\": 22").is_err());
        assert!(changed("\"about\"", "\"abuot\"").is_err());
        assert!(changed("\"8730\"", "\"8730\\nExecStartPre=/bin/sh\"").is_err());
        assert!(changed("\"env\": \"HALOGEN_CTX\"", "\"env\": \"HALOGEN_PORT\"").is_err());
    }

    #[test]
    fn values_are_checked() {
        let e = halogen();
        let ctx = e.setting("HALOGEN_CTX").unwrap();
        assert!(ctx.check_value("65536").is_ok());
        for bad in ["", "12", "9999999", "1e5", "65536\nX=1"] {
            assert!(ctx.check_value(bad).is_err(), "{bad:?}");
        }
        let temp = e.setting("HALOGEN_TEMPERATURE").unwrap();
        assert!(temp.check_value("0.7").is_ok());
        assert!(temp.check_value("NaN").is_err());
        let images = e.setting("HALOGEN_VISION_TOWER").unwrap();
        assert_eq!(images.env_value("on").as_deref(), Some("1"));
        assert_eq!(images.env_value("off"), None);
        let think = e.setting("HALOGEN_ENABLE_THINKING").unwrap();
        assert_eq!(think.env_value("off").as_deref(), Some("0"));
        assert!(e.setting("LD_PRELOAD").is_err());
    }

    #[test]
    fn small_machines_get_a_shorter_context() {
        let e = halogen();
        let m = e.model("qwen3.8-27b").unwrap();
        assert_eq!(m.defaults_for(61)["HALOGEN_CTX"], "65536");
        assert!(m.defaults_for(125).is_empty());
    }
}
