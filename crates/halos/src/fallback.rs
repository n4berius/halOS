//! What to start when a start didn't work: the same model the way it last worked, and then the model
//! that worked last before it. Each is tried once, so that it can't go round in circles.

use std::collections::BTreeMap;

use crate::adapters::{self, Adapter};
use crate::config::{Choice, Config};
use crate::remember::{Remembered, Setup, Worked};

/// What an engine is set to now.
pub fn current(conf: &Config, all: &[Adapter], engine: &str) -> Setup {
    let choice = conf.engines.get(engine).cloned().unwrap_or_default();
    let model = choice.model.as_deref();
    Setup {
        engine: engine.into(),
        adapters: model.map(|m| adapters::strengths(all, m)),
        choice,
    }
}

/// What setting up a step changed, so that it can be put back if the step doesn't start either.
#[derive(Debug)]
pub struct Undo {
    engine: String,
    /// The engine's settings, before and after.
    before: Option<Choice>,
    wrote: Choice,
    active: Option<String>,
    adapters: Option<Changed>,
}

/// The adapters of the model, before and after.
#[derive(Debug)]
struct Changed {
    model: String,
    was: BTreeMap<String, f64>,
    now: BTreeMap<String, f64>,
}

/// Sets the engine up to start with `setup`.
pub fn apply(conf: &mut Config, all: &mut [Adapter], setup: &Setup) -> Undo {
    let active = conf.active.clone();
    // Never one that was uninstalled: `plan` leaves those out.
    conf.choose(&setup.engine);
    let before = conf
        .engines
        .insert(setup.engine.clone(), setup.choice.clone());
    let changed = setup
        .choice
        .model
        .as_ref()
        .zip(setup.adapters.as_ref())
        .and_then(|(model, on)| {
            let was = adapters::strengths(all, model);
            adapters::set_strengths(all, model, on);
            let now = adapters::strengths(all, model);
            (was != now).then(|| Changed {
                model: model.clone(),
                was,
                now,
            })
        });
    Undo {
        engine: setup.engine.clone(),
        before,
        wrote: setup.choice.clone(),
        active,
        adapters: changed,
    }
}

/// Puts back what [`apply`] changed. What somebody changed since stays as they have it.
pub fn undo(conf: &mut Config, all: &mut [Adapter], u: Undo) {
    if conf.engines.get(&u.engine) == Some(&u.wrote) {
        match u.before {
            Some(before) => conf.engines.insert(u.engine.clone(), before),
            None => conf.engines.remove(&u.engine),
        };
        if conf.active.as_deref() == Some(u.engine.as_str()) {
            conf.active = u.active;
        }
    }
    if let Some(c) = u.adapters
        && adapters::strengths(all, &c.model) == c.now
    {
        adapters::set_strengths(all, &c.model, &c.was);
    }
}

/// Whether the engine is still set up to run `setup`. Else somebody stopped it or chose something
/// else meanwhile, and that counts.
pub fn in_place(conf: &Config, setup: &Setup) -> bool {
    conf.active.as_deref() == Some(setup.engine.as_str())
        && conf.engines.get(&setup.engine).cloned().unwrap_or_default() == setup.choice
}

/// The earlier engine version to try a model with, when it doesn't start on `version`: the one it
/// worked with. Only where no model has worked with this version: else it isn't the engine that is
/// broken, and going back would change what the others run on.
pub fn back_to(r: &Remembered, engine: &str, model: &str, version: &str) -> Option<String> {
    let worked_here = r.models.iter().any(|(k, m)| {
        k.split_once('/').is_some_and(|(e, _)| e == engine)
            && m.worked
                .as_ref()
                .is_some_and(|w| w.engine_version == version)
    });
    let w = r.of(engine, model)?.worked.as_ref()?;
    (!w.engine_version.is_empty() && !worked_here).then(|| w.engine_version.clone())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// The model that failed, the way it last worked. Else it is another model.
    pub own: bool,
    pub setup: Setup,
}

