//! ComfyUI, with the custom nodes its user adds (see halos::comfyui). halOS downloads, starts and
//! stops it, keeps what it makes under Artifacts, and stands in front of it: ComfyUI has no sign-in
//! of its own, so it is reached only through the gate here, which lets signed-in admins through.
//!
//! The gate has a port of its own, so that ComfyUI's pages and those of its custom nodes are not
//! halOS's pages to the browser. The sign-in cookie is sent to that port too, and stops here.

use std::collections::HashSet;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream as Std};
use std::os::unix::fs::{OpenOptionsExt as _, lchown};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result};
use axum::Json;
use axum::body::Body as Out;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use halos::comfyui;
use halos::system::{ADMIN, ENGINE_ID, run, write_file};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};

use crate::app::{Answer, App, Fail, blocking, lock, refuse};
use crate::artifacts::{self, Kind, New};
use crate::auth::{Admin, Someone};
use crate::made;
use crate::serve::{Most, Open};
use crate::{Body, Shared, engines, installed};

/// The port its gate answers on.
pub const PORT: u16 = 8188;
/// The largest file that is copied to Artifacts.
const LARGEST_OUTPUT: u64 = 200 << 20;

#[derive(Default)]
pub struct Comfy {
    /// One start, stop or removal at a time.
    pub(crate) turn: Mutex<()>,
}

/// What is kept, in the encrypted area.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// Stop the engine that chats while ComfyUI runs.
    free_memory: bool,
    /// The engine that was stopped for it, to start again.
    paused: Option<String>,
    /// Who started it last: what it makes is theirs.
    owner: String,
    /// Started without custom nodes.
    safe: bool,
    /// The outputs that were copied to Artifacts already, by name and time.
    kept: Vec<String>,
}

fn file(app: &App) -> PathBuf {
    app.env.secure.join("comfyui.json")
}

fn saved(app: &App) -> Saved {
    let read = fs::read(file(app)).ok();
    read.and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(app: &App, s: &Saved) -> Result<()> {
    write_file(&file(app), &serde_json::to_vec(s)?, 0o600)
}

/// Whether there is a ComfyUI to offer. With stand-ins it always is.
pub fn offered(app: &App) -> bool {
    app.env.dev() || comfyui::published()
}

fn data(app: &App) -> PathBuf {
    app.env.models.join(comfyui::HOME)
}

/// Its folders, made for the account that runs containers.
fn folders(app: &App) -> Result<PathBuf> {
    let data = data(app);
    // Before anything is made in it. A path without a slash at its end: with one, a link is followed.
    anyhow::ensure!(
        !fs::symlink_metadata(&data).is_ok_and(|m| m.is_symlink()),
        "{} isn't a folder",
        data.display()
    );
    fs::create_dir_all(&data)?;
    let inside = comfyui::FOLDERS.iter().map(|name| data.join(name));
    for at in std::iter::once(data.clone()).chain(inside) {
        if let Err(e) = fs::create_dir(&at)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e).with_context(|| format!("couldn't make {}", at.display()));
        }
        anyhow::ensure!(
            fs::symlink_metadata(&at)?.is_dir(),
            "{} isn't a folder",
            at.display()
        );
        if !app.env.dev() {
            lchown(&at, Some(ENGINE_ID), Some(ENGINE_ID))?;
        }
    }
    // Packages that halOS before 0.2.9 kept here can't be used from the new place. A link there
    // is left alone.
    let old = data.join(comfyui::OLD_VENV);
    if !app.env.dev() && fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir()) {
        fs::remove_dir_all(&old).with_context(|| format!("couldn't remove {}", old.display()))?;
    }
    Ok(data)
}

pub fn is_running(app: &App) -> bool {
    if !app.env.dev() {
        return comfyui::is_running();
    }
    let format = [
        "inspect",
        "--format",
        "{{.State.Status}}",
        comfyui::CONTAINER,
    ];
    run(engines::podman(app).args(format))
        .is_ok_and(|s| matches!(s.trim(), "running" | "created" | "restarting"))
}

/// Whether ComfyUI itself answers, which takes a while after its container starts.
fn answers() -> bool {
    let at = SocketAddr::from(([127, 0, 0, 1], comfyui::engine().port));
    let ask = || -> std::io::Result<bool> {
        let mut c = Std::connect_timeout(&at, Duration::from_millis(500))?;
        c.set_read_timeout(Some(Duration::from_secs(2)))?;
        c.write_all(b"GET /system_stats HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")?;
        let mut start = [0; 12];
        c.read_exact(&mut start)?;
        Ok(start.ends_with(b"200"))
    };
    ask().unwrap_or(false)
}

