//! The service behind the halOS web UI: its pages, their API, and the model API for apps.

mod addons;
mod alerts;
mod api;
mod app;
mod chat;
mod engine;
mod host;
mod model;
mod pool;
#[cfg(test)]
mod ports;
mod quota;
mod serve;
mod signin;
mod storage;

// Every module is known by its own name, whichever folder it is in.
use addons::{
    agentworld, audio, audio_time, comfyui, docs, folding, images, made, makers, mesh, sounds,
    speech, voices, websearch,
};
use alerts::{mail, outbox, phone, webhook};
use api::{endpoints, gateway, idle, line, making, mcp, ollama, report, room, switch};
use chat::{artifacts, chats, memories, projects};
use engine::{
    bench, check, engines, estimate, installed, loom, measure, recall, second, selftest, setups,
    speed, tune, updates,
};
use host::{dns, glance, going, health, https, iommu, live, logs, machine, network, own, ssh};
use model::{
    accept, adapters, convert, facts, family, gguf, hub, jobs, models, newer, sources, torrent, vpn,
};
use quota::{asks, costs, limits, usage};
use signin::{apps, auth, factors, invites, proxy, recovery, tries, visitor};
use storage::{autosave, backup, copies, drives, sends, shares, usb};

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::{DefaultBodyLimit, FromRequest, Request};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post, put};
use serde::de::DeserializeOwned;
use tokio::net::TcpListener;
use tower_http::services::{ServeDir, ServeFile};

use app::{App, Env, Fail};
use visitor::Visitor;

pub type Shared = Arc<App>;

/// A JSON body, whose errors are sentences like every other.
pub struct Body<T>(pub T);

impl<T: DeserializeOwned> FromRequest<Shared> for Body<T> {
    type Rejection = Fail;
    async fn from_request(req: Request, app: &Shared) -> Result<Body<T>, Fail> {
        let fail = |t: String| Fail(StatusCode::BAD_REQUEST, t);
        // A page of another site can't send this type without asking first.
        let json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|t| t.as_bytes().starts_with(b"application/json"));
        if !json {
            return Err(fail("Send JSON.".into()));
        }
        let bytes = bytes::Bytes::from_request(req, app)
            .await
            .map_err(|_| fail("That is too much to send at once.".into()))?;
        serde_json::from_slice(&bytes)
            .map(Body)
            .map_err(|e| fail(format!("halOS can't read that request: {e}.")))
    }
}

