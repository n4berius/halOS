//! 3D models made out of pictures, by Loom packages that Halogen runs in place of its chat model.
//!
//! The packages are ready-made repositories on Hugging Face that the catalog on GitHub doesn't
//! list, so halOS names them here, each at one version of its files. They hold programs that run on
//! the graphics chip: another version gets here with halOS, not by itself.
//!
//! halOS's own page sends pictures. They are checked, the engine is asked in its own words, and the
//! `.glb` file that comes back is kept in Artifacts. Apps ask the engine as it is.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use anyhow::{Context, Result};
use axum::body::Bytes;
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use halos::config::Choice;
use halos::engine::{Engine, Format, MESH, MemoryDefaults, Model, ModelFile};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::app::{Answer, App, Fail, blocking, refuse};
use crate::artifacts::{self, Kind, New};
use crate::audio::{PATIENCE, in_their_form, later, unanswered};
use crate::auth::Caller;
use crate::hub::checkpoint_env;
use crate::loom::{Program, loom_memory};
use crate::made::{self, End, Timer};
use crate::models::{self, hub};
use crate::usage::{Named, Sum, Turn};
use crate::{Shared, engines, idle, makers};

/// Where halOS's page and apps ask for a 3D model.
pub const PATH: &str = "/v1/3d/generations";

struct Package {
    id: &'static str,
    name: &'static str,
    repo: &'static str,
    revision: &'static str,
    /// It takes several pictures of one object, not one.
    views: bool,
    about: &'static str,
}

const PACKAGES: [Package; 3] = [
    Package {
        id: "loom-3d-pixal3d",
        name: "Pixal3D",
        repo: "peonist-ai/pixal3d-loom",
        revision: "3ca49549341ed411b40e5ddfc071e3d68856286b",
        views: false,
        about: "Makes a 3D model from one picture. Its maker measured about 1 minute, or 4 at high \
                detail.",
    },
    Package {
        id: "loom-3d-trellis2",
        name: "TRELLIS.2",
        repo: "peonist-ai/trellis2-4b-loom",
        revision: "855ee67307ee814b193d837fe273c6a42afaf3cc",
        views: false,
        about: "Makes a 3D model from one picture. Its maker measured about 1.5 minutes, or 10 at \
                high detail.",
    },
    Package {
        id: "loom-3d-pixal3d-views",
        name: "Pixal3D, several pictures",
        repo: "peonist-ai/pixal3d-mv-loom",
        revision: "8e1e3c5e0be68cecb6d14637d5201ce31fc0928d",
        views: true,
        about: "Makes a 3D model from 4, 6 or 8 pictures of one object, for the sides one picture \
                can't show. How long it takes hasn't been measured.",
    },
];

const LICENCE: &str = "It includes Meta's DINOv3 under Meta's licence: commercial use is allowed; \
                       military, nuclear, spying and weapons uses are not. Accept it on its Hugging \
                       Face page too, and add your token under Users and keys.";

fn package(repo: &str) -> Option<&'static Package> {
    PACKAGES.iter().find(|p| p.repo == repo)
}

/// Halogen takes pictures of one object from 0.26.0 on.
pub fn serves(e: &Engine) -> bool {
    let mut parts = e.version.split('.').map_while(|p| p.parse::<u32>().ok());
    e.id == "halogen" && (parts.next(), parts.next()) >= (Some(0), Some(26))
}

pub fn no_mesh(e: &Engine) -> String {
    format!(
        "{} {} can't make 3D models. A newer version may: look under Engines.",
        e.name, e.version
    )
}

/// Whether there are terms to read and accept before the download.
pub fn has_terms(repo: &str) -> bool {
    package(repo).is_some()
}

