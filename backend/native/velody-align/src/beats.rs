//! Beat This! inference. All model paths come from the trusted installation, not the audio request.

use super::chunks::{BORDER, chunks};
use super::{Error, Free, Handle, Load, Message, on_card};
use libloading::Library;
use std::ffi::CString;
use std::path::Path;
use std::ptr::NonNull;

pub type MelFrame = [f32; 128];

/// A pair of aligned score sequences at 50 frames per second, before peak selection.
#[derive(Debug, PartialEq)]
pub struct Logits {
    pub beat: Vec<f32>,
    pub downbeat: Vec<f32>,
}

type Resample = unsafe extern "C" fn(*const f32, usize, *mut f32, usize, *mut usize, *mut Message) -> bool;
type Mel = unsafe extern "C" fn(Handle, *mut f32, i64, *mut f32, i64, *mut Message) -> bool;
type Frames = unsafe extern "C" fn(Handle, *mut f32, i64, i64, i64, i64, i64, *mut f32, *mut f32, *mut Message) -> bool;

pub struct BeatTracker {
    _library: Library,
    model: NonNull<std::ffi::c_void>,
    free: Free,
    resample: Resample,
    mel: Mel,
    frames: Frames,
}

impl Drop for BeatTracker {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner, and the library is still loaded.
        unsafe { (self.free)(self.model.as_ptr()) }
    }
}

fn size(n: usize) -> Result<i64, Error> {
    i64::try_from(n).map_err(|_overflow| Error::InvalidInput("beat tensor too large"))
}

impl BeatTracker {
    /// Load the two graphs once per listener, independently of the voice and letter models.
    pub fn load(native: &Path) -> Result<Self, Error> {
        if !native.is_absolute() {
            return Err(Error::InvalidInput("expected an absolute beat model directory"));
        }
        for name in ["mel.pt", "beats.pt"] {
            let graph = native.join(name);
            if !graph.is_file() {
                return Err(Error::Missing(graph));
            }
        }
        let directory = CString::new(native.as_os_str().as_encoded_bytes()).map_err(|_nul| Error::InvalidInput("NUL in beat directory"))?;
        let path = native.join("libvelody_beats.so");
        let failed = |why| Error::Library { path: path.clone(), why };
        // SAFETY: the operator installs the library from tools/ears-model/build_beats.sh.
        let library = unsafe { Library::new(&path) }.map_err(failed)?;
        // SAFETY: the signatures match shim/beats.cpp; this object keeps the library loaded.
        let load = *unsafe { library.get::<Load>(b"velody_beats_load") }.map_err(failed)?;
        // SAFETY: the destructor accepts just the handle from this library's load function.
        let free = *unsafe { library.get::<Free>(b"velody_beats_free") }.map_err(failed)?;
        // SAFETY: the resampler borrows a mono input and writes at most the supplied capacity.
        let resample = *unsafe { library.get::<Resample>(b"velody_beats_resample") }.map_err(failed)?;
        // SAFETY: Mel accepts a model, samples and count, 128-wide rows and count, and an error slot.
        let mel = *unsafe { library.get::<Mel>(b"velody_beats_mel") }.map_err(failed)?;
        // SAFETY: Frames also takes the two padding sizes and the output interval before the two outputs.
        let frames = *unsafe { library.get::<Frames>(b"velody_beats_frames") }.map_err(failed)?;
        let mut message = Message([0; 1024]);
        // SAFETY: the path is terminated, both arguments live through load, and neither is retained.
        let model = NonNull::new(unsafe { load(directory.as_ptr(), on_card(native), &raw mut message) }).ok_or_else(|| message.error())?;
        Ok(Self { _library: library, model, free, resample, mel, frames })
    }

