//! Benchmarks: well-known tests of how good a model's answers are, so that models, engines and
//! settings can be compared on this very machine.
//!
//! halosd asks the running model itself. The questions and the scoring are Inspect Evals', in a
//! container without a network (images/bench). For coding, what the model wrote is run in another
//! such container, the sandbox that Inspect Evals uses for it.
//!
//! A run takes hours, so it is written down answer by answer. It can be paused and goes on where it
//! was, also after a restart. It asks one question at a time, behind everyone else.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::{Method, StatusCode};
use halos::system::{as_owner, random_hex, write_file};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, Fail, blocking, lock, now, refuse, sentence};
use crate::auth::Admin;
use crate::{Body, Shared, engines, idle, line, speed};

/// The questions and their scoring. Built by .github/workflows/bench-image.yml, which says the
/// digest to put here after it published a new one.
const BENCH_IMAGE: &str = "ghcr.io/n4berius/halos-bench@sha256:a8f69fc62db973add6f75e987a7d8c213cad9f4681b6967b6e2d3bfa6e6a27b8";
/// Where model-written code runs: Inspect Evals' own sandbox for BigCodeBench, with its libraries.
const CODE_IMAGE: &str = "ghcr.io/generality-labs/inspect-eval-bigcodebench:2026-07-28@sha256:d7c88bf92782a7486d64bc1d07cd38ba9e735b5f58235fc0c0f36f8f692a1cfe";
/// The containers the benchmarks download, for the page that uninstalls them.
pub const IMAGES: [&str; 2] = [BENCH_IMAGE, CODE_IMAGE];
/// Answers that are scored at once. Fewer starts of the container.
const BATCH: usize = 10;
/// Room for a long line of thought. An answer that needs more counts as wrong.
const MOST_TOKENS: u32 = 32_768;
const KEEP: usize = 30;
/// Questions of a test with the development stand-ins, which have no questions of their own.
const STAND_IN: usize = 24;
/// Used for the expected time until the speed test has measured this machine.
const GUESS_TPS: f64 = 40.0;

struct Test {
    id: &'static str,
    area: &'static str,
    name: &'static str,
    total: usize,
    /// Questions of the quick sample. The total: all of them.
    quick: usize,
    /// Tokens an answer takes, about. Only for the expected time.
    tokens: f64,
    /// (file in the data folder, where it comes from)
    files: &'static [(&'static str, &'static str)],
}

macro_rules! hf {
    ($rest:literal) => {
        concat!("https://huggingface.co/datasets/", $rest)
    };
}
macro_rules! bfcl {
    ($file:literal) => {
        (
            concat!("bfcl/", $file),
            concat!(
                "https://raw.githubusercontent.com/ShishirPatil/gorilla/dac44e7ac9db5ff26a01ab0c1ec5de5a1e703b7a/berkeley-function-call-leaderboard/bfcl_eval/data/",
                $file
            ),
        )
    };
}

const TESTS: &[Test] = &[
    Test {
        id: "mmlu-pro",
        area: "Knowledge",
        name: "MMLU-Pro",
        total: 12032,
        quick: 100,
        tokens: 1500.0,
        files: &[(
            "mmlu-pro.parquet",
            hf!(
                "TIGER-Lab/MMLU-Pro/resolve/b189ec765aa7ed75c8acfea42df31fdae71f97be/data/test-00000-of-00001.parquet"
            ),
        )],
    },
    Test {
        id: "gpqa",
        area: "Science reasoning",
        name: "GPQA Diamond",
        total: 198,
        quick: 50,
        tokens: 6000.0,
        files: &[(
            "gpqa.csv",
            "https://openaipublic.blob.core.windows.net/simple-evals/gpqa_diamond.csv",
        )],
    },
    Test {
        id: "aime",
        area: "Maths",
        name: "AIME 2026",
        total: 30,
        quick: 30,
        tokens: 12000.0,
        files: &[(
            "aime.jsonl",
            hf!("math-ai/aime26/resolve/79037aebdb6580008fb960d17cb21fd3099083e3/aime2026.jsonl"),
        )],
    },
    Test {
        id: "ifeval",
        area: "Following instructions",
        name: "IFEval",
        total: 541,
        quick: 100,
        tokens: 1000.0,
        files: &[(
            "ifeval.jsonl",
            hf!(
                "google/IFEval/resolve/966cd89545d6b6acfd7638bc708b98261ca58e84/ifeval_input_data.jsonl"
            ),
        )],
    },
    Test {
        id: "code",
        area: "Coding",
        name: "BigCodeBench",
        total: 1140,
        quick: 100,
        tokens: 1500.0,
        files: &[(
            "code.parquet",
            hf!(
                "bigcode/bigcodebench/resolve/b74c0d0bf70d2c0bc459be537895cca163007f1a/data/v0.1.2-00000-of-00001.parquet"
            ),
        )],
    },
    Test {
        id: "bfcl",
        area: "Using tools",
        name: "BFCL",
        total: 1240,
        quick: 100,
        tokens: 500.0,
        files: &[
            bfcl!("BFCL_v4_simple_python.json"),
            bfcl!("BFCL_v4_multiple.json"),
            bfcl!("BFCL_v4_parallel.json"),
            bfcl!("BFCL_v4_parallel_multiple.json"),
            bfcl!("BFCL_v4_irrelevance.json"),
            bfcl!("possible_answer/BFCL_v4_simple_python.json"),
            bfcl!("possible_answer/BFCL_v4_multiple.json"),
            bfcl!("possible_answer/BFCL_v4_parallel.json"),
            bfcl!("possible_answer/BFCL_v4_parallel_multiple.json"),
        ],
    },
];

