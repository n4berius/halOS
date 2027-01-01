//! The halOS apps for computers and phones.
//!
//! Somebody signed in on the web page asks for a code and types it into the app. The two run SPAKE2
//! with it, so that someone who listens or sits between them learns nothing they could try codes
//! against. That gives the app this machine's certificate, which it holds on to from then on, and a
//! token of its own. The apps have a port of their own, which is open only while there is a code or
//! an app, and which answers only the few things listed in `routes`. An app whose owner switched on
//! "manage halOS" for it also gets the web page there, with its owner's rights and no more.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use halos::system::{self, ADMIN, hex, random_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tower::ServiceExt as _;

use crate::app::{Answer, App, Fail, blocking, lock, now, refuse};
use crate::auth::{self, Caller, Role, Someone, sha};
use crate::pool::{code, tls};
use crate::serve::Most;
use crate::visitor::Visitor;
use crate::{Body, Shared, chats, gateway, https, making, projects};

pub const PORT: u16 = 8739;
/// What this side of halOS speaks. An app that needs more says that halOS needs an update.
const PROTOCOL: u32 = 1;
/// How long a code works.
const CODE_S: u64 = 600;
/// Runs one code allows, right or wrong. With six secret digits, guessing gets nowhere.
const TRIES: u32 = 5;
/// The digits of a code that say which one it is. The rest is secret.
const SLOT: usize = 2;
const SECRET: usize = 6;
/// Apps one person can have.
const MOST_APPS: usize = 20;
const OPEN: Most = Most { each: 32, all: 512 };

/// An app that was paired.
#[derive(Clone, Serialize, Deserialize)]
pub struct Paired {
    pub id: String,
    pub name: String,
    pub owner: String,
    /// Of the token.
    hash: String,
    pub created: u64,
    #[serde(default)]
    pub last_used: Option<u64>,
    /// Whether it can use the whole web page. Only switched on from a browser.
    #[serde(default)]
    pub manage: bool,
    /// For halos_admin: which password it was. A new one, also set at the display, ends it.
    #[serde(default)]
    password: String,
}

/// Marks a request as a paired app's. Only the apps' port can add it.
#[derive(Clone)]
pub struct FromApp {
    pub caller: Caller,
    /// The app's owner switched on "manage halOS" for it.
    pub manage: bool,
    id: String,
}

#[derive(Default)]
pub struct Apps {
    /// Codes that wait, by their first digits.
    codes: Mutex<BTreeMap<String, Code>>,
    /// Pairings between their two steps.
    runs: Mutex<BTreeMap<String, Run>>,
    /// Ends the listener when dropped.
    listening: Mutex<Option<watch::Sender<()>>>,
    /// The certificate's fingerprint, while listening.
    fingerprint: Mutex<String>,
    /// One change to the listener at a time. True once the first one was made.
    settling: tokio::sync::Mutex<bool>,
}

struct Code {
    owner: String,
    /// The app it pairs can use the web page.
    manage: bool,
    secret: String,
    until: u64,
    tries: u32,
}

struct Run {
    slot: String,
    /// Which code of that slot, so that a new one doesn't finish an old run.
    secret: String,
    key: Vec<u8>,
}

// ---- Codes and pairing --------------------------------------------------------------------------

fn digits(n: usize) -> Result<String> {
    let max = 10u64.pow(n as u32);
    // Far more random bits than digits, so that no code is likelier than another.
    let r = u64::from_str_radix(&random_hex(8)?[..16], 16)?;
    Ok(format!("{:0n$}", r % max))
}

/// A new code for this person. It replaces the one they had.
fn new_code(app: &App, owner: &str, manage: bool) -> Answer<String> {
    let mut codes = lock(&app.apps.codes);
    codes.retain(|_, c| c.until > now() && c.owner != owner);
    if codes.len() >= 10usize.pow(SLOT as u32) / 2 {
        return refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many codes wait to be used. Try again in a few minutes.",
        );
    }
    let slot = loop {
        let slot = digits(SLOT)?;
        if !codes.contains_key(&slot) {
            break slot;
        }
    };
    let secret = digits(SECRET)?;
    let shown = format!("{slot}{secret}");
    codes.insert(
        slot,
        Code {
            owner: owner.into(),
            manage,
            secret,
            until: now() + CODE_S,
            tries: 0,
        },
    );
    Ok(shown)
}

const NO_CODE: &str =
    "That code doesn't work any more, or was typed wrong. Get a new one in halOS.";

#[derive(Deserialize)]
pub struct Start {
    /// The first digits of the code.
    slot: String,
    message: String,
}

fn names() -> (Identity, Identity) {
    (Identity::new(b"halos app"), Identity::new(b"halos server"))
}

