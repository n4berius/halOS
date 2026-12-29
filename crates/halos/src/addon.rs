//! A program that runs beside the engine that chats, in a small container of its own: audio.cpp for
//! sounds (see `audio`), stable-diffusion.cpp for pictures (see `images`), and ComfyUI, Folding@home
//! and SearXNG. Its settings come with halOS, not from an engine file.

use std::fmt::Write;
use std::path::Path;

use anyhow::{Context, Result};

use crate::engine::{Engine, Model};
use crate::system::{self, MODELS, QUADLETS, as_engine_user, run};
use crate::unit::NETWORK;

/// Only the engine account runs it, and only what halOS publishes reaches it. `own`: lines for
/// `[Container]` that only this program needs.
pub(crate) fn quadlet(
    engine: &Engine,
    container: &str,
    what: &str,
    here: &[&Model],
    own: &str,
    arguments: &[String],
) -> Result<String> {
    let mut u = String::new();
    write!(
        u,
        "# Written by halos each time it starts. Changes here are lost.\n\
         [Unit]\n\
         Description=halOS {what}\n\
         StartLimitIntervalSec=900\n\
         StartLimitBurst=3\n\
         \n\
         [Container]\n\
         Image={image}\n\
         Pull=never\n\
         ContainerName={container}\n\
         PublishPort=127.0.0.1:{port}:{port}\n\
         Network={NETWORK}\n\
         User=0\n\
         Group=0\n\
         DropCapability=all\n\
         NoNewPrivileges=true\n\
         ReadOnly=true\n\
         ReadOnlyTmpfs=false\n\
         Tmpfs=/run\n\
         {own}\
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
    writeln!(u, "Exec={}", arguments.join(" "))?;
    u += "\n[Service]\nRestart=on-failure\nRestartSec=10\nTimeoutStartSec=300\nTimeoutStopSec=40\n";
    Ok(u)
}

fn service(container: &str) -> String {
    format!("{container}.service")
}

/// Fails early and plainly when the machine lacks a device it needs.
pub(crate) fn check_devices(engine: &Engine) -> Result<()> {
    for d in &engine.devices {
        anyhow::ensure!(
            Path::new(d).exists(),
            "this machine has no {d}, which {} needs",
            engine.name
        );
    }
    Ok(())
}

/// Writes its unit and starts it, on an installed system.
pub(crate) fn start(engine: &Engine, container: &str, unit: &str) -> Result<()> {
    system::write_file(
        &Path::new(QUADLETS).join(format!("{container}.container")),
        unit.as_bytes(),
        0o644,
    )?;
    let service = service(container);
    run(as_engine_user("systemctl").args(["--user", "daemon-reload"]))?;
    // After a few failed starts systemd refuses more until told otherwise.
    let _ = run(as_engine_user("systemctl").args(["--user", "reset-failed", &service]));
    run(as_engine_user("systemctl").args(["--user", "start", &service]))
        .with_context(|| format!("{} didn't start", engine.name))?;
    Ok(())
}

pub fn is_running(container: &str) -> bool {
    let state = as_engine_user("systemctl")
        .args(["--user", "is-active", &service(container)])
        .output();
    state.is_ok_and(|o| {
        matches!(
            String::from_utf8_lossy(&o.stdout).trim(),
            "active" | "activating"
        )
    })
}

pub fn stop(container: &str) -> Result<()> {
    let unit = Path::new(QUADLETS).join(format!("{container}.container"));
    if unit.exists() && is_running(container) {
        run(as_engine_user("systemctl").args(["--user", "stop", &service(container)]))?;
    }
    Ok(())
}
