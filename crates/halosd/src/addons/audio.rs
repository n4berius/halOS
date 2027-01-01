//! Music, sound effects and speech (see `speech`). audio.cpp makes them in a container of its own (see halos::audio), so
//! the chat model keeps running beside it. It starts when somebody asks for a sound, and apps ask
//! as OpenAI's speech API is asked: POST /v1/audio/speech with one of these models.

use std::fs;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::engine::{Engine, Format, MUSIC, Model};
use halos::model::{folder_in, is_here};
use halos::{audio, system};
use serde_json::{Map, Value, json};

use crate::app::{Answer, App, Fail, blocking, lock, refuse};
use crate::artifacts::{self, Kind, New};
use crate::audio_time::{History, Size};
use crate::auth::{Admin, Caller, Role, Someone};
use crate::jobs::What;
use crate::made::{self, End, Timer};
use crate::speech::{self, reads_aloud, transcribes};
use crate::usage::{Named, Sum, Turn};
use crate::voices::{self, Voice};
use crate::{Shared, engines, idle, installed, models};

/// Where apps ask for a sound.
pub const PATH: &str = "/v1/audio/speech";
/// The most a request may hold: a description and lyrics.
pub const LARGEST: usize = 1 << 20;
/// What the image takes to download.
const IMAGE_BYTES: u64 = 1_318_996_941;
/// A song of ten minutes takes about half an hour.
pub(crate) const PATIENCE: Duration = Duration::from_secs(60 * 60);

/// Whether a sound is being made.
pub fn making(app: &App) -> bool {
    lock(&app.audio.now).is_some()
}

#[derive(Default)]
pub struct Audio {
    /// One at a time: sounds and speech share the GPU and the memory.
    pub(crate) turn: tokio::sync::Mutex<()>,
    /// The settings the container was started with.
    up: Mutex<Option<String>>,
    /// The sound on the way.
    now: Mutex<Option<Making>>,
}

#[derive(Clone)]
struct Making {
    /// Who asked for it on halOS's own page. Nobody else is told more than that there is one.
    owner: Option<String>,
    since: Instant,
    expected: f64,
    learned: bool,
}

/// Notes the sound on the way, and forgets it however it ends.
struct Noted(Shared);

impl Drop for Noted {
    fn drop(&mut self) {
        *lock(&self.0.audio.now) = None;
    }
}

fn times_file(app: &App) -> std::path::PathBuf {
    app.env.secure.join("audio-times.json")
}

/// What decides how long it takes, with audio.cpp's own choices for what a request leaves out.
fn size_asked(m: &Model, request: &Value) -> Size {
    let music = is_music(m);
    let option = |name: &str| request["options"][name].as_f64();
    let (length, steps) = if music {
        ("num_inference_steps", 15.0)
    } else {
        ("num_steps", 100.0)
    };
    Size {
        length: option("duration_sec").unwrap_or(if music { 30.0 } else { 10.0 }),
        steps: option(length).unwrap_or(steps),
    }
}

/// How far the sound on the way is, for the page that waits for it.
pub async fn progress(State(app): State<Shared>, who: Someone) -> Json<Value> {
    let now = lock(&app.audio.now).clone();
    Json(match now {
        Some(n) if n.owner.as_deref() == Some(who.0.name.as_str()) => json!({ "making": {
            "elapsed": n.since.elapsed().as_secs(),
            "expected": n.expected.round() as u64,
            "learned": n.learned,
        }, "waiting": false }),
        other => json!({ "making": null, "waiting": other.is_some() }),
    })
}

/// What a model takes to download.
fn size_of(m: &Model) -> u64 {
    match m.id.as_str() {
        "ace-music-v1-flash" => 6_772_988_896,
        "moss-soundeffect-v2" => 4_001_175_520,
        "supertonic-3" => 193_181_124,
        "parakeet-tdt-0.6b-v3" => 915_735_472,
        "qwen3-asr-1.7b" => 2_473_017_600,
        _ => m.download_gib << 30,
    }
}

/// Memory that should be free before a model is loaded, in GiB. For music it is what somebody
/// measured on Strix Halo (about 20), for the others a guess from the size of their files and what
/// they took on a processor.
fn needs_gib(m: &Model) -> u64 {
    if is_music(m) {
        20
    } else if reads_aloud(m) {
        2
    } else if m.id.starts_with("parakeet") {
        4
    } else if transcribes(m) {
        6
    } else {
        8
    }
}

/// Whether it makes music or sound effects, and not speech or words.
fn is_sound(m: &Model) -> bool {
    !reads_aloud(m) && !transcribes(m)
}

pub(crate) fn is_music(m: &Model) -> bool {
    m.tags.iter().any(|t| t == MUSIC)
}

fn makes(m: &Model) -> &str {
    m.tags.first().map_or("", String::as_str)
}

