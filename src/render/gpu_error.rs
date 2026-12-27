use windows::core::{Error, HRESULT};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
};

fn is_device_loss(code: HRESULT) -> bool {
    code == DXGI_ERROR_DEVICE_REMOVED
        || code == DXGI_ERROR_DEVICE_RESET
        || code == DXGI_ERROR_DEVICE_HUNG
        || code == DXGI_ERROR_DRIVER_INTERNAL_ERROR
}

/// Converts a failed D3D11/DXGI/DComp call into a user-facing string, turning
/// device-removed/reset/hung failures into the explicit
/// `"GPU device removed/reset: ..."` prefix so callers know to fall back to CPU.
pub(super) fn classify_gpu_error(
    device: Option<&ID3D11Device>,
    context: &str,
    error: Error,
) -> String {
    let code = error.code();
    if !is_device_loss(code) {
        return format!("{context}: {error}");
    }
    let reason = match device {
        // SAFETY: plain COM query on an owned device pointer.
        Some(device) => unsafe {
            device
                .GetDeviceRemovedReason()
                .err()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "unknown device removal reason".to_string())
        },
        None => "device not available".to_string(),
    };
    format!("GPU device removed/reset: {context}: {error} (device reason: {reason})")
}

/// Same as `classify_gpu_error` for errors received as raw HRESULT + detail
/// text (for example from the tile upload worker thread).
pub(super) fn classify_gpu_hr(
    device: Option<&ID3D11Device>,
    context: &str,
    hr: i32,
    detail: &str,
) -> String {
    let error = if detail.is_empty() {
        Error::from_hresult(HRESULT(hr))
    } else {
        Error::new(HRESULT(hr), detail)
    };
    classify_gpu_error(device, context, error)
}

/// Error text used by the cfg(test) fault-injection path.
#[cfg(test)]
pub(super) fn simulated_device_removed(context: &str) -> String {
    format!("GPU device removed/reset: simulated device removal while {context}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_removed_and_reset_are_classified_with_clear_prefix() {
        for code in [
            DXGI_ERROR_DEVICE_REMOVED,
            DXGI_ERROR_DEVICE_RESET,
            DXGI_ERROR_DEVICE_HUNG,
            DXGI_ERROR_DRIVER_INTERNAL_ERROR,
        ] {
            let message = classify_gpu_error(None, "Present", Error::from_hresult(code));
            assert!(
                message.starts_with("GPU device removed/reset:"),
                "unexpected classification: {message}"
            );
            let via_hr = classify_gpu_hr(None, "Present", code.0, "detail");
            assert!(via_hr.starts_with("GPU device removed/reset:"));
        }
        let other = classify_gpu_error(
            None,
            "CreateTexture2D",
            Error::from_hresult(HRESULT(0x80070057u32 as i32)),
        );
        assert!(!other.starts_with("GPU device removed/reset:"));
        assert!(other.contains("CreateTexture2D"));
    }
}
