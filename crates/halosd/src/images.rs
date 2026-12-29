//! Pictures. stable-diffusion.cpp makes them in a container of its own (see halos::images), so the
//! chat model keeps running beside it. It starts when somebody asks for a picture, and apps ask as
//! OpenAI's images API is asked: POST /v1/images/generations or /v1/images/edits with one of these
//! models. Any other model there is the engine's business.

use std::fmt;
use std::fs;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use halos::engine::{CHANGES_PICTURES, Engine, Model, PICTURES};
use halos::model::{folder_in, is_here};
use halos::{images, system};
use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};

use crate::app::{Answer, App, Fail, blocking, lock, refuse};
use crate::artifacts::{self, Kind, New};
use crate::auth::{Admin, Caller, Role, Someone};
use crate::jobs::What;
use crate::made::{self, End, Timer};
use crate::usage::{Named, Sum, Turn};
use crate::{Shared, engines, installed};

/// Where apps ask for a new picture, and for a changed one.
pub const NEW: &str = "/v1/images/generations";
pub const CHANGE: &str = "/v1/images/edits";
/// The most a request may hold: a description and a few pictures.
pub const LARGEST: usize = 32 << 20;
/// What the image takes to download.
const IMAGE_BYTES: u64 = 219_165_922;
/// A large picture on a slow machine.
const PATIENCE: Duration = Duration::from_secs(30 * 60);
/// The most pictures one request makes, and takes to change.
const MOST: u64 = 4;
/// The largest picture, in dots, and its longest and shortest side.
const AREA: u64 = 1536 * 1024;
const SIDE: std::ops::RangeInclusive<u64> = 256..=2048;

#[derive(Default)]
pub struct Images {
    /// One request at a time: the server holds one model.
    pub(crate) turn: tokio::sync::Mutex<()>,
    /// The model the container was started with.
    up: Mutex<Option<String>>,
}

/// What a model takes to download, and the memory that should be free before it is loaded, in GiB.
/// The second is halOS's own estimate from the size of its files.
fn size_of(m: &Model) -> (u64, u64) {
    match m.id.as_str() {
        "flux2-klein-4b-gpu" => (8_917_246_524, 12),
        "z-image-turbo" => (11_193_150_692, 15),
        "ernie-image-turbo" => (12_682_800_660, 16),
        _ => (18_632_828_902, 22),
    }
}

pub(crate) fn changes(m: &Model) -> bool {
    m.tags.iter().any(|t| t == CHANGES_PICTURES)
}

pub(crate) fn makes(m: &Model) -> bool {
    m.tags.iter().any(|t| t == PICTURES)
}

fn downloaded<'a>(app: &App, e: &'a Engine) -> Vec<&'a Model> {
    let here = |m: &&Model| is_here(&folder_in(&app.env.models, e, m), m);
    e.models.iter().filter(here).collect()
}

/// The models that are ready to make something, for the pages.
pub fn ready(app: &App) -> Vec<Value> {
    let e = images::engine();
    downloaded(app, &e)
        .into_iter()
        .map(|m| json!({ "id": m.id, "name": m.name, "new_pictures": makes(m), "changes": changes(m) }))
        .collect()
}

/// stable-diffusion.cpp for the Engines page. It isn't one of the engines: it runs beside the one
/// that chats, and starts by itself.
pub fn program(app: &App) -> Value {
    let e = images::engine();
    let state = if app.images.turn.try_lock().is_err() {
        "busy"
    } else if !downloaded(app, &e).is_empty() {
        "ready"
    } else if e.models.iter().any(|m| app.jobs.downloading(&m.id)) {
        "downloading"
    } else {
        "no_model"
    };
    let mut out = json!({ "name": e.name, "about": e.about, "version": e.version, "state": state,
        "issues_url": e.issues_url() });
    installed::describe(app, images::ID, &mut out);
    out
}

