//! A short test after a model or engine update, next to the same test from before it. An update
//! that is slower or answers worse is pointed out, with a way back. halOS never goes back by
//! itself for this: an update that doesn't start at all is `newer::revert_failed`'s job.
//!
//! The test before runs right before the switch, while the version before still runs. The one
//! after waits until nobody uses the model.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::system::write_file;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::Admin;
use crate::measure::{self, Measured, Stamp, Stopped};
use crate::{Body, Shared, engines, newer, updates};

/// Speed has to drop by this much, twice in a row, to count. Runs of the same setup differ by a
/// few percent.
const SLOWER: f64 = 0.85;
/// Fewer right answers than before by this many counts. One can be chance.
const FEWER_RIGHT: u32 = 2;
/// Room for a model that thinks first.
const ANSWER_TOKENS: u32 = 2000;
/// How long to leave it after the model was in use.
const AGAIN_S: u64 = 60;

/// A question, and what a right answer has in it.
const QUESTIONS: [(&str, &str); 8] = [
    ("What is 17 times 23? Answer with the number only.", "391"),
    (
        "What is the capital of Japan? Answer with one word.",
        "tokyo",
    ),
    (
        "Spell the word \"planet\" backwards. Answer with that only.",
        "tenalp",
    ),
    (
        "Which number comes next: 2, 4, 8, 16? Answer with the number only.",
        "32",
    ),
    (
        "What is the chemical symbol for gold? Answer with the symbol only.",
        "au",
    ),
    (
        "Anna is taller than Ben. Ben is taller than Carl. Who is the shortest? Answer with the name only.",
        "carl",
    ),
    (
        "How many days are in a leap year? Answer with the number only.",
        "366",
    ),
    (
        "Translate the French word \"chien\" into English. Answer with one word.",
        "dog",
    ),
];

