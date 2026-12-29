//! Passkeys, and codes from an authenticator app.
//!
//! A passkey takes the place of the password on the web page, but only where it can work: browsers
//! want HTTPS, halOS's own or a reverse proxy's, and tie it to the name it was made for. While HTTPS is off, its certificate has run out
//! or the name is another one, the password counts again, so nobody is locked out. The machine's
//! display and SSH always take halos_admin's password.
//!
//! A code is a second step after the password, and needs no HTTPS. API keys need neither.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::Mutex;

use anyhow::{Context, Result};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::{Extension, Json};
use halos::admin::factors_file;
use halos::system::{ADMIN, random_hex, unhex, write_file};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::Sha1;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid,
};
use webauthn_rs::{Webauthn, WebauthnBuilder};

use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::{self, Admin, Someone, confirm_password, same, sha};
use crate::proxy::Seen;
use crate::visitor::Visitor;
use crate::{Body, Shared, https};

const MOST_PASSKEYS: usize = 20;
/// How long a browser may take, and how many may be at it.
const PATIENCE_S: u64 = 300;
const MOST_STARTED: usize = 1000;
/// Sign-ins with a passkey that one address has under way.
const MOST_ASKED_EACH: usize = 10;
/// Changes of one account's second step under way.
const MOST_STARTED_EACH: usize = 4;
/// After this many wrong codes in a row, none is taken for a while, each time for twice as long
/// until a right one.
const WRONG_CODES: u32 = 5;
const WRONG_WAIT_S: u64 = 300;
const STEP_S: u64 = 30;
const RECOVERY_CODES: usize = 8;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Factors {
    /// What a passkey calls the account.
    id: Option<Uuid>,
    passkeys: Vec<Kept>,
    totp: Option<Totp>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    id: String,
    name: String,
    /// The name of the machine it was made for.
    site: String,
    created: u64,
    last_used: Option<u64>,
    key: Passkey,
}

#[derive(Clone, Serialize, Deserialize)]
struct Totp {
    secret: String,
    /// The newest one that was used. Neither it nor an older one works again.
    last: u64,
    /// Hashes of the codes for a lost phone. Each works once.
    recovery: Vec<String>,
}

impl Factors {
    pub fn passkeys(&self) -> usize {
        self.passkeys.len()
    }
    pub fn has_passkey(&self, id: &str) -> bool {
        self.passkeys.iter().any(|k| k.id == id)
    }
    /// What signing in asks for, without what changes with each use.
    pub fn shape(&self) -> String {
        let keys: Vec<&str> = self.passkeys.iter().map(|k| k.id.as_str()).collect();
        let code = self.totp.as_ref().map_or("", |t| t.secret.as_str());
        format!("{code} {}", keys.join(" "))
    }
    pub fn wants_code(&self) -> bool {
        self.totp.is_some()
    }
    fn works_at(&self, site: &str) -> bool {
        self.passkeys.iter().any(|k| k.site == site)
    }
    fn is_empty(&self) -> bool {
        self.passkeys.is_empty() && self.totp.is_none()
    }
}

// ---- Where they are kept ------------------------------------------------------------------------

/// Held while halos_admin's are read and written again.
static MAIN: Mutex<()> = Mutex::new(());

