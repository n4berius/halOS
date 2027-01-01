//! Reading text aloud and writing down recordings. audio.cpp does both, in the same container as
//! the sounds (see `audio`), and apps ask as they ask OpenAI: POST /v1/audio/speech and
//! POST /v1/audio/transcriptions with one of these models.

use std::process::Stdio;

use axum::Json;
use axum::body::Bytes;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::audio;
use halos::engine::{Model, SPEECH, TRANSCRIPTION};
use serde_json::{Map, Value, json};
use tokio::io::AsyncWriteExt;

use crate::app::{Answer, App, Fail, refuse};
use crate::artifacts::Kind;
use crate::audio::{PATIENCE, in_their_form, keep, ready_for, unanswered};
use crate::auth::{Caller, Role};
use crate::made::{self, End, Timer};
use crate::usage::{Named, Sum, Turn};
use crate::{Shared, engines};

/// Where apps send a recording.
pub const PATH: &str = "/v1/audio/transcriptions";
/// The largest recording, with the rest of its form.
pub const LARGEST: usize = 200 << 20;
/// The most letters one request reads aloud.
const LONGEST_TEXT: usize = 20_000;

/// The maker of the voices, whose terms are accepted before the download.
pub const VOICES: &str = "Supertone/supertonic-3";
pub const VOICES_REVISION: &str = "3cadd1ee6394adea1bd021217a0e650ede09a323";

/// Supertonic's own voices, and the names that apps made for OpenAI send, each with one of them.
const VOICE_NAMES: [&str; 10] = ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"];
const OPENAI_VOICES: [(&str, &str); 13] = [
    ("alloy", "F1"),
    ("ash", "M4"),
    ("ballad", "M5"),
    ("cedar", "M2"),
    ("coral", "F4"),
    ("echo", "M1"),
    ("fable", "M2"),
    ("marin", "F1"),
    ("nova", "F2"),
    ("onyx", "M3"),
    ("sage", "F5"),
    ("shimmer", "F3"),
    ("verse", "M1"),
];
/// The speed the voices are made for, which apps call 1.
const NORMAL_SPEED: f64 = 1.05;

pub fn reads_aloud(m: &Model) -> bool {
    m.tags.iter().any(|t| t == SPEECH)
}

pub fn transcribes(m: &Model) -> bool {
    m.tags.iter().any(|t| t == TRANSCRIPTION)
}

/// What the speech can come as. The first is what OpenAI's API gives when a request doesn't say.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Mp3,
    Wav,
    Opus,
    Aac,
    Flac,
    Pcm,
}

impl Format {
    fn named(name: &str) -> Option<Format> {
        Some(match name {
            "mp3" => Format::Mp3,
            "wav" => Format::Wav,
            "opus" => Format::Opus,
            "aac" => Format::Aac,
            "flac" => Format::Flac,
            "pcm" => Format::Pcm,
            _ => return None,
        })
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Format::Mp3 => "audio/mpeg",
            Format::Wav => "audio/wav",
            Format::Opus => "audio/ogg",
            Format::Aac => "audio/aac",
            Format::Flac => "audio/flac",
            Format::Pcm => "audio/pcm",
        }
    }

    /// How ffmpeg writes it.
    pub fn ending(self) -> &'static str {
        match self {
            Format::Mp3 => "mp3",
            Format::Wav => "wav",
            Format::Opus => "ogg",
            Format::Aac => "aac",
            Format::Flac => "flac",
            Format::Pcm => "pcm",
        }
    }

    /// How ffmpeg writes it.
    fn written(self) -> &'static str {
        match self {
            Format::Mp3 => "-c:a libmp3lame -b:a 128k -f mp3",
            Format::Wav => "-c:a pcm_s16le -f wav",
            Format::Opus => "-c:a libopus -b:a 64k -f ogg",
            Format::Aac => "-c:a aac -b:a 128k -f adts",
            Format::Flac => "-c:a flac -f flac",
            Format::Pcm => "-ac 1 -ar 24000 -c:a pcm_s16le -f s16le",
        }
    }
}

