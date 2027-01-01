//! LoRA adapters: small files that change how a model answers without being a model themselves.
//! Which of them an engine takes is in its engine file. They are kept beside the models, and before a
//! start the ones that are on for the model are put where the engine looks for them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::{AdapterFormat, Adapters, Engine, Format, Model};
use crate::{loom, system};

/// The folder beside the models that holds them.
pub const FOLDER: &str = ".adapters";
/// The folder in a model's own folder that Halogen reads at its start.
const BESIDE: &str = "adapters";
/// Marks a folder there that halOS made: a Loom package may bring folders of its own.
const OURS: &str = ".halos";
pub const GGUF_FILE: &str = "adapter.gguf";
pub const PEFT_CONFIG: &str = "adapter_config.json";
pub const PEFT_WEIGHTS: &str = "adapter_model.safetensors";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Adapter {
    /// What apps write after the model's name and a colon. Also its folder.
    pub id: String,
    pub format: AdapterFormat,
    /// The maker's name for it.
    pub name: String,
    /// The Hugging Face repository, or where it was copied from.
    pub repo: String,
    #[serde(default)]
    pub revision: String,
    /// The model it says it was trained on.
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub refusals_removed: bool,
    #[serde(default)]
    pub size: u64,
    /// The models it is on for, with its strength there.
    #[serde(default)]
    pub on: BTreeMap<String, f64>,
}

pub fn dir(models: &Path, id: &str) -> PathBuf {
    models.join(FOLDER).join(id)
}

pub fn files(format: AdapterFormat) -> &'static [&'static str] {
    match format {
        AdapterFormat::Peft => &[PEFT_CONFIG, PEFT_WEIGHTS],
        AdapterFormat::Gguf => &[GGUF_FILE],
    }
}

fn list_file(secure: &Path) -> PathBuf {
    secure.join("adapters.json")
}

pub fn load(secure: &Path) -> Result<Vec<Adapter>> {
    let path = list_file(secure);
    match fs::read_to_string(&path) {
        Ok(t) => serde_json::from_str(&t).with_context(|| format!("{} is damaged", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

pub fn save(secure: &Path, all: &[Adapter]) -> Result<()> {
    system::write_file(&list_file(secure), &serde_json::to_vec_pretty(all)?, 0o600)
}

/// Why a Loom package takes no added adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoRules {
    /// This version of the engine puts none on any Loom package.
    Engine,
    /// It doesn't write text.
    Kind,
    /// It brings its own, and then the engine adds none.
    ItsOwn,
    /// It wasn't built in the way the engine can add to.
    Built,
}

/// What the engine takes for one model. `folder` is the model's: a Loom package's own card says
/// more about it than the engine file can.
pub fn rules(engine: &Engine, model: &Model, folder: &Path) -> Result<Adapters, NoRules> {
    let Some(spec) = &engine.adapters else {
        return Err(NoRules::Engine);
    };
    if model.format != Format::Loom {
        return Ok(spec.clone());
    }
    let package = spec.loom.as_ref().ok_or(NoRules::Engine)?;
    if !model.writes() {
        return Err(NoRules::Kind);
    }
    let card = loom::card(folder).unwrap_or_default();
    let services = card["services"].as_object();
    let own = services.is_some_and(|all| all.values().any(|s| !s["x-adapters"].is_null()));
    if own {
        return Err(NoRules::ItsOwn);
    }
    // The engine adds adapters by editing this program, which Loom's usual packages have.
    if !folder.join("program/llm.loom").is_file() {
        return Err(NoRules::Built);
    }
    let made_from = [
        &card["model"]["id"],
        &card["origins"]["checkpoint"]["repository"],
    ];
    Ok(Adapters {
        base: made_from
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::to_owned)
            .collect(),
        checkpoint: String::new(),
        not_with: package.not_with.clone(),
        loom: None,
        package_rank: Some(package.rank),
        ..spec.clone()
    })
}

/// The ones the engine starts with for a model, in the order it is given them.
pub fn on_for<'a>(all: &'a [Adapter], engine: &Engine, model: Option<&Model>) -> Vec<&'a Adapter> {
    let (Some(spec), Some(model)) = (&engine.adapters, model) else {
        return Vec::new();
    };
    if model.format == Format::Loom && (spec.loom.is_none() || !model.writes()) {
        return Vec::new();
    }
    let mut on: Vec<&Adapter> = all
        .iter()
        .filter(|a| a.format == spec.format && a.on.contains_key(&model.id))
        .collect();
    on.sort_by(|a, b| a.id.cmp(&b.id));
    on.truncate(spec.most);
    on
}

