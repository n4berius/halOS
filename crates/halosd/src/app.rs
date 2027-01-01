//! What every part of the service shares: where things are, the user's choices, and errors.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use halos::config::Config;
use halos::engine::{self, Engine};
use halos::{config, run, system};
use serde_json::json;

use crate::{
    auth, autosave, chats, engines, health, https, idle, jobs, live, loom, machine, making, models,
    projects, recovery, selftest, speed, updates,
};

/// An answer that isn't a success, with a sentence for the user.
#[derive(Debug)]
pub struct Fail(pub StatusCode, pub String);
pub type Answer<T> = std::result::Result<T, Fail>;

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for Fail {
    fn from(e: anyhow::Error) -> Fail {
        Fail(StatusCode::INTERNAL_SERVER_ERROR, sentence(&e))
    }
}

/// The error as one sentence that starts with a capital and ends with a full stop.
pub fn sentence(e: &anyhow::Error) -> String {
    let text = format!("{e:#}");
    let mut c = text.chars();
    let mut s: String = c
        .next()
        .map_or(String::new(), |f| f.to_uppercase().collect());
    s += c.as_str();
    if !s.ends_with(['.', '!', '?']) {
        s.push('.');
    }
    s
}

/// Something the user can put right.
pub fn bad(e: impl Into<anyhow::Error>) -> Fail {
    Fail(StatusCode::BAD_REQUEST, sentence(&e.into()))
}

pub fn refuse<T>(status: StatusCode, text: impl Into<String>) -> Answer<T> {
    Err(Fail(status, text.into()))
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A poisoned lock only means another request failed halfway; the data is still whole.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where everything is. On an installed halOS nothing is set and the defaults hold; dev/run.sh sets
/// the variables to work with stand-ins.
pub struct Env {
    pub secure: PathBuf,
    pub models: PathBuf,
    /// Where more drives for models are mounted.
    pub drives: PathBuf,
    pub engine_dirs: Vec<PathBuf>,
    /// Set: engines are run with this program directly, not through systemd.
    pub podman: Option<String>,
    pub hugging_face: String,
    pub pirate_face: String,
    pub open_face: String,
    pub github_api: String,
    pub github_raw: String,
    /// Where Agent World is.
    pub agent_world: String,
    /// Where searches go.
    pub search: crate::websearch::Services,
    /// The documentation kept for apps. It isn't private, so it stays with the models.
    pub docs: PathBuf,
    /// Where documentation comes from.
    pub doc_sites: crate::docs::Sites,
    /// The socket of halos-web, which reads pages.
    pub web_socket: PathBuf,
    /// The list of public prices. See costs.rs.
    pub prices: String,
    /// The exchange rates. See costs.rs.
    pub rates: String,
    /// Pretend to be a Strix Halo with this much memory.
    pub fake_memory: Option<u64>,
    /// The Hugging Face stand-in has small files with other hashes: read them from there.
    pub fake_files: bool,
    /// Pretend to run from the network.
    pub fake_live: bool,
    /// Pretend the engine can make audio, as the stand-in for it does.
    pub fake_audio: Option<bool>,
    /// Pretend that the user started it to install halOS.
    pub fake_install: bool,
    pub ui: PathBuf,
}

impl Env {
    pub fn read() -> Env {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let secure: PathBuf = var("HALOS_STATE_DIR").map_or(system::SECURE.into(), Into::into);
        let ui = var("HALOS_UI_DIR").map(PathBuf::from).unwrap_or_else(|| {
            let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/dist");
            if var("HALOS_PODMAN").is_some() {
                dev
            } else {
                "/usr/share/halos/ui".into()
            }
        });
        let models: PathBuf = var("HALOS_MODELS_DIR").map_or(system::MODELS.into(), Into::into);
        Env {
            drives: if var("HALOS_PODMAN").is_some() {
                models.with_file_name("drives")
            } else {
                halos::drives::DRIVES.into()
            },
            engine_dirs: updates::engine_dirs(&secure),
            docs: var("HALOS_DOCS_DIR").map_or(models.with_file_name("docs"), Into::into),
            doc_sites: crate::docs::Sites::read(var),
            secure,
            models,
            podman: var("HALOS_PODMAN"),
            hugging_face: var("HALOS_HF_ENDPOINT")
                .unwrap_or_else(|| halos::model::HUGGING_FACE.into()),
            pirate_face: var("HALOS_PIRATEFACE").unwrap_or("https://pirateface.co".into()),
            open_face: var("HALOS_OPENFACE").unwrap_or("https://openface.co".into()),
            github_api: var("HALOS_GITHUB_API").unwrap_or("https://api.github.com".into()),
            github_raw: var("HALOS_GITHUB_RAW").unwrap_or(halos::model::GITHUB.into()),
            agent_world: var("HALOS_AGENTWORLD").unwrap_or(crate::agentworld::SITE.into()),
            search: crate::websearch::Services {
                brave: var("HALOS_BRAVE_API").unwrap_or("https://api.search.brave.com".into()),
                tavily: var("HALOS_TAVILY_API").unwrap_or("https://api.tavily.com".into()),
                searxng: var("HALOS_SEARXNG").unwrap_or_else(|| {
                    format!("http://127.0.0.1:{}", halos::searxng::engine().port)
                }),
            },
            web_socket: var("HALOS_WEB_SOCKET")
                .map_or("/run/halos-web/web.sock".into(), Into::into),
            prices: var("HALOS_PRICES").unwrap_or(crate::costs::LIST.into()),
            rates: var("HALOS_RATES").unwrap_or(crate::costs::RATES.into()),
            fake_memory: var("HALOS_FAKE_HARDWARE").and_then(|v| v.parse().ok()),
            fake_files: var("HALOS_FAKE_SCALE").is_some(),
            fake_live: var("HALOS_FAKE_LIVE").is_some(),
            fake_audio: var("HALOS_FAKE_AUDIO").map(|v| v == "1"),
            fake_install: var("HALOS_FAKE_LIVE").as_deref() == Some("install"),
            ui,
        }
    }

    pub fn dev(&self) -> bool {
        self.podman.is_some()
    }

    /// Whether the settings can be read: on an installed system they are on an encrypted disk.
    pub fn open(&self) -> bool {
        self.dev() || system::is_mounted(system::SECURE)
    }
}

type Stamp = Vec<Option<SystemTime>>;

/// What tells one state of a file from the next: each save makes a new file in its place.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FileStamp {
    changed: SystemTime,
    size: u64,
    inode: u64,
}

