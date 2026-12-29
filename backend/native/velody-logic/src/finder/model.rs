//! What is done to the tree of a `.glb` model: `lighten` before gltfpack, and `turned` after the eyes have chosen its front.

use super::{Object, contains, item, iterate, key_error, need_str, type_error};
use crate::py::raised::{Raised, Result, re};
use crate::py::{num, value};
use serde_json::{Value, json};

fn attribute_error() -> Raised {
    Raised::Python("AttributeError")
}

fn dict(of: &Value) -> Result<&Object> {
    of.as_object().ok_or_else(attribute_error)
}

fn dict_mut(of: &mut Value) -> Result<&mut Object> {
    of.as_object_mut().ok_or_else(attribute_error)
}

/// Where `of[index]` stands in a list, counted from the end for a negative number.
fn place(items: &[Value], index: &Value) -> Result<usize> {
    let at = match index {
        Value::Bool(on) => i64::from(*on),
        Value::Number(n) => n.as_i64().ok_or_else(type_error)?,
        Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_) => return Err(type_error()),
    };
    let length = i64::try_from(items.len()).unwrap_or(i64::MAX);
    let at = if at < 0 { at.saturating_add(length) } else { at };
    usize::try_from(at).ok().filter(|at| *at < items.len()).ok_or(Raised::Python("IndexError"))
}

/// `of[index]`.
fn at<'v>(of: &'v Value, index: &Value) -> Result<&'v Value> {
    match of {
        Value::Array(items) => place(items, index).and_then(|at| items.get(at).ok_or_else(key_error)),
        Value::Object(map) => index.as_str().and_then(|key| map.get(key)).ok_or_else(key_error),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Err(type_error()),
    }
}

fn at_mut<'v>(of: &'v mut Value, index: &Value) -> Result<&'v mut Value> {
    match of {
        Value::Array(items) => {
            let at = place(items, index)?;
            items.get_mut(at).ok_or_else(key_error)
        }
        Value::Object(map) => index.as_str().and_then(|key| map.get_mut(key)).ok_or_else(key_error),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Err(type_error()),
    }
}

/// `tree.get(key, [])`, as a list to walk.
fn walked(tree: &Value, key: &str) -> Result<Vec<Value>> {
    dict(tree)?.get(key).map_or_else(|| Ok(Vec::new()), iterate)
}

fn primitives(mesh: &Value) -> Result<Vec<Value>> {
    iterate(item(mesh, "primitives")?)
}

/// Whether the model's geometry is packed with Draco, which gltfpack cannot read.
pub fn packed_with_draco(tree: &Value) -> Result<bool> {
    dict(tree)?.get("extensionsUsed").map_or(Ok(false), |used| contains(used, "KHR_draco_mesh_compression"))
}

/// What `lighten` learns of a tree it has made ready.
pub struct Sound {
    pub textures: usize,
    pub faces: f64,
}

/// One animation, surfaces that viewers still read; `None` for a model that is bare clay.
pub fn tidy(tree: &mut Value) -> Result<Option<Sound>> {
    let textures = match dict(tree)?.get("images") {
        None => 0,
        Some(Value::Array(items)) => items.len(),
        Some(Value::Object(map)) => map.len(),
        Some(Value::String(words)) => words.chars().count(),
        Some(_) => return Err(type_error()),
    };
    let index = dict(tree)?.get("accessors").cloned().unwrap_or_else(|| json!([]));
    let mut faces = 0.0;
    for mesh in walked(tree, "meshes")? {
        for one in primitives(&mesh)? {
            if contains(&one, "indices")? {
                let count = item(at(&index, item(&one, "indices")?)?, "count")?;
                faces += (value::number(count).ok_or_else(type_error)? / 3.0).floor();
            }
        }
    }
    animation(tree)?;
    surfaces(tree)?;
    let materials = walked(tree, "materials")?;
    let mut tones = Vec::with_capacity(materials.len());
    for material in &materials {
        let tone = match dict(material)?.get("pbrMetallicRoughness").filter(|pbr| value::truthy(pbr)) {
            Some(pbr) => dict(pbr)?.get("baseColorFactor").cloned(),
            None => None,
        };
        tones.push(tone.unwrap_or_else(|| json!([1, 1, 1])));
    }
    let painted = textures > 0 || {
        let mut colored = false;
        'all: for mesh in iterate(item(tree, "meshes")?)? {
            for one in primitives(&mesh)? {
                if contains(item(&one, "attributes")?, "COLOR_0")? {
                    colored = true;
                    break 'all;
                }
            }
        }
        colored
    };
    if !painted && tones.len() < 3 {
        let mut gray = true;
        for tone in &tones {
            if spread(tone)? >= 0.08 {
                gray = false;
                break;
            }
        }
        if gray {
            return Ok(None);
        }
    }
    Ok(Some(Sound { textures, faces }))
}

