//! Memories: short notes a person's apps keep and share, over the API with that person's key.
//! Each account has an SQLite database of its own in the encrypted area. Each person gets only
//! their own, also an admin: admins see how
//! much room each takes, never what is in them.
//!
//! The web page uses /api/memories with the sign-in. Apps use /v1/memories, or MCP at /v1/mcp
//! (see mcp.rs), with a key that was made to use them.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::Context;

use axum::Json;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::model::free_bytes;
use halos::system::{ADMIN, random_hex};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, Fail, blocking, lock, now, refuse};
use crate::auth::{Admin, Caller, Key, Someone, api_caller};
use crate::{Body, Shared, chats};

/// What one person may keep, unless an admin says otherwise. In MB of a million bytes.
const EACH_MB: u64 = 100;
/// What everybody may keep together.
const ALL_MB: u64 = 1000;
/// The most an admin can set: the drive with the settings is small.
const MOST_MB: u64 = 100_000;
/// The longest text of one memory, in bytes.
const LONGEST: usize = 64 << 10;
const LONGEST_TITLE: usize = 200;
const LONGEST_PROJECT: usize = 60;
/// Memories of one person.
const MOST: usize = 10_000;
/// How many a list gives at once.
const PAGE: usize = 100;
/// What stays free on the drive with the settings.
const SPARE: u64 = 1 << 30;
/// What a memory takes beside its words, such as its times.
const EXTRA: usize = 100;

/// One at a time, so that the room is counted right and no database goes while it is in use.
#[derive(Default)]
pub struct Memories(Mutex<()>);

/// What a key may do with its owner's memories.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    #[default]
    None,
    Read,
    Write,
}

impl Access {
    pub fn is_none(&self) -> bool {
        *self == Access::None
    }
}

/// The room there is, as an admin set it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Room {
    pub each_mb: Option<u64>,
    pub all_mb: Option<u64>,
    /// People who have more or less than the others.
    pub own: BTreeMap<String, u64>,
}

impl Room {
    fn each(&self, user: &str) -> u64 {
        let mb = self.own.get(user).copied().or(self.each_mb);
        mb.unwrap_or(EACH_MB).min(MOST_MB) * 1_000_000
    }

    fn all(&self) -> u64 {
        self.all_mb.unwrap_or(ALL_MB).min(MOST_MB) * 1_000_000
    }
}

pub fn check_mb(mb: u64) -> Answer<u64> {
    if mb > MOST_MB {
        return refuse(
            StatusCode::BAD_REQUEST,
            format!("Choose at most {MOST_MB} MB."),
        );
    }
    Ok(mb)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Memory {
    pub id: String,
    pub title: String,
    pub text: String,
    #[serde(default)]
    pub project: String,
    /// The name of the key that saved it. Empty: written on the web page.
    #[serde(default)]
    pub by: String,
    pub created: u64,
    pub updated: u64,
}

/// What somebody wants kept.
#[derive(Debug, Default, Deserialize)]
pub struct New {
    pub title: String,
    pub text: String,
    #[serde(default)]
    pub project: String,
}

/// Which ones are asked for.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Asked {
    /// Words to look for.
    pub q: String,
    pub project: Option<String>,
    pub offset: usize,
}

