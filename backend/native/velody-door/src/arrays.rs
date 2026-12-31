//! A numpy array in a case: `{"$array": {"dtype", "shape", "data": base64 of the C-order little-endian bytes}}`.

use crate::args::{Args, NotAsked, base64};
use serde_json::{Value, json};

pub(crate) struct Array {
    pub dtype: String,
    pub shape: Vec<usize>,
    /// Every value as a float: whole numbers of a case are small enough to stay exact.
    pub data: Vec<f64>,
}

fn width(dtype: &str) -> Result<usize, NotAsked> {
    match dtype {
        "bool" | "int8" | "uint8" => Ok(1),
        "int16" | "uint16" => Ok(2),
        "float32" | "int32" | "uint32" => Ok(4),
        "float64" | "int64" => Ok(8),
        other => Err(NotAsked(format!("an array of {other}"))),
    }
}

impl Array {
    pub(crate) fn read(value: &Value) -> Result<Array, NotAsked> {
        let no = || NotAsked("no array".to_owned());
        let inner = value.get("$array").ok_or_else(no)?;
        let dtype = inner.get("dtype").and_then(Value::as_str).ok_or_else(no)?.to_owned();
        let shape: Vec<usize> = inner
            .get("shape")
            .and_then(Value::as_array)
            .ok_or_else(no)?
            .iter()
            .map(|n| n.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(no))
            .collect::<Result<_, _>>()?;
        let data = inner.get("data").ok_or_else(no)?;
        let bytes = Args::from_line(&json!({"args": [data]})).bytes(0, "data")?;
        let wide = width(&dtype)?;
        if bytes.len() != shape.iter().product::<usize>() * wide {
            return Err(NotAsked("an array that is not as large as its shape".to_owned()));
        }
        let data = bytes
            .chunks_exact(wide)
            .map(|b| {
                let mut eight = [0; 8];
                eight[..wide].copy_from_slice(b);
                let raw = u64::from_le_bytes(eight);
                match dtype.as_str() {
                    "float64" => f64::from_bits(raw),
                    "float32" => f64::from(f32::from_bits(raw as u32)),
                    "int8" => f64::from(raw as u8 as i8),
                    "int16" => f64::from(raw as u16 as i16),
                    "int32" => f64::from(raw as u32 as i32),
                    "int64" => raw as i64 as f64,
                    _ => raw as f64,
                }
            })
            .collect();
        Ok(Array { dtype, shape, data })
    }

    pub(crate) fn new(dtype: &str, shape: &[usize], data: impl IntoIterator<Item = f64>) -> Array {
        Array { dtype: dtype.to_owned(), shape: shape.to_vec(), data: data.into_iter().collect() }
    }

    pub(crate) fn floats(shape: &[usize], data: impl IntoIterator<Item = f64>) -> Value {
        Array::new("float64", shape, data).value()
    }

    /// Rows of vectors as an array of floats.
    pub(crate) fn rows<const N: usize>(rows: &[[f64; N]]) -> Value {
        Array::floats(&[rows.len(), N], rows.iter().flatten().copied())
    }

    pub(crate) fn value(&self) -> Value {
        let bytes: Vec<u8> = self
            .data
            .iter()
            .flat_map(|&v| {
                let raw = match self.dtype.as_str() {
                    "float64" => v.to_bits(),
                    "float32" => u64::from((v as f32).to_bits()),
                    "bool" | "uint8" | "uint16" | "uint32" => v as u64,
                    _ => v as i64 as u64,
                };
                raw.to_le_bytes().into_iter().take(width(&self.dtype).unwrap_or(8))
            })
            .collect();
        json!({"$array": {"dtype": self.dtype, "shape": self.shape, "data": base64(&bytes)}})
    }

    /// The rows along the first axis, each of `N` values: `(n, a, b)` with `a * b == N`.
    pub(crate) fn chunks<const N: usize>(&self) -> Result<Vec<[f64; N]>, NotAsked> {
        let (first, rest) = self.shape.split_first().ok_or_else(|| NotAsked("an array without rows".to_owned()))?;
        if rest.iter().product::<usize>() != N || N == 0 {
            return Err(NotAsked(format!("rows of another width than {N}")));
        }
        let (rows, _) = self.data.as_chunks::<N>();
        debug_assert_eq!(rows.len(), *first);
        Ok(rows.to_vec())
    }

    /// As `chunks`, of an array of exactly this shape behind the first axis.
    pub(crate) fn shaped<const N: usize>(&self, tail: &[usize]) -> Result<Vec<[f64; N]>, NotAsked> {
        if self.shape.get(1..) != Some(tail) {
            return Err(NotAsked(format!("an array of {:?}, not (n, {tail:?})", self.shape)));
        }
        self.chunks()
    }

    pub(crate) fn line(&self) -> Result<&[f64], NotAsked> {
        if self.shape.len() == 1 { Ok(&self.data) } else { Err(NotAsked("not a line of numbers".to_owned())) }
    }

    /// A float array, as the typed caller has it.
    pub(crate) fn float(self) -> Result<Array, NotAsked> {
        self.of("float64")
    }

    /// The same array when every caller passes that type.
    pub(crate) fn of(self, dtype: &str) -> Result<Array, NotAsked> {
        if self.dtype == dtype { Ok(self) } else { Err(NotAsked(format!("an array of {}, where every caller passes {dtype}", self.dtype))) }
    }
}

/// The argument at `place` as an array.
pub(crate) fn array(args: &Args, place: usize, name: &str) -> Result<Array, NotAsked> {
    Array::read(args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?)
}

/// ... of floats.
pub(crate) fn floats(args: &Args, place: usize, name: &str) -> Result<Array, NotAsked> {
    array(args, place, name)?.float()
}

/// A field of a dict as an array.
pub(crate) fn field(of: &Value, name: &str) -> Result<Array, NotAsked> {
    Array::read(of.get(name).ok_or_else(|| NotAsked(format!("no {name}")))?)
}

/// Rows of points: `(n, 133, 2)` as rows of pairs.
pub(crate) fn pairs<const POINTS: usize, const N: usize>(rows: Vec<[f64; N]>) -> Vec<[[f64; 2]; POINTS]> {
    rows.into_iter()
        .map(|row| {
            let (pairs, _) = row.as_chunks::<2>();
            std::array::from_fn(|i| pairs.get(i).copied().unwrap_or([f64::NAN; 2]))
        })
        .collect()
}