/// Read anew each time: the display may have removed the file.
fn read_main(app: &App) -> Answer<Factors> {
    if !app.env.open() {
        return Ok(Factors::default());
    }
    let file = factors_file(&app.env.secure);
    match std::fs::read(&file) {
        Ok(t) => {
            Ok(serde_json::from_slice(&t)
                .with_context(|| format!("{} is damaged", file.display()))?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Factors::default()),
        Err(e) => Err(anyhow::Error::from(e).into()),
    }
}

/// Of an account, or none for a name that isn't there.
pub fn read(app: &App, name: &str) -> Answer<Factors> {
    if name == ADMIN {
        return read_main(app);
    }
    app.web(|w| {
        w.users
            .get(name)
            .map(|u| u.factors.clone())
            .unwrap_or_default()
    })
}

fn change<T>(app: &App, name: &str, f: impl FnOnce(&mut Factors) -> Answer<T>) -> Answer<T> {
    if name != ADMIN {
        return app.change_web(|w| match w.users.get_mut(name) {
            Some(u) => f(&mut u.factors),
            None => refuse(StatusCode::NOT_FOUND, format!("There is no user {name}.")),
        });
    }
    let _one = lock(&MAIN);
    let mut all = read_main(app)?;
    let out = f(&mut all)?;
    let file = factors_file(&app.env.secure);
    if !all.is_empty() {
        write_file(
            &file,
            &serde_json::to_vec(&all).map_err(anyhow::Error::from)?,
            0o600,
        )?;
    } else if let Err(e) = std::fs::remove_file(&file)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(anyhow::Error::from(e).into());
    }
    Ok(out)
}

/// Everybody who has a passkey that works at the name, with their factors.
fn holders(app: &App, site: &str) -> Answer<Vec<(String, Factors)>> {
    let mut all = app.web(|w| {
        // halos_admin's are in their own place, below.
        let users = w
            .users
            .iter()
            .filter(|(n, u)| n.as_str() != ADMIN && u.factors.works_at(site));
        users
            .map(|(n, u)| (n.clone(), u.factors.clone()))
            .collect::<Vec<_>>()
    })?;
    let main = read_main(app)?;
    if main.works_at(site) {
        all.push((ADMIN.into(), main));
    }
    Ok(all)
}

/// How many accounts get their password back if HTTPS ends or changes its name.
pub fn accounts_with_passkeys(app: &App) -> Answer<usize> {
    match https::site(app) {
        Some(site) => Ok(holders(app, &site)?.len()),
        None => Ok(0),
    }
}

/// The name that passkeys are for now, and the address where they work: halOS's own HTTPS, or else
/// that of a proxy in front of it.
fn place(app: &App) -> Option<(String, String)> {
    let own = https::site(app).map(|s| (s.clone(), format!("https://{s}")));
    own.or_else(|| crate::proxy::site(app))
}

/// The address where signing in with a passkey works, if anybody has one.
pub fn passkeys_at(app: &App) -> Option<String> {
    let (site, address) = place(app)?;
    let any = holders(app, &site).is_ok_and(|h| !h.is_empty());
    any.then_some(address)
}

/// The web page takes no password for this account now.
pub fn passkey_only(app: &App, name: &str) -> Answer<bool> {
    let Some((site, _)) = place(app) else {
        return Ok(false);
    };
    Ok(read(app, name)?.works_at(&site))
}

// ---- What is under way --------------------------------------------------------------------------

enum Started {
    Passkey(Uuid, Box<PasskeyRegistration>),
    Totp(String),
}

/// By a random id that the browser sends back: until when, for whom, and what.
static STARTED: Mutex<BTreeMap<String, (u64, String, Started)>> = Mutex::new(BTreeMap::new());

fn begin(user: &str, what: Started) -> Result<String> {
    let id = random_hex(16)?;
    let mut all = lock(&STARTED);
    all.retain(|_, (until, ..)| *until > now());
    // Nobody pushes out what others have under way by asking again and again.
    let mine = all.iter().filter(|(_, s)| s.1 == user);
    if mine.clone().count() >= MOST_STARTED_EACH
        && let Some(oldest) = mine.min_by_key(|(_, s)| s.0).map(|(id, _)| id.clone())
    {
        all.remove(&oldest);
    }
    if all.len() >= MOST_STARTED
        && let Some(oldest) = all
            .iter()
            .min_by_key(|(_, s)| s.0)
            .map(|(id, _)| id.clone())
    {
        all.remove(&oldest);
    }
    all.insert(id.clone(), (now() + PATIENCE_S, user.into(), what));
    Ok(id)
}

