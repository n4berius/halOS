//! Measuring the running model: how fast it reads and writes. The speed test, and whatever else
//! compares two runs of a model, is built on this.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use halos::adapters;
use halos::power;
use halos::system::random_hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{App, now};
use crate::{engines, machine, selftest};

/// Words in the texts to read of a quick measurement: about 2,000 tokens, which every model takes.
const QUICK_WORDS: usize = 1500;
const QUICK_TOKENS: u32 = 200;
/// How long the last reading of the engine may still show halOS's own request.
const SETTLE: Duration = Duration::from_secs(8);

/// What was measured: two results compare only as far as these agree.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stamp {
    /// The engine's id.
    pub engine: String,
    pub engine_version: String,
    /// The model's id and the revision of its files.
    pub model: String,
    pub revision: String,
    /// The settings somebody chose. One that is left out has the engine's usual value.
    pub settings: BTreeMap<String, String>,
    pub extra: BTreeMap<String, String>,
    pub npu_models: Vec<String>,
    /// The adapters that are on, with their strength.
    pub adapters: BTreeMap<String, f64>,
    pub power: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Measured {
    pub at: u64,
    pub stamp: Stamp,
    /// Tokens a second.
    pub read_tps: f64,
    pub read_tokens: u64,
    pub write_tps: f64,
    pub write_tokens: u64,
    /// Seconds until the first words of a short question.
    pub first_token_s: f64,
    /// The engine didn't say how fast it was, so halOS timed its replies.
    pub timed: bool,
}

/// Why there is no result.
#[derive(Debug)]
pub enum Stopped {
    Cancelled,
    /// Somebody else is using the model, which would spoil the numbers.
    Busy,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for Stopped {
    fn from(e: anyhow::Error) -> Stopped {
        Stopped::Failed(e)
    }
}

/// While this is held, the model doesn't sleep or get switched, and no other test starts.
pub struct Claim<'a>(&'a App);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.speed.claimed.store(false, Ordering::SeqCst);
    }
}

/// None: a test, a benchmark or another measurement runs.
pub fn claim(app: &App) -> Option<Claim<'_>> {
    if crate::bench::runs(app) || selftest::runs(app) {
        return None;
    }
    app.speed
        .claimed
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .ok()
        .map(|_| Claim(app))
}

/// For a claim that was handed to another thread and forgotten.
pub(crate) fn release(app: &App) {
    app.speed.claimed.store(false, Ordering::SeqCst);
}

pub fn claimed(app: &App) -> bool {
    app.speed.claimed.load(Ordering::SeqCst)
}

/// How fast one request was.
#[derive(Debug, PartialEq)]
pub(crate) struct Timing {
    pub read: (u64, f64),
    pub write: (u64, f64),
    /// Measured by halOS, not by the engine.
    pub timed: bool,
    /// Seconds from the question to the first token, as halOS saw it.
    pub first: Option<f64>,
}

/// What the engine itself measured.
fn timing(answer: &Value) -> Option<Timing> {
    let t = &answer["timings"];
    let part = |n: &str, ms: &str| Some((t[n].as_u64()?, t[ms].as_f64()? / 1000.0));
    Some(Timing {
        read: part("prompt_n", "prompt_ms")?,
        write: part("predicted_n", "predicted_ms")?,
        timed: false,
        first: None,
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
        let seen = self.first.map(|f| f.as_secs_f64());
        if let Some(t) = self.engine {
            return Some(Timing { first: seen, ..t });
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
            first: seen,
        })
    }
}

pub(crate) fn rate((tokens, seconds): (u64, f64)) -> Option<f64> {
    (tokens > 0 && seconds > 0.0).then_some(tokens as f64 / seconds)
}