fn routes(app: Shared) -> Router {
    let api = Router::new()
        .route("/session", get(auth::session))
        .route("/apps", get(apps::list))
        .route("/apps/code", post(apps::code))
        .route("/apps/{id}", put(apps::change).delete(apps::remove))
        .route("/endpoints", get(endpoints::get))
        .route("/glance", get(glance::get))
        .route("/glance/show", get(glance::setting).put(glance::set))
        .route("/setup", post(auth::setup))
        .route("/tour/done", post(auth::tour_done))
        .route("/login", post(auth::login))
        .route("/logout", post(auth::logout))
        .route("/unlock", post(auth::unlock))
        .route("/me/password", post(auth::my_password))
        .route("/login/passkey", post(factors::ask_passkey))
        .route("/login/passkey/finish", post(factors::passkey_login))
        .route("/me/factors", get(factors::mine))
        .route("/me/passkeys", post(factors::begin_passkey))
        .route("/me/passkeys/finish", post(factors::add_passkey))
        .route("/me/passkeys/{id}/remove", post(factors::remove_passkey))
        .route("/me/totp", post(factors::begin_totp))
        .route("/me/totp/finish", post(factors::add_totp))
        .route("/me/totp/remove", post(factors::remove_totp))
        .route("/users/{name}/factors", delete(factors::remove_all))
        .route("/invites", get(invites::list).post(invites::add))
        .route("/invites/{id}", delete(invites::remove))
        .route("/invite", post(invites::look))
        .route("/invite/accept", post(invites::accept))
        .route("/usage", get(usage::get))
        .route("/usage/me", get(auth::my_usage))
        .route("/made", get(made::get))
        .route("/made/me", get(made::mine))
        .route("/usage/ask", post(asks::ask))
        .route("/usage/answer", post(asks::answer))
        .route("/limits", get(limits::get).put(limits::set))
        .route("/costs", get(costs::get).put(costs::set))
        .route("/costs/prices", post(costs::read_again))
        .route("/money", get(costs::money).put(costs::choose_money))
        .route("/users", get(auth::users).post(auth::add_user))
        .route(
            "/users/{name}",
            put(auth::change_user).delete(auth::remove_user),
        )
        .route("/keys", get(auth::keys).post(auth::add_key))
        .route("/keys/{id}", put(auth::change_key).delete(auth::remove_key))
        .route("/chats", get(chats::all).delete(chats::remove_all))
        .route(
            "/chats/{id}",
            get(chats::get)
                .put(chats::put)
                .delete(chats::remove)
                .layer(DefaultBodyLimit::max(chats::LARGEST)),
        )
        .route("/projects", get(projects::all))
        .route(
            "/projects/{id}",
            get(projects::get)
                .put(projects::put)
                .delete(projects::remove)
                .layer(DefaultBodyLimit::max(projects::LARGEST)),
        )
        .route(
            "/voices",
            get(voices::all)
                .post(voices::add)
                .layer(DefaultBodyLimit::max(voices::LARGEST)),
        )
        .route("/voices/{id}", delete(voices::remove))
        .route("/voices/{id}/sound", get(voices::recording))
        .route(
            "/artifacts",
            get(artifacts::list)
                .post(artifacts::add_document)
                .layer(DefaultBodyLimit::max(4 << 20)),
        )
        .route("/artifacts/{id}", delete(artifacts::remove))
        .route("/artifacts/{id}/file", get(artifacts::file))
        .route(
            "/memories",
            get(memories::list)
                .post(memories::add)
                .delete(memories::remove_all),
        )
        .route("/memories/download", get(memories::download))
        .route(
            "/memories/{id}",
            put(memories::change).delete(memories::remove),
        )
        .route(
            "/memory-room",
            get(memories::room_get).put(memories::room_set),
        )
        .route("/settings", get(auth::settings).put(auth::change_settings))
        .route("/recovery-key", get(recovery::get).post(recovery::make))
        .route("/backup", post(backup::make))
        .route(
            "/backup/auto",
            get(autosave::get).put(autosave::set).delete(autosave::off),
        )
        .route("/backup/auto/run", post(autosave::run_now))
        .route(
            "/backup/restore",
            post(backup::restore).layer(DefaultBodyLimit::max(32 << 20)),
        )
        .route("/https", get(https::get).put(https::set).delete(https::off))
        .route("/mail", get(mail::get).put(mail::set).delete(mail::off))
        .route("/mail/test", post(mail::send_test))
        .route("/phone", get(phone::get).put(phone::set).delete(phone::off))
        .route("/phone/test", post(phone::send_test))
        .route(
            "/webhook",
            get(webhook::get).put(webhook::set).delete(webhook::off),
        )
        .route("/webhook/test", post(webhook::send_test))
        .route("/network", get(network::get).put(network::set))
        .route("/network/name", put(network::rename))
        .route("/network/bond", post(network::combine))
        .route("/network/split", post(network::split))
        .route("/network/undo", post(network::undo))
        .route("/network/keep/{code}", post(network::keep))
        .route("/proxy", get(proxy::get).put(proxy::set))
        .route("/ssh", get(ssh::get).put(ssh::set))
        .route("/live", get(live::get))
        .route("/live/disks", get(live::disks))
        .route("/live/begin", post(live::begin))
        .route("/overview", get(machine::overview))
        .route("/system", get(machine::system))
        .route("/system/power", post(machine::power))
        .route("/system/drives", get(drives::get).post(drives::post))
        .route(
            "/power",
            get(updates::power_modes).put(updates::set_power_mode),
        )
        .route("/audio", get(audio::get))
        .route("/audio/progress", get(audio::progress))
        .route("/audio/{id}/download", post(audio::download))
        .route("/audio/{id}", delete(audio::remove))
        .route("/comfyui", get(comfyui::get).put(comfyui::set))
        .route("/comfyui/install", post(comfyui::install))
        .route("/comfyui/start", post(comfyui::start))
        .route("/comfyui/stop", post(comfyui::halt))
        .route("/comfyui/nodes/{name}", delete(comfyui::remove_node))
        .route("/images", get(images::get))
        .route("/images/{id}/download", post(images::download))
        .route("/images/{id}", delete(images::remove))
        .route("/pool", get(pool::get).put(pool::set))
        .route(
            "/pool/join",
            post(pool::start_joining).delete(pool::stop_joining),
        )
        .route("/pool/leave", post(pool::leave))
        .route("/pool/allow", post(pool::allow))
        .route("/pool/workers", post(pool::add))
        .route(
            "/pool/workers/{id}",
            put(pool::move_worker).delete(pool::remove),
        )
        .route("/pool/workers/{id}/do/{*path}", any(pool::command))
        .route("/sleep", get(idle::get).put(idle::set))
        .route("/agentworld", get(agentworld::get).put(agentworld::set))
        .route("/agentworld/pause", post(agentworld::pause))
        .route("/folding", get(folding::get).put(folding::set))
        .route("/folding/pause", post(folding::pause))
        .route("/folding/link", put(folding::link))
        .route("/switching", get(switch::get).put(switch::set))
        .route("/second", get(second::get).put(second::set))
        .route("/iommu", get(iommu::get).put(iommu::set))
        .route("/updates", get(updates::get))
        .route("/updates/check", post(updates::check))
        .route("/updates/patches", put(updates::set_patches))
        .route("/updates/{id}/install", post(updates::install))
        .route("/updates/{id}/back", post(updates::back))
        .route("/updates/{id}/cancel", post(updates::cancel))
        .route("/logs", get(logs::get).delete(logs::clear))
        .route("/logs/report", get(logs::report))
        .route("/alerts/{id}/dismiss", post(machine::dismiss))
        .route("/metrics", get(machine::metrics))
        .route("/update-check", post(check::answer))
        .route("/bench", get(bench::get).post(bench::start))
        .route("/bench/{id}", delete(bench::remove))
        .route("/bench/{id}/{action}", post(bench::act))
        .route(
            "/speed",
            get(speed::get).post(speed::start).delete(speed::clear),
        )
        .route(
            "/tune",
            get(tune::get).post(tune::start).delete(tune::dismiss),
        )
        .route("/tune/stop", post(tune::stop))
        .route("/tune/undo", post(tune::undo))
        .route("/self-test", get(selftest::get).post(selftest::start))
        .route("/making", get(making::get))
        .route("/making/{id}", get(making::read).delete(making::remove))
        .route("/jobs/{id}/{action}", post(jobs::act))
        .route("/jobs/{id}", delete(jobs::clear))
        .route("/adapters", get(adapters::get).post(adapters::add))
        .route("/adapters/search", get(adapters::search))
        .route("/adapters/repo", get(adapters::repo))
        .route(
            "/adapters/{id}",
            put(adapters::set).delete(adapters::remove),
        )
        .route(
            "/shares/{id}/adapters",
            get(adapters::on_a_share).post(adapters::copy),
        )
        .route("/models", get(models::get))
        .route("/models/from", get(sources::get).put(sources::change))
        .route("/models/accept", post(accept::accept))
        .route("/models/terms", get(models::terms))
        .route("/models/search", get(models::search))
        .route("/models/makers", get(models::makers))
        .route("/models/popular", get(models::popular))
        .route("/models/repo", get(models::repo))
        .route("/models/download", post(models::download))
        .route("/models/check", post(newer::check))
        .route("/models/{id}", delete(models::remove))
        .route("/models/{id}/update", post(newer::update))
        .route("/models/{id}/back", post(newer::back))
        .route("/models/{id}/previous", delete(newer::forget))
        .route("/shares", get(shares::get).put(shares::save))
        .route("/usb", get(usb::get))
        .route("/usb/{id}/{action}", post(usb::act))
        .route("/shares/{id}", delete(shares::remove))
        .route("/shares/{id}/models", get(copies::models))
        .route("/shares/{id}/send", post(sends::begin))
        .route("/shares/{id}/send/check", post(sends::check))
        .route("/shares/{id}/copy", post(copies::begin))
        .route("/engines/{id}", get(engines::get))
        .route("/engines/{id}/estimate", post(engines::estimate_route))
        .route("/engines/{id}/config", put(engines::set_config))
        .route("/engines/{id}/use", post(engines::use_model))
        .route("/engines/{id}/go-back", post(engines::go_back))
        .route("/engines/{id}/saves", post(recall::save))
        .route("/engines/{id}/saves/{save}", delete(recall::forget))
        .route("/failed-start/dismiss", post(recall::seen))
        .route("/failed-start/retry", post(recall::retry))
        .route("/engines/{id}/logs", get(engines::logs))
        .route("/engines/{id}/command", get(engines::command))
        .route(
            "/engines/{id}/install",
            post(installed::install_route).delete(installed::cancel_route),
        )
        .route(
            "/engines/{id}/uninstall",
            get(installed::preview).post(installed::uninstall_route),
        )
        .route("/engines/{id}/{action}", post(engines::act))
        .route("/websearch", get(websearch::get).put(websearch::set))
        .route("/websearch/try", post(websearch::try_search))
        .route("/docs", get(docs::get).put(docs::set))
        .route("/docs/libraries", post(docs::add))
        .route("/docs/libraries/{id}", delete(docs::remove))
        .route("/docs/check", post(docs::check))
        .route("/docs/failed", delete(docs::dismiss))
        .route("/docs/asked/{id}", post(docs::answer))
        .layer(middleware::from_fn(same_page))
        .fallback(|| async {
            Fail(
                StatusCode::NOT_FOUND,
                "halOS doesn't know that address.".into(),
            )
        });
    let index = app.env.ui.join("index.html");
    let pages = ServeDir::new(&app.env.ui).fallback(ServeFile::new(index));
    Router::new()
        .nest("/api", api)
        .route("/metrics", get(machine::prometheus))
        .route("/.well-known/acme-challenge/{token}", get(https::answer))
        // Ollama's API, for apps that speak only that.
        .merge(ollama::routes())
        // The model API is the rest of /v1. These are halOS's own.
        .route(
            "/v1/memories",
            get(memories::app_list).post(memories::app_add),
        )
        .route(
            "/v1/memories/{id}",
            get(memories::app_read)
                .put(memories::app_change)
                .delete(memories::app_remove),
        )
        .route("/v1/mcp", post(mcp::post))
        .route("/v1/web/search", post(websearch::app_search))
        .route("/v1/web/read", post(websearch::app_read))
        .route(
            "/v1/{*path}",
            any(gateway::pass).layer(DefaultBodyLimit::disable()),
        )
        .layer(middleware::from_fn_with_state(
            app.clone(),
            auth::near_until_password,
        ))
        .fallback_service(pages)
        .layer(middleware::from_fn(safe_headers))
        // Outside all of the above, which reads who is asking.
        .layer(middleware::from_fn_with_state(app.clone(), proxy::through))
        .with_state(app)
}

