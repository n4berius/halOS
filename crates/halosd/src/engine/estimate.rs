//! How much memory a model takes with these settings, before anybody starts it.

use std::collections::BTreeMap;

use halos::config::Choice;
use halos::engine::{Engine, Format, Model, READS_IMAGES};
use halos::unit;
use serde_json::{Value, json};

use crate::app::App;

const GIB: f64 = (1u64 << 30) as f64;
/// What each request that can run at once takes by itself.
const SLOT_GIB: f64 = 0.12;
const IMAGES_GIB: f64 = 2.0;
const SMALL_BATCH: u64 = 16384;
/// What Halogen gives a Loom program at most on the graphics chip, for the weights, the
/// conversations and the working memory together: 110,000,000,000 bytes, and less on a machine
/// where that is over 85% of the memory.
const LOOM_POOL_GIB: f64 = 102.4;
const LOOM_POOL_SHARE: f64 = 0.85;
/// A package made for the full limit can be a little larger and read the rest from the drive while
/// it runs, as DeepSeek-V4.1-Flash does with about 3 GiB. Beyond this it isn't such a package.
const LOOM_STREAMS_GIB: f64 = 6.0;
const NATIVE_CONTEXT: u64 = 262144;
const MAX_POOL: u64 = 1048576;
const SIZES: [u64; 12] = [
    4194304, 3145728, 2097152, 1048576, 786432, 524288, 393216, 262144, 196608, 131072, 65536,
    32768,
];

#[derive(Debug, Clone, PartialEq)]
pub struct Need {
    context: u64,
    pub pool: u64,
    slots: u64,
    small_batch: bool,
    model: f64,
    talk: f64,
    work: f64,
    npu: f64,
    reserve: f64,
}

impl Need {
    /// What the engine wants left free beside what it uses, in GiB.
    pub fn reserve(&self) -> f64 {
        self.reserve
    }
    pub fn used(&self) -> f64 {
        self.model + self.talk + self.work + self.npu
    }
    fn verdict(&self, total: f64) -> &'static str {
        let free = total - self.used();
        if free >= self.reserve - 0.5 {
            "fits"
        } else if free >= self.reserve * 0.8 {
            "tight"
        } else {
            "too_big"
        }
    }
}

/// The values in effect: the user's, or else the starting ones for this machine.
fn values(
    engine: &Engine,
    model: &Model,
    choice: &Choice,
    memory: u64,
) -> BTreeMap<String, String> {
    let mut values = model.defaults_for(memory);
    values.extend(choice.settings.clone());
    unit::start_values(engine, Some(model), &mut values);
    values
}

/// Whether the model reads pictures with these settings.
pub fn reads_images(engine: &Engine, model: &Model, choice: &Choice, memory: u64) -> bool {
    let Some(s) = &engine.memory else {
        return false;
    };
    match &s.images {
        Some(env) => {
            values(engine, model, choice, memory)
                .get(env)
                .map(String::as_str)
                == Some("on")
        }
        None => model.tags.iter().any(|t| t == READS_IMAGES),
    }
}

/// How many answers the engine writes at a time. None: nobody knows.
pub fn slots(engine: &Engine, model: &Model, choice: &Choice, memory: u64) -> Option<usize> {
    let env = &engine.memory.as_ref()?.slots;
    let set = values(engine, model, choice, memory)
        .get(env)
        .and_then(|v| v.parse().ok());
    set.or(model.memory.as_ref().map(|m| m.slots as usize))
        .filter(|n| *n > 0)
}

fn loom_pool(memory: u64) -> f64 {
    LOOM_POOL_GIB.min(memory as f64 * LOOM_POOL_SHARE)
}

/// Halogen doesn't give a Loom program more than its limit, however much memory the machine has.
fn over_halogens_limit(engine: &Engine, model: &Model) -> bool {
    let weights = model.memory.as_ref().map_or(0.0, |m| m.weights_gib);
    engine.id == "halogen"
        && model.format == Format::Loom
        && weights > LOOM_POOL_GIB + LOOM_STREAMS_GIB
}

