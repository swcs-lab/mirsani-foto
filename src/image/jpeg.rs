//! JPEG decoding via `zune-jpeg`: baseline, progressive, and grayscale, with
//! ICC-to-sRGB conversion and optional reduced-IDCT preview decoding.

use super::{
    alloc_zeroed, apply_orientation, downsample_bgra_to_fit, exif, icc::StraightPixels,
    validate_dimensions, PreviewImage, MAX_DIMENSION, PREVIEW_TARGET_LONGEST_SIDE,
};
use crate::model::ImageBuffer;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::{DecoderOptions, JpegScale};
use zune_jpeg::JpegDecoder;

const PREVIEW_SCALES: [JpegScale; 7] = [
    JpegScale::SevenEighths,
    JpegScale::ThreeQuarters,
    JpegScale::FiveEighths,
    JpegScale::Half,
    JpegScale::ThreeEighths,
    JpegScale::Quarter,
    JpegScale::Eighth,
];

fn decoder_options() -> DecoderOptions {
    // Strict mode rejects truncated scans and non-conforming bitstreams rather
    // than returning best-effort garbage. Dimensions are guarded explicitly.
    DecoderOptions::default()
        .set_strict_mode(true)
        .set_max_width(MAX_DIMENSION as usize)
        .set_max_height(MAX_DIMENSION as usize)
        .jpeg_set_out_colorspace(ColorSpace::RGB)
}

fn oriented_dimensions(width: u32, height: u32, orientation: u16) -> (u32, u32) {
    if matches!(orientation, 5..=8) {
        (height, width)
    } else {
        (width, height)
    }
}

fn straight_from_output(
    raw: Vec<u8>,
    colorspace: ColorSpace,
    width: u32,
    height: u32,
) -> Result<StraightPixels, String> {
    let pixel_count = width as usize * height as usize;
    match colorspace {
        ColorSpace::RGB => {
            if raw.len() != pixel_count * 3 {
                return Err(format!(
                    "JPEG decoded unexpected byte count {} for {width}x{height} RGB image",
                    raw.len()
                ));
            }
            Ok(StraightPixels::Rgb(raw))
        }
        ColorSpace::Luma => {
            if raw.len() != pixel_count {
                return Err(format!(
                    "JPEG decoded unexpected byte count {} for {width}x{height} grayscale image",
                    raw.len()
                ));
            }
            Ok(StraightPixels::Gray(raw))
        }
        ColorSpace::LumaA => {
            if raw.len() != pixel_count * 2 {
                return Err(format!(
                    "JPEG decoded unexpected byte count {} for {width}x{height} gray-alpha image",
                    raw.len()
                ));
            }
            Ok(StraightPixels::GrayAlpha(raw))
        }
        other => Err(format!(
            "unsupported JPEG decoder output colorspace {other:?} for {width}x{height} image ({pixel_count} pixels)"
        )),
    }
}

fn finish_pixels(
    raw: Vec<u8>,
    colorspace: ColorSpace,
    width: u32,
    height: u32,
    orientation: u16,
    icc: Option<Vec<u8>>,
) -> Result<ImageBuffer, String> {
    let mut pixels = straight_from_output(raw, colorspace, width, height)?;
    pixels.apply_icc(icc.as_deref())?;
    let buffer = pixels.into_bgra_premultiplied(width, height)?;
    Ok(apply_orientation(
        ImageBuffer::new(width, height, buffer),
        orientation,
    ))
}

pub fn decode(bytes: &[u8]) -> Result<ImageBuffer, String> {
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), decoder_options());
    decoder
        .decode_headers()
        .map_err(|err| format!("JPEG header error: {err}"))?;

    let info = decoder
        .info()
        .ok_or_else(|| "JPEG header missing image info".to_string())?;
    let (width, height) = validate_dimensions(u64::from(info.width), u64::from(info.height))?;
    let orientation = info
        .exif_data
        .as_deref()
        .and_then(exif::parse_orientation)
        .unwrap_or(1);
    let icc = decoder.icc_profile();

    let colorspace = decoder
        .output_colorspace()
        .ok_or_else(|| "JPEG output colorspace unavailable".to_string())?;
    let buffer_size = decoder
        .output_buffer_size()
        .ok_or_else(|| "JPEG output buffer size overflow".to_string())?;
    let mut raw = alloc_zeroed(buffer_size)?;
    decoder
        .decode_into(&mut raw)
        .map_err(|err| format!("JPEG decode error: {err}"))?;

    finish_pixels(raw, colorspace, width, height, orientation, icc)
}

