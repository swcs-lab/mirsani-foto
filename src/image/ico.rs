//! ICO decoding via `ico`: selects the largest decodable icon entry (PNG or
//! BMP encoded), normalizes straight RGBA to premultiplied BGRA8.

use super::{icc::StraightPixels, validate_dimensions};
use crate::model::ImageBuffer;
use ico::{IconDir, IconDirEntry};
use std::cmp::Reverse;
use std::io::Cursor;

pub fn decode(bytes: &[u8]) -> Result<ImageBuffer, String> {
    let dir =
        IconDir::read(Cursor::new(bytes)).map_err(|err| format!("ICO header error: {err}"))?;
    let mut entries: Vec<&IconDirEntry> = dir.entries().iter().collect();
    if entries.is_empty() {
        return Err("ICO contains no images".to_string());
    }
    entries.sort_by_key(|entry| {
        (
            Reverse(u64::from(entry.width()) * u64::from(entry.height())),
            Reverse(entry.bits_per_pixel()),
        )
    });

    let mut last_error = "ICO contains no decodable images".to_string();
    for entry in entries {
        let (width, height) =
            match validate_dimensions(u64::from(entry.width()), u64::from(entry.height())) {
                Ok(dimensions) => dimensions,
                Err(err) => {
                    last_error = err;
                    continue;
                }
            };
        let image = match entry.decode() {
            Ok(image) => image,
            Err(err) => {
                last_error = format!("ICO image decode error: {err}");
                continue;
            }
        };
        if image.width() != width || image.height() != height {
            last_error = format!(
                "ICO image dimensions {}x{} do not match entry {}x{}",
                image.width(),
                image.height(),
                width,
                height
            );
            continue;
        }
        let expected = width as usize * height as usize * 4;
        let rgba = image.into_rgba_data();
        if rgba.len() != expected {
            last_error = format!(
                "ICO image pixel data size mismatch: got {} bytes, expected {expected}",
                rgba.len()
            );
            continue;
        }
        let pixels = StraightPixels::Rgba(rgba);
        let buffer = pixels.into_bgra_premultiplied(width, height)?;
        return Ok(ImageBuffer::new(width, height, buffer));
    }
    Err(last_error)
}
