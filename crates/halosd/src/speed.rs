//! A speed test of the running model, so that settings can be compared on this very machine.

use std::io::{BufRead, BufReader};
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

/// How fast one request was.
#[derive(Debug, PartialEq)]
struct Timing {
    read: (u64, f64),
    write: (u64, f64),
    /// Measured by halOS, not by the engine.
    timed: bool,
}

/// What the engine itself measured.
fn timing(answer: &Value) -> Option<Timing> {
    let t = &answer["timings"];
    let part = |n: &str, ms: &str| Some((t[n].as_u64()?, t[ms].as_f64()? / 1000.0));
    Some(Timing {
        read: part("prompt_n", "prompt_ms")?,
        write: part("predicted_n", "predicted_ms")?,
        timed: false,
    })
}

/// A streamed reply, as far as its speed goes. Not every engine says how fast it was: Halogen
/// doesn't for a Loom package. Then the time until the first words is the reading, and the time
/// from there to the last ones is the writing.
#[derive(Default)]
struct Heard {
    engine: Option<Timing>,
    first: Option<Duration>,
    last: Duration,
    /// Tokens of the prompt that weren't known already, and tokens written.
    usage: Option<(u64, u64)>,
}

impl Heard {
    /// Takes one line of the stream, which came this long after the question was sent. None:
    /// the engine says the question was wrong, as with a text that is too long.
    fn line(&mut self, line: &str, after: Duration) -> Result<Option<()>> {
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            return Ok(Some(()));
        };
        if data == "[DONE]" {
            return Ok(Some(()));
        }
        let v: Value = serde_json::from_str(data).context("the engine's answer can't be read")?;
        if !v["error"].is_null() {
            if v["error"]["code"] == 400 {
                return Ok(None);
            }
            bail!("the engine stopped during the test");
        }
        if let Some(t) = timing(&v) {
            self.engine = Some(t);
        }
        let u = &v["usage"];
        if let (Some(read), Some(wrote)) =
            (u["prompt_tokens"].as_u64(), u["completion_tokens"].as_u64())
        {
            let known = u["prompt_tokens_details"]["cached_tokens"]
                .as_u64()
                .unwrap_or(0);
            self.usage = Some((read.saturating_sub(known), wrote));
        }
        let choice = &v["choices"][0];
        let words = ["content", "reasoning_content", "reasoning"]
            .iter()
            .any(|k| choice["delta"][k].as_str().is_some_and(|t| !t.is_empty()));
        // A first token can be one that shows nothing, so the end of the reply counts too.
        if words || choice["finish_reason"].is_string() {
            self.first.get_or_insert(after);
            self.last = after;
        }
        Ok(Some(()))
    }

    fn timing(self) -> Option<Timing> {
        if self.engine.is_some() {
            return self.engine;
        }
        let ((read, wrote), first) = (self.usage?, self.first?);
        // The first token ended the reading, so it isn't part of the writing. A reply that came
        // all at once says nothing about the speed.
        let writing = (self.last - first).as_secs_f64();
        Some(Timing {
            read: (read, first.as_secs_f64()),
            write: (
                wrote.saturating_sub(1),
                if writing < 0.05 { 0.0 } else { writing },
            ),
            timed: true,
        })
    }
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
        let body = json!({
            "model": self.model, "stream": true, "stream_options": { "include_usage": true },
            "max_tokens": tokens, "temperature": 0,
            "messages": [{ "role": "user", "content": text }],
        })
        .to_string();
        let sent = Instant::now();
        let mut answer = self
            .agent
            .post(format!(
                "http://127.0.0.1:{}/v1/chat/completions",
                self.port
            ))
            .header("Authorization", format!("Bearer {}", self.key))
            .header("Content-Type", "application/json")
            .send(body)
            .context("the engine didn't answer")?;
        if answer.status().as_u16() == 400 {
            return Ok(None);
        }
        if !answer.status().is_success() {
            bail!("the engine refused the test ({})", answer.status().as_u16());
        }
        let mut heard = Heard::default();
        for line in BufReader::new(answer.body_mut().as_reader()).lines() {
            let line = line.context("the engine stopped during the test")?;
            if heard.line(&line, sent.elapsed())?.is_none() {
                return Ok(None);
            }
        }
        heard
            .timing()
            .map(Some)
            .context("the engine's answer says neither how fast it was nor how long")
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
    let mut timed = false;
    for words in LENGTHS {
        for _ in 0..2 {
            if let Some(t) = engine.ask(&text(words)?, 1)?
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
        let t = engine.ask(&format!("Write a long story about {who}."), WRITE_TOKENS)?;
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
        let Some(t) = engine.ask(&text(words)?, 1)? else {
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
fn at_once(engine: &Engine, n: u64) -> Result<Option<f64>> {
    let began = Instant::now();
    let replies: Vec<Result<Option<Timing>>> = std::thread::scope(|s| {
        let all: Vec<_> = (0..n)
            .map(|i| {
                s.spawn(move || {
                    engine.ask(
                        &format!("Write a long story, number {i}. {}", text(20)?),
                        EACH_TOKENS,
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

    fn heard(lines: &[(u64, Value)]) -> Option<Timing> {
        let mut h = Heard::default();
        for (ms, v) in lines {
            h.line(&format!("data: {v}"), Duration::from_millis(*ms))
                .unwrap()?;
        }
        h.line("data: [DONE]", Duration::from_secs(60)).unwrap();
        h.timing()
    }

    #[test]
    fn a_reply_without_times_is_timed_here() {
        let delta = |d: Value| json!({ "choices": [{ "delta": d, "finish_reason": null }] });
        let end = json!({ "choices": [{ "delta": {}, "finish_reason": "length" }] });
        let usage = json!({ "choices": [], "usage": { "prompt_tokens": 8100,
            "completion_tokens": 101, "prompt_tokens_details": { "cached_tokens": 100 } } });
        let t = heard(&[
            (10, delta(json!({ "role": "assistant", "content": "" }))),
            (4000, delta(json!({ "reasoning_content": "Hm" }))),
            (6000, delta(json!({ "content": "Hi" }))),
            (6000, end.clone()),
            (6100, usage.clone()),
        ])
        .unwrap();
        assert!(t.timed);
        assert_eq!((rate(t.read), rate(t.write)), (Some(2000.0), Some(50.0)));
        // One token that shows nothing still ends the reading, and says nothing about writing.
        let t = heard(&[(2000, end), (2000, usage)]).unwrap();
        assert_eq!((rate(t.read), rate(t.write)), (Some(4000.0), None));
    }

    #[test]
    fn a_refusal_in_the_stream_is_not_a_time() {
        let mut h = Heard::default();
        let long = r#"data: {"error": {"message": "too long", "code": 400}}"#;
        assert_eq!(h.line(long, Duration::ZERO).unwrap(), None);
        let broke = r#"data: {"error": {"message": "gone", "code": 502}}"#;
        assert!(h.line(broke, Duration::ZERO).is_err());
        assert_eq!(h.line(": keepalive", Duration::ZERO).unwrap(), Some(()));
    }

    #[test]
    fn no_text_comes_twice() {
        let (a, b) = (text(50).unwrap(), text(50).unwrap());
        assert_eq!(a.split_whitespace().count(), 50);
        assert_ne!(a, b);
    }
}
