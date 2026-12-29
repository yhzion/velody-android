//! `finder.py prepare`: brings the tools a model is made light with and builds the catalogue of 3D models once, from the
//! public libraries (about 800,000 models, several minutes).

use super::kit::{Wrong, blocking, raised, write};
use super::photos::{gather, get, get_json};
use super::solid::node;
use serde_json::Value;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, Read as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use velody_logic::finder::{self as rules, catalogue};
use velody_logic::sys;
use velody_out::run::{CollectSpec, CommandSpec, EnvSpec, collect};
use velody_store::catalogue::Builder;

const GLTFPACK: &str = "https://github.com/zeux/meshoptimizer/releases/download/v1.3/gltfpack-ubuntu.zip";
const UNDRACO: &[u8] = include_bytes!("undraco.mjs");
/// A file of Objaverse may be this large.
const DATASET: usize = 2_000_000_000;

/// `velody-stage prepare-finder`: `finder.py prepare`.
pub(crate) fn main(data: &Path) -> ExitCode {
    let house = data.join("finder");
    let done = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Wrong::from)
        .and_then(|runtime| tokio::task::LocalSet::new().block_on(&runtime, prepare(&house)));
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            sys::report(format_args!("velody-stage: the catalogue is not built: {why}"));
            ExitCode::FAILURE
        }
    }
}

/// The bytes from `at`.
fn from(zip: &[u8], at: usize) -> &[u8] {
    zip.get(at..).unwrap_or_default()
}

fn u16_at(zip: &[u8], at: usize) -> Result<usize, Wrong> {
    from(zip, at).first_chunk().map(|two| usize::from(u16::from_le_bytes(*two))).ok_or_else(|| raised("BadZipFile"))
}

fn u32_at(zip: &[u8], at: usize) -> Result<u32, Wrong> {
    from(zip, at).first_chunk().map(|four| u32::from_le_bytes(*four)).ok_or_else(|| raised("BadZipFile"))
}

/// The entry `name` of a zip file.
fn unzipped(zip: &[u8], name: &str) -> Result<Vec<u8>, Wrong> {
    let bad = || raised("BadZipFile");
    let size = |at: usize| u32_at(zip, at).and_then(|n| usize::try_from(n).map_err(|_large| bad()));
    let end = zip.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or_else(bad)?;
    let count = u16_at(zip, end.saturating_add(10))?;
    let mut at = size(end.saturating_add(16))?;
    for _ in 0..count {
        let entry = |offset: usize| at.saturating_add(offset);
        let (method, sum, packed) = (u16_at(zip, entry(10))?, u32_at(zip, entry(16))?, size(entry(20))?);
        let (long, extra, comment) = (u16_at(zip, entry(28))?, u16_at(zip, entry(30))?, u16_at(zip, entry(32))?);
        let local = size(entry(42))?;
        if from(zip, entry(46)).get(..long).ok_or_else(bad)? == name.as_bytes() {
            let skip = u16_at(zip, local.saturating_add(26))?.saturating_add(u16_at(zip, local.saturating_add(28))?);
            let body = from(zip, local.saturating_add(30).saturating_add(skip)).get(..packed).ok_or_else(bad)?;
            let data = match method {
                0 => body.to_vec(),
                8 => {
                    let mut out = Vec::new();
                    flate2::read::DeflateDecoder::new(body).read_to_end(&mut out).map_err(|_why| bad())?;
                    out
                }
                _ => return Err(bad()),
            };
            let mut crc = flate2::Crc::new();
            crc.update(&data);
            return if crc.sum() == sum { Ok(data) } else { Err(bad()) };
        }
        at = entry(46).saturating_add(long).saturating_add(extra).saturating_add(comment);
    }
    Err(raised("KeyError"))
}