/// The version of the database's layout. It goes up only when an older halOS couldn't use one,
/// and then `open` brings the older layout up to it. A new column with a default needs no new one.
const LAYOUT: i64 = 1;
const TABLES: &str = "
    CREATE TABLE memories(
        n INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, bytes INTEGER NOT NULL, title TEXT NOT NULL,
        project TEXT NOT NULL, saved_by TEXT NOT NULL, created INTEGER NOT NULL,
        updated INTEGER NOT NULL, text TEXT NOT NULL);
    CREATE INDEX newest ON memories(updated DESC, id);
    CREATE VIRTUAL TABLE words USING fts5(title, project, text, content='memories',
        content_rowid='n', tokenize='unicode61 remove_diacritics 2');
    -- Words of what was deleted don't stay in the search index.
    INSERT INTO words(words, rank) VALUES('secure-delete', 1);
    CREATE TRIGGER added AFTER INSERT ON memories BEGIN
        INSERT INTO words(rowid, title, project, text) VALUES (new.n, new.title, new.project, new.text);
    END;
    CREATE TRIGGER removed AFTER DELETE ON memories BEGIN
        INSERT INTO words(words, rowid, title, project, text)
        VALUES ('delete', old.n, old.title, old.project, old.text);
    END;
    CREATE TRIGGER changed AFTER UPDATE ON memories BEGIN
        INSERT INTO words(words, rowid, title, project, text)
        VALUES ('delete', old.n, old.title, old.project, old.text);
        INSERT INTO words(rowid, title, project, text) VALUES (new.n, new.title, new.project, new.text);
    END;
";
const COLUMNS: &str = "m.id, m.title, m.text, m.project, m.saved_by, m.created, m.updated";

/// Where the databases of everybody who had this name are.
fn folder(app: &App, user: &str) -> PathBuf {
    app.env
        .secure
        .join("memories")
        .join(chats::folder_name(user))
}

/// When the account was made. Each account has a database of its own, so that a new one never
/// gets what an old one with its name left, also when an older halOS removed that one.
fn account(app: &App, user: &str) -> Answer<u64> {
    if user == ADMIN {
        return Ok(0);
    }
    match app.web(|w| w.users.get(user).map(|u| u.created))? {
        Some(made) => Ok(made),
        None => refuse(StatusCode::UNAUTHORIZED, "That account is gone."),
    }
}

fn unlocked(app: &App) -> Answer<()> {
    if !app.env.open() {
        return refuse(StatusCode::LOCKED, "The settings are locked.");
    }
    Ok(())
}

fn gone() -> crate::app::Fail {
    crate::app::Fail(StatusCode::NOT_FOUND, "There is no such memory.".into())
}

fn sql<T>(done: rusqlite::Result<T>) -> Answer<T> {
    Ok(done.context("the memories can't be read or written")?)
}

/// A person's database. None: they have none yet, and `make` is false. Callers hold the lock.
///
/// A save is one transaction with a journal, synced to the drive: a power cut leaves it done or
/// not done. What is deleted is written over, and the file shrinks.
fn open(app: &App, user: &str, make: bool) -> Answer<Option<Connection>> {
    let folder = folder(app, user);
    let path = folder.join(format!("{}.db", account(app, user)?));
    let new = !path.exists();
    if new && !make {
        return Ok(None);
    }
    if new {
        fs::create_dir_all(&folder).map_err(anyhow::Error::from)?;
        let all = fs::Permissions::from_mode(0o700);
        fs::set_permissions(&folder, all).map_err(anyhow::Error::from)?;
    }
    let db = sql(Connection::open(&path))?;
    if new {
        let own = fs::Permissions::from_mode(0o600);
        fs::set_permissions(&path, own).map_err(anyhow::Error::from)?;
    }
    sql(db.busy_timeout(Duration::from_secs(5)))?;
    // Before the first table, or it has no effect.
    sql(db.pragma_update(None, "auto_vacuum", "FULL"))?;
    sql(db.pragma_update(None, "synchronous", "EXTRA"))?;
    sql(db.pragma_update(None, "secure_delete", true))?;
    let layout: i64 = sql(db.pragma_query_value(None, "user_version", |r| r.get(0)))?;
    if layout > LAYOUT {
        return refuse(
            StatusCode::CONFLICT,
            "A newer halOS saved your memories. Update halOS again to use them.",
        );
    }
    if layout == 0 {
        // All of it or nothing, also when the power goes.
        sql(db.execute_batch(&format!(
            "BEGIN IMMEDIATE; {TABLES} PRAGMA user_version = {LAYOUT}; COMMIT;"
        )))?;
    }
    Ok(Some(db))
}

