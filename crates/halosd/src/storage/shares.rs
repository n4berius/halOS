//! Folders on other machines, over SMB or NFS: which ones, how to sign in, and reading and writing
//! there. Drives plugged into a USB port are reached the same way; usb.rs finds them. Neither is
//! trusted: nothing on them can lead outside.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use halos::system::{random_hex, run, write_file};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, refuse};
use crate::auth::Admin;
use crate::{Body, Shared};

/// How long a share stays connected after somebody last looked at it.
const IDLE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Smb,
    Nfs,
    /// A drive in a USB port. Never saved.
    Usb,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Share {
    #[serde(default)]
    pub id: String,
    pub kind: Kind,
    pub server: String,
    pub folder: String,
    /// SMB only. Nobody: as a guest.
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub domain: String,
    /// Whether models may be copied to it. Off unless somebody turns it on.
    #[serde(default)]
    pub write: bool,
    /// The file system of a USB drive.
    #[serde(skip)]
    pub fs: String,
}

impl Share {
    pub fn name(&self) -> String {
        if self.kind == Kind::Usb {
            return self.folder.clone();
        }
        format!("{} on {}", self.folder, self.server)
    }

    /// Takes what people have at hand, such as \\nas\models, and refuses what mount could misread.
    pub(crate) fn tidy(&mut self) -> Result<()> {
        ensure!(self.kind != Kind::Usb, "a USB drive needs no connecting");
        let clean = |s: &str| s.trim().replace('\\', "/");
        self.server = clean(&self.server);
        self.folder = clean(&self.folder);
        for start in ["smb:", "nfs:"] {
            if let Some(rest) = self.server.strip_prefix(start) {
                self.server = rest.to_owned();
            }
        }
        self.server = self.server.trim_matches('/').to_owned();
        // The whole address in the first field.
        if let Some((server, folder)) = self.server.clone().split_once('/') {
            self.server = server.trim_end_matches(':').to_owned();
            if self.folder.trim_matches('/').is_empty() {
                self.folder = folder.to_owned();
            }
        }
        self.folder = self.folder.trim_matches('/').to_owned();
        self.user = self.user.trim().to_owned();
        self.domain = self.domain.trim().to_owned();
        if self.kind == Kind::Nfs {
            self.user.clear();
            self.password.clear();
            self.domain.clear();
        } else if self.domain.is_empty()
            && let Some((d, u)) = self.user.clone().split_once('\\')
        {
            (self.domain, self.user) = (d.to_owned(), u.to_owned());
        }
        let plain = self
            .server
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c));
        ensure!(
            !self.server.is_empty() && plain && !self.server.starts_with(['-', ':']),
            "write the server as a name or an address, such as nas.local or 192.168.1.20"
        );
        ensure!(
            !self.folder.is_empty() || self.kind == Kind::Nfs,
            "write the name of the shared folder too"
        );
        ensure!(
            self.folder.split('/').all(|p| p != "..")
                && !self.folder.chars().any(|c| c.is_control() || c == ','),
            "that folder name doesn't work here"
        );
        // mount passes the name and the domain on as they are, where a comma begins another option.
        // It doubles the commas of a password itself.
        for (what, text, comma) in [
            ("name", &self.user, false),
            ("password", &self.password, true),
            ("domain", &self.domain, false),
        ] {
            ensure!(
                !text.chars().any(|c| c.is_control() || (c == ',' && !comma)),
                "the {what} has a character that doesn't work here"
            );
        }
        Ok(())
    }

    fn source(&self) -> String {
        // An IPv6 address has colons of its own.
        let v6 = self.server.matches(':').count() > 1;
        match self.kind {
            Kind::Usb => self.server.clone(),
            Kind::Smb => format!("//{}/{}", self.server, self.folder),
            Kind::Nfs if v6 => format!("[{}]:/{}", self.server, self.folder),
            Kind::Nfs => format!("{}:/{}", self.server, self.folder),
        }
    }

    /// Never with the password: it goes in a file only root can read.
    fn options(&self, sign_in: Option<&Path>, write: bool) -> String {
        let mut o = format!("{},nosuid,nodev,noexec", if write { "rw" } else { "ro" });
        match self.kind {
            // "soft": a share that went away fails instead of waiting for ever. Drives don't know
            // the word, and refuse to be mounted with it.
            Kind::Smb => {
                o += ",soft,iocharset=utf8,file_mode=0600,dir_mode=0700";
                match sign_in {
                    Some(f) => o += &format!(",credentials={}", f.display()),
                    None => o += ",guest",
                }
            }
            Kind::Nfs => o += ",soft,vers=4,timeo=100,retrans=2",
            // These have no owners of their own: the files are root's alone.
            Kind::Usb => match self.fs.as_str() {
                "vfat" => o += ",umask=0077,utf8,shortname=mixed",
                "exfat" | "ntfs" => o += ",umask=0077,iocharset=utf8",
                _ => {}
            },
        }
        o
    }

    /// What mount said, for somebody who only typed an address.
    fn explain(&self, said: &str) -> anyhow::Error {
        let has = |all: &[&str]| all.iter().any(|t| said.contains(t));
        let server = &self.server;
        if self.kind == Kind::Usb {
            let windows = if self.fs == "ntfs" {
                " If Windows used it last, plug it into Windows, remove it there with \"Safely remove\", and try again"
            } else {
                ""
            };
            anyhow!("the drive {} couldn't be opened.{windows}", self.folder)
        } else if has(&[
            "could not resolve",
            "resolve address",
            "Name or service",
            "Failed to resolve",
        ]) {
            anyhow!(
                "there is no {server} on this network. Try its address in numbers instead of its name"
            )
        } else if self.kind == Kind::Smb
            && has(&["error(13)", "error(126)", "error(127)", "error(128)"])
        {
            if self.user.is_empty() {
                anyhow!("the server {server} wants a name and a password")
            } else {
                anyhow!(
                    "the server {server} doesn't accept this name and password, or this user may not open {}",
                    self.folder
                )
            }
        } else if has(&["access denied", "error(13)", "not permitted"]) {
            anyhow!(
                "the server {server} doesn't let this machine in. Add this machine's address to those allowed for the share"
            )
        } else if has(&["error(2)", "error(6)", "No such file"]) {
            anyhow!(
                "the server {server} has no shared folder {}. Capital letters can matter",
                self.folder
            )
        } else if has(&[
            "error(95)",
            "error(22)",
            "rotocol not supported",
            "requested NFS version",
        ]) {
            match self.kind {
                Kind::Smb => anyhow!(
                    "the server {server} only speaks an old version of SMB, or the folder is misspelled. Turn on SMB 2 or 3 there"
                ),
                _ => {
                    anyhow!("the server {server} doesn't offer NFS 4. Turn it on there, or use SMB")
                }
            }
        } else if has(&[
            "timed out",
            "refused",
            "o route",
            "unreachable",
            "error(11",
            "is down",
        ]) {
            anyhow!(
                "the server {server} doesn't answer. Check that it is on, and that sharing over {} is turned on there",
                if self.kind == Kind::Smb { "SMB" } else { "NFS" }
            )
        } else {
            let last = said.lines().next().unwrap_or("it gave no reason").trim();
            anyhow!("the server {server} couldn't be connected: {last}")
        }
    }

    fn json(&self) -> Value {
        json!({ "id": self.id, "name": self.name(), "kind": self.kind, "server": self.server,
                "folder": self.folder, "user": self.user, "domain": self.domain, "write": self.write })
    }
}

