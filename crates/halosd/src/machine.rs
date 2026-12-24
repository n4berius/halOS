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
    decode_tps: Option<f64>,
    prefill_tps: Option<f64>,
    requests: Option<f64>,
    queued: Option<f64>,
    pool_used: Option<f64>,
    cache_hit: Option<f64>,
}

impl Metrics {
    fn fields(&mut self) -> [&mut Option<f64>; 15] {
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
            COUNTS_FROM..COUNTS_TO => v.iter().copied().fold(0.0, f64::max),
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

/// How long one bar of a chart can be. Longer ones start at midnight, 6:00 and so on.
const BARS: [u64; 10] = [60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600];

/// Readings as a few wide bars: when the first one starts, how long each is, and those with
/// readings, whose time is their start: the usual value and the highest. The chart starts where the
/// readings do.
/// `zone` is what the browser's clock is ahead of UTC.
fn bars(
    points: &[Metrics],
    first: u64,
    end: u64,
    zone: i64,
) -> (u64, u64, Vec<(Metrics, Metrics)>) {
    let start = points.first().map_or(first, |p| p.t.max(first)).min(end);
    let step = BARS
        .into_iter()
        .find(|s| (end - start) / s <= 30)
        .unwrap_or(BARS[BARS.len() - 1]);
    let bar = |t: u64| (t as i64 + zone).div_euclid(step as i64) * step as i64 - zone;
    // A few bars at least, so that the first ones aren't as wide as the chart.
    let from = bar(start.min(end.saturating_sub(11 * step)));
    let shown = points
        .chunk_by(|a, b| bar(a.t) == bar(b.t))
        .map(|c| {
            let t = bar(c[0].t).max(0) as u64;
            let at = |m| Metrics { t, ..m };
            (at(Metrics::together(c)), at(Metrics::highest(c)))
        })
        .collect();
    (from.max(0) as u64, step, shown)
}

/// A reading as it is kept on the disk: its time, then its values with three digits after the point.
type Row = (u64, Vec<Option<f64>>);

fn to_row(mut m: Metrics) -> Row {
    let short = |v: f64| (v * 1000.0).round() / 1000.0;
    (m.t, m.fields().map(|v| v.map(short)).into())
}

/// None: from a halOS that kept other values.
fn from_row((t, values): Row) -> Option<Metrics> {
    let mut m = Metrics {
        t,
        ..Default::default()
    };
    let fields = m.fields();
    if fields.len() != values.len() {
        return None;
    }
    for (to, v) in fields.into_iter().zip(values) {
        *to = v;
    }
    Some(m)
}

fn history_file(app: &App) -> std::path::PathBuf {
    app.env.secure.with_file_name("metrics.json")
}

/// Keeps the week's readings, so that the charts go on after a restart. They aren't secret.
pub fn save_history(app: &App) {
    let rows: Vec<Row> = lock(&app.machine.coarse)
        .iter()
        .cloned()
        .map(to_row)
        .collect();
    if rows.is_empty() {
        return;
    }
    let done = serde_json::to_vec(&rows)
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
    let rows: Vec<Row> = serde_json::from_slice(&text).unwrap_or_default();
    // A clock that was wrong must not hold up the readings of today.
    let known = |m: &Metrics| m.t <= now();
    *lock(&app.machine.coarse) = rows
        .into_iter()
        .filter_map(from_row)
        .filter(known)
        .collect();
}

/// Counters that only grow, from the reading before.
#[derive(Default)]
struct Counters {
    at: Option<Instant>,
    cpu: (f64, f64),
    disk: f64,
    net: (f64, f64),
    prompt: (f64, f64),
}

#[derive(Default)]
pub struct Machine {
    before: Mutex<Counters>,
    /// Every 5 seconds for an hour, and every minute for a week.
    fine: Mutex<VecDeque<Metrics>>,
    coarse: Mutex<VecDeque<Metrics>>,
    /// The engine's own metrics as it gave them. It counts some since the last time it was asked,
    /// so halOS asks and everybody else reads this.
    engine_text: Mutex<String>,
}

const FINE: usize = 720;
const COARSE: usize = 7 * 24 * 60;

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

fn memory_used() -> Option<f64> {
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

fn gpu_busy() -> Option<f64> {
    (0..4).find_map(|n| number(format!("/sys/class/drm/card{n}/device/gpu_busy_percent")))
}

fn temperature() -> Option<f64> {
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

fn ask_engine(app: &App) -> Option<String> {
    let (e, key) = engines::running(app)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(3)))
        .proxy(None)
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

/// Takes one reading. Called every five seconds.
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
    let prompt = (
        get("halogen:prompt_tokens_cached_total").unwrap_or(0.0),
        get("llamacpp:prompt_tokens_total").unwrap_or(0.0),
    );
    let working = get("llamacpp:requests_processing").is_some_and(|n| n > 0.0);
    let pretend = app
        .env
        .fake_memory
        .map(|_| if working { 110.0 } else { 14.0 });
    let watts = power::status().watts.or(pretend);
    // After a longer gap nobody knows what it used meanwhile.
    if let (Some(w), Some(s)) = (watts, s.filter(|s| *s < 15.0)) {
        crate::usage::burn(app, w, s, working);
    }
    let (cached, asked) = (prompt.0 - before.prompt.0, prompt.1 - before.prompt.1);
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
        requests: get("llamacpp:requests_processing"),
        queued: get("llamacpp:requests_deferred"),
        pool_used: get("llamacpp:kv_cache_usage_ratio").map(|r| r * 100.0),
        cache_hit: (asked > 0.0 && cached >= 0.0).then(|| (cached / asked * 100.0).min(100.0)),
    };
    *before = Counters {
        at: Some(at),
        cpu,
        disk,
        net,
        prompt,
    };
    drop(before);
    *lock(&m.engine_text) = text;
    let mut fine = lock(&m.fine);
    fine.push_back(now_);
    if fine.len() > FINE {
        fine.pop_front();
    }
    let mut coarse = lock(&m.coarse);
    let last = coarse.back().map_or(0, |p| p.t);
    let minute: Vec<Metrics> = fine.iter().filter(|p| p.t > last).cloned().collect();
    if minute.len() >= 12 {
        coarse.push_back(Metrics::together(&minute));
        if coarse.len() > COARSE {
            coarse.pop_front();
        }
    }
}

/// The temperature over the last five minutes, once there are that many readings.
pub fn heat(app: &App) -> Option<f64> {
    let fine = lock(&app.machine.fine);
    let last: Vec<f64> = fine
        .iter()
        .rev()
        .take(60)
        .filter_map(|m| m.temp_c)
        .collect();
    (last.len() == 60).then(|| last.iter().sum::<f64>() / 60.0)
}

/// Whether the engine answers someone, as of the last reading.
pub fn busy(app: &App) -> bool {
    let fine = lock(&app.machine.fine);
    fine.back()
        .and_then(|m| m.requests)
        .is_some_and(|n| n > 0.0)
}

pub fn hostname() -> String {
    read("/proc/sys/kernel/hostname").trim().to_owned()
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

fn system_json(app: &App) -> Value {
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
    let mut installed = installed_gib(usable);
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
        "version": env!("CARGO_PKG_VERSION"), "hostname": hostname(), "uptime_s": uptime as u64,
        "name": name, "chip": chip, "memory_gib": installed, "usable_gib": usable,
        "gpu": { "present": version.is_some(), "name": if version.is_some() { gpu_name } else { String::new() },
                 "supported": version == Some(110501) },
        "npu": { "present": npu },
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
    for (id, name, version) in updates::news(app) {
        add(
            format!("update-{id}-{version}"),
            "info",
            format!("{name} {version} is out"),
            "See what's new and choose when to restart.".into(),
            "/system/updates",
        );
    }
    for (id, name) in app.newer.news() {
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
            "/system/network",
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
    if total > 0 && free < 20 << 30 && !app.env.dev() && !crate::live::in_memory(app) {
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
    let dismissed = app.web(|w| w.dismissed.clone()).unwrap_or_default();
    all.retain(|a| !dismissed.iter().any(|d| a["id"] == d.as_str()));
    all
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
            .collect();
        let now = lock(&app.machine.fine).back().cloned();
        Ok(Json(json!({
            "engines": engines,
            "jobs": if admin { app.jobs.json() } else { vec![] },
            "alerts": if admin { alerts(&app) } else { vec![] },
            "now": now,
            "own": if admin { crate::own::parts(&app) } else { vec![] },
            "restarting": halos::update::restarting(),
            "version": env!("CARGO_PKG_VERSION"),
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
    let seconds = match q.range.as_deref() {
        Some("7d") => 7 * 86400,
        Some("24h") => 86400,
        _ => 3600,
    };
    let end = now();
    let first = end.saturating_sub(seconds);
    let fine: Vec<Metrics> = lock(&app.machine.fine).iter().cloned().collect();
    let coarse: Vec<Metrics> = lock(&app.machine.coarse).iter().cloned().collect();
    // The last hour in full, or what the minutes don't have yet. The minutes also go back to before
    // a restart.
    let points: Vec<Metrics> = if seconds == 3600 {
        let since = fine.first().map_or(u64::MAX, |p| p.t);
        let before = coarse.into_iter().filter(|p| p.t < since);
        before.chain(fine.iter().cloned()).collect()
    } else {
        let until = coarse.last().map_or(0, |p| p.t);
        let after = fine.iter().filter(|p| p.t > until).cloned();
        coarse.into_iter().chain(after).collect()
    };
    let points: Vec<Metrics> = points
        .into_iter()
        .filter(|p| p.t >= first && p.t <= end)
        .collect();
    let (from, step, shown) = bars(&points, first, end, q.zone.clamp(-50_400, 50_400));
    let (usual, tops): (Vec<Metrics>, Vec<Metrics>) = shown.into_iter().unzip();
    Ok(Json(json!({
        "from": from, "step": step, "end": end, "points": usual, "tops": tops, "now": fine.last(),
        "average": Metrics::together(&points), "highest": Metrics::highest(&points),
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
    let m = lock(&app.machine.fine).back().cloned().unwrap_or_default();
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

    #[test]
    fn a_chart_has_a_few_wide_bars_from_where_the_readings_start() {
        let end = 1_766_500_000;
        let minutes = |n: u64| -> Vec<Metrics> {
            (0..n)
                .map(|i| Metrics {
                    t: end - (n - 1 - i) * 60,
                    gpu_busy: Some(1.0),
                    ..Default::default()
                })
                .collect()
        };
        let week = end - 7 * 86400;
        // Three hours of readings in a view of a week.
        let (from, step, b) = bars(&minutes(180), week, end, 0);
        assert_eq!((step, b.len()), (600, 19));
        assert_eq!(b[0].0.t, from);
        // A full week: six hours a bar, from midnight where the person is.
        let zone = -5 * 3600;
        let (from, step, b) = bars(&minutes(7 * 24 * 60), week, end, zone);
        assert_eq!(step, 21600);
        assert!((28..=29).contains(&b.len()), "{}", b.len());
        assert_eq!((from as i64 + zone).rem_euclid(21600), 0);
        assert!(b.windows(2).all(|w| w[1].0.t - w[0].0.t == step));
        // The first minutes, and nothing at all.
        let (from, step, b) = bars(&minutes(3), week, end, 0);
        assert!(step == 60 && (end - from) / step >= 11 && b.len() == 3);
        assert_eq!(bars(&[], end - 3600, end, 0).2.len(), 0);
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
        assert_eq!((back.t, back.gpu_busy), (5, Some(12.346)));
        assert_eq!((back.npu_busy, back.cache_hit), (None, Some(1.0)));
        assert!(from_row((5, vec![None])).is_none());
    }
}
