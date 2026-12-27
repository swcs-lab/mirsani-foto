use super::tiles::TileKey;
use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_GENERATE_MIPS,
    D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_SRV,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11CommandList, ID3D11Device,
    ID3D11DeviceContext, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

#[cfg(test)]
static DEBUG_HOLD_UPLOADS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
pub(super) fn set_debug_hold_uploads(hold: bool) {
    DEBUG_HOLD_UPLOADS.store(hold, std::sync::atomic::Ordering::SeqCst);
}

/// Packed tile pixels copied from the caller's image buffer so the worker can
/// upload them safely after `render` returns.
pub(super) struct UploadRequest {
    pub(super) key: TileKey,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) data: Vec<u8>,
    pub(super) bytes: usize,
}

pub(super) struct UploadResult {
    pub(super) key: TileKey,
    pub(super) bytes: usize,
    pub(super) texture: Option<ID3D11Texture2D>,
    pub(super) srv: Option<ID3D11ShaderResourceView>,
    pub(super) command_list: Option<ID3D11CommandList>,
    pub(super) error_hr: i32,
    pub(super) error_context: String,
    pub(super) error_message: String,
}

// D3D11 device, texture, SRV, and command-list COM objects are free-threaded;
// the worker creates them on the same device and the main thread executes the
// finished command list on the immediate context.
unsafe impl Send for UploadResult {}

struct SendDevice(ID3D11Device);
unsafe impl Send for SendDevice {}

pub(super) struct UploadWorker {
    tx: Sender<UploadRequest>,
    rx: Receiver<UploadResult>,
    _thread: JoinHandle<()>,
}

impl UploadWorker {
    pub(super) fn spawn(device: &ID3D11Device) -> Result<Self, String> {
        let (request_tx, request_rx) = channel::<UploadRequest>();
        let (result_tx, result_rx) = channel::<UploadResult>();
        let worker_device = SendDevice(device.clone());
        let thread = std::thread::Builder::new()
            .name("mirsani-tile-upload".to_string())
            .spawn(move || worker_main(worker_device, request_rx, result_tx))
            .map_err(|e| format!("failed to spawn tile upload worker: {e}"))?;
        Ok(Self {
            tx: request_tx,
            rx: result_rx,
            _thread: thread,
        })
    }

    pub(super) fn request(&self, request: UploadRequest) -> Result<(), String> {
        self.tx
            .send(request)
            .map_err(|_| "tile upload worker has stopped".to_string())
    }

    pub(super) fn try_recv(&self) -> Result<UploadResult, TryRecvError> {
        self.rx.try_recv()
    }
}

fn worker_main(
    device: SendDevice,
    requests: Receiver<UploadRequest>,
    results: Sender<UploadResult>,
) {
    let device = device.0;
    let deferred = unsafe {
        let mut context: Option<ID3D11DeviceContext> = None;
        match device.CreateDeferredContext(0, Some(&mut context)) {
            Ok(()) => context.ok_or_else(|| "CreateDeferredContext returned no context".to_string()),
            Err(e) => Err(format!("{e}")),
        }
    };
    let deferred = match deferred {
        Ok(context) => context,
        Err(message) => {
            while let Ok(request) = requests.recv() {
                let result = UploadResult {
                    key: request.key,
                    bytes: request.bytes,
                    texture: None,
                    srv: None,
                    command_list: None,
                    error_hr: 0x887A0001u32 as i32, // DXGI_ERROR_INVALID_CALL
                    error_context: "CreateDeferredContext(tile upload worker)".to_string(),
                    error_message: message.clone(),
                };
                if results.send(result).is_err() {
                    break;
                }
            }
            return;
        }
    };

    while let Ok(request) = requests.recv() {
        #[cfg(test)]
        while DEBUG_HOLD_UPLOADS.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::yield_now();
        }
        let result = unsafe { build_upload(&device, &deferred, request) };
        if results.send(result).is_err() {
            break;
        }
    }
}