/// `max(t[:3]) - min(t[:3])`.
fn spread(tone: &Value) -> Result<f64> {
    let channels = tone.as_array().ok_or_else(type_error)?;
    let numbers = channels.iter().take(3).map(|one| value::number(one).ok_or_else(type_error)).collect::<Result<Vec<_>>>()?;
    let first = *numbers.first().ok_or(Raised::Python("ValueError"))?;
    let (low, high) =
        numbers.iter().fold((first, first), |(low, high), &one| (if one < low { one } else { low }, if one > high { one } else { high }));
    Ok(high - low)
}

/// The calm movement, else the first; only one.
fn animation(tree: &mut Value) -> Result<()> {
    let Some(moves) = dict(tree)?.get("animations").filter(|moves| value::truthy(moves)) else { return Ok(()) };
    let mut calm = Vec::new();
    for one in iterate(moves)? {
        let name = dict(&one)?.get("name").map_or(Ok(""), need_str)?;
        if re!(r"(?i)idle|stand|breath|fly|swim|hover").search(name)?.is_some() {
            calm.push(one);
        }
    }
    let chosen = match (calm.into_iter().next(), moves) {
        (Some(one), _) => json!([one]),
        (None, Value::Array(items)) => Value::Array(items.iter().take(1).cloned().collect()),
        (None, Value::String(words)) => Value::String(words.chars().take(1).collect()),
        (None, _) => return Err(type_error()),
    };
    dict_mut(tree)?.insert("animations".into(), chosen);
    Ok(())
}

/// An old way of describing surfaces that viewers no longer read.
fn surfaces(tree: &mut Value) -> Result<()> {
    const OLD: &str = "KHR_materials_pbrSpecularGlossiness";
    let materials = match dict_mut(tree)?.get_mut("materials") {
        None => return Ok(()),
        Some(Value::Array(materials)) => materials,
        // Nothing to walk, or the walk fails at its first entry.
        Some(other) => return iterate(other)?.first().map_or(Ok(()), |_| Err(attribute_error())),
    };
    for material in materials {
        let material = dict_mut(material)?;
        let Some(extensions) = material.get_mut("extensions").filter(|extensions| value::truthy(extensions)) else { continue };
        let Value::Object(extensions) = extensions else { return Err(type_error()) };
        let Some(old) = extensions.get(OLD).cloned() else { continue };
        extensions.retain(|key, _| key != OLD);
        if !value::truthy(&old) {
            continue;
        }
        let shine = if contains(&old, "specularGlossinessTexture")? {
            json!(0.4)
        } else {
            dict(&old)?.get("glossinessFactor").cloned().unwrap_or_else(|| json!(1))
        };
        let tone = dict(&old)?.get("diffuseFactor").cloned().unwrap_or_else(|| json!([1, 1, 1, 1]));
        let rough = match &shine {
            Value::Bool(on) => num::int_value(1i128.saturating_sub(i128::from(*on))),
            Value::Number(n) if n.is_f64() => json!(1.0 - n.as_f64().unwrap_or_default()),
            Value::Number(n) => num::int_value(1i128.saturating_sub(n.to_string().parse().map_err(|_wrong| type_error())?)),
            Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_) => return Err(type_error()),
        };
        let mut pbr = Object::new();
        pbr.insert("baseColorFactor".into(), tone);
        pbr.insert("metallicFactor".into(), json!(0));
        pbr.insert("roughnessFactor".into(), rough);
        if contains(&old, "diffuseTexture")? {
            pbr.insert("baseColorTexture".into(), item(&old, "diffuseTexture")?.clone());
        }
        material.insert("pbrMetallicRoughness".into(), Value::Object(pbr));
    }
    Ok(())
}

/// The same model, standing as its movement begins, with `side` to the viewer (none: it is its front already).
pub fn turned(tree: &mut Value, side: Option<Value>, pose: &Value, still: bool) -> Result<()> {
    for (node, place_of) in dict(pose)? {
        let node = num::int_of(node).map_err(|_wrong| Raised::Python("ValueError"))?;
        let part = at_mut(item_mut(tree, "nodes")?, &num::int_value(node))?;
        let Value::Object(part) = part else { return Err(type_error()) };
        part.retain(|key, _| key != "matrix");
        for (key, value) in dict(place_of)? {
            part.insert(key.clone(), value.clone());
        }
    }
    if still {
        dict_mut(tree)?.retain(|key, _| key != "animations");
    }
    if let Some(side) = side {
        let which = dict(tree)?.get("scene").cloned().unwrap_or_else(|| json!(0));
        let children = item(at(item(tree, "scenes")?, &which)?, "nodes")?.clone();
        let Value::Array(nodes) = item_mut(tree, "nodes")? else { return Err(attribute_error()) };
        nodes.push(json!({"rotation": side, "children": children}));
        let last = nodes.len().saturating_sub(1);
        let scene = at_mut(item_mut(tree, "scenes")?, &which)?;
        scene.as_object_mut().ok_or_else(type_error)?.insert("nodes".into(), json!([last]));
    }
    Ok(())
}

fn item_mut<'v>(of: &'v mut Value, key: &str) -> Result<&'v mut Value> {
    match of {
        Value::Object(map) => map.get_mut(key).ok_or_else(key_error),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => Err(type_error()),
    }
}
