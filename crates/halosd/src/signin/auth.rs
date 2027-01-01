//! Accounts, sign-in, API keys and how much each has used.
//!
//! halos_admin is the machine's own account: the same password works here, at the display menu and
//! over SSH. Everybody else exists only in web.json, in the encrypted area.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use crate::pool::link::FromLead;
use anyhow::{Context, Result};
use argon2::Argon2;
use axum::extract::{ConnectInfo, FromRequestParts, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header, request::Parts};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json, http::HeaderValue};
use halos::system::{self, ADMIN, hex, random_hex, run_with_input};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app::{Answer, App, Fail, bad, blocking, lock, now, refuse};
use crate::apps::FromApp;
use crate::factors::{self, Factors};
use crate::limits::{Limit, Plans, Saved};
use crate::memories::{self, Access, Room};
use crate::tries::{self, Turn};
use crate::visitor::Visitor;
use crate::{Body, Shared};

const COOKIE: &str = "halos_session";
const SESSION_S: u64 = 30 * 86400;
/// Sign-ins without a password that are kept.
const MOST_OPEN: usize = 200;
/// Sign-ins that are kept of one person. The oldest goes when there is another.
const MOST_SESSIONS: usize = 50;
/// Keys one person can have.
const MOST_KEYS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    User,
}

/// Whether halos_admin saw the tour of the web pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tour {
    /// The first sign-in: it starts by itself.
    Due,
    /// halos_admin used this halOS before there was a tour: it is only offered.
    Offer,
    Done,
}

