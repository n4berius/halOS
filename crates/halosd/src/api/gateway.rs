//! The model API: passes requests on to the running engine, so apps need only halOS's address and
//! one of its keys. Answers go through as they come, and their use is counted.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use futures_util::stream::unfold;
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc};

use crate::Shared;
use crate::app::{Answer, App, Fail, blocking, lock, refuse};
use crate::apps::FromApp;
use crate::artifacts;
use crate::auth::{Caller, Role, api_caller};
use crate::made::{self, End, Timer};
use crate::making::{self, Makings};
use crate::pool::link::FromLead;
use crate::pool::route::{self, Far, To};
use crate::room::Room;
use crate::usage::{Named, Over, Sum, Turn};
use crate::{
    audio, costs, engines, idle, images, line, makers, mesh, pool, report, second, speech, switch,
};

/// The longest answer that is read whole to see how many tokens it took, and what is kept of the
/// end of a longer one.
const MOST_KEPT: usize = 16 << 20;
const TAIL: usize = 32 << 10;
/// How much of an answer waits for a client that reads more slowly than the engine writes.
const WAITS: usize = 16 << 20;
/// A client that takes nothing for this long has stopped reading.
const STALLED: Duration = Duration::from_secs(5 * 60);
/// A client that sends nothing of its request for this long has stopped sending.
const SILENT: Duration = Duration::from_secs(60);
/// A file to work on has this long to arrive.
const UPLOAD: Duration = Duration::from_secs(15 * 60);
/// Tells a worker how far ahead a request goes when its model is busy.
const RANK: &str = "x-halos-rank";
/// On what halOS's own page sends for a live conversation, which isn't kept as recordings.
const LIVE: &str = "x-halos-live";

/// Headers that belong to one connection, or that the engine shouldn't see.
fn is_private(name: &HeaderName) -> bool {
    [
        "host",
        "authorization",
        "x-api-key",
        "cookie",
        "connection",
        "keep-alive",
        "transfer-encoding",
        "te",
        "trailer",
        "upgrade",
        "expect",
        "proxy-authorization",
        "proxy-connection",
        "origin",
        "referer",
        "accept-encoding",
        // From an engine: only halOS signs browsers in.
        "set-cookie",
    ]
    .contains(&name.as_str())
}