pub async fn get(State(app): State<Shared>, _: Someone) -> Answer<Json<Value>> {
    blocking(move || {
        let e = images::engine();
        let here = downloaded(&app, &e);
        let models: Vec<Value> = e
            .models
            .iter()
            .map(|m| {
                let state = if here.iter().any(|x| x.id == m.id) {
                    "installed"
                } else if app.jobs.downloading(&m.id) {
                    "downloading"
                } else {
                    "available"
                };
                let (download, memory) = size_of(m);
                json!({
                    "id": m.id, "name": m.name, "about": m.about, "new_pictures": makes(m), "changes": changes(m),
                    "download": download, "state": state, "memory": memory << 30,
                })
            })
            .collect();
        let program = if engines::has_image(&app, &e) {
            0
        } else {
            IMAGE_BYTES
        };
        Ok(Json(
            json!({ "models": models, "engine_download": program }),
        ))
    })
    .await
}

pub async fn download(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let e = images::engine();
        let Ok(m) = e.model(&id) else {
            return refuse(StatusCode::NOT_FOUND, "halOS doesn't know that model.");
        };
        let what = What::Known {
            engine: images::ID.into(),
            model: id.clone(),
        };
        let job = app.jobs.add(&app, what, m.name.clone())?;
        // Its container comes along, so that the first picture doesn't wait for it.
        installed::install(&app, Arc::new(e))?;
        Ok(Json(json!({ "job": job })))
    })
    .await
}

pub async fn remove(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(id): UrlPath<String>,
) -> Answer<Json<Value>> {
    // Not under a picture that is being made.
    let _turn = app.images.turn.try_lock().map_err(|_| {
        Fail(
            StatusCode::CONFLICT,
            "A picture is being made. Delete it once that is done.".into(),
        )
    })?;
    let inner = app.clone();
    blocking(move || {
        let e = images::engine();
        let Ok(m) = e.model(&id) else {
            return refuse(StatusCode::NOT_FOUND, "That model is gone already.");
        };
        if inner.jobs.downloading(&id) {
            return refuse(
                StatusCode::CONFLICT,
                "It is still downloading. Cancel the download instead.",
            );
        }
        stop(&inner)?;
        let dir = folder_in(&inner.env.models, &e, m);
        // First, so a delete that stops halfway doesn't leave a model that looks whole.
        let _ = fs::remove_file(halos::model::marker(&dir));
        if dir.exists() {
            crate::drives::delete(&inner, &dir).map_err(anyhow::Error::from)?;
        }
        Ok(Json(json!({})))
    })
    .await
}

// ---- The container --------------------------------------------------------------------------------

pub(crate) fn stop(app: &App) -> anyhow::Result<()> {
    *lock(&app.images.up) = None;
    if app.env.dev() {
        let _ = engines::podman(app)
            .args(["rm", "-f", "-t", "5", images::CONTAINER])
            .stdin(Stdio::null())
            .output();
        return Ok(());
    }
    images::stop()
}

/// The same container as halos::images describes, for a machine without systemd user services.
fn start_here(app: &App, e: &Engine, m: &Model) -> anyhow::Result<()> {
    let mut c: Command = engines::podman(app);
    c.args(["run", "--detach", "--replace", "--name", images::CONTAINER]);
    c.arg(format!("--publish=127.0.0.1:{0}:{0}", e.port));
    c.args([
        "--user=0:0",
        "--cap-drop=all",
        "--security-opt=no-new-privileges",
        "--read-only",
        "--init",
    ]);
    let dir = folder_in(&app.env.models, e, m);
    c.arg(format!("--volume={}:/models/{}:ro", dir.display(), m.id));
    c.arg(format!("--entrypoint={}", images::PROGRAM));
    c.arg(&e.image).args(images::arguments(e, m));
    system::run(&mut c).map(|_| ())
}