/// halOS's own page sends this with every request. A page of another site would have to ask
/// before it may add it, and halOS never says yes.
pub const OWN_PAGE: &str = "x-halos";

/// Only halOS's own page may change something with the browser's sign-in. A browser sends the
/// sign-in along from pages at other ports of this address too, such as an engine's own, and
/// from pages at names beside this one.
async fn same_page(req: Request, next: Next) -> Response {
    if !req.method().is_safe() && !from_own_page(req.headers()) {
        return not_own_page().into_response();
    }
    next.run(req).await
}

pub fn not_own_page() -> Fail {
    Fail(
        StatusCode::FORBIDDEN,
        "This request doesn't come from halOS's own page. Load the page again, then try once more."
            .into(),
    )
}

pub fn from_own_page(headers: &HeaderMap) -> bool {
    headers.contains_key(OWN_PAGE) && !from_other_port(headers)
}

fn from_other_port(headers: &HeaderMap) -> bool {
    let text = |h| headers.get(h).and_then(|v| v.to_str().ok());
    let (Some(origin), Some(host)) = (text(header::ORIGIN), text(header::HOST)) else {
        return false;
    };
    let from = origin.split_once("://").map_or(origin, |(_, a)| a);
    let name = |a: &str| a.rsplit_once(':').map_or(a, |(n, _)| n).to_lowercase();
    // Another name is a proxy in front of halOS. The browser holds back the sign-in from other
    // sites by itself.
    !from.eq_ignore_ascii_case(host) && name(from) == name(host)
}