/// What only the web service needs to keep.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Web {
    /// Only where the machine has no halos_admin account, such as while developing.
    pub admin: Option<Hash>,
    pub users: BTreeMap<String, User>,
    pub keys: Vec<Key>,
    /// Apps that were paired. Not in a backup: like a sign-in.
    pub apps: Vec<crate::apps::Paired>,
    /// Invite links that wait. Not in a backup: like a sign-in.
    pub invites: Vec<crate::invites::Invite>,
    /// By the hash of the cookie.
    pub sessions: BTreeMap<String, Login>,
    pub usage: BTreeMap<String, Usage>,
    pub hf_token: String,
    /// The chat model that ran before one that makes 3D models took its place: engine and model.
    #[serde(default)]
    pub chat_before: Option<(String, String)>,
    /// Where models come from, and the VPN file for the sites other than Hugging Face.
    pub download_from: crate::torrent::Site,
    pub vpn: String,
    /// Who took responsibility for a model without refusals, by its repository.
    pub accepted: BTreeMap<String, crate::accept::Accepted>,
    /// The most each person may use.
    pub limits: BTreeMap<String, Saved>,
    pub plans: Plans,
    /// The room there is for memories.
    pub memory_room: Room,
    /// Who wants more than their limit.
    pub asks: BTreeMap<String, crate::asks::Asked>,
    pub costs: crate::costs::Settings,
    /// The currency a person chose to see money in. Since 0.1.5.
    #[serde(default)]
    pub currencies: BTreeMap<String, String>,
    /// Whose token that is, as Hugging Face said when it was saved.
    pub hf_account: Option<crate::hub::Account>,
    pub dismissed: Vec<String>,
    /// Where alerts go by email, and which did, with the time.
    pub mail: Option<crate::mail::Account>,
    pub mailed: BTreeMap<String, u64>,
    /// The same for alerts to the phone.
    pub phone: Option<crate::phone::Settings>,
    pub phoned: BTreeMap<String, u64>,
    /// Web search and page reading for apps.
    pub websearch: crate::websearch::Settings,
    /// Documentation for apps.
    pub docs: crate::docs::Settings,
    /// And to the webhook.
    pub hook: Option<crate::webhook::Settings>,
    pub hooked: BTreeMap<String, u64>,
    /// The most each performance mode was seen to use.
    pub peak_watts: BTreeMap<String, f64>,
    /// Results of the speed test.
    pub speed: Vec<crate::speed::Score>,
    /// Downloads that aren't finished.
    pub downloads: Vec<crate::jobs::Saved>,
    pub copies: Vec<crate::jobs::Saved>,
    /// And copies to a share.
    pub sends: Vec<crate::jobs::Saved>,
    pub shares: Vec<crate::shares::Share>,
    /// When each person last signed in here.
    pub last_login: BTreeMap<String, u64>,
    pub autosave: Option<crate::autosave::Plan>,
    /// Whether security patches of halOS install by themselves, at night.
    pub auto_patches: bool,
    /// How long nobody uses the engine before it sleeps. 0: never.
    pub sleep_minutes: u64,
    /// Reverse proxies in front of halOS.
    pub proxy: crate::proxy::Settings,
    /// None: nobody signed in as halos_admin yet, or not since there is a tour.
    pub tour: Option<Tour>,
    /// Who sees the machine at work on the sign-in page.
    pub glance: crate::glance::Show,
    /// How long the last start took, by model.
    pub load_seconds: BTreeMap<String, u64>,
    /// Whether requests load the model they name.
    pub switching: crate::switch::Settings,
    /// By "engine/model": what a model that ran here is called, and its settings.
    pub known_models: BTreeMap<String, crate::switch::Known>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Hash {
    salt: String,
    hash: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct User {
    pub role: Role,
    pub password: Hash,
    pub created: u64,
    #[serde(default)]
    pub factors: Factors,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Key {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub owner: String,
    pub scope: String,
    pub hint: String,
    pub hash: String,
    pub created: u64,
    pub last_used: Option<u64>,
    /// When it stops working. None is never.
    #[serde(default)]
    pub expires: Option<u64>,
    #[serde(default)]
    pub limit: Option<Saved>,
    /// An admin chose the limit, so the key's owner can't get rid of it with the key. Keys from
    /// before halOS kept this count as an admin's.
    #[serde(default = "yes")]
    pub limit_by_admin: bool,
    /// What it may do with its owner's memories. Only the owner gives that.
    #[serde(default, skip_serializing_if = "Access::is_none")]
    pub memory: Access,
    /// Whether it may search the web and read pages. Only an admin gives that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub web: bool,
    /// Whether it may look things up in the documentation kept here. Only an admin gives that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub docs: bool,
}

fn yes() -> bool {
    true
}

/// The accounts and keys here, for halOS Nexus to take over if its admin asks for that. Passwords
/// and keys go as the hashes kept here, never as themselves. halos_admin's password stays, and
/// nothing of memories or chats goes. See pool/link.rs, which alone gives this out.
pub fn for_nexus(app: &App) -> Answer<Value> {
    // Read first: factors::read takes the same lock.
    let users = app.web(|w| w.users.clone())?;
    let mut shown = Vec::new();
    for (name, u) in &users {
        let factors = factors::read(app, name)?;
        // Nexus has no codes or passkeys yet, so a password that needs a second step stays here.
        let second_step = factors.wants_code() || factors.passkeys() > 0;
        let mut one = json!({
            "name": name,
            "admin": u.role == Role::Admin,
            "second_step": second_step,
        });
        if !second_step {
            one["salt"] = json!(u.password.salt);
            one["hash"] = json!(u.password.hash);
        }
        shown.push(one);
    }
    app.web(|w| {
        for u in &mut shown {
            u["limited"] = json!(u["name"].as_str().is_some_and(|n| w.limits.contains_key(n)));
        }
        let keys: Vec<Value> = w
            .keys
            .iter()
            .map(|k| {
                json!({
                    "id": k.id, "name": k.name, "owner": k.owner, "service": k.kind == "service",
                    "scope": k.scope, "hint": k.hint, "hash": k.hash, "created": k.created,
                    "expires": k.expires,
                    "limited": k.limit.is_some()
                        || (k.kind != "service" && w.limits.contains_key(&k.owner)),
                })
            })
            .collect();
        eprintln!(
            "halosd: halOS Nexus asked for the users ({}) and API keys ({}) of this machine",
            shown.len(),
            keys.len()
        );
        json!({ "users": shown, "keys": keys })
    })
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Login {
    user: String,
    until: u64,
    /// Without a password, and good only until there is one. See open_to_all.
    #[serde(default)]
    open: bool,
    /// For halos_admin: which password it was. A new one, also set at the display, ends it.
    #[serde(default)]
    password: String,
    /// The passkey that was used. Its end is the end of this.
    #[serde(default)]
    passkey: Option<String>,
}

/// By "user:name" or "key:id".
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Usage {
    month: u32,
    pub tokens: u64,
    pub requests: u64,
}

impl Hash {
    fn new(password: &str) -> Result<Hash> {
        let salt = random_hex(16)?;
        Ok(Hash {
            hash: Hash::of(password, &salt)?,
            salt,
        })
    }

    fn of(password: &str, salt: &str) -> Result<String> {
        let mut out = [0u8; 32];
        Argon2::default()
            .hash_password_into(password.as_bytes(), salt.as_bytes(), &mut out)
            .map_err(|e| anyhow::anyhow!("the password can't be hashed: {e}"))?;
        Ok(hex(&out))
    }

    fn matches(&self, password: &str) -> bool {
        Hash::of(password, &self.salt).is_ok_and(|h| same(&h, &self.hash))
    }
}

pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

pub fn sha(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

/// Months since year 0, in UTC, to count use by the month.
fn month() -> u32 {
    // Days to year and month, after Howard Hinnant's civil_from_days.
    let z = (now() / 86400) as i64 + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (m, y) = (
        if mp < 10 { mp + 3 } else { mp - 9 },
        yoe + era * 400 + i64::from(mp >= 10),
    );
    (y * 12 + m - 1) as u32
}

/// The part of it that belongs in a settings backup.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    users: BTreeMap<String, User>,
    keys: Vec<Key>,
    usage: BTreeMap<String, Usage>,
    hf_token: String,
    hf_account: Option<crate::hub::Account>,
    download_from: crate::torrent::Site,
    vpn: String,
    mail: Option<crate::mail::Account>,
    phone: Option<crate::phone::Settings>,
    hook: Option<crate::webhook::Settings>,
    shares: Vec<crate::shares::Share>,
    autosave: Option<crate::autosave::Plan>,
    limits: BTreeMap<String, Saved>,
    plans: Plans,
    memory_room: Room,
    costs: crate::costs::Settings,
    sleep_minutes: u64,
    #[serde(default)]
    proxy: crate::proxy::Settings,
    #[serde(default)]
    websearch: crate::websearch::Settings,
    #[serde(default)]
    docs: crate::docs::Settings,
}

impl Kept {
    pub fn keys_mut(&mut self) -> &mut [Key] {
        &mut self.keys
    }
}

impl Web {
    pub fn to_keep(&self) -> Kept {
        Kept {
            users: self.users.clone(),
            keys: self.keys.clone(),
            usage: self.usage.clone(),
            hf_token: self.hf_token.clone(),
            hf_account: self.hf_account.clone(),
            download_from: self.download_from,
            vpn: self.vpn.clone(),
            mail: self.mail.clone(),
            phone: self.phone.clone(),
            hook: self.hook.clone(),
            shares: self.shares.clone(),
            autosave: self.autosave.clone(),
            limits: self.limits.clone(),
            plans: self.plans.clone(),
            memory_room: self.memory_room.clone(),
            costs: self.costs.clone(),
            sleep_minutes: self.sleep_minutes,
            proxy: self.proxy.clone(),
            websearch: self.websearch.clone(),
            docs: self.docs.clone(),
        }
    }

    pub fn put_back(&mut self, k: Kept) {
        // A backup file can say anything: only accounts that could have been added here.
        self.users = k.users;
        self.users.retain(|n, _| spelled_right(n) && !own_name(n));
        self.keys = k.keys;
        self.usage = k.usage;
        self.hf_token = k.hf_token;
        self.download_from = k.download_from;
        self.vpn = k.vpn;
        self.hf_account = k.hf_account;
        self.mail = k.mail;
        self.phone = k.phone;
        self.hook = k.hook;
        // What a backup says is checked as if it were typed in.
        self.shares = k.shares;
        self.shares.retain_mut(|s| s.tidy().is_ok());
        self.autosave = k.autosave.and_then(|mut p| p.tidy().then_some(p));
        self.limits = k.limits;
        self.plans = k.plans;
        self.memory_room = k.memory_room;
        self.costs = k.costs;
        self.sleep_minutes = k.sleep_minutes;
        self.proxy = k.proxy;
        self.websearch = k.websearch;
        self.docs = k.docs;
        // A name can belong to someone else now.
        self.sessions.retain(|_, s| s.user == ADMIN);
        self.last_login.retain(|name, _| name == ADMIN);
        self.apps.retain(|a| a.owner == ADMIN);
        self.invites.clear();
    }

    fn usage(&self, id: &str) -> Usage {
        let u = self.usage.get(id).cloned().unwrap_or_default();
        if u.month == month() {
            u
        } else {
            Usage::default()
        }
    }
    /// Also of someone who signed in before halOS kept the time.
    fn last_login(&self, name: &str) -> Option<u64> {
        let kept = self.last_login.get(name).copied();
        kept.or_else(|| {
            let mine = self.sessions.values().filter(|s| s.user == name && !s.open);
            mine.map(|s| s.until.saturating_sub(SESSION_S)).max()
        })
    }
    pub fn role(&self, name: &str) -> Option<Role> {
        if name == ADMIN {
            return Some(Role::Admin);
        }
        self.users.get(name).map(|u| u.role)
    }
    /// Makes room for one more sign-in: of this person, or without a password. Every sign-in adds
    /// one, and so does every visit to a halOS without a password that brings no cookie.
    fn drop_oldest_logins(&mut self, user: &str, open: bool) {
        let mut same: Vec<_> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.open == open && (open || s.user == user))
            .map(|(id, s)| (s.until, id.clone()))
            .collect();
        same.sort();
        let most = if open { MOST_OPEN } else { MOST_SESSIONS };
        for (_, id) in same.iter().rev().skip(most - 1) {
            self.sessions.remove(id);
        }
    }
    pub fn forget_logins(&mut self, user: &str) {
        self.sessions.retain(|_, s| s.user != user);
        self.apps.retain(|a| a.owner != user);
        self.invites.retain(|i| i.by != user);
    }
    /// All but the one that this request came with.
    pub fn forget_other_logins(&mut self, user: &str, headers: &HeaderMap) {
        let this = cookie(headers).map(sha);
        self.sessions
            .retain(|id, s| s.user != user || Some(id) == this.as_ref());
        self.apps.retain(|a| a.owner != user);
    }
}

/// The machine's own account exists everywhere but on a developer's computer.
fn linux_admin() -> bool {
    std::fs::read_to_string("/etc/passwd").is_ok_and(|p| {
        p.lines()
            .any(|l| l.split(':').next().is_some_and(|n| n == ADMIN))
    })
}

fn linux_password(password: &str) -> bool {
    let input = format!("{password}\0");
    run_with_input(
        Command::new("unix_chkpwd").args([ADMIN, "nonull"]),
        Some(input.as_bytes()),
    )
    .is_ok()
}

/// halos_admin has no password yet.
pub fn no_password(app: &App) -> Answer<bool> {
    if linux_admin() {
        return Ok(halos::admin::needs_setup()?);
    }
    app.web(|w| w.admin.is_none())
}

/// Which password halos_admin has now. Empty: none.
pub fn admin_password(app: &App) -> Answer<String> {
    if linux_admin() {
        return Ok(halos::admin::fingerprint()?.unwrap_or_default());
    }
    app.web(|w| w.admin.as_ref().map_or(String::new(), |h| sha(&h.hash)))
}

/// Only the local network may use a halOS without a password. Otherwise the internet could take over
/// a machine with a public address before its owner does.
pub async fn near_until_password(
    State(app): State<Shared>,
    req: Request,
    next: Next,
) -> Answer<Response> {
    let near = req
        .extensions()
        .get::<ConnectInfo<Visitor>>()
        .is_some_and(|v| v.0.near);
    if !near && blocking(move || no_password(&app)).await? {
        return refuse(
            StatusCode::FORBIDDEN,
            "halOS has no password yet, so it answers only its own network. Open it from there, or \
             choose a password at its display.",
        );
    }
    Ok(next.run(req).await)
}

/// Who only tries halOS needs no password, until someone chooses one. Settings on a drive outlast
/// the try, so those need one.
fn open_to_all(app: &App) -> bool {
    app.env.open() && crate::live::in_memory(app) && no_password(app).unwrap_or(false)
}

/// Without a password, any website could lead its own name to this machine and act as its page.
/// It can't do that with a plain address or a name that exists only in the local network.
pub fn local_name(headers: &HeaderMap) -> bool {
    // Missing only with HTTP/2, where the certificate has proved the name.
    let Some(host) = headers.get(header::HOST) else {
        return true;
    };
    let host = host.to_str().unwrap_or(".").to_lowercase();
    if host.starts_with('[') {
        return true;
    }
    let name = host.split(':').next().unwrap_or_default();
    name.parse::<std::net::Ipv4Addr>().is_ok()
        || !name.contains('.')
        || [".local", ".lan", ".home", ".internal", ".home.arpa"]
            .iter()
            .any(|end| name.ends_with(end))
}

fn only_local_name(headers: &HeaderMap) -> Answer<()> {
    if local_name(headers) {
        return Ok(());
    }
    refuse(
        StatusCode::FORBIDDEN,
        "halOS has no password yet. Open it at its address until then, such as http://192.168.1.20.",
    )
}

/// Held while the first password is chosen, so that only one person can.
static FIRST: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn check_password_rules(password: &str) -> Answer<()> {
    if password.chars().count() < 8 {
        return refuse(
            StatusCode::BAD_REQUEST,
            "Use at least 8 characters for the password.",
        );
    }
    if password.len() > 200 || password.chars().any(char::is_control) {
        return refuse(
            StatusCode::BAD_REQUEST,
            "The password is too long, or has characters that can't be typed.",
        );
    }
    Ok(())
}

impl App {
    fn web_file(&self) -> std::path::PathBuf {
        self.env.secure.join("web.json")
    }

    /// Reads what is kept. While the encrypted area is locked, nothing is.
    pub fn web<T>(&self, read: impl FnOnce(&Web) -> T) -> Answer<T> {
        self.with_web(|w| Ok((read(w), false)))
    }

    pub fn change_web<T>(&self, change: impl FnOnce(&mut Web) -> Answer<T>) -> Answer<T> {
        self.with_web(|w| Ok((change(w)?, true)))
    }

    fn with_web<T>(&self, f: impl FnOnce(&mut Web) -> Answer<(T, bool)>) -> Answer<T> {
        let mut kept = lock(&self.web);
        if !self.env.open() {
            *kept = None;
            return refuse(
                StatusCode::LOCKED,
                "The settings are locked. Unlock them with the recovery key first.",
            );
        }
        if kept.is_none() {
            let file = self.web_file();
            *kept = Some(match std::fs::read(&file) {
                Ok(t) => serde_json::from_slice(&t)
                    .with_context(|| format!("{} is damaged", file.display()))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Web::default(),
                Err(e) => return Err(anyhow::Error::from(e).into()),
            });
        }
        let web = kept.as_mut().unwrap();
        let (out, changed) = f(web)?;
        if changed {
            self.save(web)?;
        }
        Ok(out)
    }

    fn save(&self, web: &Web) -> Result<()> {
        self.usage_changed.store(false, Ordering::Relaxed);
        system::write_file(&self.web_file(), &serde_json::to_vec(web)?, 0o600)
    }

    /// Counts one request. Kept in memory, and written now and then.
    pub fn count(&self, who: &Caller, model: &crate::usage::Named, used: crate::usage::Sum) {
        crate::usage::count(self, who, model, used);
        let tokens = used.tokens();
        let mut kept = lock(&self.web);
        let Some(web) = kept.as_mut() else { return };
        let mut ids = vec![format!("user:{}", who.name)];
        if let Some(k) = &who.key {
            ids = vec![format!("key:{k}")];
            if who.kind != "service" {
                ids.push(format!("user:{}", who.name));
            }
        }
        for id in ids {
            let u = web.usage.entry(id).or_default();
            if u.month != month() {
                *u = Usage {
                    month: month(),
                    ..Default::default()
                };
            }
            u.tokens = u.tokens.saturating_add(tokens);
            u.requests = u.requests.saturating_add(1);
        }
        self.usage_changed.store(true, Ordering::Relaxed);
    }

    /// Every use, also one that fails or only reads the metrics. Prometheus asks every few seconds,
    /// so the drive gets the time once in 10 minutes.
    fn used(&self, key: &str) {
        let mut kept = lock(&self.web);
        let k = kept
            .as_mut()
            .and_then(|w| w.keys.iter_mut().find(|k| k.id == key));
        if let Some(k) = k {
            if k.last_used.is_none_or(|t| t + 600 < now()) {
                self.usage_changed.store(true, Ordering::Relaxed);
            }
            k.last_used = Some(now());
        }
    }

    /// Writes the counts, and forgets everything while the encrypted area is locked.
    pub fn tidy(&self) {
        crate::usage::tidy(self);
        let mut kept = lock(&self.web);
        if !self.env.open() {
            *kept = None;
        } else if self.usage_changed.load(Ordering::Relaxed)
            && let Some(w) = kept.as_ref()
            && let Err(e) = self.save(w)
        {
            eprintln!("halosd: can't save the usage: {e:#}");
        }
    }
}

/// Who a request is from.
#[derive(Clone)]
pub struct Caller {
    pub name: String,
    pub role: Role,
    pub key: Option<String>,
    pub kind: String,
    pub scope: String,
}

impl Caller {
    /// Whose share of the memory its requests take: the account's, so that more keys give no
    /// more. An app's key belongs to nobody and has a share of its own.
    pub fn share(&self) -> String {
        match &self.key {
            Some(key) if self.kind == "service" => format!("key:{key}"),
            _ => format!("user:{}", self.name),
        }
    }
}

/// Every sign-in the browser sent. The one from signing in with https goes first. See
/// https::secure_cookie.
fn cookies(headers: &HeaderMap) -> Vec<&str> {
    let find = |start: &'static str| {
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(move |c| {
                let c = c.trim().strip_prefix(start)?;
                c.strip_prefix(COOKIE)?.strip_prefix('=')
            })
    };
    find("__Host-").chain(find("")).collect()
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    cookies(headers).into_iter().next()
}

const SIGN_IN: Fail = Fail(StatusCode::UNAUTHORIZED, String::new());

/// While halOS Nexus manages the machine, only halos_admin has a way in: by password, by passkey,
/// with a sign-in from before, or with a paired app. API keys are refused too (see api_caller):
/// programs go through Nexus. Nothing is removed, so all of it is back once the machine is
/// disconnected.
pub fn may_sign_in(app: &App, name: &str) -> Answer<()> {
    if name == ADMIN || crate::pool::nexus(app).is_none() {
        return Ok(());
    }
    refuse(
        StatusCode::FORBIDDEN,
        "halOS Nexus manages this machine. Only halos_admin can sign in here. Sign in at halOS \
         Nexus.",
    )
}

/// The one of `found` that counts. A browser can hold more than one sign-in by this name, since
/// a page at another port of this address may set one too. One that halOS doesn't know is
/// passed over. Two that are different people's are nobody's.
fn the_one<T>(found: Vec<(String, T)>) -> Option<T> {
    let mut found = found.into_iter();
    let (user, first) = found.next()?;
    found.all(|(other, _)| other == user).then_some(first)
}

fn from_cookie(app: &App, headers: &HeaderMap) -> Answer<Caller> {
    let ids: Vec<String> = cookies(headers).into_iter().map(sha).collect();
    if ids.is_empty() {
        return Err(SIGN_IN);
    }
    let managed = crate::pool::nexus(app).is_some();
    let (caller, s) = app
        .web(|w| {
            let live = ids.iter().filter_map(|id| {
                let s = w.sessions.get(id).filter(|s| s.until > now())?;
                // See may_sign_in.
                if managed && s.user != ADMIN {
                    return None;
                }
                let caller = Caller {
                    name: s.user.clone(),
                    role: w.role(&s.user)?,
                    key: None,
                    kind: "user".into(),
                    scope: "all".into(),
                };
                Some((s.user.clone(), (caller, s.clone())))
            });
            the_one(live.collect())
        })?
        .ok_or(SIGN_IN)?;
    let good = if s.open {
        open_to_all(app)
    } else {
        (caller.name != ADMIN || admin_password(app)? == s.password)
            && match &s.passkey {
                Some(id) => factors::read(app, &caller.name)?.has_passkey(id),
                None => true,
            }
    };
    if !good {
        return Err(SIGN_IN);
    }
    Ok(caller)
}

/// Whether the browser's sign-in is an admin's, on a halOS with a password. For what stands in
/// front of another program's pages (see comfyui).
pub fn admin_by_cookie(app: &App, headers: &HeaderMap) -> bool {
    from_cookie(app, headers).is_ok_and(|c| c.role == Role::Admin)
        && no_password(app).is_ok_and(|none| !none)
}

/// An API key, or else the browser's sign-in.
pub fn api_caller(app: &App, headers: &HeaderMap) -> Answer<Caller> {
    let text = |h: &str| headers.get(h).and_then(|v| v.to_str().ok());
    let key = text("authorization")
        .and_then(|a| a.split_once(' '))
        .filter(|(kind, _)| kind.eq_ignore_ascii_case("bearer"))
        .map(|(_, k)| k.trim())
        .or(text("x-api-key"));
    // See may_sign_in. Also without a key, unless the browser's sign-in still counts.
    if crate::pool::nexus(app).is_some() && (key.is_some() || from_cookie(app, headers).is_err()) {
        return refuse(
            StatusCode::FORBIDDEN,
            "halOS Nexus manages this machine, so this machine's own address and API keys don't \
             work for programs. Use halOS Nexus's address, with a key made there.",
        );
    }
    let Some(key) = key else {
        return from_cookie(app, headers).map_err(|f| match f.0 {
            StatusCode::UNAUTHORIZED => Fail(f.0, "Send an API key from halOS.".into()),
            _ => f,
        });
    };
    let hash = sha(key);
    let found = app.web(|w| {
        let k = w.keys.iter().find(|k| same(&k.hash, &hash))?;
        let caller = Caller {
            name: k.owner.clone(),
            role: w.role(&k.owner)?,
            key: Some(k.id.clone()),
            kind: k.kind.clone(),
            scope: k.scope.clone(),
        };
        Some((caller, k.expires.is_some_and(|t| t <= now())))
    })?;
    match found {
        Some((_, true)) => refuse(
            StatusCode::UNAUTHORIZED,
            "This API key has expired. Create a new one in halOS.",
        ),
        Some((caller, false)) => {
            if let Some(k) = &caller.key {
                app.used(k);
            }
            Ok(caller)
        }
        None => refuse(
            StatusCode::UNAUTHORIZED,
            "This API key isn't one of halOS's, or it was removed.",
        ),
    }
}

/// Anybody who signed in.
pub struct Someone(pub Caller);
/// An admin who signed in.
pub struct Admin;

impl FromRequestParts<Shared> for Someone {
    type Rejection = Fail;
    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Answer<Someone> {
        // A worker's lead: see pool/link.rs, which alone can mark a request so.
        if parts.extensions.get::<FromLead>().is_some() {
            return Ok(Someone(Caller {
                name: "lead".into(),
                role: Role::Admin,
                key: None,
                kind: String::new(),
                scope: String::new(),
            }));
        }
        // A paired app: see apps.rs, which alone can mark a request so.
        if let Some(from) = parts.extensions.get::<FromApp>() {
            return Ok(Someone(from.caller.clone()));
        }
        from_cookie(app, &parts.headers)
            .map(Someone)
            .map_err(|f| match f.0 {
                StatusCode::UNAUTHORIZED => Fail(f.0, "Sign in first.".into()),
                _ => f,
            })
    }
}

impl FromRequestParts<Shared> for Admin {
    type Rejection = Fail;
    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Answer<Admin> {
        let Someone(c) = Someone::from_request_parts(parts, app).await?;
        match c.role {
            Role::Admin => Ok(Admin),
            Role::User => refuse(StatusCode::FORBIDDEN, "Only an admin can do this."),
        }
    }
}

// ---- Signing in ---------------------------------------------------------------------------------

fn session_json(app: &App, user: Option<Caller>) -> Value {
    let state = if !app.env.open() {
        "locked"
    } else if user.is_some() {
        "ready"
    } else if no_password(app).unwrap_or(false) {
        "setup"
    } else {
        "signed_out"
    };
    // Only halos_admin takes the tour.
    let tour = user
        .as_ref()
        .filter(|u| u.name == ADMIN)
        .and_then(|_| app.web(|w| w.tour.unwrap_or(Tour::Offer)).ok());
    json!({
        "state": state,
        "tour": tour,
        "open": open_to_all(app),
        // Where a passkey works, if anybody has one.
        "passkey_at": factors::passkeys_at(app),
        "version": halos::version(),
        "works_for": crate::pool::works_for(app),
        // Which Nexus it is, only for who is signed in.
        "nexus": crate::pool::nexus(app).map(|n| if user.is_some() { n } else { String::new() }),
        "machines": crate::pool::leads(app),
        "hostname": crate::machine::hostname(),
        "user": user.map(|u| json!({ "name": u.name, "role": u.role })),
    })
}

pub async fn session(
    State(app): State<Shared>,
    from: Option<Extension<FromApp>>,
    headers: HeaderMap,
) -> Answer<Response> {
    blocking(move || {
        let user = match from {
            Some(Extension(from)) => Some(from.caller),
            None => from_cookie(&app, &headers).ok(),
        };
        if user.is_none() && open_to_all(&app) {
            only_local_name(&headers)?;
            // A cookie all the same: the browser keeps it from other websites.
            return sign_in_as(&app, ADMIN, true, None);
        }
        Ok(Json(session_json(&app, user)).into_response())
    })
    .await
}

fn with_cookie(value: &str, age: u64, body: Value) -> Response {
    let mut r = Json(body).into_response();
    let c = format!("{COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={age}");
    if let Ok(v) = HeaderValue::from_str(&c) {
        r.headers_mut().insert(header::SET_COOKIE, v);
    }
    r
}

fn sign_in(app: &App, name: &str) -> Answer<Response> {
    sign_in_as(app, name, false, None)
}

/// What a password sign-in is checked against: the password, and whether a code or passkeys are
/// asked for.
fn locks(app: &App, name: &str) -> Answer<String> {
    let password = if name == ADMIN {
        admin_password(app)?
    } else {
        app.web(|w| w.users.get(name).map(|u| u.password.hash.clone()))?
            .unwrap_or_default()
    };
    Ok(sha(&format!(
        "{password} {}",
        factors::read(app, name)?.shape()
    )))
}

/// Signs in, unless the account's locks changed since `was`: then the password that was looked at
/// may not be the one that counts now.
fn sign_in_checked(app: &App, name: &str, was: &str) -> Answer<Response> {
    let (secret, role) = new_login(app, name, false, None)?;
    if locks(app, name)? != was {
        app.change_web(|w| {
            w.sessions.remove(&sha(&secret));
            Ok(())
        })?;
        return refuse(
            StatusCode::UNAUTHORIZED,
            "The account was changed while you signed in. Sign in again.",
        );
    }
    Ok(signed_in(app, name, role, &secret))
}

pub fn sign_in_as(app: &App, name: &str, open: bool, passkey: Option<String>) -> Answer<Response> {
    let (secret, role) = new_login(app, name, open, passkey)?;
    Ok(signed_in(app, name, role, &secret))
}

fn signed_in(app: &App, name: &str, role: Role, secret: &str) -> Response {
    let caller = Caller {
        name: name.into(),
        role,
        key: None,
        kind: "user".into(),
        scope: "all".into(),
    };
    with_cookie(secret, SESSION_S, session_json(app, Some(caller)))
}

/// A new sign-in: what the browser sends back, and the role it is for.
fn new_login(app: &App, name: &str, open: bool, passkey: Option<String>) -> Answer<(String, Role)> {
    // Every way of signing in ends here.
    may_sign_in(app, name)?;
    let secret = random_hex(32)?;
    let password = if name == ADMIN {
        admin_password(app)?
    } else {
        String::new()
    };
    let role = app.change_web(|w| {
        w.sessions.retain(|_, s| s.until > now());
        w.drop_oldest_logins(name, open);
        w.sessions.insert(
            sha(&secret),
            Login {
                user: name.into(),
                until: now() + SESSION_S,
                open,
                password,
                passkey,
            },
        );
        if !open {
            if name == ADMIN && w.tour.is_none() {
                // Before the sign-in below is written down: was there one before?
                w.tour = Some(if w.last_login.contains_key(ADMIN) {
                    Tour::Offer
                } else {
                    Tour::Due
                });
            }
            w.last_login.insert(name.into(), now());
        }
        Ok(w.role(name).unwrap_or(Role::User))
    })?;
    Ok((secret, role))
}

#[derive(Deserialize)]
pub struct Setup {
    password: String,
}

/// halos_admin skipped the tour or came to its end.
pub async fn tour_done(State(app): State<Shared>, Someone(who): Someone) -> Answer<Json<Value>> {
    if who.name != ADMIN {
        return refuse(StatusCode::FORBIDDEN, "The tour is for halos_admin.");
    }
    blocking(move || {
        app.change_web(|w| {
            w.tour = Some(Tour::Done);
            Ok(())
        })?;
        Ok(Json(json!({})))
    })
    .await
}

/// The first password for halos_admin. Once there is one, only who knows it can change it here.
pub async fn setup(
    State(app): State<Shared>,
    headers: HeaderMap,
    Body(b): Body<Setup>,
) -> Answer<Response> {
    blocking(move || {
        only_local_name(&headers)?;
        let _one = lock(&FIRST);
        if !no_password(&app)? {
            return refuse(StatusCode::CONFLICT, "halOS is set up already. Sign in.");
        }
        set_password(&app, ADMIN, &b.password)?;
        app.change_web(|w| {
            w.forget_logins(ADMIN);
            Ok(())
        })?;
        sign_in(&app, ADMIN)
    })
    .await
}

fn password_is(app: &App, name: &str, password: &str) -> Answer<bool> {
    if password.is_empty() || password.contains('\0') {
        return Ok(false);
    }
    if name == ADMIN && linux_admin() {
        return Ok(linux_password(password));
    }
    let hash = app.web(|w| {
        if name == ADMIN {
            w.admin.clone()
        } else {
            w.users.get(name).map(|u| u.password.clone())
        }
    })?;
    // The same work for a name that isn't there, so its answer takes as long.
    let known = hash.is_some();
    let hash = match hash {
        Some(h) => h,
        None => Hash {
            salt: "0".repeat(32),
            hash: String::new(),
        },
    };
    Ok(hash.matches(password) && known)
}

#[derive(Deserialize)]
pub struct LoginForm {
    name: String,
    password: String,
    code: Option<String>,
}

/// A few at a time: looking at a password is work.
async fn checked(right: impl FnOnce() -> Answer<bool> + Send + 'static) -> Answer<bool> {
    static ROOM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let _one = ROOM.acquire().await;
    blocking(right).await
}

/// Looks at a password when its turn has come. A wrong one stays counted, so that guessing gets
/// nowhere. See tries.rs. The turn of a right one is for the caller to end.
async fn tried(
    kind: &str,
    name: &str,
    from: Option<IpAddr>,
    far: bool,
    right: impl FnOnce() -> Answer<bool> + Send + 'static,
) -> Answer<Option<Turn>> {
    let turn = tries::begin(kind, name, from)?;
    // Held while this try waits.
    let _place = match far.then(|| turn.line_up()).transpose() {
        Ok(place) => place,
        Err(e) => {
            turn.undo();
            return Err(e);
        }
    };
    tokio::time::sleep(turn.wait).await;
    match checked(right).await {
        Ok(true) => Ok(Some(turn)),
        Ok(false) => Ok(None),
        Err(e) => {
            turn.undo();
            Err(e)
        }
    }
}

/// Before something that decides who gets into the account.
pub async fn confirm_password(app: &Shared, name: &str, password: String) -> Answer<()> {
    let (a, n) = (app.clone(), name.to_owned());
    // Whoever asks has signed in, so the tries count for the account, wherever they come from.
    let right = move || password_is(&a, &n, &password);
    if let Some(turn) = tried("confirm", name, None, false, right).await? {
        turn.right();
        return Ok(());
    }
    refuse(
        StatusCode::FORBIDDEN,
        "That isn't the password of your account.",
    )
}

pub async fn login(
    State(app): State<Shared>,
    ConnectInfo(visitor): ConnectInfo<Visitor>,
    Body(b): Body<LoginForm>,
) -> Answer<Response> {
    // Said before the password is looked at: it says nothing about the account.
    let (a, name) = (app.clone(), b.name.clone());
    blocking(move || may_sign_in(&a, &name)).await?;
    // From before the password is looked at.
    let (a, name) = (app.clone(), b.name.clone());
    let was = blocking(move || locks(&a, &name)).await?;
    let (a, name) = (app.clone(), b.name.clone());
    // Where a passkey is wanted, the right password looks like a wrong one: it still opens SSH.
    let right =
        move || Ok(password_is(&a, &name, &b.password)? && !factors::passkey_only(&a, &name)?);
    let far = !visitor.near;
    let Some(turn) = tried("sign-in", &b.name, Some(visitor.from), far, right).await? else {
        return refuse(
            StatusCode::UNAUTHORIZED,
            match factors::passkeys_at(&app) {
                None => "That name and password don't match.",
                Some(_) => {
                    "That name and password don't match, or the account signs in with a passkey."
                }
            },
        );
    };
    // Wrong codes have a count of their own. See factors::code_is.
    turn.right();
    let code = b.code.unwrap_or_default();
    let (a, name) = (app.clone(), b.name.clone());
    if blocking(move || Ok(factors::read(&a, &name)?.wants_code())).await? {
        if code.trim().is_empty() {
            return Ok(Json(json!({ "code_needed": true })).into_response());
        }
        let (a, name) = (app.clone(), b.name.clone());
        if !checked(move || factors::code_is(&a, &name, &code)).await? {
            return refuse(
                StatusCode::UNAUTHORIZED,
                "That code isn't right. Each one works once and for about a minute.",
            );
        }
    }
    blocking(move || sign_in_checked(&app, &b.name, &was)).await
}

pub async fn logout(
    State(app): State<Shared>,
    from: Option<Extension<FromApp>>,
    headers: HeaderMap,
) -> Answer<Response> {
    if from.is_some() {
        return refuse(
            StatusCode::FORBIDDEN,
            "To sign this app out, use Sign out in the app's own menu.",
        );
    }
    if let Some(c) = cookie(&headers) {
        let id = sha(c);
        blocking(move || {
            // Anybody may send a cookie, and writing the settings is work.
            if app.web(|w| w.sessions.contains_key(&id))? {
                app.change_web(|w| {
                    w.sessions.remove(&id);
                    Ok(())
                })?;
            }
            Ok(())
        })
        .await?;
    }
    Ok(with_cookie("", 0, json!({})))
}

#[derive(Deserialize)]
pub struct Unlock {
    key: String,
}

/// How long after one try of a recovery key the next may come.
const UNLOCK_EVERY: Duration = Duration::from_secs(2);
/// Held during a try, with the time the last one ended.
static UNLOCKING: Mutex<Option<Instant>> = Mutex::new(None);

/// Anybody may try a recovery key, and each try is work for the drive. So one at a time, with a
/// pause between them, for everybody together.
fn unlock_turn(
    last: &'static Mutex<Option<Instant>>,
    now: Instant,
) -> Answer<MutexGuard<'static, Option<Instant>>> {
    let turn = match last.try_lock() {
        Ok(t) => Some(t),
        Err(TryLockError::Poisoned(t)) => Some(t.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    };
    let rested = |t: &Instant| now.saturating_duration_since(*t) >= UNLOCK_EVERY;
    match turn {
        Some(t) if t.as_ref().is_none_or(rested) => Ok(t),
        _ => refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "A recovery key was tried a moment ago. Wait two seconds, then try again.",
        ),
    }
}

