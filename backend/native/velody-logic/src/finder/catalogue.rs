//! The catalogue of 3D models: which of its rows are the wanted thing, and how `prepare` makes its rows from the public libraries.
//! A row: source, name, tags, about, url, page, thumb, by, license, bytes, faces, likes.

use super::{HEAVIEST, Object, get, get_or_empty, item, iterate, need_str, type_error, words_of};
use crate::py::raised::{Raised, Result, re};
use crate::py::{num, text, value};
use serde_json::{Value, json};
use std::collections::HashMap;

pub const HF: &str = "https://huggingface.co/datasets/";
pub const NASA: &str = "https://raw.githubusercontent.com/nasa/NASA-3D-Resources/master/";
pub const KHRONOS: &str = "https://raw.githubusercontent.com/KhronosGroup/glTF-Sample-Assets/main/Models/";
pub const POKEMON: &str = "https://raw.githubusercontent.com/Pokemon-3D-api/assets/main/";
pub const SMITHSONIAN: &str = "https://3d-api.si.edu/";

/// An elephant with the curled tusks of a mammoth; the fast model does not see it.
const UNTRUE: &str = "https://sketchfab.com/3d-models/a8e7e10f005f4baab0a2f5079d759fcd";

pub const COLUMNS: usize = 12;
pub type Row = [Value; COLUMNS];

/// What SQLite orders by: `far - 1.5 * ln(likes + 1)`, `None` (NULL, first) when the likes are no number.
pub fn order_key(far: f64, likes: &Value) -> Option<f64> {
    let more = value::number(likes)? + 1.0;
    (more > 0.0).then(|| far - 1.5 * more.ln())
}

fn number(of: &Object, key: &str) -> Result<f64> {
    of.get(key).and_then(value::number).ok_or_else(type_error)
}

/// The most fitting, best loved and lightest first. `found`: per wanted name its words and the rows the index found for them.
pub fn best(found: Vec<(Vec<String>, Vec<Object>)>, n: usize) -> Result<Vec<Object>> {
    let mut best: Vec<(f64, Object)> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (want, rows) in found {
        for row in rows {
            let has = words_of(row.get("name").and_then(Value::as_str).ok_or_else(type_error)?);
            let named = want.iter().filter(|word| has.contains(word)).count() as f64 / want.len() as f64;
            if named < 0.5 || row.get("page").and_then(Value::as_str) == Some(UNTRUE) {
                continue;
            }
            let likes = number(&row, "likes")? + 1.0;
            if likes <= 0.0 {
                return Err(Raised::Python("ValueError"));
            }
            let score = 6.0 * named + 4.0 * named * want.len() as f64 / has.len().max(want.len()) as f64 + 1.1 * likes.ln()
                - number(&row, "bytes")? / 15e6;
            let id = value::repr(row.get("id").unwrap_or(&Value::Null));
            match seen.get(&id).and_then(|at| best.get_mut(*at)) {
                Some(kept) if score > kept.0 => *kept = (score, row),
                Some(_) => {}
                None if score > -99.0 => {
                    seen.insert(id, best.len());
                    best.push((score, row));
                }
                None => {}
            }
        }
    }
    best.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(best.into_iter().take(n).map(|(_, row)| row).collect())
}

/// The URL of the model's place in the FTS index: each word quoted, all of them wanted.
pub fn match_words(want: &[String]) -> String {
    want.iter().map(|word| format!("\"{word}\"")).collect::<Vec<_>>().join(" ")
}

