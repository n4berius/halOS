//! A lead and its workers. The lead has the web page, people, keys and limits, and passes requests
//! for a model on to whichever machine runs it. A worker runs its own engine and models and takes
//! orders from its lead. It is off until an admin turns it on, and either side can end it.
//!
//! `link` is what a worker answers, `route` where a request goes, and this file what both machines
//! keep and what their own web pages ask for.

pub mod closed;
pub(crate) mod code;
pub mod library;
pub mod link;
pub mod route;
pub(crate) mod tls;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::Json;
use axum::body::to_bytes;
use axum::extract::{Path, Query, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::system::{self, ADMIN, hex, random_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::app::{Answer, App, Fail, bad, blocking, lock, refuse};
use crate::auth::{Admin, Someone};
use crate::{Body, Shared};

/// Where a worker listens for its lead.
pub const PORT: u16 = 8737;
/// Goes up when a lead and a worker of different versions can no longer work together.
const PROTOCOL: u32 = 1;
const CODE_LASTS: Duration = Duration::from_secs(10 * 60);
const TRIES: u32 = 5;
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// The most a worker may answer to a question of the lead's.
const LARGEST_ANSWER: usize = 4 << 20;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Kept {
    /// Somebody turned on adding machines.
    #[serde(default)]
    on: bool,
    #[serde(default)]
    identity: Option<tls::Identity>,
    /// Set: this machine is a worker.
    #[serde(default)]
    lead: Option<Lead>,
    #[serde(default)]
    workers: Vec<Worker>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Lead {
    cert: String,
    name: String,
    /// Where it called from when they paired, or the address allowed since.
    address: IpAddr,
    /// It is halOS Nexus, not another halOS: this machine goes on serving its own people.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    nexus: bool,
    /// The port where Nexus passes downloads on, for a network without internet. See [`closed`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed: Option<u16>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Worker {
    /// The fingerprint of its certificate.
    id: String,
    name: String,
    address: String,
    /// The IP address it last answered at, for when its name stops working.
    #[serde(default)]
    last_ip: Option<SocketAddr>,
}

/// The lead says its name with each look, so that a worker shows it after a rename.
const NAME_HEADER: &str = "x-halos-name";

/// The most different models one worker is counted under, between two starts of halOS.
const MODELS: usize = 50;

/// What a worker says about itself.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Status {
    protocol: u32,
    version: String,
    hostname: String,
    engine: Option<String>,
    /// As halOS names it, for counting.
    model: Option<(String, String, String)>,
    /// As apps name it.
    model_name: String,
    /// "running", "asleep", "starting", "stopped" and so on.
    state: String,
    watts: Option<f64>,
    // For halOS Nexus. A lead of halOS doesn't read these.
    /// This machine goes on serving its own people.
    #[serde(default)]
    shared: bool,
    /// Bytes.
    #[serde(default)]
    memory_used: Option<f64>,
    /// GiB.
    #[serde(default)]
    memory_total: Option<f64>,
    #[serde(default)]
    gpu_busy: Option<f64>,
    #[serde(default)]
    temp_c: Option<f64>,
    #[serde(default)]
    tokens_per_s: Option<f64>,
    /// Nexus passes on what it downloads.
    #[serde(default)]
    closed: bool,
}

struct Seen {
    client: reqwest::Client,
    /// None: it didn't answer the last time.
    status: Option<Status>,
    /// What it said when it last answered.
    last: Status,
    at: Option<Instant>,
    /// The models it has named.
    models: HashSet<String>,
}

struct Join {
    code: String,
    /// The code is for halOS Nexus, not for a lead. Chosen here, by who asked for it.
    nexus: bool,
    until: Instant,
    tries: u32,
    /// By the asking certificate: its name and the key agreed with it, until it proves it has
    /// the key. At most one for each try.
    asked: HashMap<String, Asker>,
}

struct Asker {
    name: String,
    key: Vec<u8>,
}

#[derive(Default)]
pub struct Pool {
    kept: Mutex<Kept>,
    join: Mutex<Option<Join>>,
    /// Dropping it ends the listener.
    listening: Mutex<Option<watch::Sender<()>>>,
    seen: Mutex<HashMap<String, Seen>>,
    /// The lead's certificate called from this address, which isn't the one allowed.
    moved: Mutex<Option<IpAddr>>,
    pub routes: route::Routes,
    changing: Mutex<()>,
}

fn file(app: &App) -> PathBuf {
    app.env.secure.join("link.json")
}

/// Reads the file, once the encrypted area is open.
pub fn load(app: &Shared) {
    let kept = match fs::read(file(app)) {
        Ok(text) => serde_json::from_slice(&text).map_err(anyhow::Error::from),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Kept::default()),
        Err(e) => Err(e.into()),
    };
    match kept {
        Ok(k) => {
            *lock(&app.pool.kept) = k;
            closed::sync(app);
        }
        Err(e) => eprintln!("halosd: can't read the other machines: {e:#}"),
    }
}

fn kept(app: &App) -> Kept {
    lock(&app.pool.kept).clone()
}

/// Changes what is kept and saves it. Nothing changes if saving fails.
fn change<T>(app: &App, f: impl FnOnce(&mut Kept) -> Answer<T>) -> Answer<T> {
    let _one = lock(&app.pool.changing);
    let mut k = kept(app);
    let out = f(&mut k)?;
    let text = serde_json::to_vec_pretty(&k).context("can't write the other machines")?;
    system::write_file(&file(app), &text, 0o600)?;
    *lock(&app.pool.kept) = k;
    Ok(out)
}

fn identity(app: &App) -> Answer<tls::Identity> {
    if let Some(i) = kept(app).identity {
        return Ok(i);
    }
    change(app, |k| {
        if k.identity.is_none() {
            k.identity = Some(tls::Identity::new()?);
        }
        Ok(k.identity.clone().context("no certificate")?)
    })
}

/// The name of the lead, if this machine is a worker: it then answers no app itself.
pub fn works_for(app: &App) -> Option<String> {
    let k = lock(&app.pool.kept);
    k.lead.as_ref().filter(|l| !l.nexus).map(|l| l.name.clone())
}

/// For tests elsewhere: as if halOS Nexus managed this machine, or no longer did.
#[cfg(test)]
pub fn test_nexus(app: &App, on: bool) {
    lock(&app.pool.kept).lead = on.then(|| Lead {
        cert: "cert".into(),
        name: "nexus".into(),
        address: std::net::Ipv4Addr::LOCALHOST.into(),
        nexus: true,
        closed: None,
    });
}

/// The halOS Nexus that manages this machine. While one does, only halos_admin signs in here.
pub fn nexus(app: &App) -> Option<String> {
    let k = lock(&app.pool.kept);
    k.lead.as_ref().filter(|l| l.nexus).map(|l| l.name.clone())
}

/// A lead or a halOS Nexus may give this machine orders.
fn follows(app: &App) -> bool {
    lock(&app.pool.kept).lead.is_some()
}

/// Adding machines is turned on here, and it isn't a worker itself.
pub fn leads(app: &App) -> bool {
    let k = lock(&app.pool.kept);
    k.lead.is_none() && (k.on || !k.workers.is_empty())
}

fn has_workers(app: &App) -> bool {
    !lock(&app.pool.kept).workers.is_empty()
}

fn joining(app: &App) -> Option<String> {
    let mut join = lock(&app.pool.join);
    if join
        .as_ref()
        .is_some_and(|j| j.until < Instant::now() || j.tries >= TRIES && j.asked.is_empty())
    {
        *join = None;
    }
    join.as_ref().map(|j| j.code.clone())
}

/// Shown on the machine's own display, by the menu.
fn code_file(app: &App) -> PathBuf {
    if app.env.dev() {
        app.env.secure.join("join-code")
    } else {
        "/run/halos/join-code".into()
    }
}

/// Opens or closes the port and its listener as needed. Called at the start and after each change.
pub async fn settle(app: &Shared) {
    let code = joining(app);
    let want = app.env.open() && (code.is_some() || follows(app));
    match &code {
        Some(c) => {
            let wrote = system::write_file(&code_file(app), c.as_bytes(), 0o600);
            crate::app::logged("writing the code for the display menu", wrote);
        }
        None => {
            let _ = fs::remove_file(code_file(app));
        }
    }
    if want == lock(&app.pool.listening).is_some() {
        return;
    }
    if !want {
        *lock(&app.pool.listening) = None;
        crate::app::firewall(app, PORT, false);
        return;
    }
    let (stop, stopped) = watch::channel(());
    match link::listen(app.clone(), stopped).await {
        Ok(()) => {
            *lock(&app.pool.listening) = Some(stop);
            crate::app::firewall(app, PORT, true);
        }
        Err(e) => eprintln!("halosd: can't listen for a lead: {e:#}"),
    }
}

// ---- The lead looks after its workers -----------------------------------------------------------

fn base(address: &str) -> String {
    format!("https://{address}")
}

/// "host" or "host:port" as somebody typed it, as host and port.
fn address(typed: &str) -> Option<String> {
    let t = typed.trim();
    let t = t
        .strip_prefix("http://")
        .or_else(|| t.strip_prefix("https://"))
        .unwrap_or(t)
        .trim_end_matches('/');
    let fine = |c: char| c.is_ascii_alphanumeric() || ".-:[]".contains(c);
    if t.is_empty() || t.len() > 253 || !t.chars().all(fine) {
        return None;
    }
    // A bare IPv6 address.
    if t.matches(':').count() > 1 && !t.starts_with('[') {
        return Some(format!("[{t}]:{PORT}"));
    }
    let port = t.rsplit_once(':').filter(|(_, p)| !p.ends_with(']'));
    Some(match port {
        Some((_, p)) => {
            p.parse::<u16>().ok()?;
            t.into()
        }
        None => format!("{t}:{PORT}"),
    })
}

fn client_for(app: &App, w: &Worker) -> Result<reqwest::Client> {
    if let Some(s) = lock(&app.pool.seen).get(&w.id) {
        return Ok(s.client.clone());
    }
    let me = kept(app).identity.context("no certificate")?;
    let client = tls::client(&me, tls::Pin::to(&w.id))?;
    lock(&app.pool.seen).insert(
        w.id.clone(),
        Seen {
            client: client.clone(),
            status: None,
            last: Status::default(),
            at: None,
            models: HashSet::new(),
        },
    );
    Ok(client)
}

async fn small(mut r: reqwest::Response) -> Result<Vec<u8>> {
    let mut all = Vec::new();
    while let Some(part) = r.chunk().await? {
        anyhow::ensure!(
            all.len() + part.len() <= LARGEST_ANSWER,
            "too long an answer"
        );
        all.extend_from_slice(&part);
    }
    Ok(all)
}

/// The status, and the IP address that gave it.
async fn ask_status(
    client: &reqwest::Client,
    address: &str,
) -> Result<(Status, Option<SocketAddr>)> {
    let r = client
        .get(format!("{}/link/status", base(address)))
        .header(NAME_HEADER, crate::machine::hostname())
        .timeout(Duration::from_secs(4))
        .send()
        .await?
        .error_for_status()?;
    let from = r.remote_addr();
    Ok((serde_json::from_slice(&small(r).await?)?, from))
}

/// A machine's name, as far as it may be shown and written down.
fn tidy_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.')
        .take(63)
        .collect()
}

