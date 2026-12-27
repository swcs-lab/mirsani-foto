use super::checked_pixel_len;
use std::ffi::c_void;
use std::ptr;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt,
    ClientToScreen, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, RGBQUAD, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, UpdateLayeredWindowIndirect,
    UPDATELAYEREDWINDOWINFO, ULW_ALPHA, WS_EX_LAYERED,
};

/// Clipped, non-negative pixel rectangle in client space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl PixelRect {
    pub(crate) fn full(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            w: width,
            h: height,
        }
    }

    /// Clips a client-space dirty tuple to the surface; returns an empty rect
    /// when there is no overlap.
    pub(crate) fn from_dirty_clipped(
        width: u32,
        height: u32,
        dirty: (i32, i32, u32, u32),
    ) -> Self {
        let (x, y, w, h) = dirty;
        let x0 = (x as i64).max(0);
        let y0 = (y as i64).max(0);
        let x1 = (x as i64 + w as i64).min(width as i64);
        let y1 = (y as i64 + h as i64).min(height as i64);
        if x1 <= x0 || y1 <= y0 {
            return Self::empty();
        }
        Self {
            x: x0 as u32,
            y: y0 as u32,
            w: (x1 - x0) as u32,
            h: (y1 - y0) as u32,
        }
    }

    pub(crate) fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    pub(crate) fn is_full(&self, width: u32, height: u32) -> bool {
        self.x == 0 && self.y == 0 && self.w == width && self.h == height
    }

    pub(crate) fn right(&self) -> u32 {
        self.x.saturating_add(self.w)
    }

    pub(crate) fn bottom(&self) -> u32 {
        self.y.saturating_add(self.h)
    }

    pub(crate) fn intersect(&self, other: &Self) -> Self {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        if x1 <= x0 || y1 <= y0 {
            Self::empty()
        } else {
            Self {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            }
        }
    }

    pub(crate) fn union(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }

    pub(crate) fn to_rect(&self) -> RECT {
        RECT {
            left: self.x as i32,
            top: self.y as i32,
            right: self.right() as i32,
            bottom: self.bottom() as i32,
        }
    }
}

/// Reusable GDI memory-DC + top-down 32bpp DIB section used to present a
/// premultiplied BGRA buffer: borderless layered windows go through
/// `UpdateLayeredWindowIndirect(ULW_ALPHA)`; standard framed windows use GDI
/// `BitBlt` into the client area.
///
/// Both CPU and GPU backends hand their premultiplied BGRA CPU data to this
/// presenter, and dirty updates only copy/write and submit the changed region.
pub(crate) struct LayeredPresenter {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u8,
    surface_size: (u32, u32),
}

