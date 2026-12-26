//! Values that travel instead of jumping.

/// A CSS-style timing curve: the two control points of `cubic-bezier(x1, y1, x2, y2)`.
type Curve = [f32; 4];

/// Starts fast and settles gently.
pub const SETTLE: Curve = [0.22, 1.0, 0.36, 1.0];
/// For fades.
const EASE: Curve = [0.25, 0.1, 0.25, 1.0];

fn curve([x1, y1, x2, y2]: Curve, x: f32) -> f32 {
    if x <= 0.0 || x >= 1.0 {
        return x.clamp(0.0, 1.0);
    }
    let bezier = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..16 {
        let t = (lo + hi) / 2.0;
        if bezier(x1, x2, t) < x { lo = t } else { hi = t }
    }
    bezier(y1, y2, lo)
}

/// A number on its way from one value to another.
pub struct Glide {
    from: f32,
    to: f32,
    start: f64,
    secs: f32,
    curve: Curve,
}

impl Glide {
    pub fn new(v: f32) -> Self {
        Glide { from: v, to: v, start: 0.0, secs: 0.0, curve: EASE }
    }

    /// Heads for `to` from wherever it is now. Asking again for the same value changes nothing.
    pub fn ease(&mut self, to: f32, now: f64, secs: f32, curve: Curve) {
        if to != self.to {
            *self = Glide { from: self.at(now), to, start: now, secs, curve };
        }
    }

    pub fn to(&mut self, to: f32, now: f64, secs: f32) {
        self.ease(to, now, secs, EASE);
    }

    pub fn at(&self, now: f64) -> f32 {
        if !self.moving(now) {
            return self.to;
        }
        self.from + (self.to - self.from) * curve(self.curve, (now - self.start) as f32 / self.secs)
    }

    pub fn moving(&self, now: f64) -> bool {
        now - self.start < self.secs as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_around_midway_does_not_jump() {
        let mut g = Glide::new(0.0);
        g.ease(100.0, 1.0, 0.3, SETTLE);
        let midway = g.at(1.1);
        assert!((50.0..100.0).contains(&midway), "{midway}");
        g.ease(0.0, 1.1, 0.3, SETTLE);
        assert!((g.at(1.1) - midway).abs() < 0.01);
        assert_eq!(g.at(1.5), 0.0);
    }

    #[test]
    fn zero_seconds_is_instant() {
        let mut g = Glide::new(0.0);
        g.ease(7.0, 5.0, 0.0, SETTLE);
        assert_eq!((g.at(5.0), g.moving(5.0)), (7.0, false));
    }
}
