//! CTranslate2 (through `shim/ct2.cpp`) and the OpenBLAS of NumPy (for the mel bands).
#![allow(unsafe_code, reason = "the C functions of a shim and of OpenBLAS")]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::NonNull;

use crate::mel::{Product, WINDOW};
use crate::native::{self, Library, Missing};
use crate::recognizer::{Decoding, Engine, Generated};

/// The longest answer the model gives.
const MOST_TOKENS: usize = 448;

type Wrong = unsafe extern "C" fn() -> *const c_char;
type Load = unsafe extern "C" fn(*const c_char, c_int, c_int, *const c_char, usize) -> *mut c_void;
type Free = unsafe extern "C" fn(*mut c_void);
type Mels = unsafe extern "C" fn(*mut c_void) -> usize;
type Encode = unsafe extern "C" fn(*mut c_void, *mut f32, usize, usize) -> *mut c_void;
type Take = unsafe extern "C" fn(*mut c_void, *const c_char, f32);
type Languages = unsafe extern "C" fn(*mut c_void, *mut c_void, Take, *mut c_void) -> c_int;
type Generate = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *const u32,
    usize,
    *const i32,
    usize,
    *const Decoding,
    *mut u32,
    usize,
    *mut usize,
    *mut f32,
    *mut f32,
) -> c_int;

#[derive(Clone, Copy)]
struct Shim {
    wrong: Wrong,
    load: Load,
    free: Free,
    mels: Mels,
    encode: Encode,
    drop: Free,
    languages: Languages,
    generate: Generate,
}

impl Shim {
    fn of(library: &Library) -> Result<Self, Missing> {
        Ok(Self {
            // SAFETY: `velody_ct2_wrong` returns this thread's C string.
            wrong: unsafe { library.symbol("velody_ct2_wrong")? },
            // SAFETY: `Load` matches the two C strings, device flags, thread count and model handle in ct2.cpp.
            load: unsafe { library.symbol("velody_ct2_load")? },
            // SAFETY: `velody_ct2_free` takes one opaque model handle.
            free: unsafe { library.symbol("velody_ct2_free")? },
            // SAFETY: `velody_ct2_mels` takes a model handle and returns size_t.
            mels: unsafe { library.symbol("velody_ct2_mels")? },
            // SAFETY: `Encode` matches the model, float buffer and dimensions in ct2.cpp.
            encode: unsafe { library.symbol("velody_ct2_encode")? },
            // SAFETY: `velody_ct2_drop` takes one opaque encoding handle.
            drop: unsafe { library.symbol("velody_ct2_drop")? },
            // SAFETY: `Languages` and `Take` match the synchronous callback interface in ct2.cpp.
            languages: unsafe { library.symbol("velody_ct2_languages")? },
            // SAFETY: `Generate` and the repr(C) `Decoding` mirror the signature and options in ct2.cpp.
            generate: unsafe { library.symbol("velody_ct2_generate")? },
        })
    }

    fn said(&self) -> String {
        // SAFETY: the shim keeps the text of this thread's last error until the next one.
        let text = unsafe { (self.wrong)() };
        // SAFETY: as above.
        unsafe { native::said(text) }
    }
}

/// The loaded library, from which models are made.
#[derive(Clone, Copy)]
pub struct Ct2(Shim);

impl Ct2 {
    /// # Errors
    /// The shim is not there.
    pub fn open() -> Result<Self, Missing> {
        Ok(Self(Shim::of(&native::open("velody_ct2")?)?))
    }

    /// A Whisper model on a card (`Some(number)`) or on the processor.
    ///
    /// # Errors
    /// What CTranslate2 says.
    pub fn load(self, path: &Path, card: Option<i32>, compute_type: &str, threads: usize) -> Result<Model, String> {
        let text = |bytes: &[u8]| CString::new(bytes).map_err(|error| error.to_string());
        let path = text(path.as_os_str().as_encoded_bytes())?;
        let compute_type = text(compute_type.as_bytes())?;
        // SAFETY: two NUL-ended texts that live through the call.
        let loaded =
            unsafe { (self.0.load)(path.as_ptr(), c_int::from(card.is_some()), card.unwrap_or(0), compute_type.as_ptr(), threads) };
        NonNull::new(loaded).map(|model| Model { shim: self.0, model }).ok_or_else(|| self.0.said())
    }
}

pub struct Model {
    shim: Shim,
    model: NonNull<c_void>,
}

// SAFETY: a CTranslate2 pool may be called from any thread.
unsafe impl Send for Model {}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: made by `velody_ct2_load` and freed once.
        unsafe { (self.shim.free)(self.model.as_ptr()) }
    }
}

impl Model {
    #[must_use]
    pub fn mels(&self) -> usize {
        // SAFETY: a live model.
        unsafe { (self.shim.mels)(self.model.as_ptr()) }
    }
}

/// What the encoder made of one window.
pub struct Encoded {
    shim: Shim,
    at: NonNull<c_void>,
}