/// Text that no engine has seen before, so nothing of it comes from the prompt cache.
pub(crate) fn text(words: usize) -> Result<String> {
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

pub(crate) struct Running {
    agent: ureq::Agent,
    port: u16,
    key: String,
    model: String,
}

impl Running {
    fn post(&self, body: impl ToString) -> Result<ureq::http::Response<ureq::Body>> {
        self.agent
            .post(format!(
                "http://127.0.0.1:{}/v1/chat/completions",
                self.port
            ))
            .header("Authorization", format!("Bearer {}", self.key))
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .context("the engine didn't answer")
    }

    /// None: the text is too long for this model's settings.
    pub(crate) fn ask(
        &self,
        text: &str,
        tokens: u32,
        cancel: &AtomicBool,
    ) -> Result<Option<Timing>> {
        let body = json!({
            "model": self.model, "stream": true, "stream_options": { "include_usage": true },
            "max_tokens": tokens, "temperature": 0,
            "messages": [{ "role": "user", "content": text }],
        });
        let sent = Instant::now();
        let mut answer = self.post(body)?;
        if answer.status().as_u16() == 400 {
            return Ok(None);
        }
        if !answer.status().is_success() {
            bail!("the engine refused the test ({})", answer.status().as_u16());
        }
        let mut heard = Heard::default();
        for line in BufReader::new(answer.body_mut().as_reader()).lines() {
            let line = line.context("the engine stopped during the test")?;
            // Dropping the reply stops the engine writing it.
            if cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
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

/// The running engine, ready to be asked.
pub(crate) fn connect(app: &App) -> Result<Running> {
    let (e, key) = engines::running(app).context("no model is running. Start one first")?;
    Ok(Running {
        agent: halos::run::to_container(Duration::from_secs(600))
            .http_status_as_error(false)
            .build()
            .into(),
        port: e.port,
        key,
        model: engines::summary(app, &e).model_name,
    })
}

/// What runs now.
pub fn stamp(app: &App) -> Result<Stamp> {
    let (e, _) = engines::running(app).context("no model is running. Start one first")?;
    let choice = app.config()?.engines.remove(&e.id).unwrap_or_default();
    let model = choice.model.unwrap_or_default();
    Ok(Stamp {
        engine: e.id.clone(),
        // The version of the process that answers: after an update it is the old one until the restart.
        engine_version: engines::running_version(app, &e.id).unwrap_or_else(|| e.version.clone()),
        revision: e
            .any_model(&model)
            .map_or_else(|_| String::new(), |m| m.revision.clone()),
        adapters: adapters::load(&app.env.secure).map(|all| adapters::strengths(&all, &model))?,
        model,
        settings: choice.settings,
        extra: choice.extra,
        npu_models: choice.npu_models,
        power: power::status().mode.map(|m| m.name().to_owned()),
    })
}

/// Whether somebody else has the model. The reading lags, and may still show halOS's own request.
fn in_use(app: &App, cancel: &AtomicBool) -> bool {
    let end = Instant::now() + SETTLE;
    while machine::busy(app) && !cancel.load(Ordering::Relaxed) {
        if Instant::now() > end {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// The better of two: something else can slow one down, and nothing speeds one up.
fn best(a: Option<(f64, u64)>, part: (u64, f64)) -> Option<(f64, u64)> {
    match rate(part) {
        Some(r) if a.is_none_or(|(most, _)| r > most) => Some((r, part.0)),
        _ => a,
    }
}

/// A short measurement of the running model, the same work each time. It takes about a minute.
/// Whoever calls it holds a [`claim`] for as long as the model must stay as it is.
pub fn quick(app: &App, cancel: &AtomicBool) -> Result<Measured, Stopped> {
    let stopped = || cancel.load(Ordering::Relaxed);
    let at_start = stamp(app)?;
    if in_use(app, cancel) {
        return Err(Stopped::Busy);
    }
    let engine = connect(app)?;
    let ask = |text: &str, tokens| {
        if stopped() {
            return Err(Stopped::Cancelled);
        }
        match engine.ask(text, tokens, cancel) {
            _ if stopped() => Err(Stopped::Cancelled),
            Ok(Some(t)) => Ok(t),
            Ok(None) => Err(anyhow!("the engine refused the test's text").into()),
            Err(e) => Err(e.into()),
        }
    };
    let (mut read, mut write, mut first, mut timed) = (None, None, None::<f64>, false);
    for _ in 0..2 {
        let t = ask(&text(QUICK_WORDS)?, 1)?;
        read = best(read, t.read);
        timed |= t.timed;
    }
    for who in ["a lighthouse keeper", "a clockmaker"] {
        let t = ask(
            &format!("Write a long story about {who}. {}", text(5)?),
            QUICK_TOKENS,
        )?;
        write = best(write, t.write);
        timed |= t.timed;
        first = t.first.into_iter().chain(first).reduce(f64::min);
    }
    let (read_tps, read_tokens) = read.context("the engine read nothing")?;
    let (write_tps, write_tokens) = write.context("the engine wrote nothing")?;
    if stamp(app)? != at_start {
        return Err(anyhow!("the model or its settings changed during the test").into());
    }
    Ok(Measured {
        at: now(),
        stamp: at_start,
        read_tps,
        read_tokens,
        write_tps,
        write_tokens,
        first_token_s: first.context("the engine wrote nothing")?,
        timed,
    })
}

/// The running model's answer to one question, without thinking aloud where it can be left out.
#[allow(dead_code)] // for the check after an update, which asks known questions
pub fn reply(app: &App, prompt: &str, max_tokens: u32) -> Result<String> {
    let engine = connect(app)?;
    let body = json!({
        "model": engine.model, "stream": false, "max_tokens": max_tokens, "temperature": 0,
        "messages": [{ "role": "user", "content": prompt }],
        "chat_template_kwargs": { "enable_thinking": false },
    });
    let mut answer = engine.post(body)?;
    if !answer.status().is_success() {
        bail!(
            "the engine refused the question ({})",
            answer.status().as_u16()
        );
    }
    let v: Value = serde_json::from_str(&answer.body_mut().read_to_string()?)
        .context("the engine's answer can't be read")?;
    said(&v["choices"][0]["message"])
}

/// What a reply says: the answer, or the thinking where the reply ended before there was one.
#[allow(dead_code)] // used by `reply`
fn said(message: &Value) -> Result<String> {
    ["content", "reasoning_content", "reasoning"]
        .iter()
        .filter_map(|k| message[k].as_str())
        .find(|t| !t.trim().is_empty())
        .map(str::to_owned)
        .context("the engine's answer has no text")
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
    fn a_reply_that_only_thought_gives_the_thinking() {
        let message = json!({ "content": "", "reasoning_content": "4, because" });
        assert_eq!(said(&message).unwrap(), "4, because");
        assert_eq!(said(&json!({ "content": "4" })).unwrap(), "4");
        assert!(said(&json!({ "content": " " })).is_err());
    }

    #[test]
    fn no_text_comes_twice() {
        let (a, b) = (text(50).unwrap(), text(50).unwrap());
        assert_eq!(a.split_whitespace().count(), 50);
        assert_ne!(a, b);
    }
}
