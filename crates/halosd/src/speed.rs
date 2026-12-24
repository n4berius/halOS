//! A speed test of the running model, so that settings can be compared on this very machine.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::power;
use halos::system::random_hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, now, refuse, sentence};
use crate::auth::Admin;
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
}

/// What the engine measured for one request.
#[derive(Debug, PartialEq)]
struct Timing {
    read: (u64, f64),
    write: (u64, f64),
}

fn timing(answer: &Value) -> Option<Timing> {
    let t = &answer["timings"];
    let part = |n: &str, ms: &str| Some((t[n].as_u64()?, t[ms].as_f64()? / 1000.0));
    Some(Timing {
        read: part("prompt_n", "prompt_ms")?,
        write: part("predicted_n", "predicted_ms")?,
    })
}

fn rate((tokens, seconds): (u64, f64)) -> Option<f64> {
    (tokens > 0 && seconds > 0.0).then_some(tokens as f64 / seconds)
}

/// Text that no engine has seen before, so nothing of it comes from the prompt cache.
fn text(words: usize) -> Result<String> {
    const WORDS: [&str; 32] = [
        "river", "stone", "about", "green", "window", "carry", "seven", "music", "under", "paper",
        "light", "often", "garden", "table", "winter", "little", "people", "morning", "travel",
        "yellow", "second", "letter", "market", "quiet", "bridge", "summer", "number", "silver",
        "before", "island", "answer", "simple",
    ];
    let mut n = u64::from_str_radix(&random_hex(8)?, 16)? | 1;
    let mut out = String::new();
    for _ in 0..words {
        // xorshift: any order that differs each time will do.
        n ^= n << 13;
        n ^= n >> 7;
        n ^= n << 17;
        out += WORDS[(n >> 32) as usize % WORDS.len()];
        out.push(' ');
    }
    Ok(out)
}

struct Engine {
    agent: ureq::Agent,
    port: u16,
    key: String,
    model: String,
}

impl Engine {
    /// None: the text is too long for this model's settings.
    fn ask(&self, text: &str, tokens: u32) -> Result<Option<Timing>> {
        let mut answer = self
            .agent
            .post(format!(
                "http://127.0.0.1:{}/v1/chat/completions",
                self.port
            ))
            .header("Authorization", format!("Bearer {}", self.key))
            .header("Content-Type", "application/json")
            .send(
                json!({
                    "model": self.model, "stream": false, "max_tokens": tokens, "temperature": 0,
                    "messages": [{ "role": "user", "content": text }],
                })
                .to_string(),
            )
            .context("the engine didn't answer")?;
        if answer.status().as_u16() == 400 {
            return Ok(None);
        }
        if !answer.status().is_success() {
            bail!("the engine refused the test ({})", answer.status().as_u16());
        }
        let text = answer.body_mut().read_to_string()?;
        let v: Value = serde_json::from_str(&text).context("the engine's answer can't be read")?;
        timing(&v)
            .map(Some)
            .context("this engine doesn't say how fast it was")
    }
}

fn run(app: &App) -> Result<()> {
    let (e, key) = engines::running(app).context("no model is running. Start one first")?;
    let summary = engines::summary(app, &e);
    let engine = Engine {
        agent: ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(600)))
            .http_status_as_error(false)
            .proxy(None)
            .build()
            .into(),
        port: e.port,
        key,
        model: summary.model_name.clone(),
    };
    let step = |s| *lock(&app.speed.step) = Some(s);

    // The better of two: something else can slow one down, and nothing speeds one up.
    step("Reading a long text");
    let mut read: Option<(f64, u64)> = None;
    for words in LENGTHS {
        for _ in 0..2 {
            if let Some(t) = engine.ask(&text(words)?, 1)?
                && let Some(r) = rate(t.read)
                && read.is_none_or(|(best, _)| r > best)
            {
                read = Some((r, t.read.0));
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
        let t = engine.ask(&format!("Write a long story about {who}."), WRITE_TOKENS)?;
        if let Some(t) = t
            && let Some(r) = rate(t.write)
            && write.is_none_or(|(best, _)| r > best)
        {
            write = Some((r, t.write.0));
        }
    }
    let (write_tps, write_tokens) = write.context("the engine wrote nothing")?;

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
    };
    app.change_web(|w| {
        w.speed.insert(0, score);
        w.speed.truncate(KEEP);
        Ok(())
    })
    .map_err(|e| anyhow::anyhow!(e.1))
}

/// Whether a test runs now.
pub fn runs(app: &App) -> bool {
    lock(&app.speed.step).is_some()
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
        if engines::makes_audio(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "The running model makes audio. The speed test is for models that write.",
            );
        }
        if machine::busy(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "The model is answering someone right now, which would spoil the test. Try again in a moment.",
            );
        }
        if selftest::runs(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "The self-test is running. Try again when it is done.",
            );
        }
        {
            let mut s = lock(&app.speed.step);
            if s.is_some() {
                return refuse(StatusCode::CONFLICT, "A test is running already.");
            }
            *s = Some("Starting");
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_s_own_times_are_used() {
        let t = timing(&json!({ "timings": { "prompt_n": 8000, "prompt_ms": 4000.0,
            "predicted_n": 100, "predicted_ms": 2000.0 } }))
        .unwrap();
        assert_eq!((rate(t.read), rate(t.write)), (Some(2000.0), Some(50.0)));
        assert_eq!(timing(&json!({ "usage": {} })), None);
        assert_eq!(rate((0, 1.0)), None);
        assert_eq!(rate((5, 0.0)), None);
    }

    #[test]
    fn no_text_comes_twice() {
        let (a, b) = (text(50).unwrap(), text(50).unwrap());
        assert_eq!(a.split_whitespace().count(), 50);
        assert_ne!(a, b);
    }
}
