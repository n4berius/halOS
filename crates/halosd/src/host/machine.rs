//! The machine: what it is, how busy it is, and what the user should know about it.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::system::run;
use halos::{menu, network, power};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, Fail, blocking, lock, now, refuse};
use crate::auth::{self, Admin, Role, Someone};
use crate::estimate::installed_gib;
use crate::{Body, Shared, engines, health, models, updates};

/// One reading. A value the machine doesn't give is null.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Metrics {
    t: u64,
    gpu_busy: Option<f64>,
    npu_busy: Option<f64>,
    cpu_busy: Option<f64>,
    memory_used: Option<f64>,
    power_w: Option<f64>,
    temp_c: Option<f64>,
    disk_read: Option<f64>,
    net_rx: Option<f64>,
    net_tx: Option<f64>,
    pub(crate) decode_tps: Option<f64>,
    prefill_tps: Option<f64>,
    pub(crate) requests: Option<f64>,
    pub(crate) queued: Option<f64>,
    pool_used: Option<f64>,
    cache_hit: Option<f64>,
    // Kept rows are read by place: new readings go at the end.
    first_token_s: Option<f64>,
    draft_hit: Option<f64>,
    longest_tokens: Option<f64>,
}

impl Metrics {
    fn fields(&mut self) -> [&mut Option<f64>; 18] {
        [
            &mut self.gpu_busy,
            &mut self.npu_busy,
            &mut self.cpu_busy,
            &mut self.memory_used,
            &mut self.power_w,
            &mut self.temp_c,
            &mut self.disk_read,
            &mut self.net_rx,
            &mut self.net_tx,
            &mut self.decode_tps,
            &mut self.prefill_tps,
            &mut self.requests,
            &mut self.queued,
            &mut self.pool_used,
            &mut self.cache_hit,
            &mut self.first_token_s,
            &mut self.draft_hit,
            &mut self.longest_tokens,
        ]
    }

    /// Many readings as one. Speeds are averaged over the time when the engine worked, since an idle
    /// night says nothing about them, and of replies and queues the most at once counts.
    fn together(points: &[Metrics]) -> Metrics {
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        Metrics::reduce(points, |i, v| match i {
            SPEEDS_FROM..COUNTS_FROM => {
                let worked: Vec<f64> = v.iter().copied().filter(|x| *x > 0.0).collect();
                if worked.is_empty() {
                    0.0
                } else {
                    mean(&worked)
                }
            }
            COUNTS_FROM..COUNTS_TO | LONGEST => v.iter().copied().fold(0.0, f64::max),
            _ => mean(v),
        })
    }

    fn highest(points: &[Metrics]) -> Metrics {
        Metrics::reduce(points, |_, v| v.iter().copied().fold(f64::MIN, f64::max))
    }

    /// Each value by its place in `fields`, from the readings that have it.
    fn reduce(points: &[Metrics], of: impl Fn(usize, &[f64]) -> f64) -> Metrics {
        let mut out = Metrics {
            t: points.last().map_or(0, |p| p.t),
            ..Default::default()
        };
        let mut all: Vec<Metrics> = points.to_vec();
        for (i, slot) in out.fields().into_iter().enumerate() {
            let v: Vec<f64> = all.iter_mut().filter_map(|p| *p.fields()[i]).collect();
            if !v.is_empty() {
                *slot = Some(of(i, &v));
            }
        }
        out
    }
}

/// Places in Metrics::fields: decode_tps and prefill_tps, then requests and queued.
const SPEEDS_FROM: usize = 9;
const COUNTS_FROM: usize = 11;
const COUNTS_TO: usize = 13;
const LONGEST: usize = 17;

/// What was usual in a stretch of time and the highest in it. For one reading both are the same.
type Pair = (Metrics, Metrics);

fn as_one(pairs: &[Pair]) -> Pair {
    let (usual, tops): (Vec<Metrics>, Vec<Metrics>) = pairs.iter().cloned().unzip();
    (Metrics::together(&usual), Metrics::highest(&tops))
}

/// How the readings are kept: the newest in full, older ones as the average of longer and longer
/// stretches. (seconds a stretch, how many of them)
const SECOND: (u64, usize) = (2, 1800);
const MINUTE: (u64, usize) = (60, 24 * 60);
const TEN: (u64, usize) = (600, 7 * 24 * 6);
const HOUR: (u64, usize) = (3600, 31 * 24);

#[derive(Default)]
struct History {
    seconds: VecDeque<Pair>,
    minutes: VecDeque<Pair>,
    tens: VecDeque<Pair>,
    hours: VecDeque<Pair>,
}

/// Makes one reading of each stretch in `from` that is over and that `to` doesn't have.
fn roll(from: &VecDeque<Pair>, to: &mut VecDeque<Pair>, (step, most): (u64, usize)) {
    let (Some(newest), last) = (from.back().map(|p| p.0.t), to.back().map_or(0, |p| p.0.t)) else {
        return;
    };
    if newest / step == last / step {
        return;
    }
    let fresh: Vec<Pair> = from
        .iter()
        .filter(|p| p.0.t / step > last / step && p.0.t / step < newest / step)
        .cloned()
        .collect();
    to.extend(
        fresh
            .chunk_by(|a, b| a.0.t / step == b.0.t / step)
            .map(as_one),
    );
    while to.len() > most {
        to.pop_front();
    }
}

impl History {
    fn add(&mut self, m: Metrics) {
        self.seconds.push_back((m.clone(), m));
        if self.seconds.len() > SECOND.1 {
            self.seconds.pop_front();
        }
        self.roll();
    }

    fn roll(&mut self) {
        roll(&self.seconds, &mut self.minutes, MINUTE);
        roll(&self.minutes, &mut self.tens, TEN);
        roll(&self.tens, &mut self.hours, HOUR);
    }

