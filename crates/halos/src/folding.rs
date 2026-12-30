//! The extra that runs the Folding@home client, which lends the graphics chip to research while the
//! machine is idle. The client downloads programs of its own and runs them, so it has a container
//! and a network of its own: it sees one folder, its own, and reaches the internet but not the
//! engines, this machine or the local network (see images/folding/start.sh).
//!
//! It is controlled over a port that is published on this machine only. halosd starts it when
//! nobody uses the machine and stops it as soon as somebody does.

use std::fmt::Write;
use std::sync::LazyLock;

use anyhow::Result;

use crate::addon;
use crate::engine::Engine;

pub const ID: &str = "folding";
pub const CONTAINER: &str = "halos-folding";
/// Its own network, with a way out. See image/files/etc/containers/systemd.
pub const NETWORK: &str = "halos-folding.network";
/// Where the client is controlled, inside the container and on this machine.
pub const PORT: u16 = 7396;
/// Where its folder used to be, on the models' drive. That drive runs no programs, so the ones the
/// client downloads couldn't start there. No model's id starts with an underscore.
pub const HOME: &str = "_folding";
/// Its folder: a volume with the engine account's containers, on a drive that runs programs.
pub const VOLUME: &str = "halos-folding";

/// What it is, in the form of an engine file.
pub fn engine() -> Engine {
    // The file is part of the program, so it is read once.
    static OWN: LazyLock<Engine> = LazyLock::new(|| {
        Engine::parse(include_str!("folding.json")).expect("halOS's own file is right")
    });
    OWN.clone()
}

/// Whether there is a container to download: none until halOS's file names one.
pub fn published() -> bool {
    !engine().image.ends_with(&"0".repeat(64))
}

/// The unit that runs it. halosd alone starts it: it has no `[Install]`.
pub fn quadlet(engine: &Engine) -> Result<String> {
    let mut u = String::new();
    write!(
        u,
        "# Written by halos each time it starts. Changes here are lost.\n\
         [Unit]\n\
         Description=halOS Folding@home\n\
         StartLimitIntervalSec=900\n\
         StartLimitBurst=20\n\
         \n\
         [Container]\n\
         Image={image}\n\
         Pull=never\n\
         ContainerName={CONTAINER}\n\
         PublishPort=127.0.0.1:{PORT}:{PORT}\n\
         Network={NETWORK}\n\
         User=0\n\
         Group=0\n\
         DropCapability=all\n\
         AddCapability=NET_ADMIN SETPCAP\n\
         NoNewPrivileges=true\n\
         ReadOnly=true\n\
         Tmpfs=/run\n\
         PodmanArgs=--group-add=keep-groups --memory=8g --cpu-shares=128\n\
         StopTimeout=10\n\
         Volume={VOLUME}:/data\n",
        image = engine.image,
    )?;
    for d in &engine.devices {
        writeln!(u, "AddDevice={d}")?;
    }
    u += "\n[Service]\nTimeoutStartSec=120\nTimeoutStopSec=30\n";
    Ok(u)
}

/// Starts it, on an installed system.
pub fn start() -> Result<()> {
    let engine = engine();
    addon::check_devices(&engine)?;
    addon::start(&engine, CONTAINER, &quadlet(&engine)?)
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
    fn the_client_stays_in_a_box_of_its_own() {
        let u = quadlet(&engine()).unwrap();
        // Only this machine reaches it, over its own network.
        assert!(u.contains("PublishPort=127.0.0.1:7396:7396\n"));
        assert!(u.contains("Network=halos-folding.network\n"));
        assert!(!u.contains("halos-engine"));
        for line in [
            "DropCapability=all",
            "NoNewPrivileges=true",
            "ReadOnly=true",
        ] {
            assert!(u.contains(line), "{line}");
        }
        // Only what the image needs to close the local networks before it gives everything up.
        assert!(u.contains("AddCapability=NET_ADMIN SETPCAP\n"));
        // Nothing of halOS's but its own folder, and it never starts by itself.
        assert_eq!(u.matches("Volume=").count(), 1);
        // Not on the models' drive: nothing can be started from there.
        assert!(u.contains("Volume=halos-folding:/data\n"));
        assert!(!u.contains("/var/lib/halos"));
        assert!(!u.contains("[Install]"));
    }
}
