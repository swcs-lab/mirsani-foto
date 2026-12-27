//! Minimal BMP parser: uncompressed 24-bit and 32-bit `BI_RGB` with
//! `BITMAPINFOHEADER` (or larger) / `BITMAPCOREHEADER`, bottom-up or top-down.

use super::{alloc_zeroed, validate_dimensions};
use crate::model::ImageBuffer;

pub fn decode(bytes: &[u8]) -> Result<ImageBuffer, String> {
    if bytes.len() < 14 || &bytes[..2] != b"BM" {
        return Err("invalid BMP: missing BM signature".to_string());
    }
    let pixel_offset = read_u32(bytes, 10)? as usize;
    let dib_size = read_u32(bytes, 14)? as usize;
    if dib_size == 0 || dib_size > bytes.len().saturating_sub(14) {
        return Err(format!(
            "invalid BMP: DIB header size {dib_size} does not fit in {} byte file",
            bytes.len()
        ));
    }
    if pixel_offset < 14 + dib_size {
        return Err(format!(
            "invalid BMP: pixel data offset {pixel_offset} overlaps the {dib_size}-byte DIB header"
        ));
    }

    let (width, height, bits_per_pixel, top_down) = if dib_size == 12 {
        // OS/2 BITMAPCOREHEADER: unsigned 16-bit width/height.
        if bytes.len() < 26 {
            return Err("truncated BMP: incomplete BITMAPCOREHEADER".to_string());
        }
        let width = u64::from(read_u16(bytes, 18)?);
        let height = u64::from(read_u16(bytes, 20)?);
        let bpp = u32::from(read_u16(bytes, 24)?);
        (width, height, bpp, false)
    } else if dib_size >= 40 {
        if bytes.len() < 14 + 40 {
            return Err("truncated BMP: incomplete BITMAPINFOHEADER".to_string());
        }
        let width_i32 = read_i32(bytes, 18)?;
        let height_i32 = read_i32(bytes, 22)?;
        if width_i32 <= 0 {
            return Err(format!("invalid BMP width {width_i32}"));
        }
        if height_i32 == 0 {
            return Err("invalid BMP height 0".to_string());
        }
        let bpp = u32::from(read_u16(bytes, 28)?);
        let compression = read_u32(bytes, 30)?;
        if compression != 0 {
            return Err(format!(
                "unsupported BMP compression method {compression} (only uncompressed BI_RGB is supported)"
            ));
        }
        (
            u64::from(width_i32.unsigned_abs()),
            u64::from(height_i32.unsigned_abs()),
            bpp,
            height_i32 < 0,
        )
    } else {
        return Err(format!(
            "unsupported BMP DIB header size {dib_size} (need BITMAPCOREHEADER or BITMAPINFOHEADER+)"
        ));
    };

    let (width, height) = validate_dimensions(width, height)?;
    let bytes_per_pixel: usize = match bits_per_pixel {
        24 => 3,
        32 => 4,
        other => {
            return Err(format!(
                "unsupported BMP bit depth {other} (only 24-bit and 32-bit BI_RGB are supported)"
            ));
        }
    };

    let width_usize = width as usize;
    let height_usize = height as usize;
    let row_bytes = width_usize
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| "BMP row size overflow".to_string())?;
    // BMP rows are padded to a 4-byte boundary.
    let stride = row_bytes
        .checked_add(3)
        .ok_or_else(|| "BMP stride overflow".to_string())?
        & !3;
    let needed = stride
        .checked_mul(height_usize)
        .ok_or_else(|| "BMP pixel data size overflow".to_string())?;
    let end = pixel_offset
        .checked_add(needed)
        .ok_or_else(|| "BMP pixel data offset overflow".to_string())?;
    if end > bytes.len() {
        return Err(format!(
            "truncated BMP pixel data: need {end} bytes, file has {}",
            bytes.len()
        ));
    }

    let mut out = alloc_zeroed(width_usize * height_usize * 4)?;
    for y in 0..height_usize {
        // Bottom-up files store the first row at the bottom; top-down already
        // has the top row first.
        let source_row = if top_down { y } else { height_usize - 1 - y };
        let row_start = pixel_offset + source_row * stride;
        let row = &bytes[row_start..row_start + row_bytes];
        let dst_row_start = y * width_usize * 4;
        for x in 0..width_usize {
            let src = &row[x * bytes_per_pixel..x * bytes_per_pixel + 3];
            let dst = &mut out[dst_row_start + x * 4..dst_row_start + x * 4 + 4];
            // Both 24-bit BGR and 32-bit BI_RGB BGRA store B, G, R; the 32-bit
            // fourth byte is reserved (not alpha), so output is opaque.
            dst[0] = src[0];
            dst[1] = src[1];
            dst[2] = src[2];
            dst[3] = 255;
        }
    }

    Ok(ImageBuffer::new(width, height, out))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let raw: [u8; 2] = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| format!("truncated BMP header at offset {offset}"))?
        .try_into()
        .expect("slice length checked");
    Ok(u16::from_le_bytes(raw))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let raw: [u8; 4] = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| format!("truncated BMP header at offset {offset}"))?
        .try_into()
        .expect("slice length checked");
    Ok(u32::from_le_bytes(raw))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32, String> {
    Ok(read_u32(bytes, offset)? as i32)
}