fn passed_on(from: &HeaderMap) -> HeaderMap {
    from.iter()
        .filter(|(k, _)| !is_private(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// What an engine may add to what it was asked: its template, and what a picture becomes.
const ADDED_TO_A_PROMPT: u64 = 32 << 10;

/// What goes along to a worker. Only halOS says the x-halos- things to it, not an app.
fn for_worker(from: &HeaderMap) -> HeaderMap {
    let mut headers = passed_on(from);
    for k in from.keys().filter(|k| k.as_str().starts_with("x-halos-")) {
        headers.remove(k);
    }
    headers
}

/// Stands for the small models on the NPU, which count together.
pub const HELPERS: &str = "helpers";

/// What a request at this address makes, when that isn't text.
fn made_by(path: &str) -> Option<made::Kind> {
    Some(match path {
        mesh::PATH => made::Kind::Mesh,
        "/v1/images/generations" | "/v1/images/edits" => made::Kind::Picture,
        "/v1/audio/speech" => made::Kind::Speech,
        "/v1/audio/transcriptions" | "/v1/audio/translations" => made::Kind::Transcript,
        _ => return None,
    })
}

/// Where apps send a recording.
const RECORDINGS: [&str; 2] = [speech::PATH, "/v1/audio/translations"];

/// What a request at this address makes beside text, and who to say made it. Only those that
/// reach the engine as they are: halOS counts its own page's and the other makers' where it
/// asks them.
fn making_of(app: &App, path: &str) -> Option<(made::Kind, String)> {
    let kind = made_by(path)?;
    let model = match kind {
        made::Kind::Mesh => engines::chosen(app).unwrap_or_default().name,
        made::Kind::Speech if engines::makes_audio(app) => {
            engines::chosen(app).unwrap_or_default().name
        }
        made::Kind::Transcript if engines::writes_down(app) => {
            engines::chosen(app).unwrap_or_default().name
        }
        _ => "Small models on the NPU".to_owned(),
    };
    Some((kind, model))
}

/// Who answers a request at this address: the main model writes, helpers do the rest.
fn answering(app: &App, path: &str) -> Named {
    let writes = ["chat/", "completions", "messages", "responses"];
    let rest = path.strip_prefix("/v1/").unwrap_or_default();
    // Speech can also come from a helper on the NPU, so it counts for the main model only when that
    // one makes audio.
    if writes.iter().any(|w| rest.starts_with(w))
        || (rest == "audio/speech" && engines::makes_audio(app))
        || (rest == "audio/transcriptions" && engines::writes_down(app))
        || rest == "3d/generations"
    {
        return engines::chosen(app).unwrap_or_default();
    }
    Named {
        id: HELPERS.into(),
        name: "Small models on the NPU".into(),
        ..Default::default()
    }
}

/// Counts what a request holds as it passes, for when the answer never says how many tokens that
/// was. Pictures and files are long runs of base64, which stand for far fewer tokens than text.
#[derive(Default)]
struct Prompt {
    text: u64,
    picture: u64,
    /// How much of `MARK` the last bytes were.
    at: usize,
    in_picture: bool,
    /// How far into an escape the picture is: 1 after the backslash. See `of_an_escape`.
    escape: u8,
    /// The last of the text, to see what a mark stands in.
    before: Vec<u8>,
}

/// What comes before a picture or a file in a request.
const MARK: &[u8] = b";base64,";

/// Where a request carries one. Written inside a text, these quotes would be escaped.
const CARRIES: [&[u8]; 4] = [
    b"\"url\"",
    b"\"image_url\"",
    b"\"video_url\"",
    b"\"file_data\"",
];

/// Whether the mark at the end stands where a file does, as in `"url": "data:image/png;base64,`.
/// The same words in a text are text.
fn carries_a_file(before: &[u8]) -> bool {
    let Some(rest) = before.strip_suffix(MARK) else {
        return false;
    };
    let Some(at) = rest.windows(6).rposition(|w| w == b"\"data:") else {
        return false;
    };
    let kind = &rest[at + 6..];
    let kind_fits = |b: &u8| b.is_ascii_alphanumeric() || br"/\+-._;=".contains(b);
    let key = rest[..at].trim_ascii_end().strip_suffix(b":");
    kind.iter().all(kind_fits)
        && key.is_some_and(|k| CARRIES.iter().any(|c| k.trim_ascii_end().ends_with(c)))
}

/// Where the escape `at` goes with `b`, while it can still be a sign of base64: `\/`, or `+` and `/`
/// written as `\u002B` and `\u002F`, as .NET writes them. None for any other escape, which is text.
fn of_an_escape(at: u8, b: u8) -> Option<u8> {
    match (at, b) {
        (1, b'/') => Some(0),
        (1, b'u') => Some(2),
        (2 | 3, b'0') | (4, b'2') => Some(at + 1),
        (5, b'b' | b'B' | b'f' | b'F') => Some(0),
        _ => None,
    }
}

impl Prompt {
    fn see(&mut self, part: &[u8]) {
        for &b in part {
            // Only what a picture can be written with, also escaped. A space or any other sign, and it
            // is text again.
            if self.in_picture {
                let fits = if self.escape > 0 {
                    of_an_escape(self.escape, b)
                        .map(|next| self.escape = next)
                        .is_some()
                } else {
                    self.escape = u8::from(b == b'\\');
                    b.is_ascii_alphanumeric() || br"+/=\".contains(&b)
                };
                if fits {
                    self.picture += 1;
                    continue;
                }
                self.in_picture = false;
            }
            self.text += 1;
            self.before.push(b);
            if self.before.len() > 256 {
                self.before.drain(..128);
            }
            self.at = if b == MARK[self.at] {
                self.at + 1
            } else {
                usize::from(b == MARK[0])
            };
            if self.at == MARK.len() {
                self.at = 0;
                if carries_a_file(&self.before) {
                    (self.in_picture, self.escape) = (true, 0);
                    self.before.clear();
                }
            }
        }
    }

    fn bytes(&self) -> u64 {
        self.text + self.picture
    }

    /// About four letters make a token, and a picture of a megabyte a few thousand.
    fn tokens(&self) -> u64 {
        self.text / 4 + self.picture / 256
    }
}

/// How far a request came.
#[derive(Clone, Copy, PartialEq)]
enum Was {
    /// The engine has it and hasn't answered yet.
    Sent,
    /// The engine refused it or wasn't there. Nothing counts.
    Refused,
    /// The answer is on its way to the client.
    Answering,
    /// The engine ended its answer.
    Over,
}

struct Count {
    app: Arc<App>,
    who: Caller,
    model: Named,
    told: Told,
    events: u64,
    /// None: nobody knows what the bytes of this request are, such as a sound file's.
    asked: Option<Arc<Mutex<Prompt>>>,
    was: Was,
    /// Another machine answers, which may say anything.
    far: bool,
    /// How long the answer is so far.
    heard: u64,
    /// For an app's request that makes something: how long that takes. See made.rs.
    making: Option<Timer>,
}

impl Count {
    fn see(&mut self, b: &Bytes) {
        self.heard = self.heard.saturating_add(b.len() as u64);
        self.told.see(b);
        self.events += b.windows(6).filter(|w| w == b"data: ").count() as u64;
    }
}

/// What an answer says about its tokens. Only its own usage counts: text that looks like one, such
/// as what a tool was called with, says nothing.
#[derive(Default)]
struct Told {
    /// An event stream is read line by line as it comes, any other answer whole at its end.
    events: bool,
    held: Vec<u8>,
    /// It was longer than halOS keeps.
    cut: bool,
    /// The answer says it is JSON.
    json: bool,
    usage: BTreeMap<String, u64>,
    /// The engine's own numbers.
    timings: BTreeMap<String, u64>,
}

impl Told {
    fn see(&mut self, part: &[u8]) {
        if !self.events {
            self.held.extend_from_slice(part);
            if self.held.len() > MOST_KEPT {
                self.held.drain(..self.held.len() - TAIL);
                self.cut = true;
            }
            return;
        }
        for piece in part.split_inclusive(|c| *c == b'\n') {
            self.held.extend_from_slice(piece);
            if piece.ends_with(b"\n") {
                self.line();
            } else if self.held.len() > MOST_KEPT {
                self.held.clear();
            }
        }
    }

    fn line(&mut self) {
        let line = std::mem::take(&mut self.held);
        let says = |w: &[u8]| line.windows(w.len()).any(|x| x == w);
        if let Some(json) = line.strip_prefix(b"data:")
            && (says(b"\"usage\"") || says(b"\"timings\""))
            && let Some(v) = about_tokens(json.trim_ascii())
        {
            self.read(&v);
        }
    }

    fn end(&mut self) {
        if self.events {
            self.line();
        } else if let Some(v) = about_tokens(&self.held) {
            self.read(&v);
        } else if self.cut
            && let Some(at) = report::usage_at(&self.held)
        {
            // Too long to read whole: its usage comes at the end.
            let mut rest = serde_json::Deserializer::from_slice(&self.held[at..]).into_iter();
            if let Some(Ok(usage)) = rest.next() {
                self.read(&json!({ "usage": Value::clone(&usage) }));
            }
        }
        self.held = Vec::new();
    }

    fn read(&mut self, v: &Value) {
        /// Numbers, also those one level down, such as how much of a prompt was still known.
        fn add(all: &mut BTreeMap<String, u64>, from: &Value) {
            for (name, v) in from.as_object().into_iter().flatten() {
                if let Some(n) = v.as_u64() {
                    all.insert(name.clone(), n);
                } else if v.is_object() {
                    for (name, n) in v.as_object().into_iter().flatten() {
                        if let Some(n) = n.as_u64() {
                            all.insert(name.clone(), n);
                        }
                    }
                }
            }
        }
        // Anthropic's API has it in "message" at the start of a stream, OpenAI's newer one in
        // "response".
        for at in [&v["usage"], &v["message"]["usage"], &v["response"]["usage"]] {
            add(&mut self.usage, at);
        }
        add(&mut self.timings, &v["timings"]);
    }

    /// Tokens read and written, as OpenAI's API, Anthropic's or the engine itself reports them.
    /// What the engine still knew of a prompt counts as read too: only OpenAI's API has it in the
    /// same number.
    fn tokens(&self) -> Option<(u64, u64)> {
        let sum = |all: &BTreeMap<String, u64>, names: &[&str]| {
            let found = names.iter().filter_map(|n| all.get(*n).copied());
            found.fold(0, u64::saturating_add)
        };
        if let Some(p) = self.usage.get("prompt_tokens") {
            return Some((*p, sum(&self.usage, &["completion_tokens"])));
        }
        if let Some(o) = self.usage.get("output_tokens") {
            let read = [
                "input_tokens",
                "cache_read_input_tokens",
                "cache_creation_input_tokens",
            ];
            return Some((sum(&self.usage, &read), *o));
        }
        let p = self.timings.get("predicted_n")?;
        Some((sum(&self.timings, &["prompt_n", "cache_n"]), *p))
    }

    /// Tokens of the prompt that the engine still knew from before.
    fn known(&self) -> u64 {
        let said = ["cached_tokens", "cache_read_input_tokens"];
        let said = said.iter().find_map(|n| self.usage.get(*n));
        said.or_else(|| self.timings.get("cache_n"))
            .copied()
            .unwrap_or(0)
    }
}

/// What an answer says about its tokens, without the rest of it. That is skipped unread: what a tool
/// was called with can nest more deeply than a whole answer can be read.
fn about_tokens(answer: &[u8]) -> Option<Value> {
    #[derive(Deserialize)]
    struct Top<'a> {
        #[serde(borrow, default)]
        usage: Option<&'a RawValue>,
        #[serde(borrow, default)]
        message: Option<&'a RawValue>,
        #[serde(borrow, default)]
        response: Option<&'a RawValue>,
        #[serde(borrow, default)]
        timings: Option<&'a RawValue>,
    }
    #[derive(Deserialize)]
    struct Within<'a> {
        #[serde(borrow, default)]
        usage: Option<&'a RawValue>,
    }
    fn value(raw: Option<&RawValue>) -> Value {
        let read = raw.and_then(|r| serde_json::from_str(r.get()).ok());
        read.unwrap_or_default()
    }
    fn within(raw: Option<&RawValue>) -> Value {
        let inner = raw.and_then(|r| serde_json::from_str::<Within>(r.get()).ok());
        json!({ "usage": value(inner.and_then(|i| i.usage)) })
    }
    let top: Top = serde_json::from_slice(answer).ok()?;
    Some(json!({
        "usage": value(top.usage),
        "message": within(top.message),
        "response": within(top.response),
        "timings": value(top.timings),
    }))
}

/// Whether a part of a streamed answer holds some of the reply itself, in any of the APIs' forms.
/// An engine may send other parts first, such as who speaks or how far it is with the prompt.
fn replies(part: &[u8]) -> bool {
    const TEXT: [&str; 6] = [
        "content",
        "reasoning_content",
        "reasoning",
        "thinking",
        "text",
        "delta",
    ];
    // What follows "name": where it stands.
    let holds = |name: &str, begins: u8| {
        let name = format!("\"{name}\":");
        part.windows(name.len()).enumerate().any(|(i, w)| {
            let mut rest = part[i + w.len()..].iter().skip_while(|c| **c == b' ');
            w == name.as_bytes()
                && rest.next() == Some(&begins)
                && rest.next().is_some_and(|c| !b"\"]".contains(c))
        })
    };
    TEXT.iter().any(|t| holds(t, b'"')) || holds("tool_calls", b'[')
}

/// Tokens read and written by a request. `said` is what the answer reported, and `over` whether
/// the engine ended it. An engine tells the numbers at the end, so for a client that left before
/// then the prompt counts by its size, and the answer by its pieces.
fn charged(said: Option<(u64, u64)>, over: bool, events: u64, estimate: u64) -> (u64, u64) {
    let (input, output) = said.unwrap_or_default();
    let input = if input > 0 { input } else { estimate };
    if over && said.is_some() {
        return (input, output);
    }
    (input, output.max(events))
}

/// Another machine's word on tokens counts only as far as what went to it and came from it can
/// hold: a token is a byte at least. What an engine adds to a prompt, and pictures, have room.
fn as_much_as_fits(said: (u64, u64), asked: u64, heard: u64) -> (u64, u64) {
    (
        said.0.min(asked.saturating_add(ADDED_TO_A_PROMPT)),
        said.1.min(heard.saturating_add(ADDED_TO_A_PROMPT)),
    )
}

/// Also when the client leaves halfway, or before the answer begins: the engine has read the
/// prompt by then.
impl Drop for Count {
    fn drop(&mut self) {
        if let Some(t) = self.making.take() {
            t.end(match self.was {
                Was::Over => End::Made(1),
                Was::Refused => End::Failed,
                Was::Sent | Was::Answering => End::Stopped,
            });
        }
        if self.was == Was::Refused {
            return;
        }
        let estimate = self.asked.as_ref().map_or(0, |a| lock(a).tokens());
        self.told.end();
        let said = self.told.tokens();
        let mut counted = charged(said, self.was == Was::Over, self.events, estimate);
        let written = self.was != Was::Sent && self.model.id != HELPERS;
        if said.is_none() && written && !self.told.events && self.told.json {
            counted.1 = counted.1.max(self.heard / 4);
        }
        if self.far {
            let asked = self.asked.as_ref().map_or(0, |a| lock(a).bytes());
            counted = as_much_as_fits(counted, asked, self.heard);
        }
        let (input, output) = counted;
        let cached = self.told.known().min(input);
        let requests = 1;
        if self.model.id != HELPERS {
            self.app.machine.used(input.saturating_add(output));
        }
        self.app.count(
            &self.who,
            &self.model,
            Sum {
                input,
                output,
                requests,
                cached,
                ..Default::default()
            },
        );
    }
}

/// Only the model API. A path such as /v1/../metrics would reach the engine's other pages, some of
/// which halOS alone may read.
fn engine_address(port: u16, path: &str) -> Answer<reqwest::Url> {
    let url = reqwest::Url::parse(&format!("http://127.0.0.1:{port}{path}")).ok();
    // Reading the address has worked out its dots by now, also written as %2e. The engine might
    // read %2f as a slash.
    url.filter(|u| {
        let p = u.path().to_ascii_lowercase();
        p.starts_with("/v1/") && !p.contains("%2f") && !p.contains("%5c")
    })
    .ok_or(Fail(
        StatusCode::NOT_FOUND,
        "That isn't part of the model API.".into(),
    ))
}

/// Whether an address is one of the engine's own for voices, however it is written.
fn engines_voices(path: &str) -> bool {
    engine_address(1, path).is_ok_and(|u| {
        u.path()
            .to_ascii_lowercase()
            .starts_with("/v1/audio/voices")
    })
}

/// In the form apps know from OpenAI, so that they show the reason.
fn in_their_form(f: &Fail, kind: &str) -> Json<serde_json::Value> {
    Json(json!({ "error": { "message": f.1, "type": kind, "code": kind } }))
}

/// Apps shouldn't try again: it stays so until the limit starts anew.
fn used_up(o: &Over) -> Response {
    let mut error = in_their_form(&o.why, "insufficient_quota");
    // Seconds since 1970. Null: it stays so until an admin changes it.
    error.0["error"]["resets_at"] = json!(o.resets);
    let mut r = (o.why.0, [("x-should-retry", "false")], error).into_response();
    if let Some(at) = o.resets {
        let left = at.saturating_sub(crate::app::now()).max(1);
        r.headers_mut().insert(header::RETRY_AFTER, left.into());
    }
    r
}

/// Apps may try again in a moment.
fn too_many(f: &Fail) -> Response {
    let error = in_their_form(f, "rate_limit_exceeded");
    (f.0, [(header::RETRY_AFTER, "1")], error).into_response()
}

/// What a request holds until its answer is over.
struct Held {
    _turn: Option<Turn>,
    _inside: Option<idle::Inside>,
    _going: Option<route::Going>,
    _using: Option<switch::Using>,
}

/// How much a request says it sends.
fn length(headers: &HeaderMap) -> Option<usize> {
    let said = headers.get(header::CONTENT_LENGTH)?.to_str().ok()?;
    said.parse().ok()
}

fn is_json(headers: &HeaderMap) -> bool {
    let kind = headers.get(header::CONTENT_TYPE);
    kind.and_then(|k| k.to_str().ok())
        .is_some_and(|k| k.to_ascii_lowercase().starts_with("application/json"))
}

/// Where a form carries a file to work on.
const UPLOADS: [&str; 3] = [
    "/v1/audio/transcriptions",
    "/v1/audio/translations",
    "/v1/images/edits",
];

fn is_form(headers: &HeaderMap) -> bool {
    let kind = headers.get(header::CONTENT_TYPE);
    kind.and_then(|k| k.to_str().ok())
        .is_some_and(|k| k.to_ascii_lowercase().starts_with("multipart/form-data"))
}

/// The model API. What halOS's own page asks for and names goes on when its connection is gone.
pub async fn pass(State(app): State<Shared>, req: Request) -> Answer<Response> {
    if req.extensions().get::<FromLead>().is_none()
        && let Some(named) = making::named(req.method(), req.headers())
        && let Some(user) = keeps_for(&app, &req)
    {
        let work = Box::pin(answer_for(app.clone(), req));
        let work = async move { work.await.into_response() };
        return Ok(Makings::run(app, user, named, work).await);
    }
    // On the heap: the work for one request is large, and is passed along a few times.
    Box::pin(answer_for(app, req)).await
}

/// Whose answer halOS goes on with when the connection is gone: a paired app's, or halOS's own
/// page's. None for what is asked with an API key.
fn keeps_for(app: &App, req: &Request) -> Option<String> {
    if let Some(from) = req.extensions().get::<FromApp>() {
        return Some(from.caller.name.clone());
    }
    if !crate::from_own_page(req.headers()) {
        return None;
    }
    let who = api_caller(app, req.headers()).ok()?;
    who.key.is_none().then_some(who.name)
}

async fn answer_for(app: Shared, req: Request) -> Answer<Response> {
    // The lead has already asked who it is, checked the limits, and counts the tokens.
    if req.extensions().get::<FromLead>().is_some() {
        let held = Held {
            _turn: None,
            _inside: Some(idle::enter(&app, req.method(), req.uri().path())),
            _going: None,
            _using: None,
        };
        return here(app, None, req, held).await;
    }
    // The engine would read another path than halOS does, which decides here who answers and
    // what it costs. Only an address that names a model may be written that way.
    let path = req.uri().path();
    if !req.method().is_safe() && (path.contains('%') || path.contains("//")) {
        return refuse(StatusCode::NOT_FOUND, "That isn't part of the model API.");
    }
    // halOS keeps voices itself, each person's own: see `voices`.
    if engines_voices(req.uri().path()) {
        return refuse(
            StatusCode::NOT_FOUND,
            "halOS keeps voices itself. Add one on its web page under Chat, Speech.",
        );
    }
    let paired = req.extensions().get::<FromApp>().map(|a| a.caller.clone());
    let from_app = paired.is_some();
    let who = match paired {
        Some(who) => who,
        None => api_caller(&app, req.headers())?,
    };
    if who.scope == "metrics" {
        return refuse(
            StatusCode::FORBIDDEN,
            "This key is only for metrics. Make one for models.",
        );
    }
    // The browser's sign-in counts only from halOS's own page, as for the rest of halOS. An app
    // with a key is no page.
    if who.key.is_none()
        && !from_app
        && !req.method().is_safe()
        && !crate::from_own_page(req.headers())
    {
        return Err(crate::not_own_page());
    }
    if let Some(lead) = pool::works_for(&app) {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("This machine works for {lead}. Use the models there."),
        );
    }
    // Asking for the list of models uses none.
    let over = || crate::usage::used_up(&app, &who);
    if req.method() == Method::POST
        && let Some(o) = over()?
    {
        return Ok(used_up(&o));
    }
    // Before anything is read into memory. It stays with the request until the answer is made.
    let turn = match crate::usage::turn(&app, &who) {
        Ok(turn) => turn,
        Err(f) => return Ok(too_many(&f)),
    };
    // halOS's own page chose a small model on the NPU. It goes to the engine, though another
    // program may have a model of the same name.
    let chosen = req
        .headers()
        .get("x-halos-engine")
        .and_then(|v| v.to_str().ok());
    if let Some(engine) = chosen.map(str::to_owned)
        && who.key.is_none()
        && req.method() == Method::POST
        && makers::path_of(req.uri().path()).is_some()
    {
        let reference = artifacts::reference(req.headers());
        let kind = req.headers().get(header::CONTENT_TYPE);
        let kind = kind
            .and_then(|k| k.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let path = req.uri().path().to_owned();
        let body = req.into_body();
        let body = read_upload(
            &app,
            &who,
            body,
            makers::LARGEST,
            "That request is too long.",
        );
        let body = body.await?;
        return Ok(makers::answer(app, who, path, kind, engine, reference, body, turn).await);
    }
    // halOS's own page asks for a 3D model. What it sends is checked, and what comes back kept.
    if who.key.is_none()
        && req.method() == Method::POST
        && req.uri().path() == mesh::PATH
        && req.headers().contains_key("x-halos-patient")
        && is_json(req.headers())
    {
        let reference = artifacts::reference(req.headers());
        let body = req.into_body();
        let too_large = "Those pictures are too large.";
        let body = read_upload(&app, &who, body, mesh::LARGEST, too_large).await?;
        return Ok(mesh::answer(app, who, reference, body, turn).await);
    }
    // Sounds are made beside the engine, which they neither wake nor wait for.
    let mut req = req;
    if req.method() == Method::POST && req.uri().path() == audio::PATH && is_json(req.headers()) {
        let patient = req.headers().contains_key("x-halos-patient");
        let reference = artifacts::reference(req.headers());
        let live = req.headers().contains_key(LIVE);
        let (parts, body) = req.into_parts();
        let body: Bytes = read_body(body, audio::LARGEST, "That request is too long.", None)
            .await?
            .into();
        if let Some((m, request)) = audio::wanted(&body) {
            return Ok(audio::answer(app, who, m, request, patient, reference, turn, live).await);
        }
        if let Some((m, request)) = audio::wanted_package(app.clone(), body.clone(), patient).await
        {
            return Ok(audio::answer(app, who, m, request, patient, reference, turn, live).await);
        }
        req = Request::from_parts(parts, Body::from(body));
    }
    // Recordings too. Only with a model for them here is a form read before it is passed on.
    if req.method() == Method::POST
        && req.uri().path() == speech::PATH
        && is_form(req.headers())
        && audio::transcribes_here(&app)
    {
        let patient = req.headers().contains_key("x-halos-patient");
        let (parts, body) = req.into_parts();
        let body = read_upload(
            &app,
            &who,
            body,
            speech::LARGEST,
            "That recording is too large.",
        );
        let body = body.await?;
        let kind = parts.headers.get(header::CONTENT_TYPE);
        let kind = kind.and_then(|k| k.to_str().ok()).unwrap_or_default();
        if let Some((m, asked)) = speech::wanted(kind, body.clone()).await {
            let reference = crate::artifacts::reference(&parts.headers);
            let held = (turn, body.clone());
            let live = parts.headers.contains_key(LIVE);
            return Ok(speech::answer(app, who, m, asked, patient, reference, live, held).await);
        }
        req = Request::from_parts(parts, Body::from(body));
    }
    // Pictures too, when the request names one of their models.
    let path = req.uri().path();
    let new = path == images::NEW && is_json(req.headers());
    let change = path == images::CHANGE && is_form(req.headers());
    if req.method() == Method::POST && (new || change) {
        let patient = req.headers().contains_key("x-halos-patient");
        let reference = artifacts::reference(req.headers());
        let (parts, body) = req.into_parts();
        let body = read_upload(
            &app,
            &who,
            body,
            images::LARGEST,
            "That request is too long.",
        );
        let body = body.await?;
        let wanted = if new {
            images::wanted(&body)
        } else {
            let kind = parts.headers.get(header::CONTENT_TYPE);
            let kind = kind.and_then(|k| k.to_str().ok()).unwrap_or_default();
            images::wanted_change(kind, body.clone()).await
        };
        if let Some((m, picture)) = wanted {
            let held = (turn, body.clone());
            return Ok(images::answer(app, who, m, picture, patient, reference, held).await);
        }
        req = Request::from_parts(parts, Body::from(body));
    }
    if req.uri().path() == "/v1/audio/speech"
        && let Some(why) = engines::audio_stuck(&app)
    {
        return refuse(StatusCode::NOT_IMPLEMENTED, why);
    }
    if app.config().is_ok_and(|c| c.second.is_some()) {
        let reads_only = from_app && who.role != Role::Admin;
        let path = req.uri().path();
        if req.method() == Method::GET
            && (path == "/v1/models" || path.starts_with("/v1/models/"))
            && let Some(r) = both(app.clone(), who.clone(), path.to_owned(), reads_only).await?
        {
            return Ok(r);
        }
        let small = length(req.headers()).is_none_or(|l| l <= route::LARGEST);
        // A request that names a model: to chat, or for sound.
        let json = (switch::writes(path) || path == audio::PATH) && is_json(req.headers()) && small;
        let form = RECORDINGS.contains(&path) && is_form(req.headers());
        if req.method() == Method::POST && (json || form) {
            let (mut parts, body) = req.into_parts();
            let (share, said) = (who.share(), length(&parts.headers));
            let body = if form {
                let too_large = "That recording is too large.";
                read_upload(&app, &who, body, speech::LARGEST, too_large).await?
            } else {
                match idle::whole(&app, Some(&share), body, said).await {
                    Ok(read) => read,
                    Err(refused) => return Ok(refused),
                }
            };
            let wanted = if form {
                let kind = parts.headers.get(header::CONTENT_TYPE);
                let kind = kind.and_then(|k| k.to_str().ok()).unwrap_or_default();
                speech::named(kind, body.clone()).await
            } else {
                serde_json::from_slice::<Wanted>(&body)
                    .ok()
                    .and_then(|w| w.model)
            };
            match wanted.and_then(|w| Some((second::means(&app, &w)?, w))) {
                // Beside the first model: nothing that is about that one holds it up.
                Some((true, w)) => {
                    parts.extensions.insert(ToSecond(switch::Asked(w)));
                    let req = Request::from_parts(parts, Body::from(body));
                    let held = Held {
                        _turn: Some(turn),
                        _inside: None,
                        _going: None,
                        _using: None,
                    };
                    return forward(app, Some(who), req, held).await;
                }
                Some((false, _)) => {
                    let why = "The second model is still loading. Try again in a moment.";
                    let fail = Fail(StatusCode::SERVICE_UNAVAILABLE, why.into());
                    return Ok(([(header::RETRY_AFTER, "5")], fail).into_response());
                }
                None => req = Request::from_parts(parts, Body::from(body)),
            }
        }
    }
    if route::elsewhere(&app) {
        if req.method() == Method::GET && req.uri().path() == "/v1/models" {
            let path = "/v1/models".to_owned();
            if let Some(r) = switchable(app.clone(), who.clone(), path).await? {
                return Ok(r);
            }
            return Ok(Json(all_models(app).await?).into_response());
        }
        let small = length(req.headers()).is_none_or(|l| l <= route::LARGEST);
        if req.method() == Method::POST && is_json(req.headers()) && small {
            // Read whole, to see which model it asks for.
            let (parts, body) = req.into_parts();
            let body = match app.pool.routes.read(&who.share(), body).await {
                Ok(body) => body,
                Err((StatusCode::SERVICE_UNAVAILABLE, why)) => {
                    let fail = Fail(StatusCode::SERVICE_UNAVAILABLE, why.into());
                    return Ok(([(header::RETRY_AFTER, "5")], fail).into_response());
                }
                Err((status, why)) => return refuse(status, why),
            };
            let mine = name_here(app.clone()).await?;
            let to = route::choose(&app, &body, &mine);
            req = Request::from_parts(parts, Body::from(body));
            match to {
                To::Here => {}
                To::Off(name) => {
                    return refuse(
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!("{name}, which has this model, doesn't answer."),
                    );
                }
                To::Worker(far) => return there(app, who, req, turn, *far).await,
            }
        }
    }
    let mut held = Held {
        _turn: Some(turn),
        _inside: None,
        _going: None,
        _using: None,
    };
    // A paired app of someone who isn't an admin uses what runs, and changes nothing.
    let reads_only = req.extensions().get::<FromApp>().is_some() && who.role != Role::Admin;
    if switch::settings(&app).on && !reads_only {
        let path = req.uri().path();
        if req.method() == Method::GET
            && (path == "/v1/models" || path.starts_with("/v1/models/"))
            && let Some(r) = switchable(app.clone(), who.clone(), path.to_owned()).await?
        {
            return Ok(r);
        }
        let small = length(req.headers()).is_none_or(|l| l <= route::LARGEST);
        if req.method() == Method::POST && switch::writes(path) && is_json(req.headers()) && small {
            let (mut parts, body) = req.into_parts();
            let (share, said) = (who.share(), length(&parts.headers));
            let body = match idle::whole(&app, Some(&share), body, said).await {
                Ok(read) => read,
                Err(refused) => return Ok(refused),
            };
            let way = {
                let (app, who, body) = (app.clone(), who.clone(), body.clone());
                blocking(move || {
                    let rank = crate::usage::rank(&app, &who);
                    switch::way(&app, &who, rank, &body)
                })
                .await?
            };
            match way {
                switch::Way::Refused(r) => return Ok(r),
                switch::Way::Go(using, asked) => {
                    held._using = using;
                    tell(&mut parts.extensions, asked);
                    req = Request::from_parts(parts, Body::from(body));
                }
                switch::Way::Wait(ticket, asked) => {
                    tell(&mut parts.extensions, asked);
                    let anthropic = parts.uri.path() == "/v1/messages";
                    let streamed = idle::wants_stream(&body);
                    let req = Request::from_parts(parts, Body::from(body));
                    let then = async move {
                        held._using = Some(switch::wait(app.clone(), ticket).await?);
                        held._inside = Some(idle::enter(&app, req.method(), req.uri().path()));
                        here(app, Some(who), req, held).await
                    };
                    if streamed {
                        return Ok(idle::stream(anthropic, "loading the model", then));
                    }
                    // In the form apps know, so that they show the reason.
                    return Ok(then.await.unwrap_or_else(|f| switch::said(f.0, f.1)));
                }
            }
        }
    }
    held._inside = Some(idle::enter(&app, req.method(), req.uri().path()));
    here(app, Some(who), req, held).await
}

/// A file to work on, or a request that may carry one. It takes room of its account's share until
/// the last of it is let go.
pub(crate) async fn read_upload(
    app: &App,
    who: &Caller,
    body: Body,
    most: usize,
    too_large: &str,
) -> Answer<Bytes> {
    let mut room = app.uploads.room(Some(&who.share()));
    let reading = read_body(body, most, too_large, Some(&mut room));
    let Ok(all) = tokio::time::timeout(UPLOAD, reading).await else {
        return refuse(
            StatusCode::REQUEST_TIMEOUT,
            "The request took too long to arrive.",
        );
    };
    Ok(room.with(all?))
}

/// Reads a request's body of at most `most` bytes, and gives up on one that stops coming.
async fn read_body(
    body: Body,
    most: usize,
    too_large: &str,
    mut room: Option<&mut Room>,
) -> Answer<Vec<u8>> {
    let mut parts = body.into_data_stream();
    let mut all = Vec::new();
    loop {
        let Ok(part) = tokio::time::timeout(SILENT, parts.next()).await else {
            return refuse(StatusCode::REQUEST_TIMEOUT, "The request stopped coming.");
        };
        match part {
            None => return Ok(all),
            Some(Err(_)) => return refuse(StatusCode::BAD_REQUEST, "The request broke off."),
            Some(Ok(p)) if all.len() + p.len() > most => {
                return refuse(StatusCode::PAYLOAD_TOO_LARGE, too_large);
            }
            Some(Ok(p)) => {
                if room.as_mut().is_some_and(|r| !r.take(p.len())) {
                    let full = "Too much is being sent at once. Try again.";
                    return refuse(StatusCode::SERVICE_UNAVAILABLE, full);
                }
                all.extend_from_slice(&p);
            }
        }
    }
}

fn tell(to: &mut axum::http::Extensions, asked: Option<switch::Asked>) {
    if let Some(a) = asked {
        to.insert(a);
    }
}

/// The list of models, or one of them, with the ones a request can load. None: as always.
async fn switchable(app: Shared, who: Caller, path: String) -> Answer<Option<Response>> {
    blocking(move || {
        let Some(mut list) = switch::list(&app, &who)? else {
            return Ok(None);
        };
        if route::elsewhere(&app) {
            list = route::with_workers(&app, list);
        }
        let Some(id) = path.strip_prefix("/v1/models/") else {
            return Ok(Some(Json(list).into_response()));
        };
        let one = list["data"]
            .as_array()
            .and_then(|d| d.iter().find(|m| m["id"] == id));
        Ok(one.map(|m| Json(m.clone()).into_response()))
    })
    .await
}

/// A request for the second model, with the name the app wrote.
#[derive(Clone)]
struct ToSecond(switch::Asked);

#[derive(serde::Deserialize)]
struct Wanted {
    model: Option<String>,
}

/// The list of models, or one of them, with the second one in it. None: it doesn't answer yet.
async fn both(
    app: Shared,
    who: Caller,
    path: String,
    reads_only: bool,
) -> Answer<Option<Response>> {
    blocking(move || {
        let Some(second) = second::serving(&app) else {
            return Ok(None);
        };
        let switched = match switch::settings(&app).on && !reads_only {
            true => switch::list(&app, &who)?,
            false => None,
        };
        let mut list = switched
            .or_else(|| engines::running(&app).and_then(|(e, _)| engines::models_list(&app, &e)))
            .unwrap_or_else(|| json!({ "object": "list", "data": [] }));
        if let Some(data) = list["data"].as_array_mut()
            && !data.iter().any(|m| m["id"] == second.name.as_str())
        {
            data.push(json!({ "id": second.name, "object": "model", "owned_by": "halos" }));
        }
        if route::elsewhere(&app) {
            list = route::with_workers(&app, list);
        }
        let Some(id) = path.strip_prefix("/v1/models/") else {
            return Ok(Some(Json(list).into_response()));
        };
        let one = list["data"]
            .as_array()
            .and_then(|d| d.iter().find(|m| m["id"] == id));
        Ok(one.map(|m| Json(m.clone()).into_response()))
    })
    .await
}

/// What apps call the model on this machine, running or asleep.
async fn name_here(app: Shared) -> Answer<String> {
    blocking(move || {
        let active = app.config().ok().and_then(|c| c.active);
        let e = active.and_then(|id| app.engine(&id).ok());
        Ok(e.map_or(String::new(), |e| engines::summary(&app, &e).model_name))
    })
    .await
}

async fn all_models(app: Shared) -> Answer<serde_json::Value> {
    blocking(move || {
        let name = app.config().ok().and_then(|c| c.active);
        let e = name.and_then(|id| app.engine(&id).ok());
        let mine = e.map(|e| engines::summary(&app, &e)).map(|s| s.model_name);
        let list = match mine.filter(|n| !n.is_empty()) {
            Some(n) => {
                serde_json::json!({ "object": "list", "data": [{ "id": n, "object": "model" }] })
            }
            None => serde_json::Value::Null,
        };
        Ok(route::with_workers(&app, list))
    })
    .await
}

async fn with_adapters(
    app: Shared,
    e: Arc<halos::engine::Engine>,
    on: Vec<(String, f64)>,
) -> Answer<Option<serde_json::Value>> {
    blocking(move || {
        let list = engines::models_list(&app, &e);
        Ok(list.map(|l| crate::adapters::listed(l, &on)))
    })
    .await
}

/// Answered by this machine's engine, which may have to wake first.
async fn here(app: Shared, who: Option<Caller>, req: Request, held: Held) -> Answer<Response> {
    if !idle::must_wait(&app) {
        return forward(app, who, req, held).await;
    }
    if let Some(r) = idle::answer(&app, req.method(), req.uri().path()) {
        return Ok(r);
    }
    // Whoever has no tokens left doesn't wake the engine either, whatever they ask for.
    if let Some(who) = &who
        && let Some(o) = crate::usage::used_up(&app, who)?
    {
        return Ok(used_up(&o));
    }
    // The start goes on while the request arrives.
    idle::rouse(&app).await?;
    let (parts, body) = req.into_parts();
    // A worker knows nobody: the lead keeps the shares.
    let (share, said) = (who.as_ref().map(Caller::share), length(&parts.headers));
    let body = match idle::whole(&app, share.as_deref(), body, said).await {
        Ok(read) => read,
        Err(refused) => return Ok(refused),
    };
    let anthropic = parts.uri.path() == "/v1/messages";
    let streamed = parts.method == Method::POST && idle::wants_stream(&body);
    let req = Request::from_parts(parts, Body::from(body));
    let then = {
        let app = app.clone();
        async move { forward(app, who, req, held).await }
    };
    if streamed {
        let app = app.clone();
        let then = async move {
            idle::wake(&app).await?;
            then.await
        };
        return Ok(idle::stream(anthropic, "waking the model", then));
    }
    idle::wake(&app).await?;
    then.await
}

/// Tells apps how much of the limit was used before this request, so that they can warn early.
fn warn(headers: &mut HeaderMap, part: f64, resets: Option<u64>) {
    headers.insert("x-halos-limit-used-percent", ((part * 100.0) as u64).into());
    if let Some(at) = resets {
        headers.insert("x-halos-limit-resets-at", at.into());
    }
}

/// How far the limit of a caller is used, if this request uses of it.
fn near(app: &App, who: Option<&Caller>, method: &Method) -> Option<(f64, Option<u64>)> {
    let who = who.filter(|_| method == Method::POST)?;
    crate::usage::nearest(app, who).ok().flatten()
}

async fn forward(app: Shared, who: Option<Caller>, req: Request, held: Held) -> Answer<Response> {
    let beside = match req.extensions().get::<ToSecond>() {
        None => None,
        Some(to) => match second::serving(&app) {
            Some(second) => Some((second, to.0.clone())),
            None => {
                let why = "The second model stopped. Try again in a moment.";
                return refuse(StatusCode::SERVICE_UNAVAILABLE, why);
            }
        },
    };
    let found = match &beside {
        // The same key opens both.
        Some((second, _)) => app
            .config()
            .ok()
            .map(|c| (second.engine.clone(), c.api_key)),
        None => engines::running(&app),
    };
    let Some((e, key)) = found else {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "No engine is running. Start one in halOS first.",
        );
    };
    let (parts, mut body) = req.into_parts();
    let path = parts.uri.path_and_query().map_or("/", |p| p.as_str());
    let to = engine_address(e.port, path)?;
    // The app may call the model by another name than the engine does.
    let mut length = None;
    let renamed = match &beside {
        Some((second, asked)) => (asked.0 != second.name).then(|| second.name.clone()),
        None => parts
            .extensions
            .get::<switch::Asked>()
            .and_then(|asked| switch::engines_name(&app, asked)),
    };
    // What a renamed form says it is.
    let mut form = None;
    if let Some(name) = renamed {
        let upload = is_form(&parts.headers);
        let largest = if upload {
            speech::LARGEST
        } else {
            route::LARGEST
        };
        let Ok(read) = axum::body::to_bytes(body, largest).await else {
            return refuse(StatusCode::PAYLOAD_TOO_LARGE, "That request is too long.");
        };
        let new = if upload {
            let kind = parts.headers.get(header::CONTENT_TYPE);
            let kind = kind.and_then(|k| k.to_str().ok()).unwrap_or_default();
            let new = speech::renamed(kind, read.clone(), &name).await;
            new.map(|(kind, new)| {
                form = Some(kind);
                new
            })
        } else {
            switch::renamed(&read, &name)
        };
        // It isn't as long as the app said.
        length = new.as_ref().map(Vec::len);
        body = new.map_or_else(|| Body::from(read), Body::from);
    }
    // llama.cpp doesn't know an adapter by name: halOS says which one, in the request.
    let on = beside
        .is_none()
        .then(|| crate::adapters::told_per_request(&app, &e))
        .flatten();
    if let Some(on) = &on {
        if parts.method == Method::GET
            && to.path() == "/v1/models"
            && let Some(list) = with_adapters(app.clone(), e.clone(), on.clone()).await?
        {
            return Ok(Json(list).into_response());
        }
        if parts.method == Method::POST && is_json(&parts.headers) {
            let Ok(read) = axum::body::to_bytes(body, route::LARGEST).await else {
                return refuse(StatusCode::PAYLOAD_TOO_LARGE, "That request is too long.");
            };
            let chat = matches!(to.path(), "/v1/chat/completions" | "/v1/completions");
            body = match crate::adapters::rewrite(&read, on, chat).map_err(crate::app::bad)? {
                Some(new) => Body::from(new),
                None => Body::from(read),
            };
        }
    }
    let model = match &beside {
        Some((second, _)) => second.model.clone(),
        None => answering(&app, to.path()),
    };
    let counts = parts.method == Method::POST;
    let making = match &beside {
        Some((second, _)) => made_by(to.path()).map(|kind| (kind, second.model.name.clone())),
        None => making_of(&app, to.path()),
    };
    let making = making.filter(|_| counts);
    let near = near(&app, who.as_ref(), &parts.method);
    // The engine takes requests in the order they come, so the ones it has no room for wait here.
    // Helpers on the NPU have a line of their own.
    // The second engine lines up its own.
    let room = beside.is_none().then(|| engines::slots(&app)).flatten();
    let place = match room {
        Some(room) if counts && model.id != HELPERS => {
            let since = SystemTime::now().duration_since(UNIX_EPOCH);
            let at = since.map_or(0, |d| d.as_millis() as u64);
            // On a worker nobody is known here: the lead says how far ahead its caller goes.
            let rank = match &who {
                Some(who) => crate::usage::rank(&app, who),
                None => lead_rank(&parts.headers),
            };
            let Some(place) = line::enter(&app, room, rank, at).await else {
                let f = Fail(
                    StatusCode::TOO_MANY_REQUESTS,
                    "The model has been busy for an hour. Try again later.".into(),
                );
                return Ok(too_many(&f));
            };
            Some(place)
        }
        _ => None,
    };
    let mut headers = passed_on(&parts.headers);
    if on.is_some() {
        // It may no longer be as long as the caller said.
        headers.remove(header::CONTENT_LENGTH);
    } else if let Some(length) = length {
        headers.insert(header::CONTENT_LENGTH, length.into());
    }
    if let Some(kind) = form.and_then(|k| HeaderValue::from_str(&k).ok()) {
        headers.insert(header::CONTENT_TYPE, kind);
    }
    let bearer = HeaderValue::from_str(&format!("Bearer {key}"))
        .map_err(|_| Fail(StatusCode::INTERNAL_SERVER_ERROR, "Bad engine key.".into()))?;
    headers.insert(header::AUTHORIZATION, bearer);
    let request = app.http.request(parts.method, to).headers(headers);
    let sent = Sent {
        app,
        who: who.filter(|_| counts),
        model,
        name: e.name.clone(),
        // A sound file or a picture to change comes as a form. Anywhere else the engine may read a
        // request as text whatever it says it is.
        sized: !(is_form(&parts.headers) && UPLOADS.contains(&parts.uri.path())),
        far: false,
        beside: beside.is_some(),
        near,
        making,
    };
    send(sent, request, body, (held, place)).await
}

