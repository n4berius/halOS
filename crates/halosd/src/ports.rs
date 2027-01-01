//! No two things on a machine may use the same port. An engine or add-on publishes its port on
//! 127.0.0.1, and halosd listens on every address, which includes 127.0.0.1: whichever starts
//! second fails.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use halos::engine::Engine;

/// Fails when `port` already belongs to something else.
fn take(taken: &mut BTreeMap<u16, String>, port: u16, owner: &str) {
    if let Some(other) = taken.insert(port, owner.into()) {
        assert!(other == owner, "{owner} and {other} both use port {port}");
    }
}

fn read(file: &Path) -> Engine {
    Engine::parse(&fs::read_to_string(file).unwrap()).unwrap()
}

/// The `.json` files of a folder that say which port a program answers on.
fn with_a_port(folder: &Path) -> Vec<Engine> {
    let mut files: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|f| f.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    files.iter().map(|f| read(f)).collect()
}

#[test]
fn everything_has_a_port_of_its_own() {
    let top = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut taken = BTreeMap::new();

    for (port, owner) in [
        (22, "SSH"),
        (80, "the web page"),
        (443, "the web page over HTTPS"),
        (crate::apps::PORT, "paired halOS apps"),
        (crate::pool::PORT, "the link between a lead and its workers"),
        (crate::pool::closed::PORT, "downloads through halOS Nexus"),
        (crate::comfyui::PORT, "the way in to ComfyUI"),
        (halos::second::PORT, "the second model"),
    ] {
        take(&mut taken, port, owner);
    }
    // The add-ons that come with halOS. A new one is found by its file.
    for e in with_a_port(&top.join("crates/halos/src")) {
        take(&mut taken, e.port, &format!("the add-on {}", e.id));
    }
    // The engines, and the older versions that can still be chosen.
    let engines = top.join("engines");
    for e in with_a_port(&engines) {
        take(&mut taken, e.port, &format!("the engine {}", e.id));
        let list = engines.join(format!("versions/{}.list", e.id));
        for version in fs::read_to_string(list).unwrap_or_default().lines() {
            let old = read(&engines.join(format!("versions/{}/{version}.json", e.id)));
            take(&mut taken, old.port, &format!("the engine {}", old.id));
        }
    }
}

/// The test above names what halosd listens on. This one notices a new listener.
#[test]
fn every_listener_is_counted() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut folders = vec![source];
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        for f in fs::read_dir(folder).unwrap() {
            let path = f.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("ports.rs") {
                let text = fs::read_to_string(&path).unwrap();
                for part in text.split("listen(\"").skip(1) {
                    found.push(part.split('"').next().unwrap().to_string());
                }
            }
        }
    }
    found.sort();
    assert_eq!(
        found,
        [
            "HALOS_LISTEN",
            "HALOS_LISTEN_APPS",
            "HALOS_LISTEN_COMFY",
            "HALOS_LISTEN_LINK",
            "HALOS_LISTEN_TLS"
        ],
        "a new listener's port belongs in everything_has_a_port_of_its_own"
    );
}
