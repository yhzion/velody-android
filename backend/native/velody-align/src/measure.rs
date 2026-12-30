//! Tensor operations used without loading the separation and letter models.

use super::{Error, Message};
use libloading::Library;
use std::path::Path;

type Sqrt = unsafe extern "C" fn(*mut f32, usize, *mut Message) -> bool;

pub struct Roots {
    _library: Library,
    sqrt: Sqrt,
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
        Ok(Self { _library: library, sqrt })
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
}
