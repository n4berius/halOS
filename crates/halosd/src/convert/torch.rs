//! Reads the tensors of a file PyTorch saved. Such a file is a zip with a Python pickle, and
//! loading a pickle in Python can run any code. Here its steps are only followed as far as they
//! build numbers, texts, lists and tensors. Nothing it names is ever called.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

/// The most the pickle may be, and the objects it may make. The real ones are far below.
const LARGEST_PICKLE: u64 = 16 << 20;
const MOST_OBJECTS: usize = 1 << 20;

enum Obj {
    Mark,
    None,
    Int(i64),
    Text(String),
    Tuple(Vec<usize>),
    List(Vec<usize>),
    Dict(Vec<(usize, usize)>),
    /// "module.name", as written. Only compared.
    Global(String),
    Storage {
        kind: String,
        key: String,
    },
    Tensor(Place),
    /// A number with a point, a yes or no, or an object of a class that doesn't matter here.
    Other,
}

/// Where a tensor's numbers are.
struct Place {
    kind: String,
    key: String,
    offset: u64,
    shape: Vec<usize>,
    stride: Vec<usize>,
}

pub struct Saved {
    file: File,
    /// Name in the zip: where its bytes start, and how many.
    entries: BTreeMap<String, (u64, u64)>,
    folder: String,
    objects: Vec<Obj>,
    root: usize,
}

fn le(b: &[u8]) -> u64 {
    b.iter().rev().fold(0, |n, x| n << 8 | u64::from(*x))
}

fn at(file: &mut File, from: u64, len: u64) -> Result<Vec<u8>> {
    ensure!(len <= 1 << 31, "a part of the file is too large");
    file.seek(SeekFrom::Start(from))?;
    let mut b = vec![0; len as usize];
    file.read_exact(&mut b)?;
    Ok(b)
}

/// The list at the end of a zip. PyTorch stores its files as they are, without compression.
fn entries(file: &mut File) -> Result<BTreeMap<String, (u64, u64)>> {
    let size = file.metadata()?.len();
    let tail_at = size.saturating_sub(65536 + 22);
    let tail = at(file, tail_at, size - tail_at)?;
    let end = tail
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .context("not a PyTorch file")?;
    ensure!(tail.len() >= end + 22, "a cut off file");
    let mut count = le(&tail[end + 10..end + 12]);
    let mut length = le(&tail[end + 12..end + 16]);
    let mut start = le(&tail[end + 16..end + 20]);
    // The larger form, which PyTorch writes too.
    if end >= 20 && &tail[end - 20..end - 16] == b"PK\x06\x07" {
        let record = at(file, le(&tail[end - 12..end - 4]), 56)?;
        ensure!(&record[..4] == b"PK\x06\x06", "a damaged file");
        count = le(&record[32..40]);
        length = le(&record[40..48]);
        start = le(&record[48..56]);
    }
    ensure!(
        count < 100_000 && length < 32 << 20,
        "too many files inside"
    );
    let list = at(file, start, length)?;
    let mut out = BTreeMap::new();
    let mut p = 0;
    for _ in 0..count {
        let h = list.get(p..p + 46).context("a damaged file")?;
        ensure!(&h[..4] == b"PK\x01\x02", "a damaged file");
        ensure!(le(&h[10..12]) == 0, "a compressed file inside");
        let mut bytes = le(&h[24..28]);
        let mut local = le(&h[42..46]);
        let (name_len, extra_len, note) = (le(&h[28..30]), le(&h[30..32]), le(&h[32..34]));
        let name_end = p + 46 + name_len as usize;
        let name = list.get(p + 46..name_end).context("a damaged file")?;
        let extra = list
            .get(name_end..name_end + extra_len as usize)
            .context("a damaged file")?;
        let mut e = 0;
        while e + 4 <= extra.len() {
            let len = le(&extra[e + 2..e + 4]) as usize;
            if le(&extra[e..e + 2]) == 1 {
                // Only the values that didn't fit, in this order.
                let mut v = extra.get(e + 4..e + 4 + len).context("a damaged file")?;
                let packed = le(&h[20..24]);
                let mut next = || -> Result<u64> {
                    let n = v.get(..8).context("a damaged file")?;
                    let n = le(n);
                    v = &v[8..];
                    Ok(n)
                };
                if bytes == 0xffff_ffff {
                    bytes = next()?;
                }
                if packed == 0xffff_ffff {
                    next()?;
                }
                if local == 0xffff_ffff {
                    local = next()?;
                }
            }
            e += 4 + len;
        }
        let head = at(file, local, 30)?;
        ensure!(&head[..4] == b"PK\x03\x04", "a damaged file");
        let data = local + 30 + le(&head[26..28]) + le(&head[28..30]);
        ensure!(
            data.checked_add(bytes).is_some_and(|x| x <= size),
            "a cut off file"
        );
        out.insert(String::from_utf8_lossy(name).into_owned(), (data, bytes));
        p = name_end + extra_len as usize + note as usize;
    }
    Ok(out)
}

