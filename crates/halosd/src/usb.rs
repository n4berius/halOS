//! Drives in USB ports, to copy models to and from. halOS never formats one, and runs no model from
//! one: drives for that are internal ones, see drives.rs. A drive is connected only while it is used.

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Mutex;

use anyhow::Result;
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use halos::system::run;
use serde::Serialize;
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, bad, blocking, lock, refuse};
use crate::auth::Admin;
use crate::shares::{Kind, Share};

/// Smaller parts hold what starts a computer, not models.
const SMALLEST: u64 = 500_000_000;

#[derive(Debug, Clone, Serialize)]
pub struct Drive {
    pub id: String,
    pub name: String,
    pub size: u64,
    /// What the file system is called by people.
    pub format: String,
    /// Why halOS can't use it. Empty: it can.
    pub problem: String,
    /// Let go of, and safe to pull out.
    pub ejected: bool,
    #[serde(skip)]
    device: String,
    #[serde(skip)]
    fs: String,
}

/// The drives somebody said to remove, until they are gone.
#[derive(Default)]
pub struct Ejected(Mutex<BTreeSet<String>>);

/// The file system, as people know it, and whether halOS reads it.
fn format(fs: &str) -> (&str, bool) {
    match fs {
        "vfat" => ("FAT32", true),
        "exfat" => ("exFAT", true),
        "ntfs" => ("NTFS", true),
        "ext2" | "ext3" | "ext4" => ("ext4", true),
        "xfs" => ("XFS", true),
        "btrfs" => ("Btrfs", true),
        "crypto_LUKS" | "BitLocker" => ("encrypted", false),
        "apfs" | "hfs" | "hfsplus" => ("Mac", false),
        "" => ("not formatted", false),
        other => (other, false),
    }
}

/// The disk and all its parts.
fn all_of<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    out.push(node);
    for c in node["children"].as_array().into_iter().flatten() {
        all_of(c, out);
    }
}

/// What lsblk says, to the drives halOS offers. `ours`: where halOS itself connects things.
fn pick(list: &Value, ours: &str) -> Vec<Drive> {
    let mut drives = Vec::new();
    for disk in list["blockdevices"].as_array().into_iter().flatten() {
        if disk["type"] != "disk" || disk["tran"] != "usb" {
            continue;
        }
        let mut nodes = Vec::new();
        all_of(disk, &mut nodes);
        let text = |n: &Value, k: &str| n[k].as_str().unwrap_or_default().trim().to_owned();
        // halOS's own start or install stick, and whatever the system has in use, are left alone.
        let taken = nodes.iter().any(|n| {
            let halos = |k: &str| text(n, k).to_lowercase().starts_with("halos");
            let elsewhere = n["mountpoints"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(|m| !m.starts_with(ours));
            halos("partlabel") || halos("label") || elsewhere
        });
        if taken {
            continue;
        }
        let parts = nodes.len() > 1;
        for n in nodes {
            let size = n["size"].as_u64().unwrap_or(0);
            let fs = text(n, "fstype");
            // A disk with parts is its parts.
            if size < SMALLEST || (parts && n["type"] == "disk" && fs.is_empty()) {
                continue;
            }
            let (format, readable) = format(&fs);
            let uuid: String = text(n, "uuid")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            let device = text(n, "path");
            let name = [text(n, "label"), text(disk, "model")]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_else(|| "USB drive".into());
            let readable = readable && !uuid.is_empty();
            drives.push(Drive {
                id: if uuid.is_empty() {
                    format!("usb-{}", device.rsplit('/').next().unwrap_or_default())
                } else {
                    format!("usb-{uuid}")
                },
                name: name.chars().filter(|c| !c.is_control()).collect(),
                size,
                format: format.into(),
                problem: if readable {
                    String::new()
                } else {
                    format!("halOS can't read this drive ({format}). It never formats one. Use a drive formatted as exFAT, NTFS, ext4 or FAT32")
                },
                ejected: false,
                device,
                fs,
            });
        }
    }
    drives
}

fn list(app: &App) -> Result<Vec<Drive>> {
    let out = run(Command::new("lsblk").args([
        "-J",
        "-b",
        "-o",
        "NAME,PATH,TYPE,TRAN,SIZE,MODEL,FSTYPE,LABEL,UUID,PARTLABEL,MOUNTPOINTS",
    ]))?;
    let ours = std::env::var("HALOS_SHARES_DIR").unwrap_or_else(|_| "/run/halos/shares".into());
    let mut drives = pick(&serde_json::from_str(&out)?, &ours);
    let mut ejected = lock(&app.ejected.0);
    // One that was pulled out is new when it comes back.
    ejected.retain(|id| drives.iter().any(|d| d.id == *id));
    for d in &mut drives {
        d.ejected = ejected.contains(&d.id);
    }
    Ok(drives)
}

/// The drive as a place to copy to and from, like a share.
pub fn share(app: &App, id: &str) -> Answer<Share> {
    let drive = list(app)?.into_iter().find(|d| d.id == id);
    let Some(d) = drive.filter(|d| d.problem.is_empty() && !d.ejected) else {
        return refuse(
            StatusCode::NOT_FOUND,
            "That drive isn't plugged in any more.",
        );
    };
    Ok(Share {
        id: d.id,
        kind: Kind::Usb,
        server: d.device,
        folder: d.name,
        user: String::new(),
        password: String::new(),
        domain: String::new(),
        write: true,
        fs: d.fs,
    })
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(json!(list(&app).map_err(bad)?)))).await
}

