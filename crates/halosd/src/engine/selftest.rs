//! A test of the machine itself: much of halOS can only be tried on real hardware. One button
//! checks what it can and says in plain words what works.
//!
//! The report is made to be sent to somebody else, so nothing in it comes from a log, an error of
//! the engine, or anything a person named: no addresses, names or keys.
//!
//! What the test changes it puts back, also when a check fails. It runs here, so a closed browser
//! doesn't matter, and a note on the disk lets a new halosd put back what an old one left.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::config::Choice;
use halos::engine::{Engine, Format, MUSIC, Model, SOUND_EFFECTS};
use halos::{audio, iommu, power, system, unit};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::Admin;
use crate::recall::Fallback;
use crate::{Shared, engines, health, idle, images, logs, machine, models, own, speed};

/// Enough words for the power reading to follow.
const WRITE_TOKENS: u32 = 300;

#[derive(Default)]
pub struct SelfTest {
    /// What the test does now. None: no test runs.
    step: Mutex<Option<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Works,
    Problem,
    /// It couldn't be checked, which says nothing about the machine.
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Check {
    title: String,
    result: Outcome,
    text: String,
    /// What the engine wrote when it failed, without keys, names and addresses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    log: Vec<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Report {
    at: u64,
    version: String,
    machine: String,
    /// The engine and the model that was chosen.
    engine: String,
    checks: Vec<Check>,
    /// False: it still runs, or halOS was cut off.
    finished: bool,
}

/// What the engine did before the test.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Before {
    /// The engine whose choice may change.
    engine: String,
    /// The one that ran, started or slept, and the one that was set to run before a stop.
    active: Option<String>,
    last: Option<String>,
    asleep: bool,
    /// The active one was up, or coming up, and not failed or stopped.
    ran: bool,
    choice: Option<Choice>,
}

/// Written before the test changes something.
#[derive(Debug, Serialize, Deserialize)]
struct Note {
    before: Before,
    /// The choice that the test saved in the place of the user's.
    set: Option<Choice>,
}

fn note_file(app: &App) -> PathBuf {
    app.env.secure.join("selftest.json")
}

fn report_file(app: &App) -> PathBuf {
    app.env.secure.join("selftest-result.json")
}

fn save<T: Serialize>(path: PathBuf, value: &T) -> Result<()> {
    system::write_file(&path, &serde_json::to_vec(value)?, 0o600)
}

fn load<T: for<'de> Deserialize<'de>>(path: PathBuf) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Whether a test runs now.
pub fn runs(app: &App) -> bool {
    lock(&app.selftest.step).is_some()
}

// ---- The engine --------------------------------------------------------------------------------

/// The engine that halOS runs or would run: there is one place for a model.
fn the_engine(app: &App) -> Option<std::sync::Arc<Engine>> {
    let conf = app.config().ok()?;
    let id = conf.current().map(str::to_owned).or_else(|| {
        app.engines()
            .iter()
            .find(|e| conf.engines.get(&e.id).is_some_and(|c| c.model.is_some()))
            .map(|e| e.id.clone())
    })?;
    app.engine(&id).ok()
}

/// A share's folder is named by a person.
fn named_by_a_person(m: &Model) -> bool {
    m.repo.starts_with("_share/")
}

/// The model to try an engine with: a small one that writes and is on this machine. One in the
/// engine's own format comes before a package, which tests more than the engine.
fn small_model<'a>(app: &App, e: &'a Engine) -> Option<&'a Model> {
    e.models
        .iter()
        .filter(|m| m.writes() && !e.is_npu_model(&m.id) && !named_by_a_person(m))
        .filter(|m| models::installed(app, e, m) && crate::accept::check(app, m).is_ok())
        .min_by_key(|m| (m.format != Format::Native, m.download_gib))
}

fn chosen<'a>(app: &App, e: &'a Engine) -> Option<&'a Model> {
    let id = app.config().ok()?.engines.get(&e.id)?.model.clone()?;
    e.model(&id).ok()
}

fn state(app: &App, e: &Engine) -> &'static str {
    engines::summary(app, e).state
}

/// Whether the engine that is set to run is up or coming up.
fn up(app: &App) -> bool {
    let active = app.config().ok().and_then(|c| c.active);
    active.is_some_and(|id| {
        app.engine(&id)
            .is_ok_and(|e| matches!(state(app, &e), "running" | "starting" | "asleep"))
    })
}

fn before(app: &App, e: &Engine, ran: bool) -> Result<Before> {
    let conf = app.config()?;
    Ok(Before {
        engine: e.id.clone(),
        active: conf.active.clone(),
        last: conf.last.clone(),
        asleep: idle::asleep(app),
        ran,
        choice: conf.engines.get(&e.id).cloned(),
    })
}

/// The longest a start is waited for, so that a hanging one doesn't block chat for good.
const LONGEST_START: u64 = 20 * 60;

/// Waits for a start to end. An error says nothing of why: that is in the engine's log.
fn ready(app: &App, e: &Engine) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(LONGEST_START.min(e.health.timeout_s + 120));
    while Instant::now() < end {
        match state(app, e) {
            "running" => return Ok(()),
            "failed" => bail!("it didn't start"),
            "stopped" | "not_set_up" => bail!("somebody stopped it during the test"),
            _ => std::thread::sleep(Duration::from_millis(300)),
        }
    }
    bail!("it took too long to start")
}

