//! What a worker answers on the link: pairing while it shows a code, and after that only its lead.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::extract::connect_info::ConnectInfo;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{any, delete, get, post, put};
use axum::{Json, Router};
use halos::system::hex;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::server::TlsStream;
use tower::ServiceExt as _;

use super::{
    Asker, Lead, NAME_HEADER, PROTOCOL, Status, TRIES, change, code, forget_lead, kept, lock,
    tidy_name, tls,
};
use crate::app::{Answer, App, Fail, blocking, refuse};
use crate::serve::{Most, Open};
use crate::{Body, Shared};

/// Marks a request as the lead's. Only this listener can add it.
#[derive(Clone, Copy)]
pub struct FromLead;

#[derive(Clone)]
struct Peer {
    cert: Option<String>,
    address: IpAddr,
}

/// Connections open at once, so that nobody can use up what the rest of halOS needs, and so that
/// one machine can't keep the lead out.
const OPEN: Most = Most { each: 16, all: 128 };

/// How long a connection may take to say what it asks for, also between two requests. Longer
/// than a lead keeps a connection that has nothing to do.
const ASKS_WITHIN: Duration = Duration::from_secs(150);
/// What pairing sends is a few names and numbers.
const PAIR_LARGEST: usize = 16 << 10;

pub async fn listen(app: Shared, stopped: watch::Receiver<()>) -> Result<()> {
    let me = kept(&app).identity.context("no certificate")?;
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls::server(&me)?));
    let l = crate::listen("HALOS_LISTEN_LINK", super::PORT).await?;
    let routes = routes(app.clone());
    tokio::spawn(accept(app, l, acceptor, routes, stopped));
    Ok(())
}

/// Answers one connection. HTTP/1 only, and one that doesn't ask in time is closed.
async fn answer(
    io: TlsStream<TcpStream>,
    from: SocketAddr,
    routes: Router,
    mut stopped: watch::Receiver<()>,
) {
    let shown = io.get_ref().1.peer_certificates();
    let peer = ConnectInfo(Peer {
        cert: shown.and_then(|c| c.first()).map(|c| tls::fingerprint(c)),
        address: from.ip().to_canonical(),
    });
    let service = tower::service_fn(move |mut r: hyper::Request<Incoming>| {
        r.extensions_mut().insert(peer.clone());
        routes.clone().oneshot(r.map(axum::body::Body::new))
    });
    let serving = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(ASKS_WITHIN)
        .serve_connection(TokioIo::new(io), TowerToHyperService::new(service))
        .with_upgrades();
    let mut serving = std::pin::pin!(serving);
    // An error is the other side going away, or not asking in time.
    tokio::select! {
        _ = serving.as_mut() => {}
        // Connections that are open end with their requests.
        _ = stopped.changed() => {
            serving.as_mut().graceful_shutdown();
            let _ = serving.await;
        }
    }
}

/// Once it has a lead, a machine that shows no code talks to nobody else.
fn wanted(app: &App, c: &TlsStream<TcpStream>) -> bool {
    if lock(&app.pool.join).is_some() {
        return true;
    }
    let shown = c.get_ref().1.peer_certificates();
    let shown = shown.and_then(|c| c.first()).map(|c| tls::fingerprint(c));
    let lead = lock(&app.pool.kept).lead.as_ref().map(|l| l.cert.clone());
    lead.is_some() && lead == shown
}

async fn accept(
    app: Shared,
    l: TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    routes: Router,
    mut stopped: watch::Receiver<()>,
) {
    let places = Open::new(OPEN);
    let over = stopped.clone();
    let taking = async {
        loop {
            let Ok((c, from)) = l.accept().await else {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            };
            // The lead needs a connection for each request it passes on, so only the limit for
            // all counts for it.
            let Some(place) = places.place(from.ip(), || from_lead(&app, from.ip())) else {
                continue;
            };
            let (app, acceptor) = (app.clone(), acceptor.clone());
            let (routes, over) = (routes.clone(), over.clone());
            tokio::spawn(async move {
                let _place = place;
                let hello = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(c));
                if let Ok(Ok(io)) = hello.await
                    && wanted(&app, &io)
                {
                    answer(io, from, routes, over).await;
                }
            });
        }
    };
    tokio::select! {
        _ = taking => {}
        // Also when whoever holds the other end drops it.
        _ = stopped.changed() => {}
    }
}

