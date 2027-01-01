//! The chats people had in the browser, in the encrypted area. Each person sees only their own.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::Result;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::model::free_bytes;
use halos::system::{hex, write_file};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::Someone;
use crate::{Body, Shared};

/// For each person. The oldest one goes when there are more.
const KEEP: usize = 200;
/// A chat with its pictures. The settings share this disk.
pub const LARGEST: usize = 32 << 20;
/// All chats of one person together. Nothing is deleted for it: the person chooses what goes.
const TOGETHER: u64 = 256 << 20;
/// What stays free on the drive with the settings, which need room themselves.
const SPARE: u64 = 1 << 30;

/// One change at a time, so that a list never misses a chat.
#[derive(Default)]
pub struct Chats(Mutex<()>);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    id: String,
    title: String,
    updated: u64,
    /// The project of the halOS app it belongs to: see projects.rs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
}

#[derive(Deserialize)]
pub struct Chat {
    title: String,
    /// Kept as they came. Read into values, a crafted chat would take many times its size.
    messages: Box<RawValue>,
    /// Whose chat the page takes it to be. A tab that was left open may be behind.
    #[serde(default)]
    owner: Option<String>,
    /// Its project. Left out, it stays where it was; empty, it has none.
    #[serde(default)]
    project: Option<String>,
}

/// A chat as its file holds it.
fn kept(messages: &RawValue) -> Answer<Vec<u8>> {
    let messages = messages.get();
    if !messages.starts_with('[') {
        return refuse(StatusCode::BAD_REQUEST, "A chat is a list of messages.");
    }
    Ok([br#"{"messages":"#, messages.as_bytes(), b"}"].concat())
}

/// Named after a hash: a user's name may hold dots.
pub fn folder_name(user: &str) -> String {
    hex(&Sha256::digest(user.as_bytes())[..16])
}

fn folder(app: &App, user: &str) -> PathBuf {
    app.env.secure.join("chats").join(folder_name(user))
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

pub(crate) fn is_id(id: &str) -> bool {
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

/// The bytes of the chats in a folder, without the one that is being written again.
fn held(folder: &std::path::Path, except: &std::path::Path) -> u64 {
    let Ok(files) = fs::read_dir(folder) else {
        return 0;
    };
    let chats = files.flatten().filter(|f| {
        let name = f.file_name();
        f.path() != except && name != "list.json" && name.to_string_lossy().ends_with(".json")
    });
    chats
        .filter_map(|f| f.metadata().ok())
        .fold(0, |all, m| all.saturating_add(m.len()))
}

/// Whether a chat of `new` bytes may be saved beside `used` bytes of others, with `free` bytes
/// left on the drive. None: the drive doesn't say.
fn room(used: u64, new: u64, free: Option<u64>) -> Answer<()> {
    if used.saturating_add(new) > TOGETHER {
        return refuse(
            StatusCode::INSUFFICIENT_STORAGE,
            "Your chats have used the 256 MB there is for them. Delete old chats, then this one can be saved.",
        );
    }
    if free.is_some_and(|f| f < SPARE.saturating_add(new)) {
        return refuse(
            StatusCode::INSUFFICIENT_STORAGE,
            "The drive with halOS's settings is nearly full, so this chat can't be saved.",
        );
    }
    Ok(())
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
) -> Answer<Response> {
    blocking(move || match fs::read(file(&app, &me.name, &id)?) {
        Ok(text) => Ok(([(header::CONTENT_TYPE, "application/json")], text).into_response()),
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
        if c.owner.as_ref().is_some_and(|o| *o != me.name) {
            return refuse(
                StatusCode::CONFLICT,
                "Someone else is signed in here now. Load the page again.",
            );
        }
        let path = file(&app, &me.name, &id)?;
        let _one = lock(&app.chats.0);
        let title: String = c.title.chars().take(80).collect();
        let text = kept(&c.messages)?;
        let used = held(&folder(&app, &me.name), &path);
        room(used, text.len() as u64, free_bytes(&app.env.secure).ok())?;
        write_file(&path, &text, 0o600)?;
        let mut all = list(&app, &me.name);
        let was = all
            .iter()
            .find(|e| e.id == id)
            .and_then(|e| e.project.clone());
        let project = match c.project {
            Some(p) => Some(p).filter(|p| is_id(p)),
            None => was,
        };
        all.retain(|e| e.id != id);
        all.insert(
            0,
            Entry {
                id,
                title,
                updated: now(),
                project,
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
    fn a_chat_is_kept_as_it_came() {
        let chat: Chat =
            serde_json::from_str(r#"{ "title": "t", "messages": [{"a": 1}, {"":0}] }"#).unwrap();
        let text = kept(&chat.messages).unwrap();
        assert_eq!(text, br#"{"messages":[{"a": 1}, {"":0}]}"#);
        let chat: Chat = serde_json::from_str(r#"{"title": "t", "messages": {}}"#).unwrap();
        assert!(kept(&chat.messages).is_err());
    }

    #[test]
    fn a_person_has_only_so_much_room_for_chats() {
        let app = crate::idle::test_app("chats");
        let dir = folder(&app, "sam");
        fs::create_dir_all(&dir).unwrap();
        let chat = |n: u8| dir.join(format!("{}.json", hex(&[n; 16])));
        for n in 0..8 {
            // Without writing that much.
            let f = fs::File::create(chat(n)).unwrap();
            f.set_len(31 << 20).unwrap();
        }
        fs::write(dir.join("list.json"), "[]").unwrap();
        let free = Some(100 << 30);
        assert_eq!(held(&dir, &chat(99)), 8 * (31 << 20));
        assert_eq!(held(&dir, &chat(0)), 7 * (31 << 20));
        assert_eq!(held(&folder(&app, "kim"), &chat(0)), 0);
        // The ninth doesn't fit, and none of the others goes for it.
        let e = room(held(&dir, &chat(8)), 31 << 20, free).unwrap_err();
        assert_eq!(e.0, StatusCode::INSUFFICIENT_STORAGE);
        assert!(e.1.contains("Delete old chats"), "{}", e.1);
        assert!((0..8).all(|n| chat(n).exists()));
        // A smaller one does, and so does one of them written again.
        assert!(room(held(&dir, &chat(8)), 8 << 20, free).is_ok());
        assert!(room(held(&dir, &chat(0)), 31 << 20, free).is_ok());
        // A drive that is nearly full takes none.
        assert!(room(0, 10, Some(SPARE + 10)).is_ok() && room(0, 10, None).is_ok());
        let e = room(0, 10, Some(SPARE)).unwrap_err();
        assert!(e.1.contains("nearly full"), "{}", e.1);
    }

    #[test]
    fn an_id_is_never_a_path() {
        assert!(is_id("0123456789abcdef0123456789abcdef"));
        for bad in ["", "list", "../../web", "0123456789ABCDEF0123456789abcdef"] {
            assert!(!is_id(bad), "{bad}");
        }
    }
}
