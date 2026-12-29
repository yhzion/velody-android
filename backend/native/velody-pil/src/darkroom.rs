//! The pixel work of the stage, one function for each thing the Python does with PIL and numpy: `painter.py`,
//! `solids.py`, `maps.py`, `surfaces.py` and `postcard.py`. All of it blocks.

use crate::open::{self, Kind, Source};
use crate::paste::paste_into;
use crate::{Mode, Picture, PilError, Result, convert, draw, exif, geometry, jpeg, numpy, png, resize, thumbnail, webp};
use std::path::Path;

/// The most pixels of a map tile (`finder.opened`).
const MOST_TILE: u64 = 50_000_000;
/// The widest a cut-out thing is (`solids.WIDEST`).
const WIDEST: f64 = 1024.0;
/// The side of a map and of one of its tiles.
const MAP: u32 = 1024;

/// What is done to a painted picture before it is published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// As it was painted.
    Picture,
    /// The thing lifted off its grey ground.
    Cut,
    /// Without its edge (`postcard.endless`).
    Endless,
    /// A surface that repeats without a seam (`surfaces.seamless`).
    Tile { brushed: bool },
}

/// What `solids.cut_out` finds in a photo.
pub enum Thing {
    /// Cut out already: the finished PNG of it.
    Ready(Vec<u8>),
    /// Still in its picture: the PNG that the maker is to cut.
    Whole(Vec<u8>),
}

fn file(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|why| PilError::Io(why.kind()))
}

fn opened(path: &Path) -> Result<Source> {
    open::open(&file(path)?)
}

/// `ImageOps.exif_transpose`, of a picture that is converted already: a turn moves whole pixels.
fn turned(pic: Picture, turn: Option<geometry::TransposeOp>) -> Result<Picture> {
    match turn {
        Some(op) => geometry::transpose(&pic, op),
        None => Ok(pic),
    }
}

/// `painter.sized`: width and height after the turn the tags ask for. The whole picture is read, as there, so that a
/// broken one is refused here.
pub fn size(picture: &Path) -> Result<(u32, u32)> {
    let source = opened(picture)?;
    Ok(match exif::turn(&source.meta)? {
        Some(op) if op.swaps() => (source.height, source.width),
        _ => (source.width, source.height),
    })
}

/// `painter.paint`: what was painted, lifted or finished, as the WebP that is published.
pub fn finish(raw: &Path, look: Look) -> Result<Vec<u8>> {
    let source = opened(raw)?;
    let image = match look {
        Look::Cut => numpy::lift(four_bands(source)?)?,
        Look::Picture => source.into_rgb()?,
        Look::Endless => numpy::endless(&source.into_rgb()?)?,
        Look::Tile { brushed } => numpy::seamless(&source.into_rgb()?, brushed)?,
    };
    let quality = if matches!(look, Look::Tile { .. }) { 92.0 } else { 88.0 };
    webp::write(&image, quality, false)
}

/// The array that `lift` reads: it can be made of four bands only, whatever they mean.
fn four_bands(source: Source) -> Result<Picture> {
    match source.kind {
        Kind::Rgba | Kind::Cmyk => Picture::new(Mode::RGBA, source.width, source.height, source.data),
        Kind::Bit | Kind::L | Kind::La | Kind::P | Kind::Rgb | Kind::I16 => Err(PilError::BadMode),
    }
}

fn alphas(pic: &Picture) -> impl Iterator<Item = u8> {
    pic.data.as_chunks::<4>().0.iter().map(|pixel| pixel[3])
}

/// `painter.cut`: whether a photo has a see-through ground already. One without transparency is not read further than its
/// head.
pub fn cut_already(photo: &Path) -> Result<bool> {
    let data = file(photo)?;
    if !open::header(&data)?.has_transparency() {
        return Ok(false);
    }
    Ok(alphas(&open::open(&data)?.into_rgba()?).any(|alpha| alpha == 0))
}

/// `painter.cut`: the thing that `raw` shows, trimmed, as WebP with the colours under it; none when there is no thing, or
/// nothing around it.
pub fn trim(raw: &Path) -> Result<Option<Vec<u8>>> {
    let source = opened(raw)?;
    if !matches!(source.kind, Kind::Rgba | Kind::La) {
        return Err(PilError::BadMode);
    }
    let pic = source.into_rgba()?;
    let solid = alphas(&pic).filter(|&alpha| alpha > 128).count();
    let share = solid as f64 / (u64::from(pic.width) * u64::from(pic.height)) as f64;
    if !(0.03 < share && share < 0.97) {
        return Ok(None);
    }
    webp::write(&numpy::trimmed(pic)?, 90.0, true).map(Some)
}

