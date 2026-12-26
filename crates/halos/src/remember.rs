//! What halOS remembers of each model: the settings it had, what it last started and answered with,
//! and setups saved under a name. It is in a file of its own, beside halos.json, so that an older
//! halOS, which doesn't know it, can't lose it.
//!
//! `Config::engines` stays the truth for the model an engine is set to. What a model had when its
//! engine was switched away from it is kept here.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::{self, Choice, Config};
use crate::engine::Engine;
use crate::system;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Remembered {
    /// By "engine/model".
    #[serde(default)]
    pub models: BTreeMap<String, Memory>,
    /// What halOS did after the last start that failed, until someone has seen it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<Report>,
    /// `Config::last_worked` as this halOS last saw it. Another one there was noted by an older
    /// halOS, such as after going back a version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<config::Worked>,
    /// What an older halOS learnt of each model has been taken over.
    #[serde(default)]
    pub taken_over: bool,
}

/// A model with the settings and adapters it is started with.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub engine: String,
    pub choice: Choice,
    /// The adapters that are on for the model, by id, with their strength. None: leave them as
    /// they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapters: Option<BTreeMap<String, f64>>,
}

impl Setup {
    /// "engine/model". None: no model is chosen.
    pub fn key(&self) -> Option<String> {
        Some(key(&self.engine, self.choice.model.as_deref()?))
    }
}

/// A start that failed, and what runs since.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// In Unix seconds.
    pub at: u64,
    pub failed: Setup,
    /// The engine's last words.
    pub why: String,
    /// What halOS started in its place. None: nothing could be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<Setup>,
    /// The earlier engine version halOS went back to for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub went_back_to: Option<String>,
}