/// The terms, in halOS's words: the repository's own file opens only once they are accepted.
pub fn terms(repo: &str) -> Value {
    json!({
        "text": "These 3D models are made with several models under the MIT or Apache 2.0 licence, \
                 and with DINOv3 by Meta under the DINOv3 License.\n\nThe DINOv3 License allows use \
                 and commercial use without a fee. It does not allow use for military or warfare \
                 purposes, nuclear industries, espionage, or making or using guns or illegal \
                 weapons, or anything that trade sanctions or export rules forbid. If you pass the \
                 model files on, the licence goes with them.\n\nThis is a summary. Read the licence \
                 itself before you accept it.\n\nBefore the download also works, you have to press \
                 Agree on this model's page on Hugging Face and add your Hugging Face token to halOS \
                 under Users and keys.",
        "url": "https://github.com/facebookresearch/dinov3/blob/main/LICENSE.md",
        "page": format!("https://huggingface.co/{repo}"),
    })
}

/// Whether a file of the repository is one the package needs.
fn belongs(path: &str) -> bool {
    let tools = path.ends_with(".py") || path == "README.md" || path == "provenance.json";
    !tools
        && path
            .split('/')
            .all(|s| !s.is_empty() && !s.starts_with('.'))
}

/// The packages, as far as Hugging Face lists them. What was found before isn't asked for again:
/// the versions don't change.
pub fn look(app: &Shared, e: &Engine, found: &[Program]) -> Vec<Program> {
    if !serves(e) {
        return Vec::new();
    }
    PACKAGES
        .iter()
        .filter_map(|p| {
            if let Some(known) = found.iter().find(|f| f.model.id == p.id) {
                return Some(known.clone());
            }
            program(app, e, p)
                .inspect_err(|err| eprintln!("halosd: {}: {err:#}", p.repo))
                .ok()
        })
        .collect()
}

fn program(app: &Shared, e: &Engine, p: &Package) -> Result<Program> {
    // The stand-in for Hugging Face has versions of its own.
    let at = (!app.env.fake_files).then_some(p.revision);
    let t = hub(app).tree(p.repo, at)?;
    let files: Vec<ModelFile> = t
        .files
        .iter()
        .filter(|(path, _)| belongs(path))
        .map(|(path, _)| ModelFile {
            path: path.clone(),
            // Read at the download: before an account has access, the list doesn't give them.
            sha256: String::new(),
            from: None,
            convert: None,
        })
        .collect();
    let size = files
        .iter()
        .filter_map(|f| t.files.get(&f.path))
        .map(|f| f.size)
        .sum::<u64>();
    let mut settings = BTreeMap::new();
    if e.setting("HALOGEN_LOOM_PRESET").is_ok() {
        settings.insert("HALOGEN_LOOM_PRESET".into(), "default".into());
    }
    let mut memory = loom_memory(size as f64 / (1u64 << 30) as f64);
    // Its maker measured about 32 GiB while it works.
    memory.work_gib = 16.0;
    memory.work_small_gib = 16.0;
    let model = Model {
        borrowed: false,
        id: p.id.into(),
        name: p.name.into(),
        about: format!("{} halOS hasn't tested it. {LICENCE}", p.about),
        min_memory_gib: 0,
        download_gib: size.div_ceil(1 << 30),
        repo: t.repo.clone(),
        revision: t.commit.clone(),
        env: BTreeMap::from([(
            checkpoint_env(e).context("no Loom here")?,
            "{dir}".to_owned(),
        )]),
        memory_defaults: vec![MemoryDefaults {
            max_memory_gib: 1 << 20,
            settings,
        }],
        needs: vec![],
        format: Format::Loom,
        memory: Some(memory),
        speed: String::new(),
        reach: None,
        tags: vec![MESH.into()],
        files,
    };
    Ok(Program {
        model,
        size,
        own: Vec::new(),
        folder: String::new(),
        commit: String::new(),
    })
}