/// Each works once.
fn started(id: &str, user: &str) -> Answer<Started> {
    match lock(&STARTED).remove(id) {
        Some((until, who, what)) if until > now() && who == user => Ok(what),
        _ => refuse(StatusCode::CONFLICT, "That took too long. Start again."),
    }
}

/// Sign-ins with a passkey under way. Anybody may start one, so they are kept apart from what
/// signed-in people do, and each address keeps only a few.
struct Asked<T>(BTreeMap<String, (u64, IpAddr, T)>);

impl<T> Asked<T> {
    /// `own`: the address is the visitor's, not one that many are behind.
    fn add(&mut self, id: String, from: IpAddr, own: bool, what: T, at: u64) {
        let all = &mut self.0;
        all.retain(|_, (until, ..)| *until > at);
        let mut counts: HashMap<IpAddr, usize> = HashMap::new();
        for (_, a, _) in all.values() {
            *counts.entry(*a).or_default() += 1;
        }
        // Too many from this address: its oldest goes. Too many in all: the oldest of those who
        // have the most.
        let crowded = if own && counts.get(&from).is_some_and(|n| *n >= MOST_ASKED_EACH) {
            Some(from)
        } else {
            None
        };
        if crowded.is_some() || all.len() >= MOST_STARTED {
            let oldest = all
                .iter()
                .filter(|(_, (_, a, _))| crowded.is_none_or(|c| c == *a))
                .min_by_key(|(_, (until, a, _))| (std::cmp::Reverse(counts[a]), *until))
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                all.remove(&oldest);
            }
        }
        all.insert(id, (at + PATIENCE_S, from, what));
    }

    /// Each works once.
    fn take(&mut self, id: &str, at: u64) -> Option<T> {
        let (until, _, what) = self.0.remove(id)?;
        (until > at).then_some(what)
    }
}

static ASKED: Mutex<Asked<DiscoverableAuthentication>> = Mutex::new(Asked(BTreeMap::new()));

// ---- Passkeys -----------------------------------------------------------------------------------

/// The name for passkeys, and what checks them. Only pages of that name can use them.
fn relying_party(app: &App) -> Answer<(String, Webauthn)> {
    let Some((site, address)) = place(app) else {
        return refuse(
            StatusCode::CONFLICT,
            "Passkeys need HTTPS. An admin can set it up in Settings, under HTTPS.",
        );
    };
    let origin = Url::parse(&address).map_err(anyhow::Error::from)?;
    let checks = WebauthnBuilder::new(&site, &origin)
        .and_then(|b| {
            b.rp_name("halOS")
                .allow_any_port(app.env.dev())
                .timeout(std::time::Duration::from_secs(PATIENCE_S))
                .build()
        })
        .map_err(anyhow::Error::from)?;
    Ok((site, checks))
}

fn short_name(name: &str) -> Answer<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return refuse(
            StatusCode::BAD_REQUEST,
            "Give the passkey a short name, such as the phone or computer it is on.",
        );
    }
    Ok(name.into())
}

