//! GGUF files, which most models on Hugging Face come as: which of a repository's files make up a
//! model, and what a file's header says about the memory it takes.

use std::collections::BTreeMap;

use halos::engine::ModelMemory;

/// One model in a repository: its parts in order, and the file that lets it read images.
#[derive(Debug, PartialEq)]
pub struct Set {
    pub name: String,
    pub parts: Vec<String>,
    pub images: Option<String>,
}

/// "-00002-of-00005" at the end of a split file's name.
fn split(stem: &str) -> Option<(&str, u32, u32)> {
    let (rest, total) = stem.rsplit_once("-of-")?;
    let (base, part) = rest.rsplit_once('-')?;
    let number = |s: &str| {
        (s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    Some((base, number(part)?, number(total)?))
}

/// The models among these files. Sizes people usually want come first.
pub fn sets<'a>(paths: impl Iterator<Item = &'a String>) -> Vec<Set> {
    let mut models: BTreeMap<(String, u32), BTreeMap<u32, String>> = BTreeMap::new();
    let mut projectors = Vec::new();
    for path in paths {
        let Some(stem) = path.strip_suffix(".gguf") else {
            continue;
        };
        let file = stem.rsplit('/').next().unwrap_or(stem).to_lowercase();
        if file.contains("mmproj") {
            projectors.push(path.clone());
            continue;
        }
        // Not models by themselves: what was measured to shrink one, add-ons, and draft helpers.
        let addon = file.contains("lora") || file.contains("adapter");
        if file.contains("imatrix") || addon || file.starts_with("mtp-") {
            continue;
        }
        let (base, part, total) = split(stem).unwrap_or((stem, 1, 1));
        models
            .entry((base.to_owned(), total))
            .or_default()
            .insert(part, path.clone());
    }
    // The fuller one is the usual choice.
    projectors.sort_by_key(|p| (!p.to_lowercase().contains("f16"), p.clone()));
    let mut sets: Vec<Set> = models
        .into_iter()
        .filter(|((_, total), parts)| parts.keys().copied().eq(1..=*total))
        .map(|((base, _), parts)| Set {
            name: base.rsplit('/').next().unwrap_or(&base).to_owned(),
            parts: parts.into_values().collect(),
            images: projectors.first().cloned(),
        })
        .collect();
    sets.sort_by_key(|s| {
        let name = s.name.to_uppercase();
        let at = [
            "Q4_K_M", "Q4_K_XL", "Q4_K_S", "Q4_0", "Q5_K_M", "Q6_K", "Q8_0",
        ]
        .iter()
        .position(|q| name.contains(q));
        (at.unwrap_or(usize::MAX), s.name.clone())
    });
    sets
}

/// What one token kept in memory takes, from the start of a model's file.
#[derive(Debug, PartialEq)]
pub struct Header {
    pub position_bytes: f64,
    pub context: u64,
}

struct Reader<'a>(&'a [u8]);

enum Value {
    Number(u64),
    Text(String),
    Numbers(Vec<u64>),
    Other,
}