/// Starts it with this model, or leaves it when it has it already.
fn ensure_up(app: &Shared, e: &Engine, m: &Model) -> anyhow::Result<()> {
    let same = lock(&app.images.up).as_deref() == Some(m.id.as_str());
    if same && halos::run::healthy(e) {
        return Ok(());
    }
    if !engines::has_image(app, e) {
        anyhow::ensure!(
            !installed::uninstalled(app, images::ID),
            "{} was uninstalled. An admin can install it again under Engines",
            e.name
        );
        engines::pull(app, e, &Default::default())?;
    }
    stop(app)?;
    crate::folding::release(app);
    if app.env.dev() {
        start_here(app, e, m)?;
    } else {
        images::start(e, m)?;
    }
    let end = Instant::now() + Duration::from_secs(e.health.timeout_s);
    while !halos::run::healthy(e) {
        // systemd gives up after a few tries, and then there is nothing left to wait for.
        if Instant::now() >= end || (!app.env.dev() && !images::is_running()) {
            let log = engines::container_log(app, images::CONTAINER, 40);
            match engines::reason(&log) {
                Some(why) => anyhow::bail!("{} didn't start. Its last words: {why}", e.name),
                None => anyhow::bail!("{} didn't start, and didn't say why", e.name),
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    *lock(&app.images.up) = Some(m.id.clone());
    Ok(())
}

/// Gives its memory to the chat model that is about to load. The next picture starts it again.
pub fn release(app: &App) {
    // Not under a picture that is being made.
    let Ok(_turn) = app.images.turn.try_lock() else {
        return;
    };
    if lock(&app.images.up).is_some()
        && let Err(err) = stop(app)
    {
        eprintln!("halosd: images: {err:#}");
    }
}

/// Whether the picture maker holds a model.
pub fn holds_one(app: &App) -> bool {
    lock(&app.images.up).is_some()
}

/// The smallest model for pictures on this machine, for the self-test.
pub fn to_try(app: &App) -> Option<Model> {
    let e = images::engine();
    let mut all = downloaded(app, &e);
    all.sort_by_key(|m| size_of(m).0);
    all.first().map(|m| (*m).clone())
}

/// A small picture, for the self-test. It counts for nobody.
pub async fn sample(app: &Shared, m: &Model) -> Result<(), String> {
    let request = json!({ "model": m.id, "prompt": "a lighthouse by the sea", "size": "512x512" });
    let picture = request
        .as_object()
        .ok_or_else(String::new)
        .and_then(asked)?;
    let body = produce(app, m, &picture, true, None)
        .await
        .map_err(|f| f.1)?;
    let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
    match answer["data"][0]["b64_json"].as_str() {
        Some(file) if file.len() > 100 => Ok(()),
        _ => Err("The picture maker answered without a picture.".into()),
    }
}

/// How the answer begins when a model doesn't fit beside what runs.
pub const NO_ROOM: &str = "There isn't enough free memory";

/// A plain no, rather than a machine that runs out of memory halfway.
fn room_for(app: &App, m: &Model) -> Answer<()> {
    // One that already holds the model has taken its memory.
    if app.env.dev() || lock(&app.images.up).as_deref() == Some(m.id.as_str()) {
        return Ok(());
    }
    // The other model leaves for it.
    stop(app)?;
    let (_, need) = size_of(m);
    match crate::audio::free_gib() {
        Some(free) if free < need => refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "{NO_ROOM} for {}: it takes about {need} GB and {free} GB is free. Choose a \
                 smaller chat model, or stop the engine under Engines.",
                m.name
            ),
        ),
        _ => Ok(()),
    }
}

// ---- Requests -------------------------------------------------------------------------------------

/// What goes on to the server: only what halOS knows. Its server takes much more, inside the
/// description too.
#[derive(Debug, PartialEq)]
pub struct Picture {
    prompt: String,
    count: u64,
    size: (u64, u64),
    format: String,
    seed: u32,
    /// The pictures to change, each a PNG or JPEG file.
    from: Vec<Bytes>,
}

fn prompt_of(text: Option<&str>) -> Result<String, String> {
    let text = text.map(str::trim).unwrap_or_default();
    if text.is_empty() || text.len() > 4000 {
        return Err("Describe the picture in \"prompt\", in at most 4000 letters.".into());
    }
    // The server reads settings of its own out of the description.
    if text.contains("sd_cpp_extra_args") {
        return Err("\"prompt\" is a description, without settings in it.".into());
    }
    Ok(text.to_owned())
}

fn size_in(text: &str) -> Result<(u64, u64), String> {
    let side = |s: &str| s.parse().ok().filter(|n| SIDE.contains(n) && n % 16 == 0);
    text.split_once('x')
        .and_then(|(w, h)| Some((side(w)?, side(h)?)))
        .filter(|(w, h)| w * h <= AREA)
        .ok_or_else(|| {
            "\"size\" is WIDTHxHEIGHT, such as 1024x1024 or 1344x768. Each side is a multiple of \
             16, from 256 to 2048, and there are at most 1536x1024 dots."
                .into()
        })
}

fn format_of(text: Option<&str>, changing: bool) -> Result<String, String> {
    match text {
        None | Some("") => Ok("png".into()),
        Some(f @ ("png" | "jpeg")) => Ok(f.into()),
        Some("webp") if !changing => Ok("webp".into()),
        _ if changing => Err("\"output_format\" is png or jpeg.".into()),
        _ => Err("\"output_format\" is png, jpeg or webp.".into()),
    }
}

fn count_of(n: Option<u64>) -> Result<u64, String> {
    n.filter(|n| (1..=MOST).contains(n))
        .ok_or_else(|| format!("\"n\" is a number from 1 to {MOST}."))
}

fn new_seed() -> u32 {
    let random = system::random_hex(4).unwrap_or_default();
    u32::from_str_radix(&random, 16).unwrap_or_default()
}

fn answered_how(format: Option<&str>) -> Result<(), String> {
    match format {
        None | Some("" | "b64_json") => Ok(()),
        _ => Err(
            "Pictures come inside the answer. Leave \"response_format\" out, or say \"b64_json\"."
                .into(),
        ),
    }
}

/// A request for a new picture, checked.
fn asked(request: &Map<String, Value>) -> Result<Picture, String> {
    let text = |name: &str| match request.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(format!("\"{name}\" is text.")),
    };
    let number = |name: &str| match request.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("\"{name}\" is a whole number.")),
    };
    if request.get("stream").is_some_and(|s| s != false) {
        return Err("Pictures come when they are done. Leave \"stream\" out.".into());
    }
    answered_how(text("response_format")?)?;
    Ok(Picture {
        prompt: prompt_of(text("prompt")?)?,
        count: count_of(number("n")?.or(Some(1)))?,
        size: match text("size")? {
            None | Some("auto") => (1024, 1024),
            Some(s) => size_in(s)?,
        },
        format: format_of(text("output_format")?, false)?,
        seed: match number("seed")? {
            None => new_seed(),
            Some(n) => u32::try_from(n).map_err(|_| "\"seed\" is at most 4294967295.")?,
        },
        from: Vec::new(),
    })
}

