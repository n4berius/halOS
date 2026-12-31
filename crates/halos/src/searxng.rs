//! The extra that searches the web without an account: SearXNG, which asks search sites for the
//! apps that use halOS (see halosd's websearch). It listens on this machine only, in a network of
//! its own, sees none of halOS's files and runs as its own user.

use std::fmt::Write;
use std::fs::Permissions;
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;

use crate::addon;
use crate::engine::Engine;
use crate::system;

pub const ID: &str = "searxng";
pub const CONTAINER: &str = "halos-searxng";
/// Its own network, with a way out. See image/files/etc/containers/systemd.
pub const NETWORK: &str = "halos-searxng.network";
/// The port it answers on inside the container.
pub const INSIDE: u16 = 8080;
/// The image's own unprivileged user, and its program.
pub const USER: u32 = 977;
pub const PROGRAM: &str = "/usr/local/searxng/.venv/bin/granian";
pub const APP: &str = "searx.webapp:app";
pub const SETTINGS: &str = include_str!("searxng.yml");
pub const LIMITER: &str = include_str!("searxng-limiter.toml");
/// SearXNG expects to stand behind a web server that says who is asking, and logs an error when
/// nobody does. It is always this machine.
pub const ASKS_AS: (&str, &str) = ("X-Forwarded-For", "127.0.0.1");
/// Where the settings are written for the container.
const FOLDER: &str = "/run/halos-searxng";

/// What it is, in the form of an engine file.
pub fn engine() -> Engine {
    // The file is part of the program, so it is read once.
    static OWN: LazyLock<Engine> = LazyLock::new(|| {
        Engine::parse(include_str!("searxng.json")).expect("halOS's own file is right")
    });
    OWN.clone()
}

/// The unit that runs it. `secret` signs what it hands out, and is new at each start.
pub fn quadlet(engine: &Engine, folder: &Path, secret: &str) -> Result<String> {
    let mut u = String::new();
    write!(
        u,
        "# Written by halos each time it starts. Changes here are lost.\n\
         [Unit]\n\
         Description=halOS web search\n\
         StartLimitIntervalSec=900\n\
         StartLimitBurst=3\n\
         \n\
         [Container]\n\
         Image={image}\n\
         Pull=never\n\
         ContainerName={CONTAINER}\n\
         PublishPort=127.0.0.1:{port}:{INSIDE}\n\
         Network={NETWORK}\n\
         User={USER}\n\
         Group={USER}\n\
         DropCapability=all\n\
         NoNewPrivileges=true\n\
         ReadOnly=true\n\
         Tmpfs=/tmp\n\
         Tmpfs=/var/cache/searxng\n\
         Environment=SEARXNG_SECRET={secret}\n\
         Environment=GRANIAN_HOST=0.0.0.0\n\
         Volume={folder}/settings.yml:/etc/searxng/settings.yml:ro,z\n\
         Volume={folder}/limiter.toml:/etc/searxng/limiter.toml:ro,z\n\
         Entrypoint={PROGRAM}\n\
         Exec={APP}\n\
         PodmanArgs=--memory=1g\n\
         StopTimeout=10\n\
         \n[Service]\nRestart=on-failure\nRestartSec=10\nTimeoutStartSec=300\nTimeoutStopSec=30\n",
        image = engine.image,
        port = engine.port,
        folder = folder.display(),
    )?;
    Ok(u)
}

/// Starts it, on an installed system.
pub fn start(secret: &str) -> Result<()> {
    let engine = engine();
    let folder = Path::new(FOLDER);
    for (name, text) in [("settings.yml", SETTINGS), ("limiter.toml", LIMITER)] {
        let at = folder.join(name);
        system::write_file(&at, text.as_bytes(), 0o644)?;
        // Podman labels it for SELinux as the engine account, which it may only do with a file of
        // its own. Root's file stops the container before it starts.
        chown(&at, Some(system::ENGINE_ID), Some(system::ENGINE_ID))?;
    }
    std::fs::set_permissions(folder, Permissions::from_mode(0o711))?;
    stop()?;
    addon::start(&engine, CONTAINER, &quadlet(&engine, folder, secret)?)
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
    fn it_runs_locked_down_and_only_this_machine_reaches_it() {
        let u = quadlet(&engine(), Path::new("/run/x"), "abc").unwrap();
        for line in [
            "PublishPort=127.0.0.1:8186:8080\n",
            "Network=halos-searxng.network\n",
            "User=977\n",
            "DropCapability=all\n",
            "NoNewPrivileges=true\n",
            "ReadOnly=true\n",
        ] {
            assert!(u.contains(line), "{line}");
        }
        assert_eq!(u.matches("Volume=").count(), 2);
        assert!(!u.contains("Device"));
    }

    /// What it needs to load its sources without errors. The virtual machine test reads its log.
    #[test]
    fn the_settings_name_the_project_and_leave_out_tor() {
        for line in [
            "  contact_url: https://github.com/n4berius/halOS\n",
            "      - ahmia\n",
            "      - torch\n",
        ] {
            assert!(SETTINGS.contains(line), "{line}");
        }
    }
}