    /// The readings since `first`, about as fine as `step`: before them the coarser ones that go
    /// back further, and after them what isn't rolled up yet.
    fn since(&self, first: u64, step: u64) -> Vec<Pair> {
        let all = [&self.hours, &self.tens, &self.minutes, &self.seconds];
        let at = match step {
            0..60 => 3,
            60..600 => 2,
            600..3600 => 1,
            _ => 0,
        };
        let mut out: Vec<Pair> = all[at].iter().cloned().collect();
        for coarser in all[..at].iter().rev() {
            let from = out.first().map_or(u64::MAX, |p| p.0.t);
            let mut before: Vec<Pair> = coarser.iter().filter(|p| p.0.t < from).cloned().collect();
            before.append(&mut out);
            out = before;
        }
        for finer in &all[at + 1..] {
            let until = out.last().map_or(0, |p| p.0.t);
            let after: Vec<Pair> = finer.iter().filter(|p| p.0.t > until).cloned().collect();
            if !after.is_empty() {
                out.push(as_one(&after));
            }
        }
        out.retain(|p| p.0.t >= first);
        out
    }

    /// How far apart two readings are while halOS runs, at a time that long ago.
    fn reach(&self, t: u64) -> u64 {
        let from = |q: &VecDeque<Pair>| q.front().is_some_and(|p| p.0.t <= t);
        if from(&self.seconds) {
            20
        } else if from(&self.minutes) {
            150
        } else if from(&self.tens) {
            1300
        } else {
            7500
        }
    }
}

/// How long one bar of a chart can be. Longer ones start at midnight, 6:00 and so on.
const BARS: [u64; 14] = [
    3, 10, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 86400,
];

struct Bars {
    from: u64,
    step: u64,
    /// Those with readings, by the time they start.
    shown: Vec<Pair>,
}

/// Readings as a few wide bars. The chart starts where the readings do. A bar without one gets
/// the one before if halOS ran on, as `reach` tells. `zone` is what the browser's clock is ahead
/// of UTC.
fn bars(points: &[Pair], end: u64, zone: i64, least: u64, reach: impl Fn(u64) -> u64) -> Bars {
    let start = points.first().map_or(end, |p| p.0.t).min(end);
    let step = BARS
        .into_iter()
        .find(|s| *s >= least && (end - start) / s <= 30)
        .unwrap_or(BARS[BARS.len() - 1]);
    let bar = |t: u64| ((t as i64 + zone).div_euclid(step as i64) * step as i64 - zone) as u64;
    // A few bars at least, so that the first ones aren't as wide as the chart.
    let from = bar(start.min(end.saturating_sub(11 * step)));
    let mut shown: Vec<Pair> = vec![];
    let mut last: Option<Pair> = None;
    for c in points.chunk_by(|a, b| bar(a.0.t) == bar(b.0.t)) {
        let t = bar(c[0].0.t);
        let at = |t, (a, b): Pair| (Metrics { t, ..a }, Metrics { t, ..b });
        if let Some(l) = &last
            && c[0].0.t.saturating_sub(l.0.t) <= reach(l.0.t)
        {
            let next = bar(l.0.t) + step;
            shown.extend((next..t).step_by(step as usize).map(|t| at(t, l.clone())));
        }
        shown.push(at(t, as_one(c)));
        last = c.last().cloned();
    }
    Bars { from, step, shown }
}

/// A reading as it is kept on the disk: its time, then its values.
type Row = (u64, Vec<Option<f64>>);

fn to_row(mut m: Metrics) -> Row {
    // Four digits are enough for a chart.
    let short = |v: f64| format!("{v:.3e}").parse().unwrap_or(v);
    (m.t, m.fields().map(|v| v.map(short)).into())
}

/// A row from an earlier halOS has fewer values. None: from a later one, with values unknown here.
fn from_row((t, values): Row) -> Option<Metrics> {
    let mut m = Metrics {
        t,
        ..Default::default()
    };
    let fields = m.fields();
    if fields.len() < values.len() || values.len() < 15 {
        return None;
    }
    for (to, v) in fields.into_iter().zip(values) {
        *to = v;
    }
    Some(m)
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Saved {
    Tiers {
        minutes: Vec<(Row, Row)>,
        tens: Vec<(Row, Row)>,
        hours: Vec<(Row, Row)>,
    },
    /// Until 0.0.6: one a minute, for a week.
    Minutes(Vec<Row>),
}

impl History {
    fn to_save(&self) -> Saved {
        let rows = |q: &VecDeque<Pair>| {
            let rows = q.iter().cloned();
            rows.map(|(a, b)| (to_row(a), to_row(b))).collect()
        };
        Saved::Tiers {
            minutes: rows(&self.minutes),
            tens: rows(&self.tens),
            hours: rows(&self.hours),
        }
    }

    /// A clock that was wrong must not hold up the readings of today.
    fn from_saved(saved: Saved, now: u64) -> History {
        let mut h = History::default();
        let pairs = |rows: Vec<(Row, Row)>| -> VecDeque<Pair> {
            rows.into_iter()
                .filter_map(|(a, b)| Some((from_row(a)?, from_row(b)?)))
                .filter(|p| p.0.t <= now)
                .collect()
        };
        match saved {
            Saved::Tiers {
                minutes,
                tens,
                hours,
            } => {
                h.minutes = pairs(minutes);
                h.tens = pairs(tens);
                h.hours = pairs(hours);
            }
            Saved::Minutes(rows) => {
                h.minutes = pairs(rows.into_iter().map(|r| (r.clone(), r)).collect());
                h.roll();
                let more = h.minutes.len().saturating_sub(MINUTE.1);
                h.minutes.drain(..more);
            }
        }
        h
    }
}

fn history_file(app: &App) -> std::path::PathBuf {
    app.env.secure.with_file_name("metrics.json")
}

/// Keeps the month's readings, so that the charts go on after a restart. They aren't secret.
pub fn save_history(app: &App) {
    let saved = {
        let h = lock(&app.machine.history);
        if h.minutes.is_empty() {
            return;
        }
        h.to_save()
    };
    let done = serde_json::to_vec(&saved)
        .map_err(Into::into)
        .and_then(|t| halos::system::write_file(&history_file(app), &t, 0o600));
    if let Err(e) = done {
        eprintln!("halosd: can't keep the readings: {e:#}");
    }
}

pub fn load_history(app: &App) {
    let Ok(text) = fs::read(history_file(app)) else {
        return;
    };
    if let Ok(saved) = serde_json::from_slice(&text) {
        *lock(&app.machine.history) = History::from_saved(saved, now());
    }
}

/// Counters that only grow, from the reading before.
#[derive(Default)]
struct Counters {
    at: Option<Instant>,
    cpu: (f64, f64),
    disk: f64,
    net: (f64, f64),
    prompt: (f64, f64),
    draft: (f64, f64),
}

/// What halOS itself saw of requests since the last reading, for what no engine tells alike.
#[derive(Default)]
struct Seen {
    first: (f64, u32),
    /// Since halOS started, for Prometheus.
    first_ever: (f64, u64),
    longest: u64,
}

#[derive(Default)]
pub struct Machine {
    before: Mutex<Counters>,
    history: Mutex<History>,
    /// The engine's own metrics as it gave them. It counts some since the last time it was asked,
    /// so halOS asks and everybody else reads this.
    engine_text: Mutex<String>,
    seen: Mutex<Seen>,
}

impl Machine {
    /// A reply began this many seconds after the engine got the request.
    pub fn first_token(&self, seconds: f64) {
        let mut s = lock(&self.seen);
        s.first = (s.first.0 + seconds, s.first.1 + 1);
        s.first_ever = (s.first_ever.0 + seconds, s.first_ever.1 + 1);
    }

    /// The tokens one request used, prompt and reply together.
    pub fn used(&self, tokens: u64) {
        let mut s = lock(&self.seen);
        s.longest = s.longest.max(tokens);
    }

    pub(crate) fn now(&self) -> Option<Metrics> {
        lock(&self.history).seconds.back().map(|p| p.0.clone())
    }
}

fn read(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap_or_default()
}

fn number(p: impl AsRef<Path>) -> Option<f64> {
    read(p).trim().parse().ok()
}

fn cpu() -> (f64, f64) {
    let v: Vec<f64> = read("/proc/stat")
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .skip(1)
        .take(8)
        .filter_map(|x| x.parse().ok())
        .collect();
    if v.len() < 5 {
        return (0.0, 0.0);
    }
    let total: f64 = v.iter().sum();
    (total - v[3] - v[4], total)
}

pub(crate) fn memory_used() -> Option<f64> {
    let text = read("/proc/meminfo");
    let get = |k: &str| {
        let l = text.lines().find_map(|l| l.strip_prefix(k))?;
        l.trim().trim_end_matches(" kB").parse::<f64>().ok()
    };
    Some((get("MemTotal:")? - get("MemAvailable:")?) * 1024.0)
}

/// Bytes read from the real disks since the start.
fn disk_read() -> f64 {
    let whole = |n: &str| {
        let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
        n.strip_prefix("nvme")
            .and_then(|r| r.split_once('n'))
            .is_some_and(|(a, b)| digits(a) && digits(b))
            || ((n.starts_with("sd") || n.starts_with("vd"))
                && n[2..].chars().all(|c| c.is_ascii_lowercase()))
    };
    read("/proc/diskstats")
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|f| f.len() > 5 && whole(f[2]))
        .filter_map(|f| f[5].parse::<f64>().ok())
        .sum::<f64>()
        * 512.0
}