/// The model with the hash of every file, ready to download. They are asked for now, with the
/// token there is now, and need an account that has accepted the terms.
pub fn ready(app: &Shared, p: &Program) -> Result<Model> {
    let mut m = p.model.clone();
    let hub = hub(app);
    let t = hub.tree(&m.repo, Some(&m.revision))?;
    for f in &mut m.files {
        f.sha256 = hub.sha256(&t, &f.path)?;
    }
    Ok(m)
}

/// Says why a download wouldn't start, such as terms not accepted on Hugging Face yet.
pub fn can_download(app: &Shared, p: &Program) -> Answer<()> {
    let hub = hub(app);
    hub.tree(&p.model.repo, Some(&p.model.revision))
        .and_then(|t| hub.sha256(&t, "model.json"))
        .map(drop)
        .map_err(crate::app::bad)
}

/// Remembers the chat model that a 3D model is about to take the place of, so that the page can
/// bring it back.
pub fn note_chat_model(app: &App, m: &Model) -> Answer<()> {
    if !m.makes_mesh() {
        return Ok(());
    }
    let conf = app.config()?;
    let running = || {
        let e = app.engine(conf.active.as_deref()?).ok()?;
        let id = conf.engines.get(&e.id)?.model.clone()?;
        e.model(&id)
            .is_ok_and(Model::writes)
            .then(|| (e.id.clone(), id))
    };
    if let Some(before) = running() {
        app.change_web(|w| {
            w.chat_before = Some(before);
            Ok(())
        })?;
    }
    Ok(())
}

fn loaded(app: &App, e: &str, m: &str) -> bool {
    let chosen = |c: &Choice| c.model.as_deref() == Some(m);
    app.config().is_ok_and(|conf| {
        conf.active.as_deref() == Some(e) && conf.engines.get(e).is_some_and(chosen)
    })
}

/// The downloaded packages, for the page.
pub fn choices(app: &App) -> Vec<Map<String, Value>> {
    let mut all = Vec::new();
    let before = app.web(|w| w.chat_before.clone()).ok().flatten();
    let back = before.and_then(|(e, m)| {
        let e = app.engine(&e).ok()?;
        let m = e.model(&m).ok()?;
        models::installed(app, &e, m).then(|| json!({ "engine": e.id, "id": m.id, "name": m.name }))
    });
    for e in app.engines().into_iter().filter(|e| serves(e)) {
        for m in &e.models {
            if m.borrowed || !m.makes_mesh() || !models::installed(app, &e, m) {
                continue;
            }
            let mut c = makers::choice("mesh", (&e.id, &e.name), "instead", m);
            c.insert("loaded".into(), loaded(app, &e.id, &m.id).into());
            c.insert(
                "views".into(),
                package(&m.repo).is_some_and(|p| p.views).into(),
            );
            if let Some(back) = &back {
                c.insert("back".into(), back.clone());
            }
            all.push(c);
        }
    }
    all
}

/// The largest request: eight pictures.
pub const LARGEST: usize = 48 << 20;
/// The largest picture, as a file.
const PICTURE: usize = 8 << 20;
/// The largest 3D model that is taken from the engine.
const MADE: usize = 200 << 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    model: String,
    image: Option<String>,
    images: Option<Vec<String>>,
    #[serde(default)]
    options: Options,
    /// What to call it in Artifacts.
    #[serde(default)]
    title: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    resolution: Option<u32>,
}

fn is_png(text: &str) -> bool {
    text.len() <= PICTURE.div_ceil(3) * 4
        && BASE64
            .decode(text)
            .is_ok_and(|b| b.starts_with(b"\x89PNG\r\n\x1a\n"))
}

