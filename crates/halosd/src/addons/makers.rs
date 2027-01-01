//! What the models here can make beside text, and with which engine. Each entry of `makes.json`
//! says which models of an engine do a job and which options they take. The pages build themselves
//! from that: they know jobs, not engines.
//!
//! Halogen's small models on the NPU are asked through the engine. halOS's own page says so with
//! `x-halos-engine`, and what comes back is kept in Artifacts as the other engines' work is. Apps
//! ask the engine as before.

use std::sync::LazyLock;

use axum::body::Bytes;
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use halos::engine::{Engine, Model};
use halos::{audio, images};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Answer, App, Fail, blocking, refuse};
use crate::artifacts::{self, Kind, New};
use crate::audio::{PATIENCE, in_their_form, later, unanswered};
use crate::auth::{Caller, Role};
use crate::gateway::HELPERS;
use crate::made::{self, End, Timer};
use crate::usage::{Named, Sum, Turn};
use crate::{Shared, engines, idle, models};

#[derive(Deserialize)]
struct Declared {
    /// The options of a package that the engine runs in place of its chat model, by what it makes.
    packages: std::collections::BTreeMap<String, Value>,
    makers: Vec<Maker>,
}

#[derive(Deserialize)]
pub struct Maker {
    engine: String,
    /// One of the engine's small models on the NPU.
    #[serde(default)]
    npu: bool,
    /// Ids, or beginnings of ids ending in `*`.
    models: Vec<String>,
    pub job: String,
    /// The engine serves one model of this job at a time.
    #[serde(default)]
    one: bool,
    /// The options, and whatever else the page needs to know, passed on as they are.
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}

static DECLARED: LazyLock<Declared> = LazyLock::new(|| {
    // A mistake in the file fails the tests below.
    serde_json::from_str(include_str!("makes.json")).expect("makes.json")
});

/// The declaration for a model of an engine. The first that names it wins.
fn declared(engine: &str, npu: bool, model: &str) -> Option<&'static Maker> {
    DECLARED.makers.iter().find(|m| {
        m.engine == engine
            && m.npu == npu
            && m.models.iter().any(|p| match p.strip_suffix('*') {
                Some(start) => model.starts_with(start),
                None => p == model,
            })
    })
}

/// What a small model on the NPU is for, and whether only one of its kind can be on.
pub fn helper_job(e: &Engine, model: &str) -> Option<(&'static str, bool)> {
    let m = declared(&e.id, true, model)?;
    Some((&m.job, m.one))
}

/// One choice on a page: a job, the engine and its model, and the options.
pub(crate) fn choice(
    job: &str,
    engine: (&str, &str),
    how: &str,
    m: &Model,
) -> serde_json::Map<String, Value> {
    let v = json!({
        "job": job, "engine": engine.0, "engine_name": engine.1, "how": how,
        "id": m.id, "name": m.name,
    });
    match v {
        Value::Object(map) => map,
        _ => Default::default(),
    }
}

/// The engine's small models on the NPU that make something for a page, and are turned on.
fn helpers_on(app: &App) -> Vec<(std::sync::Arc<Engine>, Model, &'static Maker)> {
    let Ok(conf) = app.config() else {
        return Vec::new();
    };
    let Some(e) = conf.active.as_deref().and_then(|id| app.engine(id).ok()) else {
        return Vec::new();
    };
    let Some(picked) = conf.engines.get(&e.id).map(|c| c.npu_models.clone()) else {
        return Vec::new();
    };
    // Without an NPU the engine starts without them, so no page offers one.
    if !app.env.dev() && !e.npu_reachable() {
        return Vec::new();
    }
    picked
        .iter()
        .filter_map(|id| {
            let m = e.npu_model(id).ok()?;
            let d = declared(&e.id, true, id)?;
            let on_a_page = ["pictures", "speak", "transcribe"].contains(&d.job.as_str());
            (on_a_page && models::installed(app, &e, m)).then(|| (e.clone(), m.clone(), d))
        })
        .collect()
}

/// Every choice that can be made right now. What comes first is what a page takes by itself: a
/// package somebody switched the engine to, then the programs beside it, then the NPU.
pub fn ready(app: &App) -> Vec<Value> {
    let mut all = Vec::new();
    for p in crate::audio::packages(app) {
        let (e, m) = (p.engine, p.model);
        let job = if crate::speech::reads_aloud(&m) {
            "speak"
        } else if crate::speech::transcribes(&m) {
            "transcribe"
        } else if crate::audio::is_music(&m) {
            "music"
        } else {
            "sounds"
        };
        let how = if p.beside { "beside" } else { "instead" };
        let mut c = choice(job, (&e.id, &e.name), how, &m);
        if let Some(Value::Object(more)) = DECLARED.packages.get(job) {
            c.extend(more.clone());
        }
        if m.id == crate::voices::CLONES {
            c.insert("clones".into(), true.into());
        }
        all.push(Value::Object(c));
    }
    for mut c in crate::mesh::choices(app) {
        if let Some(Value::Object(more)) = DECLARED.packages.get("mesh") {
            c.extend(more.clone());
        }
        all.push(Value::Object(c));
    }
    for (program, e) in [(audio::ID, audio::engine()), (images::ID, images::engine())] {
        let folder = |m: &&Model| models::installed(app, &e, m);
        for m in e.models.iter().filter(folder) {
            let Some(d) = declared(program, false, &m.id) else {
                continue;
            };
            let mut c = choice(&d.job, (program, &e.name), "beside", m);
            c.extend(d.rest.clone());
            if program == images::ID {
                c.insert("new_pictures".into(), crate::images::makes(m).into());
                c.insert("changes".into(), crate::images::changes(m).into());
            }
            all.push(Value::Object(c));
        }
    }
    for (e, m, d) in helpers_on(app) {
        let mut c = choice(&d.job, (&e.id, &e.name), "npu", &m);
        c.extend(d.rest.clone());
        if d.job == "pictures" {
            c.insert("new_pictures".into(), true.into());
            c.insert("changes".into(), true.into());
        }
        all.push(Value::Object(c));
    }
    all
}