fn test(id: &str) -> Option<&'static Test> {
    TESTS.iter().find(|t| t.id == id)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Is {
    Running,
    Paused,
    Stopped,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Part {
    test: String,
    /// Questions of this run.
    count: usize,
    /// Whether each scored answer was right, by the question's name.
    answers: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    id: String,
    at: u64,
    engine: String,
    version: String,
    model: String,
    full: bool,
    state: Is,
    /// Why it paused by itself.
    #[serde(default)]
    note: String,
    parts: Vec<Part>,
}

const GO: u8 = 0;
const PAUSE: u8 = 1;
const STOP: u8 = 2;

#[derive(Default)]
pub struct Bench {
    /// Held while the file of runs is read and written.
    file: Mutex<()>,
    /// The run that goes on now, and what it does.
    now: Mutex<Option<(String, String)>>,
    asked: AtomicU8,
}

fn file(app: &App) -> PathBuf {
    app.env.secure.join("benchmarks.json")
}

/// Newest first.
fn runs_of(app: &App) -> Vec<Run> {
    let text = std::fs::read(file(app)).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

fn change<T>(app: &App, what: impl FnOnce(&mut Vec<Run>) -> T) -> Result<T> {
    let _one = lock(&app.bench.file);
    let mut all = runs_of(app);
    let out = what(&mut all);
    all.truncate(KEEP);
    write_file(&file(app), &serde_json::to_vec(&all)?, 0o600)?;
    Ok(out)
}

fn change_run(app: &App, id: &str, what: impl FnOnce(&mut Run)) -> Result<()> {
    change(app, |all| all.iter_mut().find(|r| r.id == id).map(what))?;
    Ok(())
}

/// Whether a run asks the model now.
pub fn runs(app: &App) -> bool {
    lock(&app.bench.now).is_some()
}

fn say(app: &App, id: &str, step: impl Into<String>) {
    *lock(&app.bench.now) = Some((id.to_owned(), step.into()));
}

fn data_dir(app: &App) -> PathBuf {
    app.env.models.join("benchmarks")
}

/// Fetches the questions of a test from their authors, once.
fn fetch(app: &Shared, t: &Test) -> Result<()> {
    let dir = data_dir(app);
    for (name, url) in t.files {
        let to = dir.join(name);
        // The stand-in for podman needs no questions, and a development machine has no network.
        if to.exists() || app.env.dev() {
            continue;
        }
        // The engine's account can write in the models area: root does no more there than it could.
        let folder = to.parent().context("no folder")?;
        as_owner(&app.env.models, || std::fs::create_dir_all(folder))?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(600)))
            .build()
            .into();
        let mut answer = agent
            .get(*url)
            .call()
            .with_context(|| format!("the questions of {} couldn't be downloaded", t.name))?;
        let part = to.with_extension("part");
        as_owner(&app.env.models, || -> Result<()> {
            let mut out = std::fs::File::create(&part)?;
            std::io::copy(&mut answer.body_mut().as_reader(), &mut out)?;
            out.sync_all()?;
            Ok(std::fs::rename(&part, &to)?)
        })?;
    }
    // The container runs as the engine's account.
    if dir.exists() {
        crate::jobs::give_to_engine(app, &dir)?;
    }
    Ok(())
}

