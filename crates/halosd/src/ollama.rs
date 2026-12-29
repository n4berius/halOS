//! Ollama's API, for apps that speak only that, such as Home Assistant. Each request is turned into
//! one of the model API under /v1 and goes through the gateway as that one does, so keys, limits,
//! costs, model switching and waking from sleep are the same. The answer is turned back.
//!
//! An app that has no field for a key puts it in the address: /ollama/KEY/api/….
//!
//! Nothing here changes the machine: apps can't download, delete or create models.

use std::collections::VecDeque;
use std::time::Instant;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use futures_util::StreamExt;
use futures_util::stream::unfold;
use serde_json::{Map, Value, json};

use crate::app::{Answer, Fail, blocking, refuse};
use crate::auth::{api_caller, sha};
use crate::{Shared, engines, gateway, pool::route};

/// Apps ask for Ollama's version before they use newer things.
const VERSION: &str = "0.12.0";

/// What may stand after /api/.
const NAMES: [&str; 13] = [
    "version",
    "tags",
    "show",
    "ps",
    "chat",
    "generate",
    "embed",
    "embeddings",
    "pull",
    "push",
    "create",
    "copy",
    "delete",
];

/// The addresses of Ollama's API, at the root for apps that send a key, and under /ollama.
pub fn routes() -> axum::Router<Shared> {
    let mut all = axum::Router::new()
        .route("/ollama", get(running))
        .route("/ollama/{key}", get(running))
        .route("/ollama/api/{*name}", any(answer))
        .route("/ollama/{key}/api/{*name}", any(answer))
        // Some apps talk to Ollama's own /v1 for the chat itself, such as Copilot in VS Code.
        .route(
            "/ollama/v1/{*path}",
            any(v1).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/ollama/{key}/v1/{*path}",
            any(v1).layer(DefaultBodyLimit::disable()),
        );
    for name in NAMES {
        all = all.route(&format!("/api/{name}"), any(answer));
    }
    all.route("/api/blobs/{digest}", any(answer))
}

/// What Ollama says at its own address, which some apps look for.
async fn running() -> &'static str {
    "Ollama is running"
}

/// The key in an address of the form /ollama/KEY/api/…, and what comes after /api/.
fn taken_apart(path: &str) -> (Option<&str>, &str) {
    let (before, name) = path.split_once("/api/").unwrap_or(("", path));
    let key = before.strip_prefix("/ollama/").filter(|k| !k.is_empty());
    (key, name.trim_end_matches('/'))
}

/// The model API under an Ollama address: the same as at /v1, with the key from the address.
async fn v1(State(app): State<Shared>, mut req: Request) -> Answer<Response> {
    let uri = req.uri().clone();
    let path = uri.path_and_query().map_or("/", |p| p.as_str());
    let at = path.find("/v1/").unwrap_or_default();
    let (before, rest) = path.split_at(at);
    let key = before.strip_prefix("/ollama/").filter(|k| !k.is_empty());
    if let Some(key) = key {
        with_key(req.headers_mut(), key)?;
    }
    // Without a key the browser's sign-in would count, which is for halOS's own addresses.
    if !has_key(req.headers()) {
        return refuse(StatusCode::UNAUTHORIZED, "Send an API key from halOS.");
    }
    *req.uri_mut() = rest.parse().map_err(|_| {
        Fail(
            StatusCode::NOT_FOUND,
            "halOS doesn't know that address.".into(),
        )
    })?;
    gateway::pass(State(app), req).await
}

fn with_key(headers: &mut HeaderMap, key: &str) -> Answer<()> {
    let bearer = HeaderValue::from_str(&format!("Bearer {key}"))
        .map_err(|_| Fail(StatusCode::UNAUTHORIZED, "That isn't an API key.".into()))?;
    headers.insert(header::AUTHORIZATION, bearer);
    headers.remove("x-api-key");
    Ok(())
}

/// Whether `api_caller` reads a key here. With anything else, such as Basic, it would take the
/// browser's sign-in instead.
fn has_key(headers: &HeaderMap) -> bool {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .is_some_and(|(kind, _)| kind.eq_ignore_ascii_case("bearer"));
    bearer || headers.contains_key("x-api-key")
}

async fn answer(State(app): State<Shared>, req: Request) -> Response {
    match handle(app, req).await {
        Ok(r) => r,
        Err(f) => error(f.0, &f.1),
    }
}

