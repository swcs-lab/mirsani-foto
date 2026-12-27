use super::gpu::MAX_PENDING_UPLOADS;
use super::gpu_error::classify_gpu_hr;
use super::gpu_resources::{copy_rect_to_staging, draw_quad, TileTexture, OverlayTexture, Vertex, STAGING_SLOT_COUNT};
use super::gpu_upload::UploadRequest;
use super::layered::PixelRect;
use super::tiles::{
    clipped_overlay_quad, image_key, mip_chain_bytes, overlay_bytes, overlay_key, plan_tiles,
    tile_quad, visible_tile_indices, TileKey, TilePlan,
};
use super::RenderOutcome;
use crate::model::{Frame, ImageBuffer, ImageDraw, OverlayLayer};
use std::ffi::c_void;
use std::sync::mpsc::TryRecvError;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_VIEWPORT,
    ID3D11DepthStencilView, ID3D11RenderTargetView, ID3D11ShaderResourceView,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

impl super::gpu::GpuRenderer {
    /// Layered fallback path: dirty-rect scissored composition into the
    /// persistent offscreen target, asynchronous staging readback, and
    /// `UpdateLayeredWindowIndirect` presentation.
    pub(super) unsafe fn render_layered_inner(
        &mut self,
        frame: &Frame<'_>,
    ) -> Result<RenderOutcome, String> {
        let width = self.width;
        let height = self.height;
        let full = self.force_full || frame.dirty.is_none();
        let compose_rect = if full {
            PixelRect::full(width, height)
        } else {
            let (x, y, w, h) = frame.dirty.expect("dirty checked above");
            PixelRect::from_dirty_clipped(width, height, (x, y, w, h))
        };
        if compose_rect.is_empty() {
            return self.poll_present_layered_inner();
        }

        let rtv = match &self.offscreen {
            Some(offscreen) => offscreen.rtv.clone(),
            None => return Err("GPU render target is not available".to_string()),
        };
        let context = self.context.clone();

        self.begin_pipeline(&context, &rtv, width, height, compose_rect);
        self.clear_background_region(&context, &rtv, width, height, frame.background, compose_rect)?;
        self.draw_scene(&context, frame, width, height, compose_rect)?;

        // Release pipeline references before copying the target for readback.
        context.PSSetShaderResources(0, Some(&[None]));
        context.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);

        let mut copy_rect = compose_rect;
        if let Some(deferred) = self.deferred_rect.take() {
            copy_rect = deferred.union(&copy_rect);
        }
        if full {
            self.force_full = false;
        }

        // Never block in render: poll pending readbacks first; if the staging
        // ring is still full, defer the offscreen region for a later poll.
        if self.free_slot_index().is_none() {
            let _ = self.poll_layered_slots_only()?;
        }
        if let Some(slot) = self.free_slot_index() {
            self.queue_copy_into_slot(slot, copy_rect)?;
            self.context.Flush();
        } else {
            self.deferred_rect = Some(match self.deferred_rect.take() {
                Some(existing) => existing.union(&copy_rect),
                None => copy_rect,
            });
        }