/// What goes on to audio.cpp for text to read aloud, and what the answer is turned into. Only what
/// halOS knows goes on.
pub fn checked(m: &Model, request: &Map<String, Value>) -> Result<(Value, Format), String> {
    let input = request.get("input").and_then(Value::as_str).map(str::trim);
    let input = match input {
        Some(t) if !t.is_empty() && t.chars().count() <= LONGEST_TEXT => t,
        _ => {
            return Err(format!(
                "Put the text to read in \"input\", at most {LONGEST_TEXT} letters."
            ));
        }
    };
    if request.contains_key("stream_format") || request.get("stream").is_some_and(|s| s != false) {
        return Err("Speech comes in one piece. Leave \"stream\" out.".into());
    }
    let format = match request.get("response_format") {
        None | Some(Value::Null) => Format::Mp3,
        Some(f) => f
            .as_str()
            .and_then(Format::named)
            .ok_or("\"response_format\" is mp3, wav, opus, aac, flac or pcm.")?,
    };
    let voice = match request.get("voice") {
        None | Some(Value::Null) => "F1",
        Some(v) => {
            let name = v.as_str().unwrap_or_default();
            let own = VOICE_NAMES.iter().find(|n| n.eq_ignore_ascii_case(name));
            let theirs = OPENAI_VOICES.iter().find(|n| n.0 == name).map(|n| &n.1);
            own.or(theirs).ok_or("\"voice\" is F1 to F5 or M1 to M5.")?
        }
    };
    let mut options = json!({ "voice_id": voice });
    if let Some(speed) = request.get("speed").filter(|s| !s.is_null()) {
        let speed = speed.as_f64().filter(|s| (0.25..=4.0).contains(s));
        let speed = speed.ok_or("\"speed\" is a number from 0.25 to 4.")?;
        options["speed"] = json!(speed * NORMAL_SPEED);
    }
    let mut out = json!({ "model": m.id, "input": input, "response_format": "wav" });
    if let Some(language) = language(request.get("language").and_then(Value::as_str))? {
        out["language"] = json!(language);
        options["language"] = json!(language);
    }
    out["options"] = options;
    Ok((out, format))
}

/// A language as two or three letters, such as "de".
fn language(given: Option<&str>) -> Result<Option<String>, String> {
    let Some(l) = given.filter(|l| !l.is_empty()) else {
        return Ok(None);
    };
    if !(2..=3).contains(&l.len()) || !l.bytes().all(|b| b.is_ascii_lowercase()) {
        return Err("\"language\" is two letters, such as \"de\".".into());
    }
    Ok(Some(l.to_owned()))
}

/// The longest text for a package the engine runs. VoxCPM2 takes 511 of its own tokens.
const PACKAGE_TEXT: usize = 2000;

/// The same for a voice package the engine runs, which has its own voices and words. halOS's page
/// gets WAV, which needs no other program.
pub fn checked_package(m: &Model, request: &Map<String, Value>) -> Result<(Value, Format), String> {
    let text = |key: &str| {
        let t = request.get(key).and_then(Value::as_str).map(str::trim);
        t.filter(|t| !t.is_empty())
    };
    let input = text("input").filter(|t| t.chars().count() <= PACKAGE_TEXT);
    let input = input.ok_or_else(|| {
        format!("Put the text to read in \"input\", at most {PACKAGE_TEXT} letters.")
    })?;
    if request.contains_key("stream_format") || request.get("stream").is_some_and(|s| s != false) {
        return Err("Speech comes in one piece. Leave \"stream\" out.".into());
    }
    if !matches!(text("response_format"), None | Some("wav")) {
        return Err("This model gives WAV. Leave \"response_format\" out.".into());
    }
    let voice = text("voice").unwrap_or("default");
    let mut out =
        json!({ "model": m.id, "input": input, "voice": voice, "response_format": "wav" });
    if let Some(manner) = text("instructions") {
        out["instructions"] = json!(manner);
    }
    for key in ["seed", "speed"] {
        if let Some(n) = request.get(key).filter(|n| n.is_number()) {
            out[key] = n.clone();
        }
    }
    Ok((out, Format::Wav))
}

// ---- Changing what sound a file holds -------------------------------------------------------------

/// What ffmpeg reads. Nothing that names other files or addresses, such as a playlist.
const READS: &str = "wav,mp3,mov,matroska,ogg,flac,aac,aiff,caf,amr";
/// The longest recording, in seconds.
const LONGEST_SOUND: u32 = 3 * 3600;

