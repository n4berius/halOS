//! Makes the weight files a Loom package needs out of the ones their maker published: other number
//! sizes and another order. The package brings a Python script for this, which halOS never runs.
//! Each recipe here does what one such script does, and nothing else.

mod torch;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use half::{bf16, f16};
use serde_json::{Value, json};

use torch::Tensor;

/// ACE Music's audio decoder.
pub const ACE_DECODER: &str = "ace-music-decoder";
/// MOSS SoundEffect's sound model.
pub const MOSS_DIT: &str = "moss-sfx-dit";
/// MOSS SoundEffect's audio decoder.
pub const MOSS_VAE: &str = "moss-sfx-vae";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    F32,
    F16,
    Bf16,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::F32 => "F32",
            Kind::F16 => "F16",
            Kind::Bf16 => "BF16",
        }
    }

    fn width(self) -> u64 {
        if self == Kind::F32 { 4 } else { 2 }
    }

    fn bytes(self, data: &[f32]) -> Vec<u8> {
        match self {
            Kind::F32 => data.iter().flat_map(|x| x.to_le_bytes()).collect(),
            Kind::F16 => data
                .iter()
                .flat_map(|x| f16::from_f32(*x).to_le_bytes())
                .collect(),
            Kind::Bf16 => data
                .iter()
                .flat_map(|x| bf16::from_f32(*x).to_le_bytes())
                .collect(),
        }
    }
}

fn floats(dtype: &str, bytes: &[u8]) -> Result<Vec<f32>> {
    let two = || bytes.chunks_exact(2).map(|b| [b[0], b[1]]);
    Ok(match dtype {
        "F32" => bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect(),
        "F16" => two().map(|b| f16::from_le_bytes(b).to_f32()).collect(),
        "BF16" => two().map(|b| bf16::from_le_bytes(b).to_f32()).collect(),
        t => bail!("numbers of the kind {t}, which halOS doesn't convert"),
    })
}

/// Another order of the dimensions: the new dimension `i` is the old `order[i]`.
fn reorder(t: &Tensor, order: &[usize]) -> Tensor {
    let n = t.shape.len();
    let mut step = vec![1; n];
    for d in (1..n).rev() {
        step[d - 1] = step[d] * t.shape[d];
    }
    let shape: Vec<usize> = order.iter().map(|d| t.shape[*d]).collect();
    let mut index = vec![0; n];
    let mut data = Vec::with_capacity(t.data.len());
    for _ in 0..t.data.len() {
        let from: usize = index.iter().zip(order).map(|(i, d)| i * step[*d]).sum();
        data.push(t.data[from]);
        for d in (0..n).rev() {
            index[d] += 1;
            if index[d] < shape[d] {
                break;
            }
            index[d] = 0;
        }
    }
    Tensor { shape, data }
}

/// Writes a safetensors file one tensor at a time. Names, kinds and shapes are told first.
struct Writer {
    out: BufWriter<File>,
    left: std::vec::IntoIter<(String, Kind, Vec<usize>)>,
}

impl Writer {
    fn new(to: &Path, plan: Vec<(String, Kind, Vec<usize>)>) -> Result<Writer> {
        let mut head = serde_json::Map::new();
        let mut at = 0;
        for (name, kind, shape) in &plan {
            let size = shape.iter().product::<usize>() as u64 * kind.width();
            let entry =
                json!({ "dtype": kind.name(), "shape": shape, "data_offsets": [at, at + size] });
            ensure!(head.insert(name.clone(), entry).is_none(), "{name} twice");
            at += size;
        }
        let mut head = serde_json::to_vec(&head)?;
        head.resize(head.len().next_multiple_of(8), b' ');
        let mut out = BufWriter::new(File::create(to)?);
        out.write_all(&(head.len() as u64).to_le_bytes())?;
        out.write_all(&head)?;
        Ok(Writer {
            out,
            left: plan.into_iter(),
        })
    }

