//! Narrow C ABI for the locally built libtorch graphs. No request can select a library or a graph.
#![allow(unsafe_code, reason = "trusted libtorch boundary in shim/vectors.cpp")]

use super::{MOST, Seen, VIEW, WORDS};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::ptr::NonNull;

type Handle = *mut c_void;
type Open = unsafe extern "C" fn(*const c_char, *mut c_char, usize) -> Handle;
type Close = unsafe extern "C" fn(Handle);
type Rest = unsafe extern "C" fn();
#[rustfmt::skip]
type Look = unsafe extern "C" fn(Handle, *mut f32, *mut i64, *mut i64, i64, *mut f32, i64, i64, i64, i64, i64, *mut i64, *mut u8, *mut f32) -> i32;

pub(super) struct Graphs {
    _library: Library,
    models: NonNull<c_void>,
    close: Close,
    rest: Rest,
    look: Look,
}

// SAFETY: the modules have no thread affinity. All calls require exclusive access.
unsafe impl Send for Graphs {}

impl Drop for Graphs {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner, and the library is dropped only after close returns.
        unsafe { (self.close)(self.models.as_ptr()) }
    }
}

impl Graphs {
    pub(super) fn load(folder: &Path) -> Result<Self, String> {
        let dir = CString::new(folder.as_os_str().as_encoded_bytes()).map_err(|_nul| "invalid model directory")?;
        let library_error = |why: libloading::Error| format!("cannot load the library of the vectors: {why}");
        // SAFETY: the installation directory is trusted, set only by the operator at startup.
        let library = unsafe { Library::new(folder.join("libvelody_vectors.so")) }.map_err(library_error)?;
        // SAFETY: each function type matches the corresponding export in shim/vectors.cpp; the library outlives the handle.
        let open = *unsafe { library.get::<Open>(b"velody_vectors_open") }.map_err(library_error)?;
        // SAFETY: Close releases exactly one Open result.
        let close = *unsafe { library.get::<Close>(b"velody_vectors_close") }.map_err(library_error)?;
        // SAFETY: Rest takes nothing.
        let rest = *unsafe { library.get::<Rest>(b"velody_vectors_rest") }.map_err(library_error)?;
        // SAFETY: Look takes a handle, two pictures and the names with their sizes, and the places for what is seen.
        let look = *unsafe { library.get::<Look>(b"velody_vectors_look") }.map_err(library_error)?;
        let mut why = [0_u8; 512];
        // SAFETY: Open reads the terminated directory and writes at most the given bytes, only during the call. No fallible setup
        // follows a successful Open.
        let opened = unsafe { open(dir.as_ptr(), why.as_mut_ptr().cast(), why.len()) };
        let models = NonNull::new(opened).ok_or_else(|| {
            let why = CStr::from_bytes_until_nul(&why).map(CStr::to_string_lossy).unwrap_or_default();
            format!("cannot load the graphs of the vectors: {}", why.lines().next().unwrap_or_default())
        })?;
        Ok(Self { _library: library, models, close, rest, look })
    }

    /// Gives back the memory of the card that nothing uses.
    pub(super) fn rest(&mut self) {
        // SAFETY: the library is loaded, and no other call runs.
        unsafe { (self.rest)() }
    }

    /// The things of these names, told by their tokens and which of them are real, in a picture of so many lines and columns, and how near every pixel is.
    pub(super) fn look(
        &mut self,
        mut view: Vec<f32>,
        (mut ids, mut real): (Vec<i64>, Vec<i64>),
        (mut near, rows, columns): (Vec<f32>, u32, u32),
        (high, wide): (u32, u32),
    ) -> Result<Seen, String> {
        let square =
            |high: u32, wide: u32| (high as usize).checked_mul(wide as usize).filter(|&size| size > 0).ok_or("a picture without pixels");
        let whole = square(high, wide)?;
        let names = ids.len().checked_div(WORDS).unwrap_or(0);
        let seen = if names == 0 { 0 } else { square(VIEW, VIEW)?.saturating_mul(3) };
        if ids.len() != names.saturating_mul(WORDS) || real.len() != ids.len() {
            return Err("names of another length".to_owned());
        }
        if view.len() != seen || near.len() != square(rows, columns)?.saturating_mul(3) {
            return Err("a picture of another size".to_owned());
        }
        let long = |n: usize| i64::try_from(n).map_err(|_large| "too many names");
        let mut counts = vec![0_i64; names];
        let mut masks = vec![0_u8; whole.checked_mul(MOST).ok_or("too large a picture")?];
        let mut out = vec![0.0_f32; whole];
        // SAFETY: the pictures, the tokens and what is real of them have the checked sizes. The shim writes a count for each name, at most MOST
        // masks of high by wide bytes, and a map of as many numbers after it has checked the shapes.
        let status = unsafe {
            (self.look)(
                self.models.as_ptr(),
                view.as_mut_ptr(),
                ids.as_mut_ptr(),
                real.as_mut_ptr(),
                long(names)?,
                near.as_mut_ptr(),
                i64::from(rows),
                i64::from(columns),
                i64::from(high),
                i64::from(wide),
                long(MOST)?,
                counts.as_mut_ptr(),
                masks.as_mut_ptr(),
                out.as_mut_ptr(),
            )
        };
        if status != 0 {
            return Err("the models failed".to_owned());
        }
        let count = |n: &i64| usize::try_from(*n).unwrap_or(0);
        let owners: Vec<usize> = counts.iter().enumerate().flat_map(|(name, n)| std::iter::repeat_n(name, count(n))).collect();
        let masks = masks.iter().take(owners.len().saturating_mul(whole)).map(|&inside| inside != 0).collect();
        Ok(Seen { owners, masks, near: out })
    }
}