/// The adapters that are on for a model, by id, with their strength.
pub fn strengths(all: &[Adapter], model: &str) -> BTreeMap<String, f64> {
    all.iter()
        .filter_map(|a| Some((a.id.clone(), *a.on.get(model)?)))
        .collect()
}

/// Turns on for a model exactly these adapters, as far as they are still here.
pub fn set_strengths(all: &mut [Adapter], model: &str, on: &BTreeMap<String, f64>) {
    for a in all {
        match on.get(&a.id) {
            Some(strength) => a.on.insert(model.into(), *strength),
            None => a.on.remove(model),
        };
    }
}

/// What an adapter can be called: Halogen's rule, which also suits a folder and an app.
pub fn id_for(repo: &str, taken: &[Adapter]) -> String {
    let last = repo.rsplit(['/', '\\']).next().unwrap_or(repo);
    let mut base: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .skip_while(|c| !c.is_ascii_alphanumeric())
        .take(40)
        .collect();
    if base.is_empty() {
        base = "adapter".into();
    }
    let free = |id: &str| taken.iter().all(|a| a.id != id);
    if free(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| free(id))
        .unwrap_or(base)
}

/// Puts the adapters that are on beside the model, which is what the engine's container sees, and
/// takes the others away. Hard links take no room; across drives they are copies.
pub fn place(
    models: &Path,
    model_dir: &Path,
    engine: &Engine,
    model: &Model,
    on: &[&Adapter],
) -> Result<()> {
    if engine.adapters.is_none() {
        return Ok(());
    }
    // As the account that the models belong to: a link there gets it no further.
    system::as_owner(models, || {
        let beside = model_dir.join(BESIDE);
        let package = model.format == Format::Loom;
        take_away(&beside, package).context("the model's adapters couldn't be changed")?;
        for a in on {
            let to = beside.join(&a.id);
            // The package's own folder of that name stays as it is.
            if package && to.symlink_metadata().is_ok() {
                continue;
            }
            fs::create_dir_all(&to)?;
            for file in files(a.format) {
                let from = dir(models, &a.id).join(file);
                if fs::hard_link(&from, to.join(file)).is_err() {
                    fs::copy(&from, to.join(file))
                        .with_context(|| format!("a file of the adapter {} is missing", a.name))?;
                }
            }
            if package {
                fs::write(to.join(OURS), "")?;
            }
        }
        Ok(())
    })
}

/// Takes away what was put beside a model: in a Loom package, only what halOS put there.
fn take_away(beside: &Path, package: bool) -> std::io::Result<()> {
    let gone = |e: std::io::Error| match e.kind() {
        ErrorKind::NotFound => Ok(()),
        _ => Err(e),
    };
    if !package {
        return fs::remove_dir_all(beside).or_else(gone);
    }
    let entries = match fs::read_dir(beside) {
        Ok(e) => e,
        Err(e) => return gone(e),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() && entry.path().join(OURS).is_file() {
            fs::remove_dir_all(entry.path())?;
        }
    }
    // Empty now, unless the package brought something.
    let _ = fs::remove_dir(beside);
    Ok(())
}

/// What the engine is told on its command line.
pub fn arguments(engine: &Engine, model: Option<&Model>, on: &[&Adapter]) -> Vec<String> {
    let (Some(spec), Some(model)) = (&engine.adapters, model) else {
        return Vec::new();
    };
    let Some(flag) = spec.flag.as_ref().filter(|_| !on.is_empty()) else {
        return Vec::new();
    };
    let paths: Vec<String> = on
        .iter()
        .map(|a| {
            format!(
                "/models/{}/{BESIDE}/{}/{GGUF_FILE}{}",
                model.id, a.id, spec.off
            )
        })
        .collect();
    vec![flag.clone(), paths.join(",")]
}