// ---- A connected share -----------------------------------------------------------------------------

fn base() -> PathBuf {
    std::env::var("HALOS_SHARES_DIR").map_or("/run/halos/shares".into(), Into::into)
}

/// A share for as long as this is held.
#[derive(Debug)]
pub struct Mounted {
    dir: PathBuf,
    root: File,
    source: String,
    write: bool,
    usb: bool,
}

pub struct Item {
    pub name: String,
    pub folder: bool,
    pub size: u64,
}

pub fn mount(share: &Share, write: bool) -> Result<Mounted> {
    let base = base();
    fs::create_dir_all(&base)?;
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700))?;
    let dir = base.join(random_hex(8)?);
    fs::create_dir(&dir)?;
    let sign_in = base.join(format!("{}.sign-in", random_hex(8)?));
    let named = !share.user.is_empty();
    if named {
        let mut text = format!("username={}\npassword={}\n", share.user, share.password);
        if !share.domain.is_empty() {
            text += &format!("domain={}\n", share.domain);
        }
        write_file(&sign_in, text.as_bytes(), 0o600)?;
    }
    let kind = match share.kind {
        Kind::Smb => "cifs",
        Kind::Nfs => "nfs",
        Kind::Usb if share.fs == "ntfs" => "ntfs3",
        Kind::Usb => &share.fs,
    };
    let options = share.options(named.then_some(&sign_in), write);
    let done = run(Command::new("timeout")
        .args(["40", "mount", "-t", kind, "-o", &options, "--"])
        .arg(share.source())
        .arg(&dir)
        .env("LC_ALL", "C"));
    if named {
        let _ = fs::remove_file(&sign_in);
    }
    if let Err(e) = done {
        let _ = fs::remove_dir(&dir);
        let said = format!("{e:#}");
        eprintln!("halosd: {}: {said}", share.name());
        let said = said.trim_start_matches("timeout failed: ");
        return Err(if said.is_empty() {
            share.explain("timed out")
        } else {
            share.explain(said)
        });
    }
    match File::open(&dir) {
        Ok(root) => Ok(Mounted {
            dir,
            root,
            source: share.source(),
            write,
            usb: share.kind == Kind::Usb,
        }),
        Err(e) => {
            unmount(&dir);
            Err(e).context("this user may not open the shared folder")
        }
    }
}