/// The addresses at which a page asks a small model on the NPU.
pub fn path_of(path: &str) -> Option<&'static str> {
    Some(match path {
        "/v1/images/generations" => "pictures",
        "/v1/images/edits" => "pictures",
        "/v1/audio/speech" => "speak",
        "/v1/audio/transcriptions" => "transcribe",
        _ => return None,
    })
}

/// The largest request: a recording of 25 MB, or pictures to change.
pub const LARGEST: usize = 40 << 20;

/// What was asked for: the model's name, and what to call the result in Artifacts.
async fn asked(content_type: &str, body: &Bytes) -> Option<(String, String)> {
    if let Ok(v) = serde_json::from_slice::<Value>(body) {
        let title = v["input"].as_str().or(v["prompt"].as_str()).unwrap_or("");
        return Some((v["model"].as_str()?.to_owned(), title.to_owned()));
    }
    let boundary = multer::parse_boundary(content_type).ok()?;
    let body = body.clone();
    let once = futures_util::stream::once(async move { Ok::<_, std::convert::Infallible>(body) });
    let mut form = multer::Multipart::new(once, boundary);
    let (mut model, mut title) = (None, String::new());
    while let Some(field) = form.next_field().await.ok()? {
        match field.name() {
            Some("model") => model = Some(field.text().await.ok()?),
            Some("prompt") => title = field.text().await.ok()?,
            Some("file") if title.is_empty() => {
                title = field.file_name().unwrap_or("Recording").to_owned();
            }
            _ => {}
        }
    }
    Some((model?, title))
}

/// What to keep of an answer: a kind, a file ending and the files.
fn kept(job: &str, answer: &[u8]) -> Option<(Kind, &'static str, Vec<Vec<u8>>)> {
    Some(match job {
        "pictures" => {
            let v: Value = serde_json::from_slice(answer).ok()?;
            let files = v["data"]
                .as_array()?
                .iter()
                .filter_map(|x| BASE64.decode(x["b64_json"].as_str()?).ok())
                .collect();
            (Kind::Picture, "png", files)
        }
        "speak" => (Kind::Speech, "wav", vec![answer.to_vec()]),
        _ => {
            let v: Value = serde_json::from_slice(answer).ok()?;
            let text = v["text"].as_str()?.trim();
            if text.is_empty() {
                return None;
            }
            (Kind::Document, "md", vec![format!("{text}\n").into_bytes()])
        }
    })
}

struct Asked {
    path: String,
    content_type: String,
    engine: String,
    body: Bytes,
    reference: String,
}