pub async fn unlock(State(app): State<Shared>, Body(b): Body<Unlock>) -> Answer<Json<Value>> {
    blocking(move || {
        // Open already: nothing to try. Anybody may ask, so nothing is loaded again either.
        if app.env.open() {
            return Ok(Json(session_json(&app, None)));
        }
        // What can't be a key takes no turn, or junk would keep the owner's from being tried.
        halos::vault::check_key(&b.key).map_err(bad)?;
        let mut turn = unlock_turn(&UNLOCKING, Instant::now())?;
        let opened = open_with(&app, &b.key);
        *turn = Some(Instant::now());
        opened
    })
    .await
}

fn open_with(app: &Arc<App>, key: &str) -> Answer<Json<Value>> {
    halos::vault::open_with_key(key).map_err(bad)?;
    crate::jobs::load(app);
    crate::https::load(app)?;
    Ok(Json(session_json(app, None)))
}

fn set_password(app: &App, name: &str, password: &str) -> Answer<()> {
    check_password_rules(password)?;
    if name == ADMIN && linux_admin() {
        halos::admin::set_password(password)?;
        return Ok(());
    }
    let hash = Hash::new(password)?;
    app.change_web(|w| {
        if name == ADMIN {
            w.admin = Some(hash);
        } else if let Some(u) = w.users.get_mut(name) {
            u.password = hash;
        } else {
            return refuse(StatusCode::NOT_FOUND, format!("There is no user {name}."));
        }
        Ok(())
    })
}

