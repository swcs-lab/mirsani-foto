mod cpu;
mod gpu;
mod gpu_dcomp;
mod gpu_error;
mod gpu_render;
mod gpu_resources;
mod gpu_upload;
mod layered;
mod tiles;

use crate::model::{Frame, ImageDraw};
use windows::Win32::Foundation::HWND;

/// Result of a render or poll call.
///
/// `Presented` means the frame (or all pending frames) has been submitted to
/// the layered window. `Pending` means the GPU is still completing an
/// asynchronous readback; call `poll_present` until it returns `Presented`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderOutcome {
    Presented,
    Pending,
}

enum Backend {
    Cpu(cpu::CpuRenderer),
    Gpu(gpu::GpuRenderer),
}

pub struct Renderer {
    backend: Backend,
    width: u32,
    height: u32,
}

impl Renderer {
    pub fn new_cpu(hwnd: HWND, width: u32, height: u32) -> Result<Self, String> {
        let cpu = cpu::CpuRenderer::new(hwnd, width, height)?;
        Ok(Self {
            backend: Backend::Cpu(cpu),
            width,
            height,
        })
    }

    pub fn try_switch_to_gpu(
        &mut self,
        hwnd: HWND,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let gpu = gpu::GpuRenderer::new(hwnd, width, height)?;
        gpu.verify()?;
        self.backend = Backend::Gpu(gpu);
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn fallback_to_cpu(
        &mut self,
        hwnd: HWND,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        match &mut self.backend {
            Backend::Cpu(cpu) => {
                cpu.set_hwnd(hwnd);
                cpu.resize(width, height)?;
                self.width = width;
                self.height = height;
                Ok(())
            }
            Backend::Gpu(_) => {
                let cpu = cpu::CpuRenderer::new(hwnd, width, height)?;
                self.backend = Backend::Cpu(cpu);
                self.width = width;
                self.height = height;
                Ok(())
            }
        }
    }

    pub fn is_gpu(&self) -> bool {
        matches!(self.backend, Backend::Gpu(_))
    }

    /// Rebind presentation to a recreated top-level window (windowed mode uses
    /// a clean standard window without layered/composition extended styles).
    pub fn set_hwnd(&mut self, hwnd: HWND) {
        match &mut self.backend {
            Backend::Cpu(cpu) => cpu.set_hwnd(hwnd),
            Backend::Gpu(gpu) => gpu.set_hwnd(hwnd),
        }
    }

    pub fn backend_name(&self) -> &'static str {
        if self.is_gpu() {
            "GPU (D3D11)"
        } else {
            "CPU"
        }
    }

    /// True when the GPU backend is presenting through DirectComposition
    /// (DXGI composition swapchain) rather than the layered-window fallback.
    pub fn uses_direct_composition(&self) -> bool {
        match &self.backend {
            Backend::Gpu(gpu) => gpu.uses_direct_composition(),
            Backend::Cpu(_) => false,
        }
    }