impl FileStamp {
    fn of(path: &Path) -> Option<FileStamp> {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).ok()?;
        Some(FileStamp {
            changed: m.modified().ok()?,
            size: m.len(),
            inode: m.ino(),
        })
    }
}

pub struct App {
    pub env: Env,
    pub web: Mutex<Option<auth::Web>>,
    /// Requests counted since the last save. See auth::Web.
    pub usage_changed: AtomicBool,
    pub usage: crate::usage::Usage,
    pub made: crate::made::Made,
    pub costs: crate::costs::Costs,
    pub own: crate::own::Own,
    pub jobs: jobs::Jobs,
    pub making: making::Makings,
    pub adapters: crate::adapters::Adapters,
    pub engine: engines::Runtime,
    pub machine: machine::Machine,
    pub health: health::Health,
    /// Held while a drive is added.
    pub drives: Mutex<()>,
    pub chats: chats::Chats,
    pub projects: projects::Projects,
    pub voices: crate::voices::Voices,
    pub apps: crate::apps::Apps,
    pub artifacts: crate::artifacts::Artifacts,
    pub memories: crate::memories::Memories,
    pub autosave: autosave::Autosave,
    pub idle: idle::Idle,
    pub switch: crate::switch::Switcher,
    pub line: crate::line::Line,
    pub speed: speed::Speed,
    pub tune: crate::tune::Tune,
    pub bench: crate::bench::Bench,
    pub selftest: selftest::SelfTest,
    pub updates: updates::Updates,
    pub programs: loom::Programs,
    pub shares: crate::shares::Shares,
    pub ejected: crate::usb::Ejected,
    pub newer: crate::newer::Newer,
    pub check: crate::check::Check,
    pub recovery: recovery::Recovery,
    pub live: live::Pretend,
    pub iommu: crate::iommu::Pretend,
    pub pool: crate::pool::Pool,
    pub https: https::Https,
    pub mail: crate::mail::Mail,
    pub phone: crate::phone::Phone,
    pub webhook: crate::webhook::Webhook,
    pub websearch: crate::websearch::Web,
    pub docs: crate::docs::Docs,
    pub network: crate::network::Network,
    pub audio: crate::audio::Audio,
    pub images: crate::images::Images,
    pub comfy: crate::comfyui::Comfy,
    pub folding: crate::folding::Folding,
    pub agentworld: crate::agentworld::AgentWorld,
    /// What the files that requests carry to be worked on hold.
    pub uploads: crate::room::Rooms,
    pub installed: crate::installed::Installed,
    pub second: crate::second::Second,
    pub http: reqwest::Client,
    config_lock: Mutex<()>,
    config_kept: Mutex<Option<(Option<FileStamp>, Config)>>,
    engines: Mutex<Option<(Stamp, Vec<Arc<Engine>>)>>,
    fake_files: Mutex<HashMap<String, models::Tree>>,
}