/// Everything a lead may ask of a worker's API. It can't open a shell, change passwords or
/// settings, or name an image to run: engines and updates are the worker's own signed ones.
pub fn allowed(method: &Method, path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let plain = |p: &&str| {
        !p.is_empty()
            && *p != "."
            && *p != ".."
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if !parts.iter().all(plain) {
        return false;
    }
    matches!(
        (method.as_str(), parts.as_slice()),
        ("GET", ["models" | "updates"] | ["engines", _])
            | (
                "POST",
                ["models", "download" | "accept"] | ["updates", "check"]
            )
            | (
                "POST",
                [
                    "engines",
                    _,
                    "use" | "start" | "stop" | "restart" | "go-back"
                ]
            )
            | (
                "POST",
                ["jobs", _, _] | ["updates", _, "install"] | ["system", "power"]
            )
            | ("DELETE", ["models", _])
    )
}

/// The same handlers as the worker's own page uses, for the few things `allowed` lists.
fn routes(app: Shared) -> Router {
    use crate::{accept, engines, gateway, jobs, machine, models, updates};
    let lead = Router::new()
        .route("/link/status", get(status))
        .route("/link/leave", post(leave))
        .route("/api/models", get(models::get))
        .route("/api/models/download", post(models::download))
        .route("/api/models/accept", post(accept::accept))
        .route("/api/models/{id}", delete(models::remove))
        .route("/api/engines/{id}", get(engines::get))
        .route("/api/engines/{id}/use", post(engines::use_model))
        .route("/api/engines/{id}/go-back", post(engines::go_back))
        .route("/api/engines/{id}/{action}", post(engines::act))
        .route("/api/updates", get(updates::get))
        .route("/api/updates/check", post(updates::check))
        .route("/api/updates/{id}/install", post(updates::install))
        .route("/api/jobs/{id}/{action}", post(jobs::act))
        .route("/api/system/power", post(machine::power))
        .route(
            "/v1/{*path}",
            any(gateway::pass).layer(DefaultBodyLimit::disable()),
        )
        .merge(for_nexus(app.clone()))
        .layer(middleware::from_fn_with_state(app.clone(), only_lead));
    Router::new()
        .route("/pair/start", post(start))
        .route("/pair/finish", post(finish))
        .layer(DefaultBodyLimit::max(PAIR_LARGEST))
        .merge(lead)
        .with_state(app)
}

/// What halOS Nexus may do besides: it manages all of a machine. A lead may not.
fn for_nexus(app: Shared) -> Router<Shared> {
    use super::library;
    use crate::{engines, installed, logs, machine, models, newer, selftest, updates};
    Router::new()
        .route("/link/accounts", get(accounts))
        .route("/link/closed", put(pass_downloads))
        .route("/api/jobs", get(all_jobs))
        .route("/api/models/terms", get(models::terms))
        .route("/api/models/check", post(newer::check))
        .route("/api/models/{id}/update", post(newer::update))
        .route("/api/models/{id}/back", post(newer::back))
        .route("/api/updates/{id}/back", post(updates::back))
        .route("/api/updates/{id}/cancel", post(updates::cancel))
        .route("/api/engines", get(all_engines))
        .route("/api/engines/{id}/estimate", post(engines::estimate_route))
        .route("/api/engines/{id}/config", put(engines::set_config))
        .route(
            "/api/engines/{id}/install",
            post(installed::install_route).delete(installed::cancel_route),
        )
        .route(
            "/api/engines/{id}/uninstall",
            get(installed::preview).post(installed::uninstall_route),
        )
        .route("/api/alerts/{id}/dismiss", post(machine::dismiss))
        .route("/api/logs", get(logs::get).delete(logs::clear))
        .route("/api/logs/report", get(logs::report))
        .route("/api/self-test", get(selftest::get).post(selftest::start))
        .route("/api/library", get(library::list))
        .route("/api/library/{engine}/{model}", post(library::finish))
        .route(
            "/api/library/{engine}/{model}/{file}",
            get(library::have)
                .put(library::receive)
                .layer(DefaultBodyLimit::disable()),
        )
        .layer(middleware::from_fn_with_state(app, only_nexus))
}

async fn only_nexus(State(app): State<Shared>, req: Request, next: Next) -> Answer<Response> {
    if super::nexus(&app).is_none() {
        return refuse(StatusCode::FORBIDDEN, "Only halOS Nexus may ask this.");
    }
    Ok(next.run(req).await)
}

/// The engines and what is wrong. Not the whole overview: that also tells what people are doing.
async fn all_engines(State(app): State<Shared>) -> Answer<Json<Value>> {
    blocking(move || {
        let engines: Vec<_> = app
            .engines()
            .iter()
            .map(|e| crate::engines::summary(&app, e))
            .collect();
        Ok(Json(json!({
            "engines": engines,
            "alerts": crate::machine::alerts(&app),
            "failed_start": crate::recall::failed_start(&app),
        })))
    })
    .await
}

/// The same address, or for IPv6 the same network: a machine changes the rest of its own.
fn same_place(a: IpAddr, b: IpAddr) -> bool {
    match (a, b) {
        (IpAddr::V6(a), IpAddr::V6(b)) if !a.is_loopback() => {
            a.segments()[..4] == b.segments()[..4]
        }
        _ => a == b,
    }
}

fn from_lead(app: &App, from: IpAddr) -> bool {
    let kept = lock(&app.pool.kept);
    let lead = kept.lead.as_ref();
    lead.is_some_and(|l| same_place(l.address, from.to_canonical()))
}

/// Both must hold: the lead's certificate, and the lead's address.
async fn only_lead(
    State(app): State<Shared>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    mut req: Request,
    next: Next,
) -> Answer<Response> {
    let lead = lock(&app.pool.kept).lead.clone();
    let Some(lead) = lead.filter(|l| peer.cert.as_ref() == Some(&l.cert)) else {
        return refuse(
            StatusCode::FORBIDDEN,
            "This machine doesn't take your orders.",
        );
    };
    if !same_place(lead.address, peer.address) {
        // It proved to be the lead, so the page here may offer to allow the new address.
        *lock(&app.pool.moved) = Some(peer.address);
        return refuse(
            StatusCode::FORBIDDEN,
            "The lead has a new address. Allow it on the worker's page.",
        );
    }
    *lock(&app.pool.moved) = None;
    // Only halOS itself asks this. What an app sends comes along with the requests for a model.
    let name = req
        .headers()
        .get(NAME_HEADER)
        .filter(|_| req.uri().path() == "/link/status")
        .and_then(|v| v.to_str().ok())
        .map(tidy_name)
        .filter(|n| !n.is_empty() && *n != lead.name);
    if let Some(name) = name
        && app.env.open()
    {
        let done = app.clone();
        let saved = blocking(move || {
            change(&done, |k| {
                if let Some(l) = k.lead.as_mut().filter(|l| l.cert == lead.cert) {
                    l.name = name;
                }
                Ok(())
            })
        })
        .await;
        if let Err(e) = saved {
            eprintln!("halosd: can't write down the lead's new name: {}", e.1);
        }
    }
    req.extensions_mut().insert(FromLead);
    Ok(next.run(req).await)
}

fn no_code() -> Fail {
    Fail(
        StatusCode::FORBIDDEN,
        "That machine doesn't wait for a lead any more. Ask it for a new code.".into(),
    )
}

#[derive(Deserialize)]
struct Start {
    message: String,
    name: String,
    /// halOS Nexus says so. A lead says nothing.
    #[serde(default)]
    nexus: bool,
}

/// Every start is one guess at the code.
async fn start(
    State(app): State<Shared>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    Body(b): Body<Start>,
) -> Answer<Json<Value>> {
    let peer = peer.cert.ok_or_else(no_code)?;
    let theirs = code::unhex(&b.message).ok_or_else(no_code)?;
    let mut join = lock(&app.pool.join);
    let j = join
        .as_mut()
        .filter(|j| j.until > Instant::now() && j.tries < TRIES)
        .ok_or_else(no_code)?;
    j.tries += 1;
    // What the machine's owner agreed to when they made the code, not what the caller says.
    if b.nexus != j.nexus {
        let is_for = if j.nexus {
            "halOS Nexus"
        } else {
            "another halOS"
        };
        return refuse(
            StatusCode::FORBIDDEN,
            format!("That code is for {is_for}. Ask that machine for the other kind of code."),
        );
    }
    let (state, message) = code::worker(&j.code);
    let key = state.finish(&theirs).map_err(|_| no_code())?;
    let name: String = b
        .name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.')
        .take(63)
        .collect();
    j.asked.insert(peer, Asker { name, key });
    Ok(Json(json!({ "message": hex(&message) })))
}

#[derive(Deserialize)]
struct Finish {
    proof: String,
}

async fn finish(
    State(app): State<Shared>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    Body(b): Body<Finish>,
) -> Answer<Json<Value>> {
    let address = peer.address;
    let peer = peer.cert.ok_or_else(no_code)?;
    let me = kept(&app).identity.ok_or_else(no_code)?.fingerprint();
    let (Asker { name, key }, nexus) = {
        let mut join = lock(&app.pool.join);
        let j = join
            .as_mut()
            .filter(|j| j.until > Instant::now())
            .ok_or_else(no_code)?;
        // Only what this caller started: nobody else can use it up.
        let asker = j.asked.remove(&peer).ok_or_else(no_code)?;
        // The kind is part of the proof too.
        let side = if j.nexus { "nexus" } else { "lead" };
        let expected = code::proof(&asker.key, side, &peer, &me);
        if !crate::auth::same(&b.proof, &expected) {
            return refuse(StatusCode::FORBIDDEN, "That code isn't right.");
        }
        let nexus = j.nexus;
        *join = None;
        (asker, nexus)
    };
    let lead = Lead {
        cert: peer.clone(),
        name,
        address,
        nexus,
        closed: None,
    };
    let done = app.clone();
    blocking(move || {
        change(&done, |k| {
            k.lead = Some(lead);
            k.on = true;
            Ok(())
        })?;
        // A new pairing starts open: settings left over from one before go.
        super::closed::sync(&done);
        Ok(())
    })
    .await?;
    let proof = code::proof(&key, "worker", &peer, &me);
    Ok(Json(
        json!({ "proof": proof, "name": crate::machine::hostname() }),
    ))
}

async fn status(State(app): State<Shared>) -> Answer<Json<Status>> {
    blocking(move || Ok(Json(mine(&app)))).await
}

/// What this machine runs.
pub fn mine(app: &App) -> Status {
    let active = app
        .config()
        .ok()
        .and_then(|c| c.active)
        .and_then(|id| app.engine(&id).ok());
    // Asked first: it takes the same lock as `shared` below.
    let closed = super::closed::is_closed(app);
    let summary = active.as_ref().map(|e| crate::engines::summary(app, e));
    Status {
        protocol: PROTOCOL,
        version: halos::version().to_string(),
        hostname: crate::machine::hostname(),
        engine: active.map(|e| e.id.clone()),
        model: crate::engines::chosen(app).map(|m| (m.id, m.name, m.repo)),
        model_name: summary
            .as_ref()
            .map_or(String::new(), |s| s.model_name.clone()),
        state: summary.map_or("stopped", |s| s.state).into(),
        watts: halos::power::status().watts,
        shared: lock(&app.pool.kept).lead.as_ref().is_some_and(|l| l.nexus),
        memory_used: crate::machine::memory_used(),
        memory_total: Some(app.memory_gib() as f64),
        gpu_busy: crate::machine::gpu_busy(),
        temp_c: crate::machine::temperature(),
        tokens_per_s: crate::machine::writing_now(app),
        closed,
    }
}

async fn all_jobs(State(app): State<Shared>) -> Json<Value> {
    Json(json!(app.jobs.json()))
}

/// Only halOS Nexus gets these: a lead never asks.
async fn accounts(State(app): State<Shared>) -> Answer<Json<Value>> {
    blocking(move || {
        if super::nexus(&app).is_none() {
            return refuse(StatusCode::FORBIDDEN, "Only halOS Nexus may ask for this.");
        }
        Ok(Json(crate::auth::for_nexus(&app)?))
    })
    .await
}

#[derive(Deserialize)]
struct Closed {
    /// Where Nexus passes downloads on. None: this machine downloads itself again.
    port: Option<u16>,
}

/// Only where downloads come from changes: Nexus can't say how they are checked.
async fn pass_downloads(State(app): State<Shared>, Body(b): Body<Closed>) -> Answer<Json<Value>> {
    blocking(move || {
        if b.port == Some(0) {
            return refuse(StatusCode::BAD_REQUEST, "That isn't a port.");
        }
        // First, so that a failure leaves things as they are.
        super::closed::write(&app, b.port.is_some())?;
        change(&app, |k| {
            if let Some(l) = k.lead.as_mut().filter(|l| l.nexus) {
                l.closed = b.port;
            }
            Ok(())
        })?;
        if b.port.is_some() {
            crate::folding::release(&app);
        }
        Ok(Json(json!({})))
    })
    .await
}

async fn leave(State(app): State<Shared>) -> Answer<Json<Value>> {
    forget_lead(&app).await?;
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_the_same_or_it_is_not() {
        let ip = |t: &str| t.parse::<IpAddr>().unwrap();
        let same = |a, b| same_place(ip(a), ip(b));
        assert!(same("192.168.1.5", "192.168.1.5"));
        assert!(!same("192.168.1.5", "192.168.1.6"));
        assert!(same("fd00::1", "fd00::2"));
        assert!(!same("fd00:1::1", "fd00:2::1"));
        assert!(!same("192.168.1.5", "fd00::1"));
    }

    #[test]
    fn a_lead_may_ask_only_for_what_is_listed() {
        for (method, path) in [
            (Method::GET, "models"),
            (Method::GET, "engines/halogen"),
            (Method::POST, "engines/halogen/use"),
            (Method::POST, "updates/halos/install"),
            (Method::DELETE, "models/abc"),
        ] {
            assert!(allowed(&method, path), "{method} {path}");
        }
        for (method, path) in [
            (Method::GET, "ssh"),
            (Method::PUT, "ssh"),
            (Method::POST, "me/password"),
            (Method::POST, "keys"),
            (Method::PUT, "engines/halogen/config"),
            (Method::POST, "engines/halogen/config"),
            (Method::GET, "engines/../ssh"),
            (Method::GET, "engines/%2e%2e"),
            (Method::POST, "pool/leave"),
        ] {
            assert!(!allowed(&method, path), "{method} {path}");
        }
    }
}