/// The new address of a machine that was added by its own name ("halos-2" or "halos-2.local") and
/// is now called something else. None: the address isn't such a name, or the name is unchanged.
fn renamed(address: &str, now: &str) -> Option<String> {
    let (host, port) = address.rsplit_once(':')?;
    let local = host.strip_suffix(".local");
    let name = local.unwrap_or(host);
    if now.is_empty() || name.contains(['.', ':', '[']) || name.eq_ignore_ascii_case(now) {
        return None;
    }
    let end = if local.is_some() { ".local" } else { "" };
    Some(format!("{now}{end}:{port}"))
}

/// Asks a worker how it is. A rename changes its name at once, so when its address stops answering
/// it is also asked at the IP address it last had. Only its own certificate is accepted there.
async fn find(client: &reqwest::Client, w: &Worker) -> Option<(Status, Worker)> {
    let mut now = w.clone();
    let (status, from) = match ask_status(client, &w.address).await {
        Ok((status, from)) => (cleaned(status), from),
        Err(_) => {
            let ip = w.last_ip?;
            let (status, from) = ask_status(client, &ip.to_string()).await.ok()?;
            let status = cleaned(status);
            // Same name as before: the address is kept, and tried again next time.
            let new = renamed(&w.address, &tidy_name(&status.hostname))?;
            now.address = match ask_status(client, &new).await {
                Ok(_) => new,
                Err(_) => ip.to_string(),
            };
            (status, from)
        }
    };
    let name = tidy_name(&status.hostname);
    if !name.is_empty() {
        now.name = name;
    }
    now.last_ip = from.or(now.last_ip);
    Some((status, now))
}