fn net() -> (f64, f64) {
    let mut sum = (0.0, 0.0);
    for l in read("/proc/net/dev").lines() {
        let Some((name, rest)) = l.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if !(name.starts_with("en") || name.starts_with("eth") || name.starts_with("wl")) {
            continue;
        }
        let v: Vec<f64> = rest
            .split_whitespace()
            .filter_map(|x| x.parse().ok())
            .collect();
        if v.len() > 8 {
            sum.0 += v[0];
            sum.1 += v[8];
        }
    }
    sum
}

/// Tokens the engine writes each second, as of the last reading.
pub(crate) fn writing_now(app: &App) -> Option<f64> {
    app.machine.now()?.decode_tps
}

pub(crate) fn gpu_busy() -> Option<f64> {
    (0..4).find_map(|n| number(format!("/sys/class/drm/card{n}/device/gpu_busy_percent")))
}

pub(crate) fn temperature() -> Option<f64> {
    fs::read_dir("/sys/class/hwmon")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| read(p.join("name")).trim() == "amdgpu")
        .and_then(|p| number(p.join("temp1_input")))
        .map(|t| t / 1000.0)
}

/// Prometheus text to values. Labels are left out: halOS reads only single values.
fn parse(text: &str) -> BTreeMap<&str, f64> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (name, v) = l.trim().rsplit_once(' ')?;
            Some((name.split('{').next()?, v.parse().ok()?))
        })
        .collect()
}

/// The first of these that the engine gives. Engines name the same thing differently.
fn first(engine: &BTreeMap<&str, f64>, names: &[&str]) -> Option<f64> {
    names.iter().find_map(|n| engine.get(n).copied())
}

// Halogen and llama.cpp, then Tessera, Loom and vLLM.
const REQUESTS: &[&str] = &[
    "llamacpp:requests_processing",
    "tessera:requests_running",
    "vllm:num_requests_running",
    "loom_serve_model_active_requests",
];
const QUEUED: &[&str] = &[
    "llamacpp:requests_deferred",
    "tessera:requests_waiting",
    "vllm:num_requests_waiting",
    "loom_serve_model_queued_requests",
];
const REUSED: &[&str] = &[
    "halogen:prompt_tokens_cached_total",
    "llamacpp:prompt_tokens_cached_total",
    "tessera:prompt_tokens_cached_total",
    "vllm:prompt_tokens_cached_total",
];
const DRAFTED: &[&str] = &[
    "halogen:draft_tokens_total",
    "llamacpp:spec_decode_num_draft_tokens_total",
    "tessera:spec_draft_tokens_total",
    "vllm:spec_decode_num_draft_tokens_total",
];
const ACCEPTED: &[&str] = &[
    "halogen:draft_tokens_accepted_total",
    "llamacpp:spec_decode_num_accepted_tokens_total",
    "tessera:spec_accepted_tokens_total",
    "vllm:spec_decode_num_accepted_tokens_total",
];

/// How full the memory for conversations is, in percent.
fn pool_used(engine: &BTreeMap<&str, f64>) -> Option<f64> {
    if let Some(r) = first(
        engine,
        &["llamacpp:kv_cache_usage_ratio", "vllm:kv_cache_usage_perc"],
    ) {
        return Some(r * 100.0);
    }
    let size = first(engine, &["vllm:kv_cache_size_tokens"]).filter(|s| *s > 0.0)?;
    Some(first(engine, &["vllm:kv_active_tokens"])? / size * 100.0)
}

