//! `depth.py`: a JSON pair of paths in, an empty line or one short error out. The same CPU session serves every picture.

pub(crate) mod processor;
mod requests;
mod torch;

use crate::asked::say;
use crate::onnx::{Net, Runtime};
use serde_json::Value;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use velody_logic::py::{json, text};
use velody_logic::sys;
use velody_pil::{Mode, Picture, PilError, encode, filter, open, resize};

const IDLE: Duration = Duration::from_secs(300);
const THREADS: usize = 8;
/// The longer side of what the model takes, before it is fitted to the picture.
const SIDE: f64 = 392.0;
const MODEL: &str = ".local/share/velody/depth/depth-anything-v2-small.onnx";

/// The nearest point is white. NumPy truncates to bytes before Pillow resizes the map.
fn grey(near: &[f32], width: u32, height: u32) -> Result<Picture, String> {
    if near.len() != (width as usize).saturating_mul(height as usize) {
        return Err(format!("expected a {width} by {height} depth map, got {} samples", near.len()));
    }
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for &value in near {
        if !value.is_finite() {
            return Err("non-finite depth prediction".to_owned());
        }
        low = low.min(value);
        high = high.max(value);
    }
    let range = high - low;
    if !range.is_finite() {
        return Err("invalid depth range".to_owned());
    }
    let divisor = range.max(1e-6);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "astype(uint8) of finite depths scaled to 0..255")]
    let data = near.iter().map(|&value| ((value - low) / divisor * 255.0) as u8).collect();
    Picture::new(Mode::L, width, height, data).map_err(|why| why.to_string())
}

fn map(near: &Picture, size: (u32, u32)) -> Result<Vec<u8>, PilError> {
    let half = resize(near, size, "BICUBIC", None, None)?;
    let wider = filter::max_filter(&half, 5)?;
    encode::encode_webp_lossless(&filter::gaussian_blur(&wider, 2.0)?)
}

/// `repr(OSError)` does not include the file name.
fn file_error(why: io::Error) -> String {
    let kind = [
        (io::ErrorKind::NotFound, "FileNotFoundError"),
        (io::ErrorKind::IsADirectory, "IsADirectoryError"),
        (io::ErrorKind::NotADirectory, "NotADirectoryError"),
        (io::ErrorKind::PermissionDenied, "PermissionError"),
    ]
    .into_iter()
    .find_map(|(kind, name)| (why.kind() == kind).then_some(name))
    .unwrap_or("OSError");
    let said = why.to_string();
    let Some(number) = why.raw_os_error() else { return format!("{kind}({})", text::repr_str(&said)) };
    let said = said.strip_suffix(&format!(" (os error {number})")).unwrap_or(&said);
    format!("{kind}({number}, {})", text::repr_str(said))
}

fn save(target: &Path, part: &Path, bytes: &[u8]) -> Result<(), String> {
    // Pillow does not make missing folders. Replace a stale part without following any link it may be.
    if let Some(parent) = target.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        // Look through the directory: a regular file here means ENOTDIR, not mkdir's EEXIST.
        fs::metadata(parent.join(".")).map_err(file_error)?;
    }
    // A map that a power loss takes is drawn again.
    sys::replace_file_by(part, target, 0o644, bytes).map_err(file_error)
}

struct Input {
    rgb: Picture,
    size: (u32, u32),
    half: (u32, u32),
    part: PathBuf,
}