#[derive(Deserialize)]
pub struct NewPassword {
    current: String,
    password: String,
}

pub async fn my_password(
    State(app): State<Shared>,
    Someone(me): Someone,
    headers: HeaderMap,
    Body(b): Body<NewPassword>,
) -> Answer<Json<Value>> {
    let this = cookie(&headers).map(sha);
    confirm_password(&app, &me.name, b.current).await?;
    blocking(move || {
        set_password(&app, &me.name, &b.password)?;
        let password = admin_password(&app)?;
        app.change_web(|w| {
            w.forget_other_logins(&me.name, &headers);
            w.invites.retain(|i| i.by != me.name);
            if me.name == ADMIN
                && let Some(s) = this.as_ref().and_then(|id| w.sessions.get_mut(id))
            {
                s.password = password;
            }
            Ok(Json(json!({})))
        })
    })
    .await
}

// ---- Users --------------------------------------------------------------------------------------

pub async fn users(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    let main = factors::read(&app, ADMIN)?;
    app.web(|w| {
        let row = |name: &str, role: Role, created: u64, f: &Factors| {
            json!({ "name": name, "role": role, "main": name == ADMIN, "created": created,
                    "passkeys": f.passkeys(), "totp": f.wants_code(),
                    "last_login": w.last_login(name),
                    "limit": crate::usage::limit_json(&app, w, &format!("user:{name}"), w.limits.get(name)),
                    "memory_mb": w.memory_room.own.get(name),
                    "tokens_month": w.usage(&format!("user:{name}")).tokens })
        };
        let mut all = vec![row(ADMIN, Role::Admin, 0, &main)];
        all.extend(
            w.users
                .iter()
                .map(|(n, u)| row(n, u.role, u.created, &u.factors)),
        );
        Json(json!(all))
    })
}