/// A worker is trusted with prompts, but not with what the lead writes down.
fn cleaned(mut s: Status) -> Status {
    let short = |t: &str| -> String { t.chars().filter(|c| !c.is_control()).take(200).collect() };
    for text in [
        &mut s.version,
        &mut s.hostname,
        &mut s.model_name,
        &mut s.state,
    ] {
        *text = short(text);
    }
    s.engine = s.engine.map(|e| short(&e));
    // The NPU's small models are counted under a name of their own, which is the lead's to use.
    s.model = s
        .model
        .map(|(id, name, repo)| (short(&id), short(&name), short(&repo)))
        .filter(|m| m.0 != crate::gateway::HELPERS);
    s
}

async fn look_at(app: Shared, w: Worker) {
    let Ok(client) = client_for(&app, &w) else {
        return;
    };
    let found = find(&client, &w).await;
    if let Some((_, now)) = &found
        && (&now.name, &now.address, now.last_ip) != (&w.name, &w.address, w.last_ip)
        && app.env.open()
    {
        let (done, was, now) = (app.clone(), w.clone(), now.clone());
        let saved = blocking(move || {
            change(&done, |k| {
                // Not if its address was changed in the meantime.
                for old in k.workers.iter_mut() {
                    if old.id == was.id && old.address == was.address {
                        *old = now.clone();
                    }
                }
                Ok(())
            })
        })
        .await;
        if let Err(e) = saved {
            eprintln!("halosd: can't write down a worker's new name: {}", e.1);
        }
    }
    let status = found.map(|(status, _)| status);
    let burnt = {
        let mut seen = lock(&app.pool.seen);
        let Some(s) = seen.get_mut(&w.id) else {
            return;
        };
        let status = status.map(|mut status| {
            status.model = status.model.filter(|m| {
                s.models.contains(&m.0) || s.models.len() < MODELS && s.models.insert(m.0.clone())
            });
            status
        });
        s.status = status.clone();
        status.and_then(|status| {
            let since = s.at.replace(Instant::now()).map(|t| t.elapsed());
            s.last = status.clone();
            let since = since.filter(|d| *d < LOOK_EVERY * 5)?;
            Some((status.watts?, since.as_secs_f64()))
        })
    };
    // The lead counts what the whole pool takes from the wall.
    if let Some((watts, seconds)) = burnt
        && app.env.open()
    {
        let busy = app.pool.routes.going(&w.id) > 0;
        crate::usage::burn(&app, watts.clamp(0.0, 2000.0), seconds, busy);
    }
}