/// Width and height of a PNG or JPEG file.
fn dimensions(file: &[u8]) -> Option<(u64, u64)> {
    let be = |b: &[u8]| b.iter().fold(0u64, |n, &x| (n << 8) | u64::from(x));
    if file.starts_with(b"\x89PNG\r\n\x1a\n") {
        // The size is in the first part. Some readers skip a part in front of it, and would go by
        // another size than this.
        if file.get(8..16)? != b"\x00\x00\x00\x0dIHDR" {
            return None;
        }
        return Some((be(file.get(16..20)?), be(file.get(20..24)?)));
    }
    if !file.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    // A JPEG is a chain of parts, and the one that starts the picture holds its size.
    let mut at = 2;
    loop {
        let [0xff, kind] = *file.get(at..at + 2)? else {
            return None;
        };
        if kind == 0xff {
            at += 1;
            continue;
        }
        let long = usize::try_from(be(file.get(at + 2..at + 4)?)).ok()?;
        if matches!(kind, 0xc0..=0xcf) && !matches!(kind, 0xc4 | 0xc8 | 0xcc) {
            let height = be(file.get(at + 5..at + 7)?);
            return Some((be(file.get(at + 7..at + 9)?), height));
        }
        at += 2 + long;
    }
}

/// The size for a changed picture when none was asked for: the shape of the first one, at about a
/// million dots.
fn same_shape((w, h): (u64, u64)) -> (u64, u64) {
    let shape = (w.max(1) as f64 / h.max(1) as f64).clamp(0.25, 4.0);
    let side = |n: f64| ((n / 16.0).round() as u64 * 16).clamp(*SIDE.start(), *SIDE.end());
    let dots = (1024.0 * 1024.0_f64).min((w * h) as f64);
    (side((dots * shape).sqrt()), side((dots / shape).sqrt()))
}

