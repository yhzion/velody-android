//! Models for the singing voice, letter scores and beats, on the processor or on the first card. A listener keeps the handles between
//! requests.
#![allow(unsafe_code, reason = "local libtorch and soxr bindings in shim/align.cpp and shim/beats.cpp")]

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use libloading::Library;

mod beats;
mod chunks;
mod measure;
pub use beats::{BeatTracker, Logits, MelFrame};
pub use measure::{Features, Roots};

/// MMS_FA without star, followed by the alignment wildcard.
pub const WIDTH: usize = 29;

/// One row per step, in `MMS_FA.get_dict()` order. The caller hushes the log scores before taking probabilities.
#[derive(Debug, PartialEq)]
pub struct Sounds {
    pub log: Vec<[f32; WIDTH]>,
    pub step: f64,
}

#[derive(Debug)]
pub enum Error {
    Library { path: PathBuf, why: libloading::Error },
    Missing(PathBuf),
    InvalidInput(&'static str),
    Model(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Library { path, why } => write!(out, "cannot load {}: {why}", path.display()),
            Self::Missing(path) => write!(out, "missing alignment model: {}", path.display()),
            Self::InvalidInput(why) => out.write_str(why),
            Self::Model(why) => write!(out, "alignment model failed: {why}"),
        }
    }
}

impl std::error::Error for Error {}

#[repr(C)]
struct Message([u8; 1024]);

impl Message {
    fn error(&self) -> Error {
        let text = CStr::from_bytes_until_nul(&self.0).map_or_else(|_no_nul| self.0.as_slice(), CStr::to_bytes);
        Error::Model(String::from_utf8_lossy(text).into_owned())
    }
}

type Handle = *mut c_void;
type Load = unsafe extern "C" fn(*const c_char, bool, *mut Message) -> Handle;
type Free = unsafe extern "C" fn(Handle);
type Isolate = unsafe extern "C" fn(Handle, *const f32, usize, *mut f32, *mut Message) -> bool;
type Infer = unsafe extern "C" fn(Handle, *const f32, *const f32, usize, *mut f32, usize, *mut usize, *mut f64, *mut Message) -> bool;
type Exp = unsafe extern "C" fn(Handle, *const f32, usize, *mut f32, *mut f32, *mut Message) -> bool;
type Voice16 = unsafe extern "C" fn(Handle, *const f32, usize, *mut f32, usize, *mut Message) -> bool;

/// Whether the graphs of this installation were traced for the card (`export.py --cuda` leaves a file `device`): one traced for the
/// processor cannot run there, nor the other way round.
#[must_use]
pub fn on_card(native: &Path) -> bool {
    std::fs::read(native.join("device")).is_ok_and(|name| name.trim_ascii() == b"cuda")
}

/// The handle is private to one listener. No shared model or last-error slot.
pub struct Ear {
    _library: Library,
    model: NonNull<c_void>,
    free: Free,
    isolate: Isolate,
    voice16: Voice16,
    sounds: Infer,
    exp: Exp,
    rest: Free,
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: the sole owner releases the live handle before unloading the library.
        unsafe { (self.free)(self.model.as_ptr()) }
    }
}

impl Ear {
    /// Load `libvelody_align.so` and the `align/` exports from the trusted native installation directory.
    ///
    /// # Errors
    /// The library, one of its entry points, or a model is missing or incompatible.
    pub fn load(native: &Path) -> Result<Self, Error> {
        let path = native.join("libvelody_align.so");
        let failed = |why| Error::Library { path: path.clone(), why };
        // SAFETY: load only the local shim built by tools/ears-model/build.sh, never a request path.
        let library = unsafe { Library::new(&path) }.map_err(failed)?;
        // SAFETY: each signature matches the named export in shim/align.cpp. Ear keeps the library loaded.
        let load = *unsafe { library.get::<Load>(b"velody_align_load") }.map_err(failed)?;
        // SAFETY: Free takes the opaque handle returned by Load.
        let free = *unsafe { library.get::<Free>(b"velody_align_free") }.map_err(failed)?;
        // SAFETY: Isolate takes the handle, stereo input, frame count, mono output and error buffer.
        let isolate = *unsafe { library.get::<Isolate>(b"velody_align_isolate") }.map_err(failed)?;
        // SAFETY: Voice16 takes a handle, mono input and count, mono output and count, and an error buffer.
        let voice16 = *unsafe { library.get::<Voice16>(b"velody_align_voice16") }.map_err(failed)?;
        // SAFETY: Infer takes the handle, two inputs, length, output and capacity, shape, step and error buffer.
        let sounds = *unsafe { library.get::<Infer>(b"velody_align_sounds") }.map_err(failed)?;
        // SAFETY: Exp takes the handle, input, length, output, tail probability and error buffer.
        let exp = *unsafe { library.get::<Exp>(b"velody_align_exp") }.map_err(failed)?;
        // SAFETY: like Free, it takes the opaque handle and nothing else.
        let rest = *unsafe { library.get::<Free>(b"velody_align_rest") }.map_err(failed)?;
        let dir = native.join("align");
        for file in ["demucs.pt", "mms.pt", "resample.pt"] {
            let model = dir.join(file);
            if !model.is_file() {
                return Err(Error::Missing(model));
            }
        }
        let dir = CString::new(dir.as_os_str().as_encoded_bytes()).map_err(|_nul| Error::InvalidInput("NUL in model directory"))?;
        let mut message = Message([0; 1024]);
        // SAFETY: both buffers live through the call. No pointer into them is retained.
        let loaded = unsafe { load(dir.as_ptr(), on_card(native), &raw mut message) };
        let model = NonNull::new(loaded).ok_or_else(|| message.error())?;
        Ok(Self { _library: library, model, free, isolate, voice16, sounds, exp, rest })
    }