/// Looks at every worker again and again, for as long as halOS runs.
pub async fn watch_workers(app: Shared) {
    loop {
        let workers = kept(&app).workers;
        let looks = workers.into_iter().map(|w| look_at(app.clone(), w));
        futures_util::future::join_all(looks).await;
        tokio::time::sleep(LOOK_EVERY).await;
        // A code that ran out closes the port again.
        settle(&app).await;
    }
}

// ---- What the web page asks -----------------------------------------------------------------------

fn only_halos_admin(name: &str) -> Answer<()> {
    if name == ADMIN {
        return Ok(());
    }
    refuse(
        StatusCode::FORBIDDEN,
        format!("Only {ADMIN} can add and remove machines."),
    )
}

/// `me`: who asks. Only halos_admin, who may start pairing, sees the code.
/// The machines this one is linked with: a change of its address can matter to them.
pub fn linked(app: &App) -> Value {
    let k = kept(app);
    json!({ "workers": k.workers.len(), "lead": k.lead.map(|l| l.name) })
}

fn show(app: &App, me: &str) -> Value {
    let k = kept(app);
    let seen = lock(&app.pool.seen);
    let workers: Vec<Value> = k
        .workers
        .iter()
        .map(|w| {
            let s = seen.get(&w.id);
            let status = s.and_then(|s| s.status.as_ref());
            let last = s.map(|s| s.last.clone()).unwrap_or_default();
            json!({
                "id": w.id, "name": w.name, "address": w.address,
                "online": status.is_some(),
                "needs_update": status.is_some_and(|s| s.protocol != PROTOCOL),
                "version": last.version, "engine": last.engine,
                "model": last.model.as_ref().map(|m| &m.1), "model_name": last.model_name,
                "state": last.state, "watts": status.and_then(|s| s.watts),
                "requests": app.pool.routes.going(&w.id),
            })
        })
        .collect();
    drop(seen);
    let code = joining(app).filter(|_| me == ADMIN);
    let lead_address = k.lead.as_ref().map(|l| l.address);
    json!({
        "lead_address": lead_address,
        "new_address": *lock(&app.pool.moved),
        "on": k.on || k.lead.is_some() || !k.workers.is_empty(),
        "works_for": k.lead.as_ref().filter(|l| !l.nexus).map(|l| l.name.clone()),
        "nexus": k.lead.filter(|l| l.nexus).map(|l| l.name),
        "code": code,
        "closed": closed::is_closed(app),
        "code_for_nexus": lock(&app.pool.join).as_ref().is_some_and(|j| j.nexus),
        "workers": workers,
    })
}

