//! Turns an engine file and the user's choices into a container: a Podman unit file and the
//! engine's variables.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::adapters::{self, Adapter};
use crate::config::Choice;
use crate::engine::{CACHE, Engine, Format, Model, Reach, is_plain_word};
use crate::model::cache_dir;
use crate::system::MODELS;

/// One engine runs at a time, always under this name.
pub const NAME: &str = "halos-engine-main";
/// The engines' network: no way out, no DNS. An engine never needs the internet to answer.
pub const NETWORK: &str = "halos-engine.network";

/// Added to the memory for conversations: an engine keeps a little of it for itself.
const POOL_SPARE: u64 = 128 << 20;

/// The variables the engine starts with. Later lines win: the model's starting settings for this
/// machine, then the user's, then what the engine file fixes.
pub fn variables(
    engine: &Engine,
    model: Option<&Model>,
    choice: &Choice,
    api_key: &str,
    memory_gib: u64,
) -> Result<BTreeMap<String, String>> {
    let mut values = model.map_or_else(BTreeMap::new, |m| m.defaults_for(memory_gib));
    // The settings are about writing text, and a package that makes something else gets none of them.
    let writes = model.is_none_or(Model::writes);
    if writes {
        values.extend(choice.settings.clone());
    }
    if writes {
        start_values(engine, model, &mut values);
    }
    let mut env = BTreeMap::new();
    for (name, value) in values {
        let setting = engine.setting(&name)?;
        setting.check_value(&value)?;
        if let Some(v) = setting.env_value(&value) {
            for other in &setting.also {
                env.insert(other.clone(), v.clone());
            }
            env.insert(name, v);
        }
    }
    if let (Some(s), Some(m)) = (&engine.memory, model.filter(|m| m.format == Format::Native))
        && let Some(context) = env.get(&s.context).and_then(|c| c.parse().ok())
    {
        let reach = m.reach.unwrap_or_default();
        ensure!(
            context <= reach.most,
            "{} takes at most {} tokens in one conversation. Choose a shorter one",
            m.name,
            reach.most
        );
        if let (Some(name), Some(factor)) = (&s.stretch, reach.stretch(context)) {
            env.insert(name.clone(), factor.to_string());
        }
    }
    // A Loom package brings its own context, but Halogen holds the number to the limit of its own
    // models and won't start above it without the factor. The package itself never sees it.
    if let Some(s) = &engine.memory
        && let Some(name) = &s.stretch
        && model.is_some_and(|m| m.format == Format::Loom)
        && let Some(context) = env.get(&s.context).and_then(|c| c.parse().ok())
        && let Some(factor) = Reach::default().stretch(context)
    {
        env.insert(name.clone(), factor.to_string());
    }
    for (name, value) in choice.extra.iter().filter(|_| writes) {
        engine.check_extra(name, value)?;
        env.insert(name.clone(), value.clone());
    }
    // Not left to the engine: it would take all the memory there is.
    if let Some(s) = &engine.memory
        && let Some(name) = &s.pool_bytes
    {
        let pool = env.get(&s.pool).and_then(|v| v.parse::<u64>().ok());
        let each = model.and_then(|m| m.memory.as_ref());
        let (Some(pool), Some(each)) = (pool, each) else {
            anyhow::bail!(
                "halOS doesn't know how much memory to give {} for this model",
                engine.name
            );
        };
        let bytes = (pool as f64 * each.position_bytes) as u64 + POOL_SPARE;
        env.insert(name.clone(), bytes.to_string());
    }
    if let Some(m) = model {
        for (k, v) in &m.env {
            env.insert(k.clone(), v.replace("{dir}", &format!("/models/{}", m.id)));
        }
    }
    if let Some(npu) = engine
        .npu
        .as_ref()
        .filter(|_| !choice.npu_models.is_empty())
    {
        env.insert(npu.models_env.clone(), choice.npu_models.join(","));
    }
    env.extend(engine.env.clone());
    if let Some(k) = &engine.api_key_env {
        env.insert(k.clone(), api_key.to_owned());
    }
    Ok(env)
}

