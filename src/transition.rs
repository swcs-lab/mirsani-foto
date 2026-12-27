//! Slideshow transition math (own transitions, no original designs copied).
//!
//! The renderer composites `previous` (opaque base) and `current` (over it with
//! `current_opacity`). Transition math adjusts the transforms/opacity only.

use crate::model::ViewTransform;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionKind {
    Crossfade,
    SlideLeft,
    ZoomFade,
}

impl TransitionKind {
    pub const ALL: [TransitionKind; 3] = [
        TransitionKind::Crossfade,
        TransitionKind::SlideLeft,
        TransitionKind::ZoomFade,
    ];

    pub fn next(self) -> Self {
        match self {
            TransitionKind::Crossfade => TransitionKind::SlideLeft,
            TransitionKind::SlideLeft => TransitionKind::ZoomFade,
            TransitionKind::ZoomFade => TransitionKind::Crossfade,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            TransitionKind::Crossfade => "Crossfade",
            TransitionKind::SlideLeft => "SlideLeft",
            TransitionKind::ZoomFade => "ZoomFade",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionFrame {
    pub previous: ViewTransform,
    pub current: ViewTransform,
    pub current_opacity: f32,
    pub previous_opacity: f32,
}

#[inline]
pub fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Compute adjusted transforms/opacity for progress `t` (0 = previous only,
/// 1 = current only). `viewport_w`/`viewport_h` are the full client dimensions.
pub fn apply(
    kind: TransitionKind,
    t: f32,
    prev: ViewTransform,
    cur: ViewTransform,
    viewport_w: f32,
    viewport_h: f32,
) -> TransitionFrame {
    let p = smoothstep(t);
    match kind {
        TransitionKind::Crossfade => TransitionFrame {
            previous: prev,
            current: cur,
            current_opacity: p,
            previous_opacity: 1.0,
        },
        TransitionKind::SlideLeft => {
            let w = viewport_w.max(1.0);
            let mut pv = prev;
            let mut cv = cur;
            pv.pan[0] -= w * p;
            cv.pan[0] += w * (1.0 - p);
            TransitionFrame {
                previous: pv,
                current: cv,
                current_opacity: 1.0,
                previous_opacity: 1.0,
            }
        }
        TransitionKind::ZoomFade => {
            let _ = viewport_h;
            let mut cv = cur;
            cv.scale *= 1.0 + 0.12 * (1.0 - p);
            TransitionFrame {
                previous: prev,
                current: cv,
                current_opacity: p,
                previous_opacity: 1.0,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vt(scale: f32, pan: [f32; 2]) -> ViewTransform {
        ViewTransform { scale, pan, rotation: 0 }
    }

    #[test]
    fn cycle_and_names() {
        let mut k = TransitionKind::Crossfade;
        let mut seen = Vec::new();
        for _ in 0..TransitionKind::ALL.len() {
            seen.push(k.name());
            assert_eq!(k.next().next().next(), k);
            k = k.next();
        }
        assert_eq!(seen, vec!["Crossfade", "SlideLeft", "ZoomFade"]);
        assert_eq!(k, TransitionKind::Crossfade);
    }

    #[test]
    fn smoothstep_endpoints_and_monotonic() {
        assert_eq!(smoothstep(0.0), 0.0);
        assert_eq!(smoothstep(1.0), 1.0);
        assert_eq!(smoothstep(-2.0), 0.0);
        assert_eq!(smoothstep(5.0), 1.0);
        let mut last = 0.0;
        for i in 0..=20 {
            let v = smoothstep(i as f32 / 20.0);
            assert!(v >= last - 1e-6);
            last = v;
        }
        assert!((smoothstep(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn crossfade_blends_previous_to_current() {
        let p = vt(2.0, [0.0, 0.0]);
        let c = vt(3.0, [10.0, 20.0]);
        let a = apply(TransitionKind::Crossfade, 0.0, p, c, 1000.0, 800.0);
        assert_eq!(a.current_opacity, 0.0);
        assert_eq!(a.previous, p);
        assert_eq!(a.current, c);
        let m = apply(TransitionKind::Crossfade, 0.5, p, c, 1000.0, 800.0);
        assert!((m.current_opacity - 0.5).abs() < 1e-6);
        assert_eq!(m.previous, p);
        assert_eq!(m.current, c);
        let z = apply(TransitionKind::Crossfade, 1.0, p, c, 1000.0, 800.0);
        assert_eq!(z.current_opacity, 1.0);
    }

    #[test]
    fn slide_left_endpoints_and_midpoint() {
        let p = vt(1.0, [5.0, 0.0]);
        let c = vt(1.0, [-7.0, 0.0]);
        let a = apply(TransitionKind::SlideLeft, 0.0, p, c, 1000.0, 800.0);
        assert_eq!(a.previous.pan[0], 5.0);
        assert!((a.current.pan[0] - (-7.0 + 1000.0)).abs() < 1e-3);
        assert_eq!(a.current_opacity, 1.0);
        let m = apply(TransitionKind::SlideLeft, 0.5, p, c, 1000.0, 800.0);
        assert!((m.previous.pan[0] - (5.0 - 500.0)).abs() < 1e-3);
        assert!((m.current.pan[0] - (-7.0 + 500.0)).abs() < 1e-3);
        let z = apply(TransitionKind::SlideLeft, 1.0, p, c, 1000.0, 800.0);
        assert!((z.previous.pan[0] - (5.0 - 1000.0)).abs() < 1e-3);
        assert!((z.current.pan[0] - (-7.0)).abs() < 1e-3);
        assert_eq!(z.current_opacity, 1.0);
    }

    #[test]
    fn zoom_fade_endpoints_and_scale_direction() {
        let p = vt(2.0, [0.0, 0.0]);
        let c = vt(3.0, [0.0, 0.0]);
        let a = apply(TransitionKind::ZoomFade, 0.0, p, c, 1000.0, 800.0);
        assert_eq!(a.current_opacity, 0.0);
        assert!((a.current.scale - 3.12 * 1.0).abs() < 1e-3 || (a.current.scale - 3.0 * 1.12).abs() < 1e-3);
        let m = apply(TransitionKind::ZoomFade, 0.5, p, c, 1000.0, 800.0);
        assert!((m.current_opacity - 0.5).abs() < 1e-6);
        assert!((m.current.scale - 3.0 * 1.06).abs() < 1e-4);
        let z = apply(TransitionKind::ZoomFade, 1.0, p, c, 1000.0, 800.0);
        assert_eq!(z.current_opacity, 1.0);
        assert_eq!(z.current.scale, 3.0);
        assert_eq!(z.current.pan, c.pan);
    }
}
