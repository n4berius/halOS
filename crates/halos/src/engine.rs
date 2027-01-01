//! Engine files: everything halOS needs to know to run an engine, as data.
//!
//! A new engine is a new JSON file. Nothing in this program names an engine.
//!
//! Installed machines read the newest engine files, so one with a field they don't know must still
//! work there. Only the tests are strict, to find misspelled ones.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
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
    /// The engine can run models that make music or sound effects. An engine update turns it on.
    #[serde(default)]
    pub audio: bool,
    /// New and not proven on this hardware: shown with a label, listed last and never suggested.
    #[serde(default)]
    pub experimental: bool,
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
    /// For a program that takes no variables: the value of each of these is added to the command,
    /// after its flag.
    #[serde(default)]
    pub arguments: BTreeMap<String, String>,
    /// Fixed variables users can't change.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// Variables with this prefix can be set by name even when no setting describes them, so a new
    /// engine version's settings work before halOS knows them.
    #[serde(default)]
    pub extra_prefix: Option<String>,
    /// Which settings decide how much memory the engine takes.
    #[serde(default)]
    pub memory: Option<MemorySettings>,
    #[serde(default)]
    pub model_required: bool,
    #[serde(default)]
    pub models: Vec<Model>,
    /// Small models that can run on the NPU while the main model runs on the GPU. Picking one or
    /// more is what turns the NPU on.
    #[serde(default)]
    pub npu: Option<Npu>,
    /// Set for an engine that runs GGUF files, which most models on Hugging Face come as. Other
    /// makers' files can then be downloaded for it.
    #[serde(default)]
    pub gguf: Option<Gguf>,
    /// Set for an engine that takes LoRA adapters.
    #[serde(default)]
    pub adapters: Option<Adapters>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AdapterFormat {
    /// A folder as PEFT writes it, which most adapters on Hugging Face are.
    Peft,
    /// One GGUF file.
    Gguf,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct Adapters {
    pub format: AdapterFormat,
    /// How many can be on for a model at once.
    pub most: usize,
    /// Only models whose file carries a name that begins like this take them. Empty: any model.
    #[serde(default)]
    pub checkpoint: String,
    /// What an adapter has to say it was trained on. Empty: its tensors are compared instead.
    #[serde(default)]
    pub base: Vec<String>,
    /// The flag that names the files, for an engine that takes them on its command line.
    #[serde(default)]
    pub flag: Option<String>,
    /// Written after each file there, so that a request which names no adapter gets none.
    #[serde(default)]
    pub off: String,
    /// Variables the engine can't start with beside adapters, as NAME or NAME=value.
    #[serde(default)]
    pub not_with: Vec<String>,
    /// Set where the engine also takes PEFT folders on Loom packages, which have rules of their own.
    #[serde(default)]
    pub loom: Option<LoomAdapters>,
    /// Set in what `adapters::rules` returns for a Loom package: the highest rank it takes.
    #[serde(skip)]
    pub package_rank: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct LoomAdapters {
    pub rank: u64,
    #[serde(default)]
    pub not_with: Vec<String>,
}

/// The variables that take a GGUF model.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct Gguf {
    /// The file with the model, or the first of its parts.
    pub model: String,
    /// The file that lets it read images.
    pub images: String,
    /// What apps send as "model".
    pub name: String,
    /// The model types this version can load, as a GGUF file names its own. Empty: nobody says.
    #[serde(default)]
    pub architectures: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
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

/// The names of the settings that decide how much memory the engine takes.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct MemorySettings {
    pub context: String,
    pub pool: String,
    pub slots: String,
    /// Each request at once keeps memory for a whole conversation of its own, and there is no
    /// setting for what is kept ready: `pool` then names no setting.
    #[serde(default)]
    pub per_slot: bool,
    #[serde(default)]
    pub compact: Option<String>,
    #[serde(default)]
    pub batch: Option<String>,
    /// Without one, a model reads images when it is tagged so.
    #[serde(default)]
    pub images: Option<String>,
    #[serde(default)]
    pub reserve: Option<String>,
    /// The factor that takes a model past the context it was trained for (YaRN).
    #[serde(default)]
    pub stretch: Option<String>,
    /// For an engine that takes the memory for conversations in bytes and not in tokens: the
    /// variable for that. halOS works it out from `pool` and what the model takes for each token.
    #[serde(default)]
    pub pool_bytes: Option<String>,
}

/// How long one conversation can get, in tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    /// What the model was trained for.
    pub native: u64,
    /// With YaRN, for models whose maker says they can take it.
    pub most: u64,
}