/// Asks the engine, counts it, and keeps what came back.
async fn made(app: Shared, who: Caller, asked_for: Asked) -> Answer<Bytes> {
    let job = path_of(&asked_for.path).unwrap_or_default();
    let (model, title) = asked(&asked_for.content_type, &asked_for.body)
        .await
        .ok_or_else(|| Fail(StatusCode::BAD_REQUEST, "Say which model.".into()))?;
    let (app2, engine, wanted) = (app.clone(), asked_for.engine, model.clone());
    // A model on the NPU, or a package that the engine runs to write down recordings.
    let (name, package) = blocking(move || {
        let on = helpers_on(&app2)
            .into_iter()
            .find(|(e, m, d)| e.id == engine && m.id == wanted && d.job == job);
        let package = crate::audio::packages(&app2).into_iter().find(|p| {
            p.engine.id == engine
                && p.model.id == wanted
                && job == "transcribe"
                && crate::speech::transcribes(&p.model)
        });
        match (on, package) {
            (Some((_, m, _)), _) => Ok((m.name, None)),
            (_, Some(p)) => Ok((p.model.name.clone(), Some(p))),
            _ => refuse(
                StatusCode::NOT_FOUND,
                "That model isn't turned on. An admin can turn it on under Engines.",
            ),
        }
    })
    .await?;
    // The second model is loaded already, whether the chat model sleeps or not.
    let beside = package.as_ref().is_some_and(|p| p.beside);
    if !beside && idle::must_wait(&app) {
        idle::wake(&app).await?;
    }
    let _inside = (!beside).then(|| idle::enter(&app, &Method::POST, &asked_for.path));
    let app2 = app.clone();
    let (port, key, served) = blocking(move || {
        let found = match beside {
            true => {
                let key = app2.config()?.api_key;
                crate::second::package(&app2).map(|(e, _, name)| (e.port, key, name))
            }
            false => engines::running(&app2)
                .map(|(e, key)| (e.port, key, engines::summary(&app2, &e).model_name)),
        };
        match found {
            Some(at) => Ok(at),
            None => refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "No engine is running. An admin can start it under Engines.",
            ),
        }
    })
    .await?;
    let (content_type, body) = match &package {
        Some(_) => {
            let sent = crate::speech::renamed(&asked_for.content_type, asked_for.body, &served);
            let (kind, body) = sent
                .await
                .ok_or_else(|| Fail(StatusCode::BAD_REQUEST, "Send the recording again.".into()))?;
            (kind, Bytes::from(body))
        }
        None => (asked_for.content_type, asked_for.body),
    };
    let made_kind = match job {
        "pictures" => made::Kind::Picture,
        "speak" => made::Kind::Speech,
        _ => made::Kind::Transcript,
    };
    let mut timer = Timer::new(&app, &who, made_kind, &name, String::new());
    timer.begin();
    let result: Answer<Bytes> = async {
        let failed = unanswered("making it");
        let answer = app
            .http
            .post(format!("http://127.0.0.1:{port}{}", asked_for.path))
            .bearer_auth(key)
            .header(header::CONTENT_TYPE, content_type)
            .timeout(PATIENCE)
            .body(body)
            .send()
            .await
            .map_err(&failed)?;
        let status = answer.status();
        let body = answer.bytes().await.map_err(&failed)?;
        if !status.is_success() {
            let said: Value = serde_json::from_slice(&body).unwrap_or_default();
            let message = said["error"]["message"]
                .as_str()
                .unwrap_or("it didn't say why");
            eprintln!("halosd: helper: {status}: {message}");
            return refuse(
                StatusCode::BAD_GATEWAY,
                format!("The engine couldn't make it: {message}"),
            );
        }
        Ok(body)
    }
    .await;
    let end = match &result {
        Ok(_) => End::Made(1),
        Err(_) => End::Failed,
    };
    let took = timer.end(end);
    let body = result?;
    let asked_of = match package {
        Some(crate::audio::Package { model: m, .. }) => Named {
            id: m.id,
            name: m.name,
            repo: m.repo,
        },
        None => Named {
            id: HELPERS.into(),
            name: "Small models on the NPU".into(),
            ..Default::default()
        },
    };
    let one = Sum {
        requests: 1,
        ..Default::default()
    };
    app.count(&who, &asked_of, one);
    let (out, reference) = (body.clone(), asked_for.reference);
    blocking(move || {
        if let Some((kind, ending, files)) = kept(job, &out) {
            for file in files {
                let new = New {
                    kind,
                    title: &title,
                    model: &name,
                    ending,
                    r#ref: &reference,
                    took: took.clone(),
                };
                // It is theirs even when it can't be kept, and the page says why.
                let _ = artifacts::keep(&app, &who.name, new, &file);
            }
        }
        Ok(())
    })
    .await?;
    Ok(body)
}

/// Answers halOS's own page. The answer begins at once, however long the work takes.
#[allow(clippy::too_many_arguments)]
pub async fn answer(
    app: Shared,
    who: Caller,
    path: String,
    content_type: String,
    engine: String,
    reference: String,
    body: Bytes,
    turn: Turn,
) -> Response {
    // Only somebody signed in on halOS's page: apps with a key go to the engine as they are.
    debug_assert!(who.key.is_none() && matches!(who.role, Role::Admin | Role::User));
    let asked_for = Asked {
        path,
        content_type,
        engine,
        body,
        reference,
    };
    let work = async move {
        let _turn = turn;
        match made(app, who, asked_for).await {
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
    ];
    (guard, [("x-accel-buffering", "no")], later(work)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_that_halos_ships_has_a_job() {
        for (program, e) in [(audio::ID, audio::engine()), (images::ID, images::engine())] {
            for m in &e.models {
                assert!(declared(program, false, &m.id).is_some(), "{}", m.id);
            }
        }
        let halogen: Value =
            serde_json::from_str(include_str!("../../../../engines/halogen.json")).unwrap();
        for m in halogen["npu"]["models"].as_array().unwrap() {
            let id = m["id"].as_str().unwrap();
            assert!(declared("halogen", true, id).is_some(), "{id}");
        }
    }

    #[test]
    fn what_comes_back_is_kept_by_its_job() {
        let words = kept("transcribe", br#"{"text":" hello "}"#).unwrap();
        assert!(words.0 == Kind::Document && words.2 == vec![b"hello\n".to_vec()]);
        assert!(kept("transcribe", br#"{"text":""}"#).is_none());
        let pictures = kept("pictures", br#"{"data":[{"b64_json":"aGk="}]}"#).unwrap();
        assert!(pictures.2 == vec![b"hi".to_vec()]);
    }
}
