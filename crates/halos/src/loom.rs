//! What a Loom package's own card says, for starting it.
//!
//! A package can carry several presets: setups its maker made ready, such as one for a smaller
//! graphics card. Loom refuses to choose between them, so halOS always names one.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::config::Choice;
use crate::engine::{Engine, Format, Model};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub name: String,
    /// The longest conversation it takes, and how many requests it answers at once.
    pub context: Option<u64>,
    pub requests: Option<u64>,
    /// What it loads: its service, its version of the weights and its set of programs. Presets
    /// that agree here run from the same files.
    pub loads: [String; 3],
    /// Whether the folder has the weights it names.
    pub there: bool,
}

/// The card is the package maker's, and the name goes into the engine's file of variables, one to
/// a line.
fn plain(name: &str) -> bool {
    let fits = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    !name.is_empty() && name.len() <= 64 && name.chars().all(fits)
}

/// The card of the package in this folder. None: it can't be read.
pub fn card(folder: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(folder.join("model.json")).ok()?).ok()
}

/// The presets of the package in this folder. None: its card can't be read.
pub fn presets(folder: &Path) -> Option<Vec<Preset>> {
    let card = card(folder)?;
    let all = card["presets"].as_object();
    Some(
        all.into_iter()
            .flatten()
            .filter(|(name, _)| plain(name))
            .map(|(name, p)| {
                let run = &p["execution"];
                let [service, variant] =
                    ["service", "variant"].map(|k| p[k].as_str().unwrap_or_default());
                let weights = card["variants"][variant]["services"][service]["parameters"]
                    .as_object()
                    .map(|groups| groups.values());
                let there = weights.is_some_and(|groups| {
                    let mut files =
                        groups.flat_map(|g| g["files"].as_array().into_iter().flatten());
                    files.all(|f| f["path"].as_str().is_some_and(|p| folder.join(p).is_file()))
                });
                Preset {
                    name: name.clone(),
                    context: run["context_capacity"].as_u64(),
                    requests: run["max_sessions"].as_u64().or(run["rows"].as_u64()),
                    loads: ["service", "variant", "programs"]
                        .map(|k| p[k].as_str().unwrap_or_default().to_owned()),
                    there,
                }
            })
            .collect(),
    )
}

/// Whether a preset's name says it was made for other hardware than this kind of computer. Makers
/// of Loom packages name the graphics card or chip so.
pub fn for_other_hardware(name: &str) -> bool {
    let others = [
        "r9700", "gfx1201", "16gb", "gfx1150", "gfx1152", "gfx1103", "25gb",
    ];
    others.iter().any(|w| name.contains(w))
}

/// The first wanted name that the package has, else its main preset. The catalog asks makers to
/// call that one `chat`, and packages that make audio call it `default`. Without either, one that
/// isn't made for other hardware, above all one for Strix Halo.
pub fn pick<'a>(presets: &'a [Preset], wanted: &[Option<&str>]) -> Option<&'a str> {
    let named = wanted.iter().copied().flatten();
    named
        .chain(["chat", "default"])
        .find_map(|n| presets.iter().find(|p| p.name == n))
        .or_else(|| {
            let order = |p: &&Preset| {
                let n = p.name.as_str();
                let other = for_other_hardware(n);
                let ours = n.contains("gfx1151");
                (
                    other,
                    !ours,
                    !n.starts_with("chat"),
                    n.len(),
                    p.name.clone(),
                )
            };
            presets.iter().min_by_key(order)
        })
        .map(|p| p.name.as_str())
}