/// The fields of a form, read whole. `None`: it isn't one that can be read.
async fn fields(content_type: &str, body: Bytes) -> Option<Vec<(String, Bytes)>> {
    let boundary = multer::parse_boundary(content_type).ok()?;
    let once = futures_util::stream::once(async move { Ok::<_, std::convert::Infallible>(body) });
    let mut form = multer::Multipart::new(once, boundary);
    let mut all = Vec::new();
    while let Some(field) = form.next_field().await.ok()? {
        let name = field.name()?.to_owned();
        all.push((name, field.bytes().await.ok()?));
        if all.len() > 20 {
            return None;
        }
    }
    Some(all)
}

fn changed(fields: &[(String, Bytes)]) -> Result<Picture, String> {
    let get = |name: &str| {
        let found = fields.iter().find(|f| f.0 == name);
        found.map(|f| std::str::from_utf8(&f.1).unwrap_or_default())
    };
    let from: Vec<Bytes> = fields
        .iter()
        .filter(|f| f.0 == "image" || f.0 == "image[]")
        .map(|f| f.1.clone())
        .collect();
    if from.is_empty() || from.len() as u64 > MOST {
        return Err(format!("Send from 1 to {MOST} pictures as \"image[]\"."));
    }
    if fields.iter().any(|f| f.0 == "mask") {
        return Err("A \"mask\" isn't supported. Describe what to change in \"prompt\".".into());
    }
    let mut first = None;
    for file in &from {
        let size = dimensions(file).filter(|(w, h)| *w > 0 && *h > 0 && *w <= 4096 && *h <= 4096);
        let Some(size) = size else {
            return Err("Each picture is a PNG or JPEG file of at most 4096x4096 dots.".into());
        };
        first.get_or_insert(size);
    }
    answered_how(get("response_format"))?;
    let number = |name: &str| match get(name) {
        None => Ok(None),
        Some(s) => s
            .parse::<u64>()
            .map(Some)
            .map_err(|_| format!("\"{name}\" is a whole number.")),
    };
    Ok(Picture {
        prompt: prompt_of(get("prompt"))?,
        count: count_of(number("n")?.or(Some(1)))?,
        size: match get("size") {
            None | Some("auto") => same_shape(first.unwrap_or((1024, 1024))),
            Some(s) => size_in(s)?,
        },
        format: format_of(get("output_format"), true)?,
        seed: match number("seed")? {
            None => new_seed(),
            Some(n) => u32::try_from(n).map_err(|_| "\"seed\" is at most 4294967295.")?,
        },
        from,
    })
}

/// What the server is sent: the address, what is in it, and its kind.
fn for_the_server(p: &Picture) -> (&'static str, Vec<u8>, String) {
    let prompt = format!(
        "{} <sd_cpp_extra_args>{}</sd_cpp_extra_args>",
        p.prompt,
        json!({ "seed": p.seed })
    );
    let size = format!("{}x{}", p.size.0, p.size.1);
    if p.from.is_empty() {
        let body = json!({ "prompt": prompt, "n": p.count, "size": size,
                           "output_format": p.format });
        return (
            NEW,
            body.to_string().into_bytes(),
            "application/json".into(),
        );
    }
    // Random, so that no picture holds it.
    let edge = format!("halos-{}", system::random_hex(16).unwrap_or_default());
    let mut body = Vec::new();
    let mut part = |name: &str, extra: &str, value: &[u8]| {
        let head =
            format!("--{edge}\r\nContent-Disposition: form-data; name=\"{name}\"{extra}\r\n\r\n");
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(value);
        body.extend_from_slice(b"\r\n");
    };
    part("prompt", "", prompt.as_bytes());
    part("n", "", p.count.to_string().as_bytes());
    part("size", "", size.as_bytes());
    part("output_format", "", p.format.as_bytes());
    for (n, file) in p.from.iter().enumerate() {
        let kind = format!("; filename=\"{n}\"\r\nContent-Type: application/octet-stream");
        part("image[]", &kind, file);
    }
    body.extend_from_slice(format!("--{edge}--\r\n").as_bytes());
    (
        CHANGE,
        body,
        format!("multipart/form-data; boundary={edge}"),
    )
}

