//! Lets an engine that nobody uses sleep: it stops and gives its memory back, and the next request
//! for the model starts it again. Off until an admin sets a time.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::{Stream, StreamExt};
use halos::engine::Engine;
use halos::system;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, Fail, blocking, lock, now, refuse};
use crate::auth::Admin;
use crate::room::{Room, Rooms};
use crate::{Shared, engines, machine, selftest, speed};

/// The longest time that can be set, in minutes: a week.
const LONGEST: u64 = 7 * 24 * 60;
/// How often a streamed answer says that it is still coming. Apps and proxies give up on silence.
const SIGN_OF_LIFE: Duration = Duration::from_secs(10);
/// A start takes minutes. This is for one that never ends, such as with a download that hangs.
const PATIENCE: Duration = Duration::from_secs(45 * 60);
/// The most a request may hold while it waits for the model: a long talk with pictures.
const LARGEST: usize = 32 << 20;
/// How long a client may take to send a request that waits.
const SENDING: Duration = Duration::from_secs(60);

/// What is known of the engine while it sleeps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Nap {
    engine: String,
    pub model_name: String,
    pub context: Option<u64>,
    /// The engine's own answer to /v1/models.
    pub models: Value,
    pub since: u64,
}

#[derive(Default)]
struct Now {
    /// Requests that the engine works on, or that wait for it.
    inside: usize,
    last_use: u64,
    asleep: Option<Nap>,
    /// Its container is being stopped.
    stopping: bool,
    /// Requests may wait for the start that is going on.
    waking: bool,
}

/// The order of the two locks: whoever holds the engine's `live` may take `now`, as
/// `engines::keep` does. Never the other way round: nothing here asks engines.rs for anything
/// while it holds `now`, or the two would wait for each other for good.
#[derive(Default)]
pub struct Idle {
    now: Mutex<Now>,
    /// What the requests that wait for the model hold.
    held: Rooms,
}

/// A request that keeps the engine awake until it is over.
pub struct Inside {
    app: Arc<App>,
    /// Asking which models there are is no use of them. Apps do it all day.
    counts: bool,
}

impl Drop for Inside {
    fn drop(&mut self) {
        let mut n = lock(&self.app.idle.now);
        n.inside -= 1;
        if self.counts {
            n.last_use = now();
        }
    }
}

fn is_list(method: &Method, path: &str) -> bool {
    method == Method::GET && (path == "/v1/models" || path.starts_with("/v1/models/"))
}

pub fn enter(app: &Shared, method: &Method, path: &str) -> Inside {
    lock(&app.idle.now).inside += 1;
    if !is_list(method, path) {
        crate::folding::interrupt(app);
    }
    Inside {
        app: app.clone(),
        counts: !is_list(method, path),
    }
}

/// How many requests are at the engine or wait for it, and when the last one was.
pub(crate) fn used(app: &App) -> (usize, u64) {
    let n = lock(&app.idle.now);
    (n.inside, n.last_use)
}

/// None while it doesn't sleep.
pub fn nap(app: &App, engine: &str) -> Option<Nap> {
    let n = lock(&app.idle.now);
    n.asleep.clone().filter(|a| a.engine == engine)
}

pub fn asleep(app: &App) -> bool {
    lock(&app.idle.now).asleep.is_some()
}

/// A request woke it and the start isn't over. It begins a moment after the sleep ends.
pub fn waking(app: &App) -> bool {
    lock(&app.idle.now).waking
}

/// While halOS puts it to sleep, what the container does says nothing.
pub fn stopping(app: &App) -> bool {
    lock(&app.idle.now).stopping
}

/// Not in the encrypted area: after a restart of the machine the engine starts as always, but a
/// new halosd must know why it doesn't run.
fn file(app: &App) -> PathBuf {
    if app.env.dev() {
        app.env.secure.join("asleep.json")
    } else {
        PathBuf::from(system::RUN).join("asleep.json")
    }
}

