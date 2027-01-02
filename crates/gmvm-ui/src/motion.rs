//! Material Design 3 motion curves and smooth spring / animation helpers.
//!
//! Reference: https://m3.material.io/styles/motion/easing-and-duration
//! - Emphasized Decelerate (enter): `cubic-bezier(0.05, 0.7, 0.1, 1.0)` (~400ms)
//! - Emphasized Accelerate (exit):  `cubic-bezier(0.3, 0.0, 0.8, 0.15)` (~240ms)
//! - Standard (in-place transitions): `cubic-bezier(0.2, 0.0, 0.0, 1.0)` (~240ms)

/// Evaluate a 1D cubic Bezier curve `B(u)` for control points `(0, p1, p2, 1)`.
#[inline]
fn sample_curve(p1: f32, p2: f32, u: f32) -> f32 {
    let inv = 1.0 - u;
    3.0 * inv * inv * u * p1 + 3.0 * inv * u * u * p2 + u * u * u
}

/// Derivative `dB/du` of the 1D cubic Bezier curve.
#[inline]
fn sample_curve_derivative(p1: f32, p2: f32, u: f32) -> f32 {
    let inv = 1.0 - u;
    3.0 * inv * inv * p1 + 6.0 * inv * u * (p2 - p1) + 3.0 * u * u * (1.0 - p2)
}

/// Evaluate CSS `cubic-bezier(x1, y1, x2, y2)` at normalized time `t` in `[0.0, 1.0]`.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    // Newton-Raphson iterations to invert x(u) = t
    let mut u = t;
    for _ in 0..6 {
        let x = sample_curve(x1, x2, u) - t;
        if x.abs() < 1e-5 {
            break;
        }
        let dx = sample_curve_derivative(x1, x2, u);
        if dx.abs() < 1e-6 {
            break;
        }
        u = (u - x / dx).clamp(0.0, 1.0);
    }
    sample_curve(y1, y2, u).clamp(0.0, 1.0)
}

/// Material Design 3 Emphasized Decelerate — smooth incoming sheet / panel entry.
#[inline]
pub fn m3_emphasized_decelerate(t: f32) -> f32 {
    cubic_bezier(0.05, 0.7, 0.1, 1.0, t)
}

/// Material Design 3 Emphasized Accelerate — crisp outgoing sheet / panel dismissal.
#[inline]
pub fn m3_emphasized_accelerate(t: f32) -> f32 {
    cubic_bezier(0.3, 0.0, 0.8, 0.15, t)
}

/// Material Design 3 Standard easing — tab switches, indicator pills, card hovers.
#[inline]
pub fn m3_standard(t: f32) -> f32 {
    cubic_bezier(0.2, 0.0, 0.0, 1.0, t)
}

/// Critically-damped exponential approach for buttery frame-rate-independent UI interpolation.
#[inline]
pub fn exp_approach(current: f32, target: f32, speed: f32, dt: f32) -> f32 {
    let factor = 1.0 - (-speed * dt.clamp(0.0, 0.05)).exp();
    current + (target - current) * factor
}

/// Tracks open/close progress `[0.0 ..= 1.0]` with separate M3 enter/exit durations
/// and a short compositor warmup so the first visible frame always starts cleanly off-screen.
#[derive(Clone, Debug)]
pub struct SheetMotion {
    pub raw_progress: f32,
    pub opening: bool,
    pub enter_duration: f32,
    pub exit_duration: f32,
    warmup_frames: u8,
}

impl Default for SheetMotion {
    fn default() -> Self {
        Self {
            raw_progress: 0.0,
            opening: true,
            enter_duration: 0.42,
            exit_duration: 0.18,
            warmup_frames: 0,
        }
    }
}

impl SheetMotion {
    pub fn step(&mut self, dt: f32) -> bool {
        if self.opening && self.warmup_frames > 0 {
            self.warmup_frames -= 1;
            return true;
        }
        let dt = dt.clamp(0.0, 1.0 / 30.0);
        if self.opening {
            self.raw_progress = (self.raw_progress + dt / self.enter_duration).min(1.0);
            self.raw_progress < 1.0
        } else {
            self.raw_progress = (self.raw_progress - dt / self.exit_duration).max(0.0);
            self.raw_progress > 0.0
        }
    }

