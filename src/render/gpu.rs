use super::gpu_dcomp::{dcomp_disabled_for_tests, DcompState};
use super::gpu_upload::UploadWorker;
use super::gpu_resources::{
    create_offscreen, create_overlay_texture, Offscreen, OverlayTexture, TileTexture, Vertex,
    STAGING_SLOT_COUNT,
};
use super::layered::{LayeredPresenter, PixelRect};
use super::tiles::{
    clamp_cache_budgets, ByteLruCache, OverlayKey, TileKey, IMAGE_CACHE_BUDGET_BYTES,
    OVERLAY_CACHE_BUDGET_BYTES,
};
use super::{checked_pixel_len, validate_frame, RenderOutcome};
use crate::model::Frame;
use std::collections::{HashSet, VecDeque};
use windows::core::{PCSTR, Interface};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VERTEX_BUFFER, D3D11_BUFFER_DESC,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_ALWAYS, D3D11_CPU_ACCESS_WRITE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE, D3D11_FILL_SOLID,
    D3D11_FILTER_ANISOTROPIC, D3D11_INPUT_ELEMENT_DESC, D3D11_INPUT_PER_VERTEX_DATA,
    D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC,
    D3D11CreateDevice, ID3D11BlendState, ID3D11Buffer, ID3D11ClassLinkage,
    ID3D11DepthStencilView, ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout,
    ID3D11PixelShader, ID3D11RasterizerState, ID3D11SamplerState, ID3D11ShaderResourceView,
    ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter3, IDXGIDevice, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
};

/// Precompiled with the Windows 10 SDK `fxc` (see shaders/quad.hlsl).
const VS_BYTECODE: &[u8] = include_bytes!("../../shaders/quad_vs.cso");
const PS_BYTECODE: &[u8] = include_bytes!("../../shaders/quad_ps.cso");

/// Maximum dimension of any single GPU texture. Images larger than this are
/// split into tiles with a 1-texel bilinear halo around each tile.
const MAX_TILE_DIM: u32 = 4096;
/// Maximum number of in-flight asynchronous tile upload requests.
pub(super) const MAX_PENDING_UPLOADS: usize = 64;

pub(crate) struct GpuRenderer {
    pub(super) hwnd: HWND,
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) vs: ID3D11VertexShader,
    pub(super) ps: ID3D11PixelShader,
    pub(super) input_layout: ID3D11InputLayout,
    pub(super) sampler: ID3D11SamplerState,
    pub(super) blend: ID3D11BlendState,
    pub(super) blend_replace: ID3D11BlendState,
    pub(super) rasterizer: ID3D11RasterizerState,
    pub(super) vertex_buffer: ID3D11Buffer,
    /// 1x1 texture holding the premultiplied background for partial clears.
    pub(super) bg_texture: ID3D11Texture2D,
    pub(super) bg_srv: ID3D11ShaderResourceView,
    /// 1x1 neutral-gray placeholder shown while a tile upload is in flight.
    pub(super) placeholder_srv: ID3D11ShaderResourceView,
    _placeholder_texture: ID3D11Texture2D,
    pub(super) offscreen: Option<Offscreen>,
    pub(super) dcomp: Option<DcompState>,
    pub(super) presenter: LayeredPresenter,
    pub(super) tile_cache: ByteLruCache<TileKey, TileTexture>,
    pub(super) overlay_cache: ByteLruCache<OverlayKey, OverlayTexture>,
    pub(super) max_tile_dim: u32,
    pub(super) force_full: bool,
    /// Dirty rect associated with each staging slot (`None` = slot free).
    pub(super) staging_rects: [Option<PixelRect>; STAGING_SLOT_COUNT],
    /// FIFO order of pending layered staging slot indices.
    pub(super) pending_order: VecDeque<usize>,
    /// Offscreen changes not yet copied into a staging slot (ring full).
    pub(super) deferred_rect: Option<PixelRect>,
    pub(super) upload_worker: Option<UploadWorker>,
    pub(super) pending_uploads: HashSet<TileKey>,
    /// True when the last render drew at least one placeholder tile.
    pub(super) rendered_with_placeholder: bool,
    #[cfg(test)]
    pub(super) last_render_used_placeholder: bool,
    #[cfg(test)]
    fault_injection: u8,
}