struct Reader<'a> {
    code: &'a [u8],
    at: usize,
    objects: Vec<Obj>,
    stack: Vec<usize>,
    memo: HashMap<u64, usize>,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let b = self
            .code
            .get(self.at..self.at.saturating_add(n))
            .context("cut off")?;
        self.at += n;
        Ok(b)
    }

    fn number(&mut self, n: usize) -> Result<u64> {
        Ok(le(self.take(n)?))
    }

    fn line(&mut self) -> Result<String> {
        let rest = &self.code[self.at..];
        let n = rest.iter().position(|b| *b == b'\n').context("cut off")?;
        let s = String::from_utf8_lossy(&rest[..n]).into_owned();
        self.at += n + 1;
        Ok(s)
    }

    fn push(&mut self, o: Obj) -> Result<()> {
        ensure!(self.objects.len() < MOST_OBJECTS, "too many objects");
        self.stack.push(self.objects.len());
        self.objects.push(o);
        Ok(())
    }

    fn pop(&mut self) -> Result<usize> {
        self.stack.pop().context("nothing to take")
    }

    fn top(&self) -> Result<usize> {
        self.stack.last().copied().context("nothing there")
    }

    /// Everything above the last mark.
    fn marked(&mut self) -> Result<Vec<usize>> {
        let at = self
            .stack
            .iter()
            .rposition(|i| matches!(self.objects[*i], Obj::Mark))
            .context("no mark")?;
        let items = self.stack.split_off(at + 1);
        self.stack.pop();
        Ok(items)
    }

    fn int(&self, i: usize) -> Result<u64> {
        match self.objects[i] {
            Obj::Int(n) => u64::try_from(n).context("a negative size"),
            _ => bail!("not a number"),
        }
    }

    fn ints(&self, i: usize) -> Result<Vec<usize>> {
        match &self.objects[i] {
            Obj::Tuple(v) => v.iter().map(|x| Ok(self.int(*x)? as usize)).collect(),
            _ => bail!("not a list of sizes"),
        }
    }

    fn text(&self, i: usize) -> Result<&str> {
        match &self.objects[i] {
            Obj::Text(s) => Ok(s),
            _ => bail!("not a text"),
        }
    }

    /// What a "call" stands for. Only two kinds are understood, and neither calls anything.
    fn made(&self, what: usize, with: usize) -> Result<Obj> {
        let (Obj::Global(name), Obj::Tuple(args)) = (&self.objects[what], &self.objects[with])
        else {
            return Ok(Obj::Other);
        };
        Ok(match name.as_str() {
            "torch._utils._rebuild_tensor_v2" => {
                ensure!(args.len() >= 4, "a tensor without its place");
                let Obj::Storage { kind, key } = &self.objects[args[0]] else {
                    bail!("a tensor without numbers");
                };
                Obj::Tensor(Place {
                    kind: kind.clone(),
                    key: key.clone(),
                    offset: self.int(args[1])?,
                    shape: self.ints(args[2])?,
                    stride: self.ints(args[3])?,
                })
            }
            "collections.OrderedDict" => Obj::Dict(Vec::new()),
            _ => Obj::Other,
        })
    }

    fn pairs(&mut self, items: Vec<usize>) -> Result<()> {
        ensure!(items.len().is_multiple_of(2), "half a pair");
        let to = self.top()?;
        if let Obj::Dict(d) = &mut self.objects[to] {
            d.extend(items.chunks_exact(2).map(|p| (p[0], p[1])));
        }
        Ok(())
    }

    fn run(&mut self) -> Result<usize> {
        loop {
            let op = self.take(1)?[0];
            match op {
                0x80 => _ = self.take(1)?,             // PROTO
                0x95 => _ = self.take(8)?,             // FRAME
                b'.' => return self.pop(),             // STOP
                b'(' => self.push(Obj::Mark)?,         // MARK
                b'N' => self.push(Obj::None)?,         // NONE
                0x88 | 0x89 => self.push(Obj::Other)?, // NEWTRUE, NEWFALSE
                b'G' => {
                    self.take(8)?;
                    self.push(Obj::Other)?;
                }
                b'K' => {
                    let n = self.number(1)? as i64;
                    self.push(Obj::Int(n))?;
                }
                b'M' => {
                    let n = self.number(2)? as i64;
                    self.push(Obj::Int(n))?;
                }
                b'J' => {
                    let n = self.number(4)? as u32 as i32;
                    self.push(Obj::Int(n.into()))?;
                }
                0x8a => {
                    let len = self.number(1)? as usize;
                    ensure!(len <= 8, "a number too large");
                    let b = self.take(len)?;
                    let mut n = le(b) as i64;
                    if len < 8 && b.last().is_some_and(|x| x & 0x80 != 0) {
                        n -= 1 << (8 * len);
                    }
                    self.push(Obj::Int(n))?;
                }
                b'X' | 0x8c | b'T' | b'U' => {
                    let n = if matches!(op, 0x8c | b'U') { 1 } else { 4 };
                    let len = self.number(n)? as usize;
                    let s = String::from_utf8_lossy(self.take(len)?).into_owned();
                    self.push(Obj::Text(s))?;
                }
                b'c' => {
                    let (module, name) = (self.line()?, self.line()?);
                    self.push(Obj::Global(format!("{module}.{name}")))?;
                }
                0x93 => {
                    let (name, module) = (self.pop()?, self.pop()?);
                    let full = format!("{}.{}", self.text(module)?, self.text(name)?);
                    self.push(Obj::Global(full))?;
                }
                b'q' | b'r' => {
                    let key = self.number(if op == b'q' { 1 } else { 4 })?;
                    let top = self.top()?;
                    self.memo.insert(key, top);
                }
                0x94 => {
                    let (key, top) = (self.memo.len() as u64, self.top()?);
                    self.memo.insert(key, top);
                }
                b'h' | b'j' => {
                    let key = self.number(if op == b'h' { 1 } else { 4 })?;
                    let i = *self.memo.get(&key).context("no such memory")?;
                    self.stack.push(i);
                    ensure!(self.stack.len() < MOST_OBJECTS, "too many objects");
                }
                b')' => self.push(Obj::Tuple(vec![]))?,
                b't' => {
                    let v = self.marked()?;
                    self.push(Obj::Tuple(v))?;
                }
                0x85..=0x87 => {
                    let n = usize::from(op - 0x84);
                    ensure!(self.stack.len() >= n, "nothing to take");
                    let v = self.stack.split_off(self.stack.len() - n);
                    self.push(Obj::Tuple(v))?;
                }
                b']' => self.push(Obj::List(vec![]))?,
                b'}' => self.push(Obj::Dict(vec![]))?,
                b'a' | b'e' => {
                    let items = if op == b'a' {
                        vec![self.pop()?]
                    } else {
                        self.marked()?
                    };
                    let to = self.top()?;
                    if let Obj::List(l) = &mut self.objects[to] {
                        l.extend(items);
                    }
                }
                b's' => {
                    let (v, k) = (self.pop()?, self.pop()?);
                    self.pairs(vec![k, v])?;
                }
                b'u' => {
                    let items = self.marked()?;
                    self.pairs(items)?;
                }
                b'Q' => {
                    // ("storage", torch.FloatStorage, "0", "cpu", count)
                    let id = self.pop()?;
                    let Obj::Tuple(v) = &self.objects[id] else {
                        bail!("an odd reference");
                    };
                    ensure!(
                        v.len() == 5 && self.text(v[0])? == "storage",
                        "an odd reference"
                    );
                    let Obj::Global(kind) = &self.objects[v[1]] else {
                        bail!("numbers of no kind");
                    };
                    let (kind, key) = (kind.clone(), self.text(v[2])?.to_owned());
                    self.push(Obj::Storage { kind, key })?;
                }
                b'R' | 0x81 => {
                    let (with, what) = (self.pop()?, self.pop()?);
                    let made = self.made(what, with)?;
                    self.push(made)?;
                }
                // BUILD sets the state of an object. Nothing here needs it.
                b'b' => _ = self.pop()?,
                _ => bail!("a step halOS doesn't take ({op:#04x})"),
            }
        }
    }
}

