//! What the model lists are filtered by: how many parameters a model has and, for one that isn't
//! here yet, about how large its download is. Only what a name or Hugging Face states, or the size
//! halOS knows for that very model: the rest stays unknown.

use std::collections::BTreeMap;
use std::sync::Arc;

use halos::engine::Engine;
use serde_json::{Value, json};

use crate::costs::{parts, size};

/// Families whose names don't say their size, in billions of parameters, as their GGUF files state it.
const UNSAID: [(&str, f64); 4] = [
    ("Qwen3.8-Flash-Next", 177.0),
    ("Inkling-2-Mini", 26.0),
    ("Flint", 40.0),
    ("Gemma 4 E4B", 7.5),
];

/// Billions of parameters, and those in use at a time if that is another number. A name goes first:
/// what a file's header counts can include more than the model.
pub(crate) fn parameters(
    names: &[&str],
    family: &str,
    header: Option<u64>,
) -> (Option<f64>, Option<f64>) {
    let said = names
        .iter()
        .map(|n| size(&parts(n)))
        .find(|s| s.0.is_some());
    if let Some(s) = said {
        return s;
    }
    let listed = UNSAID.iter().find(|u| u.0 == family).map(|u| u.1);
    let counted = header
        .filter(|n| *n > 0)
        .map(|n| (n as f64 / 1e8).round() / 10.0);
    (listed.or(counted), None)
}

/// Adds "params" and "active" to each model that is described by a name or a repository.
pub fn tag<'a>(models: impl IntoIterator<Item = &'a mut Value>) {
    for m in models {
        let header = m["header"].as_u64();
        let text = |k: &str| m[k].as_str().unwrap_or_default().to_owned();
        let (name, repo, family) = (text("name"), text("repo"), text("family"));
        let repo = repo.split('/').next_back().unwrap_or_default();
        let (all, active) = parameters(&[&name, repo, &family], &family, header);
        if let Some(o) = m.as_object_mut() {
            o.remove("header");
            o.insert("params".into(), json!(all));
            o.insert("active".into(), json!(active));
        }
    }
}

/// Adds "about", the likely size of the download in bytes, to what was found on Hugging Face. A GGUF
/// repository has many sizes, so it is that of the usual 4-bit one. Halogen's own files are about as
/// large as those of the same model that its engine file has.
pub fn about<'a>(engines: &[Arc<Engine>], hits: impl IntoIterator<Item = &'a mut Value>) {
    let mut known = BTreeMap::new();
    for e in engines {
        // The first of a name is the one the engine file likes best.
        for m in &e.models {
            known
                .entry((e.id.as_str(), parts(&m.name)))
                .or_insert(m.download_gib << 30);
        }
    }
    for h in hits {
        let engine = h["engine"].as_str().unwrap_or_default();
        let gguf = engines.iter().any(|e| e.id == engine && e.gguf.is_some());
        let about = if gguf {
            h["params"].as_f64().map(|p| (p * 0.6e9) as u64)
        } else {
            let family = parts(h["family"].as_str().unwrap_or_default());
            let same = known.iter().find(|((e, name), _)| {
                *e == engine && !family.is_empty() && name.starts_with(&family)
            });
            same.map(|(_, bytes)| *bytes)
        };
        if let Some(o) = h.as_object_mut() {
            o.insert("about".into(), json!(about));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_the_size_before_a_header_does() {
        let of = |name: &str, family: &str, header| parameters(&[name], family, header);
        assert_eq!(
            of("Qwen4-35B-A3B ht4", "", Some(55_500_000_000)),
            (Some(35.0), Some(3.0))
        );
        assert_eq!(
            of("Qwen3.8-Flash-Next", "Qwen3.8-Flash-Next", None),
            (Some(177.0), None)
        );
        assert_eq!(of("SmolThing", "", Some(3_075_098_624)), (Some(3.1), None));
        assert_eq!(of("SmolThing", "", None), (None, None));
    }
}
