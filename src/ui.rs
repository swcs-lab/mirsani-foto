//! Overlay UI for mirsani foto.
//!
//! All visuals are procedural: a dark bottom toolbar (left zoom cluster, raised
//! circular play button with wing backing, right rotate/favorite/menu cluster),
//! a centered caption rendered with a built-in 5x7 bitmap font, and an optional
//! hover filmstrip. Layers are premultiplied BGRA8 and positioned in client
//! coordinates with y growing downward.

use crate::model::{ImageBuffer, OverlayLayer};
use std::sync::OnceLock;

#[cfg(windows)]
use windows::core::PCWSTR;
#[cfg(windows)]
use windows::Win32::Foundation::COLORREF;
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, SelectObject,
    SetBkMode, SetTextColor, TextOutW, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO,
    BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, FW_NORMAL, HBITMAP,
    HDC, HFONT, HGDIOBJ, OUT_TT_PRECIS, TRANSPARENT,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ZoomIn,
    ZoomOut,
    OneToOne,
    Slideshow,
    RotateCcw,
    RotateCw,
    Favorite,
    Menu,
}

/// Logical left-to-right order: left cluster, center play, right cluster.
pub const ACTION_BAR_ORDER: [Action; 8] = [
    Action::ZoomIn,
    Action::ZoomOut,
    Action::OneToOne,
    Action::Slideshow,
    Action::RotateCcw,
    Action::RotateCw,
    Action::Favorite,
    Action::Menu,
];

pub const TOOLBAR_WIDTH: u32 = 556;
pub const TOOLBAR_HEIGHT: u32 = 54;
pub const TOOLBAR_BOTTOM_MARGIN: u32 = 12;

const TOOLBAR_RADIUS: f32 = 16.0;
const TOOLBAR_SIDE_PADDING: i32 = 4;
const PILL_WIDTH: i32 = 36;
const PILL_HEIGHT: i32 = 32;
const PILL_GAP: i32 = 4;
const PILL_RADIUS: f32 = 9.0;
const RIGHT_GROUP_COUNT: usize = 4;
const PLAY_SIZE: i32 = 40;
const WING_WIDTH: i32 = 116;
const WING_HEIGHT: i32 = 36;

const FILMSTRIP_GAP: u32 = 6;
const FILMSTRIP_HEIGHT: u32 = 46;
const FILMSTRIP_PAD_X: u32 = 6;
const FILMSTRIP_PAD_Y: u32 = 5;
const FILMSTRIP_RADIUS: f32 = 11.0;
const TILE_WIDTH: u32 = 50;
const TILE_HEIGHT: u32 = 36;
const TILE_GAP: u32 = 4;
const TILE_RADIUS: f32 = 4.0;
const MAX_FILMSTRIP_TILES: usize = 8;

const CAPTION_TEXT: &str = "Welcome to mirsani foto";
/// 20x20 raster of the six-blade shutter brand logo used beside the caption.
const CAPTION_LOGO_PNG: &[u8] = include_bytes!("../assets/logo_20.png");
const CAPTION_LOGO_GAP: i32 = 6;
/// Smooth OS-font sizes (pixels per em); bitmap constants below are the fallback.
const CAPTION_SMOOTH_PX: f32 = 15.0;
const ONETOONE_SMOOTH_PX: f32 = 12.0;
/// Fixed caption patch height; keeps the caption slot geometry unchanged.
const CAPTION_PATCH_HEIGHT: u32 = 24;
const CAPTION_FONT_SCALE: f32 = 2.0;
const CAPTION_PAD: i32 = 5;
const CAPTION_GAP: u32 = 4;
const CAPTION_SHADOW_OFFSET: i32 = 1;

/// Distance from the bottom of the caption patch to the bottom of the client
/// (caption gap + filmstrip + gap + toolbar + bottom margin).
const STACK_BELOW_CAPTION: u32 =
    CAPTION_GAP + FILMSTRIP_HEIGHT + FILMSTRIP_GAP + TOOLBAR_HEIGHT + TOOLBAR_BOTTOM_MARGIN;

const SAFE_TOP_MARGIN: f32 = 44.0;
/// Caption/filmstrip/toolbar stack plus a small clearance below the image.
const SAFE_BOTTOM_RESERVED: f32 = 150.0;

/// One thumbnail entry of the hover filmstrip.
pub struct FilmstripItem<'a> {
    pub thumbnail: Option<&'a ImageBuffer>,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BarPlacement {
    x: i32,
    y: i32,
}

/// Toolbar placement in client coordinates; `None` when the fixed-width bar
/// does not fit horizontally or vertically.
fn toolbar_placement(client_w: u32, client_h: u32) -> Option<BarPlacement> {
    if client_w < TOOLBAR_WIDTH {
        return None;
    }
    let min_h = TOOLBAR_HEIGHT.checked_add(TOOLBAR_BOTTOM_MARGIN)?;
    if client_h < min_h {
        return None;
    }
    Some(BarPlacement {
        x: ((client_w - TOOLBAR_WIDTH) / 2) as i32,
        y: (client_h - min_h) as i32,
    })
}

// ---------------------------------------------------------------------------
// Public layout API
// ---------------------------------------------------------------------------

/// Area reserved for the fitted image: top-left `(x, y)` plus `(width, height)`.
///
/// At normal window sizes this leaves a 44 px top margin and reserves the full
/// bottom stack (caption, filmstrip slot, toolbar, bottom margin). On short
/// windows the top margin shrinks first, and if no room remains the height (or
/// the whole rect for zero-sized clients) is zero. All values are finite and
/// non-negative.
pub fn image_safe_rect(client_w: u32, client_h: u32) -> (f32, f32, f32, f32) {
    if client_w == 0 || client_h == 0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let w = client_w as f32;
    let h = client_h as f32;
    let side = (w * 0.025).clamp(0.0, 32.0).min(w * 0.5);
    let width = (w - 2.0 * side).max(0.0);
    let top = SAFE_TOP_MARGIN.min(h * 0.15).max(0.0);
    let height = (h - top - SAFE_BOTTOM_RESERVED).max(0.0);
    (side, top, width, height)
}

fn left_pill_rect(slot: usize) -> (i32, i32, i32, i32) {
    let x = TOOLBAR_SIDE_PADDING + slot as i32 * (PILL_WIDTH + PILL_GAP);
    let y = (TOOLBAR_HEIGHT as i32 - PILL_HEIGHT) / 2;
    (x, y, PILL_WIDTH, PILL_HEIGHT)
}

fn right_pill_rect(slot: usize) -> (i32, i32, i32, i32) {
    let cluster_w =
        RIGHT_GROUP_COUNT as i32 * PILL_WIDTH + (RIGHT_GROUP_COUNT as i32 - 1) * PILL_GAP;
    let start = TOOLBAR_WIDTH as i32 - TOOLBAR_SIDE_PADDING - cluster_w;
    let x = start + slot as i32 * (PILL_WIDTH + PILL_GAP);
    let y = (TOOLBAR_HEIGHT as i32 - PILL_HEIGHT) / 2;
    (x, y, PILL_WIDTH, PILL_HEIGHT)
}

fn play_rect() -> (i32, i32, i32, i32) {
    let x = TOOLBAR_WIDTH as i32 / 2 - PLAY_SIZE / 2;
    let y = TOOLBAR_HEIGHT as i32 / 2 - PLAY_SIZE / 2;
    (x, y, PLAY_SIZE, PLAY_SIZE)
}

/// Button rectangle relative to the toolbar's top-left corner.
fn button_local_rect(action: Action) -> (i32, i32, i32, i32) {
    match action {
        Action::ZoomIn => left_pill_rect(0),
        Action::ZoomOut => left_pill_rect(1),
        Action::OneToOne => left_pill_rect(2),
        Action::Slideshow => play_rect(),
        Action::RotateCcw => right_pill_rect(0),
        Action::RotateCw => right_pill_rect(1),
        Action::Favorite => right_pill_rect(2),
        Action::Menu => right_pill_rect(3),
    }
}

/// Client-space hit rectangle `(x, y, width, height)` of an action button.
/// Returns `None` when the toolbar does not fit in the client area.
pub fn action_rect(
    client_w: u32,
    client_h: u32,
    action: Action,
) -> Option<(i32, i32, u32, u32)> {
    let placement = toolbar_placement(client_w, client_h)?;
    let (lx, ly, lw, lh) = button_local_rect(action);
    Some((
        placement.x + lx,
        placement.y + ly,
        lw as u32,
        lh as u32,
    ))
}

/// Hit-test a client-space point against the toolbar buttons.
pub fn hit_test(client_w: u32, client_h: u32, x: i32, y: i32) -> Option<Action> {
    let placement = toolbar_placement(client_w, client_h)?;
    for action in ACTION_BAR_ORDER {
        let (lx, ly, lw, lh) = button_local_rect(action);
        let rx = placement.x + lx;
        let ry = placement.y + ly;
        if x >= rx && x < rx + lw && y >= ry && y < ry + lh {
            return Some(action);
        }
    }
    None
}

fn caption_text_width() -> f32 {
    text_width(CAPTION_TEXT, CAPTION_FONT_SCALE)
}

fn caption_patch_width() -> u32 {
    caption_texture().width
}

fn caption_patch_height() -> u32 {
    caption_texture().height
}

fn caption_patch_rect(client_w: u32, client_h: u32) -> Option<(i32, i32, u32, u32)> {
    let w = caption_patch_width();
    let h = caption_patch_height();
    if client_w < w {
        return None;
    }
    let stack_below = STACK_BELOW_CAPTION.checked_add(h)?;
    if client_h < stack_below {
        return None;
    }
    Some((
        ((client_w - w) / 2) as i32,
        (client_h - stack_below) as i32,
        w,
        h,
    ))
}

fn filmstrip_slot_top(client_h: u32) -> Option<i32> {
    let stack = TOOLBAR_BOTTOM_MARGIN
        .checked_add(TOOLBAR_HEIGHT)?
        .checked_add(FILMSTRIP_GAP)?
        .checked_add(FILMSTRIP_HEIGHT)?;
    if client_h < stack {
        return None;
    }
    Some((client_h - stack) as i32)
}

/// Client-space region that should trigger the hover filmstrip: the centered
/// bottom control area spanning the filmstrip slot, toolbar, and bottom margin.
/// Returns `None` when the toolbar does not fit.
pub fn filmstrip_hover_rect(client_w: u32, client_h: u32) -> Option<(i32, i32, u32, u32)> {
    let placement = toolbar_placement(client_w, client_h)?;
    let stack = TOOLBAR_BOTTOM_MARGIN
        .checked_add(TOOLBAR_HEIGHT)?
        .checked_add(FILMSTRIP_GAP)?
        .checked_add(FILMSTRIP_HEIGHT)?;
    let y = client_h.saturating_sub(stack) as i32;
    let height = client_h - y as u32;
    Some((placement.x, y, TOOLBAR_WIDTH, height))
}

// ---------------------------------------------------------------------------
// Overlay rendering
// ---------------------------------------------------------------------------

/// Render the bottom toolbar overlay.
///
/// Returns `None` when `opacity <= 0` (or NaN) or the fixed-width toolbar does
/// not fit in the client area. `opacity` above 1 is treated as 1.
pub fn render_action_bar(
    client_w: u32,
    client_h: u32,
    hover: Option<Action>,
    pressed: Option<Action>,
    slideshow_playing: bool,
    favorite: bool,
    opacity: f32,
) -> Option<OverlayLayer> {
    if !(opacity > 0.0) {
        return None;
    }
    let placement = toolbar_placement(client_w, client_h)?;
    let bw = TOOLBAR_WIDTH;
    let bh = TOOLBAR_HEIGHT;
    let mut data = vec![0u8; (bw as usize) * (bh as usize) * 4];

    // Translucent dark rounded toolbar with subtle vertical gradient/border.
    fill_rounded_rect_gradient(
        &mut data,
        bw,
        bh,
        0.0,
        0.0,
        bw as f32,
        bh as f32,
        TOOLBAR_RADIUS,
        premul([40, 43, 49], 196),
        premul([20, 22, 26], 214),
    );
    fill_rounded_rect_outline(
        &mut data,
        bw,
        bh,
        0.5,
        0.5,
        bw as f32 - 1.0,
        bh as f32 - 1.0,
        TOOLBAR_RADIUS - 0.5,
        1.0,
        premul([255, 255, 255], 40),
    );

    // Lighter gray wing backing behind the raised center button.
    let wing_x = (bw as i32 - WING_WIDTH) / 2;
    let wing_y = (bh as i32 - WING_HEIGHT) / 2;
    fill_rounded_rect_gradient(
        &mut data,
        bw,
        bh,
        wing_x as f32,
        wing_y as f32,
        WING_WIDTH as f32,
        WING_HEIGHT as f32,
        WING_HEIGHT as f32 / 2.0,
        premul([228, 231, 237], 96),
        premul([166, 170, 178], 76),
    );
    fill_rounded_rect_outline(
        &mut data,
        bw,
        bh,
        wing_x as f32 + 0.5,
        wing_y as f32 + 0.5,
        WING_WIDTH as f32 - 1.0,
        WING_HEIGHT as f32 - 1.0,
        WING_HEIGHT as f32 / 2.0 - 0.5,
        1.0,
        premul([255, 255, 255], 54),
    );

    // Left and right pill clusters.
    for action in [
        Action::ZoomIn,
        Action::ZoomOut,
        Action::OneToOne,
        Action::RotateCcw,
        Action::RotateCw,
        Action::Favorite,
        Action::Menu,
    ] {
        let (lx, ly, lw, lh) = button_local_rect(action);
        let hovered = hover == Some(action);
        let is_pressed = pressed == Some(action);
        let style = pill_style(action, hovered, is_pressed, favorite);
        fill_rounded_rect_gradient(
            &mut data,
            bw,
            bh,
            lx as f32,
            ly as f32,
            lw as f32,
            lh as f32,
            PILL_RADIUS,
            style.top,
            style.bottom,
        );
        fill_rounded_rect_outline(
            &mut data,
            bw,
            bh,
            lx as f32 + 0.5,
            ly as f32 + 0.5,
            lw as f32 - 1.0,
            lh as f32 - 1.0,
            PILL_RADIUS - 0.5,
            1.0,
            style.border,
        );
        draw_icon(
            &mut data,
            bw,
            bh,
            lx as f32,
            ly as f32,
            action,
            false,
            favorite,
            style.icon,
        );
    }

    // Raised center circular play/pause button.
    let (px, py, pw, ph) = play_rect();
    let play_hovered = hover == Some(Action::Slideshow);
    let play_pressed = pressed == Some(Action::Slideshow);
    let style = play_style(play_hovered, play_pressed, slideshow_playing);
    fill_rounded_rect_gradient(
        &mut data,
        bw,
        bh,
        px as f32,
        py as f32,
        pw as f32,
        ph as f32,
        pw as f32 / 2.0,
        style.top,
        style.bottom,
    );
    fill_rounded_rect_outline(
        &mut data,
        bw,
        bh,
        px as f32 + 1.0,
        py as f32 + 1.0,
        pw as f32 - 2.0,
        ph as f32 - 2.0,
        pw as f32 / 2.0 - 1.0,
        1.5,
        style.border,
    );
    draw_icon(
        &mut data,
        bw,
        bh,
        px as f32,
        py as f32,
        Action::Slideshow,
        slideshow_playing,
        false,
        style.icon,
    );

    apply_opacity(&mut data, opacity);
    Some(OverlayLayer::new(placement.x, placement.y, bw, bh, data))
}

