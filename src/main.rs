#![windows_subsystem = "windows"]
#![allow(unsafe_op_in_unsafe_fn)]

use mirsani_foto::image;
use mirsani_foto::model::{Frame, ImageBuffer, ImageDraw, OverlayLayer, ViewTransform};
use mirsani_foto::monitor::{self, MonitorInfo, RectI};
use mirsani_foto::pipeline::{DecodeOutcome, ImagePipeline, JobPayload};
use mirsani_foto::render::{RenderOutcome, Renderer};
use mirsani_foto::settings::Settings;
use mirsani_foto::transition::{self, TransitionKind};
use mirsani_foto::ui::{self, Action, FilmstripItem};
use mirsani_foto::viewer::ViewerState;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Arc;
use std::time::Instant;
use windows::core::{w, BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint,
    MonitorFromWindow, ScreenToClient, UpdateWindow, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OPENFILENAMEW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
    OFN_PATHMUSTEXIST,
};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_SWITCH_GPU: u32 = WM_APP + 1;
const TIMER_POLL: usize = 1;
const TIMER_SLIDESHOW: usize = 2;
const TIMER_ANIM: usize = 3;
const TIMER_PRESENT: usize = 4;
const TIMER_ZOOM: usize = 5;
const ZOOM_FRAME_MS: u32 = 15;
const SLIDESHOW_MS: u32 = 3500;
const POLL_MS: u32 = 10;
const ANIM_MS: u32 = 16;
const PRESENT_POLL_MS: u32 = 1;
const TRANSITION_MS: f32 = 420.0;
/// Alpha of the dark fullscreen backdrop that dims the desktop behind the photo.
const DIM_BACKDROP_ALPHA: u8 = 150;
type DirtyRect = (i32, i32, u32, u32);

// Numeric Win32 constants that are stable across SDKs and avoid extra imports.
const HTCLIENT: isize = 1;
const HTTRANSPARENT: isize = -1;
const WM_NCHITTEST: u32 = 0x0084;
const WM_DROPFILES: u32 = 0x0233;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_DISPLAYCHANGE: u32 = 0x007E;
const MF_STRING_LOCAL: u32 = 0x0000;
const TPM_RETURNCMD_LOCAL: u32 = 0x0100;
const TPM_RIGHTBUTTON_LOCAL: u32 = 0x0002;
const VK_SHIFT_LOCAL: i32 = 0x10;
const VK_CONTROL_LOCAL: i32 = 0x11;
const VK_MENU_LOCAL: i32 = 0x12;

static APP_PTR: AtomicPtr<AppState> = AtomicPtr::new(ptr::null_mut());

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn key_down(vk: i32) -> bool {
    unsafe { (GetKeyState(vk) as u16 & 0x8000) != 0 }
}

fn slideshow_interval_ms() -> u32 {
    std::env::var("PHOTOVIEWER_SLIDESHOW_MS")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .map(|ms| ms.clamp(150, 60_000))
        .unwrap_or(SLIDESHOW_MS)
}

struct StartupTrace {
    start: Instant,
    path: Option<PathBuf>,
}

impl StartupTrace {
    fn new() -> Self {
        let path = std::env::var_os("PHOTOVIEWER_STARTUP_LOG").map(PathBuf::from);
        if let Some(p) = &path {
            let _ = std::fs::write(p, b"");
        }
        Self {
            start: Instant::now(),
            path,
        }
    }

    fn mark(&self, label: &str) {
        if let Some(path) = &self.path {
            let line = format!(
                "{}.{:06} {}\n",
                self.start.elapsed().as_secs(),
                self.start.elapsed().subsec_micros(),
                label
            );
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                use std::io::Write;
                let _ = f.write_all(line.as_bytes());
            }
        }
    }
}

#[derive(Clone)]
struct DisplayedImage {
    buffer: Arc<ImageBuffer>,
    /// Logical full-image dimensions used for fit/zoom/hit-testing.
    logical: (u32, u32),
    is_preview: bool,
}

struct TransitionPrev {
    buffer: Arc<ImageBuffer>,
    transform: ViewTransform,
}

struct ImageCache {
    order: VecDeque<PathBuf>,
    entries: HashMap<PathBuf, Arc<ImageBuffer>>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl ImageCache {
    fn new() -> Self {
        Self {
            order: VecDeque::new(),
            entries: HashMap::new(),
            bytes: 0,
            max_entries: 4,
            max_bytes: 160 * 1024 * 1024,
        }
    }

    fn get(&self, path: &Path) -> Option<Arc<ImageBuffer>> {
        self.entries.get(path).cloned()
    }

    fn insert(&mut self, path: PathBuf, image: Arc<ImageBuffer>) {
        let size = image.data.len();
        if size > self.max_bytes {
            return;
        }
        if let Some(old) = self.entries.remove(&path) {
            self.bytes = self.bytes.saturating_sub(old.data.len());
            if let Some(pos) = self.order.iter().position(|p| p == &path) {
                self.order.remove(pos);
            }
        }
        self.entries.insert(path.clone(), image);
        self.order.push_back(path);
        self.bytes += size;
        while self.order.len() > self.max_entries || self.bytes > self.max_bytes {
            let Some(old_path) = self.order.pop_front() else {
                break;
            };
            if let Some(old) = self.entries.remove(&old_path) {
                self.bytes = self.bytes.saturating_sub(old.data.len());
            }
        }
    }
}

struct ThumbCache {
    order: VecDeque<PathBuf>,
    entries: HashMap<PathBuf, Arc<ImageBuffer>>,
    pending: HashSet<PathBuf>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl ThumbCache {
    fn new() -> Self {
        Self {
            order: VecDeque::new(),
            entries: HashMap::new(),
            pending: HashSet::new(),
            bytes: 0,
            max_entries: 16,
            max_bytes: 64 * 1024 * 1024,
        }
    }

    fn get(&self, path: &Path) -> Option<Arc<ImageBuffer>> {
        self.entries.get(path).cloned()
    }

    fn insert(&mut self, path: PathBuf, image: Arc<ImageBuffer>) {
        let size = image.data.len();
        if size > self.max_bytes {
            return;
        }
        if let Some(old) = self.entries.remove(&path) {
            self.bytes = self.bytes.saturating_sub(old.data.len());
            if let Some(pos) = self.order.iter().position(|p| p == &path) {
                self.order.remove(pos);
            }
        }
        self.entries.insert(path.clone(), image);
        self.order.push_back(path);
        self.bytes += size;
        while self.order.len() > self.max_entries || self.bytes > self.max_bytes {
            let Some(old_path) = self.order.pop_front() else {
                break;
            };
            if let Some(old) = self.entries.remove(&old_path) {
                self.bytes = self.bytes.saturating_sub(old.data.len());
            }
        }
    }
}

struct AppState {
    hwnd: HWND,
    width: u32,
    height: u32,
    window_x: i32,
    window_y: i32,
    monitor: Option<HMONITOR>,
    monitor_work: (i32, i32, i32, i32),
    simulated_monitor: bool,
    renderer: Renderer,
    viewer: ViewerState,
    folder_files: Vec<PathBuf>,
    pipeline: ImagePipeline,
    cache: ImageCache,
    thumbs: ThumbCache,
    current: Option<DisplayedImage>,
    transition_prev: Option<TransitionPrev>,
    transition_start: Option<Instant>,
    transition_kind: TransitionKind,
    open_anim_start: Option<Instant>,
    open_anim_frames: u32,
    image_error: Option<String>,
    pending_full: Option<(u64, PathBuf)>,
    settings: Settings,
    force_cpu: bool,
    gpu_attempted: bool,
    force_render_fail_once: bool,
    fullscreen: bool,
    recreating_window: bool,
    favorite: bool,
    bar_hover: Option<Action>,
    bar_pressed: Option<Action>,
    close_hover: bool,
    close_pressed: bool,
    filmstrip_visible: bool,
    dragging: bool,
    drag_last: (i32, i32),
    slideshow_timer_active: bool,
    anim_timer_active: bool,
    present_timer_active: bool,
    pending_was_dirty: bool,
    awaiting_upload_redraw: bool,
    zoom_timer_active: bool,
    zoom_tick_last: Option<Instant>,
    zoom_anim_frames: u32,
    first_paint_seen: bool,
    trace: StartupTrace,
}

impl AppState {
    fn new(
        hwnd: HWND,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        monitor: Option<HMONITOR>,
        monitor_work: (i32, i32, i32, i32),
        simulated_monitor: bool,
        fullscreen: bool,
        force_cpu: bool,
        settings: Settings,
        trace: StartupTrace,
    ) -> Result<Self, String> {
        let mut renderer = Renderer::new_cpu(hwnd, width.max(1), height.max(1))?;
        let mut viewer = ViewerState::new();
        viewer.set_viewport(width.max(1), height.max(1));
        if fullscreen {
            let (sx, sy, sw, sh) = ui::image_safe_rect(width.max(1), height.max(1));
            viewer.set_safe_area(sx, sy, sw, sh);
        } else {
            viewer.clear_safe_area();
        }
        if width == 0 || height == 0 {
            // ensure renderer matches positive minimum even on degenerate screens
            renderer.resize(width.max(1), height.max(1))?;
        }
        Ok(Self {
            hwnd,
            width: width.max(1),
            height: height.max(1),
            window_x: x,
            window_y: y,
            monitor,
            monitor_work,
            simulated_monitor,
            renderer,
            viewer,
            folder_files: Vec::new(),
            pipeline: ImagePipeline::new(3),
            cache: ImageCache::new(),
            thumbs: ThumbCache::new(),
            current: None,
            transition_prev: None,
            transition_start: None,
            transition_kind: TransitionKind::Crossfade,
            open_anim_start: None,
            open_anim_frames: 0,
            image_error: None,
            pending_full: None,
            settings,
            force_cpu,
            gpu_attempted: false,
            force_render_fail_once: std::env::var("PHOTOVIEWER_FORCE_RENDER_FAIL")
                .map(|v| v == "1")
                .unwrap_or(false),
            fullscreen,
            recreating_window: false,
            favorite: false,
            bar_hover: None,
            bar_pressed: None,
            close_hover: false,
            close_pressed: false,
            filmstrip_visible: false,
            dragging: false,
            drag_last: (0, 0),
            slideshow_timer_active: false,
            anim_timer_active: false,
            present_timer_active: false,
            pending_was_dirty: false,
            awaiting_upload_redraw: false,
            zoom_timer_active: false,
            zoom_tick_last: None,
            zoom_anim_frames: 0,
            first_paint_seen: false,
            trace,
        })
    }