fn post(app: &App, path: &str, body: &Value) -> Result<ureq::http::Response<ureq::Body>> {
    let (e, key) = engines::running(app).context("no model is running")?;
    let agent: ureq::Agent = halos::run::to_container(Duration::from_secs(900))
        .http_status_as_error(false)
        .build()
        .into();
    let answer = agent
        .post(format!("http://127.0.0.1:{}{path}", e.port))
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .map_err(|_| anyhow!("the engine didn't answer"))?;
    ensure!(
        answer.status().is_success(),
        "the engine refused the request (error {})",
        answer.status().as_u16()
    );
    Ok(answer)
}

fn model_name(app: &App) -> String {
    let e = engines::running(app).map(|r| r.0);
    e.map(|e| engines::summary(app, &e).model_name)
        .unwrap_or_default()
}

// ---- Why something failed ----------------------------------------------------------------------

/// The lines of a log that are likely to say why: the last ones that speak of trouble, and the one
/// halOS itself would show.
fn telling(log: &str) -> Vec<String> {
    let trouble = |l: &&str| {
        let l = l.to_lowercase();
        logs::TROUBLE.iter().any(|w| l.contains(w))
    };
    let mut lines: Vec<&str> = log.lines().filter(trouble).collect();
    lines.drain(..lines.len().saturating_sub(4));
    let reason = engines::reason(log);
    if let Some(r) = reason.as_deref()
        && !lines.iter().any(|l| l.starts_with(r))
    {
        lines.push(r);
    }
    lines
        .iter()
        .map(|l| l.chars().take(300).collect())
        .collect()
}

/// What a container wrote since `since`, and what the system's security refused it.
fn cause(app: &App, container: &str, since: u64) -> Vec<String> {
    let journal = |what: &[&str]| {
        let out = Command::new("journalctl")
            .args([
                "--no-pager",
                "--quiet",
                "-o",
                "cat",
                &format!("--since=@{since}"),
            ])
            .args(what)
            .stdin(Stdio::null())
            .output();
        out.map_or(String::new(), |o| {
            String::from_utf8_lossy(&o.stdout).into_owned()
        })
    };
    let (mut lines, denied) = if app.env.dev() {
        (telling(&engines::container_log(app, container, 200)), None)
    } else {
        let own = format!("_SYSTEMD_USER_UNIT={container}.service");
        let log = engines::own_words(&journal(&["-n", "600", &own]), container, 200);
        let refused = journal(&["--grep=avc: +denied"]);
        (telling(&log), refused.lines().last().map(str::to_owned))
    };
    lines.extend(denied.map(|l| l.chars().take(300).collect()));
    let own: Vec<String> = app
        .engines()
        .iter()
        .flat_map(|e| e.models.iter().filter(|m| named_by_a_person(m)))
        .flat_map(|m| [m.id.clone(), m.name.clone(), m.repo.clone()])
        .collect();
    logs::scrub(app, &lines.join("\n"), &own)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The maker, model and board, as far as the firmware says something of its own.
fn made_by(parts: [String; 3]) -> Option<String> {
    let empty = [
        "",
        "Default string",
        "System manufacturer",
        "System Product Name",
        "To be filled by O.E.M.",
    ];
    let [maker, model, board] = parts.map(|p| {
        let p = p.trim();
        (!empty.contains(&p)).then(|| p.to_owned())
    });
    let board = board.map(|b| format!("board {b}"));
    let all: Vec<String> = [maker, model, board].into_iter().flatten().collect();
    (!all.is_empty()).then(|| all.join(" "))
}

// ---- Chat, and what to see while the machine works ---------------------------------------------

#[derive(Default)]
struct Load {
    watts: Option<f64>,
    gpu: Option<f64>,
}

fn higher(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    a.into_iter().chain(b).reduce(f64::max)
}

/// Runs `work` and keeps the highest readings meanwhile.
fn watched<T>(app: &App, work: impl FnOnce() -> T) -> (T, Load) {
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        let readings = s.spawn(|| {
            let mut most = Load::default();
            while !over.load(Ordering::Relaxed) {
                most.watts = higher(most.watts, machine::watts(app, true));
                most.gpu = higher(most.gpu, machine::gpu_busy());
                std::thread::sleep(Duration::from_millis(200));
            }
            most
        });
        let done = work();
        over.store(true, Ordering::Relaxed);
        (done, readings.join().unwrap_or_default())
    })
}

/// What the answer to one question says about itself.
fn said(v: &Value) -> Result<String> {
    let message = &v["choices"][0]["message"];
    let text = |k: &str| message[k].as_str().is_some_and(|t| !t.trim().is_empty());
    ensure!(
        text("content") || text("reasoning_content") || text("reasoning"),
        "the model answered with nothing"
    );
    let t = &v["timings"];
    let rate = t["predicted_n"]
        .as_f64()
        .zip(t["predicted_ms"].as_f64())
        .filter(|(n, ms)| *n > 0.0 && *ms > 0.0)
        .map(|(n, ms)| n / ms * 1000.0);
    Ok(rate.map_or(String::new(), |r| {
        format!(" It wrote {r:.0} tokens a second.")
    }))
}