/// How far ahead the lead's caller goes, as the lead said.
fn lead_rank(headers: &HeaderMap) -> u64 {
    let said = headers.get(RANK).and_then(|v| v.to_str().ok());
    said.and_then(|v| v.parse().ok()).unwrap_or(0).min(100)
}

/// Passed on to a worker, which answers it as its own.
async fn there(app: Shared, who: Caller, req: Request, turn: Turn, far: Far) -> Answer<Response> {
    let (parts, body) = req.into_parts();
    let path = parts.uri.path_and_query().map_or("/", |p| p.as_str());
    let to = format!("{}{path}", far.base);
    // The same care as for this machine: nothing outside the model API.
    engine_address(1, path)?;
    let near = near(&app, Some(&who), &parts.method);
    let mut headers = for_worker(&parts.headers);
    headers.insert(RANK, crate::usage::rank(&app, &who).into());
    let request = far
        .client
        .request(parts.method.clone(), to)
        .headers(headers);
    let sent = Sent {
        app,
        who: Some(who),
        model: far.model,
        name: far.name,
        sized: true,
        far: true,
        beside: false,
        near,
        // Another machine's time and electricity aren't this one's to count.
        making: None,
    };
    let held = Held {
        _turn: Some(turn),
        _inside: None,
        _going: Some(far.going),
        _using: None,
    };
    send(sent, request, body, (held, None)).await
}

