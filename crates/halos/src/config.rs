//! The user's choices, in one file in the encrypted area.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::system::{self, SECURE};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// The key apps send to the engine.
    #[serde(default)]
    pub api_key: String,
    /// The engine that starts with the machine.
    #[serde(default)]
    pub active: Option<String>,
    /// The one that was set to run before it was stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    #[serde(default)]
    pub power_mode: crate::power::Mode,
    #[serde(default)]
    pub engines: BTreeMap<String, Choice>,
    /// What an engine last loaded with and answered, to go back to when another start fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_worked: Option<Worked>,
    /// Engines and add-ons an admin uninstalled. Nothing halOS does by itself downloads one of
    /// these again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub uninstalled: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Worked {
    pub engine: String,
    pub choice: Choice,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(default)]
    pub model: Option<String>,
    /// Small models beside it on the NPU. Empty: the NPU is off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub npu_models: Vec<String>,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    /// Other variables of the engine, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, String>,
}

impl Config {
    /// The engine the machine is set up with, whether it runs or was stopped.
    pub fn current(&self) -> Option<&str> {
        self.active.as_deref().or(self.last.as_deref())
    }

    /// After the start of `failed` with `tried` didn't work: sets up what last did, and names its
    /// engine. None if that is what failed, or if something else was chosen meanwhile.
    pub fn go_back(&mut self, failed: &str, tried: Option<&Choice>) -> Option<String> {
        if self.active.as_deref() != Some(failed) || self.engines.get(failed) != tried {
            return None;
        }
        let last = self.last_worked.clone()?;
        if last.engine == failed && Some(&last.choice) == tried {
            return None;
        }
        self.engines.insert(last.engine.clone(), last.choice);
        self.active = Some(last.engine.clone());
        Some(last.engine)
    }

    /// Keeps it stopped, and remembers which it was.
    pub fn stop(&mut self) {
        self.last = self.active.take().or(self.last.take());
    }

    /// Makes `id` the engine that is set to run, unless an admin uninstalled it: what halOS does by
    /// itself, such as going back after a failed start, never brings one of those back.
    pub fn choose(&mut self, id: &str) -> bool {
        if self.uninstalled.contains(id) {
            return false;
        }
        self.active = Some(id.into());
        true
    }

    /// Notes that an engine was uninstalled, so that nothing starts it or goes back to it by
    /// itself. Its settings stay, for when it is installed again.
    pub fn uninstall(&mut self, id: &str) {
        self.uninstalled.insert(id.into());
        self.active.take_if(|e| e == id);
        self.last.take_if(|e| e == id);
        self.last_worked.take_if(|w| w.engine == id);
    }
}

fn path() -> PathBuf {
    Path::new(SECURE).join("halos.json")
}

pub fn load() -> Result<Config> {
    ensure!(
        system::is_mounted(SECURE),
        "the encrypted settings are locked. Unlock them with: sudo halos vault unlock"
    );
    read(&path())
}

pub fn read(path: &Path) -> Result<Config> {
    match fs::read_to_string(path) {
        // A damaged file is an error, never an empty start: that would lose the user's settings.
        Ok(t) => serde_json::from_str(&t).with_context(|| format!("{} is damaged", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn save(config: &Config) -> Result<()> {
    ensure!(
        system::is_mounted(SECURE),
        "the encrypted settings are locked"
    );
    system::write_file(&path(), &serde_json::to_vec_pretty(config)?, 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_failed_gives_way_to_what_worked() {
        let choice = |m: &str| Choice {
            model: Some(m.into()),
            ..Default::default()
        };
        let mut c = Config {
            active: Some("llama".into()),
            engines: BTreeMap::from([("llama".into(), choice("new"))]),
            last_worked: Some(Worked {
                engine: "halogen".into(),
                choice: choice("good"),
            }),
            ..Default::default()
        };
        // Chosen anew while the failed one was loading.
        assert_eq!(c.go_back("llama", Some(&choice("other"))), None);
        assert_eq!(
            c.go_back("llama", Some(&choice("new"))),
            Some("halogen".into())
        );
        assert_eq!(c.active.as_deref(), Some("halogen"));
        assert_eq!(c.engines["halogen"], choice("good"));
        // What worked before failing now has nothing to give way to.
        assert_eq!(c.go_back("halogen", Some(&choice("good"))), None);
    }

    #[test]
    fn an_uninstalled_engine_is_not_started_or_gone_back_to() {
        let mut c = Config {
            active: Some("llama".into()),
            last: Some("llama".into()),
            engines: BTreeMap::from([("llama".into(), Choice::default())]),
            last_worked: Some(Worked {
                engine: "llama".into(),
                choice: Choice::default(),
            }),
            ..Default::default()
        };
        c.uninstall("llama");
        assert_eq!((c.current(), &c.last_worked), (None, &None));
        assert!(c.uninstalled.contains("llama"));
        // Its settings wait for it.
        assert!(c.engines.contains_key("llama"));
        // Going back to it, after another one failed, doesn't bring it back either.
        assert!(!c.choose("llama"));
        assert_eq!(c.active, None);
        // What another engine is set to stays.
        c.active = Some("halogen".into());
        c.uninstall("loom");
        assert_eq!(c.current(), Some("halogen"));
    }

    #[test]
    fn a_missing_file_is_a_fresh_start_and_a_damaged_one_is_not() {
        let dir = std::env::temp_dir().join(format!("halos-c-{}", system::random_hex(6).unwrap()));
        let f = dir.join("halos.json");
        assert_eq!(read(&f).unwrap(), Config::default());
        let mut c = Config {
            api_key: "k".into(),
            active: Some("halogen".into()),
            ..Default::default()
        };
        c.engines.entry("halogen".into()).or_default().model = Some("m".into());
        system::write_file(&f, &serde_json::to_vec(&c).unwrap(), 0o600).unwrap();
        assert_eq!(read(&f).unwrap(), c);
        fs::write(&f, "{\"active\":").unwrap();
        assert!(read(&f).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
