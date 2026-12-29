//! WebP as Pillow 13 reads it and writes it (`_webp.c`), through libwebp 1.6.0.

use crate::open::{Format, Kind, Source};
use crate::{Mode, Picture, PilError, Result};
use libwebp_sys as sys;

const ABI: std::ffi::c_int = sys::WEBP_DEMUX_ABI_VERSION as std::ffi::c_int;

/// The animation decoder, which Pillow uses for still pictures too.
struct Decoder<'a> {
    at: *mut sys::WebPAnimDecoder,
    /// The decoder reads the file it was made of for as long as it lives.
    _data: std::marker::PhantomData<&'a [u8]>,
}

impl<'a> Decoder<'a> {
    fn new(data: &'a [u8]) -> Result<Self> {
        let whole = sys::WebPData { bytes: data.as_ptr(), size: data.len() };
        // SAFETY: `whole` points into `data`, which outlives the decoder by the lifetime of `Self`; no options.
        let at = unsafe { sys::WebPAnimDecoderNewInternal(&whole, std::ptr::null(), ABI) };
        if at.is_null() { Err(PilError::Decode) } else { Ok(Self { at, _data: std::marker::PhantomData }) }
    }

    fn info(&self) -> Result<sys::WebPAnimInfo> {
        let mut info = sys::WebPAnimInfo { canvas_width: 0, canvas_height: 0, loop_count: 0, bgcolor: 0, frame_count: 0, pad: [0; 4] };
        // SAFETY: the decoder is alive and `info` is a writable struct.
        let ok = unsafe { sys::WebPAnimDecoderGetInfo(self.at, &mut info) };
        if ok == 0 { Err(PilError::Decode) } else { Ok(info) }
    }

    /// The canvas with the first frame on it, `length` bytes of RGBA.
    fn first(&mut self, length: usize) -> Result<&[u8]> {
        let mut canvas = std::ptr::null_mut();
        let mut time = 0;
        // SAFETY: the decoder is alive; both pointers are writable.
        let ok = unsafe { sys::WebPAnimDecoderGetNext(self.at, &mut canvas, &mut time) };
        if ok == 0 || canvas.is_null() {
            return Err(PilError::Decode);
        }
        // SAFETY: the canvas holds width * height * 4 bytes until the next call on the decoder, which `&mut self` forbids.
        Ok(unsafe { std::slice::from_raw_parts(canvas, length) })
    }

    /// The first chunk of this name (`ICCP`, `EXIF`, `XMP `).
    fn chunk(&self, name: &std::ffi::CStr) -> Option<Vec<u8>> {
        // SAFETY: the decoder is alive; its demuxer lives as long as it does.
        let demuxer = unsafe { sys::WebPAnimDecoderGetDemuxer(self.at) };
        let mut found = sys::WebPChunkIterator {
            chunk_num: 0,
            num_chunks: 0,
            chunk: sys::WebPData { bytes: std::ptr::null(), size: 0 },
            pad: [0; 6],
            private_: std::ptr::null_mut(),
        };
        // SAFETY: a live demuxer, a fourcc of four bytes and a writable iterator.
        let ok = unsafe { sys::WebPDemuxGetChunk(demuxer, name.as_ptr(), 1, &mut found) };
        if ok == 0 || found.chunk.bytes.is_null() {
            return None;
        }
        // SAFETY: the iterator points at `size` bytes inside the file, which is still borrowed.
        let chunk = unsafe { std::slice::from_raw_parts(found.chunk.bytes, found.chunk.size) }.to_vec();
        // SAFETY: the iterator was filled by the call above and is released once.
        unsafe { sys::WebPDemuxReleaseChunkIterator(&mut found) };
        (!chunk.is_empty()).then_some(chunk)
    }
}

impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        // SAFETY: made by `WebPAnimDecoderNewInternal` and deleted only here.
        unsafe { sys::WebPAnimDecoderDelete(self.at) };
    }
}

fn has_alpha(data: &[u8]) -> bool {
    let mut features = sys::WebPBitstreamFeatures { width: 0, height: 0, has_alpha: 0, has_animation: 0, format: 0, pad: [0; 5] };
    // SAFETY: a valid slice and a writable struct of the ABI that is linked.
    let status =
        unsafe { sys::WebPGetFeaturesInternal(data.as_ptr(), data.len(), &mut features, sys::WEBP_DECODER_ABI_VERSION as std::ffi::c_int) };
    status != sys::VP8StatusCode::VP8_STATUS_OK || features.has_alpha != 0
}

