//! Voices a person copied from a recording, for a voice package that can do that. halOS keeps the
//! recording, in the encrypted area, and only its owner can see, hear or use it: not other people,
//! and not an admin.
//!
//! The engine is never given a voice to keep. For each piece of speech halOS lends it the
//! recording under a name nobody can guess, and takes it back afterwards (see `audio`). The
//! engine's own addresses for voices aren't part of halOS's model API (see `api::gateway`).
//!
//! The web page uses /api/voices with the sign-in. An app with a person's own key asks for speech
//! with `"voice"` set to the name of one of that person's voices.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use halos::model::free_bytes;
use halos::system::{ADMIN, random_hex, write_file};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::{Caller, Someone};
use crate::chats::{folder_name, is_id};
use crate::{Body, Shared};

/// The package that can copy a voice.
pub const CLONES: &str = "loom-wenis-voxcpm2";
/// For each person.
const MOST: usize = 10;
/// The page sends one channel, 16,000 a second, which is what the package learns a voice from.
const RATE: usize = 16_000;
const SHORTEST_S: usize = 2;
/// The most the package takes: 30.72 seconds.
const LONGEST_SAMPLES: usize = 491_520;
const LONGEST_NAME: usize = 40;
const LONGEST_WORDS: usize = 600;
/// A recording as base64, with the rest of the request.
pub const LARGEST: usize = 3 << 20;
/// What stays free on the drive with the settings.
const SPARE: u64 = 1 << 30;

/// One change at a time, so that a list never misses a voice.
#[derive(Default)]
pub struct Voices(Mutex<()>);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub seconds: u64,
    pub added: u64,
    /// What the recording says, if its owner typed it.
    #[serde(default)]
    pub words: String,
}

/// A voice to speak with: the recording and what it says.
pub struct Voice {
    pub wav: Bytes,
    pub words: String,
}

/// Where the voices of everybody who had this name are.
fn folders(app: &App, user: &str) -> PathBuf {
    app.env.secure.join("voices").join(folder_name(user))
}

/// Each account has a folder of its own, so that a new one never gets what an old one with its
/// name left, also when an older halOS removed that one.
fn folder(app: &App, user: &str) -> Answer<PathBuf> {
    if !app.env.open() {
        return refuse(StatusCode::LOCKED, "The settings are locked.");
    }
    let made = if user == ADMIN {
        0
    } else {
        match app.web(|w| w.users.get(user).map(|u| u.created))? {
            Some(made) => made,
            None => return refuse(StatusCode::UNAUTHORIZED, "That account is gone."),
        }
    };
    Ok(folders(app, user).join(made.to_string()))
}

