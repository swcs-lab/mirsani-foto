use super::layered::PixelRect;
use crate::model::{ImageBuffer, OverlayLayer, ViewTransform};

/// Default byte budgets for the GPU resource caches. These are estimates of
/// texture memory including mip chains and tile halos.
pub(crate) const IMAGE_CACHE_BUDGET_BYTES: usize = 128 * 1024 * 1024;
pub(crate) const OVERLAY_CACHE_BUDGET_BYTES: usize = 32 * 1024 * 1024;

/// Clamps the cache byte budgets to a fraction of the DXGI-reported local
/// video-memory budget (1/4 for image tiles, 1/8 for overlays), never
/// exceeding the default constants. Falls back to the defaults when no usable
/// budget is reported.
pub(crate) fn clamp_cache_budgets(local_budget_bytes: Option<u64>) -> (usize, usize) {
    let Some(budget) = local_budget_bytes.filter(|&value| value > 0) else {
        return (IMAGE_CACHE_BUDGET_BYTES, OVERLAY_CACHE_BUDGET_BYTES);
    };
    let clamp = |divisor: u64, cap: usize| -> usize {
        let fraction = budget / divisor;
        let fraction = fraction.min(usize::MAX as u64) as usize;
        cap.min(fraction).max(1)
    };
    (clamp(4, IMAGE_CACHE_BUDGET_BYTES), clamp(8, OVERLAY_CACHE_BUDGET_BYTES))
}

/// Cache key for an image source: shape, allocation identity, and a 64-sample
/// content fingerprint guarding against recycled allocations or content swaps.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct ImageKey {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) ptr: usize,
    pub(super) len: usize,
    pub(super) fingerprint: u64,
}

impl ImageKey {
    /// True when `self` and `other` describe the same CPU allocation/shape but
    /// may differ in content fingerprint (in-place mutation).
    pub(super) fn same_source_allocation(&self, other: &ImageKey) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.ptr == other.ptr
            && self.len == other.len
    }
}

/// Key for one uploaded tile of an image; tiles are cached independently.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct TileKey {
    pub(super) image_key: ImageKey,
    pub(super) tile_index: u32,
}

/// Cache key for an uploaded overlay: shape + full-content fingerprint
/// (position is not part of the key, so identical UI patches share a texture).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct OverlayKey {
    width: u32,
    height: u32,
    len: usize,
    fingerprint: u64,
}

/// A GPU texture tile: `src_*` is the inner source rectangle this tile is
/// responsible for drawing; `pad_*` is the uploaded texture rectangle, which
/// includes a 1-texel halo at internal tile boundaries so bilinear/trilinear
/// sampling matches an untiled upload near tile edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TilePlan {
    pub(super) src_x: u32,
    pub(super) src_y: u32,
    pub(super) src_w: u32,
    pub(super) src_h: u32,
    pub(super) pad_x: u32,
    pub(super) pad_y: u32,
    pub(super) pad_w: u32,
    pub(super) pad_h: u32,
}

struct LruEntry<K, V> {
    key: K,
    value: V,
    bytes: usize,
    last_used: u64,
}

/// Bounded LRU cache with a hard byte budget. Entries whose individual size
/// exceeds the whole budget are rejected rather than exceeding it.
pub(crate) struct ByteLruCache<K, V> {
    entries: Vec<LruEntry<K, V>>,
    bytes: usize,
    budget: usize,
    tick: u64,
}

impl<K: Copy + Eq, V> ByteLruCache<K, V> {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            entries: Vec::new(),
            bytes: 0,
            budget,
            tick: 0,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    #[allow(dead_code)]
    pub(crate) fn budget(&self) -> usize {
        self.budget
    }

    #[allow(dead_code)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        let position = self.entries.iter().position(|entry| entry.key == *key)?;
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let entry = &mut self.entries[position];
        entry.last_used = tick;
        Some(&entry.value)
    }

    /// Inserts or replaces an entry, evicting least-recently-used entries until
    /// `bytes <= budget`. Returns `Err(value)` if this single entry is larger
    /// than the entire budget (nothing is evicted in that case).
    pub(crate) fn insert(&mut self, key: K, value: V, bytes: usize) -> Result<(), V> {
        if bytes > self.budget {
            return Err(value);
        }
        if let Some(position) = self.entries.iter().position(|entry| entry.key == key) {
            let removed = self.entries.remove(position);
            self.bytes -= removed.bytes;
        }
        while self.bytes.saturating_add(bytes) > self.budget && !self.entries.is_empty() {
            let victim = least_recently_used(self.entries.iter().map(|entry| entry.last_used));
            let removed = self.entries.remove(victim);
            self.bytes -= removed.bytes;
        }
        self.tick = self.tick.wrapping_add(1);
        self.entries.push(LruEntry {
            key,
            value,
            bytes,
            last_used: self.tick,
        });
        self.bytes += bytes;
        Ok(())
    }

    /// Removes every entry whose key matches `predicate`, adjusting the byte
    /// accounting. Used to invalidate tiles of a mutated image allocation.
    pub(crate) fn remove_where(&mut self, mut predicate: impl FnMut(&K) -> bool) {
        let mut removed_bytes = 0usize;
        self.entries.retain(|entry| {
            if predicate(&entry.key) {
                removed_bytes += entry.bytes;
                false
            } else {
                true
            }
        });
        self.bytes -= removed_bytes;
    }
}

