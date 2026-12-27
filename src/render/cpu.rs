use super::layered::{LayeredPresenter, PixelRect};
use super::{checked_pixel_len, validate_frame, RenderOutcome};
use crate::model::{Frame, ImageDraw, OverlayLayer, ViewTransform};
use windows::Win32::Foundation::HWND;

pub(crate) struct CpuRenderer {
    hwnd: HWND,
    width: u32,
    height: u32,
    /// Premultiplied BGRA8, top-down, packed `width * height * 4`.
    buffer: Vec<u8>,
    presenter: LayeredPresenter,
    /// Set after creation/resize/backend switch so the first render composes
    /// and presents the whole surface even if the frame carries a dirty rect.
    force_full: bool,
}

impl CpuRenderer {
    pub(crate) fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self, String> {
        let presenter = LayeredPresenter::new()?;
        let mut renderer = Self {
            hwnd,
            width: 0,
            height: 0,
            buffer: Vec::new(),
            presenter,
            force_full: true,
        };
        renderer.resize(width, height)?;
        Ok(renderer)
    }

    pub(crate) fn set_hwnd(&mut self, hwnd: HWND) {
        self.hwnd = hwnd;
    }

    pub(crate) fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        if width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(format!("CPU surface dimensions out of range: {width}x{height}"));
        }
        let len = checked_pixel_len(width, height)?;
        let mut buffer = Vec::new();
        if len > 0 {
            buffer
                .try_reserve_exact(len)
                .map_err(|e| format!("failed to allocate CPU surface {width}x{height}: {e:?}"))?;
            buffer.resize(len, 0u8);
        }
        self.width = width;
        self.height = height;
        self.buffer = buffer;
        self.presenter.reset();
        self.force_full = true;
        Ok(())
    }

    pub(crate) fn render(&mut self, frame: &Frame<'_>) -> Result<RenderOutcome, String> {
        validate_frame(self.width, self.height, frame)?;
        if self.width == 0 || self.height == 0 {
            return Ok(RenderOutcome::Presented);
        }

        let requested_full = self.force_full || frame.dirty.is_none();
        let rect = if requested_full {
            PixelRect::full(self.width, self.height)
        } else {
            let (x, y, w, h) = frame.dirty.expect("dirty checked above");
            PixelRect::from_dirty_clipped(self.width, self.height, (x, y, w, h))
        };
        if rect.is_empty() {
            return Ok(RenderOutcome::Presented);
        }

        rasterize_into_region_validated(
            self.width,
            self.height,
            frame,
            &mut self.buffer,
            rect,
        )?;

        let present_rect = if requested_full { None } else { Some(rect) };
        {
            let presenter = &mut self.presenter;
            let buffer = &self.buffer;
            presenter.ensure_surface(self.width, self.height)?;
            presenter.write_packed_rect(self.width, self.height, rect, buffer)?;
            presenter.present_rect(self.hwnd, self.width, self.height, present_rect)?;
        }
        self.force_full = false;
        Ok(RenderOutcome::Presented)
    }

    pub(crate) fn poll_present(&mut self) -> Result<RenderOutcome, String> {
        Ok(RenderOutcome::Presented)
    }

    #[cfg(test)]
    pub(crate) fn debug_presenter_snapshot(&self) -> Option<Vec<u8>> {
        self.presenter.debug_snapshot_bits(self.width, self.height)
    }
}

/// Rasterizes a complete frame into a premultiplied BGRA8 buffer.
///
/// `frame.background` is straight RGBA8 and is premultiplied while clearing;
/// `previous` is drawn first with opacity 1.0, `image` is drawn over it with
/// its clamped opacity, then overlays are composited in order.
///
/// Validates every input before touching `out`, so an error leaves the output
/// untouched.
#[allow(dead_code)]
pub(crate) fn rasterize_into(
    width: u32,
    height: u32,
    frame: &Frame<'_>,
    out: &mut [u8],
) -> Result<(), String> {
    validate_frame(width, height, frame)?;
    let rect = PixelRect::full(width, height);
    rasterize_into_region_validated(width, height, frame, out, rect)
}

/// Rasterizes `frame` only inside `rect` (client pixels), leaving every pixel
/// outside untouched. Used by dirty-rect updates and tests.
#[allow(dead_code)]
pub(crate) fn rasterize_into_region(
    width: u32,
    height: u32,
    frame: &Frame<'_>,
    out: &mut [u8],
    rect: PixelRect,
) -> Result<(), String> {
    validate_frame(width, height, frame)?;
    rasterize_into_region_validated(width, height, frame, out, rect)
}