fn prepare(picture: &Path, target: &Path) -> Result<Input, String> {
    let source = picture.canonicalize().map_err(file_error)?;
    // Refuse aliases before opening anything, even if the input isn't a regular image file.
    let part = target.with_extension("part");
    let named = target.file_name().is_some();
    if named && (target == part || [target, &part].into_iter().any(|file| file.canonicalize().is_ok_and(|path| path == source))) {
        return Err("ValueError('expected distinct picture, map and part paths')".to_owned());
    }
    let rgb = open::open(&fs::read(picture).map_err(file_error)?).and_then(open::Source::into_rgb).map_err(|why| {
        if why == PilError::Decode {
            let message = format!("cannot identify image file {}", text::repr_str(&picture.to_string_lossy()));
            format!("UnidentifiedImageError({})", text::repr_str(&message))
        } else {
            format!("OSError({})", text::repr_str(&why.to_string()))
        }
    })?;
    // A very thin picture can round to zero patches before Pillow ever sees the half-size map.
    let size = processor::size(rgb.width, rgb.height, SIDE)?;
    let half = (rgb.width >> 1, rgb.height >> 1);
    if half.0 == 0 || half.1 == 0 {
        return Err("ValueError('height and width must be > 0')".to_owned());
    }
    if half.0 > 16383 || half.1 > 16383 {
        return Err("ValueError('map too large for WebP')".to_owned());
    }
    if !named {
        let path = if target.as_os_str().is_empty() { Path::new(".") } else { target };
        let error = format!("PosixPath({}) has an empty name", text::repr_str(&path.to_string_lossy()));
        return Err(format!("ValueError({})", text::repr_str(&error)));
    }
    Ok(Input { rgb, size, half, part })
}

enum Predictor {
    Onnx(Box<Net>),
    Torch(torch::Graph),
}

impl Predictor {
    fn load() -> Result<Self, String> {
        if let Some(dir) = std::env::var_os("VELODY_DEPTH_TORCH_DIR") {
            return torch::Graph::load(Path::new(&dir)).map(Self::Torch);
        }
        let path = std::env::var_os("VELODY_DEPTH_MODEL").map_or_else(|| sys::home_dir().join(MODEL), PathBuf::from);
        let runtime = Runtime::load()?;
        Ok(Self::Onnx(Box::new(runtime.net(&path, THREADS, true)?)))
    }

    fn run(&mut self, width: u32, height: u32, data: &mut [f32]) -> Result<Vec<f32>, String> {
        match self {
            Self::Onnx(net) => {
                let [near] = net.run(&[1, 3, height as usize, width as usize], data, [0])?;
                Ok(near)
            }
            Self::Torch(graph) => graph.run(width, height, data),
        }
    }
}

