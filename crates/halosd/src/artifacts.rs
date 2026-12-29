//! What people made in halOS: pictures, music, sound effects and documents. It is kept in the
//! encrypted area. Each person gets only their own; admins get everybody's, and the pages say so.
//! Nothing that an app makes with an API key is kept.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use axum::Json;
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::model::free_bytes;
use halos::system::{ADMIN, random_hex, write_file};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::app::{Answer, App, blocking, lock, now, refuse};
use crate::auth::{Caller, Role, Someone};
use crate::made::Took;
use crate::{Body, Shared, chats};

/// What one person may keep. Nothing is deleted for it: the person chooses what goes.
const TOGETHER: u64 = 2_000_000_000;
const MOST: usize = 1000;
/// What stays free on the drive with the settings and chats.
const SPARE: u64 = 2 << 30;
/// The longest document.
const LONGEST: usize = 1 << 20;

/// One change at a time, so that a list never misses an entry.
#[derive(Default)]
pub struct Artifacts(Mutex<()>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Picture,
    Music,
    Sound,
    Speech,
    Document,
    Video,
    /// A 3D model. Listed in a file of its own, which an older halOS doesn't read.
    Mesh,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    id: String,
    kind: Kind,
    /// What was asked for, or how a document begins.
    title: String,
    /// The model that made it.
    model: String,
    created: u64,
    size: u64,
    owner: String,
    /// The file's ending, such as "png".
    ending: String,
    /// The request that made it, so that its page finds it again.
    #[serde(default)]
    r#ref: String,
    /// What it took to make. Not for a document, or what ComfyUI made. Since 0.2.8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    took: Option<Took>,
}

/// Something that was just made.
pub struct New<'a> {
    pub kind: Kind,
    pub title: &'a str,
    pub model: &'a str,
    pub ending: &'a str,
    pub r#ref: &'a str,
    pub took: Option<Took>,
}

/// The page's name for its request.
pub fn reference(headers: &HeaderMap) -> String {
    let sent = headers.get("x-halos-ref").and_then(|v| v.to_str().ok());
    let fits = |r: &&str| r.len() <= 40 && r.bytes().all(|c| c.is_ascii_alphanumeric());
    sent.filter(fits).unwrap_or_default().to_owned()
}

fn root(app: &App) -> PathBuf {
    app.env.secure.join("artifacts")
}

fn folder(app: &App, user: &str) -> PathBuf {
    root(app).join(chats::folder_name(user))
}

/// The newer kinds have a list of their own: an older halOS, after going back to one, would call
/// the whole list damaged for a kind it doesn't know.
const LISTS: [&str; 2] = ["list.json", "list-3d.json"];

fn read_list(file: &Path) -> Result<Vec<Entry>> {
    match fs::read(file) {
        Ok(text) => serde_json::from_slice(&text).context("a list of artifacts is damaged"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).context("a list of artifacts can't be read"),
    }
}

fn list_in(folder: &Path) -> Result<Vec<Entry>> {
    let mut all = read_list(&folder.join(LISTS[0]))?;
    all.extend(read_list(&folder.join(LISTS[1]))?);
    // Newest first, and what was made in the same second stays in its order.
    all.sort_by_key(|e| std::cmp::Reverse(e.created));
    Ok(all)
}

fn save_list(folder: &Path, all: &[Entry]) -> Result<()> {
    let (mesh, rest): (Vec<&Entry>, Vec<&Entry>) = all.iter().partition(|e| e.kind == Kind::Mesh);
    write_file(&folder.join(LISTS[0]), &serde_json::to_vec(&rest)?, 0o600)?;
    if !mesh.is_empty() || folder.join(LISTS[1]).exists() {
        write_file(&folder.join(LISTS[1]), &serde_json::to_vec(&mesh)?, 0o600)?;
    }
    Ok(())
}

/// Everybody's, newest first.
fn everybody(app: &App) -> Vec<Entry> {
    let mut all: Vec<Entry> = fs::read_dir(root(app))
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|f| list_in(&f.path()).unwrap_or_default())
        .collect();
    all.sort_by_key(|e| std::cmp::Reverse(e.created));
    all
}

/// Why this person can't keep `new` bytes more, if they can't.
fn full(held: u64, count: usize, new: u64, free: Option<u64>) -> Option<&'static str> {
    if held.saturating_add(new) > TOGETHER {
        Some("You have used the 2 GB there is for your artifacts. Delete some to make room.")
    } else if count >= MOST {
        Some("You have 1000 artifacts, which is the most. Delete some to make room.")
    } else if free.is_some_and(|f| f < SPARE.saturating_add(new)) {
        Some("The drive with halOS's settings is nearly full, so nothing more is kept.")
    } else {
        None
    }
}