fn start_container(app: &App, safe: bool) -> Result<()> {
    let data = folders(app)?;
    if !app.env.dev() {
        return comfyui::start(&data, safe);
    }
    let e = comfyui::engine();
    let mut args: Vec<String> = ["run", "--detach", "--replace", "--name", comfyui::CONTAINER]
        .map(String::from)
        .into();
    args.push(format!(
        "--publish=127.0.0.1:{}:{}",
        e.port,
        comfyui::INSIDE
    ));
    args.extend(["--cap-drop=all", "--read-only"].map(String::from));
    for f in comfyui::FOLDERS {
        args.push(format!("--volume={}:/data/{f}:rw", data.join(f).display()));
    }
    // With stand-ins there is no volume, just a folder.
    let venv = data.join(comfyui::OLD_VENV);
    fs::create_dir_all(&venv)?;
    args.push(format!("--volume={}:/data/venv:rw", venv.display()));
    args.push(format!("--stop-signal={}", comfyui::STOP_SIGNAL));
    args.push(e.image.clone());
    args.extend(comfyui::args(safe).into_iter().map(String::from));
    run(engines::podman(app).args(&args))?;
    Ok(())
}

fn stop_container(app: &App) -> Result<()> {
    if !app.env.dev() {
        return comfyui::stop();
    }
    let args = ["rm", "--force", "--ignore", comfyui::CONTAINER];
    run(engines::podman(app).args(args))?;
    Ok(())
}

/// Stops it, and gives back what was stopped for it.
pub fn stop(app: &Shared) -> Result<()> {
    stop_container(app)?;
    crate::app::firewall(app, PORT, false);
    let mut s = saved(app);
    if let Some(id) = s.paused.take() {
        save(app, &s)?;
        // Unless the admin started something else meanwhile.
        if app.config()?.active.is_none() {
            engines::launch(app, &id).map_err(|f| anyhow::anyhow!(f.1))?;
        }
    }
    Ok(())
}

/// At the start of halOS, and now and then: the port is open while ComfyUI runs and only then, and
/// an engine that was stopped for it comes back once it is gone, such as after a restart.
pub fn look(app: &Shared) {
    if !offered(app) || !app.env.open() {
        return;
    }
    let Ok(_turn) = app.comfy.turn.try_lock() else {
        return;
    };
    if is_running(app) {
        keep_outputs(app);
    } else if saved(app).paused.is_some()
        && let Err(e) = stop(app)
    {
        eprintln!("halosd: ComfyUI: {e:#}");
    }
}

/// The custom nodes that are there, by the names of their folders and files.
fn nodes(app: &App) -> Vec<Value> {
    let all = fs::read_dir(data(app).join("custom_nodes"));
    let mut all: Vec<(String, u64)> = all
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let kind = e.file_type().ok()?;
            let is_node = kind.is_dir() || (kind.is_file() && name.ends_with(".py"));
            if !is_node || name.starts_with('.') || name.starts_with("__") {
                return None;
            }
            let time = e.metadata().ok()?.modified().ok()?;
            Some((name, time.duration_since(UNIX_EPOCH).ok()?.as_secs()))
        })
        .collect();
    all.sort_by_key(|(name, _)| name.to_lowercase());
    all.into_iter()
        .map(|(name, added)| json!({ "name": name, "added": added }))
        .collect()
}

/// The most output files that are remembered as copied.
const MOST_KEPT: usize = 5000;

/// What Artifacts can show, by a file's ending.
fn kind_of(ending: &str) -> Option<Kind> {
    match ending {
        "png" | "jpeg" | "webp" => Some(Kind::Picture),
        "mp4" | "webm" => Some(Kind::Video),
        "wav" | "mp3" | "flac" => Some(Kind::Sound),
        _ => None,
    }
}