pub async fn get(State(app): State<Shared>, _: Admin, Someone(me): Someone) -> Answer<Json<Value>> {
    Ok(Json(show(&app, &me.name)))
}

#[derive(Deserialize)]
pub struct On {
    on: bool,
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Body(b): Body<On>,
) -> Answer<Json<Value>> {
    only_halos_admin(&me.name)?;
    let done = app.clone();
    blocking(move || {
        change(&done, |k| {
            if !b.on && (!k.workers.is_empty() || k.lead.is_some()) {
                return refuse(StatusCode::CONFLICT, "Remove the other machines first.");
            }
            k.on = b.on;
            Ok(())
        })
    })
    .await?;
    if !b.on {
        *lock(&app.pool.join) = None;
    }
    settle(&app).await;
    Ok(Json(show(&app, &me.name)))
}

#[derive(Deserialize)]
pub struct For {
    /// "nexus" for halOS Nexus. Left out for a lead.
    #[serde(default, rename = "for")]
    who: String,
}

/// Makes a code, and waits for a lead or for halOS Nexus to use it.
pub async fn start_joining(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Query(For { who }): Query<For>,
) -> Answer<Json<Value>> {
    only_halos_admin(&me.name)?;
    if has_workers(&app) || follows(&app) {
        return refuse(
            StatusCode::CONFLICT,
            "This machine already leads or follows another.",
        );
    }
    let done = app.clone();
    blocking(move || identity(&done).map(drop)).await?;
    let random = random_hex(4)?;
    let number = u32::from_str_radix(&random, 16).context("no random number")?;
    *lock(&app.pool.join) = Some(Join {
        code: format!("{:06}", number % 1_000_000),
        nexus: who == "nexus",
        until: Instant::now() + CODE_LASTS,
        tries: 0,
        asked: HashMap::new(),
    });
    settle(&app).await;
    if lock(&app.pool.listening).is_none() {
        *lock(&app.pool.join) = None;
        return refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "halOS can't wait for a lead: its port is in use.",
        );
    }
    Ok(Json(show(&app, &me.name)))
}

