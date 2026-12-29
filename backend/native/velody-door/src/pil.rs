//! `pil.*` door: JSON cases in, `Picture` work in `velody-pil`, JSON out.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "translates pixel test cases into pure reckoning; no service state, IO or waits"
)]

use crate::args::{Answer, Args, NotAsked};
use serde_json::{Value, json};
use velody_pil::open::Kind;
use velody_pil::{Mode, Picture};

fn b64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk.first().copied().unwrap_or(0), chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 { ALPHABET[((n >> 6) & 0x3f) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[(n & 0x3f) as usize] as char } else { '=' });
    }
    out
}

fn b64_decode(text: &str) -> Result<Vec<u8>, NotAsked> {
    let mut table = [0xffu8; 256];
    for (i, c) in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().enumerate() {
        table[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(text.len().div_ceil(4) * 3);
    let bytes = text.as_bytes();
    for chunk in bytes.chunks(4) {
        let mut n: u32 = 0;
        for (i, &ch) in chunk.iter().enumerate().take(4) {
            let v = table[ch as usize];
            if v == 0xff {
                if ch == b'=' && i >= 2 {
                    break;
                }
                return Err(NotAsked("bad base64".to_owned()));
            }
            n |= (v as u32) << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 && chunk.get(2) != Some(&b'=') {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 && chunk.get(3) != Some(&b'=') {
            out.push(n as u8);
        }
    }
    Ok(out)
}

fn raw(args: &Args, place: usize) -> Result<&Value, NotAsked> {
    args.arg(place, "", None).ok_or_else(|| NotAsked(format!("missing argument {place}")))
}

fn as_picture(value: &Value) -> Result<Picture, NotAsked> {
    let mode_name = value.get("mode").and_then(Value::as_str).ok_or_else(|| NotAsked("picture has no mode".to_owned()))?;
    let mode = Mode::from_name(mode_name).ok_or_else(|| NotAsked(format!("unknown mode {mode_name}")))?;
    let size = value.get("size").and_then(Value::as_array).ok_or_else(|| NotAsked("picture has no size".to_owned()))?;
    let width = size.first().and_then(Value::as_u64).ok_or_else(|| NotAsked("picture width".to_owned()))? as u32;
    let height = size.get(1).and_then(Value::as_u64).ok_or_else(|| NotAsked("picture height".to_owned()))? as u32;
    let data = value.get("data").and_then(Value::as_str).ok_or_else(|| NotAsked("picture has no data".to_owned()))?;
    let data = b64_decode(data)?;
    Picture::new(mode, width, height, data).map_err(|_error| NotAsked("picture data length".to_owned()))
}

fn pic_arg(args: &Args, place: usize) -> Result<Picture, NotAsked> {
    as_picture(raw(args, place)?)
}

fn picture_json(pic: &Picture) -> Value {
    json!({
        "mode": pic.mode.name(),
        "size": [pic.width, pic.height],
        "data": b64_encode(&pic.data),
    })
}

fn text_arg(args: &Args, place: usize) -> Result<String, NotAsked> {
    raw(args, place)?.as_str().map(str::to_owned).ok_or_else(|| NotAsked(format!("argument {place} is not text")))
}

fn int_arg(args: &Args, place: usize) -> Result<i64, NotAsked> {
    raw(args, place)?.as_i64().ok_or_else(|| NotAsked(format!("argument {place} is not an integer")))
}

fn number_arg(args: &Args, place: usize) -> Result<f64, NotAsked> {
    raw(args, place)?.as_f64().ok_or_else(|| NotAsked(format!("argument {place} is not a number")))
}

fn pair_i32(args: &Args, place: usize) -> Result<(i32, i32), NotAsked> {
    let arr = raw(args, place)?.as_array().ok_or_else(|| NotAsked(format!("argument {place} is not a pair")))?;
    let a = arr.first().and_then(Value::as_i64).ok_or_else(|| NotAsked("pair".to_owned()))? as i32;
    let b = arr.get(1).and_then(Value::as_i64).ok_or_else(|| NotAsked("pair".to_owned()))? as i32;
    Ok((a, b))
}

fn pair_u32(args: &Args, place: usize) -> Result<(u32, u32), NotAsked> {
    let arr = raw(args, place)?.as_array().ok_or_else(|| NotAsked(format!("argument {place} is not a pair")))?;
    let a = arr.first().and_then(Value::as_u64).ok_or_else(|| NotAsked("pair".to_owned()))? as u32;
    let b = arr.get(1).and_then(Value::as_u64).ok_or_else(|| NotAsked("pair".to_owned()))? as u32;
    Ok((a, b))
}

fn box_f32(args: &Args, place: usize) -> Result<Option<(f32, f32, f32, f32)>, NotAsked> {
    let v = raw(args, place)?;
    if v.is_null() {
        return Ok(None);
    }
    let arr = v.as_array().ok_or_else(|| NotAsked("box is not a list".to_owned()))?;
    let get = |i: usize| arr.get(i).and_then(Value::as_f64).ok_or_else(|| NotAsked("box".to_owned()));
    Ok(Some((get(0)? as f32, get(1)? as f32, get(2)? as f32, get(3)? as f32)))
}

fn opt_gap(args: &Args, place: usize) -> Result<Option<f64>, NotAsked> {
    match raw(args, place) {
        Ok(v) if !v.is_null() => v.as_f64().map(Some).ok_or_else(|| NotAsked("gap".to_owned())),
        Ok(_) => Ok(None),
        Err(_) => Ok(None),
    }
}

/// The pictures of the old door: opened in their own mode.
fn plain(data: &[u8]) -> Result<Picture, velody_pil::PilError> {
    let source = velody_pil::open::open(data)?;
    match source.kind {
        Kind::L => Picture::new(Mode::L, source.width, source.height, source.data),
        Kind::Rgb => source.into_rgb(),
        Kind::Rgba => source.into_rgba(),
        Kind::Bit | Kind::La | Kind::P | Kind::Cmyk | Kind::I16 => Err(velody_pil::PilError::BadMode),
    }
}

fn got_pic(value: Result<Picture, velody_pil::PilError>) -> Answer {
    match value {
        Ok(p) => Answer::Got(picture_json(&p)),
        Err(_) => Answer::Raises("ValueError"),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Answer {
    match name {
        "resize" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("resize picture".to_owned()) };
            let Ok(size) = pair_u32(args, 1) else { return Answer::NotAsked("resize size".to_owned()) };
            let Ok(filter) = text_arg(args, 2) else { return Answer::NotAsked("resize filter".to_owned()) };
            let Ok(box_) = box_f32(args, 3) else { return Answer::NotAsked("resize box".to_owned()) };
            got_pic(velody_pil::resize(&pic, size, &filter, box_, None))
        }
        "thumbnail" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("thumbnail picture".to_owned()) };
            let Ok(size) = pair_u32(args, 1) else { return Answer::NotAsked("thumbnail size".to_owned()) };
            let Ok(filter) = text_arg(args, 2) else { return Answer::NotAsked("thumbnail filter".to_owned()) };
            let Ok(gap) = opt_gap(args, 3) else { return Answer::NotAsked("thumbnail gap".to_owned()) };
            got_pic(velody_pil::thumbnail(&pic, (size.0 as f64, size.1 as f64), &filter, gap))
        }
        "resize_gap" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("resize_gap picture".to_owned()) };
            let Ok(size) = pair_u32(args, 1) else { return Answer::NotAsked("resize_gap size".to_owned()) };
            let Ok(filter) = text_arg(args, 2) else { return Answer::NotAsked("resize_gap filter".to_owned()) };
            let Ok(gap) = opt_gap(args, 3) else { return Answer::NotAsked("resize_gap gap".to_owned()) };
            got_pic(velody_pil::resize(&pic, size, &filter, None, Some(gap.unwrap_or(2.0))))
        }
        "convert" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("convert picture".to_owned()) };
            let Ok(target) = text_arg(args, 1) else { return Answer::NotAsked("convert target".to_owned()) };
            let Some(mode) = Mode::from_name(&target) else { return Answer::NotAsked("convert mode".to_owned()) };
            got_pic(velody_pil::convert::convert(&pic, mode))
        }
        "crop" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("crop picture".to_owned()) };
            let Ok(arr) = raw(args, 1).and_then(|v| v.as_array().ok_or_else(|| NotAsked("crop box".to_owned()))) else {
                return Answer::NotAsked("crop box".to_owned());
            };
            let get = |i: usize| arr.get(i).and_then(Value::as_i64).map(|n| n as i32);
            let (Some(a), Some(b), Some(c), Some(d)) = (get(0), get(1), get(2), get(3)) else {
                return Answer::NotAsked("crop box".to_owned());
            };
            got_pic(velody_pil::geometry::crop(&pic, (a, b, c, d)))
        }
        "paste" => {
            let Ok(dest) = pic_arg(args, 0) else { return Answer::NotAsked("paste dest".to_owned()) };
            let Ok(src) = pic_arg(args, 1) else { return Answer::NotAsked("paste source".to_owned()) };
            let Ok(at) = pair_i32(args, 2) else { return Answer::NotAsked("paste at".to_owned()) };
            let Ok(src) = velody_pil::convert::convert(&src, dest.mode) else { return Answer::Raises("ValueError") };
            let mask = match raw(args, 3) {
                Ok(v) if v.is_null() => None,
                Ok(v) => match as_picture(v) {
                    Ok(m) => Some(m),
                    Err(_) => return Answer::NotAsked("paste mask".to_owned()),
                },
                Err(_) => None,
            };
            got_pic(velody_pil::paste::paste(&dest, &src, at, mask.as_ref()))
        }
        "alpha_composite" => {
            let Ok(a) = pic_arg(args, 0) else { return Answer::NotAsked("alpha_composite first".to_owned()) };
            let Ok(b) = pic_arg(args, 1) else { return Answer::NotAsked("alpha_composite second".to_owned()) };
            got_pic(velody_pil::paste::alpha_composite(&a, &b))
        }
        "difference" => {
            let Ok(a) = pic_arg(args, 0) else { return Answer::NotAsked("difference first".to_owned()) };
            let Ok(b) = pic_arg(args, 1) else { return Answer::NotAsked("difference second".to_owned()) };
            got_pic(velody_pil::paste::difference(&a, &b))
        }
        "rotate" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("rotate picture".to_owned()) };
            let Ok(angle) = int_arg(args, 1) else { return Answer::NotAsked("rotate angle".to_owned()) };
            got_pic(velody_pil::rotate(&pic, angle as i32))
        }
        "transpose" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("transpose picture".to_owned()) };
            let Ok(op_name) = text_arg(args, 1) else { return Answer::NotAsked("transpose op".to_owned()) };
            let Some(op) = velody_pil::geometry::TransposeOp::from_name(&op_name) else {
                return Answer::NotAsked("transpose op".to_owned());
            };
            got_pic(velody_pil::geometry::transpose(&pic, op))
        }
        "blur" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("blur picture".to_owned()) };
            let Ok(radius) = number_arg(args, 1) else { return Answer::NotAsked("blur radius".to_owned()) };
            got_pic(velody_pil::filter::gaussian_blur(&pic, radius as f32))
        }
        "max_filter" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("max_filter picture".to_owned()) };
            let Ok(size) = int_arg(args, 1) else { return Answer::NotAsked("max_filter size".to_owned()) };
            got_pic(velody_pil::filter::max_filter(&pic, size as usize))
        }
        "channel" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("channel picture".to_owned()) };
            let Ok(n) = int_arg(args, 1) else { return Answer::NotAsked("channel index".to_owned()) };
            got_pic(velody_pil::convert::band(&pic, n as usize))
        }
        "bbox" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("bbox picture".to_owned()) };
            match velody_pil::stats::bbox(&pic) {
                Some(b) => Answer::Got(json!(b)),
                None => Answer::Got(Value::Null),
            }
        }
        "histogram" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("histogram picture".to_owned()) };
            Answer::Got(json!(velody_pil::stats::histogram(&pic)))
        }
        "extrema" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("extrema picture".to_owned()) };
            let pairs = velody_pil::stats::extrema(&pic);
            if pairs.len() == 1
                && let Some(&(min, max)) = pairs.first()
            {
                return Answer::Got(json!([min, max]));
            }
            Answer::Got(json!(pairs))
        }
        "threshold" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("threshold picture".to_owned()) };
            let Ok(n) = int_arg(args, 1) else { return Answer::NotAsked("threshold value".to_owned()) };
            got_pic(velody_pil::stats::threshold(&pic, n as u8))
        }
        "contain" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("contain picture".to_owned()) };
            let Ok(size) = pair_i32(args, 1) else { return Answer::NotAsked("contain size".to_owned()) };
            got_pic(velody_pil::contain(&pic, size))
        }
        "mean" => {
            let Ok(pic) = pic_arg(args, 0) else { return Answer::NotAsked("mean picture".to_owned()) };
            Answer::Got(json!(velody_pil::stats::mean(&pic)))
        }
        "open_png" => {
            let Ok(text) = text_arg(args, 0) else { return Answer::NotAsked("open_png data".to_owned()) };
            let Ok(data) = b64_decode(&text) else { return Answer::NotAsked("open_png data".to_owned()) };
            got_pic(plain(&data))
        }
        "open_jpeg" => {
            let Ok(text) = text_arg(args, 0) else { return Answer::NotAsked("open_jpeg data".to_owned()) };
            let Ok(data) = b64_decode(&text) else { return Answer::NotAsked("open_jpeg data".to_owned()) };
            got_pic(plain(&data))
        }
        "open_webp" => {
            let Ok(text) = text_arg(args, 0) else { return Answer::NotAsked("open_webp data".to_owned()) };
            let Ok(data) = b64_decode(&text) else { return Answer::NotAsked("open_webp data".to_owned()) };
            got_pic(plain(&data))
        }
        _ => Answer::NotAsked(format!("unknown pil call {name}")),
    }
}