struct Sent {
    app: Shared,
    /// None: nothing is counted.
    who: Option<Caller>,
    model: Named,
    /// Who should have answered, if it doesn't.
    name: String,
    /// The prompt's size says about how many tokens it is. Not for a form: it carries a sound or
    /// a picture.
    sized: bool,
    /// Answered by another machine.
    far: bool,
    /// Answered by the second model.
    beside: bool,
    /// How far the caller's limit is used.
    near: Option<(f64, Option<u64>)>,
    /// What it makes beside text, and the name of the model that does.
    making: Option<(made::Kind, String)>,
}

impl Sent {
    /// Whether this machine's main model answers it, so that its speed says something.
    fn timed(&self) -> bool {
        !self.far && !self.beside && self.model.id != HELPERS
    }
}

async fn send(
    sent: Sent,
    request: reqwest::RequestBuilder,
    body: Body,
    held: (Held, Option<line::Place>),
) -> Answer<Response> {
    let asked = sent.sized.then(|| Arc::new(Mutex::new(Prompt::default())));
    let seen = asked.clone();
    let body = body.into_data_stream().inspect(move |part| {
        if let (Some(seen), Ok(part)) = (&seen, part) {
            lock(seen).see(part);
        }
    });
    // Apps are told what the request cost, where the model has a price.
    let price = sent
        .who
        .as_ref()
        .and_then(|_| costs::known(&sent.app, &sent.model));
    // From here on it counts, also if the client leaves before the engine answers.
    let timed = sent.timed();
    let making = sent
        .making
        .zip(sent.who.as_ref())
        .map(|((kind, name), who)| {
            let mut t = Timer::new(&sent.app, who, kind, &name, String::new());
            t.begin();
            t
        });
    let mut count = sent.who.map(|who| Count {
        app: sent.app.clone(),
        who,
        model: sent.model,
        told: Told::default(),
        events: 0,
        asked,
        was: Was::Sent,
        far: sent.far,
        heard: 0,
        making,
    });
    let mut set = |was| count.iter_mut().for_each(|c| c.was = was);
    let asked_at = Instant::now();
    let answered = request.body(reqwest::Body::wrap_stream(body)).send().await;
    let answer = match answered {
        Ok(a) => a,
        Err(err) => {
            set(Was::Refused);
            eprintln!("halosd: {}: {err}", sent.name);
            return refuse(
                StatusCode::BAD_GATEWAY,
                format!("{} didn't answer. It may be restarting.", sent.name),
            );
        }
    };
    let status = answer.status();
    // An engine has no business sending an app elsewhere.
    if status.is_redirection() {
        set(Was::Refused);
        return refuse(
            StatusCode::BAD_GATEWAY,
            format!("{} didn't answer as an engine does.", sent.name),
        );
    }
    // Only what an answer needs: an engine or another machine has no say over what else a browser
    // does at halOS's address.
    let headers_kept = [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_DISPOSITION,
        header::CACHE_CONTROL,
        header::RETRY_AFTER,
        header::DATE,
        HeaderName::from_static("x-request-id"),
    ];
    let mut headers: HeaderMap = headers_kept
        .into_iter()
        .filter(|k| !(sent.far && *k == header::CONTENT_LENGTH))
        .filter_map(|k| Some((k.clone(), answer.headers().get(&k)?.clone())))
        .collect();
    set(if status.is_success() {
        Was::Answering
    } else {
        Was::Refused
    });
    // Only a streamed answer shows when the reply began.
    let streamed = answer
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|k| k.to_str().ok())
        .is_some_and(|k| k.starts_with("text/event-stream"));
    let in_json = answer
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|k| k.to_str().ok())
        .is_some_and(|k| k.starts_with("application/json"));
    count.iter_mut().for_each(|c| {
        (c.told.events, c.told.json) = (streamed, in_json);
    });
    let mut waiting = (timed && streamed && status.is_success()).then(|| sent.app.clone());
    let mut report = price
        .filter(|_| status.is_success())
        .and_then(|p| report::Report::new(p, answer.headers()));
    if report.is_some() {
        headers.remove(header::CONTENT_LENGTH);
    }
    let parts = Box::pin(answer.bytes_stream().inspect(move |part| {
        if let Ok(b) = part
            && replies(b)
            && let Some(app) = waiting.take()
        {
            app.machine.first_token(asked_at.elapsed().as_secs_f64());
        }
    }));
    // By its bytes, not by its parts: a long answer in small parts would else hold the engine for
    // as long as a slow reader takes.
    let (tx, rx) = mpsc::channel(1 << 16);
    let room = Arc::new(Semaphore::new(WAITS));
    // The caller's turn lasts until it has read the answer: what is still unread waits here, and
    // only the turns bound how much of that there can be.
    let mut held = held;
    let turn = held.0._turn.take();
    let cut = Arc::new(AtomicBool::new(false));
    tokio::spawn(pump(
        parts,
        count,
        report.take(),
        held,
        (room, tx),
        cut.clone(),
        !streamed,
    ));
    let stream = handed_on(rx, turn, cut);
    let mut r = Response::new(Body::from_stream(stream));
    *r.status_mut() = status;
    *r.headers_mut() = headers;
    // An answer is never a page: nothing in it may run with this browser's sign-in.
    r.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    if let Some((part, resets)) = sent.near {
        warn(r.headers_mut(), part, resets);
    }
    // For a proxy in front of halOS: don't hold the stream back.
    r.headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(r)
}

