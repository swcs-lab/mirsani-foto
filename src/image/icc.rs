//! ICC profile handling: convert straight RGB/GRAY pixels to sRGB with `qcms`
//! before alpha premultiplication and BGRA packing.
//!
//! Embedded profiles come from JPEG APP2 `ICC_PROFILE` chunks (assembled by
//! zune-jpeg), PNG `iCCP` chunks, or TIFF tag 34675. Invalid, truncated,
//! CMYK/unsupported, or sRGB-equivalent profiles fall back to the raw pixels.

use super::{
    alloc_zeroed, pack_gray_alpha_to_bgra_premultiplied, pack_gray_to_bgra, pack_rgb_to_bgra,
    pack_rgba_to_bgra_premultiplied,
};
use qcms::{DataType, Intent, Profile, Transform};
use std::panic::{catch_unwind, AssertUnwindSafe};

#[derive(Clone, Copy, PartialEq, Eq)]
enum IccColorSpace {
    Rgb,
    Gray,
}

/// Decoded, non-premultiplied pixels in the source's channel layout.
pub(crate) enum StraightPixels {
    Gray(Vec<u8>),
    GrayAlpha(Vec<u8>),
    Rgb(Vec<u8>),
    Rgba(Vec<u8>),
}

impl StraightPixels {
    pub(crate) fn apply_icc(&mut self, icc: Option<&[u8]>) -> Result<(), String> {
        let Some(icc) = icc else {
            return Ok(());
        };
        let Some(space) = icc_color_space(icc) else {
            return Ok(());
        };
        // Cheap heuristic to skip common sRGB-equivalent profiles so we never
        // round-trip them through qcms (and avoid unnecessary work).
        if profile_description_looks_srgb(icc) {
            return Ok(());
        }
        let input = match catch_unwind(AssertUnwindSafe(|| Profile::new_from_slice(icc, false))) {
            Ok(Some(profile)) => profile,
            _ => return Ok(()),
        };
        if input.is_sRGB() {
            return Ok(());
        }
        let srgb = Profile::new_sRGB();
        match catch_unwind(AssertUnwindSafe(|| {
            convert_to_srgb(self, &input, &srgb, space)
        })) {
            Ok(result) => result,
            // A panic inside qcms is treated as an unusable profile; `self` is
            // untouched because conversion writes into a fresh buffer first.
            Err(_) => Ok(()),
        }
    }

    pub(crate) fn into_bgra_premultiplied(
        self,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        match self {
            StraightPixels::Gray(data) => pack_gray_to_bgra(&data, width, height),
            StraightPixels::GrayAlpha(data) => {
                pack_gray_alpha_to_bgra_premultiplied(&data, width, height)
            }
            StraightPixels::Rgb(data) => pack_rgb_to_bgra(&data, width, height),
            StraightPixels::Rgba(data) => pack_rgba_to_bgra_premultiplied(&data, width, height),
        }
    }
}

fn convert_to_srgb(
    pixels: &mut StraightPixels,
    input: &Profile,
    srgb: &Profile,
    space: IccColorSpace,
) -> Result<(), String> {
    match (&mut *pixels, space) {
        (StraightPixels::Gray(buf), IccColorSpace::Gray) => {
            if buf.is_empty() {
                return Ok(());
            }
            let Some(transform) =
                Transform::new_to(input, srgb, DataType::Gray8, DataType::RGB8, Intent::Perceptual)
            else {
                return Ok(());
            };
            let mut out = alloc_zeroed(buf.len() * 3)?;
            transform.convert(buf, &mut out);
            *pixels = StraightPixels::Rgb(out);
        }
        (StraightPixels::GrayAlpha(buf), IccColorSpace::Gray) => {
            if buf.len() % 2 != 0 || buf.is_empty() {
                return Ok(());
            }
            let Some(transform) = Transform::new_to(
                input,
                srgb,
                DataType::GrayA8,
                DataType::RGBA8,
                Intent::Perceptual,
            ) else {
                return Ok(());
            };
            let mut out = alloc_zeroed(buf.len() * 2)?;
            transform.convert(buf, &mut out);
            *pixels = StraightPixels::Rgba(out);
        }
        (StraightPixels::Rgb(buf), IccColorSpace::Rgb) => {
            if buf.len() % 3 != 0 || buf.is_empty() {
                return Ok(());
            }
            let Some(transform) =
                Transform::new(input, srgb, DataType::RGB8, Intent::Perceptual)
            else {
                return Ok(());
            };
            let mut out = alloc_zeroed(buf.len())?;
            transform.convert(buf, &mut out);
            *buf = out;
        }
        (StraightPixels::Rgba(buf), IccColorSpace::Rgb) => {
            if buf.len() % 4 != 0 || buf.is_empty() {
                return Ok(());
            }
            let Some(transform) =
                Transform::new(input, srgb, DataType::RGBA8, Intent::Perceptual)
            else {
                return Ok(());
            };
            let mut out = alloc_zeroed(buf.len())?;
            transform.convert(buf, &mut out);
            *buf = out;
        }
        // Grayscale pixels tagged with an RGB profile: expand to RGB(A) first.
        (StraightPixels::Gray(buf), IccColorSpace::Rgb) => {
            if buf.is_empty() {
                return Ok(());
            }
            let Some(transform) =
                Transform::new(input, srgb, DataType::RGB8, Intent::Perceptual)
            else {
                return Ok(());
            };
            let count = buf.len();
            let mut expanded = alloc_zeroed(count * 3)?;
            for (dst, &value) in expanded.chunks_exact_mut(3).zip(buf.iter()) {
                dst[0] = value;
                dst[1] = value;
                dst[2] = value;
            }
            let mut out = alloc_zeroed(count * 3)?;
            transform.convert(&expanded, &mut out);
            *pixels = StraightPixels::Rgb(out);
        }
        (StraightPixels::GrayAlpha(buf), IccColorSpace::Rgb) => {
            if buf.len() % 2 != 0 || buf.is_empty() {
                return Ok(());
            }
            let Some(transform) =
                Transform::new(input, srgb, DataType::RGBA8, Intent::Perceptual)
            else {
                return Ok(());
            };
            let count = buf.len() / 2;
            let mut expanded = alloc_zeroed(count * 4)?;
            for (src, dst) in buf.chunks_exact(2).zip(expanded.chunks_exact_mut(4)) {
                dst[0] = src[0];
                dst[1] = src[0];
                dst[2] = src[0];
                dst[3] = src[1];
            }
            let mut out = alloc_zeroed(count * 4)?;
            transform.convert(&expanded, &mut out);
            *pixels = StraightPixels::Rgba(out);
        }
        // RGB pixels tagged with a gray profile or other mismatches: leave raw.
        _ => {}
    }
    Ok(())
}