impl LayeredPresenter {
    pub(crate) fn new() -> Result<Self, String> {
        // SAFETY: CreateCompatibleDC with a null reference DC returns a fresh
        // memory DC; ownership is transferred to this struct.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return Err("CreateCompatibleDC failed for layered presentation".to_string());
        }
        Ok(Self {
            mem_dc,
            bitmap: HBITMAP::default(),
            old_bitmap: HGDIOBJ::default(),
            bits: ptr::null_mut(),
            surface_size: (0, 0),
        })
    }

    /// Releases the DIB section (used on resize so large surfaces don't linger).
    pub(crate) fn reset(&mut self) {
        // SAFETY: releases only objects this presenter created.
        unsafe { self.release_surface() };
    }

    /// Creates/recreates the DIB section to match `(width, height)`.
    pub(crate) fn ensure_surface(&mut self, width: u32, height: u32) -> Result<(), String> {
        if width == 0 || height == 0 {
            return Err(format!("cannot prepare zero-sized layered surface {width}x{height}"));
        }
        if width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(format!(
                "layered surface dimensions out of range: {width}x{height}"
            ));
        }
        let _ = checked_pixel_len(width, height)?;
        // SAFETY: GDI objects are owned by self and released on failure in
        // `ensure_surface_inner`.
        unsafe { self.ensure_surface_inner(width, height) }
    }

    /// Copies `rect` rows from a packed premultiplied BGRA8 buffer whose row
    /// stride is `width * 4` into the DIB bits.
    pub(crate) fn write_packed_rect(
        &mut self,
        width: u32,
        height: u32,
        rect: PixelRect,
        pixels: &[u8],
    ) -> Result<(), String> {
        if rect.is_empty() {
            return Ok(());
        }
        if self.surface_size != (width, height) || self.bits.is_null() {
            return Err("layered surface is not prepared for writing".to_string());
        }
        let expected = checked_pixel_len(width, height)?;
        if pixels.len() != expected {
            return Err(format!(
                "layered pixel buffer length mismatch: expected {expected}, got {}",
                pixels.len()
            ));
        }
        if rect.right() > width || rect.bottom() > height {
            return Err(format!(
                "layered copy rect ({},{},{},{}) exceeds surface {width}x{height}",
                rect.x, rect.y, rect.w, rect.h
            ));
        }
        // SAFETY: bounds were checked against the validated packed buffer and
        // the DIB bit pointer allocated for width * height * 4 bytes.
        unsafe {
            if rect.is_full(width, height) {
                ptr::copy_nonoverlapping(pixels.as_ptr(), self.bits, expected);
            } else {
                let row_bytes = rect.w as usize * 4;
                for row in 0..rect.h as usize {
                    let offset =
                        ((rect.y as usize + row) * width as usize + rect.x as usize) * 4;
                    ptr::copy_nonoverlapping(
                        pixels.as_ptr().add(offset),
                        self.bits.add(offset),
                        row_bytes,
                    );
                }
            }
        }
        Ok(())
    }

    /// Copies a mapped staging region (stored at the top-left of the mapped
    /// buffer, `rect.w * 4` valid bytes per row, `src_pitch` bytes between rows)
    /// into the DIB bits at `(rect.x, rect.y)`.
    ///
    /// SAFETY: `src` must point to at least `(rect.h - 1) * src_pitch +
    /// rect.w * 4` valid readable bytes for the duration of the call.
    pub(crate) unsafe fn write_mapped_rect(
        &mut self,
        width: u32,
        height: u32,
        rect: PixelRect,
        src: *const u8,
        src_pitch: u32,
    ) -> Result<(), String> {
        if rect.is_empty() {
            return Ok(());
        }
        if self.surface_size != (width, height) || self.bits.is_null() {
            return Err("layered surface is not prepared for mapped writing".to_string());
        }
        if rect.right() > width || rect.bottom() > height {
            return Err(format!(
                "mapped copy rect ({},{},{},{}) exceeds surface {width}x{height}",
                rect.x, rect.y, rect.w, rect.h
            ));
        }
        let row_bytes = rect.w as usize * 4;
        if src.is_null() || (src_pitch as usize) < row_bytes {
            return Err(format!(
                "invalid mapped source (pitch {src_pitch}, need {row_bytes})"
            ));
        }
        for row in 0..rect.h as usize {
            let src_row = src.add(row * src_pitch as usize);
            let dst_offset = ((rect.y as usize + row) * width as usize + rect.x as usize) * 4;
            ptr::copy_nonoverlapping(src_row, self.bits.add(dst_offset), row_bytes);
        }
        Ok(())
    }

    /// Submits the DIB to the layered window. `rect == None` updates the whole
    /// window; `Some(partial)` passes `prcDirty` so Windows only composites the
    /// changed region. The DIB bits outside `rect` must still hold the previous
    /// composed surface.
    pub(crate) fn present_rect(
        &mut self,
        hwnd: HWND,
        width: u32,
        height: u32,
        rect: Option<PixelRect>,
    ) -> Result<(), String> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        if hwnd.is_invalid() {
            return Err("layered presentation requires a valid HWND".to_string());
        }
        if let Some(r) = rect {
            if r.is_empty() {
                return Ok(());
            }
        }
        self.ensure_surface(width, height)?;

        // Standard framed windows paint the retained DIB directly into the
        // client area; borderless fullscreen overlays keep per-pixel alpha via
        // UpdateLayeredWindowIndirect.
        let is_layered =
            unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_LAYERED.0 as isize != 0 };
        if !is_layered {
            let target = rect.unwrap_or(PixelRect::full(width, height));
            if target.is_empty() {
                return Ok(());
            }
            let dst = target.to_rect();
            // SAFETY: dst is clipped to the surface dimensions and the source
            // memory DC owns the matching DIB section.
            unsafe {
                let hdc = GetDC(Some(hwnd));
                if hdc.is_invalid() {
                    return Err("GetDC(hwnd) failed for windowed presentation".to_string());
                }
                let result = BitBlt(
                    hdc,
                    dst.left,
                    dst.top,
                    target.w as i32,
                    target.h as i32,
                    Some(self.mem_dc),
                    dst.left,
                    dst.top,
                    SRCCOPY,
                );
                let _ = ReleaseDC(Some(hwnd), hdc);
                return result.map_err(|err| format!("BitBlt windowed present failed: {err}"));
            }
        }

        // SAFETY: all GDI handles/pointers used by the UpdateLayeredWindowIndirect
        // call point to locals or objects owned by self for the call duration.
        unsafe {
            let dst_point = client_origin_screen(hwnd)?;
            let src_point = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: width as i32,
                cy: height as i32,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let dirty_rect = rect
                .filter(|r| !r.is_empty() && !r.is_full(width, height))
                .map(|r| r.to_rect());

            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return Err("GetDC(NULL) failed for layered presentation".to_string());
            }
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                hdcDst: screen_dc,
                pptDst: &dst_point,
                psize: &size,
                hdcSrc: self.mem_dc,
                pptSrc: &src_point,
                crKey: COLORREF(0),
                pblend: &blend,
                dwFlags: ULW_ALPHA,
                prcDirty: match &dirty_rect {
                    Some(r) => r as *const RECT,
                    None => ptr::null(),
                },
            };
            let ok = UpdateLayeredWindowIndirect(hwnd, &info);
            let failure = if ok.as_bool() {
                None
            } else {
                Some(windows::core::Error::from_thread())
            };
            let _ = ReleaseDC(None, screen_dc);
            if let Some(err) = failure {
                return Err(format!("UpdateLayeredWindowIndirect failed: {err}"));
            }
        }
        Ok(())
    }

    /// Test-only snapshot of the DIB bits (what Windows last received).
    #[cfg(test)]
    pub(crate) fn debug_snapshot_bits(&self, width: u32, height: u32) -> Option<Vec<u8>> {
        if self.surface_size != (width, height) || self.bits.is_null() {
            return None;
        }
        let len = checked_pixel_len(width, height).ok()?;
        let mut out = vec![0u8; len];
        // SAFETY: bits points to a DIB allocation of width * height * 4 bytes.
        unsafe { ptr::copy_nonoverlapping(self.bits, out.as_mut_ptr(), len) };
        Some(out)
    }

    unsafe fn ensure_surface_inner(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.surface_size == (width, height)
            && !self.bitmap.0.is_null()
            && !self.bits.is_null()
        {
            return Ok(());
        }
        self.release_surface();

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative height selects a top-down DIB matching our rows.
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: checked_pixel_len(width, height)? as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD::default()],
        };

        let mut raw_bits: *mut c_void = ptr::null_mut();
        let bitmap = CreateDIBSection(
            Some(self.mem_dc),
            &bmi,
            DIB_RGB_COLORS,
            &mut raw_bits,
            None,
            0,
        )
        .map_err(|e| format!("CreateDIBSection({width}x{height}) failed: {e}"))?;
        if raw_bits.is_null() {
            let _ = DeleteObject(HGDIOBJ::from(bitmap));
            return Err("CreateDIBSection returned a null bit pointer".to_string());
        }

        let old_bitmap = SelectObject(self.mem_dc, HGDIOBJ::from(bitmap));
        let old_invalid = old_bitmap.0.is_null() || old_bitmap.0 as isize == -1;
        if old_invalid {
            let _ = DeleteObject(HGDIOBJ::from(bitmap));
            return Err("SelectObject failed for layered DIB section".to_string());
        }

        self.bitmap = bitmap;
        self.old_bitmap = old_bitmap;
        self.bits = raw_bits as *mut u8;
        self.surface_size = (width, height);
        Ok(())
    }

    unsafe fn release_surface(&mut self) {
        if !self.bitmap.0.is_null() && !self.mem_dc.is_invalid() {
            let _ = SelectObject(self.mem_dc, self.old_bitmap);
            let _ = DeleteObject(HGDIOBJ::from(self.bitmap));
        }
        self.bitmap = HBITMAP::default();
        self.old_bitmap = HGDIOBJ::default();
        self.bits = ptr::null_mut();
        self.surface_size = (0, 0);
    }
}