/// In the form apps know from Ollama.
fn error(status: StatusCode, text: &str) -> Response {
    (status, Json(json!({ "error": text }))).into_response()
}

async fn handle(app: Shared, mut req: Request) -> Answer<Response> {
    let uri = req.uri().clone();
    let (key, name) = taken_apart(uri.path());
    if let Some(key) = key {
        with_key(req.headers_mut(), key)?;
    }
    let headers = req.headers();
    // The browser's sign-in doesn't count here: apps have keys.
    if !has_key(headers) {
        return refuse(
            StatusCode::UNAUTHORIZED,
            "Send an API key from halOS. An app without a field for one takes the address that has \
             the key in it: see Connect an app in halOS.",
        );
    }
    let who = api_caller(&app, headers)?;
    let name = name.to_owned();
    let (parts, body) = req.into_parts();
    let asks = Asks {
        app,
        headers: parts.headers,
        extensions: parts.extensions,
    };
    let read = matches!(parts.method, Method::GET | Method::HEAD);
    match name.as_str() {
        "version" if read => Ok(Json(json!({ "version": VERSION })).into_response()),
        "tags" if read => tags(asks).await,
        "ps" if read => ps(asks).await,
        "show" | "chat" | "generate" | "embed" | "embeddings" | "pull"
            if parts.method == Method::POST =>
        {
            if who.scope == "metrics" {
                return refuse(
                    StatusCode::FORBIDDEN,
                    "This key is only for metrics. Make one for models.",
                );
            }
            // It takes room of its account's share while it is read.
            let too_large = "That request is too long.";
            let body = gateway::read_upload(&asks.app, &who, body, route::LARGEST, too_large);
            let body = body.await?;
            let Ok(asked) = serde_json::from_slice::<Value>(&body) else {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "That isn't a request halOS can read.",
                );
            };
            drop(body);
            match name.as_str() {
                "show" => show(asks, &asked).await,
                "chat" => chat(asks, &asked).await,
                "generate" => generate(asks, &asked).await,
                "embed" => embed(asks, &asked, false).await,
                "embeddings" => embed(asks, &asked, true).await,
                _ => pull(asks, &asked).await,
            }
        }
        _ if name == "delete"
            || name == "create"
            || name == "copy"
            || name == "push"
            || name.starts_with("blobs/") =>
        {
            refuse(
                StatusCode::FORBIDDEN,
                "Apps can't change the models of this machine. An admin does that in halOS, under Models.",
            )
        }
        _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "halOS doesn't offer that."),
    }
}

/// What goes along from the app's request to the one under /v1.
struct Asks {
    app: Shared,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
}

impl Asks {
    /// Asks the model API, as the app would. The headers say who asks.
    async fn v1(&self, path: &str, body: Option<&Value>) -> Answer<Response> {
        let body = body.map(Value::to_string);
        let method = if body.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let mut req = Request::builder().method(method).uri(path);
        for name in ["authorization", "x-api-key", "host", "user-agent"] {
            if let Some(v) = self.headers.get(name) {
                req = req.header(name, v);
            }
        }
        if let Some(b) = &body {
            req = req
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::CONTENT_LENGTH, b.len());
        }
        let mut req = req
            .body(body.map_or_else(Body::empty, Body::from))
            .map_err(|_| Fail(StatusCode::BAD_REQUEST, "Bad request.".into()))?;
        *req.extensions_mut() = self.extensions.clone();
        gateway::pass(State(self.app.clone()), req).await
    }

    /// The models apps may name, as /v1/models lists them. Err: the answer that says why not.
    async fn models(&self) -> Answer<Result<Vec<Value>, Response>> {
        let r = self.v1("/v1/models", None).await?;
        match whole(r).await {
            Ok((_, mut v)) => Ok(Ok(match v["data"].take() {
                Value::Array(all) => all.into_iter().filter(offered).collect(),
                _ => Vec::new(),
            })),
            Err(refused) => Ok(Err(refused)),
        }
    }
}

/// An answer of the model API that is JSON, with its headers. Err: a refusal, in Ollama's form.
async fn whole(r: Response) -> Result<(HeaderMap, Value), Response> {
    let (parts, body) = r.into_parts();
    let body = axum::body::to_bytes(body, 64 << 20)
        .await
        .unwrap_or_default();
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    if parts.status.is_success() && v.is_object() {
        return Ok((parts.headers, v));
    }
    let status = if parts.status.is_success() {
        StatusCode::BAD_GATEWAY
    } else {
        parts.status
    };
    let mut refused = error(status, &said(&v, status));
    kept(&parts.headers, refused.headers_mut());
    Err(refused)
}