/// A setting that the engine refuses to start with beside adapters, if one is chosen.
pub fn in_the_way<'a>(rules: &'a [String], env: &BTreeMap<String, String>) -> Option<&'a str> {
    rules
        .iter()
        .map(String::as_str)
        .find(|rule| match rule.split_once('=') {
            Some((name, value)) => env.get(name).is_some_and(|v| v == value),
            None => env.get(*rule).is_some_and(|v| !v.is_empty() && v != "0"),
        })
}

const TARGETS: [&str; 8] = [
    "mlp.gate_proj",
    "mlp.up_proj",
    "mlp.down_proj",
    "self_attn.q_proj",
    "self_attn.k_proj",
    "self_attn.v_proj",
    "self_attn.o_proj",
    "linear_attn.out_proj",
];
/// Parts of a PEFT config that are more than two matrices added to a layer.
const MORE_THAN_LORA: [&str; 17] = [
    "use_dora",
    "modules_to_save",
    "fan_in_fan_out",
    "lora_bias",
    "use_qalora",
    "alora_invocation_tokens",
    "layer_replication",
    "trainable_token_indices",
    "target_parameters",
    "arrow_config",
    "use_bdlora",
    "loftq_config",
    "megatron_config",
    "eva_config",
    "corda_config",
    "lora_ga_config",
    "exclude_modules",
];

/// The name of the model an adapter or a package says it was made from, without the endings that
/// copies of the same weights carry.
fn base_name(name: &str) -> String {
    let mut name = last_part(name);
    for ending in ["-gguf", "-unsloth-bnb-4bit", "-bnb-4bit", "-unsloth"] {
        if let Some(n) = name.strip_suffix(ending) {
            name.truncate(n.len());
        }
    }
    name
}

/// Where in a layer of the language model a tensor of a PEFT adapter for a Loom package goes:
/// its side, "A" or "B". Models name the way to their layers differently.
fn package_side(key: &str) -> Option<&str> {
    let mut rest = key;
    for start in ["base_model.model.", "model.", "language_model.", "model."] {
        rest = rest.strip_prefix(start).unwrap_or(rest);
    }
    let (layer, rest) = rest.strip_prefix("layers.")?.split_once('.')?;
    layer.parse::<u32>().ok()?;
    let rest = rest.strip_suffix(".weight")?;
    let rest = rest.strip_suffix(".default").unwrap_or(rest);
    let (target, side) = rest.rsplit_once(".lora_")?;
    (TARGETS[..7].contains(&target) && matches!(side, "A" | "B")).then_some(side)
}

/// Parts of a model that reads pictures or sound, which the engine passes over.
fn not_language(key: &str) -> bool {
    [
        "vision_tower",
        "audio_tower",
        ".visual.",
        "embed_audio",
        "embed_vision",
        "multi_modal_projector",
    ]
    .iter()
    .any(|p| key.contains(p))
}

fn last_part(name: &str) -> String {
    let trimmed = name.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_lowercase()
}