fn row(r: &Row) -> rusqlite::Result<Memory> {
    Ok(Memory {
        id: r.get(0)?,
        title: r.get(1)?,
        text: r.get(2)?,
        project: r.get(3)?,
        by: r.get(4)?,
        created: r.get::<_, i64>(5)? as u64,
        updated: r.get::<_, i64>(6)? as u64,
    })
}

fn rows(db: &Connection, query: &str, with: impl rusqlite::Params) -> Answer<Vec<Memory>> {
    let mut statement = sql(db.prepare(query))?;
    let found = sql(statement.query_map(with, row))?;
    sql(found.collect())
}

/// What one memory takes of a person's room.
fn size(m: &Memory) -> u64 {
    (m.title.len() + m.text.len() + m.project.len() + m.by.len() + EXTRA) as u64
}

/// The bytes a person's memories take, and how many there are.
fn held(db: Option<&Connection>) -> Answer<(u64, usize)> {
    let Some(db) = db else { return Ok((0, 0)) };
    let all = "SELECT coalesce(sum(bytes), 0), count(*) FROM memories";
    let (bytes, count): (i64, i64) = sql(db.query_row(all, [], |r| Ok((r.get(0)?, r.get(1)?))))?;
    Ok((bytes as u64, count as usize))
}

/// What somebody else's memories take, for the room everybody has together. A database that can't
/// be read, such as one a newer halOS saved, counts as large as its file: it stops nobody.
fn taken(app: &App, user: &str) -> u64 {
    match open(app, user, false).and_then(|db| held(db.as_ref())) {
        Ok((bytes, _)) => bytes,
        Err(_) => account(app, user)
            .and_then(|made| {
                let file = folder(app, user).join(format!("{made}.db"));
                Ok(fs::metadata(file).map_err(anyhow::Error::from)?.len())
            })
            .unwrap_or(0),
    }
}

/// The same, by the person's name.
fn used(app: &App, user: &str) -> Answer<(u64, usize)> {
    let _one = lock(&app.memories.0);
    held(open(app, user, false)?.as_ref())
}

fn read_all(app: &App, user: &str) -> Answer<Vec<Memory>> {
    let _one = lock(&app.memories.0);
    let Some(db) = open(app, user, false)? else {
        return Ok(Vec::new());
    };
    let query = format!("SELECT {COLUMNS} FROM memories m ORDER BY m.updated DESC, m.id");
    rows(&db, &query, [])
}

fn projects(app: &App, user: &str) -> Answer<Vec<String>> {
    let _one = lock(&app.memories.0);
    let Some(db) = open(app, user, false)? else {
        return Ok(Vec::new());
    };
    let query = "SELECT DISTINCT project FROM memories WHERE project <> '' ORDER BY project";
    let mut statement = sql(db.prepare(query))?;
    let found = sql(statement.query_map([], |r| r.get(0)))?;
    sql(found.collect())
}

/// Everybody who has an account.
fn people(app: &App) -> Answer<Vec<String>> {
    let mut all = vec![ADMIN.to_owned()];
    app.web(|w| all.extend(w.users.keys().cloned()))?;
    Ok(all)
}

/// What the search index is asked for: any of the words, also as the start of a longer one.
/// None: there are no words.
fn wanted(q: &str) -> Option<String> {
    let mut all: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"*", w.to_lowercase()))
        .collect();
    all.sort();
    all.dedup();
    all.truncate(20);
    (!all.is_empty()).then(|| all.join(" OR "))
}