fn unmount(dir: &Path) {
    // Lazily: a server that is gone must not hold anything up.
    if let Err(e) = run(Command::new("umount").arg("-l").arg(dir)) {
        eprintln!("halosd: {e:#}");
    }
    let _ = fs::remove_dir(dir);
}

impl Drop for Mounted {
    fn drop(&mut self) {
        // A USB drive is let go only once all is on it. One that was pulled out can't be.
        if self.usb && run(Command::new("umount").arg(&self.dir)).is_ok() {
            let _ = fs::remove_dir(&self.dir);
            return;
        }
        unmount(&self.dir);
    }
}

impl Mounted {
    #[cfg(test)]
    pub fn of_folder(dir: &Path) -> Mounted {
        Mounted {
            dir: dir.join("nothing-mounted"),
            root: File::open(dir).unwrap(),
            source: String::new(),
            write: true,
            usb: false,
        }
    }

    fn at(&self, path: &str, flags: i32, mode: u64) -> Result<File> {
        beneath(&self.root, path, flags, mode, 0)
    }

    /// For writing: no link is followed at all.
    fn exact(&self, path: &str, flags: i32, mode: u64) -> Result<File> {
        beneath(&self.root, path, flags, mode, libc::RESOLVE_NO_SYMLINKS)
    }