/// The reason in a refusal.
fn said(v: &Value, status: StatusCode) -> String {
    [&v["error"]["message"], &v["error"], &v["message"]]
        .iter()
        .find_map(|t| t.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("The engine refused this ({}).", status.as_u16()))
}

/// What halOS says about limits, which goes on to the app.
fn kept(from: &HeaderMap, to: &mut HeaderMap) {
    let halos = |n: &HeaderName| {
        n.as_str().starts_with("x-halos-") || n == header::RETRY_AFTER || n == "x-should-retry"
    };
    for (name, value) in from.iter().filter(|(n, _)| halos(n)) {
        to.insert(name.clone(), value.clone());
    }
}

/// Of the small models on the NPU, only the ones for search have a place in Ollama's API.
fn offered(m: &Value) -> bool {
    let npu = m["owned_by"].as_str().is_some_and(|o| o.ends_with("-npu"));
    !npu || embeds(m)
}

fn embeds(m: &Value) -> bool {
    let text = |k: &str| m[k].as_str().unwrap_or_default().to_ascii_lowercase();
    text("kind").contains("embed") || text("id").contains("embed")
}

/// Ollama's names end in a tag, and apps add :latest to a name without one.
fn plain(name: &str) -> &str {
    name.strip_suffix(":latest").unwrap_or(name)
}

fn model_of(asked: &Value) -> &str {
    let name = asked["model"].as_str().or_else(|| asked["name"].as_str());
    plain(name.unwrap_or_default())
}

fn find<'a>(all: &'a [Value], name: &str) -> Option<&'a Value> {
    all.iter().find(|m| {
        m["id"]
            .as_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(name))
    })
}

fn time_now() -> String {
    jiff::Timestamp::now().to_string()
}

fn made_at(m: &Value) -> String {
    m["created"]
        .as_i64()
        .and_then(|s| jiff::Timestamp::from_second(s).ok())
        .map_or_else(time_now, |t| t.to_string())
}

fn capabilities(m: &Value) -> Vec<&'static str> {
    if embeds(m) {
        return vec!["embedding"];
    }
    let mut all = vec!["completion", "tools"];
    let reads = m["architecture"]["input_modalities"].as_array();
    if reads.is_some_and(|r| r.iter().any(|x| x == "image")) {
        all.push("vision");
    }
    all
}

fn details() -> Value {
    json!({ "parent_model": "", "format": "gguf", "family": "halos", "families": ["halos"],
        "parameter_size": "", "quantization_level": "" })
}

/// One model of a list. halOS tells apps nothing of its files, so the size is 0.
fn entry(m: &Value) -> Value {
    let id = m["id"].as_str().unwrap_or_default();
    json!({ "name": id, "model": id, "modified_at": made_at(m), "size": 0, "digest": sha(id),
        "details": details(), "capabilities": capabilities(m) })
}

async fn tags(asks: Asks) -> Answer<Response> {
    Ok(match asks.models().await? {
        Ok(all) => {
            let all: Vec<Value> = all.iter().map(entry).collect();
            Json(json!({ "models": all })).into_response()
        }
        Err(refused) => refused,
    })
}

/// The model on this machine that runs, with what halOS knows of it.
async fn running_model(app: Shared) -> Answer<Option<(String, Option<u64>, bool)>> {
    blocking(move || {
        let active = app.config().ok().and_then(|c| c.active);
        let e = active.and_then(|id| app.engine(&id).ok());
        let s = e.map(|e| engines::summary(&app, &e));
        Ok(
            s.filter(|s| s.state == "running" && !s.model_name.is_empty())
                .map(|s| (s.model_name.clone(), s.context(), s.images())),
        )
    })
    .await
}

async fn ps(asks: Asks) -> Answer<Response> {
    let all = match asks.models().await? {
        Ok(all) => all,
        Err(refused) => return Ok(refused),
    };
    let loaded = running_model(asks.app.clone()).await?;
    let loaded = loaded.and_then(|(name, context, _)| {
        let m = find(&all, &name)?;
        let mut m = entry(m);
        m["context_length"] = json!(context.unwrap_or(0));
        m["size_vram"] = json!(0);
        // It stays until an admin says otherwise.
        m["expires_at"] = json!("2999-01-01T00:00:00Z");
        Some(m)
    });
    Ok(Json(json!({ "models": Vec::from_iter(loaded) })).into_response())
}