/// Copies what ComfyUI made to the Artifacts of who started it. The folder holds whatever custom
/// nodes put there, so only plain files are read, never through a link.
fn keep_outputs(app: &App) {
    let mut s = saved(app);
    let owner = if s.owner.is_empty() { ADMIN } else { &s.owner };
    let owner = owner.to_owned();
    let Ok(all) = fs::read_dir(data(app).join("output")) else {
        return;
    };
    let mut here = HashSet::new();
    let known: HashSet<String> = s.kept.iter().cloned().collect();
    let mut changed = false;
    for e in all.flatten() {
        let Some((key, path, ending, size)) = output(&e) else {
            continue;
        };
        here.insert(key.clone());
        // A custom node can fill the folder: only so many are remembered, and the rest are left.
        if known.contains(&key) || s.kept.len() >= MOST_KEPT {
            continue;
        }
        let Some(kind) = kind_of(&ending) else {
            continue;
        };
        if size <= LARGEST_OUTPUT
            && let Ok(bytes) = read_plain(&path)
        {
            let title = e.file_name().to_string_lossy().into_owned();
            let new = New {
                kind,
                title: &title,
                model: "ComfyUI",
                ending: &ending,
                r#ref: "",
                took: None,
            };
            // Full Artifacts: the file stays in ComfyUI's folder, and is tried again later.
            if artifacts::keep(app, &owner, new, &bytes).is_err() {
                continue;
            }
        }
        let made = match kind {
            Kind::Picture => Some(made::Kind::Picture),
            Kind::Video => Some(made::Kind::Video),
            Kind::Mesh => Some(made::Kind::Mesh),
            Kind::Music => Some(made::Kind::Music),
            Kind::Sound => Some(made::Kind::Sound),
            Kind::Speech => Some(made::Kind::Speech),
            Kind::Document => None,
        };
        if let Some(made) = made {
            made::found(app, &owner, made, "ComfyUI");
        }
        s.kept.push(key);
        changed = true;
    }
    // Names of files that are gone needn't be remembered.
    let before = s.kept.len();
    s.kept.retain(|k| here.contains(k));
    if (changed || s.kept.len() != before)
        && let Err(e) = save(app, &s)
    {
        eprintln!("halosd: ComfyUI: {e:#}");
    }
}

/// A finished file: what tells it apart, where it is, its ending and size.
fn output(e: &fs::DirEntry) -> Option<(String, PathBuf, String, u64)> {
    let meta = e.metadata().ok().filter(|m| m.is_file())?;
    let time = meta.modified().ok()?;
    // Still being written.
    if time.elapsed().ok()? < Duration::from_secs(5) {
        return None;
    }
    let name = e.file_name().into_string().ok()?;
    let ending = Path::new(&name).extension()?.to_str()?.to_lowercase();
    let ending = if ending == "jpg" {
        "jpeg".into()
    } else {
        ending
    };
    let time = time.duration_since(UNIX_EPOCH).ok()?.as_millis();
    Some((format!("{name}/{time}"), e.path(), ending, meta.len()))
}

fn read_plain(path: &Path) -> std::io::Result<Vec<u8>> {
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    f.take(LARGEST_OUTPUT).read_to_end(&mut bytes)?;
    Ok(bytes)
}

// ---- Routes ---------------------------------------------------------------------------------------

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let s = saved(&app);
        let running = is_running(&app);
        let state = match running {
            false => "off",
            true if answers() => "ready",
            true => "starting",
        };
        let engine = comfyui::engine();
        let mut out = json!({ "offered": offered(&app), "version": engine.version, "state": state,
            "safe": running && s.safe, "free_memory": s.free_memory, "paused": s.paused.is_some(),
            "nodes": nodes(&app), "port": PORT });
        installed::describe(&app, comfyui::ID, &mut out);
        Ok(Json(out))
    })
    .await
}

#[derive(Deserialize)]
pub struct Agreed {
    /// The warning about custom nodes was read.
    agreed: bool,
}

pub async fn install(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<Agreed>,
) -> Answer<Json<Value>> {
    blocking(move || {
        usable(&app)?;
        if !b.agreed {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Read the warning about custom nodes first.",
            );
        }
        installed::install(&app, Arc::new(comfyui::engine()))?;
        Ok(Json(json!({})))
    })
    .await
}