pub async fn stop_joining(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
) -> Answer<Json<Value>> {
    only_halos_admin(&me.name)?;
    *lock(&app.pool.join) = None;
    settle(&app).await;
    Ok(Json(show(&app, &me.name)))
}

#[derive(Deserialize)]
pub struct Add {
    address: String,
    code: String,
}

/// The lead's half of the pairing. See code.rs.
async fn pair(app: &Shared, address: &str, typed: &str) -> Answer<Worker> {
    let done = app.clone();
    let me = blocking(move || identity(&done)).await?;
    let pin = std::sync::Arc::new(tls::Pin::default());
    let client = tls::client(&me, pin.clone())?;
    let post = async |path: &str, body: Value| -> Answer<Value> {
        let sent = client
            .post(format!("{}{path}", base(address)))
            .timeout(Duration::from_secs(15))
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.to_string())
            .send()
            .await;
        let r = sent.map_err(|_| {
            Fail(
                StatusCode::BAD_GATEWAY,
                "No machine that waits for a lead answers there. Check the address, and that its \
                 page still shows a code."
                    .into(),
            )
        })?;
        let status = r.status();
        let v: Value = serde_json::from_slice(&small(r).await?).unwrap_or_default();
        if !status.is_success() {
            let why = v["error"].as_str().unwrap_or("It refused.");
            return refuse(
                StatusCode::BAD_REQUEST,
                why.chars().take(200).collect::<String>(),
            );
        }
        Ok(v)
    };
    let wrong = || Fail(StatusCode::BAD_REQUEST, "That code isn't right.".into());
    let (state, message) = code::lead(typed);
    let lead_name = crate::machine::hostname();
    let v = post(
        "/pair/start",
        json!({ "message": hex(&message), "name": lead_name }),
    )
    .await?;
    let theirs = v["message"]
        .as_str()
        .and_then(code::unhex)
        .ok_or_else(wrong)?;
    let key = state.finish(&theirs).map_err(|_| wrong())?;
    let worker_cert = pin.seen().context("no certificate seen")?;
    let mine = me.fingerprint();
    let v = post(
        "/pair/finish",
        json!({ "proof": code::proof(&key, "lead", &mine, &worker_cert) }),
    )
    .await?;
    let expected = code::proof(&key, "worker", &mine, &worker_cert);
    if !v["proof"]
        .as_str()
        .is_some_and(|p| crate::auth::same(p, &expected))
    {
        return Err(wrong());
    }
    let name = tidy_name(v["name"].as_str().unwrap_or("worker"));
    Ok(Worker {
        id: worker_cert,
        name,
        address: address.into(),
        last_ip: None,
    })
}

pub async fn add(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Body(b): Body<Add>,
) -> Answer<Json<Value>> {
    only_halos_admin(&me.name)?;
    if follows(&app) {
        return refuse(
            StatusCode::CONFLICT,
            "A worker can't have workers of its own.",
        );
    }
    if !kept(&app).on {
        return refuse(StatusCode::CONFLICT, "Turn on adding machines first.");
    }
    let Some(address) = address(&b.address) else {
        return refuse(StatusCode::BAD_REQUEST, "Give the other machine's address.");
    };
    let typed: String = b.code.chars().filter(char::is_ascii_digit).collect();
    if typed.len() != 6 {
        return refuse(StatusCode::BAD_REQUEST, "The code has six digits.");
    }
    let worker = pair(&app, &address, &typed).await?;
    let done = app.clone();
    blocking(move || {
        change(&done, |k| {
            k.workers.retain(|w| w.id != worker.id);
            k.workers.push(worker);
            Ok(())
        })
    })
    .await?;
    lock(&app.pool.seen).clear();
    for w in kept(&app).workers {
        look_at(app.clone(), w).await;
    }
    Ok(Json(show(&app, &me.name)))
}

