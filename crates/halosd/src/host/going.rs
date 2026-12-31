//! What goes on beside the chat, for the list at the foot of the sidebar. Downloads and updates are
//! under Jobs. An admin sees what the machine does; everybody else only what is made for them.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::app::{App, lock};

/// Asking whether ComfyUI runs starts a program, and every open page asks every two seconds.
const COMFYUI_KEPT: Duration = Duration::from_secs(10);
static COMFYUI: Mutex<Option<(usize, Instant, bool)>> = Mutex::new(None);

fn comfyui_runs(app: &App) -> bool {
    let mut kept = lock(&COMFYUI);
    let key = std::ptr::from_ref(app) as usize;
    match *kept {
        Some((of, at, runs)) if of == key && at.elapsed() < COMFYUI_KEPT => runs,
        _ => {
            let runs = crate::comfyui::offered(app) && crate::comfyui::is_running(app);
            *kept = Some((key, Instant::now(), runs));
            runs
        }
    }
}

/// What one of the pages that make something is busy with.
fn made_on(page: &str) -> Option<(&'static str, &'static str)> {
    match page {
        "pictures" => Some(("Making a picture", "chat/pictures")),
        "sounds" => Some(("Making a sound", "chat/sounds")),
        "mesh" => Some(("Making a 3D model", "chat/3d")),
        "speak" => Some(("Reading aloud", "chat/speech")),
        "transcribe" => Some(("Writing down speech", "chat/speech")),
        // A chat reply shows where it is written.
        _ => None,
    }
}

pub fn list(app: &App, user: &str, admin: bool) -> Vec<Value> {
    let row = |name: &str, what: &str, page: &str, part: Option<f64>| json!({ "name": name, "what": what, "page": page, "part": part });
    let mut out = Vec::new();
    if admin {
        if let Some(part) = crate::folding::working(app) {
            let what = format!("{} %", (part * 100.0).floor());
            out.push(row("Folding@home", &what, "settings/folding", Some(part)));
        }
        if let Some(name) = crate::agentworld::playing(app) {
            let what = if name.is_empty() {
                "Playing".to_owned()
            } else {
                format!("{name} is playing")
            };
            out.push(row("Agent World", &what, "chat/agentworld", None));
        }
        if comfyui_runs(app) {
            out.push(row("ComfyUI", "Running", "chat/comfyui", None));
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for page in app.making.under_way(user) {
        if let Some((name, to)) = made_on(&page)
            && !seen.contains(&name)
        {
            seen.push(name);
            out.push(row(name, "For you", to, None));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_page_that_makes_something_is_named_and_chat_is_not() {
        for page in ["pictures", "sounds", "mesh", "speak", "transcribe"] {
            assert!(made_on(page).is_some(), "{page}");
        }
        assert_eq!(made_on("chat"), None);
    }
}