    /// The folder a name is in, and the name.
    fn parent(&self, path: &str) -> Result<(File, CString)> {
        let path = path.trim_matches('/');
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        ensure!(
            !name.is_empty() && name != "." && name != "..",
            "{path:?} isn't a name halOS can use"
        );
        let dir = self.exact(folder, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        Ok((dir, CString::new(name)?))
    }

    pub fn open(&self, path: &str) -> Result<File> {
        let f = self.at(path, libc::O_RDONLY, 0)?;
        ensure!(f.metadata()?.is_file(), "{path} isn't a file");
        Ok(f)
    }

    /// Writes a whole file, in place of one with that name. Needs a share mounted for writing.
    pub fn write(&self, path: &str, data: &[u8]) -> Result<()> {
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC;
        let mut f = self.at(path, flags, 0o600)?;
        ensure!(f.metadata()?.is_file(), "{path} isn't a file");
        f.write_all(data)?;
        f.sync_all().context("the server didn't keep the file")
    }

    /// Makes the folder and those it is in, if they aren't there.
    pub fn make_folders(&self, path: &str) -> Result<()> {
        let mut so_far = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            if !so_far.is_empty() {
                so_far.push('/');
            }
            so_far.push_str(part);
            let (dir, name) = self.parent(&so_far)?;
            // SAFETY: name outlives the call.
            if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(e).with_context(|| format!("{so_far} couldn't be made"));
                }
            }
        }
        Ok(())
    }

    /// A file to go on writing: what it holds stays.
    pub fn file_to_write(&self, path: &str) -> Result<File> {
        let f = self.exact(path, libc::O_RDWR | libc::O_CREAT, 0o600)?;
        ensure!(f.metadata()?.is_file(), "{path} isn't a file");
        Ok(f)
    }

    /// Whether anything has this name.
    pub fn there(&self, path: &str) -> bool {
        self.exact(path, libc::O_PATH, 0).is_ok()
    }

    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        let ((a, x), (b, y)) = (self.parent(from)?, self.parent(to)?);
        // SAFETY: the names outlive the call.
        if unsafe { libc::renameat(a.as_raw_fd(), x.as_ptr(), b.as_raw_fd(), y.as_ptr()) } != 0 {
            let e = std::io::Error::last_os_error();
            return Err(e).with_context(|| format!("{from} couldn't be renamed"));
        }
        // So that the new name is kept too, should the drive be pulled out. Not every server can.
        let _ = b.sync_all();
        Ok(())
    }

    /// Deletes a folder that is empty.
    pub fn remove_folder(&self, path: &str) -> Result<()> {
        let (dir, name) = self.parent(path)?;
        // SAFETY: name outlives the call.
        if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
            let e = std::io::Error::last_os_error();
            return Err(e).with_context(|| format!("{path} couldn't be deleted"));
        }
        Ok(())
    }

    /// Room left on the other machine, as far as it says.
    pub fn free(&self) -> Result<u64> {
        halos::model::free_bytes(Path::new(&format!(
            "/proc/self/fd/{}",
            self.root.as_raw_fd()
        )))
    }

    /// Fails when halOS may not put files there: the server's own permissions have the last word.
    pub fn check_writable(&self, folder: &str) -> Result<()> {
        let name = format!(".halos-write-test-{}", random_hex(4)?);
        let path = if self.there(folder) {
            format!("{folder}/{name}")
        } else {
            name
        };
        self.write(&path, b"halOS checks that it may write here.\n")
            .and_then(|()| self.remove(&path))
            .map_err(|e| {
                eprintln!("halosd: the share can't be written: {e:#}");
                anyhow!(
                    "the other machine doesn't let halOS write there. Give this user, or this machine for NFS, the right to change files in the shared folder"
                )
            })
    }

    /// Deletes one file. Needs a share mounted for writing.
    pub fn remove(&self, path: &str) -> Result<()> {
        let path = path.trim_matches('/');
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        ensure!(!name.is_empty() && name != "..", "no file to delete");
        let dir = self.at(folder, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        let c = CString::new(name)?;
        // SAFETY: c outlives the call. A link itself is deleted, never what it leads to.
        if unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), 0) } != 0 {
            let e = std::io::Error::last_os_error();
            return Err(e).with_context(|| format!("{path} couldn't be deleted"));
        }
        Ok(())
    }

    /// What a folder holds, without hidden things and what can't be read.
    pub fn list(&self, path: &str) -> Result<Vec<Item>> {
        let dir = self.at(path, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        let mut all = Vec::new();
        for f in fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))?.flatten() {
            let Ok(name) = f.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.') || name.chars().any(char::is_control) {
                continue;
            }
            let Ok(kind) = f.file_type() else { continue };
            let meta = if kind.is_symlink() {
                self.at(&format!("{path}/{name}"), libc::O_PATH, 0)
                    .and_then(|f| Ok(f.metadata()?))
            } else {
                f.metadata().map_err(Into::into)
            };
            let Ok(m) = meta else { continue };
            // Links to folders could go round in circles.
            if m.is_file() || (m.is_dir() && !kind.is_symlink()) {
                all.push(Item {
                    name,
                    folder: m.is_dir(),
                    size: m.len(),
                });
            }
            ensure!(all.len() <= 20000, "this folder holds too much to show");
        }
        all.sort_by_key(|i| i.name.to_lowercase());
        Ok(all)
    }

    pub fn read(&self, path: &str, most: u64) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.open(path)?.take(most).read_to_end(&mut out)?;
        Ok(out)
    }
}

/// Opens something inside a folder. The kernel refuses links and names that lead out of it: one to
/// /etc/shadow would be a file of this machine.
pub fn beneath(root: &File, path: &str, flags: i32, mode: u64, resolve: u64) -> Result<File> {
    let path = path.trim_matches('/');
    let c = CString::new(if path.is_empty() { "." } else { path })?;
    // SAFETY: open_how is plain numbers, for which zero is a value.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    // Not waiting: a pipe with nobody at its other end would hold this up.
    let more = if flags & libc::O_PATH == 0 {
        libc::O_NONBLOCK | libc::O_NOCTTY
    } else {
        0
    };
    how.flags = (flags | libc::O_CLOEXEC | more) as u64;
    how.mode = if flags & libc::O_CREAT == 0 { 0 } else { mode };
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_MAGICLINKS | resolve;
    let mut tries = 0;
    loop {
        // SAFETY: c and how outlive the call, and a descriptor it returns is ours alone.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                root.as_raw_fd(),
                c.as_ptr(),
                &how,
                size_of::<libc::open_how>(),
            )
        };
        if fd >= 0 {
            // SAFETY: as above.
            return Ok(unsafe { File::from_raw_fd(fd as i32) });
        }
        let e = std::io::Error::last_os_error();
        // The kernel can't tell where ".." in a link leads while something is renamed or mounted
        // anywhere on the machine, and asks to try again.
        if e.raw_os_error() != Some(libc::EAGAIN) || tries == 1000 {
            return Err(e).with_context(|| format!("{path} can't be opened"));
        }
        tries += 1;
        std::thread::sleep(Duration::from_micros(tries.min(100)));
    }
}