unsafe fn build_upload(
    device: &ID3D11Device,
    deferred: &ID3D11DeviceContext,
    request: UploadRequest,
) -> UploadResult {
    let make_error = |context: &str, error: windows::core::Error, key: TileKey, bytes: usize| {
        UploadResult {
            key,
            bytes,
            texture: None,
            srv: None,
            command_list: None,
            error_hr: error.code().0,
            error_context: context.to_string(),
            error_message: format!("{error}"),
        }
    };

    let width = request.width;
    let height = request.height;
    if width == 0 || height == 0 {
        return UploadResult {
            key: request.key,
            bytes: request.bytes,
            texture: None,
            srv: None,
            command_list: None,
            error_hr: 0x80070057u32 as i32, // E_INVALIDARG
            error_context: "tile upload dimensions".to_string(),
            error_message: format!("invalid tile size {width}x{height}"),
        };
    }

    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 0,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    if let Err(error) = device.CreateTexture2D(&desc, None, Some(&mut texture)) {
        return make_error("CreateTexture2D(async tile)", error, request.key, request.bytes);
    }
    let Some(texture) = texture else {
        return UploadResult {
            key: request.key,
            bytes: request.bytes,
            texture: None,
            srv: None,
            command_list: None,
            error_hr: 0x80004005u32 as i32,
            error_context: "CreateTexture2D(async tile)".to_string(),
            error_message: "CreateTexture2D returned no texture".to_string(),
        };
    };

    let row_pitch = width.checked_mul(4).unwrap_or(0);
    let slice_pitch = row_pitch.checked_mul(height).unwrap_or(0);
    let needed = (height as usize - 1) * row_pitch as usize + width as usize * 4;
    if row_pitch == 0 || request.data.len() < needed {
        return UploadResult {
            key: request.key,
            bytes: request.bytes,
            texture: None,
            srv: None,
            command_list: None,
            error_hr: 0x80070057u32 as i32,
            error_context: "tile upload data".to_string(),
            error_message: format!(
                "tile upload buffer too small: need {needed}, have {}",
                request.data.len()
            ),
        };
    }
    deferred.UpdateSubresource(
        &texture,
        0,
        None,
        request.data.as_ptr() as *const c_void,
        row_pitch,
        slice_pitch,
    );

    let mip_levels = 32 - width.max(height).leading_zeros();
    let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: mip_levels,
            },
        },
    };
    let mut srv: Option<ID3D11ShaderResourceView> = None;
    if let Err(error) = device.CreateShaderResourceView(&texture, Some(&srv_desc), Some(&mut srv)) {
        return make_error(
            "CreateShaderResourceView(async tile)",
            error,
            request.key,
            request.bytes,
        );
    }
    let Some(srv) = srv else {
        return UploadResult {
            key: request.key,
            bytes: request.bytes,
            texture: None,
            srv: None,
            command_list: None,
            error_hr: 0x80004005u32 as i32,
            error_context: "CreateShaderResourceView(async tile)".to_string(),
            error_message: "CreateShaderResourceView returned no view".to_string(),
        };
    };

    deferred.GenerateMips(&srv);
    let mut command_list: Option<ID3D11CommandList> = None;
    if let Err(error) = deferred.FinishCommandList(false, Some(&mut command_list)) {
        return make_error(
            "FinishCommandList(async tile)",
            error,
            request.key,
            request.bytes,
        );
    }
    let Some(command_list) = command_list else {
        return UploadResult {
            key: request.key,
            bytes: request.bytes,
            texture: None,
            srv: None,
            command_list: None,
            error_hr: 0x80004005u32 as i32,
            error_context: "FinishCommandList(async tile)".to_string(),
            error_message: "FinishCommandList returned no command list".to_string(),
        };
    };

    UploadResult {
        key: request.key,
        bytes: request.bytes,
        texture: Some(texture),
        srv: Some(srv),
        command_list: Some(command_list),
        error_hr: 0,
        error_context: String::new(),
        error_message: String::new(),
    }
}