/// The fields of a request for a new picture that halOS reads.
const NAMED: [&str; 8] = [
    "model",
    "prompt",
    "n",
    "size",
    "seed",
    "stream",
    "response_format",
    "output_format",
];

/// Those fields, and of a list or an object in one only that it is there. A request can be 32 MiB,
/// and all of it as values would take a hundred times that.
fn named(body: &[u8]) -> Option<Map<String, Value>> {
    struct Named;
    impl<'de> Visitor<'de> for Named {
        type Value = Map<String, Value>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut all: A) -> Result<Self::Value, A::Error> {
            let mut kept = Map::new();
            while let Some(key) = all.next_key::<String>()? {
                if NAMED.contains(&key.as_str()) {
                    kept.insert(key, all.next_value::<Shallow>()?.0);
                } else {
                    all.next_value::<IgnoredAny>()?;
                }
            }
            Ok(kept)
        }
    }
    let mut from = serde_json::Deserializer::from_slice(body);
    let kept = from.deserialize_map(Named).ok()?;
    from.end().ok()?;
    Some(kept)
}

/// A value without what is inside it.
struct Shallow(Value);

impl<'de> Deserialize<'de> for Shallow {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Any;
        impl<'de> Visitor<'de> for Any {
            type Value = Value;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a value")
            }

            fn visit_unit<E>(self) -> Result<Value, E> {
                Ok(Value::Null)
            }

            fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_str<E>(self, v: &str) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_string<E>(self, v: String) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut all: A) -> Result<Value, A::Error> {
                while all.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Value::Array(Vec::new()))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut all: A) -> Result<Value, A::Error> {
                while all.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Value::Object(Map::new()))
            }
        }
        from.deserialize_any(Any).map(Shallow)
    }
}

/// The picture model a request for a new picture is for, if it is for one.
pub fn wanted(body: &[u8]) -> Option<(Model, Result<Picture, String>)> {
    let request = named(body)?;
    let name = request.get("model")?.as_str()?;
    let m = images::engine().model(name).ok()?.clone();
    let picture = if makes(&m) {
        asked(&request)
    } else {
        Err(format!(
            "{} only changes pictures. Send one to /v1/images/edits.",
            m.name
        ))
    };
    Some((m, picture))
}

/// The same for a form that asks for a changed picture.
pub async fn wanted_change(
    content_type: &str,
    body: Bytes,
) -> Option<(Model, Result<Picture, String>)> {
    let fields = fields(content_type, body).await?;
    let name = fields.iter().find(|f| f.0 == "model")?;
    let name = std::str::from_utf8(&name.1).ok()?;
    let m = images::engine().model(name).ok()?.clone();
    let picture = if changes(&m) {
        changed(&fields)
    } else {
        Err(format!(
            "{} can't change pictures. It only makes new ones.",
            m.name
        ))
    };
    Some((m, picture))
}

fn in_their_form(f: &Fail) -> Value {
    let kind = if f.0.is_server_error() {
        "server_error"
    } else {
        "invalid_request_error"
    };
    json!({ "error": { "message": f.1, "type": kind, "code": kind } })
}