fn icc_color_space(icc: &[u8]) -> Option<IccColorSpace> {
    if icc.len() < 132 {
        return None;
    }
    let declared_size = u32::from_be_bytes(icc[..4].try_into().ok()?) as usize;
    if declared_size < 132 || declared_size > icc.len() {
        return None;
    }
    if &icc[36..40] != b"acsp" {
        return None;
    }
    match &icc[16..20] {
        b"RGB " => Some(IccColorSpace::Rgb),
        b"GRAY" => Some(IccColorSpace::Gray),
        _ => None,
    }
}

fn profile_description_looks_srgb(icc: &[u8]) -> bool {
    let Some(description) = profile_description(icc) else {
        return false;
    };
    let lower = description.to_ascii_lowercase();
    lower.contains("srgb") || lower.contains("iec61966") || lower.contains("iec 61966")
}

fn profile_description(icc: &[u8]) -> Option<String> {
    if icc.len() < 132 {
        return None;
    }
    let declared_count = u32::from_be_bytes(icc[128..132].try_into().ok()?) as usize;
    let available = (icc.len() - 132) / 12;
    let count = declared_count.min(available).min(64);
    for index in 0..count {
        let entry = 132 + index * 12;
        if &icc[entry..entry + 4] != b"desc" {
            continue;
        }
        let offset = u32::from_be_bytes(icc[entry + 4..entry + 8].try_into().ok()?) as usize;
        let size = u32::from_be_bytes(icc[entry + 8..entry + 12].try_into().ok()?) as usize;
        let end = offset.checked_add(size)?.min(icc.len());
        let tag = icc.get(offset..end)?;
        if tag.len() < 12 {
            return None;
        }
        return match &tag[..4] {
            b"desc" => {
                let ascii_count =
                    u32::from_be_bytes(tag[8..12].try_into().ok()?) as usize;
                if ascii_count == 0 {
                    return None;
                }
                let stop = 12usize.checked_add(ascii_count)?.min(tag.len());
                let bytes = &tag[12..stop];
                let text = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
                if text.is_empty() {
                    None
                } else {
                    Some(text.iter().map(|&b| b as char).collect())
                }
            }
            b"mluc" => {
                if tag.len() < 16 {
                    return None;
                }
                let records = u32::from_be_bytes(tag[8..12].try_into().ok()?) as usize;
                let record_size = u32::from_be_bytes(tag[12..16].try_into().ok()?) as usize;
                if records == 0 || record_size < 12 || tag.len() < 16 + record_size {
                    return None;
                }
                let mut text = String::new();
                for record_index in 0..records.min(8) {
                    let record_start = 16 + record_index * record_size;
                    let record_end = record_start.checked_add(record_size)?;
                    let record = tag.get(record_start..record_end)?;
                    let text_len =
                        u32::from_be_bytes(record[4..8].try_into().ok()?) as usize;
                    let text_offset =
                        u32::from_be_bytes(record[8..12].try_into().ok()?) as usize;
                    let text_end = text_offset.checked_add(text_len)?.min(tag.len());
                    let Some(raw) = tag.get(text_offset..text_end) else {
                        continue;
                    };
                    for pair in raw.chunks_exact(2) {
                        let code = u16::from_be_bytes([pair[0], pair[1]]);
                        if code == 0 {
                            break;
                        }
                        if let Some(ch) = char::from_u32(u32::from(code)) {
                            if ch.is_ascii() {
                                text.push(ch);
                            }
                        }
                    }
                    if !text.is_empty() {
                        break;
                    }
                }
                if text.is_empty() {
                    None
                } else {
                    Some(text)
                }
            }
            _ => None,
        };
    }
    None
}
