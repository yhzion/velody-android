//! The Python face of `velody-logic`: the file `backend/.native/<id>/velody_native.abi3.so` that `backend/velody_native.py` loads
//! as `_velody_native`, built by `tools/native/build.sh`.
//!
//! Every function is `guarded`: a panic inside comes out as `RuntimeError`, never as PyO3's `PanicException`, which
//! `except Exception` does not catch. An argument typed `Any` in Python is taken as `PyAny` and asked through Python's own
//! `bool()` and `str()`, so that their exceptions are the old ones. A `str` with lone surrogates is read lossy: each surrogate
//! becomes U+FFFD, which `re` and the regex crate both see as neither a word character nor a space.

use pyo3::{exceptions::PyRuntimeError, prelude::*};
use std::panic::{UnwindSafe, catch_unwind};

mod memory;

fn guarded<T>(part: &str, name: &str, body: impl FnOnce() -> PyResult<T> + UnwindSafe) -> PyResult<T> {
    catch_unwind(body)
        .unwrap_or_else(|_| Err(PyRuntimeError::new_err(format!("{part}.{name}: the Rust module failed; this is a bug in the port"))))
}

#[pymodule(name = "_velody_native")]
fn velody_native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("SOURCE_ID", env!("VELODY_SOURCE_ID"))?;
    memory::add_to(module)
}