async fn produce(
    app: &Shared,
    m: &Model,
    picture: &Picture,
    admin: bool,
    timer: Option<&mut Timer>,
) -> Answer<Bytes> {
    let _turn = app.images.turn.lock().await;
    if let Some(t) = timer {
        t.begin();
    }
    let (app2, m2) = (app.clone(), m.clone());
    let port = blocking(move || {
        let e = images::engine();
        if !downloaded(&app2, &e).iter().any(|x| x.id == m2.id) {
            return refuse(
                StatusCode::NOT_FOUND,
                format!(
                    "{} isn't downloaded. An admin can get it under Chat, Pictures.",
                    m2.name
                ),
            );
        }
        room_for(&app2, &m2)?;
        ensure_up(&app2, &e, &m2).map_err(|err| {
            eprintln!("halosd: images: {err:#}");
            engines::wouldnt_start(&app2, &e, &err, admin)
        })?;
        Ok(e.port)
    })
    .await?;
    let failed = |err: reqwest::Error| {
        eprintln!("halosd: images: {err}");
        Fail(
            StatusCode::BAD_GATEWAY,
            "The picture maker stopped while making it. It may have run out of memory.".into(),
        )
    };
    let (path, body, kind) = for_the_server(picture);
    let answer = app
        .http
        .post(format!("http://127.0.0.1:{port}{path}"))
        .header(header::CONTENT_TYPE, kind)
        .timeout(PATIENCE)
        .body(body)
        .send()
        .await
        .map_err(failed)?;
    let status = answer.status();
    let body = answer.bytes().await.map_err(failed)?;
    if !status.is_success() {
        let said: Value = serde_json::from_slice(&body).unwrap_or_default();
        let message = said["message"]
            .as_str()
            .or(said["error"].as_str())
            .unwrap_or("it didn't say why");
        eprintln!("halosd: images: {status}: {message}");
        return refuse(
            StatusCode::BAD_GATEWAY,
            format!("The picture couldn't be made: {message}"),
        );
    }
    Ok(body)
}

/// The pictures in an answer, as files.
fn files_in(answer: &[u8]) -> Vec<Vec<u8>> {
    let answer: Value = serde_json::from_slice(answer).unwrap_or_default();
    let data = answer["data"].as_array();
    data.into_iter()
        .flatten()
        .filter_map(|x| BASE64.decode(x["b64_json"].as_str()?).ok())
        .collect()
}

/// Makes the picture, counts that it was made, and keeps it when somebody made it on halOS's page.
async fn counted(
    app: Shared,
    who: Caller,
    m: Model,
    picture: Picture,
    reference: String,
) -> Answer<Bytes> {
    let admin = who.role == Role::Admin;
    let (w, h) = picture.size;
    let detail = format!("{w} × {h}");
    let mut timer = Timer::new(&app, &who, made::Kind::Picture, &m.name, detail);
    let made = produce(&app, &m, &picture, admin, Some(&mut timer)).await;
    let end = match &made {
        Ok(_) => End::Made(picture.count),
        Err(_) => End::Failed,
    };
    let took = timer.end(end);
    let made = made?;
    let named = Named {
        id: m.id.clone(),
        name: m.name.clone(),
        repo: m.repo.clone(),
    };
    let one = Sum {
        requests: 1,
        ..Default::default()
    };
    app.count(&who, &named, one);
    // An app with a key gets its pictures, and halOS keeps none of them.
    if who.key.is_none() {
        let (app, made, name) = (app.clone(), made.clone(), m.name.clone());
        blocking(move || {
            for file in files_in(&made) {
                let new = New {
                    kind: Kind::Picture,
                    title: &picture.prompt,
                    model: &name,
                    ending: &picture.format,
                    r#ref: &reference,
                    took: took.clone(),
                };
                // It is theirs even when it can't be kept, and the page says why.
                let _ = artifacts::keep(&app, &who.name, new, &file);
            }
            Ok(())
        })
        .await?;
    }
    Ok(made)
}