/// A person's memories, the newest first, or the ones that fit best when there are words.
pub fn find(app: &App, user: &str, asked: &Asked) -> Answer<(Vec<Memory>, usize)> {
    unlocked(app)?;
    let _one = lock(&app.memories.0);
    let Some(db) = open(app, user, false)? else {
        return Ok((Vec::new(), 0));
    };
    let words = wanted(&asked.q);
    let (from, order) = match words {
        Some(_) => (
            "words JOIN memories m ON m.n = words.rowid WHERE words MATCH ?1 AND",
            // A word in the title counts most, then in the project's name.
            "bm25(words, 8.0, 4.0, 1.0), m.updated DESC, m.id",
        ),
        None => ("memories m WHERE ?1 IS NULL AND", "m.updated DESC, m.id"),
    };
    let from = format!("{from} (?2 IS NULL OR m.project = ?2)");
    let total: i64 = sql(db.query_row(
        &format!("SELECT count(*) FROM {from}"),
        params![words, asked.project],
        |r| r.get(0),
    ))?;
    let offset = i64::try_from(asked.offset).unwrap_or(i64::MAX);
    let query = format!("SELECT {COLUMNS} FROM {from} ORDER BY {order} LIMIT {PAGE} OFFSET ?3");
    let found = rows(&db, &query, params![words, asked.project, offset])?;
    Ok((found, total as usize))
}

fn one(db: &Connection, id: &str) -> Answer<Memory> {
    let query = format!("SELECT {COLUMNS} FROM memories m WHERE m.id = ?1");
    sql(db.query_row(&query, [id], row).optional())?.ok_or_else(gone)
}

pub fn read(app: &App, user: &str, id: &str) -> Answer<Memory> {
    unlocked(app)?;
    let _one = lock(&app.memories.0);
    one(&open(app, user, false)?.ok_or_else(gone)?, id)
}

fn checked(new: New) -> Answer<New> {
    let short =
        |t: &str, most: usize| t.chars().count() <= most && !t.chars().any(char::is_control);
    let title = new.title.trim().to_owned();
    let project = new.project.trim().to_owned();
    if title.is_empty() || !short(&title, LONGEST_TITLE) {
        return refuse(
            StatusCode::BAD_REQUEST,
            "Give the memory a title of one line, with at most 200 letters.",
        );
    }
    if !short(&project, LONGEST_PROJECT) {
        return refuse(
            StatusCode::BAD_REQUEST,
            "A project's name is one line of at most 60 letters.",
        );
    }
    if new.text.len() > LONGEST {
        return refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            "One memory holds at most 64 KB of text. Make it shorter, or save it in parts.",
        );
    }
    Ok(New {
        title,
        project,
        text: new.text,
    })
}

/// Whether a memory may grow from `old` to `new` bytes, with `mine` of `each` and `total` of `all`
/// used now, and `free` bytes left on the drive. One that doesn't grow may always be saved.
fn room(
    old: u64,
    new: u64,
    (mine, each): (u64, u64),
    (total, all): (u64, u64),
    free: Option<u64>,
) -> Answer<()> {
    if new <= old {
        return Ok(());
    }
    let full = |why: String| refuse(StatusCode::INSUFFICIENT_STORAGE, why);
    if mine.saturating_sub(old).saturating_add(new) > each {
        return full(format!(
            "Your memories have used the {} MB there is for them. Delete some, or ask an admin for more room.",
            each / 1_000_000
        ));
    }
    if total.saturating_sub(old).saturating_add(new) > all {
        return full(
            "halOS has no room left for memories: everybody's together are at the limit. Ask an admin for more room."
                .into(),
        );
    }
    if free.is_some_and(|f| f < SPARE.saturating_add(new)) {
        return full(
            "The drive with halOS's settings is nearly full, so this memory can't be saved.".into(),
        );
    }
    Ok(())
}