/// The pages load nothing from elsewhere, and no script that isn't one of their files.
/// `connect-src` allows `http:` only so the Network page can poll halOS at a new LAN address
/// (`ui/src/pages/network.tsx`, `Moving`) before navigating there to keep an address change, and
/// `blob:` so the 3D viewer can read locally created object URLs (`ui/src/turn3d.tsx`). Over HTTPS
/// the Network page skips that `http:` probe.
const POLICY: &str = "default-src 'self'; img-src 'self' data: blob:; font-src 'self' data:; \
     media-src 'self' blob:; style-src 'self' 'unsafe-inline'; connect-src 'self' http: blob:; object-src 'none'; \
     base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

async fn safe_headers(mut req: Request, next: Next) -> Response {
    let asset = req.uri().path().starts_with("/assets/");
    let api = ["/api/", "/v1/"]
        .iter()
        .any(|p| req.uri().path().starts_with(p));
    if !asset {
        // Every file of an installed halOS has the same date, so a page from before an update looks
        // unchanged by its date and size. Browsers get the page itself each time.
        for h in [header::IF_NONE_MATCH, header::IF_MODIFIED_SINCE] {
            req.headers_mut().remove(h);
        }
    }
    let mut r = next.run(req).await.into_response();
    let page = |v: &HeaderValue| v.as_bytes().starts_with(b"text/html");
    // A file of another version isn't here. The page in its place must not be kept as that file.
    let missing = asset && r.headers().get(header::CONTENT_TYPE).is_some_and(page);
    if missing {
        r = StatusCode::NOT_FOUND.into_response();
    }
    let h = r.headers_mut();
    if !h.contains_key(header::CONTENT_SECURITY_POLICY) {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(POLICY),
        );
    }
    let mut set = |k, v| h.insert(k, HeaderValue::from_static(v));
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::X_FRAME_OPTIONS, "DENY");
    set(header::REFERRER_POLICY, "no-referrer");
    if !asset || missing {
        h.remove(header::ETAG);
        h.remove(header::LAST_MODIFIED);
        // The page itself changes with an update; its assets have their hash in the name. What the
        // APIs answer is somebody's own, and no browser keeps it, so that nothing of it is there
        // after they sign out.
        let kept = if api { "no-store" } else { "no-cache" };
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static(kept));
    } else {
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
    }
    r
}

