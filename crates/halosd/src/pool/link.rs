//! What a worker answers on the link: pairing while it shows a code, and after that only its lead.

use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{self, Poll};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::extract::connect_info::{ConnectInfo, Connected};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{any, delete, get, post};
use axum::serve::IncomingStream;
use axum::{Json, Router};
use halos::system::hex;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio_rustls::server::TlsStream;

use super::{
    Lead, NAME_HEADER, PROTOCOL, Status, TRIES, change, code, forget_lead, kept, lock, tidy_name,
    tls,
};
use crate::app::{Answer, App, Fail, blocking, refuse};
use crate::serve::{Most, Open, Place};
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

/// A connection, which gives its place back when it closes.
struct Held {
    io: TlsStream<TcpStream>,
    _place: Place,
}

impl AsyncRead for Held {
    fn poll_read(
        mut self: Pin<&mut Self>,
        c: &mut task::Context<'_>,
        b: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(c, b)
    }
}

impl AsyncWrite for Held {
    fn poll_write(
        mut self: Pin<&mut Self>,
        c: &mut task::Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(c, b)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        c: &mut task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(c)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        c: &mut task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(c)
    }
}

struct Listener {
    ready: mpsc::Receiver<(Held, std::net::SocketAddr)>,
    address: std::net::SocketAddr,
}

impl axum::serve::Listener for Listener {
    type Io = Held;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.ready.recv().await {
            Some(c) => c,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.address)
    }
}

impl Connected<IncomingStream<'_, Listener>> for Peer {
    fn connect_info(s: IncomingStream<'_, Listener>) -> Peer {
        let shown = s.io().io.get_ref().1.peer_certificates();
        Peer {
            cert: shown.and_then(|c| c.first()).map(|c| tls::fingerprint(c)),
            address: s.remote_addr().ip().to_canonical(),
        }
    }
}

pub async fn listen(app: Shared, mut stopped: watch::Receiver<()>) -> Result<()> {
    let me = kept(&app).identity.context("no certificate")?;
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls::server(&me)?));
    let l = crate::listen("HALOS_LISTEN_LINK", super::PORT).await?;
    let address = l.local_addr()?;
    let (send, ready) = mpsc::channel(64);
    let mut over = stopped.clone();
    tokio::spawn(accept(app.clone(), l, acceptor, send, async move {
        // Ends when whoever holds the other end drops it.
        let _ = over.changed().await;
    }));
    let routes = routes(app).into_make_service_with_connect_info::<Peer>();
    tokio::spawn(async move {
        let done = async move {
            let _ = stopped.changed().await;
        };
        // Connections that are open end with their requests; every request asks again who it is.
        if let Err(e) = axum::serve(Listener { ready, address }, routes)
            .with_graceful_shutdown(done)
            .await
        {
            eprintln!("halosd: the link stopped: {e}");
        }
    });
    Ok(())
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
    send: mpsc::Sender<(Held, std::net::SocketAddr)>,
    stopped: impl Future<Output = ()>,
) {
    let places = Open::new(OPEN);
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
            let (app, acceptor, send) = (app.clone(), acceptor.clone(), send.clone());
            tokio::spawn(async move {
                let hello = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(c));
                if let Ok(Ok(io)) = hello.await
                    && wanted(&app, &io)
                {
                    let _ = send.send((Held { io, _place: place }, from)).await;
                }
            });
        }
    };
    tokio::select! {
        _ = taking => {}
        _ = stopped => {}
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
        .layer(middleware::from_fn_with_state(app.clone(), only_lead));
    Router::new()
        .route("/pair/start", post(start))
        .route("/pair/finish", post(finish))
        .merge(lead)
        .with_state(app)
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
    let (state, message) = code::worker(&j.code);
    let key = state.finish(&theirs).map_err(|_| no_code())?;
    let name: String = b
        .name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.')
        .take(63)
        .collect();
    j.asked.insert(peer, (name, key));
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
    let (name, key) = {
        let mut join = lock(&app.pool.join);
        let j = join
            .as_mut()
            .filter(|j| j.until > Instant::now())
            .ok_or_else(no_code)?;
        // Only what this caller started: nobody else can use it up.
        let (name, key) = j.asked.remove(&peer).ok_or_else(no_code)?;
        let expected = code::proof(&key, "lead", &peer, &me);
        if !crate::auth::same(&b.proof, &expected) {
            return refuse(StatusCode::FORBIDDEN, "That code isn't right.");
        }
        *join = None;
        (name, key)
    };
    let lead = Lead {
        cert: peer.clone(),
        name,
        address,
    };
    let done = app.clone();
    blocking(move || {
        change(&done, |k| {
            k.lead = Some(lead);
            k.on = true;
            Ok(())
        })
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
    }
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