/// The repository whose terms a model's use is under, if its maker set some.
fn terms_of(m: &Model) -> Option<&'static str> {
    if reads_aloud(m) {
        return Some(speech::VOICES);
    }
    is_music(m).then_some("ACE-Music/ACE-Music-V1-Flash")
}

fn unaccepted(app: &App, m: &Model) -> Answer<Option<&'static str>> {
    let Some(repo) = terms_of(m) else {
        return Ok(None);
    };
    let accepted = crate::accept::accepted(app, &crate::accept::terms_key(repo))?;
    Ok(accepted.is_none().then_some(repo))
}

fn downloaded<'a>(app: &App, e: &'a Engine) -> Vec<&'a Model> {
    let here = |m: &&Model| is_here(&folder_in(&app.env.models, e, m), m);
    e.models.iter().filter(here).collect()
}

/// A package of the engine's that makes audio, or writes down what is said, and can be asked now.
pub(crate) struct Package {
    /// With the port it answers at.
    pub engine: Arc<Engine>,
    pub model: Model,
    /// It is the second model, so chat goes on beside it.
    pub beside: bool,
}

/// The second model if it is one, then the one the engine is set to run, if it can run it.
pub(crate) fn packages(app: &App) -> Vec<Package> {
    let second = crate::second::package(app).map(|(engine, model, _)| Package {
        engine,
        model,
        beside: true,
    });
    let first = || {
        let conf = app.config().ok()?;
        let e = app.engine(conf.active.as_deref()?).ok()?;
        let m = e.model(conf.engines.get(&e.id)?.model.as_deref()?).ok()?;
        let usable =
            m.makes_audio() && engines::can_make_audio(app, &e) && models::installed(app, &e, m);
        let model = m.clone();
        usable.then_some(Package {
            engine: e,
            model,
            beside: false,
        })
    };
    second.into_iter().chain(first()).collect()
}

/// What apps call a package: what its engine says, once it answers.
fn called(app: &App, p: &Package) -> String {
    match p.beside {
        true => crate::second::package(app).map_or(String::new(), |(_, _, name)| name),
        false => engines::summary(app, &p.engine).model_name,
    }
}

/// The models that are ready to make something, for the pages. `engine` names the engine that
/// makes it itself, in place of the chat model: the others run beside it, audio.cpp's and the
/// second model.
pub fn ready(app: &App) -> Vec<Value> {
    let e = audio::engine();
    let mut all: Vec<Value> = downloaded(app, &e)
        .into_iter()
        .map(|m| json!({ "id": m.id, "name": m.name, "makes": makes(m) }))
        .collect();
    for p in packages(app) {
        let m = &p.model;
        let mut one = json!({ "id": m.id, "name": m.name, "makes": makes(m) });
        if !p.beside {
            one["engine"] = p.engine.name.clone().into();
        }
        all.push(one);
    }
    all
}

/// The package a request is for, when it is asked for as audio.cpp's models are: from halOS's page,
/// or with "options". Other requests go to the engine as they are, in its own words.
pub async fn wanted_package(
    app: Shared,
    body: Bytes,
    patient: bool,
) -> Option<(Model, Map<String, Value>)> {
    let request: Map<String, Value> = serde_json::from_slice(&body).ok()?;
    let as_here = patient || request.contains_key("options");
    // A voice by name is one of the caller's, which only halOS knows.
    let by_name = own_voice(&request).is_some();
    if !as_here && !by_name {
        return None;
    }
    blocking(move || {
        let name = request.get("model").and_then(Value::as_str);
        let meant = packages(&app).into_iter().find(|p| {
            name.is_some_and(|n| n == p.model.id || (!n.is_empty() && n == called(&app, p)))
        });
        let m = meant.map(|p| p.model);
        let m = m.filter(|m| as_here || m.id == voices::CLONES);
        Ok(m.map(|m| (m, request)))
    })
    .await
    .ok()?
}

/// The voice a request names, unless it is the package's own.
fn own_voice(request: &Map<String, Value>) -> Option<&str> {
    let voice = request.get("voice").and_then(Value::as_str).map(str::trim);
    voice.filter(|v| !v.is_empty() && *v != "default")
}

/// What a package is told to do with a copied voice. `manner`: how to speak, if the request says.
/// Else what the recording says, which makes a closer copy. The package can't do both.
fn told(manner: Option<&str>, words: &str, input: &str) -> Option<String> {
    if let Some(manner) = manner {
        return Some(manner.to_owned());
    }
    // Both have to fit in what the package can take at once.
    if words.is_empty() || words.chars().count() + input.chars().count() > 1800 {
        return None;
    }
    Some(json!({ "prompt_text": words, "mode": "ultimate" }).to_string())
}