async fn prepare_tools(bin: &Path) -> Result<(), Wrong> {
    std::fs::create_dir_all(bin)?;
    let zip = get(GLTFPACK, 60.0, rules::HEAVIEST).await?;
    write(&bin.join("gltfpack"), &unzipped(&zip, "gltfpack")?)?;
    std::fs::set_permissions(bin.join("gltfpack"), std::fs::Permissions::from_mode(0o755))?;
    write(&bin.join("undraco.mjs"), UNDRACO)?;
    let beside = node()?.parent().map(Path::to_owned).unwrap_or_default();
    let mut argv: Vec<OsString> = vec![beside.join("npm").into()];
    argv.extend(["install", "--silent", "--prefix"].map(OsString::from));
    argv.push(bin.into());
    argv.extend(["@gltf-transform/core@4", "@gltf-transform/extensions@4", "draco3dgltf@1"].map(OsString::from));
    let mut path: OsString = beside.into();
    path.push(":");
    path.push(sys::env_var("PATH").map_err(|_missing| raised("KeyError"))?);
    let env = EnvSpec::Overlay { set: [("PATH".into(), path)].into(), unset: Vec::new() };
    let spec = CollectSpec {
        command: CommandSpec { argv, env, ..CommandSpec::default() },
        timeout: Some(Duration::from_secs(600)),
        ..CollectSpec::default()
    };
    // Its own words go to our log, as they do when Python lets them.
    let done = collect(&spec).await.map_err(|why| Wrong::Program(why.to_string()))?;
    if done.exit.ok() { Ok(()) } else { Err(Wrong::Program(format!("npm failed with {}", done.exit.python_rc()))) }
}

async fn pokemon() -> Result<Vec<catalogue::Row>, Wrong> {
    let table =
        get("https://raw.githubusercontent.com/PokeAPI/pokeapi/master/data/v2/csv/pokemon_species_names.csv", 10.0, rules::HEAVIEST)
            .await?;
    let table = String::from_utf8(table).map_err(|_wrong| raised("UnicodeDecodeError"))?;
    let names = catalogue::pokemon_names(&table)?;
    let tree = get_json("https://api.github.com/repos/Pokemon-3D-api/assets/git/trees/main?recursive=1", 60.0).await?;
    Ok(catalogue::pokemon(&tree, &names)?)
}

async fn nasa() -> Result<Vec<catalogue::Row>, Wrong> {
    let tree = get_json("https://api.github.com/repos/nasa/NASA-3D-Resources/git/trees/master?recursive=1", 60.0).await?;
    Ok(catalogue::nasa(&tree)?)
}

/// Every page of the Smithsonian's search for files of one type.
async fn smithsonian_files(kind: &str) -> Result<Vec<Value>, Wrong> {
    let mut all = Vec::new();
    for start in (0..).step_by(1000) {
        let address = format!("{}api/v1.0/content/file/search?file_type={kind}&rows=1000&start={start}", catalogue::SMITHSONIAN);
        let found = get_json(&address, 90.0).await?;
        let rows = rules::item(&found, "rows")?;
        if !velody_logic::py::value::truthy(rows) {
            break;
        }
        all.extend(rules::iterate(rows)?);
    }
    Ok(all)
}

async fn smithsonian() -> Result<Vec<catalogue::Row>, Wrong> {
    let shots = catalogue::smithsonian_shots(&smithsonian_files("jpg").await?)?;
    Ok(catalogue::smithsonian(&smithsonian_files("glb").await?, &shots)?)
}

async fn polyhaven() -> Result<Vec<catalogue::Row>, Wrong> {
    Ok(catalogue::polyhaven(&get_json("https://api.polyhaven.com/assets?t=models", 60.0).await?)?)
}

async fn khronos() -> Result<Vec<catalogue::Row>, Wrong> {
    let index = get_json(&format!("{}model-index.json", catalogue::KHRONOS), 10.0).await?;
    let ones = rules::iterate(&index)?.into_iter().map(|model| async move {
        let name = velody_logic::py::value::str(rules::item(&model, "name")?);
        let about = get_json(&format!("{}{name}/metadata.json", catalogue::KHRONOS), 10.0).await?;
        Ok(catalogue::khronos(&model, &about)?)
    });
    gather(ones, 8).await.into_iter().filter_map(Result::transpose).collect()
}

/// A file of the dataset, fetched once into `raw`.
async fn dataset(raw: PathBuf, path: String) -> Result<PathBuf, Wrong> {
    let file = raw.join(path.rsplit('/').next().unwrap_or_default());
    if !file.is_file() {
        let data = get(&format!("{}{path}", catalogue::HF), 300.0, DATASET).await?;
        let part = file.with_extension("part");
        let to = file.clone();
        blocking(move || {
            write(&part, &data)?;
            Ok(sys::rename_file(&part, &to)?)
        })
        .await?;
    }
    Ok(file)
}

