//! The community's packages that make music, sound effects and speech, or write down recordings. Their weights come as their
//! maker published them and have to be converted first, or someone published them already converted.
//! halOS offers only the ones it has a recipe for, and only as long as the package's own script is
//! the one the recipe was written from.

use std::collections::BTreeSet;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::convert::{ACE_DECODER, MOSS_DIT, MOSS_VAE};

pub struct Recipe {
    pub id: &'static str,
    /// What it makes: the tag it is listed with.
    pub makes: &'static str,
    pub about: &'static str,
    pub repo: &'static str,
    pub revision: &'static str,
    /// The repository that holds the files ready to use, where halOS doesn't convert them itself.
    pub prepared: Option<(&'static str, &'static str)>,
    /// sha256 of the prepare_weights.py this was written from.
    pub script: &'static str,
    /// Where each file goes in the package, where it comes from in the repository, and how it is
    /// converted on the way.
    pub files: &'static [(&'static str, &'static str, Option<&'static str>)],
    /// Its weights have terms of their own to agree to before the download.
    pub terms: bool,
}

const RECIPES: [Recipe; 4] = [
    Recipe {
        id: "wenis/ace-music-v1-flash",
        makes: halos::engine::MUSIC,
        about: "Makes whole songs, with or without singing, from a description. A Loom program made by \
                wenis. halOS hasn't tested it.",
        repo: "ACE-Music/ACE-Music-V1-Flash",
        revision: "24af681c6be59f85cca8213a898de2e0b854ea04",
        prepared: None,
        script: "3635022b698854f329c3714048437dc66734f550b04448201c72c1e8f9f79a91",
        files: &[
            ("weights/lm/tokenizer.json", "lm/tokenizer.json", None),
            // Halogen looks for one at the top of the folder.
            ("tokenizer.json", "lm/tokenizer.json", None),
            ("weights/lm/model.safetensors", "lm/model.safetensors", None),
            (
                "weights/lm/loop/weights.safetensors",
                "lm/loop/weights.safetensors",
                None,
            ),
            (
                "weights/dit/weights.safetensors",
                "dit/weights.safetensors",
                None,
            ),
            (
                "parameter/decoder_f16.safetensors",
                "decoder/weights.safetensors",
                Some(ACE_DECODER),
            ),
        ],
        terms: true,
    },
    Recipe {
        id: "wenis/moss-soundeffect-v2",
        makes: halos::engine::SOUND_EFFECTS,
        about: "Makes sound effects of up to 30 seconds from a description. A Loom program made by \
                wenis. halOS hasn't tested it.",
        repo: "OpenMOSS-Team/MOSS-SoundEffect-v2.0",
        revision: "517659da401f2702565ddafda9379efc7ccfc6ab",
        prepared: None,
        script: "987ec89674fb650d7a9ef4ec1c5396b98967a462a01bcdc4f58c586a9209b825",
        files: &[
            ("tokenizer.json", "tokenizer/tokenizer.json", None),
            (
                "weights/text_encoder/model-00001-of-00002.safetensors",
                "text_encoder/model-00001-of-00002.safetensors",
                None,
            ),
            (
                "parameter/dit_bf16.safetensors",
                "transformer/diffusion_pytorch_model.safetensors",
                Some(MOSS_DIT),
            ),
            (
                "parameter/vae_decoder_cl.safetensors",
                "vae/vae_128d_48k.pth",
                Some(MOSS_VAE),
            ),
        ],
        terms: false,
    },
    Recipe {
        id: "wenis/voxcpm2",
        makes: halos::engine::SPEECH,
        about: "Reads text aloud in 30 languages, in a voice you can describe. A Loom program made \
                by wenis. halOS hasn't tested it.",
        repo: "openbmb/VoxCPM2",
        revision: "7936080b41163874f38610f46f438e2c0757f9fd",
        // Its script needs PyTorch, so halOS takes the files its makers prepared with it.
        prepared: Some((
            "peonist-ai/voxcpm2-loom",
            "365929a8586fbd82a2ac140513d225e68bcac758",
        )),
        script: "19930db8550a313c8c5b504a534be7aabe42e6e154ed74b15f8638b0bcdaf6ec",
        files: &[
            (
                "parameter/tokenizer_voxcpm2.json",
                "parameter/tokenizer_voxcpm2.json",
                None,
            ),
            (
                "weights/model.safetensors",
                "weights/model.safetensors",
                None,
            ),
            (
                "parameter/audiovae_v2_cl.safetensors",
                "parameter/audiovae_v2_cl.safetensors",
                None,
            ),
            ("voice/default_voice.pcm", "voice/default_voice.pcm", None),
        ],
        terms: false,
    },
    Recipe {
        id: "wenis/cohere-transcribe-2-0",
        makes: halos::engine::TRANSCRIPTION,
        about: "Writes down what a recording says, in 14 languages. A Loom program made by wenis. \
                halOS hasn't tested it.",
        repo: "CohereLabs/cohere-transcribe-2.0",
        revision: "e7a14c47621a0b2f905fe22e42f601ac0e218201",
        // Its script needs PyTorch, so halOS takes the files its makers prepared with it.
        prepared: Some((
            "peonist-ai/cohere-transcribe-2-0-loom",
            "fda6da4e9ab0c7c1f3c8b57010a0b519a202ed61",
        )),
        script: "2fdf39bd0d9545d4b49c5e8f22cef88433ddab50fafe33eb55af52389df5be16",
        files: &[
            ("tokenizer.json", "tokenizer.json", None),
            (
                "parameter/cohere_asr2_bf16.safetensors",
                "parameter/cohere_asr2_bf16.safetensors",
                None,
            ),
        ],
        terms: false,
    },
];