/// What the engine that runs now tells, and what halOS knows of it. A value it doesn't give is
/// left out. Numbers only: nothing of what anyone wrote.
pub(crate) fn engine_now(app: &App) -> Value {
    if engines::running(app).is_none() {
        return Value::Null;
    }
    let text = lock(&app.machine.engine_text).clone();
    described(&parse(&text), engines::slots(app))
}

fn described(e: &BTreeMap<&str, f64>, slots: Option<usize>) -> Value {
    // What the charts of this engine can show. halOS measures the last two itself.
    let has = [
        (
            "decode_tps",
            first(e, &["llamacpp:predicted_tokens_seconds"]).is_some(),
        ),
        (
            "prefill_tps",
            first(e, &["llamacpp:prompt_tokens_seconds"]).is_some(),
        ),
        ("requests", first(e, REQUESTS).is_some()),
        ("queued", first(e, QUEUED).is_some()),
        ("pool_used", pool_used(e).is_some()),
        ("cache_hit", first(e, REUSED).is_some()),
        // An engine counts no guesses both where it can't guess and where it hasn't yet.
        ("draft_hit", first(e, DRAFTED).is_some_and(|n| n > 0.0)),
        ("first_token_s", true),
        ("longest_tokens", true),
    ];
    let offers: Vec<_> = has.iter().filter(|h| h.1).map(|h| h.0).collect();
    let get = |n| e.get(n).copied();
    let saved = get("halogen:cache_entries").map(|entries| {
        let disk = get("halogen:cache_disk_enabled").is_some_and(|v| v > 0.0);
        json!({
            "entries": entries,
            "bytes": get("halogen:cache_bytes"),
            "dropped": get("halogen:cache_evicted_total"),
            "disk_bytes": get("halogen:cache_disk_bytes").filter(|_| disk),
            "disk_budget": get("halogen:cache_disk_budget_bytes").filter(|b| disk && *b > 0.0),
        })
    });
    json!({
        "offers": offers,
        "slots": slots,
        "waiting_for_memory": get("halogen:kv_pool_waiting_for_room"),
        "saved": saved,
    })
}

fn ask_engine(app: &App) -> Option<String> {
    let (e, key) = engines::running(app)?;
    let agent: ureq::Agent = halos::run::to_container(std::time::Duration::from_secs(3))
        .build()
        .into();
    agent
        .get(format!("http://127.0.0.1:{}/metrics", e.port))
        .header("Authorization", format!("Bearer {key}"))
        .call()
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()
}

/// What the chip uses now. While developing there is no sensor, so it is made up.
pub(crate) fn watts(app: &App, working: bool) -> Option<f64> {
    let pretend = app
        .env
        .fake_memory
        .map(|_| if working { 110.0 } else { 14.0 });
    power::status().watts.or(pretend)
}

/// Takes one reading. Called every two seconds.
pub fn sample(app: &App) {
    let m = &app.machine;
    let text = ask_engine(app).unwrap_or_default();
    let engine = parse(&text);
    let mut before = lock(&m.before);
    let at = Instant::now();
    let s = before.at.map(|b| at.duration_since(b).as_secs_f64());
    let rate = |now: f64, then: f64| s.filter(|s| *s > 0.0).map(|s| (now - then).max(0.0) / s);
    let (cpu, disk, net) = (cpu(), disk_read(), net());
    let get = |k: &str| engine.get(k).copied();
    // Halogen counts the reused part in the total, llama.cpp beside it. Tessera gives totals only.
    let read_total = first(
        &engine,
        &[
            "llamacpp:prompt_tokens_total",
            "tessera:prompt_tokens_total",
            "vllm:prompt_tokens_total",
        ],
    )
    .unwrap_or(0.0);
    let reused = first(&engine, REUSED).unwrap_or(0.0);
    let prompt = if engine.contains_key("llamacpp:prompt_tokens_cached_total") {
        (reused, read_total + reused)
    } else {
        (reused, read_total)
    };
    let draft = (
        first(&engine, ACCEPTED).unwrap_or(0.0),
        first(&engine, DRAFTED).unwrap_or(0.0),
    );
    let processing = first(&engine, REQUESTS);
    let waiting = first(&engine, QUEUED);
    let working = processing.is_some_and(|n| n > 0.0);
    let watts = watts(app, working);
    // After a longer gap nobody knows what it used meanwhile.
    if let (Some(w), Some(s)) = (watts, s.filter(|s| *s < 15.0)) {
        crate::usage::burn(app, w, s, working);
        crate::made::meter(app, w, s);
    }
    let (cached, asked) = (prompt.0 - before.prompt.0, prompt.1 - before.prompt.1);
    // Nothing to compare with at the first reading of an engine that already counted.
    let (right, guessed) = (draft.0 - before.draft.0, draft.1 - before.draft.1);
    let (first_token, longest) = {
        let mut s = lock(&m.seen);
        let (sum, n) = std::mem::take(&mut s.first);
        let longest = std::mem::take(&mut s.longest);
        (
            (n > 0).then(|| sum / f64::from(n)),
            (longest > 0).then_some(longest as f64),
        )
    };
    let now_ = Metrics {
        t: now(),
        gpu_busy: gpu_busy(),
        npu_busy: None,
        cpu_busy: (s.is_some() && cpu.1 > before.cpu.1)
            .then(|| (cpu.0 - before.cpu.0) / (cpu.1 - before.cpu.1) * 100.0),
        memory_used: memory_used(),
        power_w: watts,
        temp_c: temperature(),
        disk_read: rate(disk, before.disk),
        net_rx: rate(net.0, before.net.0),
        net_tx: rate(net.1, before.net.1),
        decode_tps: get("llamacpp:predicted_tokens_seconds"),
        prefill_tps: get("llamacpp:prompt_tokens_seconds"),
        requests: processing,
        // Those that halOS holds back wait for the same.
        queued: waiting.map(|n| n + app.line.waiting() as f64),
        pool_used: pool_used(&engine),
        cache_hit: (asked > 0.0 && cached >= 0.0).then(|| (cached / asked * 100.0).min(100.0)),
        first_token_s: first_token,
        draft_hit: (s.is_some() && guessed > 0.0 && right >= 0.0)
            .then(|| (right / guessed * 100.0).min(100.0)),
        longest_tokens: longest,
    };
    *before = Counters {
        at: Some(at),
        cpu,
        disk,
        net,
        prompt,
        draft,
    };
    drop(before);
    *lock(&m.engine_text) = text;
    lock(&m.history).add(now_);
}