/// Whether Halogen will take a PEFT adapter, as far as its config and the list of its
/// tensors say. `tensors` is the header of the safetensors file.
pub fn check_peft(spec: &Adapters, config: &Value, tensors: &Value) -> Result<()> {
    ensure!(
        config["peft_type"] == "LORA",
        "it isn't a LoRA adapter, but {}",
        config["peft_type"].as_str().unwrap_or("something else")
    );
    let set = |v: &Value| match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
    };
    if let Some(key) = MORE_THAN_LORA.iter().find(|k| set(&config[**k])) {
        bail!("it uses {key}, which the engine can't apply");
    }
    ensure!(
        config["bias"].as_str().unwrap_or("none") == "none",
        "it changes biases, which the engine can't apply"
    );
    let base = config["base_model_name_or_path"]
        .as_str()
        .unwrap_or_default();
    let package = spec.package_rank;
    if package.is_some() {
        if let Some(key) = ["rank_pattern", "alpha_pattern"]
            .iter()
            .find(|k| set(&config[**k]))
        {
            bail!("it uses {key}, which the engine can't apply");
        }
        ensure!(
            config["lora_alpha"].is_number(),
            "its settings don't say lora_alpha"
        );
    }
    ensure!(
        (package.is_some() && spec.base.is_empty())
            || spec.base.iter().any(|b| match package {
                Some(_) => base_name(b) == base_name(base),
                None => last_part(b) == last_part(base),
            }),
        "it was trained on {}, and this model is {}",
        if base.is_empty() {
            "an unnamed model"
        } else {
            base
        },
        spec.base.first().map_or("another one", String::as_str)
    );
    let tensors = tensors.as_object().context("its weights can't be read")?;
    let mut pairs: BTreeMap<&str, u8> = BTreeMap::new();
    let most = package.unwrap_or(64);
    for (key, t) in tensors.iter().filter(|(k, _)| *k != "__metadata__") {
        if package.is_some() && not_language(key) {
            continue;
        }
        let part = if package.is_some() {
            package_side(key)
        } else {
            key.strip_prefix("base_model.model.model.language_model.layers.")
                .and_then(|k| k.split_once('.'))
                .and_then(|(layer, rest)| {
                    layer.parse::<u32>().ok()?;
                    let (target, side) = rest.strip_suffix(".weight")?.rsplit_once(".lora_")?;
                    TARGETS.contains(&target).then_some(side)
                })
        };
        let Some(side) = part else {
            bail!("it changes {key}, a part of the model the engine can't apply an adapter to");
        };
        let shape = t["shape"].as_array().context("its weights can't be read")?;
        ensure!(shape.len() == 2, "{key} isn't a matrix");
        if side == "A" {
            let rank = shape[0].as_u64().unwrap_or(u64::MAX);
            ensure!(
                rank <= most,
                "its rank is {rank}, and the engine takes up to {most}"
            );
        }
        ensure!(
            matches!(t["dtype"].as_str(), Some("F32" | "F16" | "BF16")),
            "its weights are in a form the engine can't read"
        );
        // The two halves of one layer differ only in this letter.
        let name = key.rsplit_once(".lora_").map_or(key.as_str(), |(n, _)| n);
        *pairs.entry(name).or_default() += 1;
    }
    ensure!(!pairs.is_empty(), "it holds no weights");
    ensure!(
        pairs.values().all(|n| *n == 2),
        "a half of its weights is missing"
    );
    Ok(())
}

/// The header of a safetensors file: eight bytes of length, then JSON.
pub fn safetensors_header(path: &Path) -> Result<Value> {
    let mut f = fs::File::open(path)?;
    let mut length = [0; 8];
    f.read_exact(&mut length)?;
    let length = u64::from_le_bytes(length);
    ensure!(length <= 100 << 20, "its weights can't be read");
    let mut text = Vec::new();
    f.take(length).read_to_end(&mut text)?;
    Ok(serde_json::from_slice(&text)?)
}

/// What a GGUF file says about itself and its tensors.
#[derive(Debug, Default)]
pub struct GgufIndex {
    /// The text values, by key.
    pub text: BTreeMap<String, String>,
    /// Each tensor's size along its first two directions.
    pub tensors: BTreeMap<String, (u64, u64)>,
    /// Where each tensor's numbers begin, counted from where the first one's do.
    pub offsets: BTreeMap<String, u64>,
}

struct Gguf<R: Read>(R);

