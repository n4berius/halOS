//! The extra that makes pictures: stable-diffusion.cpp in a small container of its own, beside the
//! engine that chats. Like the one for sounds (see `audio`), it is no engine of the list and comes
//! with halOS instead of from an engine file.
//!
//! Its server holds one model, so asking for the other one starts it again. It runs once somebody
//! asks for a picture, and gives the model's memory back after a while.

use std::sync::LazyLock;

use anyhow::Result;

use crate::addon;
use crate::engine::{Engine, Model};

/// What downloads and the like call it, where an engine's id goes.
pub const ID: &str = "images";
pub const CONTAINER: &str = "halos-images";
/// The server's program. The image starts the command line tool by itself.
pub const PROGRAM: &str = "/sd-server";
/// A model that made nothing for this many seconds leaves memory.
const IDLE_S: u32 = 5 * 60;

/// What it is and the models it has, in the form of an engine file.
pub fn engine() -> Engine {
    // The file is part of the program, so it is read once.
    static OWN: LazyLock<Engine> = LazyLock::new(|| {
        Engine::parse(include_str!("images.json")).expect("halOS's own file is right")
    });
    OWN.clone()
}

/// The arguments after the image's name, for serving this model. Its folder is `/models/<id>`.
pub fn arguments(engine: &Engine, model: &Model) -> Vec<String> {
    // The picture files don't carry the prompt and the settings: people pass pictures on.
    let mut all: Vec<String> = [
        "--listen-ip",
        "0.0.0.0",
        "--listen-port",
        &engine.port.to_string(),
        "--disable-image-metadata",
        "--weight-residency-ttl",
        &IDLE_S.to_string(),
    ]
    .map(String::from)
    .to_vec();
    let dir = format!("/models/{}", model.id);
    // An engine file holds variables, so `SD_CFG_SCALE` there is the server's `--cfg-scale` here.
    // An empty one is a switch without a value.
    for (name, value) in &model.env {
        let flag = name.trim_start_matches("SD_").to_lowercase();
        // The one flag the server spells with an underscore.
        all.push(match flag.as_str() {
            "llm_vision" => format!("--{flag}"),
            _ => format!("--{}", flag.replace('_', "-")),
        });
        if !value.is_empty() {
            all.push(value.replace("{dir}", &dir));
        }
    }
    all
}

fn quadlet(engine: &Engine, model: &Model) -> Result<String> {
    // As a container's first program the server ignores SIGTERM, and stopping it took 20 seconds and
    // counted as a failure. With a small init before it, it ends at once, with 143.
    let own = format!("Entrypoint={PROGRAM}\nPodmanArgs=--init\n");
    let args = arguments(engine, model);
    let unit = addon::quadlet(engine, CONTAINER, "pictures", &[model], &own, &args)?;
    Ok(unit + "SuccessExitStatus=143\n")
}

/// Starts it with this model, on an installed system.
pub fn start(engine: &Engine, model: &Model) -> Result<()> {
    addon::check_devices(engine)?;
    stop()?;
    addon::start(engine, CONTAINER, &quadlet(engine, model)?)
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
    fn the_server_gets_one_model_and_keeps_prompts_out_of_pictures() {
        let e = engine();
        let m = e.model("z-image-turbo").unwrap();
        let u = quadlet(&e, m).unwrap();
        assert!(u.contains("PublishPort=127.0.0.1:8738:8738\n"));
        assert!(u.contains("Network=halos-engine.network\n"));
        assert!(u.contains("Entrypoint=/sd-server\n"));
        // It stops when asked to, and that isn't a failure.
        assert!(u.contains("PodmanArgs=--init\n"));
        assert!(u.ends_with("SuccessExitStatus=143\n"));
        assert!(u.contains("z-image-turbo:ro,z") && !u.contains("flux2"));
        assert!(u.contains("--disable-image-metadata"));
        assert!(u.contains("--diffusion-model /models/z-image-turbo/z_image_turbo-Q8_0.gguf"));
        let edits = quadlet(&e, e.model("qwen-image-edit-2511").unwrap()).unwrap();
        assert!(edits.contains("--llm_vision /models/qwen-image-edit-2511/"));
        assert!(edits.contains("--mmap --model-args qwen_image_zero_cond_t=true"));
        // Every file a model names to the server is one that is downloaded.
        for m in &e.models {
            for value in m.env.values().filter_map(|v| v.strip_prefix("{dir}/")) {
                assert!(m.files.iter().any(|f| f.path == value), "{}: {value}", m.id);
            }
        }
    }
}
