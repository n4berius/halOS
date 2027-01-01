//! What the machine wrote down, for finding out why something went wrong without a console. Only
//! admins read it. Keys and passwords are taken out before it leaves halosd; the report, which is
//! made to be passed on, also loses addresses, names and the like.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use halos::{audio, images, iommu, second, unit};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, blocking, refuse};
use crate::auth::{Admin, Someone};
use crate::engines;

const HIDDEN: &str = "[hidden]";

/// (id, name) in the order the page shows them.
const SOURCES: [(&str, &str); 10] = [
    ("halos", "halOS"),
    ("engine", "Engine"),
    ("second", "Second model"),
    ("audio", "Music and sounds"),
    ("images", "Pictures"),
    ("comfyui", "ComfyUI"),
    ("folding", "Folding@home"),
    ("system", "System"),
    ("kernel", "Kernel"),
    ("updates", "Updates"),
];

/// Words that mark a line worth reading in a log where every line has the same weight.
pub(crate) const TROUBLE: [&str; 17] = [
    "error",
    "fail",
    "panic",
    "fatal",
    "warn",
    "denied",
    "refused",
    "can't",
    "cannot",
    "couldn't",
    "didn't",
    "won't",
    "out of memory",
    "no such",
    "not found",
    "exited",
    "abort",
];

/// Lines that look like trouble and mean nothing went wrong. In lower case, and each as narrow as
/// will do: what is left out here isn't in a report either.
const HARMLESS: [&str; 26] = [
    // halOS, about a community package it has no way to run yet.
    "isn't offered: this version of halos can't run it yet",
    // Folding@home's science program wasn't given HIP, the faster way to the graphics, and computes
    // with OpenCL instead. Why, the log says a few lines earlier.
    "error loading plugin libopenmmhip.so",
    // Podman, stopping a container while the machine shuts down.
    ".scope/start is destructive",
    "rootless netns program no longer running",
    "which is not a pause process",
    // Halogen, saying what happens if memory ever runs out.
    "if the host runs out of memory",
    // Halogen, about a Loom package: it has no grammar drafter, and its own version number.
    "grammar drafter off",
    "(strict tools refused)",
    // Halogen, after it stopped: next to nothing is left on the graphics chip.
    "after the engine exited: 0.",
    "and the engine (loom-",
    // ComfyUI: a part halOS doesn't ship, and a folder it can't empty itself.
    "matrix-nio",
    "failed to remove temp directory /data/temp",
    // The firewall was told to open what is open.
    "already_enabled",
    // What a Strix Halo machine says each time it starts.
    "tdx not supported",
    "i8042:",
    "load for regulatory.db failed",
    "fchmod() of / failed",
    "hci enhanced setup synchronous connection",
    "providing old nguid",
    "kauditd_printk_skb",
    "gttsize via module parameter is deprecated",
    "optc35_disable_crtc",
    "no swap; memory pressure",
    "thermal events",
    "thermal: failed to receive",
    "\"/usr/local/sbin\": read-only file system",
];

/// How long back a report goes, except for the logs of the system, which are of this start. Older
/// trouble is mostly mended by an update since, and it stays on the page.
const RECENT: &str = "--since=-3days";

fn output(c: &mut Command) -> String {
    match c.stdin(Stdio::null()).output() {
        Ok(o) => {
            String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
        }
        Err(e) => format!("halOS couldn't read this log: {e}\n"),
    }
}

fn journal(lines: usize, what: &[&str]) -> String {
    let mut c = Command::new("journalctl");
    c.args(["--no-pager", "--quiet", "-o", "short-iso", "-n"])
        .arg(lines.to_string())
        .args(what);
    output(&mut c)
}

/// How much of the drive the journal takes, as "56 MB".
fn size() -> Option<String> {
    let said = output(Command::new("journalctl").arg("--disk-usage"));
    size_in(&said)
}

/// journalctl says it in a sentence: "... take up 56.0M in the file system."
fn size_in(said: &str) -> Option<String> {
    let amount = said.split_once("take up ")?.1.split_whitespace().next()?;
    let (number, unit) = amount.split_at(amount.find(|c: char| c.is_ascii_alphabetic())?);
    let number = number.strip_suffix(".0").unwrap_or(number);
    let unit = match unit {
        "B" => "bytes",
        "K" => "KB",
        "M" => "MB",
        "G" => "GB",
        _ => return None,
    };
    Some(format!("{number} {unit}"))
}