    fn put(&mut self, data: &[f32]) -> Result<()> {
        let (name, kind, shape) = self.left.next().context("one tensor too many")?;
        ensure!(
            shape.iter().product::<usize>() == data.len(),
            "{name} doesn't have the size it should"
        );
        self.out.write_all(&kind.bytes(data))?;
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        ensure!(self.left.next().is_none(), "a tensor is missing");
        self.out.into_inner()?.sync_all()?;
        Ok(())
    }
}

/// A safetensors file, read one tensor at a time.
struct Source {
    file: File,
    data_at: u64,
    size: u64,
    head: BTreeMap<String, Value>,
}

impl Source {
    fn open(path: &Path) -> Result<Source> {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut len = [0; 8];
        file.read_exact(&mut len)?;
        let len = u64::from_le_bytes(len);
        ensure!(len <= 32 << 20 && len + 8 <= size, "not a safetensors file");
        let mut head = vec![0; len as usize];
        file.read_exact(&mut head)?;
        let mut head: BTreeMap<String, Value> = serde_json::from_slice(&head)?;
        head.remove("__metadata__");
        Ok(Source {
            file,
            data_at: 8 + len,
            size,
            head,
        })
    }

    fn shape(&self, name: &str) -> Result<Vec<usize>> {
        let s: Vec<usize> = serde_json::from_value(self.head[name]["shape"].clone())?;
        ensure!(
            s.iter()
                .try_fold(1usize, |n, x| n.checked_mul(*x))
                .is_some_and(|n| n <= 1 << 28)
                && s.len() <= 8,
            "{name} is too large"
        );
        Ok(s)
    }

    fn tensor(&mut self, name: &str) -> Result<Tensor> {
        let shape = self.shape(name)?;
        let t = &self.head[name];
        let (from, to): (u64, u64) = serde_json::from_value(t["data_offsets"].clone())?;
        let kind = t["dtype"].as_str().context("no kind")?;
        let width = if kind == "F32" { 4 } else { 2 };
        ensure!(
            from <= to
                && to - from == shape.iter().product::<usize>() as u64 * width
                && to <= self.size - self.data_at,
            "{name} is cut off"
        );
        let mut bytes = vec![0; (to - from) as usize];
        self.file.seek(SeekFrom::Start(self.data_at + from))?;
        self.file.read_exact(&mut bytes)?;
        Ok(Tensor {
            data: floats(kind, &bytes)?,
            shape,
        })
    }
}

fn without(shape: &[usize], at: usize) -> Vec<usize> {
    let mut s = shape.to_vec();
    if s.get(at) == Some(&1) {
        s.remove(at);
    }
    s
}

/// What ace-music-v1-flash/prepare_weights.py does to decoder/weights.safetensors.
fn ace_decoder(from: &Path, to: &Path) -> Result<()> {
    let mut source = Source::open(from)?;
    let names: Vec<String> = source.head.keys().cloned().collect();
    let rule = |name: &str, shape: &[usize]| -> (Kind, Option<[usize; 4]>) {
        let weight = name.ends_with(".weight") && name != "output_conv.weight";
        match shape.len() {
            4 if weight => (Kind::F16, Some([1, 2, 0, 3])),
            2 if weight => (Kind::F16, None),
            _ => (Kind::F32, None),
        }
    };
    let mut plan = Vec::new();
    for n in &names {
        let shape = source.shape(n)?;
        let (kind, order) = rule(n, &shape);
        let shape = order.map_or(shape.clone(), |o| o.iter().map(|d| shape[*d]).collect());
        plan.push((n.clone(), kind, shape));
    }
    let mut out = Writer::new(to, plan)?;
    for n in &names {
        let t = source.tensor(n)?;
        match rule(n, &t.shape).1 {
            Some(order) => out.put(&reorder(&t, &order).data)?,
            None => out.put(&t.data)?,
        }
    }
    out.finish()
}