pub async fn mine(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        let f = read(&app, &me.name)?;
        let (site, address) = place(&app).unzip();
        let passkeys: Vec<_> = f
            .passkeys
            .iter()
            .map(|k| {
                json!({ "id": k.id, "name": k.name, "created": k.created, "last_used": k.last_used,
                        "site": k.site, "works": Some(&k.site) == site.as_ref() })
            })
            .collect();
        Ok(Json(json!({
            "passkeys": passkeys,
            "https": address,
            "totp": f.wants_code(),
            "recovery_left": f.totp.map_or(0, |t| t.recovery.len()),
        })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Password {
    password: String,
}

pub async fn begin_passkey(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(b): Body<Password>,
) -> Answer<Json<Value>> {
    relying_party(&app)?;
    confirm_password(&app, &me.name, b.password).await?;
    blocking(move || {
        let (_, checks) = relying_party(&app)?;
        let had = read(&app, &me.name)?;
        if had.passkeys.len() >= MOST_PASSKEYS {
            return refuse(
                StatusCode::CONFLICT,
                "That is enough passkeys. Remove one you don't use first.",
            );
        }
        // Written down only with the first passkey, so that nothing stays of one that isn't made.
        let id = had.id.unwrap_or_else(Uuid::new_v4);
        let not_again = had.passkeys.iter().map(|k| k.key.cred_id().clone());
        let (options, state) = checks
            .start_passkey_registration(id, &me.name, &me.name, Some(not_again.collect()))
            .map_err(anyhow::Error::from)?;
        let mut options = serde_json::to_value(options).map_err(anyhow::Error::from)?;
        // Signing in asks for no name, so the passkey has to know the account.
        let choice = &mut options["publicKey"]["authenticatorSelection"];
        choice["residentKey"] = json!("required");
        choice["requireResidentKey"] = json!(true);
        let started = begin(&me.name, Started::Passkey(id, Box::new(state)))?;
        Ok(Json(
            json!({ "id": started, "options": options["publicKey"] }),
        ))
    })
    .await
}

#[derive(Deserialize)]
pub struct NewPasskey {
    id: String,
    name: String,
    credential: RegisterPublicKeyCredential,
}

pub async fn add_passkey(
    State(app): State<Shared>,
    Someone(me): Someone,
    headers: HeaderMap,
    Body(b): Body<NewPasskey>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let name = short_name(&b.name)?;
        let (site, checks) = relying_party(&app)?;
        let Started::Passkey(account, state) = started(&b.id, &me.name)? else {
            return refuse(StatusCode::CONFLICT, "Start again.");
        };
        let key = match checks.finish_passkey_registration(&b.credential, &state) {
            Ok(k) => k,
            Err(e) => {
                eprintln!("halosd: a new passkey was refused: {e}");
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "halOS can't use that passkey. Try another device or browser.",
                );
            }
        };
        for (_, f) in holders(&app, &site)? {
            if f.passkeys.iter().any(|k| k.key.cred_id() == key.cred_id()) {
                return refuse(StatusCode::CONFLICT, "halOS has that passkey already.");
            }
        }
        change(&app, &me.name, |f| {
            f.id.get_or_insert(account);
            f.passkeys.push(Kept {
                id: random_hex(6)?,
                name,
                site,
                created: now(),
                last_used: None,
                key,
            });
            Ok(())
        })?;
        // Whoever knew the password alone is out from now on.
        app.change_web(|w| {
            w.forget_other_logins(&me.name, &headers);
            Ok(Json(json!({})))
        })
    })
    .await
}

pub async fn remove_passkey(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
    Body(b): Body<Password>,
) -> Answer<Json<Value>> {
    // Nobody ends up with neither: who removes the last passkey knows the password.
    confirm_password(&app, &me.name, b.password).await?;
    blocking(move || {
        change(&app, &me.name, |f| {
            f.passkeys.retain(|k| k.id != id);
            Ok(Json(json!({})))
        })
    })
    .await
}