/// The first step: the app's half of the key exchange for this machine's.
fn start_run(app: &App, b: &Start) -> Answer<Value> {
    let theirs = code::unhex(&b.message);
    let mut codes = lock(&app.apps.codes);
    codes.retain(|_, c| c.until > now() && c.tries < TRIES);
    let (Some(theirs), Some(c)) = (theirs, codes.get_mut(&b.slot)) else {
        return refuse(StatusCode::FORBIDDEN, NO_CODE);
    };
    c.tries += 1;
    let (a, server) = names();
    let (state, mine) =
        Spake2::<Ed25519Group>::start_b(&Password::new(c.secret.as_bytes()), &a, &server);
    let Ok(key) = state.finish(&theirs) else {
        return refuse(StatusCode::FORBIDDEN, NO_CODE);
    };
    let id = random_hex(16)?;
    let mut runs = lock(&app.apps.runs);
    runs.retain(|_, r| codes.contains_key(&r.slot));
    // A code allows only so many tries, so these stay few.
    runs.insert(
        id.clone(),
        Run {
            slot: b.slot.clone(),
            secret: codes[&b.slot].secret.clone(),
            key,
        },
    );
    Ok(json!({ "run": id, "message": hex(&mine), "protocol": PROTOCOL }))
}

#[derive(Deserialize)]
pub struct Finish {
    run: String,
    proof: String,
    /// What to call the app in the list: the computer's or phone's name.
    name: String,
}

/// The second step: the app shows that it had the right code and saw this certificate.
fn finish_run(app: &App, b: &Finish) -> Answer<Value> {
    let fingerprint = lock(&app.apps.fingerprint).clone();
    let Some(run) = lock(&app.apps.runs).remove(&b.run) else {
        return refuse(StatusCode::FORBIDDEN, NO_CODE);
    };
    let want = code::proof(&run.key, "app", &fingerprint, "");
    if !auth::same(&want, &b.proof) {
        return refuse(StatusCode::FORBIDDEN, NO_CODE);
    }
    // Taken before anything else, so that one code pairs one app.
    let taken = {
        let mut codes = lock(&app.apps.codes);
        match codes.get(&run.slot) {
            Some(c) if c.secret == run.secret && c.until > now() => {
                codes.remove(&run.slot).map(|c| (c.owner, c.manage))
            }
            _ => None,
        }
    };
    let Some((owner, manage)) = taken else {
        return refuse(StatusCode::FORBIDDEN, NO_CODE);
    };
    let (token, role) = add(app, &owner, &b.name, manage)?;
    Ok(json!({
        "proof": code::proof(&run.key, "server", &fingerprint, ""),
        "token": token,
        "user": { "name": owner, "role": role },
        "hostname": crate::machine::hostname(),
    }))
}

fn tidy_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
    match name.trim() {
        "" => "An app".into(),
        n => n.into(),
    }
}

/// Writes down a new app. The token is returned once and only its hash kept.
fn add(app: &App, owner: &str, name: &str, manage: bool) -> Answer<(String, Role)> {
    let token = format!("halapp_{}", random_hex(32)?);
    let password = if owner == ADMIN {
        auth::admin_password(app)?
    } else {
        String::new()
    };
    let paired = Paired {
        id: random_hex(8)?,
        name: tidy_name(name),
        owner: owner.into(),
        hash: sha(&token),
        created: now(),
        last_used: None,
        manage,
        password,
    };
    let role = app.change_web(|w| {
        let Some(role) = w.role(owner) else {
            return refuse(StatusCode::FORBIDDEN, NO_CODE);
        };
        if w.apps.iter().filter(|a| a.owner == owner).count() >= MOST_APPS {
            return refuse(
                StatusCode::CONFLICT,
                "You have too many paired apps. Remove one in halOS first.",
            );
        }
        w.apps.push(paired);
        Ok(role)
    })?;
    Ok((token, role))
}

/// Whose token that is.
fn whose(app: &App, token: &str) -> Answer<Option<FromApp>> {
    let hash = sha(token);
    let found = app.web(|w| {
        let a = w.apps.iter().find(|a| auth::same(&a.hash, &hash))?;
        let caller = Caller {
            name: a.owner.clone(),
            role: w.role(&a.owner)?,
            key: None,
            kind: "user".into(),
            scope: "all".into(),
        };
        Some((caller, a.clone()))
    })?;
    let Some((caller, a)) = found else {
        return Ok(None);
    };
    if a.owner == ADMIN && auth::admin_password(app)? != a.password {
        return Ok(None);
    }
    // Refused, and not as unknown: the app keeps its pairing for when Nexus is gone.
    auth::may_sign_in(app, &a.owner)?;
    if a.last_used.is_none_or(|t| t + 600 < now()) {
        app.change_web(|w| {
            if let Some(kept) = w.apps.iter_mut().find(|k| k.id == a.id) {
                kept.last_used = Some(now());
            }
            Ok(())
        })?;
    }
    Ok(Some(FromApp {
        caller,
        manage: a.manage,
        id: a.id,
    }))
}