#[derive(Default)]
pub struct Check {
    /// Held while the file is changed.
    file: Mutex<()>,
    running: AtomicBool,
    cancel: AtomicBool,
    /// Not before this time, after the model was in use.
    not_before: Mutex<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Sample {
    measured: Measured,
    right: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Verdict {
    Same,
    Worse,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Update {
    /// From one version of the engine to another.
    Engine { from: String, to: String },
    /// A newer version of the model. It runs once the engine started after this time.
    Model { swapped: u64 },
}

#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    engine: String,
    engine_name: String,
    model: String,
    model_name: String,
    update: Update,
    before: Option<Sample>,
    #[serde(default)]
    after: Option<Sample>,
    #[serde(default)]
    verdict: Option<Verdict>,
    #[serde(default)]
    why: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    pending: Option<Pending>,
    /// The last test of each model, for an update that comes while it doesn't run.
    #[serde(default)]
    last: BTreeMap<String, Sample>,
}

fn path(app: &App) -> PathBuf {
    app.env.secure.join("update-check.json")
}

fn read(app: &App) -> Store {
    let text = fs::read_to_string(path(app)).ok();
    text.and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn change(app: &App, f: impl FnOnce(&mut Store)) {
    let _held = lock(&app.check.file);
    let mut store = read(app);
    f(&mut store);
    let done = serde_json::to_vec(&store)
        .map_err(anyhow::Error::from)
        .and_then(|text| write_file(&path(app), &text, 0o600));
    if let Err(e) = done {
        eprintln!("halosd: the check after an update: {e:#}");
    }
}

/// The engine and model that run now, if the model writes text.
fn running(app: &App) -> Option<(String, String, String, String)> {
    let (e, _) = engines::running(app)?;
    if engines::makes_other(app).is_some() {
        return None;
    }
    let model = app.config().ok()?.engines.get(&e.id)?.model.clone()?;
    let name = e.model(&model).ok()?.name.clone();
    Some((e.id.clone(), e.name.clone(), model, name))
}

/// Runs the test. None: someone uses the model, it was called off, or it failed.
fn take(app: &App, cancel: &AtomicBool) -> Result<Sample, Stopped> {
    let _claim = measure::claim(app).ok_or(Stopped::Busy)?;
    let measured = measure::quick(app, cancel)?;
    let mut right = 0;
    for (question, answer) in QUESTIONS {
        if cancel.load(Ordering::Relaxed) {
            return Err(Stopped::Cancelled);
        }
        let reply = measure::reply(app, question, ANSWER_TOKENS).map_err(Stopped::Failed)?;
        right += u32::from(says(&reply, answer));
    }
    Ok(Sample { measured, right })
}

/// Whether the reply has the answer as a word of its own.
fn says(reply: &str, answer: &str) -> bool {
    reply
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word == answer)
}

/// The engine and model that are set up to run, running or not, if the model writes text.
fn chosen(app: &App) -> Option<(String, String, String, String)> {
    let conf = app.config().ok()?;
    let e = app.engine(conf.current()?).ok()?;
    let model = conf.engines.get(&e.id)?.model.clone()?;
    let m = e.model(&model).ok()?;
    if m.makes().is_some() {
        return None;
    }
    let name = m.name.clone();
    Some((e.id.clone(), e.name.clone(), model, name))
}

/// Called right before an update takes the place of what runs: tests what is there now. Waits for
/// the test, a minute or two. `engine` and `model` say what is updated. An update goes ahead
/// whether or not the test can run.
pub fn before(app: &App, engine: Option<(&str, &str)>, model: Option<&str>) {
    let Some((engine_id, engine_name, model_id, model_name)) = chosen(app) else {
        return;
    };
    if engine.is_some_and(|e| e.0 != engine_id) || model.is_some_and(|m| m != model_id) {
        return;
    }
    let update = match engine {
        Some((_, to)) => {
            // Stopped: the version that was kept to go back to.
            let ran = engines::running_version(app, &engine_id);
            let kept = || updates::previous_engine(app, &engine_id).map(|e| e.version);
            let Some(from) = ran.or_else(kept) else {
                return;
            };
            if from == to {
                return;
            }
            Update::Engine {
                from,
                to: to.into(),
            }
        }
        None => Update::Model { swapped: now() },
    };
    // One that goes on would be in the way.
    app.check.cancel.store(true, Ordering::Relaxed);
    let runs = running(app).is_some_and(|r| r.0 == engine_id && r.2 == model_id);
    let sample = runs
        .then(|| take(app, &AtomicBool::new(false)))
        .and_then(|taken| {
            taken
                .map_err(|e| {
                    if let Stopped::Failed(e) = e {
                        eprintln!("halosd: the check before an update: {e:#}");
                    }
                })
                .ok()
        })
        .or_else(|| {
            // An earlier one, if it was of the same version.
            read(app).last.remove(&model_id).filter(|s| match &update {
                Update::Engine { from, .. } => s.measured.stamp.engine_version == *from,
                Update::Model { .. } => false,
            })
        });
    let update = match update {
        // From when the new files are there, not from when the test began.
        Update::Model { .. } => Update::Model { swapped: now() },
        other => other,
    };
    change(app, |s| {
        if let Some(sample) = &sample {
            s.last.insert(model_id.clone(), sample.clone());
        }
        s.pending = Some(Pending {
            engine: engine_id,
            engine_name,
            model: model_id,
            model_name,
            update,
            before: sample,
            after: None,
            verdict: None,
            why: String::new(),
        });
    });
}

/// Whether the updated version is what runs now.
fn new_one_runs(app: &App, p: &Pending) -> bool {
    let Some((engine, _, model, _)) = running(app) else {
        return false;
    };
    if engine != p.engine || model != p.model {
        return false;
    }
    match &p.update {
        Update::Engine { to, .. } => {
            engines::running_version(app, &engine).is_some_and(|v| v == *to)
        }
        Update::Model { swapped } => engines::running_since(app).is_some_and(|t| t >= *swapped),
    }
}

/// Whether the update was taken back or replaced meanwhile, so there is nothing to check.
fn gone(app: &App, p: &Pending) -> bool {
    match &p.update {
        Update::Engine { to, .. } => app.engine(&p.engine).map_or(true, |e| e.version != *to),
        Update::Model { .. } => {
            newer::previous_size(app, &p.model).is_none() && p.verdict.is_none()
        }
    }
}

/// Whether two tests ran the same setup, apart from the version that was updated.
fn comparable(before: &Stamp, after: &Stamp) -> bool {
    let mut after = after.clone();
    after.engine_version.clone_from(&before.engine_version);
    after.revision.clone_from(&before.revision);
    after == *before
}

fn slower(before: &Measured, after: &Measured) -> bool {
    after.write_tps < before.write_tps * SLOWER || after.read_tps < before.read_tps * SLOWER
}

fn worse(before: &Sample, after: &Sample) -> bool {
    slower(&before.measured, &after.measured) || after.right + FEWER_RIGHT <= before.right
}

/// Looks whether the test after an update can run, and starts it. Called every two seconds.
pub fn tick(app: &Shared) {
    if app.check.running.load(Ordering::Relaxed) || now() < *lock(&app.check.not_before) {
        return;
    }
    let Some(p) = read(app).pending.filter(|p| p.verdict.is_none()) else {
        return;
    };
    if gone(app, &p) {
        change(app, |s| s.pending = None);
        return;
    }
    if !new_one_runs(app, &p) || crate::machine::busy(app) {
        return;
    }
    if app.check.running.swap(true, Ordering::Relaxed) {
        return;
    }
    app.check.cancel.store(false, Ordering::Relaxed);
    let app = app.clone();
    std::thread::spawn(move || {
        after(&app, p);
        app.check.running.store(false, Ordering::Relaxed);
    });
}

fn after(app: &App, p: Pending) {
    let done = match &p.before {
        None => Ok((
            None,
            Verdict::Unknown,
            "The model couldn’t be tested before the update, so there is nothing to compare with.",
        )),
        Some(before) => take(app, &app.check.cancel).and_then(|mut after| {
            if !comparable(&before.measured.stamp, &after.measured.stamp) {
                return Ok((
                    Some(after),
                    Verdict::Unknown,
                    "The settings changed since the test before, so the two don’t compare.",
                ));
            }
            // Slower once can be chance, so the better of two counts.
            if slower(&before.measured, &after.measured) {
                let again = take(app, &app.check.cancel)?;
                after.measured.write_tps = after.measured.write_tps.max(again.measured.write_tps);
                after.measured.read_tps = after.measured.read_tps.max(again.measured.read_tps);
                after.right = after.right.max(again.right);
            }
            let verdict = if worse(before, &after) {
                Verdict::Worse
            } else {
                Verdict::Same
            };
            Ok((Some(after), verdict, ""))
        }),
    };
    match done {
        Ok((sample, verdict, why)) => change(app, |s| {
            if let Some(sample) = &sample {
                s.last.insert(p.model.clone(), sample.clone());
            }
            // Skipped or replaced while the test ran.
            if let Some(now) = &mut s.pending
                && now.update == p.update
                && now.model == p.model
            {
                now.after = sample;
                now.verdict = Some(verdict);
                now.why = why.into();
            }
        }),
        Err(e) => {
            if let Stopped::Failed(e) = e {
                eprintln!("halosd: the check after an update: {e:#}");
            }
            *lock(&app.check.not_before) = now() + AGAIN_S;
        }
    }
}

/// What "Go back" would bring back, if it is still on this machine.
fn back_to(app: &App, p: &Pending) -> Option<String> {
    match &p.update {
        Update::Engine { from, .. } => {
            updates::previous_is(app, &p.engine, from).then(|| format!("{} {from}", p.engine_name))
        }
        Update::Model { .. } => {
            newer::previous_size(app, &p.model).map(|_| "the version before".into())
        }
    }
}

/// For the page. Null: there is nothing to say.
pub fn status(app: &App) -> Value {
    let Some(p) = read(app).pending else {
        return Value::Null;
    };
    let state = match p.verdict {
        Some(Verdict::Same) => "same",
        Some(Verdict::Worse) => "worse",
        Some(Verdict::Unknown) => "unknown",
        None if app.check.running.load(Ordering::Relaxed) => "checking",
        None if new_one_runs(app, &p) => "waiting",
        // Not yet in use: nothing to show.
        None => return Value::Null,
    };
    let update = match &p.update {
        Update::Engine { from, to } => format!("{} {from} to {to}", p.engine_name),
        Update::Model { .. } => format!("a newer {}", p.model_name),
    };
    let rows = match (&p.before, &p.after) {
        (Some(b), Some(a)) if p.verdict != Some(Verdict::Unknown) => rows(b, a),
        _ => vec![],
    };
    json!({
        "state": state, "model": p.model_name, "update": update, "why": p.why, "rows": rows,
        "back_to": back_to(app, &p),
    })
}

fn rows(b: &Sample, a: &Sample) -> Vec<Value> {
    let row = |label: &str, unit: &str, before: f64, now: f64, of: Option<usize>, worse: bool| json!({ "label": label, "unit": unit, "before": before, "now": now, "of": of, "worse": worse });
    let (bm, am) = (&b.measured, &a.measured);
    vec![
        row(
            "Writing",
            "tokens a second",
            bm.write_tps,
            am.write_tps,
            None,
            am.write_tps < bm.write_tps * SLOWER,
        ),
        row(
            "Reading",
            "tokens a second",
            bm.read_tps,
            am.read_tps,
            None,
            am.read_tps < bm.read_tps * SLOWER,
        ),
        row(
            "Wait for first word",
            "s",
            bm.first_token_s,
            am.first_token_s,
            None,
            false,
        ),
        row(
            "Test questions right",
            "",
            f64::from(b.right),
            f64::from(a.right),
            Some(QUESTIONS.len()),
            a.right + FEWER_RIGHT <= b.right,
        ),
    ]
}

/// The name of a model that does worse since its update, for the bell: an id, and the name.
pub fn alert(app: &App) -> Option<(String, String)> {
    let p = read(app)
        .pending
        .filter(|p| p.verdict == Some(Verdict::Worse))?;
    let which = match &p.update {
        Update::Engine { to, .. } => format!("{}-{to}", p.engine),
        Update::Model { swapped } => format!("{}-{swapped}", p.model),
    };
    Some((which, p.model_name))
}

#[derive(Deserialize)]
pub struct Reply {
    /// To the version before. Otherwise the update is kept.
    back: bool,
}

pub async fn answer(
    State(app): State<Shared>,
    _: Admin,
    Body(r): Body<Reply>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let Some(p) = read(&app).pending else {
            return refuse(StatusCode::NOT_FOUND, "There is no update to answer for.");
        };
        app.check.cancel.store(true, Ordering::Relaxed);
        if r.back {
            if back_to(&app, &p).is_none() {
                return refuse(
                    StatusCode::CONFLICT,
                    "The version before is no longer on this machine.",
                );
            }
            match &p.update {
                Update::Engine { .. } => updates::go_back(app.clone(), p.engine.clone())?,
                Update::Model { .. } => newer::back_to_before(&app, &p.model)?,
            }
        }
        change(&app, |s| s.pending = None);
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_counts_only_as_a_word_of_its_own() {
        assert!(says("The answer is 391.", "391"));
        assert!(says("**Au**", "au"));
        assert!(!says("3910", "391"));
        assert!(!says("because", "au"));
    }
}