fn not_found(name: &str) -> Response {
    error(StatusCode::NOT_FOUND, &format!("model '{name}' not found"))
}

async fn show(asks: Asks, asked: &Value) -> Answer<Response> {
    let name = model_of(asked);
    let all = match asks.models().await? {
        Ok(all) => all,
        Err(refused) => return Ok(refused),
    };
    let Some(m) = find(&all, name) else {
        return Ok(not_found(name));
    };
    let mut context = ["context_length", "max_model_len"]
        .iter()
        .find_map(|k| m[*k].as_u64())
        .or_else(|| m["meta"]["n_ctx"].as_u64());
    let mut can = capabilities(m);
    if let Some((running, c, images)) = running_model(asks.app.clone()).await?
        && running.eq_ignore_ascii_case(name)
    {
        context = c.or(context);
        if images && !can.contains(&"vision") {
            can.push("vision");
        }
    }
    let mut info = Map::new();
    info.insert("general.architecture".into(), json!("halos"));
    info.insert("general.basename".into(), m["id"].clone());
    if let Some(c) = context {
        info.insert("halos.context_length".into(), json!(c));
    }
    Ok(Json(
        json!({ "modelfile": "", "parameters": "", "template": "", "license": "",
        "details": details(), "model_info": info, "capabilities": can, "modified_at": made_at(m) }),
    )
    .into_response())
}

/// halOS downloads nothing for an app. Home Assistant asks before it uses a model, so one that is
/// here counts as downloaded.
async fn pull(asks: Asks, asked: &Value) -> Answer<Response> {
    let name = model_of(asked);
    let all = match asks.models().await? {
        Ok(all) => all,
        Err(refused) => return Ok(refused),
    };
    if find(&all, name).is_none() {
        return refuse(
            StatusCode::FORBIDDEN,
            format!(
                "{name} isn't on this machine. An admin can download it in halOS, under Models."
            ),
        );
    }
    let done = json!({ "status": "success" });
    Ok(if asked["stream"].as_bool() == Some(false) {
        Json(done).into_response()
    } else {
        lines(Body::from(format!("{done}\n")))
    })
}

/// The kind of a picture, by how its base64 begins.
fn kind_of(picture: &str) -> &'static str {
    match picture.get(..4) {
        Some("/9j/") => "image/jpeg",
        Some("R0lG") => "image/gif",
        Some("UklG") => "image/webp",
        _ => "image/png",
    }
}

fn with_pictures(text: &str, images: &Value) -> Value {
    let images = images.as_array().filter(|i| !i.is_empty());
    let Some(images) = images else {
        return json!(text);
    };
    let mut parts = vec![json!({ "type": "text", "text": text })];
    parts.extend(images.iter().filter_map(Value::as_str).map(|i| {
        let url = format!("data:{};base64,{i}", kind_of(i));
        json!({ "type": "image_url", "image_url": { "url": url } })
    }));
    Value::Array(parts)
}

/// Ollama's messages as the model API wants them. Ollama gives a call of a tool no id, and says
/// which one a result is of by the tool's name.
fn messages(from: &[Value]) -> Vec<Value> {
    let mut calls = 0;
    // Calls that have no result yet: id and name.
    let mut open: VecDeque<(String, String)> = VecDeque::new();
    let mut to = Vec::with_capacity(from.len());
    for m in from {
        let role = m["role"].as_str().unwrap_or("user");
        let text = m["content"].as_str().unwrap_or_default();
        let mut out = json!({ "role": role, "content": with_pictures(text, &m["images"]) });
        if let Some(asked) = m["tool_calls"].as_array().filter(|c| !c.is_empty()) {
            let asked: Vec<Value> = asked
                .iter()
                .map(|c| {
                    calls += 1;
                    let id = format!("call_{calls}");
                    let name = c["function"]["name"].as_str().unwrap_or_default();
                    open.push_back((id.clone(), name.to_owned()));
                    let args = &c["function"]["arguments"];
                    let args = args.as_str().map_or_else(|| args.to_string(), str::to_owned);
                    json!({ "id": id, "type": "function", "function": { "name": name, "arguments": args } })
                })
                .collect();
            out["tool_calls"] = Value::Array(asked);
        }
        if role == "tool" {
            let name = m["tool_name"].as_str();
            let at = name.and_then(|n| open.iter().position(|(_, o)| o == n));
            let call = open.remove(at.unwrap_or(0));
            out["tool_call_id"] = json!(call.map_or_else(|| "call_0".into(), |c| c.0));
        }
        to.push(out);
    }
    to
}