/// What to try, in order, after `tried` didn't start on version `version` of its engine.
///
/// `other_files` says that the model can be started with other files than it just was: an update of
/// it that never ran can be taken back, or its engine can go back to a version it worked with.
/// `usable` says whether a setup can be started here now, without downloading anything.
pub fn plan(
    r: &Remembered,
    tried: &Setup,
    version: &str,
    other_files: bool,
    usable: impl Fn(&Setup) -> bool,
) -> Vec<Step> {
    let Some(key) = tried.key() else {
        return Vec::new();
    };
    // Exactly what ran last, started again: nothing about it changed, so something else is wrong,
    // and another model in its place wouldn't help.
    if let Some((last, w)) = r.newest()
        && w.at > 0
        && last == key
        && !other_files
        && same(w, tried)
        && (w.engine_version.is_empty() || w.engine_version == version)
    {
        return Vec::new();
    }
    let mut steps = Vec::new();
    let worked = r.models.get(&key).and_then(|m| m.worked.as_ref());
    let own = worked.map_or_else(|| tried.clone(), |w| setup(&tried.engine, w, tried));
    if (own != *tried || other_files) && usable(&own) {
        steps.push(Step {
            own: true,
            setup: own,
        });
    }
    let mut others: Vec<(&str, &Worked)> = r
        .models
        .iter()
        .filter(|(k, _)| **k != key)
        .filter_map(|(k, m)| Some((k.split_once('/')?.0, m.worked.as_ref()?)))
        .collect();
    others.sort_by_key(|(_, w)| std::cmp::Reverse(w.at));
    let before = others
        .into_iter()
        // Its adapters stay as they are now: one turned off since it ran stays off.
        .map(|(engine, w)| Setup {
            engine: engine.into(),
            choice: w.choice.clone(),
            adapters: None,
        })
        .find(|s| usable(s));
    steps.extend(before.map(|setup| Step { own: false, setup }));
    steps
}

/// What a start that an app's request caused may try: the model's own settings as they last
/// worked, and nothing else. No other model, and adapters and models on the NPU stay as they are.
pub fn settings_only(steps: Vec<Step>, tried: &Setup) -> Vec<Step> {
    let as_asked = |step: Step| {
        let mut setup = step.setup;
        setup.adapters = tried.adapters.clone();
        setup.choice.npu_models = tried.choice.npu_models.clone();
        Step { own: true, setup }
    };
    steps
        .into_iter()
        .filter(|s| s.own)
        .map(as_asked)
        .filter(|s| s.setup != *tried)
        .collect()
}

/// How a model last worked, on the engine that just failed with it.
fn setup(engine: &str, w: &Worked, tried: &Setup) -> Setup {
    Setup {
        engine: engine.into(),
        choice: w.choice.clone(),
        adapters: w.adapters.clone().or_else(|| tried.adapters.clone()),
    }
}