fn ask(app: &App, tokens: u32) -> Result<String> {
    let body = json!({
        "model": model_name(app), "stream": false, "max_tokens": tokens,
        "messages": [{ "role": "user", "content": "Write a short story about a lighthouse." }],
    });
    let began = Instant::now();
    let text = post(app, "/v1/chat/completions", &body)?
        .body_mut()
        .read_to_string()?;
    let v = serde_json::from_str(&text).context("the engine's answer can't be read")?;
    let rate = said(&v)?;
    let took = began.elapsed().as_secs_f64();
    Ok(format!("The model answered in {took:.1} seconds.{rate}"))
}

/// Whether somebody else has the model. The reading lags, and may still show the test's own
/// question.
fn in_use(app: &App) -> bool {
    let end = Instant::now() + Duration::from_secs(8);
    while machine::busy(app) {
        if Instant::now() > end {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

// ---- Sound -------------------------------------------------------------------------------------

/// How long a WAV file plays and how loud its loudest point is, 1 being full volume.
struct Level {
    seconds: f64,
    peak: f64,
}

fn level(wav: &[u8]) -> Result<Level> {
    ensure!(
        wav.len() > 44 && &wav[..4] == b"RIFF" && &wav[8..12] == b"WAVE",
        "the engine didn't send a sound file"
    );
    let mut at = 12;
    let (mut bytes_a_second, mut sixteen) = (0u32, false);
    while at + 8 <= wav.len() {
        let size = u32::from_le_bytes(wav[at + 4..at + 8].try_into()?) as usize;
        let rest = &wav[at + 8..];
        let part = &rest[..size.min(rest.len())];
        match &wav[at..at + 4] {
            b"fmt " if part.len() >= 16 => {
                bytes_a_second = u32::from_le_bytes(part[8..12].try_into()?);
                sixteen = part[14..16] == [16, 0];
            }
            b"data" => {
                let peak = if sixteen {
                    let loudest = part
                        .chunks_exact(2)
                        .map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs())
                        .max();
                    f64::from(loudest.unwrap_or(0)) / 32768.0
                } else {
                    // Another kind of sample: only tell nothing from something.
                    f64::from(u8::from(part.iter().any(|b| *b != 0)))
                };
                return Ok(Level {
                    seconds: part.len() as f64 / f64::from(bytes_a_second.max(1)),
                    peak,
                });
            }
            _ => {}
        }
        at += 8 + size + size % 2;
    }
    bail!("the sound file holds no sound")
}

/// Whether a WAV file holds more than silence. Says what was measured either way, so that a report
/// tells a silent file from a wrong measurement.
fn audible(wav: &[u8]) -> Result<String> {
    let l = level(wav)?;
    let measured = format!(
        "It plays {:.1} seconds, and its loudest point is {:.1}% of full volume.",
        l.seconds,
        l.peak * 100.0
    );
    // 100 of the 32768 steps of a 16-bit sample.
    ensure!(
        l.peak * 32768.0 > 100.0,
        "the sound file holds only silence. {measured}"
    );
    Ok(measured)
}

fn make_sound(app: &App, m: &Model) -> Result<String> {
    let music = m.makes() == Some(MUSIC);
    let mut body = json!({
        "model": model_name(app), "input": "rain on a tin roof", "seconds": if music { 10 } else { 2 },
        "response_format": "wav",
    });
    if music {
        body["lyrics"] = "[Instrumental]".into();
    }
    let began = Instant::now();
    let wav = post(app, "/v1/audio/speech", &body)?
        .body_mut()
        .with_config()
        .limit(256 << 20)
        .read_to_vec()?;
    let measured = audible(&wav)?;
    let took = began.elapsed().as_secs();
    Ok(format!(
        "{} made a sound in {took} seconds. {measured} Listen to one under Music & sounds to judge how it sounds.",
        m.name
    ))
}

/// Music or sound effects, which this part tries. Speech is asked for otherwise.
fn makes_sound(m: &Model) -> bool {
    matches!(m.makes(), Some(MUSIC | SOUND_EFFECTS))
}

/// A model on this machine that makes audio. A sound effect is quicker than a song.
fn sound_model<'a>(app: &App, e: &'a Engine) -> Option<&'a Model> {
    let mut all: Vec<&Model> = e
        .models
        .iter()
        .filter(|m| makes_sound(m) && models::installed(app, e, m))
        .collect();
    all.sort_by_key(|m| m.makes() == Some(MUSIC));
    all.first().copied()
}

// ---- Putting back ------------------------------------------------------------------------------

/// Whether a test runs now.
pub fn running(app: &App) -> bool {
    lock(&app.selftest.step).is_some()
}

/// Whether the test has its own choice in the place of the user's. What starts then is not what
/// halOS should go back to after a failed start.
pub fn holds_the_engine(app: &App) -> bool {
    load::<Note>(note_file(app)).is_some_and(|n| n.set.is_some())
}

/// Whether `choice` is what the test put there for a moment.
pub fn sets(app: &App, engine: &str, choice: &Choice) -> bool {
    load::<Note>(note_file(app))
        .is_some_and(|n| n.before.engine == engine && n.set.as_ref() == Some(choice))
}