/// The settings of an Ollama request that the model API has too. Others, such as num_ctx, are the
/// admin's: an app can't change how the model is loaded.
fn settings(asked: &Value, to: &mut Value) {
    let options = &asked["options"];
    for name in [
        "temperature",
        "top_p",
        "top_k",
        "min_p",
        "seed",
        "stop",
        "presence_penalty",
        "frequency_penalty",
        "repeat_penalty",
    ] {
        if !options[name].is_null() {
            to[name] = options[name].clone();
        }
    }
    // Ollama's -1 and -2 are "as much as fits".
    if let Some(most) = options["num_predict"].as_u64().filter(|n| *n > 0) {
        to["max_tokens"] = json!(most);
    }
    match &asked["format"] {
        Value::String(f) if f == "json" => {
            to["response_format"] = json!({ "type": "json_object" });
        }
        Value::Object(schema) => {
            to["response_format"] = json!({ "type": "json_schema",
                "json_schema": { "name": "answer", "schema": schema, "strict": true } });
        }
        _ => {}
    }
    match &asked["think"] {
        Value::Bool(on) => to["chat_template_kwargs"] = json!({ "enable_thinking": on }),
        Value::String(how) => to["reasoning_effort"] = json!(how),
        _ => {}
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Form {
    Chat,
    Generate,
}

/// The empty request apps send to load a model, or to let go of one. halOS does neither for them:
/// a request that writes loads it, and only an admin stops it.
fn nothing_asked(form: Form, name: &str, asked: &Value) -> Response {
    let why = if asked["keep_alive"] == 0 {
        "unload"
    } else {
        "load"
    };
    let mut out =
        json!({ "model": name, "created_at": time_now(), "done": true, "done_reason": why });
    match form {
        Form::Chat => out["message"] = json!({ "role": "assistant", "content": "" }),
        Form::Generate => out["response"] = json!(""),
    }
    Json(out).into_response()
}

async fn chat(asks: Asks, asked: &Value) -> Answer<Response> {
    let name = model_of(asked);
    let from = asked["messages"].as_array().map_or(&[][..], Vec::as_slice);
    if from.is_empty() {
        return Ok(nothing_asked(Form::Chat, name, asked));
    }
    let mut to = json!({ "messages": messages(from) });
    if asked["tools"].as_array().is_some_and(|t| !t.is_empty()) {
        to["tools"] = asked["tools"].clone();
    }
    write(asks, asked, to, "/v1/chat/completions", Form::Chat).await
}

async fn generate(asks: Asks, asked: &Value) -> Answer<Response> {
    let name = model_of(asked);
    let prompt = asked["prompt"].as_str().unwrap_or_default();
    let images = &asked["images"];
    if prompt.is_empty() && images.as_array().is_none_or(Vec::is_empty) {
        return Ok(nothing_asked(Form::Generate, name, asked));
    }
    if asked["suffix"].as_str().is_some_and(|s| !s.is_empty()) {
        return refuse(
            StatusCode::BAD_REQUEST,
            "halOS can't fill in text before a suffix.",
        );
    }
    // Raw: the prompt goes to the model as it is, without its chat template.
    if asked["raw"].as_bool() == Some(true) {
        let to = json!({ "prompt": prompt });
        return write(asks, asked, to, "/v1/completions", Form::Generate).await;
    }
    let mut all = Vec::new();
    if let Some(system) = asked["system"].as_str().filter(|s| !s.is_empty()) {
        all.push(json!({ "role": "system", "content": system }));
    }
    all.push(json!({ "role": "user", "content": with_pictures(prompt, images) }));
    let to = json!({ "messages": all });
    write(asks, asked, to, "/v1/chat/completions", Form::Generate).await
}

async fn write(
    asks: Asks,
    asked: &Value,
    mut to: Value,
    path: &str,
    form: Form,
) -> Answer<Response> {
    let name = model_of(asked).to_owned();
    // Ollama streams unless told not to.
    let stream = asked["stream"].as_bool().unwrap_or(true);
    to["model"] = json!(name);
    to["stream"] = json!(stream);
    if stream {
        to["stream_options"] = json!({ "include_usage": true });
    }
    settings(asked, &mut to);
    let started = Instant::now();
    let r = asks.v1(path, Some(&to)).await?;
    let events = r
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|k| k.to_str().ok())
        .is_some_and(|k| k.starts_with("text/event-stream"));
    let turning = Turning::new(form, name, started);
    if stream && events && r.status().is_success() {
        let (parts, body) = r.into_parts();
        let mut out = lines(as_they_come(body, turning));
        kept(&parts.headers, out.headers_mut());
        return Ok(out);
    }
    Ok(match whole(r).await {
        Ok((headers, answer)) => {
            let mut turning = turning;
            let mut out = turning.all_at_once(&answer);
            kept(&headers, out.headers_mut());
            out
        }
        Err(refused) => refused,
    })
}

/// An answer of one JSON line after the other.
fn lines(body: Body) -> Response {
    let mut r = Response::new(body);
    let h = r.headers_mut();
    let mut set = |k, v| h.insert(k, HeaderValue::from_static(v));
    set(header::CONTENT_TYPE, "application/x-ndjson");
    set(HeaderName::from_static("x-accel-buffering"), "no");
    r
}

/// The model API's events as Ollama's lines, each as soon as it is here.
fn as_they_come(body: Body, turning: Turning) -> Body {
    let state = (body.into_data_stream(), turning, Vec::new(), false);
    Body::from_stream(unfold(
        state,
        |(mut from, mut turning, mut held, over)| async move {
            if over {
                return None;
            }
            loop {
                let part = from.next().await;
                let ended = !matches!(part, Some(Ok(_)));
                if let Some(Ok(p)) = part {
                    held.extend_from_slice(&p);
                }
                let mut out = String::new();
                while let Some(end) = held.iter().position(|c| *c == b'\n') {
                    let line: Vec<u8> = held.drain(..=end).collect();
                    turning.line(&line, &mut out);
                }
                if ended {
                    turning.line(&std::mem::take(&mut held), &mut out);
                    turning.end(&mut out);
                }
                if !out.is_empty() || ended {
                    let ended = ended || turning.over;
                    return Some((
                        Ok::<_, axum::Error>(Bytes::from(out)),
                        (from, turning, held, ended),
                    ));
                }
                // Too long without a line: not what halOS knows how to read.
                if held.len() > 16 << 20 {
                    return None;
                }
            }
        },
    ))
}

/// What is known of an answer while it is turned into Ollama's form.
struct Turning {
    form: Form,
    model: String,
    started: Instant,
    /// When the first of the reply came.
    first: Option<Instant>,
    /// Tools the model calls, which come in pieces: name and arguments.
    calls: Vec<(String, String)>,
    finish: Option<String>,
    read: u64,
    written: u64,
    over: bool,
}

impl Turning {
    fn new(form: Form, model: String, started: Instant) -> Turning {
        Turning {
            form,
            model,
            started,
            first: None,
            calls: Vec::new(),
            finish: None,
            read: 0,
            written: 0,
            over: false,
        }
    }

    /// One line of the answer: what it says, and what it thinks.
    fn part(&self, text: &str, thinking: &str, calls: Vec<Value>) -> Value {
        let mut out = json!({ "model": self.model, "created_at": time_now(), "done": false });
        let mut reply = match self.form {
            Form::Chat => json!({ "role": "assistant", "content": text }),
            Form::Generate => json!({ "response": text }),
        };
        if !thinking.is_empty() {
            reply["thinking"] = json!(thinking);
        }
        if !calls.is_empty() {
            reply["tool_calls"] = Value::Array(calls);
        }
        match self.form {
            Form::Chat => out["message"] = reply,
            Form::Generate => {
                for (k, v) in reply.as_object().into_iter().flatten() {
                    out[k] = v.clone();
                }
            }
        }
        out
    }

    fn usage(&mut self, v: &Value) {
        let usage = &v["usage"];
        if let Some(n) = usage["prompt_tokens"].as_u64() {
            self.read = n;
        }
        if let Some(n) = usage["completion_tokens"].as_u64() {
            self.written = n;
        }
    }

    /// The last line, which says how it went.
    fn last(&self, mut out: Value) -> Value {
        let nanos = |d: std::time::Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
        let total = self.started.elapsed();
        let writing = self.first.map_or(total, |f| f.elapsed());
        out["done"] = json!(true);
        out["done_reason"] = json!(match self.finish.as_deref() {
            Some("length") => "length",
            _ => "stop",
        });
        out["total_duration"] = json!(nanos(total));
        out["load_duration"] = json!(0);
        out["prompt_eval_count"] = json!(self.read);
        out["prompt_eval_duration"] = json!(nanos(total.saturating_sub(writing)));
        out["eval_count"] = json!(self.written);
        out["eval_duration"] = json!(nanos(writing));
        out
    }

    /// The tools that were called, as Ollama gives them: the arguments as they are, not as text.
    fn called(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.calls)
            .into_iter()
            .map(|(name, args)| {
                let args: Value = serde_json::from_str(&args).unwrap_or_else(|_| json!({}));
                json!({ "function": { "name": name, "arguments": args } })
            })
            .collect()
    }

    fn call(&mut self, calls: &Value) {
        for (i, c) in calls.as_array().into_iter().flatten().enumerate() {
            let at = c["index"].as_u64().map_or(i, |n| n as usize);
            if at >= 256 {
                continue;
            }
            if self.calls.len() <= at {
                self.calls.resize(at + 1, Default::default());
            }
            let f = &c["function"];
            if let Some(name) = f["name"].as_str() {
                self.calls[at].0.push_str(name);
            }
            if let Some(args) = f["arguments"].as_str() {
                self.calls[at].1.push_str(args);
            }
        }
    }

    fn line(&mut self, line: &[u8], out: &mut String) {
        if self.over {
            return;
        }
        let mut say = |v: Value| {
            out.push_str(&v.to_string());
            out.push('\n');
        };
        // A sign of life while the model wakes or loads: an empty piece, so the app doesn't give up.
        if line.starts_with(b":") {
            say(self.part("", "", Vec::new()));
            return;
        }
        let Some(data) = line.strip_prefix(b"data:") else {
            return;
        };
        let data = data.trim_ascii();
        if data == b"[DONE]" {
            self.end(out);
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(data) else {
            return;
        };
        if !v["error"].is_null() {
            say(json!({ "error": said(&v, StatusCode::BAD_GATEWAY) }));
            self.over = true;
            return;
        }
        self.usage(&v);
        let choice = &v["choices"][0];
        if let Some(f) = choice["finish_reason"].as_str() {
            self.finish = Some(f.to_owned());
        }
        let delta = &choice["delta"];
        self.call(&delta["tool_calls"]);
        let text = delta["content"]
            .as_str()
            .or_else(|| choice["text"].as_str());
        let text = text.unwrap_or_default();
        let thinking = delta["reasoning_content"]
            .as_str()
            .or_else(|| delta["reasoning"].as_str())
            .unwrap_or_default();
        if !text.is_empty() || !thinking.is_empty() {
            self.first.get_or_insert_with(Instant::now);
            say(self.part(text, thinking, Vec::new()));
        }
    }

    /// The stream is over, whether the engine ended its answer or not.
    fn end(&mut self, out: &mut String) {
        if self.over {
            return;
        }
        self.over = true;
        let mut say = |v: Value| {
            out.push_str(&v.to_string());
            out.push('\n');
        };
        if self.finish.is_none() {
            say(json!({ "error": "The answer broke off." }));
            return;
        }
        let calls = self.called();
        if !calls.is_empty() {
            say(self.part("", "", calls));
        }
        say(self.last(self.part("", "", Vec::new())));
    }

    fn all_at_once(&mut self, answer: &Value) -> Response {
        self.usage(answer);
        let choice = &answer["choices"][0];
        self.finish = choice["finish_reason"].as_str().map(str::to_owned);
        let message = &choice["message"];
        self.call(&message["tool_calls"]);
        let text = message["content"]
            .as_str()
            .or_else(|| choice["text"].as_str());
        let thinking = message["reasoning_content"]
            .as_str()
            .or_else(|| message["reasoning"].as_str());
        let calls = self.called();
        let part = self.part(
            text.unwrap_or_default(),
            thinking.unwrap_or_default(),
            calls,
        );
        Json(self.last(part)).into_response()
    }
}

async fn embed(asks: Asks, asked: &Value, one: bool) -> Answer<Response> {
    let name = model_of(asked);
    let input = if one {
        &asked["prompt"]
    } else {
        &asked["input"]
    };
    let mut to = json!({ "model": name, "input": input });
    if !asked["dimensions"].is_null() {
        to["dimensions"] = asked["dimensions"].clone();
    }
    let started = Instant::now();
    let r = asks.v1("/v1/embeddings", Some(&to)).await?;
    Ok(match whole(r).await {
        Ok((headers, mut answer)) => {
            let found: Vec<Value> = answer["data"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .map(|d| d["embedding"].take())
                .collect();
            let mut out = if one {
                let first = found.into_iter().next().unwrap_or_else(|| json!([]));
                Json(json!({ "embedding": first })).into_response()
            } else {
                let nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
                Json(json!({ "model": name, "embeddings": found, "total_duration": nanos,
                    "load_duration": 0, "prompt_eval_count": answer["usage"]["prompt_tokens"].as_u64().unwrap_or(0) }))
                .into_response()
            };
            kept(&headers, out.headers_mut());
            out
        }
        Err(refused) => refused,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turned(form: Form, events: &str) -> Vec<Value> {
        let mut t = Turning::new(form, "m".into(), Instant::now());
        let mut out = String::new();
        for line in events.split_inclusive('\n') {
            t.line(line.as_bytes(), &mut out);
        }
        t.end(&mut out);
        out.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn the_key_and_the_call_are_read_from_the_address() {
        assert_eq!(taken_apart("/api/tags"), (None, "tags"));
        assert_eq!(taken_apart("/ollama/api/chat"), (None, "chat"));
        assert_eq!(
            taken_apart("/ollama/hal_abc/api/chat"),
            (Some("hal_abc"), "chat")
        );
    }

    #[test]
    fn tool_results_find_their_call() {
        let from = json!([
            { "role": "assistant", "content": "", "tool_calls": [
                { "function": { "name": "on", "arguments": { "room": "hall" } } },
                { "function": { "name": "time", "arguments": {} } } ] },
            { "role": "tool", "tool_name": "time", "content": "noon" },
            { "role": "tool", "content": "done" },
        ]);
        let to = messages(from.as_array().unwrap());
        assert_eq!(
            to[0]["tool_calls"][0]["function"]["arguments"],
            "{\"room\":\"hall\"}"
        );
        assert_eq!(to[1]["tool_call_id"], "call_2");
        assert_eq!(to[2]["tool_call_id"], "call_1");
    }

    #[test]
    fn pictures_and_settings_go_along() {
        let to = messages(&[json!({ "role": "user", "content": "what", "images": ["/9j/AA"] })]);
        assert_eq!(
            to[0]["content"][1]["image_url"]["url"],
            "data:image/jpeg;base64,/9j/AA"
        );
        let mut out = json!({});
        settings(
            &json!({ "think": false, "format": { "type": "object" },
                "options": { "num_ctx": 8192, "num_predict": -1, "temperature": 0.5 } }),
            &mut out,
        );
        assert_eq!(out["temperature"], 0.5);
        assert!(out.get("num_ctx").is_none() && out.get("max_tokens").is_none());
        assert_eq!(out["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(out["response_format"]["type"], "json_schema");
    }

    #[test]
    fn a_stream_becomes_lines() {
        let out = turned(
            Form::Chat,
            ": waking the model\n\n\
             data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hm\"}}]}\n\n\
             data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n\
             data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"on\",\"arguments\":\"{\\\"a\\\":\"}}]}}]}\n\n\
             data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n\
             data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3}}\n\n\
             data: [DONE]\n\n",
        );
        assert_eq!(out.len(), 5);
        assert_eq!(out[0]["message"]["content"], "");
        assert_eq!(out[1]["message"]["thinking"], "hm");
        assert_eq!(out[2]["message"]["content"], "Hi");
        assert_eq!(
            out[3]["message"]["tool_calls"][0]["function"]["arguments"]["a"],
            1
        );
        assert_eq!(out[4]["done"], true);
        assert_eq!(out[4]["done_reason"], "stop");
        assert_eq!(out[4]["prompt_eval_count"], 7);
        assert_eq!(out[4]["eval_count"], 3);
    }

    #[test]
    fn an_error_or_a_cut_stream_says_so() {
        let out = turned(Form::Generate, "data: {\"error\":{\"message\":\"No\"}}\n\n");
        assert_eq!(out, [json!({ "error": "No" })]);
        let out = turned(
            Form::Generate,
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
        );
        assert_eq!(out[0]["response"], "Hi");
        assert_eq!(out[1]["error"], "The answer broke off.");
    }
}