pub fn load(app: &App) {
    let nap = fs::read(file(app))
        .ok()
        .and_then(|t| serde_json::from_slice::<Nap>(&t).ok());
    let mut n = lock(&app.idle.now);
    n.last_use = now();
    n.asleep = nap;
}

/// It was started or stopped, by whomever.
pub fn over(app: &App, waking: bool) {
    let mut n = lock(&app.idle.now);
    if n.asleep.take().is_some() {
        let _ = fs::remove_file(file(app));
        n.waking = waking;
    }
    n.last_use = now();
}

/// The start that requests waited for has ended, well or not.
pub fn awake(app: &App) {
    lock(&app.idle.now).waking = false;
}

/// Whether nobody has used the engine for `time` seconds. `since` is when it was ready.
fn due(n: &Now, since: Option<u64>, time: u64, at: u64) -> bool {
    let from = n.last_use.max(since.unwrap_or(0));
    n.inside == 0 && at.saturating_sub(from) >= time
}

/// The same, asked from outside. The engine is asked first: see the order at `Idle`.
pub(crate) fn quiet(app: &App, time: u64) -> bool {
    let since = engines::running_since(app);
    due(&lock(&app.idle.now), since, time, now())
}

/// Whether the engine works for somebody. What the model does for Agent World is nobody's use of
/// the machine: it keeps the engine from sleeping no more than it stops Folding@home.
pub(crate) fn in_use(app: &App) -> bool {
    machine::busy(app) && !crate::agentworld::asking(app)
}

/// Puts the engine to sleep once its time is over. Called every few seconds.
pub fn look(app: &Shared) {
    let Ok(minutes) = app.web(|w| w.sleep_minutes) else {
        return;
    };
    // While developing nobody waits for minutes.
    let time = minutes * if app.env.dev() { 1 } else { 60 };
    let Some((e, _)) = engines::running(app).filter(|_| time > 0) else {
        return;
    };
    if in_use(app) || speed::runs(app) || crate::bench::runs(app) || selftest::runs(app) {
        lock(&app.idle.now).last_use = now();
        return;
    }
    if quiet(app, time) && put_to_sleep(app, &e, time) {
        println!("halosd: {} sleeps after {minutes} minutes", e.name);
    }
}

/// Stops the running engine `e` as asleep, if nobody has used it for `time` seconds. True: it
/// sleeps now.
pub(crate) fn put_to_sleep(app: &App, e: &Engine, time: u64) -> bool {
    let Some(models) = engines::models_list(app, e) else {
        return false;
    };
    let nap = Nap {
        engine: e.id.clone(),
        model_name: engines::name_in(&models).unwrap_or_default(),
        context: engines::context_in(&models),
        models,
        since: now(),
    };
    engines::put_to_sleep(app, || {
        // From here on a request either came before, and it stays awake, or it wakes it.
        let since = engines::running_since(app);
        let mut n = lock(&app.idle.now);
        if !due(&n, since, time, now()) {
            return false;
        }
        n.asleep = Some(nap.clone());
        n.stopping = true;
        // Before the engine stops: a restart of halosd in between must not take it for stopped.
        let text = serde_json::to_vec(&nap).unwrap_or_default();
        if let Err(err) = system::write_file(&file(app), &text, 0o600) {
            eprintln!("halosd: can't note that {} sleeps: {err:#}", e.name);
        }
        true
    });
    std::mem::take(&mut lock(&app.idle.now).stopping)
}

/// Answers from what the engine said before it fell asleep. None: this needs the engine.
pub fn answer(app: &App, method: &Method, path: &str) -> Option<Response> {
    if !is_list(method, path) {
        return None;
    }
    let models = lock(&app.idle.now).asleep.as_ref()?.models.clone();
    let Some(id) = path.strip_prefix("/v1/models/") else {
        return Some(Json(models).into_response());
    };
    let one = models["data"]
        .as_array()
        .and_then(|d| d.iter().find(|m| m["id"].as_str() == Some(id)));
    Some(match one {
        Some(m) => Json(m.clone()).into_response(),
        None => Fail(StatusCode::NOT_FOUND, "There is no such model.".into()).into_response(),
    })
}