impl Drop for Encoded {
    fn drop(&mut self) {
        // SAFETY: made by `velody_ct2_encode` and freed once.
        unsafe { (self.shim.drop)(self.at.as_ptr()) }
    }
}

unsafe extern "C" fn take(to: *mut c_void, token: *const c_char, chance: f32) {
    // SAFETY: `to` is the list that `languages` passed, and the shim calls this only during that call.
    let list = unsafe { &mut *to.cast::<Vec<(String, f32)>>() };
    // SAFETY: a NUL-ended token of the vocabulary.
    let token = unsafe { CStr::from_ptr(token) };
    list.push((token.to_string_lossy().into_owned(), chance));
}

impl Engine for Model {
    type Encoded = Encoded;

    fn encode(&mut self, mut window: Vec<f32>) -> Result<Encoded, String> {
        let mels = self.mels();
        if window.len() != mels.saturating_mul(WINDOW) {
            return Err("the window is not of this model's size".to_owned());
        }
        // SAFETY: `mels` rows of `WINDOW` numbers, checked above; the shim copies them.
        let made = unsafe { (self.shim.encode)(self.model.as_ptr(), window.as_mut_ptr(), mels, WINDOW) };
        NonNull::new(made).map(|at| Encoded { shim: self.shim, at }).ok_or_else(|| self.shim.said())
    }

    fn languages(&mut self, encoded: &Encoded) -> Result<Vec<(String, f32)>, String> {
        let mut list: Vec<(String, f32)> = Vec::new();
        // SAFETY: a live model and encoding; `take` gets the list and nothing else holds it.
        let failed = unsafe { (self.shim.languages)(self.model.as_ptr(), encoded.at.as_ptr(), take, std::ptr::from_mut(&mut list).cast()) };
        if failed == 0 { Ok(list) } else { Err(self.shim.said()) }
    }

    fn generate(&mut self, encoded: &Encoded, prompt: &[u32], suppressed: &[i32], how: &Decoding) -> Result<Generated, String> {
        let mut ids = vec![0_u32; MOST_TOKENS];
        let (mut count, mut score, mut no_speech) = (0_usize, 0.0_f32, 0.0_f32);
        // SAFETY: the pointers go with their lengths, `how` is `VelodyDecoding` field for field, and `ids` has its room.
        let failed = unsafe {
            (self.shim.generate)(
                self.model.as_ptr(),
                encoded.at.as_ptr(),
                prompt.as_ptr(),
                prompt.len(),
                suppressed.as_ptr(),
                suppressed.len(),
                how,
                ids.as_mut_ptr(),
                ids.len(),
                &mut count,
                &mut score,
                &mut no_speech,
            )
        };
        if failed != 0 {
            return Err(self.shim.said());
        }
        ids.truncate(count);
        Ok(Generated { ids, score, no_speech })
    }
}

type Sgemm = unsafe extern "C" fn(c_int, c_int, c_int, i64, i64, i64, f32, *const f32, i64, *const f32, i64, f32, *mut f32, i64);

/// `filters @ power` as NumPy does it: `cblas_sgemm` of its own OpenBLAS.
#[derive(Clone, Copy)]
pub struct Blas(Sgemm);

impl Blas {
    /// # Errors
    /// The library is not there.
    pub fn open() -> Result<Self, Missing> {
        let library = native::open("velody_blas")?;
        // SAFETY: CBLAS `sgemm` with 64-bit sizes, as NumPy's build names it.
        let sgemm = unsafe { library.symbol::<Sgemm>("scipy_cblas_sgemm64_")? };
        Ok(Self(sgemm))
    }
}

impl Product for Blas {
    fn product(&self, bands: usize, frames: usize, filters: &[f32], power: &[f32], into: &mut [f32]) -> Result<(), String> {
        const ROW_MAJOR: c_int = 101;
        const NO: c_int = 111;
        const TRANSPOSED: c_int = 112;
        let bins = filters.len().checked_div(bands).ok_or("no mel bands")?;
        if bins == 0
            || bands.checked_mul(bins) != Some(filters.len())
            || frames.checked_mul(bins) != Some(power.len())
            || bands.checked_mul(frames) != Some(into.len())
        {
            return Err("inconsistent mel matrix dimensions".to_owned());
        }
        if frames == 0 {
            return Ok(());
        }
        let size = |n: usize| i64::try_from(n).map_err(|error| error.to_string());
        let (bands, frames, bins) = (size(bands)?, size(frames)?, size(bins)?);
        // SAFETY: the three slice lengths match their matrix dimensions, checked above. Power is read transposed.
        unsafe {
            (self.0)(
                ROW_MAJOR,
                NO,
                TRANSPOSED,
                bands,
                frames,
                bins,
                1.0,
                filters.as_ptr(),
                bins,
                power.as_ptr(),
                bins,
                0.0,
                into.as_mut_ptr(),
                frames,
            );
        }
        Ok(())
    }
}
