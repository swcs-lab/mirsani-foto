use super::gpu_error::classify_gpu_error;
use windows::core::Interface;
use windows::Win32::Foundation::{GetLastError, HWND};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11DepthStencilView, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, IsWindowVisible, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWL_EXSTYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_SHOW, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP,
};

#[cfg(test)]
static DEBUG_DISABLE_DCOMP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
pub(super) fn set_debug_disable_dcomp(disabled: bool) {
    DEBUG_DISABLE_DCOMP.store(disabled, std::sync::atomic::Ordering::SeqCst);
}

pub(super) fn dcomp_disabled_for_tests() -> bool {
    #[cfg(test)]
    {
        DEBUG_DISABLE_DCOMP.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// Saved window style while the DirectComposition swapchain owns the window.
/// Restoring puts `WS_EX_LAYERED` back before swapping to the CPU/layered
/// backend (or when the GPU backend is dropped).
struct WindowStyleBackup {
    hwnd: HWND,
    original_exstyle: isize,
    changed: bool,
    was_visible: bool,
}

impl WindowStyleBackup {
    unsafe fn switch_to_composition(hwnd: HWND) -> Result<Self, String> {
        let original = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let layered = WS_EX_LAYERED.0 as isize;
        let no_redirection = WS_EX_NOREDIRECTIONBITMAP.0 as isize;
        // WS_EX_NOREDIRECTIONBITMAP cannot be added after window creation
        // (SetWindowLongPtr returns ERROR_INVALID_PARAMETER and can corrupt
        // the style). Require it at creation time; otherwise fall back to the
        // layered GPU path without touching the window.
        if original & no_redirection == 0 {
            return Err(
                "DirectComposition requires WS_EX_NOREDIRECTIONBITMAP at window creation".to_string(),
            );
        }
        let desired = original & !layered;
        let was_visible = IsWindowVisible(hwnd).as_bool();
        if desired == original {
            return Ok(Self {
                hwnd,
                original_exstyle: original,
                changed: false,
                was_visible,
            });
        }
        // Changing a layered window to a non-layered composition window while it
        // is visible leaves DWM compositing it opaque (transparent pixels render
        // black). Hide the window across the style change; `reveal()` shows it
        // again once the DirectComposition visual is committed.
        if was_visible {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        let fail = |backup: &mut Self, msg: String| -> String {
            let flags =
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
            let _ = SetWindowLongPtrW(backup.hwnd, GWL_EXSTYLE, backup.original_exstyle);
            let _ = SetWindowPos(backup.hwnd, None, 0, 0, 0, 0, flags);
            backup.changed = false;
            if backup.was_visible {
                let _ = ShowWindow(backup.hwnd, SW_SHOW);
            }
            msg
        };
        let mut backup = Self {
            hwnd,
            original_exstyle: original,
            changed: false,
            was_visible,
        };
        clear_last_error();
        let previous = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);
        if previous == 0 {
            let err = GetLastError();
            if err.0 != 0 {
                return Err(fail(
                    &mut backup,
                    format!(
                        "SetWindowLongPtrW(GWL_EXSTYLE) for DirectComposition failed (win32 error {})",
                        err.0
                    ),
                ));
            }
        }
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        if let Err(e) = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags) {
            return Err(fail(
                &mut backup,
                format!("SetWindowPos while switching to DirectComposition failed: {e}"),
            ));
        }
        if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) != desired {
            return Err(fail(
                &mut backup,
                "window extended style did not switch to WS_EX_NOREDIRECTIONBITMAP".to_string(),
            ));
        }
        backup.changed = true;
        Ok(backup)
    }

    /// Show the window again after a successful style switch.
    unsafe fn reveal(&self) {
        if self.was_visible {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
    }

    unsafe fn restore(&mut self) {
        if !self.changed {
            return;
        }
        let visible = IsWindowVisible(self.hwnd).as_bool();
        if visible {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        let _ = SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, self.original_exstyle);
        let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, flags);
        self.changed = false;
        if visible || self.was_visible {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
        self.was_visible = false;
    }
}

impl Drop for WindowStyleBackup {
    fn drop(&mut self) {
        // SAFETY: restores the saved style on the original HWND; failures are
        // ignored during cleanup.
        unsafe { self.restore() };
    }
}

unsafe fn clear_last_error() {
    windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::WIN32_ERROR(0));
}

/// DirectComposition + DXGI composition swapchain presentation state.
pub(super) struct DcompState {
    _dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    swap_chain: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    swap_size: (u32, u32),
    _style: WindowStyleBackup,
}