/// Lends the engine a voice under a name nobody can guess, asks, and takes it back.
async fn spoken_with(
    app: Shared,
    port: u16,
    key: String,
    mut request: Value,
    voice: Voice,
) -> Answer<(StatusCode, Bytes)> {
    let id = system::random_hex(16)?;
    request["voice"] = id.clone().into();
    let at = |path: &str| {
        let url = format!("http://127.0.0.1:{port}{path}");
        app.http.post(url).bearer_auth(&key).timeout(PATIENCE)
    };
    let edge = format!("halos-{}", system::random_hex(16)?);
    let mut body = format!(
        "--{edge}\r\nContent-Disposition: form-data; name=\"id\"\r\n\r\n{id}\r\n\
         --{edge}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voice.wav\"\r\n\
         Content-Type: audio/wav\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(&voice.wav);
    body.extend_from_slice(format!("\r\n--{edge}--\r\n").as_bytes());
    let failed = unanswered("making it");
    let lent = at("/v1/audio/voices")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={edge}"),
        )
        .body(body)
        .send()
        .await
        .map_err(&failed)?;
    let status = lent.status();
    let answer = if status.is_success() {
        async {
            let r = at(PATH)
                .header(header::CONTENT_TYPE, "application/json")
                .body(request.to_string())
                .send()
                .await?;
            Ok::<_, reqwest::Error>((r.status(), r.bytes().await?))
        }
        .await
        .map_err(&failed)
    } else {
        lent.bytes().await.map(|why| (status, why)).map_err(&failed)
    };
    // Also after a failure: the engine has room for only a few.
    let back = at("/v1/audio/voices/remove")
        .header(header::CONTENT_TYPE, "application/json")
        .body(json!({ "id": id }).to_string())
        .send()
        .await;
    if status.is_success() && !back.is_ok_and(|r| r.status().is_success()) {
        eprintln!("halosd: audio: the engine didn't give a voice back");
    }
    answer
}

/// The same request in the words of Halogen's packages: no "options", and other names.
fn in_package_words(request: &Value, name: &str) -> Value {
    let mut out = request.clone();
    let Some(top) = out.as_object_mut() else {
        return out;
    };
    top.insert("model".into(), name.into());
    let Some(Value::Object(options)) = top.remove("options") else {
        return out;
    };
    for (key, value) in options {
        let key = match key.as_str() {
            "duration_sec" => "seconds",
            "num_steps" | "num_inference_steps" => "steps",
            _ => &key,
        };
        // Lyrics left empty mean no singing, which is what a package does without them.
        if value != "" {
            top.insert(key.into(), value);
        }
    }
    out
}

/// Asks the engine itself for the sound of the package it runs, waking it if it sleeps.
async fn ask_engine(
    app: &Shared,
    m: &Model,
    request: &Value,
    voice: Option<Voice>,
) -> Answer<(StatusCode, Bytes)> {
    let (app2, wanted) = (app.clone(), m.id.clone());
    let beside = blocking(move || {
        let found = crate::second::package(&app2).filter(|(_, m, _)| m.id == wanted);
        let key = app2.config()?.api_key;
        Ok(found.map(|(e, _, name)| (e.port, key, name)))
    })
    .await?;
    let (port, key, name) = match beside {
        // It is loaded already, whether the chat model sleeps or not.
        Some(at) => at,
        None => {
            if idle::must_wait(app) {
                idle::wake(app).await?;
            }
            let (app2, wanted) = (app.clone(), m.id.clone());
            blocking(move || {
                let first = packages(&app2).into_iter().find(|p| !p.beside);
                match (engines::running(&app2), first) {
                    (Some((e, key)), Some(p)) if p.model.id == wanted => {
                        Ok((e.port, key, called(&app2, &p)))
                    }
                    _ => refuse(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "The engine isn't running this model. An admin can start it under Models.",
                    ),
                }
            })
            .await?
        }
    };
    let request = in_package_words(request, &name);
    if let Some(voice) = voice {
        // On its own, so that the voice is taken back also when the caller goes away.
        let task = tokio::spawn(spoken_with(app.clone(), port, key, request, voice));
        return task.await.map_err(anyhow::Error::from)?;
    }
    let failed = unanswered("making it");
    let answer = app
        .http
        .post(format!("http://127.0.0.1:{port}{PATH}"))
        .bearer_auth(key)
        .header(header::CONTENT_TYPE, "application/json")
        .timeout(PATIENCE)
        .body(request.to_string())
        .send()
        .await
        .map_err(&failed)?;
    let status = answer.status();
    Ok((status, answer.bytes().await.map_err(&failed)?))
}

/// Whether a model that writes down recordings is here.
pub fn transcribes_here(app: &App) -> bool {
    downloaded(app, &audio::engine())
        .iter()
        .any(|m| transcribes(m))
}

