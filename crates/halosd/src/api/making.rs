//! What halOS's own page or a paired app asks a model for goes on when it goes away. A phone drops
//! the connections of what isn't in front, and a page can be loaded again at any time. The work
//! runs in a task of its own, its answer is held here, and whoever asked gets it again by the name
//! they gave the request. Only their Stop button ends it early.
//!
//! An app with an API key is left as it was: when it hangs up, the engine stops.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::Shared;
use crate::app::{Answer, Fail, lock, refuse};
use crate::auth::Someone;

/// How long an answer waits for its page.
const WAITS: Duration = Duration::from_secs(24 * 60 * 60);
/// Finished answers that wait, of one person, and the bytes of everybody's together. What is still
/// being made isn't counted here: how many requests a person has at once bounds it.
const EACH: usize = 8;
const ALL: usize = 512 << 20;
/// The largest answer that is held.
const LARGEST: usize = 256 << 20;

/// What the page says about a request it wants to find again.
pub struct Named {
    id: String,
    /// Which of its pages asked.
    page: String,
    /// What that page needs to show the answer, such as a title. Percent-encoded by the page.
    about: String,
}

/// None: a request that ends with its connection.
pub fn named(method: &Method, headers: &HeaderMap) -> Option<Named> {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let id = crate::artifacts::reference(headers);
    let page = text("x-halos-page")?;
    let fits = method == Method::POST
        && !id.is_empty()
        && page.len() <= 16
        && page.bytes().all(|c| c.is_ascii_lowercase());
    let about = text("x-halos-about").filter(|a| a.len() <= 4000);
    fits.then(|| Named {
        id,
        page: page.to_owned(),
        about: about.unwrap_or_default().to_owned(),
    })
}

#[derive(Default)]
struct Held {
    head: Option<(StatusCode, HeaderMap)>,
    parts: Vec<Bytes>,
    size: usize,
    /// Over, and when: true if the answer is whole.
    end: Option<(bool, Instant)>,
}

struct One {
    user: String,
    id: String,
    page: String,
    about: String,
    since: Instant,
    held: watch::Sender<Held>,
    task: Mutex<Option<AbortHandle>>,
}

impl One {
    fn over(&self, whole: bool) {
        self.held.send_modify(|h| {
            h.end.get_or_insert((whole, Instant::now()));
        });
    }

    fn stop(&self) {
        if let Some(task) = lock(&self.task).take() {
            task.abort();
        }
        self.over(false);
    }
}

/// Says that the answer isn't whole, however its task ended.
struct Ends(Arc<One>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.over(false);
    }
}

#[derive(Default)]
pub struct Makings(Mutex<Vec<Arc<One>>>);

impl Makings {
    fn of(&self, user: &str, id: &str) -> Option<Arc<One>> {
        let all = lock(&self.0);
        all.iter().find(|o| o.user == user && o.id == id).cloned()
    }

    /// Lets the oldest answers go when too many wait. What is still being made stays.
    fn trim(&self) {
        let mut all = lock(&self.0);
        let (mut bytes, mut each) = (0, std::collections::HashMap::new());
        let mut drop_them = Vec::new();
        // Newest first: the list is in the order the requests came.
        for one in all.iter().rev() {
            let held = one.held.borrow();
            let Some((_, at)) = held.end else {
                continue;
            };
            let count = each.entry(one.user.clone()).or_insert(0);
            *count += 1;
            bytes += held.size;
            if at.elapsed() > WAITS || *count > EACH || bytes > ALL {
                drop_them.push(one.clone());
            }
        }
        all.retain(|o| !drop_them.iter().any(|d| Arc::ptr_eq(o, d)));
    }

    /// Ends and forgets one.
    fn remove(&self, user: &str, id: &str) {
        if let Some(one) = self.of(user, id) {
            one.stop();
            lock(&self.0).retain(|o| !Arc::ptr_eq(o, &one));
        }
    }

    /// Everything of someone who is removed.
    pub fn forget(&self, user: &str) {
        lock(&self.0).retain(|o| {
            if o.user == user {
                o.stop();
            }
            o.user != user
        });
    }

