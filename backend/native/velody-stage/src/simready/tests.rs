mod callers;

use super::*;
use crate::finder::{kit::Staged, solid::solid};
use crate::lookup::house::Homes;
use crate::state::Stage;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::fs;
use std::io::Write as _;
use std::rc::Rc;
use velody_logic::finder::known_name;
use velody_serve::Cancel;

const CUP: &str = "Cup_a01";
const STEM: &str = "3d-e84265e805b8";

fn model(id: &str) -> Model {
    Model { asset: id.to_owned(), glb: Member { bytes: 11_280, sha256: "a".repeat(64) }, png: Member { bytes: 1, sha256: "b".repeat(64) } }
}

fn library() -> Catalog {
    let mut library = Catalog::new("/absent/one".into(), "/absent".into(), "//test/share".into());
    library
        .add(model(CUP), vec![" 머그 컵 ".into(), "머그컵".into(), "잔".into()], vec!["Coffee  Mug".into(), "cup".into(), "Mug".into()])
        .unwrap();
    library.add(model("TeaCup"), vec!["찻잔".into(), " 잔 ".into()], vec!["tea cup".into(), "CUP".into()]).unwrap();
    library.add(model("Glass"), vec!["잔".into()], vec!["Cup".into()]).unwrap();
    library
}

#[test]
fn both_keys_belong_to_the_same_exact_pair() {
    let mut library = library();
    let cup = model(CUP);
    assert_eq!(cup.stem(), STEM, "SHA-256 with three NUL separators and no final separator");
    assert_eq!(library.by_stem(STEM).unwrap().asset, CUP);
    assert_eq!(library.add(cup.clone(), Vec::new(), Vec::new()), Err(Invalid::Duplicate));
    let mut other = model("Cup_a02");
    assert_ne!(other.stem(), STEM, "same files but another ID");
    other = cup.clone();
    other.glb.sha256 = "c".repeat(64);
    assert_ne!(other.stem(), STEM, "GLB change must also invalidate the PNG");
    other = cup;
    other.png.sha256 = "c".repeat(64);
    assert_ne!(other.stem(), STEM, "poster change must also invalidate the GLB");
}

#[test]
fn exact_ids_and_every_supplied_whole_alias_must_agree() {
    let library = library();
    let name = |en: &str, ko: &str| library.named(en, ko).map(|m| m.asset.as_str());
    for (en, ko) in [
        (CUP, ""),
        ("", CUP),
        ("", "머\u{3000}그\t컵"),
        ("\u{a0}COFFEE\n \tmug ", ""),
        ("coffee mug", "머그컵"),
        (CUP, "머그 컵"),
        ("MUG", ""),
    ] {
        assert_eq!(name(en, ko), Some(CUP), "en={en}, ko={ko}");
    }
    assert_eq!(name("tea cup", "찻잔"), Some("TeaCup"));
    for (en, ko) in [
        ("cup_a01", ""),
        ("coffeeMug", ""),
        ("coffee mugs", ""),
        ("mug", "찻잔"),
        ("mug", "잔"),
        ("cup", ""),
        ("", "잔"),
        ("cup", "머그컵"),
        ("Acme mug", "머그컵"),
        ("mug", "대형 머그컵"),
        ("mug XL", ""),
        ("mug 500ml", CUP),
        (CUP, "TeaCup"),
        (CUP, "찻잔"),
        ("머그컵", ""),
        ("", "coffee mug"),
        (" ", ""),
    ] {
        assert_eq!(name(en, ko), None, "unapproved or ambiguous: en={en}, ko={ko}");
    }
}

#[test]
fn records_require_complete_readback_identifiers_and_sizes() {
    let sample = json!({
        "asset": CUP, "package_id": "simready.example", "license": "CC-BY-4.0", "poster_method": "rendered",
        "oid": "a".repeat(64), "ko": [], "en": ["mug"],
        "glb": {"bytes":11280,"sha256":"a".repeat(64)}, "png":{"bytes":1,"sha256":"b".repeat(64)}
    });
    let accepted = |value| serde_json::from_value::<JsonObject<Record>>(value).is_ok_and(|record| record.0.valid());
    assert!(accepted(sample.clone()));
    for (path, value) in [
        ("/license", json!("cc-by-4.0")),
        ("/poster_method", json!("thumbnail")),
        ("/oid", json!("f".repeat(64))),
        ("/asset", json!("../escape")),
        ("/asset", json!("-cup")),
        ("/asset", json!("a".repeat(65))),
        ("/glb/bytes", json!(11279)),
        ("/glb/bytes", json!(41733733)),
        ("/png/bytes", json!(0)),
        ("/png/bytes", json!(8388609)),
        ("/png/bytes", json!(1.0)),
        ("/glb/sha256", json!("a".repeat(63))),
        ("/png/sha256", json!("B".repeat(64))),
        ("/png/sha256", json!("b".repeat(65))),
        ("/ko", json!([" "])),
        ("/en", json!("mug")),
        ("/png", json!([1, "b".repeat(64)])),
        ("/png", json!({"bytes":1,"sha256":"b".repeat(64),"path":"other.png"})),
    ] {
        let mut invalid = sample.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(!accepted(invalid), "invalid member accepted at {path}");
    }
}

fn stage() -> (Rc<RefCell<Stage>>, tempfile::TempDir) {
    crate::cast::tests::stage(|config| {
        config.data = config.share.join("stage");
        config.materials = config.data.join("materials");
    })
}

