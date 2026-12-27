//! Image decoding for mirsani foto.
//!
//! Every decoder produces the shared viewer layout from [`ImageBuffer`]:
//! premultiplied BGRA8 pixels, packed row-major (`width * height * 4` bytes).
//! Source alpha is premultiplied with `round(c * a / 255)` and opaque sources
//! get alpha `255`. EXIF orientation is applied so decoded images are upright.

mod bmp;
mod exif;
mod gif;
mod icc;
mod ico;
mod jpeg;
mod png;
mod svg;
mod tiff;
mod webp;

use crate::model::ImageBuffer;
use std::path::Path;

/// Largest accepted width or height in either axis.
pub(crate) const MAX_DIMENSION: u64 = 100_000;
/// Largest accepted total pixel count (decompression-bomb guard).
pub(crate) const MAX_PIXELS: u64 = 200_000_000;
/// Longest side of a fast JPEG preview image.
pub(crate) const PREVIEW_TARGET_LONGEST_SIDE: u32 = 1024;

/// A fast JPEG preview plus the full upright source dimensions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewImage {
    /// Decoded/downscaled, oriented upright, premultiplied BGRA8 image.
    pub image: ImageBuffer,
    /// Full source image width after EXIF orientation.
    pub display_width: u32,
    /// Full source image height after EXIF orientation.
    pub display_height: u32,
}

/// Decode an image file, detecting its format from the file contents.
pub fn decode_file(path: &Path) -> Result<ImageBuffer, String> {
    let bytes = std::fs::read(path)
        .map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    decode_bytes(&bytes)
}

/// Decode a fast preview of a JPEG file using reduced-IDCT scaling.
///
/// Returns `Ok(None)` for non-JPEG files, small JPEGs (longest side at most
/// 1024 px), or JPEG variants that cannot use reduced-IDCT output; the caller
/// should fall back to [`decode_file`]. Files that cannot be read return `Err`.
pub fn decode_preview_file(path: &Path) -> Result<Option<PreviewImage>, String> {
    let bytes = std::fs::read(path)
        .map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return Ok(None);
    }
    jpeg::decode_preview(&bytes)
}

/// Decode an image from raw bytes, detecting the format by magic bytes.
pub fn decode_bytes(bytes: &[u8]) -> Result<ImageBuffer, String> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        jpeg::decode(bytes)
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        png::decode(bytes)
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        tiff::decode(bytes)
    } else if bytes.starts_with(b"BM") {
        bmp::decode(bytes)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice()) {
        webp::decode(bytes)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        gif::decode(bytes)
    } else if bytes.len() >= 6 && bytes.starts_with(&[0, 0, 1, 0]) {
        ico::decode(bytes)
    } else if svg::looks_like(bytes) {
        svg::decode(bytes)
    } else {
        Err("unsupported or unrecognized image format".to_string())
    }
}

/// Returns `true` for the extensions handled by [`decode_file`] (case-insensitive).
pub fn is_supported_extension(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("jpg" | "jpeg" | "png" | "tif" | "tiff" | "bmp" | "webp" | "gif" | "ico" | "svg")
    )
}

/// Validate decoded dimensions against the viewer's decompression-bomb limits.
pub(crate) fn validate_dimensions(width: u64, height: u64) -> Result<(u32, u32), String> {
    if width == 0 || height == 0 {
        return Err(format!("invalid image dimensions {width}x{height}"));
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(format!(
            "image dimensions {width}x{height} exceed maximum supported dimension {MAX_DIMENSION}"
        ));
    }
    let pixels = width
        .checked_mul(height)
        .ok_or_else(|| format!("image dimensions {width}x{height} overflow"))?;
    if pixels > MAX_PIXELS {
        return Err(format!(
            "image dimensions {width}x{height} ({pixels} pixels) exceed maximum supported size of {MAX_PIXELS} pixels"
        ));
    }
    Ok((width as u32, height as u32))
}

/// Allocate a zero-filled byte buffer, returning an error instead of aborting on OOM.
pub(crate) fn alloc_zeroed(len: usize) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(len)
        .map_err(|_| format!("out of memory allocating {len} bytes"))?;
    buf.resize(len, 0);
    Ok(buf)
}