/// The temperature over the last five minutes, once there are readings for that long.
pub fn heat(app: &App) -> Option<f64> {
    let h = lock(&app.machine.history);
    let from = h.seconds.back()?.0.t.saturating_sub(300);
    if h.seconds.front()?.0.t > from {
        return None;
    }
    let last: Vec<f64> = h
        .seconds
        .iter()
        .rev()
        .take_while(|p| p.0.t >= from)
        .filter_map(|p| p.0.temp_c)
        .collect();
    (!last.is_empty()).then(|| last.iter().sum::<f64>() / last.len() as f64)
}

/// Whether the engine answers someone, as of the last reading.
pub fn busy(app: &App) -> bool {
    app.machine
        .now()
        .and_then(|m| m.requests)
        .is_some_and(|n| n > 0.0)
}

pub fn hostname() -> String {
    halos::network::hostname()
}

/// The version of the GPU's instruction set, such as 110501 for Strix Halo.
fn gpu_version() -> Option<u64> {
    fs::read_dir("/sys/class/kfd/kfd/topology/nodes")
        .ok()?
        .flatten()
        .filter_map(|n| {
            read(n.path().join("properties")).lines().find_map(|l| {
                l.strip_prefix("gfx_target_version ")?
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
        })
        .max()
        .filter(|v| *v > 0)
}

fn chip() -> String {
    read("/proc/cpuinfo")
        .lines()
        .find_map(|l| l.strip_prefix("model name")?.split_once(':'))
        .map_or(String::new(), |(_, n)| n.trim().to_owned())
}

pub(crate) fn system_json(app: &App) -> Value {
    let dmi = |f: &str| {
        let t = read(format!("/sys/class/dmi/id/{f}")).trim().to_owned();
        let useless = [
            "",
            "Default string",
            "System Product Name",
            "To be filled by O.E.M.",
        ];
        (!useless.contains(&t.as_str())).then_some(t)
    };
    let mut name = dmi("product_name").unwrap_or_else(|| "This machine".into());
    let mut chip = chip();
    let mut version = gpu_version();
    let mut npu = Path::new("/dev/accel/accel0").exists();
    let usable = app.memory_gib();
    let mut installed = installed_gib(usable + halos::system::graphics_memory_gib());
    if let Some(m) = app.env.fake_memory {
        (name, chip) = (
            "Pretend Strix Halo".into(),
            "AMD Ryzen AI Max+ 395 w/ Radeon 8060S".into(),
        );
        (version, npu, installed) = (Some(110501), true, m);
    }
    let gpu_name = chip
        .split_once("w/ ")
        .map_or("AMD graphics", |(_, g)| g)
        .to_owned();
    let chip = chip.split(" w/ ").next().unwrap_or_default().to_owned();
    let uptime: f64 = read("/proc/uptime")
        .split(' ')
        .next()
        .and_then(|u| u.parse().ok())
        .unwrap_or(0.0);
    json!({
        "version": halos::version(), "hostname": hostname(), "uptime_s": uptime as u64,
        "name": name, "chip": chip, "memory_gib": installed, "usable_gib": usable,
        "gpu": { "present": version.is_some(), "name": if version.is_some() { gpu_name } else { String::new() },
                 "supported": version == Some(110501) },
        "npu": { "present": npu, "why": halos::iommu::npu_problem(npu) },
        "disk": models::disk(app),
        "drives": health::json(app),
        "addresses": network::local_name().iter().chain(&menu::addresses())
            .map(|a| format!("http://{a}")).collect::<Vec<_>>(),
    })
}

pub fn alerts(app: &App) -> Vec<Value> {
    let mut all = Vec::new();
    let mut add = |id: String, level: &str, title: String, text: String, link: &str| {
        all.push(json!({ "id": id, "level": level, "title": title, "text": text, "link": link }));
    };
    for e in app.engines() {
        let s = engines::summary(app, &e);
        if s.state == "failed" {
            add(
                format!("engine-{}-{}", e.id, short_hash(&s.message)),
                "error",
                format!("{} isn't running", e.name),
                s.message,
                &format!("/engines/{}/log", e.id),
            );
        }
    }
    let failed = crate::recall::failed_start(app);
    if let (Some(at), Some(name)) = (failed["at"].as_u64(), failed["model_name"].as_str()) {
        let engine = failed["engine"].as_str().unwrap_or_default();
        let runs = match (
            failed["outcome"].as_str(),
            failed["running"]["model_name"].as_str(),
        ) {
            (Some("same_model"), _) => "It runs again the way it last worked.".into(),
            (_, Some(other)) => format!("{other} runs instead."),
            _ => "Nothing else could be started.".into(),
        };
        add(
            format!("failed-start-{at}"),
            "warning",
            format!("{name} didn't start"),
            runs,
            &format!("/engines/{engine}"),
        );
    }
    for (id, name, version) in updates::news(app) {
        let patch = id == "halos" && updates::is_patch(&version, halos::version());
        add(
            format!("update-{id}-{version}"),
            "info",
            if patch {
                format!("Security patch {version} is out")
            } else {
                format!("{name} {version} is out")
            },
            if patch {
                "It brings Fedora's security fixes to halOS, and changes nothing else.".into()
            } else {
                "See what's new and choose when to restart.".into()
            },
            "/system/updates",
        );
    }
    for (id, name, why) in crate::newer::taken_back(app) {
        add(
            format!("model-failed-{id}"),
            "warning",
            format!("The newer {name} didn't start, so halOS went back"),
            format!("The version before is running again. {why}"),
            "/models/installed",
        );
    }
    if let Some((id, name)) = crate::check::alert(app) {
        add(
            format!("update-check-{id}"),
            "warning",
            format!("{name} does worse since the update"),
            "Compare it with before, and go back if you want.".into(),
            "/dashboard",
        );
    }
    for (id, name) in crate::newer::news(app) {
        add(
            format!("model-{id}"),
            "info",
            format!("{name} has a newer version"),
            "See how large it is and choose when to update.".into(),
            "/models/installed",
        );
    }
    if let Some(why) = crate::https::problem(app) {
        add(
            format!("https-{}", short_hash(&why)),
            "warning",
            "HTTPS needs your attention".into(),
            why,
            "/settings/https",
        );
    }
    if let Some(why) = crate::mail::problem(app) {
        add(
            format!("mail-{}", short_hash(&why)),
            "warning",
            "Alerts can't be sent by email".into(),
            why,
            "/system/alerts",
        );
    }
    if let Some(why) = crate::phone::problem(app) {
        add(
            format!("phone-{}", short_hash(&why)),
            "warning",
            "Alerts can't reach your phone".into(),
            why,
            "/system/alerts",
        );
    }
    if let Some(why) = crate::webhook::problem(app) {
        add(
            format!("webhook-{}", short_hash(&why)),
            "warning",
            "Alerts can't reach your webhook".into(),
            why,
            "/system/alerts",
        );
    }
    if let Some(why) = crate::autosave::problem(app) {
        add(
            format!("backup-{}", short_hash(&why)),
            "warning",
            "The settings backup failed".into(),
            format!("{why} halOS tries again every hour."),
            "/system/backup",
        );
    }
    if crate::recovery::made(app) == Some(false) {
        add(
            "recovery-key".into(),
            "warning",
            "Save a recovery key".into(),
            "Without it, your settings and keys are lost if this machine breaks and you move its drive."
                .into(),
            "/system/backup",
        );
    }
    let (total, free) = models::space(&app.env.models);
    let room = crate::drives::room(app, free);
    if total > 0 && room < 20 << 30 && !app.env.dev() && !crate::live::in_memory(app) {
        add(
            "disk-low".into(),
            "warning",
            "The disk is almost full".into(),
            format!(
                "{} GB is free. Delete a model you don't use to make room.",
                free / 1_000_000_000
            ),
            "/models/installed",
        );
    }
    let gone = crate::drives::missing(app);
    if !gone.is_empty() {
        add(
            format!("drive-missing-{}", short_hash(&gone.join("/"))),
            "warning",
            "A drive for models is missing".into(),
            format!(
                "These models are on it and can't be used: {}. Put the drive back, or download them again.",
                gone.join(", ")
            ),
            "/storage",
        );
    }
    for (id, level, title, text) in health::problems(app) {
        add(id, level, title, text, "/storage");
    }
    if app.env.fake_memory.is_none() && gpu_version() != Some(110501) {
        add(
            "no-gpu".into(),
            "warning",
            "This isn't a supported machine".into(),
            "halOS found no AMD Strix Halo graphics here, which the engines need. Models can't run."
                .into(),
            "/system",
        );
    }
    if let Some((id, title, text)) = set_aside(halos::system::graphics_memory_gib()) {
        add(id, "warning", title, text, "/system");
    }
    all.extend(crate::asks::alerts(app));
    let dismissed = app.web(|w| w.dismissed.clone()).unwrap_or_default();
    all.retain(|a| !dismissed.iter().any(|d| a["id"] == d.as_str()));
    all
}

/// What to say when the firmware keeps much of the memory for graphics only, as some machines do
/// as they are sold. Id, title and text.
fn set_aside(gib: u64) -> Option<(String, String, String)> {
    (gib >= 8).then(|| {
        (
            format!("graphics-memory-{gib}"),
            format!("The firmware keeps {gib} GB for graphics only"),
            "Models can't count on that memory. In the machine's firmware settings, set the graphics memory to the smallest size. It is often called UMA frame buffer or dedicated graphics memory.".into(),
        )
    })
}

fn short_hash(s: &str) -> String {
    use sha2::Digest;
    halos::system::hex(&sha2::Sha256::digest(s.as_bytes())[..4])
}

// ---- Routes ------------------------------------------------------------------------------------------

pub async fn overview(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        let admin = me.role == Role::Admin;
        let engines: Vec<_> = app
            .engines()
            .iter()
            .map(|e| engines::summary(&app, e))
            .map(|s| if admin { s } else { s.for_everyone() })
            .collect();
        let now = app.machine.now();
        // The model as the sign-in page draws it, on a new chat.
        let (_, core_model, core_size) = engines::at_a_glance(&app);
        Ok(Json(json!({
            "engines": engines,
            "core": { "model": core_model, "size": core_size },
            "folding": crate::folding::working(&app).is_some(),
            "going": crate::going::list(&app, &me.name, admin),
            "audio": crate::audio::ready(&app),
            "sound_engine": crate::installed::for_viewer(crate::audio::program(&app), admin),
            "images": crate::images::ready(&app),
            "makers": crate::makers::ready(&app),
            "picture_engine": crate::installed::for_viewer(crate::images::program(&app), admin),
            "comfyui": admin && crate::comfyui::offered(&app),
            "bench_tools": if admin { crate::installed::bench_tools(&app) } else { Value::Null },
            "system_drive": if admin { crate::installed::drive_json(&app) } else { Value::Null },
            "jobs": if admin { app.jobs.json() } else { vec![] },
            "alerts": if admin { alerts(&app) } else { vec![] },
            "failed_start": if admin { crate::recall::failed_start(&app) } else { Value::Null },
            "update_check": if admin { crate::check::status(&app) } else { Value::Null },
            "now": now,
            "own": if admin { crate::own::parts(&app) } else { vec![] },
            "engine_now": if admin { engine_now(&app) } else { Value::Null },
            "restarting": halos::update::restarting(),
            // Who this answer is for: a page that was left open may be somebody else's by now.
            "me": me.name,
            "nexus": crate::pool::nexus(&app),
            "version": halos::version(),
        })))
    })
    .await
}

