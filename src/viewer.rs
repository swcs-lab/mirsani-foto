use crate::model::{ImageBuffer, OverlayLayer, ViewTransform};
use std::path::{Path, PathBuf};

/// Smallest effective scale ever returned while a viewport/image is present.
const MIN_SCALE: f32 = 1e-6;
/// Zoom limits, relative to the current fit scale.
const MIN_ZOOM_RELATIVE: f32 = 0.05;
const MAX_ZOOM_RELATIVE: f32 = 64.0;
const ZOOM_IN_STEP: f32 = 1.25;
const ZOOM_OUT_STEP: f32 = 0.8;

/// Default duration of eased zoom/pan animations in milliseconds (~200-240 ms
/// responsive feel).
pub const ZOOM_ANIMATION_DEFAULT_MS: f32 = 220.0;

/// Caller-driven eased zoom/pan animation. All pan values are stored in
/// transform space (viewport-center-relative, including the safe-area offset).
#[derive(Clone, Debug)]
struct ZoomAnimation {
    start_scale: f32,
    target_scale: f32,
    start_pan: [f32; 2],
    target_pan: [f32; 2],
    elapsed_ms: f32,
    duration_ms: f32,
    /// When true the animation finishes in fit mode with user pan `[0, 0]`.
    target_fit: bool,
    /// Client-space anchor for anchored zooms; `None` interpolates pan linearly
    /// with the eased progress instead.
    anchor: Option<[f32; 2]>,
}

#[derive(Clone, Debug)]
pub struct ViewerState {
    files: Vec<PathBuf>,
    index: usize,
    /// Viewport size in pixels; always at least 1x1.
    viewport: (u32, u32),
    /// Optional image fit area in client coordinates `(x, y, width, height)`.
    /// `None` means the whole viewport is used.
    safe_area: Option<(f32, f32, f32, f32)>,
    image_size: Option<(u32, u32)>,
    /// When true the view always derives its scale from the fit calculation.
    fit: bool,
    /// Stored effective scale used when `fit` is false (always kept within
    /// `[fit_scale * 0.05, fit_scale * 64.0]`).
    zoom: f32,
    pan: [f32; 2],
    rotation: u8,
    slideshow: bool,
    zoom_animation: Option<ZoomAnimation>,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewerState {
    pub fn new() -> Self {
        Self {
            files: Vec::new(),
            index: 0,
            viewport: (1, 1),
            safe_area: None,
            image_size: None,
            fit: true,
            zoom: 1.0,
            pan: [0.0, 0.0],
            rotation: 0,
            slideshow: false,
            zoom_animation: None,
        }
    }

    /// Replace the file list, clamp `index`, and reset the per-image view
    /// state. Loading a new list always stops any active slideshow.
    pub fn load_files(&mut self, files: Vec<PathBuf>, index: usize) {
        self.files = files;
        if self.files.is_empty() {
            self.index = 0;
        } else {
            self.index = index.min(self.files.len() - 1);
        }
        self.reset_view_state();
        self.slideshow = false;
    }

    pub fn current_path(&self) -> Option<&Path> {
        self.files.get(self.index).map(|p| p.as_path())
    }

    pub fn current_index(&self) -> usize {
        self.index
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Move to the next file (wrapping) and reset the per-image view state.
    /// The slideshow flag is intentionally left untouched so playback can
    /// advance continuously.
    pub fn next(&mut self) -> Option<PathBuf> {
        self.step(1)
    }

    /// Move to the previous file (wrapping) and reset the per-image view
    /// state. The slideshow flag is intentionally left untouched.
    pub fn prev(&mut self) -> Option<PathBuf> {
        self.step(-1)
    }

    fn step(&mut self, delta: isize) -> Option<PathBuf> {
        if self.files.is_empty() {
            self.index = 0;
            self.zoom_animation = None;
            return None;
        }
        let len = self.files.len() as isize;
        self.index = (self.index as isize + delta).rem_euclid(len) as usize;
        self.reset_view_state();
        self.current_path().map(|p| p.to_path_buf())
    }

    /// Record the decoded source image size (clamped to at least 1x1) and
    /// reset rotation, pan, fit, and zoom.
    pub fn set_image_size(&mut self, w: u32, h: u32) {
        self.zoom_animation = None;
        self.image_size = Some((w.max(1), h.max(1)));
        self.rotation = 0;
        self.pan = [0.0, 0.0];
        self.fit = true;
        self.zoom = 1.0;
    }

    /// Forget the loaded image and reset the view state.
    pub fn clear_image(&mut self) {
        self.zoom_animation = None;
        self.image_size = None;
        self.rotation = 0;
        self.pan = [0.0, 0.0];
        self.fit = true;
        self.zoom = 1.0;
    }

    fn reset_view_state(&mut self) {
        self.zoom_animation = None;
        self.image_size = None;
        self.rotation = 0;
        self.pan = [0.0, 0.0];
        self.fit = true;
        self.zoom = 1.0;
    }

    /// Update the viewport size (clamped to at least 1x1). While `fit` is
    /// active the effective scale immediately follows the new viewport (or
    /// the explicitly set safe area).
    pub fn set_viewport(&mut self, w: u32, h: u32) {
        self.cancel_zoom_animation();
        self.viewport = (w.max(1), h.max(1));
    }

    /// Reserve a client-space rectangle for the fitted image. The image center
    /// is placed at the safe area's center (plus user pan) and the fit scale is
    /// `min(safe_w / image_w, safe_h / image_h)`.
    ///
    /// Non-finite inputs are sanitized to `0.0`; negative sizes are clamped to
    /// zero. A safe area with zero width or height falls back to the full
    /// viewport.
    pub fn set_safe_area(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.cancel_zoom_animation();
        let x = if x.is_finite() { x } else { 0.0 };
        let y = if y.is_finite() { y } else { 0.0 };
        let w = if w.is_finite() { w.max(0.0) } else { 0.0 };
        let h = if h.is_finite() { h.max(0.0) } else { 0.0 };
        self.safe_area = Some((x, y, w, h));
    }

    /// Return to full-viewport fitting (used when no safe area is desired).
    pub fn clear_safe_area(&mut self) {
        self.cancel_zoom_animation();
        self.safe_area = None;
    }

    pub fn image_size(&self) -> Option<(u32, u32)> {
        self.image_size
    }

    pub fn zoom_in(&mut self) {
        self.zoom_by(ZOOM_IN_STEP);
    }

    pub fn zoom_out(&mut self) {
        self.zoom_by(ZOOM_OUT_STEP);
    }

    /// Return to fit-the-viewport mode with no pan offset.
    pub fn reset_fit(&mut self) {
        self.cancel_zoom_animation();
        self.fit = true;
        self.pan = [0.0, 0.0];
    }

    /// Leave fit mode and multiply the current effective scale by `factor`.
    /// Non-finite or non-positive factors are ignored. The resulting scale is
    /// clamped to `[fit_scale * 0.05, fit_scale * 64.0]`; pan is preserved.
    pub fn zoom_by(&mut self, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        self.cancel_zoom_animation();
        let base = self.effective_scale();
        let target = base * factor;
        self.zoom = self.clamp_zoom(target);
        self.fit = false;
    }

    /// Offset the image center by `(dx, dy)` screen pixels.
    ///
    /// While an image is loaded the pan is clamped so that at least roughly
    /// one pixel of the (rotated, scaled) image remains overlapping the
    /// viewport. Without a loaded image the pan simply accumulates.
    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        self.cancel_zoom_animation();
        let next = [self.pan[0] + dx, self.pan[1] + dy];
        self.pan = self.clamp_pan(next);
    }

    /// Rotate clockwise by one quarter turn. Pan and scale are preserved.
    pub fn rotate_cw(&mut self) {
        self.rotation = (self.rotation + 1) % 4;
    }

    /// Rotate counter-clockwise by one quarter turn. Pan and scale are
    /// preserved.
    pub fn rotate_ccw(&mut self) {
        self.rotation = (self.rotation + 3) % 4;
    }

    /// Show the image at actual size: one screen pixel per source pixel
    /// (`scale = 1.0`), leaving fit mode and centering the image.
    pub fn set_actual_size(&mut self) {
        self.cancel_zoom_animation();
        self.fit = false;
        self.zoom = 1.0;
        self.pan = [0.0, 0.0];
    }

    /// Animate zoom by `factor` (> 0). `Some(anchor)` keeps the client-space
    /// image point under `anchor` fixed; `None` zooms about the current image
    /// center (user pan is left unchanged for in/out zooms). While an animation
    /// is already running, new zoom factors accumulate multiplicatively on the
    /// existing animation target, and the new animation starts from the current
    /// interpolated view. Invalid factors are ignored.
    pub fn zoom_by_animated(&mut self, factor: f32, anchor: Option<[f32; 2]>) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let anchor = anchor.filter(|a| a[0].is_finite() && a[1].is_finite());
        let (start_scale, _start_user, start_tp) = self.current_animation_state();
        let (base_scale, base_tp) = match &self.zoom_animation {
            Some(anim) => (anim.target_scale, anim.target_pan),
            None => (start_scale, start_tp),
        };
        let target_scale = self.clamp_zoom(base_scale * factor);
        let vc = self.viewport_center();
        let target_tp_raw = match anchor {
            Some(a) => {
                anchored_target_pan(base_scale, base_tp, target_scale, a, vc)
            }
            None => base_tp,
        };
        let target_tp = self.clamp_transform_pan_at_scale(target_tp_raw, target_scale);
        self.begin_zoom_animation(
            start_scale,
            start_tp,
            target_scale,
            target_tp,
            false,
            anchor,
        );
    }

