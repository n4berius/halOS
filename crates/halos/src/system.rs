//! Where things live, and small helpers to run programs and write files.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, lchown};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// The account the engines run as. It can't log in and isn't an admin.
pub const ENGINE_USER: &str = "halos-engine";
pub const ENGINE_ID: u32 = 970;
pub const ADMIN: &str = "halos_admin";

pub const SECURE: &str = "/var/lib/halos/secure";
pub const MODELS: &str = "/var/lib/halos/models";
pub const RUN: &str = "/run/halos";
/// Podman reads unit files for the engine account here. Only root can write them.
pub const QUADLETS: &str = "/etc/containers/systemd/users/970";

/// Engine files the user added. In the encrypted area, so they survive a reinstall.
pub const ADDED_ENGINES: &str = "/var/lib/halos/secure/engines";

/// Added files come first: a newer engine doesn't have to wait for a new halOS.
pub fn engine_dirs() -> Vec<PathBuf> {
    vec![ADDED_ENGINES.into(), "/usr/share/halos/engines".into()]
}

pub fn memory_gib() -> u64 {
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    parse_memory_gib(&info)
}

/// Memory the firmware keeps for graphics only, which the rest of the system never sees. 0 when
/// the graphics driver doesn't say.
pub fn graphics_memory_gib() -> u64 {
    graphics_memory_in(Path::new("/sys/class/drm"))
}

fn graphics_memory_in(drm: &Path) -> u64 {
    let bytes = (0..4).find_map(|n| {
        let f = drm.join(format!("card{n}/device/mem_info_vram_total"));
        fs::read_to_string(f).ok()?.trim().parse::<u64>().ok()
    });
    // To the nearest GiB: 512 MiB, the smallest there is, counts as none.
    bytes.map_or(0, |b| (b + (1 << 29) - 1) >> 30)
}

fn parse_memory_gib(info: &str) -> u64 {
    info.lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|l| l.trim().trim_end_matches(" kB").parse::<u64>().ok())
        .map_or(0, |kb| kb / 1024 / 1024)
}

pub fn require_root() -> Result<()> {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        bail!("run this with sudo");
    }
    Ok(())
}

pub fn is_mounted(path: &str) -> bool {
    fs::read_to_string("/proc/self/mounts")
        .is_ok_and(|m| m.lines().any(|l| l.split(' ').nth(1) == Some(path)))
}

/// Runs a program and fails with its own words if it fails.
pub fn run(cmd: &mut Command) -> Result<String> {
    run_with_input(cmd, None)
}

pub fn run_with_input(cmd: &mut Command, input: Option<&[u8]>) -> Result<String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("couldn't start {name}"))?;
    if let (Some(data), Some(mut pipe)) = (input, child.stdin.take()) {
        // A program that fails early closes its input; its exit code says why.
        let _ = pipe.write_all(data);
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{name} failed: {}", err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A program run as the engine account, with that account's own service manager and Podman.
pub fn as_engine_user(program: &str) -> Command {
    let mut c = Command::new(program);
    c.uid(ENGINE_ID)
        .gid(ENGINE_ID)
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/usr/sbin")
        .env("HOME", "/var/lib/halos-engine")
        .env("USER", ENGINE_USER)
        .env("XDG_RUNTIME_DIR", format!("/run/user/{ENGINE_ID}"))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path=/run/user/{ENGINE_ID}/bus"),
        );
    c
}

/// Gives up root for the rest of this program, for work on the engine account's files.
pub fn become_engine_user() -> Result<()> {
    // SAFETY: plain system calls; the null pointer goes with a length of 0.
    let failed = unsafe {
        libc::setgroups(0, std::ptr::null()) != 0
            || libc::setgid(ENGINE_ID) != 0
            || libc::setuid(ENGINE_ID) != 0
    };
    if failed {
        return Err(std::io::Error::last_os_error()).context("couldn't become the engine account");
    }
    Ok(())
}