    pub fn eased(&self) -> f32 {
        if self.opening {
            m3_emphasized_decelerate(self.raw_progress)
        } else {
            1.0 - m3_emphasized_accelerate(1.0 - self.raw_progress)
        }
    }

    pub fn is_closed(&self) -> bool {
        !self.opening && self.raw_progress <= 0.001
    }
}

/// Smooth Material Design 3 Shared-Axis / Fade-Through animation for tab switches.
#[derive(Clone, Debug)]
pub struct TabTransition {
    pub progress: f32,
    pub direction: f32,
    pub duration: f32,
}

impl Default for TabTransition {
    fn default() -> Self {
        Self {
            progress: 1.0,
            direction: 1.0,
            duration: 0.24,
        }
    }
}

impl TabTransition {
    pub fn trigger(&mut self, from_idx: usize, to_idx: usize) {
        if from_idx != to_idx {
            self.progress = 0.0;
            self.direction = if to_idx > from_idx { 1.0 } else { -1.0 };
        }
    }

    /// Advance transition; returns `true` while still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.progress < 1.0 {
            let dt = dt.clamp(0.0, 1.0 / 30.0);
            self.progress = (self.progress + dt / self.duration).min(1.0);
            self.progress < 1.0
        } else {
            false
        }
    }

    #[inline]
    pub fn eased(&self) -> f32 {
        m3_emphasized_decelerate(self.progress)
    }

    /// Smooth opacity `[0.15 ..= 1.0]` for fade-through tab content entry.
    #[inline]
    pub fn opacity(&self) -> f32 {
        0.50 + 0.50 * self.eased()
    }

    /// Remaining slide offset in logical pixels (`0.0` once settled).
    #[inline]
    pub fn slide_px(&self, max_distance: f32) -> f32 {
        (1.0 - self.eased()) * max_distance * self.direction
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m3_curves_are_monotonic_and_bounded() {
        let mut prev_dec = 0.0;
        let mut prev_acc = 0.0;
        let mut prev_std = 0.0;
        for step in 0..=20 {
            let t = step as f32 / 20.0;
            let d = m3_emphasized_decelerate(t);
            let a = m3_emphasized_accelerate(t);
            let s = m3_standard(t);
            assert!(d >= prev_dec - 1e-5 && d <= 1.0);
            assert!(a >= prev_acc - 1e-5 && a <= 1.0);
            assert!(s >= prev_std - 1e-5 && s <= 1.0);
            prev_dec = d;
            prev_acc = a;
            prev_std = s;
        }
        assert!((m3_emphasized_decelerate(0.0)).abs() < 1e-5);
        assert!((m3_emphasized_decelerate(1.0) - 1.0).abs() < 1e-5);
        // Emphasized decelerate should be well past 0.5 halfway through
        assert!(m3_emphasized_decelerate(0.5) > 0.8);
    }
}

/// Material Design 3 animated bottom snackbar toast:
/// slides up smoothly from bottom, stays visible for `hold_secs`, then slides back down.
#[derive(Clone, Debug)]
pub struct ToastSnackbar {
    pub message: String,
    pub is_error: bool,
    pub elapsed: f32,
    pub enter_secs: f32,
    pub hold_secs: f32,
    pub exit_secs: f32,
}

impl ToastSnackbar {
    pub fn new(message: impl Into<String>, is_error: bool) -> Self {
        Self {
            message: message.into(),
            is_error,
            elapsed: 0.0,
            enter_secs: 0.30,
            hold_secs: 3.0,
            exit_secs: 0.24,
        }
    }

    /// Advance timer; returns `false` once the snackbar has finished exiting.
    pub fn step(&mut self, dt: f32) -> bool {
        self.elapsed += dt.clamp(0.0, 1.0 / 30.0);
        self.elapsed < (self.enter_secs + self.hold_secs + self.exit_secs)
    }

    /// Normalized visibility in `[0.0 ..= 1.0]` (0 = hidden below bottom edge, 1 = fully shown).
    pub fn visibility(&self) -> f32 {
        if self.elapsed < self.enter_secs {
            m3_emphasized_decelerate(self.elapsed / self.enter_secs)
        } else if self.elapsed < self.enter_secs + self.hold_secs {
            1.0
        } else {
            let exit_t = ((self.elapsed - self.enter_secs - self.hold_secs) / self.exit_secs)
                .clamp(0.0, 1.0);
            1.0 - m3_emphasized_accelerate(exit_t)
        }
    }
}