/// The rows of Python's `csv.reader`: quoted fields may hold commas and line ends; a blank line is an empty row.
pub fn csv(words: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field) = (Vec::new(), Vec::new(), String::new());
    let (mut quoted, mut started) = (false, false);
    let mut letters = words.chars().peekable();
    while let Some(c) = letters.next() {
        if quoted {
            if c != '"' {
                field.push(c);
            } else if letters.peek() == Some(&'"') {
                field.push('"');
                letters.next();
            } else {
                quoted = false;
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => (quoted, started) = (true, true),
            ',' => {
                row.push(std::mem::take(&mut field));
                started = true;
            }
            '\r' | '\n' => {
                if c == '\r' && letters.peek() == Some(&'\n') {
                    letters.next();
                }
                if started {
                    row.push(std::mem::take(&mut field));
                }
                rows.push(std::mem::take(&mut row));
                started = false;
            }
            _ => {
                field.push(c);
                started = true;
            }
        }
    }
    if started {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn row(fields: [Value; COLUMNS]) -> Row {
    fields
}

fn entries(of: &Value) -> Result<&Object> {
    of.as_object().ok_or(Raised::Python("AttributeError"))
}

fn joined(names: impl IntoIterator<Item = Value>) -> Result<String> {
    Ok(names.into_iter().map(|name| need_str(&name).map(str::to_owned)).collect::<Result<Vec<_>>>()?.join(" "))
}

fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or_default();
    name.rsplit_once('.').map_or(name, |(stem, _)| if stem.is_empty() { name } else { stem })
}

/// `Path(path).parent.as_posix()`.
fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or(".", |(folder, _)| folder)
}

/// NASA's repository: its `.glb` files, with the picture beside them.
pub fn nasa(tree: &Value) -> Result<Vec<Row>> {
    let tree = iterate(item(tree, "tree")?)?;
    let mut shots: HashMap<String, String> = HashMap::new();
    let mut exact: HashMap<String, String> = HashMap::new();
    for entry in &tree {
        let path = need_str(item(entry, "path")?)?;
        let lower = text::lower(path);
        if lower.ends_with(".png") || lower.ends_with(".jpg") {
            shots.insert(parent(path).to_owned(), path.to_owned());
            exact.insert(path.rsplit_once('.').map_or(path, |(stem, _)| stem).to_owned(), path.to_owned());
        }
    }
    let mut out = Vec::new();
    for entry in &tree {
        let path = need_str(item(entry, "path")?)?;
        if !text::lower(path).ends_with(".glb") {
            continue;
        }
        let size = item(entry, "size")?;
        if value::number(size).ok_or_else(type_error)? >= HEAVIEST as f64 {
            continue;
        }
        let shot = path.get(..path.len().saturating_sub(4)).and_then(|p| exact.get(p)).or_else(|| shots.get(parent(path)));
        let folder = parent(path);
        let thumb = shot.map_or_else(String::new, |shot| format!("{NASA}{shot}"));
        out.push(row([
            json!("NASA"),
            json!(file_stem(path)),
            json!("nasa space spacecraft"),
            json!(if folder == "." { "" } else { folder.rsplit('/').next().unwrap_or_default() }),
            json!(format!("{NASA}{path}")),
            json!("https://github.com/nasa/NASA-3D-Resources"),
            json!(thumb),
            json!("NASA"),
            json!("NASA media guidelines"),
            size.clone(),
            json!(0),
            json!(60),
        ]));
    }
    Ok(out)
}

/// The preview pictures of the Smithsonian's models, by their model.
pub fn smithsonian_shots(rows: &[Value]) -> Result<HashMap<String, Value>> {
    let mut shots = HashMap::new();
    for one in rows {
        let content = item(one, "content")?;
        if entries(content)?.get("quality").and_then(Value::as_str) == Some("Low") {
            shots.insert(value::repr(item(content, "model_url")?), item(content, "uri")?.clone());
        }
    }
    Ok(shots)
}

/// The one file of each model that holds the whole thing.
pub fn smithsonian(rows: &[Value], shots: &HashMap<String, Value>) -> Result<Vec<Row>> {
    let mut done = std::collections::HashSet::new();
    let mut out = Vec::new();
    for one in rows {
        let content = item(one, "content")?;
        if entries(content)?.get("usage").and_then(Value::as_str) != Some("App3D") {
            continue;
        }
        let model = item(content, "model_url")?;
        if !done.insert(value::repr(model)) {
            continue;
        }
        let file = need_str(item(content, "uri")?)?;
        let file = file.rsplit('/').next().unwrap_or_default();
        out.push(row([
            json!("Smithsonian"),
            item(one, "title")?.clone(),
            json!("smithsonian museum"),
            json!(""),
            json!(format!("{SMITHSONIAN}content/document/{}/{file}", need_str(model)?)),
            json!("https://3d.si.edu/"),
            shots.get(&value::repr(model)).cloned().unwrap_or_else(|| json!("")),
            json!("Smithsonian Institution"),
            json!("Smithsonian Open Access"),
            json!(4_000_000),
            json!(100_000),
            json!(40),
        ]));
    }
    Ok(out)
}

