//! Ready-made setups: settings that the engine's makers, a model's maker or people who run it use.
//! They are built into halOS from setups/setups.json.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use halos::engine::{Engine, Model};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
struct File {
    /// By engine: the settings a setup may carry, also one that somebody pastes. None of them takes
    /// a path or free text.
    shareable: BTreeMap<String, Vec<String>>,
    setups: Vec<Setup>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct Setup {
    pub id: String,
    engine: String,
    pub name: String,
    pub about: String,
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    repos: Vec<String>,
    pub settings: BTreeMap<String, String>,
    pub source: Source,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, serde(deny_unknown_fields))]
pub struct Source {
    pub kind: Kind,
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Engine,
    Model,
    User,
    Halos,
}

fn file() -> &'static File {
    static FILE: OnceLock<File> = OnceLock::new();
    FILE.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../setups/setups.json"))
            .expect("setups.json is checked by the tests")
    })
}

/// The settings of this engine that a setup may carry.
pub fn shareable(e: &Engine) -> Vec<&'static str> {
    let names = file().shareable.get(&e.id).into_iter().flatten();
    names
        .map(String::as_str)
        .filter(|n| e.setting(n).is_ok())
        .collect()
}

/// The setups for this model. One that asks for something this version of the engine doesn't take
/// is left out whole, since half of it would mislead.
pub fn for_model(e: &Engine, m: &Model) -> Vec<&'static Setup> {
    let allowed = shareable(e);
    file()
        .setups
        .iter()
        .filter(|s| s.engine == e.id && (s.models.contains(&m.id) || s.repos.contains(&m.repo)))
        .filter(|s| {
            s.settings.iter().all(|(k, v)| {
                allowed.contains(&k.as_str())
                    && e.setting(k).is_ok_and(|x| x.check_value(v).is_ok())
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use halos::config::Choice;
    use halos::engine::Kind as SettingKind;

    use super::*;

    fn engines() -> [Engine; 2] {
        [
            include_str!("../../../../engines/halogen.json"),
            include_str!("../../../../engines/llama.json"),
        ]
        .map(|f| Engine::parse(f).unwrap())
    }

    #[test]
    fn only_settings_without_paths_or_free_text_can_be_shared() {
        for e in engines() {
            let listed = &file().shareable[&e.id];
            assert_eq!(shareable(&e).len(), listed.len(), "a name the engine lacks");
            for name in listed {
                assert_ne!(e.setting(name).unwrap().kind, SettingKind::Text, "{name}");
                assert!(!name.contains("CACHE_D"), "{name} keeps files on the drive");
            }
        }
    }

    #[test]
    fn every_setup_suits_its_engine_and_fits_somewhere() {
        let engines = engines();
        let mut ids = std::collections::BTreeSet::new();
        for s in &file().setups {
            assert!(ids.insert(&s.id), "{} twice", s.id);
            let e = engines.iter().find(|e| e.id == s.engine).unwrap();
            assert!(!s.settings.is_empty() && !(s.models.is_empty() && s.repos.is_empty()));
            assert_eq!(
                s.source.kind == Kind::Halos,
                s.source.url.is_empty(),
                "{}: a source that isn't halOS has a link",
                s.id
            );
            for (k, v) in &s.settings {
                assert!(shareable(e).contains(&k.as_str()), "{}: {k}", s.id);
                e.setting(k).unwrap().check_value(v).unwrap();
            }
            for id in &s.models {
                let m = e.model(id).unwrap();
                assert!(for_model(e, m).iter().any(|x| x.id == s.id));
                let choice = Choice {
                    model: Some(id.clone()),
                    settings: s.settings.clone(),
                    ..Default::default()
                };
                let fit = |gib| crate::estimate::verdict(e, m, &choice, gib);
                assert!(
                    fit(125) == "fits" || fit(125) == "tight",
                    "{} doesn't fit {id} in 128 GB",
                    s.id
                );
            }
        }
    }
}