/// Shares somebody looks at or copies from, with the time of the last use.
#[derive(Default)]
pub struct Shares {
    open: Mutex<BTreeMap<String, (Arc<Mounted>, Instant)>>,
    /// A drive can't be connected twice, so one at a time changes how it is.
    pub usb: Mutex<()>,
}

impl Shares {
    pub fn holds(&self, id: &str) -> bool {
        lock(&self.open).contains_key(id)
    }

    /// Lets go of one, so that the next look is a fresh one. A drive in use stays.
    pub fn close(&self, id: &str) {
        let mut open = lock(&self.open);
        let busy = open
            .get(id)
            .is_some_and(|(m, _)| m.usb && Arc::strong_count(m) > 1);
        let old = if busy { None } else { open.remove(id) };
        drop(open);
        drop(old);
    }

    /// The connection that is there, if it still leads to the same place.
    fn kept(&self, id: &str, source: &str) -> Option<Arc<Mounted>> {
        let mut open = lock(&self.open);
        let (m, used) = open.get_mut(id)?;
        // One whose server went away and came back is dead for good.
        if m.source != source || m.root.metadata().is_err() {
            return None;
        }
        *used = Instant::now();
        Some(m.clone())
    }

    fn keep(&self, id: &str, m: &Arc<Mounted>) {
        let old = lock(&self.open).insert(id.into(), (m.clone(), Instant::now()));
        drop(old);
    }
}

pub fn find(app: &App, id: &str) -> Answer<Share> {
    if id.starts_with("usb-") {
        return crate::usb::share(app, id);
    }
    let all = app.web(|w| w.shares.clone())?;
    match all.into_iter().find(|s| s.id == id) {
        Some(s) => Ok(s),
        None => refuse(
            StatusCode::NOT_FOUND,
            "That share isn't connected any more.",
        ),
    }
}

/// The share for reading, connected if it isn't yet.
pub fn reading(app: &App, id: &str) -> Result<Arc<Mounted>> {
    let share = find(app, id).map_err(|f| anyhow!(f.1))?;
    let _one = (share.kind == Kind::Usb).then(|| lock(&app.shares.usb));
    if let Some(m) = app.shares.kept(id, &share.source()) {
        return Ok(m);
    }
    app.shares.close(id);
    let m = Arc::new(mount(&share, false)?);
    app.shares.keep(id, &m);
    Ok(m)
}

/// The share for writing. A USB drive has one connection, which readers use too.
pub fn writing(app: &App, share: &Share) -> Result<Arc<Mounted>> {
    if share.kind != Kind::Usb {
        return Ok(Arc::new(mount(share, true)?));
    }
    let _one = lock(&app.shares.usb);
    if let Some(m) = app.shares.kept(&share.id, &share.source())
        && m.write
    {
        return Ok(m);
    }
    app.shares.close(&share.id);
    ensure!(
        !lock(&app.shares.open).contains_key(&share.id),
        "something is being copied from this drive. Wait until that is done"
    );
    let m = Arc::new(mount(share, true)?);
    app.shares.keep(&share.id, &m);
    Ok(m)
}

/// Lets go of shares nobody uses. Called every half minute.
pub fn rest(app: &App) {
    let mut done = Vec::new();
    {
        let mut open = lock(&app.shares.open);
        let idle: Vec<String> = open
            .iter()
            .filter(|(_, (m, used))| Arc::strong_count(m) == 1 && used.elapsed() > IDLE)
            .map(|(id, _)| id.clone())
            .collect();
        done.extend(idle.iter().filter_map(|id| open.remove(id)));
    }
    drop(done);
}