/// Whether the engine sleeps or wakes up, so that a request has to wait.
pub fn must_wait(app: &App) -> bool {
    let n = lock(&app.idle.now);
    n.asleep.is_some() || n.waking
}

/// Starts the engine if it sleeps and nobody did so yet. It doesn't wait for it.
pub async fn rouse(app: &Shared) -> Answer<()> {
    let nap = {
        let mut n = lock(&app.idle.now);
        let nap = n.asleep.take();
        n.waking |= nap.is_some();
        nap
    };
    if let Some(nap) = nap {
        let app = app.clone();
        blocking(move || {
            let _ = fs::remove_file(file(&app));
            println!("halosd: a request wakes {}", nap.engine);
            // Not `launch`: an app's request downloads nothing that was uninstalled.
            engines::begin(&app, &nap.engine)
                .map(|_| ())
                .inspect_err(|_| awake(&app))
        })
        .await?;
    }
    Ok(())
}

/// Wakes the engine if nobody did yet, and waits until it answers.
pub async fn wake(app: &Shared) -> Answer<()> {
    rouse(app).await?;
    let end = tokio::time::Instant::now() + PATIENCE;
    while tokio::time::Instant::now() < end {
        // In this order: it runs before the waking is over.
        let waking = lock(&app.idle.now).waking;
        if engines::running(app).is_some() {
            return Ok(());
        }
        if !waking {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    // Why it failed can hold a line of the engine's log, which is for admins.
    refuse(
        StatusCode::SERVICE_UNAVAILABLE,
        "The model slept and couldn't start again. An admin can see why in halOS.",
    )
}

fn too_large() -> Response {
    Fail(
        StatusCode::PAYLOAD_TOO_LARGE,
        "This is too much to send while the model wakes up. Try again in a few minutes.".into(),
    )
    .into_response()
}

/// With the time after which an app may try again.
fn no_room() -> Response {
    let text = "Too many requests wait for the model to wake up. Try again in a minute.";
    let fail = Fail(StatusCode::SERVICE_UNAVAILABLE, text.into());
    ([(header::RETRY_AFTER, "30")], fail).into_response()
}

async fn read(body: Body, room: &mut Room) -> Result<Vec<u8>, Response> {
    let mut parts = body.into_data_stream();
    let mut all = Vec::new();
    while let Some(part) = parts.next().await {
        let part = part.map_err(|_| {
            Fail(StatusCode::BAD_REQUEST, "The request broke off.".into()).into_response()
        })?;
        if all.len() + part.len() > LARGEST {
            return Err(too_large());
        }
        if !room.take(part.len()) {
            return Err(no_room());
        }
        all.extend_from_slice(&part);
    }
    Ok(all)
}

/// Reads a request to its end, since a client may not wait long with sending it. `who` is whose
/// share of the memory it takes, and `length` what the client says it will send. The memory
/// counts as held until the request is let go.
pub async fn whole(
    app: &Shared,
    who: Option<&str>,
    body: Body,
    length: Option<usize>,
) -> Result<Bytes, Response> {
    slowly(app, who, body, length, SENDING).await
}

async fn slowly(
    app: &Shared,
    who: Option<&str>,
    body: Body,
    length: Option<usize>,
    patience: Duration,
) -> Result<Bytes, Response> {
    if length.is_some_and(|l| l > LARGEST) {
        return Err(too_large());
    }
    let mut room = app.idle.held.room(who);
    let read = tokio::time::timeout(patience, read(body, &mut room)).await;
    let late = || {
        let text = "The request took too long to arrive while the model wakes up. Try again.";
        Fail(StatusCode::REQUEST_TIMEOUT, text.into()).into_response()
    };
    let all = read.map_err(|_| late())??;
    Ok(room.with(all))
}

pub fn wants_stream(body: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Ask {
        #[serde(default)]
        stream: bool,
    }
    serde_json::from_slice::<Ask>(body).is_ok_and(|a| a.stream)
}

/// An error in the middle of a stream, as the API that was asked would send it.
fn trouble(anthropic: bool, text: &str) -> Bytes {
    if anthropic {
        let e = json!({ "type": "error", "error": { "type": "api_error", "message": text } });
        format!("event: error\ndata: {e}\n\n").into()
    } else {
        let e = json!({ "error": { "message": text, "type": "server_error" } });
        format!("data: {e}\n\n").into()
    }
}

async fn error_text(r: Response) -> String {
    let status = r.status();
    let body = axum::body::to_bytes(r.into_body(), 1 << 20)
        .await
        .unwrap_or_default();
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    let said = [&v["error"]["message"], &v["error"], &v["message"]]
        .iter()
        .find_map(|t| t.as_str().map(str::to_owned));
    said.unwrap_or_else(|| format!("The engine refused this ({}).", status.as_u16()))
}

/// A streamed answer that begins at once and says that it is alive until the model is there.
/// Lines that start with a colon are comments, which every reader of such a stream skips. `note`
/// is what they say, and `then` makes the answer.
pub fn stream(
    anthropic: bool,
    note: &'static str,
    then: impl Future<Output = Answer<Response>> + Send + 'static,
) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, axum::Error>>(16);
    tokio::spawn(async move {
        let alive = || Ok(Bytes::from(format!(": {note}\n\n")));
        let mut then = std::pin::pin!(then);
        let answer = loop {
            // It fails once the client has left. An engine that wakes goes on all the same.
            if tx.send(alive()).await.is_err() {
                return;
            }
            tokio::select! {
                r = &mut then => break r,
                () = tokio::time::sleep(SIGN_OF_LIFE) => {}
            }
        };
        let text = match answer {
            Ok(r) if r.status().is_success() => {
                let mut parts = r.into_body().into_data_stream();
                while let Some(p) = parts.next().await {
                    if tx.send(p).await.is_err() {
                        return;
                    }
                }
                return;
            }
            Ok(r) => error_text(r).await,
            Err(e) => e.1,
        };
        let _ = tx.send(Ok(trouble(anthropic, &text))).await;
    });
    let mut r = Response::new(Body::from_stream(receive(rx)));
    let h = r.headers_mut();
    let mut set = |k, v| h.insert(k, HeaderValue::from_static(v));
    set(header::CONTENT_TYPE, "text/event-stream");
    set(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; sandbox",
    );
    set(header::HeaderName::from_static("x-accel-buffering"), "no");
    r
}

fn receive<T>(rx: tokio::sync::mpsc::Receiver<T>) -> impl Stream<Item = T> {
    futures_util::stream::unfold(rx, |mut rx| async { rx.recv().await.map(|x| (x, rx)) })
}

// ---- Routes ----

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    let agent_world = crate::agentworld::is_on(&app);
    app.web(|w| Json(json!({ "minutes": w.sleep_minutes, "agent_world": agent_world })))
}