#[tokio::test]
async fn a_hit_precedes_even_a_live_negative_and_a_qualified_miss_uses_legacy() {
    let library = library();
    let (stage, _home) = stage();
    let kit = Staged::kit(&stage);
    let known = kit.places.house.join("known");
    fs::create_dir_all(&known).unwrap();
    let note = known.join(known_name("coffee mug", "머그 컵"));
    fs::File::create(&note).unwrap().write_all(b"null").unwrap();
    let cancel = Cancel::new();
    let ask = |catalog, en: &str| solid(&stage, catalog, en.to_owned(), "머그 컵".into(), &cancel);
    assert_eq!(ask(None, "coffee mug").await.unwrap(), None, "off must still respect the negative");
    let found = ask(Some(&library), "coffee mug").await.unwrap().unwrap();
    assert_eq!(
        Value::Object(found),
        json!({
            "key":"3d-e84265e805b8.glb", "of":"머그 컵", "by":"NVIDIA Corporation", "license":"CC-BY-4.0", "source":"SimReady Assets",
            "page":"https://huggingface.co/datasets/nvidia/simready-assets/tree/c87614185fef57102b9c9dc1d44b5fa7a2a5d844/Cup_a01"
        })
    );
    assert_eq!(fs::read(&note).unwrap(), b"null");
    assert!(!kit.places.materials.exists());
    fs::create_dir_all(&kit.places.materials).unwrap();
    fs::File::create(kit.places.materials.join("legacy")).unwrap().write_all(b"present").unwrap();
    let legacy = json!({"key":"legacy", "of":"Acme mug"});
    let qualified = known.join(known_name("Acme mug", "머그 컵"));
    fs::File::create(qualified).unwrap().write_all(legacy.to_string().as_bytes()).unwrap();
    assert_eq!(Value::Object(ask(Some(&library), "Acme mug").await.unwrap().unwrap()), legacy);
    assert!(kit.searching.borrow().is_empty());
}

/// Run separately in a new process with a private producer manifest and an isolated HOME. The share need not exist.
#[tokio::test]
#[ignore = "requires the complete producer output and explicit SimReady settings"]
async fn producer_manifest() {
    let home = std::env::home_dir().unwrap();
    let config = Config::at(&home).unwrap();
    start(&config);
    let catalog = catalog().expect("the actual producer manifest must activate");
    let (stage, _home) = stage();
    let house = stage.house().unwrap();
    let mut stems = HashSet::new();
    assert_eq!(catalog.models.len(), COUNT);
    for model in &catalog.models {
        let asset = &model.asset;
        let input = ["simready-v1", asset, &model.glb.sha256, &model.png.sha256].join("\0");
        let hex = mac::sha256_hex(input.as_bytes());
        let stem = format!("3d-{}", hex.get(..12).unwrap());
        assert!(stems.insert(stem.clone()));
        assert_eq!(catalog.by_stem(&stem).unwrap().asset, *asset);
        let page = format!("https://huggingface.co/datasets/nvidia/simready-assets/tree/{SOURCE_REVISION}/{asset}");
        let expected = json!({
            "key":format!("{stem}.glb"), "of":asset, "by":"NVIDIA Corporation", "license":"CC-BY-4.0", "source":"SimReady Assets", "page":page
        });
        let found = house.others.solid(asset.clone(), String::new()).await.unwrap().unwrap();
        assert_eq!(Value::Object(found), expected);
    }
    let bytes = local::read_private(&home).unwrap();
    let JsonObject(mut manifest): JsonObject<Manifest> = serde_json::from_slice(&bytes).unwrap();
    let generation = manifest.generation.clone();
    manifest.models.reverse();
    manifest.models[0].0.en.push("a new alias".into());
    assert_eq!(manifest.validate(&generation), Ok(()));
    assert_eq!(manifest.validate("another-generation"), Err(Invalid::Generation));
    manifest.models[0].0.glb.bytes = 11_281;
    assert_eq!(manifest.validate(&generation), Err(Invalid::Inventory), "right count, wrong transfer size");
    let JsonObject(mut changed): JsonObject<Manifest> = serde_json::from_slice(&bytes).unwrap();
    changed.models[0].0.asset = "substitute".into();
    assert_eq!(changed.validate(&generation), Err(Invalid::Inventory), "right count, wrong set");
}

#[test]
fn a_reserved_stem_alone_rejects_an_otherwise_new_id() {
    let mut index = library();
    let different = model("AnotherCup");
    assert!(index.by_id(&different.asset).is_none());
    // Simulate a short-key collision, not a duplicate asset, without having to find colliding hashes.
    assert!(index.stems.insert(different.stem(), 0).is_none());
    assert_eq!(index.add(different, vec![], vec![]), Err(Invalid::Duplicate));
}

#[test]
fn revision_generation_and_count_fail_independently() {
    let mut manifest = Manifest {
        version: 1,
        generation: "generation".into(),
        source_revision: SOURCE_REVISION.into(),
        conversion_revision: CONVERSION_REVISION.into(),
        models: vec![],
    };
    assert_eq!(manifest.validate("generation"), Err(Invalid::Inventory));
    assert_eq!(manifest.validate("different"), Err(Invalid::Generation));
    manifest.source_revision = CONVERSION_REVISION.into();
    assert_eq!(manifest.validate("generation"), Err(Invalid::Revision));
    manifest.source_revision = SOURCE_REVISION.into();
    manifest.conversion_revision = SOURCE_REVISION.into();
    assert_eq!(manifest.validate("generation"), Err(Invalid::Revision));
}