fn every(app: &Shared, time: Duration, work: fn(&Shared)) {
    let app = app.clone();
    std::thread::spawn(move || {
        loop {
            // One bad reading isn't a reason to stop looking.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&app)));
            std::thread::sleep(time);
        }
    });
}

async fn listen(variable: &str, port: u16) -> Result<TcpListener> {
    if let Ok(a) = std::env::var(variable) {
        let a: SocketAddr = a
            .parse()
            .with_context(|| format!("{variable} must be address:port"))?;
        return Ok(TcpListener::bind(a).await?);
    }
    // Every address, or only IPv4 where the kernel has no IPv6.
    match TcpListener::bind(("::", port)).await {
        Ok(l) => Ok(l),
        Err(_) => TcpListener::bind(("0.0.0.0", port))
            .await
            .with_context(|| format!("port {port} is in use")),
    }
}

async fn stopped() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("signals work");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    https::prepare();
    let app: Shared = Arc::new(App::new(Env::read())?);
    let start = app.clone();
    tokio::task::spawn_blocking(move || {
        if start.env.fake_files {
            wait_for_stand_in(&start);
        }
        shares::clean_up();
        idle::load(&start);
        jobs::own_folders(&start);
        engines::first_look(&start);
        jobs::load(&start);
        pool::load(&start);
        selftest::recover(&start);
        tune::recover(&start);
        if let Err(e) = https::load(&start) {
            eprintln!("halosd: {e:#}");
        }
    })
    .await?;
    // Not waited for: bringing the old network settings back can take a while.
    let start = app.clone();
    std::thread::spawn(move || network::at_start(&start));
    // At once, and then now and then: old versions of the engines go.
    every(&app, Duration::from_secs(3600), installed::tidy);
    every(&app, Duration::from_secs(2), |a| {
        engines::watch(a);
        newer::revert_failed(a);
        updates::due(a);
        check::tick(a);
        // Unlocked at the display since the last look: go on with the downloads.
        static OPEN: AtomicBool = AtomicBool::new(true);
        let open = a.env.open();
        if !OPEN.swap(open, Ordering::Relaxed) && open {
            jobs::load(a);
            pool::load(a);
            selftest::recover(a);
            app::logged("reading the HTTPS certificate", https::load(a));
        }
    });
    pool::settle(&app).await;
    // While developing only when asked for, like HTTPS.
    if !app.env.dev() || std::env::var("HALOS_LISTEN_NEXUS").is_ok() {
        app::logged(
            "downloads through halOS Nexus",
            pool::closed::listen(app.clone()).await,
        );
    }
    apps::settle(&app).await;
    // A code runs out, and a removed user takes their apps along.
    let kept = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            apps::settle(&kept).await;
        }
    });
    tokio::spawn(pool::watch_workers(app.clone()));
    machine::load_history(&app);
    every(&app, Duration::from_secs(30 * 60), |a| {
        machine::save_history(a)
    });
    every(&app, Duration::from_secs(2), |a| {
        machine::sample(a);
        own::sample(a);
        updates::note_power(a);
    });
    every(&app, Duration::from_secs(10 * 60), |a| health::look(a));
    every(&app, Duration::from_secs(60 * 60), |a| {
        std::thread::sleep(Duration::from_secs(90));
        costs::due(a);
    });
    every(&app, Duration::from_secs(5 * 60), |a| {
        // First, so that the network has time to come up.
        std::thread::sleep(Duration::from_secs(60));
        autosave::look(a);
    });
    every(&app, Duration::from_secs(12 * 3600), |a| {
        // Not at once: the network may not be up yet.
        let wait = if a.env.dev() { 1 } else { 45 };
        std::thread::sleep(Duration::from_secs(wait));
        for r in [
            updates::look(a),
            updates::install_patch(a),
            loom::look(a),
            newer::look(a),
        ] {
            if let Err(e) = r {
                eprintln!("halosd: {e:#}");
            }
        }
    });
    every(&app, Duration::from_secs(6 * 3600), |a| {
        std::thread::sleep(Duration::from_secs(60));
        https::keep_fresh(a);
    });
    every(&app, Duration::from_secs(60), |a| {
        let send = |a: &Shared| {
            mail::look(a);
            phone::look(a);
            webhook::look(a);
        };
        send(a);
        // While developing nobody waits for a minute.
        while a.env.dev() {
            std::thread::sleep(Duration::from_secs(1));
            send(a);
        }
    });
    every(&app, Duration::from_secs(1), |a| a.jobs.measure());
    every(&app, Duration::from_secs(5), idle::look);
    every(&app, Duration::from_secs(2), second::look);
    folding::load(&app);
    every(&app, Duration::from_secs(5), folding::look);
    tokio::spawn(agentworld::run(app.clone()));
    every(&app, Duration::from_secs(30), |a| {
        a.tidy();
        shares::rest(a);
    });

    // What ComfyUI made, and whether it still runs.
    every(&app, Duration::from_secs(10), comfyui::look);
    every(&app, Duration::from_secs(10), websearch::look);
    every(&app, Duration::from_secs(3600), docs::look);
    // While developing only when asked for, like HTTPS.
    if comfyui::offered(&app) && (!app.env.dev() || std::env::var("HALOS_LISTEN_COMFY").is_ok()) {
        match listen("HALOS_LISTEN_COMFY", comfyui::PORT).await {
            Ok(l) => {
                let app = app.clone();
                tokio::spawn(async move {
                    if let Err(e) = comfyui::gate(app, l).await {
                        eprintln!("halosd: ComfyUI can't be opened: {e:#}");
                    }
                });
            }
            Err(e) => eprintln!("halosd: ComfyUI can't be opened: {e:#}"),
        }
    }

    let l = listen("HALOS_LISTEN", 80).await?;
    println!("halosd: listening on {}", l.local_addr()?);
    let pages = routes(app.clone());
    // While developing only when asked for. Pages without HTTPS matter more than HTTPS.
    if !app.env.dev() || std::env::var("HALOS_LISTEN_TLS").is_ok() {
        match listen("HALOS_LISTEN_TLS", 443).await {
            Ok(l) => {
                let (app, pages) = (app.clone(), pages.clone());
                tokio::spawn(async move {
                    if let Err(e) = https::serve(app, l, pages).await {
                        eprintln!("halosd: HTTPS stopped: {e:#}");
                    }
                });
            }
            Err(e) => eprintln!("halosd: no HTTPS: {e:#}"),
        }
    }
    let to_https = middleware::from_fn_with_state(app.clone(), https::by_name);
    let pages = pages.layer(to_https);
    let proxies = app.clone();
    let server = serve::serve(
        l,
        pages,
        |c, from| Visitor::new(from, c.local_addr()),
        move |from| stands_for_many(&proxies, from),
    );
    tokio::select! {
        _ = server => {}
        _ = stopped() => {}
    }
    app.tidy();
    machine::save_history(&app);
    // Downloads stop where they are and go on from there at the next start.
    std::process::exit(0)
}