/// Runs `f` with the file rights of an account: what it makes is that account's, and it opens only
/// what that account may. Only this thread changes, and only for files, so programs that it starts
/// are root's still. Does nothing for a program that isn't root's.
pub fn as_user<T>(uid: u32, gid: u32, f: impl FnOnce() -> T) -> T {
    struct Back(u32, u32);
    impl Drop for Back {
        fn drop(&mut self) {
            // SAFETY: plain system calls on this thread's own ids. The user first: that also
            // brings root's file rights back.
            unsafe {
                libc::setfsuid(self.0);
                libc::setfsgid(self.1);
            }
        }
    }
    // SAFETY: as above. Each call answers with the id from before.
    let _back = unsafe {
        let gid = libc::setfsgid(gid);
        Back(libc::setfsuid(uid) as u32, gid as u32)
    };
    f()
}

/// The same, as whoever owns `dir`. halOS uses it where it writes in a folder that another account
/// can write too: a link planted there then leads nowhere that the account couldn't go itself.
/// `dir` has to be a place that the account can't swap for another.
pub fn as_owner<T>(dir: &Path, f: impl FnOnce() -> T) -> T {
    match fs::metadata(dir) {
        Ok(m) if m.uid() != 0 => as_user(m.uid(), m.gid(), f),
        _ => f(),
    }
}

/// Opens a folder, but not through a link.
pub fn open_folder(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

/// A way into an open folder that leads there whatever happens to its name meanwhile.
pub fn within(folder: &File) -> PathBuf {
    Path::new("/proc/self/fd").join(folder.as_raw_fd().to_string())
}

/// Gives `path`, which is in `root`, and all in it to an account. Nothing below `root` is followed:
/// a link changes owner itself, and leads nowhere. Names in `keep`, right in `path`, stay as they
/// are.
pub fn give(root: &Path, path: &Path, uid: u32, gid: u32, keep: &[&str]) -> std::io::Result<()> {
    fn all(folder: &File, uid: u32, gid: u32, keep: &[&str]) -> std::io::Result<()> {
        let here = within(folder);
        for e in fs::read_dir(&here)? {
            let e = e?;
            if keep.iter().any(|k| e.file_name() == *k) {
                continue;
            }
            let at = here.join(e.file_name());
            lchown(&at, Some(uid), Some(gid))?;
            if e.file_type()?.is_dir() {
                all(&open_folder(&at)?, uid, gid, &[])?;
            }
        }
        Ok(())
    }
    let below = path.strip_prefix(root).map_err(std::io::Error::other)?;
    // A ".." would lead out of `root` without being a link.
    if !below
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(std::io::Error::other("not a path inside the folder"));
    }
    let mut folder = File::open(root)?;
    let mut parts: Vec<_> = below.components().collect();
    let Some(last) = parts.pop() else {
        return all(&folder, uid, gid, keep);
    };
    for p in parts {
        folder = open_folder(&within(&folder).join(p))?;
    }
    let at = within(&folder).join(last);
    lchown(&at, Some(uid), Some(gid))?;
    if fs::symlink_metadata(&at)?.is_dir() {
        all(&open_folder(&at)?, uid, gid, keep)?;
    }
    Ok(())
}

/// Replaces a file in one step, so a power cut leaves the old one or the new one.
pub fn write_file(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let dir = path.parent().context("no folder")?;
    fs::create_dir_all(dir)?;
    let name = path.file_name().context("no file name")?.to_string_lossy();
    let tmp = dir.join(format!(".{name}.new"));
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)?;
    f.set_permissions(fs::Permissions::from_mode(mode))?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub fn random_hex(bytes: usize) -> Result<String> {
    use std::io::Read;
    let mut buf = vec![0u8; bytes];
    fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(hex(&buf))
}