/// Saves a new memory, or with `id` writes over one. `by` is the key that saves it.
pub fn save(app: &App, user: &str, id: Option<&str>, by: &str, new: New) -> Answer<Memory> {
    unlocked(app)?;
    let new = checked(new)?;
    let settings = app.web(|w| w.memory_room.clone())?;
    let people = people(app)?;
    let _one = lock(&app.memories.0);
    let others = people.iter().filter(|p| *p != user);
    let others: u64 = others.map(|p| taken(app, p)).sum();
    let mut db = open(app, user, id.is_none())?.ok_or_else(gone)?;
    // Nothing of it stays unless all goes well.
    let change = sql(db.transaction_with_behavior(TransactionBehavior::Immediate))?;
    let (mine, count) = held(Some(&change))?;
    let before = id.map(|id| one(&change, id)).transpose()?;
    if before.is_none() && count >= MOST {
        return refuse(
            StatusCode::INSUFFICIENT_STORAGE,
            "You have 10,000 memories, which is the most. Delete some first.",
        );
    }
    let memory = Memory {
        id: match &before {
            Some(b) => b.id.clone(),
            None => random_hex(8)?,
        },
        title: new.title,
        text: new.text,
        project: new.project,
        by: by.to_owned(),
        created: before.as_ref().map_or_else(now, |b| b.created),
        updated: now(),
    };
    let old = before.as_ref().map_or(0, size);
    room(
        old,
        size(&memory),
        (mine, settings.each(user)),
        (others + mine, settings.all()),
        free_bytes(&app.env.secure).ok(),
    )?;
    let query = "INSERT INTO memories(id, bytes, title, project, saved_by, created, updated, text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET bytes = ?2, title = ?3, project = ?4, saved_by = ?5,
                     updated = ?7, text = ?8";
    sql(change.execute(
        query,
        params![
            memory.id,
            size(&memory) as i64,
            memory.title,
            memory.project,
            memory.by,
            memory.created as i64,
            memory.updated as i64,
            memory.text
        ],
    ))?;
    sql(change.commit())?;
    Ok(memory)
}

pub fn delete(app: &App, user: &str, id: &str) -> Answer<()> {
    unlocked(app)?;
    let _one = lock(&app.memories.0);
    let db = open(app, user, false)?.ok_or_else(gone)?;
    match sql(db.execute("DELETE FROM memories WHERE id = ?1", [id]))? {
        0 => Err(gone()),
        _ => Ok(()),
    }
}

/// Everything someone kept. Also when a name is given to someone new.
pub fn forget(app: &App, user: &str) {
    let _one = lock(&app.memories.0);
    let _ = fs::remove_dir_all(folder(app, user));
}

/// A backup file can say anything, so a key from one keeps a right to memories only if it had
/// that right here, or if its owner is the one restoring. `who` is restoring. Otherwise the
/// owner makes the key again.
pub fn guard_restore(who: &str, here: &[Key], coming: &mut [Key]) {
    for k in coming.iter_mut().filter(|k| !k.memory.is_none()) {
        let had = here.iter().any(|h| {
            h.id == k.id && h.hash == k.hash && h.owner == k.owner && h.memory >= k.memory
        });
        if !had && k.owner != who {
            k.memory = Access::None;
        }
    }
}

// ---- The web page -------------------------------------------------------------------------------

/// The room of one person.
fn mine(app: &App, user: &str) -> Answer<Value> {
    let settings = app.web(|w| w.memory_room.clone())?;
    let (bytes, count) = used(app, user)?;
    Ok(json!({ "used": bytes, "most": settings.each(user), "count": count }))
}

pub async fn list(
    State(app): State<Shared>,
    Someone(me): Someone,
    Query(asked): Query<Asked>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let (items, total) = find(&app, &me.name, &asked)?;
        let projects = projects(&app, &me.name)?;
        let mut out = mine(&app, &me.name)?;
        out["items"] = json!(items);
        out["total"] = json!(total);
        out["projects"] = json!(projects);
        Ok(Json(out))
    })
    .await
}

pub async fn add(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(new): Body<New>,
) -> Answer<Json<Memory>> {
    blocking(move || Ok(Json(save(&app, &me.name, None, "", new)?))).await
}

pub async fn change(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
    Body(new): Body<New>,
) -> Answer<Json<Memory>> {
    blocking(move || Ok(Json(save(&app, &me.name, Some(&id), "", new)?))).await
}

pub async fn remove(
    State(app): State<Shared>,
    Someone(me): Someone,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        delete(&app, &me.name, &id)?;
        Ok(Json(json!({})))
    })
    .await
}