// ---- The web page -------------------------------------------------------------------------------

fn shown(a: &Paired) -> Value {
    json!({
        "id": a.id,
        "name": a.name,
        "owner": a.owner,
        "created": a.created,
        "last_used": a.last_used,
        "manage": a.manage,
    })
}

/// One's own apps, and for an admin everybody's.
pub async fn list(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        let all = app.web(|w| {
            let mine = w
                .apps
                .iter()
                .filter(|a| me.role == Role::Admin || a.owner == me.name);
            mine.map(shown).collect::<Vec<_>>()
        })?;
        Ok(Json(json!(all)))
    })
    .await
}

#[derive(Deserialize)]
pub struct Ask {
    /// The address the web page was opened at. None: the machine's name in the local network.
    host: Option<String>,
    /// The app can use the whole web page.
    #[serde(default)]
    manage: bool,
}

/// What a phone reads from the screen.
fn link(host: &str, code: &str) -> String {
    format!("halos://pair?host={host}&code={code}")
}

/// A host name or address, as it goes into a link.
fn plain_host(host: &str) -> bool {
    let fits = |c: char| c.is_ascii_alphanumeric() || "-_.:[]".contains(c);
    !host.is_empty() && host.len() <= 253 && host.chars().all(fits)
}

/// So that one app that fell into the wrong hands can't make more, or give itself more.
const FROM_A_BROWSER: &str = "Do this on halOS's web page in a browser, not in an app.";

/// A new code to type into an app.
pub async fn code(
    State(app): State<Shared>,
    Someone(me): Someone,
    from: Option<Extension<FromApp>>,
    Body(b): Body<Ask>,
) -> Answer<Json<Value>> {
    if from.is_some() {
        return refuse(StatusCode::FORBIDDEN, FROM_A_BROWSER);
    }
    let (kept, owner, manage) = (app.clone(), me.name.clone(), b.manage);
    let code = blocking(move || {
        if auth::no_password(&kept)? {
            return refuse(
                StatusCode::CONFLICT,
                "Choose a password for halOS first. Then apps can be paired.",
            );
        }
        new_code(&kept, &owner, manage)
    })
    .await?;
    settle(&app).await;
    if lock(&app.apps.listening).is_none() {
        return refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "halOS can't listen for apps. System > Logs says why.",
        );
    }
    let host = b
        .host
        .filter(|h| plain_host(h))
        .unwrap_or_else(|| format!("{}.local", crate::machine::hostname()));
    let picture = qrcode::QrCode::new(link(&host, &code))
        .map_err(|e| anyhow::anyhow!("can't draw the code: {e}"))?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(200, 200)
        .build();
    Ok(Json(json!({
        "code": code,
        "seconds": CODE_S,
        "port": PORT,
        "host": host,
        "picture": picture,
    })))
}

#[derive(Deserialize)]
pub struct Change {
    manage: bool,
}

/// Switches "manage halOS" for an app: off by anybody who may remove it, on only by its owner in a
/// browser.
pub async fn change(
    State(app): State<Shared>,
    Someone(me): Someone,
    from: Option<Extension<FromApp>>,
    Path(id): Path<String>,
    Body(b): Body<Change>,
) -> Answer<Json<Value>> {
    if b.manage && from.is_some() {
        return refuse(StatusCode::FORBIDDEN, FROM_A_BROWSER);
    }
    blocking(move || {
        app.change_web(|w| {
            let found = w.apps.iter_mut().find(|a| {
                a.id == id && (a.owner == me.name || (!b.manage && me.role == Role::Admin))
            });
            let Some(a) = found else {
                return refuse(StatusCode::NOT_FOUND, "There is no such app.");
            };
            a.manage = b.manage;
            Ok(Json(json!({})))
        })
    })
    .await
}

pub async fn remove(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    let kept = app.clone();
    blocking(move || {
        kept.change_web(|w| {
            let before = w.apps.len();
            w.apps
                .retain(|a| a.id != id || (me.role != Role::Admin && a.owner != me.name));
            if w.apps.len() == before {
                return refuse(StatusCode::NOT_FOUND, "There is no such app.");
            }
            Ok(())
        })
    })
    .await?;
    settle(&app).await;
    Ok(Json(json!({})))
}

// ---- The apps' port -----------------------------------------------------------------------------