/// Reads to the end and keeps the last of it, for a program that may write without end.
fn tail(mut from: impl Read, keep: usize) -> Vec<u8> {
    let mut last = Vec::new();
    let mut part = [0; 8192];
    while let Ok(n @ 1..) = from.read(&mut part) {
        last.extend_from_slice(&part[..n]);
        last.drain(..last.len().saturating_sub(keep));
    }
    last
}

/// Runs a program with this on its input, and gives what it printed.
fn piped(mut c: Command, input: &[u8]) -> Result<std::process::Output> {
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("podman didn't start")?;
    let mut stdin = child.stdin.take().context("no input")?;
    let input = input.to_vec();
    // Beside the reading, so that neither side waits for the other with a full pipe.
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let mut out = Vec::new();
    let errors = child
        .stderr
        .take()
        .map(|e| std::thread::spawn(move || tail(e, 4096)));
    if let Some(mut o) = child.stdout.take() {
        // Code from a model may print without end.
        std::io::Read::by_ref(&mut o)
            .take(32 << 20)
            .read_to_end(&mut out)?;
    }
    let status = child.wait()?;
    let _ = writer.join();
    let err = errors.and_then(|e| e.join().ok()).unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout: out,
        stderr: err,
    })
}

/// A container that can reach nothing and keep nothing.
fn locked(app: &App, memory: &str) -> Command {
    let mut c = engines::podman(app);
    c.args([
        "run",
        "--rm",
        "--interactive",
        "--network=none",
        // Nothing a model's code prints goes into the machine's log.
        "--log-driver=none",
        "--read-only",
        "--tmpfs=/tmp",
        "--cap-drop=all",
        "--security-opt=no-new-privileges",
        "--pids-limit=256",
    ]);
    c.arg(format!("--memory={memory}"));
    c
}

/// Runs bench.py, which prints one object a line.
fn bench_py(app: &App, step: &str, t: &Test, count: usize, input: &str) -> Result<Vec<Value>> {
    let mut c = locked(app, "4g");
    c.arg(format!("--volume={}:/data:ro,z", data_dir(app).display()));
    c.arg(BENCH_IMAGE);
    c.args([step, t.id, "--data=/data", &format!("--count={count}")]);
    let out = piped(c, input.as_bytes())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("");
        bail!("{} couldn't be prepared or scored: {last}", t.name);
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.starts_with('{'))
        .map(|l| serde_json::from_str(l).context("the scoring's answer can't be read"))
        .collect()
}

/// Whether the program that tests model-written code ends well.
fn code_passes(app: &App, program: &str) -> Result<bool> {
    let mut c = locked(app, "1g");
    c.args(["--user=65534:65534", "--timeout=90", "--workdir=/tmp"]);
    c.args(["--env=HOME=/tmp", "--env=MPLCONFIGDIR=/tmp"]);
    c.arg(CODE_IMAGE);
    c.args(["timeout", "30", "python", "-"]);
    let out = piped(c, program.as_bytes())?;
    // 125 is podman's own failure, which says nothing about the code.
    if out.status.code() == Some(125) {
        bail!("the sandbox for code didn't start");
    }
    Ok(out.status.success())
}

fn pull(app: &App, image: &str) -> Result<()> {
    if app.env.dev() {
        return Ok(());
    }
    let has = engines::podman(app)
        .args(["image", "exists", image])
        .status();
    if has.is_ok_and(|s| s.success()) {
        return Ok(());
    }
    let out = engines::podman(app)
        .args(["pull", "--quiet", image])
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("a download for the benchmarks failed: {}", err.trim());
    }
    Ok(())
}

/// What the model wrote, and the tools it called.
fn answer_of(reply: &Value) -> (String, Vec<Value>) {
    let message = &reply["choices"][0]["message"];
    // Thinking that wasn't finished is no answer.
    let text = message["content"].as_str().unwrap_or_default().to_owned();
    let calls = message["tool_calls"].as_array().into_iter().flatten();
    let calls = calls
        .map(|c| json!({ "name": c["function"]["name"], "arguments": c["function"]["arguments"] }))
        .collect();
    (text, calls)
}

