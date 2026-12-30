use std::path::Path;
use velody_align::{BeatTracker, Error};

#[test]
fn rejects_relative_model_roots() {
    assert!(matches!(BeatTracker::load(Path::new(".")), Err(Error::InvalidInput(_))));
}

#[test]
fn missing_front_end_does_not_load_a_model_from_elsewhere() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-such-export");
    assert!(matches!(BeatTracker::load(&dir), Err(Error::Missing(path)) if path == dir.join("mel.pt")));
}
