//! Who is next when the engine is busy. The engine writes a few answers at a time and takes the
//! others in the order they came. So halOS holds back what the engine has no room for, and lets
//! higher presets go ahead: each step of a preset counts like a minute of waiting. Nobody waits
//! forever that way, because whoever comes minutes later is always behind.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::app::{App, lock};

/// What one step of a preset is worth, in milliseconds of waiting.
const STEP_MS: u64 = 60_000;
/// As long as the engines let a request wait.
const PATIENCE: Duration = Duration::from_secs(3600);

struct Waits {
    /// The lowest is next.
    order: u64,
    call: oneshot::Sender<Place>,
}

#[derive(Default)]
struct Now {
    /// Requests that the engine has.
    inside: usize,
    /// In the order they came.
    waiting: Vec<Waits>,
}

#[derive(Default)]
pub struct Line(Mutex<Now>);

impl Line {
    pub fn waiting(&self) -> usize {
        let now = lock(&self.0);
        now.waiting.iter().filter(|w| !w.call.is_closed()).count()
    }
}

/// A place in the engine, until this goes. Then the next one gets it.
pub struct Place(Option<Arc<App>>);

impl Drop for Place {
    fn drop(&mut self) {
        // Without its app it is no place.
        let Some(mut app) = self.0.take() else { return };
        loop {
            let next = {
                let mut now = lock(&app.line.0);
                let all = now.waiting.iter().enumerate();
                let Some((i, _)) = all.min_by_key(|(_, w)| w.order) else {
                    now.inside -= 1;
                    return;
                };
                now.waiting.remove(i)
            };
            // Whoever gave up doesn't take it.
            match next.call.send(Place(Some(app))) {
                Ok(()) => return,
                Err(mut back) => match back.0.take() {
                    Some(a) => app = a,
                    None => return,
                },
            }
        }
    }
}

/// Waits until the engine has room. It answers `room` requests at a time. None: it took too long.
pub async fn enter(app: &Arc<App>, room: usize, rank: u64, at_ms: u64) -> Option<Place> {
    let called = {
        let mut now = lock(&app.line.0);
        if now.inside < room {
            now.inside += 1;
            return Some(Place(Some(app.clone())));
        }
        let (call, called) = oneshot::channel();
        let order = at_ms.saturating_sub(rank * STEP_MS);
        now.waiting.push(Waits { order, call });
        called
    };
    tokio::time::timeout(PATIENCE, called).await.ok()?.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_higher_preset_goes_ahead_but_not_forever() {
        let app = crate::idle::test_app("line");
        let first = enter(&app, 1, 0, 0).await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let min = STEP_MS;
        let start = 10 * min;
        for (n, (name, rank, at)) in [
            ("standard", 0, start),
            ("max, much later", 3, start + 3 * min + 2),
            ("max", 3, start + min),
            ("gone", 3, start),
            ("pro", 1, start + min / 2),
            ("standard, later", 0, start + 1),
        ]
        .into_iter()
        .enumerate()
        {
            let (app, tx) = (app.clone(), tx.clone());
            let t = tokio::spawn(async move {
                let place = enter(&app, 1, rank, at).await.unwrap();
                tx.send(name).unwrap();
                drop(place);
            });
            while lock(&first.0.as_ref().unwrap().line.0).waiting.len() <= n {
                tokio::task::yield_now().await;
            }
            if name == "gone" {
                t.abort();
                let _ = t.await;
            }
        }
        assert_eq!(app.line.waiting(), 5);
        drop((first, tx));
        let mut order = Vec::new();
        while let Some(name) = rx.recv().await {
            order.push(name);
        }
        let want = [
            "max",
            "pro",
            "standard",
            "standard, later",
            "max, much later",
        ];
        assert_eq!(order, want);
        while lock(&app.line.0).inside > 0 {
            tokio::task::yield_now().await;
        }
        assert_eq!(app.line.waiting(), 0);
    }
}