    /// Convert stage mono at 44100 Hz to the signal expected by the mel transform.
    pub fn resample(&self, mono: &[f32]) -> Result<Vec<f32>, Error> {
        if mono.is_empty() {
            return Err(Error::InvalidInput("empty beat input"));
        }
        let mut audio = vec![0.; (mono.len() >> 1).saturating_add(1)];
        let mut used = 0;
        let mut message = Message([0; 1024]);
        // SAFETY: distinct slices stay live; soxr_oneshot receives the output capacity in mono samples.
        let ok = unsafe { (self.resample)(mono.as_ptr(), mono.len(), audio.as_mut_ptr(), audio.len(), &raw mut used, &raw mut message) };
        if !ok {
            return Err(message.error());
        }
        if used != mono.len().div_ceil(2) {
            return Err(Error::Model("unexpected number of resampled samples".to_owned()));
        }
        audio.truncate(used);
        Ok(audio)
    }

    /// Log-mel frames at 50 Hz. The centered 1024-point transform reflects the input on each side.
    pub fn spectrogram(&mut self, mut audio: Vec<f32>) -> Result<Vec<MelFrame>, Error> {
        if audio.len() <= 512 {
            return Err(Error::InvalidInput("not enough samples for reflect padding"));
        }
        let rows = audio.len().checked_div(441).and_then(|n| n.checked_add(1)).ok_or(Error::InvalidInput("too many frames"))?;
        let mut spect = vec![[0.; 128]; rows];
        let mut message = Message([0; 1024]);
        let samples = size(audio.len())?;
        let frames = size(rows)?;
        // SAFETY: both buffers are owned for this call and the shim checks the tensor shape before copying.
        let ok = unsafe {
            (self.mel)(self.model.as_ptr(), audio.as_mut_ptr(), samples, spect.as_flattened_mut().as_mut_ptr(), frames, &raw mut message)
        };
        if !ok {
            return Err(message.error());
        }
        Ok(spect)
    }

    /// Each chunk has its own context; only new frames from the shifted last chunk reach the result.
    pub fn predict(&mut self, mut spect: Vec<MelFrame>) -> Result<Logits, Error> {
        if spect.is_empty() {
            return Err(Error::InvalidInput("empty mel spectrogram"));
        }
        let mut beat = vec![0.; spect.len()];
        let mut downbeat = vec![0.; spect.len()];
        let mut offset = 0_usize;
        let bad = || Error::InvalidInput("inconsistent beat chunk");
        for chunk in chunks(spect.len()) {
            let input = spect.get_mut(chunk.input).ok_or_else(bad)?;
            let first = BORDER.saturating_add(chunk.skip);
            let padded = input.len().saturating_add(chunk.left).saturating_add(chunk.right);
            let count = padded.checked_sub(first.saturating_add(BORDER)).ok_or_else(bad)?;
            let end = offset.checked_add(count).ok_or_else(bad)?;
            let beats = beat.get_mut(offset..end).ok_or_else(bad)?;
            let bars = downbeat.get_mut(offset..end).ok_or_else(bad)?;
            let mut message = Message([0; 1024]);
            // SAFETY: Rust owns each buffer, rows have 128 floats, and each writable output has exactly count slots.
            let ok = unsafe {
                (self.frames)(
                    self.model.as_ptr(),
                    input.as_flattened_mut().as_mut_ptr(),
                    size(input.len())?,
                    size(chunk.left)?,
                    size(chunk.right)?,
                    size(first)?,
                    size(count)?,
                    beats.as_mut_ptr(),
                    bars.as_mut_ptr(),
                    &raw mut message,
                )
            };
            if !ok {
                return Err(message.error());
            }
            offset = end;
        }
        if offset != spect.len() {
            return Err(bad());
        }
        Ok(Logits { beat, downbeat })
    }

    /// The full `Audio2Frames` path for the mono track supplied by the stage.
    pub fn listen(&mut self, mono: &[f32]) -> Result<Logits, Error> {
        let frames = self.spectrogram(self.resample(mono)?)?;
        self.predict(frames)
    }
}