/// Render the centered caption overlay ("Welcome to mirsani foto" with the
/// shutter logo mark) above the filmstrip slot and toolbar, with a subtle drop
/// shadow. Returns `None` when `opacity <= 0` (or NaN) or when the caption does
/// not fit in the client area.
///
/// The smooth text patch (or bitmap fallback) is built once and cached at full
/// opacity; per-frame work is limited to positioning and scaling the bytes.
pub fn render_caption(client_w: u32, client_h: u32, opacity: f32) -> Option<OverlayLayer> {
    if !(opacity > 0.0) {
        return None;
    }
    let (x, y, w, h) = caption_patch_rect(client_w, client_h)?;
    let mut data = caption_texture().data.clone();
    apply_opacity(&mut data, opacity);
    Some(OverlayLayer::new(x, y, w, h, data))
}

/// Render the hover filmstrip: a centered row of up to eight thumbnail tiles
/// above the toolbar. Items beyond eight are windowed around the selected one.
/// Returns `None` when `opacity <= 0` (or NaN), `items` is empty, or the strip
/// does not fit.
pub fn render_filmstrip(
    client_w: u32,
    client_h: u32,
    items: &[FilmstripItem<'_>],
    opacity: f32,
) -> Option<OverlayLayer> {
    if !(opacity > 0.0) || items.is_empty() {
        return None;
    }
    let strip_y = filmstrip_slot_top(client_h)?;

    let window_len = MAX_FILMSTRIP_TILES;
    let count = items.len().min(window_len);
    let selected_index = items.iter().position(|it| it.selected).unwrap_or(0);
    let start = if items.len() > window_len {
        let half = window_len / 2;
        selected_index
            .saturating_sub(half)
            .min(items.len() - window_len)
    } else {
        0
    };
    let visible = &items[start..start + count];

    let strip_w = FILMSTRIP_PAD_X * 2
        + count as u32 * TILE_WIDTH
        + count.saturating_sub(1) as u32 * TILE_GAP;
    if client_w < strip_w {
        return None;
    }
    let strip_x = ((client_w - strip_w) / 2) as i32;

    let bw = strip_w;
    let bh = FILMSTRIP_HEIGHT;
    let mut data = vec![0u8; (bw as usize) * (bh as usize) * 4];

    // Dark translucent rounded backing.
    fill_rounded_rect_gradient(
        &mut data,
        bw,
        bh,
        0.0,
        0.0,
        bw as f32,
        bh as f32,
        FILMSTRIP_RADIUS,
        premul([30, 32, 37], 205),
        premul([16, 17, 20], 216),
    );
    fill_rounded_rect_outline(
        &mut data,
        bw,
        bh,
        0.5,
        0.5,
        bw as f32 - 1.0,
        bh as f32 - 1.0,
        FILMSTRIP_RADIUS - 0.5,
        1.0,
        premul([255, 255, 255], 34),
    );

    for (slot, item) in visible.iter().enumerate() {
        let tx = (FILMSTRIP_PAD_X + slot as u32 * (TILE_WIDTH + TILE_GAP)) as f32;
        let ty = FILMSTRIP_PAD_Y as f32;

        // Placeholder / backing tile.
        let (top, bottom) = if item.selected {
            (premul([90, 96, 108], 242), premul([64, 70, 80], 244))
        } else {
            (premul([56, 59, 66], 234), premul([40, 43, 49], 238))
        };
        fill_rounded_rect_gradient(
            &mut data,
            bw,
            bh,
            tx,
            ty,
            TILE_WIDTH as f32,
            TILE_HEIGHT as f32,
            TILE_RADIUS,
            top,
            bottom,
        );

        // Scaled thumbnail, clipped to the rounded tile.
        if let Some(thumb) = item.thumbnail {
            if thumb.width > 0
                && thumb.height > 0
                && thumb.data.len() == thumb.width as usize * thumb.height as usize * 4
            {
                draw_thumbnail_cover(&mut data, bw, bh, tx, ty, thumb);
            }
        }

        // Tile border: bright/accent for the selected tile, subtle otherwise.
        if item.selected {
            fill_rounded_rect_outline(
                &mut data,
                bw,
                bh,
                tx + 1.0,
                ty + 1.0,
                TILE_WIDTH as f32 - 2.0,
                TILE_HEIGHT as f32 - 2.0,
                (TILE_RADIUS - 1.0).max(0.0),
                2.0,
                premul([250, 252, 255], 245),
            );
        } else {
            fill_rounded_rect_outline(
                &mut data,
                bw,
                bh,
                tx + 0.5,
                ty + 0.5,
                TILE_WIDTH as f32 - 1.0,
                TILE_HEIGHT as f32 - 1.0,
                (TILE_RADIUS - 0.5).max(0.0),
                1.0,
                premul([255, 255, 255], 40),
            );
        }
    }

    apply_opacity(&mut data, opacity);
    Some(OverlayLayer::new(strip_x, strip_y, bw, bh, data))
}

// ---------------------------------------------------------------------------
// Button styles (premultiplied BGRA colors)
// ---------------------------------------------------------------------------

struct ButtonStyle {
    top: [u8; 4],
    bottom: [u8; 4],
    border: [u8; 4],
    icon: [u8; 4],
}

/// Convert straight RGB + alpha into a premultiplied BGRA pixel.
fn premul(rgb: [u8; 3], alpha: u8) -> [u8; 4] {
    let scale = |c: u8| (((c as u32) * (alpha as u32) + 127) / 255) as u8;
    [scale(rgb[2]), scale(rgb[1]), scale(rgb[0]), alpha]
}

fn pill_style(
    action: Action,
    hovered: bool,
    pressed: bool,
    favorite: bool,
) -> ButtonStyle {
    if action == Action::Favorite && favorite {
        if pressed {
            ButtonStyle {
                top: premul([34, 30, 22], 232),
                bottom: premul([22, 19, 14], 234),
                border: premul([255, 214, 120], 60),
                icon: premul([255, 206, 72], 165),
            }
        } else if hovered {
            ButtonStyle {
                top: premul([142, 112, 56], 236),
                bottom: premul([92, 70, 32], 238),
                border: premul([255, 226, 150], 160),
                icon: premul([255, 220, 110], 255),
            }
        } else {
            ButtonStyle {
                top: premul([112, 88, 42], 234),
                bottom: premul([70, 54, 24], 236),
                border: premul([255, 214, 120], 120),
                icon: premul([255, 206, 72], 255),
            }
        }
    } else if pressed {
        ButtonStyle {
            top: premul([24, 26, 30], 232),
            bottom: premul([16, 18, 21], 234),
            border: premul([255, 255, 255], 26),
            icon: premul([220, 224, 232], 170),
        }
    } else if hovered {
        ButtonStyle {
            top: premul([96, 101, 112], 230),
            bottom: premul([66, 70, 79], 232),
            border: premul([255, 255, 255], 86),
            icon: premul([255, 255, 255], 255),
        }
    } else {
        ButtonStyle {
            top: premul([66, 69, 77], 216),
            bottom: premul([42, 45, 51], 222),
            border: premul([255, 255, 255], 46),
            icon: premul([246, 248, 252], 240),
        }
    }
}

fn play_style(hovered: bool, pressed: bool, playing: bool) -> ButtonStyle {
    if pressed {
        if playing {
            ButtonStyle {
                top: premul([34, 74, 138], 242),
                bottom: premul([22, 50, 98], 244),
                border: premul([255, 255, 255], 50),
                icon: premul([235, 242, 255], 190),
            }
        } else {
            ButtonStyle {
                top: premul([72, 75, 82], 240),
                bottom: premul([50, 53, 58], 242),
                border: premul([255, 255, 255], 30),
                icon: premul([225, 228, 234], 185),
            }
        }
    } else if playing {
        if hovered {
            ButtonStyle {
                top: premul([132, 194, 255], 250),
                bottom: premul([78, 150, 246], 250),
                border: premul([210, 234, 255], 170),
                icon: premul([255, 255, 255], 255),
            }
        } else {
            ButtonStyle {
                top: premul([96, 170, 255], 250),
                bottom: premul([48, 124, 232], 248),
                border: premul([190, 225, 255], 140),
                icon: premul([255, 255, 255], 255),
            }
        }
    } else if hovered {
        ButtonStyle {
            top: premul([196, 200, 208], 246),
            bottom: premul([140, 145, 154], 246),
            border: premul([255, 255, 255], 150),
            icon: premul([255, 255, 255], 255),
        }
    } else {
        ButtonStyle {
            top: premul([162, 166, 174], 244),
            bottom: premul([108, 112, 120], 244),
            border: premul([255, 255, 255], 110),
            icon: premul([255, 255, 255], 255),
        }
    }
}

fn apply_opacity(data: &mut [u8], opacity: f32) {
    let op = opacity.min(1.0);
    if op < 1.0 {
        for byte in data.iter_mut() {
            *byte = ((*byte as f32) * op).round().clamp(0.0, 255.0) as u8;
        }
    }
}

// ---------------------------------------------------------------------------
// Rasterization helpers
// ---------------------------------------------------------------------------

/// Source-over blend of a premultiplied BGRA pixel scaled by `coverage`.
fn blend_pixel(
    buf: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    x: i32,
    y: i32,
    src: [u8; 4],
    coverage: f32,
) {
    if x < 0 || y < 0 || x as usize >= buf_w || y as usize >= buf_h {
        return;
    }
    let cov = coverage.clamp(0.0, 1.0);
    if cov <= 0.0 {
        return;
    }
    let idx = (y as usize * buf_w + x as usize) * 4;
    let scale = |c: u8| (c as f32 * cov).round().clamp(0.0, 255.0) as u32;
    let s = [scale(src[0]), scale(src[1]), scale(src[2]), scale(src[3])];
    let inv = 255 - s[3];

    let d0 = buf[idx] as u32;
    let d1 = buf[idx + 1] as u32;
    let d2 = buf[idx + 2] as u32;
    let d3 = buf[idx + 3] as u32;
    let blend = |sc: u32, dc: u32| -> u8 { ((sc * 255 + dc * inv + 127) / 255).min(255) as u8 };
    buf[idx] = blend(s[0], d0);
    buf[idx + 1] = blend(s[1], d1);
    buf[idx + 2] = blend(s[2], d2);
    buf[idx + 3] = blend(s[3], d3);
}

fn lerp_premul(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        ((x as f32) * (1.0 - t) + (y as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]), mix(a[3], b[3])]
}

/// Signed-distance coverage of an anti-aliased rounded rectangle.
fn rounded_rect_coverage(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, radius: f32) -> f32 {
    let hx = w * 0.5;
    let hy = h * 0.5;
    let cx = x + hx;
    let cy = y + hy;
    let rad = radius.max(0.0).min(hx).min(hy);
    let qx = (px - cx).abs() - (hx - rad);
    let qy = (py - cy).abs() - (hy - rad);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    let dist = outside + inside - rad;
    (0.5 - dist).clamp(0.0, 1.0)
}