impl App {
    pub fn new(env: Env) -> Result<App> {
        // The HTTP client wants it, also for plain HTTP.
        https::prepare();
        Ok(App {
            env,
            web: Mutex::new(None),
            usage_changed: AtomicBool::new(false),
            usage: Default::default(),
            made: Default::default(),
            costs: Default::default(),
            own: Default::default(),
            adapters: Default::default(),
            jobs: Default::default(),
            making: Default::default(),
            engine: Default::default(),
            machine: Default::default(),
            health: Default::default(),
            chats: Default::default(),
            projects: Default::default(),
            voices: Default::default(),
            apps: Default::default(),
            artifacts: Default::default(),
            memories: Default::default(),
            line: Default::default(),
            autosave: Default::default(),
            idle: Default::default(),
            switch: Default::default(),
            speed: Default::default(),
            tune: Default::default(),
            bench: Default::default(),
            selftest: Default::default(),
            updates: Default::default(),
            programs: Default::default(),
            shares: Default::default(),
            ejected: Default::default(),
            newer: Default::default(),
            check: Default::default(),
            recovery: Default::default(),
            live: Default::default(),
            drives: Default::default(),
            iommu: Default::default(),
            pool: Default::default(),
            https: Default::default(),
            mail: Default::default(),
            phone: Default::default(),
            webhook: Default::default(),
            websearch: Default::default(),
            docs: Default::default(),
            network: Default::default(),
            audio: Default::default(),
            images: Default::default(),
            comfy: Default::default(),
            folding: Default::default(),
            agentworld: Default::default(),
            uploads: crate::room::Rooms::new(
                crate::room::UPLOADS_TOGETHER,
                crate::room::UPLOADS_EACH,
            ),
            installed: Default::default(),
            second: Default::default(),
            // For engines and add-ons only, which halOS follows nowhere. See halos::run::to_container.
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            config_lock: Mutex::new(()),
            config_kept: Mutex::new(None),
            engines: Mutex::new(None),
            fake_files: Default::default(),
        })
    }

    fn config_file(&self) -> PathBuf {
        self.env.secure.join("halos.json")
    }

    /// The engine settings. Read again only when the file changed: the `halos` command writes
    /// it too, so what is kept goes by the file, not by what halosd itself wrote.
    pub fn config(&self) -> Result<Config> {
        let path = if self.env.dev() {
            self.config_file()
        } else {
            config::check_open()?;
            config::path()
        };
        let stamp = FileStamp::of(&path);
        if let Some((s, c)) = &*lock(&self.config_kept)
            && stamp.is_some()
            && *s == stamp
        {
            return Ok(c.clone());
        }
        let c = config::read(&path)?;
        *lock(&self.config_kept) = Some((stamp, c.clone()));
        Ok(c)
    }

    pub fn change_config<T>(&self, change: impl FnOnce(&mut Config) -> T) -> Result<T> {
        let _one = lock(&self.config_lock);
        let mut c = self.config()?;
        let out = change(&mut c);
        if self.env.dev() {
            system::write_file(&self.config_file(), &serde_json::to_vec_pretty(&c)?, 0o600)?;
        } else {
            config::save(&c)?;
        }
        Ok(out)
    }

    /// Memory the system sees, in GiB.
    pub fn memory_gib(&self) -> u64 {
        match self.env.fake_memory {
            Some(m) => m - if m <= 64 { 2 } else { 3 },
            None => system::memory_gib(),
        }
    }