async fn pair_start(State(app): State<Shared>, Body(b): Body<Start>) -> Answer<Json<Value>> {
    blocking(move || start_run(&app, &b).map(Json)).await
}

async fn pair_finish(State(app): State<Shared>, Body(b): Body<Finish>) -> Answer<Json<Value>> {
    blocking(move || finish_run(&app, &b).map(Json)).await
}

/// Who the app is signed in as, and what it talks to.
async fn me(
    State(app): State<Shared>,
    Someone(me): Someone,
    from: Option<Extension<FromApp>>,
) -> Json<Value> {
    Json(json!({
        "manage": from.is_some_and(|f| f.manage),
        "user": { "name": me.name, "role": me.role },
        "version": halos::version(),
        "hostname": crate::machine::hostname(),
        "protocol": PROTOCOL,
        // The model that answers, if it runs. An app can't see more of the engines than that.
        "model": crate::engines::chosen(&app).map(|m| m.name),
    }))
}

/// halOS's alerts, for an app to show as notifications: the list the web page has, for an admin's
/// app that may manage halOS. An app that only chats hears nothing about the machine.
async fn alerts(
    State(app): State<Shared>,
    Someone(me): Someone,
    from: Option<Extension<FromApp>>,
) -> Answer<Json<Value>> {
    let manage = from.is_some_and(|f| f.manage);
    blocking(move || {
        let alerts = if manage && me.role == Role::Admin {
            crate::machine::alerts(&app)
        } else {
            vec![]
        };
        Ok(Json(json!({ "alerts": alerts })))
    })
    .await
}

/// The app signs out.
async fn forget_self(State(app): State<Shared>, req: Request) -> Answer<Json<Value>> {
    let Some(from) = req.extensions().get::<FromApp>() else {
        return refuse(StatusCode::UNAUTHORIZED, "Pair the app first.");
    };
    let id = from.id.clone();
    blocking(move || {
        app.change_web(|w| {
            w.apps.retain(|a| a.id != id);
            Ok(Json(json!({})))
        })
    })
    .await
}

/// The app that sent this, going by its token.
async fn sender(app: &Shared, headers: &HeaderMap) -> Answer<Option<FromApp>> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_owned);
    let kept = app.clone();
    match token {
        Some(t) => blocking(move || whose(&kept, &t)).await,
        None => Ok(None),
    }
}

/// What makes, changes or shows a way into halOS takes a browser, so that an app that fell into the
/// wrong hands can't make itself one that lasts.
fn a_way_in(method: &Method, path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/") else {
        return false;
    };
    match rest.split('/').next().unwrap_or_default() {
        "setup" | "login" | "unlock" | "invite" => true,
        // Passwords and passkeys, people and their keys, SSH, the recovery key, backups with all
        // of these in them, who halOS believes about a visitor, machines that may command this
        // one, and putting halOS on a drive. Looking is fine; changing is not.
        "me" | "users" | "invites" | "keys" | "ssh" | "recovery-key" | "backup" | "proxy"
        | "pool" | "live" => !method.is_safe(),
        _ => false,
    }
}

/// Sends everything a managing app asks for, except what is only the apps' own, to the web page.
async fn to_the_page(
    State((app, page)): State<(Shared, Router)>,
    mut req: Request,
    next: Next,
) -> Answer<Response> {
    if !req.uri().path().starts_with("/app/")
        && let Some(from) = sender(&app, &req.headers().clone()).await?
        && from.manage
    {
        if a_way_in(req.method(), req.uri().path()) {
            return refuse(StatusCode::FORBIDDEN, FROM_A_BROWSER);
        }
        req.extensions_mut().insert(from);
        // The web page's guard against other sites is for a browser's sign-in, which goes along by
        // itself. An app's token never does, so what the app changes itself gets through too.
        req.headers_mut()
            .insert(crate::OWN_PAGE, HeaderValue::from_static("1"));
        return Ok(page.oneshot(req).await.into_response());
    }
    Ok(next.run(req).await)
}

async fn known_app(State(app): State<Shared>, mut req: Request, next: Next) -> Answer<Response> {
    let Some(from) = sender(&app, &req.headers().clone()).await? else {
        return Err(Fail(
            StatusCode::UNAUTHORIZED,
            "This app isn't paired with halOS any more. Pair it again.".into(),
        ));
    };
    req.extensions_mut().insert(from);
    Ok(next.run(req).await)
}

