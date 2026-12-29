//! `Image.save` as whoever keeps or sends a picture calls it.

use crate::{Picture, Result, jpeg, png, webp};

/// `save(.., "WEBP", quality=quality)` of an `RGB` picture.
pub fn encode_webp(pic: &Picture, quality: f32) -> Result<Vec<u8>> {
    webp::write(pic, quality, false)
}

/// `save(.., "WEBP", lossless=True)` with Pillow's default effort and method.
pub fn encode_webp_lossless(pic: &Picture) -> Result<Vec<u8>> {
    webp::encode(pic, 80.0, false, true)
}

/// `save(.., "PNG")` of an `L`, `RGB` or `RGBA` picture without a colour profile.
pub fn encode_png(pic: &Picture) -> Result<Vec<u8>> {
    png::write(pic, None)
}

/// `save(.., "JPEG", quality=quality)` of an `RGB` picture.
pub fn encode_jpeg(pic: &Picture, quality: i32) -> Result<Vec<u8>> {
    jpeg::write(pic, quality, None)
}