    fn current_name(&self) -> Option<String> {
        self.viewer
            .current_path()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
    }

    fn update_title(&self) {
        let suffix = if self.fullscreen {
            format!(" ({})", self.renderer.backend_name())
        } else {
            String::new()
        };
        let title = if self.image_error.is_some() {
            format!(
                "Unable to open {} - mirsani foto{suffix}",
                self.current_name().unwrap_or_else(|| "image".into()),
            )
        } else if let Some(name) = self.current_name() {
            format!("{name} - mirsani foto{suffix}")
        } else {
            format!("mirsani foto{suffix}")
        };
        let w = wide(&title);
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(w.as_ptr()));
        }
    }

    fn clip_dirty(x: i32, y: i32, w: i32, h: i32) -> Option<DirtyRect> {
        if w <= 0 || h <= 0 {
            return None;
        }
        Some((x, y, w as u32, h as u32))
    }

    fn toolbar_dirty(&self) -> Option<DirtyRect> {
        let bw = ui::TOOLBAR_WIDTH as i32;
        let bh = ui::TOOLBAR_HEIGHT as i32;
        let x = (self.width as i32 - bw) / 2 - 8;
        let y = self.height as i32 - bh - ui::TOOLBAR_BOTTOM_MARGIN as i32 - 8;
        Self::clip_dirty(x, y, bw + 16, bh + 16)
    }

    fn close_dirty(&self) -> Option<DirtyRect> {
        let (x, y, w, h) = ui::close_button_rect(self.width, self.height)?;
        Self::clip_dirty(x - 6, y - 6, w as i32 + 12, h as i32 + 12)
    }

    fn filmstrip_dirty(&self) -> Option<DirtyRect> {
        let w = 480i32;
        let h = 60i32;
        let x = (self.width as i32 - w) / 2;
        let y = self.height as i32 - 124;
        Self::clip_dirty(x, y, w, h)
    }

    fn union_dirty(a: Option<DirtyRect>, b: Option<DirtyRect>) -> Option<DirtyRect> {
        match (a, b) {
            (Some((ax, ay, aw, ah)), Some((bx, by, bw, bh))) => {
                let x0 = ax.min(bx);
                let y0 = ay.min(by);
                let x1 = (ax + aw as i32).max(bx + bw as i32);
                let y1 = (ay + ah as i32).max(by + bh as i32);
                Self::clip_dirty(x0, y0, x1 - x0, y1 - y0)
            }
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    fn start_present_timer(&mut self) {
        if !self.present_timer_active {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_PRESENT, PRESENT_POLL_MS, None);
            }
            self.present_timer_active = true;
        }
    }