/// What an earlier halosd left connected.
pub fn clean_up() {
    for f in fs::read_dir(base()).into_iter().flatten().flatten() {
        if f.path().is_dir() {
            unmount(&f.path());
        } else {
            let _ = fs::remove_file(f.path());
        }
    }
}

// ---- Routes ----------------------------------------------------------------------------------------

type Json_ = Answer<Json<Value>>;

pub async fn get(State(app): State<Shared>, _: Admin) -> Json_ {
    blocking(move || {
        let all: Vec<Value> = app.web(|w| w.shares.iter().map(Share::json).collect())?;
        Ok(Json(json!(all)))
    })
    .await
}

/// Saves a share once it could be opened. With the id of one that is there, in its place.
pub async fn save(State(app): State<Shared>, _: Admin, Body(mut s): Body<Share>) -> Json_ {
    blocking(move || {
        s.tidy().map_err(bad)?;
        if s.id.is_empty() {
            s.id = random_hex(6)?;
        } else {
            let old = find(&app, &s.id)?;
            // The page never gets the password, so it can't send it again. It stays with its server.
            if s.password.is_empty() && (&s.server, &s.user) == (&old.server, &old.user) {
                s.password = old.password;
            }
        }
        let m = mount(&s, false).map_err(bad)?;
        m.list("").map_err(bad)?;
        if s.write {
            let rw = mount(&s, true).map_err(bad)?;
            rw.check_writable(crate::sends::FOLDER).map_err(bad)?;
        }
        app.change_web(|w| {
            match w.shares.iter_mut().find(|x| x.id == s.id) {
                Some(x) => *x = s.clone(),
                None => w.shares.push(s.clone()),
            }
            Ok(())
        })?;
        app.shares.close(&s.id);
        lock(&app.shares.open).insert(s.id.clone(), (Arc::new(m), Instant::now()));
        Ok(Json(s.json()))
    })
    .await
}