/// A container of the engine account: what it wrote, and what was said about its service.
fn container(app: &App, name: &str, lines: usize, since: &[&str]) -> String {
    if app.env.dev() {
        let n = lines.to_string();
        let there = engines::podman(app)
            .args(["inspect", name])
            .stdin(Stdio::null())
            .output()
            .is_ok_and(|o| o.status.success());
        return if there {
            output(engines::podman(app).args(["logs", "--tail", &n, name]))
        } else {
            String::new()
        };
    }
    let own = format!("_SYSTEMD_USER_UNIT={name}.service");
    let about = format!("USER_UNIT={name}.service");
    journal(lines, &[since, &[&own, "+", &about]].concat())
}

/// The newest `lines` of one source. Without `debug`, only what looks like trouble. `recent`: none
/// from longer ago than a report goes back.
fn read(app: &App, source: &str, debug: bool, lines: usize, recent: bool) -> String {
    // Looking for trouble starts from further back.
    let far = if debug { lines } else { 5000 };
    let since: &[&str] = if recent { &[RECENT] } else { &[] };
    let services = |units: &[&str]| journal(far, &[units, since].concat());
    let text = match source {
        "halos" => services(&["-u", "halosd.service", "-u", "halos-*.service"]),
        "engine" => container(app, unit::NAME, far, since),
        "second" => container(app, second::CONTAINER, far, since),
        "audio" => container(app, audio::CONTAINER, far, since),
        "images" => container(app, images::CONTAINER, far, since),
        "comfyui" => container(app, halos::comfyui::CONTAINER, far, since),
        "folding" => container(app, halos::folding::CONTAINER, far, since),
        "system" if debug => journal(lines, &["-b"]),
        "system" => journal(far, &["-b", "-p", "warning"]),
        "kernel" if debug => journal(lines, &["-k", "-b"]),
        "kernel" => journal(far, &["-k", "-b", "-p", "warning"]),
        "updates" => services(&["-u", "bootc*", "-u", "rpm-ostreed.service"]),
        _ => String::new(),
    };
    match source {
        _ if debug => text,
        "system" | "kernel" => warnings(&text, lines),
        _ => trouble(&text, lines),
    }
}

fn harmless(line: &str) -> bool {
    HARMLESS.iter().any(|h| line.contains(h))
}

fn marked(line: &str) -> bool {
    TROUBLE.iter().any(|w| line.contains(w))
}

/// The containers halOS runs.
const CONTAINERS: [&str; 7] = [
    unit::NAME,
    second::CONTAINER,
    audio::CONTAINER,
    images::CONTAINER,
    halos::comfyui::CONTAINER,
    halos::folding::CONTAINER,
    halos::searxng::CONTAINER,
];

/// What a container writes to its error output, the journal takes for errors, whatever it says.
fn from_container(line: &str) -> bool {
    // The time, the machine, then who wrote it: halos-engine-main[123]:
    let who = line.split_whitespace().nth(2).unwrap_or_default();
    let who = who.split(['[', ':']).next().unwrap_or_default();
    CONTAINERS.contains(&who)
}

/// The newest `lines` for which `wanted` says yes, given each in lower case.
fn newest(text: &str, lines: usize, wanted: impl Fn(&str) -> bool) -> String {
    let found: Vec<&str> = text.lines().filter(|l| wanted(&l.to_lowercase())).collect();
    found[found.len().saturating_sub(lines)..]
        .iter()
        .map(|l| format!("{l}\n"))
        .collect()
}

/// For a log where every line has the same weight.
fn trouble(text: &str, lines: usize) -> String {
    newest(text, lines, |l| marked(l) && !harmless(l))
}

/// For what the journal itself ranks as a warning or worse.
fn warnings(text: &str, lines: usize) -> String {
    newest(text, lines, |l| {
        !harmless(l) && (marked(l) || !from_container(l))
    })
}

// ---- Taking out what isn't for others to read -----------------------------------------------------

