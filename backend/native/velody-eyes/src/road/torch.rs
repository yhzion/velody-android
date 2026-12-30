//! Narrow C ABI for the locally built libtorch graphs. No request can select a library or a graph.
#![allow(unsafe_code, reason = "trusted libtorch boundary in shim/road.cpp")]

use super::{Depth, Found, SURE, THINGS_SIDE};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::ptr::NonNull;

/// As many as the detector looks for; the shim is told the same number.
const MOST: usize = 300;

type Handle = *mut c_void;
type Open = unsafe extern "C" fn(*const c_char, *mut c_char, usize) -> Handle;
type Close = unsafe extern "C" fn(Handle);
type See = unsafe extern "C" fn(Handle, *mut f32, *mut f32, i64, i64, i64, i64, f64, i64, *mut f32, *mut i64, *mut f32, *mut f32) -> i64;

pub(super) struct Graphs {
    _library: Library,
    models: NonNull<c_void>,
    close: Close,
    see: See,
}

// SAFETY: the modules have no thread affinity. Ownership moves to a single worker; all calls require exclusive access.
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
        let library_error = |why: libloading::Error| format!("cannot load the library of the road: {why}");
        // SAFETY: the installation directory is trusted, set only by the operator at startup.
        let library = unsafe { Library::new(folder.join("libvelody_road.so")) }.map_err(library_error)?;
        // SAFETY: each function type matches the corresponding export in shim/road.cpp; the library outlives the handle.
        let open = *unsafe { library.get::<Open>(b"velody_road_open") }.map_err(library_error)?;
        // SAFETY: Close releases exactly one Open result.
        let close = *unsafe { library.get::<Close>(b"velody_road_close") }.map_err(library_error)?;
        // SAFETY: See takes a handle, two pictures with their sizes, and the places for what is found.
        let see = *unsafe { library.get::<See>(b"velody_road_see") }.map_err(library_error)?;
        let mut why = [0_u8; 512];
        // SAFETY: Open reads the terminated directory and writes at most the given bytes, only during the call. No fallible setup
        // follows a successful Open.
        let opened = unsafe { open(dir.as_ptr(), why.as_mut_ptr().cast(), why.len()) };
        let models = NonNull::new(opened).ok_or_else(|| {
            let why = CStr::from_bytes_until_nul(&why).map(CStr::to_string_lossy).unwrap_or_default();
            format!("cannot load the graphs of the road: {}", why.lines().next().unwrap_or_default())
        })?;
        Ok(Self { _library: library, models, close, see })
    }

    /// What is found in a picture of so many lines and columns, and how far every pixel of it is.
    pub(super) fn see(
        &mut self,
        mut things: Vec<f32>,
        (mut near, rows, columns): (Vec<f32>, u32, u32),
        (high, wide): (u32, u32),
    ) -> Result<(Vec<Found>, Depth), String> {
        let square =
            |high: u32, wide: u32| (high as usize).checked_mul(wide as usize).filter(|&size| size > 0).ok_or("a picture without pixels");
        let whole = square(high, wide)?;
        if things.len() != square(THINGS_SIDE, THINGS_SIDE)?.saturating_mul(3) || near.len() != square(rows, columns)?.saturating_mul(3) {
            return Err("a picture of another size".to_owned());
        }
        let mut metres = vec![0.0_f32; whole];
        let (mut scores, mut labels, mut boxes) = ([0.0_f32; MOST], [0_i64; MOST], [[0.0_f32; 4]; MOST]);
        // SAFETY: both pictures have the checked sizes. The shim writes at most MOST scores, labels and boxes, and a map of high by
        // wide numbers after it has checked the shape.
        let found = unsafe {
            (self.see)(
                self.models.as_ptr(),
                things.as_mut_ptr(),
                near.as_mut_ptr(),
                i64::from(rows),
                i64::from(columns),
                i64::from(high),
                i64::from(wide),
                SURE,
                300,
                scores.as_mut_ptr(),
                labels.as_mut_ptr(),
                boxes.as_flattened_mut().as_mut_ptr(),
                metres.as_mut_ptr(),
            )
        };
        let found = usize::try_from(found).map_err(|_negative| "the models failed")?;
        let all = scores.into_iter().zip(labels).zip(boxes).take(found);
        let found = all.map(|((score, label), corners)| Found { score, label: usize::try_from(label).unwrap_or(usize::MAX), corners });
        Ok((found.collect(), Depth { wide: wide as usize, metres }))
    }
}