/// The version of the repository whose terms are shown.
pub fn terms_at(repo: &str) -> Option<&'static str> {
    if repo == crate::speech::VOICES {
        return Some(crate::speech::VOICES_REVISION);
    }
    let r = RECIPES.iter().find(|r| r.terms && r.repo == repo)?;
    Some(r.revision)
}

/// The repositories whose terms have to be agreed to.
pub fn has_terms(repo: &str) -> bool {
    terms_at(repo).is_some()
}

/// The service a package without a chat preset offers, if it takes or gives sound.
fn service(card: &Value) -> Option<&'static str> {
    if !card["presets"]["chat"].is_null() {
        return None;
    }
    let named = card["presets"]["default"]["service"].as_str()?;
    ["speech", "transcription"]
        .into_iter()
        .find(|s| *s == named)
}

/// Whether this is a package that makes audio, or writes down what is said.
pub fn is_speech(card: &Value) -> bool {
    service(card).is_some()
}

/// The recipe for this package, if the package is still the one it was written for. `script` is
/// the sha256 of the package's prepare_weights.py.
pub fn recipe(card: &Value, script: &str) -> Result<&'static Recipe> {
    let id = card["model"]["id"].as_str().context("no name")?;
    let r = RECIPES
        .iter()
        .find(|r| r.id == id)
        .context("halOS can't convert the files of this package yet")?;
    let origin = &card["origins"]["checkpoint"];
    ensure!(
        origin["repository"] == r.repo && origin["revision"] == r.revision && script == r.script,
        "this package changed how its files are made, and this halOS doesn't know the new way yet"
    );
    // Every file the package opens must be one the recipe makes.
    let made: BTreeSet<&str> = r.files.iter().map(|f| f.0).collect();
    let name = service(card).context("not a package for sound")?;
    let service = &card["variants"]["default"]["services"][name];
    let parameters = service["parameters"].as_object().context("no weights")?;
    for group in parameters.values() {
        ensure!(
            group["origin"].is_null(),
            "its weights are somewhere else now"
        );
        for f in group["files"].as_array().context("no weights")? {
            let p = f["path"].as_str().context("no path")?;
            ensure!(made.contains(p), "it needs {p}, which halOS doesn't make");
        }
    }
    let tokenizers = service["tokenizers"].as_object().context("no tokenizer")?;
    for t in tokenizers.values() {
        let p = t["path"].as_str().context("no path")?;
        ensure!(made.contains(p), "it needs {p}, which halOS doesn't make");
    }
    for voice in service["voices"]
        .as_object()
        .into_iter()
        .flat_map(|v| v.values())
    {
        let p = voice["file"]["path"].as_str().context("no voice file")?;
        ensure!(made.contains(p), "it needs {p}, which halOS doesn't make");
    }
    Ok(r)
}

/// Whether halOS has a recipe for this package.
pub fn offers(card: &Value) -> bool {
    let id = card["model"]["id"].as_str();
    RECIPES.iter().any(|r| Some(r.id) == id)
}