/// The request for the engine, with nothing in it but what halOS knows.
fn in_engine_words(asked: &Asked, views: bool, served: &str) -> Result<Value, &'static str> {
    let resolution = asked.options.resolution.unwrap_or(512);
    if ![512, 1024].contains(&resolution) {
        return Err("Choose Standard or High.");
    }
    let mut out = json!({ "model": served, "resolution": resolution });
    let pictures: Vec<&String> = match (&asked.image, &asked.images) {
        (Some(one), None) if !views => {
            out["image"] = one.as_str().into();
            vec![one]
        }
        (None, Some(all)) if views && [4, 6, 8].contains(&all.len()) => {
            out["camera_rig"] = format!("orbit{}", all.len()).into();
            out["images"] = json!(all);
            all.iter().collect()
        }
        _ if views => return Err("This model needs 4, 6 or 8 pictures."),
        _ => return Err("This model needs one picture."),
    };
    if !pictures.iter().all(|p| is_png(p)) {
        return Err("A picture is too large, or isn't a PNG picture.");
    }
    Ok(out)
}

/// Asks the engine, counts it, and keeps what came back.
async fn made(app: Shared, who: Caller, reference: String, body: Bytes) -> Answer<Bytes> {
    let asked: Asked = serde_json::from_slice(&body).map_err(|_| {
        Fail(
            StatusCode::BAD_REQUEST,
            "That request can't be read.".into(),
        )
    })?;
    if idle::must_wait(&app) {
        idle::wake(&app).await?;
    }
    let _inside = idle::enter(&app, &Method::POST, PATH);
    let app2 = app.clone();
    let (port, key, id, name, title, request) = blocking(move || {
        let running = engines::running(&app2);
        let found = running.and_then(|(e, key)| {
            let m = e.model(&asked.model).ok()?;
            let here = m.makes_mesh() && serves(&e) && loaded(&app2, &e.id, &m.id);
            here.then(|| (e.clone(), key, m.clone()))
        });
        let Some((e, key, m)) = found else {
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "The engine isn't running this model. An admin can load it on this page.",
            );
        };
        let views = package(&m.repo).is_some_and(|p| p.views);
        let served = engines::summary(&app2, &e).model_name;
        match in_engine_words(&asked, views, &served) {
            Ok(request) => Ok((e.port, key, m.id, m.name, asked.title, request)),
            Err(why) => refuse(StatusCode::BAD_REQUEST, why),
        }
    })
    .await?;
    let detail = match request["resolution"].as_u64() {
        Some(1024..) => "High detail",
        _ => "Standard detail",
    };
    let mut timer = Timer::new(&app, &who, made::Kind::Mesh, &name, detail.to_owned());
    timer.begin();
    let result: Answer<Vec<u8>> = async {
        let failed = unanswered("making it");
        let mut answer = app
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
        let mut out = Vec::new();
        while let Some(part) = answer.chunk().await.map_err(&failed)? {
            if out.len() + part.len() > MADE {
                return refuse(
                    StatusCode::BAD_GATEWAY,
                    "The 3D model that came back is too large.",
                );
            }
            out.extend_from_slice(&part);
        }
        if !status.is_success() || !out.starts_with(b"glTF") {
            let said: Value = serde_json::from_slice(&out).unwrap_or_default();
            let message = said["error"]["message"]
                .as_str()
                .unwrap_or("it didn't say why");
            eprintln!("halosd: 3D model: {status}: {message}");
            return refuse(
                StatusCode::BAD_GATEWAY,
                format!("The engine couldn't make it: {message}"),
            );
        }
        Ok(out)
    }
    .await;
    let end = match &result {
        Ok(_) => End::Made(1),
        Err(_) => End::Failed,
    };
    let took = timer.end(end);
    let out = result?;
    let counted = Named {
        id,
        name: name.clone(),
        ..Default::default()
    };
    let one = Sum {
        requests: 1,
        ..Default::default()
    };
    app.count(&who, &counted, one);
    let out = Bytes::from(out);
    let file = out.clone();
    blocking(move || {
        let new = New {
            kind: Kind::Mesh,
            title: &title,
            model: &name,
            ending: "glb",
            r#ref: &reference,
            took,
        };
        // It is theirs even when it can't be kept, and the page says why.
        let _ = artifacts::keep(&app, &who.name, new, &file);
        Ok(())
    })
    .await?;
    Ok(out)
}