fn held(all: &[Entry]) -> u64 {
    all.iter().fold(0, |n, e| n.saturating_add(e.size))
}

/// Keeps one thing. The error is a sentence for the person.
pub fn keep(app: &App, user: &str, new: New, bytes: &[u8]) -> Result<Entry, String> {
    let failed = |e: anyhow::Error| {
        eprintln!("halosd: artifacts: {e:#}");
        "halOS couldn't keep it.".to_owned()
    };
    if !app.env.open() {
        return Err("The settings are locked.".into());
    }
    let _one = lock(&app.artifacts.0);
    // Somebody who was removed while it was made leaves nothing behind.
    let exists = app.web(|w| user == ADMIN || w.users.contains_key(user));
    if !exists.map_err(|f| f.1)? {
        return Err("There is no such user any more.".into());
    }
    let folder = folder(app, user);
    let mut all = list_in(&folder).map_err(failed)?;
    let size = bytes.len() as u64;
    if let Some(why) = full(
        held(&all),
        all.len(),
        size,
        free_bytes(&app.env.secure).ok(),
    ) {
        return Err(why.into());
    }
    let entry = Entry {
        id: random_hex(16).map_err(failed)?,
        kind: new.kind,
        title: new.title.trim().chars().take(200).collect(),
        model: new.model.to_owned(),
        created: now(),
        size,
        owner: user.to_owned(),
        ending: new.ending.to_owned(),
        r#ref: new.r#ref.to_owned(),
        took: new.took,
    };
    let file = folder.join(format!("{}.{}", entry.id, entry.ending));
    write_file(&file, bytes, 0o600).map_err(failed)?;
    all.insert(0, entry.clone());
    if let Err(e) = save_list(&folder, &all) {
        let _ = fs::remove_file(file);
        return Err(failed(e));
    }
    Ok(entry)
}

/// Everything someone made. Also when a name is given to someone new.
pub fn forget(app: &App, user: &str) {
    let _one = lock(&app.artifacts.0);
    let _ = fs::remove_dir_all(folder(app, user));
}

fn unlocked(app: &App) -> Answer<()> {
    if !app.env.open() {
        return refuse(StatusCode::LOCKED, "The settings are locked.");
    }
    Ok(())
}

/// The entry, if this person may have it: their own, or anybody's for an admin. Whoever may not
/// is told the same as when there is none.
fn find(app: &App, who: &Caller, id: &str) -> Answer<(PathBuf, Entry)> {
    unlocked(app)?;
    let mine = list_in(&folder(app, &who.name))?;
    let found = mine.into_iter().find(|e| e.id == id).or_else(|| {
        let admin = who.role == Role::Admin;
        admin
            .then(|| everybody(app).into_iter().find(|e| e.id == id))
            .flatten()
    });
    match found {
        Some(e) => Ok((folder(app, &e.owner), e)),
        None => refuse(StatusCode::NOT_FOUND, "There is no such artifact."),
    }
}

#[derive(Deserialize)]
pub struct Which {
    /// Admins only: everybody's.
    #[serde(default)]
    all: bool,
}

pub async fn list(
    State(app): State<Shared>,
    Someone(me): Someone,
    Query(which): Query<Which>,
) -> Answer<Json<Value>> {
    blocking(move || {
        unlocked(&app)?;
        if which.all && me.role != Role::Admin {
            return refuse(StatusCode::FORBIDDEN, "Only admins see what others made.");
        }
        let mine = list_in(&folder(&app, &me.name))?;
        let used = held(&mine);
        // One byte more, to say so before the next thing is made.
        let why = full(used, mine.len(), 1, free_bytes(&app.env.secure).ok());
        let items = if which.all { everybody(&app) } else { mine };
        let shown = crate::made::shown(&app)?;
        let items: Vec<Value> = items
            .into_iter()
            .map(|e| {
                let mut item = json!(e);
                if let Some(t) = &e.took {
                    item["took"] = shown(t);
                }
                item
            })
            .collect();
        Ok(Json(json!({
            "items": items, "used": used, "limit": TOGETHER, "full": why,
        })))
    })
    .await
}

fn content_type(ending: &str) -> &'static str {
    match ending {
        "png" => "image/png",
        "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "glb" => "model/gltf-binary",
        "md" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub async fn file(
    State(app): State<Shared>,
    Someone(me): Someone,
    UrlPath(id): UrlPath<String>,
    req: Request,
) -> Answer<Response> {
    let (path, ending) = blocking(move || {
        let (folder, e) = find(&app, &me, &id)?;
        Ok((folder.join(format!("{}.{}", e.id, e.ending)), e.ending))
    })
    .await?;
    // It answers parts of a file too, which some browsers ask for before they play a sound.
    let mut answer = ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(anyhow::Error::from)?
        .into_response();
    let headers = answer.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(&ending)),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(answer)
}