impl Default for Reach {
    fn default() -> Reach {
        Reach {
            native: 262144,
            most: 262144,
        }
    }
}

impl Reach {
    /// The factor for this context, or none while the model doesn't need it.
    pub fn stretch(&self, context: u64) -> Option<u64> {
        (context > self.native).then(|| context.div_ceil(self.native).next_power_of_two())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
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
    Text,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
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
    /// For people: what each choice means, in the same order.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Common values to offer for a number, with what each means.
    #[serde(default)]
    pub presets: Vec<Preset>,
    /// The heading it stands under.
    #[serde(default)]
    pub group: String,
    /// What the engine does when the setting is left alone, in words.
    #[serde(default)]
    pub default: Option<String>,
    /// For a switch: the value that turns it off. Without one, off leaves the variable unset.
    #[serde(default)]
    pub off_value: Option<String>,
    /// For a switch: the value that turns it on, where that isn't "1".
    #[serde(default)]
    pub on_value: Option<String>,
    /// Other variables that get the same value.
    #[serde(default)]
    pub also: Vec<String>,
    /// halOS sends this value while the setting is left alone, where the engine's own choice
    /// wouldn't do.
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub advanced: bool,
    /// Only for models of this kind.
    #[serde(default)]
    pub only: Option<Format>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct Preset {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// The engine's own format.
    #[default]
    Native,
    /// A compiled Loom package.
    Loom,
}

/// What a model takes, to tell whether it fits before anybody downloads it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct ModelMemory {
    pub weights_gib: f64,
    /// Bytes for each token the engine keeps ready, and with compact memory.
    pub position_bytes: f64,
    pub position_bytes_compact: f64,
    pub work_gib: f64,
    /// Working memory with a prompt batch of 16,384 or less.
    pub work_small_gib: f64,
    /// What should stay free for the system and the model's own file cache.
    pub reserve_gib: f64,
    pub slots: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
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
    #[serde(default)]
    pub format: Format,
    #[serde(default)]
    pub memory: Option<ModelMemory>,
    /// "100 tokens a second", as its maker published it.
    #[serde(default)]
    pub speed: String,
    /// Not kept with a model the user added: it follows from the engine's own model of its family,
    /// and an earlier halOS doesn't know the field.
    #[serde(default, skip_serializing)]
    pub reach: Option<Reach>,
    /// Short facts to show beside it.
    #[serde(default)]
    pub tags: Vec<String>,
    pub files: Vec<ModelFile>,
    /// Another engine's model, which this one can run from the same folder. See `share_loom`.
    #[serde(skip)]
    pub borrowed: bool,
}

/// The tag of a model that takes pictures.
pub const READS_IMAGES: &str = "Reads images";

/// The tags of the models that make audio instead of text.
pub const MUSIC: &str = "Music";
pub const SOUND_EFFECTS: &str = "Sound effects";

/// The tag of the models that make 3D models out of pictures, instead of text.
pub const MESH: &str = "3D models";

/// The tags of the models that read text aloud, and of those that write down what is said.
pub const SPEECH: &str = "Read aloud";
pub const TRANSCRIPTION: &str = "Transcription";

/// The tags of the models that make pictures, and of those that also change a picture one gives them.
pub const PICTURES: &str = "Pictures";
pub const CHANGES_PICTURES: &str = "Changes pictures";

/// The tag of a model that was changed so that it no longer refuses.
pub const REFUSALS_REMOVED: &str = "Refusals removed";

/// Whether a name, a tag or a title says so. Makers have many words for it.
pub fn refusals_removed(text: &str) -> bool {
    let text: String = text
        .to_lowercase()
        .chars()
        .map(|c| if " _.".contains(c) { '-' } else { c })
        .collect();
    [
        "abliterat",
        "ablated",
        "heretic",
        "uncensor",
        "un-censor",
        "decensor",
        "de-censor",
        "censorship-removed",
        "derestrict",
        "unrestricted",
        "unfiltered",
        "unaligned",
        "de-aligned",
        "refusals-removed",
        "refusal-removed",
        "no-refusal",
        "norefus",
        "zero-refusal",
        "derefus",
        "anti-refusal",
        "antirefusal",
        "orthogonalized",
        "jailbroken",
    ]
    .iter()
    .chain(NOT_IN_THE_NAME)
    .any(|w| text.contains(w))
}

/// Models whose maker removed the refusals and says so only in the text about them.
const NOT_IN_THE_NAME: &[&str] = &["ajax-9b"];

/// Gives every engine that runs Loom packages the text models the others have in that form. The
/// files are the same, in the same folder; only the variables that name them differ. What makes
/// music or sounds stays where it is.
pub fn share_loom(engines: &mut [Engine]) {
    let text = |m: &&Model| !m.borrowed && m.format == Format::Loom && m.makes().is_none();
    let shared: Vec<Vec<Model>> = engines
        .iter()
        .map(|to| {
            let Some((folder, preset)) = to.loom_variables() else {
                return Vec::new();
            };
            let mut taken = Vec::new();
            for from in engines.iter().filter(|e| e.id != to.id) {
                let theirs = from.loom_variables().and_then(|v| v.1);
                for m in from.models.iter().filter(text) {
                    if to.any_model(&m.id).is_ok() || taken.iter().any(|t: &Model| t.id == m.id) {
                        continue;
                    }
                    let chosen = theirs.as_ref().and_then(|p| m.env.get(p));
                    let mut env = BTreeMap::from([(folder.clone(), "{dir}".to_owned())]);
                    if let Some(p) = &preset {
                        let chosen = chosen.map_or("chat", String::as_str);
                        env.insert(p.clone(), chosen.to_owned());
                    }
                    taken.push(Model {
                        env,
                        // Both are about the engine it came from.
                        memory_defaults: Vec::new(),
                        speed: String::new(),
                        borrowed: true,
                        ..m.clone()
                    });
                }
            }
            taken
        })
        .collect();
    for (e, models) in engines.iter_mut().zip(shared) {
        e.models.extend(models);
    }
}

impl Model {
    /// What it makes, when that isn't text.
    pub fn makes(&self) -> Option<&'static str> {
        let tag = |t: &&str| self.format == Format::Loom && self.tags.iter().any(|x| x == t);
        [MUSIC, SOUND_EFFECTS, SPEECH, TRANSCRIPTION, MESH]
            .into_iter()
            .find(tag)
    }