/// `solids.person`: the small JPEG that a model looks at.
pub fn glimpse(photo: &Path) -> Result<Vec<u8>> {
    let mut source = opened(photo)?;
    let turn = exif::turn(&source.meta)?;
    let comment = source.meta.comment.take();
    let small = turned(source.into_rgb()?, turn)?;
    let small = thumbnail(&small, (640.0, 640.0), "BICUBIC", Some(2.0))?;
    jpeg::write(&small, 85, comment.as_deref())
}

/// `picture.thumbnail((side, side))` of a picture that is let go of when it is made smaller.
fn fitted(pic: Picture, side: f64) -> Result<Picture> {
    if side >= f64::from(pic.width) && side >= f64::from(pic.height) {
        return Ok(pic);
    }
    thumbnail(&pic, (side, side), "BICUBIC", Some(2.0))
}

/// There is a thing when half a hundredth of the picture is more solid than not.
fn holds_a_thing(pic: &Picture) -> Result<()> {
    let solid = alphas(pic).filter(|&alpha| alpha >= 128).count();
    if (solid as f64) < 0.005 * f64::from(pic.width) * f64::from(pic.height) {
        return Err(PilError::NoThing);
    }
    Ok(())
}

/// `solids.cut_out`, its first half. A picture that is cut out already is taken as it is.
pub fn thing(photo: &Path) -> Result<Thing> {
    let mut source = opened(photo)?;
    let turn = exif::turn(&source.meta)?;
    let icc = source.meta.icc.take();
    let picture = fitted(turned(source.into_rgba()?, turn)?, 2.0 * WIDEST)?;
    let clear = alphas(&picture).filter(|&alpha| alpha < 16).count();
    if (clear as f64) < 0.05 * f64::from(picture.width) * f64::from(picture.height) {
        return png::write(&picture, icc.as_deref()).map(Thing::Whole);
    }
    holds_a_thing(&picture)?;
    let picture = fitted(numpy::trimmed(picture)?, WIDEST)?;
    png::write(&picture, icc.as_deref()).map(Thing::Ready)
}

/// `solids.cut_out`, what follows the maker's cut: `raw` lifted and trimmed, as PNG.
pub fn lifted_thing(raw: &Path) -> Result<Vec<u8>> {
    let picture = opened(raw)?.into_rgba()?;
    holds_a_thing(&picture)?;
    let picture = fitted(numpy::lift(picture)?, WIDEST)?;
    png::write(&picture, None)
}

/// `maps._tile`: whether these bytes are a picture that may be opened (`finder.opened`).
pub fn check_tile(tile: &[u8]) -> Result<()> {
    let head = open::header(tile)?;
    if u64::from(head.width) * u64::from(head.height) > MOST_TILE {
        return Err(PilError::TooLarge);
    }
    Ok(())
}

/// The blue dot of a phone's map, drawn large and made small so that its edge is smooth.
fn dot() -> Result<Picture> {
    let mut large = Picture::zeros(Mode::RGBA, 320, 320)?;
    for (radius, colour) in [(156, [26, 115, 232, 60]), (60, [255; 4]), (44, [26, 115, 232, 255])] {
        draw::disc(&mut large, (160, 160), radius, &colour);
    }
    resize(&large, (80, 80), "LANCZOS", None, None)
}

/// `maps.paint`: the tiles, each with the place of its corner on the board, laid together with the mark in the middle, as
/// WebP.
pub fn map<'a>(tiles: impl IntoIterator<Item = ((i64, i64), &'a [u8])>) -> Result<Vec<u8>> {
    let mut board = Picture::zeros(Mode::RGB, MAP, MAP)?;
    let place = |at: i64| i32::try_from(at).map_err(|_error| PilError::BadValue);
    for ((left, top), data) in tiles {
        check_tile(data)?;
        let tile = open::open(data)?.into_rgb()?;
        paste_into(&mut board, &tile, (place(left)?, place(top)?), None)?;
    }
    let dot = dot()?;
    let mask = convert::band(&dot, 3)?;
    let middle = (MAP as i32 - 80) / 2;
    paste_into(&mut board, &convert::convert(&dot, Mode::RGB)?, (middle, middle), Some(&mask))?;
    webp::write(&board, 90.0, false)
}
