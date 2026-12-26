//! The user's choices, in one file in the encrypted area.

use std::collections::BTreeMap;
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

    /// Keeps it stopped, and remembers which it was.
    pub fn stop(&mut self) {
        self.last = self.active.take().or(self.last.take());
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