/// None when nobody knows what this model takes.
pub fn need(engine: &Engine, model: &Model, choice: &Choice, memory: u64) -> Option<Need> {
    let (m, s) = (model.memory.as_ref()?, engine.memory.as_ref()?);
    let values = values(engine, model, choice, memory);
    let num = |env: &str| values.get(env).and_then(|v| v.parse::<u64>().ok());
    let on = |env: &Option<String>| {
        env.as_ref()
            .and_then(|e| values.get(e))
            .is_some_and(|v| v == "on")
    };
    let context = num(&s.context).unwrap_or(NATIVE_CONTEXT);
    let slots = num(&s.slots).unwrap_or(m.slots.into());
    // The engine reads in smaller parts by itself then.
    let stretched = model.reach.unwrap_or_default().stretch(context).is_some();
    let batch = s.batch.as_deref().and_then(num);
    let small_batch = stretched || batch.is_some_and(|b| b <= SMALL_BATCH);
    let position = if on(&s.compact) {
        m.position_bytes_compact
    } else {
        m.position_bytes
    };
    let npu = engine.npu_files_for(&choice.npu_models).unwrap_or_default();
    let mut n = Need {
        context,
        pool: 0,
        slots,
        small_batch,
        model: m.weights_gib + if on(&s.images) { IMAGES_GIB } else { 0.0 },
        talk: 0.0,
        work: if small_batch {
            m.work_small_gib
        } else {
            m.work_gib
        },
        npu: npu.iter().map(|m| m.download_gib as f64).sum(),
        reserve: s
            .reserve
            .as_deref()
            .and_then(num)
            .map_or(m.reserve_gib, |r| r as f64),
    };
    let talk = |pool: u64| pool as f64 * position / GIB + slots as f64 * SLOT_GIB;
    // The card gives the weights as files, and the working memory is halOS's guess. Neither can
    // take more than the runtime's limit.
    let pool = loom_pool(memory);
    let streams = if pool == LOOM_POOL_GIB {
        LOOM_STREAMS_GIB + IMAGES_GIB
    } else {
        0.0
    };
    let limited = model.format == Format::Loom && n.model <= pool + streams;
    if limited {
        n.model = n.model.min(pool);
        let left = pool - n.model - talk(num(&s.pool).unwrap_or(0));
        n.work = n.work.min(left.max(0.0));
    }
    n.pool = num(&s.pool).unwrap_or_else(|| {
        if s.per_slot {
            return context.saturating_mul(slots);
        }
        // Left alone, the engine takes twice the context, or as much of it as fits.
        let most = (context * 2).min(MAX_POOL).max(context);
        let room = memory as f64 - n.reserve - n.used() - slots as f64 * SLOT_GIB;
        let fits = if position > 0.0 && room > 0.0 {
            (room * GIB / position) as u64 / 1024 * 1024
        } else {
            0
        };
        most.min(fits).max(context)
    });
    n.talk = talk(n.pool);
    if limited {
        n.talk = n.talk.min(pool - n.model);
    }
    Some(n)
}