/// "eject": lets go of a drive so that it can be pulled out. "open": uses it again after all.
pub async fn act(
    State(app): State<Shared>,
    _: Admin,
    UrlPath((id, action)): UrlPath<(String, String)>,
) -> Answer<Json<Value>> {
    blocking(move || {
        match action.as_str() {
            "open" => {
                lock(&app.ejected.0).remove(&id);
            }
            "eject" => {
                share(&app, &id)?;
                let busy = || {
                    refuse(
                        StatusCode::CONFLICT,
                        "Something is being copied. Wait or cancel that first.",
                    )
                };
                if app.jobs.copying_with(&id) {
                    return busy();
                }
                let _one = lock(&app.shares.usb);
                app.shares.close(&id);
                if app.shares.holds(&id) {
                    return busy();
                }
                lock(&app.ejected.0).insert(id);
            }
            _ => return refuse(StatusCode::NOT_FOUND, "halOS doesn't know that action."),
        }
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_drives_that_are_free_are_offered() {
        let part = |path: &str, fs: &str, more: Value| {
            let mut p = json!({ "path": path, "type": "part", "size": 64_000_000_000u64, "fstype": fs, "uuid": "AB12-CD34", "mountpoints": [null] });
            p.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            p
        };
        let disk = |tran: &str, parts: Vec<Value>| json!({ "type": "disk", "tran": tran, "size": 64_000_000_000u64, "model": "Stick", "mountpoints": [null], "children": parts });
        let found = |d: Value| pick(&json!({ "blockdevices": [d] }), "/run/halos/shares");

        let one = found(disk(
            "usb",
            vec![part("/dev/sda1", "exfat", json!({ "label": "MODELS" }))],
        ));
        assert_eq!(
            (one[0].id.as_str(), one[0].name.as_str()),
            ("usb-AB12-CD34", "MODELS")
        );
        assert!(one.len() == 1 && one[0].problem.is_empty() && one[0].format == "exFAT");
        // Ours being connected doesn't hide it.
        let mine = json!({ "mountpoints": ["/run/halos/shares/1a2b"] });
        assert_eq!(
            found(disk("usb", vec![part("/dev/sda1", "vfat", mine)])).len(),
            1
        );
        for (tran, more) in [
            ("nvme", json!({})),
            ("usb", json!({ "partlabel": "halos-live" })),
            ("usb", json!({ "label": "halos-extra" })),
            ("usb", json!({ "mountpoints": ["/run/initramfs/live"] })),
        ] {
            assert!(found(disk(tran, vec![part("/dev/sda1", "ext4", more)])).is_empty());
        }
        let locked = found(disk(
            "usb",
            vec![part("/dev/sda1", "crypto_LUKS", json!({}))],
        ));
        assert!(locked[0].problem.contains("never formats"));
    }
}