/// What halOS sends for settings nobody chose, where the engine file says so.
pub fn start_values(engine: &Engine, model: Option<&Model>, values: &mut BTreeMap<String, String>) {
    let memory = engine.memory.as_ref();
    for s in &engine.settings {
        let Some(start) = &s.start else { continue };
        if values.contains_key(&s.env) {
            continue;
        }
        let mut start = start.clone();
        let number = |v: Option<&String>| v.and_then(|v| v.parse::<u64>().ok());
        if let Some(m) = memory {
            // Not longer than the model can take.
            if s.env == m.context
                && let Some(most) = model.and_then(|x| x.reach).map(|r| r.most)
                && number(Some(&start)).is_some_and(|n| n > most)
            {
                start = most.to_string();
            }
        }
        values.insert(s.env.clone(), start);
    }
    // Room for at least one conversation of the chosen length.
    if let Some(m) = memory
        && engine.setting(&m.pool).is_ok_and(|s| s.start.is_some())
    {
        let number = |k: &str| values.get(k).and_then(|v| v.parse::<u64>().ok());
        if let (Some(context), Some(pool)) = (number(&m.context), number(&m.pool))
            && pool < context
        {
            values.insert(m.pool.clone(), context.to_string());
        }
    }
}

/// Whether the engine compiles code for the GPU when it starts and keeps the result, as its engine
/// file says.
pub fn keeps_built_code(engine: &Engine) -> bool {
    engine.env.values().any(|v| v == CACHE)
}

/// Whether something keeps files over a restart: the engine file, or what the user turned on, by a
/// switch or by name.
pub fn keeps_cache(engine: &Engine, choice: &Choice) -> bool {
    let by_switch = choice.settings.iter().any(|(k, v)| {
        let s = engine.setting(k);
        s.is_ok_and(|s| s.env_value(v).as_deref() == Some(CACHE))
    });
    keeps_built_code(engine) || by_switch || choice.extra.values().any(|v| v == CACHE)
}

/// Podman takes each line as it stands, quotes included.
pub fn env_file(env: &BTreeMap<String, String>) -> String {
    env.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
}

/// What comes after the image's name. Empty: the image's own command.
pub fn command(
    engine: &Engine,
    model: Option<&Model>,
    env: &BTreeMap<String, String>,
    adapters: &[&Adapter],
) -> Result<Vec<String>> {
    let mut command = engine.command.clone();
    for (name, flag) in &engine.arguments {
        if let Some(v) = env.get(name) {
            // The user's own text could end up here, and systemd reads some signs as its own.
            ensure!(
                is_plain_word(v),
                "{name} can't have spaces, quotes, $, % or \\"
            );
            command.extend([flag.clone(), v.clone()]);
        }
    }
    command.extend(adapters::arguments(engine, model, adapters));
    Ok(command)
}

/// Says what has to change where the engine wouldn't start with the adapters that are on.
pub fn check_adapters(
    engine: &Engine,
    model: Option<&Model>,
    env: &BTreeMap<String, String>,
    adapters: &[&Adapter],
) -> Result<()> {
    let spec = engine.adapters.as_ref().filter(|_| !adapters.is_empty());
    let package = model.is_some_and(|m| m.format == Format::Loom);
    let rule = spec.and_then(|s| match &s.loom {
        Some(l) if package => adapters::in_the_way(&l.not_with, env),
        _ => adapters::in_the_way(&s.not_with, env),
    });
    if let Some(rule) = rule {
        anyhow::bail!(
            "{} can't use adapters while {rule} is set. Change that setting, or turn the adapters off",
            engine.name
        );
    }
    Ok(())
}

/// Where a container runs. The engine that chats has one place, a second model another.
pub struct Place<'a> {
    pub name: &'a str,
    /// The port it is reached on, on this machine only. Inside, the engine keeps its own.
    pub port: u16,
    /// More lines for `[Container]`.
    pub own: &'a str,
}

pub fn quadlet(
    engine: &Engine,
    model: Option<&Model>,
    choice: &Choice,
    env: &BTreeMap<String, String>,
    env_path: &str,
    adapters: &[&Adapter],
) -> Result<String> {
    let place = Place {
        name: NAME,
        port: engine.port,
        own: "",
    };
    quadlet_at(&place, engine, model, choice, env, env_path, adapters)
}