#[allow(clippy::too_many_arguments)]
fn fill_rounded_rect_gradient(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    top: [u8; 4],
    bottom: [u8; 4],
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let x0 = (x.floor() as i32).max(0);
    let y0 = (y.floor() as i32).max(0);
    let x1 = ((x + w).ceil() as i32).min(bw as i32);
    let y1 = ((y + h).ceil() as i32).min(bh as i32);
    for py in y0..y1 {
        let t = ((py as f32 + 0.5 - y) / h).clamp(0.0, 1.0);
        let color = lerp_premul(top, bottom, t);
        for px in x0..x1 {
            let cov = rounded_rect_coverage(px as f32 + 0.5, py as f32 + 0.5, x, y, w, h, radius);
            if cov > 0.0 {
                blend_pixel(buf, bw as usize, bh as usize, px, py, color, cov);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rounded_rect_outline(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    thickness: f32,
    color: [u8; 4],
) {
    if w <= 0.0 || h <= 0.0 || thickness <= 0.0 {
        return;
    }
    let x0 = (x.floor() as i32).max(0);
    let y0 = (y.floor() as i32).max(0);
    let x1 = ((x + w).ceil() as i32).min(bw as i32);
    let y1 = ((y + h).ceil() as i32).min(bh as i32);
    let t = thickness;
    for py in y0..y1 {
        for px in x0..x1 {
            let cx = px as f32 + 0.5;
            let cy = py as f32 + 0.5;
            let outer = rounded_rect_coverage(cx, cy, x, y, w, h, radius);
            if outer <= 0.0 {
                continue;
            }
            let inner = if w > 2.0 * t && h > 2.0 * t {
                rounded_rect_coverage(
                    cx,
                    cy,
                    x + t,
                    y + t,
                    w - 2.0 * t,
                    h - 2.0 * t,
                    (radius - t).max(0.0),
                )
            } else {
                0.0
            };
            let cov = (outer - inner).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(buf, bw as usize, bh as usize, px, py, color, cov);
            }
        }
    }
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

/// Fill an axis-aligned rectangle with fractional edges (pixel-area coverage).
#[allow(clippy::too_many_arguments)]
fn fill_rect(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: [u8; 4],
) {
    let ix0 = x0.floor() as i32;
    let iy0 = y0.floor() as i32;
    let ix1 = x1.ceil() as i32;
    let iy1 = y1.ceil() as i32;
    for py in iy0..iy1 {
        let cov_y = overlap(py as f32, py as f32 + 1.0, y0, y1);
        if cov_y <= 0.0 {
            continue;
        }
        for px in ix0..ix1 {
            let cov = overlap(px as f32, px as f32 + 1.0, x0, x1) * cov_y;
            if cov > 0.0 {
                blend_pixel(buf, bw as usize, bh as usize, px, py, color, cov);
            }
        }
    }
}

fn edge(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    (px - a.0) * (b.1 - a.1) - (py - a.1) * (b.0 - a.0)
}

fn point_in_triangle(px: f32, py: f32, a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let d1 = edge(px, py, a, b);
    let d2 = edge(px, py, b, c);
    let d3 = edge(px, py, c, a);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

/// Fill a triangle using 2x2 sub-pixel coverage.
#[allow(clippy::too_many_arguments)]
fn fill_triangle(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    color: [u8; 4],
) {
    let ix0 = a.0.min(b.0).min(c.0).floor() as i32;
    let iy0 = a.1.min(b.1).min(c.1).floor() as i32;
    let ix1 = a.0.max(b.0).max(c.0).ceil() as i32;
    let iy1 = a.1.max(b.1).max(c.1).ceil() as i32;
    const SUB: [f32; 2] = [0.25, 0.75];
    for py in iy0..iy1 {
        for px in ix0..ix1 {
            let mut hits = 0u32;
            for &oy in &SUB {
                for &ox in &SUB {
                    if point_in_triangle(px as f32 + ox, py as f32 + oy, a, b, c) {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                blend_pixel(
                    buf,
                    bw as usize,
                    bh as usize,
                    px,
                    py,
                    color,
                    hits as f32 / 4.0,
                );
            }
        }
    }
}

fn point_in_polygon(px: f32, py: f32, pts: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = pts.len().saturating_sub(1);
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Fill `outer` polygon minus optional `inner` hole with 3x3 sub-pixel coverage.
fn fill_polygon_difference(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    outer: &[(f32, f32)],
    inner: Option<&[(f32, f32)]>,
    color: [u8; 4],
) {
    if outer.is_empty() {
        return;
    }
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for &(x, y) in outer {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    let ix0 = min_x.floor() as i32;
    let iy0 = min_y.floor() as i32;
    let ix1 = max_x.ceil() as i32;
    let iy1 = max_y.ceil() as i32;
    const SUB: [f32; 3] = [1.0 / 6.0, 0.5, 5.0 / 6.0];
    for py in iy0..iy1 {
        for px in ix0..ix1 {
            let mut outer_hits = 0u32;
            let mut inner_hits = 0u32;
            for &oy in &SUB {
                for &ox in &SUB {
                    let sx = px as f32 + ox;
                    let sy = py as f32 + oy;
                    if point_in_polygon(sx, sy, outer) {
                        outer_hits += 1;
                    }
                    if let Some(hole) = inner {
                        if point_in_polygon(sx, sy, hole) {
                            inner_hits += 1;
                        }
                    }
                }
            }
            let cov = outer_hits.saturating_sub(inner_hits) as f32 / 9.0;
            if cov > 0.0 {
                blend_pixel(buf, bw as usize, bh as usize, px, py, color, cov);
            }
        }
    }
}

/// Fill a circular arc band from `start_deg` to `end_deg` (clockwise on
/// screen, 0 deg = +x, 90 deg = +y) with a soft radial edge.
#[allow(clippy::too_many_arguments)]
fn fill_arc(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    thickness: f32,
    start_deg: f32,
    end_deg: f32,
    color: [u8; 4],
) {
    let half_t = thickness * 0.5;
    let reach = radius + half_t + 1.0;
    let ix0 = (cx - reach).floor() as i32;
    let iy0 = (cy - reach).floor() as i32;
    let ix1 = (cx + reach).ceil() as i32;
    let iy1 = (cy + reach).ceil() as i32;
    for py in iy0..iy1 {
        for px in ix0..ix1 {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let r = (dx * dx + dy * dy).sqrt();
            let radial = (half_t + 0.5 - (r - radius).abs()).clamp(0.0, 1.0);
            if radial <= 0.0 {
                continue;
            }
            let mut angle = dy.atan2(dx).to_degrees();
            if angle < 0.0 {
                angle += 360.0;
            }
            if angle < start_deg || angle > end_deg {
                continue;
            }
            blend_pixel(buf, bw as usize, bh as usize, px, py, color, radial);
        }
    }
}

// ---------------------------------------------------------------------------
// Built-in 5x7 bitmap font
// ---------------------------------------------------------------------------

/// 5x7 glyph rows; bit 4 is the leftmost column. Covers space, A-Z, a-z,
/// 0-9, ':', '.', and '-'; anything else falls back to '?'.
fn glyph(ch: char) -> [u8; 7] {
    match ch {
        ' ' => [0; 7],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        'a' => [0, 0, 0b01110, 0b00001, 0b01111, 0b10001, 0b01111],
        'b' => [0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b11110],
        'c' => [0, 0, 0b01110, 0b10001, 0b10000, 0b10001, 0b01110],
        'd' => [0b00001, 0b00001, 0b01111, 0b10001, 0b10001, 0b10001, 0b01111],
        'e' => [0, 0, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110],
        'f' => [0b00110, 0b01001, 0b01000, 0b11100, 0b01000, 0b01000, 0b01000],
        'g' => [0, 0, 0b01111, 0b10001, 0b10001, 0b01111, 0b00001],
        'h' => [0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b10001],
        'i' => [0b00100, 0, 0b01100, 0b00100, 0b00100, 0b00100, 0b01110],
        'j' => [0b00010, 0, 0b00110, 0b00010, 0b00010, 0b10010, 0b01100],
        'k' => [0b10000, 0b10000, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010],
        'l' => [0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'm' => [0, 0, 0b11010, 0b10101, 0b10101, 0b10101, 0b10101],
        'n' => [0, 0, 0b11110, 0b10001, 0b10001, 0b10001, 0b10001],
        'o' => [0, 0, 0b01110, 0b10001, 0b10001, 0b10001, 0b01110],
        'p' => [0, 0, 0b11110, 0b10001, 0b10001, 0b11110, 0b10000],
        'q' => [0, 0, 0b01111, 0b10001, 0b10001, 0b01111, 0b00001],
        'r' => [0, 0, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000],
        's' => [0, 0, 0b01111, 0b10000, 0b01110, 0b00001, 0b11110],
        't' => [0b00100, 0b00100, 0b01110, 0b00100, 0b00100, 0b00100, 0b00110],
        'u' => [0, 0, 0b10001, 0b10001, 0b10001, 0b10011, 0b01101],
        'v' => [0, 0, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'w' => [0, 0, 0b10001, 0b10001, 0b10101, 0b10101, 0b01010],
        'x' => [0, 0, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001],
        'y' => [0, 0, 0b10001, 0b10001, 0b10001, 0b01111, 0b00001],
        'z' => [0, 0, 0b11111, 0b00010, 0b00100, 0b01000, 0b11111],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        ':' => [0, 0b00100, 0b00100, 0, 0b00100, 0b00100, 0],
        '.' => [0, 0, 0, 0, 0, 0b00100, 0b00100],
        '-' => [0, 0, 0, 0b01110, 0, 0, 0],
        _ => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0, 0b00100],
    }
}

fn text_width(text: &str, scale: f32) -> f32 {
    let n = text.chars().count();
    if n == 0 {
        0.0
    } else {
        (n as f32 * 6.0 - 1.0) * scale
    }
}

fn text_height(scale: f32) -> f32 {
    7.0 * scale
}

/// Draw bitmap text with its top-left at `(x, y)`. Each glyph is a 5x7 cell
/// with a one-cell gap, scaled by `scale`.
#[allow(clippy::too_many_arguments)]
fn draw_text(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    x: f32,
    y: f32,
    text: &str,
    scale: f32,
    color: [u8; 4],
) {
    let mut pen_x = x;
    let advance = 6.0 * scale;
    for ch in text.chars() {
        let rows = glyph(ch);
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..5u8 {
                if bits & (1 << (4 - col)) != 0 {
                    let px = pen_x + col as f32 * scale;
                    let py = y + row as f32 * scale;
                    fill_rect(buf, bw, bh, px, py, px + scale, py + scale, color);
                }
            }
        }
        pen_x += advance;
    }
}

// ---------------------------------------------------------------------------
// OS-installed font rendering via Windows GDI (fast, no TTF parsing)
// ---------------------------------------------------------------------------

/// One grayscale coverage mask cropped to the ink of a rendered string.
struct GdiMask {
    width: i32,
    height: i32,
    coverage: Vec<u8>,
}

/// Owns GDI objects for one offscreen text render and restores/deletes them
/// when dropped, including on early returns.
#[cfg(windows)]
struct GdiState {
    hdc: HDC,
    hbmp: HBITMAP,
    hfont: HFONT,
    old_bmp: HGDIOBJ,
    old_font: HGDIOBJ,
}

#[cfg(windows)]
impl Drop for GdiState {
    fn drop(&mut self) {
        unsafe {
            if !self.old_font.0.is_null() {
                SelectObject(self.hdc, self.old_font);
            }
            if !self.old_bmp.0.is_null() {
                SelectObject(self.hdc, self.old_bmp);
            }
            if !self.hfont.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(self.hfont.0));
            }
            if !self.hbmp.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(self.hbmp.0));
            }
            if !self.hdc.0.is_null() {
                let _ = DeleteDC(self.hdc);
            }
        }
    }
}

/// Render white text on a black top-down 32bpp DIB with grayscale
/// antialiasing and return the raw luminance/coverage buffer
/// (`canvas_w * canvas_h` bytes, row-major).
#[cfg(windows)]
fn gdi_text_luminance(
    text_wide: &[u16],
    px_height: i32,
    canvas_w: i32,
    canvas_h: i32,
    face_wide: &[u16],
) -> Option<Vec<u8>> {
    if text_wide.is_empty()
        || px_height <= 0
        || canvas_w <= 0
        || canvas_h <= 0
        || face_wide.is_empty()
    {
        return None;
    }
    let pixel_count = (canvas_w as usize).checked_mul(canvas_h as usize)?;
    let byte_count = pixel_count.checked_mul(4)?;
    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.0.is_null() {
            return None;
        }
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: canvas_w,
            biHeight: -canvas_h, // negative height => top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: byte_count as u32,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let hbmp = match CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(b) => b,
            Err(_) => {
                let _ = DeleteDC(hdc);
                return None;
            }
        };
        if hbmp.0.is_null() || bits.is_null() {
            if !hbmp.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(hbmp.0));
            }
            let _ = DeleteDC(hdc);
            return None;
        }
        let old_bmp = SelectObject(hdc, HGDIOBJ(hbmp.0));
        if old_bmp.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            let _ = DeleteDC(hdc);
            return None;
        }
        let hfont = CreateFontW(
            px_height,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_TT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            PCWSTR(face_wide.as_ptr()),
        );
        if hfont.0.is_null() {
            SelectObject(hdc, old_bmp);
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            let _ = DeleteDC(hdc);
            return None;
        }
        let old_font = SelectObject(hdc, HGDIOBJ(hfont.0));
        if old_font.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(hfont.0));
            SelectObject(hdc, old_bmp);
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            let _ = DeleteDC(hdc);
            return None;
        }
        let state = GdiState {
            hdc,
            hbmp,
            hfont,
            old_bmp,
            old_font,
        };
        // DIB memory is zeroed by the OS; clear explicitly and draw white
        // antialiased text on black with a transparent background mode so
        // pixel luminance is pure glyph coverage (no colored ClearType).
        std::ptr::write_bytes(bits as *mut u8, 0, byte_count);
        SetBkMode(state.hdc, TRANSPARENT);
        SetTextColor(state.hdc, COLORREF(0x00FF_FFFF));
        let _ = TextOutW(state.hdc, 0, 0, text_wide);
        let pixels = std::slice::from_raw_parts(bits as *const u8, byte_count);
        let mut coverage = vec![0u8; pixel_count];
        for (i, px) in pixels.chunks_exact(4).enumerate() {
            // 32bpp BI_RGB layout is B, G, R, unused. With grayscale AA all
            // three color channels match; max keeps coverage clean even if a
            // face ever falls back to subpixel rendering.
            coverage[i] = px[0].max(px[1]).max(px[2]);
        }
        drop(state);
        Some(coverage)
    }
}

#[cfg(not(windows))]
fn gdi_text_luminance(
    _text_wide: &[u16],
    _px_height: i32,
    _canvas_w: i32,
    _canvas_h: i32,
    _face_wide: &[u16],
) -> Option<Vec<u8>> {
    None
}

