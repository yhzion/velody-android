//! Narrow C ABI for the locally built libtorch graphs. No request can select a library or a graph.
#![allow(unsafe_code, reason = "trusted libtorch boundary in shim/senses.cpp")]

use super::{Error, SOUNDS, sound::HOP};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::ptr::NonNull;
use velody_logic::senses::DIM;

type Handle = *mut c_void;
type Open = unsafe extern "C" fn(*const c_char, *mut c_char, usize) -> Handle;
type Close = unsafe extern "C" fn(Handle);
type Sound = unsafe extern "C" fn(Handle, *mut f32, i64, *mut f32) -> i32;
type Mean = unsafe extern "C" fn(Handle, *mut i64, *mut i64, i64, i64, *mut f32) -> i32;

pub(super) struct Graphs {
    _library: Library,
    models: NonNull<c_void>,
    close: Close,
    sound: Sound,
    mean: Mean,
}

// SAFETY: the modules have no thread affinity. Ownership moves to a single worker; all calls require exclusive access.
unsafe impl Send for Graphs {}

impl Drop for Graphs {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner, and the library is dropped only after close returns.
        unsafe { (self.close)(self.models.as_ptr()) }
    }
}

fn result(code: i32) -> Result<(), Error> {
    match code {
        0 => Ok(()),
        1 => Err(Error::NoMemory),
        _ => Err(Error::Model),
    }
}

impl Graphs {
    pub(super) fn load(folder: &Path) -> Result<Self, String> {
        let dir = CString::new(folder.as_os_str().as_encoded_bytes()).map_err(|_nul| "invalid model directory")?;
        let library_error = |why: libloading::Error| format!("cannot load the senses library: {why}");
        // SAFETY: the installation directory is trusted, set only by the operator at startup.
        let library = unsafe { Library::new(folder.join("libvelody_senses.so")) }.map_err(library_error)?;
        // SAFETY: each function type matches the corresponding export in shim/senses.cpp; the library outlives the handle.
        let open = *unsafe { library.get::<Open>(b"velody_senses_open") }.map_err(library_error)?;
        // SAFETY: Close releases exactly one Open result.
        let close = *unsafe { library.get::<Close>(b"velody_senses_close") }.map_err(library_error)?;
        // SAFETY: Sound takes a handle, samples, frame count and a writable score matrix.
        let sound = *unsafe { library.get::<Sound>(b"velody_senses_sound") }.map_err(library_error)?;
        // SAFETY: Mean takes a handle, two token matrices, their dimensions and an output matrix.
        let mean = *unsafe { library.get::<Mean>(b"velody_senses_mean") }.map_err(library_error)?;
        let mut why = [0_u8; 512];
        // SAFETY: Open reads the terminated directory and writes at most the given bytes, only during the call. No fallible setup
        // follows a successful Open.
        let opened = unsafe { open(dir.as_ptr(), why.as_mut_ptr().cast(), why.len()) };
        let models = NonNull::new(opened).ok_or_else(|| {
            let why = CStr::from_bytes_until_nul(&why).map(CStr::to_string_lossy).unwrap_or_default();
            format!("cannot load the senses graphs: {}", why.lines().next().unwrap_or_default())
        })?;
        Ok(Self { _library: library, models, close, sound, mean })
    }

    pub(super) fn sound(&mut self, wave: &mut [f32]) -> Result<Vec<[f32; SOUNDS.len()]>, Error> {
        let (frames, tail) = wave.as_chunks_mut::<HOP>();
        if !tail.is_empty() || !(13..=750).contains(&frames.len()) {
            return Err(Error::Model);
        }
        let count = i64::try_from(frames.len()).map_err(|_overflow| Error::Model)?;
        let mut scores = vec![[0.0; SOUNDS.len()]; frames.len()];
        // SAFETY: each frame contains exactly HOP samples. The shim copies only a matching frames-by-nine float tensor.
        result(unsafe { (self.sound)(self.models.as_ptr(), wave.as_mut_ptr(), count, scores.as_flattened_mut().as_mut_ptr()) })?;
        Ok(scores)
    }

    pub(super) fn mean(&mut self, ids: &mut [i64], mask: &mut [i64], columns: usize, out: &mut [[f32; DIM]]) -> Result<(), Error> {
        let rows = out.len();
        if !(1..=32).contains(&rows)
            || !(1..=768).contains(&columns)
            || rows.checked_mul(columns) != Some(ids.len())
            || ids.len() != mask.len()
        {
            return Err(Error::Model);
        }
        let rows = i64::try_from(rows).map_err(|_overflow| Error::Model)?;
        let columns = i64::try_from(columns).map_err(|_overflow| Error::Model)?;
        // SAFETY: the input lengths and result capacity match the dimensions. The shim checks the output shape before copying.
        result(unsafe {
            (self.mean)(self.models.as_ptr(), ids.as_mut_ptr(), mask.as_mut_ptr(), rows, columns, out.as_flattened_mut().as_mut_ptr())
        })
    }
}