fn secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["key", "token", "password", "secret", "topic", "webhook"]
        .iter()
        .any(|w| name.contains(w))
}

/// The secret lines of a WireGuard file, which is kept as one text.
fn in_vpn_file(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(name, _)| {
            let name = name.trim();
            ["PrivateKey", "PresharedKey"]
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n))
        })
        .map(|(_, value)| value.trim().to_owned())
        .filter(|v| v.len() >= 6)
}

fn collect(v: &Value, name: &str, into: &mut Vec<String>) {
    match v {
        Value::String(s) if s.len() >= 6 && secret_name(name) => into.push(s.clone()),
        Value::String(s) if name == "vpn" => into.extend(in_vpn_file(s)),
        // Where alerts are sent: the address itself lets anyone send there.
        Value::Object(o) if name == "hook" => {
            into.extend(o.get("url").and_then(Value::as_str).map(str::to_owned));
            o.iter().for_each(|(k, x)| collect(x, k, into));
        }
        Value::Array(a) => a.iter().for_each(|x| collect(x, name, into)),
        Value::Object(o) => o.iter().for_each(|(k, x)| collect(x, k, into)),
        _ => {}
    }
}

/// The keys and passwords halOS itself keeps, so that they are found whatever a log calls them.
fn kept(app: &App) -> Vec<String> {
    let mut all = Vec::new();
    for dir in [app.env.secure.clone(), app.env.secure.join("engines")] {
        for f in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = f.path();
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            if path.extension().is_some_and(|e| e == "json") {
                if let Ok(v) = serde_json::from_str(&text) {
                    collect(&v, "", &mut all);
                }
            } else if path.extension().is_some_and(|e| e == "env") {
                for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
                    let v = v.trim_matches(['"', '\'']);
                    if v.len() >= 6 && secret_name(k) {
                        all.push(v.into());
                    }
                }
            }
        }
    }
    // The longest first, so that one inside another doesn't leave its rest behind.
    all.sort_by_key(|s| std::cmp::Reverse(s.len()));
    all.dedup();
    all
}

/// Keys that are known by how they look, `name=value` pairs, and passwords in addresses.
fn by_shape(line: &str) -> String {
    const STARTS: [&str; 6] = ["hal_", "hf_", "ghp_", "github_pat_", "sk-", "tk_"];
    let mut out = String::with_capacity(line.len());
    // The next word is a secret: it follows "Bearer" or a name that says so.
    let mut next = false;
    // The word before was such a name, with a space after it.
    let mut spaced = false;
    for piece in line.split_inclusive([' ', '\t', '"', '\'', ',', '&', ';', '?']) {
        let word = piece.trim_end_matches([' ', '\t', '"', '\'', ',', '&', ';', '?']);
        let end = &piece[word.len()..];
        if word.is_empty() {
            out.push_str(end);
            continue;
        }
        if next {
            // The colon or equals sign between a name and its value stands on its own.
            let between = matches!(word, ":" | "=");
            next = between;
            out.push_str(if between { word } else { HIDDEN });
            out.push_str(end);
            continue;
        }
        // `PrivateKey = x`, as configuration files write it.
        if std::mem::take(&mut spaced) && matches!(word, ":" | "=") {
            next = true;
            out.push_str(word);
            out.push_str(end);
            continue;
        }
        let named = |n: &str| {
            let n = n.trim_start_matches(['-', '{', '(']).to_ascii_lowercase();
            [
                "token",
                "password",
                "passwd",
                "passphrase",
                "secret",
                "secret_key",
                "apikey",
                "api_key",
                "api-key",
                "privatekey",
                "presharedkey",
                "psk",
            ]
            .iter()
            .any(|w| n.ends_with(w))
                || n == "key"
        };
        let pair = word.split_once(['=', ':']).filter(|(n, _)| named(n));
        if word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic") {
            next = true;
            out.push_str(word);
        } else if let Some((name, value)) = pair {
            out.push_str(name);
            out.push_str(&word[name.len()..name.len() + 1]);
            if value.is_empty() {
                next = true;
            } else {
                out.push_str(HIDDEN);
            }
        } else if let Some(i) = STARTS.iter().find_map(|s| {
            let i = word.find(s)?;
            let before = word[..i].chars().next_back();
            (word.len() - i >= s.len() + 8 && before.is_none_or(|c| !c.is_ascii_alphanumeric()))
                .then_some(i)
        }) {
            out.push_str(&word[..i]);
            out.push_str(HIDDEN);
        } else if let Some((scheme, rest)) = word.split_once("://")
            && let Some((user, host)) = rest.split_once('@')
            && !user.contains('/')
        {
            out.push_str(&format!("{scheme}://{HIDDEN}@{host}"));
        } else {
            // A JSON name, `"password": "x"`, has its quote and colon in pieces of their own.
            next = end.starts_with(['"', '\'']) && named(word);
            spaced = end.starts_with([' ', '\t']) && named(word);
            out.push_str(word);
        }
        out.push_str(end);
    }
    out
}

