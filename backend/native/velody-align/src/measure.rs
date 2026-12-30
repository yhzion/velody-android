//! Tensor operations used without loading the separation and letter models.

use super::{Error, Message};
use libloading::Library;
use std::path::Path;

type Sqrt = unsafe extern "C" fn(*mut f32, usize, *mut Message) -> bool;
type Spectrum = unsafe extern "C" fn(*const f32, usize, *const f32, *mut f32, *mut f32, *mut Message) -> bool;

/// Bass, mid, high, RMS and onset, then the raw section features. Each buffer is row-major.
pub struct Features {
    pub bands: Vec<f32>,
    pub colour: Vec<f32>,
}

pub struct Roots {
    _library: Library,
    sqrt: Sqrt,
    spectrum: Spectrum,
}

impl Roots {
    /// Load the CPU kernel from the trusted installation directory, never from a request.
    pub fn load(native: &Path) -> Result<Self, Error> {
        if !native.is_absolute() {
            return Err(Error::InvalidInput("expected an absolute alignment directory"));
        }
        let path = native.join("libvelody_align.so");
        let failed = |why| Error::Library { path: path.clone(), why };
        // SAFETY: the operator supplies the local shim built by tools/ears-model/build.sh.
        let library = unsafe { Library::new(&path) }.map_err(failed)?;
        // SAFETY: the signature matches shim/align.cpp and the library lives throughout all calls.
        let sqrt = *unsafe { library.get::<Sqrt>(b"velody_align_sqrt") }.map_err(failed)?;
        // SAFETY: matches the mono input, filter bank, and two output arrays in shim/align.cpp.
        let spectrum = *unsafe { library.get::<Spectrum>(b"velody_align_spectrum") }.map_err(failed)?;
        Ok(Self { _library: library, sqrt, spectrum })
    }

    /// Replace each mean square with the corresponding RMS amplitude.
    pub fn apply(&self, values: &mut [f32]) -> Result<(), Error> {
        if values.is_empty() {
            return Ok(());
        }
        let mut message = Message([0; 1024]);
        // SAFETY: the shim borrows exactly this many contiguous floats in place for the duration of the call.
        if !unsafe { (self.sqrt)(values.as_mut_ptr(), values.len(), &raw mut message) } {
            return Err(message.error());
        }
        Ok(())
    }

    /// The full spectrum contributes to normalization; one fewer frame contributes to section detection.
    pub fn features(&self, mono: &[f32], fold: &[f32]) -> Result<Features, Error> {
        if mono.len() < 1470 || fold.len() != 28 * 1025 {
            return Err(Error::InvalidInput("expected one stage frame and a 28 by 1025 filter bank"));
        }
        let frames = mono.len().checked_div(1470).ok_or(Error::InvalidInput("bad stage hop"))?;
        let mut bands = vec![0.; frames.saturating_add(1).saturating_mul(5)];
        let mut colour = vec![0.; frames.saturating_mul(28)];
        let mut message = Message([0; 1024]);
        // SAFETY: the shim checks the STFT dimensions and writes five complete rows and 28 cropped rows.
        let ok =
            unsafe { (self.spectrum)(mono.as_ptr(), mono.len(), fold.as_ptr(), bands.as_mut_ptr(), colour.as_mut_ptr(), &raw mut message) };
        if !ok {
            return Err(message.error());
        }
        Ok(Features { bands, colour })
    }
}