fn worker(app: &App, id: &str) -> Answer<Worker> {
    match kept(app).workers.into_iter().find(|w| w.id == id) {
        Some(w) => Ok(w),
        None => refuse(StatusCode::NOT_FOUND, "There is no such machine."),
    }
}

/// Lets a worker go. It is told, if it listens; if not, its own page or display can leave.
pub async fn remove(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    only_halos_admin(&me.name)?;
    let w = worker(&app, &id)?;
    // Removed here also when it can't be told, such as a machine that is gone for good.
    let mut told = false;
    if let Ok(client) = client_for(&app, &w) {
        let answer = client
            .post(format!("{}/link/leave", base(&w.address)))
            .timeout(Duration::from_secs(5))
            .send()
            .await;
        told = answer.is_ok_and(|a| a.status().is_success());
    }
    let done = app.clone();
    blocking(move || {
        change(&done, |k| {
            k.workers.retain(|w| w.id != id);
            Ok(())
        })
    })
    .await?;
    lock(&app.pool.seen).clear();
    let mut shown = show(&app, &me.name);
    if !told {
        shown["not_told"] = w.name.into();
    }
    Ok(Json(shown))
}

#[derive(Deserialize)]
pub struct Leave {
    password: String,
}

/// On the worker's own page.
pub async fn leave(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Body(b): Body<Leave>,
) -> Answer<Json<Value>> {
    only_halos_admin(&me.name)?;
    crate::auth::confirm_password(&app, &me.name, b.password).await?;
    forget_lead(&app).await?;
    Ok(Json(show(&app, &me.name)))
}

#[derive(Deserialize)]
pub struct Allow {
    address: IpAddr,
}

/// On the worker's own page: its lead has a new address, such as one the router gave it.
pub async fn allow(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Body(b): Body<Allow>,
) -> Answer<Json<Value>> {
    only_halos_admin(&me.name)?;
    // Only the one the page showed: it may have changed since.
    if *lock(&app.pool.moved) != Some(b.address) {
        return refuse(
            StatusCode::CONFLICT,
            "Its address changed again. Look once more.",
        );
    }
    let done = app.clone();
    blocking(move || {
        change(&done, |k| {
            if let Some(l) = &mut k.lead {
                l.address = b.address;
            }
            Ok(())
        })
    })
    .await?;
    *lock(&app.pool.moved) = None;
    Ok(Json(show(&app, &me.name)))
}

#[derive(Deserialize)]
pub struct At {
    address: String,
}

/// On the lead: a worker has a new address. It stays the same machine only if it has the same
/// certificate, so nothing is saved before it answered with that.
pub async fn move_worker(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Path(id): Path<String>,
    Body(b): Body<At>,
) -> Answer<Json<Value>> {
    only_halos_admin(&me.name)?;
    let mut w = worker(&app, &id)?;
    let Some(to) = address(&b.address) else {
        return refuse(StatusCode::BAD_REQUEST, "Give the other machine's address.");
    };
    w.address = to;
    w.last_ip = None;
    let client = client_for(&app, &w)?;
    if ask_status(&client, &w.address).await.is_err() {
        return refuse(StatusCode::BAD_REQUEST, "That worker doesn't answer there.");
    }
    let done = app.clone();
    let moved = w.clone();
    blocking(move || {
        change(&done, |k| {
            for old in k.workers.iter_mut().filter(|o| o.id == moved.id) {
                old.address = moved.address.clone();
                old.last_ip = None;
            }
            Ok(())
        })
    })
    .await?;
    look_at(app.clone(), w).await;
    Ok(Json(show(&app, &me.name)))
}

