//! HTTPS with a certificate from Let's Encrypt, which halOS gets and renews by itself.
//!
//! The owner of the name is proven by a text record at the DNS provider, which also works for a
//! machine that the internet can't reach, or by answering on port 80.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Json, Router};
use halos::system::{ADMIN, write_file};
use instant_acme::{
    Account, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt, NewAccount, NewOrder,
    Order, OrderStatus, RetryPolicy,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::server::{ClientHello, ResolvesServerCert};
use tokio_rustls::rustls::sign::CertifiedKey;
use tokio_rustls::rustls::{self, ServerConfig};
use tokio_rustls::server::TlsStream;

use crate::app::{Answer, App, bad, blocking, lock, now, refuse, sentence};
use crate::auth::{Admin, Someone};
use crate::dns::{self, Api, Credentials};
use crate::serve::{Most, Open};
use crate::visitor::Visitor;
use crate::{Body, Shared};

/// What is kept, in the encrypted area.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    name: String,
    /// The DNS provider. None: by answering on port 80.
    provider: Option<String>,
    credentials: Credentials,
    /// The account at Let's Encrypt, made by itself.
    account: Option<Value>,
    /// The name the certificate is for, the certificate and its key.
    certified: String,
    certificate: String,
    key: String,
    /// Why the last try failed.
    error: String,
}

#[derive(Default)]
pub struct Https {
    shown: Arc<Shown>,
    /// The name it is for, and until when it is good.
    named: Mutex<Option<(String, i64)>>,
    busy: AtomicBool,
    /// What the running try does now.
    step: Mutex<String>,
    /// Answers for port 80, by token.
    answers: Mutex<BTreeMap<String, String>>,
}

/// The certificate that visitors get. None: HTTPS is off.
#[derive(Default, Debug)]
struct Shown(Mutex<Option<Arc<CertifiedKey>>>);

impl ResolvesServerCert for Shown {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        lock(&self.0).clone()
    }
}

fn file(app: &App) -> std::path::PathBuf {
    app.env.secure.join("https.json")
}