/// Its models and nodes are kept on the models' drive, and its gate needs a password to check.
fn usable(app: &App) -> Answer<()> {
    if !offered(app) {
        return refuse(StatusCode::NOT_FOUND, "This halOS has no ComfyUI yet.");
    }
    if crate::live::in_memory(app) {
        return refuse(
            StatusCode::CONFLICT,
            "halOS is running without being installed. Install it to use ComfyUI.",
        );
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct Start {
    /// Without custom nodes.
    #[serde(default)]
    safe: bool,
}

pub async fn start(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Body(b): Body<Start>,
) -> Answer<Json<Value>> {
    blocking(move || {
        usable(&app)?;
        let _turn = lock(&app.comfy.turn);
        let engine = comfyui::engine();
        if !engines::has_image(&app, &engine) {
            // An update of halOS can name a newer ComfyUI than the one that was downloaded.
            if installed::presence(&app, comfyui::ID).installed {
                installed::install(&app, Arc::new(engine))?;
                return refuse(
                    StatusCode::CONFLICT,
                    "This halOS comes with a newer ComfyUI. It is downloading now: press Start when it is done.",
                );
            }
            return refuse(StatusCode::CONFLICT, "Download ComfyUI first.");
        }
        let mut s = saved(&app);
        s.owner = me.name.clone();
        s.safe = b.safe;
        if s.free_memory
            && s.paused.is_none()
            && let Some(id) = app.config()?.active
        {
            engines::stop_now(&app, &id)?;
            s.paused = Some(id);
        }
        save(&app, &s)?;
        crate::folding::release(&app);
        if let Err(e) = start_container(&app, b.safe) {
            let _ = stop(&app);
            return Err(e.into());
        }
        crate::app::firewall(&app, PORT, true);
        Ok(Json(json!({})))
    })
    .await
}

pub async fn halt(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let _turn = lock(&app.comfy.turn);
        // What it just made isn't lost.
        keep_outputs(&app);
        stop(&app)?;
        Ok(Json(json!({})))
    })
    .await
}

#[derive(Deserialize)]
pub struct Options {
    free_memory: bool,
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<Options>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let _turn = lock(&app.comfy.turn);
        let mut s = saved(&app);
        s.free_memory = b.free_memory;
        save(&app, &s)?;
        Ok(Json(json!({})))
    })
    .await
}

pub async fn remove_node(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(name): UrlPath<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let _turn = lock(&app.comfy.turn);
        if is_running(&app) {
            return refuse(StatusCode::CONFLICT, "Stop ComfyUI first.");
        }
        let gone = || {
            Fail(
                StatusCode::NOT_FOUND,
                "That custom node is gone already.".into(),
            )
        };
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', '\0']) {
            return Err(gone());
        }
        let at = data(&app).join("custom_nodes").join(&name);
        let kind = fs::symlink_metadata(&at).map_err(|_| gone())?;
        // A link is removed, never what it points to.
        if kind.is_dir() {
            fs::remove_dir_all(&at)
        } else {
            fs::remove_file(&at)
        }
        .map_err(anyhow::Error::from)?;
        Ok(Json(json!({})))
    })
    .await
}

// ---- The gate -------------------------------------------------------------------------------------