/// Brings the engine back to what it did before. It doesn't wait for a start to end. False:
/// somebody else changed it meanwhile, so it stays as they have it.
fn put_back(app: &Shared, note: &Note) -> Result<bool> {
    let Note { before, set } = note;
    let id = before.engine.as_str();
    let conf = app.config()?;
    if let Some(set) = set
        && conf.engines.get(id) != Some(set)
    {
        return Ok(false);
    }
    // After a start that failed, the old one may still count as the one that runs.
    let ours = conf.active.as_deref() == Some(id) || conf.active == before.active;
    if !ours || (before.active.is_some() && conf.active.is_none()) {
        return Ok(false);
    }
    if set.is_some() {
        app.change_config(|c| match &before.choice {
            Some(choice) => c.engines.insert(id.into(), choice.clone()),
            None => c.engines.remove(id),
        })?;
    }
    match &before.active {
        Some(was) => {
            if set.is_some() || (idle::asleep(app) && !before.asleep) {
                // As it was, also where that didn't start.
                engines::begin_with(app, was, Fallback::Off).map_err(|e| anyhow!(e.1))?;
            }
        }
        None if set.is_some() => {
            engines::stop_now(app, id).map_err(|e| anyhow!(e.1))?;
            app.change_config(|c| c.last = before.last.clone())?;
        }
        None => {}
    }
    Ok(true)
}

/// After a start of halOS: a test that was cut off may have left things changed.
pub fn recover(app: &Shared) {
    if runs(app) || !app.env.open() {
        return;
    }
    let Some(note) = load::<Note>(note_file(app)) else {
        return;
    };
    println!("halosd: a self-test was cut off; putting the engine back");
    if let Err(e) = put_back(app, &note) {
        eprintln!("halosd: self-test: {e:#}");
    }
    let _ = fs::remove_file(note_file(app));
}

// ---- The test ----------------------------------------------------------------------------------

struct Run<'a> {
    app: &'a Shared,
    handle: Handle,
    /// The user's engine was up when the test began. Later it may be on its way up again only.
    ran: bool,
    report: Report,
}