pub async fn ask_passkey(
    State(app): State<Shared>,
    ConnectInfo(visitor): ConnectInfo<Visitor>,
    seen: Option<Extension<Seen>>,
) -> Answer<Json<Value>> {
    let own = seen.is_none_or(|s| !s.0.behind_another());
    blocking(move || {
        let (_, checks) = relying_party(&app)?;
        let (options, state) = checks
            .start_discoverable_authentication()
            .map_err(anyhow::Error::from)?;
        let options = serde_json::to_value(options).map_err(anyhow::Error::from)?;
        let id = random_hex(16)?;
        lock(&ASKED).add(id.clone(), visitor.from, own, state, now());
        Ok(Json(json!({ "id": id, "options": options["publicKey"] })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Shown {
    id: String,
    credential: PublicKeyCredential,
}

pub async fn passkey_login(State(app): State<Shared>, Body(b): Body<Shown>) -> Answer<Response> {
    blocking(move || {
        let (site, checks) = relying_party(&app)?;
        let Some(state) = lock(&ASKED).take(&b.id, now()) else {
            return refuse(StatusCode::CONFLICT, "That took too long. Start again.");
        };
        const UNKNOWN: &str = "halOS doesn't know that passkey. It may have been removed here.";
        let Ok((account, cred)) = checks.identify_discoverable_authentication(&b.credential) else {
            return refuse(StatusCode::UNAUTHORIZED, UNKNOWN);
        };
        let found = holders(&app, &site)?.into_iter().find_map(|(name, f)| {
            let k = f.passkeys.into_iter().find(|k| {
                k.site == site && f.id == Some(account) && k.key.cred_id().as_slice() == cred
            })?;
            Some((name, k))
        });
        let Some((name, kept)) = found else {
            return refuse(StatusCode::UNAUTHORIZED, UNKNOWN);
        };
        let good = checks.finish_discoverable_authentication_v2(&b.credential, state, &kept.key);
        let result = match good {
            Ok(r) => r,
            Err(e) => {
                eprintln!("halosd: a passkey of {name} was refused: {e}");
                return refuse(StatusCode::UNAUTHORIZED, "That passkey didn't work.");
            }
        };
        change(&app, &name, |f| {
            // Removed in this moment.
            let Some(k) = f.passkeys.iter_mut().find(|k| k.id == kept.id) else {
                return refuse(StatusCode::UNAUTHORIZED, UNKNOWN);
            };
            k.key.update_credential(&result);
            k.last_used = Some(now());
            Ok(())
        })?;
        auth::sign_in_as(&app, &name, false, Some(kept.id))
    })
    .await
}

// ---- Codes --------------------------------------------------------------------------------------

/// RFC 6238 with what every authenticator app knows: SHA-1, six digits, thirty seconds.
fn code_at(secret: &[u8], step: u64) -> String {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("any length works");
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let at = usize::from(h[19] & 15);
    let n = u32::from_be_bytes([h[at] & 127, h[at + 1], h[at + 2], h[at + 3]]);
    format!("{:06}", n % 1_000_000)
}

fn base32(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut out, mut have, mut bits) = (String::new(), 0u32, 0);
    for b in bytes {
        have = have << 8 | u32::from(*b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(LETTERS[(have >> bits & 31) as usize].into());
        }
    }
    if bits > 0 {
        out.push(LETTERS[(have << (5 - bits) & 31) as usize].into());
    }
    out
}

/// The step the code is for: this one, or its neighbours for a clock that is a little off.
fn step_of(secret: &str, code: &str, now: u64) -> Option<u64> {
    // A secret that is damaged takes no code: an empty one would take a code anybody can work out.
    let secret = unhex(secret).filter(|s| !s.is_empty())?;
    let this = now / STEP_S;
    (this.saturating_sub(1)..=this + 1).find(|s| same(&code_at(&secret, *s), code))
}

impl Totp {
    fn takes(&mut self, typed: &str, now: u64) -> bool {
        let typed: String = typed
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if let Some(step) = step_of(&self.secret, &typed, now)
            && step > self.last
        {
            self.last = step;
            return true;
        }
        let hash = sha(&typed);
        let before = self.recovery.len();
        self.recovery.retain(|r| !same(r, &hash));
        self.recovery.len() < before
    }
}

/// Wrong codes in a row by account, and when the last one was. Only who knows the password adds to
/// it, so nobody else can keep the owner out.
static WRONG: Mutex<BTreeMap<String, (u32, u64)>> = Mutex::new(BTreeMap::new());

pub fn code_is(app: &App, name: &str, code: &str) -> Answer<bool> {
    count_code(name, now())?;
    let right = change(app, name, |f| {
        // Turned off in this moment: then no code is wanted.
        Ok(f.totp.as_mut().is_none_or(|t| t.takes(code, now())))
    });
    let mut all = lock(&WRONG);
    match right {
        Ok(true) => {
            all.remove(name);
        }
        Ok(false) => {}
        // halOS couldn't look, so it doesn't count.
        Err(_) => {
            if let Some((wrong, _)) = all.get_mut(name) {
                *wrong = wrong.saturating_sub(1);
            }
        }
    }
    right
}

/// Counts a code as wrong before it is looked at, so that many at the same moment can't share one
/// try. A right one is taken off again.
fn count_code(name: &str, at: u64) -> Answer<()> {
    let mut all = lock(&WRONG);
    let (wrong, when) = all.get(name).copied().unwrap_or_default();
    let locked = wrong > 0 && wrong % WRONG_CODES == 0;
    let wait = WRONG_WAIT_S << (wrong / WRONG_CODES).saturating_sub(1).min(5);
    if locked && at < when + wait {
        return refuse(
            StatusCode::TOO_MANY_REQUESTS,
            format!(
                "Too many wrong codes. Wait {} minutes, then try again.",
                (when + wait - at).div_ceil(60)
            ),
        );
    }
    all.insert(name.into(), (wrong.saturating_add(1), at));
    Ok(())
}

pub async fn begin_totp(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(b): Body<Password>,
) -> Answer<Json<Value>> {
    confirm_password(&app, &me.name, b.password).await?;
    blocking(move || {
        let secret = random_hex(20)?;
        let text = base32(&unhex(&secret).unwrap_or_default());
        // Tells two machines apart in the app. A host name has no characters that need care here.
        let host = crate::machine::hostname();
        let address = format!(
            "otpauth://totp/halOS%20{host}:{}?secret={text}&issuer=halOS%20{host}",
            me.name
        );
        let picture = qrcode::QrCode::new(&address)
            .map_err(|e| anyhow::anyhow!("the QR code can't be drawn: {e}"))?
            .render::<qrcode::render::svg::Color>()
            .min_dimensions(200, 200)
            .build();
        let id = begin(&me.name, Started::Totp(secret))?;
        Ok(Json(
            json!({ "id": id, "secret": text, "address": address, "picture": picture, "time": now() }),
        ))
    })
    .await
}

#[derive(Deserialize)]
pub struct FirstCode {
    id: String,
    code: String,
}

pub async fn add_totp(
    State(app): State<Shared>,
    Someone(me): Someone,
    headers: HeaderMap,
    Body(b): Body<FirstCode>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let Started::Totp(secret) = started(&b.id, &me.name)? else {
            return refuse(StatusCode::CONFLICT, "Start again.");
        };
        let code: String = b.code.chars().filter(char::is_ascii_digit).collect();
        let Some(step) = step_of(&secret, &code, now()) else {
            // The same picture can be tried again.
            let id = begin(&me.name, Started::Totp(secret))?;
            return Ok(Json(json!({ "id": id, "wrong": true, "time": now() })));
        };
        let mut codes = Vec::new();
        for _ in 0..RECOVERY_CODES {
            codes.push(random_hex(5)?);
        }
        change(&app, &me.name, |f| {
            f.totp = Some(Totp {
                secret,
                last: step,
                recovery: codes.iter().map(|c| sha(c)).collect(),
            });
            Ok(())
        })?;
        app.change_web(|w| {
            w.forget_other_logins(&me.name, &headers);
            Ok(())
        })?;
        let shown: Vec<_> = codes
            .iter()
            .map(|c| format!("{}-{}", &c[..5], &c[5..]))
            .collect();
        Ok(Json(json!({ "recovery": shown })))
    })
    .await
}

pub async fn remove_totp(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(b): Body<Password>,
) -> Answer<Json<Value>> {
    confirm_password(&app, &me.name, b.password).await?;
    blocking(move || {
        change(&app, &me.name, |f| {
            f.totp = None;
            Ok(Json(json!({})))
        })
    })
    .await
}

/// For someone who lost their phone or key: an admin takes everything off the account, and its
/// password alone opens it again.
pub async fn remove_all(
    State(app): State<Shared>,
    _: Admin,
    Path(name): Path<String>,
) -> Answer<Json<Value>> {
    if name == ADMIN {
        return refuse(
            StatusCode::BAD_REQUEST,
            "Those of the main admin can only be removed by themselves or at the machine's display.",
        );
    }
    blocking(move || {
        change(&app, &name, |f| {
            *f = Factors::default();
            Ok(())
        })?;
        app.change_web(|w| {
            w.forget_logins(&name);
            Ok(Json(json!({})))
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use halos::system::hex;

    const SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn codes_are_those_of_the_standard() {
        // RFC 6238, appendix B, the last six digits.
        for (time, code) in [
            (59, "287082"),
            (1111111109, "081804"),
            (1234567890, "005924"),
            (20000000000, "353130"),
        ] {
            assert_eq!(code_at(SECRET, time / STEP_S), code);
        }
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32(SECRET), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    }

    #[test]
    fn a_damaged_secret_takes_no_code() {
        let now = 1234567890;
        // The code that an empty secret would give, which anybody can work out.
        let of_nothing = code_at(&[], now / STEP_S);
        for secret in ["", "zz", "abc"] {
            assert_eq!(step_of(secret, &of_nothing, now), None, "{secret}");
        }
        let right = code_at(SECRET, now / STEP_S);
        assert_eq!(step_of(&hex(SECRET), &right, now), Some(now / STEP_S));
    }

    #[test]
    fn a_code_works_once_and_not_for_long() {
        let now = 1234567890;
        let code = |at: u64| code_at(SECRET, at / STEP_S);
        let fresh = || Totp {
            secret: hex(SECRET),
            last: 0,
            recovery: vec![sha("0123456789")],
        };
        let mut t = fresh();
        assert!(t.takes(&code(now), now) && !t.takes(&code(now), now));
        assert!(
            !t.takes(&code(now - 30), now),
            "older than one that was used"
        );
        assert!(t.takes(&code(now + 30), now), "the next one still works");
        assert!(fresh().takes(&code(now - 30), now));
        assert!(!fresh().takes(&code(now - 90), now) && !fresh().takes(&code(now + 90), now));
        assert!(!fresh().takes("", now));
        let mut t = fresh();
        assert!(t.takes("01234-56789", now) && !t.takes("01234-56789", now));
    }

    #[test]
    fn one_address_cannot_push_out_the_sign_ins_of_others() {
        let mut asked: Asked<u32> = Asked(BTreeMap::new());
        let (owner, flood): (IpAddr, IpAddr) =
            ("10.0.0.2".parse().unwrap(), "10.0.0.3".parse().unwrap());
        asked.add("mine".into(), owner, true, 1, 100);
        for i in 0..MOST_STARTED * 2 {
            asked.add(format!("x{i}"), flood, true, 2, 101);
        }
        assert_eq!(asked.0.len(), 1 + MOST_ASKED_EACH);
        assert_eq!(asked.take("mine", 102), Some(1));
        assert_eq!(asked.take("mine", 102), None, "each works once");
        // Also from many addresses, those with several go first.
        asked.add("mine".into(), owner, true, 1, 103);
        for i in 0..MOST_STARTED * 2 {
            let from = IpAddr::from([10, 1, (i / 8 / 256) as u8, (i / 8) as u8]);
            asked.add(format!("y{i}"), from, true, 2, 104);
        }
        assert!(asked.0.len() <= MOST_STARTED);
        assert_eq!(asked.take("mine", 105), Some(1));
    }

    #[test]
    fn codes_asked_at_once_are_each_counted() {
        for _ in 0..WRONG_CODES {
            count_code("at once", 1000).unwrap();
        }
        assert!(count_code("at once", 1000).is_err());
        assert!(count_code("at once", 1000 + WRONG_WAIT_S).is_ok());
        // The next few wrong ones wait twice as long.
        let again = 1000 + WRONG_WAIT_S;
        for _ in 1..WRONG_CODES {
            count_code("at once", again).unwrap();
        }
        assert!(count_code("at once", again + WRONG_WAIT_S).is_err());
        assert!(count_code("at once", again + 2 * WRONG_WAIT_S).is_ok());
    }
}