        let outcome = self.poll_present_layered_inner()?;
        if self.rendered_with_placeholder {
            // A placeholder tile was drawn: report Pending so the caller polls
            // uploads and renders again to show the published tile textures.
            Ok(RenderOutcome::Pending)
        } else {
            Ok(outcome)
        }
    }

    /// Primary GPU path: compose the whole frame directly into the DXGI
    /// composition swapchain backbuffer and Present through DirectComposition.
    /// Flip-model backbuffer contents are undefined after Present, so every
    /// frame is fully cleared/redrawn here regardless of `Frame::dirty`.
    pub(super) unsafe fn render_dcomp_inner(
        &mut self,
        frame: &Frame<'_>,
    ) -> Result<RenderOutcome, String> {
        let width = self.width;
        let height = self.height;
        let rtv = match self.dcomp.as_ref().and_then(|dcomp| dcomp.rtv()) {
            Some(rtv) => rtv,
            None => return Err("DirectComposition render target is not available".to_string()),
        };
        let context = self.context.clone();
        let full_rect = PixelRect::full(width, height);

        self.begin_pipeline(&context, &rtv, width, height, full_rect);
        self.clear_background_region(
            &context,
            &rtv,
            width,
            height,
            frame.background,
            full_rect,
        )?;
        self.draw_scene(&context, frame, width, height, full_rect)?;

        context.PSSetShaderResources(0, Some(&[None]));
        context.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);

        let dcomp = self
            .dcomp
            .as_ref()
            .ok_or_else(|| "DirectComposition state disappeared".to_string())?;
        dcomp.present(&self.device)?;

        self.drain_completed_uploads()?;
        Ok(
            if self.pending_uploads.is_empty() && !self.rendered_with_placeholder {
                RenderOutcome::Presented
            } else {
                RenderOutcome::Pending
            },
        )
    }

    unsafe fn begin_pipeline(
        &self,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        width: u32,
        height: u32,
        scissor: PixelRect,
    ) {
        let render_targets = [Some(rtv.clone())];
        context.OMSetRenderTargets(Some(&render_targets), None::<&ID3D11DepthStencilView>);
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: width as f32,
            Height: height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        context.RSSetViewports(Some(&[viewport]));
        context.RSSetScissorRects(Some(&[scissor.to_rect()]));
        context.RSSetState(&self.rasterizer);
        context.OMSetBlendState(&self.blend, None, u32::MAX);
        context.IASetInputLayout(&self.input_layout);
        context.VSSetShader(&self.vs, None);
        context.PSSetShader(&self.ps, None);
        context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        let samplers = [Some(self.sampler.clone())];
        context.PSSetSamplers(0, Some(&samplers));
        let vertex_buffers = [Some(self.vertex_buffer.clone())];
        let stride = std::mem::size_of::<Vertex>() as u32;
        let offset = 0u32;
        context.IASetVertexBuffers(
            0,
            1,
            Some(vertex_buffers.as_ptr()),
            Some(&stride),
            Some(&offset),
        );
    }

    /// Clears the straight-RGBA background premultiplied into BGRA. Full
    /// targets use ClearRenderTargetView; partial/dirty regions use a scissored
    /// full-viewport quad with replace blending because ClearRenderTargetView
    /// ignores the D3D11 scissor rectangle.
    unsafe fn clear_background_region(
        &self,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        width: u32,
        height: u32,
        background: [u8; 4],
        rect: PixelRect,
    ) -> Result<(), String> {
        let bg = background;
        let bg_a = bg[3] as u32;
        let premul = |c: u8| -> u8 { ((c as u32 * bg_a + 127) / 255) as u8 };
        let premul_bgra = [premul(bg[2]), premul(bg[1]), premul(bg[0]), bg[3]];
        if rect.is_full(width, height) {
            let clear = [
                premul_bgra[2] as f32 / 255.0,
                premul_bgra[1] as f32 / 255.0,
                premul_bgra[0] as f32 / 255.0,
                premul_bgra[3] as f32 / 255.0,
            ];
            context.ClearRenderTargetView(rtv, &clear);
        } else {
            context.UpdateSubresource(
                &self.bg_texture,
                0,
                None,
                premul_bgra.as_ptr() as *const c_void,
                4,
                4,
            );
            context.OMSetBlendState(&self.blend_replace, None, u32::MAX);
            let clear_srvs = [Some(self.bg_srv.clone())];
            context.PSSetShaderResources(0, Some(&clear_srvs));
            let w = width as f32;
            let h = height as f32;
            let clear_quad = [
                (0.0, 0.0, 0.0, 0.0),
                (w, 0.0, 0.0, 0.0),
                (w, h, 0.0, 0.0),
                (0.0, h, 0.0, 0.0),
            ];
            draw_quad(
                &self.device,
                context,
                &self.vertex_buffer,
                &clear_quad,
                1.0,
                width,
                height,
            )?;
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetBlendState(&self.blend, None, u32::MAX);
        }
        Ok(())
    }

    unsafe fn draw_scene(
        &mut self,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        frame: &Frame<'_>,
        width: u32,
        height: u32,
        clip: PixelRect,
    ) -> Result<(), String> {
        if let Some(previous) = &frame.previous {
            self.draw_image_d3d(context, previous, 1.0, width, height, clip)?;
        }
        if let Some(current) = &frame.image {
            let opacity = current.opacity.clamp(0.0, 1.0);
            self.draw_image_d3d(context, current, opacity, width, height, clip)?;
        }

        for overlay in frame.overlays {
            if overlay.width == 0 || overlay.height == 0 {
                continue;
            }
            let overlay_rect = PixelRect::from_dirty_clipped(
                width,
                height,
                (overlay.x, overlay.y, overlay.width, overlay.height),
            );
            if overlay_rect.intersect(&clip).is_empty() {
                continue;
            }
            let quad = match clipped_overlay_quad(overlay, width, height) {
                Some(quad) => quad,
                None => continue,
            };
            let srv = self.overlay_srv(overlay)?;
            let srvs = [Some(srv)];
            context.PSSetShaderResources(0, Some(&srvs));
            draw_quad(&self.device, context, &self.vertex_buffer, &quad, 1.0, width, height)?;
        }
        Ok(())
    }

    unsafe fn draw_image_d3d(
        &mut self,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        draw: &ImageDraw<'_>,
        opacity: f32,
        width: u32,
        height: u32,
        clip: PixelRect,
    ) -> Result<(), String> {
        let image = draw.image;
        let transform = draw.transform;
        if image.width == 0
            || image.height == 0
            || transform.scale == 0.0
            || opacity <= 0.0
            || clip.is_empty()
        {
            return Ok(());
        }

        let key = image_key(image);
        // Invalidate cached tiles and cancel pending requests for a recycled
        // allocation whose content fingerprint changed.
        self.tile_cache.remove_where(|existing| {
            existing.image_key.same_source_allocation(&key) && existing.image_key != key
        });
        self.pending_uploads.retain(|pending| {
            !(pending.image_key.same_source_allocation(&key) && pending.image_key != key)
        });

        let plans = plan_tiles(image.width, image.height, self.max_tile_dim);
        let visible = visible_tile_indices(
            &plans,
            width,
            height,
            image.width,
            image.height,
            &transform,
            clip,
        );
        for index in visible {
            let plan = plans[index];
            let tile_key = TileKey {
                image_key: key,
                tile_index: index as u32,
            };
            let srv = if let Some(cached) = self.tile_cache.get(&tile_key) {
                cached.srv.clone()
            } else {
                self.request_tile_upload(tile_key, plan, image)?;
                self.rendered_with_placeholder = true;
                self.placeholder_srv.clone()
            };
            let srvs = [Some(srv)];
            context.PSSetShaderResources(0, Some(&srvs));
            let quad = tile_quad(width, height, image.width, image.height, &transform, &plan);
            draw_quad(
                &self.device,
                context,
                &self.vertex_buffer,
                &quad,
                opacity,
                width,
                height,
            )?;
        }
        Ok(())
    }

    /// Queues an asynchronous tile+mip upload if it is not already pending and
    /// the pending queue has room; render draws a placeholder until it lands.
    fn request_tile_upload(
        &mut self,
        key: TileKey,
        plan: TilePlan,
        image: &ImageBuffer,
    ) -> Result<(), String> {
        if self.pending_uploads.contains(&key)
            || self.pending_uploads.len() >= MAX_PENDING_UPLOADS
        {
            return Ok(());
        }
        let row_pitch = image
            .width
            .checked_mul(4)
            .ok_or_else(|| format!("image row pitch overflow for width {}", image.width))?;
        let offset = (plan.pad_y as usize * image.width as usize + plan.pad_x as usize) * 4;
        let pad_row_bytes = plan.pad_w as usize * 4;
        let mut data = Vec::with_capacity(plan.pad_h as usize * pad_row_bytes);
        for row in 0..plan.pad_h as usize {
            let start = offset
                .checked_add(row * row_pitch as usize)
                .ok_or_else(|| "image tile offset overflow".to_string())?;
            let end = start + pad_row_bytes;
            if end > image.data.len() {
                return Err("image tile source out of bounds".to_string());
            }
            data.extend_from_slice(&image.data[start..end]);
        }
        let bytes = mip_chain_bytes(plan.pad_w, plan.pad_h);
        let worker = self
            .upload_worker
            .as_ref()
            .ok_or_else(|| "GPU tile upload worker is unavailable".to_string())?;
        worker.request(UploadRequest {
            key,
            width: plan.pad_w,
            height: plan.pad_h,
            data,
            bytes,
        })?;
        self.pending_uploads.insert(key);
        Ok(())
    }

    /// Drains finished asynchronous tile uploads, executes their deferred
    /// command lists on the immediate context, and publishes them to the cache.
    pub(super) unsafe fn drain_completed_uploads(&mut self) -> Result<(), String> {
        loop {
            let received = match self.upload_worker.as_ref() {
                Some(worker) => worker.try_recv(),
                None => break,
            };
            let result = match received {
                Ok(result) => result,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.upload_worker = None;
                    return Err("GPU tile upload worker stopped unexpectedly".to_string());
                }
            };
            let was_pending = self.pending_uploads.remove(&result.key);
            if result.error_hr != 0 {
                return Err(classify_gpu_hr(
                    Some(&self.device),
                    &result.error_context,
                    result.error_hr,
                    &result.error_message,
                ));
            }
            if !was_pending {
                continue;
            }
            if let (Some(cmd), Some(texture), Some(srv)) =
                (result.command_list, result.texture, result.srv)
            {
                self.context.ExecuteCommandList(&cmd, true);
                let _ = self.tile_cache.insert(
                    result.key,
                    TileTexture {
                        srv,
                        _texture: texture,
                    },
                    result.bytes,
                );
            }
        }
        Ok(())
    }

    /// Returns the cached SRV for `overlay`, uploading it only when its
    /// dimensions or full-content fingerprint change.
    unsafe fn overlay_srv(
        &mut self,
        overlay: &OverlayLayer,
    ) -> Result<ID3D11ShaderResourceView, String> {
        let key = overlay_key(overlay);
        if let Some(cached) = self.overlay_cache.get(&key) {
            return Ok(cached.srv.clone());
        }
        let row_pitch = overlay
            .width
            .checked_mul(4)
            .ok_or_else(|| format!("overlay row pitch overflow for width {}", overlay.width))?;
        let (texture, srv) = super::gpu_resources::create_overlay_texture(
            &self.device,
            overlay.width,
            overlay.height,
            &overlay.data,
            row_pitch,
        )?;
        let bytes = overlay_bytes(overlay.width, overlay.height);
        let _ = self.overlay_cache.insert(
            key,
            OverlayTexture {
                srv: srv.clone(),
                _texture: texture,
            },
            bytes,
        );
        Ok(srv)
    }

    fn free_slot_index(&self) -> Option<usize> {
        (0..STAGING_SLOT_COUNT).find(|&slot| self.staging_rects[slot].is_none())
    }

    unsafe fn queue_copy_into_slot(&mut self, slot: usize, rect: PixelRect) -> Result<(), String> {
        if slot >= STAGING_SLOT_COUNT || self.staging_rects[slot].is_some() {
            return Err(format!("staging slot {slot} is not free"));
        }
        let (staging, source) = match &self.offscreen {
            Some(offscreen) => (
                offscreen.staging_slots[slot].clone(),
                offscreen.texture.clone(),
            ),
            None => return Err("GPU offscreen target is not available".to_string()),
        };
        copy_rect_to_staging(&self.context, &staging, &source, rect);
        self.staging_rects[slot] = Some(rect);
        self.pending_order.push_back(slot);
        Ok(())
    }

    /// Keeps the expected outcome while draining layered staging slots, but
    /// reports Pending if any asynchronous tile uploads are still in flight.
    pub(super) unsafe fn poll_present_layered_inner(&mut self) -> Result<RenderOutcome, String> {
        self.drain_completed_uploads()?;
        let layered = self.poll_layered_slots_only()?;
        if !self.pending_uploads.is_empty() {
            Ok(RenderOutcome::Pending)
        } else {
            Ok(layered)
        }
    }

    /// Non-blocking drain of pending layered readbacks in FIFO order, without
    /// consulting the tile upload queue.
    unsafe fn poll_layered_slots_only(&mut self) -> Result<RenderOutcome, String> {
        loop {
            if self.deferred_rect.is_some() {
                if let Some(slot) = self.free_slot_index() {
                    let rect = self.deferred_rect.take().expect("checked above");
                    self.queue_copy_into_slot(slot, rect)?;
                    self.context.Flush();
                }
            }
            let Some(slot) = self.pending_order.front().copied() else {
                if self.deferred_rect.is_some() {
                    return Ok(RenderOutcome::Pending);
                }
                return Ok(RenderOutcome::Presented);
            };
            if !self.try_present_slot(slot)? {
                return Ok(RenderOutcome::Pending);
            }
        }
    }

    unsafe fn try_present_slot(&mut self, slot: usize) -> Result<bool, String> {
        let Some(rect) = self.staging_rects[slot] else {
            if self.pending_order.front().copied() == Some(slot) {
                self.pending_order.pop_front();
                return Ok(true);
            }
            return Ok(false);
        };
        if self.pending_order.front().copied() != Some(slot) {
            return Err("GPU pending staging queue is out of order".to_string());
        }

        let (staging, context) = match &self.offscreen {
            Some(offscreen) => (offscreen.staging_slots[slot].clone(), self.context.clone()),
            None => return Err("GPU offscreen target is not available".to_string()),
        };

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        match context.Map(&staging, 0, D3D11_MAP_READ, flags, Some(&mut mapped)) {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(false),
            Err(e) => {
                return Err(super::gpu_error::classify_gpu_error(
                    Some(&self.device),
                    &format!("Map(staging slot {slot})"),
                    e,
                ))
            }
        }

        let width = self.width;
        let height = self.height;
        let copy_result = match self.presenter.ensure_surface(width, height) {
            Ok(()) => self.presenter.write_mapped_rect(
                width,
                height,
                rect,
                mapped.pData as *const u8,
                mapped.RowPitch,
            ),
            Err(e) => Err(e),
        };
        context.Unmap(&staging, 0);
        copy_result?;

        self.pending_order.pop_front();
        self.staging_rects[slot] = None;
        let present_rect = if rect.is_full(width, height) {
            None
        } else {
            Some(rect)
        };
        self.presenter
            .present_rect(self.hwnd, width, height, present_rect)?;
        Ok(true)
    }

    #[cfg(test)]
    pub(crate) fn debug_presenter_snapshot(&self) -> Option<Vec<u8>> {
        self.presenter.debug_snapshot_bits(self.width, self.height)
    }

    /// Test-only full readback of the persistent offscreen target so tests can
    /// verify scissored dirty clears/draws leave pixels outside the dirty rect
    /// intact. All pending staging slots must be drained first.
    #[cfg(test)]
    pub(crate) unsafe fn debug_readback_offscreen(&mut self) -> Result<Vec<u8>, String> {
        let width = self.width;
        let height = self.height;
        let (texture, staging, context) = match &self.offscreen {
            Some(offscreen) => (
                offscreen.texture.clone(),
                offscreen.staging_slots[0].clone(),
                self.context.clone(),
            ),
            None => return Err("GPU offscreen target is not available".to_string()),
        };
        context.CopyResource(&staging, &texture);
        context.Flush();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| format!("Map(offscreen debug readback) failed: {e}"))?;
        let row_bytes = width as usize * 4;
        let pitch_ok = !mapped.pData.is_null() && mapped.RowPitch as usize >= row_bytes;
        let mut out = vec![0u8; row_bytes * height as usize];
        if pitch_ok {
            for y in 0..height as usize {
                let src = (mapped.pData as *const u8).add(y * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(
                    src,
                    out[y * row_bytes..(y + 1) * row_bytes].as_mut_ptr(),
                    row_bytes,
                );
            }
        }
        context.Unmap(&staging, 0);
        if !pitch_ok {
            return Err("invalid offscreen debug mapping".to_string());
        }
        Ok(out)
    }
}