    /// Whether it makes sound or writes it down: both need an engine that serves audio.
    pub fn makes_audio(&self) -> bool {
        matches!(
            self.makes(),
            Some(MUSIC | SOUND_EFFECTS | SPEECH | TRANSCRIPTION)
        )
    }

    pub fn makes_mesh(&self) -> bool {
        self.makes() == Some(MESH)
    }

    /// Whether it writes text: what can chat, and takes the settings about writing.
    pub fn writes(&self) -> bool {
        self.makes().is_none()
    }

    pub fn refusals_removed(&self) -> bool {
        self.tags.iter().any(|t| t == REFUSALS_REMOVED)
            || [&self.name, &self.repo, &self.id]
                .into_iter()
                .chain(self.files.iter().map(|f| &f.path))
                .any(|t| refusals_removed(t))
    }

    /// The tag for it, and the name as its maker wrote it: up to 0.0.4 halOS added to that.
    fn label(&mut self) {
        if self.refusals_removed() && !self.tags.iter().any(|t| t == REFUSALS_REMOVED) {
            self.tags.push(REFUSALS_REMOVED.into());
        }
        if let Some(name) = self.name.strip_suffix(" (refusals removed)") {
            self.name = name.to_owned();
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct MemoryDefaults {
    pub max_memory_gib: u64,
    pub settings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct ModelFile {
    pub path: String,
    pub sha256: String,
    /// Where it comes from when that isn't the model's own repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Source>,
    /// The source isn't the file itself: it is made from it this way, on this machine. Then
    /// `sha256` is the source's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub convert: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct Source {
    pub repo: String,
    pub revision: String,
    pub path: String,
    /// On GitHub instead of Hugging Face.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub github: bool,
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
pub(crate) fn is_plain_word(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_graphic() && !"\"'\\$%".contains(c))
}

impl Engine {
    /// Where problems with the engine itself are reported: the issues of the project its docs are
    /// in. Empty when that isn't on GitHub. Worked out here, so engine files need no field for it.
    pub fn issues_url(&self) -> String {
        let mut parts = self
            .docs_url
            .strip_prefix("https://github.com/")
            .unwrap_or_default()
            .split('/');
        match (parts.next(), parts.next()) {
            (Some(owner), Some(repo)) if !owner.is_empty() && !repo.is_empty() => {
                format!("https://github.com/{owner}/{repo}/issues")
            }
            _ => String::new(),
        }
    }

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
        for (k, v) in &self.arguments {
            ensure!(
                is_env_name(k) && v.starts_with("--") && is_plain_word(v),
                "bad argument {k:?}"
            );
        }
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
                s.choices
                    .iter()
                    .chain(&s.off_value)
                    .chain(&s.on_value)
                    .all(|c| is_line(c)),
                "setting {}: values must be one line",
                s.env
            );
            for a in &s.also {
                ensure!(
                    is_env_name(a)
                        && !self.env.contains_key(a)
                        && self.api_key_env.as_ref() != Some(a),
                    "setting {}: bad other variable {a:?}",
                    s.env
                );
            }
            if let Some(v) = &s.start {
                s.check_value(v)?;
            }
        }
        if let Some(v) = self.memory.as_ref().and_then(|m| m.pool_bytes.as_ref()) {
            ensure!(
                is_env_name(v) && !self.env.contains_key(v) && !seen.contains(v),
                "bad memory variable {v:?}"
            );
        }
        if let Some(g) = &self.gguf {
            for v in [&g.model, &g.images, &g.name] {
                ensure!(
                    is_env_name(v) && !self.env.contains_key(v),
                    "bad model variable {v:?}"
                );
            }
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
            !self.model_required || !self.models.is_empty() || self.gguf.is_some(),
            "a model is required but none is listed"
        );
        Ok(())
    }

    /// Why this version can't load a GGUF model of this type, when it can't. None also where the
    /// engine file doesn't list the types.
    pub fn cant_run(&self, architecture: &str) -> Option<String> {
        let known = &self.gguf.as_ref()?.architectures;
        (!known.is_empty() && !known.iter().any(|a| a == architecture)).then(|| {
            format!(
                "{} {} can't run this model yet: it is of the type \"{architecture}\". A newer version may.",
                self.name, self.version
            )
        })
    }

    /// The engine with models the user added. One that doesn't pass the same checks, or has a name
    /// that is taken, is left out.
    pub fn with_models(mut self, added: Vec<Model>) -> Engine {
        for mut m in added {
            m.label();
            if self.any_model(&m.id).is_ok() {
                continue;
            }
            // Files of one family take the same memory for each token.
            let bytes = |m: &Model| m.memory.as_ref().map(|x| x.position_bytes.to_bits());
            let mut own = self.models.iter();
            m.reach = own
                .find(|o| {
                    m.format == Format::Native && o.format == m.format && bytes(o) == bytes(&m)
                })
                .and_then(|o| o.reach);
            match m.check(&self) {
                Ok(()) => self.models.push(m),
                Err(e) => eprintln!("halos: model {:?}: {e:#}", m.id),
            }
        }
        self
    }

    /// A variable no setting describes, set by name.
    pub fn check_extra(&self, name: &str, value: &str) -> Result<()> {
        let prefix = self.extra_prefix.as_deref();
        ensure!(
            is_env_name(name) && prefix.is_some_and(|p| name.starts_with(p)),
            "{name} isn't a variable of {}",
            self.name
        );
        let fixed = self.env.contains_key(name)
            || self.api_key_env.as_deref() == Some(name)
            || self
                .settings
                .iter()
                .any(|s| s.also.iter().any(|a| a == name))
            || self
                .gguf
                .as_ref()
                .is_some_and(|g| [&g.model, &g.images, &g.name].iter().any(|v| *v == name))
            || self.npu.as_ref().is_some_and(|n| n.models_env == name)
            || self.models.iter().any(|m| m.env.contains_key(name));
        ensure!(!fixed, "{name} is set by halOS and can't be changed here");
        ensure!(is_line(value), "{name} must be one line");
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

    /// Whether the NPU is there for this engine's small models. It isn't while the IOMMU is off.
    pub fn npu_reachable(&self) -> bool {
        self.npu
            .as_ref()
            .is_some_and(|n| n.devices.iter().all(|d| std::path::Path::new(d).exists()))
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

    /// The variable that names a model's main file, and the file.
    pub fn checkpoint(&self, m: &Model) -> Option<(String, String)> {
        let file = |k: &str, v: &str| {
            let f = v.strip_prefix("{dir}/")?;
            let has = m.files.iter().any(|x| x.path == f);
            has.then(|| (k.to_owned(), f.to_owned()))
        };
        match &self.gguf {
            // Not the one for images, which is a file too.
            Some(g) => file(&g.model, m.env.get(&g.model)?),
            None => m.env.iter().find_map(|(k, v)| file(k, v)),
        }
    }

    pub fn runs_loom(&self) -> bool {
        self.loom_variables().is_some()
    }

    /// The variables that name a Loom package's folder and its preset, for an engine that runs them.
    fn loom_variables(&self) -> Option<(String, Option<String>)> {
        let is_preset = |v: &str| v.ends_with("LOOM_PRESET");
        let own = self.models.iter().filter(|m| !m.borrowed);
        let packages = own.clone().filter(|m| m.format == Format::Loom);
        // An engine that only runs packages names both in its own models. One with a format of its
        // own has a setting for the preset, and a package the user added to it names none.
        let setting = self.settings.iter().find(|s| is_preset(&s.env));
        let preset = setting.map(|s| s.env.clone()).or_else(|| {
            let mut named = packages.clone().flat_map(|m| m.env.keys());
            named.find(|k| is_preset(k)).cloned()
        });
        let folder = packages
            .clone()
            .find_map(|m| m.env.iter().find(|(_, v)| *v == "{dir}"));
        if let Some((folder, _)) = folder {
            return Some((folder.clone(), preset));
        }
        // It takes a package where it takes a checkpoint.
        setting?;
        let folder = own.clone().find_map(|m| self.checkpoint(m))?.0;
        Some((folder, preset))
    }

    /// The variables that a model added to this engine may set: the ones that halOS writes for one,
    /// and those of the models in the engine's own file.
    pub fn model_variables(&self) -> BTreeSet<String> {
        let small = self.npu.iter().flat_map(|n| &n.models);
        let mut all: BTreeSet<String> = self
            .models
            .iter()
            .chain(small)
            .flat_map(|m| m.env.keys().cloned())
            .collect();
        if let Some(g) = &self.gguf {
            all.extend([g.model.clone(), g.name.clone(), g.images.clone()]);
        }
        if let Some((folder, preset)) = self.loom_variables() {
            all.insert(folder);
            all.extend(preset);
        }
        all
    }

    /// The variable that names the preset of a Loom package, for an engine that runs them.
    pub fn loom_preset_variable(&self) -> Option<String> {
        self.loom_variables()?.1
    }

    pub fn model(&self, id: &str) -> Result<&Model> {
        self.models
            .iter()
            .find(|m| m.id == id)
            .with_context(|| format!("{} has no model {id}", self.name))
    }
}

impl Model {
    /// Also for models that don't come from an engine file: their makers choose file names and
    /// sources, and halOS writes those files as root.
    pub fn check(&self, engine: &Engine) -> Result<()> {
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
            // halOS's own notes beside a file have these names.
            ensure!(
                ![".part", ".source", ".making", ".made-from"]
                    .iter()
                    .any(|own| f.path.ends_with(own)),
                "bad file name {:?}",
                f.path
            );
            ensure!(is_hex(&f.sha256, 64), "{}: bad sha256", f.path);
            if let Some(s) = &f.from {
                ensure!(
                    s.repo
                        .split_once('/')
                        .is_some_and(|(a, b)| is_repo_part(a) && is_repo_part(b))
                        && is_hex(&s.revision, 40)
                        && s.path.split('/').all(is_repo_part),
                    "{}: bad source",
                    f.path
                );
            }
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
            Kind::Text => {
                ensure!(
                    is_line(value) && value.len() <= 200,
                    "{} must be one line",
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
            // A switch for a folder that halOS provides.
            (Kind::Bool, "on") if self.env.ends_with("_DIR") => Some(CACHE.into()),
            (Kind::Bool, "on") => Some(self.on_value.clone().unwrap_or("1".into())),
            (Kind::Bool, _) => self.off_value.clone(),
            _ => Some(value.into()),
        }
    }
}

/// Where an engine finds the folder that outlives it, if a variable of it says so. By its value and
/// not by an entry in the engine file, which an earlier halOS wouldn't read any more.
pub const CACHE: &str = "/cache";

/// Every engine in these folders. A broken file is reported and skipped, so it can't take the
/// others down. The first file with an id wins: added files come before those halOS ships, so that a
/// newer engine doesn't wait for a new halOS. Of the same version and container it is the other way
/// round. The added file then is one that stayed behind, and the shipped one may know more.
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
                Ok(e) => match engines.iter_mut().find(|x| x.id == e.id) {
                    Some(kept) if kept.version == e.version && kept.image == e.image => *kept = e,
                    Some(_) => eprintln!(
                        "halos: {}: engine {} is already there",
                        path.display(),
                        e.id
                    ),
                    None => engines.push(e),
                },
                Err(err) => eprintln!("halos: {}: {err:#}", path.display()),
            }
        }
    }
    // Experimental ones last: where halOS has to pick one by itself, it takes the first.
    engines.sort_by(|a, b| (a.experimental, &a.id).cmp(&(b.experimental, &b.id)));
    engines
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Ajax is not itself without its adapter: llama.cpp is given it at every start.
    #[test]
    fn a_models_own_adapter_is_downloaded_and_given_to_llama_cpp() {
        let llama = Engine::parse(include_str!("../../../engines/llama.json")).unwrap();
        let m = llama.model("ajax-9b-gguf").unwrap();
        let file = m.env["HALOS_OWN_ADAPTER"].strip_prefix("{dir}/").unwrap();
        assert!(m.files.iter().any(|f| f.path == file));
        assert_eq!(llama.arguments["HALOS_OWN_ADAPTER"], "--lora");
        assert!(m.refusals_removed());
        // Said in the file itself: a halOS from before this model reads the tag and not the list.
        assert!(m.tags.iter().any(|t| t == REFUSALS_REMOVED));
    }

