//! GIF decoding via `gif`: static images and the first frame of animations,
//! composited onto the logical screen and normalized to premultiplied BGRA8.

use super::{alloc_zeroed, icc::StraightPixels, validate_dimensions, MAX_PIXELS};
use crate::model::ImageBuffer;
use gif::{ColorOutput, DecodeOptions, MemoryLimit};
use std::io::Cursor;
use std::num::NonZeroU64;

pub fn decode(bytes: &[u8]) -> Result<ImageBuffer, String> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.check_frame_consistency(true);
    let limit =
        NonZeroU64::new(MAX_PIXELS * 4).ok_or_else(|| "invalid GIF memory limit".to_string())?;
    options.set_memory_limit(MemoryLimit::Bytes(limit));

    let mut decoder = options
        .read_info(Cursor::new(bytes))
        .map_err(|err| format!("GIF header error: {err}"))?;
    let (width, height) =
        validate_dimensions(u64::from(decoder.width()), u64::from(decoder.height()))?;
    let frame = decoder
        .read_next_frame()
        .map_err(|err| format!("GIF decode error: {err}"))?
        .ok_or_else(|| "GIF contains no frames".to_string())?;
    if frame.width == 0 || frame.height == 0 {
        return Err(format!(
            "GIF frame has zero dimensions ({}x{})",
            frame.width, frame.height
        ));
    }

    let frame_width = usize::from(frame.width);
    let frame_height = usize::from(frame.height);
    let frame_len = frame_width
        .checked_mul(frame_height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "GIF frame buffer size overflow".to_string())?;
    if frame.buffer.len() < frame_len {
        return Err(format!(
            "truncated GIF frame data: got {} bytes, expected {frame_len}",
            frame.buffer.len()
        ));
    }

    let canvas_width = width as usize;
    let canvas_height = height as usize;
    let canvas_len = canvas_width
        .checked_mul(canvas_height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "GIF canvas buffer size overflow".to_string())?;
    let left = usize::from(frame.left);
    let top = usize::from(frame.top);
    let right = left
        .checked_add(frame_width)
        .ok_or_else(|| "GIF frame offset overflow".to_string())?;
    let bottom = top
        .checked_add(frame_height)
        .ok_or_else(|| "GIF frame offset overflow".to_string())?;
    if right > canvas_width || bottom > canvas_height {
        return Err(format!(
            "GIF frame {}x{} at ({left},{top}) exceeds logical screen {width}x{height}",
            frame.width, frame.height
        ));
    }

    let mut canvas = alloc_zeroed(canvas_len)?;
    if left == 0 && top == 0 && frame_width == canvas_width && frame_height == canvas_height {
        canvas.copy_from_slice(&frame.buffer[..frame_len]);
    } else {
        for row in 0..frame_height {
            let src_start = row * frame_width * 4;
            let dst_start = ((top + row) * canvas_width + left) * 4;
            canvas[dst_start..dst_start + frame_width * 4]
                .copy_from_slice(&frame.buffer[src_start..src_start + frame_width * 4]);
        }
    }

    let pixels = StraightPixels::Rgba(canvas);
    let buffer = pixels.into_bgra_premultiplied(width, height)?;
    Ok(ImageBuffer::new(width, height, buffer))
}