pub async fn remove(
    State(app): State<Shared>,
    Someone(me): Someone,
    UrlPath(id): UrlPath<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let _one = lock(&app.artifacts.0);
        let (folder, e) = find(&app, &me, &id)?;
        let mut all = list_in(&folder)?;
        all.retain(|x| x.id != e.id);
        save_list(&folder, &all)?;
        let _ = fs::remove_file(folder.join(format!("{}.{}", e.id, e.ending)));
        Ok(Json(json!({})))
    })
    .await
}

#[derive(Deserialize)]
pub struct Document {
    text: String,
}

/// The first line that says something, without the marks of its formatting.
fn title_of(text: &str) -> &str {
    text.lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || "#>*_`-".contains(c)))
        .find(|l| !l.is_empty())
        .unwrap_or("Document")
}

/// Saves a text, such as a reply in Chat, as a document.
pub async fn add_document(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(d): Body<Document>,
) -> Answer<Json<Value>> {
    blocking(move || {
        unlocked(&app)?;
        if d.text.trim().is_empty() || d.text.len() > LONGEST {
            return refuse(
                StatusCode::BAD_REQUEST,
                "A document holds some text, at most 1 MB.",
            );
        }
        let new = New {
            kind: Kind::Document,
            title: title_of(&d.text),
            model: "",
            ending: "md",
            r#ref: "",
            took: None,
        };
        match keep(&app, &me.name, new, d.text.as_bytes()) {
            Ok(e) => Ok(Json(json!(e))),
            Err(why) => refuse(StatusCode::INSUFFICIENT_STORAGE, why),
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::User;

    fn who(name: &str, role: Role) -> Caller {
        Caller {
            name: name.into(),
            role,
            key: None,
            kind: String::new(),
            scope: String::new(),
        }
    }

    fn sound<'a>(title: &'a str) -> New<'a> {
        New {
            kind: Kind::Sound,
            title,
            model: "m",
            ending: "wav",
            r#ref: "",
            took: None,
        }
    }

    #[test]
    fn each_person_gets_their_own_and_admins_everybodys() {
        let app = crate::idle::test_app("artifacts");
        for name in ["sam", "kim"] {
            app.change_web(|w| {
                let user: User = serde_json::from_value(json!({
                    "role": "user", "password": { "salt": "", "hash": "" }, "created": 0,
                }))
                .unwrap();
                w.users.insert(name.into(), user);
                Ok(())
            })
            .unwrap();
        }
        let sams = keep(&app, "sam", sound("rain"), b"RIFF").unwrap();
        keep(&app, "kim", sound("wind"), b"RIFF").unwrap();
        assert!(keep(&app, "nobody", sound("x"), b"RIFF").is_err());

        assert!(find(&app, &who("sam", Role::User), &sams.id).is_ok());
        let e = find(&app, &who("kim", Role::User), &sams.id).unwrap_err();
        assert_eq!(e.0, StatusCode::NOT_FOUND);
        assert!(find(&app, &who(ADMIN, Role::Admin), &sams.id).is_ok());
        assert_eq!(everybody(&app).len(), 2);

        forget(&app, "sam");
        assert!(find(&app, &who(ADMIN, Role::Admin), &sams.id).is_err());
        assert_eq!(everybody(&app).len(), 1);
    }

    #[test]
    fn an_older_halos_still_reads_its_list_after_a_3d_model() {
        let app = crate::idle::test_app("artifacts-3d");
        keep(&app, ADMIN, sound("rain"), b"RIFF").unwrap();
        let chair = New {
            kind: Kind::Mesh,
            title: "chair",
            model: "m",
            ending: "glb",
            r#ref: "",
            took: None,
        };
        keep(&app, ADMIN, chair, b"glTF").unwrap();
        let mine = folder(&app, ADMIN);
        let old = fs::read_to_string(mine.join("list.json")).unwrap();
        assert!(old.contains("rain") && !old.contains("chair"));
        assert_eq!(list_in(&mine).unwrap().len(), 2);
    }

    #[test]
    fn a_person_has_only_so_much_room() {
        let free = Some(100 << 30);
        assert_eq!(full(0, 0, 10, free), None);
        assert!(full(TOGETHER, 1, 1, free).unwrap().contains("2 GB"));
        assert!(full(0, MOST, 1, free).unwrap().contains("1000"));
        assert!(full(0, 0, 10, Some(SPARE)).unwrap().contains("nearly full"));
        assert_eq!(full(0, 0, 10, None), None);
    }

    #[test]
    fn a_document_is_named_after_its_first_words() {
        assert_eq!(title_of("\n## **Plan** \nmore"), "Plan");
        assert_eq!(title_of("***"), "Document");
    }
}
