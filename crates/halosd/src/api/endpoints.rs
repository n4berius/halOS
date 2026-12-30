//! The addresses of the model API, and what answers each one on this machine now. The page under
//! Connect an app shows them.

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, blocking};
use crate::auth::{Caller, Role, Someone};
use crate::pool::route;
use crate::{audio, engines, images, mesh, pool, speech, switch};

const CHAT: &str = "/v1/chat/completions";
const MESSAGES: &str = "/v1/messages";
/// Answered by the model that writes, in the order shown.
const WRITES: [&str; 5] = [
    CHAT,
    "/v1/responses",
    MESSAGES,
    "/v1/messages/count_tokens",
    "/v1/completions",
];
const LIST: &str = "/v1/models";
const EMBEDDINGS: &str = "/v1/embeddings";
const RERANK: &str = "/v1/rerank";
const DECIDE: &str = "/v1/systemone";
const MODERATE: &str = "/v1/moderations";
const OLLAMA: [(&str, &str); 4] = [
    ("/api/chat", CHAT),
    ("/api/generate", CHAT),
    ("/api/tags", LIST),
    ("/api/embed", EMBEDDINGS),
];
const METRICS: &str = "/metrics";
/// halOS answers these itself, engine or not.
const MEMORIES: [&str; 2] = ["/v1/memories", "/v1/mcp"];

/// And these, for keys an admin allows, once web search is on.
const WEB: [&str; 2] = ["/v1/web/search", "/v1/web/read"];

/// Whether an engine documents this address. An engine halOS knows nothing of is taken to chat.
fn documents(engine: &str, path: &str) -> bool {
    match engine {
        "halogen" | "llama" | "gufo" => true,
        "tessera" => path == CHAT || path == MESSAGES,
        "vllm" => [CHAT, MESSAGES, "/v1/responses", "/v1/completions"].contains(&path),
        _ => path == CHAT,
    }
}