impl<R: Read> Gguf<R> {
    fn bytes(&mut self, n: u64) -> Result<Vec<u8>> {
        ensure!(n <= 1 << 24, "the file is damaged");
        let mut out = vec![0; n as usize];
        self.0.read_exact(&mut out)?;
        Ok(out)
    }
    fn skip(&mut self, n: u64) -> Result<()> {
        let done = std::io::copy(&mut (&mut self.0).take(n), &mut std::io::sink())?;
        ensure!(done == n, "the file is cut off");
        Ok(())
    }
    fn number(&mut self, width: u64) -> Result<u64> {
        let mut all = [0; 8];
        self.0.read_exact(&mut all[..width as usize])?;
        Ok(u64::from_le_bytes(all))
    }
    fn text(&mut self) -> Result<String> {
        let n = self.number(8)?;
        Ok(String::from_utf8_lossy(&self.bytes(n)?).into_owned())
    }
    fn width(kind: u64) -> Result<u64> {
        Ok(match kind {
            0 | 1 | 7 => 1,
            2 | 3 => 2,
            4..=6 => 4,
            10..=12 => 8,
            _ => bail!("the file is damaged"),
        })
    }
    fn value(&mut self, kind: u64, depth: u8) -> Result<Option<String>> {
        match kind {
            8 => return self.text().map(Some),
            9 => {
                ensure!(depth < 2, "the file is damaged");
                let of = self.number(4)?;
                let n = self.number(8)?;
                if of == 8 || of == 9 {
                    for _ in 0..n {
                        self.value(of, depth + 1)?;
                    }
                } else {
                    self.skip(n.saturating_mul(Self::width(of)?))?;
                }
            }
            k => self.skip(Self::width(k)?)?,
        }
        Ok(None)
    }
}

pub fn gguf_index(file: impl Read) -> Result<GgufIndex> {
    let mut r = Gguf(BufReader::new(file));
    ensure!(
        r.bytes(4)? == b"GGUF" && r.number(4)? >= 2,
        "it isn't a GGUF file"
    );
    let tensors = r.number(8)?;
    let entries = r.number(8)?;
    ensure!(
        tensors <= 100_000 && entries <= 100_000,
        "the file is damaged"
    );
    let mut index = GgufIndex::default();
    // Names and texts are kept, and a real file has far less of them than this.
    let mut room = 16 << 20;
    let mut keep = |bytes: usize| -> Result<()> {
        room = usize::checked_sub(room, bytes).context("the file is damaged")?;
        Ok(())
    };
    for _ in 0..entries {
        let key = r.text()?;
        let kind = r.number(4)?;
        if let Some(v) = r.value(kind, 0)? {
            keep(key.len() + v.len())?;
            index.text.insert(key, v);
        }
    }
    for _ in 0..tensors {
        let name = r.text()?;
        let dims = r.number(4)?;
        ensure!(dims <= 4, "the file is damaged");
        let mut size = [1; 4];
        for d in size.iter_mut().take(dims as usize) {
            *d = r.number(8)?;
        }
        r.skip(4)?;
        let at = r.number(8)?;
        keep(2 * name.len())?;
        index.offsets.insert(name.clone(), at);
        index.tensors.insert(name, (size[0], size[1]));
    }
    Ok(index)
}

/// What the engine would refuse at its start: it then doesn't start at all, so this is checked first.
/// `base` is the model's file, or all of its parts together.
pub fn check_gguf(adapter: &GgufIndex, base: &GgufIndex) -> Result<()> {
    let of = |i: &GgufIndex, k: &str| i.text.get(k).cloned().unwrap_or_default();
    ensure!(
        of(adapter, "general.type") == "adapter" && of(adapter, "adapter.type") == "lora",
        "it isn't a LoRA adapter"
    );
    let (theirs, ours) = (
        of(adapter, "general.architecture"),
        of(base, "general.architecture"),
    );
    ensure!(
        !theirs.is_empty() && theirs == ours,
        "it is for {theirs} models, and this one is {ours}"
    );
    let mut halves: BTreeMap<&str, [Option<(u64, u64)>; 2]> = BTreeMap::new();
    for (name, size) in &adapter.tensors {
        if let Some(n) = name.strip_suffix(".lora_a") {
            halves.entry(n).or_default()[0] = Some(*size);
        } else if let Some(n) = name.strip_suffix(".lora_b") {
            halves.entry(n).or_default()[1] = Some(*size);
        } else {
            ensure!(
                name.ends_with("_norm.weight"),
                "it holds {name}, which the engine can't apply"
            );
        }
    }
    ensure!(!halves.is_empty(), "it holds no weights");
    let wrong = "it was made for another model";
    for (name, [a, b]) in halves {
        let (Some(a), Some(b)) = (a, b) else {
            bail!("a half of its weights is missing");
        };
        let Some(&(wide, high)) = base.tensors.get(name) else {
            bail!("{wrong}: this one has no {name}");
        };
        let fits = if name.ends_with("token_embd.weight") {
            wide == b.1 && high == a.1
        } else {
            wide == a.0 && high == b.1 && a.1 == b.0
        };
        ensure!(fits, "{wrong}: {name} has another size");
    }
    Ok(())
}

