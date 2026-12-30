//! One optional, local snapshot for both the finder and the media reader. Only the reader visits the share.

mod local;
#[cfg(test)]
mod tests;

use crate::config::Config;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::OnceLock;
use velody_logic::{mac, sys};

pub(crate) const SOURCE_REVISION: &str = "c87614185fef57102b9c9dc1d44b5fa7a2a5d844";
pub(crate) const CONVERSION_REVISION: &str = "c8164c030c555b1fac02f4c4eebecb28e028d4d4";
const COUNT: usize = 2_428;
// Independent of the published manifest: sort transfer IDs by exact UTF-8 bytes, hash each ID followed by LF, including the last.
const IDS_SHA256: &str = "07b5d1efca7eb17af5c9255e58d94b3cc1db62e0b0c1e3cc7abf0a09a8abdf8b";
// Same order, joined to official packaging: ID NUL package_id NUL (LFS SHA-256 or Git blob ID) NUL decimal GLB size LF.
const TRANSFER_SHA256: &str = "0159738edf332ab7a710a4eb109050824bec95238a0fa65b4a52c0cf58d7b2df";

static SNAPSHOT: OnceLock<Option<Catalog>> = OnceLock::new();

pub(crate) fn start(config: &Config) {
    SNAPSHOT.get_or_init(|| match local::load(config) {
        Ok(catalog) => catalog,
        Err(reason) => {
            sys::report(format_args!("velody-stage: SimReady disabled: {reason:?}"));
            None
        }
    });
}

pub(crate) fn catalog() -> Option<&'static Catalog> {
    SNAPSHOT.get()?.as_ref()
}

#[derive(Debug, PartialEq, Eq)]
enum Invalid {
    Settings,
    PrivateFile,
    Schema,
    Generation,
    Revision,
    Inventory,
    Record,
    Duplicate,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Member {
    pub(crate) bytes: usize,
    pub(crate) sha256: String,
}

#[derive(Clone)]
pub(crate) struct Model {
    pub(crate) asset: String,
    pub(crate) glb: Member,
    pub(crate) png: Member,
}

impl Model {
    pub(crate) fn page(&self) -> String {
        format!("https://huggingface.co/datasets/nvidia/simready-assets/tree/{SOURCE_REVISION}/{}", self.asset)
    }