pub async fn remove_all(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        unlocked(&app)?;
        forget(&app, &me.name);
        Ok(Json(json!({})))
    })
    .await
}

/// All of a person's memories as one file. They aren't in the settings backup.
pub async fn download(State(app): State<Shared>, Someone(me): Someone) -> Answer<Response> {
    blocking(move || {
        unlocked(&app)?;
        let all =
            serde_json::to_vec_pretty(&read_all(&app, &me.name)?).map_err(anyhow::Error::from)?;
        let headers = [
            (header::CONTENT_TYPE, "application/json"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"halos-memories.json\"",
            ),
        ];
        Ok((headers, all).into_response())
    })
    .await
}

/// How much room everybody takes. Never what is in it.
fn everybody(app: &App) -> Answer<Value> {
    let settings = app.web(|w| w.memory_room.clone())?;
    let mut all = Vec::new();
    for name in people(app)? {
        let bytes = {
            let _one = lock(&app.memories.0);
            taken(app, &name)
        };
        all.push(
            json!({ "name": name, "used": bytes, "most": settings.each(&name),
                         "own": settings.own.contains_key(&name) }),
        );
    }
    Ok(json!({
        "each_mb": settings.each_mb.unwrap_or(EACH_MB),
        "all_mb": settings.all_mb.unwrap_or(ALL_MB),
        "free": free_bytes(&app.env.secure).ok(),
        "people": all,
    }))
}

pub async fn room_get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        unlocked(&app)?;
        Ok(Json(everybody(&app)?))
    })
    .await
}

#[derive(Deserialize)]
pub struct SetRoom {
    each_mb: u64,
    all_mb: u64,
}

pub async fn room_set(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<SetRoom>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let (each, all) = (check_mb(b.each_mb)?, check_mb(b.all_mb)?);
        app.change_web(|w| {
            w.memory_room.each_mb = Some(each);
            w.memory_room.all_mb = Some(all);
            Ok(())
        })?;
        Ok(Json(everybody(&app)?))
    })
    .await
}

// ---- Apps ---------------------------------------------------------------------------------------

/// An app with a key that may use its owner's memories.
pub struct Agent {
    pub user: String,
    pub key: String,
    pub access: Access,
}

/// Only an API key counts here, never the browser's sign-in.
pub fn app_caller(app: &App, headers: &HeaderMap) -> Answer<Agent> {
    agent_of(app, &api_caller(app, headers)?)
}

/// The same, once it is known who asks.
pub fn agent_of(app: &App, who: &Caller) -> Answer<Agent> {
    let Some(id) = who.key.clone() else {
        return refuse(StatusCode::UNAUTHORIZED, "Send an API key from halOS.");
    };
    let found = app.web(|w| {
        let k = w.keys.iter().find(|k| k.id == id && k.kind != "service")?;
        Some((k.name.clone(), k.memory))
    })?;
    match found {
        Some((key, access)) if !access.is_none() => Ok(Agent {
            user: who.name.clone(),
            key,
            access,
        }),
        _ => refuse(
            StatusCode::FORBIDDEN,
            "This key may not use your memories. Make an API key in halOS and choose what it may do with them.",
        ),
    }
}

impl Agent {
    pub fn may_write(&self) -> Answer<()> {
        if self.access == Access::Write {
            return Ok(());
        }
        refuse(StatusCode::FORBIDDEN, "This key may only read memories.")
    }
}

/// Asked before the request's body is read, so that only somebody with a key makes halOS read one.
impl FromRequestParts<Shared> for Agent {
    type Rejection = Fail;
    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Answer<Agent> {
        let (app, headers) = (app.clone(), parts.headers.clone());
        blocking(move || app_caller(&app, &headers)).await
    }
}

pub async fn app_list(
    State(app): State<Shared>,
    who: Agent,
    Query(asked): Query<Asked>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let (items, total) = find(&app, &who.user, &asked)?;
        Ok(Json(json!({ "memories": items, "total": total })))
    })
    .await
}