pub(crate) fn rasterize_into_region_validated(
    width: u32,
    height: u32,
    frame: &Frame<'_>,
    out: &mut [u8],
    rect: PixelRect,
) -> Result<(), String> {
    let expected = checked_pixel_len(width, height)?;
    if out.len() != expected {
        return Err(format!(
            "CPU surface buffer length mismatch: expected {expected}, got {}",
            out.len()
        ));
    }
    if rect.is_empty() {
        return Ok(());
    }
    if rect.right() > width || rect.bottom() > height {
        return Err(format!(
            "CPU raster rect ({},{},{},{}) exceeds surface {width}x{height}",
            rect.x, rect.y, rect.w, rect.h
        ));
    }

    fill_background_region(out, width, frame.background, rect);

    if let Some(previous) = &frame.previous {
        draw_image(out, width, height, previous, 1.0, rect);
    }
    if let Some(current) = &frame.image {
        draw_image(
            out,
            width,
            height,
            current,
            current.opacity.clamp(0.0, 1.0),
            rect,
        );
    }

    for overlay in frame.overlays {
        draw_overlay(out, width, height, overlay, rect);
    }

    Ok(())
}

/// Converts the straight RGBA8 clear color into premultiplied BGRA8
/// (`[b*a, g*a, r*a, a]`). `[0, 0, 0, 0]` yields fully transparent pixels.
fn fill_background_region(out: &mut [u8], width: u32, background: [u8; 4], rect: PixelRect) {
    let [r, g, b, a] = background;
    let a32 = a as u32;
    let premul = |c: u8| -> u8 { ((c as u32 * a32 + 127) / 255) as u8 };
    let pixel = [premul(b), premul(g), premul(r), a];
    let row_bytes = width as usize * 4;
    let x_start = rect.x as usize * 4;
    let x_end = rect.right() as usize * 4;
    for y in rect.y..rect.bottom() {
        let row_start = y as usize * row_bytes;
        let row = &mut out[row_start + x_start..row_start + x_end];
        for chunk in row.chunks_exact_mut(4) {
            chunk.copy_from_slice(&pixel);
        }
    }
}

/// Maps a destination pixel center to source image edge coordinates.
///
/// Returns `(u, v)` where `u` ranges over `0..=img_w` and `v` over
/// `0..=img_h` in pixel-edge space (texel centers at half-integers). The
/// caller decides whether `(u, v)` falls inside the image quad.
#[allow(dead_code)]
fn map_dest_to_source(
    dest_x: f32,
    dest_y: f32,
    client_w: u32,
    client_h: u32,
    img_w: u32,
    img_h: u32,
    transform: &ViewTransform,
) -> (f32, f32) {
    let cx = client_w as f32 * 0.5 + transform.pan[0];
    let cy = client_h as f32 * 0.5 + transform.pan[1];
    let sx = dest_x - cx;
    let sy = dest_y - cy;
    let inv = 1.0 / transform.scale;
    let (a, b, c, d) = match transform.rotation % 4 {
        0 => (inv, 0.0, 0.0, inv),
        1 => (0.0, inv, -inv, 0.0),
        2 => (-inv, 0.0, 0.0, -inv),
        _ => (0.0, -inv, inv, 0.0),
    };
    let half_w = img_w as f32 * 0.5;
    let half_h = img_h as f32 * 0.5;
    (a * sx + b * sy + half_w, c * sx + d * sy + half_h)
}

/// Multiplies a premultiplied BGRA8 sample by `opacity` (all four channels).
fn scale_premul(pixel: &mut [u8; 4], opacity: f32) {
    for channel in pixel.iter_mut() {
        *channel = ((*channel as f32 * opacity) + 0.5).min(255.0) as u8;
    }
}

fn draw_image(
    out: &mut [u8],
    width: u32,
    height: u32,
    draw: &ImageDraw<'_>,
    opacity: f32,
    rect: PixelRect,
) {
    let image = draw.image;
    let transform = draw.transform;
    if image.width == 0 || image.height == 0 || transform.scale == 0.0 || opacity <= 0.0 {
        return;
    }

    let cx = width as f32 * 0.5 + transform.pan[0];
    let cy = height as f32 * 0.5 + transform.pan[1];
    let inv = 1.0 / transform.scale;
    let (a, b, c, d) = match transform.rotation % 4 {
        0 => (inv, 0.0, 0.0, inv),
        1 => (0.0, inv, -inv, 0.0),
        2 => (-inv, 0.0, 0.0, -inv),
        _ => (0.0, -inv, inv, 0.0),
    };
    let half_w = image.width as f32 * 0.5;
    let half_h = image.height as f32 * 0.5;
    let img_w_f = image.width as f32;
    let img_h_f = image.height as f32;
    let row_bytes = width as usize * 4;

    for y in rect.y..rect.bottom() {
        let sy = (y as f32 + 0.5) - cy;
        let sx_start = (rect.x as f32 + 0.5) - cx;
        let mut u = a * sx_start + b * sy + half_w;
        let mut v = c * sx_start + d * sy + half_h;
        let row_start = y as usize * row_bytes;
        let row = &mut out[row_start..row_start + row_bytes];

        for x in rect.x..rect.right() {
            if u >= 0.0 && u < img_w_f && v >= 0.0 && v < img_h_f {
                let mut src = sample_bilinear(image.width, image.height, &image.data, u, v);
                if opacity < 1.0 {
                    scale_premul(&mut src, opacity);
                }
                blend_over(&mut row[x as usize * 4..x as usize * 4 + 4], src);
            }
            u += a;
            v += c;
        }
    }
}

