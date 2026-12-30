//! The extra that runs ComfyUI, with whatever custom nodes its user adds. Custom nodes are
//! programs written by others, so it has a container and a network of its own: it sees none of
//! halOS's files but its own folders, and can't reach the engines. It does reach the internet and
//! the local network, which adding nodes and models needs.
//!
//! It has no sign-in of its own, so it listens on this machine only. halosd lets admins through.

use std::fmt::Write;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;

use crate::addon;
use crate::engine::Engine;

pub const ID: &str = "comfyui";
pub const CONTAINER: &str = "halos-comfyui";
/// Its own network, with a way out. See image/files/etc/containers/systemd.
pub const NETWORK: &str = "halos-comfyui.network";
/// The port ComfyUI answers on inside the container.
pub const INSIDE: u16 = 8188;
/// Its folders on the models' drive, each mounted on `/data/<name>`. They are mounted one by one,
/// so that nothing in the container can swap one of them for a link to another place.
pub const FOLDERS: [&str; 7] = [
    "custom_nodes",
    "home",
    "input",
    "models",
    "output",
    "temp",
    "user",
];
/// Where packages that custom nodes install go, on `/data/venv`. Many have compiled parts, which
/// can't be loaded from the models' drive: halOS mounts it `noexec`. So they have a volume with the
/// engine account's containers, on a drive that runs programs. Uninstalling ComfyUI keeps it.
pub const VENV: &str = "halos-comfyui-venv";
/// Where they were before, in the models' folder.
pub const OLD_VENV: &str = "venv";
/// Where they are, in the models' folder. No model's id starts with an underscore.
pub const HOME: &str = "_comfyui";
/// Starts it without any custom node, to get back in when one broke it.
pub const SAFE: &str = "--disable-all-custom-nodes";
/// ComfyUI empties its temporary folder when it starts and stops. It can't remove a mounted folder,
/// so it gets one inside: it puts a "temp" of its own in the folder it is given.
const TEMP: [&str; 2] = ["--temp-directory", "/data/temp"];
/// It runs as the container's first program, which ignores SIGTERM. On SIGINT it stops by itself.
pub const STOP_SIGNAL: &str = "SIGINT";

/// What ComfyUI is started with, after what the image passes.
pub fn args(safe: bool) -> Vec<&'static str> {
    let mut args = TEMP.to_vec();
    if safe {
        args.push(SAFE);
    }
    args
}

/// What it is, in the form of an engine file.
pub fn engine() -> Engine {
    // The file is part of the program, so it is read once.
    static OWN: LazyLock<Engine> = LazyLock::new(|| {
        Engine::parse(include_str!("comfyui.json")).expect("halOS's own file is right")
    });
    OWN.clone()
}

/// Whether there is a container to download: none until halOS's file names one.
pub fn published() -> bool {
    !engine().image.ends_with(&"0".repeat(64))
}

/// The unit that runs it, with its folders in `data`.
pub fn quadlet(engine: &Engine, data: &Path, safe: bool) -> Result<String> {
    let mut u = String::new();
    write!(
        u,
        "# Written by halos each time it starts. Changes here are lost.\n\
         [Unit]\n\
         Description=halOS ComfyUI\n\
         StartLimitIntervalSec=900\n\
         StartLimitBurst=3\n\
         \n\
         [Container]\n\
         Image={image}\n\
         Pull=never\n\
         ContainerName={CONTAINER}\n\
         PublishPort=127.0.0.1:{port}:{INSIDE}\n\
         Network={NETWORK}\n\
         User=0\n\
         Group=0\n\
         DropCapability=all\n\
         NoNewPrivileges=true\n\
         ReadOnly=true\n\
         Tmpfs=/run\n\
         ShmSize=8g\n\
         PodmanArgs=--group-add=keep-groups\n\
         PodmanArgs=--stop-signal={STOP_SIGNAL}\n\
         StopTimeout=20\n",
        image = engine.image,
        port = engine.port,
    )?;
    for d in &engine.devices {
        writeln!(u, "AddDevice={d}")?;
    }
    for f in FOLDERS {
        writeln!(u, "Volume={}/{f}:/data/{f}:rw,z", data.display())?;
    }
    writeln!(u, "Volume={VENV}:/data/venv")?;
    writeln!(u, "Exec={}", args(safe).join(" "))?;
    u += "\n[Service]\nRestart=on-failure\nRestartSec=10\nTimeoutStartSec=300\nTimeoutStopSec=40\nSuccessExitStatus=130\n";
    Ok(u)
}

/// Starts it, on an installed system.
pub fn start(data: &Path, safe: bool) -> Result<()> {
    let engine = engine();
    addon::check_devices(&engine)?;
    stop()?;
    addon::start(&engine, CONTAINER, &quadlet(&engine, data, safe)?)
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
    fn custom_nodes_stay_in_a_box_of_their_own() {
        let u = quadlet(&engine(), Path::new("/data/x"), false).unwrap();
        // Only this machine reaches it, over its own network.
        assert!(u.contains("PublishPort=127.0.0.1:8187:8188\n"));
        assert!(u.contains("Network=halos-comfyui.network\n"));
        assert!(!u.contains("halos-engine"));
        for line in [
            "DropCapability=all",
            "NoNewPrivileges=true",
            "ReadOnly=true",
        ] {
            assert!(u.contains(line), "{line}");
        }
        // Nothing of halOS's but its own folders.
        let volumes: Vec<&str> = u.lines().filter(|l| l.starts_with("Volume=")).collect();
        assert_eq!(volumes.len(), FOLDERS.len() + 1);
        let own = |v: &&&str| v.starts_with("Volume=/data/x/");
        assert_eq!(volumes.iter().filter(own).count(), FOLDERS.len());
        // Not on the models' drive: compiled packages couldn't be loaded from there.
        assert!(u.contains("Volume=halos-comfyui-venv:/data/venv\n"));
        assert!(!u.contains(SAFE));
    }

    #[test]
    fn it_stops_cleanly_and_can_empty_its_temporary_folder() {
        let u = quadlet(&engine(), Path::new("/data/x"), false).unwrap();
        assert!(u.contains("PodmanArgs=--stop-signal=SIGINT\n"));
        assert!(u.contains("SuccessExitStatus=130\n"));
        assert!(u.contains("Exec=--temp-directory /data/temp\n"));
        let safe = quadlet(&engine(), Path::new("/data/x"), true).unwrap();
        assert!(safe.contains("Exec=--temp-directory /data/temp --disable-all-custom-nodes\n"));
    }
}