/// The tensors of a model's file and of the parts that go with it, which lie beside it.
pub fn base_index(first: &Path, parts: &BTreeSet<String>) -> Result<GgufIndex> {
    let folder = first.parent().context("no folder")?;
    let mut all = gguf_index(fs::File::open(first)?)?;
    for part in parts {
        let path = folder.join(part);
        if path != first {
            all.tensors
                .extend(gguf_index(fs::File::open(path)?)?.tensors);
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn spec() -> Adapters {
        Adapters {
            format: AdapterFormat::Peft,
            most: 8,
            base: vec!["Qwen/Qwen3.8-27B".into()],
            checkpoint: "qwen3.8-27b".into(),
            flag: None,
            off: String::new(),
            not_with: vec!["HALOGEN_CONC_MODE=1".into(), "HALOGEN_HT_INT".into()],
            loom: None,
            package_rank: None,
        }
    }

    #[test]
    fn halogen_gets_only_what_it_can_apply() {
        let config = json!({"peft_type": "LORA", "bias": "none", "base_model_name_or_path": "/data/Qwen3.8-27B/",
                            "modules_to_save": null, "use_dora": false});
        let t = json!({"shape": [8, 100], "dtype": "BF16"});
        let key = "base_model.model.model.language_model.layers.3.self_attn.q_proj.lora_";
        let good = json!({ format!("{key}A.weight"): t, format!("{key}B.weight"): t });
        check_peft(&spec(), &config, &good).unwrap();
        let why = |c: &Value, t: &Value| check_peft(&spec(), c, t).unwrap_err().to_string();
        let mut other = config.clone();
        other["base_model_name_or_path"] = json!("Qwen/Qwen4-35B-A3B");
        assert!(why(&other, &good).contains("Qwen4-35B-A3B"));
        let mut dora = config.clone();
        dora["use_dora"] = json!(true);
        assert!(why(&dora, &good).contains("use_dora"));
        let half = json!({ format!("{key}A.weight"): t });
        assert!(why(&config, &half).contains("half"));
        let head = json!({ "base_model.model.lm_head.lora_A.weight": t });
        assert!(why(&config, &head).contains("lm_head"));
    }

    #[test]
    fn settings_that_stop_the_engine_are_named() {
        let env = |k: &str, v: &str| BTreeMap::from([(k.to_owned(), v.to_owned())]);
        let s = spec();
        assert_eq!(
            in_the_way(&s.not_with, &env("HALOGEN_CONC_MODE", "0")),
            None
        );
        assert_eq!(in_the_way(&s.not_with, &env("HALOGEN_HT_INT", "0")), None);
        assert_eq!(
            in_the_way(&s.not_with, &env("HALOGEN_HT_INT", "3")),
            Some("HALOGEN_HT_INT")
        );
        assert!(in_the_way(&s.not_with, &env("HALOGEN_CONC_MODE", "1")).is_some());
    }

    #[test]
    fn names_are_plain_and_free() {
        let a = |id: &str| Adapter {
            id: id.into(),
            format: AdapterFormat::Peft,
            name: String::new(),
            repo: String::new(),
            revision: String::new(),
            base: String::new(),
            refusals_removed: false,
            size: 0,
            on: BTreeMap::new(),
        };
        assert_eq!(id_for("me/My Style: v2", &[]), "my-style--v2");
        assert_eq!(id_for("me/_..", &[]), "adapter");
        assert_eq!(id_for("you/x", &[a("x"), a("x-2")]), "x-3");
    }

    fn halogen() -> Engine {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../engines");
        let mut all = crate::engine::load_all(&[dir.into()]);
        crate::engine::share_loom(&mut all);
        all.into_iter().find(|e| e.id == "halogen").unwrap()
    }

    /// An empty folder of its own for a test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("halos-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("program")).unwrap();
        dir
    }

    #[test]
    fn a_loom_package_says_for_itself_whether_it_takes_adapters() {
        let engine = halogen();
        let model = engine.model("loom-qwen3-0.6b").unwrap();
        let folder = scratch("rules");
        let card = |text: &str| fs::write(folder.join("model.json"), text).unwrap();
        let why = |e: &Engine| rules(e, model, &folder).unwrap_err();
        card(
            r#"{"model":{"id":"Qwen/Qwen3-4B"},"services":{"chat":{"kind":"text"}},
                "origins":{"checkpoint":{"repository":"ggml-org/Qwen3-4B-GGUF"}}}"#,
        );
        assert_eq!(why(&engine), NoRules::Built);
        fs::write(folder.join("program/llm.loom"), "").unwrap();
        let spec = rules(&engine, model, &folder).unwrap();
        assert_eq!(spec.base, ["Qwen/Qwen3-4B", "ggml-org/Qwen3-4B-GGUF"]);
        assert_eq!((spec.package_rank, spec.most), (Some(128), 8));
        // Halogen's own settings stop its own adapters, not these.
        assert_eq!(spec.not_with, ["HALOGEN_LOOM_SAMPLER=0"]);

        let mut old = engine.clone();
        old.adapters.as_mut().unwrap().loom = None;
        assert_eq!(why(&old), NoRules::Engine);
        card(r#"{"services":{"chat":{"kind":"text","x-adapters":[{"name":"own"}]}}}"#);
        assert_eq!(why(&engine), NoRules::ItsOwn);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_loom_package_takes_what_its_own_rules_say() {
        let mut spec = spec();
        spec.base = vec!["Qwen/Qwen3-4B".into(), "ggml-org/Qwen3-4B-GGUF".into()];
        spec.package_rank = Some(128);
        let config = json!({"peft_type": "LORA", "lora_alpha": 16,
                            "base_model_name_or_path": "unsloth/Qwen3-4B-unsloth-bnb-4bit"});
        let t = json!({"shape": [128, 100], "dtype": "F32"});
        let pair = |key: &str| json!({ format!("{key}.lora_A.weight"): t, format!("{key}.lora_B.weight"): t });
        for key in [
            "base_model.model.model.layers.0.self_attn.q_proj",
            "base_model.model.model.language_model.layers.41.mlp.down_proj",
        ] {
            check_peft(&spec, &config, &pair(key)).unwrap();
        }
        let good = pair("base_model.model.model.layers.0.self_attn.q_proj");
        let why = |c: &Value, t: &Value| check_peft(&spec, c, t).unwrap_err().to_string();
        assert!(why(&config, &pair("base_model.model.lm_head")).contains("lm_head"));
        let mut other = config.clone();
        other["base_model_name_or_path"] = json!("Qwen/Qwen3-8B");
        assert!(why(&other, &good).contains("Qwen/Qwen3-4B"));
        let mut patterned = config.clone();
        patterned["rank_pattern"] = json!({"q_proj": 4});
        assert!(why(&patterned, &good).contains("rank_pattern"));
        let t = json!({"shape": [129, 100], "dtype": "F32"});
        let key = "base_model.model.model.layers.0.self_attn.q_proj";
        let big = json!({ format!("{key}.lora_A.weight"): t, format!("{key}.lora_B.weight"): t });
        assert!(why(&config, &big).contains("up to 128"));
    }

    #[test]
    fn a_package_keeps_the_adapters_it_brought() {
        let engine = halogen();
        let model = engine.model("loom-qwen3-0.6b").unwrap();
        let models = scratch("place");
        let folder = models.join(&model.id);
        let brought = folder.join("adapters/theirs/adapter_config.json");
        fs::create_dir_all(brought.parent().unwrap()).unwrap();
        fs::write(&brought, "theirs").unwrap();
        let of = |id: &str| {
            fs::create_dir_all(dir(&models, id)).unwrap();
            for file in files(AdapterFormat::Peft) {
                fs::write(dir(&models, id).join(file), "ours").unwrap();
            }
            Adapter {
                id: id.into(),
                format: AdapterFormat::Peft,
                name: id.into(),
                repo: String::new(),
                revision: String::new(),
                base: String::new(),
                refusals_removed: false,
                size: 0,
                on: BTreeMap::from([(model.id.clone(), 1.0)]),
            }
        };
        let (ours, same_name) = (of("ours"), of("theirs"));
        place(&models, &folder, &engine, model, &[&ours, &same_name]).unwrap();
        assert!(folder.join("adapters/ours").join(PEFT_WEIGHTS).is_file());
        assert_eq!(fs::read_to_string(&brought).unwrap(), "theirs");
        place(&models, &folder, &engine, model, &[]).unwrap();
        assert!(!folder.join("adapters/ours").exists());
        assert_eq!(fs::read_to_string(&brought).unwrap(), "theirs");
        fs::remove_dir_all(&models).unwrap();
    }

    /// A GGUF file with text values and tensors of these sizes.
    pub fn gguf(text: &[(&str, &str)], tensors: &[(&str, &[u64])]) -> Vec<u8> {
        let word = |out: &mut Vec<u8>, s: &str| {
            out.extend((s.len() as u64).to_le_bytes());
            out.extend(s.as_bytes());
        };
        let mut out = b"GGUF".to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend((tensors.len() as u64).to_le_bytes());
        out.extend((text.len() as u64 + 1).to_le_bytes());
        // A list of words, to be passed over.
        word(&mut out, "tokenizer.ggml.tokens");
        out.extend(9u32.to_le_bytes());
        out.extend(8u32.to_le_bytes());
        out.extend(2u64.to_le_bytes());
        word(&mut out, "a");
        word(&mut out, "b");
        for (k, v) in text {
            word(&mut out, k);
            out.extend(8u32.to_le_bytes());
            word(&mut out, v);
        }
        for (name, size) in tensors {
            word(&mut out, name);
            out.extend((size.len() as u32).to_le_bytes());
            size.iter().for_each(|d| out.extend(d.to_le_bytes()));
            out.extend(0u32.to_le_bytes());
            out.extend(0u64.to_le_bytes());
        }
        out
    }

    #[test]
    fn a_file_cannot_fill_the_memory_with_texts() {
        let long = "x".repeat(1 << 20);
        let keys: Vec<String> = (0..17).map(|n| format!("k{n}")).collect();
        let text: Vec<(&str, &str)> = keys.iter().map(|k| (k.as_str(), long.as_str())).collect();
        assert!(gguf_index(&gguf(&text[..15], &[])[..]).is_ok());
        assert!(gguf_index(&gguf(&text, &[])[..]).is_err());
    }

    #[test]
    fn a_gguf_adapter_has_to_match_the_model_tensor_by_tensor() {
        let index = |b: Vec<u8>| gguf_index(&b[..]).unwrap();
        let base = index(gguf(
            &[("general.architecture", "qwen")],
            &[("blk.0.ffn.weight", &[100, 200])],
        ));
        let adapter = |arch: &str, out: u64| {
            index(gguf(
                &[
                    ("general.type", "adapter"),
                    ("adapter.type", "lora"),
                    ("general.architecture", arch),
                ],
                &[
                    ("blk.0.ffn.weight.lora_a", &[100, 4]),
                    ("blk.0.ffn.weight.lora_b", &[4, out]),
                ],
            ))
        };
        check_gguf(&adapter("qwen", 200), &base).unwrap();
        assert!(check_gguf(&adapter("llama", 200), &base).is_err());
        assert!(check_gguf(&adapter("qwen", 300), &base).is_err());
        assert!(check_gguf(&base, &base).is_err());
    }
}