    /// llama.cpp doesn't start when it is told to use a draft helper and has none. Copying repeated
    /// text needs no helper.
    #[test]
    fn only_llama_models_with_a_helper_start_with_one() {
        let llama = Engine::parse(include_str!("../../../engines/llama.json")).unwrap();
        for m in &llama.models {
            // Ajax has its helper inside the model's own file.
            let helper = m.env.contains_key("LLAMA_ARG_SPEC_DRAFT_MODEL") || m.id == "ajax-9b-gguf";
            for d in &m.memory_defaults {
                let spec = d.settings.get("LLAMA_ARG_SPEC_TYPE");
                assert!(
                    helper || spec.is_none_or(|s| !s.contains("draft-")),
                    "{}",
                    m.id
                );
            }
        }
    }

    pub fn halogen() -> Engine {
        Engine::parse(include_str!("../../../engines/halogen.json")).unwrap()
    }

    fn changed(from: &str, to: &str) -> Result<Engine> {
        let text = include_str!("../../../engines/halogen.json");
        assert!(text.contains(from), "{from} is not in the engine file");
        Engine::parse(&text.replacen(from, to, 1))
    }

    #[test]
    fn a_loom_package_runs_on_both_engines_from_one_folder() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../engines");
        let mut all = load_all(&[PathBuf::from(dir)]);
        share_loom(&mut all);
        let by = |id: &str| all.iter().find(|e| e.id == id).unwrap();
        let (halogen, loom) = (by("halogen"), by("loom"));
        let port = halogen.model("loom-qwen3-0.6b").unwrap();
        assert!(port.borrowed && !loom.model("loom-qwen3-0.6b").unwrap().borrowed);
        let env = |name: &str| port.env.get(name).map(String::as_str);
        assert_eq!(env("HALOGEN_CHECKPOINT"), Some("{dir}"));
        assert_eq!(env("HALOGEN_LOOM_PRESET"), Some("chat"));
        assert_eq!(port.env.len(), 2);
        // Halogen's own format stays where it is, and so does every engine that runs no packages.
        assert!(loom.models.iter().all(|m| m.format == Format::Loom));
        assert!(!by("llama").models.iter().any(|m| m.borrowed));