/// A list that is there but can't be read is an error: a new one would leave the others out.
fn list(folder: &std::path::Path) -> anyhow::Result<Vec<Entry>> {
    match fs::read(folder.join("list.json")) {
        Ok(text) => Ok(serde_json::from_slice(&text)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

fn save_list(folder: &std::path::Path, all: &[Entry]) -> anyhow::Result<()> {
    write_file(&folder.join("list.json"), &serde_json::to_vec(all)?, 0o600)
}

fn recording_of(folder: &std::path::Path, id: &str) -> PathBuf {
    folder.join(format!("{id}.wav"))
}

/// The voice of this person that is meant by an id or a name.
pub fn find(app: &App, user: &str, meant: &str) -> Answer<Option<Voice>> {
    let folder = folder(app, user)?;
    let _one = lock(&app.voices.0);
    let all = list(&folder)?;
    let found = all
        .iter()
        .find(|v| v.id == meant)
        .or_else(|| all.iter().find(|v| same_name(&v.name, meant)));
    let Some(v) = found else {
        return Ok(None);
    };
    let wav = fs::read(recording_of(&folder, &v.id)).map_err(anyhow::Error::from)?;
    Ok(Some(Voice {
        wav: wav.into(),
        words: v.words.clone(),
    }))
}

/// Everything someone kept. Also when a name is given to someone new.
pub fn forget(app: &App, user: &str) {
    let _one = lock(&app.voices.0);
    let _ = fs::remove_dir_all(folders(app, user));
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The sound of a WAV file as halOS's page writes it: one channel, 16 bits, 16,000 a second.
/// Anything else in the file is left behind.
fn samples(wav: &[u8]) -> Option<&[u8]> {
    if wav.get(..4)? != b"RIFF" || wav.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut fits) = (12, false);
    loop {
        let kind = wav.get(at..at + 4)?;
        let size = u32::from_le_bytes(wav.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let part = wav.get(at + 8..at.checked_add(8)?.checked_add(size)?)?;
        match kind {
            b"fmt " => {
                // Plain samples, one channel.
                fits = part.get(..4)? == [1, 0, 1, 0]
                    && part.get(4..8)? == (RATE as u32).to_le_bytes()
                    && part.get(14..16)? == [16, 0];
            }
            b"data" => return (fits && part.len() % 2 == 0).then_some(part),
            _ => {}
        }
        at += 8 + size + size % 2;
    }
}

/// The same sound with nothing else in the file.
fn as_wav(samples: &[u8]) -> Vec<u8> {
    let size = samples.len() as u32;
    let rate = RATE as u32;
    let mut out = Vec::with_capacity(samples.len() + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(size + 36).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&[1, 0, 1, 0]);
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&[2, 0, 16, 0]);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(samples);
    out
}

/// What a person typed, on one line.
fn line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---- The web page -------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct New {
    name: String,
    #[serde(default)]
    words: String,
    /// The voice is their own, or its owner said they may copy it.
    #[serde(default)]
    allowed: bool,
    /// The recording as a WAV file, in base64.
    sound: String,
}

fn about(v: &Entry) -> Value {
    json!({ "id": v.id, "name": v.name, "seconds": v.seconds, "added": v.added,
            "words": !v.words.is_empty() })
}

/// A sign-in, not a worker's lead.
fn person(me: &Caller) -> Answer<&str> {
    if me.key.is_some() || me.name == "lead" {
        return refuse(StatusCode::FORBIDDEN, "Sign in to halOS for this.");
    }
    Ok(&me.name)
}

pub async fn all(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        let folder = folder(&app, person(&me)?)?;
        let _one = lock(&app.voices.0);
        let all: Vec<Value> = list(&folder)?.iter().map(about).collect();
        Ok(Json(json!({ "voices": all, "most": MOST })))
    })
    .await
}

pub async fn add(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(new): Body<New>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let bad = |why: &str| refuse(StatusCode::BAD_REQUEST, why);
        let user = person(&me)?;
        if !new.allowed {
            return bad(
                "Tick the box first: the voice is yours, or its owner said you may copy it.",
            );
        }
        let name = line(&new.name);
        if name.is_empty() || name.chars().count() > LONGEST_NAME {
            return bad("Give the voice a name of at most 40 letters.");
        }
        if same_name(&name, "default") {
            return bad("halOS uses that name itself. Choose another.");
        }
        let words = line(&new.words);
        if words.chars().count() > LONGEST_WORDS {
            return bad("What the recording says can be at most 600 letters.");
        }
        let sound = BASE64.decode(&new.sound).ok();
        let Some(samples) = sound.as_deref().and_then(samples) else {
            return bad("That recording can't be read.");
        };
        let count = samples.len() / 2;
        if count < SHORTEST_S * RATE {
            return bad("That recording is too short. Use at least 5 seconds of speech.");
        }
        if count > LONGEST_SAMPLES {
            return bad("That recording is too long. Use at most 30 seconds.");
        }
        let folder = folder(&app, user)?;
        let _one = lock(&app.voices.0);
        let mut all = list(&folder)?;
        if all.len() >= MOST {
            return bad("You have 10 voices, which is the most. Remove one first.");
        }
        if all.iter().any(|v| same_name(&v.name, &name)) {
            return bad("You already have a voice with that name.");
        }
        if free_bytes(&app.env.secure).is_ok_and(|free| free < SPARE) {
            return refuse(
                StatusCode::INSUFFICIENT_STORAGE,
                "The drive with the settings is nearly full.",
            );
        }
        let entry = Entry {
            id: random_hex(16)?,
            name,
            seconds: ((count + RATE / 2) / RATE) as u64,
            added: now(),
            words,
        };
        write_file(&recording_of(&folder, &entry.id), &as_wav(samples), 0o600)?;
        all.push(entry.clone());
        save_list(&folder, &all)?;
        Ok(Json(about(&entry)))
    })
    .await
}

fn gone<T>() -> Answer<T> {
    refuse(StatusCode::NOT_FOUND, "There is no such voice.")
}

pub async fn recording(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Answer<Response> {
    blocking(move || {
        let folder = folder(&app, person(&me)?)?;
        if !is_id(&id) {
            return gone();
        }
        match fs::read(recording_of(&folder, &id)) {
            Ok(wav) => Ok((
                [
                    (header::CONTENT_TYPE, "audio/wav"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                wav,
            )
                .into_response()),
            Err(_) => gone(),
        }
    })
    .await
}

pub async fn remove(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let folder = folder(&app, person(&me)?)?;
        let _one = lock(&app.voices.0);
        let mut all = list(&folder)?;
        let had = all.len();
        all.retain(|v| v.id != id);
        if all.len() == had || !is_id(&id) {
            return gone();
        }
        // The recording first: a list that names a file that is gone does less harm than a
        // recording that nothing names.
        match fs::remove_file(recording_of(&folder, &id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(anyhow::Error::from(e).into());
            }
            _ => {}
        }
        save_list(&folder, &all)?;
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_sound_of_a_recording_is_kept() {
        let wav = as_wav(&[1, 2, 3, 4]);
        assert_eq!(samples(&wav), Some(&[1u8, 2, 3, 4][..]));
        // Another part before the sound, as some programs write, is left out.
        let mut with = wav[..36].to_vec();
        with.extend_from_slice(b"LIST\x03\0\0\0abc\0");
        with.extend_from_slice(&wav[36..]);
        assert_eq!(samples(&with), Some(&[1u8, 2, 3, 4][..]));
        assert_eq!(as_wav(samples(&with).unwrap()), wav);
        for (at, byte) in [(0, b'X'), (20, 3), (22, 2), (24, 1), (34, 8), (40, 200)] {
            let mut bad = wav.clone();
            bad[at] = byte;
            assert!(samples(&bad).is_none(), "{at}");
        }
        assert!(samples(b"RIFF").is_none());
        assert!(samples(&wav[..30]).is_none());
    }
}