async fn forget_lead(app: &Shared) -> Answer<()> {
    *lock(&app.pool.moved) = None;
    let done = app.clone();
    blocking(move || {
        change(&done, |k| {
            k.lead = None;
            Ok(())
        })?;
        library::forget(&done, None);
        closed::sync(&done);
        Ok(())
    })
    .await?;
    settle(app).await;
    Ok(())
}

/// The lead's page asks a worker to do one of the things a worker allows.
pub async fn command(
    State(app): State<Shared>,
    _: Admin,
    Path((id, path)): Path<(String, String)>,
    req: Request,
) -> Answer<Response> {
    let w = worker(&app, &id)?;
    let method = req.method().clone();
    if !link::allowed(&method, &path) {
        return refuse(StatusCode::NOT_FOUND, "A lead can't ask a worker for that.");
    }
    let client = client_for(&app, &w)?;
    let body = to_bytes(req.into_body(), 64 << 10)
        .await
        .map_err(|_| bad(anyhow::anyhow!("that is too much to send")))?;
    let mut ask = client
        .request(method.clone(), format!("{}/api/{path}", base(&w.address)))
        .timeout(Duration::from_secs(60));
    if method != Method::GET {
        ask = ask.header(header::CONTENT_TYPE, "application/json");
    }
    let off = |_| {
        Fail(
            StatusCode::BAD_GATEWAY,
            format!("{} doesn't answer.", w.name),
        )
    };
    let r = ask.body(body).send().await.map_err(off)?;
    let status = r.status();
    // Read and written again: nothing but data gets to the lead's page.
    let v: Value = serde_json::from_slice(&small(r).await?).unwrap_or_default();
    // Its own sign-in trouble isn't the lead's: a 401 would sign this browser out.
    let status = match status {
        StatusCode::UNAUTHORIZED => StatusCode::BAD_GATEWAY,
        s => s,
    };
    Ok((status, Json(v)).into_response())
}

/// Models by the names apps use, on the workers that answer.
pub(crate) fn worker_models(app: &App) -> BTreeMap<String, ()> {
    lock(&app.pool.seen)
        .values()
        .filter_map(|s| s.status.as_ref())
        .filter(|s| !s.model_name.is_empty() && s.protocol == PROTOCOL)
        .map(|s| (s.model_name.clone(), ()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_machine_s_own_name_follows_a_rename() {
        let to = |address: &str| renamed(address, "attic");
        assert_eq!(
            to("halos-2.local:8737").as_deref(),
            Some("attic.local:8737")
        );
        assert_eq!(to("halos-2:9000").as_deref(), Some("attic:9000"));
        assert_eq!(to("Attic.local:8737"), None);
        assert_eq!(to("192.168.1.20:8737"), None);
        assert_eq!(to("[fd00::2]:8737"), None);
        assert_eq!(to("gpu.example.com:8737"), None);
        assert_eq!(renamed("halos-2.local:8737", ""), None);
    }

    #[test]
    fn an_address_is_a_host_and_maybe_a_port() {
        for (typed, is) in [
            ("halos-2.local", "halos-2.local:8737"),
            (" http://192.168.1.20/ ", "192.168.1.20:8737"),
            ("192.168.1.20:9000", "192.168.1.20:9000"),
            ("fd00::2", "[fd00::2]:8737"),
            ("[fd00::2]", "[fd00::2]:8737"),
            ("[fd00::2]:9", "[fd00::2]:9"),
        ] {
            assert_eq!(address(typed).as_deref(), Some(is), "{typed}");
        }
        for typed in ["", "a/b", "me@host", "host:99999", "a b", "host?x"] {
            assert_eq!(address(typed), None, "{typed}");
        }
    }
}
