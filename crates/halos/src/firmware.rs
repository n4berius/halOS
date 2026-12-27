//! The name of halOS in the machine's own start menu, which the firmware shows.
//!
//! An install before 0.0.4 is listed there as Fedora, because the loaders are Fedora's. Only the name
//! changes, in place: the entry keeps its number, its place in the order and its path. The folder on
//! the EFI partition stays "fedora", since Fedora's signed GRUB looks for its settings there.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};

use crate::parts;
use crate::system::run;

const VARIABLES: &str = "/sys/firmware/efi/efivars";
const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
/// The kernel puts the variable's own attributes before its content.
const BEFORE: usize = 4;
/// The entry's attributes and the length of its path.
const HEAD: usize = BEFORE + 4 + 2;

/// Renames the entry that starts this system, if it still says Fedora.
pub fn name_entry() -> Result<()> {
    if !Path::new(VARIABLES).exists() {
        return Ok(());
    }
    let Some(efi) = parts::find("halos-efi")? else {
        return Ok(());
    };
    let id = run(Command::new("lsblk").args(["-ndo", "PARTUUID"]).arg(efi))?;
    let part = guid(id.trim()).context("the EFI partition has no usable number")?;
    for f in fs::read_dir(VARIABLES)?.flatten() {
        if !is_entry(&f.file_name().to_string_lossy()) {
            continue;
        }
        if let Some(new) = renamed(&fs::read(f.path())?, &part) {
            // The firmware takes a variable as a whole, so this has to be a single write.
            let mut file = fs::OpenOptions::new().write(true).open(f.path())?;
            let n = file.write(&new)?;
            anyhow::ensure!(n == new.len(), "the firmware took only a part of it");
        }
    }
    Ok(())
}

/// Boot0001 and the like, but not BootOrder.
fn is_entry(name: &str) -> bool {
    name.strip_suffix(GLOBAL)
        .and_then(|n| n.strip_suffix('-'))
        .and_then(|n| n.strip_prefix("Boot"))
        .is_some_and(|n| n.len() == 4 && n.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// A partition's number as the firmware stores it: the first three groups are turned around.
fn guid(text: &str) -> Option<[u8; 16]> {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.is_ascii() {
        return None;
    }
    let mut b = [0; 16];
    for (i, x) in b.iter_mut().enumerate() {
        *x = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    b[..4].reverse();
    b[4..6].reverse();
    b[6..8].reverse();
    Some(b)
}

/// The entry with halOS as its name. None if it isn't Fedora's loader on this partition.
fn renamed(entry: &[u8], part: &[u8; 16]) -> Option<Vec<u8>> {
    let old = utf16("Fedora\0");
    let rest = entry.get(HEAD..)?.strip_prefix(&old[..])?;
    let length = u16::from_le_bytes(entry[HEAD - 2..HEAD].try_into().ok()?);
    let path = rest.get(..length.into())?;
    let has = |what: &[u8]| {
        path.windows(what.len())
            .any(|w| w.eq_ignore_ascii_case(what))
    };
    let here = path.windows(16).any(|w| w == part);
    (here && has(&utf16("\\EFI\\fedora\\")))
        .then(|| [&entry[..HEAD], &utf16("halOS\0"), rest].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PART: &str = "e80f5ca7-36c5-4900-8087-c0069278dcaa";

    fn entry(name: &str, part: &str, file: &str) -> Vec<u8> {
        let mut path = vec![4, 1, 42, 0];
        path.extend([0; 20]);
        path.extend(guid(part).unwrap());
        path.extend([2, 2, 4, 4]);
        path.extend(utf16(file));
        path.extend([0, 0, 0x7f, 0xff, 4, 0]);
        let mut e = vec![7, 0, 0, 0, 1, 0, 0, 0];
        e.extend((path.len() as u16).to_le_bytes());
        e.extend(utf16(name));
        e.extend([0, 0]);
        e.extend(path);
        e.extend(b"more");
        e
    }

    #[test]
    fn a_partitions_number_is_turned_around() {
        let g = guid(PART).unwrap();
        assert_eq!(g[..8], [0xa7, 0x5c, 0x0f, 0xe8, 0xc5, 0x36, 0x00, 0x49]);
        assert_eq!(g[8..10], [0x80, 0x87]);
        assert_eq!(guid("1234-ABCD"), None);
    }

    #[test]
    fn only_the_name_of_this_systems_entry_changes() {
        let part = guid(PART).unwrap();
        let shim = "\\EFI\\fedora\\shimx64.efi";
        let old = entry("Fedora", PART, shim);
        assert_eq!(renamed(&old, &part), Some(entry("halOS", PART, shim)));
        let other = "00000000-36c5-4900-8087-c0069278dcaa";
        for left in [
            entry("halOS", PART, shim),
            entry("Fedora Server", PART, shim),
            entry("Fedora", other, shim),
            entry("Fedora", PART, "\\EFI\\BOOT\\BOOTX64.EFI"),
            old[..30].to_vec(),
            vec![],
        ] {
            assert_eq!(renamed(&left, &part), None);
        }
    }

    #[test]
    fn only_entries_are_looked_at() {
        assert!(is_entry(&format!("Boot000A-{GLOBAL}")));
        for no in ["BootOrder", "BootNext", "Boot00012", "Key0001"] {
            assert!(!is_entry(&format!("{no}-{GLOBAL}")));
        }
        assert!(!is_entry("Boot0001-00000000-93ca-11d2-aa0d-00e098032b8c"));
    }
}