/// A tensor, with its numbers as 32-bit floats in the usual order.
pub struct Tensor {
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
}

impl Saved {
    pub fn open(path: &Path) -> Result<Saved> {
        let mut file = File::open(path)?;
        let entries = entries(&mut file)?;
        let (folder, &(from, len)) = entries
            .iter()
            .find_map(|(n, e)| Some((n.strip_suffix("/data.pkl")?.to_owned(), e)))
            .context("no tensors in it")?;
        ensure!(len <= LARGEST_PICKLE, "its list of tensors is too large");
        let code = at(&mut file, from, len)?;
        let mut r = Reader {
            code: &code,
            at: 0,
            objects: Vec::new(),
            stack: Vec::new(),
            memo: HashMap::new(),
        };
        let root = r.run().context("halOS can't read this file")?;
        Ok(Saved {
            objects: r.objects,
            root,
            file,
            entries,
            folder,
        })
    }

    fn get(&self, from: usize, key: &str) -> Option<usize> {
        let Obj::Dict(d) = &self.objects[from] else {
            return None;
        };
        d.iter()
            .rev()
            .find(|(k, _)| matches!(&self.objects[*k], Obj::Text(t) if t == key))
            .map(|x| x.1)
    }

    /// The whole numbers of a list, at a path of keys.
    pub fn numbers(&self, path: &[&str]) -> Option<Vec<u64>> {
        let at = path.iter().try_fold(self.root, |at, k| self.get(at, k))?;
        let (Obj::List(v) | Obj::Tuple(v)) = &self.objects[at] else {
            return None;
        };
        v.iter()
            .map(|i| match self.objects[*i] {
                Obj::Int(n) => u64::try_from(n).ok(),
                _ => None,
            })
            .collect()
    }