pub(super) fn least_recently_used(values: impl Iterator<Item = u64>) -> usize {
    let mut victim = 0usize;
    let mut oldest = u64::MAX;
    for (index, value) in values.enumerate() {
        if value < oldest {
            oldest = value;
            victim = index;
        }
    }
    victim
}

/// Estimated GPU bytes for a full mip chain of a `width x height` BGRA8
/// texture (including the base level).
pub(crate) fn mip_chain_bytes(width: u32, height: u32) -> usize {
    if width == 0 || height == 0 {
        return 0;
    }
    let mut total = 0usize;
    let mut w = width;
    let mut h = height;
    loop {
        total = total.saturating_add((w as usize).saturating_mul(h as usize) * 4);
        if w == 1 && h == 1 {
            break;
        }
        w = (w >> 1).max(1);
        h = (h >> 1).max(1);
    }
    total
}

/// Estimated GPU bytes for an unmipped overlay texture.
pub(crate) fn overlay_bytes(width: u32, height: u32) -> usize {
    (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4)
}

/// 64-sample FNV fingerprint over the image buffer, used with pointer/length/
/// dimensions to detect recycled allocations or content swaps.
fn image_fingerprint(data: &[u8]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    const SAMPLES: usize = 64;

    let mut hash = FNV_OFFSET;
    if !data.is_empty() {
        for i in 0..SAMPLES {
            let index = i * (data.len() - 1) / (SAMPLES - 1);
            hash ^= data[index] as u64;
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    }
    hash ^= data.len() as u64;
    hash.wrapping_mul(FNV_PRIME)
}

/// Full-content FNV-1a fingerprint for overlays (small UI patches), so even a
/// single changed pixel invalidates the cached texture.
fn overlay_fingerprint(data: &[u8]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for &byte in data {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash ^= data.len() as u64;
    hash.wrapping_mul(FNV_PRIME)
}

pub(super) fn image_key(image: &ImageBuffer) -> ImageKey {
    ImageKey {
        width: image.width,
        height: image.height,
        ptr: image.data.as_ptr() as usize,
        len: image.data.len(),
        fingerprint: image_fingerprint(&image.data),
    }
}

pub(super) fn overlay_key(overlay: &OverlayLayer) -> OverlayKey {
    OverlayKey {
        width: overlay.width,
        height: overlay.height,
        len: overlay.data.len(),
        fingerprint: overlay_fingerprint(&overlay.data),
    }
}

/// Plans source tiles for an image. Images up to `max_dim` in both dimensions
/// use one untiled upload; larger images are tiled with inner tiles at most
/// `max_dim - 2` wide/tall and a 1-texel halo on internal edges, keeping every
/// uploaded texture within `max_dim`.
pub(super) fn plan_tiles(width: u32, height: u32, max_dim: u32) -> Vec<TilePlan> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let max_dim = max_dim.max(3);
    if width <= max_dim && height <= max_dim {
        return vec![TilePlan {
            src_x: 0,
            src_y: 0,
            src_w: width,
            src_h: height,
            pad_x: 0,
            pad_y: 0,
            pad_w: width,
            pad_h: height,
        }];
    }

    let inner = max_dim - 2;
    let mut plans = Vec::new();
    let mut src_y = 0u32;
    while src_y < height {
        let src_h = inner.min(height - src_y);
        let mut src_x = 0u32;
        while src_x < width {
            let src_w = inner.min(width - src_x);
            let pad_x = src_x.saturating_sub(1);
            let pad_y = src_y.saturating_sub(1);
            let pad_right = (src_x + src_w + 1).min(width);
            let pad_bottom = (src_y + src_h + 1).min(height);
            plans.push(TilePlan {
                src_x,
                src_y,
                src_w,
                src_h,
                pad_x,
                pad_y,
                pad_w: pad_right - pad_x,
                pad_h: pad_bottom - pad_y,
            });
            src_x += src_w;
        }
        src_y += src_h;
    }
    plans
}

/// UV rectangle inside a padded tile texture corresponding to the tile's
/// inner source rectangle.
fn tile_uv_rect(plan: &TilePlan) -> (f32, f32, f32, f32) {
    let pad_w = plan.pad_w as f32;
    let pad_h = plan.pad_h as f32;
    let u0 = (plan.src_x - plan.pad_x) as f32 / pad_w;
    let u1 = (plan.src_x + plan.src_w - plan.pad_x) as f32 / pad_w;
    let v0 = (plan.src_y - plan.pad_y) as f32 / pad_h;
    let v1 = (plan.src_y + plan.src_h - plan.pad_y) as f32 / pad_h;
    (u0, v0, u1, v1)
}

/// Maps a source sub-rectangle into the four screen-space corners
/// (pixel-edge coordinates) with UVs, ordered top-left, top-right,
/// bottom-right, bottom-left in source orientation.
#[allow(clippy::too_many_arguments)]
fn subrect_quad(
    client_w: u32,
    client_h: u32,
    image_w: u32,
    image_h: u32,
    transform: &ViewTransform,
    src_x: u32,
    src_y: u32,
    src_w: u32,
    src_h: u32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
) -> [(f32, f32, f32, f32); 4] {
    let cx = client_w as f32 * 0.5 + transform.pan[0];
    let cy = client_h as f32 * 0.5 + transform.pan[1];
    let half_w = image_w as f32 * 0.5;
    let half_h = image_h as f32 * 0.5;
    let rotation = transform.rotation % 4;
    let scale = transform.scale;
    let map = |sx: f32, sy: f32| -> (f32, f32) {
        let dx = sx - half_w;
        let dy = sy - half_h;
        let (rx, ry) = match rotation {
            0 => (dx, dy),
            1 => (-dy, dx),
            2 => (-dx, -dy),
            _ => (dy, -dx),
        };
        (cx + rx * scale, cy + ry * scale)
    };

    let x0 = src_x as f32;
    let y0 = src_y as f32;
    let x1 = (src_x + src_w) as f32;
    let y1 = (src_y + src_h) as f32;
    let (ax, ay) = map(x0, y0);
    let (bx, by) = map(x1, y0);
    let (cx2, cy2) = map(x1, y1);
    let (dx2, dy2) = map(x0, y1);
    [
        (ax, ay, u0, v0),
        (bx, by, u1, v0),
        (cx2, cy2, u1, v1),
        (dx2, dy2, u0, v1),
    ]
}

pub(super) fn tile_quad(
    client_w: u32,
    client_h: u32,
    image_w: u32,
    image_h: u32,
    transform: &ViewTransform,
    plan: &TilePlan,
) -> [(f32, f32, f32, f32); 4] {
    let (u0, v0, u1, v1) = tile_uv_rect(plan);
    subrect_quad(
        client_w,
        client_h,
        image_w,
        image_h,
        transform,
        plan.src_x,
        plan.src_y,
        plan.src_w,
        plan.src_h,
        u0,
        v0,
        u1,
        v1,
    )
}

/// Returns the indices of tiles whose transformed screen-space quad intersects
/// the client-space `clip` rectangle. Only these tiles need to be uploaded or
/// drawn for the current frame / dirty region.
pub(super) fn visible_tile_indices(
    plans: &[TilePlan],
    client_w: u32,
    client_h: u32,
    image_w: u32,
    image_h: u32,
    transform: &ViewTransform,
    clip: PixelRect,
) -> Vec<usize> {
    if clip.is_empty() || transform.scale == 0.0 {
        return Vec::new();
    }
    let clip_x0 = clip.x as f32;
    let clip_y0 = clip.y as f32;
    let clip_x1 = clip.right() as f32;
    let clip_y1 = clip.bottom() as f32;

    let mut visible = Vec::new();
    for (index, plan) in plans.iter().enumerate() {
        let quad = tile_quad(client_w, client_h, image_w, image_h, transform, plan);
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &(x, y, _, _) in &quad {
            if !x.is_finite() || !y.is_finite() {
                return Vec::new();
            }
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        if max_x > clip_x0 && min_x < clip_x1 && max_y > clip_y0 && min_y < clip_y1 {
            visible.push(index);
        }
    }
    visible
}

/// Clips an overlay to the client rectangle and returns the visible quad with
/// adjusted UVs, or `None` when fully off-screen.
pub(super) fn clipped_overlay_quad(
    overlay: &OverlayLayer,
    width: u32,
    height: u32,
) -> Option<[(f32, f32, f32, f32); 4]> {
    let ox = overlay.x as i64;
    let oy = overlay.y as i64;
    let x0 = ox.max(0);
    let y0 = oy.max(0);
    let x1 = (ox + overlay.width as i64).min(width as i64);
    let y1 = (oy + overlay.height as i64).min(height as i64);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }

    let ow = overlay.width as f32;
    let oh = overlay.height as f32;
    let u0 = (x0 - ox) as f32 / ow;
    let u1 = (x1 - ox) as f32 / ow;
    let v0 = (y0 - oy) as f32 / oh;
    let v1 = (y1 - oy) as f32 / oh;
    let fx0 = x0 as f32;
    let fy0 = y0 as f32;
    let fx1 = x1 as f32;
    let fy1 = y1 as f32;
    Some([
        (fx0, fy0, u0, v0),
        (fx1, fy0, u1, v0),
        (fx1, fy1, u1, v1),
        (fx0, fy1, u0, v1),
    ])
}

#[cfg(test)]
#[path = "tiles_tests.rs"]
mod tests;