impl GpuRenderer {
    pub(crate) fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self, String> {
        if width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(format!("GPU surface dimensions out of range: {width}x{height}"));
        }
        let _ = checked_pixel_len(width, height)?;
        // SAFETY: all COM/GDI objects are owned by the returned renderer.
        unsafe { Self::create(hwnd, width, height) }
    }

    pub(crate) fn verify(&self) -> Result<(), String> {
        // SAFETY: plain COM query.
        unsafe {
            self.device
                .GetDeviceRemovedReason()
                .map_err(|e| super::gpu_error::classify_gpu_error(Some(&self.device), "D3D11 device verification", e))?;
        }
        if self.width > 0 && self.height > 0 {
            if self.dcomp.is_some() {
                if self.dcomp.as_ref().map(|d| d.has_target()).unwrap_or(false) == false {
                    return Err("DirectComposition target was not created".to_string());
                }
            } else if self.offscreen.is_none() {
                return Err("D3D11 offscreen render target was not created".to_string());
            }
        }
        Ok(())
    }

    pub(super) fn uses_direct_composition(&self) -> bool {
        self.dcomp.is_some()
    }

    pub(crate) fn set_hwnd(&mut self, hwnd: HWND) {
        self.hwnd = hwnd;
    }

    #[cfg(test)]
    pub(super) fn debug_set_fault(&mut self, mode: u8) {
        self.fault_injection = mode;
    }

    /// Number of asynchronous tile uploads currently in flight.
    pub(super) fn pending_upload_count(&self) -> usize {
        self.pending_uploads.len()
    }

    pub(super) fn needs_upload_recompose(&self) -> bool {
        !self.pending_uploads.is_empty() || self.rendered_with_placeholder
    }

    #[cfg(test)]
    pub(super) fn debug_sampler_is_anisotropic(&self) -> bool {
        let mut desc = D3D11_SAMPLER_DESC::default();
        // SAFETY: plain COM query on an owned sampler.
        unsafe { self.sampler.GetDesc(&mut desc) };
        desc.Filter == D3D11_FILTER_ANISOTROPIC && desc.MaxAnisotropy == 8
    }

    #[cfg(test)]
    pub(super) fn debug_cache_budgets(&self) -> (usize, usize) {
        (self.tile_cache.budget(), self.overlay_cache.budget())
    }

    pub(crate) fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        // SAFETY: targets are released before replacement; see resize_inner.
        unsafe { self.resize_inner(width, height) }
    }

    pub(crate) fn render(&mut self, frame: &Frame<'_>) -> Result<RenderOutcome, String> {
        if frame.width != self.width || frame.height != self.height {
            self.resize(frame.width, frame.height)?;
        }
        validate_frame(self.width, self.height, frame)?;
        #[cfg(test)]
        if self.fault_injection == 1 {
            self.fault_injection = 0;
            return Err(super::gpu_error::simulated_device_removed("render"));
        }
        if self.width == 0 || self.height == 0 {
            return Ok(RenderOutcome::Presented);
        }
        self.rendered_with_placeholder = false;
        // SAFETY: validated frame and resources owned by self.
        let result = unsafe {
            if self.dcomp.is_some() {
                self.render_dcomp_inner(frame)
            } else {
                self.render_layered_inner(frame)
            }
        };
        #[cfg(test)]
        {
            self.last_render_used_placeholder = self.rendered_with_placeholder;
        }
        result
    }

    pub(crate) fn poll_present(&mut self) -> Result<RenderOutcome, String> {
        #[cfg(test)]
        if self.fault_injection == 2 {
            self.fault_injection = 0;
            return Err(super::gpu_error::simulated_device_removed("poll_present"));
        }
        // SAFETY: processes only worker results, staging slots, and swapchain owned by self.
        unsafe {
            self.drain_completed_uploads()?;
            if self.width == 0 || self.height == 0 {
                return Ok(if self.pending_uploads.is_empty() {
                    RenderOutcome::Presented
                } else {
                    RenderOutcome::Pending
                });
            }
            if self.dcomp.is_some() {
                Ok(if self.pending_uploads.is_empty() {
                    RenderOutcome::Presented
                } else {
                    RenderOutcome::Pending
                })
            } else {
                self.poll_present_layered_inner()
            }
        }
    }

    unsafe fn create(hwnd: HWND, width: u32, height: u32) -> Result<Self, String> {
        let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_0];
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .map_err(|e| super::gpu_error::classify_gpu_error(None, "D3D11CreateDevice", e))?;
        let device = device.ok_or_else(|| "D3D11CreateDevice returned no device".to_string())?;
        let context =
            context.ok_or_else(|| "D3D11CreateDevice returned no context".to_string())?;

        let mut vs: Option<ID3D11VertexShader> = None;
        device
            .CreateVertexShader(VS_BYTECODE, None::<&ID3D11ClassLinkage>, Some(&mut vs))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreateVertexShader", e))?;
        let vs = vs.ok_or_else(|| "CreateVertexShader returned no shader".to_string())?;

        let mut ps: Option<ID3D11PixelShader> = None;
        device
            .CreatePixelShader(PS_BYTECODE, None::<&ID3D11ClassLinkage>, Some(&mut ps))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreatePixelShader", e))?;
        let ps = ps.ok_or_else(|| "CreatePixelShader returned no shader".to_string())?;

        let elements = [
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(b"POSITION\0".as_ptr()),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(b"TEXCOORD\0".as_ptr()),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 8,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(b"TEXCOORD\0".as_ptr()),
                SemanticIndex: 1,
                Format: DXGI_FORMAT_R32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 16,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
        ];
        let mut input_layout: Option<ID3D11InputLayout> = None;
        device
            .CreateInputLayout(&elements, VS_BYTECODE, Some(&mut input_layout))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreateInputLayout", e))?;
        let input_layout =
            input_layout.ok_or_else(|| "CreateInputLayout returned no layout".to_string())?;

        // Anisotropic filtering (with trilinear mip blending) improves
        // downscale quality; MaxAnisotropy 8 is within the D3D11 guaranteed 16.
        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_ANISOTROPIC,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MipLODBias: 0.0,
            MaxAnisotropy: 8,
            ComparisonFunc: D3D11_COMPARISON_ALWAYS,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: f32::MAX,
        };
        let mut sampler: Option<ID3D11SamplerState> = None;
        device
            .CreateSamplerState(&sampler_desc, Some(&mut sampler))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreateSamplerState", e))?;
        let sampler =
            sampler.ok_or_else(|| "CreateSamplerState returned no state".to_string())?;

        let mut rt_blend = D3D11_RENDER_TARGET_BLEND_DESC::default();
        rt_blend.BlendEnable = true.into();
        rt_blend.SrcBlend = D3D11_BLEND_ONE;
        rt_blend.DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
        rt_blend.BlendOp = D3D11_BLEND_OP_ADD;
        rt_blend.SrcBlendAlpha = D3D11_BLEND_ONE;
        rt_blend.DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
        rt_blend.BlendOpAlpha = D3D11_BLEND_OP_ADD;
        rt_blend.RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut blend_desc = D3D11_BLEND_DESC::default();
        blend_desc.AlphaToCoverageEnable = false.into();
        blend_desc.IndependentBlendEnable = false.into();
        blend_desc.RenderTarget[0] = rt_blend;
        let mut blend: Option<ID3D11BlendState> = None;
        device
            .CreateBlendState(&blend_desc, Some(&mut blend))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreateBlendState", e))?;
        let blend = blend.ok_or_else(|| "CreateBlendState returned no state".to_string())?;

        let mut replace_rt = D3D11_RENDER_TARGET_BLEND_DESC::default();
        replace_rt.BlendEnable = false.into();
        replace_rt.RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut replace_desc = D3D11_BLEND_DESC::default();
        replace_desc.RenderTarget[0] = replace_rt;
        let mut blend_replace: Option<ID3D11BlendState> = None;
        device
            .CreateBlendState(&replace_desc, Some(&mut blend_replace))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreateBlendState(replace)", e))?;
        let blend_replace = blend_replace
            .ok_or_else(|| "CreateBlendState(replace) returned no state".to_string())?;

        let bg_desc = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut bg_texture: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&bg_desc, None, Some(&mut bg_texture))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreateTexture2D(background)", e))?;
        let bg_texture =
            bg_texture.ok_or_else(|| "CreateTexture2D returned no background texture".to_string())?;
        let mut bg_srv: Option<ID3D11ShaderResourceView> = None;
        device
            .CreateShaderResourceView(&bg_texture, None, Some(&mut bg_srv))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreateShaderResourceView(background)", e))?;
        let bg_srv =
            bg_srv.ok_or_else(|| "CreateShaderResourceView returned no view".to_string())?;

        let (placeholder_texture, placeholder_srv) =
            create_overlay_texture(&device, 1, 1, &[128, 128, 128, 255], 4)?;

        let rasterizer_desc = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            FrontCounterClockwise: false.into(),
            DepthBias: 0,
            DepthBiasClamp: 0.0,
            SlopeScaledDepthBias: 0.0,
            DepthClipEnable: true.into(),
            ScissorEnable: true.into(),
            MultisampleEnable: false.into(),
            AntialiasedLineEnable: false.into(),
        };
        let mut rasterizer: Option<ID3D11RasterizerState> = None;
        device
            .CreateRasterizerState(&rasterizer_desc, Some(&mut rasterizer))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreateRasterizerState", e))?;
        let rasterizer =
            rasterizer.ok_or_else(|| "CreateRasterizerState returned no state".to_string())?;

        let vb_desc = D3D11_BUFFER_DESC {
            ByteWidth: (6 * std::mem::size_of::<Vertex>()) as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut vertex_buffer: Option<ID3D11Buffer> = None;
        device
            .CreateBuffer(&vb_desc, None, Some(&mut vertex_buffer))
            .map_err(|e| super::gpu_error::classify_gpu_error(Some(&device), "CreateBuffer(vertices)", e))?;
        let vertex_buffer =
            vertex_buffer.ok_or_else(|| "CreateBuffer returned no buffer".to_string())?;

        let presenter = LayeredPresenter::new()?;
        let upload_worker = UploadWorker::spawn(&device)?;

        let reported_budget = reported_local_video_memory_budget(&device);
        let (image_budget, overlay_budget) = clamp_cache_budgets(reported_budget);
        debug_assert!(image_budget <= IMAGE_CACHE_BUDGET_BYTES);
        debug_assert!(overlay_budget <= OVERLAY_CACHE_BUDGET_BYTES);

        // Primary GPU path: DirectComposition composition swapchain. If any
        // part fails (or is disabled by a test), fall back to the D3D11
        // offscreen + asynchronous layered presentation path.
        let mut dcomp = None;
        if !dcomp_disabled_for_tests() {
            // Failure here is non-fatal: GPU falls back to the layered offscreen path.
            if let Ok(state) = DcompState::create(&device, &context, hwnd, width, height) {
                dcomp = Some(state);
            }
        }
        let offscreen = if dcomp.is_none() && width > 0 && height > 0 {
            Some(create_offscreen(&device, width, height)?)
        } else {
            None
        };

        Ok(Self {
            hwnd,
            device,
            context,
            width,
            height,
            vs,
            ps,
            input_layout,
            sampler,
            blend,
            blend_replace,
            rasterizer,
            vertex_buffer,
            bg_texture,
            bg_srv,
            placeholder_srv,
            _placeholder_texture: placeholder_texture,
            offscreen,
            dcomp,
            presenter,
            tile_cache: ByteLruCache::new(image_budget),
            overlay_cache: ByteLruCache::new(overlay_budget),
            max_tile_dim: MAX_TILE_DIM,
            force_full: true,
            staging_rects: [None; STAGING_SLOT_COUNT],
            pending_order: VecDeque::new(),
            deferred_rect: None,
            upload_worker: Some(upload_worker),
            pending_uploads: HashSet::new(),
            rendered_with_placeholder: false,
            #[cfg(test)]
            last_render_used_placeholder: false,
            #[cfg(test)]
            fault_injection: 0,
        })
    }

    unsafe fn resize_inner(&mut self, width: u32, height: u32) -> Result<(), String> {
        if width == self.width && height == self.height {
            if width == 0 || height == 0 || self.dcomp.is_some() || self.offscreen.is_some() {
                return Ok(());
            }
        }
        if width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(format!("GPU surface dimensions out of range: {width}x{height}"));
        }
        let _ = checked_pixel_len(width, height)?;

        if let Some(dcomp) = &mut self.dcomp {
            dcomp.resize(&self.device, &self.context, width, height)?;
            self.width = width;
            self.height = height;
            return Ok(());
        }

        // Layered fallback path: discard pending readbacks and release old target.
        self.context
            .OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
        self.offscreen = None;
        self.presenter.reset();
        self.staging_rects = [None; STAGING_SLOT_COUNT];
        self.pending_order.clear();
        self.deferred_rect = None;
        self.force_full = true;

        if width == 0 || height == 0 {
            self.width = width;
            self.height = height;
            return Ok(());
        }

        let offscreen = create_offscreen(&self.device, width, height)?;
        self.offscreen = Some(offscreen);
        self.width = width;
        self.height = height;
        Ok(())
    }
}

/// Queries DXGI adapter local video-memory budget when the adapter exposes
/// `IDXGIAdapter3`; returns `None` on older adapters or any failure.
unsafe fn reported_local_video_memory_budget(device: &ID3D11Device) -> Option<u64> {
    let dxgi_device: IDXGIDevice = device.cast().ok()?;
    let adapter = dxgi_device.GetAdapter().ok()?;
    let adapter3: IDXGIAdapter3 = adapter.cast().ok()?;
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    adapter3
        .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
        .ok()?;
    (info.Budget > 0).then_some(info.Budget)
}