    /// The names under a key that stand for tensors.
    pub fn tensors(&self, under: &str) -> Result<Vec<String>> {
        let at = self.get(self.root, under).context("no tensors in it")?;
        let Obj::Dict(d) = &self.objects[at] else {
            bail!("no tensors in it");
        };
        Ok(d.iter()
            .filter(|(_, v)| matches!(self.objects[*v], Obj::Tensor(_)))
            .filter_map(|(k, _)| match &self.objects[*k] {
                Obj::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect())
    }

    pub fn tensor(&mut self, under: &str, name: &str) -> Result<Tensor> {
        let at_ = self
            .get(self.root, under)
            .and_then(|a| self.get(a, name))
            .with_context(|| format!("no tensor {name}"))?;
        let Obj::Tensor(p) = &self.objects[at_] else {
            bail!("{name} isn't a tensor");
        };
        let (width, from): (usize, fn(&[u8]) -> f32) = match p.kind.as_str() {
            "torch.FloatStorage" => (4, |b| f32::from_bits(le(b) as u32)),
            "torch.HalfStorage" => (2, |b| half::f16::from_bits(le(b) as u16).to_f32()),
            "torch.BFloat16Storage" => (2, |b| half::bf16::from_bits(le(b) as u16).to_f32()),
            k => bail!("{name} holds {k}, which halOS doesn't read"),
        };
        ensure!(
            p.shape.len() == p.stride.len() && p.shape.len() <= 8,
            "{name}: an odd shape"
        );
        let count = p
            .shape
            .iter()
            .try_fold(1usize, |n, x| n.checked_mul(*x))
            .filter(|n| *n <= 1 << 28)
            .with_context(|| format!("{name} is too large"))?;
        let &(start, len) = self
            .entries
            .get(&format!("{}/data/{}", self.folder, p.key))
            .with_context(|| format!("{name} has no numbers in the file"))?;
        let bytes = at(&mut self.file, start, len)?;
        let mut data = Vec::with_capacity(count);
        let mut index = vec![0usize; p.shape.len()];
        for _ in 0..count {
            let at = index
                .iter()
                .zip(&p.stride)
                .try_fold(p.offset as usize, |a, (i, s)| {
                    a.checked_add(i.checked_mul(*s)?)
                })
                .and_then(|a| a.checked_mul(width))
                .and_then(|a| bytes.get(a..a.checked_add(width)?))
                .with_context(|| format!("{name} reaches past its numbers"))?;
            data.push(from(at));
            for d in (0..index.len()).rev() {
                index[d] += 1;
                if index[d] < p.shape[d] {
                    break;
                }
                index[d] = 0;
            }
        }
        Ok(Tensor {
            shape: p.shape.clone(),
            data,
        })
    }
}
