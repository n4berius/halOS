//! The extra that makes music and sound effects: audio.cpp in a small container of its own, beside
//! the engine that chats. It is no engine of the list: it can't take the chat model's place, and it
//! comes with halOS instead of from an engine file.
//!
//! It runs once somebody asks for a sound, and gives its models' memory back after a while.

use std::fmt::Write;
use std::fs;
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::json;

use crate::engine::{Engine, MUSIC, Model};
use crate::system::{self, ENGINE_ID, MODELS, QUADLETS, RUN, as_engine_user, run};
use crate::unit::NETWORK;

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
    let mut u = String::new();
    write!(
        u,
        "# Written by halos each time it starts. Changes here are lost.\n\
         [Unit]\n\
         Description=halOS music and sound effects\n\
         StartLimitIntervalSec=900\n\
         StartLimitBurst=3\n\
         \n\
         [Container]\n\
         Image={image}\n\
         Pull=never\n\
         ContainerName={CONTAINER}\n\
         PublishPort=127.0.0.1:{port}:{port}\n\
         Network={NETWORK}\n\
         User=0\n\
         Group=0\n\
         DropCapability=all\n\
         NoNewPrivileges=true\n\
         ReadOnly=true\n\
         ReadOnlyTmpfs=false\n\
         Tmpfs=/run\n\
         Volume={settings_file}:{SETTINGS}:ro,z\n\
         PodmanArgs=--group-add=keep-groups\n\
         StopTimeout=20\n",
        image = engine.image,
        port = engine.port,
    )?;
    for w in &engine.writable {
        writeln!(u, "Volume={w}")?;
    }
    for d in &engine.devices {
        writeln!(u, "AddDevice={d}")?;
    }
    for m in here {
        writeln!(u, "Volume={MODELS}/{id}:/models/{id}:ro,z", id = m.id)?;
    }
    writeln!(u, "Exec={}", arguments(SETTINGS).join(" "))?;
    u += "\n[Service]\nRestart=on-failure\nRestartSec=10\nTimeoutStartSec=300\nTimeoutStopSec=40\n";
    Ok(u)
}

fn service() -> String {
    format!("{CONTAINER}.service")
}

/// Starts it with these models, on an installed system.
pub fn start(engine: &Engine, here: &[&Model]) -> Result<()> {
    for d in &engine.devices {
        anyhow::ensure!(
            Path::new(d).exists(),
            "this machine has no {d}, which {} needs",
            engine.name
        );
    }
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
    let unit = quadlet(engine, here, &file.to_string_lossy())?;
    system::write_file(
        &Path::new(QUADLETS).join(format!("{CONTAINER}.container")),
        unit.as_bytes(),
        0o644,
    )?;
    run(as_engine_user("systemctl").args(["--user", "daemon-reload"]))?;
    // After a few failed starts systemd refuses more until told otherwise.
    let _ = run(as_engine_user("systemctl").args(["--user", "reset-failed", &service()]));
    run(as_engine_user("systemctl").args(["--user", "start", &service()]))
        .with_context(|| format!("{} didn't start", engine.name))?;
    Ok(())
}

pub fn is_running() -> bool {
    let state = as_engine_user("systemctl")
        .args(["--user", "is-active", &service()])
        .output();
    state.is_ok_and(|o| {
        matches!(
            String::from_utf8_lossy(&o.stdout).trim(),
            "active" | "activating"
        )
    })
}

pub fn stop() -> Result<()> {
    let unit = Path::new(QUADLETS).join(format!("{CONTAINER}.container"));
    if unit.exists() && is_running() {
        run(as_engine_user("systemctl").args(["--user", "stop", &service()]))?;
    }
    Ok(())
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
