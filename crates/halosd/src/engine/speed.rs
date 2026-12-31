//! A speed test of the running model, so that settings can be compared on this very machine.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::power;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, now, refuse, sentence};
use crate::auth::Admin;
use crate::measure::{self, Running, Timing, rate, text};
use crate::{Shared, engines, machine, selftest};

/// Results that are kept, newest first.
const KEEP: usize = 20;
/// Words in the text to read. A model that can't take the long one gets the short one.
const LENGTHS: [usize; 2] = [6000, 1500];
const WRITE_TOKENS: u32 = 400;

#[derive(Default)]
pub struct Speed {
    /// What the test does now. None: no test runs.
    step: Mutex<Option<&'static str>>,
    error: Mutex<String>,
    /// Somebody measures the model, or keeps it for that. See [`measure::claim`].
    pub(crate) claimed: AtomicBool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Score {
    at: u64,
    engine: String,
    version: String,
    model: String,
    /// Whether models on the NPU ran beside it.
    npu: bool,
    power: Option<String>,
    iommu: bool,
    read_tps: f64,
    read_tokens: u64,
    write_tps: f64,
    write_tokens: u64,
    /// The engine didn't say how fast it was, so halOS timed its reply.
    #[serde(default)]
    timed: bool,
    /// Reading texts of other lengths: (tokens, tokens a second).
    #[serde(default)]
    lengths: Vec<(u64, f64)>,
    /// Writing for several at once: (requests, tokens a second in all).
    #[serde(default)]
    together: Vec<(u64, f64)>,
}

/// Nothing cancels the speed test.
static NEVER: AtomicBool = AtomicBool::new(false);

fn run(app: &App) -> Result<()> {
    // The numbers are the first model's alone.
    crate::second::release(app);
    let (e, _) = engines::running(app).context("no model is running. Start one first")?;
    let summary = engines::summary(app, &e);
    let engine = measure::connect(app)?;
    let step = |s| *lock(&app.speed.step) = Some(s);

    // The better of two: something else can slow one down, and nothing speeds one up.
    step("Reading a long text");
    let mut read: Option<(f64, u64)> = None;
    let mut timed = false;
    for words in LENGTHS {
        for _ in 0..2 {
            if let Some(t) = engine.ask(&text(words)?, 1, &NEVER)?
                && let Some(r) = rate(t.read)
                && read.is_none_or(|(best, _)| r > best)
            {
                read = Some((r, t.read.0));
                timed |= t.timed;
            }
        }
        if read.is_some() {
            break;
        }
    }
    let (read_tps, read_tokens) = read.context("the engine refused the text to read")?;

    step("Writing a story");
    let mut write: Option<(f64, u64)> = None;
    for who in ["a lighthouse keeper", "a clockmaker"] {
        let t = engine.ask(
            &format!("Write a long story about {who}."),
            WRITE_TOKENS,
            &NEVER,
        )?;
        if let Some(t) = t
            && let Some(r) = rate(t.write)
            && write.is_none_or(|(best, _)| r > best)
        {
            write = Some((r, t.write.0));
            timed |= t.timed;
        }
    }
    let (write_tps, write_tokens) = write.context("the engine wrote nothing")?;

    step("Reading texts of other lengths");
    let mut lengths = Vec::new();
    for words in OTHER {
        // One that is too long for the model's settings ends the list.
        let Some(t) = engine.ask(&text(words)?, 1, &NEVER)? else {
            break;
        };
        if let Some(r) = rate(t.read) {
            lengths.push((t.read.0, r));
        }
    }

    step("Writing for several at once");
    let mut together = Vec::new();
    for n in TOGETHER {
        match at_once(&engine, n)? {
            Some(r) => together.push((n, r)),
            None => break,
        }
    }

    let npu = app
        .config()?
        .engines
        .get(&e.id)
        .is_some_and(|c| !c.npu_models.is_empty());
    let score = Score {
        at: now(),
        engine: e.name.clone(),
        version: summary.version.clone(),
        model: summary
            .model
            .and_then(|m| Some(m["name"].as_str()?.to_owned()))
            .unwrap_or_default(),
        npu,
        power: power::status().mode.map(|m| m.name().to_owned()),
        iommu: Path::new("/sys/class/iommu")
            .read_dir()
            .is_ok_and(|mut d| d.next().is_some()),
        read_tps,
        read_tokens,
        write_tps,
        write_tokens,
        timed,
        lengths,
        together,
    };
    app.change_web(|w| {
        w.speed.insert(0, score);
        w.speed.truncate(KEEP);
        Ok(())
    })
    .map_err(|e| anyhow::anyhow!(e.1))
}

/// How fast this machine wrote when it was last tested.
pub fn latest_write(app: &App) -> Option<f64> {
    app.web(|w| w.speed.first().map(|s| s.write_tps))
        .ok()
        .flatten()
}

/// Words of the other texts to read: about 700, 3,000 and 16,000 tokens.
const OTHER: [usize; 3] = [500, 2500, 12000];
/// Requests at once, and the tokens each writes.
const TOGETHER: [u64; 3] = [2, 4, 8];
const EACH_TOKENS: u32 = 200;

/// Tokens a second of all of them, from the first question sent to the last answer done.
fn at_once(engine: &Running, n: u64) -> Result<Option<f64>> {
    let began = Instant::now();
    let replies: Vec<Result<Option<Timing>>> = std::thread::scope(|s| {
        let all: Vec<_> = (0..n)
            .map(|i| {
                s.spawn(move || {
                    engine.ask(
                        &format!("Write a long story, number {i}. {}", text(20)?),
                        EACH_TOKENS,
                        &NEVER,
                    )
                })
            })
            .collect();
        all.into_iter()
            .map(|t| {
                t.join()
                    .unwrap_or_else(|_| bail!("a request of the test failed"))
            })
            .collect()
    });
    let seconds = began.elapsed().as_secs_f64();
    let mut wrote = 0;
    for reply in replies {
        match reply? {
            // A timing of halOS's own leaves out the first token.
            Some(t) => wrote += t.write.0 + u64::from(t.timed),
            None => return Ok(None),
        }
    }
    Ok(rate((wrote, seconds)))
}

/// Whether a test runs now.
pub fn runs(app: &App) -> bool {
    lock(&app.speed.step).is_some() || measure::claimed(app)
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    let results = app.web(|w| w.speed.clone())?;
    Ok(Json(json!({
        "step": *lock(&app.speed.step), "error": *lock(&app.speed.error), "results": results,
    })))
}

pub async fn start(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        if engines::running(&app).is_none() {
            return refuse(StatusCode::CONFLICT, "No model is running. Start one first.");
        }
        if engines::makes_other(&app).is_some() {
            return refuse(
                StatusCode::CONFLICT,
                "The running model doesn't write text. The speed test is for models that write.",
            );
        }
        if machine::busy(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "The model is answering someone right now, which would spoil the test. Try again in a moment.",
            );
        }
        if crate::bench::runs(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "A benchmark runs. Pause it on the Quality tab, or try again when it is done.",
            );
        }
        if selftest::runs(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "The self-test is running. Try again when it is done.",
            );
        }
        let Some(claim) = measure::claim(&app) else {
            return refuse(StatusCode::CONFLICT, "A test is running already.");
        };
        // The thread below lets go of it.
        std::mem::forget(claim);
        *lock(&app.speed.step) = Some("Starting");
        lock(&app.speed.error).clear();
        std::thread::spawn(move || {
            let began = Instant::now();
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&app)))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("something went wrong inside halOS")));
            if let Err(e) = done {
                eprintln!("halosd: speed test, after {:?}: {e:#}", began.elapsed());
                *lock(&app.speed.error) = sentence(&e);
            }
            *lock(&app.speed.step) = None;
            app.speed.claimed.store(false, Ordering::SeqCst);
        });
        Ok(Json(json!({})))
    })
    .await
}

pub async fn clear(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    app.change_web(|w| {
        w.speed.clear();
        Ok(Json(json!({})))
    })
}
