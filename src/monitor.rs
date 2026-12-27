//! Pure multi-monitor placement logic so monitor selection, work-area geometry and
//! windowed sizing can be tested without physical multi-monitor hardware.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }
    pub const fn width(self) -> i32 {
        self.right - self.left
    }
    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }
    pub fn center(self) -> (i32, i32) {
        (self.left + self.width() / 2, self.top + self.height() / 2)
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    /// Squared distance from a point to the rectangle (0 if inside).
    pub fn distance_sq(self, x: i32, y: i32) -> i64 {
        let dx = if x < self.left {
            self.left - x
        } else if x >= self.right {
            x - self.right + 1
        } else {
            0
        };
        let dy = if y < self.top {
            self.top - y
        } else if y >= self.bottom {
            y - self.bottom + 1
        } else {
            0
        };
        (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub monitor: RectI,
    pub work: RectI,
}

/// Choose the monitor containing `point`; if outside all monitors choose the nearest
/// monitor (ties go to the earlier entry), matching `MONITOR_DEFAULTTONEAREST` semantics.
pub fn select_monitor(monitors: &[MonitorInfo], point: (i32, i32)) -> Option<usize> {
    if monitors.is_empty() {
        return None;
    }
    if let Some(i) = monitors.iter().position(|m| m.monitor.contains(point.0, point.1)) {
        return Some(i);
    }
    monitors
        .iter()
        .enumerate()
        .min_by_key(|(_, m)| m.monitor.distance_sq(point.0, point.1))
        .map(|(i, _)| i)
}

/// Centered windowed rectangle at ~70% of the monitor's work area, clamped to at
/// least 640x480 when the work area allows it (same policy as the viewer's F11 mode).
pub fn windowed_rect(work: RectI) -> RectI {
    let ww = work.width().max(1);
    let wh = work.height().max(1);
    let w = ((ww as f32 * 0.7) as i32).clamp(640.min(ww), ww);
    let h = ((wh as f32 * 0.7) as i32).clamp(480.min(wh), wh);
    RectI::new(work.left + (ww - w) / 2, work.top + (wh - h) / 2, work.left + (ww - w) / 2 + w, work.top + (wh - h) / 2 + h)
}

/// Pick the monitor whose monitor rect is nearest to a window rectangle's center
/// (used after a display-change hot-plug event).
pub fn monitor_nearest_rect(monitors: &[MonitorInfo], rect: RectI) -> Option<usize> {
    let c = rect.center();
    if let Some(i) = monitors.iter().position(|m| m.monitor.contains(c.0, c.1)) {
        return Some(i);
    }
    select_monitor(monitors, c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_monitors() -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                monitor: RectI::new(0, 0, 1920, 1080),
                work: RectI::new(0, 0, 1920, 1040),
            },
            MonitorInfo {
                monitor: RectI::new(-1280, 0, 0, 1080),
                work: RectI::new(-1280, 0, 0, 1040),
            },
        ]
    }

    #[test]
    fn selects_monitor_containing_cursor() {
        let ms = two_monitors();
        assert_eq!(select_monitor(&ms, (100, 100)), Some(0));
        assert_eq!(select_monitor(&ms, (-100, 100)), Some(1));
        assert_eq!(select_monitor(&ms, (1920, 500)), Some(0)); // edge belongs to nearest
    }

    #[test]
    fn outside_monitors_picks_nearest() {
        let ms = two_monitors();
        assert_eq!(select_monitor(&ms, (2500, 500)), Some(0));
        assert_eq!(select_monitor(&ms, (-2000, 500)), Some(1));
        assert_eq!(select_monitor(&[], (0, 0)), None);
    }

    #[test]
    fn multi_monitor_work_areas_and_windowed_rect() {
        let ms = two_monitors();
        let w0 = windowed_rect(ms[0].work);
        assert_eq!(w0.width(), 1344);
        assert_eq!(w0.height(), 728);
        assert_eq!(w0.center(), ms[0].work.center());
        let w1 = windowed_rect(ms[1].work);
        assert_eq!(w1.center(), ms[1].work.center());
        assert_eq!(w1.width(), 896);
        assert_eq!(w1.height(), 728);
        assert!(w1.left < 0 && w1.right <= 0);
    }

    #[test]
    fn nearest_monitor_for_window_rect() {
        let ms = two_monitors();
        assert_eq!(monitor_nearest_rect(&ms, RectI::new(-500, 0, -100, 500)), Some(1));
        assert_eq!(monitor_nearest_rect(&ms, RectI::new(100, 0, 500, 500)), Some(0));
    }

    #[test]
    fn tiny_work_area_rect_is_safe() {
        let r = windowed_rect(RectI::new(0, 0, 320, 200));
        assert_eq!(r.width(), 320);
        assert_eq!(r.height(), 200);
        assert_eq!(r.left, 0);
        assert_eq!(r.top, 0);
    }
}
