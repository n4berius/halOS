//! Which models belong together, such as every version of Qwen4-35B-A3B whoever made it. Makers put
//! the name in the middle of others: "ThinkingCap-Qwen4-35B-A3B-Heretic-ht4-HGN".

use std::sync::Arc;

use halos::engine::Engine;
use halos::run;
use serde_json::Value;

use crate::app::App;
use crate::costs::{parts, size};

/// Those that no engine file names.
const MORE: [&str; 4] = ["NemoChonk", "Flint", "Inkling-2-Mini", "Hy4.1-Flash"];

pub struct Families(Vec<(Vec<String>, String)>);

impl Families {
    /// The engines' own models are the families. What a person added is not one.
    pub fn new(app: &App, engines: &[Arc<Engine>]) -> Families {
        let mut names = Vec::new();
        for e in engines {
            let added = run::added_models(&app.env.secure, &e.id);
            let own = e
                .models
                .iter()
                .filter(|m| !m.borrowed && added.iter().all(|a| a.id != m.id));
            names.extend(own.map(|m| m.name.clone()));
        }
        Families::of(names.iter().map(String::as_str))
    }

    fn of<'a>(names: impl Iterator<Item = &'a str>) -> Families {
        let mut all: Vec<(Vec<String>, String)> = Vec::new();
        for name in names.chain(MORE) {
            let words = name.split_whitespace();
            let label = words.filter(|w| !parts(w).is_empty()).collect::<Vec<_>>();
            let label = label.join(" ");
            let p = parts(&label);
            if !p.is_empty() && all.iter().all(|f| f.0 != p) {
                all.push((p, label));
            }
        }
        // The longest name says the most.
        all.sort_by_key(|f| std::cmp::Reverse(f.0.len()));
        Families(all)
    }

    /// The first of these names that has a family in it decides. Empty: none does.
    pub fn find<'a>(&self, names: impl Iterator<Item = &'a str>) -> &str {
        let names: Vec<_> = names.map(parts).collect();
        let has = |n: &[String], f: &[String]| n.windows(f.len()).any(|w| w == f);
        // Some leave the start out: "Swift-1.5-Flash-Next". A size alone would fit too many.
        let short = |f: &[String]| f.len() > 2 && size(f) == (None, None);
        let whole = names
            .iter()
            .find_map(|n| self.0.iter().find(|f| has(n, &f.0)));
        let found = whole.or_else(|| {
            names
                .iter()
                .find_map(|n| self.0.iter().find(|f| short(&f.0) && has(n, &f.0[1..])))
        });
        found.map_or("", |f| f.1.as_str())
    }

    /// For something on Hugging Face, which often says what it was made from.
    pub fn of_repo(&self, repo: &str, tags: &Value) -> &str {
        let tags = tags.as_array().into_iter().flatten();
        let bases = tags
            .filter_map(Value::as_str)
            .filter_map(|t| t.strip_prefix("base_model:")?.rsplit(':').next());
        self.find(std::iter::once(repo).chain(bases))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn makers_names_find_their_family() {
        let e = Engine::parse(include_str!("../../../../engines/halogen.json")).unwrap();
        let f = Families::of(e.models.iter().map(|m| m.name.as_str()));
        for (repo, family) in [
            ("peonist-ai/halogen-qwen4-35b-a3b-ht5", "Qwen4-35B-A3B"),
            (
                "johnlockejrr/ThinkingCap-Qwen4-35B-A3B-Heretic-ht4-HGN",
                "Qwen4-35B-A3B",
            ),
            (
                "Quat3rnion/halogen-swift1.5-qwen3.8-flash-next-v2-abliterated",
                "Qwen3.8-Flash-Next",
            ),
            (
                "johnlockejrr/Swift-1.5-Flash-Next-Heretic-ReverseEngineer-HGN",
                "Qwen3.8-Flash-Next",
            ),
            ("peonist-ai/halogen-qwen3.8-27b", "Qwen3.8-27B"),
            (
                "Quat3rnion/NemoChonk-Nano-95B-A7B-Preview-Halogen-Loom",
                "NemoChonk",
            ),
            ("Quat3rnion/Hy4.1-Flash-INT4-Halogen-Loom", "Hy4.1-Flash"),
            ("johnlockejrr/flint-v1.1-abliterated-loom", "Flint"),
            ("johnlockejrr/Inkling-2-Mini-Unbound-HGN", "Inkling-2-Mini"),
            ("_share/Qwen4_35B_A3B", "Qwen4-35B-A3B"),
            ("Qwen/Qwen4-8B", ""),
            ("someone/Other-35B-A3B", ""),
            ("johnlockejrr/Cyber-Frost-35B-ht4-HGN", ""),
        ] {
            assert_eq!(f.of_repo(repo, &Value::Null), family, "{repo}");
        }
        let tags = json!(["halogen", "base_model:quantized:Qwen/Qwen3.8-27B"]);
        assert_eq!(f.of_repo("kakoka/Slonik-HT4-HGN", &tags), "Qwen3.8-27B");
        // Its own name comes before what it was made from.
        assert_eq!(f.of_repo("a/Flint-HGN", &tags), "Flint");
    }
}