async fn not_kept(req: Request, next: Next) -> Response {
    let mut r = next.run(req).await;
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Everything an app may ask. It can't change the machine, its users or its keys.
fn routes(app: Shared) -> Router {
    let signed_in = Router::new()
        .route("/app/me", get(me))
        .route("/app/self", delete(forget_self))
        .route("/app/alerts", get(alerts))
        .route("/api/chats", get(chats::all))
        .route(
            "/api/chats/{id}",
            get(chats::get)
                .put(chats::put)
                .delete(chats::remove)
                .layer(DefaultBodyLimit::max(chats::LARGEST)),
        )
        // An answer goes on while the app is away, and it asks for it again. See api/making.rs.
        .route("/api/making", get(making::get))
        .route("/api/making/{id}", get(making::read).delete(making::remove))
        .route("/api/projects", get(projects::all))
        .route(
            "/api/projects/{id}",
            get(projects::get)
                .put(projects::put)
                .delete(projects::remove)
                .layer(DefaultBodyLimit::max(projects::LARGEST)),
        )
        .route("/v1/models", get(gateway::pass))
        .route(
            "/v1/chat/completions",
            post(gateway::pass).layer(DefaultBodyLimit::disable()),
        )
        .layer(middleware::from_fn_with_state(app.clone(), known_app));
    let own = Router::new()
        .route("/app/pair/start", post(pair_start))
        .route("/app/pair/finish", post(pair_finish))
        .merge(signed_in)
        .with_state(app.clone());
    // Around the apps' routes and not on them: a request that goes on to the web page must not
    // have been matched to a route here, or the page reads its address's parts twice.
    Router::new()
        .fallback_service(own)
        .layer(middleware::from_fn_with_state(
            (app.clone(), crate::routes(app.clone())),
            to_the_page,
        ))
        .layer(middleware::from_fn(not_kept))
}

/// This machine's certificate for apps, made once. A new one means pairing again.
fn identity(app: &App) -> Result<tls::Identity> {
    let file = app.env.secure.join("apps-identity.json");
    match std::fs::read(&file) {
        Ok(t) => Ok(serde_json::from_slice(&t)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let made = tls::Identity::new()?;
            system::write_file(&file, &serde_json::to_vec(&made)?, 0o600)?;
            Ok(made)
        }
        Err(e) => Err(e.into()),
    }
}

async fn listen(app: Shared, stopped: watch::Receiver<()>) -> Result<()> {
    let me = identity(&app)?;
    *lock(&app.apps.fingerprint) = me.fingerprint();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls::open(&me)?));
    let l: TcpListener = crate::listen("HALOS_LISTEN_APPS", PORT).await?;
    let pages = routes(app);
    let listener = https::accepting(l, acceptor, OPEN, |_| false)?;
    tokio::spawn(async move {
        let mut stopped = stopped;
        let serving = crate::serve::serve(
            listener,
            pages,
            |c: &https::Secured, from| Visitor::new(from, c.get_ref().0.local_addr()),
            |_| false,
        );
        tokio::select! {
            _ = serving => {}
            _ = stopped.changed() => {}
        }
    });
    Ok(())
}