pub fn quadlet_at(
    place: &Place,
    engine: &Engine,
    model: Option<&Model>,
    choice: &Choice,
    env: &BTreeMap<String, String>,
    env_path: &str,
    adapters: &[&Adapter],
) -> Result<String> {
    let mut u = String::new();
    // Only this machine reaches the engine. The web service checks who asks and passes it on.
    write!(
        u,
        "# Written by halos each time the engine starts. Changes here are lost.\n\
         [Unit]\n\
         Description=halOS engine {id}\n\
         StartLimitIntervalSec=900\n\
         StartLimitBurst=3\n\
         \n\
         [Container]\n\
         Image={image}\n\
         Pull=never\n\
         ContainerName={name}\n\
         PublishPort=127.0.0.1:{host}:{port}\n\
         Network={NETWORK}\n\
         EnvironmentFile={env_path}\n\
         DropCapability=all\n\
         NoNewPrivileges=true\n\
         ReadOnly=true\n\
         StopTimeout=60\n",
        id = engine.id,
        image = engine.image,
        name = place.name,
        host = place.port,
        port = engine.port,
    )?;
    u += place.own;
    if !engine.writable.is_empty() {
        // Podman's own temporary folders are in memory, which a model needs. These are on disk.
        u += "ReadOnlyTmpfs=false\nTmpfs=/run\n";
        for w in &engine.writable {
            writeln!(u, "Volume={w}")?;
        }
    }
    let devices = devices(engine, choice);
    for d in &devices {
        writeln!(u, "AddDevice={d}")?;
    }
    if !devices.is_empty() {
        u += "PodmanArgs=--group-add=keep-groups\n";
    }
    if engine.host_ipc {
        u += "PodmanArgs=--ipc=host\nVolume=/dev/shm:/dev/shm\n";
    }
    if engine.unlimited_memlock {
        u += "Ulimit=memlock=-1:-1\n";
    }
    if let Some(m) = model {
        writeln!(u, "Volume={MODELS}/{id}:/models/{id}:ro,z", id = m.id)?;
    }
    if !choice.npu_models.is_empty() {
        writeln!(u, "Volume={MODELS}/npu:/models/npu:ro,z")?;
    }
    if keeps_cache(engine, choice) {
        let dir = cache_dir(Path::new(MODELS), &engine.id);
        writeln!(u, "Volume={}:{CACHE}:rw,z", dir.display())?;
    }
    let command = command(engine, model, env, adapters)?;
    if !command.is_empty() {
        writeln!(u, "Exec={}", command.join(" "))?;
    }
    write!(
        u,
        "\n[Service]\nRestart=on-failure\nRestartSec=30\nTimeoutStartSec=900\nTimeoutStopSec=90\n"
    )?;
    if engine.unlimited_memlock {
        u += "LimitMEMLOCK=infinity\n";
    }
    Ok(u)
}

/// What the engine needs from the machine, with the NPU when the user turned it on.
pub fn devices(engine: &Engine, choice: &Choice) -> Vec<String> {
    let npu = engine.npu.iter().filter(|_| !choice.npu_models.is_empty());
    engine
        .devices
        .iter()
        .chain(npu.flat_map(|n| &n.devices))
        .cloned()
        .collect()
}