/// The answer as the client takes it from `pump`, with the turn that lasts until it has.
fn handed_on(
    rx: mpsc::Receiver<Part>,
    turn: Option<Turn>,
    cut: Arc<AtomicBool>,
) -> impl futures_util::Stream<Item = Result<Bytes, axum::BoxError>> + Send + 'static {
    unfold((rx, turn, Some(cut)), |(mut rx, turn, cut)| async move {
        // The room that a part took is free again once it is on its way.
        match rx.recv().await {
            Some((part, _room)) => Some((part.map_err(axum::BoxError::from), (rx, turn, cut))),
            // Not a whole answer: the connection breaks, so that it doesn't look like one.
            None => cut
                .filter(|c| c.load(Ordering::SeqCst))
                .map(|_| (Err("the answer was cut off".into()), (rx, turn, None))),
        }
    })
}

type Part = (
    Result<Bytes, reqwest::Error>,
    Option<tokio::sync::OwnedSemaphorePermit>,
);

/// Reads the engine's answer for the client, apart from how fast the client takes it: the engine's
/// place is free once the engine is done, and a client that stops reading is left. An answer in one
/// piece (`whole`) was written before it began to arrive, so it is read and counted to its end also
/// for a client that has left. A streamed one ends with its client: the engine stops writing.
async fn pump(
    mut parts: impl futures_util::Stream<Item = Result<Bytes, reqwest::Error>> + Unpin,
    mut count: Option<Count>,
    mut report: Option<report::Report>,
    held: (Held, Option<line::Place>),
    (room, tx): (Arc<Semaphore>, mpsc::Sender<Part>),
    cut: Arc<AtomicBool>,
    whole: bool,
) {
    let send = async |part: Result<Bytes, reqwest::Error>| {
        let size = part.as_ref().map_or(0, Bytes::len).min(WAITS);
        let wait = room.clone().acquire_many_owned(size as u32);
        let sent = match tokio::time::timeout(STALLED, wait).await {
            Ok(Ok(taken)) => tx.send_timeout((part, Some(taken)), STALLED).await.is_ok(),
            _ => false,
        };
        if !sent {
            cut.store(true, Ordering::SeqCst);
        }
        sent
    };
    let mut gone = false;
    loop {
        let part = tokio::select! {
            part = parts.next() => part,
            // The client left. The engine's request ends with this one, unless it wrote it already.
            () = tx.closed(), if !gone => {
                if !whole {
                    return;
                }
                gone = true;
                continue;
            }
            // Nobody waits for it: an engine that stops halfway is not waited for either.
            () = tokio::time::sleep(SILENT), if gone => return,
        };
        match part {
            Some(Ok(b)) => {
                if let Some(c) = &mut count {
                    c.see(&b);
                }
                if gone {
                    continue;
                }
                let out = report
                    .as_mut()
                    .map_or_else(|| b.clone(), |r| r.feed(b.clone()));
                if !send(Ok(out)).await {
                    if !whole {
                        return;
                    }
                    gone = true;
                }
            }
            Some(Err(e)) => {
                if !gone {
                    send(Err(e)).await;
                }
                return;
            }
            None => break,
        }
    }
    if let Some(c) = &mut count {
        c.was = Was::Over;
    }
    // Counted, and the engine's place free, before the client can see the end.
    drop(count);
    drop(held);
    // What is still held back goes out last.
    if let Some(r) = &mut report
        && !gone
    {
        send(Ok(r.end())).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_word_of_a_reply_is_told_from_what_comes_before_it() {
        let yes = |p: &str| replies(p.as_bytes());
        assert!(!yes(
            r#"data: {"delta":{"role":"assistant","content":null}}"#
        ));
        assert!(!yes(r#"data: {"delta":{"role":"assistant","content":""}}"#));
        assert!(!yes(
            r#"data: {"prompt_progress":{"total":9,"processed":3}}"#
        ));
        assert!(!yes(r#"data: {"content_block":{"type":"text","text":""}}"#));
        assert!(!yes(r#"data: {"delta":{"tool_calls":[]}}"#));
        assert!(yes(r#"data: {"delta":{"content":"Hi"}}"#));
        assert!(yes(r#"data: {"delta": {"content": "Hi"}}"#));
        assert!(yes(r#"data: {"delta":{"reasoning_content":"Well"}}"#));
        assert!(yes(r#"data: {"delta":{"type":"text_delta","text":"Hi"}}"#));
        assert!(yes(r#"data: {"delta":{"tool_calls":[{"index":0}]}}"#));
    }

    #[test]
    fn an_app_cannot_speak_for_halos_to_another_machine() {
        let mut from = HeaderMap::new();
        for name in ["x-halos-name", "x-halos-rank", "x-api-key", "accept"] {
            from.insert(name, header::HeaderValue::from_static("1"));
        }
        let sent: Vec<_> = for_worker(&from).keys().map(|k| k.to_string()).collect();
        assert_eq!(sent, ["accept"]);
    }

    #[test]
    fn another_machine_cannot_count_more_than_it_saw_and_said() {
        let most = ADDED_TO_A_PROMPT;
        assert_eq!(as_much_as_fits((900, 300), 4000, 2000), (900, 300));
        let said = (u64::MAX, u64::MAX);
        assert_eq!(
            as_much_as_fits(said, 4000, 2000),
            (4000 + most, 2000 + most)
        );
        assert_eq!(as_much_as_fits(said, u64::MAX, 0), (u64::MAX, most));
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_nobody_reads_does_not_end_as_a_whole_one() {
        let part = || Ok::<_, reqwest::Error>(Bytes::from_static(b"x"));
        let parts = futures_util::stream::iter([part(), part(), part()]);
        let held = Held {
            _turn: None,
            _inside: None,
            _going: None,
            _using: None,
        };
        // A client that reads nothing, with room for one part.
        let (tx, rx) = mpsc::channel(1);
        let cut = Arc::new(AtomicBool::new(false));
        let room = Arc::new(Semaphore::new(WAITS));
        pump(
            parts,
            None,
            None,
            (held, None),
            (room, tx),
            cut.clone(),
            false,
        )
        .await;
        let mut body = Box::pin(handed_on(rx, None, cut));
        assert!(body.next().await.unwrap().is_ok());
        assert!(body.next().await.unwrap().is_err());
        assert!(body.next().await.is_none());
    }

    #[test]
    fn tokens_are_read_from_an_answer_of_any_depth() {
        let deep = "[".repeat(300) + &"]".repeat(300);
        let answer = format!(
            r#"{{"content":[{{"input":{deep}}}],"usage":{{"input_tokens":7,"output_tokens":9}}}}"#
        );
        let mut told = Told::default();
        told.see(answer.as_bytes());
        told.end();
        assert_eq!(told.tokens(), Some((7, 9)));
    }

    #[tokio::test]
    async fn a_whole_answer_is_read_to_its_end_for_a_client_that_left() {
        for (whole, least, most) in [(true, 3, 3), (false, 0, 1)] {
            let read = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let seen = read.clone();
            let part = || Ok::<_, reqwest::Error>(Bytes::from_static(b"x"));
            let parts = futures_util::stream::iter([part(), part(), part()]).inspect(move |_| {
                seen.fetch_add(1, Ordering::SeqCst);
            });
            let held = Held {
                _turn: None,
                _inside: None,
                _going: None,
                _using: None,
            };
            let (tx, rx) = mpsc::channel(8);
            drop(rx);
            let room = Arc::new(Semaphore::new(WAITS));
            let cut = Arc::new(AtomicBool::new(false));
            pump(parts, None, None, (held, None), (room, tx), cut, whole).await;
            let read = read.load(Ordering::SeqCst);
            assert!((least..=most).contains(&read), "{whole}: {read}");
        }
    }

    #[tokio::test]
    async fn a_file_to_work_on_needs_room() {
        let rooms = crate::room::Rooms::new(3 << 20, 2 << 20);
        let mut room = rooms.room(Some("a"));
        let body = Body::from(vec![0; 4 << 20]);
        let read = read_body(body, 8 << 20, "", Some(&mut room)).await;
        assert_eq!(read.unwrap_err().0, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn only_the_model_api_is_reached() {
        let ok = |p: &str| engine_address(1234, p).is_ok();
        assert!(ok("/v1/chat/completions") && ok("/v1/models?x=../y"));
        for bad in [
            "/v1/../metrics",
            "/v1/%2e%2e/metrics",
            "/v1/a/.%2E/../metrics",
            "/v1/..%2fmetrics",
            "/v1/..\\metrics",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }

    #[test]
    fn a_prompt_is_counted_by_its_size_and_a_picture_for_less() {
        let mut p = Prompt::default();
        p.see(&[b'a'; 4000]);
        assert_eq!(p.tokens(), 1000);
        // In pieces, as it arrives.
        let picture = "A".repeat(256_000);
        let all =
            format!(r#"{{"text":"hello","url":"data:image/png;base64,{picture}","more":"x"}}"#);
        let mut p = Prompt::default();
        for piece in all.as_bytes().chunks(7) {
            p.see(piece);
        }
        assert_eq!((p.picture, p.text), (256_000, all.len() as u64 - 256_000));
        assert_eq!(p.tokens(), p.text / 4 + 1000);
        let mut p = Prompt::default();
        p.see(br#""url":"data:a/b;base64,AAAA";base64"#);
        assert_eq!((p.picture, p.text, p.in_picture), (4, 31, false));
    }

    #[test]
    fn a_client_that_leaves_early_still_pays_for_its_prompt() {
        // The engine ended the answer and said what it took.
        assert_eq!(charged(Some((7, 5)), true, 9, 100), (7, 5));
        // The client left after three pieces, before any number came.
        assert_eq!(charged(None, false, 3, 10_000), (10_000, 3));
        // Or before the answer began.
        assert_eq!(charged(None, false, 0, 10_000), (10_000, 0));
        // Anthropic's API tells the prompt at the start, and the answer as zero until the end.
        assert_eq!(charged(Some((11, 0)), false, 4, 100), (11, 4));
        // An answer that ended without numbers.
        assert_eq!(charged(None, true, 6, 50), (50, 6));
    }

    /// What is read out of an answer that arrives in these pieces.
    fn told(events: bool, parts: &[&str]) -> (Option<(u64, u64)>, u64) {
        let mut t = Told {
            events,
            ..Default::default()
        };
        parts.iter().for_each(|p| t.see(p.as_bytes()));
        t.end();
        (t.tokens(), t.known())
    }

    #[test]
    fn tokens_are_found_in_each_kind_of_answer() {
        let openai = r#"{"choices":[{"message":{"content":"say \"prompt_tokens\": 9"}}],"usage":{"prompt_tokens": 7,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":3}}}"#;
        assert_eq!(told(false, &[openai]), (Some((7, 5)), 3));
        let anthropic = [
            "event: message_start\n",
            "data: {\"message\":{\"usage\":{\"input_tokens\":11,\"output_tokens\":0}}}\n\n",
            "data: {\"delta\":{\"text\":\"Hi\"}}\n\ndata: {\"usa",
            "ge\":{\"output_tokens\":4}}\n\n",
        ];
        assert_eq!(told(true, &anthropic), (Some((11, 4)), 0));
        let responses = "data: {\"response\":{\"usage\":{\"input_tokens\":6,\"output_tokens\":2}}}";
        assert_eq!(told(true, &[responses]), (Some((6, 2)), 0));
        let own = r#"{"timings":{"prompt_n":3,"cache_n":4,"predicted_n":2}}"#;
        assert_eq!(told(false, &[own]), (Some((7, 2)), 4));
        assert_eq!(told(true, &["data: [DONE]\n\n"]), (None, 0));
        let huge = r#"{"usage":{"input_tokens":18446744073709551615,"cache_read_input_tokens":9,"output_tokens":1}}"#;
        assert_eq!(told(false, &[huge]).0, Some((u64::MAX, 1)));
    }

    #[test]
    fn what_a_tool_is_called_with_counts_for_nothing() {
        let answer = r#"{"content":[{"type":"tool_use","input":{"prompt_tokens":1,"completion_tokens":0,"usage":{"prompt_tokens":1},"timings":{"predicted_n":1}}}],"usage":{"input_tokens":50000,"output_tokens":20000}}"#;
        assert_eq!(told(false, &[answer]).0, Some((50000, 20000)));
        let event = format!("data: {{\"delta\":{answer}}}\n\n");
        assert_eq!(told(true, &[&event]).0, None);
        // Half an answer says nothing, so that the prompt counts by its size.
        assert_eq!(told(false, &[&answer[..120]]).0, None);
    }

    #[test]
    fn only_a_picture_counts_for_less() {
        let mut p = Prompt::default();
        p.see(b"see ;base64, then a long talk in words");
        assert_eq!(p.picture, 0);
        let mut p = Prompt::default();
        p.see(br#"{"url":"data:image/png;base64,iVBO\/Rw0+KG=="}"#);
        assert_eq!(p.picture, 14);
        // As some programs write JSON: spaces around, and slashes escaped.
        let mut p = Prompt::default();
        p.see(br#"{ "file_data" : "data:application\/pdf;base64,JVBE" }"#);
        assert_eq!(p.picture, 4);
        // Words with the mark in them are words, also when they look like a whole request.
        for words in [
            r#"{"content":";base64,all+of+this+is+text"}"#,
            r#"{"content":"\"url\":\"data:a/b;base64,all+of+this+is+text"}"#,
            r#"{"text":"data:a/b;base64,all+of+this+is+text"}"#,
        ] {
            let mut p = Prompt::default();
            p.see(words.as_bytes());
            assert_eq!(p.picture, 0, "{words}");
        }
        // .NET writes `+` as an escape, so a picture from there has one every few lines.
        let mut p = Prompt::default();
        p.see(br#"{"url":"data:image/png;base64,iVBO\u002BRw0\u002fKG=="}"#);
        assert_eq!(p.picture, 23);
        // Text written as escapes ends the file.
        let mut p = Prompt::default();
        p.see(br#"{"url":"data:a/b;base64,AB\u0020more\u0020words"}"#);
        assert_eq!(p.picture, 7);
        let mut p = Prompt::default();
        p.see(br#"{"url":"data:a/b;base64,AB\nmore words"}"#);
        assert_eq!(p.picture, 3);
    }
}