    /// Every engine with the models the user added. Read again only when a file changed.
    pub fn engines(&self) -> Vec<Arc<Engine>> {
        let mut dirs = self.env.engine_dirs.clone();
        dirs.push(self.env.secure.join("models"));
        let stamp: Stamp = dirs
            .iter()
            .map(|d| std::fs::metadata(d).and_then(|m| m.modified()).ok())
            .collect();
        let mut kept = lock(&self.engines);
        if let Some((s, e)) = &*kept
            && *s == stamp
        {
            return e.clone();
        }
        let fake = lock(&self.fake_files);
        let mut all: Vec<Engine> = engine::load_all(&self.env.engine_dirs)
            .into_iter()
            .map(|mut e| {
                models::use_files_of(&mut e, &fake);
                let mut added = run::added_models(&self.env.secure, &e.id);
                for m in &mut added {
                    let folder = halos::model::folder_in(&self.env.models, &e, m);
                    crate::loom::measure_again(&folder, m);
                }
                e.with_models(added)
            })
            .collect();
        engine::share_loom(&mut all);
        let all: Vec<Arc<Engine>> = all.into_iter().map(Arc::new).collect();
        *kept = Some((stamp, all.clone()));
        all
    }

    pub fn engine(&self, id: &str) -> Result<Arc<Engine>> {
        self.engines()
            .into_iter()
            .find(|e| e.id == id)
            .with_context(|| format!("there is no engine called {id}"))
    }

    /// The engine a download is for, which can also be the maker of sounds or of pictures.
    pub fn downloads_for(&self, id: &str) -> Result<Arc<Engine>> {
        let beside = match id {
            halos::audio::ID => Some(halos::audio::engine()),
            halos::images::ID => Some(halos::images::engine()),
            halos::searxng::ID => Some(halos::searxng::engine()),
            _ => None,
        };
        if let Some(mut e) = beside {
            models::use_files_of(&mut e, &lock(&self.fake_files));
            return Ok(Arc::new(e));
        }
        self.engine(id)
    }

    pub fn learn_fake_files(&self) -> Result<()> {
        let known = models::fake_trees(self)?;
        *lock(&self.fake_files) = known;
        *lock(&self.engines) = None;
        Ok(())
    }
}

/// For a step that nothing waits for: what comes after it goes on, and the log says what went
/// wrong. `what` names the step, such as "noting which alerts were sent".
pub fn logged<T>(what: &str, done: std::result::Result<T, impl Into<Fail>>) -> Option<T> {
    done.map_err(|e| eprintln!("halosd: {what}: {}", e.into().1))
        .ok()
}

/// Opens or closes a port of this machine for the networks around it, now and after a restart.
pub fn firewall(app: &App, port: u16, open: bool) {
    if app.env.dev() {
        return;
    }
    let what = format!("--{}-port={port}/tcp", if open { "add" } else { "remove" });
    for keep in [&["--permanent"][..], &[]] {
        let mut c = std::process::Command::new("firewall-cmd");
        if let Err(e) = halos::system::run(c.args(keep).arg(&what)) {
            eprintln!("halosd: the firewall: {e:#}");
        }
    }
}

/// Runs work that waits for the disk or another program away from the request threads.
pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Answer<T> + Send + 'static,
) -> Answer<T> {
    match tokio::task::spawn_blocking(work).await {
        Ok(r) => r,
        Err(_) => refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something went wrong inside halOS. Try again.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use crate::idle::test_app;

    #[test]
    fn the_engine_settings_are_read_again_when_the_file_changed() {
        let app = test_app("config-kept");
        assert_eq!(app.config().unwrap().active, None);
        app.change_config(|c| c.active = Some("halogen".into()))
            .unwrap();
        assert_eq!(app.config().unwrap().active.as_deref(), Some("halogen"));
        // The `halos` command writes the file too, without telling halosd.
        let mut c = app.config().unwrap();
        c.active = Some("llama".into());
        let text = serde_json::to_vec_pretty(&c).unwrap();
        halos::system::write_file(&app.env.secure.join("halos.json"), &text, 0o600).unwrap();
        assert_eq!(app.config().unwrap().active.as_deref(), Some("llama"));
        // A damaged file is an error, and what was read before doesn't stand in for it.
        std::fs::write(app.env.secure.join("halos.json"), "{").unwrap();
        assert!(app.config().is_err());
    }
}