pub async fn app_read(
    State(app): State<Shared>,
    who: Agent,
    Path(id): Path<String>,
) -> Answer<Json<Memory>> {
    blocking(move || Ok(Json(read(&app, &who.user, &id)?))).await
}

pub async fn app_add(
    State(app): State<Shared>,
    who: Agent,
    Body(new): Body<New>,
) -> Answer<Json<Memory>> {
    blocking(move || {
        who.may_write()?;
        Ok(Json(save(&app, &who.user, None, &who.key, new)?))
    })
    .await
}

pub async fn app_change(
    State(app): State<Shared>,
    who: Agent,
    Path(id): Path<String>,
    Body(new): Body<New>,
) -> Answer<Json<Memory>> {
    blocking(move || {
        who.may_write()?;
        Ok(Json(save(&app, &who.user, Some(&id), &who.key, new)?))
    })
    .await
}

pub async fn app_remove(
    State(app): State<Shared>,
    who: Agent,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        who.may_write()?;
        delete(&app, &who.user, &id)?;
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(title: &str, text: &str) -> New {
        New {
            title: title.into(),
            text: text.into(),
            project: String::new(),
        }
    }

    fn found(app: &App, user: &str, q: &str) -> Vec<String> {
        let asked = Asked {
            q: q.into(),
            ..Default::default()
        };
        find(app, user, &asked)
            .unwrap()
            .0
            .into_iter()
            .map(|m| m.title)
            .collect()
    }

    fn with_sam(name: &str) -> std::sync::Arc<App> {
        let app = crate::idle::test_app(name);
        app.change_web(|w| {
            w.users.insert("sam".into(), crate::auth::test_user());
            Ok(())
        })
        .unwrap();
        app
    }

    #[test]
    fn each_person_has_their_own_and_search_finds_them() {
        let app = with_sam("memories");
        let a = save(&app, "sam", None, "laptop", new("Tests", "Run npm test")).unwrap();
        save(&app, "sam", None, "", new("Printer", "It is upstairs")).unwrap();
        assert_eq!(found(&app, "sam", "npm TESTS"), ["Tests"]);
        assert_eq!(found(&app, "sam", "upstairs tests npm").len(), 2);
        assert!(found(&app, "sam", "nothing").is_empty());
        assert!(found(&app, ADMIN, "").is_empty());
        assert!(read(&app, ADMIN, &a.id).is_err());
        assert!(save(&app, ADMIN, Some(&a.id), "", new("Mine now", "")).is_err());
        assert!(delete(&app, ADMIN, &a.id).is_err());
        assert!(read(&app, "sam", "../../web").is_err());
        assert_eq!(
            found(&app, "sam", "upstair"),
            ["Printer"],
            "the start of a word"
        );
        assert!(
            found(&app, "sam", "\" OR * NEAR( -").is_empty(),
            "signs mean nothing"
        );
        let b = save(
            &app,
            "sam",
            Some(&a.id),
            "desktop",
            new("Tests", "cargo test"),
        )
        .unwrap();
        assert_eq!(
            (b.id, b.created, b.by.as_str()),
            (a.id, a.created, "desktop")
        );
        forget(&app, "sam");
        assert!(found(&app, "sam", "").is_empty());
        assert!(save(&app, "nobody", None, "", new("t", "")).is_err());
    }

    #[test]
    fn a_deleted_memory_leaves_the_file_and_the_search() {
        let app = with_sam("memories-gone");
        let secret = "zanzibarquokka ".repeat(2000);
        let a = save(&app, "sam", None, "", new("t", &secret)).unwrap();
        let file = folder(&app, "sam").join(format!("{}.db", account(&app, "sam").unwrap()));
        let holds = || {
            let bytes = fs::read(&file).unwrap();
            (
                bytes.len(),
                bytes.windows(14).any(|w| w == b"zanzibarquokka"),
            )
        };
        let before = holds();
        assert!(before.1);
        delete(&app, "sam", &a.id).unwrap();
        let after = holds();
        assert!(!after.1 && after.0 < before.0, "{before:?} {after:?}");
        assert!(found(&app, "sam", "zanzibarquokka").is_empty());
        assert_eq!(
            fs::read_dir(folder(&app, "sam")).unwrap().count(),
            1,
            "no journal stays"
        );
    }

    #[test]
    fn a_newer_layout_is_left_alone_and_a_new_account_starts_empty() {
        let app = with_sam("memories-layout");
        save(&app, "sam", None, "", new("t", "")).unwrap();
        // As if an older halOS removed sam and added another, without knowing of memories.
        app.change_web(|w| {
            w.users.get_mut("sam").unwrap().created = 7;
            Ok(())
        })
        .unwrap();
        assert!(found(&app, "sam", "").is_empty());
        save(&app, "sam", None, "", new("t", "")).unwrap();
        let db = Connection::open(folder(&app, "sam").join("7.db")).unwrap();
        db.pragma_update(None, "user_version", LAYOUT + 1).unwrap();
        let newer = save(&app, "sam", None, "", new("u", "")).unwrap_err();
        assert!(newer.1.contains("newer halOS"), "{}", newer.1);
        save(&app, ADMIN, None, "", new("others go on", "")).unwrap();
    }

    #[test]
    fn apps_that_save_at_once_all_get_saved() {
        let app = with_sam("memories-at-once");
        std::thread::scope(|s| {
            for i in 0..8 {
                let app = &app;
                s.spawn(move || {
                    for j in 0..10 {
                        save(app, "sam", None, "", new(&format!("{i}-{j}"), "x")).unwrap();
                    }
                });
            }
        });
        assert_eq!(used(&app, "sam").unwrap().1, 80);
    }

    #[test]
    fn a_full_room_takes_no_more_but_lets_things_shrink() {
        let app = with_sam("memories-full");
        let a = save(&app, "sam", None, "", new("a", &"x".repeat(1000))).unwrap();
        app.change_web(|w| {
            w.memory_room.each_mb = Some(0);
            Ok(())
        })
        .unwrap();
        let full = save(&app, "sam", None, "", new("b", "")).unwrap_err();
        assert!(full.1.contains("Delete some"), "{}", full.1);
        save(&app, "sam", Some(&a.id), "", new("a", "short")).unwrap();
        assert!(room(0, 10, (0, 100), (995, 1000), None).is_err());
        assert!(room(0, 10, (0, 100), (0, 1000), Some(SPARE)).is_err());
        assert!(room(0, 10, (90, 100), (990, 1000), None).is_ok());
    }

    #[test]
    fn a_memory_has_a_title_and_not_too_much_text() {
        assert!(checked(new("  ", "x")).is_err());
        assert!(checked(new("two\nlines", "x")).is_err());
        assert!(checked(new("t", &"x".repeat(LONGEST + 1))).is_err());
        assert_eq!(checked(new(" t ", "x\ny")).unwrap().title, "t");
    }

    #[test]
    fn a_backup_gives_no_key_a_right_to_memories_it_didnt_have() {
        let app = with_sam("memories-restore");
        let key = |access| crate::auth::test_key("k1", "sam", access);
        let restored = |who: &str, here: &[Key]| {
            let mut coming = vec![key(Access::Write)];
            guard_restore(who, here, &mut coming);
            coming[0].memory
        };
        // Nothing saved yet, and after all of it was deleted: what comes later is closed too.
        assert_eq!(restored(ADMIN, &[]), Access::None);
        save(&app, "sam", None, "", new("t", "")).unwrap();
        forget(&app, "sam");
        assert_eq!(restored(ADMIN, &[]), Access::None);
        assert_eq!(restored(ADMIN, &[key(Access::Read)]), Access::None);
        assert_eq!(restored(ADMIN, &[key(Access::Write)]), Access::Write);
        assert_eq!(restored("sam", &[]), Access::Write, "sam's own to give");
    }
}
