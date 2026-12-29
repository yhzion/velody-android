//! The checks of a premium stage's request, from `backend/stage/premium_build.py`: what a request may say beyond its
//! manifest, whether a calibration can be read, and where the candidate of an edition lies. Reading the files, measuring and
//! keeping what comes of it is the program's (`velody-work premium-build`).

use crate::editions::{self, Error, Manifest, fields, nonempty, one_of, refused, rows};
use crate::py::value;
use serde_json::Value;
use std::fmt;
use std::path::{Path, PathBuf};

/// The stages of what stands in the way, in the order in which they are to be settled.
pub const STAGES: [&str; 9] = ["request", "evidence", "source", "recovery", "package", "reference", "camera", "review", "approval"];
/// What is left to do for a candidate.
pub const WAITING: [&str; 2] = ["review", "approval"];

/// Where the candidate of an edition of a recording lies in the private `folder`.
#[must_use]
pub fn home(folder: &Path, recording: &str, edition: &str) -> PathBuf {
    let mark = editions::sha(format!("{recording}\0{edition}").as_bytes());
    folder.join("prepared").join(mark.get(..16).unwrap_or(&mark))
}

/// A calibration is one marking of the floor or a list of them, each of nothing but `t`, `points` and `homography`, and a
/// `t` is a finite number. Whether the marks fit is formation's.
pub fn check_calibration(told: &Value, what: fmt::Arguments<'_>) -> Result<(), Error> {
    calibration(told, what, &value::repr)
}

fn calibration(told: &Value, what: fmt::Arguments<'_>, repr: &dyn Fn(&Value) -> String) -> Result<(), Error> {
    let ones = if told.is_object() { std::slice::from_ref(told) } else { rows(told, what)? };
    for one in ones {
        fields(one, &[], &["t", "points", "homography"], what)?;
        if let Some(t) = one.get("t").filter(|t| !t.is_null())
            && !t.as_f64().is_some_and(f64::is_finite)
        {
            return Err(refused(format_args!("{what}: t {}", repr(t))));
        }
    }
    Ok(())
}

/// What the request says of one source that shows people, checked against its manifest.
pub struct Requested<'a> {
    pub id: &'a str,
    /// The number of a track, as it is written, and who that is.
    pub tracks: Vec<(&'a str, &'a str)>,
    pub mirrored: bool,
    pub calibration: Option<&'a Value>,
    pub video: Option<PathBuf>,
    pub archive: Option<PathBuf>,
}

/// The manifest of a request and the sources it names with their files, or why the request makes no sense. `archives`
/// (id, file) go before those of the request. `inside` names a file of the private folder, or says why it is none.
pub fn asked<'a>(
    request: &'a Value,
    source: &str,
    archives: &'a [(String, String)],
    mut inside: impl FnMut(&str) -> Result<PathBuf, Error>,
) -> Result<(Manifest, Vec<Requested<'a>>), Error> {
    fields(request, &["manifest", "sources"], &["sections", "views", "discover"], format_args!("request"))?;
    let told = request.get("manifest").ok_or(Error::Key)?;
    let repr = |field: &Value| crate::py::json::field_repr(source, request, field);
    let manifest = editions::check_with(told, &repr)?;
    let items = |of: &'a Value, key: &str| of.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let known: Vec<(&str, &str)> =
        items(told, "sources").iter().filter_map(|source| Some((source.get("id")?.as_str()?, source.get("type")?.as_str()?))).collect();
    let members = told.get("roster").map_or(&[][..], |roster| items(roster, "members"));
    let cast: Vec<&str> = members.iter().filter_map(|member| member.get("id")?.as_str()).collect();
    let mut asked: Vec<Requested<'a>> = Vec::new();
    for source in rows(request.get("sources").ok_or(Error::Key)?, format_args!("requested sources"))? {
        let may = ["video", "archive", "tracks", "mirrored", "calibration"];
        fields(source, &["id"], &may, format_args!("requested source"))?;
        let open: Vec<&str> = known.iter().map(|(id, _)| *id).filter(|id| !asked.iter().any(|taken| taken.id == *id)).collect();
        let id = one_of(source.get("id").ok_or(Error::Key)?, &open, format_args!("requested source"), &repr)?;
        let what = format_args!("requested source {id}");
        let kind = known.iter().find(|(known, _)| *known == id).map(|(_, kind)| *kind).ok_or(Error::Key)?;
        if !editions::PICTURES.contains(&kind) {
            return Err(refused(format_args!("{what}: {kind} shows nobody")));
        }
        let number = |track: &str| track.starts_with(|c: char| ('1'..='9').contains(&c)) && track.bytes().all(|c| c.is_ascii_digit());
        let tracks = match source.get("tracks").filter(|tracks| value::truthy(tracks)) {
            None => None,
            Some(tracks) => Some(
                tracks
                    .as_object()
                    .filter(|tracks| tracks.keys().all(|track| number(track)))
                    .ok_or_else(|| refused(format_args!("{what}: tracks")))?,
            ),
        };
        let tracks: Vec<(&str, &str)> = tracks
            .into_iter()
            .flatten()
            .map(|(track, who)| Ok((track.as_str(), one_of(who, &cast, what, &repr)?)))
            .collect::<Result<_, Error>>()?;
        let mirrored = match source.get("mirrored") {
            None => false,
            Some(Value::Bool(mirrored)) => *mirrored,
            Some(_) => return Err(refused(format_args!("{what}: mirrored"))),
        };
        let calibration = source.get("calibration").filter(|told| !told.is_null());
        if let Some(told) = calibration {
            self::calibration(told, format_args!("{what} calibration"), &repr)?;
        }
        let mut file = |key: &str| {
            let Some(name) = source.get(key).filter(|name| !name.is_null()) else { return Ok(None) };
            let name = nonempty(name, format_args!("{what} {key}"))?;
            if Path::new(name).is_absolute() {
                return Err(refused(format_args!("{what}: {key} is not named from the folder")));
            }
            inside(name).map(Some)
        };
        let video = file("video")?;
        let archive = file("archive")?;
        asked.push(Requested { id, tracks, mirrored, calibration, video, archive });
    }
    for (name, file) in archives {
        let ids: Vec<&str> = asked.iter().map(|source| source.id).collect();
        if !ids.contains(&name.as_str()) {
            let mut known = ids;
            known.sort_unstable();
            let name = crate::py::text::repr_str(name);
            return Err(refused(format_args!("archive: {name} is none of {}", known.join(", "))));
        }
        let file = inside(file)?;
        if let Some(source) = asked.iter_mut().find(|source| source.id == name) {
            source.archive = Some(file);
        }
    }
    Ok((manifest, asked))
}
