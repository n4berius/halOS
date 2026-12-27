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
    /// The settings that last didn't start. An app's request doesn't load them by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Choice>,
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
    /// halOS saved it, before it changed what somebody had chosen. It doesn't count as one of the
    /// saved setups a model can hold.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_halos: bool,
}

/// The most setups saved for one model, and the longest name of one.
pub const MOST_SAVES: usize = 20;
pub const LONGEST_NAME: usize = 60;
/// The setup that halOS saves when it would else lose settings that somebody chose.
pub const SET_ASIDE: &str = "Your changes from before";

/// Whether two choices run the engine the same way, whatever the NPU does beside it.
fn same_settings(a: &Choice, b: &Choice) -> bool {
    a.settings == b.settings && a.extra == b.extra
}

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

    /// The settings an app's request loads a model with: the ones its engine is set to, else the
    /// ones it last worked with. Never ones that didn't start and weren't known to work before.
    /// None: the recommended ones.
    pub fn for_request(&self, conf: &Config, engine: &str, model: &str) -> Option<Choice> {
        let m = self.of(engine, model);
        let worked = m.and_then(|m| m.worked.as_ref()).map(|w| &w.choice);
        let failed = m.and_then(|m| m.failed.as_ref());
        conf.engines
            .get(engine)
            .filter(|c| c.model.as_deref() == Some(model))
            .filter(|c| {
                failed.is_none_or(|f| !same_settings(f, c))
                    || worked.is_some_and(|w| same_settings(w, c))
            })
            .or(worked)
            .cloned()
    }

    /// Notes settings that didn't start.
    pub fn did_not_start(&mut self, engine: &str, choice: &Choice) {
        if let Some(model) = &choice.model {
            self.entry(engine, model).failed = Some(choice.clone());
        }
    }

    /// Before halOS sets an engine up with `runs` by itself: settings of that model that somebody
    /// chose, and that would be lost by it, are saved where their owner finds them. Returns the id
    /// of that save.
    pub fn set_aside(
        &mut self,
        conf: &Config,
        engine: &str,
        runs: &Choice,
        id: String,
        at: u64,
    ) -> Option<String> {
        let model = runs.model.as_deref()?;
        let kept = self.settings(conf, engine, model)?;
        let nothing =
            kept.settings.is_empty() && kept.extra.is_empty() && kept.npu_models.is_empty();
        if nothing || kept == *runs {
            return None;
        }
        let saves = &mut self.entry(engine, model).saves;
        if saves.iter().any(|s| s.choice == kept) {
            return None;
        }
        // Only the one halOS made itself gives way to this one. A name somebody else took stays.
        saves.retain(|s| !s.by_halos);
        let name = (1..)
            .map(|n| match n {
                1 => SET_ASIDE.to_owned(),
                n => format!("{SET_ASIDE} ({n})"),
            })
            .find(|name| !saves.iter().any(|s| same_name(&s.name, name)))?;
        saves.insert(
            0,
            Save {
                id: id.clone(),
                name,
                choice: kept,
                at,
                by_halos: true,
            },
        );
        Some(id)
    }

    /// Notes that a setup started and answered.
    pub fn worked(&mut self, setup: &Setup, engine_version: &str, at: u64) {
        let Some(model) = &setup.choice.model else {
            return;
        };
        let m = self.entry(&setup.engine, model);
        // It starts after all.
        m.failed.take_if(|f| *f == setup.choice);
        m.worked = Some(Worked {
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
        for (key, mut theirs) in backup.models {
            // A backup is a file that can be changed by hand: only what is for this model is taken,
            // with strengths that an adapter can have.
            let Some((_, model)) = key.split_once('/') else {
                continue;
            };
            let own = |c: &Choice| c.model.as_deref() == Some(model);
            theirs.choice = theirs.choice.filter(own);
            theirs.failed = theirs.failed.filter(own);
            theirs.worked = theirs.worked.filter(|w| own(&w.choice));
            theirs.saves.retain(|s| own(&s.choice));
            if let Some(on) = theirs.worked.as_mut().and_then(|w| w.adapters.as_mut()) {
                on.retain(|_, strength| (0.0..=2.0).contains(strength));
            }
            let mine = self.models.entry(key).or_default();
            mine.choice = theirs.choice.or(mine.choice.take());
            mine.failed = mine.failed.take().or(theirs.failed);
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
    fn a_request_never_loads_what_did_not_start() {
        let mut r = Remembered::default();
        let mut conf = Config::default();
        conf.engines.insert("halogen".into(), choice("b", "1"));
        // Never ran, and failed: the recommended settings.
        r.stash("halogen", &choice("a", "9"));
        assert_eq!(r.for_request(&conf, "halogen", "a"), None);
        r.did_not_start("halogen", &choice("a", "9"));
        assert_eq!(r.for_request(&conf, "halogen", "a"), None);
        // It worked once: that, and not what failed since, also while the engine is set to it.
        let worked = |context: &str| Setup {
            engine: "halogen".into(),
            choice: choice("a", context),
            adapters: None,
        };
        r.worked(&worked("1"), "1.0", 1);
        assert_eq!(r.for_request(&conf, "halogen", "a"), Some(choice("a", "1")));
        conf.engines.insert("halogen".into(), choice("a", "9"));
        assert_eq!(r.for_request(&conf, "halogen", "a"), Some(choice("a", "1")));
        // A person still gets their own back.
        assert_eq!(r.settings(&conf, "halogen", "a"), Some(choice("a", "9")));
        // Chosen anew and not started yet: it is what the engine is set to, so it is used.
        conf.engines.insert("halogen".into(), choice("a", "5"));
        assert_eq!(r.for_request(&conf, "halogen", "a"), Some(choice("a", "5")));
        // And once it starts after all, it is no longer held against it.
        r.worked(&worked("9"), "1.0", 2);
        assert_eq!(r.of("halogen", "a").unwrap().failed, None);
    }

    #[test]
    fn what_somebody_chose_is_saved_before_halos_replaces_it() {
        let mut r = Remembered::default();
        let mut conf = Config::default();
        conf.engines.insert("halogen".into(), choice("a", "5"));
        let id = r.set_aside(&conf, "halogen", &choice("a", "1"), "x".into(), 7);
        assert_eq!(id.as_deref(), Some("x"));
        let saves = &r.of("halogen", "a").unwrap().saves;
        assert_eq!(
            (saves[0].name.as_str(), &saves[0].choice),
            (SET_ASIDE, &choice("a", "5"))
        );
        // Once is enough, and only the latest is kept.
        assert_eq!(
            r.set_aside(&conf, "halogen", &choice("a", "1"), "y".into(), 8),
            None
        );
        conf.engines.insert("halogen".into(), choice("a", "6"));
        r.set_aside(&conf, "halogen", &choice("a", "1"), "z".into(), 9);
        let saves = &r.of("halogen", "a").unwrap().saves;
        assert_eq!((saves.len(), saves[0].id.as_str()), (1, "z"));
        // A setup somebody saved under that name stays.
        r.entry("halogen", "a").saves[0].by_halos = false;
        conf.engines.insert("halogen".into(), choice("a", "7"));
        r.set_aside(&conf, "halogen", &choice("a", "1"), "v".into(), 9);
        let names: Vec<_> = r
            .of("halogen", "a")
            .unwrap()
            .saves
            .iter()
            .map(|s| s.name.clone())
            .collect();
        assert_eq!(names, [format!("{SET_ASIDE} (2)"), SET_ASIDE.to_owned()]);
        conf.engines.insert("halogen".into(), choice("a", "6"));
        // Nothing would be lost: it runs with them, or they are the recommended ones.
        assert_eq!(
            r.set_aside(&conf, "halogen", &choice("a", "6"), "w".into(), 9),
            None
        );
        let plain = Choice {
            model: Some("b".into()),
            ..Default::default()
        };
        r.stash("halogen", &plain);
        assert_eq!(
            r.set_aside(&conf, "halogen", &choice("b", "1"), "w".into(), 9),
            None
        );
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
            by_halos: false,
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
    fn a_backup_changed_by_hand_cannot_put_one_model_in_the_place_of_another() {
        let other = choice("b", "1");
        let mut backup = Remembered::default();
        backup.entry("halogen", "a").choice = Some(other.clone());
        backup.entry("halogen", "a").saves = vec![Save {
            id: "x".into(),
            name: "x".into(),
            choice: other.clone(),
            at: 0,
            by_halos: false,
        }];
        backup.entry("halogen", "a").worked = Some(Worked {
            choice: other,
            ..Default::default()
        });
        backup.entry("halogen", "c").worked = Some(Worked {
            choice: choice("c", "1"),
            adapters: Some(BTreeMap::from([("fine".into(), 1.0), ("far".into(), 9.0)])),
            ..Default::default()
        });
        let mut here = Remembered::default();
        here.merge(backup);
        let a = here.of("halogen", "a").unwrap();
        assert_eq!((&a.choice, &a.worked, a.saves.len()), (&None, &None, 0));
        let c = here.of("halogen", "c").unwrap().worked.as_ref().unwrap();
        assert_eq!(c.adapters, Some(BTreeMap::from([("fine".into(), 1.0)])));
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
                by_halos: false,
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