fn pixel_count(width: u32, height: u32) -> usize {
    width as usize * height as usize
}

fn premultiply(channel: u8, alpha: u8) -> u8 {
    (((u16::from(channel) * u16::from(alpha)) + 127) / 255) as u8
}

/// Convert opaque RGB (3 bytes/pixel) to premultiplied BGRA8.
pub(crate) fn pack_rgb_to_bgra(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let count = pixel_count(width, height);
    let need = count * 3;
    if rgb.len() < need {
        return Err(format!(
            "truncated RGB pixel data: got {} bytes, expected {need}",
            rgb.len()
        ));
    }
    let mut out = alloc_zeroed(count * 4)?;
    for (src, dst) in rgb[..need].chunks_exact(3).zip(out.chunks_exact_mut(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 255;
    }
    Ok(out)
}

/// Convert RGBA (4 bytes/pixel: R, G, B, A) to premultiplied BGRA8.
pub(crate) fn pack_rgba_to_bgra_premultiplied(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let count = pixel_count(width, height);
    let need = count * 4;
    if rgba.len() < need {
        return Err(format!(
            "truncated RGBA pixel data: got {} bytes, expected {need}",
            rgba.len()
        ));
    }
    let mut out = alloc_zeroed(need)?;
    for (src, dst) in rgba[..need].chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        let alpha = src[3];
        dst[0] = premultiply(src[2], alpha);
        dst[1] = premultiply(src[1], alpha);
        dst[2] = premultiply(src[0], alpha);
        dst[3] = alpha;
    }
    Ok(out)
}

/// Convert premultiplied RGBA (already alpha-weighted) to premultiplied BGRA8.
pub(crate) fn pack_premultiplied_rgba_to_bgra(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let count = pixel_count(width, height);
    let need = count * 4;
    if rgba.len() < need {
        return Err(format!(
            "truncated premultiplied RGBA pixel data: got {} bytes, expected {need}",
            rgba.len()
        ));
    }
    let mut out = alloc_zeroed(need)?;
    for (src, dst) in rgba[..need].chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    Ok(out)
}

/// Convert opaque grayscale (1 byte/pixel) to premultiplied BGRA8.
pub(crate) fn pack_gray_to_bgra(gray: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let count = pixel_count(width, height);
    if gray.len() < count {
        return Err(format!(
            "truncated grayscale pixel data: got {} bytes, expected {count}",
            gray.len()
        ));
    }
    let mut out = alloc_zeroed(count * 4)?;
    for (src, dst) in gray[..count].iter().zip(out.chunks_exact_mut(4)) {
        dst[0] = *src;
        dst[1] = *src;
        dst[2] = *src;
        dst[3] = 255;
    }
    Ok(out)
}

/// Convert grayscale+alpha (2 bytes/pixel: gray, alpha) to premultiplied BGRA8.
pub(crate) fn pack_gray_alpha_to_bgra_premultiplied(
    gray_alpha: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let count = pixel_count(width, height);
    let need = count * 2;
    if gray_alpha.len() < need {
        return Err(format!(
            "truncated grayscale-alpha pixel data: got {} bytes, expected {need}",
            gray_alpha.len()
        ));
    }
    let mut out = alloc_zeroed(count * 4)?;
    for (src, dst) in gray_alpha[..need]
        .chunks_exact(2)
        .zip(out.chunks_exact_mut(4))
    {
        let alpha = src[1];
        let value = premultiply(src[0], alpha);
        dst[0] = value;
        dst[1] = value;
        dst[2] = value;
        dst[3] = alpha;
    }
    Ok(out)
}