/// What moss-soundeffect-v2/prepare_weights.py does to the transformer: smaller numbers, and two
/// shapes lose a dimension of one.
fn moss_dit(from: &Path, to: &Path) -> Result<()> {
    let mut source = Source::open(from)?;
    let names: Vec<String> = source.head.keys().cloned().collect();
    let mut plan = Vec::new();
    for n in &names {
        let mut shape = source.shape(n)?;
        if n == "patch_embedding.weight" && !shape.is_empty() {
            shape = without(&shape, shape.len() - 1);
        } else if n.ends_with("scale_shift_table") {
            shape = without(&shape, 0);
        }
        plan.push((n.clone(), Kind::Bf16, shape));
    }
    let mut out = Writer::new(to, plan)?;
    for n in &names {
        out.put(&source.tensor(n)?.data)?;
    }
    out.finish()
}

/// Weight normalisation put back together: g · v / |v|, the length taken over all but the first
/// dimension.
fn fold(g: &Tensor, v: &Tensor) -> Result<Tensor> {
    let rows = *v.shape.first().context("no rows")?;
    ensure!(rows > 0 && g.data.len() == rows, "an odd weight");
    let each = v.data.len() / rows;
    let mut data = Vec::with_capacity(v.data.len());
    for (row, g) in v.data.chunks_exact(each.max(1)).zip(&g.data) {
        let sum: f64 = row.iter().map(|x| f64::from(*x) * f64::from(*x)).sum();
        let length = (sum.sqrt() as f32).max(1e-12);
        data.extend(row.iter().map(|x| g * (x / length)));
    }
    Ok(Tensor {
        shape: v.shape.clone(),
        data,
    })
}

/// What moss-soundeffect-v2/prepare_weights.py does to vae/vae_128d_48k.pth.
fn moss_vae(from: &Path, to: &Path) -> Result<()> {
    const STATE: &str = "state_dict";
    let mut saved = torch::Saved::open(from)?;
    let rates = saved
        .numbers(&["metadata", "kwargs", "decoder_rates"])
        .context("no decoder rates")?;
    let all: Vec<String> = saved
        .tensors(STATE)?
        .into_iter()
        .filter(|k| k.starts_with("post_quant_conv.") || k.starts_with("decoder."))
        .collect();
    let mut decoder = BTreeMap::new();
    let mut folded = Vec::new();
    for gk in all.iter().filter(|k| k.ends_with(".weight_g")) {
        let prefix = gk.strip_suffix(".weight_g").unwrap_or_default();
        let vk = format!("{prefix}.weight_v");
        if !all.contains(&vk) {
            continue;
        }
        let w = fold(&saved.tensor(STATE, gk)?, &saved.tensor(STATE, &vk)?)?;
        decoder.insert(format!("{prefix}.weight"), w);
        folded.push(gk.clone());
        folded.push(vk);
    }
    for k in all.iter().filter(|k| !folded.contains(k)) {
        decoder.insert(k.clone(), saved.tensor(STATE, k)?);
    }
    let mut out = Vec::new();
    for (k, v) in decoder {
        // The upsampling steps, whose kernel is twice their step, are cut in two.
        let up = (0..rates.len()).find(|i| k == format!("decoder.model.{}.block.1.weight", i + 1));
        let v = if k.ends_with(".alpha") {
            Tensor {
                shape: vec![v.data.len()],
                data: v.data,
            }
        } else if k == "decoder.model.7.weight" {
            ensure!(v.shape.len() == 3, "an odd {k}");
            let (a, b) = (v.shape[1], v.shape[2]);
            let first = Tensor {
                shape: vec![a, b],
                data: v.data[..a * b].to_vec(),
            };
            reorder(&first, &[1, 0])
        } else if let Some(i) = up {
            let s = rates[i] as usize;
            ensure!(
                v.shape.len() == 3 && v.shape[2] == 2 * s && s > 0,
                "an odd {k}"
            );
            let (cin, cout) = (v.shape[0], v.shape[1]);
            let mut data = Vec::with_capacity(v.data.len());
            for r in 0..s {
                for half in [r, r + s] {
                    for o in 0..cout {
                        for i in 0..cin {
                            data.push(v.data[(i * cout + o) * 2 * s + half]);
                        }
                    }
                }
            }
            Tensor {
                shape: vec![s, 2, cout, cin],
                data,
            }
        } else if k.ends_with(".weight") && v.shape.len() == 3 {
            reorder(&v, &[2, 0, 1])
        } else {
            v
        };
        out.push((k, v));
    }
    let plan = out
        .iter()
        .map(|(k, v)| (k.clone(), Kind::F32, v.shape.clone()))
        .collect();
    let mut w = Writer::new(to, plan)?;
    for (_, v) in &out {
        w.put(&v.data)?;
    }
    w.finish()
}