/// Why a run can't go on for now.
enum Halt {
    /// Somebody asked for it.
    Asked,
    Because(anyhow::Error),
}

impl From<anyhow::Error> for Halt {
    fn from(e: anyhow::Error) -> Halt {
        Halt::Because(e)
    }
}

/// Asks the running model, behind everyone else.
fn ask(
    app: &Shared,
    rt: &tokio::runtime::Handle,
    run: &Run,
    question: &Value,
) -> Result<(String, Vec<Value>), Halt> {
    let (e, key) = engines::running(app)
        .or_else(|| {
            // It may have gone to sleep before this run began.
            let _ = rt.block_on(idle::wake(app));
            engines::running(app)
        })
        .ok_or_else(|| anyhow!("no model is running"))?;
    let summary = engines::summary(app, &e);
    let model = summary.model.as_ref().and_then(|m| m["name"].as_str());
    if e.name != run.engine || model != Some(run.model.as_str()) {
        return Err(anyhow!("another model runs now. Start {} again to go on", run.model).into());
    }
    let mut body = json!({
        "model": summary.model_name, "stream": false, "temperature": 0,
        "max_tokens": MOST_TOKENS, "messages": question["messages"],
    });
    if question["tools"].is_array() {
        body["tools"] = question["tools"].clone();
    }
    let _inside = idle::enter(app, &Method::POST, "/v1/chat/completions");
    // Last in the line, however long it has waited.
    let _place = match engines::slots(app) {
        Some(room) => Some(
            rt.block_on(line::enter(app, room, 0, u64::MAX))
                .ok_or_else(|| anyhow!("the model has been busy for an hour"))?,
        ),
        None => None,
    };
    let agent: ureq::Agent = halos::run::to_container(Duration::from_secs(3600))
        .http_status_as_error(false)
        .build()
        .into();
    let mut answer = agent
        .post(format!("http://127.0.0.1:{}/v1/chat/completions", e.port))
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .context("the engine didn't answer")?;
    let status = answer.status().as_u16();
    // Too long for the model's settings: it can't answer this one.
    if status == 400 {
        return Ok(Default::default());
    }
    if status >= 300 {
        return Err(anyhow!("the engine refused a question ({status})").into());
    }
    let mut text = String::new();
    answer
        .body_mut()
        .as_reader()
        .take(8 << 20)
        .read_to_string(&mut text)
        .context("the engine stopped during an answer")?;
    let reply: Value = serde_json::from_str(&text).context("the engine's answer can't be read")?;
    Ok(answer_of(&reply))
}

fn score(app: &App, run: &str, t: &Test, waiting: &mut Vec<Value>) -> Result<()> {
    if waiting.is_empty() {
        return Ok(());
    }
    let input: String = waiting.iter().map(|a| format!("{a}\n")).collect();
    let mut results = Vec::new();
    for r in bench_py(app, "score", t, 0, &input)? {
        let id = r["id"].as_str().context("a result has no name")?.to_owned();
        let ok = match r["program"].as_str() {
            Some(program) => code_passes(app, program)?,
            None => r["ok"].as_bool().context("a result says nothing")?,
        };
        results.push((id, ok));
    }
    change_run(app, run, |r| {
        if let Some(p) = r.parts.iter_mut().find(|p| p.test == t.id) {
            p.answers.extend(results);
        }
    })?;
    waiting.clear();
    Ok(())
}

fn asked(app: &App) -> Result<(), Halt> {
    match app.bench.asked.load(Ordering::SeqCst) {
        GO => Ok(()),
        _ => Err(Halt::Asked),
    }
}

