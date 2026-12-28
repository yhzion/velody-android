//! `Image.save` as whoever keeps or sends a picture calls it.

use crate::{Picture, Result, jpeg, webp};

/// `save(.., "WEBP", quality=quality)` of an `RGB` picture.
pub fn encode_webp(pic: &Picture, quality: f32) -> Result<Vec<u8>> {
    webp::write(pic, quality, false)
}

/// `save(.., "JPEG", quality=quality)` of an `RGB` picture.
pub fn encode_jpeg(pic: &Picture, quality: i32) -> Result<Vec<u8>> {
    jpeg::write(pic, quality, None)
}