pub fn polyhaven(assets: &Value) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for (key, asset) in entries(assets)? {
        let tags = iterate(item(asset, "tags")?)?.into_iter().chain(iterate(item(asset, "categories")?)?);
        let authors = iterate(item(asset, "authors")?)?;
        let faces = get_or_empty(asset, "polycount")?.cloned().unwrap_or_else(|| json!(0));
        out.push(row([
            json!("Poly Haven"),
            item(asset, "name")?.clone(),
            json!(joined(tags)?),
            get_or_empty(asset, "description")?.cloned().unwrap_or_else(|| json!("")),
            json!(format!("polyhaven:{key}")),
            json!(format!("https://polyhaven.com/a/{key}")),
            json!(format!("https://cdn.polyhaven.com/asset_img/thumbs/{key}.png?width=480&height=480")),
            json!(authors.iter().map(|a| need_str(a).map(str::to_owned)).collect::<Result<Vec<_>>>()?.join(", ")),
            json!("CC 0"),
            json!(6_000_000),
            faces,
            json!(60),
        ]));
    }
    Ok(out)
}

/// One of Khronos' sample models with what its `metadata.json` says; `None` when it has no binary file.
pub fn khronos(model: &Value, about: &Value) -> Result<Option<Row>> {
    let glb = get(item(model, "variants")?, "glTF-Binary")?.filter(|glb| value::truthy(glb));
    let Some(glb) = glb else { return Ok(None) };
    let name = value::str(item(model, "name")?);
    let legal = item(about, "legal")?.as_array().and_then(|legal| legal.first()).ok_or(Raised::Python("IndexError"))?;
    Ok(Some(row([
        json!("Khronos"),
        item(model, "label")?.clone(),
        json!(joined(iterate(item(model, "tags")?)?)?),
        get_or_empty(about, "summary")?.cloned().unwrap_or_else(|| json!("")),
        json!(format!("{KHRONOS}{name}/glTF-Binary/{}", value::str(glb))),
        json!("https://github.com/KhronosGroup/glTF-Sample-Assets"),
        json!(format!("{KHRONOS}{name}/{}", value::str(item(model, "screenshot")?))),
        item(legal, "artist")?.clone(),
        item(legal, "license")?.clone(),
        json!(6_000_000),
        json!(0),
        json!(20),
    ])))
}

/// The names of the Pokémon by number, in English ("9") and Korean ("3"), from PokeAPI's table.
pub fn pokemon_names(table: &str) -> Result<HashMap<String, HashMap<String, String>>> {
    let mut rows = csv(table).into_iter().filter(|row| !row.is_empty());
    let header = rows.next().unwrap_or_default();
    let column = |name: &str| header.iter().position(|h| h == name).ok_or(Raised::Python("KeyError"));
    let mut names: HashMap<String, HashMap<String, String>> = HashMap::new();
    for row in rows {
        let get = |at: usize| row.get(at).cloned().unwrap_or_default();
        let lang = get(column("local_language_id")?);
        if lang == "3" || lang == "9" {
            names.entry(get(column("pokemon_species_id")?)).or_default().insert(lang, get(column("name")?));
        }
    }
    Ok(names)
}

pub fn artwork(number: &str) -> String {
    format!("https://raw.githubusercontent.com/PokeAPI/sprites/master/sprites/pokemon/other/official-artwork/{number}.png")
}

/// Every Pokémon whose optimised model the repository holds.
pub fn pokemon(tree: &Value, names: &HashMap<String, HashMap<String, String>>) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for entry in iterate(item(tree, "tree")?)? {
        let path = need_str(item(&entry, "path")?)?;
        let Some(found) = re!(r"models/opt/regular/(\d+)\.glb").fullmatch(path)? else { continue };
        let number = found.group(1).unwrap_or_default();
        let Some(called) = names.get(number) else { continue };
        let english = called.get("9").ok_or(Raised::Python("KeyError"))?;
        let korean = called.get("3").map(String::as_str).unwrap_or_default();
        out.push(row([
            json!("Pokémon 3D API"),
            json!(english),
            json!(format!("pokemon 포켓몬 {korean}")),
            json!(format!("number {number}")),
            json!(format!("{POKEMON}{path}")),
            json!("https://github.com/Pokemon-3D-api/assets"),
            json!(artwork(number)),
            json!("Pokémon 3D API"),
            json!("CC BY, © Pokémon"),
            item(&entry, "size")?.clone(),
            json!(0),
            json!(500),
        ]));
    }
    Ok(out)
}