fn ceil_scaled(dimension: u32, scale: JpegScale) -> u32 {
    let numerator = scale.numerator() as u64;
    let denominator = scale.denominator() as u64;
    ((u64::from(dimension) * numerator + denominator - 1) / denominator) as u32
}

fn choose_preview_scale(width: u32, height: u32) -> JpegScale {
    for scale in PREVIEW_SCALES {
        let scaled_w = ceil_scaled(width, scale);
        let scaled_h = ceil_scaled(height, scale);
        if scaled_w.max(scaled_h) <= PREVIEW_TARGET_LONGEST_SIDE {
            return scale;
        }
    }
    // Even 1/8 leaves a longest side above the target (source > 8192 px);
    // decode at 1/8 and apply a final downscale afterwards.
    JpegScale::Eighth
}

/// Reduced-IDCT JPEG preview. Returns `Ok(None)` for small images or formats
/// that the scaled decoder does not support, so the caller can full-decode.
pub fn decode_preview(bytes: &[u8]) -> Result<Option<PreviewImage>, String> {
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), decoder_options());
    decoder
        .decode_headers()
        .map_err(|err| format!("JPEG header error: {err}"))?;

    let info = decoder
        .info()
        .ok_or_else(|| "JPEG header missing image info".to_string())?;
    let (width, height) = validate_dimensions(u64::from(info.width), u64::from(info.height))?;
    let orientation = info
        .exif_data
        .as_deref()
        .and_then(exif::parse_orientation)
        .unwrap_or(1);
    let (display_width, display_height) = oriented_dimensions(width, height, orientation);

    if width.max(height) <= PREVIEW_TARGET_LONGEST_SIDE {
        return Ok(None);
    }

    let scale = choose_preview_scale(width, height);
    let Some((scaled_w, scaled_h)) = decoder.scaled_dimensions(scale) else {
        // Lossless JPEG and other non-DCT cases cannot use reduced IDCT.
        return Ok(None);
    };
    let preview_width = u32::try_from(scaled_w)
        .map_err(|_| "JPEG preview width exceeds u32".to_string())?;
    let preview_height = u32::try_from(scaled_h)
        .map_err(|_| "JPEG preview height exceeds u32".to_string())?;
    validate_dimensions(u64::from(preview_width), u64::from(preview_height))?;

    let icc = decoder.icc_profile();
    let colorspace = decoder
        .output_colorspace()
        .ok_or_else(|| "JPEG output colorspace unavailable".to_string())?;
    let buffer_size = decoder
        .scaled_output_buffer_size(scale)
        .ok_or_else(|| "JPEG preview output buffer size overflow".to_string())?;
    let mut raw = alloc_zeroed(buffer_size)?;
    decoder
        .decode_scaled_into(scale, &mut raw)
        .map_err(|err| format!("JPEG preview decode error: {err}"))?;

    let mut pixels = straight_from_output(raw, colorspace, preview_width, preview_height)?;
    pixels.apply_icc(icc.as_deref())?;
    let buffer = pixels.into_bgra_premultiplied(preview_width, preview_height)?;
    let mut image = ImageBuffer::new(preview_width, preview_height, buffer);
    if preview_width.max(preview_height) > PREVIEW_TARGET_LONGEST_SIDE {
        image = downsample_bgra_to_fit(image, PREVIEW_TARGET_LONGEST_SIDE)?;
    }
    let image = apply_orientation(image, orientation);

    Ok(Some(PreviewImage {
        image,
        display_width,
        display_height,
    }))
}