impl Report {
    /// Whether what it says no longer holds: what failed runs after all, on version `version` of
    /// its engine. After halOS went back a version, or turned something off, it still holds.
    pub fn no_longer_holds(&self, runs: &Setup, version: &str) -> bool {
        self.failed == *runs
            && (self.running.as_ref() != Some(runs)
                || self.went_back_to.as_deref().is_some_and(|v| v != version))
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    /// Its settings while the engine is set to another model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<Choice>,
    /// What it last started and answered with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worked: Option<Worked>,
    /// Setups saved under a name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saves: Vec<Save>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Worked {
    pub choice: Choice,
    /// The adapters that were on for the model, by id, with their strength. None: not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapters: Option<BTreeMap<String, f64>>,
    /// Of the engine. Empty: not known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub engine_version: String,
    /// When, in Unix seconds. 0: before halOS noted it.
    #[serde(default)]
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Save {
    pub id: String,
    pub name: String,
    pub choice: Choice,
    #[serde(default)]
    pub at: u64,
}

/// The most setups saved for one model, and the longest name of one.
pub const MOST_SAVES: usize = 20;
pub const LONGEST_NAME: usize = 60;

/// Names that differ only in capitals are one name.
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub fn key(engine: &str, model: &str) -> String {
    format!("{engine}/{model}")
}

impl Remembered {
    pub fn of(&self, engine: &str, model: &str) -> Option<&Memory> {
        self.models.get(&key(engine, model))
    }

    pub fn entry(&mut self, engine: &str, model: &str) -> &mut Memory {
        self.models.entry(key(engine, model)).or_default()
    }

    /// Keeps the settings of the model that an engine is set to, before it is set to another.
    pub fn stash(&mut self, engine: &str, choice: &Choice) {
        if let Some(model) = &choice.model {
            self.entry(engine, model).choice = Some(choice.clone());
        }
    }

    /// The settings a model has on an engine: what the engine is set to if that is this model, else
    /// what it had when the engine was last set to it. None: it has none of its own yet.
    pub fn settings(&self, conf: &Config, engine: &str, model: &str) -> Option<Choice> {
        let current = conf.engines.get(engine);
        if let Some(c) = current
            && c.model.as_deref() == Some(model)
        {
            return Some(c.clone());
        }
        let m = self.of(engine, model)?;
        m.choice
            .clone()
            .or_else(|| m.worked.as_ref().map(|w| w.choice.clone()))
    }

    /// Notes that a setup started and answered.
    pub fn worked(&mut self, setup: &Setup, engine_version: &str, at: u64) {
        let Some(model) = &setup.choice.model else {
            return;
        };
        self.entry(&setup.engine, model).worked = Some(Worked {
            choice: setup.choice.clone(),
            adapters: setup.adapters.clone(),
            engine_version: engine_version.into(),
            at,
        });
    }

    /// What started and answered last, with its "engine/model".
    pub fn newest(&self) -> Option<(&str, &Worked)> {
        self.models
            .iter()
            .filter_map(|(k, m)| Some((k.as_str(), m.worked.as_ref()?)))
            .max_by_key(|(_, w)| w.at)
    }

    /// Adds what a backup has. It wins for a model's settings and for saves of the same name; what
    /// started here counts over what started where the backup was made. All saves are kept, even
    /// more than can be saved by hand.
    pub fn merge(&mut self, backup: Remembered) {
        for (key, theirs) in backup.models {
            let mine = self.models.entry(key).or_default();
            mine.choice = theirs.choice.or(mine.choice.take());
            // Not known to have run here, so never taken for what ran last.
            mine.worked = mine
                .worked
                .take()
                .or(theirs.worked.map(|w| Worked { at: 0, ..w }));
            mine.saves
                .retain(|m| !theirs.saves.iter().any(|t| same_name(&t.name, &m.name)));
            mine.saves.splice(0..0, theirs.saves);
        }
    }

    /// Takes over, once, what an older halOS learnt of each model that ran.
    pub fn adopt(&mut self, known: impl IntoIterator<Item = (String, Choice)>) {
        if std::mem::replace(&mut self.taken_over, true) {
            return;
        }
        for (key, choice) in known {
            let m = self.models.entry(key).or_default();
            if m.worked.is_none() {
                m.worked = Some(Worked {
                    choice: choice.clone(),
                    ..Default::default()
                });
            }
            m.choice.get_or_insert(choice);
        }
    }

    /// Notes what `Config::last_worked` says, if halOS didn't write that itself: an older one did,
    /// and then it is the newest there is.
    pub fn sync(&mut self, conf: &Config, now: u64) {
        if conf.last_worked == self.last_seen {
            return;
        }
        if let Some(w) = &conf.last_worked
            && let Some(model) = &w.choice.model
        {
            let m = self.entry(&w.engine, model);
            let kept = m.worked.take().filter(|k| k.choice == w.choice);
            m.worked = Some(Worked {
                choice: w.choice.clone(),
                at: now,
                ..kept.unwrap_or_default()
            });
        }
        self.last_seen = conf.last_worked.clone();
    }
}

/// What the engine can still take of settings made for an earlier version of it, or for more than
/// this machine has: settings and variables it doesn't know or refuses are left out.
pub fn still_good(e: &Engine, mut c: Choice) -> Choice {
    c.settings
        .retain(|k, v| e.setting(k).is_ok_and(|s| s.check_value(v).is_ok()));
    c.extra
        .retain(|k, v| e.setting(k).is_err() && e.check_extra(k, v).is_ok());
    c.npu_models.retain(|m| e.npu_model(m).is_ok());
    c
}

fn file(secure: &Path) -> PathBuf {
    secure.join("model-settings.json")
}

pub fn load(secure: &Path) -> Result<Remembered> {
    let path = file(secure);
    match fs::read_to_string(&path) {
        // A damaged file is an error, so that nothing is written over it.
        Ok(t) => serde_json::from_str(&t).with_context(|| format!("{} is damaged", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Remembered::default()),
        Err(e) => Err(e.into()),
    }
}

/// Changes what is remembered. The web service and the halos program may both do that, so one waits
/// for the other.
pub fn change<T>(secure: &Path, f: impl FnOnce(&mut Remembered) -> T) -> Result<T> {
    fs::create_dir_all(secure)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(secure.join("model-settings.lock"))?;
    // Held until the file is closed.
    lock.lock()?;
    let mut r = load(secure)?;
    let before = r.clone();
    let out = f(&mut r);
    if r != before {
        system::write_file(&file(secure), &serde_json::to_vec_pretty(&r)?, 0o600)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(model: &str, context: &str) -> Choice {
        Choice {
            model: Some(model.into()),
            settings: BTreeMap::from([("HALOGEN_CTX".into(), context.into())]),
            ..Default::default()
        }
    }

    #[test]
    fn each_model_has_its_own_settings() {
        let mut r = Remembered::default();
        let mut conf = Config::default();
        conf.engines.insert("halogen".into(), choice("a", "1000"));
        r.stash("halogen", &conf.engines["halogen"]);
        conf.engines.insert("halogen".into(), choice("b", "2000"));
        assert_eq!(r.settings(&conf, "halogen", "a"), Some(choice("a", "1000")));
        // The one the engine is set to is the truth for itself, whatever was noted before.
        r.stash("halogen", &choice("b", "1"));
        assert_eq!(r.settings(&conf, "halogen", "b"), Some(choice("b", "2000")));
        assert_eq!(r.settings(&conf, "llama", "a"), None);
        r.stash("halogen", &Choice::default());
        assert_eq!(r.models.len(), 2);
    }

    #[test]
    fn what_an_older_halos_noted_is_taken_over_once() {
        let mut r = Remembered::default();
        r.adopt([("halogen/a".to_owned(), choice("a", "1000"))]);
        let a = r.of("halogen", "a").unwrap();
        assert_eq!(a.worked.as_ref().unwrap().choice, choice("a", "1000"));
        assert_eq!(a.choice, Some(choice("a", "1000")));
        // Again: what halOS noted itself since stays.
        r.entry("halogen", "a").choice = Some(choice("a", "3000"));
        r.adopt([("halogen/a".to_owned(), choice("a", "1000"))]);
        assert_eq!(
            r.of("halogen", "a").unwrap().choice,
            Some(choice("a", "3000"))
        );
    }

    #[test]
    fn what_ran_last_according_to_an_older_halos_is_the_newest() {
        let mut r = Remembered::default();
        let mut conf = Config::default();
        let setup = |m: &str, context: &str| Setup {
            engine: "halogen".into(),
            choice: choice(m, context),
            adapters: Some(BTreeMap::new()),
        };
        r.worked(&setup("a", "1"), "1.0", 100);
        r.worked(&setup("b", "1"), "1.0", 200);
        assert_eq!(r.newest().unwrap().0, "halogen/b");
        conf.last_worked = Some(config::Worked {
            engine: "halogen".into(),
            choice: choice("a", "1"),
        });
        r.sync(&conf, 300);
        let (key, w) = r.newest().unwrap();
        assert_eq!(
            (key, w.at, w.engine_version.as_str()),
            ("halogen/a", 300, "1.0")
        );
        // Seen already: it doesn't become the newest again.
        r.worked(&setup("b", "1"), "1.0", 400);
        r.sync(&conf, 500);
        assert_eq!(r.newest().unwrap().0, "halogen/b");
    }

    #[test]
    fn a_backup_adds_to_what_is_here() {
        let save = |name: &str, context: &str| Save {
            id: name.into(),
            name: name.into(),
            choice: choice("a", context),
            at: 0,
        };
        let mut here = Remembered::default();
        here.entry("halogen", "a").saves = vec![save("long", "1"), save("mine", "1")];
        here.entry("halogen", "a").choice = Some(choice("a", "1"));
        let mut backup = Remembered::default();
        backup.entry("halogen", "a").saves = vec![save("Long", "2")];
        backup.entry("halogen", "a").choice = Some(choice("a", "2"));
        backup.worked(
            &Setup {
                engine: "halogen".into(),
                choice: choice("b", "1"),
                adapters: None,
            },
            "1.0",
            500,
        );
        here.merge(backup);
        let m = here.of("halogen", "a").unwrap();
        assert_eq!(m.choice, Some(choice("a", "2")));
        assert_eq!(m.saves, [save("Long", "2"), save("mine", "1")]);
        // It worked where the backup was made, which says nothing about when it did here.
        assert_eq!(here.newest().unwrap().1.at, 0);
        // And nothing that was saved here goes missing.
        let mut many = Remembered::default();
        many.entry("halogen", "a").saves = (0..MOST_SAVES)
            .map(|n| save(&format!("backup {n}"), "3"))
            .collect();
        here.merge(many);
        assert_eq!(here.of("halogen", "a").unwrap().saves.len(), MOST_SAVES + 2);
    }

    #[test]
    fn what_was_said_about_a_failed_start_holds_until_it_runs_after_all() {
        let setup = |context: &str| Setup {
            engine: "halogen".into(),
            choice: choice("a", context),
            adapters: Some(BTreeMap::new()),
        };
        let mut report = Report {
            failed: setup("9"),
            running: Some(setup("1")),
            ..Default::default()
        };
        // The one halOS started instead is what runs.
        assert!(!report.no_longer_holds(&setup("1"), "2.0"));
        assert!(report.no_longer_holds(&setup("9"), "2.0"));
        // The same settings, with an adapter that halOS turned off.
        report.failed = setup("1");
        report.failed.adapters = Some(BTreeMap::from([("x".into(), 1.0)]));
        assert!(!report.no_longer_holds(&setup("1"), "2.0"));
        assert!(report.no_longer_holds(&report.failed.clone(), "2.0"));
        // The very same, on the engine version before: until a newer one runs it.
        report.failed = setup("1");
        report.went_back_to = Some("1.0".into());
        assert!(!report.no_longer_holds(&setup("1"), "1.0"));
        assert!(report.no_longer_holds(&setup("1"), "3.0"));
        // Nothing ran, and now it does.
        report.running = None;
        report.went_back_to = None;
        assert!(report.no_longer_holds(&setup("1"), "2.0"));
    }

    #[test]
    fn settings_an_engine_no_longer_takes_are_left_out() {
        let e = Engine::parse(include_str!("../../../engines/halogen.json")).unwrap();
        let mut c = choice("qwen3.8-27b", "65536");
        c.settings.insert("HALOGEN_GONE".into(), "1".into());
        c.settings.insert("HALOGEN_KV8".into(), "maybe".into());
        c.extra.insert("HALOGEN_ROPE_YARN".into(), "2".into());
        c.extra.insert("PATH".into(), "/".into());
        c.npu_models = vec!["gone".into(), "decider-0.8b".into()];
        let got = still_good(&e, c);
        assert_eq!(got.settings, choice("qwen3.8-27b", "65536").settings);
        assert_eq!(got.extra.keys().collect::<Vec<_>>(), ["HALOGEN_ROPE_YARN"]);
        assert_eq!(got.npu_models, ["decider-0.8b"]);
    }

    #[test]
    fn a_damaged_file_is_not_an_empty_one() {
        let dir = std::env::temp_dir().join(format!("halos-r-{}", system::random_hex(6).unwrap()));
        assert_eq!(load(&dir).unwrap(), Remembered::default());
        change(&dir, |r| {
            r.entry("halogen", "a").saves.push(Save {
                id: "1".into(),
                name: "Long".into(),
                choice: choice("a", "1"),
                at: 5,
            });
        })
        .unwrap();
        assert_eq!(
            load(&dir).unwrap().of("halogen", "a").unwrap().saves.len(),
            1
        );
        fs::write(file(&dir), "{").unwrap();
        assert!(load(&dir).is_err());
        assert!(change(&dir, |r| r.report = None).is_err());
        assert_eq!(fs::read_to_string(file(&dir)).unwrap(), "{");
        fs::remove_dir_all(dir).unwrap();
    }
}
