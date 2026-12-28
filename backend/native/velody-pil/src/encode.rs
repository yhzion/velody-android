//! `Image.save(..., "WEBP", quality=q)`: the lossy encoder of libwebp with the settings Pillow gives it.

use super::{Mode, Picture, PilError, Result};
use std::mem::MaybeUninit;

/// The file of an `RGB` picture at this quality, with method 4 and nothing beside the pixels.
pub fn encode_webp(pic: &Picture, quality: f32) -> Result<Vec<u8>> {
    if pic.mode != Mode::RGB {
        return Err(PilError::BadMode);
    }
    let width = i32::try_from(pic.width).map_err(|_error| PilError::BadSize)?;
    let height = i32::try_from(pic.height).map_err(|_error| PilError::BadSize)?;
    let stride = width.checked_mul(3).ok_or(PilError::BadSize)?;
    let mut config = libwebp_sys::WebPConfig::new().map_err(|()| PilError::BadValue)?;
    config.quality = quality;
    config.method = 4;
    // SAFETY: config is a whole, initialised configuration.
    if unsafe { libwebp_sys::WebPValidateConfig(&config) } == 0 {
        return Err(PilError::BadValue);
    }
    let mut picture = libwebp_sys::WebPPicture::new().map_err(|()| PilError::BadValue)?;
    picture.width = width;
    picture.height = height;
    picture.use_argb = 1;
    let mut writer = MaybeUninit::<libwebp_sys::WebPMemoryWriter>::uninit();
    // SAFETY: the writer is writable; this initialises all of it.
    unsafe { libwebp_sys::WebPMemoryWriterInit(writer.as_mut_ptr()) };
    // SAFETY: initialised by the call above.
    let mut writer = unsafe { writer.assume_init() };
    picture.writer = Some(libwebp_sys::WebPMemoryWrite);
    picture.custom_ptr = std::ptr::from_mut(&mut writer).cast();
    // SAFETY: the picture's size is that of the data, which holds `height` rows of `stride` bytes (checked by `Picture::new`).
    let imported = unsafe { libwebp_sys::WebPPictureImportRGB(&mut picture, pic.data.as_ptr(), stride) };
    // SAFETY: config and picture are initialised, and the writer that `custom_ptr` names lives until after the call.
    let encoded = imported != 0 && unsafe { libwebp_sys::WebPEncode(&config, &mut picture) } != 0;
    let file = (encoded && !writer.mem.is_null()).then(|| {
        // SAFETY: the writer holds `size` written bytes at `mem`.
        unsafe { std::slice::from_raw_parts(writer.mem, writer.size) }.to_vec()
    });
    // SAFETY: the picture owns what the import allocated.
    unsafe { libwebp_sys::WebPPictureFree(&mut picture) };
    // SAFETY: the writer owns its memory, which was copied above.
    unsafe { libwebp_sys::WebPMemoryWriterClear(&mut writer) };
    file.ok_or(PilError::BadData)
}