fn without_secrets(text: &str, kept: &[String]) -> String {
    let mut text = text.to_owned();
    for s in kept {
        text = text.replace(s, HIDDEN);
    }
    text.lines().map(|l| by_shape(l) + "\n").collect()
}

/// Replaces each run of `wanted` characters that `is` says yes to.
fn each_run(text: &str, wanted: fn(char) -> bool, is: fn(&str) -> bool, with: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    for c in text.chars().map(Some).chain([None]) {
        if let Some(c) = c.filter(|c| wanted(*c)) {
            run.push(c);
            continue;
        }
        let core = run.trim_end_matches(['.', ':']);
        if is(core) {
            out.push_str(with);
            out.push_str(&run[core.len()..]);
        } else {
            out.push_str(&run);
        }
        run.clear();
        out.extend(c);
    }
    out
}

fn ipv4(s: &str) -> bool {
    let s = s.split(':').next().unwrap_or_default();
    s.split('.').count() == 4
        && s.split('.').all(|p| p.parse::<u8>().is_ok())
        && !s.starts_with("127.")
        && s != "0.0.0.0"
}

/// An IPv6 or hardware address. A time of day has two colons, so it takes more than that.
fn colons(s: &str) -> bool {
    let s = s.split('%').next().unwrap_or_default();
    let hex = s.chars().all(|c| c.is_ascii_hexdigit() || c == ':');
    let many = s.matches(':').count();
    hex && (many >= 4 || (many >= 2 && s.contains("::") && s.len() > 5))
}

fn email(s: &str) -> bool {
    s.split_once('@')
        .is_some_and(|(a, b)| !a.is_empty() && b.contains('.'))
}

/// The text with each of the names that stands alone replaced.
fn replaced<'a>(mut text: String, names: impl Iterator<Item = &'a (String, &'a str)>) -> String {
    let word = |c: char| c.is_alphanumeric() || "-_".contains(c);
    for (name, with) in names {
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(i) = rest.find(name.as_str()) {
            let after = &rest[i + name.len()..];
            let alone = !rest[..i].chars().next_back().is_some_and(word)
                && !after.chars().next().is_some_and(word);
            out.push_str(&rest[..i]);
            out.push_str(if alone { with } else { name });
            rest = after;
        }
        out.push_str(rest);
        text = out;
    }
    text
}

/// Without what says whose machine this is.
fn without_names(text: &str, names: &[(String, &str)]) -> String {
    // A share's folder is told by the server after it, which may be an address: first, while
    // that is still there.
    let shares = names.iter().filter(|n| n.1 == "[share]");
    let mut text = each_run(
        &replaced(text.to_owned(), shares),
        |c| c.is_alphanumeric() || "._%+-@".contains(c),
        email,
        "[email]",
    );
    text = each_run(
        &text,
        |c| c.is_ascii_digit() || c == '.' || c == ':',
        ipv4,
        "[address]",
    );
    text = each_run(
        &text,
        |c| c.is_alphanumeric() || c == ':' || c == '%',
        colons,
        "[address]",
    );
    replaced(text, names.iter())
}

