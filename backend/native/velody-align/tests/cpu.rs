//! `tools/ears-model/probe.sh` supplies the local runtime and the eager reference arrays.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use velody_align::{Ear, Error, WIDTH};

#[test]
fn missing_runtime() {
    let absent = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-such-installation");
    assert!(matches!(Ear::load(&absent), Err(Error::Library { path, .. }) if path == absent.join("libvelody_align.so")));
}

fn floats(path: &Path) -> std::io::Result<Vec<f32>> {
    let bytes = fs::read(path)?;
    let (all, tail) = bytes.as_chunks::<4>();
    assert!(tail.is_empty());
    Ok(all.iter().copied().map(f32::from_ne_bytes).collect())
}

fn compare(name: &str, expected: &[f32], actual: &[f32], tolerance: f32) -> std::io::Result<()> {
    assert!(!expected.is_empty());
    assert_eq!(expected.len(), actual.len());
    let mut max = 0.0_f32;
    for (a, b) in expected.iter().zip(actual) {
        assert!(a.is_finite() && b.is_finite());
        max = max.max((a - b).abs());
    }
    writeln!(std::io::stdout(), "{name} values={} max_abs={max:e}", actual.len())?;
    assert!(max <= tolerance, "{name}: max_abs={max:e}");
    Ok(())
}

#[test]
#[ignore = "needs local exports and the synthetic reference from tools/ears-model/probe.sh"]
fn eager_cpu() -> Result<(), Box<dyn std::error::Error>> {
    let native = PathBuf::from(std::env::var_os("ALIGN_PROBE").expect("probe directory"));
    let missing = native.join("missing");
    assert!(matches!(Ear::load(&missing), Err(Error::Missing(path)) if path == missing.join("align/demucs.pt")));
    assert!(matches!(Ear::load(&native.join("broken")), Err(Error::Model(_))));
    let mut ear = Ear::load(&native)?;
    assert!(matches!(ear.isolate(&[]), Err(Error::InvalidInput(_))));
    assert!(matches!(ear.sounds(&[1.0], &[]), Err(Error::InvalidInput(_))));
    let input = floats(&native.join("stereo"))?;
    let (stereo, tail) = input.as_chunks::<2>();
    assert!(tail.is_empty());
    let mono = floats(&native.join("mono"))?;
    let expected = floats(&native.join("voice"))?;
    let log = floats(&native.join("log"))?;
    let prob = floats(&native.join("prob"))?;
    let step = fs::read_to_string(native.join("step"))?.parse::<f64>()?;
    for pass in 1..=2 {
        let voice = ear.isolate(stereo)?;
        compare("voice", &expected, &voice, 1e-6)?;
        let sounds = ear.sounds(&voice, &mono)?;
        assert_eq!(sounds.step, step);
        writeln!(std::io::stdout(), "pass={pass} log=[{}, {WIDTH}] step={step}", sounds.log.len())?;
        compare("log", &log, sounds.log.as_flattened(), 1e-4)?;
        let (actual, unlikely) = ear.probabilities(&sounds)?;
        compare("prob", &prob, &actual, 1e-5)?;
        assert!((unlikely - (-7_f32).exp()).abs() < 1e-9);
    }
    Ok(())
}