/// Crop a raw luminance buffer to the tight bounding box of nonzero pixels.
fn crop_gdi_mask(coverage: Vec<u8>, w: i32, h: i32) -> Option<GdiMask> {
    if w <= 0 || h <= 0 || coverage.len() != (w as usize).checked_mul(h as usize)? {
        return None;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, -1, -1);
    for y in 0..h {
        for x in 0..w {
            if coverage[(y * w + x) as usize] > 0 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if max_x < min_x || max_y < min_y {
        return None;
    }
    let cw = max_x - min_x + 1;
    let ch = max_y - min_y + 1;
    let mut cropped = vec![0u8; (cw as usize) * (ch as usize)];
    for y in 0..ch {
        let src = ((min_y + y) * w + min_x) as usize;
        let dst = (y * cw) as usize;
        cropped[dst..dst + cw as usize].copy_from_slice(&coverage[src..src + cw as usize]);
    }
    Some(GdiMask {
        width: cw,
        height: ch,
        coverage: cropped,
    })
}

/// Render `text` at `px_height` with the OS UI font (Segoe UI, then Arial) and
/// return an antialiased coverage mask cropped to the ink. GDI substitutes a
/// default face if a named family is unavailable. Returns `None` on failure so
/// callers can use the 5x7 bitmap fallback.
fn gdi_text_mask(text: &str, px_height: i32) -> Option<GdiMask> {
    if text.is_empty() || px_height <= 0 {
        return None;
    }
    let char_count = text.chars().count() as i32;
    // Generous offscreen canvas; the result is cropped to ink afterwards.
    let canvas_w = (px_height * char_count * 5 / 4 + 64).clamp(64, 4096);
    let canvas_h = (px_height * 3 + 8).clamp(32, 256);
    let wide: Vec<u16> = text.encode_utf16().collect();
    for face in ["Segoe UI", "Arial"] {
        let face_wide: Vec<u16> = face.encode_utf16().chain(std::iter::once(0)).collect();
        if let Some(raw) = gdi_text_luminance(&wide, px_height, canvas_w, canvas_h, &face_wide) {
            if let Some(mask) = crop_gdi_mask(raw, canvas_w, canvas_h) {
                return Some(mask);
            }
        }
    }
    None
}

/// Cached, fully opaque caption patch (premultiplied BGRA8).
struct CaptionTexture {
    width: u32,
    height: u32,
    data: Vec<u8>,
    /// True when rendered with the OS font; false for the bitmap fallback.
    #[allow(dead_code)] // inspected by tests/diagnostics
    smooth: bool,
}

/// Premultiplied BGRA8 pixels of the brand shutter logo for the caption.
struct CaptionLogo {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

fn load_caption_logo() -> Option<CaptionLogo> {
    let decoder = png::Decoder::new(std::io::Cursor::new(CAPTION_LOGO_PNG));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    if w == 0 || h == 0 || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let channels = match info.color_type {
        png::ColorType::Rgba => 4usize,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        _ => return None,
    };
    let bytes = &buf[..info.buffer_size()];
    if bytes.len() < (w as usize) * (h as usize) * channels {
        return None;
    }
    let mut data = vec![0u8; (w as usize) * (h as usize) * 4];
    for i in 0..(w as usize) * (h as usize) {
        let (r, g, b, a) = match info.color_type {
            png::ColorType::Rgba => (
                bytes[i * 4],
                bytes[i * 4 + 1],
                bytes[i * 4 + 2],
                bytes[i * 4 + 3],
            ),
            png::ColorType::Rgb => (bytes[i * 3], bytes[i * 3 + 1], bytes[i * 3 + 2], 255),
            png::ColorType::GrayscaleAlpha => {
                let gray = bytes[i * 2];
                (gray, gray, gray, bytes[i * 2 + 1])
            }
            png::ColorType::Grayscale => {
                let gray = bytes[i];
                (gray, gray, gray, 255)
            }
            _ => return None,
        };
        let premul = |c: u8| -> u8 { ((c as u16 * a as u16 + 127) / 255) as u8 };
        data[i * 4] = premul(b);
        data[i * 4 + 1] = premul(g);
        data[i * 4 + 2] = premul(r);
        data[i * 4 + 3] = a;
    }
    Some(CaptionLogo {
        width: w,
        height: h,
        data,
    })
}

fn caption_logo() -> Option<&'static CaptionLogo> {
    static CACHE: OnceLock<Option<CaptionLogo>> = OnceLock::new();
    CACHE
        .get_or_init(load_caption_logo)
        .as_ref()
}

fn caption_logo_layout(logo: Option<&CaptionLogo>) -> (i32, i32) {
    match logo {
        Some(l) => (l.width as i32, CAPTION_LOGO_GAP),
        None => (0, 0),
    }
}

/// Composite the shutter logo and its soft drop shadow into the caption patch.
fn compose_caption_logo(
    data: &mut [u8],
    w: u32,
    h: u32,
    logo: &CaptionLogo,
    shadow: i32,
) {
    let origin_x = CAPTION_PAD;
    let origin_y = ((h as i32 - logo.height as i32) / 2).max(0);
    let shadow_color = premul([0, 0, 0], 150);
    for y in 0..logo.height as i32 {
        for x in 0..logo.width as i32 {
            let idx = ((y as u32 * logo.width + x as u32) * 4) as usize;
            let alpha = logo.data[idx + 3];
            if alpha == 0 {
                continue;
            }
            let shadow_cov = (alpha as f32 / 255.0) * (150.0 / 255.0);
            blend_pixel(
                data,
                w as usize,
                h as usize,
                origin_x + x + shadow,
                origin_y + y + shadow,
                shadow_color,
                shadow_cov,
            );
        }
    }
    for y in 0..logo.height as i32 {
        for x in 0..logo.width as i32 {
            let idx = ((y as u32 * logo.width + x as u32) * 4) as usize;
            let alpha = logo.data[idx + 3];
            if alpha == 0 {
                continue;
            }
            let px = [
                logo.data[idx],
                logo.data[idx + 1],
                logo.data[idx + 2],
                alpha,
            ];
            blend_pixel(
                data,
                w as usize,
                h as usize,
                origin_x + x,
                origin_y + y,
                px,
                1.0,
            );
        }
    }
}

/// The caption text is static, so its patch is built once on first use and
/// reused for every frame/client size. Placement is recomputed per call.
fn caption_texture() -> &'static CaptionTexture {
    static CACHE: OnceLock<CaptionTexture> = OnceLock::new();
    CACHE.get_or_init(|| build_smooth_caption().unwrap_or_else(build_bitmap_caption))
}

/// Composite a glyph coverage mask into premultiplied BGRA8: dark drop shadow
/// offset down-right first, then white glyphs over it.
fn compose_caption_from_mask(mask: &[u8], w: u32, h: u32, shadow: i32) -> Vec<u8> {
    let mut data = vec![0u8; (w as usize) * (h as usize) * 4];
    let shadow_color = premul([0, 0, 0], 150);
    let fill_color = premul([250, 250, 252], 245);
    for my in 0..h as i32 {
        for mx in 0..w as i32 {
            let cov = mask[(my as u32 * w + mx as u32) as usize];
            if cov == 0 {
                continue;
            }
            let sx = mx + shadow;
            let sy = my + shadow;
            if sx < w as i32 && sy < h as i32 {
                blend_pixel(
                    &mut data,
                    w as usize,
                    h as usize,
                    sx,
                    sy,
                    shadow_color,
                    cov as f32 / 255.0,
                );
            }
        }
    }
    for my in 0..h as i32 {
        for mx in 0..w as i32 {
            let cov = mask[(my as u32 * w + mx as u32) as usize];
            if cov == 0 {
                continue;
            }
            blend_pixel(
                &mut data,
                w as usize,
                h as usize,
                mx,
                my,
                fill_color,
                cov as f32 / 255.0,
            );
        }
    }
    data
}

fn build_smooth_caption() -> Option<CaptionTexture> {
    let mask = gdi_text_mask(CAPTION_TEXT, CAPTION_SMOOTH_PX as i32)?;
    let ink_w = mask.width;
    let ink_h = mask.height;
    if ink_w <= 0 || ink_h <= 0 {
        return None;
    }
    let logo = caption_logo();
    let (logo_w, logo_gap) = caption_logo_layout(logo);
    let shadow = CAPTION_SHADOW_OFFSET;
    // [pad][logo][gap][text ink][shadow][pad] keeps the combined mark + text
    // group centered in the patch; the slot height stays unchanged.
    let w = logo_w + logo_gap + ink_w + 2 * CAPTION_PAD + shadow;
    let h = CAPTION_PATCH_HEIGHT as i32;
    if w <= 0 || h <= 0 {
        return None;
    }

    let mut canvas = vec![0u8; (w as usize) * (h as usize)];
    // Left padding for the logo + ink with the shadow allowance on the right;
    // center the text ink box vertically and keep a clear border row.
    let origin_x = CAPTION_PAD + logo_w + logo_gap;
    let max_y = (h - ink_h - shadow - 1).max(0);
    let origin_y = ((h as f32 * 0.5) - ((ink_h + shadow) as f32 * 0.5))
        .round()
        .clamp(0.0, max_y as f32) as i32;
    for row in 0..ink_h {
        let cy = origin_y + row;
        if cy < 0 || cy >= h {
            continue;
        }
        for col in 0..ink_w {
            let cx = origin_x + col;
            if cx < 0 || cx >= w {
                continue;
            }
            canvas[(cy * w + cx) as usize] = mask.coverage[(row * ink_w + col) as usize];
        }
    }
    if !canvas.iter().any(|&c| c > 0) && logo.is_none() {
        return None;
    }
    let mut data = compose_caption_from_mask(&canvas, w as u32, h as u32, shadow);
    if let Some(logo) = logo {
        compose_caption_logo(&mut data, w as u32, h as u32, logo, shadow);
    }
    Some(CaptionTexture {
        width: w as u32,
        height: h as u32,
        data,
        smooth: true,
    })
}

/// Built-in 5x7 bitmap fallback used when no usable OS font is available.
fn build_bitmap_caption() -> CaptionTexture {
    let logo = caption_logo();
    let (logo_w, logo_gap) = caption_logo_layout(logo);
    let w = (caption_text_width().round() as i32 + 2 * CAPTION_PAD + logo_w + logo_gap) as u32;
    let h = text_height(CAPTION_FONT_SCALE).round() as u32 + 2 * CAPTION_PAD as u32;
    let mut data = vec![0u8; (w as usize) * (h as usize) * 4];
    let text_x = (CAPTION_PAD + logo_w + logo_gap) as f32;
    let text_y = CAPTION_PAD as f32;
    draw_text(
        &mut data,
        w,
        h,
        text_x + CAPTION_SHADOW_OFFSET as f32,
        text_y + CAPTION_SHADOW_OFFSET as f32,
        CAPTION_TEXT,
        CAPTION_FONT_SCALE,
        premul([0, 0, 0], 150),
    );
    draw_text(
        &mut data,
        w,
        h,
        text_x,
        text_y,
        CAPTION_TEXT,
        CAPTION_FONT_SCALE,
        premul([250, 250, 252], 245),
    );
    if let Some(logo) = logo {
        compose_caption_logo(&mut data, w, h, logo, CAPTION_SHADOW_OFFSET);
    }
    CaptionTexture {
        width: w,
        height: h,
        data,
        smooth: false,
    }
}

/// Cached coverage mask for the small "1:1" label, in pill-local coordinates
/// (36x32), tinted with the current icon color when drawn.
struct LabelMask {
    width: u32,
    height: u32,
    mask: Vec<u8>,
}

fn smooth_label_mask() -> Option<&'static LabelMask> {
    static CACHE: OnceLock<Option<LabelMask>> = OnceLock::new();
    CACHE.get_or_init(build_label_mask).as_ref()
}

fn build_label_mask() -> Option<LabelMask> {
    let mask = gdi_text_mask("1:1", ONETOONE_SMOOTH_PX as i32)?;
    let w = PILL_WIDTH;
    let h = PILL_HEIGHT;
    let ink_w = mask.width;
    let ink_h = mask.height;
    if ink_w <= 0 || ink_h <= 0 || ink_w > w || ink_h > h {
        return None;
    }
    let mut canvas = vec![0u8; (w * h) as usize];
    let origin_x = (w - ink_w) / 2;
    let origin_y = (h - ink_h) / 2;
    for row in 0..ink_h {
        for col in 0..ink_w {
            canvas[((origin_y + row) * w + origin_x + col) as usize] =
                mask.coverage[(row * ink_w + col) as usize];
        }
    }
    if !canvas.iter().any(|&c| c > 0) {
        return None;
    }
    Some(LabelMask {
        width: w as u32,
        height: h as u32,
        mask: canvas,
    })
}

fn draw_label_mask_tinted(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    ox: f32,
    oy: f32,
    label: &LabelMask,
    color: [u8; 4],
) {
    let origin_x = ox.round() as i32;
    let origin_y = oy.round() as i32;
    for my in 0..label.height {
        for mx in 0..label.width {
            let cov = label.mask[(my * label.width + mx) as usize];
            if cov == 0 {
                continue;
            }
            blend_pixel(
                buf,
                bw as usize,
                bh as usize,
                origin_x + mx as i32,
                origin_y + my as i32,
                color,
                cov as f32 / 255.0,
            );
        }
    }
}

/// Built-in bitmap "1:1" label used when no usable OS font is available.
fn draw_one_to_one_bitmap(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    ox: f32,
    oy: f32,
    color: [u8; 4],
) {
    let scale = 1.5;
    let label = "1:1";
    let w = text_width(label, scale);
    let h = text_height(scale);
    draw_text(
        buf,
        bw,
        bh,
        ox + 18.0 - w * 0.5,
        oy + 16.0 - h * 0.5,
        label,
        scale,
        color,
    );
}

