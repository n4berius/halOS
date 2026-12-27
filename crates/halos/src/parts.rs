//! halOS's partitions. They are found by their names, such as halos-models. Any drive can name its
//! parts like that, so a name counts only on the right drive: on an installed system the one that
//! the system runs from, and otherwise one that is built into the machine, as installer/plan picks
//! them. A name that two such parts have counts for neither.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::system::run;
use crate::{live, model};

/// A drive for models has one part, with this and its id as the name.
pub const EXTRA: &str = "halos-extra-";

/// What lsblk says: every drive, with its parts under it.
fn list() -> Result<Value> {
    let columns = "NAME,PATH,TYPE,TRAN,RM,RO,PARTLABEL";
    let out = run(Command::new("lsblk").args(["-J", "-o", columns]))?;
    let mut list: Value = serde_json::from_str(&out)?;
    // lsblk doesn't tell storage that is soldered on (eMMC) from a memory card: the kernel does.
    for drive in list["blockdevices"].as_array_mut().into_iter().flatten() {
        let name = drive["name"].as_str().unwrap_or_default();
        if name.starts_with("mmcblk") {
            let kind = fs::read_to_string(format!("/sys/block/{name}/device/type"));
            drive["kind"] = kind.map(|k| k.trim().to_owned()).ok().into();
        }
    }
    Ok(list)
}

/// A drive and everything on it.
fn all_of<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    out.push(node);
    for c in node["children"].as_array().into_iter().flatten() {
        all_of(c, out);
    }
}

/// Built into the machine: not in a USB port or a card slot, not removable and not read-only.
fn built_in(drive: &Value) -> bool {
    let no = |v: &Value| *v == false || *v == "0";
    let name = drive["name"].as_str().unwrap_or_default();
    drive["type"] == "disk"
        && drive["tran"] != "usb"
        && no(&drive["rm"])
        && no(&drive["ro"])
        && !["zram", "ram", "loop", "sr", "fd"]
            .iter()
            .any(|p| name.starts_with(p))
        && (!name.starts_with("mmcblk") || drive["kind"] == "MMC")
}

/// The name and path of each part on the drives that count.
fn parts_on<'a>(
    list: &'a Value,
    counts: impl Fn(&'a Value, &[&'a Value]) -> bool,
) -> Vec<(&'a str, &'a str)> {
    let mut parts = Vec::new();
    for drive in list["blockdevices"].as_array().into_iter().flatten() {
        let mut nodes = Vec::new();
        all_of(drive, &mut nodes);
        if counts(drive, &nodes) {
            parts.extend(
                nodes
                    .iter()
                    .filter_map(|n| Some((n["partlabel"].as_str()?, n["path"].as_str()?))),
            );
        }
    }
    parts
}

/// The one part with this name.
fn one(parts: &[(&str, &str)], name: &str) -> Result<Option<PathBuf>> {
    let mut found = parts.iter().filter(|(n, _)| *n == name);
    let first = found.next().map(|(_, path)| PathBuf::from(path));
    ensure!(
        found.next().is_none(),
        "two parts are named {name}, so halOS uses neither. Remove or erase one of those drives"
    );
    Ok(first)
}

/// `system`: the part that the installed system is on. None: halOS runs without being installed.
fn pick(list: &Value, system: Option<&str>, name: &str) -> Result<Option<PathBuf>> {
    let parts = match system {
        // The drive the system runs from, however it is connected.
        Some(root) => {
            let parts = parts_on(list, |_, nodes| nodes.iter().any(|n| n["path"] == root));
            ensure!(
                !parts.is_empty(),
                "halOS couldn't tell which drive it runs from"
            );
            parts
        }
        None => parts_on(list, |drive, _| built_in(drive)),
    };
    one(&parts, name)
}

/// The part that holds the installed system.
fn system_part() -> Result<String> {
    let source = run(Command::new("findmnt").args(["-nvo", "SOURCE", "/sysroot"]))
        .context("halOS couldn't tell which drive it runs from")?;
    let path = fs::canonicalize(source.lines().last().unwrap_or_default().trim())
        .context("halOS couldn't tell which drive it runs from")?;
    Ok(path.to_string_lossy().into_owned())
}

/// Whether any drive has a part with this name, wherever the drive is.
fn anywhere(list: &Value, name: &str) -> bool {
    parts_on(list, |_, _| true).iter().any(|(n, _)| *n == name)
}

/// halOS's own part with this name, such as "halos-models". None: there is none where it counts.
pub fn find(name: &str) -> Result<Option<PathBuf>> {
    let list = list()?;
    if !anywhere(&list, name) {
        return Ok(None);
    }
    let system = if live::is_live() {
        None
    } else {
        Some(system_part()?)
    };
    pick(&list, system.as_deref(), name)
}

/// The drives for models in the machine, by id: each one's part, or why it isn't used.
pub fn extras() -> Result<Vec<(String, Result<PathBuf>)>> {
    Ok(extras_in(&list()?))
}

