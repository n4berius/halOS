//! Projects of the halOS app: instructions and text files that go with every chat of one. They are
//! kept beside the chats, so that a computer and a phone show the same ones. A chat says which
//! project it belongs to: see chats.rs.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::model::free_bytes;
use halos::system::write_file;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::Someone;
use crate::chats::{folder_name, is_id};
use crate::{Body, Shared};

/// For each person.
const KEEP: usize = 50;
/// A project with its files. All of it goes to the model, which holds far less than this.
pub const LARGEST: usize = 4 << 20;
const FILES: usize = 50;
/// What stays free on the drive with the settings, which need room themselves.
const SPARE: u64 = 1 << 30;

/// One change at a time, so that a list never misses a project.
#[derive(Default)]
pub struct Projects(Mutex<()>);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    id: String,
    name: String,
    updated: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Project {
    name: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    files: Vec<File>,
    /// Whose project the app takes it to be.
    #[serde(default, skip_serializing)]
    owner: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct File {
    name: String,
    text: String,
}

fn folder(app: &App, user: &str) -> PathBuf {
    app.env.secure.join("projects").join(folder_name(user))
}

/// The list, the last changed first.
fn list(app: &App, user: &str) -> Vec<Entry> {
    fs::read(folder(app, user).join("list.json"))
        .ok()
        .and_then(|t| serde_json::from_slice(&t).ok())
        .unwrap_or_default()
}

fn save_list(app: &App, user: &str, all: &[Entry]) -> anyhow::Result<()> {
    let file = folder(app, user).join("list.json");
    write_file(&file, &serde_json::to_vec(all)?, 0o600)
}

fn file(app: &App, user: &str, id: &str) -> Answer<PathBuf> {
    if !app.env.open() {
        return refuse(StatusCode::LOCKED, "The settings are locked.");
    }
    if !is_id(id) {
        return refuse(StatusCode::NOT_FOUND, "There is no such project.");
    }
    Ok(folder(app, user).join(format!("{id}.json")))
}

/// Everything someone kept in projects. Also when a name is given to someone new.
pub fn forget(app: &App, user: &str) {
    let _one = lock(&app.projects.0);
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
        Err(_) => refuse(StatusCode::NOT_FOUND, "There is no such project."),
    })
    .await
}

pub async fn put(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
    Body(mut p): Body<Project>,
) -> Answer<Json<Value>> {
    blocking(move || {
        if p.owner.as_ref().is_some_and(|o| *o != me.name) {
            return refuse(
                StatusCode::CONFLICT,
                "Someone else is signed in here now. Load the page again.",
            );
        }
        let path = file(&app, &me.name, &id)?;
        p.name = p.name.trim().chars().take(80).collect();
        if p.name.is_empty() {
            return refuse(StatusCode::BAD_REQUEST, "Give the project a name.");
        }
        if p.files.len() > FILES {
            return refuse(StatusCode::BAD_REQUEST, "A project holds up to 50 files.");
        }
        let _one = lock(&app.projects.0);
        // A list that is there but can't be read is kept: a new one would leave the others out.
        let kept = folder(&app, &me.name).join("list.json");
        if kept.exists()
            && fs::read(&kept).map_or(true, |t| serde_json::from_slice::<Vec<Entry>>(&t).is_err())
        {
            return Err(anyhow::anyhow!("The list of projects can't be read.").into());
        }
        let mut all = list(&app, &me.name);
        let had = all.len();
        all.retain(|e| e.id != id);
        // None goes to make room: the person chooses.
        if all.len() == had && had >= KEEP {
            return refuse(
                StatusCode::INSUFFICIENT_STORAGE,
                "You have 50 projects. Delete one to make another.",
            );
        }
        let text = serde_json::to_vec(&p).map_err(anyhow::Error::from)?;
        let free = free_bytes(&app.env.secure).ok();
        if free.is_some_and(|f| f < SPARE + text.len() as u64) {
            return refuse(
                StatusCode::INSUFFICIENT_STORAGE,
                "The drive with halOS's settings is nearly full, so this project can't be saved.",
            );
        }
        write_file(&path, &text, 0o600)?;
        all.insert(
            0,
            Entry {
                id,
                name: p.name,
                updated: now(),
            },
        );
        save_list(&app, &me.name, &all)?;
        Ok(Json(json!({})))
    })
    .await
}

/// Deletes a project. Its chats stay, as chats of no project.
pub async fn remove(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let path = file(&app, &me.name, &id)?;
        let _one = lock(&app.projects.0);
        let mut all = list(&app, &me.name);
        all.retain(|e| e.id != id);
        save_list(&app, &me.name, &all)?;
        let _ = fs::remove_file(path);
        Ok(Json(json!({})))
    })
    .await
}
