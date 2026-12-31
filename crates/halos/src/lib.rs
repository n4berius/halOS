//! What halOS does, for the command line, the display menu and the web service to share.

pub mod adapters;
pub mod addon;
pub mod admin;
pub mod audio;
pub mod comfyui;
pub mod config;
pub mod drives;
pub mod engine;
pub mod fallback;
pub mod firmware;
pub mod folding;
pub mod images;
pub mod iommu;
pub mod live;
pub mod loom;
pub mod menu;
pub mod model;
pub mod network;
pub mod parts;
pub mod power;
pub mod remember;
pub mod run;
pub mod said;
pub mod searxng;
pub mod second;
pub mod ssh;
pub mod system;
pub mod unit;
pub mod update;
pub mod vault;
pub mod versions;

/// The version of this halOS. A security patch raises it without building the programs again, so an
/// installed system has it in a file.
pub fn version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        std::fs::read_to_string("/usr/share/halos/version")
            .map(|v| v.trim().to_owned())
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into())
    })
}
