//! Narrow C ABI for the locally built libtorch graphs. No request can select a library or a graph.
#![allow(unsafe_code, reason = "trusted libtorch boundary in shim/voices.cpp")]

use libloading::Library;
use std::ffi::{CString, c_char, c_void};
use std::path::Path;
use std::ptr::NonNull;

type Handle = *mut c_void;
type Open = unsafe extern "C" fn(*const c_char, *const Shape) -> Handle;
type Close = unsafe extern "C" fn(Handle);
#[rustfmt::skip]
type Speak = unsafe extern "C" fn(Handle, i64, *const i64, *const i64, *const i64, *const u8, *const i64, *const i64, i64, *mut i16, *mut i64) -> i32;
type Sound = unsafe extern "C" fn(Handle, *const i16, i64, *mut f32) -> i32;

/// Codes of one frame, and the samples they become.
pub(super) const GROUPS: usize = 16;
pub(super) const SAMPLES: usize = 1920;

/// The sizes of the model, as `shim/voices.cpp` reads them.
#[repr(C)]
pub(super) struct Shape {
    pub layers: i64,
    pub kv: i64,
    pub side: i64,
    pub hidden: i64,
    pub vocab: i64,
    pub near_layers: i64,
    pub near_kv: i64,
    pub near_side: i64,
    pub groups: i64,
    pub window: i64,
    pub frame: i64,
}

/// What is said to the model for one utterance: a text and a sound code at every place, the latter only where `real`.
#[derive(Default)]
pub(super) struct Prompt {
    pub text: Vec<i64>,
    pub codec: Vec<i64>,
    pub real: Vec<u8>,
    pub seed: i64,
    /// Frames, at most.
    pub cap: i64,
}

pub(super) struct Graphs {
    _library: Library,
    voices: NonNull<c_void>,
    close: Close,
    speak: Speak,
    sound: Sound,
}

impl Drop for Graphs {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner, and the library is dropped only after close returns.
        unsafe { (self.close)(self.voices.as_ptr()) }
    }
}

impl Graphs {
    pub(super) fn load(folder: &Path, shape: &Shape) -> Result<Self, String> {
        let dir = CString::new(folder.as_os_str().as_encoded_bytes()).map_err(|_nul| "invalid model directory")?;
        let library_error = |why: libloading::Error| format!("cannot load the library of the voices: {why}");
        // SAFETY: the installation directory is trusted, set only by the operator at startup.
        let library = unsafe { Library::new(folder.join("libvelody_voices.so")) }.map_err(library_error)?;
        // SAFETY: each function type matches the corresponding export in shim/voices.cpp; the library outlives the handle.
        let open = *unsafe { library.get::<Open>(b"velody_voices_open") }.map_err(library_error)?;
        // SAFETY: Close releases exactly one Open result.
        let close = *unsafe { library.get::<Close>(b"velody_voices_close") }.map_err(library_error)?;
        // SAFETY: Speak takes a handle, the prompts with their sizes, and the places for codes and counts.
        let speak = *unsafe { library.get::<Speak>(b"velody_voices_speak") }.map_err(library_error)?;
        // SAFETY: Sound takes a handle, codes with their count, and the place for their samples.
        let sound = *unsafe { library.get::<Sound>(b"velody_voices_sound") }.map_err(library_error)?;
        // SAFETY: Open reads the terminated directory and the sizes only during the call. No fallible setup follows a successful Open.
        let voices = NonNull::new(unsafe { open(dir.as_ptr(), shape) }).ok_or("cannot load the graphs of the voices")?;
        Ok(Self { _library: library, voices, close, speak, sound })
    }

    /// The codes of every prompt, all made in one go; none has more than `most` frames.
    pub(super) fn speak(&mut self, prompts: &[Prompt], most: usize) -> Result<Vec<Vec<[i16; GROUPS]>>, String> {
        let long = |n: usize| i64::try_from(n).map_err(|_large| "too long a text");
        if prompts.iter().any(|one| one.text.is_empty() || one.codec.len() != one.text.len() || one.real.len() != one.text.len()) {
            return Err("a prompt of uneven length".to_owned());
        }
        if prompts.is_empty() {
            return Ok(Vec::new());
        }
        let lengths = prompts.iter().map(|one| long(one.text.len())).collect::<Result<Vec<_>, _>>()?;
        let all = |of: fn(&Prompt) -> &[i64]| prompts.iter().flat_map(of).copied().collect::<Vec<_>>();
        let (text, codec) = (all(|one| &one.text), all(|one| &one.codec));
        let real: Vec<u8> = prompts.iter().flat_map(|one| &one.real).copied().collect();
        let (seeds, caps): (Vec<_>, Vec<_>) = prompts.iter().map(|one| (one.seed, one.cap)).unzip();
        let mut codes = vec![[0_i16; GROUPS]; prompts.len().checked_mul(most).ok_or("too long a text")?];
        let mut made = vec![0_i64; prompts.len()];
        // SAFETY: the prompts have the lengths told, checked above. The shim writes at most `most` frames of GROUPS codes for each prompt,
        // and one count.
        let status = unsafe {
            (self.speak)(
                self.voices.as_ptr(),
                long(prompts.len())?,
                lengths.as_ptr(),
                text.as_ptr(),
                codec.as_ptr(),
                real.as_ptr(),
                seeds.as_ptr(),
                caps.as_ptr(),
                long(most)?,
                codes.as_flattened_mut().as_mut_ptr(),
                made.as_mut_ptr(),
            )
        };
        if status != 0 {
            return Err("the voice failed".to_owned());
        }
        let one = |(codes, &made): (&[[i16; GROUPS]], &i64)| codes.iter().take(usize::try_from(made).unwrap_or(0)).copied().collect();
        Ok(codes.chunks_exact(most.max(1)).zip(&made).map(one).collect())
    }

    pub(super) fn sound(&mut self, codes: &[[i16; GROUPS]]) -> Result<Vec<f32>, String> {
        let mut out = vec![0.0_f32; codes.len().checked_mul(SAMPLES).ok_or("too long a sound")?];
        let count = i64::try_from(codes.len()).map_err(|_large| "too long a sound")?;
        // SAFETY: there are `count` frames of GROUPS codes, and the shim writes SAMPLES numbers for each after it has checked the shape.
        let status = unsafe { (self.sound)(self.voices.as_ptr(), codes.as_flattened().as_ptr(), count, out.as_mut_ptr()) };
        if status == 0 { Ok(out) } else { Err("the voice failed".to_owned()) }
    }
}