/// This machine itself and a listed reverse proxy: many visitors come from there.
fn stands_for_many(app: &app::App, from: std::net::IpAddr) -> bool {
    from.is_loopback() || app.web(|w| w.proxy.lists(from)).unwrap_or(false)
}

fn wait_for_stand_in(app: &Shared) {
    for _ in 0..50 {
        let host = app.env.hugging_face.trim_start_matches("http://");
        if std::net::TcpStream::connect(host).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if let Err(e) = app.learn_fake_files() {
        eprintln!("halosd: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version is A.B.C, each part one digit: after 0.3.9 comes 0.4.0.
    #[test]
    fn version_parts_have_one_digit() {
        let parts: Vec<&str> = env!("CARGO_PKG_VERSION").split('.').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.len() == 1), "{parts:?}");
    }

    #[test]
    fn only_the_own_page_changes_something() {
        let from = |with: &[(&'static str, &str)]| {
            let mut m = HeaderMap::new();
            for (k, v) in with {
                m.insert(*k, v.parse().unwrap());
            }
            from_own_page(&m)
        };
        let host = ("host", "halos.example.org");
        assert!(from(&[host, (OWN_PAGE, "1")]));
        assert!(from(&[
            host,
            (OWN_PAGE, "1"),
            ("origin", "https://HALOS.example.org")
        ]));
        // A proxy in front of halOS has another name.
        assert!(from(&[
            ("host", "127.0.0.1:8080"),
            (OWN_PAGE, "1"),
            ("origin", "https://ai.example.org")
        ]));
        // A form on any other page comes without it, whatever its name.
        assert!(!from(&[host]));
        assert!(!from(&[host, ("origin", "http://halos.example.org")]));
        assert!(!from(&[host, ("origin", "http://other.example.org")]));
        // An engine's own page, at another port of this name.
        assert!(!from(&[
            host,
            (OWN_PAGE, "1"),
            ("origin", "http://halos.example.org:8731")
        ]));
    }
    /// Every address in `routes`, as written there.
    fn addresses() -> Vec<String> {
        let source = include_str!("main.rs");
        let table = source.split("\nfn routes(").nth(1).unwrap();
        let table = table.split("\n}\n").next().unwrap();
        let mark = [".route", "("].concat();
        let mut all: Vec<String> = Vec::new();
        for line in table.split(&mark).skip(1) {
            let path = line.trim_start().strip_prefix('"').unwrap();
            let path = path.split('"').next().unwrap();
            let own = ["/v1", "/metrics", "/.well-known"];
            let whole = if own.iter().any(|o| path.starts_with(o)) {
                path.to_owned()
            } else {
                format!("/api{path}")
            };
            // A part in braces stands for any name, and the rest of the model API for any path.
            let parts = whole.split('/').map(|p| match p {
                "{*path}" => "chat/completions",
                p if p.starts_with('{') => "x",
                p => p,
            });
            all.push(parts.collect::<Vec<_>>().join("/"));
        }
        // The route table writes its addresses one on a line. Fewer means this reads it wrongly.
        assert!(all.len() > 150, "{}", all.len());
        all
    }

    /// What answers somebody who hasn't signed in. All of it is listed here, so that a new address
    /// is closed unless somebody opens it on purpose.
    const FOR_ALL: [(&str, &str); 12] = [
        ("GET", "/api/session"),
        ("GET", "/api/glance"),
        ("POST", "/api/setup"),
        ("POST", "/api/login"),
        ("POST", "/api/logout"),
        ("POST", "/api/unlock"),
        ("POST", "/api/login/passkey"),
        ("POST", "/api/login/passkey/finish"),
        ("GET", "/.well-known/acme-challenge/x"),
        // The code of an invite link stands for the admin who made it.
        ("POST", "/api/invite"),
        ("POST", "/api/invite/accept"),
        // Its code stands for the admin who changed the network settings.
        ("POST", "/api/network/keep/x"),
    ];

    #[tokio::test]
    async fn no_address_answers_without_a_sign_in_unless_it_is_listed() {
        use tower::ServiceExt as _;
        let app = idle::test_app("routes-closed");
        app.change_web(|w| {
            w.admin = Some(auth::test_user().password);
            Ok(())
        })
        .unwrap();
        let routes = routes(app);
        let from = std::net::SocketAddr::from(([127, 0, 0, 1], 50000));
        let mut open = Vec::new();
        for path in addresses() {
            for method in ["GET", "POST", "PUT", "DELETE"] {
                if FOR_ALL.contains(&(method, path.as_str())) {
                    continue;
                }
                let request = Request::builder()
                    .method(method)
                    .uri(&path)
                    .header(header::HOST, "halos.local")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(OWN_PAGE, "1")
                    .extension(axum::extract::ConnectInfo(visitor::Visitor::new(
                        from,
                        Ok(from),
                    )))
                    .body(axum::body::Body::from("{}"))
                    .unwrap();
                let status = routes.clone().oneshot(request).await.unwrap().status();
                let closed = [
                    StatusCode::UNAUTHORIZED,
                    StatusCode::FORBIDDEN,
                    StatusCode::METHOD_NOT_ALLOWED,
                ];
                if !closed.contains(&status) {
                    open.push(format!("{method} {path}: {status}"));
                }
            }
        }
        assert!(open.is_empty(), "{open:#?}");
    }
}