pub async fn remove(State(app): State<Shared>, _: Admin, UrlPath(id): UrlPath<String>) -> Json_ {
    blocking(move || {
        if app.jobs.copying_with(&id) {
            return refuse(
                StatusCode::CONFLICT,
                "A model is being copied from or to it. Wait or cancel that first.",
            );
        }
        if crate::autosave::uses(&app, &id) {
            return refuse(
                StatusCode::CONFLICT,
                "The automatic settings backups go there. Turn them off in Settings, under Backup and recovery, first.",
            );
        }
        app.change_web(|w| {
            w.shares.retain(|s| s.id != id);
            Ok(())
        })?;
        app.shares.close(&id);
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share(kind: Kind, server: &str, folder: &str) -> Share {
        Share {
            id: String::new(),
            kind,
            server: server.into(),
            folder: folder.into(),
            user: String::new(),
            password: String::new(),
            domain: String::new(),
            write: false,
            fs: String::new(),
        }
    }

    #[test]
    fn addresses_come_in_many_forms() {
        for (kind, server, folder, source) in [
            (Kind::Smb, "\\\\nas\\models", "", "//nas/models"),
            (
                Kind::Smb,
                "smb://nas.local/models/llm/",
                "",
                "//nas.local/models/llm",
            ),
            (Kind::Smb, " nas ", "/my models/", "//nas/my models"),
            (Kind::Nfs, "nas:/volume1/models", "", "nas:/volume1/models"),
            (Kind::Nfs, "nfs://10.0.0.2/volume1", "", "10.0.0.2:/volume1"),
            (Kind::Nfs, "fd00::2", "/x", "[fd00::2]:/x"),
        ] {
            let mut s = share(kind, server, folder);
            s.tidy().unwrap();
            assert_eq!(s.source(), source);
        }
    }

    #[test]
    fn a_drive_is_mounted_without_words_only_shares_know() {
        let options = |kind, fs: &str| {
            let mut s = share(kind, "nas", "x");
            s.fs = fs.into();
            s.options(None, true)
        };
        // "soft" is for SMB and NFS. ext4, FAT and the others refuse a mount that has it.
        for fs in ["ext4", "vfat", "exfat", "ntfs", "xfs"] {
            let o = options(Kind::Usb, fs);
            assert!(!o.split(',').any(|w| w == "soft"), "{fs}: {o}");
            assert!(o.starts_with("rw,nosuid,nodev,noexec"), "{fs}: {o}");
        }
        for kind in [Kind::Smb, Kind::Nfs] {
            assert!(options(kind, "").split(',').any(|w| w == "soft"));
        }
    }

    #[test]
    fn nothing_typed_becomes_an_option_of_mount() {
        for (server, folder) in [
            ("-o", "x"),
            ("nas", "x,uid=0"),
            ("nas", "../x"),
            ("nas", "x\ny"),
            ("nas,exec", "x"),
            ("nas", ""),
        ] {
            assert!(share(Kind::Smb, server, folder).tidy().is_err());
        }
        let mut s = share(Kind::Smb, "nas", "x");
        s.user = "HOME\\sam".into();
        s.password = "a,b".into();
        s.tidy().unwrap();
        assert_eq!((s.domain.as_str(), s.user.as_str()), ("HOME", "sam"));
        assert!(!s.options(Some(Path::new("/run/x")), false).contains("a,b"));
        s.password = "a\nguest".into();
        assert!(s.tidy().is_err());
        // A comma in the name or the domain would begin another option. A password may have one.
        for (user, domain) in [
            ("sam,uid=0", ""),
            ("sam", "HOME,sec=none"),
            ("HOME,x\\sam", ""),
        ] {
            let mut s = share(Kind::Smb, "nas", "x");
            (s.user, s.domain, s.password) = (user.into(), domain.into(), "a,b".into());
            assert!(s.tidy().is_err(), "{user} {domain}");
        }
    }

    #[test]
    fn nothing_leads_out_of_a_share() {
        let dir = std::env::temp_dir().join(format!("halos-share-{}", random_hex(4).unwrap()));
        fs::create_dir_all(dir.join("share/sub")).unwrap();
        fs::write(dir.join("secret"), "secret").unwrap();
        fs::write(dir.join("share/sub/model"), "model").unwrap();
        let link = |to: &str, name: &str| {
            std::os::unix::fs::symlink(to, dir.join("share").join(name)).unwrap()
        };
        link("sub/model", "inside");
        link("../secret", "outside");
        link("/etc/hostname", "absolute");
        link("sub", "folder");
        let m = Mounted::of_folder(&dir.join("share"));
        assert_eq!(m.read("inside", 99).unwrap(), b"model");
        for bad in [
            "outside",
            "absolute",
            "../secret",
            "sub/../../secret",
            "sub",
        ] {
            assert!(m.open(bad).is_err(), "{bad}");
        }
        let names: Vec<String> = m.list("").unwrap().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["inside", "sub"]);
        m.write("sub/new", b"x").unwrap();
        assert!(m.write("outside", b"x").is_err());
        m.remove("sub/new").unwrap();
        m.remove("outside").unwrap();
        assert!(m.remove("../secret").is_err() && m.remove("sub").is_err());
        assert!(!dir.join("share/sub/new").exists());
        assert_eq!(fs::read(dir.join("secret")).unwrap(), b"secret");
        std::mem::forget(m);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Hugging Face's own folders are full of links such as ../../blobs/x. While anything on the
    /// machine is renamed, the kernel can't be sure where ".." leads.
    #[test]
    fn a_link_upwards_is_followed_while_files_are_renamed() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = std::env::temp_dir().join(format!("halos-links-{}", std::process::id()));
        let share = dir.join("share");
        fs::create_dir_all(share.join("blobs")).unwrap();
        fs::create_dir_all(share.join("snapshots/0a1b")).unwrap();
        for n in 0..20 {
            fs::write(share.join(format!("blobs/{n}")), "x").unwrap();
            let link = share.join(format!("snapshots/0a1b/{n}"));
            std::os::unix::fs::symlink(format!("../../blobs/{n}"), link).unwrap();
        }
        let m = Mounted::of_folder(&share);
        let stop = AtomicBool::new(false);
        let short = std::thread::scope(|s| {
            s.spawn(|| {
                let (a, b) = (dir.join("a"), dir.join("b"));
                fs::write(&a, "").unwrap();
                while !stop.load(Ordering::Relaxed) {
                    fs::rename(&a, &b).unwrap();
                    fs::rename(&b, &a).unwrap();
                }
            });
            let short = (0..500).filter(|_| m.list("snapshots/0a1b").unwrap().len() != 20);
            let short = short.count();
            stop.store(true, Ordering::Relaxed);
            short
        });
        std::mem::forget(m);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(short, 0, "lists of 500 that lacked files");
    }
}