/// The smallest change that makes it fit: less kept ready first, then shorter conversations, then
/// a smaller prompt batch.
fn fix(
    engine: &Engine,
    model: &Model,
    choice: &Choice,
    memory: u64,
    now: &Need,
) -> Option<BTreeMap<String, String>> {
    let s = engine.memory.as_ref()?;
    let batches: &[bool] = if now.small_batch {
        &[true]
    } else if s.batch.is_none() {
        &[false]
    } else {
        &[false, true]
    };
    // With memory of its own for each request, fewer at once is the other way to make room.
    let slots: &[u64] = if s.per_slot && now.slots > 1 {
        &[now.slots, 1]
    } else {
        &[now.slots]
    };
    for (&small, &slots) in batches
        .iter()
        .flat_map(|b| slots.iter().map(move |n| (b, n)))
    {
        for context in std::iter::once(now.context).chain(
            SIZES
                .into_iter()
                .filter(|c| *c < now.context && *c >= 32768),
        ) {
            for pool in std::iter::once(now.pool).chain(SIZES) {
                // Nothing to set there: it follows from the two above.
                if (s.per_slot && pool != now.pool)
                    || (!s.per_slot && (pool > now.pool || pool < context))
                {
                    continue;
                }
                let mut change = BTreeMap::new();
                if pool != now.pool && !s.per_slot {
                    change.insert(s.pool.clone(), pool.to_string());
                }
                if context != now.context {
                    change.insert(s.context.clone(), context.to_string());
                }
                if slots != now.slots {
                    change.insert(s.slots.clone(), slots.to_string());
                }
                if let Some(batch) = s.batch.as_ref().filter(|_| small && !now.small_batch) {
                    change.insert(batch.clone(), SMALL_BATCH.to_string());
                }
                let mut c = choice.clone();
                c.settings.extend(change.clone());
                if need(engine, model, &c, memory)?.verdict(memory as f64) == "fits" {
                    return Some(change);
                }
            }
        }
    }
    None
}