        // A package the user added to Halogen is Loom's too.
        let mut theirs = port.clone();
        theirs.id = "loom-mine".into();
        theirs.borrowed = false;
        let mut all = load_all(&[PathBuf::from(dir)]);
        let i = all.iter().position(|e| e.id == "halogen").unwrap();
        let e = all.remove(i).with_models(vec![theirs]);
        all.push(e);
        share_loom(&mut all);
        let loom = all.iter().find(|e| e.id == "loom").unwrap();
        let mine = loom.model("loom-mine").unwrap();
        assert!(mine.borrowed);
        assert_eq!(
            mine.env.get("LOOM_MODEL").map(String::as_str),
            Some("{dir}")
        );
    }

    /// A package from the catalog names only its folder, and its preset is a starting setting. Once
    /// one was added, halOS gave the borrowed packages no preset at all, and Loom refuses to choose.
    #[test]
    fn a_package_the_user_added_takes_no_preset_from_the_others() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../engines");
        let mut all = load_all(&[PathBuf::from(dir)]);
        let i = all.iter().position(|e| e.id == "halogen").unwrap();
        let halogen = all.remove(i);
        let mut catalog = all
            .iter()
            .find(|e| e.id == "loom")
            .unwrap()
            .model("loom-nemochonk-95b")
            .unwrap()
            .clone();
        catalog.id = "loom-from-the-catalog".into();
        catalog.env = BTreeMap::from([("HALOGEN_CHECKPOINT".into(), "{dir}".into())]);
        all.push(halogen.with_models(vec![catalog]));
        share_loom(&mut all);
        let halogen = all.iter().find(|e| e.id == "halogen").unwrap();
        let port = halogen.model("loom-qwen3-0.6b").unwrap();
        assert!(port.borrowed);
        assert_eq!(
            port.env.get("HALOGEN_LOOM_PRESET").map(String::as_str),
            Some("chat")
        );
    }

    #[test]
    fn every_older_version_is_where_its_file_says() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../engines/versions");
        let mut seen = 0;
        for engine in fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|d| d.path().is_dir())
        {
            for file in fs::read_dir(engine.path())
                .unwrap()
                .flatten()
                .map(|f| f.path())
            {
                if file.extension().is_some_and(|e| e == "json") {
                    let e = Engine::parse(&fs::read_to_string(&file).unwrap()).unwrap();
                    assert_eq!(engine.file_name(), e.id.as_str(), "{}", file.display());
                    assert_eq!(file.file_stem().unwrap(), e.version.as_str());
                    seen += 1;
                }
            }
        }
        assert!(seen > 0);
    }

    #[test]
    fn every_engine_file_is_right() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../engines");
        // Each has its approval beside it, which is no engine file.
        let files = fs::read_dir(dir).unwrap().map(|f| f.unwrap().path());
        let files: Vec<_> = files
            .filter(|f| f.extension().is_some_and(|e| e == "json"))
            .collect();
        assert!(!files.is_empty());
        for f in files {
            let text = fs::read_to_string(f).unwrap();
            Engine::parse(&text).unwrap();
            let typo = text.replacen("\"about\"", "\"abuot\": \"\", \"about\"", 1);
            assert!(Engine::parse(&typo).is_err());
        }
    }

    #[test]
    fn models_without_refusals_are_told_by_their_names() {
        for yes in [
            "Quat3rnion/NemoChonk-abliterated-Loom",
            "Some Model Uncensored",
            "x/qwen_no_refusals",
            "Heretic v2",
            "base_model:a/b-Decensored",
            // Its name doesn't say so.
            "pewdsiepie/Ajax-9B",
            "mradermacher/Ajax-9B-GGUF",
        ] {
            assert!(refusals_removed(yes), "{yes}");
        }
        for no in [
            "peonist-ai/halogen-qwen3.8-27b-ht4",
            "NemoChonk Nano",
            "Laboratory 7B",
        ] {
            assert!(!refusals_removed(no), "{no}");
        }
        let e = halogen();
        assert!(!e.all_models().any(Model::refusals_removed));
        let mut m = e.models[0].clone();
        m.id = "mine".into();
        m.repo = "a/Some-Abliterated".into();
        m.name = "Some Model (refusals removed)".into();
        let e = e.with_models(vec![m]);
        let m = e.model("mine").unwrap();
        assert_eq!(m.name, "Some Model");
        assert!(m.tags.iter().any(|t| t == REFUSALS_REMOVED));
    }

    #[test]
    fn small_models_need_the_npu_devices() {
        let mut e = halogen();
        e.npu.as_mut().unwrap().devices = vec!["/dev/null".into()];
        assert!(e.npu_reachable());
        e.npu
            .as_mut()
            .unwrap()
            .devices
            .push("/dev/no-such-npu".into());
        assert!(!e.npu_reachable());
    }

    #[test]
    fn halogen_file_is_valid() {
        let e = halogen();
        assert_eq!(e.id, "halogen");
        assert!(e.model_required && e.models.len() == 4);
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

    #[test]
    fn the_shipped_file_wins_over_an_older_one_of_the_same_version() {
        let text = include_str!("../../../engines/halogen.json");
        let mut old: serde_json::Value = serde_json::from_str(text).unwrap();
        old.as_object_mut().unwrap().remove("adapters");
        let top = std::env::temp_dir().join(format!("halos-engines-{}", std::process::id()));
        let paths = [top.join("added"), top.join("shipped")];
        for p in &paths {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(paths[1].join("halogen.json"), text).unwrap();
        fs::write(paths[0].join("halogen.json"), old.to_string()).unwrap();
        let all = load_all(&paths);
        assert_eq!(all.len(), 1);
        assert!(all[0].adapters.is_some());

        // Another version is what the user chose, and stays.
        old["version"] = "0.24.1".into();
        fs::write(paths[0].join("halogen.json"), old.to_string()).unwrap();
        let all = load_all(&paths);
        assert!(all[0].version == "0.24.1" && all[0].adapters.is_none());
        fs::remove_dir_all(top).unwrap();
    }
}