fn work(app: &Shared, rt: &tokio::runtime::Handle, id: &str) -> Result<(), Halt> {
    let run = runs_of(app)
        .into_iter()
        .find(|r| r.id == id)
        .context("that run is gone")?;
    for part in &run.parts {
        let Some(t) = test(&part.test) else { continue };
        if part.answers.len() >= part.count {
            continue;
        }
        asked(app)?;
        say(app, id, format!("Getting {} ready", t.name));
        fetch(app, t)?;
        pull(app, BENCH_IMAGE)?;
        if t.id == "code" {
            pull(app, CODE_IMAGE)?;
        }
        let questions = bench_py(app, "prepare", t, part.count, "")?;
        let mut waiting = Vec::new();
        let mut done = part.answers.len();
        for q in &questions {
            let name = q["id"].as_str().context("a question has no name")?;
            if part.answers.contains_key(name) {
                continue;
            }
            if let Err(halt) = asked(app) {
                score(app, id, t, &mut waiting)?;
                return Err(halt);
            }
            say(
                app,
                id,
                format!("{}: question {} of {}", t.name, done + 1, part.count),
            );
            let (text, calls) = match ask(app, rt, &run, q) {
                Ok(a) => a,
                Err(halt) => {
                    score(app, id, t, &mut waiting)?;
                    return Err(halt);
                }
            };
            done += 1;
            waiting.push(json!({ "id": name, "text": text, "calls": calls }));
            if waiting.len() >= BATCH {
                score(app, id, t, &mut waiting)?;
            }
        }
        score(app, id, t, &mut waiting)?;
    }
    Ok(())
}

/// Takes the one place there is for a run, and works on it in its own thread.
fn go(app: Shared, rt: tokio::runtime::Handle, id: String) {
    std::thread::spawn(move || {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&app, &rt, &id)))
            .unwrap_or_else(|_| Err(anyhow!("something went wrong inside halOS").into()));
        let (state, note) = match done {
            Ok(()) => (Is::Done, String::new()),
            Err(Halt::Asked) if app.bench.asked.load(Ordering::SeqCst) == STOP => {
                (Is::Stopped, String::new())
            }
            Err(Halt::Asked) => (Is::Paused, String::new()),
            Err(Halt::Because(e)) => {
                eprintln!("halosd: benchmarks: {e:#}");
                (Is::Paused, sentence(&e))
            }
        };
        if let Err(e) = change_run(&app, &id, |r| (r.state, r.note) = (state, note)) {
            eprintln!("halosd: benchmarks: {e:#}");
        }
        *lock(&app.bench.now) = None;
    });
}

/// Takes the place for a run, if nothing else measures the model.
fn claim(app: &App, id: &str) -> Answer<()> {
    if speed::runs(app) {
        return refuse(
            StatusCode::CONFLICT,
            "A speed test runs. Try again when it is done.",
        );
    }
    let mut now = lock(&app.bench.now);
    if now.is_some() {
        return refuse(
            StatusCode::CONFLICT,
            "A benchmark runs already. Pause or stop it first.",
        );
    }
    *now = Some((id.to_owned(), "Starting".into()));
    app.bench.asked.store(GO, Ordering::SeqCst);
    Ok(())
}