/// What says whose machine this is, apart from the names every halOS has: its name and its
/// people's, the name it is reached by from outside, and the servers it takes files from.
fn names(secure: &Path) -> Vec<(String, &'static str)> {
    let json = |file| -> Value {
        let text = fs::read_to_string(secure.join(file)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    };
    let mut all = vec![(crate::machine::hostname(), "[machine]")];
    let web = json("web.json");
    let users = web["users"].as_object().into_iter().flatten();
    all.extend(users.map(|(name, _)| (name.clone(), "[user]")));
    for share in web["shares"].as_array().into_iter().flatten() {
        let said = |key: &str| share[key].as_str().unwrap_or_default().to_owned();
        // A folder alone may be a word like any other, such as "models".
        let folder = format!("{} on {}", said("folder"), said("server"));
        all.extend([
            (folder, "[share]"),
            (said("server"), "[server]"),
            (said("user"), "[user]"),
            (said("domain"), "[domain]"),
        ]);
    }
    let https = json("https.json");
    for name in ["name", "certified"].map(|k| https[k].as_str().unwrap_or_default()) {
        all.push((name.to_owned(), "[web name]"));
        // Also what it is a part of, which DNS records and the certificate's trouble name.
        if let Some((_, parent)) = name.split_once('.').filter(|p| p.1.contains('.')) {
            all.push((parent.to_owned(), "[web name]"));
        }
    }
    all.retain(|(n, _)| n.len() >= 3 && !["halos", "halos_admin"].contains(&n.as_str()));
    // The longest first, so that one inside another doesn't leave its rest behind.
    all.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
    all
}

/// Text of a log without keys, passwords, addresses and the names of the machine and its people.
/// `own`: more names to take out, such as of a model that a person named.
pub(crate) fn scrub(app: &App, text: &str, own: &[String]) -> String {
    let mut names = names(&app.env.secure);
    names.extend(
        own.iter()
            .filter(|n| n.len() >= 3)
            .map(|n| (n.clone(), "[name]")),
    );
    without_names(&without_secrets(text, &kept(app)), &names)
}

// ---- Requests -------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct Wanted {
    source: Option<String>,
    #[serde(default)]
    debug: u8,
}

pub async fn get(
    State(app): State<Shared>,
    _: Admin,
    Query(q): Query<Wanted>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let source = q.source.as_deref().unwrap_or("halos");
        let debug = q.debug != 0;
        let text = read(&app, source, debug, if debug { 2000 } else { 300 }, false);
        let sources: Vec<Value> = SOURCES
            .iter()
            .map(|(id, name)| json!({ "id": id, "name": name }))
            .collect();
        Ok(Json(json!({
            "sources": sources,
            "size": size(),
            "text": without_secrets(&text, &kept(&app)),
        })))
    })
    .await
}

/// Deletes what the journal holds, which is every log of this page and the engines' pages. The
/// journal can only throw away files it has finished with, so it is made to start a new one first.
pub async fn clear(
    State(_app): State<Shared>,
    _: Admin,
    Someone(who): Someone,
) -> Answer<Json<Value>> {
    blocking(move || {
        let done = Command::new("journalctl")
            .args(["--rotate", "--vacuum-time=1s"])
            .stdin(Stdio::null())
            .output();
        if !done.is_ok_and(|o| o.status.success()) {
            return refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "halOS couldn't clear the logs. Try again.",
            );
        }
        // The first line of the new log, so that an empty one is no riddle.
        eprintln!("halosd: {} cleared the logs", who.name);
        Ok(Json(json!({})))
    })
    .await
}

/// Everything that helps with a report, in one file that is fit to pass on.
fn report_text(app: &App) -> String {
    let mut all = format!(
        "halOS {} report\nMemory: {} GB\nExcept for the system's and the kernel's: the last 3 days.\n",
        halos::version(),
        app.memory_gib()
    );
    // The kernel says little about an IOMMU that is off, and the NPU needs it.
    if !app.env.dev() {
        let npu = std::path::Path::new("/dev/accel/accel0").exists();
        all += &format!("NPU: {}\n", iommu::npu_problem(npu).unwrap_or("found"));
    }
    for (id, name) in SOURCES {
        let (debug, lines) = match id {
            "halos" | "engine" | "second" | "audio" => (true, 300),
            _ => (false, 200),
        };
        let text = read(app, id, debug, lines, true);
        let what = if debug { "newest lines" } else { "problems" };
        all += &format!("\n==== {name} ({what}) ====\n");
        all += if text.is_empty() { "Nothing.\n" } else { &text };
        if id == "folding" && crate::folding::is_on(app) {
            let log = container(app, halos::folding::CONTAINER, 5000, &[RECENT]);
            all += "Folding@home is turned on. The newest lines about how it computes:\n";
            let how = crate::folding::computes_with(&log);
            all += if how.is_empty() { "None.\n" } else { &how };
        }
    }
    without_names(&without_secrets(&all, &kept(app)), &names(&app.env.secure))
}