pub async fn system(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(system_json(&app)))).await
}

pub async fn dismiss(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
) -> Answer<Json<Value>> {
    app.change_web(|w| {
        w.dismissed.retain(|d| *d != id);
        w.dismissed.push(id);
        let extra = w.dismissed.len().saturating_sub(100);
        w.dismissed.drain(..extra);
        Ok(Json(json!({})))
    })
}

#[derive(Deserialize)]
pub struct Power {
    action: String,
}

pub async fn power(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<Power>,
) -> Answer<Json<Value>> {
    let what = match b.action.as_str() {
        "restart" => "reboot",
        "shutdown" => "poweroff",
        _ => return refuse(StatusCode::BAD_REQUEST, "Choose restart or shut down."),
    };
    if app.env.dev() {
        println!("halosd: would run systemctl {what}");
        app.iommu.restarted();
        return Ok(Json(json!({})));
    }
    blocking(move || {
        run(Command::new("systemctl").arg(what))?;
        Ok(Json(json!({})))
    })
    .await
}

#[derive(Deserialize)]
pub struct Range {
    range: Option<String>,
    /// Seconds that the browser's clock is ahead of UTC.
    #[serde(default)]
    zone: i64,
}

pub async fn metrics(
    State(app): State<Shared>,
    _: Admin,
    Query(q): Query<Range>,
) -> Answer<Json<Value>> {
    // How far back, and the shortest bar that the readings from then are good for.
    let (seconds, least) = match q.range.as_deref() {
        Some("live") => (90, 3),
        Some("5m") => (300, 10),
        Some("30m") => (1800, 30),
        Some("24h") => (86400, 60),
        Some("7d") => (7 * 86400, 60),
        Some("30d") => (30 * 86400, 60),
        _ => (3600, 30),
    };
    let zone = q.zone.clamp(-50_400, 50_400);
    let h = lock(&app.machine.history);
    // Up to the last reading, unless that is old: a bar that just began isn't a gap.
    let last = h.seconds.back().map(|p| p.0.clone());
    let end = last
        .as_ref()
        .map(|m| m.t)
        .filter(|t| now().saturating_sub(*t) < 20)
        .unwrap_or_else(now);
    let first = end.saturating_sub(seconds);
    // The step that a full range would get.
    let step = BARS
        .into_iter()
        .find(|s| seconds / s <= 30)
        .unwrap_or(86400);
    let mut points = h.since(first, step.min(3600).max(least) - 1);
    let reach = |t| h.reach(t);
    let mut b = bars(&points, end, zone, least, reach);
    if b.step < step {
        // Little history: finer readings for the shorter bars.
        points = h.since(first, b.step);
        b = bars(&points, end, zone, least, reach);
    }
    let whole = as_one(&points);
    let (usual, tops): (Vec<Metrics>, Vec<Metrics>) = b.shown.into_iter().unzip();
    Ok(Json(json!({
        "from": b.from, "step": b.step, "end": end, "points": usual, "tops": tops, "now": last,
        "average": whole.0, "highest": whole.1,
    })))
}

