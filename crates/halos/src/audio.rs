//! The extra that makes music and sound effects: audio.cpp in a small container of its own, beside
//! the engine that chats. It is no engine of the list: it can't take the chat model's place, and it
//! comes with halOS instead of from an engine file.
//!
//! It runs once somebody asks for a sound, and gives its models' memory back after a while.

use std::fs;
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::Path;

use anyhow::Result;
use serde_json::json;

use crate::addon;
use crate::engine::{Engine, MUSIC, Model};
use crate::system::{self, ENGINE_ID, RUN};

/// What downloads and the like call it, where an engine's id goes.
pub const ID: &str = "audio";
pub const CONTAINER: &str = "halos-audio";
/// A model that made nothing for this long leaves memory.
const IDLE_MS: u64 = 5 * 60 * 1000;
/// Where the container finds its settings.
const SETTINGS: &str = "/halos/server.json";

/// What it is and the models it has, in the form of an engine file.
pub fn engine() -> Engine {
    Engine::parse(include_str!("audio.json")).expect("halOS's own file is right")
}

/// audio.cpp's settings for these models. `models` is where their folders are, as the server sees it.
pub fn settings(engine: &Engine, here: &[&Model], models: &str, host: &str) -> String {
    let models: Vec<_> = here
        .iter()
        .map(|m| {
            let music = m.tags.iter().any(|t| t == MUSIC);
            let family = if music {
                "ace_music"
            } else {
                "moss_soundeffect"
            };
            let file = m.files.first().map_or("", |f| f.path.as_str());
            let mut one = json!({
                "id": m.id, "family": family, "task": "gen", "mode": "offline",
                "path": format!("{models}/{}/{file}", m.id),
            });
            if music {
                // Lets go of the language model before the sound is rendered: less memory at once.
                one["session_options"] = json!({ "ace_music.mem_saver_level": "2" });
            }
            one
        })
        .collect();
    let all = json!({
        "host": host, "port": engine.port, "backend": "vulkan", "lazy_load": true,
        "max_loaded_models": 1, "idle_unload_ms": IDLE_MS, "models": models,
    });
    all.to_string()
}

/// The arguments after the image's name.
pub fn arguments(settings: &str) -> [&str; 4] {
    ["server", "--config", settings, "--no-ui"]
}

/// The image would run it as a user of its own, which in a rootless container is neither the engine
/// account nor root: it couldn't read the settings. Container root is the engine account, as for the
/// chat engines, and has no rights beyond it.
fn quadlet(engine: &Engine, here: &[&Model], settings_file: &str) -> Result<String> {
    let own = format!("Volume={settings_file}:{SETTINGS}:ro,z\n");
    let args = arguments(SETTINGS).map(String::from);
    addon::quadlet(
        engine,
        CONTAINER,
        "music and sound effects",
        here,
        &own,
        &args,
    )
}

/// Starts it with these models, on an installed system.
pub fn start(engine: &Engine, here: &[&Model]) -> Result<()> {
    addon::check_devices(engine)?;
    stop()?;
    let dir = Path::new(RUN).join("audio");
    let file = dir.join("server.json");
    // Inside its own network: only what halOS publishes reaches it.
    let text = settings(engine, here, "/models", "0.0.0.0");
    system::write_file(&file, text.as_bytes(), 0o400)?;
    chown(&file, Some(ENGINE_ID), Some(ENGINE_ID))?;
    for d in [Path::new(RUN), &dir] {
        fs::set_permissions(d, fs::Permissions::from_mode(0o711))?;
    }
    addon::start(
        engine,
        CONTAINER,
        &quadlet(engine, here, &file.to_string_lossy())?,
    )
}

pub fn is_running() -> bool {
    addon::is_running(CONTAINER)
}

pub fn stop() -> Result<()> {
    addon::stop(CONTAINER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_container_gets_only_the_models_that_are_here() {
        let e = engine();
        let sfx = [e.model("moss-soundeffect-v2").unwrap()];
        let u = quadlet(&e, &sfx, "/run/halos/audio/server.json").unwrap();
        assert!(u.contains("PublishPort=127.0.0.1:8733:8733\n"));
        assert!(u.contains("Network=halos-engine.network\n"));
        assert!(u.contains("\nUser=0\nGroup=0\n"));
        assert!(u.contains("moss-soundeffect-v2:ro,z") && !u.contains("ace-music"));
        assert!(u.contains("Exec=server --config /halos/server.json --no-ui\n"));
        let s = settings(&e, &sfx, "/models", "0.0.0.0");
        assert!(s.contains(
            "/models/moss-soundeffect-v2/MOSS-SoundEffect-v2-GGUF/moss-soundeffect-v2-q8_0.gguf"
        ));
        let all: Vec<&Model> = e.models.iter().collect();
        assert!(settings(&e, &all, "/models", "0.0.0.0").contains("mem_saver_level"));
    }
}