impl DcompState {
    pub(super) unsafe fn create(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        hwnd: HWND,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let factory: IDXGIFactory2 = CreateDXGIFactory1()
            .map_err(|e| classify_gpu_error(Some(device), "CreateDXGIFactory1", e))?;
        let swap_w = width.max(1);
        let swap_h = height.max(1);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: swap_w,
            Height: swap_h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };
        let swap_chain = factory
            .CreateSwapChainForComposition(device, &desc, None)
            .map_err(|e| {
                classify_gpu_error(Some(device), "CreateSwapChainForComposition", e)
            })?;
        let buffer: ID3D11Texture2D = swap_chain
            .GetBuffer(0)
            .map_err(|e| classify_gpu_error(Some(device), "swapchain GetBuffer", e))?;
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        device
            .CreateRenderTargetView(&buffer, None, Some(&mut rtv))
            .map_err(|e| classify_gpu_error(Some(device), "CreateRenderTargetView(composition)", e))?;
        let rtv = rtv.ok_or_else(|| "CreateRenderTargetView(composition) returned no view".to_string())?;

        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|e| classify_gpu_error(Some(device), "device cast to IDXGIDevice", e))?;
        let dcomp: IDCompositionDevice = DCompositionCreateDevice(Some(&dxgi_device))
            .map_err(|e| classify_gpu_error(Some(device), "DCompositionCreateDevice", e))?;

        // DirectComposition content needs WS_EX_NOREDIRECTIONBITMAP (and not
        // WS_EX_LAYERED) to composite transparently with the desktop. If this
        // fails, `style` drops and restores the original layered style.
        let style = WindowStyleBackup::switch_to_composition(hwnd)?;
        let target = dcomp
            .CreateTargetForHwnd(hwnd, true)
            .map_err(|e| classify_gpu_error(Some(device), "CreateTargetForHwnd", e))?;
        let visual = dcomp
            .CreateVisual()
            .map_err(|e| classify_gpu_error(Some(device), "CreateVisual", e))?;
        visual
            .SetContent(&swap_chain)
            .map_err(|e| classify_gpu_error(Some(device), "IDCompositionVisual::SetContent", e))?;
        target
            .SetRoot(&visual)
            .map_err(|e| classify_gpu_error(Some(device), "IDCompositionTarget::SetRoot", e))?;
        dcomp
            .Commit()
            .map_err(|e| classify_gpu_error(Some(device), "IDCompositionDevice::Commit", e))?;

        // Validate that the newly committed visual can present; a transparent
        // clear avoids showing uninitialized swapchain memory during the test.
        let targets = [Some(rtv.clone())];
        context.OMSetRenderTargets(Some(&targets), None::<&ID3D11DepthStencilView>);
        context.ClearRenderTargetView(&rtv, &[0.0, 0.0, 0.0, 0.0]);
        context.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
        swap_chain
            .Present(0, DXGI_PRESENT(0))
            .ok()
            .map_err(|e| classify_gpu_error(Some(device), "IDXGISwapChain1::Present(composition)", e))?;
        // The visual is committed and has a transparent frame: show the window
        // again after the layered -> composition style switch.
        style.reveal();

        Ok(Self {
            _dcomp: dcomp,
            _target: target,
            _visual: visual,
            swap_chain,
            rtv: Some(rtv),
            swap_size: (swap_w, swap_h),
            _style: style,
        })
    }

    pub(super) fn rtv(&self) -> Option<ID3D11RenderTargetView> {
        self.rtv.clone()
    }

    pub(super) fn has_target(&self) -> bool {
        self.rtv.is_some()
    }

    pub(super) unsafe fn resize(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        if width == 0 || height == 0 {
            context.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
            self.rtv = None;
            return Ok(());
        }
        if self.swap_size == (width, height) && self.rtv.is_some() {
            return Ok(());
        }
        context.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
        self.rtv = None;
        if self.swap_size != (width, height) {
            self.swap_chain
                .ResizeBuffers(
                    2,
                    width,
                    height,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
                .map_err(|e| classify_gpu_error(Some(device), "composition ResizeBuffers", e))?;
            self.swap_size = (width, height);
        }
        let buffer: ID3D11Texture2D = self
            .swap_chain
            .GetBuffer(0)
            .map_err(|e| classify_gpu_error(Some(device), "composition GetBuffer after resize", e))?;
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        device
            .CreateRenderTargetView(&buffer, None, Some(&mut rtv))
            .map_err(|e| classify_gpu_error(Some(device), "CreateRenderTargetView after composition resize", e))?;
        self.rtv = Some(rtv.ok_or_else(|| "CreateRenderTargetView returned no view".to_string())?);
        Ok(())
    }

    pub(super) unsafe fn present(&self, device: &ID3D11Device) -> Result<(), String> {
        self.swap_chain
            .Present(0, DXGI_PRESENT(0))
            .ok()
            .map_err(|e| classify_gpu_error(Some(device), "IDXGISwapChain1::Present(composition)", e))
    }
}