    /// Animate a 1.25x zoom about `anchor` or the current image center.
    pub fn zoom_in_animated(&mut self, anchor: Option<[f32; 2]>) {
        self.zoom_by_animated(ZOOM_IN_STEP, anchor);
    }

    /// Animate a 0.8x zoom about `anchor` or the current image center.
    pub fn zoom_out_animated(&mut self, anchor: Option<[f32; 2]>) {
        self.zoom_by_animated(ZOOM_OUT_STEP, anchor);
    }

    /// Animate to 100% actual size (`fit = false`, scale `1.0`). With
    /// `anchor = None` the end state is centered with user pan `[0, 0]`
    /// (identical to `set_actual_size`). With `Some(anchor)` the target user pan
    /// is computed at the target scale so the image point under `anchor` stays
    /// fixed through the animation.
    pub fn set_actual_size_animated(&mut self, anchor: Option<[f32; 2]>) {
        let anchor = anchor.filter(|a| a[0].is_finite() && a[1].is_finite());
        let (start_scale, _start_user, start_tp) = self.current_animation_state();
        let target_scale = self.clamp_zoom(1.0);
        let offset = self.center_offset();
        let vc = self.viewport_center();
        let target_tp_raw = match anchor {
            Some(a) => anchored_target_pan(start_scale, start_tp, target_scale, a, vc),
            None => offset,
        };
        let target_tp = self.clamp_transform_pan_at_scale(target_tp_raw, target_scale);
        self.begin_zoom_animation(
            start_scale,
            start_tp,
            target_scale,
            target_tp,
            false,
            anchor,
        );
    }

    /// Animate back to fit-the-viewport mode. On completion this sets
    /// `fit = true`, user pan `[0, 0]` and the exact fit scale.
    pub fn reset_fit_animated(&mut self) {
        let (start_scale, _start_user, start_tp) = self.current_animation_state();
        let target_scale = self.fit_scale();
        let target_tp = self.center_offset();
        self.begin_zoom_animation(
            start_scale,
            start_tp,
            target_scale,
            target_tp,
            true,
            None,
        );
    }

    /// Advance the active zoom animation by `dt_ms` milliseconds. Returns
    /// `true` while the animation is still active and `false` once completed,
    /// cancelled, idle, or when `dt_ms` is invalid (NaN/negative/infinite).
    pub fn advance_zoom_animation(&mut self, dt_ms: f32) -> bool {
        let Some(mut anim) = self.zoom_animation.take() else {
            return false;
        };
        if !dt_ms.is_finite() || dt_ms < 0.0 {
            self.zoom_animation = Some(anim);
            return true;
        }
        anim.elapsed_ms += dt_ms;
        if anim.elapsed_ms >= anim.duration_ms {
            self.apply_zoom_animation_target(&anim);
            return false;
        }
        let (sample_scale, sample_tp) = self.sample_zoom_animation(&anim);
        let scale = self.clamp_zoom(sample_scale);
        let user = self.user_pan_from_transform(sample_tp);
        let user = self.clamp_user_pan_for_scale(user, scale);
        self.fit = false;
        self.zoom = scale;
        self.pan = user;
        self.zoom_animation = Some(anim);
        true
    }

    pub fn is_zoom_animating(&self) -> bool {
        self.zoom_animation.is_some()
    }

    /// Stop animating while keeping the current interpolated view. If no
    /// animation is active this is a no-op.
    pub fn cancel_zoom_animation(&mut self) {
        let Some(anim) = self.zoom_animation.take() else {
            return;
        };
        if anim.elapsed_ms >= anim.duration_ms {
            self.apply_zoom_animation_target(&anim);
            return;
        }
        let (sample_scale, sample_tp) = self.sample_zoom_animation(&anim);
        let scale = self.clamp_zoom(sample_scale);
        let user = self.user_pan_from_transform(sample_tp);
        let user = self.clamp_user_pan_for_scale(user, scale);
        self.fit = false;
        self.zoom = scale;
        self.pan = user;
    }

    fn begin_zoom_animation(
        &mut self,
        start_scale: f32,
        start_tp: [f32; 2],
        target_scale: f32,
        target_tp: [f32; 2],
        target_fit: bool,
        anchor: Option<[f32; 2]>,
    ) {
        let start_scale = self.clamp_zoom(start_scale);
        let target_scale = self.clamp_zoom(target_scale);
        let user = self.user_pan_from_transform(start_tp);
        let user = self.clamp_user_pan_for_scale(user, start_scale);
        let stored_start_tp = self.transform_pan_from_user(user);
        self.fit = false;
        self.zoom = start_scale;
        self.pan = user;
        self.zoom_animation = Some(ZoomAnimation {
            start_scale,
            target_scale,
            start_pan: stored_start_tp,
            target_pan: target_tp,
            elapsed_ms: 0.0,
            duration_ms: ZOOM_ANIMATION_DEFAULT_MS,
            target_fit,
            anchor,
        });
    }

    fn apply_zoom_animation_target(&mut self, anim: &ZoomAnimation) {
        if anim.target_fit {
            self.fit = true;
            self.pan = [0.0, 0.0];
            self.zoom = self.fit_scale();
        } else {
            self.fit = false;
            let scale = self.clamp_zoom(anim.target_scale);
            let user = self.user_pan_from_transform(anim.target_pan);
            self.pan = self.clamp_user_pan_for_scale(user, scale);
            self.zoom = scale;
        }
    }

    /// View state at the animation's current elapsed time, clamped at the
    /// sampled scale. Returns `(scale, user_pan, transform_pan)`.
    fn current_animation_state(&self) -> (f32, [f32; 2], [f32; 2]) {
        if let Some(anim) = &self.zoom_animation {
            let (sample_scale, sample_tp) = self.sample_zoom_animation(anim);
            let scale = self.clamp_zoom(sample_scale);
            let user = self.user_pan_from_transform(sample_tp);
            let user = self.clamp_user_pan_for_scale(user, scale);
            let tp = self.transform_pan_from_user(user);
            (scale, user, tp)
        } else {
            let scale = self.effective_scale();
            let user = self.pan;
            let tp = self.transform_pan_from_user(user);
            (scale, user, tp)
        }
    }