impl Drop for LayeredPresenter {
    fn drop(&mut self) {
        // SAFETY: frees only GDI objects owned by this presenter.
        unsafe {
            self.release_surface();
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
                self.mem_dc = HDC::default();
            }
        }
    }
}

/// Screen-space top-left of the window's client area, supporting windows at
/// nonzero coordinates as well as a (0, 0) fullscreen borderless window.
unsafe fn client_origin_screen(hwnd: HWND) -> Result<POINT, String> {
    let mut origin = POINT { x: 0, y: 0 };
    if ClientToScreen(hwnd, &mut origin).as_bool() {
        return Ok(origin);
    }
    // Fallback for unusual window states where ClientToScreen fails.
    let mut rect = RECT::default();
    GetWindowRect(hwnd, &mut rect)
        .map_err(|e| format!("ClientToScreen/GetWindowRect failed: {e}"))?;
    Ok(POINT {
        x: rect.left,
        y: rect.top,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_rects_clip_against_surface() {
        assert_eq!(
            PixelRect::from_dirty_clipped(10, 8, (-3, -2, 5, 4)),
            PixelRect { x: 0, y: 0, w: 2, h: 2 }
        );
        assert_eq!(
            PixelRect::from_dirty_clipped(10, 8, (8, 6, 100, 100)),
            PixelRect { x: 8, y: 6, w: 2, h: 2 }
        );
        assert!(PixelRect::from_dirty_clipped(10, 8, (10, 0, 5, 5)).is_empty());
        assert!(PixelRect::from_dirty_clipped(10, 8, (-10, 0, 5, 5)).is_empty());
        assert!(PixelRect::from_dirty_clipped(0, 0, (0, 0, 5, 5)).is_empty());
        // Overflow-safe on extreme inputs.
        let huge = PixelRect::from_dirty_clipped(16, 16, (i32::MIN, i32::MIN, u32::MAX, u32::MAX));
        assert_eq!(huge, PixelRect::full(16, 16));
    }

    #[test]
    fn rect_intersection_union_and_full() {
        let a = PixelRect { x: 2, y: 3, w: 6, h: 5 };
        let b = PixelRect { x: 5, y: 1, w: 4, h: 9 };
        assert_eq!(a.intersect(&b), PixelRect { x: 5, y: 3, w: 3, h: 5 });
        assert_eq!(a.union(&b), PixelRect { x: 2, y: 1, w: 7, h: 9 });
        assert!(a.intersect(&PixelRect::empty()).is_empty());
        assert_eq!(a.union(&PixelRect::empty()), a);
        assert!(PixelRect::full(4, 4).is_full(4, 4));
        assert!(!a.is_full(8, 8));
        assert_eq!(a.right(), 8);
        assert_eq!(a.bottom(), 8);
    }
}
