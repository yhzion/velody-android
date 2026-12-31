//! Single-owner libtorch inference for the operator-selected local depth export.
#![allow(unsafe_code, reason = "trusted libtorch boundary in shim/depth.cpp")]

use libloading::Library;
use std::ffi::{CString, c_char, c_void};
use std::path::Path;
use std::ptr::NonNull;

type Open = unsafe extern "C" fn(*const c_char, i32) -> *mut c_void;
type Close = unsafe extern "C" fn(*mut c_void);
type Predict = unsafe extern "C" fn(*mut c_void, *mut f32, i64, i64, *mut f32) -> i32;

pub(super) struct Graph {
    _library: Library,
    model: NonNull<c_void>,
    close: Close,
    predict: Predict,
}

impl Drop for Graph {
    fn drop(&mut self) {
        // SAFETY: only this owner calls close, while the library is still loaded.
        unsafe { (self.close)(self.model.as_ptr()) }
    }
}

impl Graph {
    pub(super) fn load(folder: &Path) -> Result<Self, String> {
        if !folder.is_absolute() {
            return Err("VELODY_DEPTH_TORCH_DIR must be absolute".to_owned());
        }
        let file = CString::new(folder.join("depth.pt").as_os_str().as_encoded_bytes()).map_err(|_why| "invalid depth model path")?;
        let threads = i32::try_from(super::THREADS).map_err(|_why| "invalid depth thread count")?;
        let missing = |why: libloading::Error| format!("cannot load the depth library: {why}");
        // SAFETY: only a trusted startup setting selects this library; requests can never name it.
        let library = unsafe { Library::new(folder.join("libvelody_depth.so")) }.map_err(missing)?;
        // SAFETY: signatures match the C exports in shim/depth.cpp. The library outlives all calls.
        let open = *unsafe { library.get::<Open>(b"velody_depth_open") }.map_err(missing)?;
        // SAFETY: closes a handle returned by this same library.
        let close = *unsafe { library.get::<Close>(b"velody_depth_close") }.map_err(missing)?;
        // SAFETY: predict borrows a contiguous NCHW tensor and a separate output buffer for the call.
        let predict = *unsafe { library.get::<Predict>(b"velody_depth_predict") }.map_err(missing)?;
        // SAFETY: the file name is terminated and remains valid through open. No fallible setup follows allocation.
        let model = NonNull::new(unsafe { open(file.as_ptr(), threads) }).ok_or("cannot load the depth graph")?;
        Ok(Self { _library: library, model, close, predict })
    }

    pub(super) fn run(&mut self, width: u32, height: u32, input: &mut [f32]) -> Result<Vec<f32>, String> {
        let count = (width as usize).checked_mul(height as usize).ok_or("invalid depth dimensions")?;
        if count == 0 || count.checked_mul(3) != Some(input.len()) {
            return Err("invalid depth tensor".to_owned());
        }
        let mut result = vec![0.0; count];
        // SAFETY: both buffers have the checked dimensions and remain live throughout the synchronous call.
        let status =
            unsafe { (self.predict)(self.model.as_ptr(), input.as_mut_ptr(), i64::from(height), i64::from(width), result.as_mut_ptr()) };
        if status != 0 {
            return Err("depth prediction failed".to_owned());
        }
        Ok(result)
    }
}