    /// Eased intermediate sample `(scale, transform_pan)` for an animation.
    fn sample_zoom_animation(&self, anim: &ZoomAnimation) -> (f32, [f32; 2]) {
        let t = if anim.duration_ms > 0.0 {
            (anim.elapsed_ms / anim.duration_ms).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if t <= 0.0 {
            return (anim.start_scale, anim.start_pan);
        }
        if t >= 1.0 {
            return (anim.target_scale, anim.target_pan);
        }
        let e = ease_out_cubic(t);
        let ratio_total = (anim.target_scale / anim.start_scale).max(MIN_SCALE);
        let ratio = ratio_total.powf(e);
        let scale = anim.start_scale * ratio;
        let pan = match anim.anchor {
            Some(anchor) => {
                let vc = self.viewport_center();
                let b = [anchor[0] - vc[0], anchor[1] - vc[1]];
                let pan_anch = [
                    anim.start_pan[0] * ratio + b[0] * (1.0 - ratio),
                    anim.start_pan[1] * ratio + b[1] * (1.0 - ratio),
                ];
                let pan_end_anch = [
                    anim.start_pan[0] * ratio_total + b[0] * (1.0 - ratio_total),
                    anim.start_pan[1] * ratio_total + b[1] * (1.0 - ratio_total),
                ];
                // Usually zero for a consistent anchored target; it smoothly
                // absorbs target-pan differences after rapid redirects.
                let residual = [
                    anim.target_pan[0] - pan_end_anch[0],
                    anim.target_pan[1] - pan_end_anch[1],
                ];
                [
                    pan_anch[0] + residual[0] * e,
                    pan_anch[1] + residual[1] * e,
                ]
            }
            None => [
                anim.start_pan[0] + (anim.target_pan[0] - anim.start_pan[0]) * e,
                anim.start_pan[1] + (anim.target_pan[1] - anim.start_pan[1]) * e,
            ],
        };
        (scale, pan)
    }

    pub fn is_fit(&self) -> bool {
        self.fit
    }

    /// Scale in screen pixels per source image pixel.
    pub fn effective_scale(&self) -> f32 {
        if self.fit {
            self.fit_scale()
        } else {
            self.clamp_zoom(self.zoom)
        }
    }

    /// Render transform for the current image.
    ///
    /// The image center maps to the safe-area center (or viewport center when
    /// no safe area is set) plus the user pan offset.
    pub fn transform(&self) -> ViewTransform {
        let offset = self.center_offset();
        ViewTransform {
            scale: self.effective_scale(),
            pan: [self.pan[0] + offset[0], self.pan[1] + offset[1]],
            rotation: self.rotation,
        }
    }

    pub fn toggle_slideshow(&mut self) {
        self.slideshow = !self.slideshow;
    }

    pub fn slideshow_playing(&self) -> bool {
        self.slideshow
    }

    pub fn stop_slideshow(&mut self) {
        self.slideshow = false;
    }

    /// Fit scale: `min(area_w / image_w, area_h / image_h)`, where the fit
    /// area is the safe area if one with positive size is set, otherwise the
    /// full viewport. Falls back to `1.0` when no image is loaded.
    fn fit_scale(&self) -> f32 {
        match self.image_size {
            Some((iw, ih)) => {
                let (_, _, sw, sh) = self.effective_safe_area();
                let iw = iw.max(1) as f32;
                let ih = ih.max(1) as f32;
                (sw / iw).min(sh / ih).max(MIN_SCALE)
            }
            None => 1.0,
        }
    }

    /// Effective fit area in client coordinates. Explicit safe areas with a
    /// positive width and height win; otherwise the full viewport is used.
    fn effective_safe_area(&self) -> (f32, f32, f32, f32) {
        match self.safe_area {
            Some((x, y, w, h)) if w > 0.0 && h > 0.0 => (x, y, w, h),
            _ => (0.0, 0.0, self.viewport.0.max(1) as f32, self.viewport.1.max(1) as f32),
        }
    }

    /// Offset from the viewport center to the safe-area center.
    fn center_offset(&self) -> [f32; 2] {
        let (sx, sy, sw, sh) = self.effective_safe_area();
        let vw = self.viewport.0.max(1) as f32;
        let vh = self.viewport.1.max(1) as f32;
        [
            sx + sw * 0.5 - vw * 0.5,
            sy + sh * 0.5 - vh * 0.5,
        ]
    }

    fn viewport_center(&self) -> [f32; 2] {
        [
            self.viewport.0.max(1) as f32 * 0.5,
            self.viewport.1.max(1) as f32 * 0.5,
        ]
    }

    fn transform_pan_from_user(&self, user_pan: [f32; 2]) -> [f32; 2] {
        let offset = self.center_offset();
        [user_pan[0] + offset[0], user_pan[1] + offset[1]]
    }

    fn user_pan_from_transform(&self, transform_pan: [f32; 2]) -> [f32; 2] {
        let offset = self.center_offset();
        [transform_pan[0] - offset[0], transform_pan[1] - offset[1]]
    }

    fn clamp_transform_pan_at_scale(&self, transform_pan: [f32; 2], scale: f32) -> [f32; 2] {
        let user = self.user_pan_from_transform(transform_pan);
        let clamped = self.clamp_user_pan_for_scale(user, scale);
        self.transform_pan_from_user(clamped)
    }

    fn clamp_zoom(&self, zoom: f32) -> f32 {
        let fit = self.fit_scale();
        // Zoom bounds are relative to the fit scale, but the 1:1 actual-size
        // scale (1.0) is always reachable even for very small/large images.
        let min = (fit * MIN_ZOOM_RELATIVE).min(1.0).max(MIN_SCALE);
        let max = (fit * MAX_ZOOM_RELATIVE).max(1.0).max(min);
        if zoom.is_nan() {
            fit
        } else {
            // `clamp` maps +inf to `max` and -inf to `min`.
            zoom.clamp(min, max)
        }
    }

    fn clamp_pan(&self, pan: [f32; 2]) -> [f32; 2] {
        let scale = self.effective_scale();
        self.clamp_user_pan_for_scale(pan, scale)
    }

    fn clamp_user_pan_for_scale(&self, pan: [f32; 2], scale: f32) -> [f32; 2] {
        let Some((iw, ih)) = self.image_size else {
            return [
                if pan[0].is_finite() { pan[0] } else { 0.0 },
                if pan[1].is_finite() { pan[1] } else { 0.0 },
            ];
        };
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            self.effective_scale()
        };
        // Displayed size of the rotated image in screen pixels.
        let (dw, dh) = if self.rotation % 2 == 0 {
            (iw as f32 * scale, ih as f32 * scale)
        } else {
            (ih as f32 * scale, iw as f32 * scale)
        };
        // Keep the image rectangle overlapping the viewport by ~1 pixel.
        // The image center sits at `safe_center + pan`, i.e. a displacement
        // of `center_offset + pan` from the viewport center.
        let offset = self.center_offset();
        let max_x = ((self.viewport.0 as f32 + dw) * 0.5 - 1.0).max(0.0);
        let max_y = ((self.viewport.1 as f32 + dh) * 0.5 - 1.0).max(0.0);
        let lo_x = (-max_x - offset[0]).min(0.0);
        let hi_x = (max_x - offset[0]).max(0.0);
        let lo_y = (-max_y - offset[1]).min(0.0);
        let hi_y = (max_y - offset[1]).max(0.0);
        [
            pan[0].clamp(lo_x, hi_x),
            pan[1].clamp(lo_y, hi_y),
        ]
    }
}

/// Ease-out cubic: `1 - (1 - t)^3` on `t in [0, 1]`.
fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv
}

/// Transform-space pan that keeps the image point under `anchor` fixed when
/// scaling from `base_scale` to `target_scale`:
/// `base_pan * ratio + (anchor - viewport_center) * (1 - ratio)`,
/// where `ratio = target_scale / base_scale`.
fn anchored_target_pan(
    base_scale: f32,
    base_pan: [f32; 2],
    target_scale: f32,
    anchor: [f32; 2],
    viewport_center: [f32; 2],
) -> [f32; 2] {
    let ratio = if base_scale.is_finite() && base_scale > 0.0 {
        target_scale / base_scale
    } else {
        1.0
    };
    let dx = anchor[0] - viewport_center[0];
    let dy = anchor[1] - viewport_center[1];
    [
        base_pan[0] * ratio + dx * (1.0 - ratio),
        base_pan[1] * ratio + dy * (1.0 - ratio),
    ]
}