// ---------------------------------------------------------------------------
// Icons (own geometry; pill icons live in a 36x32 box, the center play button
// icon lives in a 40x40 box)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn draw_icon(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    ox: f32,
    oy: f32,
    action: Action,
    slideshow_playing: bool,
    favorite: bool,
    color: [u8; 4],
) {
    match action {
        Action::ZoomIn => {
            // Plus: horizontal and vertical bars.
            fill_rect(buf, bw, bh, ox + 10.0, oy + 14.9, ox + 26.0, oy + 17.1, color);
            fill_rect(buf, bw, bh, ox + 16.9, oy + 8.0, ox + 19.1, oy + 24.0, color);
        }
        Action::ZoomOut => {
            // Minus: horizontal bar.
            fill_rect(buf, bw, bh, ox + 10.0, oy + 14.9, ox + 26.0, oy + 17.1, color);
        }
        Action::OneToOne => {
            // "1:1" label centered in the pill: smooth OS-font mask when
            // available, otherwise the built-in bitmap label.
            if let Some(label) = smooth_label_mask() {
                draw_label_mask_tinted(buf, bw, bh, ox, oy, label, color);
            } else {
                draw_one_to_one_bitmap(buf, bw, bh, ox, oy, color);
            }
        }
        Action::RotateCcw => {
            draw_rotate_icon(buf, bw, bh, ox, oy, false, color);
        }
        Action::RotateCw => {
            draw_rotate_icon(buf, bw, bh, ox, oy, true, color);
        }
        Action::Favorite => {
            let cx = ox + 18.0;
            let cy = oy + 16.0;
            let outer = star_points(cx, cy, 10.0, 4.2);
            if favorite {
                fill_polygon_difference(buf, bw, bh, &outer, None, color);
            } else {
                let hole = star_points(cx, cy, 5.6, 2.35);
                fill_polygon_difference(buf, bw, bh, &outer, Some(&hole), color);
            }
        }
        Action::Menu => {
            // Down-pointing caret triangle.
            fill_triangle(
                buf,
                bw,
                bh,
                (ox + 11.0, oy + 12.5),
                (ox + 25.0, oy + 12.5),
                (ox + 18.0, oy + 20.5),
                color,
            );
        }
        Action::Slideshow => {
            // Center box is 40x40 with the icon centered at (20, 20).
            if slideshow_playing {
                // Pause bars.
                fill_rect(buf, bw, bh, ox + 13.5, oy + 11.5, ox + 17.2, oy + 28.5, color);
                fill_rect(buf, bw, bh, ox + 22.8, oy + 11.5, ox + 26.5, oy + 28.5, color);
            } else {
                // Play triangle.
                fill_triangle(
                    buf,
                    bw,
                    bh,
                    (ox + 15.0, oy + 11.5),
                    (ox + 15.0, oy + 28.5),
                    (ox + 29.0, oy + 20.0),
                    color,
                );
            }
        }
    }
}

/// Circular rotation arrow inside a 36x32 pill: an open arc with a gap on the
/// right and an arrowhead showing the direction of rotation.
fn draw_rotate_icon(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    ox: f32,
    oy: f32,
    clockwise: bool,
    color: [u8; 4],
) {
    let cx = ox + 18.0;
    let cy = oy + 16.0;
    let radius = 6.8;
    let thickness = 2.4;
    fill_arc(buf, bw, bh, cx, cy, radius, thickness, 40.0, 320.0, color);

    let (angle_deg, increasing) = if clockwise {
        (320.0_f32, true)
    } else {
        (40.0_f32, false)
    };
    let angle = angle_deg.to_radians();
    let px = cx + radius * angle.cos();
    let py = cy + radius * angle.sin();
    // Tangent in the direction of travel: increasing screen angle is
    // clockwise; decreasing is counter-clockwise.
    let (tx, ty) = if increasing {
        (-angle.sin(), angle.cos())
    } else {
        (angle.sin(), -angle.cos())
    };
    let (nx, ny) = (-ty, tx);
    fill_triangle(
        buf,
        bw,
        bh,
        (px + tx * 4.4, py + ty * 4.4),
        (px + nx * 3.4, py + ny * 3.4),
        (px - nx * 3.4, py - ny * 3.4),
        color,
    );
}

/// Ten alternating outer/inner vertices of a five-pointed star, top point up.
fn star_points(cx: f32, cy: f32, outer: f32, inner: f32) -> Vec<(f32, f32)> {
    let mut pts = Vec::with_capacity(10);
    for k in 0..10 {
        let angle =
            -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
        let r = if k % 2 == 0 { outer } else { inner };
        pts.push((cx + r * angle.cos(), cy + r * angle.sin()));
    }
    pts
}

// ---------------------------------------------------------------------------
// Thumbnail scaling for the filmstrip
// ---------------------------------------------------------------------------

/// Draw `thumb` into a tile using aspect-fill (center crop) with bilinear
/// filtering, clipped to the tile's rounded rectangle.
fn draw_thumbnail_cover(
    buf: &mut [u8],
    bw: u32,
    bh: u32,
    tx: f32,
    ty: f32,
    thumb: &ImageBuffer,
) {
    let tw = thumb.width as f32;
    let th = thumb.height as f32;
    let dw = TILE_WIDTH as f32;
    let dh = TILE_HEIGHT as f32;
    let scale = (dw / tw).max(dh / th);
    let src_x0 = (tw - dw / scale) * 0.5;
    let src_y0 = (th - dh / scale) * 0.5;
    for py in 0..TILE_HEIGHT {
        for px in 0..TILE_WIDTH {
            let cov = rounded_rect_coverage(
                tx + px as f32 + 0.5,
                ty + py as f32 + 0.5,
                tx,
                ty,
                dw,
                dh,
                TILE_RADIUS,
            );
            if cov <= 0.0 {
                continue;
            }
            let u = src_x0 + (px as f32 + 0.5) / scale - 0.5;
            let v = src_y0 + (py as f32 + 0.5) / scale - 0.5;
            let sample = sample_bilinear(thumb, u, v);
            blend_pixel(
                buf,
                bw as usize,
                bh as usize,
                tx.round() as i32 + px as i32,
                ty.round() as i32 + py as i32,
                sample,
                cov,
            );
        }
    }
}