#[derive(Deserialize)]
pub struct Set {
    minutes: u64,
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    crate::Body(b): crate::Body<Set>,
) -> Answer<Json<Value>> {
    if b.minutes > LONGEST {
        return refuse(StatusCode::BAD_REQUEST, "Choose a week at most.");
    }
    app.change_web(|w| {
        w.sleep_minutes = b.minutes;
        Ok(())
    })?;
    // The time counts from now, so that the page doesn't lose the model it shows.
    lock(&app.idle.now).last_use = now();
    Ok(Json(json!({})))
}

/// An App of its own in a new folder, with nothing in it.
#[cfg(test)]
pub(crate) fn test_app(name: &str) -> Shared {
    let mut env = crate::app::Env::read();
    env.secure = std::env::temp_dir().join(format!("halos-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&env.secure);
    fs::create_dir_all(&env.secure).unwrap();
    env.engine_dirs = vec![env.secure.join("engines")];
    env.models = env.secure.join("models");
    env.docs = env.secure.join("docs");
    env.web_socket = env.secure.join("web.sock");
    env.podman = Some("true".into());
    Arc::new(App::new(env).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::{FREE, TOGETHER};

    #[test]
    fn looking_at_the_engine_and_at_its_sleep_dont_wait_for_each_other() {
        let app = test_app("order");
        let (tx, rx) = std::sync::mpsc::channel();
        let end = std::time::Instant::now() + Duration::from_secs(1);
        for turn in 0..2 {
            let (app, tx) = (app.clone(), tx.clone());
            std::thread::spawn(move || {
                while std::time::Instant::now() < end {
                    if turn == 0 {
                        quiet(&app, 60);
                    } else {
                        engines::keep(&app, 0, &Default::default());
                    }
                }
                let _ = tx.send(());
            });
        }
        for _ in 0..2 {
            rx.recv_timeout(Duration::from_secs(20))
                .expect("the two wait for each other");
        }
    }

    fn a_nap() -> Nap {
        Nap {
            engine: "halogen".into(),
            model_name: "m".into(),
            context: Some(8192),
            models: json!({ "data": [{ "id": "m" }] }),
            since: 1,
        }
    }

    #[test]
    fn only_an_engine_that_nobody_uses_is_due() {
        let mut n = Now {
            last_use: 100,
            ..Default::default()
        };
        assert!(due(&n, None, 60, 160) && !due(&n, None, 60, 159));
        // It was ready later than it was last used: a start is no time without use.
        assert!(!due(&n, Some(150), 60, 160) && due(&n, Some(150), 60, 210));
        // The clock went back.
        assert!(!due(&n, None, 60, 50));
        n.inside = 1;
        assert!(!due(&n, None, 60, 100_000));
    }

    #[test]
    fn a_request_keeps_it_awake_until_it_is_over() {
        let app = test_app("inside");
        lock(&app.idle.now).last_use = 5;
        let list = enter(&app, &Method::GET, "/v1/models");
        let chat = enter(&app, &Method::POST, "/v1/chat/completions");
        assert_eq!(lock(&app.idle.now).inside, 2);
        assert!(!quiet(&app, 0));
        drop(list);
        assert_eq!(lock(&app.idle.now).last_use, 5, "a list is no use");
        assert!(!quiet(&app, 0));
        drop(chat);
        assert!(lock(&app.idle.now).last_use + 5 > now());
        assert!(quiet(&app, 0) && !quiet(&app, 60));
    }

    #[test]
    fn requests_wait_while_it_sleeps_or_wakes() {
        let app = test_app("wait");
        assert!(!must_wait(&app) && !asleep(&app));
        lock(&app.idle.now).asleep = Some(a_nap());
        assert!(must_wait(&app) && asleep(&app));
        assert!(nap(&app, "halogen").is_some() && nap(&app, "another").is_none());
        // A start: it sleeps no more, and requests wait until it is over.
        over(&app, true);
        assert!(!asleep(&app) && must_wait(&app));
        awake(&app);
        assert!(!must_wait(&app));
        // Stopped while it slept: nothing to wait for.
        lock(&app.idle.now).asleep = Some(a_nap());
        over(&app, false);
        assert!(!must_wait(&app));
        // A start of an engine that didn't sleep makes nobody wait.
        over(&app, true);
        assert!(!must_wait(&app));
    }

    #[test]
    fn a_sleeping_engine_still_lists_its_models() {
        let app = test_app("list");
        let status = |m: Method, p: &str| answer(&app, &m, p).map(|r| r.status());
        assert_eq!(status(Method::GET, "/v1/models"), None);
        lock(&app.idle.now).asleep = Some(a_nap());
        assert_eq!(status(Method::GET, "/v1/models"), Some(StatusCode::OK));
        assert_eq!(status(Method::GET, "/v1/models/m"), Some(StatusCode::OK));
        let none = Some(StatusCode::NOT_FOUND);
        assert_eq!(status(Method::GET, "/v1/models/another"), none);
        assert_eq!(status(Method::POST, "/v1/chat/completions"), None);
        assert_eq!(status(Method::GET, "/v1/props"), None);
    }

    #[test]
    fn a_new_start_of_halos_knows_that_it_sleeps() {
        let app = test_app("load");
        load(&app);
        assert!(!asleep(&app));
        fs::write(file(&app), serde_json::to_vec(&a_nap()).unwrap()).unwrap();
        load(&app);
        assert_eq!(nap(&app, "halogen").unwrap().model_name, "m");
        over(&app, false);
        assert!(!asleep(&app) && !file(&app).exists());
    }

    #[tokio::test]
    async fn nothing_wakes_when_no_engine_sleeps() {
        let app = test_app("wake");
        let e = wake(&app).await.unwrap_err();
        assert_eq!(e.0, StatusCode::SERVICE_UNAVAILABLE);
        assert!(!must_wait(&app));
    }

    #[tokio::test]
    async fn a_waiting_request_holds_only_so_much() {
        let app = test_app("room");
        let held = || app.idle.held.counted();
        let refused = |r: Result<Bytes, Response>| r.err().map(|r| r.status());
        let body = vec![0; FREE + 1000];
        let length = Some(body.len());
        let read = whole(&app, Some("a"), Body::from(body), length)
            .await
            .unwrap();
        assert_eq!((read.len(), held()), (FREE + 1000, 1000));
        drop(read);
        assert_eq!(held(), 0);
        // Too much, whether it says so or not.
        let large = Some(StatusCode::PAYLOAD_TOO_LARGE);
        let said = whole(&app, Some("a"), Body::empty(), Some(LARGEST + 1)).await;
        assert_eq!(refused(said), large);
        let unsaid = whole(&app, Some("a"), Body::from(vec![0; LARGEST + 1]), None).await;
        assert_eq!((refused(unsaid), held()), (large, 0));
        // Others hold nearly all there is.
        app.idle.held.fill(TOGETHER - 10);
        let fits = whole(&app, None, Body::from(vec![0; FREE + 10]), None).await;
        assert!(fits.is_ok() && held() == TOGETHER);
        drop(fits);
        let full = whole(&app, None, Body::from(vec![0; FREE + 11]), None)
            .await
            .err()
            .unwrap();
        assert_eq!(full.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(full.headers()[header::RETRY_AFTER], "30");
        assert_eq!(held(), TOGETHER - 10);
        // A small one still gets through.
        let small = whole(&app, Some("b"), Body::from(vec![0; 1000]), None).await;
        assert!(small.is_ok());
        // A client that never ends its request.
        let never = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
        let slow = slowly(
            &app,
            Some("a"),
            Body::from_stream(never),
            None,
            Duration::from_millis(20),
        )
        .await;
        assert_eq!(refused(slow), Some(StatusCode::REQUEST_TIMEOUT));
    }

    #[test]
    fn a_list_of_models_wakes_nobody() {
        assert!(is_list(&Method::GET, "/v1/models"));
        assert!(is_list(&Method::GET, "/v1/models/a"));
        assert!(!is_list(&Method::GET, "/v1/modelsx"));
        assert!(!is_list(&Method::POST, "/v1/models"));
    }

    #[test]
    fn streams_are_told_from_other_requests() {
        assert!(wants_stream(
            br#"{"model":"a","stream":true,"messages":[]}"#
        ));
        for no in [
            &b"{\"stream\":false}"[..],
            b"{}",
            b"",
            b"--boundary",
            b"[1]",
        ] {
            assert!(!wants_stream(no));
        }
    }

    #[test]
    fn trouble_reads_like_the_api_that_was_asked() {
        let t = |a| String::from_utf8(trouble(a, "No \"x\"").to_vec()).unwrap();
        assert!(t(true).starts_with("event: error\ndata: {"));
        let line = t(false);
        let v: Value = serde_json::from_str(line.trim().strip_prefix("data: ").unwrap()).unwrap();
        assert_eq!(v["error"]["message"], "No \"x\"");
    }
}