/// Names a preset that the package of this Loom model has, in the variables it starts with. What the
/// person chose wins over what halOS starts the model with. A name the package lacks would stop the
/// start, so it gives way too.
pub fn name_preset(
    env: &mut BTreeMap<String, String>,
    engine: &Engine,
    model: Option<&Model>,
    choice: &Choice,
    folder: &Path,
) {
    let Some(model) = model.filter(|m| m.format == Format::Loom) else {
        return;
    };
    let Some(variable) = engine.loom_preset_variable() else {
        return;
    };
    let Some(presets) = presets(folder) else {
        return;
    };
    // The settings are about writing text, and a package that makes something else gets none of them.
    let chosen = if !model.writes() {
        None
    } else {
        let set = choice.settings.get(&variable);
        set.or_else(|| choice.extra.get(&variable))
    };
    let usual = env.get(&variable).cloned();
    let Some(preset) = pick(&presets, &[chosen.map(String::as_str), usual.as_deref()]) else {
        env.remove(&variable);
        return;
    };
    if let Some(c) = chosen
        && c != preset
    {
        eprintln!(
            "halos: {} has no preset {c}. Starting it with {preset}",
            model.name
        );
    }
    env.insert(variable, preset.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{load_all, share_loom};

    fn named(names: &[&str]) -> Vec<Preset> {
        names
            .iter()
            .map(|n| Preset {
                name: (*n).into(),
                context: None,
                requests: None,
                loads: Default::default(),
                there: false,
            })
            .collect()
    }

    #[test]
    fn a_package_always_gets_a_preset_it_has() {
        let qwen = named(&["chat", "chat-16gb", "chat-r9700"]);
        assert_eq!(pick(&qwen, &[None, None]), Some("chat"));
        assert_eq!(
            pick(&qwen, &[Some("chat-16gb"), Some("chat")]),
            Some("chat-16gb")
        );
        assert_eq!(pick(&qwen, &[Some("fast"), Some("chat")]), Some("chat"));
        assert_eq!(pick(&named(&["default"]), &[Some("chat")]), Some("default"));
        let odd = named(&["chat-r9700", "serve", "chat-1m"]);
        assert_eq!(pick(&odd, &[None]), Some("chat-1m"));
        assert_eq!(pick(&[], &[Some("chat")]), None);
        let elsewhere = named(&["chat-r9700", "serve-gfx1151-64gb", "serve-gfx1201-32gb"]);
        assert_eq!(pick(&elsewhere, &[None]), Some("serve-gfx1151-64gb"));
    }

    #[test]
    fn the_preset_is_named_from_the_card_and_what_was_chosen() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../engines");
        let mut all = load_all(&[dir.into()]);
        share_loom(&mut all);
        let halogen = all.iter().find(|e| e.id == "halogen").unwrap();
        let model = halogen.model("loom-qwen3-0.6b").unwrap();
        let folder = std::env::temp_dir().join(format!("halos-preset-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let card = r#"{"presets":{"chat":{"service":"chat","execution":{"rows":4,"max_sessions":32,"context_capacity":40960}},"chat-16gb":{}}}"#;
        fs::write(folder.join("model.json"), card).unwrap();
        let first = &presets(&folder).unwrap()[0];
        assert_eq!((first.context, first.requests), (Some(40960), Some(32)));
        assert_eq!(first.loads, ["chat", "", ""]);

        let named = |choice: &Choice, start: &[(&str, &str)]| {
            let mut env: BTreeMap<String, String> = start
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            name_preset(&mut env, halogen, Some(model), choice, &folder);
            env.get("HALOGEN_LOOM_PRESET").cloned()
        };
        let plain = Choice::default();
        assert_eq!(named(&plain, &[]).as_deref(), Some("chat"));
        let mut chosen = Choice::default();
        chosen
            .settings
            .insert("HALOGEN_LOOM_PRESET".into(), "chat-16gb".into());
        // What the engine file starts it with gives way to what was chosen.
        let start = [("HALOGEN_LOOM_PRESET", "chat")];
        assert_eq!(named(&chosen, &start).as_deref(), Some("chat-16gb"));
        // Another version of the weights is offered once it is in the folder, and a name that would
        // add a line to the engine's variables never is.
        let card = r#"{"presets":{"chat":{"service":"c","variant":"a"},"big":{"service":"c","variant":"b"},"x\nHALOGEN_API_KEY=":{}},
            "variants":{"a":{"services":{"c":{"parameters":{}}}},"b":{"services":{"c":{"parameters":{"model":{"files":[{"path":"w"}]}}}}}}}"#;
        fs::write(folder.join("model.json"), card).unwrap();
        let there = |name: &str| {
            presets(&folder)
                .unwrap()
                .iter()
                .find(|p| p.name == name)
                .map(|p| p.there)
        };
        assert_eq!(
            (there("big"), presets(&folder).unwrap().len()),
            (Some(false), 2)
        );
        fs::write(folder.join("w"), "").unwrap();
        assert_eq!(there("big"), Some(true));
        fs::remove_file(folder.join("w")).unwrap();
        fs::write(folder.join("model.json"), "{}").unwrap();
        assert_eq!(named(&plain, &start), None);
        fs::remove_file(folder.join("model.json")).unwrap();
        assert_eq!(named(&plain, &start).as_deref(), Some("chat"));
        fs::remove_dir_all(&folder).unwrap();
    }
}