/// The model the user picked, if the engine needs one.
pub fn chosen_model<'a>(engine: &'a Engine, choice: &Choice) -> Result<Option<&'a Model>> {
    match &choice.model {
        Some(id) => engine.model(id).map(Some),
        None if engine.model_required => {
            Err(anyhow::anyhow!("no model is chosen")).with_context(|| {
                format!(
                    "pick one with: sudo halos engine model {} <model>",
                    engine.id
                )
            })
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::halogen;

    #[test]
    fn an_engine_that_counts_bytes_gets_the_memory_for_conversations_in_bytes() {
        let e = Engine::parse(include_str!("../../../engines/vllm.json")).unwrap();
        let mut c = choice("qwen3-0.6b-vllm", &[("ARG_POOL", "65536")]);
        let m = chosen_model(&e, &c).unwrap();
        let env = variables(&e, m, &c, "key", 128).unwrap();
        let bytes = 65536 * 114688 + POOL_SPARE;
        assert_eq!(env["ARG_KV_BYTES"], bytes.to_string());
        let command = command(&e, m, &env, &[]).unwrap().join(" ");
        for part in [
            "--model /models/qwen3-0.6b-vllm".to_owned(),
            format!("--kv-cache-memory-bytes {bytes}"),
            "--max-model-len 32768".to_owned(),
        ] {
            assert!(command.contains(&part), "{command}");
        }
        // Room for one conversation, also where the user chose less.
        c.settings.insert("ARG_POOL".into(), "2048".into());
        let env = variables(&e, m, &c, "key", 128).unwrap();
        assert_eq!(
            env["ARG_KV_BYTES"],
            (32768 * 114688 + POOL_SPARE).to_string()
        );
    }

    fn choice(model: &str, settings: &[(&str, &str)]) -> Choice {
        Choice {
            model: Some(model.into()),
            npu_models: vec![],
            settings: settings
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn gufo_gets_its_files_and_settings_on_the_command_line() {
        let e = Engine::parse(include_str!("../../../engines/gufo.json")).unwrap();
        let m = e.model("qwen4-35b-a3b-gufo").unwrap();
        let choice = Choice {
            model: Some(m.id.clone()),
            ..Default::default()
        };
        let env = variables(&e, Some(m), &choice, "", 125).unwrap();
        let unit = quadlet(&e, Some(m), &choice, &env, "/x.env", &[]).unwrap();
        let exec = unit.lines().find(|l| l.starts_with("Exec=")).unwrap();
        for part in [
            "gufo serve --host 0.0.0.0 --port 8740 --no-download llm ",
            "--model /models/qwen4-35b-a3b-gufo/UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf",
            "--served-model-name qwen4-35b-a3b",
            "--mmproj /models/qwen4-35b-a3b-gufo/mmproj-BF16.gguf",
            "--dflash-model /models/qwen4-35b-a3b-gufo/Qwen4-35B-A3B-DFlash2-Q4_K_M.gguf",
            "--context 65536",
            "--sessions 2",
        ] {
            assert!(exec.contains(part), "{exec}");
        }
    }

    #[test]
    fn the_users_settings_win_over_the_memory_defaults() {
        let e = halogen();
        let c = choice("qwen3.8-27b", &[("HALOGEN_CTX", "32768")]);
        let m = chosen_model(&e, &c).unwrap();
        let env = variables(&e, m, &c, "key", 61).unwrap();
        assert_eq!(env["HALOGEN_CTX"], "32768");
        assert_eq!(env["HALOGEN_KV_SLOTS"], "2");
        assert_eq!(env["HALOGEN_API_KEY"], "key");
        assert_eq!(
            env["HALOGEN_CHECKPOINT"],
            "/models/qwen3.8-27b/qwen38-27b-ht4.hgn"
        );
        assert_eq!(env["HALOGEN_BIND"], "127.0.0.1");
    }

    #[test]
    fn a_setting_the_engine_does_not_have_stops_the_start() {
        let e = halogen();
        let c = choice("qwen3.8-27b", &[("LD_PRELOAD", "/x")]);
        assert!(variables(&e, chosen_model(&e, &c).unwrap(), &c, "k", 128).is_err());
    }

    #[test]
    fn other_variables_are_the_engines_own_and_not_fixed_ones() {
        let e = halogen();
        let with = |k: &str| {
            let mut c = choice("qwen3.8-27b", &[]);
            c.extra.insert(k.into(), "1".into());
            variables(&e, chosen_model(&e, &c).unwrap(), &c, "k", 128)
        };
        assert_eq!(with("HALOGEN_NEW_THING").unwrap()["HALOGEN_NEW_THING"], "1");
        for bad in [
            "LD_PRELOAD",
            "HALOGEN_PORT",
            "HALOGEN_API_KEY",
            "HALOGEN_CHECKPOINT",
        ] {
            assert!(with(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn no_model_no_start() {
        assert!(chosen_model(&halogen(), &Choice::default()).is_err());
    }

    #[test]
    fn settings_become_arguments_where_an_engine_takes_no_variables() {
        let e = Engine::parse(include_str!("../../../engines/tessera.json")).unwrap();
        let m = e.model("gemma-4-e4b-tessera").unwrap();
        let mut c = choice(&m.id, &[("ARG_KV", "on")]);
        let env = variables(&e, Some(m), &c, "k", 128).unwrap();
        let u = quadlet(&e, Some(m), &c, &env, "/e", &[]).unwrap();
        for want in [
            "Exec=serve --host 0.0.0.0 --port 8736 ",
            "--model /models/gemma-4-e4b-tessera",
            "--served-model-name gemma-4-e4b",
            "--manifest bit309",
            "--max-model-len 32768",
            "--kv-dtype fp8",
            // Without this folder, it compiles all its GPU code again at every start.
            "Volume=/var/lib/halos/models/.cache/tessera:/cache:rw,z",
        ] {
            assert!(u.contains(want), "{want}:\n{u}");
        }
        assert!(!u.contains("--mtp"), "{u}");

        c.settings.clear();
        let mut env = variables(&e, Some(m), &c, "k", 128).unwrap();
        assert!(
            !quadlet(&e, Some(m), &c, &env, "/e", &[])
                .unwrap()
                .contains("--kv-dtype")
        );
        env.insert("ARG_NAME".into(), "two words".into());
        assert!(quadlet(&e, Some(m), &c, &env, "/e", &[]).is_err());
    }

    #[test]
    fn the_container_is_closed_in() {
        let e = halogen();
        let u = quadlet(
            &e,
            Some(&e.models[0]),
            &Choice::default(),
            &Default::default(),
            "/run/halos/engine/env",
            &[],
        )
        .unwrap();
        for want in [
            "ReadOnly=true",
            "DropCapability=all",
            "NoNewPrivileges=true",
            "Network=halos-engine.network",
            "PublishPort=127.0.0.1:8731:8731",
            "Volume=/var/lib/halos/models/qwen3.8-flash-next:/models/qwen3.8-flash-next:ro,z",
            "AddDevice=/dev/kfd",
            "Pull=never",
        ] {
            assert!(u.lines().any(|l| l == want), "{want} is not in:\n{u}");
        }
    }

    #[test]
    fn the_cache_has_a_folder_only_when_it_is_on() {
        let e = halogen();
        let line = "Volume=/var/lib/halos/models/.cache/halogen:/cache:rw,z\n";
        let mut c = choice("qwen3.8-27b", &[]);
        let m = chosen_model(&e, &c).unwrap();
        let unit = |c: &Choice| quadlet(&e, m, c, &Default::default(), "/e", &[]).unwrap();
        assert!(!unit(&c).contains("/cache"));
        assert!(
            !variables(&e, m, &c, "k", 128)
                .unwrap()
                .contains_key("HALOGEN_CACHE_DIR")
        );
        c.settings.insert("HALOGEN_CACHE_DIR".into(), "on".into());
        assert!(unit(&c).contains(line));
        assert_eq!(
            variables(&e, m, &c, "k", 128).unwrap()["HALOGEN_CACHE_DIR"],
            "/cache"
        );
        // Written by hand, before there was a switch.
        c.settings.clear();
        c.extra.insert("HALOGEN_CACHE_DIR".into(), "/cache".into());
        assert!(unit(&c).contains(line));
    }

    #[test]
    fn a_longer_context_stretches_only_the_models_that_need_it() {
        let e = halogen();
        let yarn = |m: &str, tokens: &str| {
            let c = choice(m, &[("HALOGEN_CTX", tokens)]);
            let m = chosen_model(&e, &c).unwrap();
            variables(&e, m, &c, "k", 128).map(|v| v.get("HALOGEN_ROPE_YARN").cloned())
        };
        let flash = "qwen3.8-flash-next";
        assert_eq!(yarn(flash, "262144").unwrap(), None);
        assert_eq!(yarn(flash, "524288").unwrap().unwrap(), "2");
        assert_eq!(yarn(flash, "600000").unwrap().unwrap(), "4");
        assert_eq!(yarn(flash, "1048576").unwrap().unwrap(), "4");
        assert_eq!(yarn("qwen4-35b-a3b", "1048576").unwrap(), None);
        assert!(yarn("qwen3.8-27b", "524288").is_err());
        // One the user added has the reach of its family, also after it was written to the list.
        let mut own = e.model(flash).unwrap().clone();
        own.id = "own".into();
        let text = serde_json::to_string(&own).unwrap();
        assert!(!text.contains("reach"));
        let with = halogen().with_models(vec![serde_json::from_str(&text).unwrap()]);
        assert_eq!(with.model("own").unwrap().reach.unwrap().most, 1048576);
    }

    #[test]
    fn a_loom_package_past_halogens_limit_gets_the_factor_it_asks_for() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../engines");
        let mut all = crate::engine::load_all(&[dir.into()]);
        crate::engine::share_loom(&mut all);
        let e = all.iter().find(|e| e.id == "halogen").unwrap();
        let model = "loom-nemochonk-95b";
        let yarn = |settings: &[(&str, &str)]| {
            let c = choice(model, settings);
            let m = chosen_model(e, &c).unwrap();
            variables(e, m, &c, "k", 128)
                .unwrap()
                .get("HALOGEN_ROPE_YARN")
                .cloned()
        };
        // Left to the package, or short enough for Halogen.
        assert_eq!(yarn(&[]), None);
        assert_eq!(yarn(&[("HALOGEN_CTX", "131072")]), None);
        assert_eq!(yarn(&[("HALOGEN_CTX", "524288")]).unwrap(), "2");
        assert_eq!(yarn(&[("HALOGEN_CTX", "1048576")]).unwrap(), "4");
    }

    #[test]
    fn a_models_own_adapter_is_on_the_command_line() {
        let e = Engine::parse(include_str!("../../../engines/llama.json")).unwrap();
        let c = choice("ajax-9b-gguf", &[]);
        let m = chosen_model(&e, &c).unwrap();
        let env = variables(&e, m, &c, "key", 128).unwrap();
        let line = command(&e, m, &env, &[]).unwrap();
        let file = "/models/ajax-9b-gguf/ajax-adapter-f32.gguf";
        assert!(line.windows(2).any(|w| w == ["--lora", file]), "{line:?}");
    }

    #[test]
    fn values_the_engine_file_starts_with_give_way_to_the_users() {
        let e = Engine::parse(include_str!("../../../engines/llama.json")).unwrap();
        let env = |settings: &[(&str, &str)]| {
            let mut c = choice("m", settings);
            c.model = None;
            variables(&e, None, &c, "key", 128).unwrap()
        };
        let plain = env(&[]);
        assert_eq!(plain["LLAMA_ARG_CTX_SIZE"], "131072");
        assert_eq!(plain["LLAMA_ARG_KV_UNIFIED_PER_SLOT"], "65536");
        assert!(!plain.contains_key("LLAMA_ARG_CACHE_TYPE_V"));
        // A conversation longer than the memory for all of them makes that longer too.
        let long = env(&[("LLAMA_ARG_KV_UNIFIED_PER_SLOT", "262144")]);
        assert_eq!(long["LLAMA_ARG_CTX_SIZE"], "262144");
        let compact = env(&[("LLAMA_ARG_CACHE_TYPE_K", "on")]);
        assert_eq!(compact["LLAMA_ARG_CACHE_TYPE_K"], "q8_0");
        assert_eq!(compact["LLAMA_ARG_CACHE_TYPE_V"], "q8_0");
        let mut c = Choice::default();
        for fixed in [
            "LLAMA_ARG_MODEL",
            "LLAMA_ARG_CACHE_TYPE_V",
            "LLAMA_ARG_HOST",
        ] {
            c.extra = BTreeMap::from([(fixed.into(), "x".into())]);
            assert!(variables(&e, None, &c, "key", 128).is_err(), "{fixed}");
        }
    }

    #[test]
    fn npu_models_turn_the_npu_on() {
        let e = halogen();
        let mut c = choice("qwen3.8-27b", &[]);
        let m = chosen_model(&e, &c).unwrap();
        assert!(
            !quadlet(&e, m, &c, &Default::default(), "/e", &[])
                .unwrap()
                .contains("accel")
        );
        assert!(
            !variables(&e, m, &c, "k", 128)
                .unwrap()
                .contains_key("HALOGEN_NPU_MODELS")
        );
        c.npu_models = e.npu.as_ref().unwrap().suggested.clone();
        let u = quadlet(&e, m, &c, &Default::default(), "/e", &[]).unwrap();
        assert!(u.contains("AddDevice=/dev/accel/accel0\n"));
        assert!(u.contains("Volume=/var/lib/halos/models/npu:/models/npu:ro,z\n"));
        let env = variables(&e, m, &c, "k", 128).unwrap();
        assert!(env["HALOGEN_NPU_MODELS"].contains("decider-0.8b,"));
    }
}