    pub(crate) fn stem(&self) -> String {
        let digest = Sha256::new()
            .chain_update(b"simready-v1\0")
            .chain_update(&self.asset)
            .chain_update(b"\0")
            .chain_update(&self.glb.sha256)
            .chain_update(b"\0")
            .chain_update(&self.png.sha256)
            .finalize();
        format!("3d-{:.12}", mac::hex(&digest))
    }
}

// A derived struct otherwise accepts an array of positional values in place of a JSON object.
#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct JsonObject<T>(#[serde(deserialize_with = "object")] T);

fn object<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(deserializer: D) -> Result<T, D::Error> {
    struct ObjectVisitor<T>(std::marker::PhantomData<T>);

    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ObjectVisitor<T> {
        type Value = T;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON object")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }

    deserializer.deserialize_map(ObjectVisitor(std::marker::PhantomData))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    generation: String,
    source_revision: String,
    conversion_revision: String,
    models: Vec<JsonObject<Record>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    asset: String,
    package_id: String,
    license: String,
    oid: String,
    #[serde(deserialize_with = "object")]
    glb: Member,
    #[serde(deserialize_with = "object")]
    png: Member,
    poster_method: String,
    ko: Vec<String>,
    en: Vec<String>,
}

pub(crate) fn identifier(text: &str) -> bool {
    (1..=64).contains(&text.len()) && !text.starts_with('-') && text.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn lower_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl Record {
    fn valid(&self) -> bool {
        identifier(&self.asset)
            && !self.package_id.contains(['\0', '\n'])
            && self.license == "CC-BY-4.0"
            && self.poster_method == "rendered"
            && (11_280..=41_733_732).contains(&self.glb.bytes)
            && (1..=8_388_608).contains(&self.png.bytes)
            && lower_hex(&self.glb.sha256, 64)
            && lower_hex(&self.png.sha256, 64)
            && (self.oid == self.glb.sha256 || lower_hex(&self.oid, 40))
            && self.ko.iter().chain(&self.en).all(|name| !name.trim().is_empty() && !name.contains('\0'))
    }
}

impl Manifest {
    fn validate(&mut self, generation: &str) -> Result<(), Invalid> {
        if self.version != 1 || self.source_revision != SOURCE_REVISION || self.conversion_revision != CONVERSION_REVISION {
            return Err(Invalid::Revision);
        }
        if self.generation != generation || !identifier(generation) {
            return Err(Invalid::Generation);
        }
        if self.models.len() != COUNT {
            return Err(Invalid::Inventory);
        }
        self.models.sort_unstable_by(|a, b| a.0.asset.cmp(&b.0.asset));
        let mut folded = HashSet::with_capacity(COUNT);
        let (mut ids, mut transfer) = (Sha256::new(), Sha256::new());
        for JsonObject(row) in &self.models {
            if !row.valid() {
                return Err(Invalid::Record);
            }
            if !folded.insert(row.asset.to_ascii_lowercase()) {
                return Err(Invalid::Duplicate);
            }
            ids.update(&row.asset);
            ids.update(b"\n");
            for field in [&row.asset, &row.package_id, &row.oid] {
                transfer.update(field);
                transfer.update(b"\0");
            }
            transfer.update(row.glb.bytes.to_string());
            transfer.update(b"\n");
        }
        if mac::hex(&ids.finalize()) != IDS_SHA256 || mac::hex(&transfer.finalize()) != TRANSFER_SHA256 {
            return Err(Invalid::Inventory);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Language {
    Korean,
    English,
}

impl Language {
    fn normalize(self, name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        for word in name.split_whitespace() {
            if matches!(self, Self::English) && !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
        out.make_ascii_lowercase();
        out
    }
}

// A name claimed by two different models stays ambiguous even if a third record also claims it.
type Aliases = HashMap<String, Option<usize>>;

pub(crate) struct Catalog {
    pub(crate) root: PathBuf,
    pub(crate) mount: PathBuf,
    pub(crate) source: String,
    models: Vec<Model>,
    ids: HashMap<String, usize>,
    stems: HashMap<String, usize>,
    ko: Aliases,
    en: Aliases,
}

impl Catalog {
    fn new(root: PathBuf, mount: PathBuf, source: String) -> Self {
        Self { root, mount, source, models: Vec::new(), ids: HashMap::new(), stems: HashMap::new(), ko: Aliases::new(), en: Aliases::new() }
    }

    fn add(&mut self, model: Model, ko: Vec<String>, en: Vec<String>) -> Result<(), Invalid> {
        let at = self.models.len();
        if self.stems.insert(model.stem(), at).is_some() || self.ids.insert(model.asset.clone(), at).is_some() {
            return Err(Invalid::Duplicate);
        }
        self.models.push(model);
        for (language, names, index) in [(Language::Korean, ko, &mut self.ko), (Language::English, en, &mut self.en)] {
            for name in names {
                let known = index.entry(language.normalize(&name)).or_insert(Some(at));
                if *known != Some(at) {
                    *known = None;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn by_stem(&self, stem: &str) -> Option<&Model> {
        self.models.get(*self.stems.get(stem)?)
    }

    pub(crate) fn by_id(&self, asset: &str) -> Option<&Model> {
        self.models.get(*self.ids.get(asset)?)
    }

    /// Scene forms use hyphenated English names. Never match fragments (a drum is not a steel drum).
    pub(crate) fn prop(&self, name: &str) -> Option<&Model> {
        if let Some(model) = self.by_id(name) {
            return Some(model);
        }
        let words = name.replace('-', " ");
        if self.en.contains_key(&Language::English.normalize(&words)) {
            return self.named(&words, "");
        }
        let alias = match name {
            "barrier" => "plastic barrier",
            "fence" => "metal fence",
            "table-lamp" => "desk lamp",
            "clock" => "alarm clock",
            "pencil" => "colored pencil",
            "bottle" => "glass bottle",
            "battery" => "9v battery",
            "school-desk" => "desk",
            "giant-spoon" => "spoon",
            "teacup" => "tea cup",
            _ => name,
        };
        self.named(alias, "")
    }

    pub(crate) fn named(&self, en: &str, ko: &str) -> Option<&Model> {
        let mut found: Option<&Model> = None;
        for (language, name, index) in [(Language::English, en, &self.en), (Language::Korean, ko, &self.ko)] {
            if name.trim().is_empty() {
                continue;
            }
            let model = self.by_id(name).or_else(|| self.models.get(index.get(&language.normalize(name)).copied().flatten()?))?;
            if found.is_some_and(|other| other.asset != model.asset) {
                return None;
            }
            found = Some(model);
        }
        found
    }
}

#[cfg(test)]
pub(crate) fn fixture(root: PathBuf, mount: PathBuf, source: String, model: Model) -> Catalog {
    let mut catalog = Catalog::new(root, mount, source);
    catalog.add(model, Vec::new(), Vec::new()).unwrap();
    catalog
}
