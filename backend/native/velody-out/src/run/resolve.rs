use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::spec::{Actor, OutError, validate_os};
use super::sys;

#[derive(Default)]
pub struct ResolveSpec {
    pub env_var: Option<String>,
    pub names: Vec<String>,
    pub extra_dirs: Vec<PathBuf>,
    pub home_glob: Option<String>,
    pub fallback: Option<PathBuf>,
}

pub fn resolve(spec: &ResolveSpec) -> Result<Option<PathBuf>, OutError> {
    let actor = Actor { shape: "run.resolve", program: "lookup program" };
    lookup(spec).map_err(|e| actor.error(e))
}

fn lookup(spec: &ResolveSpec) -> Result<Option<PathBuf>, OutError> {
    let strings = [&spec.env_var, &spec.home_glob].into_iter().filter_map(Option::as_deref).chain(spec.names.iter().map(String::as_str));
    for value in strings {
        validate_os(OsStr::new(value))?;
    }
    for path in spec.extra_dirs.iter().chain(spec.fallback.iter()) {
        validate_os(path.as_os_str())?;
    }
    if let Some(path) = spec.env_var.as_ref().and_then(std::env::var_os).filter(|v| !v.is_empty()) {
        return Ok(Some(path.into()));
    }
    let path = std::env::var_os("PATH");
    for name in &spec.names {
        if let Some(found) = which(name, sys::search_path(path.as_deref())) {
            return Ok(Some(found));
        }
    }
    if let Some(name) = spec.names.first()
        && let Some(found) = which(name, spec.extra_dirs.iter())
    {
        return Ok(Some(found));
    }
    if let (Some(pattern), Some(home)) = (&spec.home_glob, std::env::var_os("HOME"))
        && !pattern.is_empty()
    {
        if Path::new(pattern).is_absolute() {
            return Err(OutError::InvalidArg);
        }
        let home = home.to_str().ok_or(OutError::InvalidArg)?;
        let pattern = Path::new(&glob::Pattern::escape(home)).join(pattern);
        let pattern = pattern.to_str().ok_or(OutError::InvalidArg)?;
        let opts = glob::MatchOptions { require_literal_leading_dot: false, ..glob::MatchOptions::new() };
        let mut best = None;
        for file in glob::glob_with(pattern, opts).map_err(|_bad_pattern| OutError::InvalidArg)? {
            let file = file.map_err(|e| OutError::Spawn(e.into()))?;
            if best.as_ref().is_none_or(|prev| &file > prev) {
                best = Some(file);
            }
        }
        if best.is_some() {
            return Ok(best);
        }
    }
    Ok(spec.fallback.clone())
}

fn which(name: &str, dirs: impl IntoIterator<Item = impl AsRef<Path>>) -> Option<PathBuf> {
    if name.contains('/') {
        return sys::executable(Path::new(name)).then(|| name.into());
    }
    if name.is_empty() {
        return None;
    }
    dirs.into_iter().map(|p| p.as_ref().join(name)).find(|path| sys::executable(path))
}