/// The bytes that `hex` wrote. None: something in the text isn't one of its digits.
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only as root: the ids of another account can't be taken otherwise.
    #[test]
    fn a_planted_link_leads_nowhere_the_account_cant_go() {
        // SAFETY: a plain system call.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let top = std::env::temp_dir().join(format!("halos-give-{}", random_hex(6).unwrap()));
        let (theirs, roots) = (top.join("theirs"), top.join("roots"));
        fs::create_dir_all(theirs.join("a/b")).unwrap();
        fs::create_dir_all(&roots).unwrap();
        fs::write(roots.join("file"), "x").unwrap();
        fs::write(theirs.join("a/b/old"), "x").unwrap();
        fs::write(theirs.join("a/kept"), "x").unwrap();
        std::os::unix::fs::symlink(&roots, theirs.join("a/out")).unwrap();
        let owner = |p: &Path| fs::symlink_metadata(p).unwrap().uid();

        give(&theirs, &theirs.join("a"), ENGINE_ID, ENGINE_ID, &["kept"]).unwrap();
        assert_eq!(owner(&theirs.join("a/b/old")), ENGINE_ID);
        assert_eq!(owner(&theirs.join("a/out")), ENGINE_ID);
        assert_eq!(owner(&theirs.join("a/kept")), 0);
        assert_eq!((owner(&roots), owner(&roots.join("file"))), (0, 0));
        assert!(
            give(
                &theirs,
                &theirs.join("a/out/file"),
                ENGINE_ID,
                ENGINE_ID,
                &[]
            )
            .is_err()
        );

        // A path that leaves the folder without a link is no better.
        let beside = theirs.join("../roots");
        assert!(give(&theirs, &beside, ENGINE_ID, ENGINE_ID, &[]).is_err());
        assert_eq!((owner(&roots), owner(&roots.join("file"))), (0, 0));

        lchown(&theirs, Some(ENGINE_ID), Some(ENGINE_ID)).unwrap();
        as_owner(&theirs, || {
            fs::write(theirs.join("a/b/new"), "y").unwrap();
            assert!(fs::write(theirs.join("a/out/file"), "y").is_err());
            assert!(fs::write(theirs.join("a/out/new"), "y").is_err());
            assert!(open_folder(&theirs.join("a/out")).is_err());
        });
        assert_eq!(owner(&theirs.join("a/b/new")), ENGINE_ID);
        assert_eq!(fs::read_to_string(roots.join("file")).unwrap(), "x");
        // Root's rights are back.
        fs::write(roots.join("after"), "z").unwrap();
        fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn memory_is_read_in_gib() {
        assert_eq!(parse_memory_gib("MemTotal:       131072000 kB\n"), 125);
        assert_eq!(parse_memory_gib(""), 0);
    }

    #[test]
    fn graphics_memory_is_what_the_firmware_set_aside() {
        let drm = std::env::temp_dir().join(format!("halos-g-{}", random_hex(6).unwrap()));
        assert_eq!(graphics_memory_in(&drm), 0);
        let card = drm.join("card1/device");
        fs::create_dir_all(&card).unwrap();
        for (bytes, gib) in [(512u64 << 20, 0), (4 << 30, 4), (96 << 30, 96)] {
            fs::write(card.join("mem_info_vram_total"), format!("{bytes}\n")).unwrap();
            assert_eq!(graphics_memory_in(&drm), gib);
        }
        fs::remove_dir_all(drm).unwrap();
    }

    #[test]
    fn files_are_replaced_with_their_mode() {
        let dir = std::env::temp_dir().join(format!("halos-w-{}", random_hex(6).unwrap()));
        let f = dir.join("a");
        write_file(&f, b"one", 0o600).unwrap();
        write_file(&f, b"two", 0o600).unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"two");
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failing_program_says_why() {
        let e = run(Command::new("sh").args(["-c", "echo no >&2; exit 3"])).unwrap_err();
        assert_eq!(e.to_string(), "sh failed: no");
        assert_eq!(
            run_with_input(&mut Command::new("cat"), Some(b"x")).unwrap(),
            "x"
        );
    }
}