/// "fits", "tight" or "too_big" on a machine with this much memory, as the estimate says it.
pub fn verdict(e: &Engine, m: &Model, choice: &Choice, memory: u64) -> String {
    estimate(e, Some(m), choice, memory)["verdict"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// 125 GiB that the system sees is a machine with 128 GB.
pub fn installed_gib(usable: u64) -> u64 {
    [16, 32, 48, 64, 96, 128, 192, 256]
        .into_iter()
        .find(|m| *m >= usable)
        .unwrap_or(usable)
}

/// The estimate for this machine now. What halOS itself uses is measured, and a part of what is kept
/// for the system.
pub fn estimate_here(app: &App, e: &Engine, m: Option<&Model>, choice: &Choice) -> Value {
    with_own(
        estimate(e, m, choice, app.memory_gib()),
        crate::own::gib(app),
    )
}

fn with_own(mut est: Value, own: f64) -> Value {
    let Some(all) = est["segments"].as_array_mut() else {
        return est;
    };
    let Some(at) = all.iter().position(|s| s["name"] == "System reserve") else {
        return est;
    };
    let reserve = all[at]["gib"].as_f64().unwrap_or(0.0);
    let own = own.min(reserve);
    let round = |n: f64| (n * 1000.0).round() / 1000.0;
    if own > 0.0 {
        all[at]["gib"] = json!(round(reserve - own));
        all.insert(at, json!({ "name": "halOS", "gib": round(own) }));
    }
    est
}

fn estimate(engine: &Engine, model: Option<&Model>, choice: &Choice, memory: u64) -> Value {
    let total = memory as f64;
    let answer = |segments: Vec<(&str, f64)>, used: f64, verdict: &str, text: String, fix| {
        let segments: Vec<Value> = segments
            .into_iter()
            .map(|(name, gib)| json!({ "name": name, "gib": (gib * 10.0).round() / 10.0 }))
            .collect();
        json!({ "total_gib": memory, "segments": segments, "used_gib": (used * 10.0).round() / 10.0,
                "verdict": verdict, "text": text, "fix": fix })
    };
    let nothing: Option<BTreeMap<String, String>> = None;
    let Some(model) = model else {
        return answer(
            vec![("Free", total)],
            0.0,
            "fits",
            "Choose a model to see how much memory it takes.".into(),
            nothing,
        );
    };
    let small = || {
        format!(
            "This model needs a machine with at least {} GB of memory.",
            installed_gib(model.min_memory_gib)
        )
    };
    let Some(n) = need(engine, model, choice, memory) else {
        if memory < model.min_memory_gib {
            return answer(vec![("Free", total)], 0.0, "too_big", small(), nothing);
        }
        return answer(
            vec![("Free", total)],
            0.0,
            "fits",
            "halOS doesn't know how much memory this model takes.".into(),
            nothing,
        );
    };
    let used = n.used();
    let left = (total - used).max(0.0);
    let reserve = n.reserve.min(left);
    let mut segments = vec![("Model", n.model)];
    if n.talk > 0.05 {
        segments.push(("Conversations", n.talk));
    }
    segments.push(("Working memory", n.work));
    if n.npu > 0.0 {
        segments.push(("NPU models", n.npu));
    }
    segments.push(("System reserve", reserve));
    segments.push(("Free", left - reserve));

    if memory < model.min_memory_gib {
        return answer(segments, used, "too_big", small(), nothing);
    }
    if over_halogens_limit(engine, model) {
        let text = format!(
            "Too big for Halogen. It takes about {:.0} GiB, and Halogen gives a Loom program at \
             most {LOOM_POOL_GIB:.0} GiB.",
            n.model
        );
        return answer(segments, used, "too_big", text, nothing);
    }
    let verdict = n.verdict(total);
    let fix = if verdict == "fits" {
        None
    } else {
        fix(engine, model, choice, memory, &n)
    };
    let text = match verdict {
        "fits" => format!(
            "Fits. It takes about {used:.0} of {memory} GiB and keeps {:.0} GiB free for the system.",
            left
        ),
        "tight" => format!(
            "Tight. It leaves {left:.0} GiB for the system, and {:.0} GiB is better.",
            n.reserve
        ),
        _ if used > total => {
            format!("Too big. It takes about {used:.0} GiB and this machine has {memory} GiB.")
        }
        _ => format!(
            "Too big. It leaves only {left:.0} GiB for the system, which needs about {:.0} GiB.",
            n.reserve
        ),
    };
    answer(segments, used, verdict, text, fix)
}

/// What the engine does with a setting nobody touched, as the value the form shows. Empty: the
/// engine decides.
pub fn default_value(engine: &Engine, model: Option<&Model>, env: &str, memory: u64) -> String {
    let plain = Choice::default();
    if let Some(m) = model.filter(|m| m.format == Format::Native) {
        if let Some(v) = m.defaults_for(memory).remove(env) {
            return v;
        }
        let mut started = BTreeMap::new();
        unit::start_values(engine, Some(m), &mut started);
        if let Some(v) = started.remove(env) {
            return v;
        }
        if let (Some(s), Some(n)) = (&engine.memory, need(engine, m, &plain, memory)) {
            if env == s.context {
                return n.context.to_string();
            } else if env == s.pool {
                return n.pool.to_string();
            } else if env == s.slots {
                return n.slots.to_string();
            } else if Some(env) == s.reserve.as_deref() {
                return format!("{:.0}", n.reserve);
            }
        }
    }
    if model.is_some_and(|m| m.format == Format::Loom)
        && engine
            .memory
            .as_ref()
            .is_some_and(|s| [&s.context, &s.pool, &s.slots].contains(&&env.to_owned()))
    {
        // The package decides.
        return String::new();
    }
    // The engine file says it in words where it isn't a value.
    engine
        .setting(env)
        .ok()
        .and_then(|s| Some((s, s.default.clone()?)))
        .filter(|(s, d)| s.check_value(d).is_ok())
        .map_or(String::new(), |(_, d)| d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn halogen() -> Engine {
        Engine::parse(include_str!("../../../../engines/halogen.json")).unwrap()
    }
    fn verdict(model: &str, settings: &[(&str, &str)], memory: u64) -> Value {
        let e = halogen();
        let c = Choice {
            settings: settings
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        };
        estimate(&e, Some(e.model(model).unwrap()), &c, memory)
    }

    #[test]
    fn the_right_models_fit() {
        let v = |m, gib| verdict(m, &[], gib)["verdict"].as_str().unwrap().to_owned();
        assert_eq!(v("qwen3.8-flash-next", 125), "fits");
        for m in ["qwen4-35b-a3b", "qwen4-35b-a3b-ht5"] {
            assert_eq!(v(m, 125), "fits");
            assert_eq!(v(m, 62), "too_big");
        }
        assert_eq!(v("qwen3.8-27b", 125), "fits");
        assert_eq!(v("qwen3.8-27b", 62), "fits");
        assert_eq!(v("qwen3.8-flash-next", 62), "too_big");
    }

    #[test]
    fn loom_packages_are_counted_within_their_runtime_limit() {
        // The AMD packages come from the Loom engine's file.
        let loom = Engine::parse(include_str!("../../../../engines/loom.json")).unwrap();
        let mut all = [halogen(), loom];
        halos::engine::share_loom(&mut all);
        let e = &all[0];
        let mut m = e.model("loom-qwen3-0.6b").unwrap().clone();
        let mut at = |weights: f64, gib| {
            m.memory = Some(crate::loom::loom_memory(weights));
            estimate(e, Some(&m), &Choice::default(), gib)
        };
        // Agnes-3.1-Pro without its PLE tables, and DeepSeek-V4.1-Flash without its Engram tables.
        for weights in [63.2, 105.3] {
            let v = at(weights, 125);
            assert_eq!(v["verdict"], "fits", "{v}");
            assert!(v["used_gib"].as_f64().unwrap() <= 102.6, "{v}");
        }
        assert_eq!(at(63.2, 62)["verdict"], "too_big");
        assert_eq!(at(105.3, 94)["verdict"], "too_big");
        assert_eq!(at(158.5, 125)["verdict"], "too_big");
        assert_eq!(at(120.0, 125)["verdict"], "too_big");
        // Halogen's limit holds on a larger machine too.
        assert_eq!(at(161.0, 188)["verdict"], "too_big");
        assert_eq!(at(105.3, 188)["verdict"], "fits");
    }

    #[test]
    fn halos_itself_is_a_part_of_the_reserve() {
        let gib = |e: &Value, name: &str| {
            let all = e["segments"].as_array().unwrap();
            let s = all.iter().find(|s| s["name"] == name);
            s.map(|s| s["gib"].as_f64().unwrap())
        };
        let e = verdict("qwen3.8-flash-next", &[], 125);
        let before = gib(&e, "System reserve").unwrap();
        assert_eq!(with_own(e.clone(), 0.0), e);
        let e = with_own(e, 0.0625);
        assert_eq!(gib(&e, "halOS"), Some(0.063));
        assert!((gib(&e, "System reserve").unwrap() + 0.0625 - before).abs() < 0.01);
    }

    #[test]
    fn the_parts_add_up_and_a_fix_fits() {
        let m = "qwen3.8-flash-next";
        let sum = |e: &Value| -> f64 {
            let all = e["segments"].as_array().unwrap();
            all.iter().map(|s| s["gib"].as_f64().unwrap()).sum()
        };
        let e = verdict(m, &[("HALOGEN_CTX", "65536")], 125);
        assert!((sum(&e) - 125.0).abs() < 1.0, "{e}");
        let mut set = vec![
            ("HALOGEN_KV_POOL_POSITIONS", "1048576"),
            ("HALOGEN_KV_SLOTS", "64"),
            ("HALOGEN_VISION_TOWER", "on"),
        ];
        let e = verdict(m, &set, 125);
        assert_eq!(e["verdict"], "too_big", "{e}");
        set[0].1 = e["fix"]["HALOGEN_KV_POOL_POSITIONS"].as_str().unwrap();
        assert_eq!(verdict(m, &set, 125)["verdict"], "fits");
    }

    #[test]
    fn a_million_tokens_fit_where_they_should() {
        let v = |m, tokens, gib| verdict(m, &[("HALOGEN_CTX", tokens)], gib);
        for m in ["qwen3.8-flash-next", "qwen4-35b-a3b"] {
            let e = v(m, "1048576", 125);
            assert_eq!(e["verdict"], "fits", "{e}");
            assert_eq!(v(m, "1048576", 62)["verdict"], "too_big");
        }
        let more = |t| {
            v("qwen3.8-flash-next", t, 125)["used_gib"]
                .as_f64()
                .unwrap()
        };
        assert!(more("1048576") > more("262144") + 9.0);
    }

    #[test]
    fn four_million_positions_can_be_chosen_and_are_counted() {
        let e = halogen();
        let pool = e.setting("HALOGEN_KV_POOL_POSITIONS").unwrap();
        assert!(pool.check_value("4194304").is_ok());
        assert!(pool.check_value("4194305").is_err());
        let set = [
            ("HALOGEN_KV_POOL_POSITIONS", "4194304"),
            ("HALOGEN_KV8", "on"),
        ];
        assert_eq!(verdict("qwen4-35b-a3b", &set, 125)["verdict"], "fits");
        // Too much for the large model. With the smaller prompt batch already chosen, the way out
        // is the next size that fits, not a far smaller one.
        let mut small = set.to_vec();
        small.push(("HALOGEN_MAX_TOK", "16384"));
        let big = verdict("qwen3.8-flash-next", &small, 125);
        assert_eq!(big["verdict"], "too_big", "{big}");
        assert_eq!(big["fix"]["HALOGEN_KV_POOL_POSITIONS"], "2097152", "{big}");
    }

    #[test]
    fn memory_of_its_own_for_each_request() {
        let e = Engine::parse(include_str!("../../../../engines/gufo.json")).unwrap();
        let at = |model: &str, set: &[(&str, &str)], gib| {
            let c = Choice {
                settings: set
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                ..Default::default()
            };
            estimate(&e, Some(e.model(model).unwrap()), &c, gib)
        };
        for m in &e.models {
            assert_eq!(at(&m.id, &[], 125)["verdict"], "fits", "{}", m.id);
            // A machine sold with 64 GB shows 62 GiB.
            let small = if m.id == "qwen3.8-flash-next-gufo" {
                "too_big"
            } else {
                "fits"
            };
            assert_eq!(at(&m.id, &[], 62)["verdict"], small, "{}", m.id);
        }
        let big = "qwen3.8-27b-gufo";
        let used = |set| at(big, set, 62)["used_gib"].as_f64().unwrap();
        let (one, four) = (used(&[("ARG_SLOTS", "1")]), used(&[("ARG_SLOTS", "4")]));
        // Three more conversations of 65,536 tokens at 64 KiB each.
        assert!((four - one - 12.4).abs() < 0.5, "{one} {four}");
        let set = [("ARG_CONTEXT", "262144"), ("ARG_SLOTS", "8")];
        let e1 = at(big, &set, 62);
        assert_eq!(e1["verdict"], "too_big", "{e1}");
        // What it offers to change are settings, and with them it fits.
        let fix = e1["fix"].as_object().unwrap();
        assert!(fix.keys().all(|k| e.setting(k).is_ok()), "{e1}");
        let mut fixed: std::collections::BTreeMap<_, _> = set.into_iter().collect();
        fixed.extend(fix.iter().map(|(k, v)| (k.as_str(), v.as_str().unwrap())));
        let fixed: Vec<_> = fixed.into_iter().collect();
        assert_eq!(at(big, &fixed, 62)["verdict"], "fits", "{fix:?}");
    }

    #[test]
    fn defaults_follow_the_model() {
        let e = halogen();
        let d = |m: &str, env, gib| default_value(&e, e.model(m).ok(), env, gib);
        assert_eq!(d("qwen4-35b-a3b", "HALOGEN_KV_SLOTS", 125), "8");
        assert_eq!(d("qwen3.8-27b", "HALOGEN_CTX", 62), "65536");
        assert_eq!(
            d("qwen3.8-flash-next", "HALOGEN_KV_POOL_POSITIONS", 125),
            "524288"
        );
        assert_eq!(d("qwen3.8-27b", "HALOGEN_TEMPERATURE", 62), "");
        assert_eq!(d("qwen3.8-27b", "HALOGEN_ENABLE_THINKING", 62), "on");
    }
}
