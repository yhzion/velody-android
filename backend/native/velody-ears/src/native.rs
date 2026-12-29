//! The native code is loaded when a program starts and never linked when it is built: a build needs no model runtime and no
//! graphics card, and a machine that lacks one is told what to run. `tools/ears/build.sh` puts the libraries in [`dir`].
#![allow(unsafe_code, reason = "a shared library is loaded and its C functions are looked up")]

use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};

use velody_logic::sys;

/// Why a program cannot listen on this machine.
#[derive(Debug)]
pub enum Missing {
    /// A library of `tools/ears/build.sh` is not there or does not load.
    Library { path: PathBuf, why: String },
    /// The library is older or newer than the program.
    Symbol { path: PathBuf, symbol: &'static str, why: String },
    /// A model has not been fetched.
    Weights(PathBuf),
}

impl std::fmt::Display for Missing {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Library { path, why } => {
                write!(out, "the native library {} does not load ({why}); tools/ears/build.sh puts it there", path.display())
            }
            Self::Symbol { path, symbol, why } => {
                write!(out, "{} has no {symbol} ({why}); tools/ears/build.sh builds it anew", path.display())
            }
            Self::Weights(path) => write!(out, "the model is not there: {}", path.display()),
        }
    }
}

impl std::error::Error for Missing {}

/// Where the libraries lie: `VELODY_EARS_NATIVE`, else `~/.local/share/velody/native/ears`.
#[must_use]
pub fn dir() -> PathBuf {
    sys::env_var("VELODY_EARS_NATIVE").map_or_else(|_unset| sys::home_dir().join(".local/share/velody/native/ears"), PathBuf::from)
}

/// `path`, or the word that the model is not there.
///
/// # Errors
/// [`Missing::Weights`].
pub fn weights(path: &Path) -> Result<&Path, Missing> {
    if path.exists() { Ok(path) } else { Err(Missing::Weights(path.to_owned())) }
}

/// A loaded library. It stays loaded to the end of the program, so what is looked up in it stays good.
pub struct Library {
    loaded: &'static libloading::Library,
    path: PathBuf,
}

/// `lib<name>.so` of [`dir`].
///
/// # Errors
/// [`Missing::Library`].
pub fn open(name: &str) -> Result<Library, Missing> {
    let path = dir().join(format!("lib{name}.so"));
    // SAFETY: only libraries that `tools/ears/build.sh` made are loaded; their initialisers are those of the model runtimes.
    let loaded = unsafe { libloading::Library::new(&path) };
    match loaded {
        Ok(loaded) => Ok(Library { loaded: Box::leak(Box::new(loaded)), path }),
        Err(why) => Err(Missing::Library { why: why.to_string(), path }),
    }
}

impl Library {
    /// The C function (or other symbol) of this name.
    ///
    /// # Safety
    /// `T` must be the type of the symbol as the library defines it.
    ///
    /// # Errors
    /// [`Missing::Symbol`].
    pub unsafe fn symbol<T: Copy>(&self, name: &'static str) -> Result<T, Missing> {
        // SAFETY: the caller says what the symbol is.
        let found = unsafe { self.loaded.get::<T>(name.as_bytes()) };
        match found {
            Ok(found) => Ok(*found),
            Err(why) => Err(Missing::Symbol { path: self.path.clone(), symbol: name, why: why.to_string() }),
        }
    }
}

/// What a shim says went wrong: a NUL-ended text that it owns until its next call on the same thread.
///
/// # Safety
/// `text` is null or points at a NUL-ended text that lives through this call.
#[must_use]
pub unsafe fn said(text: *const c_char) -> String {
    if text.is_null() {
        return "the native library says nothing of why".to_owned();
    }
    // SAFETY: not null, and the caller says it is NUL-ended.
    let text = unsafe { CStr::from_ptr(text) };
    text.to_string_lossy().into_owned()
}
