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

/// Duration of the spring image-open animation in milliseconds.
pub const OPEN_ANIMATION_MS: f32 = 480.0;

/// Pose adjustments applied to the image transform/opacity while an image
/// opens: a slight scale-up from 86% with a soft damped-spring overshoot, a
/// short upward glide (12 px -> 0), and a quick ease-out fade-in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpenPose {
    pub scale: f32,
    pub opacity: f32,
    pub offset_y: f32,
}

impl OpenPose {
    pub const START_SCALE: f32 = 0.86;
    pub const START_OFFSET_Y: f32 = 12.0;
    pub const START: OpenPose = OpenPose {
        scale: Self::START_SCALE,
        opacity: 0.0,
        offset_y: Self::START_OFFSET_Y,
    };
    pub const SETTLED: OpenPose = OpenPose {
        scale: 1.0,
        opacity: 1.0,
        offset_y: 0.0,
    };
}

/// Sample the image-open spring at `elapsed_ms`. Invalid/negative time returns
/// the start pose; time at or past `OPEN_ANIMATION_MS` returns the exact settled
/// pose. The scale curve uses an underdamped harmonic oscillator (damping ratio
/// 0.56, natural frequency 19 rad/s) so the image overshoots by ~1.7% and
/// settles like a tactile spring; opacity eases out over the first 45%.
pub fn open_animation(elapsed_ms: f32) -> OpenPose {
    if !elapsed_ms.is_finite() || elapsed_ms <= 0.0 {
        return OpenPose::START;
    }
    if elapsed_ms >= OPEN_ANIMATION_MS {
        return OpenPose::SETTLED;
    }
    let t = elapsed_ms / 1000.0;
    let zeta = 0.56_f32;
    let omega = 19.0_f32;
    let wd = omega * (1.0 - zeta * zeta).sqrt();
    let decay = (-zeta * omega * t).exp();
    let x = decay * ((wd * t).cos() + (zeta * omega / wd) * (wd * t).sin());
    let scale = 1.0 - (1.0 - OpenPose::START_SCALE) * x;
    let offset_y = OpenPose::START_OFFSET_Y * x;
    let fade_t = (elapsed_ms / (OPEN_ANIMATION_MS * 0.45)).clamp(0.0, 1.0);
    let opacity = 1.0 - (1.0 - fade_t).powi(3);
    OpenPose {
        scale,
        opacity,
        offset_y,
    }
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
    fn open_animation_springs_overshoots_and_settles() {
        let start = open_animation(0.0);
        assert_eq!(start, OpenPose::START);
        assert_eq!(start.scale, 0.86);
        assert_eq!(start.opacity, 0.0);
        assert_eq!(start.offset_y, 12.0);
        assert_eq!(open_animation(-5.0), OpenPose::START);
        assert_eq!(open_animation(f32::NAN), OpenPose::START);
        assert_eq!(open_animation(f32::INFINITY), OpenPose::START);
        assert_eq!(open_animation(OPEN_ANIMATION_MS), OpenPose::SETTLED);
        assert_eq!(open_animation(OPEN_ANIMATION_MS + 99.0), OpenPose::SETTLED);

        let mut prev_opacity = 0.0_f32;
        let mut max_scale = 0.0_f32;
        let mut min_scale = f32::MAX;
        let mut max_offset = f32::MIN;
        let mut min_offset = f32::MAX;
        let mut first_scale = start.scale;
        for i in 0..=120 {
            let ms = OPEN_ANIMATION_MS * i as f32 / 120.0;
            let pose = open_animation(ms);
            assert!(pose.scale.is_finite() && pose.opacity.is_finite() && pose.offset_y.is_finite());
            assert!(pose.scale > 0.8 && pose.scale < 1.05, "scale {}", pose.scale);
            assert!(pose.opacity >= prev_opacity - 1e-6);
            assert!((0.0..=1.0).contains(&pose.opacity));
            prev_opacity = pose.opacity;
            max_scale = max_scale.max(pose.scale);
            min_scale = min_scale.min(pose.scale);
            max_offset = max_offset.max(pose.offset_y);
            min_offset = min_offset.min(pose.offset_y);
            if i == 30 {
                first_scale = pose.scale;
            }
        }
        // Starts small, grows, overshoots slightly and returns to 1.0.
        assert!(first_scale > start.scale, "image scale should grow during open");
        assert!(max_scale > 1.005, "spring should overshoot slightly: {max_scale}");
        assert!(max_scale < 1.035, "spring overshoot should stay subtle: {max_scale}");
        assert!(min_scale >= 0.86 - 1e-6, "scale should not dip below start: {min_scale}");
        // Upward glide starts at +12, passes 0, and settles with a tiny negative overshoot.
        assert!(max_offset <= 12.0 + 1e-6 && min_offset < 0.0 && min_offset > -3.0);
        // Opacity fades in quickly (complete before the spring settles).
        assert_eq!(open_animation(OPEN_ANIMATION_MS * 0.45).opacity, 1.0);
        assert_eq!(open_animation(OPEN_ANIMATION_MS * 0.50).opacity, 1.0);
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
