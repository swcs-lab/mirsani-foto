//! WebP decoding via `image-webp`: lossy (VP8), lossless (VP8L), and alpha
//! variants normalized to premultiplied BGRA8, with EXIF orientation and
//! ICC-to-sRGB conversion. Animated WebP files decode their first frame.

use super::{alloc_zeroed, apply_orientation, exif, icc::StraightPixels, validate_dimensions};
use crate::model::ImageBuffer;
use image_webp::WebPDecoder;
use std::io::Cursor;

pub fn decode(bytes: &[u8]) -> Result<ImageBuffer, String> {
    let mut decoder =
        WebPDecoder::new(Cursor::new(bytes)).map_err(|err| format!("WebP header error: {err}"))?;
    let (width, height) = decoder.dimensions();
    let (width, height) = validate_dimensions(u64::from(width), u64::from(height))?;
    let has_alpha = decoder.has_alpha();
    let required = decoder
        .output_buffer_size()
        .ok_or_else(|| "WebP output buffer size overflow".to_string())?;
    let orientation = decoder
        .exif_metadata()
        .ok()
        .flatten()
        .as_deref()
        .and_then(exif::parse_orientation)
        .unwrap_or(1);
    let icc = decoder.icc_profile().ok().flatten();

    let mut raw = alloc_zeroed(required)?;
    decoder
        .read_image(&mut raw)
        .map_err(|err| format!("WebP decode error: {err}"))?;

    let mut pixels = if has_alpha {
        StraightPixels::Rgba(raw)
    } else {
        StraightPixels::Rgb(raw)
    };
    pixels.apply_icc(icc.as_deref())?;
    let buffer = pixels.into_bgra_premultiplied(width, height)?;
    Ok(apply_orientation(
        ImageBuffer::new(width, height, buffer),
        orientation,
    ))
}