#[derive(Deserialize)]
pub struct NewUser {
    name: String,
    password: String,
    role: Role,
}

fn spelled_right(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
}

/// The machine's own accounts, which no user can be.
fn own_name(name: &str) -> bool {
    name == ADMIN || name == "root"
}

pub async fn add_user(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<NewUser>,
) -> Answer<Json<Value>> {
    blocking(move || {
        check_name(&b.name)?;
        create_account(&app, &b.name, &b.password, b.role, |_| Ok(()))?;
        Ok(Json(json!({})))
    })
    .await
}

pub fn check_name(name: &str) -> Answer<()> {
    if spelled_right(name) {
        return Ok(());
    }
    refuse(
        StatusCode::BAD_REQUEST,
        "Use small letters, digits, dots and dashes for the name, and start with a letter.",
    )
}

pub fn taken<T>(name: &str) -> Answer<T> {
    refuse(StatusCode::CONFLICT, format!("The name {name} is taken."))
}

/// A new user. `also` is part of the same change: it may refuse, but only before it changes
/// anything.
pub fn create_account(
    app: &Shared,
    name: &str,
    password: &str,
    role: Role,
    also: impl FnOnce(&mut Web) -> Answer<()>,
) -> Answer<()> {
    check_password_rules(password)?;
    let password = Hash::new(password)?;
    // Someone else may have had this name before.
    crate::usage::sweep(app)?;
    app.change_web(|w| {
        if own_name(name) || w.users.contains_key(name) {
            return taken(name);
        }
        also(w)?;
        // Nobody is signed in with an account that didn't exist.
        w.forget_logins(name);
        w.users.insert(
            name.into(),
            User {
                role,
                password,
                created: now(),
                factors: Factors::default(),
            },
        );
        Ok(())
    })?;
    // Someone else may have had this name before.
    crate::chats::forget(app, name);
    crate::projects::forget(app, name);
    crate::artifacts::forget(app, name);
    app.making.forget(name);
    memories::forget(app, name);
    crate::voices::forget(app, name);
    app.change_web(|w| {
        w.memory_room.own.remove(name);
        Ok(())
    })
}