/// Opens or closes the apps' port: it is open while there is an app or a code.
pub async fn settle(app: &Shared) {
    let mut settled = app.apps.settling.lock().await;
    let first = !std::mem::replace(&mut *settled, true);
    let kept = app.clone();
    let want = blocking(move || {
        let waiting = {
            let mut codes = lock(&kept.apps.codes);
            codes.retain(|_, c| c.until > now());
            !codes.is_empty()
        };
        // While locked, nobody knows whose token is whose.
        Ok(waiting || kept.web(|w| !w.apps.is_empty()).unwrap_or(false))
    })
    .await
    .unwrap_or(false);
    if want == lock(&app.apps.listening).is_some() {
        // A crash or a power cut can leave the port open in the firewall.
        if first && !want {
            crate::app::firewall(app, PORT, false);
        }
        return;
    }
    if !want {
        *lock(&app.apps.listening) = None;
        crate::app::firewall(app, PORT, false);
        return;
    }
    let (stop, stopped) = watch::channel(());
    match listen(app.clone(), stopped).await {
        Ok(()) => {
            *lock(&app.apps.listening) = Some(stop);
            crate::app::firewall(app, PORT, true);
        }
        Err(e) => eprintln!("halosd: can't listen for apps: {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What an app does, without the connection.
    fn pair(app: &App, typed: &str, saw: &str) -> Answer<Value> {
        let (a, b) = names();
        let (state, mine) =
            Spake2::<Ed25519Group>::start_a(&Password::new(&typed.as_bytes()[SLOT..]), &a, &b);
        let started = start_run(
            app,
            &Start {
                slot: typed[..SLOT].into(),
                message: hex(&mine),
            },
        )?;
        let theirs = code::unhex(started["message"].as_str().unwrap()).unwrap();
        let key = state.finish(&theirs).unwrap();
        finish_run(
            app,
            &Finish {
                run: started["run"].as_str().unwrap().into(),
                proof: code::proof(&key, "app", saw, ""),
                name: "A test".into(),
            },
        )
    }

    fn ready(name: &str) -> Shared {
        let app = crate::idle::test_app(name);
        *lock(&app.apps.fingerprint) = "cert".into();
        app.change_web(|w| {
            w.users.insert("sam".into(), auth::test_user());
            Ok(())
        })
        .unwrap();
        app
    }

    fn wrong(code: &str) -> String {
        let last = code.chars().last().unwrap().to_digit(10).unwrap();
        format!("{}{}", &code[..code.len() - 1], (last + 1) % 10)
    }

    #[test]
    fn the_right_code_pairs_one_app() {
        let app = ready("apps-pair");
        let code = new_code(&app, "sam", false).unwrap();
        assert_eq!(code.len(), SLOT + SECRET);
        let paired = pair(&app, &code, "cert").unwrap();
        assert_eq!(paired["user"]["name"], "sam");
        let token = paired["token"].as_str().unwrap();
        let from = whose(&app, token).unwrap().unwrap();
        assert_eq!(from.caller.name, "sam");
        assert!(from.caller.role == Role::User && from.caller.key.is_none());
        assert!(whose(&app, "halapp_00").unwrap().is_none());
        assert!(pair(&app, &code, "cert").is_err());
    }

    #[test]
    fn while_nexus_manages_only_halos_admin_gets_in() {
        let app = ready("apps-nexus");
        app.change_web(|w| {
            w.admin = Some(auth::test_user().password);
            Ok(())
        })
        .unwrap();
        let pair_one = |who: &str| {
            let code = new_code(&app, who, false).unwrap();
            let paired = pair(&app, &code, "cert").unwrap();
            paired["token"].as_str().unwrap().to_owned()
        };
        let (sam, admin) = (pair_one("sam"), pair_one(ADMIN));
        let mut headers = HeaderMap::new();
        headers.insert("x-api-key", HeaderValue::from_static("hal_any"));
        crate::pool::test_nexus(&app, true);
        assert!(whose(&app, &sam).is_err_and(|f| f.0 == StatusCode::FORBIDDEN));
        assert!(whose(&app, &admin).unwrap().is_some());
        assert!(auth::sign_in_as(&app, "sam", false, None).is_err());
        assert!(auth::sign_in_as(&app, ADMIN, false, None).is_ok());
        assert!(auth::api_caller(&app, &headers).is_err_and(|f| f.0 == StatusCode::FORBIDDEN));
        crate::pool::test_nexus(&app, false);
        assert!(whose(&app, &sam).unwrap().is_some());
        assert!(auth::sign_in_as(&app, "sam", false, None).is_ok());
    }

    #[test]
    fn a_wrong_code_or_another_certificate_pairs_nothing() {
        let app = ready("apps-wrong");
        let code = new_code(&app, "sam", false).unwrap();
        assert!(pair(&app, &wrong(&code), "cert").is_err());
        // Somebody between the two shows the app a certificate of their own.
        assert!(pair(&app, &code, "another").is_err());
        assert_eq!(app.web(|w| w.apps.len()).unwrap(), 0);
        assert!(pair(&app, &code, "cert").is_ok());
    }

    #[test]
    fn a_code_allows_only_a_few_tries() {
        let app = ready("apps-tries");
        let code = new_code(&app, "sam", false).unwrap();
        for _ in 0..TRIES {
            assert!(pair(&app, &wrong(&code), "cert").is_err());
        }
        assert!(pair(&app, &code, "cert").is_err());
    }

    async fn status(routes: Router, method: &str, path: &str, token: &str) -> StatusCode {
        let mut request = asked(method, path, token);
        request
            .headers_mut()
            .insert(crate::OWN_PAGE, "1".parse().unwrap());
        routes.oneshot(request).await.unwrap().status()
    }

    /// A request as an app makes it: with its token, and not as the web page.
    fn asked(method: &str, path: &str, token: &str) -> Request {
        let from = std::net::SocketAddr::from(([127, 0, 0, 1], 50000));
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "halos.local")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .extension(axum::extract::ConnectInfo(Visitor::new(from, Ok(from))))
            .body(axum::body::Body::from("{}"))
            .unwrap()
    }

    /// An app's token opens the apps' port and nothing else, and that port only what is listed.
    #[tokio::test]
    async fn a_token_works_only_on_the_apps_port_and_only_for_the_list() {
        let app = ready("apps-edges");
        let code = new_code(&app, "sam", false).unwrap();
        let token = pair(&app, &code, "cert").unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();
        let main = crate::routes(app.clone());
        for (method, path) in [("GET", "/api/chats"), ("POST", "/v1/chat/completions")] {
            let got = status(main.clone(), method, path, &token).await;
            assert_eq!(got, StatusCode::UNAUTHORIZED, "{path}");
        }
        let apps = routes(app.clone());
        let ok = status(apps.clone(), "GET", "/api/chats", &token).await;
        assert_eq!(ok, StatusCode::OK);
        for (method, path) in [
            ("GET", "/api/users"),
            ("GET", "/api/keys"),
            ("GET", "/api/apps"),
            ("POST", "/v1/embeddings"),
            ("GET", "/"),
        ] {
            let got = status(apps.clone(), method, path, &token).await;
            assert_eq!(got, StatusCode::NOT_FOUND, "{path}");
        }
    }

    fn token(app: &App, owner: &str, manage: bool) -> String {
        let code = new_code(app, owner, manage).unwrap();
        pair(app, &code, "cert").unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// A managing app gets the web page with its owner's rights, and can't pair more apps.
    #[tokio::test]
    async fn a_managing_app_has_its_owners_rights() {
        let app = ready("apps-manage");
        app.change_web(|w| {
            w.admin = Some(auth::test_user().password);
            Ok(())
        })
        .unwrap();
        let admin = token(&app, ADMIN, true);
        let chats_only = token(&app, ADMIN, false);
        let sam = token(&app, "sam", true);
        let apps = routes(app.clone());
        for (method, path, token, want) in [
            ("GET", "/api/users", &admin, StatusCode::OK),
            ("GET", "/api/users", &chats_only, StatusCode::NOT_FOUND),
            ("GET", "/api/users", &sam, StatusCode::FORBIDDEN),
            ("GET", "/api/session", &sam, StatusCode::OK),
            ("POST", "/api/apps/code", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/logout", &admin, StatusCode::FORBIDDEN),
            // What would be a way back in.
            ("POST", "/api/me/password", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/me/passkeys", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/me/totp", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/users", &admin, StatusCode::FORBIDDEN),
            ("PUT", "/api/users/sam", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/invites", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/invite/accept", &admin, StatusCode::FORBIDDEN),
            (
                "DELETE",
                "/api/users/sam/factors",
                &admin,
                StatusCode::FORBIDDEN,
            ),
            ("POST", "/api/keys", &admin, StatusCode::FORBIDDEN),
            ("PUT", "/api/keys/x", &admin, StatusCode::FORBIDDEN),
            ("PUT", "/api/ssh", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/recovery-key", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/backup", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/backup/restore", &admin, StatusCode::FORBIDDEN),
            ("PUT", "/api/proxy", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/pool/join", &admin, StatusCode::FORBIDDEN),
            ("POST", "/api/setup", &admin, StatusCode::FORBIDDEN),
            ("GET", "/api/keys", &admin, StatusCode::OK),
        ] {
            let got = status(apps.clone(), method, path, token).await;
            assert_eq!(got, want, "{method} {path}");
        }
        // The app's own chats, managing or not, without saying that it is the web page.
        let chat = format!("/api/chats/{}", "0".repeat(32));
        for token in [&admin, &chats_only, &sam] {
            for (method, want) in [("GET", StatusCode::NOT_FOUND), ("DELETE", StatusCode::OK)] {
                let got = apps.clone().oneshot(asked(method, &chat, token)).await;
                assert_eq!(got.unwrap().status(), want, "{method}");
            }
        }
        // The token is still worth nothing on the web page's own port.
        let got = status(crate::routes(app), "GET", "/api/users", &admin).await;
        assert_eq!(got, StatusCode::UNAUTHORIZED);
    }

    /// An app that names its request finds the answer again after a lost connection, whether or not
    /// it may manage halOS. Here there is no engine, so the answer says that.
    #[tokio::test]
    async fn an_apps_answer_waits_for_it() {
        let app = ready("apps-making");
        app.change_web(|w| {
            w.admin = Some(auth::test_user().password);
            Ok(())
        })
        .unwrap();
        let other = token(&app, ADMIN, false);
        let sam = token(&app, "sam", false);
        let apps = routes(app.clone());
        for (manage, id) in [(false, "one"), (true, "two")] {
            let token = token(&app, "sam", manage);
            let mut request = asked("POST", "/v1/chat/completions", &token);
            for (name, value) in [("x-halos-page", "chat"), ("x-halos-ref", id)] {
                request.headers_mut().insert(name, value.parse().unwrap());
            }
            apps.clone().oneshot(request).await.unwrap();
            let path = format!("/api/making/{id}");
            let again = status(apps.clone(), "GET", &path, &sam).await;
            // Without an engine it is what said so, and not "halOS doesn't have that".
            assert_eq!(again, StatusCode::SERVICE_UNAVAILABLE, "{manage}");
            // Someone else doesn't find it.
            let got = status(apps.clone(), "GET", &path, &other).await;
            assert_eq!(got, StatusCode::NOT_FOUND);
            assert_eq!(
                status(apps.clone(), "DELETE", &path, &sam).await,
                StatusCode::OK
            );
            let gone = status(apps.clone(), "GET", &path, &sam).await;
            assert_eq!(gone, StatusCode::NOT_FOUND);
        }
    }

    /// What is wrong with the machine is for its admins, and only on an app that may manage.
    #[tokio::test]
    async fn only_an_admins_managing_app_hears_of_alerts() {
        let app = ready("apps-alerts");
        let ask = |role, manage| {
            let caller = Caller {
                name: "sam".into(),
                role,
                key: None,
                kind: String::new(),
                scope: String::new(),
            };
            let from = Extension(FromApp {
                caller: caller.clone(),
                id: "a".into(),
                manage,
            });
            let asked = alerts(State(app.clone()), Someone(caller), Some(from));
            async move { asked.await.unwrap().0 }
        };
        // A new machine has no recovery key yet.
        let admin = ask(Role::Admin, true).await;
        let listed = admin["alerts"].as_array().unwrap();
        assert!(listed.iter().any(|a| a["id"] == "recovery-key"), "{admin}");
        let nothing = json!({ "alerts": [] });
        assert_eq!(ask(Role::Admin, false).await, nothing);
        assert_eq!(ask(Role::User, true).await, nothing);
    }

    #[test]
    fn signing_out_everywhere_ends_the_apps() {
        let app = ready("apps-end");
        let code = new_code(&app, "sam", false).unwrap();
        let token = pair(&app, &code, "cert").unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();
        app.change_web(|w| {
            w.forget_logins("sam");
            Ok(())
        })
        .unwrap();
        assert!(whose(&app, &token).unwrap().is_none());
    }

    /// Projects are each person's own, and a chat stays in its project when a page that knows of
    /// none saves it again.
    #[tokio::test]
    async fn an_app_keeps_projects_and_their_chats() {
        let app = ready("apps-projects");
        app.change_web(|w| {
            w.users.insert("kim".into(), auth::test_user());
            Ok(())
        })
        .unwrap();
        let (sam, kim) = (token(&app, "sam", false), token(&app, "kim", false));
        let apps = routes(app.clone());
        let id = "1".repeat(32);
        let chat = "2".repeat(32);
        let ask = |method: &str, path: String, who: &str, body: Value| {
            let from = std::net::SocketAddr::from(([127, 0, 0, 1], 50000));
            let r = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, "halos.local")
                .header(header::AUTHORIZATION, format!("Bearer {who}"))
                .header(header::CONTENT_TYPE, "application/json")
                .extension(axum::extract::ConnectInfo(Visitor::new(from, Ok(from))))
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            let apps = apps.clone();
            async move {
                let r = apps.oneshot(r).await.unwrap();
                let status = r.status();
                let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
                (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
            }
        };
        let project = format!("/api/projects/{id}");
        let new = json!({ "name": " Notes ", "instructions": "Be brief.",
            "files": [{ "name": "a.md", "text": "hello" }], "owner": "sam" });
        let (status, _) = ask("PUT", project.clone(), &sam, new.clone()).await;
        assert_eq!(status, StatusCode::OK);
        let (_, got) = ask("GET", project.clone(), &sam, json!({})).await;
        assert_eq!(got["name"], "Notes");
        assert_eq!(got["files"][0]["text"], "hello");
        assert!(got.get("owner").is_none());
        // Someone else sees none of it, and can't save it over as theirs by mistake.
        let (_, theirs) = ask("GET", "/api/projects".into(), &kim, json!({})).await;
        assert_eq!(theirs, json!([]));
        let (status, _) = ask("GET", project.clone(), &kim, json!({})).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = ask("PUT", project.clone(), &kim, new).await;
        assert_eq!(status, StatusCode::CONFLICT);

        let saved = format!("/api/chats/{chat}");
        let listed = || ask("GET", "/api/chats".into(), &sam, json!({}));
        for (body, belongs) in [
            (
                json!({ "title": "t", "messages": [], "project": id }),
                json!(id),
            ),
            (json!({ "title": "t", "messages": [] }), json!(id)),
            (
                json!({ "title": "t", "messages": [], "project": "" }),
                Value::Null,
            ),
        ] {
            let (status, _) = ask("PUT", saved.clone(), &sam, body).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(listed().await.1[0]["project"], belongs);
        }
        let (status, _) = ask("DELETE", project.clone(), &sam, json!({})).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = ask("GET", project, &sam, json!({})).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