/// Bilinear sample in premultiplied BGRA with clamp-to-edge addressing.
/// `u` and `v` are pixel-edge coordinates (texel centers at `i + 0.5`).
fn sample_bilinear(w: u32, h: u32, data: &[u8], u: f32, v: f32) -> [u8; 4] {
    debug_assert!(w > 0 && h > 0);
    debug_assert_eq!(data.len(), w as usize * h as usize * 4);

    let max_x = (w - 1) as f32;
    let max_y = (h - 1) as f32;
    let fx = (u - 0.5).clamp(0.0, max_x);
    let fy = (v - 0.5).clamp(0.0, max_y);

    let x0f = fx.floor();
    let y0f = fy.floor();
    let x0 = x0f as usize;
    let y0 = y0f as usize;
    let x1 = (x0 + 1).min(w as usize - 1);
    let y1 = (y0 + 1).min(h as usize - 1);
    let tx = fx - x0f;
    let ty = fy - y0f;
    let wx = ((tx * 256.0 + 0.5) as u32).min(256);
    let wy = ((ty * 256.0 + 0.5) as u32).min(256);
    let wx0 = 256 - wx;
    let wy0 = 256 - wy;

    let p00 = texel(data, w, x0, y0);
    let p10 = texel(data, w, x1, y0);
    let p01 = texel(data, w, x0, y1);
    let p11 = texel(data, w, x1, y1);
    let w00 = wx0 * wy0;
    let w10 = wx * wy0;
    let w01 = wx0 * wy;
    let w11 = wx * wy;

    let mut result = [0u8; 4];
    for (channel, slot) in result.iter_mut().enumerate() {
        let sum = p00[channel] as u32 * w00
            + p10[channel] as u32 * w10
            + p01[channel] as u32 * w01
            + p11[channel] as u32 * w11;
        *slot = ((sum + 32768) >> 16).min(255) as u8;
    }
    result
}

fn texel(data: &[u8], w: u32, x: usize, y: usize) -> [u8; 4] {
    let index = (y * w as usize + x) * 4;
    [
        data[index],
        data[index + 1],
        data[index + 2],
        data[index + 3],
    ]
}

/// Premultiplied source-over: `dst = src + dst * (1 - src.a)`.
fn blend_over(dst: &mut [u8], src: [u8; 4]) {
    let src_a = src[3] as u32;
    if src_a == 0 {
        return;
    }
    if src_a == 255 {
        dst.copy_from_slice(&src);
        return;
    }
    let inv = 255 - src_a;
    for channel in 0..4 {
        let d = dst[channel] as u32;
        let value = src[channel] as u32 + (d * inv + 127) / 255;
        dst[channel] = value.min(255) as u8;
    }
}

fn draw_overlay(
    out: &mut [u8],
    width: u32,
    height: u32,
    overlay: &OverlayLayer,
    rect: PixelRect,
) {
    if overlay.width == 0 || overlay.height == 0 || rect.is_empty() {
        return;
    }
    let ox = overlay.x as i64;
    let oy = overlay.y as i64;
    let x_start = ox.max(rect.x as i64).max(0);
    let y_start = oy.max(rect.y as i64).max(0);
    let x_end = (ox + overlay.width as i64)
        .min(rect.right() as i64)
        .min(width as i64);
    let y_end = (oy + overlay.height as i64)
        .min(rect.bottom() as i64)
        .min(height as i64);
    if x_end <= x_start || y_end <= y_start || width == 0 {
        return;
    }

    let dst_stride = width as usize * 4;
    let src_stride = overlay.width as usize * 4;

    for dy in y_start..y_end {
        let sy = (dy - oy) as usize;
        let src_row = sy * src_stride;
        let dst_row = dy as usize * dst_stride;
        for dx in x_start..x_end {
            let sx = (dx - ox) as usize;
            let src_index = src_row + sx * 4;
            let dst_index = dst_row + dx as usize * 4;
            let src = [
                overlay.data[src_index],
                overlay.data[src_index + 1],
                overlay.data[src_index + 2],
                overlay.data[src_index + 3],
            ];
            blend_over(&mut out[dst_index..dst_index + 4], src);
        }
    }
}

#[cfg(test)]
#[path = "cpu_tests.rs"]
mod tests;
