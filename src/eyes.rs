//! Idle motion and petting from Desk Companion's Phone-Controlled renderer.
//! Keep the original 280 x 240 coordinate system until the final draw.
use serde::{Deserialize, Serialize};
use windows::{
    Win32::Graphics::Direct2D::{Common::*, *},
    core::Result,
};
use windows_numerics::Vector2;

mod petting;
use petting::Petting;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EyeStyle {
    #[default]
    Vector,
    Eilik,
}

pub const DEFAULT_EYE_COLOR: u32 = 0x80e8c0;
const BLINK_END: f32 = 264.;
const FOLLOW_MS: u64 = 5000;

pub struct Eyes {
    pub style: EyeStyle,
    pub color: u32,
    // Negative during the pause, then milliseconds into a synchronized blink.
    blink_ms: f32,
    seed: u32,
    elapsed: f64,
    wait: f32,
    progress: f32,
    duration: f32,
    start: Vector2,
    target: Vector2,
    gaze: Vector2,
    cursor: Option<(i32, i32)>,
    follow_until: Option<u64>,
    pet: Petting,
}

fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

impl Default for Eyes {
    fn default() -> Self {
        Self::new(EyeStyle::Vector)
    }
}

impl Eyes {
    pub fn new(style: EyeStyle) -> Self {
        Self {
            style,
            color: DEFAULT_EYE_COLOR,
            blink_ms: -2300.,
            seed: 0x71b19541,
            elapsed: 0.,
            wait: 600.,
            progress: 1.,
            duration: 130.,
            start: Vector2::default(),
            target: Vector2::default(),
            gaze: Vector2::default(),
            cursor: None,
            follow_until: None,
            pet: Petting::default(),
        }
    }
    #[cfg(test)]
    pub fn blink_frame(style: EyeStyle, ms: u32) -> Self {
        Self {
            blink_ms: ms as f32,
            ..Self::new(style)
        }
    }
    fn random(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.seed >> 8) as f32 / 16777216.
    }
    // Compare screen coordinates, so the island's own hover spring doesn't
    // count as movement. The first sample only establishes a baseline.
    pub fn pointer(&mut self, now: u64, screen: (i32, i32), dx: f32, dy: f32) {
        if self.cursor.replace(screen).is_some_and(|old| old != screen) {
            self.follow_until = Some(now + FOLLOW_MS);
            self.progress = 1.;
            // Preserve direction even far from the face. The soft center lets
            // the eyes cross the midpoint without snapping to the other side.
            self.target = point(
                26. * dx / dx.hypot(dy * 0.55).hypot(72.),
                13. * dy / dy.hypot(dx * 0.5).hypot(34.),
            );
        } else if self.follow_until.is_some_and(|end| now >= end) {
            self.follow_until = None;
            self.start = self.gaze;
            self.target = Vector2::default();
            self.duration = 320.;
            self.progress = 0.;
        }
    }
    pub fn stroke(&mut self, now: u64, x: f32, entering: bool) {
        if self.pet.stroke(now, x, entering) {
            self.interrupt_blink();
        }
    }
    pub fn interrupt(&mut self) {
        self.interrupt_blink();
        self.pet = Petting::default();
    }
    fn glance(&mut self) {
        let (x, y) = if self.random() < 0.18 {
            (0., 0.)
        } else if self.random() < 0.78 {
            let mut x = self.random() * 52. - 26.;
            if (x - self.gaze.x).abs() < 10. {
                x = if self.gaze.x > 0. { -18. } else { 18. };
            }
            (x, self.random() * 26. - 13.)
        } else {
            (
                self.gaze.x + self.random() * 8. - 4.,
                self.gaze.y + self.random() * 4. - 2.,
            )
        };
        self.start = self.gaze;
        self.target = point(x.clamp(-26., 26.), y.clamp(-13., 13.));
        let distance = (self.target.x - self.start.x).hypot(self.target.y - self.start.y);
        self.duration = (90. + distance * 1.4).clamp(105., 180.);
        self.progress = 0.;
    }
    // Compress quickly, hold a thin line, then spring a little past open.
    fn blink(&self) -> f32 {
        let ease = |t: f32| t * t * (3. - 2. * t);
        let t = self.blink_ms;
        if t <= 0. {
            0.
        } else if t < 76. {
            ease(t / 76.)
        } else if t < 108. {
            1.
        } else if t < 204. {
            1. - 1.075 * ease((t - 108.) / 96.)
        } else {
            -0.075 * (1. - ease((t - 204.) / (BLINK_END - 204.)))
        }
    }
    fn interrupt_blink(&mut self) {
        if self.blink_ms >= 0. {
            self.blink_ms = -2300.;
        }
    }
    pub fn step(&mut self, seconds: f64) {
        let dt = seconds.clamp(0., 0.1) * 1000.;
        self.elapsed += dt;
        self.pet.advance(dt as f32);
        if self.follow_until.is_some() {
            let ease = 1. - (-dt as f32 / 65.).exp();
            self.gaze = self.gaze + (self.target - self.gaze) * ease;
        }
        // Blink between glances so the lids close around a stationary gaze.
        if self.progress >= 1. && !self.pet.active() {
            self.blink_ms += dt as f32;
            if self.blink_ms >= BLINK_END {
                self.blink_ms = -(2500. + self.random() * 2700.);
            } else if self.blink_ms >= 0. {
                return;
            }
        }
        if self.follow_until.is_some() || self.pet.active() {
            return;
        }
        if self.progress >= 1. {
            self.wait -= dt as f32;
            if self.wait <= 0. {
                self.glance();
            }
            return;
        }
        self.progress = (self.progress + dt as f32 / self.duration).min(1.);
        let t = self.progress;
        let u = t * t * t * (10. + t * (-15. + 6. * t));
        let dx = self.target.x - self.start.x;
        let arc = (std::f32::consts::PI * t).sin() * (dx.abs() * 0.04).min(1.5);
        self.gaze = point(
            self.start.x + dx * u,
            self.start.y + (self.target.y - self.start.y) * u - arc,
        );
        if t >= 1. {
            self.gaze = self.target;
            self.wait = (480. - (1. - self.random()).max(0.00001).ln() * 550.).min(1900.);
        }
    }
    // Subpixel breathing needs few frames. Wake at the next glance or blink, then
    // render the short eye movement at the faster cadence.
    pub fn interval_ms(&self, now: u64) -> u32 {
        if self.pet.active() || self.progress < 1. || self.blink_ms >= 0. {
            return 16;
        }
        let next = if let Some(end) = self.follow_until {
            let remaining = end.saturating_sub(now);
            let delta = self.target - self.gaze;
            if remaining > FOLLOW_MS - 150 || delta.x.hypot(delta.y) > 0.08 {
                return 16;
            }
            remaining as f32
        } else {
            self.wait
        };
        (next.min(-self.blink_ms).ceil() as u32).clamp(16, 80)
    }
    fn pose(&self, side: f32) -> (Vector2, Vector2) {
        let t = self.progress;
        let dx = (self.target.x - self.start.x).abs();
        let dy = (self.target.y - self.start.y).abs();
        let squash = 16. * t * t * (1. - t) * (1. - t) * (dx.hypot(dy) / 32.).min(1.) * 0.065;
        let squash = if dx >= dy { squash } else { -squash };
        let perspective = 1. + side * self.gaze.x / 26. * 0.025;
        let vertical = 1. - self.gaze.y.max(0.) / 13. * 0.035;
        let scale = point(
            perspective * (1. - squash),
            perspective * vertical * (1. + squash),
        );
        let x = self.gaze.x + (self.elapsed * 0.0031).sin() as f32 * 0.35;
        let y = self.gaze.y + (self.elapsed * 0.0015).sin() as f32 * 1.2;
        let (spacing, limit) = match self.style {
            EyeStyle::Vector => (
                38.,
                54. - 27. * (1. + self.gaze.x.abs() / 26. * 0.025) * (1. - squash),
            ),
            EyeStyle::Eilik => (42., 22.),
        };
        let offset = self.pet.offset(point(x.clamp(-limit, limit), y));
        (point(side * spacing + offset.x, offset.y), scale)
    }
    pub fn draw(
        &self,
        target: &ID2D1RenderTarget,
        center: Vector2,
        scale: f32,
        opacity: f32,
    ) -> Result<()> {
        // Keep the firmware's Gaussian highlight in the chosen hue.
        let blink = self.blink();
        let pet = self.pet.amount();
        let stretch = 1. + blink * 0.14;
        let height = 1. - blink * 0.885;
        let stops: [D2D1_GRADIENT_STOP; 9] = std::array::from_fn(|i| {
            let position = i as f32 / 8.;
            let k = (190. + 65. * (-4.5 * position * position).exp()) / (255. * 255.);
            D2D1_GRADIENT_STOP {
                position,
                color: D2D1_COLOR_F {
                    r: (self.color >> 16) as f32 * k,
                    g: ((self.color >> 8) & 255) as f32 * k,
                    b: (self.color & 255) as f32 * k,
                    a: opacity,
                },
            }
        });
        unsafe {
            let colors = target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            for side in [-1., 1.] {
                let (offset, size) = self.pose(side);
                let x = center.x + offset.x * scale;
                let y = center.y + (offset.y + 3. * blink) * scale;
                let (rx, ry, pet_width, pet_height) = match self.style {
                    EyeStyle::Vector => (27. * size.x, 29. * size.y, 27.5, 12.),
                    EyeStyle::Eilik => (25.27 * size.x + 3.5, 29.78 * size.y + 3.5, 33., 22.),
                };
                let rx = (rx + (pet_width - rx) * pet) * scale * stretch;
                let ry = (ry + (pet_height - ry) * pet) * scale * height;
                let brush = target.CreateRadialGradientBrush(
                    &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: point(
                            x + self.gaze.x * (1. - pet) * 0.30 * scale,
                            y + (self.gaze.y * (1. - pet) * 0.25 - 3.) * scale * height,
                        ),
                        radiusX: rx * 0.68 * 3.,
                        radiusY: ry * 0.65 * 3.,
                        ..Default::default()
                    },
                    None,
                    &colors,
                )?;
                if self.style == EyeStyle::Vector && pet > 0. {
                    petting::squint(target, &brush, point(x, y), point(rx, ry), side, pet)?;
                } else if self.style == EyeStyle::Vector {
                    target.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: x - rx,
                                top: y - ry,
                                right: x + rx,
                                bottom: y + ry,
                            },
                            radiusX: (rx * 0.58).min(ry),
                            radiusY: ry * (0.58 + 0.42 * blink.max(0.)),
                        },
                        &brush,
                    );
                } else {
                    // Convert the eight periodic B-spline landmarks to cubic
                    // segments. Bake the 3.5 unit rim into the oval radii to
                    // avoid a second stroke darkening the eye during fades.
                    let shear = ((self.target.x - self.gaze.x) * 0.006).clamp(-0.12, 0.12);
                    let knots: [Vector2; 8] = std::array::from_fn(|i| {
                        let angle = i as f32 * std::f32::consts::FRAC_PI_4;
                        let phase = self.elapsed * 0.0013
                            + i as f64 * 0.6
                            + if side > 0. { 0.4 } else { 0. };
                        let neutral = -angle.sin() + phase.sin() as f32 * 0.0095;
                        // Desk Bot's happy arch, thickened for the compact face.
                        let happy = [0.23, -0.48, -0.78, -0.48, 0.23, 0.22, -0.09, 0.22][i];
                        let v = neutral + (happy - neutral) * pet;
                        point(
                            x + (-side * angle.cos() * rx
                                + v * shear * (1. - pet) * 33. * size.x * scale)
                                / 0.90237,
                            y + v * ry / 0.90237,
                        )
                    });
                    let path = target.GetFactory()?.CreatePathGeometry()?;
                    let sink = path.Open()?;
                    let knot = |i: usize| knots[i % 8];
                    let end = |i: usize| (knot(i + 7) + knot(i) * 4. + knot(i + 1)) / 6.;
                    sink.BeginFigure(end(0), D2D1_FIGURE_BEGIN_FILLED);
                    for i in 0..8 {
                        let (b, c) = (knot(i), knot(i + 1));
                        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: (b * 2. + c) / 3.,
                            point2: (b + c * 2.) / 3.,
                            point3: end(i + 1),
                        });
                    }
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    sink.Close()?;
                    target.FillGeometry(&path, &brush, None);
                }
                if pet > 0. {
                    petting::blush(
                        target,
                        point(x + side * 19. * scale, y + 20. * scale),
                        scale,
                        opacity * pet,
                    )?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn moving_cursor_interrupts_a_glance_then_restores_idle_after_five_seconds() {
        let mut eyes = Eyes::default();
        eyes.pointer(0, (5, 1), -40., -12.);
        assert!(eyes.follow_until.is_none());
        eyes.glance();
        eyes.pointer(100, (-100, 500), -500., 400.);
        for _ in 0..25 {
            eyes.step(0.016);
        }
        assert!(eyes.gaze.x < -20. && eyes.gaze.y > 9.);
        assert_eq!(eyes.interval_ms(500), 80);
        eyes.pointer(4500, (1200, 5), 400., -15.);
        for _ in 0..25 {
            eyes.step(0.016);
        }
        assert!(eyes.gaze.x > 22. && eyes.gaze.y < 0.);
        // Moving or resizing the island mustn't extend the hold.
        eyes.pointer(9499, (1200, 5), 385., -16.);
        assert_eq!(eyes.follow_until, Some(9500));
        assert_eq!(eyes.interval_ms(9499), 16);
        eyes.pointer(9500, (1200, 5), 385., -16.);
        assert!(eyes.follow_until.is_none());
        for _ in 0..21 {
            eyes.step(0.016);
        }
        assert_eq!(eyes.gaze, Vector2::default());
        for _ in 0..150 {
            eyes.step(0.016);
        }
        assert_ne!(eyes.target, Vector2::default());
    }
    #[test]
    fn petting_needs_repeated_passes_and_does_not_loop() {
        let mut eyes = Eyes::default();
        for n in 0..100 {
            eyes.stroke(n * 4, (n % 6) as f32, n == 0);
        }
        assert!(!eyes.pet.active());
        for n in 0..3 {
            eyes.stroke(1500 + n * 1000, 12., true);
        }
        assert!(!eyes.pet.active());
        eyes.stroke(3700, 13., true);
        eyes.stroke(3900, 14., true);
        assert!(eyes.pet.active());
        for n in 1..=200 {
            eyes.stroke(3900 + 16 * n, 14., true);
            eyes.step(0.016);
            if n == 80 {
                assert_eq!(eyes.pet.amount(), 1.);
            }
        }
        assert!(!eyes.pet.active());
        for (n, x) in [0., 44., 60., 30., 58.].into_iter().enumerate() {
            eyes.stroke(8000 + n as u64 * 100, x, n == 0);
            assert_eq!(eyes.pet.active(), n == 4);
        }
        eyes.interrupt();
        assert!(!eyes.pet.active());
    }
    #[test]
    fn blinks_squish_rebound_and_resume_at_the_idle_cadence() {
        let mut eyes = Eyes::default();
        let mut count = 0;
        let mut closed = false;
        let mut rebound = false;
        let mut last = 0.;
        for _ in 0..900 {
            let ms = eyes.interval_ms(eyes.elapsed as u64);
            eyes.step(f64::from(ms) / 1000.);
            let b = eyes.blink();
            assert!((-0.076..=1.).contains(&b));
            if b != 0. {
                assert_eq!(eyes.interval_ms(eyes.elapsed as u64), 16);
                assert_eq!(eyes.progress, 1.);
            }
            if b == 1. && !closed {
                closed = true;
                count += 1;
                assert!(eyes.elapsed - last > 2100.);
                last = eyes.elapsed;
            }
            rebound |= b < 0.;
            if closed && b == 0. {
                assert!(rebound);
                closed = false;
                rebound = false;
            }
        }
        assert!(count >= 5);
        eyes.blink_ms = 90.;
        eyes.interrupt_blink();
        assert_eq!(eyes.blink(), 0.);
    }
    #[test]
    fn eyes_breathe_before_glancing_and_stay_inside_the_compact_pill() {
        for style in [EyeStyle::Vector, EyeStyle::Eilik] {
            let mut eyes = Eyes::new(style);
            let first = eyes.pose(-1.).0;
            for _ in 0..5 {
                eyes.step(0.1);
            }
            assert_ne!(eyes.pose(-1.).0, first);
            assert_eq!(eyes.gaze, Vector2::default());
            let mut far = false;
            for _ in 0..5000 {
                eyes.step(0.016);
                far |= eyes.gaze.x.abs() > 18.;
                for side in [-1., 1.] {
                    let (offset, scale) = eyes.pose(side);
                    assert!((offset.y.abs() + 34. * scale.y) * 0.36 < 19.);
                    assert!(offset.x.abs() < 70.);
                }
            }
            assert!(far);
        }
    }
}
