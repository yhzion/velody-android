//! The acceptance fixture's state; this module is absent from a normal build.
use std::env;
use std::path::PathBuf;

pub fn apps(device: &str) -> bool {
    !device.is_empty() && env::var("VELODY_TEST_APPS").is_ok_and(|name| name == device)
}

pub fn casting() -> bool {
    env::var_os("VELODY_TEST_CASTING").is_some_and(|value| !value.is_empty())
}

pub fn cover(title: &str, artist: &str) -> Option<PathBuf> {
    let title: String = title.trim().chars().take(200).collect();
    let artist: String = artist.trim().chars().take(200).collect();
    (title.len() == 200 && title.bytes().all(|byte| byte == b'T') && artist == "A")
        .then(|| super::nonempty_path("VELODY_TEST_COVER"))
        .flatten()
}

pub fn painting(name: &str) -> bool {
    !name.is_empty() && env::var("VELODY_TEST_PAINTING").is_ok_and(|names| names.split(',').any(|item| item == name))
}

pub fn mountinfo() -> Option<PathBuf> {
    super::nonempty_path("VELODY_TEST_MOUNTINFO")
}
