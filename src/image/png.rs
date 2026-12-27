//! PNG decoding via `png`: 1/2/4/8/16-bit gray, RGB, palette, and alpha
//! variants normalized to premultiplied BGRA8, with ICC-to-sRGB conversion.

use super::{
    alloc_zeroed, apply_orientation, exif, icc::StraightPixels, validate_dimensions,
};
use crate::model::ImageBuffer;
use png::{BitDepth, ColorType, Decoder, Limits, Transformations};
use std::io::Cursor;

pub fn decode(bytes: &[u8]) -> Result<ImageBuffer, String> {
    let mut decoder = Decoder::new_with_limits(Cursor::new(bytes), Limits::default());
    // EXPAND palette/sub-8-bit samples and tRNS into 8-bit gray/RGB (+alpha);
    // STRIP_16 keeps the high byte of 16-bit samples.
    decoder.set_transformations(Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("PNG header error: {err}"))?;

    let (width, height, orientation, icc, required) = {
        let info = reader.info();
        let (width, height) =
            validate_dimensions(u64::from(info.width), u64::from(info.height))?;
        let orientation = info
            .exif_metadata
            .as_deref()
            .and_then(exif::parse_orientation)
            .unwrap_or(1);
        let icc = info.icc_profile.as_deref().map(|profile| profile.to_vec());
        let required = reader
            .output_buffer_size()
            .ok_or_else(|| "PNG output buffer size overflow".to_string())?;
        (width, height, orientation, icc, required)
    };

    let mut raw = alloc_zeroed(required)?;
    let output_info = reader
        .next_frame(&mut raw)
        .map_err(|err| format!("PNG decode error: {err}"))?;
    if output_info.width != width || output_info.height != height {
        return Err(format!(
            "animated PNG subframes are not supported (frame {}x{} in {}x{} canvas)",
            output_info.width, output_info.height, width, height
        ));
    }

    let valid_len = output_info.buffer_size().min(raw.len());
    let mut pixels = match output_info.bit_depth {
        BitDepth::Eight => straight_from_png8(
            raw,
            output_info.color_type,
            valid_len,
            width,
            height,
        )?,
        BitDepth::Sixteen => {
            let mut stripped = alloc_zeroed(valid_len / 2)?;
            for (dst, pair) in stripped.iter_mut().zip(raw[..valid_len].chunks_exact(2)) {
                *dst = pair[0];
            }
            straight_from_png8(
                stripped,
                output_info.color_type,
                valid_len / 2,
                width,
                height,
            )?
        }
        other => {
            return Err(format!(
                "unsupported PNG output bit depth after normalization: {other:?}"
            ));
        }
    };

    pixels.apply_icc(icc.as_deref())?;
    let buffer = pixels.into_bgra_premultiplied(width, height)?;
    Ok(apply_orientation(
        ImageBuffer::new(width, height, buffer),
        orientation,
    ))
}

fn straight_from_png8(
    mut bytes: Vec<u8>,
    color_type: ColorType,
    valid_len: usize,
    width: u32,
    height: u32,
) -> Result<StraightPixels, String> {
    let channels = match color_type {
        ColorType::Grayscale => 1,
        ColorType::GrayscaleAlpha => 2,
        ColorType::Rgb => 3,
        ColorType::Rgba => 4,
        ColorType::Indexed => {
            return Err("PNG palette expansion did not produce RGB pixels".to_string())
        }
    };
    let expected = width as usize * height as usize * channels;
    let available = valid_len.min(bytes.len());
    if available < expected {
        return Err(format!(
            "truncated PNG pixel data: got {available} bytes, expected {expected}"
        ));
    }
    bytes.truncate(expected);
    Ok(match color_type {
        ColorType::Grayscale => StraightPixels::Gray(bytes),
        ColorType::GrayscaleAlpha => StraightPixels::GrayAlpha(bytes),
        ColorType::Rgb => StraightPixels::Rgb(bytes),
        ColorType::Rgba => StraightPixels::Rgba(bytes),
        ColorType::Indexed => unreachable!("indexed already rejected"),
    })
}
