use pyo3::{exceptions::PyImportError, prelude::*};
use std::{panic::AssertUnwindSafe, sync::LazyLock};
use velody_logic::memory::Patterns;

use crate::guarded;

const PART: &str = "memory";

fn patterns() -> PyResult<&'static Patterns> {
    static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);
    PATTERNS.as_ref().map_err(|wrong| PyImportError::new_err(format!("_velody_native.{PART}: {wrong}")))
}

#[pyfunction]
fn is_secret(text: &Bound<'_, PyAny>) -> PyResult<bool> {
    guarded(
        PART,
        "is_secret",
        AssertUnwindSafe(|| {
            if !text.is_truthy()? {
                return Ok(false);
            }
            Ok(patterns()?.is_secret(&text.str()?.to_string_lossy()))
        }),
    )
}

pub(crate) fn add_to(module: &Bound<'_, PyModule>) -> PyResult<()> {
    patterns()?;
    let part = PyModule::new(module.py(), "_velody_native.memory")?;
    part.add_function(wrap_pyfunction!(is_secret, &part)?)?;
    module.add(PART, part)
}