fn measure(net: &mut Predictor, picture: &Path, target: &Path) -> Result<(), String> {
    let Input { rgb, size: (width, height), half, part } = prepare(picture, target)?;
    let mut data = processor::pixel_values(rgb, width, height).map_err(|why| why.to_string())?;
    let near = net.run(width, height, &mut data)?;
    let image = grey(&near, width, height)?;
    save(target, &part, &map(&image, half).map_err(|why| why.to_string())?)
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// `json.loads(bytes)` decodes the entire row before parsing JSON. The reply uses `repr`, not `str`.
fn decode_error(row: &[u8], why: std::str::Utf8Error) -> String {
    let start = why.valid_up_to();
    let end = why.error_len().map_or(row.len(), |length| start.saturating_add(length));
    let reason = match (why.error_len(), row.get(start)) {
        (None, _) => "unexpected end of data",
        (Some(_), Some(0xc2..=0xf4)) => "invalid continuation byte",
        (Some(_), _) => "invalid start byte",
    };
    let quote = if row.contains(&b'\'') && !row.contains(&b'"') { '"' } else { '\'' };
    let mut bytes = String::new();
    for &byte in row {
        if matches!(byte, b'\'' | b'"') && char::from(byte) != quote {
            bytes.push(char::from(byte));
        } else {
            bytes.extend(byte.escape_ascii().map(char::from));
        }
    }
    format!("UnicodeDecodeError('utf-8', b{quote}{bytes}{quote}, {start}, {end}, '{reason}')")
}

/// `measure(*json.loads(line))`. Only a pair of strings may name files, never the keys of an object.
fn request(row: &[u8]) -> Result<[String; 2], String> {
    let row = row.strip_prefix(b"\xef\xbb\xbf").unwrap_or(row);
    let line = std::str::from_utf8(row).map_err(|why| decode_error(row, why))?;
    let value = serde_json::from_str(line).map_err(|why| {
        // Python also reads NaN and infinities. Only borrow diagnostics from its more permissive
        // parser: its lossy conversion of lone surrogates must never choose a file name.
        if let Some(read) = json::parse(line)
            && let Err(error) = arguments(read.serde())
        {
            return error;
        }
        let error = json::loads_error(line).unwrap_or_else(|| why.to_string());
        format!("JSONDecodeError({})", text::repr_str(&error))
    })?;
    arguments(value)
}

fn arguments(value: Value) -> Result<[String; 2], String> {
    let count = match &value {
        Value::Array(args) => args.len(),
        Value::Object(fields) => fields.len(),
        Value::String(s) => s.chars().count(),
        Value::Bool(_) | Value::Null | Value::Number(_) => {
            return Err(format!(
                "TypeError('__main__.main.<locals>.measure() argument after * must be an iterable, not {}')",
                type_name(&value)
            ));
        }
    };
    let name = "main.<locals>.measure()";
    match count {
        0 => return Err(format!(r#"TypeError("{name} missing 2 required positional arguments: 'picture' and 'target'")"#)),
        1 => return Err(format!(r#"TypeError("{name} missing 1 required positional argument: 'target'")"#)),
        2 => {}
        _ => return Err(format!("TypeError('{name} takes 2 positional arguments but {count} were given')")),
    }
    let Value::Array(args) = value else { return Err("TypeError('expected [picture, target]')".to_owned()) };
    let [picture, target]: [Value; 2] = args.try_into().map_err(|_args| "TypeError('expected [picture, target]')")?;
    let Value::String(picture) = picture else {
        return Err(format!(r#"AttributeError("'{}' object has no attribute 'read'")"#, type_name(&picture)));
    };
    let Value::String(target) = target else {
        return Err(format!(
            r#"TypeError("argument should be a str or an os.PathLike object where __fspath__ returns a str, not '{}'")"#,
            type_name(&target)
        ));
    };
    if picture.contains('\0') || target.contains('\0') {
        return Err("ValueError('embedded null byte')".to_owned());
    }
    Ok([picture, target])
}

pub(crate) fn serve() -> Result<(), String> {
    let mut net = Predictor::load()?;
    for row in requests::requests(IDLE)? {
        match request(&row).and_then(|[picture, target]| measure(&mut net, Path::new(&picture), Path::new(&target))) {
            Ok(()) => say("")?,
            Err(why) => say(&text::split(&why).join(" ").chars().take(300).collect::<String>())?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_directory_cannot_select_a_library_beside_the_picture() {
        assert_eq!(torch::Graph::load(Path::new(".")).err().as_deref(), Some("VELODY_DEPTH_TORCH_DIR must be absolute"));
    }

    #[test]
    fn malformed_requests_do_not_become_paths() {
        assert_eq!(request(b"not-json").unwrap_err(), "JSONDecodeError('Expecting value: line 1 column 1 (char 0)')");
        assert_eq!(request(br#"[42,"target"]"#).unwrap_err(), r#"AttributeError("'int' object has no attribute 'read'")"#);
        assert!(request(br#"{"image":1,"map":2}"#).is_err());
        assert!(request(br#"["image","map","extra"]"#).is_err());
        assert_eq!(request(br#"["image","map"]"#).unwrap(), ["image", "map"]);
    }

    #[test]
    fn decode_bytes_before_json_and_never_repair_a_path() {
        assert_eq!(request(b"\xff").unwrap_err(), r"UnicodeDecodeError('utf-8', b'\xff', 0, 1, 'invalid start byte')");
        assert_eq!(request(b"[\"\xc2!\"]").unwrap_err(), r#"UnicodeDecodeError('utf-8', b'["\xc2!"]', 2, 3, 'invalid continuation byte')"#);
        assert_eq!(request(b"'\xe2\x80").unwrap_err(), r#"UnicodeDecodeError('utf-8', b"'\xe2\x80", 1, 3, 'unexpected end of data')"#);
        assert_eq!(request(br#"[NaN,"map"]"#).unwrap_err(), r#"AttributeError("'float' object has no attribute 'read'")"#);
        assert!(request(br#"["picture","\ud800"]"#).is_err());
        assert_eq!(request(b"\xef\xbb\xbf[\"picture\",\"map\"]\r").unwrap(), ["picture", "map"]);
    }

    #[test]
    fn picture_errors_precede_map_errors_and_aliases_stay_protected() -> io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, symlink};

        let root = std::env::temp_dir().join(format!("velody-depth-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        let picture = root.join("picture.png");
        let target = root.join("picture.depth.webp");
        let part = target.with_extension("part");
        let failure = |target: &Path| prepare(&picture, target).err().unwrap();
        let png = |w, h| encode::encode_png(&Picture::zeros(Mode::RGB, w, h).unwrap()).unwrap();
        let empty = Path::new("");
        assert_eq!(failure(empty), "FileNotFoundError(2, 'No such file or directory')");
        sys::replace_file(&picture, 0o600, &png(100, 1))?;
        assert!(failure(empty).contains("SizeDict(height=0, width=392,"));
        sys::replace_file(&picture, 0o600, &png(2, 1))?;
        assert_eq!(failure(empty), "ValueError('height and width must be > 0')");
        let original = png(17, 13);
        sys::replace_file(&picture, 0o600, &original)?;
        let input = prepare(&picture, &target).unwrap();
        assert_eq!((input.size, input.half), ((392, 294), (8, 6)));
        let distinct = "ValueError('expected distinct picture, map and part paths')";
        assert_eq!(failure(&picture), distinct);
        assert_eq!(failure(&part), distinct);
        symlink(&picture, &part)?;
        assert_eq!(failure(&target), distinct);
        let nested = picture.join("map.webp");
        assert_eq!(save(&nested, &nested.with_extension("part"), b"map").unwrap_err(), "NotADirectoryError(20, 'Not a directory')");
        assert_eq!(fs::read(&picture)?, original);
        // A link at the final destination is protected independently of the staging path.
        fs::remove_file(&part)?;
        symlink(&picture, &target)?;
        assert_eq!(failure(&target), distinct);
        fs::remove_dir_all(root)
    }

    #[test]
    fn normalize_before_resizing_and_reject_invalid_predictions() {
        assert_eq!(grey(&[9.0, 9.0], 2, 1).unwrap().data, [0, 0]);
        assert_eq!(grey(&[0.0, 5e-7], 2, 1).unwrap().data, [0, 127]);
        assert_eq!(grey(&[-2.0, 0.0, 2.0], 3, 1).unwrap().data, [0, 127, 255]);
        let boundary = 128.0_f32 / 255.0;
        assert_eq!(grey(&[0.0, boundary.next_down(), boundary, 1.0], 4, 1).unwrap().data, [0, 127, 128, 255]);
        assert!(grey(&[1.0], 2, 1).is_err());
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(grey(&[1.0, bad], 2, 1).is_err());
        }
    }

    #[test]
    fn lossless_pixels_after_pillow_filters() {
        let near = grey(&[4., 3., 2., 1., 2., 1., 2., 3., 2., 0., 1., 1.], 4, 3).unwrap();
        let webp = map(&near, (10, 7)).unwrap();
        let decoded = open::open(&webp).unwrap().into_rgb().unwrap();
        let pixels = [
            250, 248, 243, 235, 223, 210, 198, 188, 181, 177, 243, 241, 237, 229, 219, 208, 197, 189, 184, 181, 231, 229, 225, 218, 210,
            202, 194, 189, 186, 185, 213, 211, 207, 202, 197, 192, 188, 187, 186, 186, 192, 190, 187, 184, 181, 179, 179, 181, 182, 183,
            173, 171, 169, 166, 166, 167, 169, 173, 176, 178, 161, 159, 157, 155, 156, 158, 162, 167, 171, 173,
        ];
        let expected = Picture::new(Mode::RGB, 10, 7, pixels.into_iter().flat_map(|value| [value; 3]).collect()).unwrap();
        assert_eq!(decoded, expected);
    }
}
