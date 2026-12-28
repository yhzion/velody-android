//! Decoders matching Pillow's defaults: PNG (8-bit), JPEG through
//! libjpeg-turbo with accurate DCT and fancy upsampling, and WebP through
//! libwebp with the `AnimDecoder` mode rule.

use super::{Mode, Picture, PilError, Result};

pub fn decode_png(data: &[u8]) -> Result<Picture> {
    let decoder = png::Decoder::new(std::io::Cursor::new(data));
    let mut reader = decoder.read_info().map_err(|_error| PilError::Decode)?;
    let info = reader.info();
    if info.bit_depth != png::BitDepth::Eight {
        return Err(PilError::Decode);
    }
    let mode = match info.color_type {
        png::ColorType::Grayscale => Mode::L,
        png::ColorType::Rgb => Mode::RGB,
        png::ColorType::Rgba => Mode::RGBA,
        png::ColorType::Indexed | png::ColorType::GrayscaleAlpha => {
            return Err(PilError::Decode);
        }
    };
    let (width, height) = (info.width, info.height);
    let mut buf = vec![0u8; reader.output_buffer_size().ok_or(PilError::Decode)?];
    reader.next_frame(&mut buf).map_err(|_error| PilError::Decode)?;
    Picture::new(mode, width, height, buf)
}

pub fn decode_jpeg(data: &[u8]) -> Result<Picture> {
    let mut decomp = turbojpeg::Decompressor::new().map_err(|_error| PilError::Decode)?;
    decomp.set_fast_upsample(false).map_err(|_error| PilError::Decode)?;
    let header = decomp.read_header(data).map_err(|_error| PilError::Decode)?;
    let (mode, format) = match header.colorspace {
        turbojpeg::Colorspace::Gray => (Mode::L, turbojpeg::PixelFormat::GRAY),
        turbojpeg::Colorspace::YCbCr => (Mode::RGB, turbojpeg::PixelFormat::RGB),
        turbojpeg::Colorspace::RGB | turbojpeg::Colorspace::CMYK | turbojpeg::Colorspace::YCCK => {
            return Err(PilError::Decode);
        }
    };
    let mut buf = vec![0u8; header.width * header.height * mode.bands()];
    let image =
        turbojpeg::Image { pixels: &mut buf[..], width: header.width, pitch: header.width * mode.bands(), height: header.height, format };
    decomp.decompress(data, image).map_err(|_error| PilError::Decode)?;
    let width = u32::try_from(header.width).map_err(|_error| PilError::Decode)?;
    let height = u32::try_from(header.height).map_err(|_error| PilError::Decode)?;
    Picture::new(mode, width, height, buf)
}

/// Width and height of a WebP file, from its head alone.
pub fn webp_size(data: &[u8]) -> Option<(u32, u32)> {
    let (mut width, mut height) = (0, 0);
    // SAFETY: data is a valid slice and both sizes are writable.
    let found = unsafe { libwebp_sys::WebPGetInfo(data.as_ptr(), data.len(), &mut width, &mut height) };
    (found != 0).then(|| u32::try_from(width).ok().zip(u32::try_from(height).ok()))?
}

/// `Image.open(..., formats=("JPEG", "PNG", "WEBP"))` and `load()`, the kind told by the first bytes.
pub fn decode(data: &[u8]) -> Result<Picture> {
    match data {
        [0xff, 0xd8, 0xff, ..] => decode_jpeg(data),
        [0x89, b'P', b'N', b'G', ..] => decode_png(data),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => decode_webp(data),
        _ => Err(PilError::Decode),
    }
}

pub fn decode_webp(data: &[u8]) -> Result<Picture> {
    let mut features = libwebp_sys::WebPBitstreamFeatures { width: 0, height: 0, has_alpha: 0, has_animation: 0, format: 0, pad: [0; 5] };
    // SAFETY: data is a valid slice and features is a valid writable struct of the ABI version we link.
    let status = unsafe {
        libwebp_sys::WebPGetFeaturesInternal(
            data.as_ptr(),
            data.len(),
            &mut features,
            libwebp_sys::WEBP_DECODER_ABI_VERSION as std::ffi::c_int,
        )
    };
    if status != libwebp_sys::VP8StatusCode::VP8_STATUS_OK || features.width <= 0 || features.height <= 0 {
        return Err(PilError::Decode);
    }
    let (w, h) = (features.width as usize, features.height as usize);
    if features.has_alpha != 0 {
        let mut buf = vec![0u8; w.checked_mul(h).ok_or(PilError::BadSize)?.checked_mul(4).ok_or(PilError::BadSize)?];
        let stride = w.checked_mul(4).ok_or(PilError::BadSize)? as i32;
        // SAFETY: data is a valid slice and buf is writable with the checked RGBA size and stride.
        let ptr = unsafe { libwebp_sys::WebPDecodeRGBAInto(data.as_ptr(), data.len(), buf.as_mut_ptr(), buf.len(), stride) };
        if ptr.is_null() {
            return Err(PilError::Decode);
        }
        Picture::new(Mode::RGBA, features.width as u32, features.height as u32, buf)
    } else {
        let mut buf = vec![0u8; w.checked_mul(h).ok_or(PilError::BadSize)?.checked_mul(3).ok_or(PilError::BadSize)?];
        let stride = w.checked_mul(3).ok_or(PilError::BadSize)? as i32;
        // SAFETY: data is a valid slice and buf is writable with the checked RGB size and stride.
        let ptr = unsafe { libwebp_sys::WebPDecodeRGBInto(data.as_ptr(), data.len(), buf.as_mut_ptr(), buf.len(), stride) };
        if ptr.is_null() {
            return Err(PilError::Decode);
        }
        Picture::new(Mode::RGB, features.width as u32, features.height as u32, buf)
    }
}