fn extras_in(list: &Value) -> Vec<(String, Result<PathBuf>)> {
    let parts = parts_on(list, |drive, _| built_in(drive));
    let ids: BTreeSet<&str> = parts
        .iter()
        .filter_map(|(name, _)| name.strip_prefix(EXTRA))
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit()))
        .collect();
    ids.into_iter()
        .filter_map(|id| {
            let part = one(&parts, &format!("{EXTRA}{id}")).transpose()?;
            Some((id.to_owned(), part))
        })
        .collect()
}

/// The part with the halOS image on the USB drive that this start came from. None: the start wasn't
/// from one, or it was unplugged, and an install gets the image from the network then.
pub fn stick_image() -> Result<Option<PathBuf>> {
    carried(&list()?, &fs::read_to_string("/proc/cmdline")?)
}

/// The part counts only on a drive that has the system's part too, and only with the content that
/// the drive was made with: netboot/usb puts its hash on the kernel's command line.
fn carried(list: &Value, cmdline: &str) -> Result<Option<PathBuf>> {
    let words = || cmdline.split_whitespace();
    if !words().any(|w| w == "root=live:PARTLABEL=halos-live") {
        return Ok(None);
    }
    let images: Vec<&str> = parts_on(list, |_, nodes| {
        nodes.iter().any(|n| n["partlabel"] == "halos-live")
    })
    .into_iter()
    .filter(|(name, _)| *name == "halos-image")
    .map(|(_, path)| path)
    .collect();
    if images.is_empty() {
        return Ok(None);
    }
    eprintln!("Checking the halOS image on the USB drive. This takes a moment.");
    let want = words().find_map(|w| w.strip_prefix("halos.image_sha256="));
    let as_made = |path: &&str| {
        want.is_some_and(|want| model::sha256_of(path.as_ref()).is_ok_and(|got| got == want))
    };
    images
        .into_iter()
        .find(as_made)
        .map(|path| Some(path.into()))
        .context(
            "the halOS image on the USB drive isn't the one the drive was made with. Nothing on \
             any disk was changed. Write the drive again, or unplug it to install from the internet",
        )
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::system::{hex, random_hex};

    /// A drive as lsblk shows it: how it is connected, and the names of its parts.
    fn drive(name: &str, tran: &str, removable: bool, parts: &[&str]) -> Value {
        let children: Vec<Value> = parts
            .iter()
            .enumerate()
            .map(|(i, label)| {
                let part = format!("{name}{}", i + 1);
                json!({ "name": part, "path": format!("/dev/{part}"), "type": "part", "partlabel": label })
            })
            .collect();
        json!({ "name": name, "path": format!("/dev/{name}"), "type": "disk", "tran": tran,
                "rm": removable, "ro": false, "partlabel": null, "children": children })
    }

    fn machine(drives: &[Value]) -> Value {
        json!({ "blockdevices": drives })
    }

    const HALOS: [&str; 5] = [
        "halos-efi",
        "halos-boot",
        "halos-root",
        "halos-secure",
        "halos-models",
    ];

    fn found(list: &Value, system: Option<&str>, name: &str) -> Option<String> {
        pick(list, system, name)
            .unwrap()
            .map(|p| p.display().to_string())
    }

    #[test]
    fn without_an_install_only_a_built_in_drive_counts() {
        let others = [
            drive("sda", "usb", false, &HALOS),
            drive("sdb", "sata", true, &HALOS),
            drive("loop0", "", false, &HALOS),
            // A card, which some readers call fixed.
            drive("mmcblk0p", "mmc", false, &HALOS),
        ];
        for other in others.clone() {
            assert_eq!(found(&machine(&[other]), None, "halos-models"), None);
        }
        // Beside them, the built-in one is the one, whatever came first.
        let mut all = others.to_vec();
        all.push(drive("nvme0n1p", "nvme", false, &HALOS));
        assert_eq!(
            found(&machine(&all), None, "halos-models").as_deref(),
            Some("/dev/nvme0n1p5")
        );
        assert_eq!(
            found(&machine(&all), None, "halos-secure").as_deref(),
            Some("/dev/nvme0n1p4")
        );
        // Disks of virtual machines say "virtio", or nothing.
        for tran in [json!("virtio"), json!(null)] {
            let mut vm = drive("vda", "", false, &HALOS);
            vm["tran"] = tran;
            assert_eq!(
                found(&machine(&[vm]), None, "halos-secure").as_deref(),
                Some("/dev/vda4")
            );
        }
        // Storage soldered onto the board looks like a card, and isn't one.
        for (kind, counts) in [("MMC", true), ("SD", false)] {
            let mut soldered = drive("mmcblk0p", "mmc", false, &HALOS);
            soldered["kind"] = json!(kind);
            let part = found(&machine(&[soldered]), None, "halos-models");
            assert_eq!(part.is_some(), counts, "{kind}");
        }
        // Older lsblk says "0" and "1".
        let mut old = drive("sda", "sata", false, &HALOS);
        (old["rm"], old["ro"]) = (json!("0"), json!("0"));
        assert!(found(&machine(&[old.clone()]), None, "halos-models").is_some());
        old["rm"] = json!("1");
        assert!(found(&machine(&[old]), None, "halos-models").is_none());
    }

    #[test]
    fn two_parts_of_one_name_count_for_neither() {
        let two = machine(&[
            drive("sda", "sata", false, &HALOS),
            drive("sdb", "sata", false, &["halos-models"]),
        ]);
        let why = pick(&two, None, "halos-models").unwrap_err().to_string();
        assert!(why.starts_with("two parts are named halos-models"), "{why}");
        assert!(found(&two, None, "halos-secure").is_some());
    }

    #[test]
    fn an_installed_system_takes_its_own_drives_parts() {
        let list = machine(&[
            drive("sda", "usb", false, &HALOS),
            drive("sdb", "sata", false, &HALOS),
            drive("vda", "virtio", false, &HALOS),
        ]);
        for name in ["halos-secure", "halos-models", "halos-efi"] {
            let part = found(&list, Some("/dev/vda3"), name).unwrap();
            assert!(part.starts_with("/dev/vda"), "{part}");
        }
        // The drive moved to another machine, or into a USB case: it is still the system's.
        assert_eq!(
            found(&list, Some("/dev/sda3"), "halos-secure").as_deref(),
            Some("/dev/sda4")
        );
        // What the system's drive doesn't have isn't taken from another one.
        let without = machine(&[
            drive("vda", "virtio", false, &["halos-root"]),
            drive("vdb", "virtio", false, &["halos-secure"]),
        ]);
        assert_eq!(found(&without, Some("/dev/vda1"), "halos-secure"), None);
        // Not knowing the system's drive is no reason to take another.
        assert!(pick(&without, Some("/dev/sdz3"), "halos-secure").is_err());
    }

    #[test]
    fn drives_for_models_are_built_in_and_one_of_a_kind() {
        let list = machine(&[
            drive("sda", "usb", false, &["halos-extra-0a1b"]),
            drive("sdb", "sata", true, &["halos-extra-0c2d"]),
            drive(
                "vdb",
                "virtio",
                false,
                &[
                    "halos-extra-1111",
                    "halos-extra-",
                    "halos-extra-../x",
                    "halos-models",
                ],
            ),
            drive("vdc", "virtio", false, &["halos-extra-2222"]),
            drive("vdd", "virtio", false, &["halos-extra-2222"]),
            drive("sdc", "usb", false, &["halos-extra-1111"]),
        ]);
        let found: Vec<(String, Option<PathBuf>)> = extras_in(&list)
            .into_iter()
            .map(|(id, part)| (id, part.ok()))
            .collect();
        assert_eq!(
            found,
            [
                ("1111".to_owned(), Some(PathBuf::from("/dev/vdb1"))),
                ("2222".to_owned(), None),
            ]
        );
    }

    #[test]
    fn an_install_takes_only_the_start_drives_own_image() {
        let dir = std::env::temp_dir().join(format!("halos-s-{}", random_hex(6).unwrap()));
        fs::create_dir_all(&dir).unwrap();
        // Files stand in for the parts.
        let (made, other) = (dir.join("made"), dir.join("other"));
        fs::write(&made, "the image").unwrap();
        fs::write(&other, "another").unwrap();
        let stick = |name: &str, image: &std::path::Path, live: bool| {
            let mut d = drive(name, "usb", false, &["halos-live", "halos-image"]);
            if !live {
                d["children"][0]["partlabel"] = json!("data");
            }
            d["children"][1]["path"] = json!(image.to_str().unwrap());
            d
        };
        let cmdline = format!(
            "root=live:PARTLABEL=halos-live rd.live.ram=1 halos.image_sha256={} halos.live",
            hex(&Sha256::digest("the image"))
        );
        let taken = |drives: &[Value], cmdline: &str| carried(&machine(drives), cmdline);

        let ours = stick("sda", &made, true);
        assert_eq!(
            taken(std::slice::from_ref(&ours), &cmdline).unwrap(),
            Some(made.clone())
        );
        // A network start doesn't use a drive that is plugged in by chance.
        let network = "root=live:http://x/rootfs.squashfs halos.live";
        assert_eq!(taken(std::slice::from_ref(&ours), network).unwrap(), None);
        // Unplugged: the image comes from the network, also with another drive of that name here.
        assert_eq!(taken(&[], &cmdline).unwrap(), None);
        assert_eq!(
            taken(&[stick("sdb", &other, false)], &cmdline).unwrap(),
            None
        );
        // Of two, the one that has what the start drive was made with, in either order.
        let second = stick("sdb", &other, true);
        for both in [
            [ours.clone(), second.clone()],
            [second.clone(), ours.clone()],
        ] {
            assert_eq!(taken(&both, &cmdline).unwrap(), Some(made.clone()));
        }
        // Another content stops the install, and so does a start without the hash.
        let why = taken(&[second], &cmdline).unwrap_err().to_string();
        assert!(why.contains("isn't the one"), "{why}");
        assert!(taken(&[ours], "root=live:PARTLABEL=halos-live halos.live").is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
