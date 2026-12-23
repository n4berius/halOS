//! The chats people had in the browser, in the encrypted area. Each person sees only their own.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::Result;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use halos::system::{hex, write_file};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::Someone;
use crate::{Body, Shared};

/// For each person. The oldest one goes when there are more.
const KEEP: usize = 200;
/// A chat with its pictures. The settings share this disk.
pub const LARGEST: usize = 32 << 20;

/// One change at a time, so that a list never misses a chat.
#[derive(Default)]
pub struct Chats(Mutex<()>);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    id: String,
    title: String,
    updated: u64,
}

#[derive(Deserialize)]
pub struct Chat {
    title: String,
    messages: Vec<Value>,
}

/// Named after a hash: a user's name may hold dots.
fn folder(app: &App, user: &str) -> PathBuf {
    let name = hex(&Sha256::digest(user.as_bytes())[..16]);
    app.env.secure.join("chats").join(name)
}

/// The list, newest first.
fn list(app: &App, user: &str) -> Vec<Entry> {
    fs::read(folder(app, user).join("list.json"))
        .ok()
        .and_then(|t| serde_json::from_slice(&t).ok())
        .unwrap_or_default()
}

fn save_list(app: &App, user: &str, all: &[Entry]) -> Result<()> {
    let file = folder(app, user).join("list.json");
    write_file(&file, &serde_json::to_vec(all)?, 0o600)
}

fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn file(app: &App, user: &str, id: &str) -> Answer<PathBuf> {
    if !app.env.open() {
        return refuse(StatusCode::LOCKED, "The settings are locked.");
    }
    if !is_id(id) {
        return refuse(StatusCode::NOT_FOUND, "There is no such chat.");
    }
    Ok(folder(app, user).join(format!("{id}.json")))
}

/// Everything someone wrote. Also when a name is given to someone new.
pub fn forget(app: &App, user: &str) {
    let _one = lock(&app.chats.0);
    let _ = fs::remove_dir_all(folder(app, user));
}

pub async fn all(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(json!(list(&app, &me.name))))).await
}

pub async fn get(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    blocking(move || match fs::read(file(&app, &me.name, &id)?) {
        Ok(text) => Ok(Json(
            serde_json::from_slice(&text).map_err(anyhow::Error::from)?,
        )),
        Err(_) => refuse(StatusCode::NOT_FOUND, "There is no such chat."),
    })
    .await
}

pub async fn put(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
    Body(c): Body<Chat>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let path = file(&app, &me.name, &id)?;
        let _one = lock(&app.chats.0);
        let title: String = c.title.chars().take(80).collect();
        let text =
            serde_json::to_vec(&json!({ "messages": c.messages })).map_err(anyhow::Error::from)?;
        write_file(&path, &text, 0o600)?;
        let mut all = list(&app, &me.name);
        all.retain(|e| e.id != id);
        all.insert(
            0,
            Entry {
                id,
                title,
                updated: now(),
            },
        );
        for old in all.drain(KEEP.min(all.len())..) {
            let _ = fs::remove_file(folder(&app, &me.name).join(format!("{}.json", old.id)));
        }
        save_list(&app, &me.name, &all)?;
        Ok(Json(json!({})))
    })
    .await
}

pub async fn remove(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let path = file(&app, &me.name, &id)?;
        let _one = lock(&app.chats.0);
        let mut all = list(&app, &me.name);
        all.retain(|e| e.id != id);
        save_list(&app, &me.name, &all)?;
        let _ = fs::remove_file(path);
        Ok(Json(json!({})))
    })
    .await
}

pub async fn remove_all(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        forget(&app, &me.name);
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_never_a_path() {
        assert!(is_id("0123456789abcdef0123456789abcdef"));
        for bad in ["", "list", "../../web", "0123456789ABCDEF0123456789abcdef"] {
            assert!(!is_id(bad), "{bad}");
        }
    }
}