    /// Gives the memory of the card back that no song needs until the next one.
    pub fn rest(&mut self) {
        // SAFETY: the handle is live and nobody else uses it.
        unsafe { (self.rest)(self.model.as_ptr()) }
    }

    /// Interleaved left/right frames at 44,100 Hz, as decoded by ffmpeg. Returns one mono sample per frame.
    ///
    /// # Errors
    /// The recording is empty or the separation model failed.
    pub fn isolate(&mut self, stereo: &[[f32; 2]]) -> Result<Vec<f32>, Error> {
        if stereo.is_empty() {
            return Err(Error::InvalidInput("empty stereo recording"));
        }
        let mut out = vec![0.0; stereo.len()];
        let mut message = Message([0; 1024]);
        // SAFETY: two contiguous inputs and one writable output per frame. All buffers outlive the synchronous call.
        let ok = unsafe {
            (self.isolate)(self.model.as_ptr(), stereo.as_flattened().as_ptr(), stereo.len(), out.as_mut_ptr(), &raw mut message)
        };
        if !ok {
            return Err(message.error());
        }
        Ok(out)
    }

    /// Combine scores from the voice and the mono mix at 44,100 Hz, before `hush`.
    ///
    /// # Errors
    /// The tracks differ in length, are empty, or a model failed.
    pub fn sounds(&mut self, voice: &[f32], mix: &[f32]) -> Result<Sounds, Error> {
        if voice.is_empty() || voice.len() != mix.len() {
            return Err(Error::InvalidInput("expected equally long nonempty mono tracks"));
        }
        // Fewer than 50 scores per second, plus room for rounding up at the resampler.
        let mut log = vec![[0.0; WIDTH]; voice.len().div_ceil(882).saturating_add(1)];
        let out = log.as_flattened_mut();
        let (mut frames, mut step) = (0, 0.0);
        let mut message = Message([0; 1024]);
        // SAFETY: the two inputs have the same length. The shim checks capacity in floats before writing.
        let ok = unsafe {
            (self.sounds)(
                self.model.as_ptr(),
                voice.as_ptr(),
                mix.as_ptr(),
                voice.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut frames,
                &raw mut step,
                &raw mut message,
            )
        };
        if !ok {
            return Err(message.error());
        }
        log.truncate(frames);
        Ok(Sounds { log, step })
    }

    /// Resample the whole voice before taking any 16 kHz transcription windows.
    pub fn voice16(&mut self, voice: &[f32]) -> Result<Vec<f32>, Error> {
        if voice.is_empty() {
            return Err(Error::InvalidInput("empty voice"));
        }
        let size = voice.len().checked_mul(160).ok_or(Error::InvalidInput("voice too long"))?.div_ceil(441);
        let mut audio = vec![0.; size];
        let mut message = Message([0; 1024]);
        // SAFETY: the shim checks the output length before copying, and all pointers outlive the call.
        let ok = unsafe { (self.voice16)(self.model.as_ptr(), voice.as_ptr(), voice.len(), audio.as_mut_ptr(), size, &raw mut message) };
        if !ok {
            return Err(message.error());
        }
        Ok(audio)
    }

    /// Torch's float probabilities and `exp(-7)` for `Emission::new`, after `hush`.
    ///
    /// # Errors
    /// The native exponential kernel failed.
    pub fn probabilities(&self, sounds: &Sounds) -> Result<(Vec<f32>, f32), Error> {
        let log = sounds.log.as_flattened();
        let mut prob = vec![0.0; log.len()];
        let mut unlikely = 0.0;
        let mut message = Message([0; 1024]);
        // SAFETY: input and output have the same length and are distinct. All pointers are borrowed for this call only.
        let ok =
            unsafe { (self.exp)(self.model.as_ptr(), log.as_ptr(), log.len(), prob.as_mut_ptr(), &raw mut unlikely, &raw mut message) };
        if !ok {
            return Err(message.error());
        }
        Ok((prob, unlikely))
    }
}
