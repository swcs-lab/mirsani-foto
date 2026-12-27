//! TIFF decoding via `tiff`: 8-bit and 16-bit gray, gray-alpha, RGB, and RGBA,
//! with ICC-to-sRGB conversion from the InterColorProfile tag (34675).

use super::{
    alloc_zeroed, apply_orientation, icc::StraightPixels, validate_dimensions,
};
use crate::model::ImageBuffer;
use std::io::Cursor;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;
use tiff::ColorType;

#[derive(Clone, Copy)]
enum SampleKind {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
}

impl SampleKind {
    fn channels(self) -> usize {
        match self {
            SampleKind::Gray => 1,
            SampleKind::GrayAlpha => 2,
            SampleKind::Rgb => 3,
            SampleKind::Rgba => 4,
        }
    }
}

fn classify(color: ColorType) -> Result<(SampleKind, u8), String> {
    match color {
        ColorType::Gray(8) => Ok((SampleKind::Gray, 8)),
        ColorType::Gray(16) => Ok((SampleKind::Gray, 16)),
        ColorType::GrayA(8) => Ok((SampleKind::GrayAlpha, 8)),
        ColorType::GrayA(16) => Ok((SampleKind::GrayAlpha, 16)),
        ColorType::RGB(8) => Ok((SampleKind::Rgb, 8)),
        ColorType::RGB(16) => Ok((SampleKind::Rgb, 16)),
        ColorType::RGBA(8) => Ok((SampleKind::Rgba, 8)),
        ColorType::RGBA(16) => Ok((SampleKind::Rgba, 16)),
        other => Err(format!(
            "unsupported TIFF color type/depth {other:?} (supported: 8-bit and 16-bit gray, gray-alpha, RGB, RGBA)"
        )),
    }
}

pub fn decode(bytes: &[u8]) -> Result<ImageBuffer, String> {
    let mut decoder = Decoder::new(Cursor::new(bytes))
        .map_err(|err| format!("TIFF header error: {err}"))?;
    let (width, height) = decoder
        .dimensions()
        .map_err(|err| format!("TIFF dimensions error: {err}"))?;
    let (width, height) = validate_dimensions(u64::from(width), u64::from(height))?;
    let color = decoder
        .colortype()
        .map_err(|err| format!("TIFF color type error: {err}"))?;
    let (kind, bit_depth) = classify(color)?;
    let orientation = decoder
        .find_tag_unsigned::<u16>(Tag::Orientation)
        .ok()
        .flatten()
        .unwrap_or(1);
    if matches!(
        decoder.find_tag_unsigned::<u16>(Tag::PlanarConfiguration),
        Ok(Some(2))
    ) {
        return Err("planar-configuration TIFF images are not supported".to_string());
    }
    let icc = decoder
        .find_tag(Tag::IccProfile)
        .ok()
        .flatten()
        .and_then(|value| value.into_u8_vec().ok());

    let decoded = decoder
        .read_image()
        .map_err(|err| format!("TIFF decode error: {err}"))?;
    let channels = kind.channels();
    let expected = (width as usize) * (height as usize) * channels;
    let mut bytes8: Vec<u8> = match decoded {
        DecodingResult::U8(samples) if bit_depth == 8 => samples,
        DecodingResult::U16(samples) if bit_depth == 16 => {
            if samples.len() < expected {
                return Err(format!(
                    "TIFF pixel data truncated: got {} samples, expected {expected}",
                    samples.len()
                ));
            }
            let mut narrowed = alloc_zeroed(expected)?;
            for (dst, sample) in narrowed.iter_mut().zip(samples.iter()) {
                *dst = (sample >> 8) as u8;
            }
            narrowed
        }
        _ => {
            return Err(format!(
                "unsupported or mismatched TIFF sample format for {bit_depth}-bit data (expected unsigned integers)"
            ));
        }
    };
    if bytes8.len() < expected {
        return Err(format!(
            "TIFF pixel data truncated: got {} samples, expected {expected}",
            bytes8.len()
        ));
    }
    bytes8.truncate(expected);

    let mut pixels = match kind {
        SampleKind::Gray => StraightPixels::Gray(bytes8),
        SampleKind::GrayAlpha => StraightPixels::GrayAlpha(bytes8),
        SampleKind::Rgb => StraightPixels::Rgb(bytes8),
        SampleKind::Rgba => StraightPixels::Rgba(bytes8),
    };
    pixels.apply_icc(icc.as_deref())?;
    let buffer = pixels.into_bgra_premultiplied(width, height)?;

    Ok(apply_orientation(
        ImageBuffer::new(width, height, buffer),
        orientation,
    ))
}