    fn stop_present_timer(&mut self) {
        if self.present_timer_active {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PRESENT);
            }
            self.present_timer_active = false;
        }
    }

    fn render_now(&mut self, dirty: Option<DirtyRect>) {
        if self.renderer.is_gpu() && self.force_render_fail_once {
            self.force_render_fail_once = false;
            self.awaiting_upload_redraw = false;
            self.trace.mark("gpu_render_error: simulated");
            if self.renderer.fallback_to_cpu(self.hwnd, self.width, self.height).is_ok() {
                self.trace.mark("fallback_to_cpu");
                self.ensure_windowed_presentation(false);
                self.apply_window_styles();
                self.update_title();
            }
            self.render_now(None);
            return;
        }
        if !self.first_paint_seen {
            self.first_paint_seen = true;
            self.trace.mark("first_paint");
        }
        let mut overlays: Vec<OverlayLayer> = Vec::new();
        if self.fullscreen {
            if let Some(layer) = ui::render_caption(self.width, self.height, 1.0) {
                overlays.push(layer);
            }
            if self.filmstrip_visible {
                let layer = self.build_filmstrip_layer();
                if let Some(layer) = layer {
                    overlays.push(layer);
                }
            }
            if let Some(layer) = ui::render_action_bar(
                self.width,
                self.height,
                self.bar_hover,
                self.bar_pressed,
                self.viewer.slideshow_playing(),
                1.0,
            ) {
                overlays.push(layer);
            }
            if let Some(layer) = ui::render_close_button(
                self.width,
                self.height,
                self.close_hover,
                self.close_pressed,
                1.0,
            ) {
                overlays.push(layer);
            }
        }
        let cur_base = self.current.as_ref().map(|d| self.display_transform(d));
        let (mut current_transform, mut current_opacity, previous_transform) = match (
            &self.current,
            &self.transition_prev,
            self.transition_start,
            cur_base,
        ) {
            (Some(_), Some(prev), Some(start), Some(cur)) => {
                let raw_t = (start.elapsed().as_secs_f32() * 1000.0 / TRANSITION_MS).clamp(0.0, 1.0);
                let tf = transition::apply(
                    self.transition_kind,
                    raw_t,
                    prev.transform,
                    cur,
                    self.width as f32,
                    self.height as f32,
                );
                (Some(tf.current), tf.current_opacity, Some(tf.previous))
            }
            (_, Some(prev), _, maybe_cur) => (
                maybe_cur,
                if self.current.is_some() { 0.0 } else { 1.0 },
                Some(prev.transform),
            ),
            _ => (cur_base, 1.0, None),
        };
        // Spring "haptic" open: scale up from 86% with a soft overshoot, short
        // upward glide, and quick ease-out opacity fade. Not combined with the
        // slideshow transition (which has its own transform/opacity treatment).
        if self.transition_start.is_none() {
            if let (Some(start), Some(transform)) =
                (self.open_anim_start, current_transform.as_mut())
            {
                let pose =
                    transition::open_animation(start.elapsed().as_secs_f32() * 1000.0);
                transform.scale *= pose.scale;
                transform.pan[1] += pose.offset_y;
                current_opacity *= pose.opacity;
            }
        }
        let outcome = {
            let current_image = self.current.as_ref().map(|d| ImageDraw {
                image: &d.buffer,
                transform: current_transform.unwrap_or(ViewTransform {
                    scale: 1.0,
                    pan: [0.0, 0.0],
                    rotation: 0,
                }),
                opacity: current_opacity,
            });
            let previous_image = self.transition_prev.as_ref().map(|p| ImageDraw {
                image: &p.buffer,
                transform: previous_transform.unwrap_or(p.transform),
                opacity: 1.0,
            });
            let frame = Frame {
                width: self.width.max(1),
                height: self.height.max(1),
                background: if self.fullscreen {
                    [0, 0, 0, DIM_BACKDROP_ALPHA]
                } else {
                    [0, 0, 0, 255]
                },
                image: current_image,
                previous: previous_image,
                overlays: &overlays,
                dirty,
            };
            self.renderer.render(&frame)
        };
        match outcome {
            Ok(RenderOutcome::Presented) => {
                if dirty.is_some() {
                    self.trace.mark("dirty_presented");
                }
                self.pending_was_dirty = false;
                self.awaiting_upload_redraw = false;
                self.stop_present_timer();
            }
            Ok(RenderOutcome::Pending) => {
                self.pending_was_dirty = dirty.is_some();
                self.awaiting_upload_redraw = self.renderer.needs_upload_recompose();
                self.trace.mark("render_deferred");
                self.start_present_timer();
            }
            Err(err) => {
                self.awaiting_upload_redraw = false;
                if self.renderer.is_gpu() {
                    self.trace.mark(&format!("gpu_render_error: {}", err));
                    if self.renderer.fallback_to_cpu(self.hwnd, self.width, self.height).is_ok() {
                        self.trace.mark("fallback_to_cpu");
                        self.ensure_windowed_presentation(false);
                        self.apply_window_styles();
                        self.update_title();
                        self.render_now(None);
                    }
                }
            }
        }
    }

    fn redraw(&mut self) {
        self.render_now(None);
    }

    fn redraw_dirty(&mut self, dirty: Option<DirtyRect>) {
        self.render_now(dirty);
    }

    fn redraw_bar(&mut self) {
        let dirty = self.toolbar_dirty();
        self.render_now(dirty);
    }

    fn redraw_filmstrip_or_bar(
        &mut self,
        bar_changed: bool,
        film_changed: bool,
        close_changed: bool,
    ) {
        let mut dirty = None;
        if bar_changed {
            dirty = Self::union_dirty(dirty, self.toolbar_dirty());
        }
        if close_changed {
            dirty = Self::union_dirty(dirty, self.close_dirty());
        }
        if film_changed && self.filmstrip_visible {
            dirty = Self::union_dirty(dirty, self.filmstrip_dirty());
        }
        if dirty.is_some() {
            self.render_now(dirty);
        } else if film_changed {
            // filmstrip disappeared: previous surface still has it, so redraw that region too
            let d = self.filmstrip_dirty();
            self.render_now(d);
        }
    }

    fn ensure_zoom_timer(&mut self) {
        if self.viewer.is_zoom_animating() {
            if !self.zoom_timer_active {
                self.zoom_timer_active = true;
                self.zoom_tick_last = Some(Instant::now());
                self.zoom_anim_frames = 0;
                unsafe {
                    let _ = SetTimer(Some(self.hwnd), TIMER_ZOOM, ZOOM_FRAME_MS, None);
                }
                self.trace.mark("zoom_anim_start");
            }
        } else if self.zoom_timer_active {
            self.stop_zoom_timer();
        }
    }

    fn stop_zoom_timer(&mut self) {
        if self.zoom_timer_active {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_ZOOM);
            }
            self.zoom_timer_active = false;
            self.zoom_tick_last = None;
        }
    }

    fn drive_zoom_animation(&mut self) {
        let now = Instant::now();
        let dt_ms = self
            .zoom_tick_last
            .map(|t| (now - t).as_secs_f32() * 1000.0)
            .unwrap_or(ZOOM_FRAME_MS as f32)
            .clamp(0.1, 50.0);
        self.zoom_tick_last = Some(now);
        let active = self.viewer.advance_zoom_animation(dt_ms);
        self.zoom_anim_frames += 1;
        if active {
            self.redraw();
        } else {
            self.trace
                .mark(&format!("zoom_anim_end frames={}", self.zoom_anim_frames));
            self.stop_zoom_timer();
            self.redraw();
        }
    }

    fn poll_present(&mut self) {
        match self.renderer.poll_present() {
            Ok(RenderOutcome::Presented) => {
                self.trace.mark("render_polled_presented");
                if self.pending_was_dirty {
                    self.trace.mark("dirty_presented");
                    self.pending_was_dirty = false;
                }
                self.stop_present_timer();
                if self.awaiting_upload_redraw {
                    // Placeholder tile(s) were drawn while async uploads were in flight;
                    // they are now published, so re-render once to show the real tiles.
                    self.awaiting_upload_redraw = false;
                    self.trace.mark("upload_recompose");
                    self.redraw();
                }
            }
            Ok(RenderOutcome::Pending) => {}
            Err(err) => {
                self.pending_was_dirty = false;
                self.awaiting_upload_redraw = false;
                self.stop_present_timer();
                if self.renderer.is_gpu() {
                    self.trace.mark(&format!("gpu_render_error: {}", err));
                    if self.renderer.fallback_to_cpu(self.hwnd, self.width, self.height).is_ok() {
                        self.trace.mark("fallback_to_cpu");
                        self.ensure_windowed_presentation(false);
                        self.apply_window_styles();
                        self.update_title();
                        self.render_now(None);
                    }
                }
            }
        }
    }

    fn display_transform(&self, display: &DisplayedImage) -> ViewTransform {
        Self::transform_for(display, self.viewer.transform())
    }

    fn transform_for(display: &DisplayedImage, base: ViewTransform) -> ViewTransform {
        let logical_w = display.logical.0.max(1) as f32;
        let buffer_w = display.buffer.width.max(1) as f32;
        let ratio = if display.is_preview { buffer_w / logical_w } else { 1.0 };
        ViewTransform {
            scale: base.scale * ratio,
            pan: base.pan,
            rotation: base.rotation,
        }
    }

    fn build_filmstrip_layer(&self) -> Option<OverlayLayer> {
        let n = self.folder_files.len();
        if n == 0 {
            return None;
        }
        let cur = self.viewer.current_index().min(n - 1);
        let visible_count = 8usize;
        let count = n.min(visible_count);
        let start = if n <= visible_count {
            0
        } else {
            (cur.saturating_sub((count - 1) / 2)).min(n - count)
        };
        let owned: Vec<Option<Arc<ImageBuffer>>> = (start..start + count)
            .map(|i| {
                if i == cur {
                    None
                } else {
                    self.thumbs.get(&self.folder_files[i])
                }
            })
            .collect();
        let mut items: Vec<FilmstripItem<'_>> = Vec::with_capacity(count);
        for (slot, i) in (start..start + count).enumerate() {
            let selected = i == cur;
            let thumb: Option<&ImageBuffer> = if selected {
                self.current.as_ref().map(|d| d.buffer.as_ref())
            } else {
                owned[slot].as_deref()
            };
            items.push(FilmstripItem { thumbnail: thumb, selected });
        }
        ui::render_filmstrip(self.width, self.height, &items, 1.0)
    }

    fn request_visible_thumbs(&mut self) {
        let n = self.folder_files.len();
        if n == 0 {
            return;
        }
        let cur = self.viewer.current_index().min(n - 1);
        let count = n.min(8);
        let start = if n <= 8 {
            0
        } else {
            (cur.saturating_sub((count - 1) / 2)).min(n - count)
        };
        let mut requested_any = false;
        for i in start..start + count {
            let path = self.folder_files[i].clone();
            if self.thumbs.get(&path).is_some() || self.thumbs.pending.contains(&path) {
                continue;
            }
            if self.viewer.current_path() == Some(path.as_path()) {
                continue;
            }
            self.thumbs.pending.insert(path.clone());
            self.pipeline.request_thumbnail(&path);
            requested_any = true;
        }
        if requested_any {
            self.ensure_poll_timer();
        }
    }

    fn ensure_poll_timer(&self) {
        if self.pending_full.is_some() || !self.thumbs.pending.is_empty() {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_POLL, POLL_MS, None);
            }
        } else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_POLL);
            }
        }
    }

    fn stop_poll_timer(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_POLL);
        }
    }

    fn ensure_anim_state(&mut self) {
        let transition_active = self.transition_prev.is_some() && self.current.is_some();
        let open_active = self.open_anim_start.is_some() && self.current.is_some();
        let active = transition_active || open_active;
        if active && !self.anim_timer_active {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_ANIM, ANIM_MS, None);
            }
            self.anim_timer_active = true;
        } else if !active && self.anim_timer_active {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
            }
            self.anim_timer_active = false;
        }
    }

    fn public_path(target: &Path) -> PathBuf {
        if target.is_absolute() {
            target.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(target)
        }
    }

    fn scan_folder_for(target: &Path) -> (Vec<PathBuf>, usize) {
        let abs = Self::public_path(target);
        let dir = abs.parent().unwrap_or_else(|| Path::new("."));
        let target_name = abs
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase());
        let mut files: Vec<PathBuf> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_file() && image::is_supported_extension(&p) {
                    files.push(p);
                }
            }
        }
        files.sort_by(|a, b| {
            let an = a
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let bn = b
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            an.cmp(&bn)
        });
        let mut index = files.iter().position(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .as_deref()
                == target_name.as_deref()
        });
        if index.is_none() {
            files.push(abs);
            index = Some(files.len() - 1);
        }
        (files, index.unwrap_or(0))
    }

    fn open_target(&mut self, target: &Path) {
        let (files, index) = if target.is_dir() {
            let mut files: Vec<PathBuf> = Vec::new();
            if let Ok(rd) = std::fs::read_dir(target) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_file() && image::is_supported_extension(&p) {
                        files.push(p);
                    }
                }
            }
            files.sort_by(|a, b| {
                a.file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .cmp(
                        &b.file_name()
                            .map(|n| n.to_string_lossy().to_ascii_lowercase()),
                    )
            });
            (files, 0)
        } else {
            Self::scan_folder_for(target)
        };
        self.folder_files = files.clone();
        self.stop_zoom_timer();
        self.viewer.load_files(files, index);
        self.current = None;
        self.image_error = None;
        self.pending_full = None;
        self.transition_prev = None;
        self.transition_start = None;
        self.open_anim_start = None;
        self.open_anim_frames = 0;
        self.ensure_anim_state();
        self.pipeline.cancel_pending();
        self.thumbs.pending.clear();
        self.ensure_poll_timer();
        self.begin_current_load();
    }

    fn begin_current_load(&mut self) {
        let Some(path) = self.viewer.current_path().map(|p| p.to_path_buf()) else {
            self.current = None;
            self.image_error = None;
            self.update_title();
            self.redraw();
            return;
        };
        self.settings.remember_file(&path);
        self.image_error = None;
        if let Some(img) = self.cache.get(&path) {
            self.pipeline.cancel_pending();
            self.pending_full = None;
            self.stop_poll_timer();
            let display = DisplayedImage {
                logical: (img.width, img.height),
                buffer: img,
                is_preview: false,
            };
            self.trace.mark("image_from_cache");
            self.show_image(display, "cache");
            self.ensure_poll_timer();
            return;
        }
        self.current = None;
        let generation = self.pipeline.request_pair(&path);
        self.pending_full = Some((generation, path));
        self.trace.mark("decode_requested");
        self.ensure_poll_timer();
        self.update_title();
        self.redraw();
    }

    fn show_image(&mut self, display: DisplayedImage, source: &str) {
        let logical = display.logical;
        let first_visible = self.current.is_none();
        if self.current.is_none() || self.viewer.image_size() != Some(logical) {
            self.viewer.set_image_size(logical.0, logical.1);
        }
        let is_preview = display.is_preview;
        self.current = Some(display);
        self.image_error = None;
        if self.transition_prev.is_some() && self.transition_start.is_none() {
            self.transition_start = Some(Instant::now());
            self.trace.mark(&format!(
                "transition_start kind={}",
                self.transition_kind.name()
            ));
        }
        if first_visible && self.transition_start.is_none() {
            self.open_anim_start = Some(Instant::now());
            self.open_anim_frames = 0;
            self.trace.mark("open_anim_start");
        }
        if let Some(path) = self.viewer.current_path().map(|p| p.to_path_buf()) {
            self.favorite = self.settings.is_favorite(&path);
            self.trace.mark(&format!("favorite_restored={}", self.favorite));
        }
        self.ensure_anim_state();
        let backend = self.renderer.backend_name();
        if is_preview {
            self.trace.mark(&format!("preview_displayed backend={}", backend));
            if first_visible {
                self.trace.mark(&format!("image_displayed backend={} mode=preview", backend));
            }
        } else {
            self.trace.mark(&format!("image_full_displayed backend={}", backend));
            if first_visible || source == "cache" || source == "full" {
                self.trace.mark(&format!("image_displayed backend={} mode=full", backend));
            }
        }
        self.update_title();
        if first_visible {
            self.request_visible_thumbs();
        }
        self.redraw();
    }

    fn navigate(&mut self, forward: bool) {
        if self.viewer.is_empty() {
            return;
        }
        let slideshow = self.viewer.slideshow_playing();
        let captured_prev = if slideshow {
            self.current.as_ref().map(|d| TransitionPrev {
                buffer: Arc::clone(&d.buffer),
                transform: self.display_transform(d),
            })
        } else {
            None
        };
        let changed = if forward {
            self.viewer.next()
        } else {
            self.viewer.prev()
        };
        if changed.is_some() {
            self.stop_zoom_timer();
            self.open_anim_start = None;
            self.open_anim_frames = 0;
            self.transition_prev = captured_prev;
            self.transition_start = None;
            self.ensure_anim_state();
            self.current = None;
            self.image_error = None;
            self.pending_full = None;
            self.stop_poll_timer();
            self.pipeline.cancel_pending();
            self.trace.mark(if forward { "navigate_next" } else { "navigate_prev" });
            self.begin_current_load();
            self.ensure_poll_timer();
        }
    }

    fn handle_decode_outcomes(&mut self) {
        while let Some(outcome) = self.pipeline.try_recv() {
            self.handle_decode_outcome(outcome);
        }
        self.ensure_poll_timer();
    }

    fn handle_decode_outcome(&mut self, outcome: DecodeOutcome) {
        match outcome.result {
            Ok(JobPayload::Preview(preview)) => {
                let Some((generation, ref pending_path)) = self.pending_full else {
                    return;
                };
                if outcome.generation != generation || &outcome.path != pending_path {
                    return;
                }
                if self.current.as_ref().map(|d| d.is_preview) == Some(false) {
                    return;
                }
                let display = DisplayedImage {
                    logical: (preview.display_width, preview.display_height),
                    buffer: Arc::new(preview.image),
                    is_preview: true,
                };
                self.show_image(display, "preview");
            }
            Ok(JobPayload::Full(buffer)) => {
                let Some((generation, ref pending_path)) = self.pending_full else {
                    return;
                };
                if outcome.generation != generation || &outcome.path != pending_path {
                    return;
                }
                if !self.pipeline.is_current(generation) {
                    return;
                }
                self.pending_full = None;
                let img = Arc::new(buffer);
                self.cache.insert(outcome.path, Arc::clone(&img));
                let display = DisplayedImage {
                    logical: (img.width, img.height),
                    buffer: img,
                    is_preview: false,
                };
                self.show_image(display, "full");
                self.ensure_poll_timer();
            }
            Ok(JobPayload::Thumbnail(image)) => {
                let path = outcome.path.clone();
                self.thumbs.pending.remove(&path);
                let img = Arc::new(image);
                self.thumbs.insert(path.clone(), img);
                if self.filmstrip_visible {
                    let d = self.filmstrip_dirty();
                    self.redraw_dirty(d);
                }
                self.ensure_poll_timer();
            }
            Err(err) => {
                if outcome.generation == 0 {
                    // Thumbnail decode failed (e.g. isolated worker abort): clear the
                    // in-flight marker so the placeholder stays and later hovers retry.
                    self.thumbs.pending.remove(&outcome.path);
                    self.ensure_poll_timer();
                    return;
                }
                // Only a current full-decode failure is surfaced; preview failures are ignored upstream.
                let Some((generation, ref pending_path)) = self.pending_full else {
                    return;
                };
                if outcome.generation != generation || &outcome.path != pending_path {
                    return;
                }
                if !self.pipeline.is_current(generation) {
                    return;
                }
                self.pending_full = None;
                if self.current.is_none() {
                    self.image_error = Some(err.clone());
                    self.trace.mark("decode_error");
                    self.update_title();
                    self.redraw();
                }
                self.ensure_poll_timer();
            }
        }
    }

    fn toggle_slideshow(&mut self) {
        if self.viewer.is_empty() {
            return;
        }
        self.viewer.toggle_slideshow();
        if self.viewer.slideshow_playing() {
            unsafe {
                let _ = SetTimer(
                    Some(self.hwnd),
                    TIMER_SLIDESHOW,
                    slideshow_interval_ms(),
                    None,
                );
            }
            self.slideshow_timer_active = true;
            self.trace.mark("slideshow_start");
        } else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_SLIDESHOW);
            }
            self.slideshow_timer_active = false;
            self.trace.mark("slideshow_stop");
        }
        self.redraw_bar();
    }

    fn work_area_for_monitor(monitor: Option<HMONITOR>) -> (i32, i32, i32, i32) {
        unsafe {
            if let Some(hmon) = monitor {
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                    let r = mi.rcWork;
                    return (r.left, r.top, r.right - r.left, r.bottom - r.top);
                }
            }
            let sw = GetSystemMetrics(SM_CXSCREEN).max(640);
            let sh = GetSystemMetrics(SM_CYSCREEN).max(480);
            (0, 0, sw, sh)
        }
    }

    fn compute_windowed_rect(work: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
        let (wx, wy, ww, wh) = work;
        let w = ((ww as f32 * 0.7) as i32).clamp(640, ww);
        let h = ((wh as f32 * 0.7) as i32).clamp(480, wh);
        (wx + (ww - w) / 2, wy + (wh - h) / 2, w, h)
    }

    fn update_viewer_layout(&mut self, w: u32, h: u32) {
        self.viewer.set_viewport(w.max(1), h.max(1));
        if self.fullscreen {
            let (sx, sy, sw, sh) = ui::image_safe_rect(w.max(1), h.max(1));
            self.viewer.set_safe_area(sx, sy, sw, sh);
        } else {
            self.viewer.clear_safe_area();
        }
    }

    fn client_size(hwnd: HWND) -> (u32, u32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        (
            (rc.right - rc.left).max(1) as u32,
            (rc.bottom - rc.top).max(1) as u32,
        )
    }

    /// Keep the native frame/backdrop style in sync with the active mode and
    /// backend: fullscreen is a borderless layered/DComp overlay, windowed is a
    /// standard Windows frame with an opaque GDI/DComp client area.
    fn apply_window_styles(&mut self) {
        let style = if self.fullscreen {
            WS_POPUP
        } else {
            WS_OVERLAPPEDWINDOW
        };
        let hwnd = self.hwnd;
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let layered = WS_EX_LAYERED.0 as isize;
            let no_redirect = WS_EX_NOREDIRECTIONBITMAP.0 as isize;
            let desired_ex = if self.renderer.uses_direct_composition() {
                (ex | no_redirect) & !layered
            } else if self.fullscreen {
                ex | layered
            } else {
                ex & !(layered | no_redirect)
            };
            let desired_style = style.0 as isize;
            if GetWindowLongPtrW(hwnd, GWL_STYLE) == desired_style && ex == desired_ex {
                return;
            }
            let was_visible = IsWindowVisible(hwnd).as_bool();
            if was_visible {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, desired_style);
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired_ex);
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
            if was_visible {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
        }
    }

    fn needs_clean_windowed_window(&self) -> bool {
        if self.fullscreen || self.renderer.uses_direct_composition() {
            return false;
        }
        let ex = unsafe { GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) };
        ex & WS_EX_NOREDIRECTIONBITMAP.0 as isize != 0
    }

    /// Recreate the top-level window so it can switch between the layered /
    /// DirectComposition fullscreen surface and a plain GDI-capable standard
    /// window. `WS_EX_NOREDIRECTIONBITMAP` cannot be added after creation and is
    /// not removable in place, so CPU/layered fallback windows need a fresh
    /// HWND when entering windowed mode.
    fn recreate_window(
        &mut self,
        style: WINDOW_STYLE,
        ex_style: WINDOW_EX_STYLE,
        rect: (i32, i32, i32, i32),
    ) -> Result<(), String> {
        let old_hwnd = self.hwnd;
        let new_hwnd = unsafe {
            let hinstance =
                GetModuleHandleW(None).map_err(|err| format!("GetModuleHandleW: {err}"))?;
            let hwnd = CreateWindowExW(
                ex_style,
                w!("MirsaniFotoWindow"),
                w!("mirsani foto"),
                style,
                rect.0,
                rect.1,
                rect.2.max(1),
                rect.3.max(1),
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .map_err(|err| format!("CreateWindowExW(recreate): {err}"))?;
            let big_icon = load_brand_icon(
                hinstance.into(),
                GetSystemMetrics(SM_CXICON),
                GetSystemMetrics(SM_CYICON),
            );
            let small_icon = load_brand_icon(
                hinstance.into(),
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
            );
            if !big_icon.0.is_null() {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(big_icon.0 as isize)),
                );
            }
            if !small_icon.0.is_null() {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(small_icon.0 as isize)),
                );
            }
            hwnd
        };
        self.recreating_window = true;
        self.hwnd = new_hwnd;
        self.renderer.set_hwnd(new_hwnd);
        unsafe {
            let _ = DestroyWindow(old_hwnd);
            self.recreating_window = false;
            DragAcceptFiles(new_hwnd, true);
            if self.slideshow_timer_active {
                let _ = SetTimer(
                    Some(new_hwnd),
                    TIMER_SLIDESHOW,
                    slideshow_interval_ms(),
                    None,
                );
            }
            if self.anim_timer_active {
                let _ = SetTimer(Some(new_hwnd), TIMER_ANIM, ANIM_MS, None);
            }
            if self.present_timer_active {
                let _ = SetTimer(Some(new_hwnd), TIMER_PRESENT, PRESENT_POLL_MS, None);
            }
            if self.zoom_timer_active {
                let _ = SetTimer(Some(new_hwnd), TIMER_ZOOM, ZOOM_FRAME_MS, None);
            }
            if self.pending_full.is_some() || !self.thumbs.pending.is_empty() {
                let _ = SetTimer(Some(new_hwnd), TIMER_POLL, POLL_MS, None);
            }
        }
        self.trace.mark("window_recreated");
        self.update_title();
        let (cw, ch) = Self::client_size(new_hwnd);
        self.apply_geometry(rect.0, rect.1, cw as i32, ch as i32);
        unsafe {
            let _ = ShowWindow(new_hwnd, SW_SHOW);
            let _ = SetForegroundWindow(new_hwnd);
            let _ = UpdateWindow(new_hwnd);
        }
        Ok(())
    }

    fn ensure_windowed_presentation(&mut self, centered: bool) {
        if !self.needs_clean_windowed_window() {
            return;
        }
        let rect = if centered {
            Self::compute_windowed_rect(self.monitor_work)
        } else {
            let mut wr = RECT::default();
            if unsafe { GetWindowRect(self.hwnd, &mut wr) }.is_ok() {
                (wr.left, wr.top, wr.right - wr.left, wr.bottom - wr.top)
            } else {
                Self::compute_windowed_rect(self.monitor_work)
            }
        };
        if let Err(err) =
            self.recreate_window(WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0), rect)
        {
            self.trace.mark(&format!("window_recreate_error: {err}"));
        }
    }

    fn apply_geometry(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.window_x = x;
        self.window_y = y;
        self.width = w.max(1) as u32;
        self.height = h.max(1) as u32;
        self.update_viewer_layout(self.width, self.height);
        if self.zoom_timer_active && !self.viewer.is_zoom_animating() {
            self.stop_zoom_timer();
        }
        if let Err(err) = self.renderer.resize(self.width, self.height) {
            self.trace.mark(&format!("renderer_resize_error: {}", err));
            if self.renderer.is_gpu()
                && self
                    .renderer
                    .fallback_to_cpu(self.hwnd, self.width, self.height)
                    .is_ok()
            {
                self.awaiting_upload_redraw = false;
                self.ensure_windowed_presentation(false);
                self.apply_window_styles();
                self.trace.mark("fallback_to_cpu_after_resize");
                self.update_title();
            }
        }
        self.redraw();
    }

    fn reposition_current_mode(&mut self) {
        let rect = if self.fullscreen {
            self.monitor_work
        } else {
            Self::compute_windowed_rect(self.monitor_work)
        };
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                rect.0,
                rect.1,
                rect.2,
                rect.3,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
        }
        let (cw, ch) = Self::client_size(self.hwnd);
        self.apply_geometry(rect.0, rect.1, cw as i32, ch as i32);
    }

    fn toggle_window_mode(&mut self) {
        self.fullscreen = !self.fullscreen;
        self.trace.mark(if self.fullscreen { "window_fullscreen" } else { "window_windowed" });
        self.update_title();
        self.bar_hover = None;
        self.bar_pressed = None;
        self.close_hover = false;
        self.close_pressed = false;
        self.filmstrip_visible = false;
        self.dragging = false;
        let _ = unsafe { ReleaseCapture() };
        self.ensure_windowed_presentation(true);
        self.apply_window_styles();
        self.reposition_current_mode();
    }

    fn toggle_favorite(&mut self) {
        if let Some(path) = self.viewer.current_path().map(|p| p.to_path_buf()) {
            self.favorite = self.settings.toggle_favorite(&path);
            self.settings.save();
        } else {
            self.favorite = !self.favorite;
        }
        self.trace.mark(if self.favorite { "favorite_on" } else { "favorite_off" });
    }

    fn cycle_transition_kind(&mut self) {
        self.transition_kind = self.transition_kind.next();
        self.trace
            .mark(&format!("transition_kind={}", self.transition_kind.name()));
    }

    fn open_file_dialog(&mut self) {
        let filter: Vec<u16> =
            "Image files\0*.jpg;*.jpeg;*.png;*.tif;*.tiff;*.bmp;*.webp;*.gif;*.ico;*.svg\0All files\0*.*\0\0"
                .encode_utf16()
                .collect();
        let mut file_buf = vec![0u16; 1024];
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            nFilterIndex: 1,
            lpstrFile: PWSTR(file_buf.as_mut_ptr()),
            nMaxFile: file_buf.len() as u32,
            Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY,
            ..Default::default()
        };
        unsafe {
            let ok = GetOpenFileNameW(&mut ofn).as_bool();
            if ok {
                let len = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
                if len > 0 {
                    let path = PathBuf::from(OsString::from_wide(&file_buf[..len]));
                    self.open_target(&path);
                }
            }
        }
    }

    fn show_popup_menu(&mut self) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let cmd = unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(hmenu, MENU_ITEM_FLAGS(MF_STRING_LOCAL), 1, w!("Open..."));
            let _ = AppendMenuW(
                hmenu,
                MENU_ITEM_FLAGS(MF_STRING_LOCAL),
                2,
                w!("Fullscreen / Windowed"),
            );
            let _ = AppendMenuW(hmenu, MENU_ITEM_FLAGS(MF_STRING_LOCAL), 3, w!("Cycle Transition"));
            let _ = AppendMenuW(hmenu, MENU_ITEM_FLAGS(MF_STRING_LOCAL), 4, w!("Exit"));
            let _ = SetForegroundWindow(self.hwnd);
            let flags = TRACK_POPUP_MENU_FLAGS(TPM_RETURNCMD_LOCAL | TPM_RIGHTBUTTON_LOCAL);
            let cmd = TrackPopupMenu(hmenu, flags, pt.x, pt.y, Some(0), self.hwnd, None);
            let _ = DestroyMenu(hmenu);
            cmd.0
        };
        match cmd {
            1 => self.open_file_dialog(),
            2 => self.toggle_window_mode(),
            3 => self.cycle_transition_kind(),
            4 => {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
            _ => {}
        }
    }

    fn handle_action(&mut self, action: Action) {
        let mut full_redraw = false;
        let mut bar_redraw = false;
        match action {
            Action::OneToOne => {
                self.viewer.set_actual_size_animated(None);
                self.ensure_zoom_timer();
                full_redraw = true;
            }
            Action::Slideshow => {
                self.toggle_slideshow();
                bar_redraw = true;
            }
            Action::RotateCcw => {
                self.viewer.rotate_ccw();
                full_redraw = true;
            }
            Action::RotateCw => {
                self.viewer.rotate_cw();
                full_redraw = true;
            }
        }
        self.trace.mark(&format!("action_{:?}", action));
        if full_redraw {
            self.redraw();
        } else if bar_redraw {
            self.redraw_bar();
        }
    }

    fn on_resize_event(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let w = (rc.right - rc.left).max(1) as u32;
        let h = (rc.bottom - rc.top).max(1) as u32;
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
            self.update_viewer_layout(w, h);
            if self.zoom_timer_active && !self.viewer.is_zoom_animating() {
                self.stop_zoom_timer();
            }
            if let Err(err) = self.renderer.resize(w, h) {
                self.trace.mark(&format!("renderer_resize_error: {}", err));
                if self.renderer.is_gpu()
                    && self.renderer.fallback_to_cpu(self.hwnd, w, h).is_ok()
                {
                    self.awaiting_upload_redraw = false;
                    self.ensure_windowed_presentation(false);
                    self.apply_window_styles();
                    self.trace.mark("fallback_to_cpu_after_resize");
                    self.update_title();
                }
            }
            self.redraw();
        }
    }

    /// True when the client-space point lies over the displayed image.
    fn point_in_image(&self, cx: i32, cy: i32) -> bool {
        if let Some(d) = &self.current {
            let t = self.viewer.transform();
            let cx0 = self.width as f32 / 2.0 + t.pan[0];
            let cy0 = self.height as f32 / 2.0 + t.pan[1];
            let dx = cx as f32 - cx0;
            let dy = cy as f32 - cy0;
            let (u, v) = match t.rotation % 4 {
                0 => (dx, dy),
                1 => (dy, -dx),
                2 => (-dx, -dy),
                3 => (-dy, dx),
                _ => (dx, dy),
            };
            if t.scale > 1.0e-4 {
                // `u`/`v` are already in screen pixels (inverse-rotated); compare
                // against the image's displayed half-extents in screen pixels.
                let half_w_screen = d.logical.0 as f32 * 0.5 * t.scale;
                let half_h_screen = d.logical.1 as f32 * 0.5 * t.scale;
                if u.abs() <= half_w_screen && v.abs() <= half_h_screen {
                    return true;
                }
            }
        }
        false
    }

    fn point_in_content(&self, _cx: i32, _cy: i32) -> bool {
        // The dark dim backdrop covers the whole window and is interactive so
        // clicks outside the image reach the viewer (to leave fullscreen).
        true
    }

    fn update_filmstrip_visibility(&mut self, x: i32, y: i32) -> bool {
        let inside = ui::filmstrip_hover_rect(self.width, self.height)
            .map(|(rx, ry, rw, rh)| {
                let hover_slot_y = ry.saturating_sub(46);
                x >= rx && x < rx + rw as i32 && y >= hover_slot_y && y < ry + rh as i32
            })
            .unwrap_or(false);
        if inside != self.filmstrip_visible {
            self.filmstrip_visible = inside;
            if inside {
                self.request_visible_thumbs();
            }
            true
        } else {
            false
        }
    }

    /// Re-enumerate monitors after `WM_DISPLAYCHANGE` / `WM_DPICHANGED` and update
    /// the selected monitor + work area. Returns `true` when the selected work area
    /// changed. In simulated-multi-monitor runs, a hot-plug can be simulated by
    /// writing a new layout (same syntax as `PHOTOVIEWER_TEST_MONITOR_LAYOUT`) to the
    /// file named by `PHOTOVIEWER_TEST_HOTPLUG_LAYOUT_FILE`.
    fn refresh_monitor_after_display_change(&mut self) -> bool {
        let mut wr = RECT::default();
        let rect = if unsafe { GetWindowRect(self.hwnd, &mut wr) }.is_ok() {
            rect_i(wr)
        } else {
            RectI::new(
                self.window_x,
                self.window_y,
                self.window_x + self.width as i32,
                self.window_y + self.height as i32,
            )
        };
        if self.simulated_monitor {
            let Some(file) = std::env::var_os("PHOTOVIEWER_TEST_HOTPLUG_LAYOUT_FILE") else {
                return false;
            };
            let Ok(text) = std::fs::read_to_string(&file) else {
                return false;
            };
            let infos = parse_simulated_layout(&text);
            if infos.is_empty() {
                return false;
            }
            let Some(idx) = monitor::monitor_nearest_rect(&infos, rect) else {
                return false;
            };
            let work = work_tuple(infos[idx].work);
            if work == self.monitor_work {
                return false;
            }
            self.monitor_work = work;
            self.trace
                .mark(&format!("display_layout_changed work={:?}", work));
            return true;
        }
        let entries = enumerate_monitors();
        if entries.is_empty() {
            return false;
        }
        let infos: Vec<MonitorInfo> = entries.iter().map(|e| e.info).collect();
        let Some(idx) = monitor::monitor_nearest_rect(&infos, rect) else {
            return false;
        };
        let new_work = work_tuple(infos[idx].work);
        let changed = new_work != self.monitor_work;
        self.monitor = Some(entries[idx].handle);
        self.monitor_work = new_work;
        changed
    }

    fn switch_gpu(&mut self) {
        if self.force_cpu {
            self.trace.mark("gpu_disabled_by_flag");
            return;
        }
        if self.gpu_attempted {
            return;
        }
        self.gpu_attempted = true;
        self.trace.mark("gpu_switch_begin");
        if std::env::var("PHOTOVIEWER_FORCE_GPU_FAIL").map(|v| v == "1").unwrap_or(false) {
            self.trace.mark("gpu_failed: simulated");
            self.update_title();
            self.redraw();
            return;
        }
        match self.renderer.try_switch_to_gpu(self.hwnd, self.width, self.height) {
            Ok(()) => {
                self.apply_window_styles();
                self.trace.mark("gpu_ready");
                self.trace.mark(&format!(
                    "presentation_path={}",
                    if self.renderer.uses_direct_composition() {
                        "dcomp"
                    } else {
                        "layered"
                    }
                ));
                self.update_title();
                self.redraw();
            }
            Err(err) => {
                self.trace.mark(&format!("gpu_failed: {}", err));
                self.apply_window_styles();
                self.update_title();
                self.redraw();
            }
        }
    }

    unsafe fn handle(&mut self, _hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(self.hwnd, &mut ps);
                let _ = EndPaint(self.hwnd, &ps);
                if !self.fullscreen {
                    // Standard framed windows have no layered surface to retain
                    // pixels across invalidations; repaint from the presenter.
                    self.render_now(None);
                }
                LRESULT(0)
            }
            WM_SIZE => {
                if wparam.0 != SIZE_MINIMIZED as usize {
                    self.on_resize_event();
                }
                LRESULT(0)
            }
            WM_NCHITTEST => {
                if !self.fullscreen {
                    return DefWindowProcW(self.hwnd, msg, wparam, lparam);
                }
                let sx = (lparam.0 & 0xffff) as u16 as i16 as i32;
                let sy = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32;
                let mut pt = POINT { x: sx, y: sy };
                if ScreenToClient(self.hwnd, &mut pt).as_bool()
                    && self.point_in_content(pt.x, pt.y)
                {
                    LRESULT(HTCLIENT)
                } else {
                    LRESULT(HTTRANSPARENT)
                }
            }
            WM_SWITCH_GPU => {
                self.switch_gpu();
                LRESULT(0)
            }
            WM_TIMER => {
                let id = wparam.0;
                match id {
                    TIMER_POLL => self.handle_decode_outcomes(),
                    TIMER_SLIDESHOW => {
                        if self.viewer.slideshow_playing() {
                            self.navigate(true);
                        } else {
                            let _ = KillTimer(Some(self.hwnd), TIMER_SLIDESHOW);
                            self.slideshow_timer_active = false;
                        }
                    }
                    TIMER_ANIM => {
                        let mut need_redraw = false;
                        if let Some(start) = self.transition_start {
                            if start.elapsed().as_secs_f32() * 1000.0 >= TRANSITION_MS
                                || self.current.is_none()
                            {
                                if self.transition_prev.is_some() && self.current.is_some() {
                                    self.trace.mark(&format!(
                                        "transition_end kind={}",
                                        self.transition_kind.name()
                                    ));
                                }
                                if self.current.is_some() {
                                    self.transition_prev = None;
                                    self.transition_start = None;
                                }
                                need_redraw = true;
                            } else {
                                need_redraw = true;
                            }
                        }
                        if let Some(start) = self.open_anim_start {
                            if self.current.is_none() {
                                self.open_anim_start = None;
                                self.open_anim_frames = 0;
                            } else if start.elapsed().as_secs_f32() * 1000.0
                                >= transition::OPEN_ANIMATION_MS
                            {
                                self.open_anim_frames += 1;
                                self.trace.mark(&format!(
                                    "open_anim_end frames={}",
                                    self.open_anim_frames
                                ));
                                self.open_anim_start = None;
                                need_redraw = true;
                            } else {
                                self.open_anim_frames += 1;
                                need_redraw = true;
                            }
                        }
                        self.ensure_anim_state();
                        if need_redraw {
                            self.redraw();
                        }
                    }
                    TIMER_PRESENT => self.poll_present(),
                    TIMER_ZOOM => self.drive_zoom_animation(),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_xy(lparam);
                if self.dragging && self.bar_pressed.is_none() {
                    let dx = (x - self.drag_last.0) as f32;
                    let dy = (y - self.drag_last.1) as f32;
                    self.drag_last = (x, y);
                    self.viewer.pan_by(dx, dy);
                    if self.zoom_timer_active && !self.viewer.is_zoom_animating() {
                        self.stop_zoom_timer();
                    }
                    self.redraw();
                    return LRESULT(0);
                }
                if !self.fullscreen {
                    return LRESULT(0);
                }
                let mut bar_changed = false;
                let close_hover = ui::close_button_hit(self.width, self.height, x, y);
                let mut close_changed = false;
                if close_hover != self.close_hover {
                    self.close_hover = close_hover;
                    close_changed = true;
                }
                let hover = if close_hover {
                    None
                } else {
                    ui::hit_test(self.width, self.height, x, y)
                };
                if hover != self.bar_hover {
                    self.bar_hover = hover;
                    bar_changed = true;
                }
                let film_changed = self.update_filmstrip_visibility(x, y);
                if bar_changed || film_changed || close_changed {
                    self.redraw_filmstrip_or_bar(bar_changed, film_changed, close_changed);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lparam);
                if self.fullscreen {
                    if ui::close_button_hit(self.width, self.height, x, y) {
                        self.close_pressed = true;
                        self.close_hover = true;
                        self.redraw_dirty(self.close_dirty());
                        return LRESULT(0);
                    }
                    if let Some(action) = ui::hit_test(self.width, self.height, x, y) {
                        self.bar_pressed = Some(action);
                        self.bar_hover = Some(action);
                        self.redraw_bar();
                    } else if self.current.is_some()
                        && !self.point_in_image(x, y)
                        && y < self.height as i32 - 170
                    {
                        // Clicking the dimmed area outside the photo leaves fullscreen.
                        self.toggle_window_mode();
                        return LRESULT(0);
                    } else if self.point_in_image(x, y) && y < self.height as i32 - 170 {
                        self.dragging = true;
                        self.drag_last = (x, y);
                        let _ = SetCapture(self.hwnd);
                        self.trace.mark("drag_start");
                    }
                } else if self.point_in_image(x, y) {
                    self.dragging = true;
                    self.drag_last = (x, y);
                    let _ = SetCapture(self.hwnd);
                    self.trace.mark("drag_start");
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_xy(lparam);
                if self.close_pressed {
                    self.close_pressed = false;
                    let over = ui::close_button_hit(self.width, self.height, x, y);
                    self.close_hover = over;
                    if over {
                        let _ = DestroyWindow(self.hwnd);
                    } else {
                        self.redraw_dirty(self.close_dirty());
                    }
                    return LRESULT(0);
                }
                if let Some(action) = self.bar_pressed.take() {
                    self.bar_hover = ui::hit_test(self.width, self.height, x, y);
                    self.handle_action(action);
                } else if self.dragging {
                    self.dragging = false;
                    let _ = ReleaseCapture();
                    self.trace.mark("drag_end");
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                self.show_popup_menu();
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = lparam_xy(lparam);
                self.dragging = false;
                let chrome_ok = !self.fullscreen
                    || (ui::hit_test(self.width, self.height, x, y).is_none()
                        && !ui::close_button_hit(self.width, self.height, x, y));
                let area_ok = !self.fullscreen || y < self.height as i32 - 170;
                if chrome_ok && area_ok && self.point_in_image(x, y) {
                    if self.viewer.is_fit() {
                        self.viewer.set_actual_size_animated(None);
                    } else {
                        self.viewer.reset_fit_animated();
                    }
                    self.ensure_zoom_timer();
                    self.redraw();
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = (((wparam.0 >> 16) & 0xffff) as u16 as i16) as i32;
                let sx = (lparam.0 & 0xffff) as u16 as i16 as i32;
                let sy = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32;
                let mut pt = POINT { x: sx, y: sy };
                let anchor = if ScreenToClient(self.hwnd, &mut pt).as_bool() {
                    Some([pt.x as f32, pt.y as f32])
                } else {
                    None
                };
                if delta != 0 {
                    let notches = delta as f32 / 120.0;
                    let factor = if notches > 0.0 {
                        1.25f32.powf(notches)
                    } else {
                        0.8f32.powf(-notches)
                    };
                    self.viewer.zoom_by_animated(factor, anchor);
                    self.ensure_zoom_timer();
                    self.trace.mark(&format!("wheel_zoom delta={}", delta));
                    self.redraw();
                }
                LRESULT(0)
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut core::ffi::c_void);
                let len = DragQueryFileW(hdrop, 0, None) as usize;
                if len > 0 {
                    let mut buf = vec![0u16; len + 1];
                    let copied = DragQueryFileW(hdrop, 0, Some(&mut buf)) as usize;
                    DragFinish(hdrop);
                    if copied > 0 {
                        let path = PathBuf::from(OsString::from_wide(&buf[..copied]));
                        self.open_target(&path);
                    }
                } else {
                    DragFinish(hdrop);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = (wparam.0 & 0xff) as u8;
                const VK_ESCAPE: u8 = 0x1B;
                const VK_LEFT: u8 = 0x25;
                const VK_RIGHT: u8 = 0x27;
                const VK_SPACE: u8 = 0x20;
                const VK_RETURN: u8 = 0x0D;
                const VK_F11: u8 = 0x7A;
                const VK_ADD: u8 = 0x6B;
                const VK_SUBTRACT: u8 = 0x6D;
                const VK_OEM_PLUS: u8 = 0xBB;
                const VK_OEM_MINUS: u8 = 0xBD;
                match vk {
                    VK_LEFT => self.navigate(false),
                    VK_RIGHT => self.navigate(true),
                    VK_ADD | VK_OEM_PLUS => {
                        self.viewer.zoom_in_animated(None);
                        self.ensure_zoom_timer();
                        self.redraw();
                    }
                    VK_SUBTRACT | VK_OEM_MINUS => {
                        self.viewer.zoom_out_animated(None);
                        self.ensure_zoom_timer();
                        self.redraw();
                    }
                    b'0' => {
                        self.viewer.reset_fit_animated();
                        self.ensure_zoom_timer();
                        self.redraw();
                    }
                    b'R' => {
                        if key_down(VK_SHIFT_LOCAL) {
                            self.viewer.rotate_ccw();
                        } else {
                            self.viewer.rotate_cw();
                        }
                        self.redraw();
                    }
                    b'T' => self.cycle_transition_kind(),
                    b'O' => {
                        if key_down(VK_CONTROL_LOCAL) || key_down(VK_MENU_LOCAL) {
                            self.open_file_dialog();
                        }
                    }
                    b'F' => {
                        self.toggle_favorite();
                        self.redraw_bar();
                    }
                    VK_SPACE => self.toggle_slideshow(),
                    VK_RETURN | VK_F11 => {
                        self.toggle_window_mode();
                    }
                    VK_ESCAPE => {
                        if self.bar_pressed.is_some() {
                            self.bar_pressed = None;
                            self.redraw_bar();
                        } else if self.viewer.slideshow_playing() {
                            self.toggle_slideshow();
                        } else {
                            let _ = DestroyWindow(self.hwnd);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                let layout_changed = self.refresh_monitor_after_display_change();
                if self.fullscreen {
                    self.reposition_current_mode();
                } else if layout_changed {
                    // Hot-plug or resolution change in windowed mode: recenter on the
                    // selected monitor's new work area instead of staying off-screen.
                    self.reposition_current_mode();
                } else {
                    self.on_resize_event();
                }
                self.trace.mark("display_changed");
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(self.hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                if !self.recreating_window {
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(self.hwnd, msg, wparam, lparam),
        }
    }
}

fn lparam_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xffff) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32;
    (x, y)
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = APP_PTR.load(Ordering::Acquire);
    if !ptr.is_null() {
        let app = &mut *ptr;
        return app.handle(hwnd, msg, wparam, lparam);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

struct MonitorEntry {
    handle: HMONITOR,
    info: MonitorInfo,
}

fn rect_i(r: RECT) -> RectI {
    RectI::new(r.left, r.top, r.right, r.bottom)
}

fn work_tuple(r: RectI) -> (i32, i32, i32, i32) {
    (r.left, r.top, r.width(), r.height())
}

fn monitor_info_for(hmon: HMONITOR) -> Option<MonitorInfo> {
    unsafe {
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            Some(MonitorInfo {
                monitor: rect_i(mi.rcMonitor),
                work: rect_i(mi.rcWork),
            })
        } else {
            None
        }
    }
}

unsafe extern "system" fn enum_monitor_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _lprc: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<MonitorEntry>);
    if let Some(info) = monitor_info_for(hmon) {
        list.push(MonitorEntry { handle: hmon, info });
    }
    BOOL(1)
}

fn enumerate_monitors() -> Vec<MonitorEntry> {
    let mut list: Vec<MonitorEntry> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut list as *mut Vec<MonitorEntry> as isize),
        );
    }
    list.retain(|m| !m.handle.0.is_null());
    list
}

fn parse_rect_i(text: &str) -> Option<RectI> {
    let parts: Vec<i32> = text
        .split(',')
        .map(|p| p.trim().parse::<i32>().ok())
        .collect::<Option<Vec<i32>>>()?;
    if parts.len() != 4 {
        return None;
    }
    Some(RectI::new(parts[0], parts[1], parts[2], parts[3]))
}

fn parse_simulated_layout(layout: &str) -> Vec<MonitorInfo> {
    let mut infos = Vec::new();
    for part in layout.split('|') {
        let sides: Vec<&str> = part.split(';').collect();
        if sides.len() != 2 {
            continue;
        }
        let Some(mon_text) = sides[0].trim().strip_prefix("mon=") else {
            continue;
        };
        let Some(work_text) = sides[1].trim().strip_prefix("work=") else {
            continue;
        };
        let (Some(monitor), Some(work)) = (parse_rect_i(mon_text), parse_rect_i(work_text)) else {
            continue;
        };
        infos.push(MonitorInfo { monitor, work });
    }
    infos
}

fn simulated_monitor_from_env() -> Option<(Option<HMONITOR>, (i32, i32, i32, i32))> {
    let layout = std::env::var("PHOTOVIEWER_TEST_MONITOR_LAYOUT").ok()?;
    let infos = parse_simulated_layout(&layout);
    if infos.is_empty() {
        return None;
    }
    let cursor = std::env::var("PHOTOVIEWER_TEST_CURSOR")
        .ok()
        .and_then(|s| {
            let parts: Vec<i32> = s
                .split(',')
                .map(|p| p.trim().parse::<i32>().ok())
                .collect::<Option<Vec<i32>>>()?;
            if parts.len() == 2 {
                Some((parts[0], parts[1]))
            } else {
                None
            }
        })
        .unwrap_or((0, 0));
    let idx = monitor::select_monitor(&infos, cursor)?;
    let work = infos[idx].work;
    Some((None, work_tuple(work)))
}

fn initial_monitor() -> (Option<HMONITOR>, (i32, i32, i32, i32)) {
    unsafe {
        let mut pt = POINT::default();
        let have_pt = GetCursorPos(&mut pt).is_ok();
        let entries = enumerate_monitors();
        if !entries.is_empty() {
            let infos: Vec<MonitorInfo> = entries.iter().map(|e| e.info).collect();
            let idx = if have_pt {
                monitor::select_monitor(&infos, (pt.x, pt.y)).unwrap_or(0)
            } else {
                0
            };
            return (Some(entries[idx].handle), work_tuple(infos[idx].work));
        }
        let mon = if have_pt {
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(HWND::default(), MONITOR_DEFAULTTONEAREST)
        };
        let work = AppState::work_area_for_monitor(Some(mon));
        (if !mon.0.is_null() { Some(mon) } else { None }, work)
    }
}

fn load_brand_icon(hinstance: HINSTANCE, cx: i32, cy: i32) -> HICON {
    // Resource id 1 is the six-blade shutter icon group compiled from
    // assets/mirsani_foto.ico by build.rs.
    unsafe {
        LoadImageW(
            Some(hinstance),
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            cx.max(16),
            cy.max(16),
            LR_DEFAULTCOLOR,
        )
        .ok()
        .map(|handle| HICON(handle.0))
        .unwrap_or_default()
    }
}

fn real_main() -> Result<(), String> {
    let trace = StartupTrace::new();
    trace.mark("main_start");
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let instance_mutex: HANDLE;
    unsafe {
        let h = CreateMutexW(None, false, w!("Local\\MirsaniFotoMutex_v1"))
            .map_err(|e| format!("CreateMutexW: {e}"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            trace.mark("already_running");
            return Ok(());
        }
        instance_mutex = h;
    }
    let mut force_cpu = std::env::var("PHOTOVIEWER_BACKEND")
        .map(|v| v.eq_ignore_ascii_case("cpu"))
        .unwrap_or(false);
    let mut target: Option<PathBuf> = None;
    let mut start_windowed = false;
    for arg in std::env::args_os().skip(1) {
        let text = arg.to_string_lossy();
        if text == "--cpu" || text == "--no-gpu" {
            force_cpu = true;
        } else if text == "--gpu" {
            force_cpu = false;
        } else if text == "--windowed" {
            start_windowed = true;
        } else if text.starts_with("--") {
            // ignore unknown option
        } else if target.is_none() {
            target = Some(PathBuf::from(arg));
        }
    }
    let settings = Settings::load();
    let initial = target.or_else(|| settings.last_file.clone().filter(|p| p.is_file()));

    let (monitor, work, simulated_monitor) = if let Some(sim) = simulated_monitor_from_env() {
        (sim.0, sim.1, true)
    } else {
        let (m, w) = initial_monitor();
        (m, w, false)
    };
    let fullscreen = !start_windowed;
    let rect = if fullscreen {
        work
    } else {
        AppState::compute_windowed_rect(work)
    };

    unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let big_icon = load_brand_icon(
            hinstance.into(),
            GetSystemMetrics(SM_CXICON),
            GetSystemMetrics(SM_CYICON),
        );
        let small_icon = load_brand_icon(
            hinstance.into(),
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
        );
        let icon = if big_icon.0.is_null() {
            LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
        } else {
            big_icon
        };
        let class_name = w!("MirsaniFotoWindow");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            hCursor: cursor,
            hIcon: icon,
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let ex_style = if !fullscreen {
            WINDOW_EX_STYLE(0)
        } else if force_cpu {
            WS_EX_LAYERED
        } else {
            WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP
        };
        let win_style = if fullscreen {
            WS_POPUP
        } else {
            WS_OVERLAPPEDWINDOW
        };
        let hwnd = CreateWindowExW(
            ex_style,
            class_name,
            w!("mirsani foto"),
            win_style,
            rect.0,
            rect.1,
            rect.2.max(1),
            rect.3.max(1),
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
        if !big_icon.0.is_null() {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big_icon.0 as isize)),
            );
        }
        if !small_icon.0.is_null() {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small_icon.0 as isize)),
            );
        }
        trace.mark("window_created");
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let cw = (rc.right - rc.left).max(1) as u32;
        let ch = (rc.bottom - rc.top).max(1) as u32;
        let app = Box::new(AppState::new(
            hwnd,
            rect.0,
            rect.1,
            cw,
            ch,
            monitor,
            work,
            simulated_monitor,
            fullscreen,
            force_cpu,
            settings,
            trace,
        )?);
        let app_ptr = Box::into_raw(app);
        APP_PTR.store(app_ptr, Ordering::Release);
        let app_ref = &mut *app_ptr;
        app_ref.update_title();
        // CPU-painted layered frame (transparent desktop + caption + toolbar) before decode/GPU.
        app_ref.render_now(None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = UpdateWindow(hwnd);
        app_ref.trace.mark("window_shown");
        DragAcceptFiles(hwnd, true);
        if let Some(init) = initial {
            app_ref.open_target(&init);
        }
        if !force_cpu {
            let _ = PostMessageW(Some(hwnd), WM_SWITCH_GPU, WPARAM(0), LPARAM(0));
        } else {
            app_ref.trace.mark("gpu_disabled_by_flag");
        }
        if std::env::var("PHOTOVIEWER_OPEN_DIALOG_ON_START")
            .map(|v| v == "1")
            .unwrap_or(false)
        {
            app_ref.trace.mark("open_dialog_requested");
            app_ref.open_file_dialog();
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        app_ref.trace.mark("message_loop_end");
        APP_PTR.store(ptr::null_mut(), Ordering::Release);
        let app = Box::from_raw(app_ptr);
        app.settings.save();
        let _ = CloseHandle(instance_mutex);
        Ok(())
    }
}

fn main() {
    if let Some(code) = mirsani_foto::decode_worker::maybe_run_from_args() {
        std::process::exit(code);
    }
    if let Err(err) = real_main() {
        let w = wide(&format!("mirsani foto failed to start:\n{err}"));
        unsafe {
            let _ = MessageBoxW(
                None,
                PCWSTR(w.as_ptr()),
                w!("mirsani foto"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}