impl Run<'_> {
    fn step(&self, text: &str) {
        *lock(&self.app.selftest.step) = Some(text.into());
    }

    fn add(&mut self, title: &str, result: Outcome, text: impl Into<String>) {
        self.report.checks.push(Check {
            title: title.into(),
            result,
            text: text.into(),
            log: Vec::new(),
        });
        self.keep();
    }

    /// The check that was added last failed: what `container` wrote since then may say why.
    fn explain(&mut self, container: &str, since: u64) {
        let log = cause(self.app, container, since);
        if let Some(c) = self.report.checks.last_mut()
            && c.result == Outcome::Problem
        {
            c.log = log;
            self.keep();
        }
    }

    fn keep(&self) {
        if let Err(e) = save(report_file(self.app), &self.report) {
            eprintln!("halosd: self-test: {e:#}");
        }
    }

    fn done(&mut self, title: &str, done: Result<String>) -> bool {
        match done {
            Ok(text) => {
                self.add(title, Outcome::Works, text);
                true
            }
            Err(e) => {
                let text = crate::app::sentence(&e);
                self.add(title, Outcome::Problem, text);
                false
            }
        }
    }

    fn skip(&mut self, title: &str, why: &str) {
        self.add(title, Outcome::Skipped, why);
    }

    fn hardware(&mut self) {
        let app = self.app;
        let s = machine::system_json(app);
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        self.report.machine = format!("{}, {} GB", text(&s["chip"]), s["memory_gib"]);
        // Which maker's machine it is, for whoever gets the report. No serial numbers.
        if !app.env.dev() {
            let dmi = |f| fs::read_to_string(format!("/sys/class/dmi/id/{f}")).unwrap_or_default();
            let parts = [dmi("sys_vendor"), dmi("product_name"), dmi("board_name")];
            if let Some(made) = made_by(parts) {
                self.report.machine = format!("{}, {made}", self.report.machine);
            }
        }
        if s["gpu"]["supported"] == true {
            let name = text(&s["gpu"]["name"]);
            self.add("Graphics", Outcome::Works, format!("Found {name}."));
        } else {
            self.add(
                "Graphics",
                Outcome::Problem,
                "halOS found no AMD Strix Halo graphics, which the engines need.",
            );
        }
        let off = !app.env.dev() && iommu::status().is_ok_and(|s| s.off);
        if s["npu"]["present"] == true {
            self.add("NPU", Outcome::Works, "Found.");
        } else if off {
            self.skip(
                "NPU",
                "It is off because the IOMMU is turned off under Settings, GPU and NPU.",
            );
        } else {
            let why = text(&s["npu"]["why"]);
            self.add("NPU", Outcome::Problem, why);
        }
    }

    fn drives(&mut self) {
        self.step("Asking the drives");
        health::look(self.app);
        let drives = health::drives(self.app);
        let silent = health::listed().saturating_sub(drives.len());
        for d in &drives {
            let title = format!("Drive: {}", d.name);
            let text = format!("{} °C, {}% of its planned life used.", d.temp_c, d.worn);
            if d.problem.is_empty() {
                self.add(&title, Outcome::Works, text);
            } else {
                self.add(&title, Outcome::Problem, format!("{text} {}", d.problem));
            }
        }
        if silent > 0 && self.app.env.dev() {
            // halosd runs as root on a machine, and as whoever develops it here.
            self.skip("Drive health", "The drives can't be asked from here.");
        } else if silent > 0 {
            self.add(
                "Drive health",
                Outcome::Problem,
                format!("{silent} NVMe drive(s) didn't tell their health."),
            );
        } else if drives.is_empty() {
            self.skip("Drive health", "There is no NVMe drive to ask.");
        }
    }

    fn halos_itself(&mut self) {
        let used: u64 = own::parts(self.app).iter().map(|p| p.memory).sum();
        let title = "halOS's own memory use";
        if used > 0 {
            let text = format!("halOS itself uses {} MB.", used / 1_000_000);
            self.add(title, Outcome::Works, text);
        } else if self.app.env.dev() {
            self.skip(title, "There is nothing to read it from here.");
        } else {
            self.add(
                title,
                Outcome::Problem,
                "halOS can't tell what it uses itself.",
            );
        }
    }

    /// Chat, and the readings while the model writes.
    fn chat(&mut self, e: Option<&Engine>) {
        let app = self.app;
        let rest = machine::watts(app, false);
        let mut load = Load::default();
        match e.map(|e| (e, state(app, e))) {
            None => self.skip(
                "Chat",
                "No model is chosen. Start one under Engines, then test again.",
            ),
            Some((e, _)) if chosen(app, e).is_some_and(|m| !m.writes()) => self.skip(
                "Chat",
                "The model that is chosen doesn't write text. Choose one that does, then test again.",
            ),
            Some((e, "running" | "asleep")) => {
                let since = now();
                let woke = if state(app, e) == "asleep" {
                    self.step("Waking the model");
                    self.handle
                        .block_on(idle::wake(app))
                        .map_err(|_| anyhow!("the model slept and didn't wake again"))
                } else {
                    Ok(())
                };
                self.step("Asking the model for a story");
                let (answer, most) = watched(app, || woke.and_then(|()| ask(app, WRITE_TOKENS)));
                load = most;
                if !self.done("Chat", answer) {
                    self.explain(unit::NAME, since);
                }
            }
            Some((e, "failed")) => {
                self.add(
                    "Chat",
                    Outcome::Problem,
                    format!("{} isn't running. Engines, then Log, says why.", e.name),
                );
                // What it wrote may be from before the test.
                self.explain(unit::NAME, now().saturating_sub(24 * 3600));
            }
            Some((_, "starting" | "installing")) => self.skip(
                "Chat",
                "The model is still starting. Test again when it is ready.",
            ),
            Some(_) => self.skip(
                "Chat",
                "No model is running. Start one under Engines, then test again.",
            ),
        }
        self.power(rest, &load);
    }

    fn power(&mut self, rest: Option<f64>, load: &Load) {
        let title = "Power reading";
        match (rest, load.watts) {
            (None, _) => self.add(
                title,
                Outcome::Problem,
                "The chip doesn't report its power, so halOS can't count what electricity costs.",
            ),
            (Some(rest), None) => self.add(
                title,
                Outcome::Works,
                format!("{rest:.0} W now. Without a model that writes, it wasn't read under load."),
            ),
            (Some(rest), Some(most)) => {
                let text = format!("{rest:.0} W before, up to {most:.0} W while the model wrote.");
                if most > rest + 5.0 {
                    self.add(title, Outcome::Works, text);
                } else {
                    let odd = " It should rise, so this may not be what the model uses.";
                    self.add(title, Outcome::Problem, text + odd);
                }
            }
        }
        match machine::temperature() {
            Some(t) => self.add(
                "Temperature",
                Outcome::Works,
                format!("The chip is at {t:.0} °C."),
            ),
            None if self.app.env.dev() => self.skip("Temperature", "There is no sensor here."),
            None => self.add(
                "Temperature",
                Outcome::Problem,
                "halOS can't read the temperature.",
            ),
        }
        match load.gpu.or_else(machine::gpu_busy) {
            Some(b) => self.add(
                "Graphics load",
                Outcome::Works,
                format!("Up to {b:.0}% busy during the test."),
            ),
            None if self.app.env.dev() => self.skip("Graphics load", "There is no sensor here."),
            None => self.add(
                "Graphics load",
                Outcome::Problem,
                "halOS can't read how busy the graphics are.",
            ),
        }
        let modes = power::status().modes;
        if modes.is_empty() {
            self.skip("Performance modes", "This machine's firmware offers none.");
        } else {
            let names: Vec<_> = modes.iter().map(|m| m.name()).collect();
            let text = format!("The firmware offers {}.", names.join(", "));
            self.add("Performance modes", Outcome::Works, text);
        }
    }

    fn sleep(&mut self, e: Option<&Engine>, wanted: bool) {
        let title = "Sleep and wake";
        let app = self.app;
        if !wanted {
            return self.skip(title, "You left it out.");
        }
        let Some(e) = e.filter(|e| state(app, e) == "running") else {
            return self.skip(title, "No model is running.");
        };
        if in_use(app) {
            return self.skip(title, "Somebody was using the model, so it stayed awake.");
        }
        let since = now();
        let done = self.nap(e);
        if !self.done(title, done) {
            self.explain(unit::NAME, since);
        }
    }

    fn nap(&mut self, e: &Engine) -> Result<String> {
        let app = self.app;
        let used = || machine::memory_used().unwrap_or(0.0);
        let held = used();
        let note = Note {
            before: before(app, e, self.ran)?,
            set: None,
        };
        save(note_file(app), &note)?;
        self.step("Putting the model to sleep");
        if !idle::put_to_sleep(app, e, 0) {
            bail!("it couldn't be put to sleep. Somebody may have been using it");
        }
        std::thread::sleep(Duration::from_secs(3));
        let freed = (held - used()) / f64::from(1 << 30);
        self.step("Waking the model. This takes as long as a start");
        let began = Instant::now();
        self.handle
            .block_on(idle::wake(app))
            .map_err(|_| anyhow!("it fell asleep and didn't wake. Engines, then Log, says why"))?;
        let took = began.elapsed().as_secs();
        // It runs again, so there is nothing left to put back.
        let _ = fs::remove_file(note_file(app));
        ask(app, 16).context("it woke, but then")?;
        if app.env.dev() {
            return Ok(format!(
                "It fell asleep, woke in {took} seconds and answered."
            ));
        }
        ensure!(
            freed >= 1.0,
            "it fell asleep and woke in {took} seconds, but no memory seemed to come free"
        );
        Ok(format!(
            "It fell asleep, gave back {freed:.0} GB of memory, woke in {took} seconds and answered."
        ))
    }

    fn sound(&mut self, e: Option<&Engine>, wanted: bool) {
        let title = "Music and sounds";
        let app = self.app;
        // The sound maker runs beside the chat model, so nothing has to make way.
        if let Some(m) = crate::audio::to_try(app) {
            // The test downloads nothing, and leaves what was uninstalled alone.
            if !engines::has_image(app, &halos::audio::engine()) {
                return self.skip(title, "Not tried: the sound maker isn't downloaded yet.");
            }
            self.step("Making a sound");
            let since = now();
            let done = self.beside(&m);
            if !self.done(title, done) {
                self.explain(audio::CONTAINER, since);
            }
            return;
        }
        let Some(e) = e else {
            return self.skip(
                title,
                "No model that makes music or sound effects is downloaded.",
            );
        };
        if !engines::can_make_audio(app, e) {
            return self.skip(title, &engines::no_audio(e));
        }
        let running = state(app, e) == "running";
        if running && let Some(m) = chosen(app, e).filter(|m| makes_sound(m)) {
            self.step("Making a sound");
            let since = now();
            let done = make_sound(app, m);
            if !self.done(title, done) {
                self.explain(unit::NAME, since);
            }
            return;
        }
        let Some(m) = sound_model(app, e) else {
            return self.skip(
                title,
                "No model that makes music or sound effects is downloaded.",
            );
        };
        if !wanted {
            return self.skip(title, "You left it out.");
        }
        if in_use(app) {
            return self.skip(title, "Somebody was using the model, so it wasn't swapped.");
        }
        if matches!(state(app, e), "starting" | "installing") {
            return self.skip(title, "A model is still starting.");
        }
        if !engines::has_image(app, e) {
            return self.skip(title, "The engine itself isn't downloaded yet.");
        }
        let since = now();
        let done = self.swapped(e, m);
        if !self.done(title, done) {
            self.explain(unit::NAME, since);
        }
    }

    fn beside(&self, m: &Model) -> Result<String> {
        let began = Instant::now();
        let wav = self
            .handle
            .block_on(crate::audio::sample(self.app, m))
            .map_err(|why| anyhow!(why))?;
        let measured = audible(&wav)?;
        let took = began.elapsed().as_secs();
        Ok(format!(
            "{} made a sound in {took} seconds, beside the chat model. {measured} Listen to one under Music & sounds to judge how it sounds.",
            m.name
        ))
    }

    /// Runs the audio model in the place of the user's, for one sound.
    fn swapped(&mut self, e: &Engine, m: &Model) -> Result<String> {
        let app = self.app;
        let set = Choice {
            model: Some(m.id.clone()),
            npu_models: before(app, e, self.ran)?
                .choice
                .unwrap_or_default()
                .npu_models,
            ..Default::default()
        };
        self.swap(
            e,
            set,
            &format!("Starting {}. Chat waits meanwhile", m.name),
        )?;
        self.step("Making a sound");
        make_sound(app, m)
    }

    /// Starts `e` with `set` in the place of what runs, and waits for it. `restore` undoes it.
    fn swap(&mut self, e: &Engine, set: Choice, step: &str) -> Result<()> {
        let app = self.app;
        let note = Note {
            before: before(app, e, self.ran)?,
            set: Some(set.clone()),
        };
        save(note_file(app), &note)?;
        self.step(step);
        app.change_config(|c| c.engines.insert(e.id.clone(), set))?;
        engines::begin_with(app, &e.id, Fallback::Off).map_err(|e| anyhow!(e.1))?;
        ready(app, e)
    }

    /// Starts every other engine that has a model here and gets one answer from it. The one that
    /// is in use was asked already, under Chat.
    fn engines(&mut self, current: Option<&Engine>, wanted: bool) {
        let app = self.app;
        let asked = current.and_then(|e| {
            let works = self
                .report
                .checks
                .iter()
                .find(|c| c.title == "Chat")?
                .result;
            (works == Outcome::Works).then(|| e.id.clone())
        });
        let all = app.engines();
        for (at, e) in all.iter().enumerate() {
            let title = format!("Engine: {} {}", e.name, e.version);
            if asked.as_deref() == Some(e.id.as_str()) {
                self.add(&title, Outcome::Works, "It is the one you use. See Chat.");
                continue;
            }
            let Some(m) = small_model(app, e) else {
                self.skip(&title, "Not tried: no model for it is downloaded.");
                continue;
            };
            if !engines::has_image(app, e) {
                self.skip(&title, "Not tried: the engine itself isn't downloaded yet.");
                continue;
            }
            if !wanted {
                self.skip(&title, "You left it out.");
                continue;
            }
            if matches!(state(app, e), "starting" | "installing") || in_use(app) {
                self.skip(&title, "Not tried: the model was in use.");
                continue;
            }
            // Somebody may have changed things while the one before was tried.
            if load::<Note>(note_file(app)).is_some() {
                break;
            }
            let since = now();
            let step = format!("Trying {} ({} of {})", e.name, at + 1, all.len());
            let done = self.answer_from(e, m, &step);
            if !self.done(&title, done) {
                self.explain(unit::NAME, since);
            }
            // Before the next one, and before anything else that changes something.
            self.restore();
        }
    }

    fn answer_from(&mut self, e: &Engine, m: &Model, step: &str) -> Result<String> {
        let app = self.app;
        let mut set = Choice {
            model: Some(m.id.clone()),
            ..Default::default()
        };
        engines::fit(app, e, m, &mut set);
        self.swap(e, set, step)
            .with_context(|| format!("with {}", m.name))?;
        let answer =
            ask(app, 64).with_context(|| format!("it started with {}, but then", m.name))?;
        Ok(format!("With {} and the usual settings: {answer}", m.name))
    }

    fn pictures(&mut self, wanted: bool) {
        let title = "Pictures";
        let app = self.app;
        let Some(m) = images::to_try(app) else {
            return self.skip(title, "Not tried: no model for pictures is downloaded.");
        };
        if !wanted {
            return self.skip(title, "You left it out.");
        }
        if !engines::has_image(app, &halos::images::engine()) {
            return self.skip(title, "Not tried: the picture maker isn't downloaded yet.");
        }
        self.step("Making a picture");
        let held = images::holds_one(app);
        let since = now();
        let began = Instant::now();
        let done = self
            .handle
            .block_on(images::sample(app, &m))
            .map_err(|why| anyhow!(logs::scrub(app, &why, &[])))
            .map(|()| {
                let took = began.elapsed().as_secs();
                format!("{} made a picture in {took} seconds.", m.name)
            });
        // Too little memory beside the chat model says nothing of the picture maker.
        if let Err(e) = &done
            && e.to_string().starts_with(images::NO_ROOM)
        {
            self.skip(title, &format!("Not tried. {e}"));
        } else if !self.done(title, done) {
            self.explain(halos::images::CONTAINER, since);
        }
        if !held {
            images::release(app);
        }
    }

    /// Puts the engine back and says whether that worked.
    fn restore(&mut self) {
        let app = self.app;
        let Some(note) = load::<Note>(note_file(app)) else {
            return;
        };
        self.step("Putting your model back");
        let title = "Back as before";
        let done = (|| {
            if !put_back(app, &note)? {
                return Ok(None);
            }
            // One that had failed before is started again, and may fail again.
            if let Some(id) = &note.before.active
                && note.before.ran
            {
                let e = app.engine(id)?;
                ready(app, &e)?;
            }
            anyhow::Ok(Some(()))
        })();
        match done {
            // Once is enough, however many engines were tried.
            Ok(Some(())) if self.report.checks.iter().any(|c| c.title == title) => {}
            Ok(Some(())) => self.add(
                title,
                Outcome::Works,
                "The engine is as it was before the test.",
            ),
            Ok(None) => self.skip(
                title,
                "Somebody changed the engine during the test, so it stays that way.",
            ),
            Err(e) => {
                eprintln!("halosd: self-test: {e:#}");
                self.add(
                    title,
                    Outcome::Problem,
                    "The engine isn't as it was. Look under Engines and start your model.",
                );
            }
        }
        let _ = fs::remove_file(note_file(app));
    }
}