    /// The pages that still wait for something to be made for this person, one for each request.
    pub fn under_way(&self, user: &str) -> Vec<String> {
        let all = lock(&self.0);
        let mine = all
            .iter()
            .filter(|o| o.user == user && o.held.borrow().end.is_none());
        mine.map(|o| o.page.clone()).collect()
    }

    fn list(&self, user: &str) -> Vec<Value> {
        self.trim();
        let all = lock(&self.0);
        all.iter()
            .filter(|o| o.user == user)
            .map(|o| {
                json!({ "id": o.id, "page": o.page, "about": o.about,
                        "seconds": o.since.elapsed().as_secs(), "done": o.held.borrow().end.is_some() })
            })
            .collect()
    }

    /// Does the work in a task of its own, and gives its answer as it comes.
    pub async fn run(
        app: Shared,
        user: String,
        named: Named,
        work: impl Future<Output = Response> + Send + 'static,
    ) -> Response {
        let one = Arc::new(One {
            user,
            id: named.id,
            page: named.page,
            about: named.about,
            since: Instant::now(),
            held: watch::Sender::new(Held::default()),
            task: Mutex::default(),
        });
        {
            let mut all = lock(&app.making.0);
            if all.iter().any(|o| o.user == one.user && o.id == one.id) {
                let f = Fail(StatusCode::CONFLICT, "That was asked for already.".into());
                return f.into_response();
            }
            all.push(one.clone());
        }
        let ends = Ends(one.clone());
        let trim = app.clone();
        let task = tokio::spawn(async move {
            let ends = ends;
            let (parts, body) = work.await.into_parts();
            let one = &ends.0;
            one.held
                .send_modify(|h| h.head = Some((parts.status, parts.headers)));
            let mut body = body.into_data_stream();
            loop {
                match body.next().await {
                    Some(Ok(part)) => {
                        if one.held.borrow().size + part.len() > LARGEST {
                            break;
                        }
                        one.held.send_modify(|h| {
                            h.size += part.len();
                            h.parts.push(part);
                        });
                    }
                    Some(Err(_)) => break,
                    None => {
                        one.over(true);
                        break;
                    }
                }
            }
            drop(ends);
            trim.making.trim();
        });
        *lock(&one.task) = Some(task.abort_handle());
        replay(one).await
    }
}

/// The answer from its start, and on as it comes.
async fn replay(one: Arc<One>) -> Response {
    let mut held = one.held.subscribe();
    let head = match held.wait_for(|h| h.head.is_some() || h.end.is_some()).await {
        Ok(h) => h.head.clone(),
        Err(_) => None,
    };
    let Some((status, headers)) = head else {
        return Fail(StatusCode::CONFLICT, "It was stopped.".into()).into_response();
    };
    // The sender lives as long as a reader does.
    let parts = stream::unfold((one, held, 0), |(one, mut held, at)| async move {
        if at == usize::MAX {
            return None;
        }
        let (part, whole) = {
            let h = held
                .wait_for(|h| h.parts.len() > at || h.end.is_some())
                .await
                .ok()?;
            (h.parts.get(at).cloned(), h.end.is_some_and(|e| e.0))
        };
        match part {
            Some(part) => Some((Ok(part), (one, held, at + 1))),
            None if whole => None,
            // Not a whole answer: the connection breaks, so that it doesn't look like one.
            None => Some((Err("the answer was cut off"), (one, held, usize::MAX))),
        }
    });
    let mut r = Response::new(Body::from_stream(parts));
    *r.status_mut() = status;
    *r.headers_mut() = headers;
    r.headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    r
}

/// What is being made for whoever asks, and what waits to be shown.
pub async fn get(State(app): State<Shared>, Someone(who): Someone) -> Json<Value> {
    Json(Value::Array(app.making.list(&who.name)))
}

pub async fn read(
    State(app): State<Shared>,
    Someone(who): Someone,
    Path(id): Path<String>,
) -> Answer<Response> {
    match app.making.of(&who.name, &id) {
        Some(one) => Ok(replay(one).await),
        None => refuse(StatusCode::NOT_FOUND, "halOS doesn't have that any more."),
    }
}

/// Stops it, or says that the page has the answer.
pub async fn remove(
    State(app): State<Shared>,
    Someone(who): Someone,
    Path(id): Path<String>,
) -> Json<Value> {
    app.making.remove(&who.name, &id);
    Json(json!({}))
}
