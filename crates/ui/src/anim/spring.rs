//! A spring, solved in closed form.

use super::scale;

/// Reduced-motion-safe analytical damped harmonic oscillator (`x'' + c x' + k (x - target) = 0`,
/// unit mass).
///
/// Solved in closed form for every step, so it is unconditionally stable at any
/// frame rate (60 Hz, 120 Hz, or a stalled frame) and never explodes like
/// explicit Euler integration. [`Self::step`] obeys [`scale`] (Look → Motion,
/// `POSTURE_ANIM_SCALE`, and `gtk-enable-animations`), snapping straight to
/// `target` in one tick under reduced motion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    stiffness: f64,
    damping: f64,
    pub(super) value: f64,
    pub(super) velocity: f64,
    pub(super) target: f64,
    pos_eps: f64,
    vel_eps: f64,
}

impl Spring {
    /// Default pixel settling tolerances: sub-pixel position, imperceptible velocity.
    pub const DEFAULT_POS_EPS: f64 = 0.25;
    pub const DEFAULT_VEL_EPS: f64 = 1.5;
    /// Default stiffness for spatial layout morphs (critically damped, crisp ~280 ms settle).
    pub const MORPH_STIFFNESS: f64 = 680.0;

    /// A spring at rest at `initial` with given `stiffness` (> 0) and `damping` (> 0).
    pub fn new(stiffness: f64, damping: f64, initial: f64) -> Self {
        Self {
            stiffness: stiffness.max(1.0),
            damping: damping.max(0.0),
            value: initial,
            velocity: 0.0,
            target: initial,
            pos_eps: Self::DEFAULT_POS_EPS,
            vel_eps: Self::DEFAULT_VEL_EPS,
        }
    }

    /// A critically-damped spring (`damping = 2 * sqrt(stiffness)`): fastest
    /// settle with zero overshoot.
    pub fn critically_damped(stiffness: f64, initial: f64) -> Self {
        let k = stiffness.max(1.0);
        Self::new(k, 2.0 * k.sqrt(), initial)
    }

    /// Critically-damped preset for spatial slab morphs.
    pub fn morph(initial: f64) -> Self {
        Self::critically_damped(Self::MORPH_STIFFNESS, initial)
    }

    /// Override settling tolerances (e.g. `0.0005, 0.005` for unit scale values).
    pub fn with_epsilon(mut self, pos_eps: f64, vel_eps: f64) -> Self {
        self.pos_eps = pos_eps.max(1e-9);
        self.vel_eps = vel_eps.max(1e-9);
        self
    }

    /// Update spring constants without disturbing current value or velocity.
    pub fn set_params(&mut self, stiffness: f64, damping: f64) {
        self.stiffness = stiffness.max(1.0);
        self.damping = damping.max(0.0);
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    pub fn velocity(&self) -> f64 {
        self.velocity
    }

    /// Retarget mid-flight, preserving current position and velocity.
    pub fn set_target(&mut self, target: f64) {
        if target.is_finite() {
            self.target = target;
        }
    }

    /// Jump straight to `value` at rest (cancels velocity).
    pub fn snap(&mut self, value: f64) {
        if value.is_finite() {
            self.value = value;
            self.target = value;
            self.velocity = 0.0;
        }
    }

    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() <= self.pos_eps && self.velocity.abs() <= self.vel_eps
    }

    /// Advance by `dt_secs` obeying [`scale`] (reduced motion snaps to target
    /// in one step). Returns `true` once settled at `target`.
    pub fn step(&mut self, dt_secs: f64) -> bool {
        self.step_with_scale(dt_secs, scale())
    }

    /// Advance by `dt_secs` with an explicit duration `motion_scale` (`<= 0.0`
    /// snaps immediately, `0.5` runs twice as fast, `2.0` runs half as fast).
    /// Returns `true` once settled.
    pub fn step_with_scale(&mut self, dt_secs: f64, motion_scale: f64) -> bool {
        if !motion_scale.is_finite() || motion_scale <= 0.0 {
            self.value = self.target;
            self.velocity = 0.0;
            return true;
        }
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return self.is_settled();
        }
        self.step_raw(dt_secs / motion_scale)
    }

    /// Exact closed-form analytical advance by `dt` seconds. Returns `true`
    /// once settled at `target`.
    pub fn step_raw(&mut self, dt: f64) -> bool {
        if !dt.is_finite() || dt <= 0.0 {
            return self.is_settled();
        }
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return true;
        }

        let y = self.value - self.target;
        let v = self.velocity;
        let omega = self.stiffness.sqrt();
        let zeta = self.damping / (2.0 * omega);

        let (y_new, v_new) = if (zeta - 1.0).abs() < 1e-4 {
            // Critically damped.
            let e = (-omega * dt).exp();
            let a = y;
            let b = v + omega * y;
            (e * (a + b * dt), e * (v - b * omega * dt))
        } else if zeta < 1.0 {
            // Underdamped.
            let omega_d = omega * (1.0 - zeta * zeta).sqrt();
            let e = (-zeta * omega * dt).exp();
            let (sin, cos) = (omega_d * dt).sin_cos();
            let a = y;
            let b = (v + zeta * omega * y) / omega_d;
            let y_new = e * (a * cos + b * sin);
            let v_new = e
                * ((b * omega_d - a * zeta * omega) * cos - (a * omega_d + b * zeta * omega) * sin);
            (y_new, v_new)
        } else {
            // Overdamped.
            let s = omega * (zeta * zeta - 1.0).sqrt();
            let r1 = -zeta * omega + s;
            let r2 = -zeta * omega - s;
            let c1 = (v - r2 * y) / (r1 - r2);
            let c2 = y - c1;
            let e1 = (r1 * dt).exp();
            let e2 = (r2 * dt).exp();
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        };

        self.value = self.target + y_new;
        self.velocity = v_new;

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            true
        } else {
            false
        }
    }
}