pub fn read(app: &App) -> Result<Option<Saved>> {
    if !app.env.open() {
        return Ok(None);
    }
    match std::fs::read(file(app)) {
        Ok(t) => serde_json::from_slice(&t)
            .map(Some)
            .context("the HTTPS settings are damaged"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn write(app: &App, s: &Saved) -> Result<()> {
    write_file(&file(app), &serde_json::to_vec_pretty(s)?, 0o600)
}

/// Shows visitors the certificate that is kept, or none.
pub fn load(app: &App) -> Result<()> {
    let (key, named) = match read(app)? {
        Some(s) if !s.certificate.is_empty() => {
            let until = times(&s).map_or(0, |t| t.1);
            let key = certified_key(&s)?;
            (Some(Arc::new(key)), Some((s.certified, until)))
        }
        _ => (None, None),
    };
    *lock(&app.https.named) = named;
    *lock(&app.https.shown.0) = key;
    Ok(())
}

fn certified_key(s: &Saved) -> Result<CertifiedKey> {
    let chain = CertificateDer::pem_slice_iter(s.certificate.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .context("the certificate can't be read")?;
    let key = PrivateKeyDer::from_pem_slice(s.key.as_bytes()).context("its key can't be read")?;
    let k = CertifiedKey::from_der(chain, key, &aws_lc_rs::default_provider())?;
    Ok(k)
}

/// From when until when the certificate is good.
fn times(s: &Saved) -> Option<(i64, i64)> {
    let der = CertificateDer::pem_slice_iter(s.certificate.as_bytes())
        .next()?
        .ok()?;
    let (_, c) = x509_parser::parse_x509_certificate(&der).ok()?;
    let v = c.validity();
    Some((v.not_before.timestamp(), v.not_after.timestamp()))
}

/// A third of its time is left, however long Let's Encrypt makes that.
fn renewal_is_due(from: i64, until: i64, now: i64) -> bool {
    now > until - (until - from) / 3
}

fn is_due(s: &Saved) -> bool {
    s.certified != s.name
        || times(s).is_none_or(|(from, until)| renewal_is_due(from, until, now() as i64))
}

/// Now and then: a certificate that is missing or near its end is asked for.
pub fn keep_fresh(app: &Shared) {
    // Let's Encrypt is on the internet.
    if crate::pool::closed::is_closed(app) {
        return;
    }
    match read(app) {
        Ok(Some(s)) if is_due(&s) => {
            if begin(app) {
                work(app);
            }
        }
        Err(e) => eprintln!("halosd: {e:#}"),
        _ => {}
    }
}

/// Where HTTPS answers, if it does.
pub fn url(app: &App) -> Option<String> {
    lock(&app.https.shown.0).as_ref()?;
    let s = read(app).ok()??;
    (!s.certified.is_empty()).then(|| format!("https://{}", s.certified))
}

/// For the list of alerts.
pub fn problem(app: &App) -> Option<String> {
    let s = read(app).ok()??;
    (!s.error.is_empty() && !app.https.busy.load(Ordering::Relaxed)).then_some(s.error)
}

fn step(app: &App, text: &str) {
    *lock(&app.https.step) = text.into();
}

fn begin(app: &App) -> bool {
    !app.https.busy.swap(true, Ordering::SeqCst)
}

/// Gets a certificate for the settings that are kept. The caller has said begin().
fn work(app: &Shared) {
    let done = try_once(app);
    let kept = read(app).and_then(|s| {
        // Turned off meanwhile.
        let Some(mut s) = s else { return Ok(()) };
        match &done {
            Ok(new) => {
                s.account = new.account.clone();
                if s.name == new.name {
                    s.certified = new.certified.clone();
                    s.certificate = new.certificate.clone();
                    s.key = new.key.clone();
                    s.error.clear();
                }
            }
            Err(e) => s.error = sentence(e),
        }
        write(app, &s)?;
        load(app)
    });
    if let Err(e) = done.map(|_| ()).and(kept) {
        eprintln!("halosd: no certificate: {e:#}");
    }
    lock(&app.https.answers).clear();
    app.https.busy.store(false, Ordering::SeqCst);
}

fn try_once(app: &Shared) -> Result<Saved> {
    let s = read(app)?.context("HTTPS is off")?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(obtain(app, s))
}

async fn account(app: &App, s: &mut Saved) -> Result<Account> {
    let builder = || match std::env::var("HALOS_ACME_ROOT") {
        Ok(pem) if !pem.is_empty() => Account::builder_with_root(pem),
        _ => Account::builder(),
    };
    if let Some(a) = &s.account
        && let Ok(credentials) = serde_json::from_value(a.clone())
        && let Ok(account) = builder()?.from_credentials(credentials).await
    {
        return Ok(account);
    }
    let directory = std::env::var("HALOS_ACME_DIRECTORY")
        .unwrap_or_else(|_| LetsEncrypt::Production.url().to_owned());
    let new = NewAccount {
        contact: &[],
        terms_of_service_agreed: true,
        only_return_existing: false,
    };
    let (account, credentials) = builder()?
        .create(&new, directory, None)
        .await
        .context("Let's Encrypt can't be reached")?;
    s.account = Some(serde_json::to_value(credentials)?);
    // Kept even if no certificate comes of it: Let's Encrypt counts new accounts.
    if let Some(mut kept) = read(app)? {
        kept.account = s.account.clone();
        write(app, &kept)?;
    }
    Ok(account)
}

async fn obtain(app: &Shared, mut s: Saved) -> Result<Saved> {
    step(app, "Asking Let's Encrypt");
    let account = account(app, &mut s).await?;
    // DNS providers can take longer than usual, so a second try waits longer.
    let mut last = None;
    for slower in [1, 3] {
        match one_order(app, &account, &s, slower).await {
            Ok((certificate, key)) => {
                s.certified = s.name.clone();
                s.certificate = certificate;
                s.key = key;
                certified_key(&s)?;
                return Ok(s);
            }
            Err((again, e)) => {
                // Let's Encrypt wants to be asked again after this one, which happens now and then.
                let again = again || format!("{e:#}").contains("badNonce");
                last = Some(e);
                if !again {
                    break;
                }
            }
        }
    }
    Err(last.context("Let's Encrypt gave no certificate")?)
}

/// The certificate and its key, or an error and whether waiting longer could help.
async fn one_order(
    app: &Shared,
    account: &Account,
    s: &Saved,
    slower: u32,
) -> Result<(String, String), (bool, anyhow::Error)> {
    let stop = |e: anyhow::Error| (false, e);
    let names = [Identifier::Dns(s.name.clone())];
    let mut order = account
        .new_order(&NewOrder::new(&names))
        .await
        .map_err(|e| stop(anyhow::Error::from(e).context("Let's Encrypt refused the name")))?;

    let kind = if s.provider.is_some() {
        ChallengeType::Dns01
    } else {
        ChallengeType::Http01
    };
    let record_name = format!("_acme-challenge.{}", s.name.trim_start_matches("*."));
    let mut record = None;
    let ready = prove(app, &mut order, s, kind, &record_name, &mut record, slower).await;
    let ready = match ready {
        Ok(()) => order
            .poll_ready(&RetryPolicy::default().timeout(Duration::from_secs(120)))
            .await
            .or_else(|e| match e {
                // The order's own error: a check failed.
                instant_acme::Error::Api(_) => Ok(OrderStatus::Invalid),
                e => Err(stop(e.into())),
            }),
        Err(e) => Err(stop(e)),
    };
    // The record has done its work, whatever came of it.
    if let (Some(r), Some(p)) = (record, &s.provider) {
        let (p, c, name) = (p.clone(), s.credentials.clone(), record_name.clone());
        let removed =
            tokio::task::spawn_blocking(move || Api::new(dns::find(&p)?, &c).remove(&name, &r))
                .await;
        if let Ok(Err(e)) = removed {
            eprintln!("halosd: the DNS record {record_name} stays: {e:#}");
        }
    }
    if ready? != OrderStatus::Ready {
        let why = why_not(&mut order).await;
        return Err((
            s.provider.is_some(),
            anyhow::anyhow!("Let's Encrypt couldn't check the name. {why}"),
        ));
    }
    step(app, "Fetching the certificate");
    let end = async {
        let key = order.finalize().await?;
        let policy = RetryPolicy::default().timeout(Duration::from_secs(120));
        let certificate = order.poll_certificate(&policy).await?;
        anyhow::Ok((certificate, key))
    };
    end.await.map_err(stop)
}

/// Does what Let's Encrypt asks for, and tells it to look.
async fn prove(
    app: &Shared,
    order: &mut Order,
    s: &Saved,
    kind: ChallengeType,
    record_name: &str,
    record: &mut Option<dns::Record>,
    slower: u32,
) -> Result<()> {
    let mut all = order.authorizations();
    while let Some(one) = all.next().await {
        let mut one = one?;
        match one.status {
            AuthorizationStatus::Pending => {}
            AuthorizationStatus::Valid => continue,
            _ => bail!("Let's Encrypt has closed this request. Try again"),
        }
        let mut c = one
            .challenge(kind.clone())
            .context("Let's Encrypt doesn't offer this way for the name")?;
        let answer = c.key_authorization();
        if let Some(p) = &s.provider {
            let p = dns::find(p)?;
            step(app, &format!("Adding a record at {}", p.name));
            let (credentials, name, value) = (
                s.credentials.clone(),
                record_name.to_owned(),
                answer.dns_value(),
            );
            let made =
                tokio::task::spawn_blocking(move || Api::new(p, &credentials).add(&name, &value));
            *record = Some(made.await??);
            step(app, "Waiting until the record can be seen everywhere");
            let wait = if app.env.dev() {
                Duration::from_millis(100)
            } else {
                p.wait
            };
            tokio::time::sleep(wait * slower).await;
        } else {
            lock(&app.https.answers).insert(c.token.clone(), answer.as_str().to_owned());
        }
        step(app, "Let's Encrypt is checking the name");
        match c.set_ready().await {
            // The check has failed already. The order says so too, and why_not() asks for the reason.
            Err(instant_acme::Error::Api(p))
                if p.r#type
                    .as_deref()
                    .is_some_and(|t| !t.ends_with("badNonce")) => {}
            r => r?,
        }
    }
    Ok(())
}

/// What Let's Encrypt found wrong.
async fn why_not(order: &mut Order) -> String {
    let mut all = order.authorizations();
    while let Some(Ok(mut one)) = all.next().await {
        let _ = one.refresh().await;
        let said = one
            .challenges
            .iter()
            .find_map(|c| c.error.as_ref()?.detail.clone());
        if let Some(t) = said {
            return format!("It says: {}", t.chars().take(300).collect::<String>());
        }
    }
    "It gave no reason.".into()
}

// ---- Serving --------------------------------------------------------------------------------------

pub type Secured = TlsStream<TcpStream>;

/// Takes connections and does their handshakes, at most so many at once. `many` says whether an
/// address stands for many visitors. It ends when the listener it gives is dropped.
pub fn accepting(
    l: TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    most: Most,
    many: impl Fn(std::net::IpAddr) -> bool + Send + 'static,
) -> std::io::Result<Tls> {
    let address = l.local_addr()?;
    let (send, ready) = tokio::sync::mpsc::channel(64);
    let handshakes = Open::new(most);
    tokio::spawn(async move {
        loop {
            let taken = tokio::select! {
                taken = l.accept() => taken,
                // Nobody listens any more, so the port is free again.
                _ = send.closed() => return,
            };
            let Ok((c, from)) = taken else {
                // Too many open files, for example. It passes.
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            };
            let many = || many(from.ip().to_canonical());
            let Some(place) = handshakes.place(from.ip(), many) else {
                continue;
            };
            let (acceptor, send) = (acceptor.clone(), send.clone());
            tokio::spawn(async move {
                let _place = place;
                let hello = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(c));
                if let Ok(Ok(c)) = hello.await {
                    let _ = send.send((c, from)).await;
                }
            });
        }
    });
    Ok(Tls { ready, address })
}

/// Connections whose handshake is done. A slow visitor holds up nobody else.
pub struct Tls {
    ready: tokio::sync::mpsc::Receiver<(TlsStream<TcpStream>, std::net::SocketAddr)>,
    address: std::net::SocketAddr,
}

impl axum::serve::Listener for Tls {
    type Io = TlsStream<TcpStream>;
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

/// Serves the same pages with HTTPS. Without a certificate it only turns visitors away.
/// Sends who opens a page with http at the name of the certificate to https. The machine's address
/// stays on http, as a way in when the name or the certificate fails, and so do apps.
pub async fn by_name(State(app): State<Shared>, req: Request, next: Next) -> Response {
    match secure_address(&app, &req) {
        Some(to) => Redirect::temporary(&to).into_response(),
        None => next.run(req).await,
    }
}

/// The name that browsers can open with HTTPS now. None: HTTPS is off, or its certificate has run out.
pub fn site(app: &App) -> Option<String> {
    let named = lock(&app.https.named);
    let (name, until) = named.as_ref()?;
    (*until > now() as i64).then(|| name.clone())
}

/// Whether a browser's person opens this address, not an app. Apps go on as they are: one that
/// speaks Ollama's API may have its key in the address, which doesn't belong in an answer.
fn is_page(path: &str) -> bool {
    !["/api", "/v1", "/ollama", "/metrics", "/.well-known"]
        .iter()
        .any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

fn secure_address(app: &App, req: &Request) -> Option<String> {
    let path = req.uri().path();
    let page = is_page(path);
    // A proxy in front of halOS may have taken https off already.
    let proxied = ["x-forwarded-proto", "forwarded"]
        .iter()
        .any(|h| req.headers().contains_key(*h));
    if !page || req.method() != Method::GET || proxied {
        return None;
    }
    let host = req.headers().get(header::HOST)?.to_str().ok()?;
    let host = host.split(':').next()?.to_lowercase();
    let name = site(app)?;
    (host == name).then(|| format!("https://{name}{path}"))
}

/// A browser signed in with https sends that cookie only with https. It has a name of its own, so
/// that signing in with http still works once HTTPS is off.
async fn secure_cookie(mut r: Response) -> Response {
    secure_cookie_of(&mut r);
    r
}

/// Also for who used https only up to a proxy.
pub fn secure_cookie_of(r: &mut Response) {
    let c = r.headers().get(header::SET_COOKIE);
    if let Some(c) = c.and_then(|c| c.to_str().ok())
        && !c.starts_with("__Host-")
        && let Ok(c) = HeaderValue::from_str(&format!("__Host-{c}; Secure"))
    {
        r.headers_mut().insert(header::SET_COOKIE, c);
    }
}

/// Takes HTTPS connections with halOS's certificate, whenever there is one.
pub fn acceptor(app: &App) -> Result<tokio_rustls::TlsAcceptor> {
    let mut config = ServerConfig::builder_with_provider(aws_lc_rs::default_provider().into())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_cert_resolver(app.https.shown.clone());
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(config)))
}

pub async fn serve(app: Shared, l: TcpListener, pages: Router) -> Result<()> {
    let acceptor = acceptor(&app)?;
    // Handshakes under way are bounded too.
    let most = Most {
        each: 64,
        all: 1024,
    };
    let (settings, proxies) = (app.clone(), app.clone());
    let listener = accepting(l, acceptor, most, move |from| {
        crate::stands_for_many(&settings, from)
    })?;
    let pages = pages.layer(middleware::map_response(secure_cookie));
    crate::serve::serve(
        listener,
        pages,
        |c: &TlsStream<TcpStream>, from| Visitor::new(from, c.get_ref().0.local_addr()),
        move |from| crate::stands_for_many(&proxies, from),
    )
    .await;
    Ok(())
}

/// Port 80's answer to Let's Encrypt.
pub async fn answer(
    State(app): State<Shared>,
    Path(token): Path<String>,
) -> Result<String, StatusCode> {
    let found = lock(&app.https.answers).get(&token).cloned();
    found.ok_or(StatusCode::NOT_FOUND)
}

// ---- Routes ---------------------------------------------------------------------------------------

fn show(app: &App) -> Answer<Value> {
    let providers: Vec<_> = dns::PROVIDERS
        .iter()
        .map(|p| {
            let fields: Vec<_> = p
                .fields
                .iter()
                .map(|(id, label, secret)| json!({ "id": id, "label": label, "secret": secret }))
                .collect();
            json!({ "id": p.id, "name": p.name, "help": p.help, "link": p.link, "fields": fields })
        })
        .collect();
    let s = read(app)?;
    let busy = app.https.busy.load(Ordering::Relaxed);
    let on = lock(&app.https.shown.0).is_some();
    let s = s.unwrap_or_default();
    Ok(json!({
        "name": s.name, "provider": s.provider, "providers": providers,
        "busy": busy, "step": if busy { lock(&app.https.step).clone() } else { String::new() },
        "error": s.error, "url": on.then(|| format!("https://{}", s.certified)),
        "expires": times(&s).map(|t| t.1),
        "passkeys": crate::factors::accounts_with_passkeys(app)?,
    }))
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(show(&app)?))).await
}

#[derive(Deserialize)]
pub struct Wanted {
    name: String,
    provider: Option<String>,
    #[serde(default)]
    credentials: Credentials,
}

fn check_name(name: &str) -> Result<()> {
    let labels: Vec<_> = name.split('.').collect();
    let fine = |l: &&str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    ensure!(
        labels.len() >= 2 && name.len() <= 240 && labels.iter().all(fine),
        "write a full name, such as halos.example.org"
    );
    let end = labels[labels.len() - 1];
    ensure!(
        !end.chars().all(|c| c.is_ascii_digit())
            && !["local", "lan", "internal", "home"].contains(&end),
        "Let's Encrypt only certifies names on the internet, from a domain you own"
    );
    Ok(())
}

/// Whether this admin may change HTTPS. While halos_admin signs in with a passkey, the name it
/// works at is theirs alone: without it the web would take their password again.
pub fn may_change(app: &App, name: &str) -> Answer<bool> {
    Ok(name == ADMIN || crate::factors::read(app, ADMIN)?.passkeys() == 0)
}

const HELD: &str = "halos_admin signs in with a passkey, so only halos_admin can change HTTPS.";

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Body(mut w): Body<Wanted>,
) -> Answer<Json<Value>> {
    blocking(move || {
        if !may_change(&app, &me.name)? {
            return refuse(StatusCode::FORBIDDEN, HELD);
        }
        if crate::pool::closed::is_closed(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "Let's Encrypt needs the internet. halOS Nexus set this machine to a network without it.",
            );
        }
        let name = w.name.trim().trim_end_matches('.').to_lowercase();
        check_name(&name).map_err(bad)?;
        let mut s = read(&app)?.unwrap_or_default();
        if let Some(id) = &w.provider {
            let p = dns::find(id).map_err(bad)?;
            let mut all = Credentials::new();
            for (key, label, _) in p.fields {
                let new = w.credentials.remove(*key).unwrap_or_default();
                let new = new.trim();
                // Left empty: the one that is kept, which the page never shows.
                let v = if new.is_empty() && s.provider.as_ref() == Some(id) {
                    s.credentials.get(*key).cloned().unwrap_or_default()
                } else {
                    new.to_owned()
                };
                if v.is_empty() || v.len() > 500 || !v.chars().all(|c| c.is_ascii_graphic()) {
                    return refuse(StatusCode::BAD_REQUEST, format!("Fill in: {label}."));
                }
                all.insert((*key).into(), v);
            }
            s.credentials = all;
        } else {
            s.credentials.clear();
        }
        if !begin(&app) {
            return refuse(
                StatusCode::CONFLICT,
                "halOS is getting a certificate already. Wait a moment.",
            );
        }
        s.name = name;
        s.provider = w.provider;
        s.error.clear();
        step(&app, "Starting");
        if let Err(e) = write(&app, &s) {
            app.https.busy.store(false, Ordering::SeqCst);
            return Err(e.into());
        }
        let app = app.clone();
        std::thread::spawn(move || work(&app));
        Ok(Json(json!({})))
    })
    .await
}