/// audio.cpp for the Engines page. It isn't one of the engines: it runs beside the one that chats,
/// and starts by itself.
pub fn program(app: &App) -> Value {
    let e = audio::engine();
    let state = if app.audio.turn.try_lock().is_err() {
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
    installed::describe(app, audio::ID, &mut out);
    out
}

pub async fn get(State(app): State<Shared>, _: Someone) -> Answer<Json<Value>> {
    blocking(move || {
        let e = audio::engine();
        let here = downloaded(&app, &e);
        let mut models = Vec::new();
        for m in &e.models {
            let state = if here.iter().any(|x| x.id == m.id) {
                "installed"
            } else if app.jobs.downloading(&m.id) {
                "downloading"
            } else {
                "available"
            };
            models.push(json!({
                "id": m.id, "name": m.name, "makes": makes(m), "about": m.about,
                "download": size_of(m), "state": state, "terms": unaccepted(&app, m)?,
                "memory": needs_gib(m) << 30,
            }));
        }
        let image = if engines::has_image(&app, &e) {
            0
        } else {
            IMAGE_BYTES
        };
        // The engine that can make these too, in place of the chat model.
        let packages = app
            .engines()
            .into_iter()
            .find(|e| crate::hub::checkpoint_env(e).is_some() && engines::can_make_audio(&app, e))
            .map(|e| e.name.clone());
        Ok(Json(
            json!({ "models": models, "engine_download": image, "packages": packages }),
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
        let e = audio::engine();
        let Ok(m) = e.model(&id) else {
            return refuse(StatusCode::NOT_FOUND, "halOS doesn't know that model.");
        };
        if unaccepted(&app, m)?.is_some() {
            return refuse(
                StatusCode::CONFLICT,
                "Read and accept its maker's terms first.",
            );
        }
        let what = What::Known {
            engine: audio::ID.into(),
            model: id.clone(),
        };
        let job = app.jobs.add(&app, what, m.name.clone())?;
        // Its container comes along, so that the first sound doesn't wait for it.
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
    // Not under a sound that is being made.
    let _turn = app.audio.turn.try_lock().map_err(|_| {
        Fail(
            StatusCode::CONFLICT,
            "A sound is being made. Delete it once that is done.".into(),
        )
    })?;
    let inner = app.clone();
    blocking(move || {
        let e = audio::engine();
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

fn dev_stop(app: &App) {
    let _ = engines::podman(app)
        .args(["rm", "-f", "-t", "5", audio::CONTAINER])
        .stdin(Stdio::null())
        .output();
}

pub(crate) fn stop(app: &App) -> anyhow::Result<()> {
    *lock(&app.audio.up) = None;
    if app.env.dev() {
        dev_stop(app);
        return Ok(());
    }
    audio::stop()
}

/// The same container as halos::audio describes, for a machine without systemd user services.
fn start_here(app: &App, e: &Engine, here: &[&Model]) -> anyhow::Result<()> {
    let file = app.env.secure.join("audio.json");
    let text = audio::settings(e, here, "/models", "0.0.0.0");
    system::write_file(&file, text.as_bytes(), 0o644)?;
    let mut c: Command = engines::podman(app);
    c.args(["run", "--detach", "--replace", "--name", audio::CONTAINER]);
    c.arg(format!("--publish=127.0.0.1:{0}:{0}", e.port));
    c.args([
        "--user=0:0",
        "--cap-drop=all",
        "--security-opt=no-new-privileges",
        "--read-only",
    ]);
    c.arg(format!("--volume={}:/halos/server.json:ro", file.display()));
    for m in here {
        let dir = folder_in(&app.env.models, e, m);
        c.arg(format!("--volume={}:/models/{}:ro", dir.display(), m.id));
    }
    c.arg(&e.image).args(audio::arguments("/halos/server.json"));
    system::run(&mut c).map(|_| ())
}

/// Starts it, or starts it again when other models are here than it knows.
fn ensure_up(app: &Shared, e: &Engine) -> anyhow::Result<()> {
    let here = downloaded(app, e);
    let wanted = audio::settings(e, &here, "/models", "0.0.0.0");
    let same = lock(&app.audio.up).as_deref() == Some(wanted.as_str());
    if same && halos::run::healthy(e) {
        return Ok(());
    }
    if !engines::has_image(app, e) {
        anyhow::ensure!(
            !installed::uninstalled(app, audio::ID),
            "{} was uninstalled. An admin can install it again under Engines",
            e.name
        );
        engines::pull(app, e, &Default::default())?;
    }
    stop(app)?;
    crate::folding::release(app);
    if app.env.dev() {
        start_here(app, e, &here)?;
    } else {
        audio::start(e, &here)?;
    }
    let end = Instant::now() + Duration::from_secs(e.health.timeout_s);
    while !halos::run::healthy(e) {
        // systemd gives up after a few tries, and then there is nothing left to wait for.
        if Instant::now() >= end || (!app.env.dev() && !audio::is_running()) {
            return Err(not_started(app, e));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    *lock(&app.audio.up) = Some(wanted);
    Ok(())
}

/// Why it isn't there, in its own last words if it left any.
fn not_started(app: &App, e: &Engine) -> anyhow::Error {
    let log = engines::container_log(app, audio::CONTAINER, 40);
    match engines::reason(&log) {
        Some(why) => anyhow::anyhow!("{} didn't start. Its last words: {why}", e.name),
        None => anyhow::anyhow!("{} didn't start, and didn't say why", e.name),
    }
}

/// What audio.cpp says at this address, or nothing when it isn't there.
fn ask(e: &Engine, path: &str, post: bool) -> Option<Value> {
    let agent: ureq::Agent = halos::run::to_container(Duration::from_secs(20))
        .build()
        .into();
    let url = format!("http://127.0.0.1:{}{path}", e.port);
    let answer = if post {
        agent.post(&url).send_empty()
    } else {
        agent.get(&url).call()
    };
    serde_json::from_str(&answer.ok()?.body_mut().read_to_string().ok()?).ok()
}

/// Takes its models out of memory, for the chat model that is about to load. The next sound loads
/// them again.
pub fn release(app: &App) {
    let e = audio::engine();
    if lock(&app.audio.up).is_some() {
        ask(&e, "/v1/tasks/unload_all_models", true);
    }
}

/// Memory that programs can still take, in GiB.
pub(crate) fn free_gib() -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let kib: u64 = line.split_whitespace().next()?.parse().ok()?;
    Some(kib >> 20)
}

/// A plain no, rather than a machine that runs out of memory halfway.
fn room_for(app: &App, e: &Engine, m: &Model) -> Answer<()> {
    if app.env.dev() {
        return Ok(());
    }
    let list = ask(e, "/v1/models", false).unwrap_or_default();
    let all = list["data"].as_array();
    let loaded =
        |id: &str| all.is_some_and(|a| a.iter().any(|x| x["id"] == id && x["loaded"] == true));
    if loaded(&m.id) {
        return Ok(());
    }
    // The others leave for it, except that the two speech models stay together: live voice
    // takes turns between them.
    let resident = e.models.iter().filter(|x| loaded(&x.id));
    if !stays_beside(m, resident) {
        ask(e, "/v1/tasks/unload_all_models", true);
    }
    let (Some(free), need) = (free_gib(), needs_gib(m)) else {
        return Ok(());
    };
    if free < need {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "There isn't enough free memory for {}: it takes about {need} GB and {free} GB \
                 is free. Choose a smaller chat model, or stop the engine under Engines.",
                m.name
            ),
        );
    }
    Ok(())
}

/// Whether the models in memory can stay while this one loads.
fn stays_beside<'a>(m: &Model, mut resident: impl Iterator<Item = &'a Model>) -> bool {
    let speech = |x: &Model| reads_aloud(x) || transcribes(x);
    speech(m) && resident.all(speech)
}

// ---- Requests -------------------------------------------------------------------------------------

/// The settings a request may give, with what each takes.
enum Takes {
    Number(f64, f64),
    Text(usize),
}

fn settings_of(m: &Model) -> &'static [(&'static str, Takes)] {
    if is_music(m) {
        &[
            ("duration_sec", Takes::Number(1.0, 600.0)),
            ("lyrics", Takes::Text(6000)),
            ("language", Takes::Text(10)),
            ("num_inference_steps", Takes::Number(1.0, 100.0)),
        ]
    } else {
        &[
            ("duration_sec", Takes::Number(0.1, 30.0)),
            ("negative_prompt", Takes::Text(1000)),
            ("num_steps", Takes::Number(1.0, 200.0)),
            ("guidance_scale", Takes::Number(0.0, 20.0)),
        ]
    }
}

/// What goes on to audio.cpp: only what halOS knows. It has settings that read files.
fn checked(m: &Model, request: &Map<String, Value>) -> Result<Value, String> {
    let input = request.get("input").and_then(Value::as_str).map(str::trim);
    let input = match input {
        Some(t) if !t.is_empty() && t.len() <= 4000 => t,
        _ => return Err("Describe the sound in \"input\", in at most 4000 letters.".into()),
    };
    if request.get("stream").is_some_and(|s| s != false) || request.contains_key("stream_format") {
        return Err("Sounds come in one piece. Leave \"stream\" out.".into());
    }
    let format = request.get("response_format");
    if format.is_some_and(|f| f != "wav") {
        return Err("Sounds are WAV files. Leave \"response_format\" out, or say \"wav\".".into());
    }
    let mut out = json!({ "model": m.id, "input": input, "response_format": "wav" });
    if let Some(seed) = request.get("seed") {
        if !seed.is_u64() {
            return Err("\"seed\" is a whole number.".into());
        }
        out["seed"] = seed.clone();
    }
    let given = match request.get("options") {
        None | Some(Value::Null) => return Ok(out),
        Some(Value::Object(o)) => o,
        Some(_) => return Err("\"options\" is an object.".into()),
    };
    let known = settings_of(m);
    let mut options = Map::new();
    for (name, value) in given {
        let Some((_, takes)) = known.iter().find(|k| k.0 == name) else {
            let all: Vec<&str> = known.iter().map(|k| k.0).collect();
            return Err(format!(
                "\"{name}\" isn't an option of {}. It takes: {}.",
                m.id,
                all.join(", ")
            ));
        };
        let fits = match *takes {
            Takes::Number(least, most) => value.as_f64().is_some_and(|n| n >= least && n <= most),
            Takes::Text(most) => value.as_str().is_some_and(|t| t.len() <= most),
        };
        if !fits {
            return Err(match *takes {
                Takes::Number(least, most) => {
                    format!("\"{name}\" is a number from {least} to {most}.")
                }
                Takes::Text(most) => format!("\"{name}\" is text of at most {most} letters."),
            });
        }
        options.insert(name.clone(), value.clone());
    }
    out["options"] = Value::Object(options);
    Ok(out)
}

/// The sound model a request is for, if it is for one.
pub fn wanted(body: &[u8]) -> Option<(Model, Map<String, Value>)> {
    let request: Map<String, Value> = serde_json::from_slice(body).ok()?;
    let name = request.get("model")?.as_str()?;
    let m = audio::engine().model(name).ok()?.clone();
    Some((m, request))
}

pub(crate) fn in_their_form(f: &Fail) -> Value {
    let kind = if f.0.is_server_error() {
        "server_error"
    } else {
        "invalid_request_error"
    };
    json!({ "error": { "message": f.1, "type": kind, "code": kind } })
}

/// The port of the sound maker, started and with room for this model.
pub(crate) async fn ready_for(app: &Shared, m: &Model, admin: bool) -> Answer<u16> {
    let (app, m) = (app.clone(), m.clone());
    blocking(move || {
        let e = audio::engine();
        if !downloaded(&app, &e).iter().any(|x| x.id == m.id) {
            let page = if is_sound(&m) {
                "Music & sounds"
            } else {
                "Speech"
            };
            return refuse(
                StatusCode::NOT_FOUND,
                format!(
                    "{} isn't downloaded. An admin can get it under {page}.",
                    m.name
                ),
            );
        }
        ensure_up(&app, &e).map_err(|err| {
            eprintln!("halosd: audio: {err:#}");
            engines::wouldnt_start(&app, &e, &err, admin)
        })?;
        room_for(&app, &e, &m)?;
        Ok(e.port)
    })
    .await
}

/// What to say when the sound maker gives no answer.
pub(crate) fn unanswered(doing: &'static str) -> impl Fn(reqwest::Error) -> Fail {
    move |err| {
        eprintln!("halosd: audio: {err}");
        Fail(
            StatusCode::BAD_GATEWAY,
            format!("The sound maker stopped while {doing}. It may have run out of memory."),
        )
    }
}

/// An answer that begins at once and holds what `made` gives when it is done.
pub(crate) fn later(made: impl Future<Output = Bytes> + Send + 'static) -> Body {
    Body::from_stream(futures_util::stream::once(async move {
        Ok::<_, std::convert::Infallible>(made.await)
    }))
}

async fn produce(
    app: &Shared,
    m: &Model,
    request: Value,
    owner: Option<String>,
    admin: bool,
    timer: Option<&mut Timer>,
    voice: Option<Voice>,
) -> Answer<Bytes> {
    let _turn = app.audio.turn.lock().await;
    if let Some(t) = timer {
        t.begin();
    }
    let size = size_asked(m, &request);
    let (expected, learned) = History::load(&times_file(app)).estimate(&m.id, is_music(m), size);
    let since = Instant::now();
    *lock(&app.audio.now) = Some(Making {
        owner,
        since,
        expected,
        learned,
    });
    let _noted = Noted(app.clone());
    let failed = unanswered("making it");
    // A package runs in the engine; audio.cpp's models are files of its own.
    let mut _inside = None;
    let (status, body) = if m.format == Format::Loom {
        _inside = Some(idle::enter(app, &Method::POST, PATH));
        ask_engine(app, m, &request, voice).await?
    } else {
        let port = ready_for(app, m, admin).await?;
        let answer = app
            .http
            .post(format!("http://127.0.0.1:{port}{PATH}"))
            .header(header::CONTENT_TYPE, "application/json")
            .timeout(PATIENCE)
            .body(request.to_string())
            .send()
            .await
            .map_err(&failed)?;
        let status = answer.status();
        (status, answer.bytes().await.map_err(&failed)?)
    };
    if !status.is_success() {
        let said: Value = serde_json::from_slice(&body).unwrap_or_default();
        let message = said["error"]["message"]
            .as_str()
            .unwrap_or("it didn't say why");
        eprintln!("halosd: audio: {status}: {message}");
        return refuse(
            StatusCode::BAD_GATEWAY,
            format!("The sound couldn't be made: {message}"),
        );
    }
    // Speech is quick, and says nothing about how long a sound takes.
    if !is_sound(m) {
        return Ok(body);
    }
    let file = times_file(app);
    let mut history = History::load(&file);
    history.add(&m.id, size, since.elapsed().as_secs_f64());
    if let Err(e) = history.save(&file) {
        eprintln!("halosd: audio: {e:#}");
    }
    Ok(body)
}

/// The model to try the sound maker with: an effect is quicker to make than a song.
pub fn to_try(app: &App) -> Option<Model> {
    let e = audio::engine();
    let mut all = downloaded(app, &e);
    all.retain(|m| is_sound(m));
    all.sort_by_key(|m| is_music(m));
    all.first().map(|m| (*m).clone())
}

/// A short sound, for the self-test. It counts for nobody. An effect is asked for as the page asks
/// for one that nobody changed: five seconds in 50 steps.
pub async fn sample(app: &Shared, m: &Model) -> Result<Bytes, String> {
    let options = if is_music(m) {
        json!({ "duration_sec": 10, "lyrics": "[Instrumental]" })
    } else {
        json!({ "duration_sec": 5, "num_steps": 50 })
    };
    let request = json!({ "model": m.id, "input": "rain on a tin roof",
                          "response_format": "wav", "options": options });
    produce(app, m, request, None, true, None, None)
        .await
        .map_err(|f| f.1)
}

/// Keeps it in Artifacts. What was made is theirs even when it can't be kept, and the page says why.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn keep(
    app: &Shared,
    owner: String,
    kind: Kind,
    title: String,
    m: &Model,
    ending: &'static str,
    reference: String,
    bytes: Bytes,
    took: Option<made::Took>,
) -> Answer<()> {
    let (app, model) = (app.clone(), m.name.clone());
    blocking(move || {
        let new = New {
            kind,
            title: &title,
            model: &model,
            ending,
            r#ref: &reference,
            took,
        };
        let _ = artifacts::keep(&app, &owner, new, &bytes);
        Ok(())
    })
    .await
}

/// Makes the sound or the speech, counts that it was made, and keeps it when somebody made it on
/// halOS's page.
#[allow(clippy::too_many_arguments)]
async fn counted(
    app: Shared,
    who: Caller,
    m: Model,
    request: Value,
    format: speech::Format,
    reference: String,
    voice: Option<Voice>,
    live: bool,
) -> Answer<Bytes> {
    // Only a sign-in: an app that uses somebody's key isn't their page.
    let owner = (who.key.is_none() && !live).then(|| who.name.clone());
    let title = request["input"].as_str().unwrap_or_default().to_owned();
    let admin = who.role == Role::Admin;
    let (kind, made_kind) = if reads_aloud(&m) {
        (Kind::Speech, made::Kind::Speech)
    } else if is_music(&m) {
        (Kind::Music, made::Kind::Music)
    } else {
        (Kind::Sound, made::Kind::Sound)
    };
    let detail = if reads_aloud(&m) {
        format!("{} characters of text", title.chars().count())
    } else {
        let size = size_asked(&m, &request);
        format!("{} seconds long, {} steps", size.length, size.steps)
    };
    let mut timer = Timer::new(&app, &who, made_kind, &m.name, detail);
    let timed = Some(&mut timer);
    let sound = produce(&app, &m, request, owner.clone(), admin, timed, voice).await;
    let sound = match sound {
        Ok(s) => speech::in_format(&app, s, format).await,
        Err(e) => Err(e),
    };
    let end = match &sound {
        Ok(_) => End::Made(1),
        Err(_) => End::Failed,
    };
    let took = timer.end(end);
    let sound = sound?;
    if let Some(owner) = owner {
        keep(
            &app,
            owner,
            kind,
            title,
            &m,
            format.ending(),
            reference,
            sound.clone(),
            took,
        )
        .await?;
    }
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
    Ok(sound)
}

/// Answers a request for a sound. `patient`: halOS's own page asks. Making a song takes longer than
/// a browser waits for an answer to begin, so it begins at once, and holds the sound or the reason
/// there is none.
#[allow(clippy::too_many_arguments)]
pub async fn answer(
    app: Shared,
    who: Caller,
    m: Model,
    request: Map<String, Value>,
    patient: bool,
    reference: String,
    turn: Turn,
    // Said in a live conversation, which is kept as the chat and not as a recording.
    live: bool,
) -> Response {
    if transcribes(&m) {
        let why = format!(
            "{} writes down recordings. Send them to {}.",
            m.name,
            speech::PATH
        );
        let f = Fail(StatusCode::BAD_REQUEST, why);
        return (f.0, Json(in_their_form(&f))).into_response();
    }
    // A voice of the caller's own. A key that is nobody's has none.
    let mut voice = None;
    if m.id == voices::CLONES
        && let Some(named) = own_voice(&request)
    {
        let (app, user, named) = (app.clone(), who.name.clone(), named.to_owned());
        let nobodys = who.kind == "service";
        let found = blocking(move || {
            let found = match nobodys {
                true => None,
                false => voices::find(&app, &user, &named)?,
            };
            match found {
                Some(v) => Ok(v),
                None => refuse(
                    StatusCode::BAD_REQUEST,
                    "You have no voice of that name. Leave \"voice\" out, or add one in halOS.",
                ),
            }
        })
        .await;
        match found {
            Ok(v) => voice = Some(v),
            Err(f) => return (f.0, Json(in_their_form(&f))).into_response(),
        }
    }
    let checked = if reads_aloud(&m) && m.format == Format::Loom {
        speech::checked_package(&m, &request)
    } else if reads_aloud(&m) {
        speech::checked(&m, &request)
    } else {
        checked(&m, &request).map(|r| (r, speech::Format::Wav))
    };
    let (mut request, format) = match checked {
        Ok(r) => r,
        Err(why) => {
            let f = Fail(StatusCode::BAD_REQUEST, why);
            return (f.0, Json(in_their_form(&f))).into_response();
        }
    };
    if let Some(v) = &voice {
        let input = request["input"].as_str().unwrap_or_default();
        match told(request["instructions"].as_str(), &v.words, input) {
            Some(t) => request["instructions"] = t.into(),
            None => {
                if let Some(o) = request.as_object_mut() {
                    o.remove("instructions");
                }
            }
        }
    }
    let work = counted(app, who, m, request, format, reference, voice, live);
    // The caller's place is taken for as long as the work goes on, also when the answer is on
    // its way before the work is done.
    let made = async move {
        let _turn = turn;
        work.await
    };
    let guard = [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        ),
        (header::CACHE_CONTROL, "no-store"),
    ];
    if !patient {
        return match made.await {
            Ok(sound) => (
                guard,
                [(header::CONTENT_TYPE, format.content_type())],
                sound,
            )
                .into_response(),
            Err(f) => (f.0, Json(in_their_form(&f))).into_response(),
        };
    }
    let body = later(async move {
        match made.await {
            Ok(sound) => sound,
            Err(f) => Bytes::from(in_their_form(&f).to_string()),
        }
    });
    (guard, [("x-accel-buffering", "no")], body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> Model {
        audio::engine().model(id).unwrap().clone()
    }

    fn of(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_package_is_asked_in_its_own_words() {
        let asked = json!({ "model": "loom-x", "input": "rain", "response_format": "wav",
                            "options": { "duration_sec": 5, "num_steps": 50, "lyrics": "" } });
        assert_eq!(
            in_package_words(&asked, "wenis/x"),
            json!({ "model": "wenis/x", "input": "rain", "response_format": "wav",
                    "seconds": 5, "steps": 50 })
        );
    }

    #[test]
    fn only_what_halos_knows_goes_on() {
        let music = model("ace-music-v1-flash");
        let out = checked(
            &music,
            &of(json!({ "model": "x", "input": " a song ", "voice": "alloy", "seed": 3,
                        "voice_ref": "/etc/passwd", "options": { "duration_sec": 30, "lyrics": "" } })),
        )
        .unwrap();
        assert_eq!(
            out,
            json!({ "model": "ace-music-v1-flash", "input": "a song", "response_format": "wav",
                    "seed": 3, "options": { "duration_sec": 30, "lyrics": "" } })
        );
        for bad in [
            json!({ "input": "" }),
            json!({ "input": "a", "stream": true }),
            json!({ "input": "a", "response_format": "mp3" }),
            json!({ "input": "a", "options": { "abc_file": "/etc/passwd" } }),
            json!({ "input": "a", "options": { "duration_sec": 601 } }),
            json!({ "input": "a", "options": { "negative_prompt": "x" } }),
        ] {
            assert!(checked(&music, &of(bad.clone())).is_err(), "{bad}");
        }
        let effects = model("moss-soundeffect-v2");
        let long = json!({ "input": "rain", "options": { "duration_sec": 31 } });
        assert!(checked(&effects, &of(long)).is_err());
    }

    #[test]
    fn a_request_for_another_model_is_left_alone() {
        assert!(wanted(br#"{"model":"moss-soundeffect-v2","input":"a"}"#).is_some());
        assert!(wanted(br#"{"model":"kokoro","input":"a"}"#).is_none());
        assert!(wanted(b"not json").is_none());
    }

    #[test]
    fn only_the_two_speech_models_stay_in_memory_together() {
        let e = audio::engine();
        let m = |id: &str| e.model(id).unwrap();
        let (voice, ears) = (m("supertonic-3"), m("parakeet-tdt-0.6b-v3"));
        let (music, effects) = (m("ace-music-v1-flash"), m("moss-soundeffect-v2"));
        assert!(stays_beside(ears, [voice].into_iter()));
        assert!(stays_beside(voice, [ears].into_iter()));
        assert!(!stays_beside(voice, [music].into_iter()));
        assert!(!stays_beside(music, [voice, ears].into_iter()));
        assert!(!stays_beside(effects, [music].into_iter()));
        // Nothing there: nothing to take out, and nothing to keep for.
        assert!(stays_beside(voice, [].into_iter()));
    }
}