fn run(app: &Shared, handle: Handle, sleep: bool, sound: bool, others: bool) {
    let e = the_engine(app);
    let slept = idle::asleep(app);
    let mut r = Run {
        app,
        handle,
        ran: up(app),
        report: Report {
            at: now(),
            version: halos::version().into(),
            engine: e.as_deref().map_or(String::new(), |e| {
                let model = chosen(app, e).map_or(String::new(), |m| {
                    // A share's folder is named by a person.
                    if m.repo.starts_with("_share/") {
                        ", with a model copied from a share".into()
                    } else {
                        format!(", with {}", m.name)
                    }
                });
                format!("{} {}{model}", e.name, e.version)
            }),
            ..Default::default()
        },
    };
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        r.step("Looking at the machine");
        r.hardware();
        r.chat(e.as_deref());
        r.sleep(e.as_deref(), sleep);
        // A nap that went wrong is put right before the next thing changes.
        if load::<Note>(note_file(app)).is_some() {
            r.restore();
        }
        r.engines(e.as_deref(), others);
        r.sound(e.as_deref(), sound);
        r.restore();
        r.pictures(others);
        r.drives();
        r.halos_itself();
    }));
    if done.is_err() {
        r.add(
            "Self-test",
            Outcome::Problem,
            "Something went wrong inside halOS, so the test stopped early.",
        );
    }
    r.restore();
    // It slept before the test, and the test woke it.
    if slept
        && let Some(e) = &e
        && state(app, e) == "running"
    {
        idle::put_to_sleep(app, e, 0);
    }
    // What the test did to the engine belongs at the end.
    r.report.checks.sort_by_key(|c| c.title == "Back as before");
    r.report.finished = true;
    if let Err(e) = save(report_file(app), &r.report) {
        eprintln!("halosd: self-test: {e:#}");
    }
}