/// Runs audio.cpp's own ffmpeg on a file, inside its container, which halOS has to have started.
async fn converted(app: &App, sound: Bytes, how: String) -> anyhow::Result<Vec<u8>> {
    let script = format!(
        "set -e; d=$(mktemp -d); trap 'rm -rf \"$d\"' EXIT; cat >\"$d/in\"; \
         ffmpeg -nostdin -v error -protocol_whitelist file,pipe -format_whitelist {READS} \
         -i \"$d/in\" -map 0:a:0 -t {LONGEST_SOUND} {how} \"$d/out\"; cat \"$d/out\""
    );
    let mut c = tokio::process::Command::from(engines::podman(app));
    c.args(["exec", "-i", audio::CONTAINER, "sh", "-c", &script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = c.spawn()?;
    let mut stdin = child.stdin.take().expect("piped");
    // Fed while the answer is read: neither side waits for the other with full pipes.
    let feed = async move {
        let _ = stdin.write_all(&sound).await;
    };
    let (_, out) = tokio::time::timeout(PATIENCE, async {
        tokio::join!(feed, child.wait_with_output())
    })
    .await?;
    let out = out?;
    anyhow::ensure!(
        out.status.success() && !out.stdout.is_empty(),
        "ffmpeg: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(out.stdout)
}

/// The speech audio.cpp made, in the format that was asked for.
pub(crate) async fn in_format(app: &App, wav: Bytes, format: Format) -> Answer<Bytes> {
    if format == Format::Wav {
        return Ok(wav);
    }
    converted(app, wav, format.written().to_owned())
        .await
        .map(Bytes::from)
        .map_err(|e| {
            eprintln!("halosd: speech: {e:#}");
            Fail(
                StatusCode::BAD_GATEWAY,
                "The speech couldn't be turned into that format.".into(),
            )
        })
}

// ---- Writing down a recording ---------------------------------------------------------------------

/// How the words come back.
#[derive(Clone, Copy, PartialEq, Debug)]
enum As {
    Json,
    Text,
    Verbose,
}

/// A request to write down a recording.
pub struct Recording {
    sound: Bytes,
    language: Option<String>,
    form: As,
    /// The file's name, for Artifacts.
    name: String,
}

struct Field {
    name: String,
    file: String,
    value: Bytes,
}

/// The fields of a form. `None`: it isn't one that can be read.
async fn fields(content_type: &str, body: Bytes) -> Option<Vec<Field>> {
    let boundary = multer::parse_boundary(content_type).ok()?;
    let once = futures_util::stream::once(async move { Ok::<_, std::convert::Infallible>(body) });
    let mut form = multer::Multipart::new(once, boundary);
    let mut all = Vec::new();
    while let Some(field) = form.next_field().await.ok()? {
        all.push(Field {
            name: field.name()?.to_owned(),
            file: field.file_name().unwrap_or_default().to_owned(),
            value: field.bytes().await.ok()?,
        });
        if all.len() > 20 {
            return None;
        }
    }
    Some(all)
}

fn recording(fields: &[Field]) -> Result<Recording, String> {
    let get = |name: &str| fields.iter().find(|f| f.name == name);
    let text = |name: &str| get(name).and_then(|f| std::str::from_utf8(&f.value).ok());
    let file = get("file")
        .filter(|f| !f.value.is_empty())
        .ok_or("Send the recording as \"file\".")?;
    let form = match text("response_format") {
        None | Some("json") => As::Json,
        Some("text") => As::Text,
        Some("verbose_json") => As::Verbose,
        Some(_) => return Err("\"response_format\" is json, text or verbose_json.".into()),
    };
    if text("stream").is_some_and(|s| s != "false") {
        return Err("The words come in one piece. Leave \"stream\" out.".into());
    }
    Ok(Recording {
        sound: file.value.clone(),
        language: language(text("language"))?,
        form,
        name: file.file.clone(),
    })
}

/// The model a form names.
pub async fn named(content_type: &str, body: Bytes) -> Option<String> {
    let fields = fields(content_type, body).await?;
    let name = fields.iter().find(|f| f.name == "model")?;
    String::from_utf8(name.value.to_vec()).ok()
}

/// The transcription model a form is for, if it is for one.
pub async fn wanted(content_type: &str, body: Bytes) -> Option<(Model, Result<Recording, String>)> {
    let fields = fields(content_type, body).await?;
    let name = fields.iter().find(|f| f.name == "model")?;
    let name = std::str::from_utf8(&name.value).ok()?;
    let m = audio::engine().model(name).ok()?.clone();
    let asked = if transcribes(&m) {
        recording(&fields)
    } else {
        Err(format!("{} doesn't write down recordings.", m.name))
    };
    Some((m, asked))
}

/// audio.cpp's own form, with only what halOS knows in it.
fn form(model: &str, language: Option<&str>, wav: &[u8]) -> (String, Vec<u8>) {
    let edge = format!(
        "halos-{}",
        halos::system::random_hex(16).unwrap_or_default()
    );
    let mut body = Vec::with_capacity(wav.len() + 600);
    let mut part = |name: &str, extra: &str, value: &[u8]| {
        let head =
            format!("--{edge}\r\nContent-Disposition: form-data; name=\"{name}\"{extra}\r\n\r\n");
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(value);
        body.extend_from_slice(b"\r\n");
    };
    part("model", "", model.as_bytes());
    if let Some(l) = language {
        part("language", "", l.as_bytes());
    }
    part(
        "file",
        "; filename=\"recording.wav\"\r\nContent-Type: audio/wav",
        wav,
    );
    body.extend_from_slice(format!("--{edge}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={edge}"), body)
}

/// The page's form for a package the engine runs, which knows its model by another name.
pub(crate) async fn renamed(
    content_type: &str,
    body: Bytes,
    model: &str,
) -> Option<(String, Vec<u8>)> {
    let r = recording(&fields(content_type, body).await?).ok()?;
    Some(form(model, r.language.as_deref(), &r.sound))
}

/// The words, and how long the recording is in seconds.
async fn written_down(
    app: &Shared,
    m: &Model,
    r: &Recording,
    admin: bool,
    timer: &mut Timer,
) -> Answer<(String, f64)> {
    let _turn = app.audio.turn.lock().await;
    timer.begin();
    let port = ready_for(app, m, admin).await?;
    let wav = converted(
        app,
        r.sound.clone(),
        "-ac 1 -ar 16000 -c:a pcm_s16le -f wav".into(),
    )
    .await
    .map_err(|e| {
        eprintln!("halosd: speech: {e:#}");
        Fail(
            StatusCode::BAD_REQUEST,
            "That file couldn't be read. Send sound or video, such as WAV, MP3, M4A, OGG, \
                 FLAC, WebM or MP4."
                .into(),
        )
    })?;
    // What ffmpeg wrote: a header, then two bytes 16000 times a second.
    let seconds = wav.len().saturating_sub(78) as f64 / 32_000.0;
    timer.detail(format!("{} seconds of recording", seconds.round()));
    let (kind, body) = form(&m.id, r.language.as_deref(), &wav);
    drop(wav);
    let failed = unanswered("writing it down");
    let answer = app
        .http
        .post(format!("http://127.0.0.1:{port}{PATH}"))
        .header(header::CONTENT_TYPE, kind)
        .timeout(PATIENCE)
        .body(body)
        .send()
        .await
        .map_err(&failed)?;
    let status = answer.status();
    let body = answer.bytes().await.map_err(&failed)?;
    let said: Value = serde_json::from_slice(&body).unwrap_or_default();
    match said["text"].as_str() {
        Some(text) if status.is_success() => Ok((text.trim().to_owned(), seconds)),
        _ => {
            let message = said["error"]["message"]
                .as_str()
                .unwrap_or("it didn't say why");
            eprintln!("halosd: speech: {status}: {message}");
            refuse(
                StatusCode::BAD_GATEWAY,
                format!("The recording couldn't be written down: {message}"),
            )
        }
    }
}

/// Writes it down and counts that it was.
async fn counted(
    app: Shared,
    who: Caller,
    m: Model,
    r: Recording,
    reference: String,
    live: bool,
) -> Answer<(String, f64)> {
    let admin = who.role == Role::Admin;
    let mut timer = Timer::new(&app, &who, made::Kind::Transcript, &m.name, String::new());
    let out = written_down(&app, &m, &r, admin, &mut timer).await;
    let end = match &out {
        Ok(_) => End::Made(1),
        Err(_) => End::Failed,
    };
    let took = timer.end(end);
    let out = out?;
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
    // Kept when somebody asked on halOS's page, not an app with a key.
    if who.key.is_none() && !live && !out.0.is_empty() {
        let text = Bytes::from(out.0.clone() + "\n");
        let title = if r.name.is_empty() {
            "Recording".to_owned()
        } else {
            r.name.clone()
        };
        keep(
            &app,
            who.name,
            Kind::Document,
            title,
            &m,
            "md",
            reference,
            text,
            took,
        )
        .await?;
    }
    Ok(out)
}

/// Answers a recording. `patient`: halOS's own page asks. A long one takes longer than a browser
/// waits for an answer to begin, so it begins at once, and holds the words or the reason there are
/// none.
#[allow(clippy::too_many_arguments)]
pub async fn answer(
    app: Shared,
    who: Caller,
    m: Model,
    asked: Result<Recording, String>,
    patient: bool,
    reference: String,
    // Said in a live conversation: it isn't kept on its own.
    live: bool,
    // The caller's turn, and what was sent, which takes room until it is written down.
    held: (Turn, Bytes),
) -> Response {
    let r = match asked {
        Ok(r) => r,
        Err(why) => {
            let f = Fail(StatusCode::BAD_REQUEST, why);
            return (f.0, Json(in_their_form(&f))).into_response();
        }
    };
    let (form, language) = (r.form, r.language.clone());
    let work = counted(app, who, m, r, reference, live);
    // The caller's place is taken for as long as the work goes on, also when the answer is on
    // its way before the work is done.
    let made = async move {
        let _held = held;
        work.await
    };
    let guard = [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))];
    let shaped = move |out: Answer<(String, f64)>| -> (StatusCode, &'static str, String) {
        let json = "application/json";
        match out {
            Err(f) => (f.0, json, in_their_form(&f).to_string()),
            Ok((text, seconds)) => match form {
                As::Text => (StatusCode::OK, "text/plain; charset=utf-8", text + "\n"),
                As::Json => (StatusCode::OK, json, json!({ "text": text }).to_string()),
                As::Verbose => {
                    let mut all = json!({ "task": "transcribe", "duration": seconds,
                                          "text": text, "segments": [] });
                    if let Some(l) = &language {
                        all["language"] = json!(l);
                    }
                    (StatusCode::OK, json, all.to_string())
                }
            },
        }
    };
    if !patient {
        let (status, kind, body) = shaped(made.await);
        return (status, guard, [(header::CONTENT_TYPE, kind)], body).into_response();
    }
    let body = crate::audio::later(async move { Bytes::from(shaped(made.await).2) });
    (guard, [("x-accel-buffering", "no")], body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn speech_takes_openais_words_and_passes_on_only_halos_own() {
        let m = audio::engine().model("supertonic-3").unwrap().clone();
        let (out, format) = checked(
            &m,
            &of(json!({ "input": " Hello ", "voice": "nova", "speed": 2,
                        "voice_ref": "/etc/passwd", "instructions": "whisper" })),
        )
        .unwrap();
        assert_eq!(format, Format::Mp3);
        assert_eq!(
            out,
            json!({ "model": "supertonic-3", "input": "Hello", "response_format": "wav",
                    "options": { "voice_id": "F2", "speed": 2.1 } })
        );
        let (out, format) = checked(
            &m,
            &of(json!({ "input": "Hallo", "voice": "m3", "language": "de",
                        "response_format": "wav" })),
        )
        .unwrap();
        assert_eq!(format, Format::Wav);
        assert_eq!(
            out["options"],
            json!({ "voice_id": "M3", "language": "de" })
        );
        for bad in [
            json!({ "input": "" }),
            json!({ "input": "a", "voice": "someone" }),
            json!({ "input": "a", "speed": 9 }),
            json!({ "input": "a", "stream": true }),
            json!({ "input": "a", "response_format": "exe" }),
            json!({ "input": "a", "language": "../.." }),
        ] {
            assert!(checked(&m, &of(bad.clone())).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_form_for_another_model_is_left_alone() {
        let ask = |model: &str| {
            let (kind, body) = form(model, Some("de"), b"RIFFsound");
            async move { wanted(&kind, Bytes::from(body)).await }
        };
        let (m, r) = ask("parakeet-tdt-0.6b-v3").await.unwrap();
        assert_eq!(m.id, "parakeet-tdt-0.6b-v3");
        let r = r.unwrap();
        assert_eq!(&r.sound[..], b"RIFFsound");
        assert_eq!((r.language.as_deref(), r.form), (Some("de"), As::Json));
        assert!(ask("whisper-1").await.is_none());
        assert!(ask("supertonic-3").await.unwrap().1.is_err());
        let (kind, body) = form("loom-x", Some("de"), b"RIFFsound");
        let (kind, body) = renamed(&kind, Bytes::from(body), "wenis/x").await.unwrap();
        let sent = fields(&kind, Bytes::from(body)).await.unwrap();
        let value = |n: &str| sent.iter().find(|f| f.name == n).unwrap().value.clone();
        assert_eq!(&value("model")[..], b"wenis/x");
        assert_eq!(&value("language")[..], b"de");
        assert_eq!(&value("file")[..], b"RIFFsound");
    }
}