pub async fn off(State(app): State<Shared>, _: Admin, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        if !may_change(&app, &me.name)? {
            return refuse(StatusCode::FORBIDDEN, HELD);
        }
        if app.https.busy.load(Ordering::SeqCst) {
            return refuse(
                StatusCode::CONFLICT,
                "halOS is getting a certificate. Wait until that is done.",
            );
        }
        if let Err(e) = std::fs::remove_file(file(&app))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(anyhow::Error::from(e).into());
        }
        load(&app)?;
        Ok(Json(json!({})))
    })
    .await
}

/// rustls wants one crypto library for the whole program.
pub fn prepare() {
    let _ = rustls::crypto::CryptoProvider::install_default(aws_lc_rs::default_provider());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_certificate_is_renewed_when_a_third_of_its_time_is_left() {
        assert!(!renewal_is_due(0, 90, 59));
        assert!(renewal_is_due(0, 90, 61));
        assert!(!renewal_is_due(0, 6, 3));
        assert!(renewal_is_due(0, 6, 5));
        assert!(renewal_is_due(0, 90, 200));
    }

    #[test]
    fn apps_are_not_sent_on_to_https() {
        for page in ["/", "/index.html", "/assets/app.js", "/apikeys", "/ollamas"] {
            assert!(is_page(page), "{page}");
        }
        for app in [
            "/api/session",
            "/api/tags",
            "/v1/models",
            "/metrics",
            "/.well-known/acme-challenge/x",
            "/ollama",
            "/ollama/api/tags",
            "/ollama/hal_0123456789abcdef/api/tags",
            "/ollama/hal_0123456789abcdef/v1/models",
        ] {
            assert!(!is_page(app), "{app}");
        }
    }

    #[test]
    fn only_names_that_can_be_certified_are_taken() {
        for good in ["halos.example.org", "a-b.duckdns.org", "example.co.uk"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "halos",
            "halos.local",
            "192.168.1.4",
            "-a.org",
            "a..org",
            "a b.org",
            "a.org/x",
            "*.example.org",
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }
}
