use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::arrays::Array;
use std::path::Path;
use std::sync::LazyLock;
use velody_align::Roots;
use velody_logic::analyze;

fn roots(samples: &mut [f32]) -> Result<(), NotAsked> {
    static TORCH: LazyLock<Option<Result<Roots, velody_align::Error>>> =
        LazyLock::new(|| std::env::var_os("VELODY_ALIGN_DIR").map(|directory| Roots::load(Path::new(&directory))));
    if let Some(kernel) = TORCH.as_ref() {
        return kernel.as_ref().map_err(|e| NotAsked(e.to_string()))?.apply(samples).map_err(|e| NotAsked(e.to_string()));
    }
    // The portable case corpus runs without libtorch. Exact CPU comparisons explicitly select the native installation.
    for value in samples {
        *value = value.sqrt();
    }
    Ok(())
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let signal = |at, label| {
        let array = Array::read(args.arg(at, label, None).ok_or_else(|| NotAsked(format!("no {label}")))?)?;
        if array.dtype != "float32" || array.shape.len() != 1 {
            return Err(NotAsked(format!("expected one row of float32 for {label}")));
        }
        Ok(array.data.into_iter().map(|v| v as f32).collect::<Vec<_>>())
    };
    let values = match name {
        "level" => analyze::level(signal(0, "x")?),
        "loudness" => match analyze::loudness(&signal(0, "wave")?, args.read(1, "hop", None)?, roots) {
            Ok(values) => Ok(values),
            Err(analyze::LoudnessError::Input(fault)) => Err(fault),
            Err(analyze::LoudnessError::Kernel(error)) => return Err(error),
        },
        "pulse" => {
            return match analyze::pulse(&signal(0, "beat")?, &signal(1, "downbeat")?) {
                Ok(result) => got(result),
                Err(error) => Ok(Answer::Raises(error.name())),
            };
        }
        _ => return Err(NotAsked(format!("not ported: {name}"))),
    };
    match values {
        Ok(row) => got(Array::new("float32", &[row.len()], row.into_iter().map(f64::from)).value()),
        Err(error) => Ok(Answer::Raises(error.name())),
    }
}