    /// True when the last GPU render drew placeholder tiles or still has async
    /// tile uploads in flight, so the caller should re-render once uploads settle.
    pub fn needs_upload_recompose(&self) -> bool {
        match &self.backend {
            Backend::Cpu(_) => false,
            Backend::Gpu(gpu) => gpu.needs_upload_recompose(),
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        match &mut self.backend {
            Backend::Cpu(cpu) => cpu.resize(width, height)?,
            Backend::Gpu(gpu) => gpu.resize(width, height)?,
        }
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn render(&mut self, frame: &Frame<'_>) -> Result<RenderOutcome, String> {
        if frame.width != self.width || frame.height != self.height {
            self.resize(frame.width, frame.height)?;
        }
        match &mut self.backend {
            Backend::Cpu(cpu) => cpu.render(frame),
            Backend::Gpu(gpu) => gpu.render(frame),
        }
    }

    /// Advances any pending asynchronous GPU readback/present without blocking.
    /// CPU always returns `Presented`.
    pub fn poll_present(&mut self) -> Result<RenderOutcome, String> {
        match &mut self.backend {
            Backend::Cpu(cpu) => cpu.poll_present(),
            Backend::Gpu(gpu) => gpu.poll_present(),
        }
    }

    #[cfg(test)]
    pub(crate) fn debug_presenter_snapshot(&self) -> Option<Vec<u8>> {
        match &self.backend {
            Backend::Cpu(cpu) => cpu.debug_presenter_snapshot(),
            Backend::Gpu(gpu) => gpu.debug_presenter_snapshot(),
        }
    }

    #[cfg(test)]
    pub(crate) fn debug_offscreen_pixels(&mut self) -> Result<Option<Vec<u8>>, String> {
        match &mut self.backend {
            Backend::Cpu(_) => Ok(None),
            Backend::Gpu(gpu) => {
                // SAFETY: read-only copy of the offscreen target into a free
                // staging slot; tests drain pending work before calling.
                unsafe { gpu.debug_readback_offscreen().map(Some) }
            }
        }
    }

    /// Test-only controls used by the hidden smoke test and fault-injection tests.
    #[cfg(test)]
    pub(crate) fn debug_set_dcomp_disabled(disabled: bool) {
        gpu_dcomp::set_debug_disable_dcomp(disabled);
    }

    #[cfg(test)]
    pub(crate) fn debug_set_hold_uploads(hold: bool) {
        gpu_upload::set_debug_hold_uploads(hold);
    }

    /// Number of asynchronous tile uploads currently in flight (0 for CPU).
    pub fn pending_tile_uploads(&self) -> usize {
        match &self.backend {
            Backend::Cpu(_) => 0,
            Backend::Gpu(gpu) => gpu.pending_upload_count(),
        }
    }

    #[cfg(test)]
    pub(crate) fn debug_pending_upload_count(&self) -> usize {
        self.pending_tile_uploads()
    }

    #[cfg(test)]
    pub(crate) fn debug_set_gpu_fault(&mut self, mode: u8) {
        if let Backend::Gpu(gpu) = &mut self.backend {
            gpu.debug_set_fault(mode);
        }
    }

    #[cfg(test)]
    pub(crate) fn debug_last_render_used_placeholder(&self) -> bool {
        match &self.backend {
            Backend::Cpu(_) => false,
            Backend::Gpu(gpu) => gpu.last_render_used_placeholder,
        }
    }

    #[cfg(test)]
    pub(crate) fn debug_gpu_sampler_is_anisotropic(&self) -> bool {
        match &self.backend {
            Backend::Cpu(_) => false,
            Backend::Gpu(gpu) => gpu.debug_sampler_is_anisotropic(),
        }
    }

    #[cfg(test)]
    pub(crate) fn debug_gpu_cache_budgets(&self) -> (usize, usize) {
        match &self.backend {
            Backend::Cpu(_) => (0, 0),
            Backend::Gpu(gpu) => gpu.debug_cache_budgets(),
        }
    }
}

/// Returns the byte size of a packed BGRA8 surface after overflow checks.
/// The result is capped to what a 32-bit pitch/size field can describe.
#[allow(dead_code)]
pub(crate) fn checked_pixel_len(width: u32, height: u32) -> Result<usize, String> {
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| format!("surface dimensions overflow: {width}x{height}"))?;
    let bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| format!("surface byte size overflow: {width}x{height}"))?;
    if bytes > u32::MAX as usize {
        return Err(format!("surface too large: {width}x{height} ({bytes} bytes)"));
    }
    Ok(bytes)
}

/// Validates frame dimensions and all referenced buffers before either backend
/// mutates any render target. Pure function so both CPU and GPU share it.
pub(crate) fn validate_frame(width: u32, height: u32, frame: &Frame<'_>) -> Result<(), String> {
    if frame.width != width || frame.height != height {
        return Err(format!(
            "frame size {}x{} does not match surface size {width}x{height}",
            frame.width, frame.height
        ));
    }

    if let Some(draw) = &frame.previous {
        // `previous` is always drawn opaque (opacity multiplier 1.0), so its
        // `opacity` field is ignored and not validated.
        validate_draw(draw, "previous", false)?;
    }
    if let Some(draw) = &frame.image {
        validate_draw(draw, "image", true)?;
    }

    for (index, overlay) in frame.overlays.iter().enumerate() {
        let expected = checked_pixel_len(overlay.width, overlay.height)?;
        if overlay.data.len() != expected {
            return Err(format!(
                "overlay {index} buffer length mismatch: expected {expected} bytes for {}x{}, got {}",
                overlay.width,
                overlay.height,
                overlay.data.len()
            ));
        }
    }

    Ok(())
}

fn validate_draw(draw: &ImageDraw<'_>, label: &str, check_opacity: bool) -> Result<(), String> {
    let image = draw.image;
    let expected = checked_pixel_len(image.width, image.height)?;
    if image.data.len() != expected {
        return Err(format!(
            "{label} buffer length mismatch: expected {expected} bytes for {}x{}, got {}",
            image.width,
            image.height,
            image.data.len()
        ));
    }
    let t = draw.transform;
    if !t.scale.is_finite() || !t.pan[0].is_finite() || !t.pan[1].is_finite() {
        return Err(format!("{label} view transform contains non-finite values"));
    }
    if check_opacity && !draw.opacity.is_finite() {
        return Err(format!("{label} opacity is not finite"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