/// Apply an EXIF orientation (1..=8) to an already-packed image.
///
/// Values outside `2..=8` leave the image unchanged. Pixel bytes are moved
/// verbatim, so premultiplied data stays premultiplied.
pub(crate) fn apply_orientation(img: ImageBuffer, orientation: u16) -> ImageBuffer {
    if !(2..=8).contains(&orientation) {
        return img;
    }
    let w = img.width as usize;
    let h = img.height as usize;
    if w == 0 || h == 0 {
        return img;
    }
    let swap_axes = matches!(orientation, 5..=8);
    let (dst_w, dst_h) = if swap_axes { (h, w) } else { (w, h) };
    let src = &img.data;
    let total = match dst_w
        .checked_mul(dst_h)
        .and_then(|p| p.checked_mul(4))
    {
        Some(n) => n,
        None => return img,
    };
    let mut dst: Vec<u8> = Vec::new();
    if dst.try_reserve_exact(total).is_err() {
        // Avoid aborting the process on allocation failure; fall back to the
        // un-oriented image rather than panicking under panic=abort.
        return img;
    }
    dst.resize(total, 0);

    for dy in 0..dst_h {
        for dx in 0..dst_w {
            let (sx, sy) = match orientation {
                2 => (w - 1 - dx, dy),
                3 => (w - 1 - dx, h - 1 - dy),
                4 => (dx, h - 1 - dy),
                5 => (dy, dx),
                6 => (dy, h - 1 - dx),
                7 => (w - 1 - dy, h - 1 - dx),
                8 => (w - 1 - dy, dx),
                _ => (dx, dy),
            };
            let src_index = (sy * w + sx) * 4;
            let dst_index = (dy * dst_w + dx) * 4;
            dst[dst_index..dst_index + 4].copy_from_slice(&src[src_index..src_index + 4]);
        }
    }

    ImageBuffer::new(dst_w as u32, dst_h as u32, dst)
}

/// Bilinearly downscale a premultiplied BGRA8 image so its longest side is at
/// most `max_side` pixels. Returns the image unchanged if already small enough.
pub(crate) fn downsample_bgra_to_fit(
    img: ImageBuffer,
    max_side: u32,
) -> Result<ImageBuffer, String> {
    let (width, height) = (img.width, img.height);
    if width == 0 || height == 0 || max_side == 0 || width.max(height) <= max_side {
        return Ok(img);
    }
    let scale = f64::from(max_side) / f64::from(width.max(height));
    let dst_w = ((f64::from(width) * scale).round() as u32).clamp(1, max_side);
    let dst_h = ((f64::from(height) * scale).round() as u32).clamp(1, max_side);
    let mut out = alloc_zeroed(dst_w as usize * dst_h as usize * 4)?;
    let src = &img.data;

    for dy in 0..dst_h {
        let src_y = ((f64::from(dy) + 0.5) * f64::from(height) / f64::from(dst_h) - 0.5)
            .clamp(0.0, f64::from(height - 1));
        let y0 = src_y.floor() as u32;
        let y1 = (y0 + 1).min(height - 1);
        let fy = src_y - f64::from(y0);
        for dx in 0..dst_w {
            let src_x = ((f64::from(dx) + 0.5) * f64::from(width) / f64::from(dst_w) - 0.5)
                .clamp(0.0, f64::from(width - 1));
            let x0 = src_x.floor() as u32;
            let x1 = (x0 + 1).min(width - 1);
            let fx = src_x - f64::from(x0);

            let p00 = ((y0 * width + x0) * 4) as usize;
            let p10 = ((y0 * width + x1) * 4) as usize;
            let p01 = ((y1 * width + x0) * 4) as usize;
            let p11 = ((y1 * width + x1) * 4) as usize;
            let dst_index = ((dy * dst_w + dx) * 4) as usize;
            for channel in 0..4 {
                let top = f64::from(src[p00 + channel]) * (1.0 - fx)
                    + f64::from(src[p10 + channel]) * fx;
                let bottom = f64::from(src[p01 + channel]) * (1.0 - fx)
                    + f64::from(src[p11 + channel]) * fx;
                let value = (top * (1.0 - fy) + bottom * fy).round();
                out[dst_index + channel] = value.clamp(0.0, 255.0) as u8;
            }
        }
    }

    Ok(ImageBuffer::new(dst_w, dst_h, out))
}

#[cfg(test)]
mod tests;