/// Where the published file is while `to` is made from it.
pub fn source(to: &Path) -> PathBuf {
    with_suffix(to, ".source")
}

fn with_suffix(to: &Path, suffix: &str) -> PathBuf {
    let mut name = to.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// The note beside a converted file: the hash of the file it was made from.
pub fn note(to: &Path) -> PathBuf {
    with_suffix(to, ".made-from")
}

/// Whether `to` was made from the file with this hash, and is whole.
pub fn is_made(to: &Path, sha256: &str) -> bool {
    to.is_file() && fs::read_to_string(note(to)).is_ok_and(|s| s == sha256)
}

/// Makes `to` from `from`, which has this hash and is deleted afterwards. A file at `to` is always
/// a finished one.
pub fn make(recipe: &str, sha256: &str, from: &Path, to: &Path) -> Result<()> {
    let part = with_suffix(to, ".making");
    let _ = fs::remove_file(note(to));
    let done = match recipe {
        ACE_DECODER => ace_decoder(from, &part),
        MOSS_DIT => moss_dit(from, &part),
        MOSS_VAE => moss_vae(from, &part),
        r => Err(anyhow::anyhow!(
            "this halOS can't convert files that way ({r})"
        )),
    };
    if let Err(e) = done {
        let _ = fs::remove_file(&part);
        return Err(e.context("its files couldn't be converted"));
    }
    fs::rename(part, to)?;
    fs::write(note(to), sha256)?;
    fs::remove_file(from)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every tensor of a file, by name: its kind, shape and numbers.
    fn all(path: &Path) -> BTreeMap<String, (String, Vec<usize>, Vec<f32>)> {
        let mut s = Source::open(path).unwrap();
        let names: Vec<String> = s.head.keys().cloned().collect();
        names
            .into_iter()
            .map(|n| {
                let kind = s.head[&n]["dtype"].as_str().unwrap().to_owned();
                let t = s.tensor(&n).unwrap();
                (n, (kind, t.shape, t.data))
            })
            .collect()
    }

    /// The same as the packages' own scripts make with PyTorch. See dev/convert_fixtures.py.
    #[test]
    fn converts_as_the_packages_scripts_do() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/convert");
        let dir = std::env::temp_dir().join(format!("halos-convert-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (recipe, name) in [
            (ACE_DECODER, "ace-decoder"),
            (MOSS_DIT, "moss-dit"),
            (MOSS_VAE, "moss-vae"),
        ] {
            let (from, to) = (dir.join("from"), dir.join(name));
            fs::copy(data.join(format!("{name}.in")), &from).unwrap();
            make(recipe, "hash", &from, &to).unwrap();
            assert!(is_made(&to, "hash") && !from.exists());
            let (ours, theirs) = (all(&to), all(&data.join(format!("{name}.out"))));
            assert_eq!(
                ours.keys().collect::<Vec<_>>(),
                theirs.keys().collect::<Vec<_>>()
            );
            for (n, (kind, shape, numbers)) in &ours {
                let (k, s, x) = &theirs[n];
                assert_eq!((kind, shape), (k, s), "{name}: {n}");
                for (a, b) in numbers.iter().zip(x) {
                    assert!(
                        (a - b).abs() <= 1e-6 * b.abs().max(1.0),
                        "{name}: {n}: {a} {b}"
                    );
                }
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_pickle_that_would_run_something_is_refused() {
        let dir = std::env::temp_dir().join(format!("halos-pickle-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Not a PyTorch file at all, and a cut off one.
        let from = dir.join("from");
        for bad in [&b"cos\nsystem\n"[..], b"PK\x05\x06"] {
            fs::write(&from, bad).unwrap();
            assert!(make(MOSS_VAE, "h", &from, &dir.join("to")).is_err());
            assert!(!dir.join("to").exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