/// Who has one being made. Each is held in memory whole, so a person has one at a time.
static BUSY: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

struct Making(String);

impl Making {
    fn start(name: &str) -> Option<Making> {
        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        busy.insert(name.to_owned())
            .then(|| Making(name.to_owned()))
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        BUSY.lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// Answers halOS's own page. The answer begins at once, however long the work takes.
pub async fn answer(
    app: Shared,
    who: Caller,
    reference: String,
    body: Bytes,
    turn: Turn,
) -> Response {
    let Some(making) = Making::start(&who.name) else {
        return Fail(
            StatusCode::TOO_MANY_REQUESTS,
            "You already have a 3D model being made. Wait for it to finish.".into(),
        )
        .into_response();
    };
    let work = async move {
        let (_turn, _making) = (turn, making);
        match made(app, who, reference, body).await {
            Ok(out) => out,
            Err(f) => Bytes::from(in_their_form(&f).to_string()),
        }
    };
    let guard = [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        ),
        (header::CACHE_CONTROL, "no-store"),
        // The answer begins before it is known whether a model or an error follows.
        (header::CONTENT_TYPE, "application/octet-stream"),
    ];
    (guard, [("x-accel-buffering", "no")], later(work)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(v: Value) -> Result<Asked, serde_json::Error> {
        serde_json::from_value(v)
    }

    fn png() -> String {
        BASE64.encode(b"\x89PNG\r\n\x1a\nrest")
    }

    #[test]
    fn a_person_has_one_being_made_at_a_time() {
        let first = Making::start("sam").unwrap();
        assert!(Making::start("sam").is_none());
        assert!(Making::start("robin").is_some());
        drop(first);
        assert!(Making::start("sam").is_some());
    }

    #[test]
    fn only_what_halos_knows_goes_to_the_engine() {
        let one = asked(json!({ "model": "x", "image": png(), "title": "chair" })).unwrap();
        let out = in_engine_words(&one, false, "wenis/x").unwrap();
        assert_eq!(
            out,
            json!({ "model": "wenis/x", "image": png(), "resolution": 512 })
        );
        assert!(in_engine_words(&one, true, "m").is_err());
        let four = asked(
            json!({ "model": "x", "images": [png(), png(), png(), png()],
            "options": { "resolution": 1024 } }),
        )
        .unwrap();
        let out = in_engine_words(&four, true, "m").unwrap();
        assert_eq!(
            (&out["camera_rig"], &out["resolution"]),
            (&json!("orbit4"), &json!(1024))
        );
        assert!(in_engine_words(&four, false, "m").is_err());
        // Such as a mesh so dense that it fills the drive, or more than a picture.
        assert!(asked(json!({ "model": "x", "image": png(), "raw": true })).is_err());
        assert!(asked(json!({ "model": "x", "options": { "steps": 9 } })).is_err());
        let text = asked(json!({ "model": "x", "image": BASE64.encode(b"<svg>") })).unwrap();
        assert!(in_engine_words(&text, false, "m").is_err());
    }

    #[test]
    fn tools_and_notes_stay_behind() {
        for yes in [
            "model.json",
            "program/dit.loom",
            "weights/a/b.safetensors",
            "DINOv3-LICENSE.md",
        ] {
            assert!(belongs(yes), "{yes}");
        }
        for no in [
            "prepare_weights.py",
            "README.md",
            "provenance.json",
            ".gitattributes",
            "a/../b",
        ] {
            assert!(!belongs(no), "{no}");
        }
    }

    #[test]
    fn every_package_is_pinned_to_one_version() {
        for p in &PACKAGES {
            assert!(
                p.revision.len() == 40 && crate::hub::is_repo(p.repo),
                "{}",
                p.repo
            );
        }
    }
}