pub fn _placeholder(_image: &ImageBuffer, _layer: &OverlayLayer) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn loaded(names: &[&str], index: usize) -> ViewerState {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.load_files(paths(names), index);
        v
    }

    fn fit_viewer(iw: u32, ih: u32) -> ViewerState {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(iw, ih);
        v
    }

    fn start_mid_animation() -> ViewerState {
        let mut v = fit_viewer(400, 300);
        v.zoom_in_animated(None);
        assert!(v.advance_zoom_animation(110.0));
        assert!(v.is_zoom_animating());
        v
    }

    /// Image-space point (source pixels relative to the image center, assuming
    /// rotation 0) currently visible under client-space `anchor`.
    fn image_point_under_anchor(v: &ViewerState, anchor: [f32; 2]) -> [f32; 2] {
        let t = v.transform();
        assert_eq!(t.rotation, 0, "test helper assumes an unrotated image");
        let vc = v.viewport_center();
        [
            (anchor[0] - vc[0] - t.pan[0]) / t.scale,
            (anchor[1] - vc[1] - t.pan[1]) / t.scale,
        ]
    }

    fn approx2(a: [f32; 2], b: [f32; 2], eps: f32) -> bool {
        (a[0] - b[0]).abs() <= eps && (a[1] - b[1]).abs() <= eps
    }

    #[test]
    fn fit_scale_handles_wide_tall_and_viewport_changes() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);

        // Wide image: width is the limiting dimension.
        v.set_image_size(1600, 800);
        assert!(v.is_fit());
        assert!((v.effective_scale() - 0.5).abs() < 1e-6);

        // Tall image: height is the limiting dimension.
        v.set_image_size(800, 1600);
        assert!((v.effective_scale() - 0.375).abs() < 1e-6);

        // Same-aspect image fills exactly.
        v.set_image_size(400, 300);
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);

        // While fit remains active, a viewport change rescales immediately.
        v.set_viewport(400, 300);
        assert!((v.effective_scale() - 1.0).abs() < 1e-6);
        v.set_viewport(1000, 1000);
        assert!((v.effective_scale() - 2.5).abs() < 1e-6);

        // Zooming disables fit; a later viewport change does not rescale.
        v.zoom_in();
        assert!(!v.is_fit());
        let zoomed = v.effective_scale();
        assert!((zoomed - 3.125).abs() < 1e-6);
        v.set_viewport(400, 300);
        assert!((v.effective_scale() - zoomed).abs() < 1e-6);

        // reset_fit re-enables live fitting to the new viewport.
        v.reset_fit();
        assert!(v.is_fit());
        assert!((v.effective_scale() - 1.0).abs() < 1e-6);

        // Degenerate sizes are clamped so the scale stays positive and finite.
        v.set_image_size(0, 0);
        assert_eq!(v.image_size(), Some((1, 1)));
        v.set_viewport(0, 0);
        assert!(v.effective_scale() > 0.0);
        assert!(v.effective_scale().is_finite());
    }

    #[test]
    fn zoom_in_out_disables_fit_and_clamps_to_relative_bounds() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(400, 300);
        let fit = v.effective_scale();
        assert!((fit - 2.0).abs() < 1e-6);

        v.zoom_in();
        assert!(!v.is_fit());
        assert!((v.effective_scale() - fit * 1.25).abs() < 1e-5);

        v.zoom_out();
        assert!((v.effective_scale() - fit).abs() < 1e-5);
        v.zoom_out();
        assert!((v.effective_scale() - fit * 0.8).abs() < 1e-5);

        // Many zoom-ins saturate at fit_scale * 64.
        for _ in 0..200 {
            v.zoom_in();
        }
        let max = fit * 64.0;
        assert!((v.effective_scale() - max).abs() < 1e-3);

        // Many zoom-outs saturate at fit_scale * 0.05.
        for _ in 0..400 {
            v.zoom_out();
        }
        let min = fit * 0.05;
        assert!((v.effective_scale() - min).abs() < 1e-5);

        // zoom_by uses the same clamping.
        v.zoom_by(1e9);
        assert!((v.effective_scale() - max).abs() < 1e-3);
        v.zoom_by(1e-9);
        assert!((v.effective_scale() - min).abs() < 1e-5);

        // Invalid factors are ignored and do not change fit/scale.
        v.reset_fit();
        v.zoom_by(0.0);
        v.zoom_by(-2.0);
        v.zoom_by(f32::NAN);
        v.zoom_by(f32::INFINITY);
        assert!(v.is_fit());
        assert!((v.effective_scale() - fit).abs() < 1e-6);
    }

    #[test]
    fn zoom_transition_from_fit_starts_at_fit_scale_and_keeps_pan() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(400, 300);
        v.pan_by(30.0, -12.0);
        v.zoom_by(1.5);
        assert!(!v.is_fit());
        assert!((v.effective_scale() - 3.0).abs() < 1e-5);
        assert_eq!(v.transform().pan, [30.0, -12.0]);
    }

    #[test]
    fn reset_fit_restores_fit_and_clears_pan() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(400, 300);
        v.zoom_in();
        v.pan_by(40.0, -25.0);
        assert!(!v.is_fit());
        assert_eq!(v.transform().pan, [40.0, -25.0]);

        v.reset_fit();
        assert!(v.is_fit());
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);
        assert_eq!(v.transform().rotation, 0);
    }

    #[test]
    fn rotate_cw_cycles_and_preserves_pan_and_scale() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(400, 300);
        v.zoom_in();
        v.pan_by(10.0, -5.0);
        let before = v.transform();
        assert_eq!(before.rotation, 0);

        for expected in [1u8, 2, 3, 0] {
            v.rotate_cw();
            let t = v.transform();
            assert_eq!(t.rotation, expected);
            assert_eq!(t.pan, before.pan);
            assert_eq!(t.scale, before.scale);
        }

        // Rotation is sanitized when a new image is loaded or cleared.
        v.rotate_cw();
        v.set_image_size(640, 480);
        assert_eq!(v.transform().rotation, 0);
        v.rotate_cw();
        v.clear_image();
        assert_eq!(v.transform().rotation, 0);
    }

    #[test]
    fn pan_by_adds_and_clamps_extreme_offsets() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(400, 300);

        v.pan_by(30.0, -15.0);
        assert_eq!(v.transform().pan, [30.0, -15.0]);
        v.pan_by(-5.0, 5.0);
        assert_eq!(v.transform().pan, [25.0, -10.0]);
        // Panning does not disturb fit mode or scale.
        assert!(v.is_fit());
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);

        // Non-finite offsets are ignored.
        v.pan_by(f32::NAN, 0.0);
        v.pan_by(0.0, f32::INFINITY);
        assert_eq!(v.transform().pan, [25.0, -10.0]);

        // Extreme offsets are clamped so the image cannot be lost entirely:
        // displayed size is 800x600, viewport 800x600.
        v.pan_by(1e9, -1e9);
        let pan = v.transform().pan;
        assert!(pan[0].is_finite() && pan[1].is_finite());
        assert!((pan[0] - 799.0).abs() < 1e-3);
        assert!((pan[1] + 599.0).abs() < 1e-3);

        // Without an image, clear_image resets pan and further pans
        // accumulate without clamping.
        v.clear_image();
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        v.pan_by(5000.0, -7000.0);
        assert_eq!(v.transform().pan, [5000.0, -7000.0]);
        v.pan_by(1.0, 2.0);
        assert_eq!(v.transform().pan, [5001.0, -6998.0]);
    }

    #[test]
    fn next_prev_wrap_and_reset_view_state_but_keep_slideshow() {
        let mut v = loaded(&["a.jpg", "b.jpg", "c.jpg"], 0);
        assert_eq!(v.current_index(), 0);
        assert_eq!(v.current_path(), Some(Path::new("a.jpg")));

        v.set_image_size(400, 300);
        v.zoom_in();
        v.pan_by(20.0, 10.0);
        v.rotate_cw();
        v.toggle_slideshow();
        assert!(v.slideshow_playing());
        assert!(!v.is_fit());

        // Forward navigation resets view state, keeps slideshow playing.
        assert_eq!(v.next(), Some(PathBuf::from("b.jpg")));
        assert_eq!(v.current_index(), 1);
        assert_eq!(v.image_size(), None);
        assert!(v.is_fit());
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        assert_eq!(v.transform().rotation, 0);
        assert!((v.transform().scale - 1.0).abs() < 1e-6);
        assert!(v.slideshow_playing());

        v.prev();
        assert_eq!(v.current_index(), 0);
        assert_eq!(v.current_path(), Some(Path::new("a.jpg")));

        // Wrap backwards from the first file to the last.
        assert_eq!(v.prev(), Some(PathBuf::from("c.jpg")));
        assert_eq!(v.current_index(), 2);

        // Wrap forwards from the last file to the first.
        assert_eq!(v.next(), Some(PathBuf::from("a.jpg")));
        assert_eq!(v.current_index(), 0);

        // Single-file list wraps onto itself and still resets view state.
        let mut single = loaded(&["only.jpg"], 0);
        single.set_image_size(100, 100);
        single.zoom_in();
        single.rotate_cw();
        assert_eq!(single.next(), Some(PathBuf::from("only.jpg")));
        assert_eq!(single.current_index(), 0);
        assert_eq!(single.image_size(), None);
        assert!(single.is_fit());
        assert_eq!(single.transform().rotation, 0);
    }

    #[test]
    fn load_files_clamps_index_and_stops_slideshow_and_empty_is_safe() {
        let mut v = ViewerState::new();
        assert!(v.is_empty());
        assert_eq!(v.current_index(), 0);
        assert_eq!(v.current_path(), None);
        assert_eq!(v.next(), None);
        assert_eq!(v.prev(), None);
        assert!(v.effective_scale() >= 1.0);
        assert!(v.effective_scale().is_finite());

        v.set_viewport(640, 480);
        v.load_files(paths(&["a.jpg", "b.jpg", "c.jpg"]), 99);
        assert!(!v.is_empty());
        assert_eq!(v.current_index(), 2);
        assert_eq!(v.current_path(), Some(Path::new("c.jpg")));

        v.set_image_size(200, 100);
        v.zoom_in();
        v.pan_by(12.0, 4.0);
        v.rotate_cw();
        v.toggle_slideshow();
        assert!(v.slideshow_playing());

        // Loading a new list clamps the index, resets view state, stops show.
        v.load_files(paths(&["x.jpg", "y.jpg"]), 1);
        assert_eq!(v.current_index(), 1);
        assert_eq!(v.current_path(), Some(Path::new("y.jpg")));
        assert_eq!(v.image_size(), None);
        assert!(v.is_fit());
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        assert_eq!(v.transform().rotation, 0);
        assert!(!v.slideshow_playing());

        // Loading an empty list is safe and resets the index.
        v.load_files(Vec::new(), 5);
        assert!(v.is_empty());
        assert_eq!(v.current_index(), 0);
        assert_eq!(v.current_path(), None);
        assert_eq!(v.next(), None);
        assert_eq!(v.prev(), None);
    }

    #[test]
    fn clear_image_resets_view_and_slideshow_toggles() {
        let mut v = loaded(&["a.jpg"], 0);
        v.set_image_size(800, 600);
        v.zoom_out();
        v.pan_by(15.0, -8.0);
        v.rotate_cw();
        v.clear_image();
        assert_eq!(v.image_size(), None);
        assert!(v.is_fit());
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        assert_eq!(v.transform().rotation, 0);
        assert!((v.transform().scale - 1.0).abs() < 1e-6);

        assert!(!v.slideshow_playing());
        v.toggle_slideshow();
        assert!(v.slideshow_playing());
        v.toggle_slideshow();
        assert!(!v.slideshow_playing());
        v.toggle_slideshow();
        v.stop_slideshow();
        assert!(!v.slideshow_playing());
    }

    #[test]
    fn transform_reports_current_scale_pan_and_rotation() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(1600, 800);
        v.zoom_by(2.0); // 0.5 * 2 = 1.0
        v.pan_by(11.0, -22.0);
        v.rotate_cw();
        let t = v.transform();
        assert!((t.scale - 1.0).abs() < 1e-6);
        assert_eq!(t.pan, [11.0, -22.0]);
        assert_eq!(t.rotation, 1);
    }

    #[test]
    fn rotate_ccw_cycles_and_mixes_with_rotate_cw() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(400, 300);
        v.zoom_in();
        v.pan_by(10.0, -5.0);
        let before = v.transform();

        for expected in [3u8, 2, 1, 0] {
            v.rotate_ccw();
            let t = v.transform();
            assert_eq!(t.rotation, expected);
            assert_eq!(t.pan, before.pan);
            assert_eq!(t.scale, before.scale);
        }

        v.rotate_cw();
        assert_eq!(v.transform().rotation, 1);
        v.rotate_ccw();
        assert_eq!(v.transform().rotation, 0);
        v.rotate_ccw();
        assert_eq!(v.transform().rotation, 3);
        v.rotate_cw();
        v.rotate_cw();
        assert_eq!(v.transform().rotation, 1);
    }

    #[test]
    fn set_actual_size_is_exactly_one_to_one_and_centered() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(400, 300);
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);
        v.zoom_in();
        v.pan_by(40.0, -30.0);

        v.set_actual_size();
        assert!(!v.is_fit());
        assert!((v.effective_scale() - 1.0).abs() < 1e-6);
        let t = v.transform();
        assert!((t.scale - 1.0).abs() < 1e-6);
        assert_eq!(t.pan, [0.0, 0.0]);

        // Not in fit mode, so viewport changes keep scale at 1:1.
        v.set_viewport(1920, 1080);
        assert!((v.effective_scale() - 1.0).abs() < 1e-6);

        // With a safe area, 1:1 stays centered on the safe-area center.
        v.set_safe_area(100.0, 44.0, 800.0, 500.0);
        let t = v.transform();
        assert!((t.scale - 1.0).abs() < 1e-6);
        assert!((t.pan[0] - (100.0 + 400.0 - 960.0)).abs() < 1e-4);
        assert!((t.pan[1] - (44.0 + 250.0 - 540.0)).abs() < 1e-4);

        // Even an extremely small image (whose fit scale exceeds 20x) can be
        // shown at exact 1:1 instead of being clamped to 5% of fit.
        let mut tiny = ViewerState::new();
        tiny.set_viewport(800, 600);
        tiny.set_image_size(1, 1);
        assert!((tiny.effective_scale() - 600.0).abs() < 1e-4);
        tiny.set_actual_size();
        assert!(!tiny.is_fit());
        assert!((tiny.effective_scale() - 1.0).abs() < 1e-6);
        assert_eq!(tiny.transform().pan, [0.0, 0.0]);

        // Huge image (fit far below 1) also reaches 1:1.
        let mut huge = ViewerState::new();
        huge.set_viewport(800, 600);
        huge.set_image_size(8000, 6000);
        assert!((huge.effective_scale() - 0.1).abs() < 1e-5);
        huge.set_actual_size();
        assert!((huge.effective_scale() - 1.0).abs() < 1e-6);
        huge.zoom_in();
        assert!((huge.effective_scale() - 1.25).abs() < 1e-5);
    }

    #[test]
    fn safe_area_sets_fit_scale_and_center_offset() {
        let mut v = ViewerState::new();
        v.set_viewport(1000, 800);
        // Safe rect: x=100, y=44, w=800, h=500 → center (500, 294).
        v.set_safe_area(100.0, 44.0, 800.0, 500.0);
        v.set_image_size(1600, 800);
        // min(800/1600, 500/800) = min(0.5, 0.625) = 0.5
        assert!((v.effective_scale() - 0.5).abs() < 1e-6);
        let t = v.transform();
        // Viewport center is (500, 400); safe center is (500, 294).
        assert_eq!(t.scale, 0.5);
        assert!((t.pan[0] - 0.0).abs() < 1e-4);
        assert!((t.pan[1] + 106.0).abs() < 1e-4);

        // User pan adds on top of the safe-area center offset.
        v.pan_by(20.0, 10.0);
        let t = v.transform();
        assert!((t.pan[0] - 20.0).abs() < 1e-4);
        assert!((t.pan[1] + 96.0).abs() < 1e-4);

        // reset_fit clears user pan but keeps the safe-area offset.
        v.zoom_in();
        v.reset_fit();
        let t = v.transform();
        assert!(v.is_fit());
        assert!((t.pan[0] - 0.0).abs() < 1e-4);
        assert!((t.pan[1] + 106.0).abs() < 1e-4);
        assert!((t.scale - 0.5).abs() < 1e-6);

        // Changing the viewport keeps the explicit safe area's fit scale but
        // changes the offset because the client center moved.
        v.set_viewport(1200, 900);
        assert!((v.effective_scale() - 0.5).abs() < 1e-6);
        let t = v.transform();
        // Viewport center (600, 450); safe center (500, 294).
        assert!((t.pan[0] + 100.0).abs() < 1e-4);
        assert!((t.pan[1] + 156.0).abs() < 1e-4);

        // Updating the safe area re-fits while fit is active.
        v.set_safe_area(0.0, 0.0, 1200.0, 900.0);
        assert!((v.effective_scale() - 0.75).abs() < 1e-6); // min(0.75, 1.125)
        let t = v.transform();
        assert!(t.pan[0].abs() < 1e-4 && t.pan[1].abs() < 1e-4);

        // Tall image in safe area is limited by height.
        v.set_safe_area(50.0, 44.0, 700.0, 400.0);
        v.set_image_size(800, 1600);
        assert!((v.effective_scale() - 0.25).abs() < 1e-6); // min(0.875, 0.25)
    }

    #[test]
    fn safe_area_zero_or_invalid_falls_back_to_full_viewport() {
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_image_size(400, 300);
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);

        // Zero-sized safe area falls back to the full viewport.
        v.set_safe_area(10.0, 20.0, 0.0, 300.0);
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        v.set_safe_area(10.0, 20.0, 300.0, 0.0);
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);

        // Negative and non-finite inputs are sanitized.
        v.set_safe_area(f32::NAN, f32::INFINITY, -50.0, f32::NAN);
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);
        assert_eq!(v.transform().pan, [0.0, 0.0]);

        // Valid safe area, then clear_safe_area restores full-viewport fit.
        v.set_safe_area(0.0, 44.0, 400.0, 200.0);
        assert!((v.effective_scale() - 2.0 / 3.0).abs() < 1e-5);
        // Safe center (200, 144) minus viewport center (400, 300).
        let t = v.transform();
        assert!((t.pan[0] + 200.0).abs() < 1e-4);
        assert!((t.pan[1] + 156.0).abs() < 1e-4);
        v.clear_safe_area();
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);
        assert_eq!(v.transform().pan, [0.0, 0.0]);
    }

    #[test]
    fn animated_zoom_endpoints_curve_and_monotonic_scale() {
        assert_eq!(ZOOM_ANIMATION_DEFAULT_MS, 220.0);
        let mut v = fit_viewer(400, 300);
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);

        v.zoom_in_animated(None);
        assert!(v.is_zoom_animating());
        assert!(!v.is_fit());
        // Elapsed 0 is still exactly the start state.
        assert_eq!(v.effective_scale(), 2.0);
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        assert!(v.advance_zoom_animation(0.0));
        assert_eq!(v.effective_scale(), 2.0);

        // Half duration: ease-out cubic gives e = 1 - 0.5^3 = 0.875 and scale
        // interpolates geometrically: 2 * 1.25^0.875.
        assert!(v.advance_zoom_animation(ZOOM_ANIMATION_DEFAULT_MS * 0.5));
        assert!(v.is_zoom_animating());
        let mid = v.effective_scale();
        let expected_mid = 2.0 * 1.25_f32.powf(0.875);
        assert!((mid - expected_mid).abs() < 1e-4, "mid {mid} vs {expected_mid}");
        assert!(mid > 2.0 && mid < 2.5);

        // Invalid dt values are ignored safely and keep the animation active.
        let before = v.transform();
        assert!(v.advance_zoom_animation(-10.0));
        assert!(v.advance_zoom_animation(f32::NAN));
        assert!(v.advance_zoom_animation(f32::INFINITY));
        assert!(v.is_zoom_animating());
        assert_eq!(v.transform(), before);

        // Monotonic approach to the exact target at completion.
        let mut prev = mid;
        assert!(v.advance_zoom_animation(50.0));
        let s1 = v.effective_scale();
        assert!(s1 > prev && s1 < 2.5);
        prev = s1;
        assert!(v.advance_zoom_animation(40.0));
        let s2 = v.effective_scale();
        assert!(s2 > prev && s2 < 2.5);
        assert!(!v.advance_zoom_animation(20.0));
        assert!(!v.is_zoom_animating());
        assert_eq!(v.effective_scale(), 2.5);
        assert!(!v.is_fit());
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        // Idle advance is a no-op returning false.
        assert!(!v.advance_zoom_animation(50.0));
        assert_eq!(v.effective_scale(), 2.5);

        // Invalid factors are ignored (idle: no animation started; active:
        // animation/state untouched).
        let mut idle = fit_viewer(400, 300);
        idle.zoom_by_animated(0.0, None);
        idle.zoom_by_animated(-2.0, None);
        idle.zoom_by_animated(f32::NAN, None);
        idle.zoom_by_animated(f32::INFINITY, None);
        idle.zoom_in_animated(None);
        idle.cancel_zoom_animation();
        let mut active = fit_viewer(400, 300);
        active.zoom_in_animated(None);
        assert!(active.advance_zoom_animation(55.0));
        let snap = active.transform();
        active.zoom_by_animated(0.0, None);
        active.zoom_by_animated(-2.0, None);
        active.zoom_by_animated(f32::NAN, None);
        assert!(active.is_zoom_animating());
        assert_eq!(active.transform(), snap);
        assert!(!active.advance_zoom_animation(165.0));
        assert_eq!(active.effective_scale(), 2.5);
        assert!(idle.effective_scale() > 0.0);

        // dt chunks sum to the same interpolated state as one larger step.
        let mut one = fit_viewer(400, 300);
        one.zoom_in_animated(None);
        assert!(one.advance_zoom_animation(140.0));
        let mut chunks = fit_viewer(400, 300);
        chunks.zoom_in_animated(None);
        for dt in [25.0, 50.0, 15.0, 50.0] {
            assert!(chunks.advance_zoom_animation(dt));
        }
        let ta = one.transform();
        let tb = chunks.transform();
        assert!((ta.scale - tb.scale).abs() < 1e-4);
        assert!(approx2(ta.pan, tb.pan, 1e-4));
        // Finishing the remaining 80 ms also lands on the same exact target.
        assert!(!one.advance_zoom_animation(80.0));
        assert!(!chunks.advance_zoom_animation(80.0));
        assert_eq!(one.transform(), chunks.transform());
        assert_eq!(one.effective_scale(), 2.5);
    }

    #[test]
    fn animated_zoom_clamps_to_relative_bounds_and_zooms_out() {
        // fit = 2.0 for 400x300 in 800x600, so bounds are [0.1, 128].
        let mut v = fit_viewer(400, 300);
        v.zoom_in_animated(None); // 2.5
        for _ in 0..40 {
            v.zoom_in_animated(None);
        }
        assert!(v.is_zoom_animating());
        assert!(v.advance_zoom_animation(110.0));
        let mid = v.effective_scale();
        assert!(mid > 2.0 && mid < 128.0);
        assert!(!v.advance_zoom_animation(110.0));
        assert_eq!(v.effective_scale(), 128.0); // fit * 64
        assert!(!v.is_fit());

        let mut w = fit_viewer(400, 300);
        w.zoom_out_animated(None); // 1.6
        for _ in 0..40 {
            w.zoom_out_animated(None);
        }
        assert!(w.advance_zoom_animation(110.0));
        let mid = w.effective_scale();
        assert!(mid < 2.0 && mid > 0.1);
        assert!(!w.advance_zoom_animation(110.0));
        assert!((w.effective_scale() - 0.1).abs() < 1e-5); // fit * 0.05

        let mut single = fit_viewer(400, 300);
        single.zoom_out_animated(None);
        assert!(single.advance_zoom_animation(110.0));
        let mid = single.effective_scale();
        assert!(mid < 2.0 && mid > 1.6);
        assert!(!single.advance_zoom_animation(110.0));
        assert!((single.effective_scale() - 1.6).abs() < 1e-5);
    }

    #[test]
    fn anchored_zoom_keeps_point_fixed_across_ticks_and_anchors() {
        let anchors = [
            [100.0_f32, 100.0_f32],
            [0.0, 0.0],
            [650.0, 450.0],
            [400.0, 300.0],
        ];
        for anchor in anchors {
            // fit = 0.5 for 1600x800 in 800x600.
            let mut v = fit_viewer(1600, 800);
            assert!((v.effective_scale() - 0.5).abs() < 1e-6);
            let p0 = image_point_under_anchor(&v, anchor);

            v.zoom_by_animated(1.25, Some(anchor));
            for dt in [25.0, 30.0, 55.0] {
                assert!(v.advance_zoom_animation(dt));
                let p = image_point_under_anchor(&v, anchor);
                assert!(
                    approx2(p, p0, 1e-3),
                    "anchor {anchor:?}: point moved {p:?} vs {p0:?}"
                );
                let s = v.effective_scale();
                assert!(s > 0.5 && s < 0.625);
            }
            // Redirect with the same anchor mid-flight: accumulates and keeps
            // the anchor fixed from the current interpolated state.
            assert!(v.advance_zoom_animation(10.0));
            v.zoom_by_animated(1.25, Some(anchor));
            assert!(v.is_zoom_animating());
            let p_redirect = image_point_under_anchor(&v, anchor);
            assert!(approx2(p_redirect, p0, 1e-3));
            assert!(v.advance_zoom_animation(110.0));
            let p_mid = image_point_under_anchor(&v, anchor);
            assert!(approx2(p_mid, p0, 1e-3));
            assert!(!v.advance_zoom_animation(110.0));
            let t = v.transform();
            let ratio = t.scale / 0.5;
            assert!((ratio - 1.25 * 1.25).abs() < 1e-4);
            let expected_pan = [
                (anchor[0] - 400.0) * (1.0 - ratio),
                (anchor[1] - 300.0) * (1.0 - ratio),
            ];
            assert!(approx2(t.pan, expected_pan, 1e-3), "final pan {:?} vs {expected_pan:?}", t.pan);
            assert!(approx2(image_point_under_anchor(&v, anchor), p0, 1e-3));
        }

        // Anchored zoom-out from a zoomed, safe-area-offset view.
        let mut v = ViewerState::new();
        v.set_viewport(800, 600);
        v.set_safe_area(50.0, 44.0, 700.0, 500.0);
        v.set_image_size(1600, 800); // fit 0.4375, offset (0, -6)
        v.zoom_in(); // 0.546875, fit=false
        assert!(!v.is_fit());
        let anchor = [620.0, 180.0];
        let p0 = image_point_under_anchor(&v, anchor);
        v.zoom_out_animated(Some(anchor));
        for _ in 0..3 {
            assert!(v.advance_zoom_animation(55.0));
            let p = image_point_under_anchor(&v, anchor);
            assert!(approx2(p, p0, 1e-3), "safe-area anchor drift {p:?} vs {p0:?}");
            assert!(v.effective_scale() > 0.4375 && v.effective_scale() < 0.546875);
        }
        assert!(!v.advance_zoom_animation(55.0));
        assert!((v.effective_scale() - 0.4375).abs() < 1e-5);
        assert!(approx2(image_point_under_anchor(&v, anchor), p0, 1e-3));
    }

    #[test]
    fn none_anchor_zoom_keeps_image_center_and_user_pan() {
        let mut v = fit_viewer(400, 300); // fit 2.0
        v.pan_by(30.0, -12.0);
        assert_eq!(v.transform().pan, [30.0, -12.0]);
        v.zoom_in_animated(None);
        let mut prev = 2.0;
        for _ in 0..3 {
            assert!(v.advance_zoom_animation(55.0));
            let t = v.transform();
            assert_eq!(t.pan, [30.0, -12.0]);
            assert!(t.scale > prev && t.scale < 2.5);
            prev = t.scale;
        }
        assert!(!v.advance_zoom_animation(55.0));
        let t = v.transform();
        assert!((t.scale - 2.5).abs() < 1e-5);
        assert_eq!(t.pan, [30.0, -12.0]);

        let mut w = fit_viewer(400, 300);
        w.pan_by(-25.0, 18.0);
        w.zoom_out_animated(None);
        assert!(w.advance_zoom_animation(110.0));
        assert_eq!(w.transform().pan, [-25.0, 18.0]);
        assert!(w.effective_scale() < 2.0 && w.effective_scale() > 1.6);
        assert!(!w.advance_zoom_animation(110.0));
        assert!((w.effective_scale() - 1.6).abs() < 1e-5);
        assert_eq!(w.transform().pan, [-25.0, 18.0]);
    }

    #[test]
    fn repeated_zoom_notches_accumulate_on_target() {
        // None anchor: three rapid 1.25x calls with advances between them
        // accumulate to 2 * 1.25^3 (not 2 * 1.25).
        let mut v = fit_viewer(400, 300); // fit 2.0
        v.zoom_in_animated(None);
        assert!(v.advance_zoom_animation(50.0));
        v.zoom_in_animated(None);
        assert!(v.advance_zoom_animation(40.0));
        v.zoom_in_animated(None);
        let current = v.effective_scale();
        let expected = 2.0 * 1.25_f32.powi(3);
        assert!(current > 2.0 && current < expected);
        assert!(v.advance_zoom_animation(110.0));
        assert!(!v.advance_zoom_animation(110.0));
        assert!((v.effective_scale() - expected).abs() < 1e-4);
        assert!(!v.is_fit());
        assert_eq!(v.transform().pan, [0.0, 0.0]);

        // Anchored rapid notches (including a different factor) accumulate on
        // the target scale/pan and keep the anchor fixed.
        let anchor = [200.0, 150.0];
        let mut a = fit_viewer(1600, 800); // fit 0.5
        let p0 = image_point_under_anchor(&a, anchor);
        a.zoom_by_animated(1.25, Some(anchor));
        assert!(a.advance_zoom_animation(60.0));
        a.zoom_by_animated(1.5, Some(anchor));
        assert!(a.advance_zoom_animation(60.0));
        a.zoom_by_animated(1.25, Some(anchor));
        assert!(approx2(image_point_under_anchor(&a, anchor), p0, 1e-3));
        assert!(a.advance_zoom_animation(110.0));
        assert!(!a.advance_zoom_animation(110.0));
        let expected_scale = 0.5 * 1.25 * 1.5 * 1.25;
        assert!((a.effective_scale() - expected_scale).abs() < 1e-4);
        let ratio = expected_scale / 0.5;
        let expected_pan = [
            (anchor[0] - 400.0) * (1.0 - ratio),
            (anchor[1] - 300.0) * (1.0 - ratio),
        ];
        assert!(approx2(a.transform().pan, expected_pan, 1e-3));
        assert!(approx2(image_point_under_anchor(&a, anchor), p0, 1e-3));
    }

    #[test]
    fn actual_size_animation_endpoints_and_anchored_target() {
        // None: ends at scale 1.0, fit=false, user pan [0,0] (centered).
        let mut v = fit_viewer(400, 300); // fit 2.0
        v.zoom_in(); // 2.5
        v.pan_by(60.0, -40.0);
        let start_scale = v.effective_scale();
        v.set_actual_size_animated(None);
        assert!(v.is_zoom_animating());
        assert!(v.advance_zoom_animation(110.0));
        let mid = v.effective_scale();
        assert!(mid < start_scale && mid > 1.0);
        assert!(!v.advance_zoom_animation(110.0));
        assert!(!v.is_zoom_animating());
        assert!(!v.is_fit());
        assert_eq!(v.effective_scale(), 1.0);
        assert_eq!(v.transform().pan, [0.0, 0.0]);

        // Some(anchor): scale animates to 1.0 with the anchor point fixed;
        // target pan is computed at the target scale from the start state.
        let mut a = fit_viewer(1600, 800); // fit 0.5
        let anchor = [300.0, 200.0];
        let p0 = image_point_under_anchor(&a, anchor);
        a.set_actual_size_animated(Some(anchor));
        for _ in 0..3 {
            assert!(a.advance_zoom_animation(55.0));
            assert!(approx2(image_point_under_anchor(&a, anchor), p0, 1e-3));
            let s = a.effective_scale();
            assert!(s > 0.5 && s < 1.0);
        }
        assert!(!a.advance_zoom_animation(55.0));
        assert_eq!(a.effective_scale(), 1.0);
        assert!(!a.is_fit());
        // ratio = 1.0 / 0.5 = 2 → pan = (anchor - center) * (1 - 2).
        let t = a.transform();
        assert!(approx2(t.pan, [100.0, 100.0], 1e-3));
        assert!(approx2(image_point_under_anchor(&a, anchor), p0, 1e-3));
    }

    #[test]
    fn reset_fit_animation_completes_exact_fit() {
        let mut v = fit_viewer(400, 300); // fit 2.0
        v.zoom_in(); // 2.5
        v.pan_by(80.0, 50.0);
        v.rotate_cw();
        let start_scale = v.effective_scale();
        v.reset_fit_animated();
        assert!(v.is_zoom_animating());
        assert!(!v.is_fit());
        let mut prev = start_scale;
        for _ in 0..3 {
            assert!(v.advance_zoom_animation(55.0));
            let s = v.effective_scale();
            assert!(s < prev && s > 2.0);
            prev = s;
            assert!(!v.is_fit());
        }
        assert!(!v.advance_zoom_animation(55.0));
        assert!(!v.is_zoom_animating());
        assert!(v.is_fit());
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);
        assert_eq!(v.transform().rotation, 1);
        assert!(!v.advance_zoom_animation(100.0));
        assert!(v.is_fit());
        assert!((v.effective_scale() - 2.0).abs() < 1e-6);

        // Safe-area variant: completion has fit=true, user pan [0,0], exact
        // fit scale, and transform pan equal to the safe-area center offset.
        let mut s = ViewerState::new();
        s.set_viewport(800, 600);
        s.set_safe_area(50.0, 44.0, 700.0, 500.0);
        s.set_image_size(400, 300);
        let fit_scale = s.effective_scale();
        assert!((fit_scale - 500.0 / 300.0).abs() < 1e-5);
        s.zoom_in();
        s.zoom_in();
        s.pan_by(120.0, -45.0);
        assert!(!s.is_fit());
        s.reset_fit_animated();
        assert!(s.is_zoom_animating());
        for _ in 0..3 {
            assert!(s.advance_zoom_animation(55.0));
        }
        assert!(!s.advance_zoom_animation(55.0));
        assert!(s.is_fit());
        assert_eq!(s.transform().pan, [0.0, -6.0]);
        assert_eq!(s.effective_scale(), fit_scale);
        assert_eq!(s.transform().scale, fit_scale);
    }

    #[test]
    fn cancel_zoom_animation_keeps_current_view_and_stops() {
        let mut v = fit_viewer(400, 300);
        v.zoom_in_animated(None);
        assert!(v.advance_zoom_animation(110.0));
        let before = v.transform();
        assert!(!v.is_fit());
        v.cancel_zoom_animation();
        assert!(!v.is_zoom_animating());
        let after = v.transform();
        assert!((after.scale - before.scale).abs() < 1e-6);
        assert_eq!(after.pan, before.pan);
        assert!(!v.is_fit());
        assert!(after.scale > 2.0 && after.scale < 2.5);
        // Animation is gone: further advances do not move toward the target.
        assert!(!v.advance_zoom_animation(200.0));
        assert_eq!(v.transform().scale, after.scale);
        assert_eq!(v.transform().pan, after.pan);
        // Cancel when idle is a no-op.
        v.cancel_zoom_animation();
        assert_eq!(v.transform().scale, after.scale);
        assert!(!v.is_zoom_animating());

        // Cancel at elapsed 0 keeps the start view and stops.
        let mut z = fit_viewer(400, 300);
        z.zoom_out_animated(Some([200.0, 150.0]));
        let t0 = z.transform();
        z.cancel_zoom_animation();
        assert!(!z.is_zoom_animating());
        assert!((z.transform().scale - t0.scale).abs() < 1e-6);
        assert_eq!(z.transform().pan, t0.pan);
        assert!(!z.advance_zoom_animation(100.0));
        assert_eq!(z.effective_scale(), 2.0);
    }

    #[test]
    fn immediate_operations_cancel_zoom_animation() {
        let mid_scale = start_mid_animation().effective_scale();
        assert!(mid_scale > 2.0 && mid_scale < 2.5);

        // pan_by: cancels and adds to the current interpolated pan.
        let mut v = start_mid_animation();
        v.pan_by(10.0, 5.0);
        assert!(!v.is_zoom_animating());
        assert!((v.effective_scale() - mid_scale).abs() < 1e-5);
        assert_eq!(v.transform().pan, [10.0, 5.0]);
        assert!(!v.advance_zoom_animation(200.0));
        assert!((v.effective_scale() - mid_scale).abs() < 1e-5);

        // Immediate zoom_by / zoom_in / zoom_out multiply the current view.
        let mut v = start_mid_animation();
        v.zoom_by(2.0);
        assert!(!v.is_zoom_animating());
        assert!((v.effective_scale() - mid_scale * 2.0).abs() < 1e-3);
        assert!(!v.advance_zoom_animation(200.0));
        assert!((v.effective_scale() - mid_scale * 2.0).abs() < 1e-3);

        let mut v = start_mid_animation();
        v.zoom_in();
        assert!(!v.is_zoom_animating());
        assert!((v.effective_scale() - mid_scale * 1.25).abs() < 1e-3);
        assert!(!v.advance_zoom_animation(200.0));
        assert!((v.effective_scale() - mid_scale * 1.25).abs() < 1e-3);

        let mut v = start_mid_animation();
        v.zoom_out();
        assert!(!v.is_zoom_animating());
        assert!((v.effective_scale() - mid_scale * 0.8).abs() < 1e-3);

        // reset_fit / set_actual_size immediate.
        let mut v = start_mid_animation();
        v.reset_fit();
        assert!(!v.is_zoom_animating());
        assert!(v.is_fit());
        assert_eq!(v.effective_scale(), 2.0);
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        assert!(!v.advance_zoom_animation(200.0));
        assert_eq!(v.effective_scale(), 2.0);

        let mut v = start_mid_animation();
        v.set_actual_size();
        assert!(!v.is_zoom_animating());
        assert!(!v.is_fit());
        assert_eq!(v.effective_scale(), 1.0);
        assert_eq!(v.transform().pan, [0.0, 0.0]);
        assert!(!v.advance_zoom_animation(200.0));
        assert_eq!(v.effective_scale(), 1.0);

        // set_image_size resets to fit for the new image and does not resume.
        let mut v = start_mid_animation();
        v.set_image_size(200, 150);
        assert!(!v.is_zoom_animating());
        assert!(v.is_fit());
        assert_eq!(v.effective_scale(), 4.0); // min(800/200, 600/150)
        assert!(!v.advance_zoom_animation(200.0));
        assert_eq!(v.effective_scale(), 4.0);

        // clear_image resets view and stops the animation.
        let mut v = start_mid_animation();
        v.clear_image();
        assert!(!v.is_zoom_animating());
        assert_eq!(v.image_size(), None);
        assert!(v.is_fit());
        assert_eq!(v.effective_scale(), 1.0);
        assert!(!v.advance_zoom_animation(200.0));

        // set_viewport keeps the current interpolated view but stops.
        let mut v = start_mid_animation();
        v.set_viewport(1000, 800);
        assert!(!v.is_zoom_animating());
        assert!(!v.is_fit());
        assert!((v.effective_scale() - mid_scale).abs() < 1e-5);
        assert!(!v.advance_zoom_animation(200.0));
        assert!((v.effective_scale() - mid_scale).abs() < 1e-5);

        // set_safe_area cancels and re-centers the transform offset.
        let mut v = start_mid_animation();
        v.set_safe_area(50.0, 44.0, 700.0, 500.0);
        assert!(!v.is_zoom_animating());
        assert!(!v.is_fit());
        assert!((v.effective_scale() - mid_scale).abs() < 1e-5);
        assert_eq!(v.transform().pan, [0.0, -6.0]);
        assert!(!v.advance_zoom_animation(200.0));
        assert!((v.effective_scale() - mid_scale).abs() < 1e-5);

        // clear_safe_area cancels while keeping the interpolated scale.
        let mut s = ViewerState::new();
        s.set_viewport(800, 600);
        s.set_safe_area(50.0, 44.0, 700.0, 500.0);
        s.set_image_size(1600, 800); // fit 0.4375, offset (0,-6)
        s.zoom_in_animated(None);
        assert!(s.advance_zoom_animation(110.0));
        let s_mid = s.effective_scale();
        assert!(s_mid > 0.4375 && s_mid < 0.546875);
        s.clear_safe_area();
        assert!(!s.is_zoom_animating());
        assert!(!s.is_fit());
        assert!((s.effective_scale() - s_mid).abs() < 1e-5);
        assert_eq!(s.transform().pan, [0.0, 0.0]);
        assert!(!s.advance_zoom_animation(200.0));
        assert!((s.effective_scale() - s_mid).abs() < 1e-5);

        // Navigation (next/prev) and load_files cancel via view reset.
        let mut v = loaded(&["a.jpg", "b.jpg", "c.jpg"], 0);
        v.set_image_size(400, 300);
        v.zoom_in_animated(None);
        assert!(v.advance_zoom_animation(55.0));
        assert_eq!(v.next(), Some(PathBuf::from("b.jpg")));
        assert!(!v.is_zoom_animating());
        assert!(v.is_fit());
        assert_eq!(v.image_size(), None);
        assert!(!v.advance_zoom_animation(200.0));
        assert_eq!(v.effective_scale(), 1.0);

        v.set_image_size(400, 300);
        v.zoom_in_animated(None);
        assert!(v.advance_zoom_animation(55.0));
        assert_eq!(v.prev(), Some(PathBuf::from("a.jpg")));
        assert!(!v.is_zoom_animating());
        assert_eq!(v.image_size(), None);

        v.set_image_size(400, 300);
        v.zoom_in_animated(None);
        assert!(v.advance_zoom_animation(55.0));
        v.toggle_slideshow();
        v.load_files(paths(&["x.jpg"]), 0);
        assert!(!v.is_zoom_animating());
        assert!(v.is_fit());
        assert_eq!(v.image_size(), None);
        assert!(!v.slideshow_playing());
    }
}