impl Reader<'_> {
    fn take(&mut self, n: u64) -> Option<&[u8]> {
        let n = usize::try_from(n).ok().filter(|n| *n <= self.0.len())?;
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn number(&mut self, bytes: u64) -> Option<u64> {
        let mut all = [0; 8];
        all[..bytes as usize].copy_from_slice(self.take(bytes)?);
        Some(u64::from_le_bytes(all))
    }
    fn text(&mut self) -> Option<String> {
        let n = self.number(8)?;
        Some(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn value(&mut self, kind: u64, depth: u8) -> Option<Value> {
        let width = |k: u64| match k {
            0 | 1 | 7 => Some(1),
            2 | 3 => Some(2),
            4..=6 => Some(4),
            10..=12 => Some(8),
            _ => None,
        };
        Some(match kind {
            6 | 12 => {
                self.take(width(kind)?)?;
                Value::Other
            }
            8 => Value::Text(self.text()?),
            9 if depth == 0 => {
                let of = self.number(4)?;
                let n = self.number(8)?;
                let mut all = Vec::new();
                for _ in 0..n {
                    if let Value::Number(v) = self.value(of, 1)?
                        && all.len() < 4096
                    {
                        all.push(v);
                    }
                }
                Value::Numbers(all)
            }
            k => Value::Number(self.number(width(k)?)?),
        })
    }
}

/// The type of model a file is, which an engine has to know to load it. It comes first in the file,
/// so its start is enough.
pub fn architecture(bytes: &[u8]) -> Option<String> {
    let mut r = Reader(bytes);
    if r.take(4)? != b"GGUF" || r.number(4)? < 2 {
        return None;
    }
    let _tensors = r.number(8)?;
    for _ in 0..r.number(8)? {
        let key = r.text()?;
        let kind = r.number(4)?;
        let value = r.value(kind, 0)?;
        if key == "general.architecture" {
            let Value::Text(a) = value else { return None };
            // It goes into what people read.
            let plain = a.len() <= 40
                && a.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
            return (plain && !a.is_empty()).then_some(a);
        }
    }
    None
}

/// Reads as far as the bytes go: the long list of words comes after what is wanted here.
pub fn header(bytes: &[u8]) -> Option<Header> {
    let mut r = Reader(bytes);
    if r.take(4)? != b"GGUF" || r.number(4)? < 2 {
        return None;
    }
    let _tensors = r.number(8)?;
    let entries = r.number(8)?;
    let mut all = BTreeMap::new();
    for _ in 0..entries {
        let entry = (|| {
            let key = r.text()?;
            let kind = r.number(4)?;
            Some((key, r.value(kind, 0)?))
        })();
        let Some((key, value)) = entry else { break };
        all.insert(key, value);
    }
    let Value::Text(arch) = all.get("general.architecture")? else {
        return None;
    };
    let get = |name: &str| all.get(&format!("{arch}.{name}"));
    let number = |name: &str| match get(name) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    };
    let layers = number("block_count")?;
    // Some models have another number of heads in each layer.
    let heads = |name: &str| match get(name) {
        Some(Value::Number(n)) => Some(n.saturating_mul(layers)),
        Some(Value::Numbers(n)) => Some(n.iter().sum()),
        _ => None,
    };
    let each =
        || Some(number("embedding_length")? / number("attention.head_count").filter(|h| *h > 0)?);
    let key = number("attention.key_length").or_else(each)?;
    let value = number("attention.value_length").or_else(each)?;
    let kv = heads("attention.head_count_kv").or_else(|| heads("attention.head_count"))?;
    // Two bytes a number.
    let position_bytes = kv as f64 * (key + value) as f64 * 2.0;
    Some(Header {
        position_bytes,
        context: number("context_length")?,
    })
}

/// What a model of this size takes, with its header where it could be read.
pub fn memory(weights_gib: f64, header: Option<&Header>) -> ModelMemory {
    // Without a header, a guess on the high side.
    let position = header.map_or(400_000.0, |h| h.position_bytes);
    ModelMemory {
        weights_gib,
        position_bytes: position,
        position_bytes_compact: (position * 0.53).round(),
        // Up to 8 GiB of earlier prompts, and about 2 for the work itself.
        work_gib: 10.0,
        work_small_gib: 10.0,
        reserve_gib: 8.0,
        slots: 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_files_are_one_model_and_extras_are_none() {
        let files: Vec<String> = [
            "README.md",
            "M-Q8_0.gguf",
            "M-Q4_K_M.gguf",
            "F16/M-F16-00002-of-00002.gguf",
            "F16/M-F16-00001-of-00002.gguf",
            "M-BF16-00001-of-00003.gguf",
            "mmproj-M-f16.gguf",
            "mmproj-M-Q8_0.gguf",
            "M.imatrix.gguf",
            "ajax-adapter-f32.gguf",
        ]
        .map(String::from)
        .into();
        let all = sets(files.iter());
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        // The one with a part missing isn't offered.
        assert_eq!(names, ["M-Q4_K_M", "M-Q8_0", "M-F16"]);
        assert_eq!(
            all[2].parts,
            [
                "F16/M-F16-00001-of-00002.gguf",
                "F16/M-F16-00002-of-00002.gguf"
            ]
        );
        assert_eq!(all[0].images.as_deref(), Some("mmproj-M-f16.gguf"));
    }

    fn file(entries: &[(&str, u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = b"GGUF".to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend(0u64.to_le_bytes());
        out.extend((entries.len() as u64).to_le_bytes());
        for (key, kind, value) in entries {
            out.extend((key.len() as u64).to_le_bytes());
            out.extend(key.as_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(value);
        }
        out
    }

    #[test]
    fn a_header_says_what_a_token_takes() {
        let n = |v: u32| v.to_le_bytes().to_vec();
        let mut name = 5u64.to_le_bytes().to_vec();
        name.extend(b"llama");
        let mut all = file(&[
            ("general.architecture", 8, name),
            ("llama.context_length", 4, n(8192)),
            ("llama.block_count", 4, n(30)),
            ("llama.embedding_length", 4, n(576)),
            ("llama.attention.head_count", 4, n(9)),
            ("llama.attention.head_count_kv", 4, n(3)),
            ("tokenizer.ggml.tokens", 9, vec![8, 0, 0, 0]),
        ]);
        let want = Header {
            position_bytes: (30 * 3 * 128 * 2) as f64,
            context: 8192,
        };
        // Also when the list of words is cut off.
        assert_eq!(header(&all), Some(want));
        assert_eq!(architecture(&all[..80]).as_deref(), Some("llama"));
        assert_eq!(architecture(b"GGUF\x03\0\0\0"), None);
        all.truncate(40);
        assert_eq!(header(&all), None);
        assert_eq!(header(b"HGN1"), None);
    }
}