/// Serves the gate until halOS stops: with HTTPS to who asks with it, and without to who doesn't,
/// as halOS's own pages are reached, so that the same sign-in counts.
pub async fn gate(app: Shared, l: TcpListener) -> Result<()> {
    let acceptor = crate::https::acceptor(&app)?;
    let open = Open::new(Most {
        each: 128,
        all: 1024,
    });
    loop {
        let Ok((c, from)) = l.accept().await else {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        let Some(place) = open.place(from.ip(), || false) else {
            continue;
        };
        let (app, acceptor) = (app.clone(), acceptor.clone());
        tokio::spawn(async move {
            let _place = place;
            let mut first = [0];
            let hello = tokio::time::timeout(Duration::from_secs(10), c.peek(&mut first));
            if !matches!(hello.await, Ok(Ok(1))) {
                return;
            }
            // 22: the start of a TLS handshake.
            if first[0] == 22 {
                if let Ok(Ok(c)) =
                    tokio::time::timeout(Duration::from_secs(10), acceptor.accept(c)).await
                {
                    connection(app, c).await;
                }
            } else {
                connection(app, c).await;
            }
        });
    }
}

async fn connection<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(app: Shared, io: S) {
    let service = service_fn(move |req| {
        let app = app.clone();
        async move { Ok::<_, std::convert::Infallible>(through(app, req).await) }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(150))
        .serve_connection(TokioIo::new(io), service)
        .with_upgrades()
        .await;
}

fn say(status: StatusCode, title: &str, text: &str) -> Response<Out> {
    let page = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
         <title>{title}</title><body style=\"font:16px system-ui;max-width:32em;margin:4em auto;padding:0 1em\">\
         <h1>{title}</h1><p>{text}</p>"
    );
    let mut r = Response::new(Out::from(page));
    *r.status_mut() = status;
    let kind = HeaderValue::from_static("text/html; charset=utf-8");
    r.headers_mut().insert(header::CONTENT_TYPE, kind);
    r
}

/// Whether a request that changes something comes from ComfyUI's own page: the browser sends the
/// sign-in along from pages at halOS's other ports too.
fn own_page(headers: &HeaderMap) -> bool {
    let text = |h| headers.get(h).and_then(|v| v.to_str().ok());
    match (text(header::ORIGIN), text(header::HOST)) {
        (None, _) => true,
        (Some(origin), Some(host)) => origin
            .split_once("://")
            .is_some_and(|(_, from)| from.eq_ignore_ascii_case(host)),
        (Some(_), None) => false,
    }
}

/// Takes off what is halOS's: the sign-in and API keys stay here.
fn without_secrets(headers: &mut HeaderMap) {
    for h in [
        header::COOKIE,
        header::AUTHORIZATION,
        header::PROXY_AUTHORIZATION,
    ] {
        headers.remove(h);
    }
    headers.remove("x-api-key");
}

async fn through(app: Shared, mut req: Request<Incoming>) -> Response<Out> {
    let headers = req.headers().clone();
    let inner = app.clone();
    let admin = blocking(move || Ok(crate::auth::admin_by_cookie(&inner, &headers))).await;
    if !matches!(admin, Ok(true)) {
        return say(
            StatusCode::UNAUTHORIZED,
            "Sign in to halOS first",
            "Only halOS’s admins can open ComfyUI. Sign in to halOS in this browser, then open \
             ComfyUI from Chat.",
        );
    }
    let upgrade = req.headers().contains_key(header::UPGRADE);
    let reads = matches!(*req.method(), Method::GET | Method::HEAD) && !upgrade;
    if !reads && !own_page(req.headers()) {
        return say(
            StatusCode::FORBIDDEN,
            "Not from ComfyUI’s page",
            "This request doesn’t come from ComfyUI’s own page.",
        );
    }
    without_secrets(req.headers_mut());
    let mine = upgrade.then(|| hyper::upgrade::on(&mut req));
    let off = || {
        say(
            StatusCode::BAD_GATEWAY,
            "ComfyUI isn’t answering",
            "It may still be starting, or be stopped. Look under Chat, ComfyUI, then load this page again.",
        )
    };
    let Ok(c) = TcpStream::connect(("127.0.0.1", comfyui::engine().port)).await else {
        return off();
    };
    let Ok((mut send, conn)) = hyper::client::conn::http1::handshake(TokioIo::new(c)).await else {
        return off();
    };
    tokio::spawn(conn.with_upgrades());
    let Ok(mut answer) = send.send_request(req).await else {
        return off();
    };
    // Custom nodes don't set cookies for this machine.
    answer.headers_mut().remove(header::SET_COOKIE);
    if answer.status() == StatusCode::SWITCHING_PROTOCOLS
        && let Some(mine) = mine
    {
        let theirs = hyper::upgrade::on(&mut answer);
        tokio::spawn(async move {
            if let (Ok(a), Ok(b)) = tokio::join!(mine, theirs) {
                let _ =
                    tokio::io::copy_bidirectional(&mut TokioIo::new(a), &mut TokioIo::new(b)).await;
            }
        });
    }
    let (mut parts, body) = answer.into_parts();
    parts.headers.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    Response::from_parts(parts, Out::new(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halos_keeps_its_sign_in_and_takes_changes_only_from_comfyuis_page() {
        let from = |with: &[(&'static str, &str)]| {
            let mut m = HeaderMap::new();
            for (k, v) in with {
                m.insert(*k, v.parse().unwrap());
            }
            m
        };
        let host = ("host", "halos.local:8188");
        assert!(own_page(&from(&[host])));
        assert!(own_page(&from(&[
            host,
            ("origin", "http://halos.local:8188")
        ])));
        // Another port of the same machine, and another site.
        assert!(!own_page(&from(&[host, ("origin", "http://halos.local")])));
        assert!(!own_page(&from(&[host, ("origin", "https://example.org")])));
        assert!(!own_page(&from(&[host, ("origin", "null")])));
        let mut m = from(&[
            host,
            ("cookie", "halos_session=secret"),
            ("authorization", "Bearer k"),
            ("x-api-key", "k"),
        ]);
        without_secrets(&mut m);
        assert_eq!(m.len(), 1);
    }
}
