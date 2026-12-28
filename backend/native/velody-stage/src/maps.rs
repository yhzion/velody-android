//! S15, maps (`maps.py`): a true map with one place marked in its middle, laid together from the tiles of OpenStreetMap.
#![allow(dead_code, reason = "no look-up draws a map yet; S17 collects it and takes this line away")]

use crate::painter::{Fault, Studio, Tile, aside, rename, span, turn};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::fmt::Write as _;
use std::fs::{self, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout_at};
use velody_logic::py::{date, num, value};
use velody_logic::sys;
use velody_out::net::{Headers, StrangerMode, StrangerReq, stranger};
use velody_serve::{Cancel, until};

pub(crate) const CREDIT: &str = "© OpenStreetMap contributors";
/// px; it covers a phone in either posture with its names still large enough to be read.
const SIDE: i64 = 1024;
const TILE: i64 = 256;
/// Seconds for all tiles together.
const PATIENCE: f64 = 5.0;
/// Wikimedia turns away callers without an address.
const CALLER: &str = "velody/1.1 (https://github.com/yhzion/velody-android; personal assistant)";

/// `finder.store`: puts a file among the materials whole or not at all, also when two bring the same one. Blocks.
pub(crate) fn store(folder: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let (mut part, at) = tempfile::Builder::new().prefix(name).suffix(".part").tempfile_in(folder)?.keep().map_err(|why| why.error)?;
    part.write_all(data)?;
    drop(part);
    fs::set_permissions(&at, Permissions::from_mode(0o644))?;
    rename(&at, &folder.join(name))
}

/// The material key of the map around a point. Every month has its own edition, so that no file ever changes.
pub(crate) async fn paint(studio: &Studio, lat: &Value, lon: &Value, zoom: u32) -> Result<String, Fault> {
    let edition = date::strftime_system("%Y%m", sys::wall_secs()).map_err(|_why| Fault::Picture("no date".to_owned()))?;
    let mut key = "map-".to_owned();
    let named = format!("{edition} {zoom} {} {}", value::str(lat), value::str(lon));
    for byte in Sha1::digest(named.as_bytes()).iter().take(8) {
        // Writing to a `String` cannot fail.
        let _written = write!(key, "{byte:02x}");
    }
    key.push_str(".webp");
    if studio.places.materials.join(&key).is_file() {
        return Ok(key);
    }
    let (left, top) = corner(lat, lon, zoom)?;
    let across = 1_i64.checked_shl(zoom).filter(|across| *across > 0).ok_or_else(nowhere)?;
    let far = SIDE.saturating_sub(1);
    let columns = left.div_euclid(TILE)..=left.saturating_add(far).div_euclid(TILE);
    let rows = top.div_euclid(TILE)..=top.saturating_add(far).div_euclid(TILE);
    let spots: Vec<(i64, i64)> = columns.flat_map(|x| rows.clone().map(move |y| (x, y))).collect();
    // All are asked for at once, eight at a time; they are looked at in order, and the first that fails ends it all.
    let wanted = Cancel::new();
    let coming: Vec<_> = spots
        .iter()
        .map(|&(x, y)| {
            let (answer, coming) = oneshot::channel();
            let (studio, edition, turn, wanted) = (studio.clone(), edition.clone(), turn(&studio.process.carriers), wanted.clone());
            studio.process.tasks.clone().spawn("map tile", move |_stop| async move {
                // A tile that is not begun when the map is given up is not fetched.
                let _turn = until(&wanted, turn).await?;
                // Nobody waits for it when the map was given up.
                drop(answer.send(tile(&studio, &edition, zoom, x.rem_euclid(across), y).await));
                Ok(())
            });
            coming
        })
        .collect();
    let end = Instant::now().checked_add(span(PATIENCE)).ok_or_else(nowhere)?;
    let mut tiles = Vec::with_capacity(spots.len());
    for (&(x, y), coming) in spots.iter().zip(coming) {
        let picture = match timeout_at(end, coming).await {
            Ok(Ok(Ok(picture))) => picture,
            failed => {
                wanted.cancel();
                return Err(match failed {
                    Ok(Ok(Err(why))) => why,
                    Ok(_) => Fault::Service("a tile was given up".to_owned()),
                    Err(_) => Fault::Late("tiles"),
                });
            }
        };
        let at = (x.saturating_mul(TILE).saturating_sub(left), y.saturating_mul(TILE).saturating_sub(top));
        tiles.push(Tile { at, picture });
    }
    let webp = studio.darkroom(move |dark| dark.map(tiles)).await?;
    let (folder, name) = (studio.places.materials.clone(), key.clone());
    aside(move || store(&folder, &name, &webp)).await??;
    Ok(key)
}

fn nowhere() -> Fault {
    Fault::Picture("no such place on a map".to_owned())
}

/// The pixel of the world at the board's upper left corner.
fn corner(lat: &Value, lon: &Value, zoom: u32) -> Result<(i64, i64), Fault> {
    let number = |at: &Value| value::number(at).ok_or_else(nowhere);
    let (lat, lon) = (number(lat)?, number(lon)?);
    let across = f64::from(zoom).exp2();
    let pixel = |x: f64| num::round(x).ok().and_then(|x| i64::try_from(x).ok()).ok_or_else(nowhere);
    let left = pixel((lon + 180.0) / 360.0 * across * TILE as f64)?;
    let top = pixel((1.0 - lat.to_radians().tan().asinh() / std::f64::consts::PI) / 2.0 * across * TILE as f64)?;
    let half = SIDE >> 1;
    Ok((left.saturating_sub(half), top.saturating_sub(half)))
}

/// One tile as it was published, kept among the materials.
async fn tile(studio: &Studio, edition: &str, zoom: u32, x: i64, y: i64) -> Result<Vec<u8>, Fault> {
    let name = format!("tile-{edition}-{zoom}-{x}-{y}.png");
    let file = studio.places.materials.join(&name);
    if !file.is_file() {
        let mut headers = Headers::default();
        headers.set("User-Agent", CALLER);
        let answer = stranger(StrangerReq {
            mode: StrangerMode::Finder,
            url: format!("https://tile.openstreetmap.org/{zoom}/{x}/{y}.png").into(),
            headers,
            body: None,
            timeout_s: PATIENCE,
            limit: 60_000_000,
            into: None,
        })
        .await?;
        let data = answer.body.unwrap_or_default();
        let (folder, name) = (studio.places.materials.clone(), name.clone());
        aside(move || store(&folder, &name, &data)).await??;
    }
    let picture = aside(move || fs::read(file)).await??;
    studio.darkroom(move |dark| dark.check_tile(&picture).map(|()| picture)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_corner_of_a_board_is_where_python_puts_it() {
        assert_eq!(corner(&json!(37.5665), &json!(126.978), 16).ok(), Some((14_305_700, 6_496_503)));
    }
}