/// Bilinear sample of a premultiplied BGRA8 image at pixel-center coordinates
/// `(u, v)` with edge clamping.
fn sample_bilinear(thumb: &ImageBuffer, u: f32, v: f32) -> [u8; 4] {
    let max_x = thumb.width as i32 - 1;
    let max_y = thumb.height as i32 - 1;
    let x0 = u.floor() as i32;
    let y0 = v.floor() as i32;
    let fx = (u - x0 as f32).clamp(0.0, 1.0);
    let fy = (v - y0 as f32).clamp(0.0, 1.0);
    let xa = x0.clamp(0, max_x);
    let ya = y0.clamp(0, max_y);
    let xb = (x0 + 1).clamp(0, max_x);
    let yb = (y0 + 1).clamp(0, max_y);
    let idx = |x: i32, y: i32| -> usize {
        (y as usize * thumb.width as usize + x as usize) * 4
    };
    let i00 = idx(xa, ya);
    let i10 = idx(xb, ya);
    let i01 = idx(xa, yb);
    let i11 = idx(xb, yb);
    let mut out = [0u8; 4];
    for c in 0..4 {
        let p00 = thumb.data[i00 + c] as f32;
        let p10 = thumb.data[i10 + c] as f32;
        let p01 = thumb.data[i01 + c] as f32;
        let p11 = thumb.data[i11 + c] as f32;
        let top = p00 * (1.0 - fx) + p10 * fx;
        let bottom = p01 * (1.0 - fx) + p11 * fx;
        out[c] = (top * (1.0 - fy) + bottom * fy)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel_at(data: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let idx = (y as usize * width as usize + x as usize) * 4;
        [data[idx], data[idx + 1], data[idx + 2], data[idx + 3]]
    }

    fn weight(px: [u8; 4]) -> u32 {
        px[0] as u32 + px[1] as u32 + px[2] as u32 + px[3] as u32
    }

    fn center_of(action: Action, cw: u32, ch: u32) -> (i32, i32) {
        let (x, y, w, h) = action_rect(cw, ch, action).unwrap();
        (x + w as i32 / 2, y + h as i32 / 2)
    }

    /// Local probe pixel inside a button plate/circle but outside its icon.
    fn probe_local(action: Action) -> (u32, u32) {
        if action == Action::Slideshow {
            (4, 20)
        } else {
            (3, 16)
        }
    }

    fn probe_pixel(layer: &OverlayLayer, action: Action) -> [u8; 4] {
        let (x, y, _, _) = action_rect(1024, 768, action).unwrap();
        let lx = (x - layer.x) as u32;
        let ly = (y - layer.y) as u32;
        let (px, py) = probe_local(action);
        pixel_at(&layer.data, layer.width, lx + px, ly + py)
    }

    fn assert_premul(layer: &OverlayLayer) {
        for px in layer.data.chunks_exact(4) {
            assert!(px[0] <= px[3], "blue exceeds alpha: {px:?}");
            assert!(px[1] <= px[3], "green exceeds alpha: {px:?}");
            assert!(px[2] <= px[3], "red exceeds alpha: {px:?}");
        }
    }

    fn solid_thumb(b: u8, g: u8, r: u8) -> ImageBuffer {
        ImageBuffer::filled(4, 4, [b, g, r, 255])
    }

    // -----------------------------------------------------------------------
    // Layout / hit testing
    // -----------------------------------------------------------------------

    #[test]
    fn action_order_hit_test_covers_every_button_and_omits_edit_upload() {
        assert_eq!(
            ACTION_BAR_ORDER,
            [
                Action::ZoomIn,
                Action::ZoomOut,
                Action::OneToOne,
                Action::Slideshow,
                Action::RotateCcw,
                Action::RotateCw,
                Action::Favorite,
                Action::Menu,
            ]
        );

        let (cw, ch) = (1280u32, 800u32);
        let placement = toolbar_placement(cw, ch).unwrap();
        let (px, py) = (placement.x, placement.y);

        for action in ACTION_BAR_ORDER {
            let (rx, ry, rw, rh) = action_rect(cw, ch, action).unwrap();
            let cx = rx + rw as i32 / 2;
            let cy = ry + rh as i32 / 2;
            assert_eq!(hit_test(cw, ch, cx, cy), Some(action));
            // All four corners inside the half-open rectangle.
            assert_eq!(hit_test(cw, ch, rx, ry), Some(action));
            assert_eq!(hit_test(cw, ch, rx + rw as i32 - 1, ry), Some(action));
            assert_eq!(hit_test(cw, ch, rx, ry + rh as i32 - 1), Some(action));
            assert_eq!(
                hit_test(cw, ch, rx + rw as i32 - 1, ry + rh as i32 - 1),
                Some(action)
            );
            // Just outside every edge misses (buttons have gaps around them).
            assert_eq!(hit_test(cw, ch, rx - 1, cy), None, "{action:?} left leak");
            assert_eq!(
                hit_test(cw, ch, rx + rw as i32, cy),
                None,
                "{action:?} right leak"
            );
            assert_eq!(hit_test(cw, ch, cx, ry - 1), None, "{action:?} top leak");
            assert_eq!(hit_test(cw, ch, cx, ry + rh as i32), None, "{action:?} bottom leak");
        }

        // No two action rectangles overlap.
        for (i, a) in ACTION_BAR_ORDER.iter().enumerate() {
            let (ax, ay, aw, ah) = action_rect(cw, ch, *a).unwrap();
            for b in ACTION_BAR_ORDER.iter().skip(i + 1) {
                let (bx, by, bw, bh) = action_rect(cw, ch, *b).unwrap();
                let overlap_x = ax < bx + bw as i32 && bx < ax + aw as i32;
                let overlap_y = ay < by + bh as i32 && by < ay + ah as i32;
                assert!(!(overlap_x && overlap_y), "{a:?} overlaps {b:?}");
            }
        }

        // The original viewer's Edit / Upload slots and the decorative wing
        // are intentionally not hit-testable.
        let mid_y = py + TOOLBAR_HEIGHT as i32 / 2;
        // Left-center gap where an extra button would sit.
        assert_eq!(hit_test(cw, ch, px + 170, mid_y), None);
        // Decorative wing on both sides of the circular play button.
        assert_eq!(hit_test(cw, ch, px + 238, mid_y), None);
        assert_eq!(hit_test(cw, ch, px + 318, mid_y), None);
        // Right-center gap (old Upload slot).
        assert_eq!(hit_test(cw, ch, px + 365, mid_y), None);
        // Toolbar padding / rounded ends / outside.
        assert_eq!(hit_test(cw, ch, px + 2, mid_y), None);
        assert_eq!(hit_test(cw, ch, px + TOOLBAR_WIDTH as i32 - 2, mid_y), None);
        assert_eq!(hit_test(cw, ch, px + 40, py + 2), None);
        assert_eq!(hit_test(cw, ch, px + 40, py + TOOLBAR_HEIGHT as i32 - 1), None);
        assert_eq!(hit_test(cw, ch, 0, 0), None);
        assert_eq!(hit_test(cw, ch, -1, -1), None);
    }

    #[test]
    fn toolbar_layout_is_centered_bottom_and_ordered() {
        let (cw, ch) = (1280u32, 800u32);
        let placement = toolbar_placement(cw, ch).unwrap();
        assert_eq!(placement.x, (1280 - 556) / 2);
        assert_eq!(placement.y, 800 - 54 - 12);
        assert_eq!(placement.x * 2 + TOOLBAR_WIDTH as i32, cw as i32);
        assert_eq!(
            placement.y + TOOLBAR_HEIGHT as i32 + TOOLBAR_BOTTOM_MARGIN as i32,
            ch as i32
        );

        // Center play button is centered on the toolbar.
        let (sx, sy, sw, sh) = action_rect(cw, ch, Action::Slideshow).unwrap();
        assert_eq!(sx + sw as i32 / 2, placement.x + TOOLBAR_WIDTH as i32 / 2);
        assert_eq!(sy + sh as i32 / 2, placement.y + TOOLBAR_HEIGHT as i32 / 2);
        assert_eq!(sw, 40);
        assert_eq!(sh, 40);

        // Left cluster ordering and right cluster ordering relative to play.
        let left = [Action::ZoomIn, Action::ZoomOut, Action::OneToOne];
        let right = [
            Action::RotateCcw,
            Action::RotateCw,
            Action::Favorite,
            Action::Menu,
        ];
        for pair in left.windows(2) {
            let a = action_rect(cw, ch, pair[0]).unwrap();
            let b = action_rect(cw, ch, pair[1]).unwrap();
            assert!(a.0 + (a.2 as i32) < b.0);
            assert!(
                a.0 + (a.2 as i32) <= sx,
                "left cluster must stay left of play"
            );
        }
        for pair in right.windows(2) {
            let a = action_rect(cw, ch, pair[0]).unwrap();
            let b = action_rect(cw, ch, pair[1]).unwrap();
            assert!(a.0 + (a.2 as i32) < b.0);
            assert!(
                a.0 >= sx + sw as i32,
                "right cluster must stay right of play"
            );
        }
        // Last right-cluster button ends inside the toolbar's right edge.
        let last = action_rect(cw, ch, Action::Menu).unwrap();
        assert!(last.0 + last.2 as i32 <= placement.x + TOOLBAR_WIDTH as i32);
        // Center play button is taller and vertically centered compared to pills.
        let pill = action_rect(cw, ch, Action::ZoomIn).unwrap();
        assert_eq!(pill.3, 32);
        assert_eq!(sy, placement.y + 7);
        assert!(sy < pill.1 && sy + sh as i32 > pill.1 + pill.3 as i32);
    }

    #[test]
    fn toolbar_requires_minimum_window_size() {
        // Minimum: full toolbar width and toolbar height + bottom margin.
        assert!(render_action_bar(556, 66, None, None, false, false, 1.0).is_some());
        let layer = render_action_bar(556, 66, None, None, false, false, 1.0).unwrap();
        assert_eq!((layer.x, layer.y), (0, 0));
        for action in ACTION_BAR_ORDER {
            assert!(action_rect(556, 66, action).is_some());
            let (cx, cy) = center_of(action, 556, 66);
            assert_eq!(hit_test(556, 66, cx, cy), Some(action));
        }

        // One pixel short in either dimension hides the toolbar entirely.
        for (cw, ch) in [(555u32, 66u32), (556, 65), (0, 0), (400, 400), (556, 0)] {
            assert!(render_action_bar(cw, ch, None, None, false, false, 1.0).is_none());
            assert!(filmstrip_hover_rect(cw, ch).is_none());
            for action in ACTION_BAR_ORDER {
                assert!(action_rect(cw, ch, action).is_none());
                let x = (cw / 2) as i32;
                let y = (ch / 2) as i32;
                assert_eq!(hit_test(cw, ch, x, y), None);
            }
            assert_eq!(hit_test(cw, ch, 0, 0), None);
        }
    }

    // -----------------------------------------------------------------------
    // Safe image rect
    // -----------------------------------------------------------------------

    #[test]
    fn image_safe_rect_reserves_caption_filmstrip_and_toolbar() {
        for (cw, ch) in [(800u32, 600u32), (1024, 768), (1280, 720), (1920, 1080)] {
            let (x, y, w, h) = image_safe_rect(cw, ch);
            assert!(x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0);
            assert!(x + w <= cw as f32 + 1e-3);
            assert!(y + h <= ch as f32);
            let safe_bottom = y + h;
            assert!(
                (ch as f32 - safe_bottom - 150.0).abs() < 0.01,
                "expected 150 px bottom stack at {cw}x{ch}, got {}",
                ch as f32 - safe_bottom
            );
            assert_eq!(y, 44.0);

            // Caption sits above the filmstrip slot, which sits above toolbar.
            let caption = render_caption(cw, ch, 1.0).unwrap();
            let toolbar = render_action_bar(cw, ch, None, None, false, false, 1.0).unwrap();
            let thumb = solid_thumb(255, 0, 0);
            let filmstrip = render_filmstrip(
                cw,
                ch,
                &[FilmstripItem {
                    thumbnail: Some(&thumb),
                    selected: true,
                }],
                1.0,
            )
            .unwrap();

            assert!(safe_bottom <= caption.y as f32, "safe overlaps caption");
            assert!(caption.y + caption.height as i32 <= filmstrip.y);
            assert!(filmstrip.y + filmstrip.height as i32 <= toolbar.y);
            assert_eq!(
                toolbar.y + toolbar.height as i32 + TOOLBAR_BOTTOM_MARGIN as i32,
                ch as i32
            );
            // Caption/filmstrip/toolbar do not overlap each other.
            assert!(caption.y >= 0);
            assert!(filmstrip.y >= caption.y + caption.height as i32);
            assert!(toolbar.y >= filmstrip.y + filmstrip.height as i32);
        }

        // Zero/tiny windows return safe, clamped, non-negative values.
        assert_eq!(image_safe_rect(0, 0), (0.0, 0.0, 0.0, 0.0));
        assert_eq!(image_safe_rect(0, 600), (0.0, 0.0, 0.0, 0.0));
        assert_eq!(image_safe_rect(800, 0), (0.0, 0.0, 0.0, 0.0));
        for (cw, ch) in [(1u32, 1u32), (10, 10), (320, 240), (400, 150), (500, 191)] {
            let (x, y, w, h) = image_safe_rect(cw, ch);
            assert!(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite());
            assert!(x >= 0.0 && y >= 0.0 && w >= 0.0 && h >= 0.0);
            assert!(x + w <= cw as f32 + 1e-3);
            assert!(y + h <= ch as f32 + 1e-3);
        }
        // Small window: top margin shrinks so the image still gets space.
        let (_, top, _, h) = image_safe_rect(320, 240);
        assert!(top < 44.0 && h > 0.0);
        // Short window: height collapses safely to zero rather than negative.
        let (_, top, _, h) = image_safe_rect(1024, 160);
        assert!(top >= 0.0 && h == 0.0);
    }

    // -----------------------------------------------------------------------
    // Action bar rendering
    // -----------------------------------------------------------------------

    #[test]
    fn action_bar_render_geometry_pixels_and_opacity() {
        let (cw, ch) = (1024u32, 768u32);
        let layer = render_action_bar(cw, ch, None, None, false, false, 1.0).unwrap();
        assert_eq!((layer.width, layer.height), (556, 54));
        assert_eq!((layer.x, layer.y), (234, 702));
        assert_eq!(layer.data.len(), 556 * 54 * 4);
        assert_eq!(
            layer.data.len(),
            layer.width as usize * layer.height as usize * 4
        );
        assert_premul(&layer);

        // Rounded corners transparent; bar background translucent and visible.
        assert_eq!(pixel_at(&layer.data, 556, 0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel_at(&layer.data, 556, 555, 0), [0, 0, 0, 0]);
        assert_eq!(pixel_at(&layer.data, 556, 0, 53), [0, 0, 0, 0]);
        assert_eq!(pixel_at(&layer.data, 556, 555, 53), [0, 0, 0, 0]);
        let bg = pixel_at(&layer.data, 556, 170, 27);
        assert!(bg[3] > 100 && bg[3] < 255, "bar background alpha {bg:?}");

        // Lighter wing backing exists on both sides of the play button and
        // differs from the plain bar background.
        let wing = pixel_at(&layer.data, 556, 228, 27);
        let wing_right = pixel_at(&layer.data, 556, 328, 27);
        assert_ne!(wing, bg);
        assert_ne!(wing, [0, 0, 0, 0]);
        assert_ne!(wing_right, bg);
        assert!(wing[3] > bg[3], "wing should lighten the bar area");

        // Every action has rendered pixels at its plate/circle probe.
        for action in ACTION_BAR_ORDER {
            let probe = probe_pixel(&layer, action);
            assert!(probe[3] > 150, "{action:?} probe alpha was {probe:?}");
            assert!(
                weight(probe) > weight(bg),
                "{action:?} button should be brighter than the bar"
            );
        }

        // Every button has bright white icon pixels inside its hit rect
        // (the "1:1" label's center falls in the blank row of the colon, and
        // the unfilled star is hollow, so count lit pixels instead of probing
        // the exact center).
        for action in ACTION_BAR_ORDER {
            let (rx, ry, rw, rh) = action_rect(cw, ch, action).unwrap();
            let lx = (rx - layer.x) as u32;
            let ly = (ry - layer.y) as u32;
            let mut bright = 0usize;
            for y in ly..ly + rh {
                for x in lx..lx + rw {
                    let p = pixel_at(&layer.data, 556, x, y);
                    if p[3] > 180 && p[0] > 170 && p[1] > 170 && p[2] > 170 {
                        bright += 1;
                    }
                }
            }
            assert!(bright > 10, "{action:?} icon has too few bright pixels ({bright})");
        }

        // Opacity <= 0 / NaN -> None.
        assert!(render_action_bar(cw, ch, None, None, false, false, 0.0).is_none());
        assert!(render_action_bar(cw, ch, None, None, false, false, -0.2).is_none());
        assert!(render_action_bar(cw, ch, None, None, false, false, f32::NAN).is_none());

        // Opacity scales every channel of the finished overlay; >= 1 is full.
        let half = render_action_bar(cw, ch, None, None, false, false, 0.5).unwrap();
        let quarter = render_action_bar(cw, ch, None, None, false, false, 0.25).unwrap();
        let above = render_action_bar(cw, ch, None, None, false, false, 2.5).unwrap();
        assert_eq!(above.data, layer.data);
        for ((f, h), q) in layer
            .data
            .iter()
            .zip(half.data.iter())
            .zip(quarter.data.iter())
        {
            assert_eq!(*h, (*f as f32 * 0.5).round() as u8);
            assert_eq!(*q, (*f as f32 * 0.25).round() as u8);
        }
        assert_premul(&half);
        assert!(half.data.iter().any(|&v| v > 0));
    }

    #[test]
    fn hover_and_pressed_change_only_the_target_button() {
        let (cw, ch) = (1024u32, 768u32);
        let normal = render_action_bar(cw, ch, None, None, false, false, 1.0).unwrap();
        let bw = 556;

        for action in ACTION_BAR_ORDER {
            let hovered =
                render_action_bar(cw, ch, Some(action), None, false, false, 1.0).unwrap();
            let pressed =
                render_action_bar(cw, ch, None, Some(action), false, false, 1.0).unwrap();
            let both =
                render_action_bar(cw, ch, Some(action), Some(action), false, false, 1.0).unwrap();

            assert_ne!(hovered.data, normal.data, "hover had no effect on {action:?}");
            assert_ne!(pressed.data, normal.data, "press had no effect on {action:?}");
            assert_ne!(
                pressed.data, hovered.data,
                "press and hover identical for {action:?}"
            );
            // Pressed styling takes precedence over hover.
            assert_eq!(pressed.data, both.data);

            let (rx, ry, rw, rh) = action_rect(cw, ch, action).unwrap();
            let lx = (rx - normal.x) as u32;
            let ly = (ry - normal.y) as u32;
            let pn = probe_pixel(&normal, action);
            let ph = probe_pixel(&hovered, action);
            let pp = probe_pixel(&pressed, action);
            assert_ne!(ph, pn);
            assert_ne!(pp, pn);
            assert_ne!(pp, ph);
            assert!(weight(ph) > weight(pn), "hover not lighter for {action:?}");
            assert!(weight(pp) < weight(pn), "press not darker for {action:?}");

            // Everything outside the action's hit rectangle is untouched.
            for y in 0..54u32 {
                for x in 0..bw {
                    let inside = x >= lx
                        && x < lx + rw
                        && y >= ly
                        && y < ly + rh;
                    if inside {
                        continue;
                    }
                    let a = pixel_at(&normal.data, bw, x, y);
                    let b = pixel_at(&hovered.data, bw, x, y);
                    let c = pixel_at(&pressed.data, bw, x, y);
                    assert_eq!(a, b, "hover leaked outside {action:?} at ({x},{y})");
                    assert_eq!(a, c, "press leaked outside {action:?} at ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn slideshow_and_favorite_active_states_highlight_their_buttons() {
        let (cw, ch) = (1024u32, 768u32);
        let idle = render_action_bar(cw, ch, None, None, false, false, 1.0).unwrap();
        let playing = render_action_bar(cw, ch, None, None, true, false, 1.0).unwrap();

        // Playing slideshow changes only the center play button.
        let (sx, sy, sw, sh) = action_rect(cw, ch, Action::Slideshow).unwrap();
        let lx = (sx - idle.x) as u32;
        let ly = (sy - idle.y) as u32;
        assert_ne!(idle.data, playing.data);
        assert_premul(&playing);
        for y in 0..54u32 {
            for x in 0..556u32 {
                let inside = x >= lx && x < lx + sw && y >= ly && y < ly + sh;
                if !inside {
                    assert_eq!(
                        pixel_at(&idle.data, 556, x, y),
                        pixel_at(&playing.data, 556, x, y),
                        "slideshow state leaked outside play button at ({x},{y})"
                    );
                }
            }
        }
        // Idle play triangle is white at the center; playing has pause bars
        // with a blue accent gap at the center.
        let center_idle = pixel_at(&idle.data, 556, lx + 20, ly + 20);
        let center_playing = pixel_at(&playing.data, 556, lx + 20, ly + 20);
        assert!(center_idle[0] > 200 && center_idle[1] > 200 && center_idle[2] > 200);
        assert!(
            center_playing[0] > center_playing[2] + 50,
            "active play button should be blue: {center_playing:?}"
        );
        // Pause bars are lit on the left/right bar positions.
        let bar_playing = pixel_at(&playing.data, 556, lx + 15, ly + 20);
        assert!(bar_playing[3] > 200 && bar_playing[0] > 200 && bar_playing[1] > 200);

        // Active slideshow still responds to hover/press at the center button.
        let playing_hover =
            render_action_bar(cw, ch, Some(Action::Slideshow), None, true, false, 1.0).unwrap();
        let playing_pressed =
            render_action_bar(cw, ch, None, Some(Action::Slideshow), true, false, 1.0).unwrap();
        let p_active = probe_pixel(&playing, Action::Slideshow);
        let p_hover = probe_pixel(&playing_hover, Action::Slideshow);
        let p_pressed = probe_pixel(&playing_pressed, Action::Slideshow);
        assert_ne!(p_active, p_hover);
        assert_ne!(p_active, p_pressed);
        assert_ne!(p_hover, p_pressed);

        // Favorite active: filled gold star and warm highlight, confined to
        // the Favorite button.
        let fav = render_action_bar(cw, ch, None, None, false, true, 1.0).unwrap();
        assert_ne!(idle.data, fav.data);
        let (fx, fy, fw, fh) = action_rect(cw, ch, Action::Favorite).unwrap();
        let flx = (fx - idle.x) as u32;
        let fly = (fy - idle.y) as u32;
        for y in 0..54u32 {
            for x in 0..556u32 {
                let inside = x >= flx && x < flx + fw && y >= fly && y < fly + fh;
                if !inside {
                    assert_eq!(
                        pixel_at(&idle.data, 556, x, y),
                        pixel_at(&fav.data, 556, x, y),
                        "favorite state leaked outside its button at ({x},{y})"
                    );
                }
            }
        }
        // Filled star contains gold pixels; inactive outline does not.
        let mut fav_gold = 0usize;
        let mut idle_gold = 0usize;
        for y in 0..fh as u32 {
            for x in 0..fw as u32 {
                let is_gold = |p: [u8; 4]| p[2] > 170 && p[1] > 120 && p[0] < 140 && p[3] > 200;
                if is_gold(pixel_at(&fav.data, 556, flx + x, fly + y)) {
                    fav_gold += 1;
                }
                if is_gold(pixel_at(&idle.data, 556, flx + x, fly + y)) {
                    idle_gold += 1;
                }
            }
        }
        assert!(fav_gold > 30, "filled favorite star should be gold");
        assert_eq!(idle_gold, 0, "inactive favorite should not be gold");
        // Active favorite responds to hover/press.
        let fav_hover =
            render_action_bar(cw, ch, Some(Action::Favorite), None, false, true, 1.0).unwrap();
        let fav_pressed =
            render_action_bar(cw, ch, None, Some(Action::Favorite), false, true, 1.0).unwrap();
        let q0 = probe_pixel(&fav, Action::Favorite);
        let q1 = probe_pixel(&fav_hover, Action::Favorite);
        let q2 = probe_pixel(&fav_pressed, Action::Favorite);
        assert_ne!(q0, q1);
        assert_ne!(q0, q2);
        assert_ne!(q1, q2);
        assert!(weight(q1) > weight(q0));
        assert!(weight(q2) < weight(q0));
    }

    // -----------------------------------------------------------------------
    // Caption
    // -----------------------------------------------------------------------

    #[test]
    fn caption_renders_centered_white_text_with_shadow_and_opacity() {
        let (cw, ch) = (1024u32, 768u32);
        let tex = caption_texture();
        let layer = render_caption(cw, ch, 1.0).unwrap();
        let (pw, ph) = (layer.width, layer.height);
        assert_eq!((pw, ph), (caption_patch_width(), caption_patch_height()));
        // The caption slot keeps its height; only the width follows the text.
        assert_eq!(ph, 24);
        if tex.smooth {
            assert!(
                pw >= 120 && pw < 340,
                "unexpected smooth caption width {pw}"
            );
        } else {
            assert!(
                pw >= 280 && pw < 360,
                "unexpected bitmap caption width {pw}"
            );
        }
        assert_eq!(layer.x, ((cw - pw) / 2) as i32);
        assert_eq!(
            layer.y,
            ch as i32 - (STACK_BELOW_CAPTION as i32 + ph as i32)
        );
        assert_eq!(layer.data.len(), pw as usize * ph as usize * 4);
        assert_premul(&layer);

        // Patch contains bright white text pixels and dark shadow pixels.
        let mut white_pixels = 0usize;
        let mut shadow_pixels = 0usize;
        let mut lit = 0usize;
        for px in layer.data.chunks_exact(4) {
            if px[3] > 0 {
                lit += 1;
            }
            if px[3] > 200 && px[0] > 200 && px[1] > 200 && px[2] > 200 {
                white_pixels += 1;
            }
            if px[3] > 60 && px[0] < 80 && px[1] < 80 && px[2] < 80 {
                shadow_pixels += 1;
            }
        }
        assert!(lit > 300, "caption looks empty ({lit} lit pixels)");
        assert!(
            white_pixels > 150,
            "caption text is not white ({white_pixels})"
        );
        assert!(
            shadow_pixels > 40,
            "caption shadow missing ({shadow_pixels})"
        );
        // Shutter brand logo is present as saturated colour pixels.
        assert!(caption_logo().is_some(), "embedded caption logo must decode");
        let mut logo_pixels = 0usize;
        for px in layer.data.chunks_exact(4) {
            let hi = px[0].max(px[1]).max(px[2]);
            let lo = px[0].min(px[1]).min(px[2]);
            if px[3] > 100 && hi - lo > 40 {
                logo_pixels += 1;
            }
        }
        assert!(
            logo_pixels > 60,
            "shutter logo pixels missing/too faint ({logo_pixels})"
        );

        // Border pixels of the patch (padding) stay transparent; text sits
        // inside the padded area.
        for x in 0..pw {
            assert_eq!(pixel_at(&layer.data, pw, x, 0), [0, 0, 0, 0]);
            assert_eq!(pixel_at(&layer.data, pw, x, ph - 1), [0, 0, 0, 0]);
        }
        for y in 0..ph {
            assert_eq!(pixel_at(&layer.data, pw, 0, y), [0, 0, 0, 0]);
            assert_eq!(pixel_at(&layer.data, pw, pw - 1, y), [0, 0, 0, 0]);
        }

        // Bounding box of lit text pixels is roughly centered in the patch.
        let (mut min_x, mut max_x) = (u32::MAX, 0u32);
        for y in 0..ph {
            for x in 0..pw {
                if pixel_at(&layer.data, pw, x, y)[3] > 0 {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                }
            }
        }
        let text_center = (min_x + max_x) as f32 / 2.0;
        let patch_center = pw as f32 / 2.0;
        assert!(
            (text_center - patch_center).abs() < 6.0,
            "text center {text_center} vs patch center {patch_center}"
        );

        // Every caption glyph exists in the built-in fallback font.
        for ch in CAPTION_TEXT.chars() {
            if ch != ' ' {
                assert!(
                    glyph(ch).iter().any(|&row| row != 0),
                    "missing glyph for {ch:?}"
                );
            }
        }
        assert!(glyph('1').iter().any(|&row| row != 0));
        assert!(glyph(':').iter().any(|&row| row != 0));
        // Own neutral wording.
        assert_eq!(CAPTION_TEXT, "Welcome to mirsani foto");

        // Opacity handling.
        assert!(render_caption(cw, ch, 0.0).is_none());
        assert!(render_caption(cw, ch, -1.0).is_none());
        assert!(render_caption(cw, ch, f32::NAN).is_none());
        let half = render_caption(cw, ch, 0.5).unwrap();
        let above = render_caption(cw, ch, 3.0).unwrap();
        assert_eq!(above.data, layer.data);
        for (f, h) in layer.data.iter().zip(half.data.iter()) {
            assert_eq!(*h, (*f as f32 * 0.5).round() as u8);
        }
        assert_premul(&half);

        // Too-small windows fail gracefully; exact minimum fits at the top-left.
        assert!(render_caption(0, 0, 1.0).is_none());
        assert!(render_caption(pw - 1, 400, 1.0).is_none());
        assert!(render_caption(cw, 145, 1.0).is_none());
        let min = render_caption(pw, 146, 1.0).unwrap();
        assert_eq!((min.x, min.y), (0, 0));
        assert_eq!((min.width, min.height), (pw, 24));
    }

    #[test]
    fn gdi_text_renders_antialiased_masks_without_parsing_ttf() {
        #[cfg(windows)]
        {
            // Directly verify GDI grayscale coverage for the caption size.
            let mask = gdi_text_mask(CAPTION_TEXT, CAPTION_SMOOTH_PX as i32)
                .expect("GDI text rasterization should succeed on Windows");
            assert!(mask.width >= 80 && mask.width < 284);
            assert!(mask.height > 4 && mask.height <= CAPTION_PATCH_HEIGHT as i32);
            assert_eq!(mask.coverage.len(), (mask.width * mask.height) as usize);
            assert!(mask.coverage.iter().any(|&c| c > 0));
            let mut distinct = [false; 256];
            for &c in &mask.coverage {
                distinct[c as usize] = true;
            }
            let levels = distinct.iter().filter(|&&d| d).count();
            assert!(
                levels >= 6,
                "expected antialiased coverage levels, got {levels}"
            );
            assert!(mask.coverage.iter().any(|&c| c > 0 && c < 255));

            // Cached caption texture uses the GDI smooth path.
            let tex = caption_texture();
            assert!(tex.smooth, "GDI path should produce a smooth caption");
            assert_eq!(tex.height, 24);
            assert!(tex.width >= 100 && tex.width < 284);
            for px in tex.data.chunks_exact(4) {
                assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
            }

            // Cached "1:1" mask uses GDI too and fits the 36x32 pill.
            let label = smooth_label_mask().expect("GDI label mask should exist");
            assert_eq!((label.width, label.height), (36, 32));
            assert!(label.mask.iter().any(|&c| c > 0));
            assert!(label.mask.iter().any(|&c| c > 0 && c < 255));

            // Both masks are cached (static OnceLock; repeated reads identical).
            let label2 = smooth_label_mask().expect("label mask cached");
            assert!(std::ptr::eq(label, label2));
            let tex2 = caption_texture();
            assert!(std::ptr::eq(tex, tex2));
        }
        #[cfg(not(windows))]
        {
            // Non-Windows hosts fall back to the built-in bitmap caption.
            let tex = caption_texture();
            assert!(!tex.smooth);
            assert_eq!((tex.width, tex.height), (310, 24));
            assert!(render_caption(1024, 768, 1.0).is_some());
        }
    }

    #[test]
    fn bitmap_fallback_paths_still_render_caption_and_one_to_one_label() {
        // Directly exercise the fallback builders even when an OS font exists.
        let tex = build_bitmap_caption();
        assert!(!tex.smooth);
        // Text patch width plus the 20px shutter logo + 6px gap.
        assert_eq!((tex.width, tex.height), (310, 24));
        assert_eq!(tex.data.len(), 310 * 24 * 4);
        for px in tex.data.chunks_exact(4) {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
        }
        let white = tex
            .data
            .chunks_exact(4)
            .filter(|p| p[3] > 200 && p[0] > 200 && p[1] > 200 && p[2] > 200)
            .count();
        let shadow = tex
            .data
            .chunks_exact(4)
            .filter(|p| p[3] > 60 && p[0] < 80 && p[1] < 80 && p[2] < 80)
            .count();
        assert!(white > 300, "bitmap caption white pixels: {white}");
        assert!(shadow > 40, "bitmap caption shadow pixels: {shadow}");

        // Bitmap "1:1" label in a 36x32 pill-local buffer.
        let (w, h) = (PILL_WIDTH as u32, PILL_HEIGHT as u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        draw_one_to_one_bitmap(&mut buf, w, h, 0.0, 0.0, premul([250, 250, 250], 240));
        let mut lit = 0usize;
        let (mut min_x, mut max_x, mut min_y, mut max_y) =
            (u32::MAX, 0u32, u32::MAX, 0u32);
        for y in 0..h {
            for x in 0..w {
                let p = pixel_at(&buf, w, x, y);
                if p[3] > 0 {
                    lit += 1;
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        assert!(lit > 30, "bitmap 1:1 label too sparse: {lit}");
        assert!((min_x + max_x) as f32 / 2.0 - 18.0 < 4.0);
        assert!((min_y + max_y) as f32 / 2.0 - 16.0 < 4.0);
        // Stayed inside the pill box.
        assert!(min_x > 0 && max_x < w - 1 && min_y > 0 && max_y < h - 1);
    }

    #[test]
    fn caption_has_intermediate_alpha_as_antialiasing_evidence() {
        let layer = render_caption(1024, 768, 1.0).unwrap();
        let mut partial = 0usize;
        let mut partial_white = 0usize;
        let mut distinct = [false; 256];
        for px in layer.data.chunks_exact(4) {
            let a = px[3];
            distinct[a as usize] = true;
            if a > 0 && a < 255 {
                partial += 1;
            }
            // Partial coverage of the white glyph fill (not the pure black shadow).
            if a > 20 && a < 244 && px[0] > 20 && px[1] > 20 && px[2] > 20 {
                partial_white += 1;
            }
        }
        assert!(partial > 0, "caption has only 0/255 alpha pixels");
        let levels = distinct.iter().filter(|&&d| d).count();
        assert!(levels > 2, "expected intermediate alpha levels, got {levels}");
        if caption_texture().smooth {
            let partial_levels = (1..255).filter(|&a| distinct[a]).count();
            assert!(
                partial > 150,
                "smooth caption partial-alpha pixels too few: {partial}"
            );
            assert!(
                partial_levels >= 8,
                "smooth caption partial-alpha levels too few: {partial_levels}"
            );
            assert!(
                partial_white > 20,
                "smooth white glyph edges not antialiased: {partial_white}"
            );
        }
    }

    #[test]
    fn one_to_one_label_is_clickable_and_tinted_per_state() {
        let (cw, ch) = (1024u32, 768u32);
        let normal = render_action_bar(cw, ch, None, None, false, false, 1.0).unwrap();
        let (rx, ry, rw, rh) = action_rect(cw, ch, Action::OneToOne).unwrap();
        assert_eq!((rw, rh), (36, 32));
        assert_eq!(
            hit_test(cw, ch, rx + rw as i32 / 2, ry + rh as i32 / 2),
            Some(Action::OneToOne)
        );

        let lx = (rx - normal.x) as u32;
        let ly = (ry - normal.y) as u32;
        // Brightest near-white label pixel inside the OneToOne button.
        let mut best_score = 0u32;
        let mut best_pos = (lx, ly);
        for y in ly..ly + rh {
            for x in lx..lx + rw {
                let p = pixel_at(&normal.data, normal.width, x, y);
                let score = p[0].min(p[1]).min(p[2]) as u32;
                if score > best_score {
                    best_score = score;
                    best_pos = (x, y);
                }
            }
        }
        assert!(
            best_score > 170,
            "1:1 label did not render bright pixels (best {best_score})"
        );

        // The label is tinted by the button state like the other icons.
        let hovered =
            render_action_bar(cw, ch, Some(Action::OneToOne), None, false, false, 1.0).unwrap();
        let pressed =
            render_action_bar(cw, ch, None, Some(Action::OneToOne), false, false, 1.0).unwrap();
        let pn = pixel_at(&normal.data, normal.width, best_pos.0, best_pos.1);
        let ph = pixel_at(&hovered.data, hovered.width, best_pos.0, best_pos.1);
        let pp = pixel_at(&pressed.data, pressed.width, best_pos.0, best_pos.1);
        assert!(weight(ph) > weight(pn), "hover should brighten the 1:1 label");
        assert!(weight(pp) < weight(pn), "press should darken the 1:1 label");

        if let Some(label) = smooth_label_mask() {
            assert_eq!((label.width, label.height), (rw, rh));
            assert!(label.mask.iter().any(|&c| c > 0 && c < 255));
            assert!(label.mask.iter().any(|&c| c == 0));
            assert!(label.mask.iter().filter(|&&c| c > 0).count() > 20);
        } else {
            assert!(smooth_label_mask().is_none());
        }
    }

    // -----------------------------------------------------------------------
    // Filmstrip
    // -----------------------------------------------------------------------

    #[test]
    fn filmstrip_hover_rect_covers_bottom_controls() {
        let (cw, ch) = (1024u32, 768u32);
        let (rx, ry, rw, rh) = filmstrip_hover_rect(cw, ch).unwrap();
        assert_eq!(rx, (1024 - 556) / 2);
        assert_eq!(ry, 768 - 118);
        assert_eq!(rw, 556);
        assert_eq!(rh, 118);
        assert!(ry + rh as i32 == ch as i32);
        // Includes every button center and the filmstrip / caption gap area.
        for action in ACTION_BAR_ORDER {
            let (cx, cy) = center_of(action, cw, ch);
            assert!(cx >= rx && cx < rx + rw as i32 && cy >= ry && cy < ry + rh as i32);
        }
        // Includes the filmstrip slot (y = 650..696) but not image/caption.
        assert!(650 >= ry);
        assert!(630 < ry);
        assert!(600 < ry);
        // None when the toolbar cannot fit.
        assert!(filmstrip_hover_rect(555, 768).is_none());
        assert!(filmstrip_hover_rect(1024, 65).is_none());
        assert!(filmstrip_hover_rect(0, 0).is_none());
        // Short window that still fits the toolbar clamps to the top edge.
        assert_eq!(filmstrip_hover_rect(1024, 66), Some((234, 0, 556, 66)));
    }

    #[test]
    fn filmstrip_renders_tiles_placeholder_selection_and_clipping() {
        let (cw, ch) = (1024u32, 768u32);
        let blue = solid_thumb(255, 0, 0);
        let green = solid_thumb(0, 255, 0);
        let items = [
            FilmstripItem {
                thumbnail: Some(&blue),
                selected: false,
            },
            FilmstripItem {
                thumbnail: None,
                selected: false,
            },
            FilmstripItem {
                thumbnail: Some(&green),
                selected: true,
            },
        ];
        let layer = render_filmstrip(cw, ch, &items, 1.0).unwrap();
        // width = 2*6 pad + 3*50 tiles + 2*4 gaps = 170.
        assert_eq!((layer.width, layer.height), (170, 46));
        assert_eq!(layer.x, (1024 - 170) / 2);
        assert_eq!(layer.y, 768 - 118);
        assert_eq!(layer.data.len(), 170 * 46 * 4);
        assert_eq!(
            layer.data.len(),
            layer.width as usize * layer.height as usize * 4
        );
        assert_premul(&layer);
        assert_eq!(layer.y + layer.height as i32 + 6, 768 - 66); // 6 px above toolbar

        let tile_origin = |slot: u32| (6 + slot * 54, 5u32);
        let center = |slot: u32| {
            let (tx, ty) = tile_origin(slot);
            (tx + 25, ty + 18)
        };

        // Slot 0: blue thumbnail fills the tile (bilinear solid color).
        let c0 = pixel_at(&layer.data, 170, center(0).0, center(0).1);
        assert!(c0[0] > 240 && c0[2] < 10 && c0[3] == 255, "blue tile: {c0:?}");
        // Sample elsewhere inside the tile (clipping kept content in bounds).
        let e0 = pixel_at(&layer.data, 170, tile_origin(0).0 + 5, tile_origin(0).1 + 5);
        assert!(e0[0] > 240 && e0[2] < 10, "blue tile edge: {e0:?}");

        // Slot 1: no thumbnail -> dark placeholder tile (opaque-ish, neutral).
        let c1 = pixel_at(&layer.data, 170, center(1).0, center(1).1);
        assert!(c1[3] > 200, "placeholder should be visible: {c1:?}");
        assert!(
            c1[0].abs_diff(c1[2]) < 30,
            "placeholder should be neutral dark: {c1:?}"
        );
        assert!(c1[0] < 110 && c1[1] < 110 && c1[2] < 110);

        // Slot 2: green thumbnail + selected highlight.
        let c2 = pixel_at(&layer.data, 170, center(2).0, center(2).1);
        assert!(c2[1] > 240 && c2[2] < 10 && c2[3] == 255, "green tile: {c2:?}");

        // Selected tile has a bright 2 px border; the same tile unselected
        // does not, and the difference stays inside the selected tile.
        let items_unselected = [
            FilmstripItem {
                thumbnail: Some(&blue),
                selected: false,
            },
            FilmstripItem {
                thumbnail: None,
                selected: false,
            },
            FilmstripItem {
                thumbnail: Some(&green),
                selected: false,
            },
        ];
        let plain = render_filmstrip(cw, ch, &items_unselected, 1.0).unwrap();
        let (tx2, ty2) = tile_origin(2);
        let border_sel = pixel_at(&layer.data, 170, tx2 + 1, ty2 + 18);
        let border_plain = pixel_at(&plain.data, 170, tx2 + 1, ty2 + 18);
        assert!(
            border_sel[3] > 200 && border_sel[0] > 200 && border_sel[1] > 200 && border_sel[2] > 200,
            "selected border not bright: {border_sel:?}"
        );
        assert_ne!(border_sel, border_plain);
        for y in 0..46u32 {
            for x in 0..170u32 {
                let inside = x >= tx2 && x < tx2 + 50 && y >= ty2 && y < ty2 + 36;
                if !inside {
                    assert_eq!(
                        pixel_at(&layer.data, 170, x, y),
                        pixel_at(&plain.data, 170, x, y),
                        "selection leaked outside tile at ({x},{y})"
                    );
                }
            }
        }

        // Placeholder differs from a loaded thumbnail tile.
        let with_thumb_items = [
            FilmstripItem {
                thumbnail: Some(&blue),
                selected: false,
            },
            FilmstripItem {
                thumbnail: Some(&blue),
                selected: false,
            },
            FilmstripItem {
                thumbnail: Some(&green),
                selected: true,
            },
        ];
        let with_thumb = render_filmstrip(cw, ch, &with_thumb_items, 1.0).unwrap();
        let c1_thumb = pixel_at(&with_thumb.data, 170, center(1).0, center(1).1);
        assert_ne!(c1, c1_thumb);
        assert!(c1_thumb[0] > 240 && c1_thumb[2] < 10);
    }

    #[test]
    fn filmstrip_windows_more_than_eight_items_around_selected() {
        let (cw, ch) = (1024u32, 768u32);
        // 12 thumbnails with distinct blue levels encoding their index.
        let thumbs: Vec<ImageBuffer> = (0..12u32)
            .map(|i| ImageBuffer::filled(2, 2, [10 + (i as u8) * 20, 0, 0, 255]))
            .collect();
        let entries = |selected: usize| -> Vec<FilmstripItem<'_>> {
            thumbs
                .iter()
                .enumerate()
                .map(|(i, t)| FilmstripItem {
                    thumbnail: Some(t),
                    selected: i == selected,
                })
                .collect()
        };

        // Selected at index 10 -> window starts at 4 (indices 4..=11).
        let items = entries(10);
        let layer = render_filmstrip(cw, ch, &items, 1.0).unwrap();
        assert_eq!((layer.width, layer.height), (440, 46));
        assert_eq!(layer.x, (1024 - 440) / 2);
        assert_eq!(layer.y, 768 - 118);
        let tile_center = |slot: u32| (6 + slot * 54 + 25, 5 + 18);
        for slot in 0..8u32 {
            let item_index = 4 + slot;
            let expected_b = 10 + (item_index as u8) * 20;
            let (cx, cy) = tile_center(slot);
            let px = pixel_at(&layer.data, 440, cx, cy);
            assert_eq!(px[0], expected_b, "slot {slot} shows wrong item");
            assert_eq!(px[3], 255);
        }
        // The selected item (index 10 -> slot 6) has the bright border.
        let sel_x = 6 + 6 * 54 + 1;
        let sel_px = pixel_at(&layer.data, 440, sel_x, 5 + 18);
        assert!(sel_px[3] > 200 && sel_px[0] > 200 && sel_px[1] > 200 && sel_px[2] > 200);
        // A non-selected tile's border pixel is not bright white.
        let plain_px = pixel_at(&layer.data, 440, 6 + 1, 5 + 18);
        assert!(plain_px[2] < 100 || plain_px[0] < 100);

        // Selected at index 0 -> window starts at 0.
        let items0 = entries(0);
        let layer0 = render_filmstrip(cw, ch, &items0, 1.0).unwrap();
        assert_eq!((layer0.width, layer0.height), (440, 46));
        let first = pixel_at(&layer0.data, 440, tile_center(0).0, tile_center(0).1);
        assert_eq!(first[0], 10);
        let last = pixel_at(&layer0.data, 440, tile_center(7).0, tile_center(7).1);
        assert_eq!(last[0], 10 + 7 * 20);

        // Selected at the end (index 11) -> window starts at 4, selected slot 7.
        let items11 = entries(11);
        let layer11 = render_filmstrip(cw, ch, &items11, 1.0).unwrap();
        assert_eq!((layer11.width, layer11.height), (440, 46));
        let a = pixel_at(&layer11.data, 440, tile_center(0).0, tile_center(0).1);
        assert_eq!(a[0], 10 + 4 * 20);
        let b = pixel_at(&layer11.data, 440, tile_center(7).0, tile_center(7).1);
        assert_eq!(b[0], 10 + 11 * 20);
    }

    #[test]
    fn filmstrip_fewer_items_centered_and_failure_cases() {
        let (cw, ch) = (1024u32, 768u32);
        let thumb = solid_thumb(255, 0, 0);

        // Inactive items are centered (no selection required).
        let single = [FilmstripItem {
            thumbnail: Some(&thumb),
            selected: false,
        }];
        let layer = render_filmstrip(cw, ch, &single, 1.0).unwrap();
        assert_eq!((layer.width, layer.height), (62, 46));
        assert_eq!(layer.x, (1024 - 62) / 2);
        assert_eq!(layer.y, 768 - 118);

        let two = [
            FilmstripItem {
                thumbnail: Some(&thumb),
                selected: false,
            },
            FilmstripItem {
                thumbnail: None,
                selected: true,
            },
        ];
        let layer2 = render_filmstrip(cw, ch, &two, 1.0).unwrap();
        assert_eq!(layer2.width, 12 + 2 * 50 + 4);
        assert_eq!(layer2.x, (1024 - layer2.width as i32) / 2);
        assert_premul(&layer2);

        // Empty items / invalid opacity / too-small windows.
        assert!(render_filmstrip(cw, ch, &[], 1.0).is_none());
        assert!(render_filmstrip(cw, ch, &single, 0.0).is_none());
        assert!(render_filmstrip(cw, ch, &single, -0.3).is_none());
        assert!(render_filmstrip(cw, ch, &single, f32::NAN).is_none());
        assert!(render_filmstrip(61, 768, &single, 1.0).is_none());
        assert!(render_filmstrip(1024, 117, &single, 1.0).is_none());
        assert!(render_filmstrip(0, 0, &single, 1.0).is_none());

        // Exact minimum size for one tile fits at the top-left corner.
        let min = render_filmstrip(62, 118, &single, 1.0).unwrap();
        assert_eq!((min.x, min.y), (0, 0));
        let too_narrow = render_filmstrip(61, 118, &single, 1.0);
        assert!(too_narrow.is_none());
        let too_short = render_filmstrip(62, 117, &single, 1.0);
        assert!(too_short.is_none());

        // Opacity scales every premultiplied channel; >= 1 is full.
        let half = render_filmstrip(cw, ch, &two, 0.5).unwrap();
        let above = render_filmstrip(cw, ch, &two, 2.0).unwrap();
        assert_eq!(above.data, layer2.data);
        for (f, h) in layer2.data.iter().zip(half.data.iter()) {
            assert_eq!(*h, (*f as f32 * 0.5).round() as u8);
        }
        assert_premul(&half);
    }
}