fn sent<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(d).map(Some)
}

#[derive(Deserialize)]
pub struct ChangeUser {
    password: Option<String>,
    role: Option<Role>,
    /// Not sent: it stays. Null: no limit.
    #[serde(default, deserialize_with = "sent")]
    limit: Option<Option<Limit>>,
    /// Their room for memories. Not sent: it stays. Null: the same as everybody.
    #[serde(default, deserialize_with = "sent")]
    memory_mb: Option<Option<u64>>,
}

pub async fn change_user(
    State(app): State<Shared>,
    _: Admin,
    Path(name): Path<String>,
    Body(b): Body<ChangeUser>,
) -> Answer<Json<Value>> {
    blocking(move || {
        if name == ADMIN && b.role.is_some_and(|r| r != Role::Admin) {
            return refuse(
                StatusCode::BAD_REQUEST,
                "The main admin always stays an admin.",
            );
        }
        // It is the machine's own password too, for its display and SSH.
        if name == ADMIN && b.password.is_some() {
            return refuse(
                StatusCode::FORBIDDEN,
                "Only halos_admin can change its own password, on its own page or at the machine's display.",
            );
        }
        let limit = match b.limit {
            Some(Some(l)) => Some(Some(Saved(l.settled(&app.web(|w| w.plans.clone())?)?))),
            Some(None) => Some(None),
            None => None,
        };
        if let Some(Some(mb)) = b.memory_mb {
            memories::check_mb(mb)?;
        }
        if let Some(p) = &b.password {
            set_password(&app, &name, p)?;
        }
        app.change_web(|w| {
            if b.password.is_some() {
                w.forget_logins(&name);
            }
            match (w.users.get_mut(&name), b.role) {
                (Some(u), Some(r)) => u.role = r,
                (None, _) if name != ADMIN => {
                    return refuse(StatusCode::NOT_FOUND, format!("There is no user {name}."));
                }
                _ => {}
            }
            match limit {
                Some(Some(l)) => {
                    w.limits.insert(name.clone(), l);
                }
                Some(None) => {
                    w.limits.remove(&name);
                }
                None => {}
            }
            match b.memory_mb {
                Some(Some(mb)) => {
                    w.memory_room.own.insert(name.clone(), mb);
                }
                Some(None) => {
                    w.memory_room.own.remove(&name);
                }
                None => {}
            }
            // Service keys work for the whole machine, so they go when their owner stops being an
            // admin. So do their invite links.
            if b.role == Some(Role::User) {
                w.invites.retain(|i| i.by != name);
                w.keys.retain(|k| k.owner != name || k.kind != "service");
            }
            Ok(Json(json!({})))
        })
    })
    .await
}