pub(crate) fn read(data: &[u8], load: bool) -> Result<Source> {
    let mut decoder = Decoder::new(data)?;
    let info = decoder.info()?;
    let alpha = has_alpha(data);
    let kind = if alpha { Kind::Rgba } else { Kind::Rgb };
    let mut source = Source::new(Format::Webp, kind, info.canvas_width, info.canvas_height)?;
    source.meta.icc = decoder.chunk(c"ICCP");
    source.meta.exif = decoder.chunk(c"EXIF");
    source.meta.xmp = decoder.chunk(c"XMP ");
    if load {
        let pixels = source.width as usize * source.height as usize;
        let canvas = decoder.first(pixels * 4)?;
        source.data = if alpha { canvas.to_vec() } else { canvas.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect() };
    }
    Ok(source)
}

/// The encoder's picture and the buffer it writes into, both freed on every way out.
struct Work {
    picture: sys::WebPPicture,
    written: sys::WebPMemoryWriter,
}

impl Drop for Work {
    fn drop(&mut self) {
        // SAFETY: both structs were initialised by libwebp (or are zeroed by its initialisers) and are freed once.
        unsafe { sys::WebPPictureFree(&mut self.picture) };
        // SAFETY: as above.
        unsafe { sys::WebPMemoryWriterClear(&mut self.written) };
    }
}

/// `save(.., "WEBP", quality=quality, exact=exact)` of an `RGB` or `RGBA` picture, lossy, method 4.
pub(crate) fn write(pic: &Picture, quality: f32, exact: bool) -> Result<Vec<u8>> {
    encode(pic, quality, exact, false)
}

pub(crate) fn encode(pic: &Picture, quality: f32, exact: bool, lossless: bool) -> Result<Vec<u8>> {
    let bands = match pic.mode {
        Mode::RGB => 3,
        Mode::RGBA => 4,
        Mode::L if lossless => 1,
        Mode::L => return Err(PilError::BadMode),
    };
    let width = i32::try_from(pic.width).map_err(|_error| PilError::TooLarge)?;
    let height = i32::try_from(pic.height).map_err(|_error| PilError::TooLarge)?;
    let mut config = sys::WebPConfig::new().map_err(|()| PilError::Encode)?;
    config.lossless = i32::from(lossless);
    config.quality = quality;
    config.alpha_quality = 100;
    config.method = 4;
    config.exact = i32::from(exact);
    // SAFETY: `config` is initialised.
    if unsafe { sys::WebPValidateConfig(&config) } == 0 {
        return Err(PilError::BadValue);
    }
    let mut work = Work {
        picture: sys::WebPPicture::new().map_err(|()| PilError::Encode)?,
        // SAFETY: an all-zero writer is what `WebPMemoryWriterInit` makes of one.
        written: unsafe { std::mem::zeroed() },
    };
    work.picture.width = width;
    work.picture.height = height;
    work.picture.use_argb = 1;
    // SAFETY: the picture is initialised and has its size.
    if unsafe { sys::WebPPictureAlloc(&mut work.picture) } == 0 {
        return Err(PilError::Encode);
    }
    let stride = work.picture.argb_stride as usize;
    // SAFETY: `WebPPictureAlloc` gave `argb` room for `height` rows of `argb_stride` pixels.
    let argb = unsafe { std::slice::from_raw_parts_mut(work.picture.argb, stride * pic.height as usize) };
    for (to, from) in argb.chunks_exact_mut(stride).zip(pic.data.chunks_exact(pic.stride())) {
        for (to, from) in to.iter_mut().zip(from.chunks_exact(bands)) {
            *to = match *from {
                [grey] => u32::from_be_bytes([255, grey, grey, grey]),
                [r, g, b] => u32::from_be_bytes([255, r, g, b]),
                [r, g, b, a] => u32::from_be_bytes([a, r, g, b]),
                _ => return Err(PilError::BadMode),
            };
        }
    }
    work.picture.writer = Some(sys::WebPMemoryWrite);
    work.picture.custom_ptr = (&raw mut work.written).cast();
    // SAFETY: the config is valid, the picture allocated, the writer and its buffer live until `work` is dropped.
    if unsafe { sys::WebPEncode(&config, &mut work.picture) } == 0 {
        return Err(PilError::Encode);
    }
    // SAFETY: after a success `mem` holds `size` bytes.
    Ok(unsafe { std::slice::from_raw_parts(work.written.mem, work.written.size) }.to_vec())
}
