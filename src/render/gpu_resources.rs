use super::gpu_error::classify_gpu_error;
use super::layered::PixelRect;
use std::ffi::c_void;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, ID3D11Buffer, ID3D11Device,
    ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};

/// Number of staging readback slots in the GPU async-present ring.
pub(super) const STAGING_SLOT_COUNT: usize = 3;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Vertex {
    pub(super) pos: [f32; 2],
    pub(super) uv: [f32; 2],
    pub(super) opacity: f32,
}

pub(super) struct Offscreen {
    pub(super) texture: ID3D11Texture2D,
    pub(super) rtv: ID3D11RenderTargetView,
    pub(super) staging_slots: Vec<ID3D11Texture2D>,
}

pub(super) struct TileTexture {
    pub(super) srv: ID3D11ShaderResourceView,
    pub(super) _texture: ID3D11Texture2D,
}

pub(super) struct OverlayTexture {
    pub(super) srv: ID3D11ShaderResourceView,
    pub(super) _texture: ID3D11Texture2D,
}

/// Creates the persistent client-sized offscreen render target (bound as both
/// render target and shader resource) plus the staging texture ring.
pub(super) unsafe fn create_offscreen(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<Offscreen, String> {
    let render_desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    device
        .CreateTexture2D(&render_desc, None, Some(&mut texture))
        .map_err(|e| {
            classify_gpu_error(
                Some(device),
                &format!("CreateTexture2D(offscreen {width}x{height})"),
                e,
            )
        })?;
    let texture =
        texture.ok_or_else(|| "CreateTexture2D returned no offscreen texture".to_string())?;

    let mut rtv: Option<ID3D11RenderTargetView> = None;
    device
        .CreateRenderTargetView(&texture, None, Some(&mut rtv))
        .map_err(|e| classify_gpu_error(Some(device), "CreateRenderTargetView(offscreen)", e))?;
    let rtv = rtv.ok_or_else(|| "CreateRenderTargetView returned no view".to_string())?;

    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut staging_slots = Vec::with_capacity(STAGING_SLOT_COUNT);
    for slot in 0..STAGING_SLOT_COUNT {
        let mut staging: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&staging_desc, None, Some(&mut staging))
            .map_err(|e| {
                classify_gpu_error(
                    Some(device),
                    &format!("CreateTexture2D(staging slot {slot} {width}x{height})"),
                    e,
                )
            })?;
        staging_slots.push(
            staging.ok_or_else(|| "CreateTexture2D returned no staging texture".to_string())?,
        );
    }

    Ok(Offscreen {
        texture,
        rtv,
        staging_slots,
    })
}

fn validate_upload(
    width: u32,
    height: u32,
    data: &[u8],
    row_pitch: u32,
) -> Result<u32, String> {
    if width == 0 || height == 0 {
        return Err(format!("cannot upload zero-sized texture ({width}x{height})"));
    }
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| format!("texture row size overflow for width {width}"))?;
    if row_pitch < row_bytes {
        return Err(format!(
            "texture row pitch {row_pitch} is smaller than row size {row_bytes}"
        ));
    }
    let required = (height as usize - 1)
        .checked_mul(row_pitch as usize)
        .and_then(|v| v.checked_add(row_bytes as usize))
        .ok_or_else(|| "texture upload size overflow".to_string())?;
    if data.len() < required {
        return Err(format!(
            "texture upload source too small: need {required} bytes, have {}",
            data.len()
        ));
    }
    row_pitch
        .checked_mul(height)
        .ok_or_else(|| "texture slice pitch overflow".to_string())
}

/// Creates a single-mip overlay texture from packed or pitched BGRA8 data.
pub(super) unsafe fn create_overlay_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    data: &[u8],
    row_pitch: u32,
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView), String> {
    let slice_pitch = validate_upload(width, height, data, row_pitch)?;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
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
    let initial = D3D11_SUBRESOURCE_DATA {
        pSysMem: data.as_ptr() as *const c_void,
        SysMemPitch: row_pitch,
        SysMemSlicePitch: slice_pitch,
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    device
        .CreateTexture2D(&desc, Some(&initial), Some(&mut texture))
        .map_err(|e| {
            classify_gpu_error(Some(device), &format!("CreateTexture2D(overlay {width}x{height})"), e)
        })?;
    let texture =
        texture.ok_or_else(|| "CreateTexture2D returned no overlay texture".to_string())?;

    let mut srv: Option<ID3D11ShaderResourceView> = None;
    device
        .CreateShaderResourceView(&texture, None, Some(&mut srv))
        .map_err(|e| classify_gpu_error(Some(device), "CreateShaderResourceView(overlay)", e))?;
    let srv =
        srv.ok_or_else(|| "CreateShaderResourceView returned no view".to_string())?;
    Ok((texture, srv))
}

/// Copies the client-space `rect` from the offscreen target into the top-left
/// corner of `staging` (row 0/column 0), so mapping only needs `rect.w * 4`
/// bytes per row and `rect.h` rows.
pub(super) unsafe fn copy_rect_to_staging(
    context: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    source: &ID3D11Texture2D,
    rect: PixelRect,
) {
    if rect.is_empty() {
        return;
    }
    let source_box = D3D11_BOX {
        left: rect.x,
        top: rect.y,
        front: 0,
        right: rect.right(),
        bottom: rect.bottom(),
        back: 1,
    };
    context.CopySubresourceRegion(
        staging,
        0,
        0,
        0,
        0,
        source,
        0,
        Some(&source_box),
    );
}

pub(super) unsafe fn draw_quad(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    vertex_buffer: &ID3D11Buffer,
    corners: &[(f32, f32, f32, f32); 4],
    opacity: f32,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let order = [0usize, 1, 2, 0, 2, 3];
    let inv_w = 2.0 / width as f32;
    let inv_h = 2.0 / height as f32;
    let mut vertices = [Vertex {
        pos: [0.0; 2],
        uv: [0.0; 2],
        opacity,
    }; 6];

    for (slot, &index) in order.iter().enumerate() {
        let (x, y, u, v) = corners[index];
        let ndc_x = x * inv_w - 1.0;
        let ndc_y = 1.0 - y * inv_h;
        if !ndc_x.is_finite() || !ndc_y.is_finite() || !u.is_finite() || !v.is_finite() {
            return Err("quad has non-finite vertex coordinates".to_string());
        }
        vertices[slot] = Vertex {
            pos: [ndc_x, ndc_y],
            uv: [u, v],
            opacity,
        };
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    context
        .Map(
            vertex_buffer,
            0,
            D3D11_MAP_WRITE_DISCARD,
            0,
            Some(&mut mapped),
        )
        .map_err(|e| classify_gpu_error(Some(device), "Map(vertex buffer)", e))?;
    if mapped.pData.is_null() {
        context.Unmap(vertex_buffer, 0);
        return Err("vertex buffer mapping returned a null pointer".to_string());
    }
    std::ptr::copy_nonoverlapping(
        vertices.as_ptr() as *const u8,
        mapped.pData as *mut u8,
        std::mem::size_of::<[Vertex; 6]>(),
    );
    context.Unmap(vertex_buffer, 0);
    context.Draw(6, 0);
    Ok(())
}