pub async fn remove_user(
    State(app): State<Shared>,
    _: Admin,
    Path(name): Path<String>,
) -> Answer<Json<Value>> {
    if name == ADMIN {
        return refuse(
            StatusCode::BAD_REQUEST,
            "The main admin can't be removed: it is how you always get back in.",
        );
    }
    app.change_web(|w| {
        if w.users.remove(&name).is_none() {
            return refuse(StatusCode::NOT_FOUND, format!("There is no user {name}."));
        }
        w.forget_logins(&name);
        w.last_login.remove(&name);
        w.limits.remove(&name);
        w.memory_room.own.remove(&name);
        w.asks.remove(&format!("user:{name}"));
        w.keys.retain(|k| k.owner != name);
        w.usage.remove(&format!("user:{name}"));
        Ok(())
    })?;
    crate::chats::forget(&app, &name);
    crate::projects::forget(&app, &name);
    crate::artifacts::forget(&app, &name);
    app.making.forget(&name);
    memories::forget(&app, &name);
    crate::voices::forget(&app, &name);
    crate::usage::sweep(&app)?;
    Ok(Json(json!({})))
}

// ---- Keys ---------------------------------------------------------------------------------------

fn key_json(app: &App, w: &Web, k: &Key) -> Value {
    let kind = if k.kind == "service" {
        "service"
    } else {
        "key"
    };
    json!({
        "id": k.id, "name": k.name, "kind": k.kind, "owner": k.owner, "scope": k.scope, "hint": k.hint,
        "created": k.created, "last_used": k.last_used, "expires": k.expires,
        "tokens_month": w.usage(&format!("key:{}", k.id)).tokens,
        "cost_month": crate::usage::month_cost(app, &format!("{kind}:{}", k.id)),
        "limit": crate::usage::limit_json(app, w, &format!("{kind}:{}", k.id), k.limit.as_ref()),
        "limit_by_admin": k.limit.is_some() && k.limit_by_admin,
        "memory": k.memory,
        "web": k.web,
        "docs": k.docs,
    })
}

pub async fn keys(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    app.web(|w| {
        let all: Vec<Value> = w
            .keys
            .iter()
            .filter(|k| me.role == Role::Admin || k.owner == me.name)
            .map(|k| key_json(&app, w, k))
            .collect();
        Json(json!(all))
    })
}

#[derive(Deserialize)]
pub struct NewKey {
    name: String,
    kind: String,
    owner: Option<String>,
    scope: Option<String>,
    expires: Option<u64>,
    limit: Option<Limit>,
    #[serde(default)]
    memory: Access,
    #[serde(default)]
    web: bool,
    #[serde(default)]
    docs: bool,
}

pub async fn add_key(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(b): Body<NewKey>,
) -> Answer<Json<Value>> {
    let name = b.name.trim().to_owned();
    if name.is_empty() || name.len() > 60 || name.chars().any(char::is_control) {
        return refuse(
            StatusCode::BAD_REQUEST,
            "Give the key a short name, such as the app that will use it.",
        );
    }
    let service = b.kind == "service";
    let owner = b.owner.unwrap_or_else(|| me.name.clone());
    if me.role != Role::Admin && (service || owner != me.name) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Only an admin can make this kind of key.",
        );
    }
    let scope = match b.scope.as_deref() {
        _ if !service => "models",
        None | Some("all") => "all",
        Some("models") => "models",
        Some("metrics") => "metrics",
        Some(_) => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Choose what the key is for: models, metrics or both.",
            );
        }
    };
    if b.expires.is_some_and(|t| t <= now()) {
        return refuse(
            StatusCode::BAD_REQUEST,
            "Choose a day in the future for the key to expire.",
        );
    }
    // Or an admin could read another's memories with a key made in their name.
    if !b.memory.is_none() && (service || owner != me.name) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Only the person themselves can let a key use their memories.",
        );
    }
    // It can cost money, and reaches outside, so it is the admin's to give.
    if b.web && (service || me.role != Role::Admin) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Only an admin can let a key use the web.",
        );
    }
    if b.docs && (service || me.role != Role::Admin) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Only an admin can let a key use the library docs.",
        );
    }
    let plans = app.web(|w| w.plans.clone())?;
    let limit = b.limit.map(|l| l.settled(&plans)).transpose()?;
    let secret = format!("hal_{}", random_hex(24)?);
    let key = Key {
        id: random_hex(6)?,
        name,
        kind: if service { "service" } else { "user" }.into(),
        owner,
        scope: scope.into(),
        hint: format!("{}…{}", &secret[..8], &secret[secret.len() - 4..]),
        hash: sha(&secret),
        created: now(),
        last_used: None,
        expires: b.expires,
        limit: limit.map(Saved),
        limit_by_admin: me.role == Role::Admin,
        memory: b.memory,
        web: b.web,
        docs: b.docs,
    };
    app.change_web(|w| {
        if w.role(&key.owner).is_none() {
            return refuse(
                StatusCode::BAD_REQUEST,
                format!("There is no user {}.", key.owner),
            );
        }
        if w.keys.iter().filter(|k| k.owner == key.owner).count() >= MOST_KEYS {
            return refuse(
                StatusCode::CONFLICT,
                format!(
                    "{} has {MOST_KEYS} keys already. Revoke one that isn't used any more first.",
                    key.owner
                ),
            );
        }
        w.keys.push(key.clone());
        Ok(Json(
            json!({ "secret": secret, "key": key_json(&app, w, &key) }),
        ))
    })
}

#[derive(Deserialize)]
pub struct ChangeKey {
    /// None: as much as it likes.
    limit: Option<Limit>,
}

/// Only for admins: a limit that its key's owner could lift would be none.
pub async fn change_key(
    State(app): State<Shared>,
    _: Admin,
    Path(id): Path<String>,
    Body(b): Body<ChangeKey>,
) -> Answer<Json<Value>> {
    app.change_web(|w| {
        let limit = b.limit.map(|l| l.settled(&w.plans)).transpose()?;
        let Some(k) = w.keys.iter_mut().find(|k| k.id == id) else {
            return refuse(StatusCode::NOT_FOUND, "That key was removed already.");
        };
        k.limit = limit.map(Saved);
        k.limit_by_admin = true;
        Ok(Json(json!({})))
    })
}

pub async fn remove_key(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    app.change_web(|w| {
        let admin = me.role == Role::Admin;
        let mine = |k: &&Key| k.id == id && (admin || k.owner == me.name);
        let Some(k) = w.keys.iter().find(mine) else {
            return refuse(StatusCode::NOT_FOUND, "That key is gone already.");
        };
        // Or a new key without the limit would take its place.
        if !admin && k.limit.is_some() && k.limit_by_admin {
            return refuse(
                StatusCode::FORBIDDEN,
                "An admin put a limit on this key, so only an admin can revoke it. Ask one of them.",
            );
        }
        w.keys.retain(|k| k.id != id);
        w.asks.remove(&format!("key:{id}"));
        w.usage.remove(&format!("key:{id}"));
        Ok(())
    })?;
    crate::usage::sweep(&app)?;
    Ok(Json(json!({})))
}

pub async fn my_usage(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    app.web(|w| {
        let u = w.usage(&format!("user:{}", me.name));
        let limit = w.limits.get(&me.name);
        let limit = crate::usage::limit_json(&app, w, &format!("user:{}", me.name), limit);
        Json(
            json!({ "tokens_month": u.tokens, "requests_month": u.requests, "limit": limit,
            "cost_month": crate::usage::month_cost(&app, &format!("user:{}", me.name)) }),
        )
    })
}

// ---- Settings -----------------------------------------------------------------------------------

pub async fn settings(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    // The token itself never leaves halOS again.
    app.web(|w| Json(json!({ "hf_token_set": !w.hf_token.is_empty(), "hf_account": w.hf_account })))
}

#[derive(Deserialize)]
pub struct Settings {
    hf_token: Option<String>,
}

