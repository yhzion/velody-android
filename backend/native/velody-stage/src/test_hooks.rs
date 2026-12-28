//! The acceptance fixture's state; this module is absent from a normal build.
use crate::state::Stage;
use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::watch;
use velody_logic::sys;

/// Puts into the stage what the judge says is there: a page beside the app, a cover, pictures that are never done. The
/// caller holds what is returned for as long as it serves: a picture whose maker is gone counts as given up.
pub(crate) fn seed(stage: &mut Stage) -> Vec<watch::Sender<Option<Result<(), Arc<str>>>>> {
    if let Ok(device) = sys::env_var("VELODY_TEST_APPS")
        && !device.is_empty()
    {
        stage.session(&device).borrow_mut().apps = 1;
    }
    if let Some(cover) = crate::config::nonempty_path("VELODY_TEST_COVER") {
        let asked = ("T".repeat(200), "A".to_owned());
        stage.sleeves.insert(asked, watch::channel(Some(Ok(Some(cover)))).1);
    }
    let mut never = Vec::new();
    for name in sys::env_var("VELODY_TEST_PAINTING").unwrap_or_default().split(',').filter(|name| !name.is_empty()) {
        let (maker, job) = watch::channel(None);
        stage.painting.borrow_mut().insert(name.to_owned(), job);
        never.push(maker);
    }
    never
}

pub(crate) fn casting() -> bool {
    env::var_os("VELODY_TEST_CASTING").is_some_and(|value| !value.is_empty())
}

pub(crate) fn mountinfo() -> Option<PathBuf> {
    crate::config::nonempty_path("VELODY_TEST_MOUNTINFO")
}