/// Answers a request for a picture. `patient`: halOS's own page asks. Making one can take longer
/// than a browser waits for an answer to begin, so it begins at once, and holds the pictures or the
/// reason there are none.
pub async fn answer(
    app: Shared,
    who: Caller,
    m: Model,
    picture: Result<Picture, String>,
    patient: bool,
    reference: String,
    // The caller's turn, and what was sent, which takes room until the picture is made.
    held: (Turn, Bytes),
) -> Response {
    let picture = match picture {
        Ok(p) => p,
        Err(why) => {
            let f = Fail(StatusCode::BAD_REQUEST, why);
            return (f.0, Json(in_their_form(&f))).into_response();
        }
    };
    let work = counted(app, who, m, picture, reference);
    // The caller's place is taken for as long as the work goes on, also when the answer is on
    // its way before the work is done.
    let made = async move {
        let _held = held;
        work.await
    };
    let guard = [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        ),
        (header::CACHE_CONTROL, "no-store"),
    ];
    let json = [(header::CONTENT_TYPE, "application/json")];
    if !patient {
        return match made.await {
            Ok(out) => (guard, json, out).into_response(),
            Err(f) => (f.0, Json(in_their_form(&f))).into_response(),
        };
    }
    let body = Body::from_stream(futures_util::stream::once(async move {
        let out = match made.await {
            Ok(out) => out,
            Err(f) => Bytes::from(in_their_form(&f).to_string()),
        };
        Ok::<_, std::convert::Infallible>(out)
    }));
    (guard, json, [("x-accel-buffering", "no")], body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_request_is_kept_only_as_far_as_halos_reads_it() {
        let body =
            br#"{"model":"x","prompt":"a cat","n":[{"":0},{"":0}],"a":[{"":0}],"stream":false}"#;
        let got = Value::Object(named(body).unwrap());
        let kept = json!({ "model": "x", "prompt": "a cat", "n": [], "stream": false });
        assert_eq!(got, kept);
        assert!(named(b"[1]").is_none() && named(br#"{"model":"x"} more"#).is_none());
    }

    #[test]
    fn only_what_halos_knows_goes_on() {
        let p = asked(&of(
            json!({ "model": "x", "prompt": " a cat ", "seed": 3, "user": "me",
                                  "quality": "hd", "lora": "/etc/passwd" }),
        ))
        .unwrap();
        assert_eq!(
            (p.prompt.as_str(), p.count, p.size, p.seed),
            ("a cat", 1, (1024, 1024), 3)
        );
        let (path, body, _) = for_the_server(&p);
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(path, NEW);
        assert_eq!(
            body["prompt"],
            "a cat <sd_cpp_extra_args>{\"seed\":3}</sd_cpp_extra_args>"
        );
        assert_eq!(body.as_object().unwrap().len(), 4);
        for bad in [
            json!({ "prompt": "" }),
            json!({ "prompt": "a <sd_cpp_extra_args>{}</sd_cpp_extra_args>" }),
            json!({ "prompt": "a", "n": 5 }),
            json!({ "prompt": "a", "size": "4096x4096" }),
            json!({ "prompt": "a", "size": "1000x1000" }),
            json!({ "prompt": "a", "size": "2048x2048" }),
            json!({ "prompt": "a", "response_format": "url" }),
            json!({ "prompt": "a", "stream": true }),
            json!({ "prompt": "a", "output_format": "tiff" }),
            json!({ "prompt": "a", "seed": -1 }),
        ] {
            assert!(asked(&of(bad.clone())).is_err(), "{bad}");
        }
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut file = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        file.extend(w.to_be_bytes());
        file.extend(h.to_be_bytes());
        file
    }

    #[test]
    fn a_changed_picture_keeps_the_shape_of_the_first() {
        assert_eq!(dimensions(&png(640, 480)), Some((640, 480)));
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc0, 0, 11, 8, 0x01, 0xe0, 0x02, 0x80,
        ];
        assert_eq!(dimensions(&jpeg), Some((640, 480)));
        assert_eq!(dimensions(&jpeg[..10]), None);
        assert_eq!(dimensions(b"GIF89a"), None);
        // Another part in front of the one with the size.
        let mut early = png(64, 64);
        early.splice(12..16, *b"CgBI");
        assert_eq!(dimensions(&early), None);
        assert_eq!(same_shape((640, 480)), (640, 480));
        assert_eq!(same_shape((4000, 3000)), (1184, 880));
        assert_eq!(same_shape((10, 10)), (256, 256));

        let form = [
            ("prompt".to_owned(), Bytes::from("blue")),
            ("image[]".to_owned(), Bytes::from(png(320, 320))),
        ];
        let p = changed(&form).unwrap();
        assert_eq!(p.size, (320, 320));
        let (path, body, kind) = for_the_server(&p);
        assert_eq!(path, CHANGE);
        assert!(kind.starts_with("multipart/form-data; boundary=halos-"));
        assert!(String::from_utf8_lossy(&body).contains("name=\"image[]\"; filename=\"0\""));
        assert!(changed(&form[..1]).is_err());
        let mask = [
            form[0].clone(),
            form[1].clone(),
            ("mask".to_owned(), Bytes::new()),
        ];
        assert!(changed(&mask).is_err());
    }
}