pub async fn change_settings(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<Settings>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let Some(t) = b.hf_token else {
            return Ok(Json(json!({})));
        };
        let t = t.trim().to_owned();
        if !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return refuse(
                StatusCode::BAD_REQUEST,
                "A Hugging Face token has only letters, digits and _.",
            );
        }
        let account = if t.is_empty() {
            None
        } else {
            let hub = crate::hub::Hub::new(&app.env.hugging_face, Some(t.clone()));
            Some(hub.account().map_err(bad)?)
        };
        app.change_web(|w| {
            w.hf_token = t;
            w.hf_account = account;
            Ok(Json(json!({})))
        })
    })
    .await
}

pub fn token(app: &Arc<App>) -> Option<String> {
    app.web(|w| w.hf_token.clone())
        .ok()
        .filter(|t| !t.is_empty())
}

/// For the tests of other parts.
#[cfg(test)]
pub fn test_user() -> User {
    User {
        role: Role::User,
        password: Hash {
            salt: String::new(),
            hash: String::new(),
        },
        created: 0,
        factors: Factors::default(),
    }
}

#[cfg(test)]
pub fn test_key(id: &str, owner: &str, memory: Access) -> Key {
    Key {
        id: id.into(),
        name: id.into(),
        kind: "user".into(),
        owner: owner.into(),
        scope: "models".into(),
        hint: String::new(),
        hash: id.into(),
        created: 0,
        last_used: None,
        expires: None,
        limit: None,
        limit_by_admin: false,
        memory,
        web: false,
        docs: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_and_cookies() {
        let h = Hash::new("a long password").unwrap();
        assert!(h.matches("a long password") && !h.matches("another password"));
        let mut m = HeaderMap::new();
        m.insert(
            header::COOKIE,
            "a=b; halos_session=xyz; c=d".parse().unwrap(),
        );
        assert_eq!(cookie(&m), Some("xyz"));
        m.insert(
            header::COOKIE,
            "halos_session=xyz; __Host-halos_session=abc"
                .parse()
                .unwrap(),
        );
        assert_eq!(cookie(&m), Some("abc"));
        m.insert(header::COOKIE, "halos_session_old=xyz".parse().unwrap());
        assert_eq!(cookie(&m), None);
        // A second one by the same name, as a page at another port of this address can set.
        m.insert(
            header::COOKIE,
            "halos_session=planted; halos_session=xyz".parse().unwrap(),
        );
        assert_eq!(cookies(&m), ["planted", "xyz"]);
    }

    #[test]
    fn a_planted_sign_in_takes_nobodys_place() {
        let live = |users: &[&str]| -> Vec<(String, usize)> {
            users
                .iter()
                .enumerate()
                .map(|(i, u)| (u.to_string(), i))
                .collect()
        };
        // One that halOS doesn't know never gets this far, so the real one counts.
        assert_eq!(the_one(live(&["ada"])), Some(0));
        // The same person twice, as after signing in with and without https.
        assert_eq!(the_one(live(&["ada", "ada"])), Some(0));
        // Somebody else's sign-in beside one's own: halOS can't tell which the browser's person
        // meant, so it is neither.
        assert_eq!(the_one(live(&["eve", "ada"])), None);
        assert_eq!(the_one(live(&[])), None);
        assert!(month() > 2026 * 12);
    }

    #[test]
    fn only_so_many_sign_ins_of_one_person_are_kept() {
        let app = crate::idle::test_app("sessions");
        app.change_web(|w| {
            w.users.insert("sam".into(), someone(Role::User));
            w.users.insert("ann".into(), someone(Role::User));
            Ok(())
        })
        .unwrap();
        sign_in_as(&app, "ann", false, None).unwrap();
        for _ in 0..MOST_SESSIONS + 10 {
            sign_in_as(&app, "sam", false, None).unwrap();
        }
        let of = |name: &str| {
            app.web(|w| w.sessions.values().filter(|s| s.user == name).count())
                .unwrap()
        };
        assert_eq!((of("sam"), of("ann")), (MOST_SESSIONS, 1));
        // The newest one is among those that stay.
        let cookie = cookie_of(sign_in_as(&app, "sam", false, None).unwrap());
        assert!(from_cookie(&app, &cookie).is_ok());
    }

    fn someone(role: Role) -> User {
        User {
            role,
            password: Hash::new("a long password").unwrap(),
            created: 0,
            factors: Factors::default(),
        }
    }

    /// The headers a browser sends after this answer.
    fn cookie_of(r: Response) -> HeaderMap {
        let set = r.headers()[header::SET_COOKIE].to_str().unwrap();
        let mut m = HeaderMap::new();
        m.insert(
            header::COOKIE,
            set.split(';').next().unwrap().parse().unwrap(),
        );
        m
    }

    #[test]
    fn a_recovery_key_is_tried_one_at_a_time_with_a_pause() {
        static LAST: Mutex<Option<Instant>> = Mutex::new(None);
        let start = Instant::now();
        let mut first = unlock_turn(&LAST, start).ok().unwrap();
        let busy = unlock_turn(&LAST, start).err().unwrap();
        assert_eq!(busy.0, StatusCode::TOO_MANY_REQUESTS);
        *first = Some(start);
        drop(first);
        assert!(unlock_turn(&LAST, start + Duration::from_secs(1)).is_err());
        assert!(unlock_turn(&LAST, start + UNLOCK_EVERY).is_ok());
    }

    #[test]
    fn a_website_cannot_pose_as_a_halos_without_a_password() {
        let from = |host: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::HOST, host.parse().unwrap());
            local_name(&m)
        };
        for good in [
            "192.168.1.20",
            "10.0.0.2:8080",
            "[fe80::1]:80",
            "halos",
            "HALOS.local:80",
        ] {
            assert!(from(good), "{good}");
        }
        for bad in [
            "evil.example",
            "192.168.1.20.evil.example",
            "local.evil.example:80",
        ] {
            assert!(!from(bad), "{bad}");
        }
    }

    #[test]
    fn a_key_from_before_keeps_its_limit() {
        let old = r#"{"id":"a","name":"n","kind":"user","owner":"sam","scope":"models","hint":"h",
            "hash":"x","created":1,"last_used":null,"limit":{"every":"day","tokens":5}}"#;
        let k: Key = serde_json::from_str(old).unwrap();
        assert!(k.limit.is_some() && k.limit_by_admin);
    }

    #[test]
    fn a_sign_in_that_began_before_a_change_does_not_stay() {
        let app = crate::idle::test_app("locks");
        app.change_web(|w| {
            w.users.insert("sam".into(), someone(Role::User));
            Ok(())
        })
        .unwrap();
        let was = locks(&app, "sam").unwrap();
        assert!(sign_in_checked(&app, "sam", &was).is_ok());
        set_password(&app, "sam", "another long password").unwrap();
        app.change_web(|w| {
            w.forget_logins("sam");
            Ok(())
        })
        .unwrap();
        let late = sign_in_checked(&app, "sam", &was).err().unwrap();
        assert_eq!(late.0, StatusCode::UNAUTHORIZED);
        assert_eq!(app.web(|w| w.sessions.len()).unwrap(), 0);
    }

    #[test]
    fn a_backup_brings_only_accounts_that_could_be_added() {
        let mut web = Web::default();
        let mut kept = Kept::default();
        for name in ["sam", ADMIN, "root", "Sam", "a b", ""] {
            kept.users.insert(name.into(), someone(Role::Admin));
        }
        web.put_back(kept);
        assert_eq!(web.users.keys().collect::<Vec<_>>(), ["sam"]);
    }

    #[test]
    fn a_backup_brings_shares_as_if_they_were_typed_in() {
        let share = |user: &str, kind: &str| -> crate::shares::Share {
            let value = json!({ "kind": kind, "server": "nas", "folder": "models", "user": user });
            serde_json::from_value(value).unwrap()
        };
        let plan = json!({ "share": "x", "weekly": false, "keep": 0, "password": "short" });
        let mut web = Web::default();
        let kept = Kept {
            shares: vec![
                share("sam", "smb"),
                share("sam,uid=0", "smb"),
                share("", "usb"),
            ],
            autosave: Some(serde_json::from_value(plan).unwrap()),
            ..Kept::default()
        };
        web.put_back(kept);
        assert_eq!(web.shares.len(), 1);
        assert!(web.autosave.is_none());
    }
}