/// About how long this many questions take, in seconds.
fn takes(t: &Test, count: usize, tps: f64) -> u64 {
    (count as f64 * t.tokens / tps) as u64
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let measured = speed::latest_write(&app);
        let tps = measured.unwrap_or(GUESS_TPS);
        let tests: Vec<Value> = TESTS
            .iter()
            .map(|t| {
                json!({ "id": t.id, "area": t.area, "name": t.name, "total": t.total, "quick": t.quick,
                    "quick_s": takes(t, t.quick, tps), "full_s": takes(t, t.total, tps) })
            })
            .collect();
        let now = lock(&app.bench.now).clone();
        let runs: Vec<Value> = runs_of(&app)
            .into_iter()
            .map(|r| {
                // halosd may have restarted while it went on.
                let going = now.as_ref().is_some_and(|n| n.0 == r.id);
                let state = if r.state == Is::Running && !going { Is::Paused } else { r.state };
                let parts: Vec<Value> = r
                    .parts
                    .iter()
                    .map(|p| {
                        json!({ "test": p.test, "count": p.count, "done": p.answers.len(),
                            "right": p.answers.values().filter(|ok| **ok).count() })
                    })
                    .collect();
                json!({ "id": r.id, "at": r.at, "engine": r.engine, "version": r.version,
                    "model": r.model, "full": r.full, "state": state, "note": r.note, "parts": parts })
            })
            .collect();
        Ok(Json(json!({
            "tests": tests, "measured": measured.is_some(),
            "step": now.map(|n| n.1), "runs": runs,
        })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Wanted {
    tests: Vec<String>,
    #[serde(default)]
    full: bool,
}

pub async fn start(
    State(app): State<Shared>,
    _: Admin,
    Body(w): Body<Wanted>,
) -> Answer<Json<Value>> {
    let rt = tokio::runtime::Handle::current();
    blocking(move || {
        let parts: Vec<Part> = TESTS
            .iter()
            .filter(|t| w.tests.iter().any(|id| id == t.id))
            .map(|t| Part {
                test: t.id.into(),
                count: if app.env.dev() {
                    STAND_IN
                } else if w.full {
                    t.total
                } else {
                    t.quick
                },
                answers: Default::default(),
            })
            .collect();
        if parts.is_empty() {
            return refuse(StatusCode::BAD_REQUEST, "Choose at least one test.");
        }
        let Some((e, _)) = engines::running(&app) else {
            return refuse(
                StatusCode::CONFLICT,
                "No model is running. Start one first.",
            );
        };
        if engines::makes_other(&app).is_some() {
            return refuse(
                StatusCode::CONFLICT,
                "The running model doesn't write text. These tests are for models that write.",
            );
        }
        let summary = engines::summary(&app, &e);
        let run = Run {
            id: random_hex(8)?,
            at: now(),
            engine: e.name.clone(),
            version: summary.version,
            model: summary
                .model
                .and_then(|m| Some(m["name"].as_str()?.to_owned()))
                .unwrap_or_default(),
            full: w.full,
            state: Is::Running,
            note: String::new(),
            parts,
        };
        claim(&app, &run.id)?;
        let id = run.id.clone();
        if let Err(e) = change(&app, |all| all.insert(0, run)) {
            *lock(&app.bench.now) = None;
            return Err(Fail::from(e));
        }
        go(app, rt, id);
        Ok(Json(json!({})))
    })
    .await
}

/// pause, resume or stop.
pub async fn act(
    State(app): State<Shared>,
    _: Admin,
    UrlPath((id, action)): UrlPath<(String, String)>,
) -> Answer<Json<Value>> {
    let rt = tokio::runtime::Handle::current();
    blocking(move || {
        let Some(run) = runs_of(&app).into_iter().find(|r| r.id == id) else {
            return refuse(StatusCode::NOT_FOUND, "That run is gone.");
        };
        let going = lock(&app.bench.now).as_ref().is_some_and(|n| n.0 == id);
        match action.as_str() {
            "pause" | "stop" if going => {
                let what = if action == "stop" { STOP } else { PAUSE };
                app.bench.asked.store(what, Ordering::SeqCst);
            }
            "pause" => {}
            "stop" => change_run(&app, &id, |r| r.state = Is::Stopped)?,
            "resume" if run.state != Is::Done => {
                claim(&app, &id)?;
                change_run(&app, &id, |r| {
                    (r.state, r.note) = (Is::Running, String::new())
                })?;
                go(app.clone(), rt, id);
            }
            _ => return refuse(StatusCode::CONFLICT, "That run is finished."),
        }
        Ok(Json(json!({})))
    })
    .await
}

pub async fn remove(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        if lock(&app.bench.now).as_ref().is_some_and(|n| n.0 == id) {
            return refuse(StatusCode::CONFLICT, "It runs now. Stop it first.");
        }
        change(&app, |all| all.retain(|r| r.id != id))?;
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_end_of_what_a_program_complains_about_is_kept() {
        let long = std::io::repeat(b'a').take(1 << 20);
        let kept = tail(long.chain(&b"the last line"[..]), 4096);
        assert_eq!(kept.len(), 4096);
        assert!(kept.ends_with(b"aaathe last line"));
    }

    #[test]
    fn every_test_has_questions_to_fetch_and_a_sample_that_fits() {
        for t in TESTS {
            assert!(t.quick <= t.total && !t.files.is_empty(), "{}", t.id);
            for (name, url) in t.files {
                assert!(url.starts_with("https://") && !name.contains(".."), "{url}");
            }
        }
    }

    #[test]
    fn an_answer_is_its_words_and_its_calls_but_not_its_thoughts() {
        let reply = json!({ "choices": [{ "message": { "reasoning_content": "ANSWER: A",
            "content": null, "tool_calls": [{ "function": { "name": "f", "arguments": "{}" } }] } }] });
        let (text, calls) = answer_of(&reply);
        assert_eq!(text, "");
        assert_eq!(calls, [json!({ "name": "f", "arguments": "{}" })]);
    }
}