/// What a small model on the NPU answers, going by what it is called. None of these: it has no
/// address of its own.
fn helps_with(id: &str) -> &'static [&'static str] {
    if id.contains("embedding") {
        &[EMBEDDINGS]
    } else if id.contains("reranker") {
        &[RERANK]
    } else if id.starts_with("decider") || id.starts_with("d3-") {
        &[DECIDE]
    } else if id.starts_with("qwen3guard-gen") {
        &[MODERATE]
    } else if id.starts_with("flux") {
        &[images::NEW, images::CHANGE]
    } else if id.contains("-tts") {
        &[audio::PATH]
    } else if id.contains("-asr") {
        &[speech::PATH]
    } else {
        &[]
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ready,
    /// A request wakes or loads it, and waits.
    Asleep,
    Starting,
    Off,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Row {
    path: &'static str,
    state: Status,
    /// Who answers, or why nobody does.
    by: String,
}

/// The engine that is chosen, and its model.
struct Main {
    engine: String,
    engine_name: String,
    model: String,
    state: Status,
    /// What the model makes, when that isn't text.
    makes: Option<&'static str>,
}

#[derive(Default)]
struct Facts {
    main: Option<Main>,
    /// An app may name a model, and halOS loads it.
    switching: bool,
    /// Other machines of this one have a model.
    workers: bool,
    /// The small models picked for the NPU: id and name.
    helpers: Vec<(String, String)>,
    /// Picture models that run beside the engine: name, whether it makes, whether it changes.
    pictures: Vec<(String, bool, bool)>,
    /// Sound and speech models: name, whether it writes down recordings, whether the engine runs it.
    sounds: Vec<(String, bool, bool)>,
    admin: bool,
    /// Web search is on.
    web: bool,
}

fn rows(f: &Facts) -> Vec<Row> {
    let mut out = Vec::new();
    let main_state = f.main.as_ref().map_or(Status::Off, |m| m.state);
    for path in WRITES {
        let (mut state, mut by) = match &f.main {
            Some(Main {
                model,
                makes: Some(made),
                ..
            }) => {
                let made = if *made == halos::engine::MESH {
                    "3D models"
                } else {
                    "sound"
                };
                (Status::Off, format!("{model} makes {made}, not text"))
            }
            Some(m) if !documents(&m.engine, path) => {
                (Status::Off, format!("{} doesn’t offer this", m.engine_name))
            }
            Some(m) => (m.state, format!("{} · {}", m.model, m.engine_name)),
            None => (Status::Off, "No model yet".into()),
        };
        if state == Status::Off && f.switching && switch::writes(path) {
            (state, by) = (Status::Asleep, "The model an app names".into());
        } else if state == Status::Off && f.workers {
            (state, by) = (Status::Ready, "A model on another of your machines".into());
        }
        out.push(Row { path, state, by });
    }
    let listed = if f.switching || f.workers {
        Status::Ready
    } else {
        match main_state {
            Status::Ready | Status::Asleep => Status::Ready,
            other => other,
        }
    };
    out.push(Row {
        path: LIST,
        state: listed,
        by: "halOS".into(),
    });

    let rest = [
        (EMBEDDINGS, "No model for this yet"),
        (RERANK, "No model for this yet"),
        (DECIDE, "No model for this yet"),
        (MODERATE, "No model for this yet"),
        (images::NEW, "No picture model yet"),
        (images::CHANGE, "No picture model that changes pictures yet"),
        (audio::PATH, "No model that makes sound yet"),
        (speech::PATH, "No speech model yet"),
        (mesh::PATH, "No model that makes 3D models is loaded"),
    ];
    for (path, none) in rest {
        let mut answering: Vec<(String, Status)> = Vec::new();
        for (name, makes, changes) in &f.pictures {
            if (path == images::NEW && *makes) || (path == images::CHANGE && *changes) {
                answering.push((name.clone(), Status::Ready));
            }
        }
        for (name, writes_down, in_engine) in &f.sounds {
            if (path == speech::PATH && *writes_down) || (path == audio::PATH && !writes_down) {
                let state = if *in_engine {
                    main_state
                } else {
                    Status::Ready
                };
                answering.push((name.clone(), state));
            }
        }
        if path == mesh::PATH
            && let Some(m) = &f.main
            && m.makes == Some(halos::engine::MESH)
        {
            answering.push((format!("{} · {}", m.model, m.engine_name), main_state));
        }
        for (id, name) in &f.helpers {
            if helps_with(id).contains(&path) {
                answering.push((format!("{name} · NPU"), main_state));
            }
        }
        // The best of them says how the address is.
        let state = [Status::Ready, Status::Asleep, Status::Starting]
            .into_iter()
            .find(|s| answering.iter().any(|a| a.1 == *s))
            .unwrap_or(Status::Off);
        let by = match answering.is_empty() {
            true => none.to_owned(),
            false => {
                let names: Vec<&str> = answering.iter().map(|a| a.0.as_str()).collect();
                names.join(", ")
            }
        };
        out.push(Row { path, state, by });
    }
    // Ollama's addresses lead to the ones above, so they are as those are.
    for (path, like) in OLLAMA {
        let Some(row) = out.iter().find(|r| r.path == like) else {
            continue;
        };
        let (state, by) = (row.state, row.by.clone());
        out.push(Row { path, state, by });
    }
    for path in MEMORIES {
        out.push(Row {
            path,
            state: Status::Ready,
            by: "halOS".into(),
        });
    }
    for path in WEB {
        out.push(Row {
            path,
            state: if f.web { Status::Ready } else { Status::Off },
            by: match f.web {
                true => "halOS".into(),
                false => "Web search is off".into(),
            },
        });
    }
    if f.admin {
        out.push(Row {
            path: METRICS,
            state: Status::Ready,
            by: "halOS".into(),
        });
    }
    out
}

fn main_of(app: &App) -> Option<Main> {
    let id = app.config().ok()?.active?;
    let e = app.engine(&id).ok()?;
    let s = engines::summary(app, &e);
    let model = s.model.as_ref()?["name"].as_str()?.to_owned();
    let state = match s.state {
        "running" => Status::Ready,
        "asleep" => Status::Asleep,
        "starting" => Status::Starting,
        _ => Status::Off,
    };
    Some(Main {
        engine: e.id.clone(),
        engine_name: e.name.clone(),
        model,
        state,
        makes: engines::makes_other(app),
    })
}

fn helpers_of(app: &App) -> Vec<(String, String)> {
    let picked = || {
        let conf = app.config().ok()?;
        let e = app.engine(conf.active.as_deref()?).ok()?;
        let ids = &conf.engines.get(&e.id)?.npu_models;
        let models = e.npu_files_for(ids).ok()?;
        Some(
            models
                .into_iter()
                .map(|m| (m.id.clone(), m.name.clone()))
                .collect(),
        )
    };
    picked().unwrap_or_default()
}

fn facts(app: &App, who: &Caller) -> Answer<Facts> {
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let loadable = switch::list(app, who)?
        .is_some_and(|l| l["data"].as_array().is_some_and(|d| !d.is_empty()));
    let pictures = images::ready(app)
        .iter()
        .map(|m| {
            let can = |k: &str| m[k].as_bool().unwrap_or(false);
            (text(m, "name"), can("new_pictures"), can("changes"))
        })
        .collect();
    let speech_engine = halos::audio::engine();
    let sounds = audio::ready(app)
        .iter()
        .map(|m| {
            let in_engine = m.get("engine").is_some();
            let writes_down = !in_engine
                && speech_engine
                    .model(&text(m, "id"))
                    .is_ok_and(speech::transcribes);
            (text(m, "name"), writes_down, in_engine)
        })
        .collect();
    Ok(Facts {
        main: main_of(app),
        switching: switch::settings(app).on && loadable,
        workers: route::elsewhere(app) && !pool::worker_models(app).is_empty(),
        helpers: helpers_of(app),
        pictures,
        sounds,
        admin: who.role == Role::Admin,
        web: app.web(|w| w.websearch.on)?,
    })
}

pub async fn get(State(app): State<Shared>, Someone(who): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        Ok(Json(json!({
            "works_for": pool::works_for(&app),
            "rows": rows(&facts(&app, &who)?),
        })))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main(engine: &str, state: Status) -> Option<Main> {
        Some(Main {
            engine: engine.into(),
            engine_name: "Engine".into(),
            model: "Model".into(),
            state,
            makes: None,
        })
    }

    fn state(f: &Facts, path: &str) -> Status {
        rows(f).iter().find(|r| r.path == path).unwrap().state
    }

    #[test]
    fn every_address_halos_answers_itself_is_listed() {
        let listed: Vec<_> = rows(&Facts::default()).iter().map(|r| r.path).collect();
        for path in [audio::PATH, speech::PATH, images::NEW, images::CHANGE] {
            assert!(listed.contains(&path), "{path}");
        }
        for path in listed.iter().filter(|p| switch::writes(p)) {
            assert!(WRITES.contains(path), "{path}");
        }
        assert!(WRITES.iter().filter(|p| switch::writes(p)).count() == 4);
    }

    #[test]
    fn a_new_helper_gets_an_address_or_is_said_to_have_none() {
        const NONE: [&str; 3] = [
            "qwen3guard-stream-0.6b",
            "halogen-spotter-0.6b",
            "qwen3.5-2b",
        ];
        let text = include_str!("../../../../engines/halogen.json");
        let file: Value = serde_json::from_str(text).unwrap();
        for m in file["npu"]["models"].as_array().unwrap() {
            let id = m["id"].as_str().unwrap();
            assert_eq!(helps_with(id).is_empty(), NONE.contains(&id), "{id}");
        }
    }

    #[test]
    fn states_follow_the_engine_and_its_helpers() {
        let mut f = Facts {
            main: main("halogen", Status::Asleep),
            helpers: vec![("decider-0.8b".into(), "decider-0.8b".into())],
            ..Default::default()
        };
        assert_eq!(state(&f, DECIDE), Status::Asleep);
        assert_eq!(state(&f, EMBEDDINGS), Status::Off);
        assert_eq!(state(&f, MESSAGES), Status::Asleep);
        assert_eq!(state(&f, LIST), Status::Ready);
        f.main = main("loom", Status::Ready);
        assert_eq!(state(&f, CHAT), Status::Ready);
        assert_eq!(state(&f, MESSAGES), Status::Off);
        f.main = None;
        assert_eq!(state(&f, CHAT), Status::Off);
        assert_eq!(state(&f, LIST), Status::Off);
    }

    #[test]
    fn pictures_and_speech_beside_the_engine_are_ready_without_it() {
        let f = Facts {
            pictures: vec![("P".into(), true, false)],
            sounds: vec![("S".into(), true, false)],
            ..Default::default()
        };
        assert_eq!(state(&f, images::NEW), Status::Ready);
        assert_eq!(state(&f, images::CHANGE), Status::Off);
        assert_eq!(state(&f, speech::PATH), Status::Ready);
        assert_eq!(state(&f, audio::PATH), Status::Off);
    }

    #[test]
    fn only_an_admin_sees_the_address_for_monitoring() {
        let mut f = Facts::default();
        assert!(!rows(&f).iter().any(|r| r.path == METRICS));
        f.admin = true;
        assert!(rows(&f).iter().any(|r| r.path == METRICS));
    }
}