pub async fn report(State(app): State<Shared>, _: Admin) -> Answer<Response> {
    blocking(move || {
        Ok((
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"halos-report.txt\"",
                ),
                (header::CACHE_CONTROL, "no-store"),
            ],
            report_text(&app),
        )
            .into_response())
    })
    .await
}

/// The engine page's log, with the keys taken out.
pub fn engine_page(app: &App, lines: usize) -> String {
    without_secrets(&engines::log_text(app, lines), &kept(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_journal_says_its_size_in_a_sentence() {
        let said = "Archived and active journals take up 56.0M in the file system.\n";
        assert_eq!(size_in(said).as_deref(), Some("56 MB"));
        assert_eq!(size_in("take up 1.2G in").as_deref(), Some("1.2 GB"));
        assert_eq!(size_in("No journal files were found."), None);
    }

    #[test]
    fn a_harmless_error_is_not_shown_as_trouble() {
        let text = "I1:WU7:Error loading plugin libOpenMMHIP.so: libhiprtc.so.6: cannot open \
                    shared object file\n\
                    I1:WU7:Failed to create OpenCL context\n";
        assert_eq!(
            trouble(text, 10),
            "I1:WU7:Failed to create OpenCL context\n"
        );
    }

    #[test]
    fn no_container_of_halos_is_left_out() {
        for who in CONTAINERS {
            let line =
                format!("2026-12-01T10:00:00+00:00 halos {who}[7]: INFO:     Shutting down\n");
            assert_eq!(warnings(&line, 10), "", "{who}");
        }
        assert!(CONTAINERS.contains(&"halos-engine-second"));
    }

    #[test]
    fn a_report_says_how_folding_computes() {
        let log = "halos-folding[9]: HIP is on.\n\
                   halos-folding[9]: 06:00:00:I1:WU7:Configuring platform OpenCL\n\
                   halos-folding[9]: 07:00:00:I1:WU8:Configuring platform HIP\n\
                   halos-folding[9]: 07:00:01:I1:WU8:Completed 1%\n";
        let how = crate::folding::computes_with(log);
        assert_eq!(how.lines().count(), 2);
        assert!(how.contains("HIP is on.") && how.ends_with("platform HIP\n"));
    }

    #[test]
    fn a_container_that_only_talks_is_not_a_warning() {
        let line =
            |who: &str, what: &str| format!("2026-12-01T10:00:00+00:00 halos {who}: {what}\n");
        let engine = "halos-engine-main[30]";
        let kept = [
            line(engine, "serve_api: failed to open the model"),
            line(
                "systemd[1]",
                "halos-engine-main.service: Failed with result 'exit-code'.",
            ),
            line("kernel", "amdgpu: ring gfx timeout"),
        ]
        .concat();
        let dropped = [
            line(engine, "INFO:     Application startup complete."),
            line(
                engine,
                "halogen: the kernel ends this if the host runs out of memory",
            ),
            line(
                "halos-folding[9]",
                "level=error msg=\"Transaction for a.scope/start is destructive\"",
            ),
            line(
                "kernel",
                "Direct firmware load for regulatory.db failed with error -2",
            ),
            line("kernel", "kauditd_printk_skb: 35 callbacks suppressed"),
        ]
        .concat();
        assert_eq!(warnings(&(dropped + &kept), 10), kept);
    }

    #[test]
    fn keys_and_passwords_are_taken_out() {
        let kept = vec!["correct horse battery".to_owned()];
        let text = "Authorization: Bearer abc123def456\n\
                    key hal_0123456789abcdef used, HF_TOKEN=hf_abcdefghijklmnop\n\
                    {\"password\": \"hunter2hunter2\", \"port\": 80}\n\
                    mail said correct horse battery is wrong\n\
                    fetching https://bob:pw@nas.example/share?token=zzz&x=1\n";
        let out = without_secrets(text, &kept);
        for gone in [
            "abc123def456",
            "hal_0123",
            "hf_abc",
            "hunter2",
            "horse",
            "bob:pw",
            "zzz",
        ] {
            assert!(!out.contains(gone), "{gone} is in {out}");
        }
        assert!(out.contains("\"port\": 80") && out.contains("x=1") && out.contains("nas.example"));
    }

    #[test]
    fn what_a_settings_file_keeps_is_taken_out_too() {
        let web = json!({
            "hook": { "url": "https://hooks.example/services/T0/B0/abcdefgh", "on": true },
            "vpn": "[Interface]\nPrivateKey = aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa=\n\
                    Address = 10.0.0.2/32\n[Peer]\nPresharedKey = bbbbbbbbbbbbbbbbbbbbbbbbbbbbb=\n\
                    PublicKey = ccccccccccccccccccccccccccccccccccccccccccc=\n",
        });
        let mut kept = Vec::new();
        collect(&web, "", &mut kept);
        let text = "sending to https://hooks.example/services/T0/B0/abcdefgh failed\n\
                    wg: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa= bbbbbbbbbbbbbbbbbbbbbbbbbbbbb=\n\
                    PrivateKey = ddddddddddddddd\nsecret_key: eeeeeeeeeeee\npassphrase = ffffffffff\n";
        let out = without_secrets(text, &kept);
        for gone in [
            "abcdefgh", "aaaaaaa", "bbbbbbb", "ddddddd", "eeeeeee", "fffffff",
        ] {
            assert!(!out.contains(gone), "{gone} is in {out}");
        }
        // A public key and an address aren't secrets.
        assert!(
            !kept
                .iter()
                .any(|k| k.starts_with("ccc") || k.starts_with("10."))
        );
    }

    #[test]
    fn ordinary_lines_stay_as_they_are() {
        let text = "2026-12-25T14:52:07+0000 halos halosd[812]: pool 30976/524288, halos::engine\n\
                    amdgpu 0000:c4:00.0: kv key_cache ready, task-0123456789 done\n";
        assert_eq!(without_secrets(text, &[]), text);
        assert_eq!(without_names(text, &[]), text);
    }

    #[test]
    fn a_report_says_nothing_of_whose_machine_it_is() {
        let names = vec![
            ("atlas".to_owned(), "[machine]"),
            ("maria".to_owned(), "[user]"),
        ];
        let out = without_names(
            "atlas: maria <maria@example.org> from 192.168.1.20:5123 and fe80::1c2:3ff%eth0, \
             aa:bb:cc:dd:ee:ff; version 0.24.0 on 127.0.0.1. atlases stay",
            &names,
        );
        assert_eq!(
            out,
            "[machine]: [user] <[email]> from [address] and [address], [address]; \
             version 0.24.0 on 127.0.0.1. atlases stay"
        );
    }

    #[test]
    fn the_names_of_this_machine_are_read_from_what_it_keeps() {
        let dir = std::env::temp_dir().join(format!("halosd-names-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let web = json!({
            "users": { "maria": { "password": "x" } },
            "shares": [{ "kind": "smb", "server": "tower.lan", "folder": "my/models", "user": "mm2" },
                       { "kind": "nfs", "server": "192.168.1.5", "folder": "srv/anna" }],
        });
        fs::write(dir.join("web.json"), web.to_string()).unwrap();
        let https = json!({ "name": "ai.example.org", "certified": "ai.example.org" });
        fs::write(dir.join("https.json"), https.to_string()).unwrap();
        let out = without_names(
            "maria: my/models on tower.lan as mm2; ping tower.lan; _acme-challenge.ai.example.org, \
             example.org and models; srv/anna on 192.168.1.5: timed out",
            &names(&dir),
        );
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            out,
            "[user]: [share] as [user]; ping [server]; _acme-challenge.[web name], [web name] and models; \
             [share]: timed out"
        );
    }

    #[test]
    fn only_trouble_without_debug() {
        assert_eq!(
            trouble("fine\nit FAILED\nfine\ncan't open\n", 1),
            "can't open\n"
        );
    }
}