// ---- Routes ------------------------------------------------------------------------------------

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let e = the_engine(&app);
        let running = e
            .as_deref()
            .is_some_and(|e| matches!(state(&app, e), "running" | "asleep"));
        let others: Vec<String> = app
            .engines()
            .iter()
            .filter(|x| !(running && e.as_ref().is_some_and(|e| e.id == x.id)))
            .filter(|x| small_model(&app, x).is_some() && engines::has_image(&app, x))
            .map(|x| x.name.clone())
            .collect();
        let pictures = images::to_try(&app).is_some();
        // The sound check has to swap models, and there is one to swap in.
        let beside = crate::audio::to_try(&app).is_some();
        let swap = e.as_deref().filter(|_| !beside).and_then(|e| {
            let audio = chosen(&app, e).is_some_and(Model::makes_audio);
            sound_model(&app, e)
                .filter(|_| !(audio && running) && engines::can_make_audio(&app, e))
                .map(|m| m.name.clone())
        });
        Ok(Json(json!({
            "step": *lock(&app.selftest.step),
            "report": load::<Report>(report_file(&app)),
            "can_sleep": running,
            "other_engines": others,
            "pictures": pictures,
            "swap_for_sound": swap,
        })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Start {
    /// Put the model to sleep and wake it.
    sleep: bool,
    /// Swap in a model that makes audio.
    sound: bool,
    /// Start the other engines one after another, and make a picture.
    #[serde(default)]
    engines: bool,
}

pub async fn start(
    State(app): State<Shared>,
    _: Admin,
    crate::Body(b): crate::Body<Start>,
) -> Answer<Json<Value>> {
    let handle = Handle::current();
    blocking(move || {
        if speed::runs(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "The speed test is running. Try again when it is done.",
            );
        }
        {
            let mut step = lock(&app.selftest.step);
            if step.is_some() {
                return refuse(StatusCode::CONFLICT, "A test is running already.");
            }
            *step = Some("Starting".into());
        }
        let _ = fs::remove_file(report_file(&app));
        std::thread::spawn(move || {
            run(&app, handle, b.sleep, b.sound, b.engines);
            *lock(&app.selftest.step) = None;
        });
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut w = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        w.extend([1, 0, 1, 0, 0x80, 0xbb, 0, 0, 0, 0x77, 1, 0, 2, 0, 16, 0]);
        w.extend(b"data");
        w.extend((data.len() as u32).to_le_bytes());
        w.extend(data);
        w
    }

    #[test]
    fn only_what_the_firmware_really_says_is_named() {
        let of = |p: [&str; 3]| made_by(p.map(String::from));
        let all = of(["AMD\n", "Ryzen AI Halo\n", "X1\n"]);
        assert_eq!(all.as_deref(), Some("AMD Ryzen AI Halo board X1"));
        let some = of(["Default string", "Mini", ""]);
        assert_eq!(some.as_deref(), Some("Mini"));
        assert_eq!(of(["", "System Product Name", "Default string"]), None);
    }

    #[test]
    fn the_lines_that_say_why_are_picked() {
        let log = "starting\nloading weights\nerror: no device\n  at open()\nMemory in use\n";
        assert_eq!(telling(log), ["error: no device", "Memory in use"]);
        let many = "error 1\nerror 2\nerror 3\nerror 4\nerror 5\n";
        assert_eq!(telling(many), ["error 2", "error 3", "error 4", "error 5"]);
        assert!(telling("").is_empty());
    }

    #[test]
    fn silence_is_no_sound() {
        let said = audible(&wav(&[0, 3000, -3000])).unwrap();
        assert!(said.contains("loudest point is 9.2%"), "{said}");
        let quiet = audible(&wav(&[0, 1, -1])).unwrap_err().to_string();
        assert!(
            quiet.contains("only silence. It plays 0.0 seconds"),
            "{quiet}"
        );
        assert!(audible(&wav(&[])).is_err());
        assert!(audible(b"{\"error\":\"no\"}").is_err());
    }

    #[test]
    fn an_answer_needs_words() {
        let v = |m: Value| json!({ "choices": [{ "message": m }] });
        assert_eq!(said(&v(json!({ "content": "Hi" }))).unwrap(), "");
        assert!(said(&v(json!({ "content": "", "reasoning_content": "Hm" }))).is_ok());
        assert!(said(&v(json!({ "content": " " }))).is_err());
        let mut timed = v(json!({ "content": "Hi" }));
        timed["timings"] = json!({ "predicted_n": 100, "predicted_ms": 2000 });
        assert_eq!(said(&timed).unwrap(), " It wrote 50 tokens a second.");
    }
}
