//! Shared rendering/viewer data types for mirsani foto.
//!
//! Pixel buffers are **premultiplied BGRA8** in row-major order with a packed
//! stride of `width * 4` bytes. `Frame::background` is **straight RGBA8**
//! (`[r, g, b, a]`, where `a == 0` means fully transparent for layered windows;
//! renderers premultiply it before clearing the composition target).

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageBuffer {
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA8, packed row-major (`width * height * 4` bytes).
    pub data: Vec<u8>,
}

impl ImageBuffer {
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Self {
        assert_eq!(data.len(), width as usize * height as usize * 4);
        Self { width, height, data }
    }

    pub fn filled(width: u32, height: u32, bgra: [u8; 4]) -> Self {
        let mut data = vec![0u8; width as usize * height as usize * 4];
        for px in data.chunks_exact_mut(4) {
            px.copy_from_slice(&bgra);
        }
        Self { width, height, data }
    }
}

/// Render transform for the current image.
///
/// The image center is mapped to `(client_width/2 + pan[0], client_height/2 + pan[1])`.
/// `scale` is screen pixels per source image pixel. `rotation` is clockwise
/// quarter turns (`0..=3`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewTransform {
    pub scale: f32,
    pub pan: [f32; 2],
    pub rotation: u8,
}

/// A premultiplied BGRA8 overlay patch positioned in client coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayLayer {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA8, packed (`width * height * 4` bytes).
    pub data: Vec<u8>,
}

impl OverlayLayer {
    pub fn new(x: i32, y: i32, width: u32, height: u32, data: Vec<u8>) -> Self {
        assert_eq!(data.len(), width as usize * height as usize * 4);
        Self { x, y, width, height, data }
    }
}

pub struct ImageDraw<'a> {
    pub image: &'a ImageBuffer,
    pub transform: ViewTransform,
    /// Extra opacity applied to this image draw (`0.0..=1.0`), multiplied into
    /// premultiplied source channels.
    pub opacity: f32,
}

pub struct Frame<'a> {
    pub width: u32,
    pub height: u32,
    /// Straight RGBA8 clear color. `[0, 0, 0, 0]` clears to fully transparent.
    pub background: [u8; 4],
    /// Foreground image (drawn after `previous`).
    pub image: Option<ImageDraw<'a>>,
    /// Optional previous image for slideshow transitions: drawn opaque first,
    /// then `image` is composited over it using its opacity.
    pub previous: Option<ImageDraw<'a>>,
    /// Overlay layers in draw order, premultiplied BGRA8.
    pub overlays: &'a [OverlayLayer],
    /// Optional client-space damage rectangle `(x, y, width, height)` for this
    /// repaint. `None` means the whole frame must be recomposited and presented;
    /// `Some` lets renderers update/present only that region, assuming the
    /// prior composed surface is still intact outside it.
    pub dirty: Option<(i32, i32, u32, u32)>,
}