/// `json.load(gzip.open(file))`.
fn gz_json(file: &Path) -> Result<Value, Wrong> {
    let packed = io::BufReader::new(std::fs::File::open(file)?);
    Ok(serde_json::from_reader(io::BufReader::new(flate2::read::MultiGzDecoder::new(packed)))?)
}

/// Objaverse 1.0: the freely licensed models of Sketchfab, kept downloadable without an account.
async fn objaverse(raw: &Path) -> Result<Vec<catalogue::Row>, Wrong> {
    std::fs::create_dir_all(raw)?;
    let get_file = |path: String| dataset(raw.to_owned(), path);
    let listing = get_json("https://huggingface.co/api/datasets/allenai/objaverse/tree/main/metadata", 10.0).await?;
    let paths = rules::iterate(&listing)?
        .iter()
        .map(|e| Ok(format!("allenai/objaverse/resolve/main/{}", rules::need_str(rules::item(e, "path")?)?)))
        .collect::<Result<Vec<_>, Wrong>>()?;
    let shards = gather(paths.into_iter().map(get_file), 12).await.into_iter().collect::<Result<Vec<_>, _>>()?;
    let object_paths = get_file("allenai/objaverse/resolve/main/object-paths.json.gz".to_owned()).await?;
    let annotations = get_file("allenai/objaverse/resolve/main/lvis-annotations.json.gz".to_owned()).await?;
    let captions = get_file("tiange/Cap3D/resolve/main/Cap3D_automated_Objaverse_full.csv".to_owned()).await?;
    let rows = gather(shards.into_iter().map(|shard| blocking(move || Ok(catalogue::shard(&gz_json(&shard)?)?))), 12);
    let rows = rows.await;
    blocking(move || {
        let paths = gz_json(&object_paths)?;
        let kinds = catalogue::kinds(&gz_json(&annotations)?)?;
        let text = std::fs::read_to_string(captions)?;
        let captions: HashMap<String, String> = catalogue::csv(&text)
            .into_iter()
            .filter_map(|row| {
                let mut row = row.into_iter();
                Some((row.next()?, row.next()?))
            })
            .collect();
        let mut out = Vec::new();
        for shard in rows {
            for one in shard? {
                out.extend(catalogue::objaverse(one, &paths, &kinds, &captions)?);
            }
        }
        Ok(out)
    })
    .await
}

/// Adds the rows of one library and says how many.
async fn add(mut db: Builder, source: &str, rows: Vec<catalogue::Row>) -> Result<Builder, Wrong> {
    let (db, count) = blocking(move || {
        let count = db.add(&rows)?;
        Ok((db, count))
    })
    .await?;
    sys::report(format_args!("finder: {source}: {count} models"));
    Ok(db)
}

/// Brings the tools and builds `models.db` anew; what was known before is forgotten.
pub(crate) async fn prepare(house: &Path) -> Result<(), Wrong> {
    prepare_tools(&house.join("bin")).await?;
    let catalogue_file = house.join("models.db");
    let part = catalogue_file.with_extension("part");
    match std::fs::remove_file(&part) {
        Err(why) if why.kind() != io::ErrorKind::NotFound => return Err(why.into()),
        _ => {}
    }
    let at = part.clone();
    let mut db = blocking(move || Ok(Builder::create(&at)?)).await?;
    let raw = house.join("raw");
    db = add(db, "pokemon", pokemon().await?).await?;
    db = add(db, "nasa", nasa().await?).await?;
    db = add(db, "smithsonian", smithsonian().await?).await?;
    db = add(db, "polyhaven", polyhaven().await?).await?;
    db = add(db, "khronos", khronos().await?).await?;
    db = add(db, "objaverse", objaverse(&raw).await?).await?;
    let to = catalogue_file.clone();
    blocking(move || {
        db.finish()?;
        sys::rename_file(&part, &to)?;
        std::fs::remove_dir_all(&raw)?;
        let _forgotten = std::fs::remove_dir_all(to.with_file_name("known"));
        Ok(())
    })
    .await
}