fn same(w: &Worked, s: &Setup) -> bool {
    w.choice == s.choice && (w.adapters.is_none() || w.adapters == s.adapters)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::config::Choice;

    fn setup(model: &str, context: &str) -> Setup {
        Setup {
            engine: "halogen".into(),
            choice: Choice {
                model: Some(model.into()),
                settings: BTreeMap::from([("HALOGEN_CTX".into(), context.into())]),
                ..Default::default()
            },
            adapters: Some(BTreeMap::new()),
        }
    }

    fn ran(all: &[(&str, &str)]) -> Remembered {
        let mut r = Remembered::default();
        for (at, (model, context)) in all.iter().enumerate() {
            r.worked(&setup(model, context), "1.0", at as u64 + 1);
        }
        r
    }

    fn tried(r: &Remembered, s: &Setup, other_files: bool) -> Vec<(bool, String, String)> {
        plan(r, s, "1.0", other_files, |_| true)
            .into_iter()
            .map(|step| {
                let c = step.setup.choice;
                (
                    step.own,
                    c.model.unwrap(),
                    c.settings["HALOGEN_CTX"].clone(),
                )
            })
            .collect()
    }

    fn step(own: bool, model: &str, context: &str) -> (bool, String, String) {
        (own, model.into(), context.into())
    }

    #[test]
    fn a_new_model_that_fails_gives_way_to_the_one_before() {
        let r = ran(&[("a", "1"), ("b", "1")]);
        assert_eq!(
            tried(&r, &setup("new", "1"), false),
            [step(false, "b", "1")]
        );
    }

    #[test]
    fn the_model_before_keeps_the_adapters_it_has_now() {
        let mut r = Remembered::default();
        let mut with = setup("a", "1");
        with.adapters = Some(BTreeMap::from([("x".into(), 1.0)]));
        r.worked(&with, "1.0", 1);
        // "x" may have been turned off for "a" since: None leaves the adapters alone.
        let steps = plan(&r, &setup("new", "1"), "1.0", false, |_| true);
        assert_eq!((steps[0].own, &steps[0].setup.adapters), (false, &None));
    }

    #[test]
    fn a_model_that_worked_is_first_tried_the_way_it_did() {
        let r = ran(&[("a", "1"), ("b", "1")]);
        assert_eq!(
            tried(&r, &setup("a", "9"), false),
            [step(true, "a", "1"), step(false, "b", "1")]
        );
        // The same settings as before: there is nothing else to try them with.
        assert_eq!(tried(&r, &setup("a", "1"), false), [step(false, "b", "1")]);
        // Changed settings of the model that runs.
        assert_eq!(
            tried(&r, &setup("b", "9"), false),
            [step(true, "b", "1"), step(false, "a", "1")]
        );
    }

    #[test]
    fn what_ran_last_is_left_alone_when_it_fails_to_start_again() {
        let r = ran(&[("a", "1"), ("b", "1")]);
        assert_eq!(tried(&r, &setup("b", "1"), false), []);
        // Unless its files changed since, or the engine did.
        assert_eq!(
            tried(&r, &setup("b", "1"), true),
            [step(true, "b", "1"), step(false, "a", "1")]
        );
        assert_eq!(plan(&r, &setup("b", "1"), "2.0", false, |_| true).len(), 1);
        // Or an adapter was turned on for it.
        let mut with = setup("b", "1");
        with.adapters = Some(BTreeMap::from([("x".into(), 1.0)]));
        assert_eq!(
            tried(&r, &with, false),
            [step(true, "b", "1"), step(false, "a", "1")]
        );
    }

    #[test]
    fn an_update_of_a_model_that_never_ran_is_taken_back_first() {
        let r = ran(&[("a", "1")]);
        assert_eq!(
            tried(&r, &setup("new", "1"), true),
            [step(true, "new", "1"), step(false, "a", "1")]
        );
    }

    #[test]
    fn a_request_only_gets_the_settings_tried_again() {
        let r = ran(&[("a", "1"), ("b", "1")]);
        let mut with = setup("a", "9");
        with.adapters = Some(BTreeMap::from([("x".into(), 1.0)]));
        with.choice.npu_models = vec!["n".into()];
        let steps = settings_only(plan(&r, &with, "1.0", false, |_| true), &with);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].setup.choice.settings["HALOGEN_CTX"], "1");
        assert_eq!(steps[0].setup.adapters, with.adapters);
        assert_eq!(steps[0].setup.choice.npu_models, ["n"]);
        // Only an adapter differs: there is nothing else to try.
        let mut with = setup("a", "1");
        with.adapters = Some(BTreeMap::from([("x".into(), 1.0)]));
        let steps = plan(&r, &with, "1.0", false, |_| true);
        assert_eq!(settings_only(steps, &with), []);
    }

    #[test]
    fn what_was_set_up_for_a_step_can_be_put_back() {
        let mut conf = Config {
            active: Some("llama".into()),
            ..Default::default()
        };
        conf.engines
            .insert("llama".into(), setup("new", "1").choice);
        let mut all = vec![Adapter {
            id: "x".into(),
            format: crate::engine::AdapterFormat::Peft,
            name: "X".into(),
            repo: "r".into(),
            revision: String::new(),
            base: String::new(),
            refusals_removed: false,
            size: 0,
            on: BTreeMap::from([("a".into(), 0.5)]),
        }];
        let (before, adapters_before) = (conf.clone(), all.clone());
        let u = apply(&mut conf, &mut all, &setup("a", "2"));
        assert_eq!(conf.active.as_deref(), Some("halogen"));
        assert_eq!(current(&conf, &all, "halogen"), setup("a", "2"));
        undo(&mut conf, &mut all, u);
        assert_eq!(
            (conf.clone(), all.clone()),
            (before.clone(), adapters_before)
        );
        // Chosen anew meanwhile: that stays.
        let u = apply(&mut conf, &mut all, &setup("a", "2"));
        conf.engines
            .insert("halogen".into(), setup("c", "3").choice);
        all[0].on.insert("a".into(), 1.5);
        undo(&mut conf, &mut all, u);
        assert_eq!(conf.engines["halogen"], setup("c", "3").choice);
        assert_eq!(all[0].on["a"], 1.5);
    }

    #[test]
    fn what_somebody_stopped_or_changed_meanwhile_is_no_longer_in_place() {
        let mut conf = Config {
            active: Some("halogen".into()),
            ..Default::default()
        };
        conf.engines
            .insert("halogen".into(), setup("a", "1").choice);
        assert!(in_place(&conf, &setup("a", "1")));
        assert!(!in_place(&conf, &setup("a", "2")));
        conf.stop();
        assert!(!in_place(&conf, &setup("a", "1")));
    }

    #[test]
    fn an_engine_goes_back_only_where_nothing_worked_on_the_new_version() {
        let mut r = ran(&[("a", "1"), ("b", "1")]);
        assert_eq!(back_to(&r, "halogen", "a", "2.0").as_deref(), Some("1.0"));
        // Never ran, so there is no version it is known to work with.
        assert_eq!(back_to(&r, "halogen", "new", "2.0"), None);
        r.worked(&setup("b", "1"), "2.0", 9);
        assert_eq!(back_to(&r, "halogen", "a", "2.0"), None);
    }

    #[test]
    fn only_what_can_be_started_is_tried() {
        let r = ran(&[("a", "1"), ("b", "1"), ("c", "1")]);
        let steps = plan(&r, &setup("new", "1"), "1.0", false, |s| {
            s.choice.model.as_deref() != Some("c")
        });
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].setup.choice.model.as_deref(), Some("b"));
        assert_eq!(plan(&r, &setup("new", "1"), "1.0", false, |_| false), []);
        // And where nothing ran yet, there is nothing to go back to.
        assert_eq!(tried(&Remembered::default(), &setup("new", "1"), false), []);
    }
}