/// For Prometheus: the machine's readings, then everything the engine tells.
pub async fn prometheus(State(app): State<Shared>, headers: HeaderMap) -> Answer<Response> {
    let who = auth::api_caller(&app, &headers)?;
    let allowed = who.kind == "service" && who.scope != "models";
    if !allowed {
        return Err(Fail(
            StatusCode::FORBIDDEN,
            "This needs a service key for metrics.".into(),
        ));
    }
    let mut out = String::new();
    let mut put = |name: &str, help: &str, v: Option<f64>| {
        if let Some(v) = v {
            out += &format!(
                "# HELP halos_{name} {help}\n# TYPE halos_{name} gauge\nhalos_{name} {v}\n"
            );
        }
    };
    let m = app.machine.now().unwrap_or_default();
    put("gpu_busy_percent", "How busy the GPU is.", m.gpu_busy);
    put("cpu_busy_percent", "How busy the processor is.", m.cpu_busy);
    put("memory_used_bytes", "Memory in use.", m.memory_used);
    put(
        "memory_total_bytes",
        "Memory the system sees.",
        Some((app.memory_gib() << 30) as f64),
    );
    put(
        "power_watts",
        "What the processor, GPU and NPU use together.",
        m.power_w,
    );
    put("temperature_celsius", "The GPU's temperature.", m.temp_c);
    put("disk_read_bytes_per_second", "Read from disk.", m.disk_read);
    put("network_receive_bytes_per_second", "Received.", m.net_rx);
    put("network_transmit_bytes_per_second", "Sent.", m.net_tx);
    let (total, free) = models::space(&app.env.models);
    put(
        "models_disk_size_bytes",
        "The disk for models.",
        Some(total as f64),
    );
    put("models_disk_free_bytes", "Free on it.", Some(free as f64));
    put(
        "engine_up",
        "1 while an engine answers requests.",
        Some(f64::from(u8::from(engines::running(&app).is_some()))),
    );
    put(
        "engine_asleep",
        "1 while an engine sleeps until the next request.",
        Some(f64::from(u8::from(crate::idle::asleep(&app)))),
    );
    let (sum, count) = lock(&app.machine.seen).first_ever;
    out += &format!(
        "# HELP halos_time_to_first_token_seconds From the engine getting a request to the first word of a streamed reply.\n# TYPE halos_time_to_first_token_seconds summary\nhalos_time_to_first_token_seconds_sum {sum}\nhalos_time_to_first_token_seconds_count {count}\n"
    );
    out += &lock(&app.machine.engine_text);
    Ok(([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], out).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prometheus_text_is_read() {
        let v = parse("# HELP a b\nllamacpp:x 1.5\nhalogen:info{version=\"1 2\"} 1\nbad\n");
        assert_eq!((v["llamacpp:x"], v["halogen:info"]), (1.5, 1.0));
        assert_eq!(v.len(), 2);
    }

    #[test]
    fn an_engine_offers_only_what_it_tells() {
        let offers = |text| described(&parse(text), Some(4))["offers"].to_string();
        let llama =
            "llamacpp:requests_processing 0\nllamacpp:spec_decode_num_draft_tokens_total 0\n";
        assert_eq!(
            offers(llama),
            r#"["requests","first_token_s","longest_tokens"]"#
        );
        let halogen = "halogen:draft_tokens_total 8\nllamacpp:kv_cache_usage_ratio 0.5\nhalogen:cache_entries 2\n";
        assert_eq!(
            offers(halogen),
            r#"["pool_used","draft_hit","first_token_s","longest_tokens"]"#
        );
        let now = described(&parse(halogen), None);
        assert_eq!(now["saved"]["entries"], 2.0);
        assert!(now["saved"]["disk_bytes"].is_null());
        assert!(described(&parse(llama), None)["saved"].is_null());
    }

    #[test]
    fn readings_kept_by_an_earlier_halos_are_read() {
        let m = from_row((5, vec![Some(1.0); 15])).unwrap();
        assert_eq!((m.cache_hit, m.first_token_s), (Some(1.0), None));
        assert!(from_row((5, vec![Some(1.0); 19])).is_none());
    }

    #[test]
    fn averages_skip_what_is_missing() {
        let p = |t, g| Metrics {
            t,
            gpu_busy: g,
            ..Default::default()
        };
        let a = Metrics::together(&[p(1, Some(10.0)), p(2, None), p(3, Some(20.0))]);
        assert_eq!((a.t, a.gpu_busy, a.cpu_busy), (3, Some(15.0), None));
    }

    #[test]
    fn idle_time_does_not_slow_the_engine_down() {
        let p = |tps, n| Metrics {
            decode_tps: Some(tps),
            requests: Some(n),
            ..Default::default()
        };
        let all = [p(0.0, 0.0), p(40.0, 2.0), p(0.0, 0.0), p(30.0, 1.0)];
        let t = Metrics::together(&all);
        assert_eq!((t.decode_tps, t.requests), (Some(35.0), Some(2.0)));
        assert_eq!(Metrics::highest(&all).decode_tps, Some(40.0));
        assert_eq!(Metrics::together(&all[..1]).decode_tps, Some(0.0));
        assert_eq!(t.prefill_tps, None);
    }

    fn reading(t: u64, tps: f64) -> Metrics {
        Metrics {
            t,
            gpu_busy: Some(1.0),
            decode_tps: Some(tps),
            ..Default::default()
        }
    }

    #[test]
    fn a_chart_has_a_few_wide_bars_from_where_the_readings_start() {
        let end = 1_766_500_000;
        let minutes = |n: u64| -> Vec<Pair> {
            let all = (0..n).map(|i| reading(end - (n - 1 - i) * 60, 0.0));
            all.map(|m| (m.clone(), m)).collect()
        };
        let show = |n, zone| bars(&minutes(n), end, zone, 60, |_| 150);
        // Three hours of readings.
        let b = show(180, 0);
        assert_eq!((b.step, b.shown.len()), (600, 19));
        assert_eq!(b.shown[0].0.t, b.from);
        // A week: six hours a bar, from midnight where the person is.
        let zone = -5 * 3600;
        let b = show(7 * 24 * 60, zone);
        assert_eq!(b.step, 21600);
        assert!((28..=29).contains(&b.shown.len()), "{}", b.shown.len());
        assert_eq!((b.from as i64 + zone).rem_euclid(21600), 0);
        assert!(b.shown.windows(2).all(|w| w[1].0.t - w[0].0.t == b.step));
        // The first minutes, and nothing at all.
        let b = show(3, 0);
        assert!(b.step == 60 && (end - b.from) / b.step >= 11 && b.shown.len() == 3);
        assert!(show(0, 0).shown.is_empty());
    }

    #[test]
    fn a_clock_that_went_back_still_gives_a_chart() {
        let p = |t| (reading(t, 0.0), reading(t, 0.0));
        let end = 1_766_500_000;
        let points = [
            p(end - 120),
            p(end - 60),
            p(end - 600),
            p(end - 540),
            p(end),
        ];
        let b = bars(&points, end, 0, 60, |_| 150);
        assert_eq!(b.shown.len(), 5);
    }

    #[test]
    fn only_a_real_pause_leaves_a_gap() {
        let p = |t| (reading(t, 0.0), reading(t, 0.0));
        let b = bars(&[p(1000), p(1008), p(1009), p(1060)], 1062, 0, 3, |_| 20);
        let at: Vec<u64> = b.shown.iter().map(|x| x.0.t).collect();
        assert_eq!(at, [999, 1002, 1005, 1008, 1059]);
    }

    #[test]
    fn older_readings_get_coarser_and_keep_the_highest() {
        let mut h = History::default();
        let start = 1_766_448_000; // midnight
        for i in 0..(3 * 3600 + 690) / 2 {
            h.add(reading(start + i * 2, if i == 100 { 40.0 } else { 0.0 }));
        }
        assert_eq!(h.seconds.len(), SECOND.1);
        assert_eq!((h.minutes.len(), h.tens.len(), h.hours.len()), (191, 19, 3));
        assert_eq!(h.hours[0].0.decode_tps, Some(40.0));
        assert_eq!(h.hours[0].1.decode_tps, Some(40.0));
        assert_eq!(h.hours[1].1.decode_tps, Some(0.0));
        // Each part once: the hour that isn't over from the seconds, the rest as minutes.
        let all = h.since(0, 60);
        assert_eq!(all.len(), 192);
        assert!(all.windows(2).all(|w| w[0].0.t < w[1].0.t));
        let fine = h.since(0, 3);
        assert!(fine.len() > SECOND.1 + 130 && fine.windows(2).all(|w| w[0].0.t < w[1].0.t));

        let text = serde_json::to_vec(&h.to_save()).unwrap();
        let back = History::from_saved(serde_json::from_slice(&text).unwrap(), u64::MAX);
        assert_eq!((back.minutes.len(), back.tens.len()), (191, 19));
        assert_eq!(back.hours[0].1.decode_tps, Some(40.0));
    }

    #[test]
    fn the_history_of_an_older_halos_goes_on() {
        let start = 1_766_448_000;
        let rows: Vec<Row> = (0..3 * 1440)
            .map(|i| to_row(reading(start + i * 60, 5.0)))
            .collect();
        let old = serde_json::to_vec(&rows).unwrap();
        let h = History::from_saved(serde_json::from_slice(&old).unwrap(), u64::MAX);
        assert_eq!(h.minutes.len(), MINUTE.1);
        assert_eq!((h.tens.len(), h.hours.len()), (3 * 144 - 1, 71));
        assert_eq!(h.since(0, 3599).first().unwrap().0.t, start + 540);
    }

    #[test]
    fn a_reading_survives_being_kept() {
        let m = Metrics {
            t: 5,
            gpu_busy: Some(12.34567),
            cache_hit: Some(1.0),
            ..Default::default()
        };
        let back = from_row(to_row(m)).unwrap();
        assert_eq!((back.t, back.gpu_busy), (5, Some(12.35)));
        assert_eq!((back.npu_busy, back.cache_hit), (None, Some(1.0)));
        assert!(from_row((5, vec![None])).is_none());
    }
}