/// A model of Objaverse as one of its metadata shards says it: its uid and the row, still without the file's place.
pub fn shard(entries_of: &Value) -> Result<Vec<(String, Row)>> {
    let mut out = Vec::new();
    for (uid, model) in entries(entries_of)? {
        let glb = match get_or_empty(model, "archives")? {
            Some(archives) => get_or_empty(archives, "glb")?.cloned(),
            None => None,
        }
        .unwrap_or_else(|| json!({}));
        let count = |key: &str| -> Result<f64> { get_or_empty(&glb, key)?.map_or(Ok(0.0), |v| value::number(v).ok_or_else(type_error)) };
        let size = count("size")?;
        if !(20_000.0 < size && size < HEAVIEST as f64) || count("faceCount")? < 100.0 || get_or_empty(model, "isAgeRestricted")?.is_some()
        {
            continue;
        }
        let shots = iterate(item(item(model, "thumbnails")?, "images")?)?;
        let width = |shot: &Value| item(shot, "width").and_then(|w| value::number(w).ok_or_else(type_error));
        let mut keyed = shots.iter().map(|shot| Ok(((width(shot)? - 480.0).abs(), shot))).collect::<Result<Vec<_>>>()?;
        keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
        let thumb = match keyed.first() {
            Some((_, shot)) => item(shot, "url")?.clone(),
            None => json!(""),
        };
        let mut names = Vec::new();
        for key in ["tags", "categories"] {
            for one in iterate(item(model, key)?)? {
                names.push(item(&one, "name")?.clone());
            }
        }
        let words: String = joined(names)?.chars().take(300).collect();
        let about: String = match get_or_empty(model, "description")? {
            Some(about) => need_str(about)?.chars().take(240).collect(),
            None => String::new(),
        };
        let page = item(model, "viewerUrl")?.clone();
        let by = item(item(model, "user")?, "displayName")?.clone();
        let license = get_or_empty(model, "license")?.cloned().unwrap_or_else(|| json!(""));
        let (size, faces) = (item(&glb, "size")?.clone(), item(&glb, "faceCount")?.clone());
        let likes = item(model, "likeCount")?;
        let likes = if get_or_empty(model, "staffpickedAt")?.is_some() {
            let likes = likes.as_i64().ok_or_else(type_error)?;
            num::int_value(i128::from(likes).saturating_mul(3))
        } else {
            likes.clone()
        };
        let name = item(model, "name")?.clone();
        out.push((
            uid.clone(),
            row([json!("Sketchfab"), name, json!(words), json!(about), json!(""), page, thumb, by, license, size, faces, likes]),
        ));
    }
    Ok(out)
}

/// `{uid: class}` of the LVIS annotations.
pub fn kinds(annotations: &Value) -> Result<HashMap<String, String>> {
    let mut kinds = HashMap::new();
    for (class, uids) in entries(annotations)? {
        for uid in iterate(uids)? {
            kinds.insert(value::str(&uid), class.clone());
        }
    }
    Ok(kinds)
}

/// A shard's row with the file's place, its class and its caption; `None` when the file is nowhere.
pub fn objaverse(
    (uid, mut row): (String, Row),
    paths: &Value,
    kinds: &HashMap<String, String>,
    captions: &HashMap<String, String>,
) -> Result<Option<Row>> {
    let Some(path) = entries(paths)?.get(&uid) else { return Ok(None) };
    let kind = kinds.get(&uid).map(|kind| kind.replace('_', " ")).unwrap_or_default();
    let [_, _, tags, about, url, _, _, _, license, _, _, _] = &mut row;
    *tags = json!(format!("{kind} {}", value::str(tags)));
    *about = json!(format!("{} {}", captions.get(&uid).map(String::as_str).unwrap_or_default(), value::str(about)));
    *url = json!(format!("{HF}allenai/objaverse/resolve/main/{}", need_str(path)?));
    *license = json!(format!("CC {}", text::upper(need_str(license)?).replace("CC0", "0")));
    Ok(Some(row))
}
