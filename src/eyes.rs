//! Neutral idle motion from Desk Companion's Phone-Controlled renderer.
//! Keep the original 280 x 240 coordinate system until the final draw.
use serde::{Deserialize, Serialize};
use windows::{
    Win32::Graphics::Direct2D::{Common::*, *},
    core::Result,
};
use windows_numerics::Vector2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EyeStyle {
    #[default]
    Vector,
    Eilik,
}

pub const DEFAULT_EYE_COLOR: u32 = 0x80e8c0;
const BLINK_END: f32 = 264.;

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
    pub fn interrupt_blink(&mut self) {
        if self.blink_ms >= 0. {
            self.blink_ms = -2300.;
        }
    }
    pub fn step(&mut self, seconds: f64) {
        let dt = seconds.clamp(0., 0.1) * 1000.;
        self.elapsed += dt;
        // Blink between glances so the lids close around a stationary gaze.
        if self.progress >= 1. {
            self.blink_ms += dt as f32;
            if self.blink_ms >= BLINK_END {
                self.blink_ms = -(2500. + self.random() * 2700.);
            } else if self.blink_ms >= 0. {
                return;
            }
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
    pub fn interval_ms(&self) -> u32 {
        if self.progress < 1. || self.blink_ms >= 0. {
            16
        } else {
            (self.wait.min(-self.blink_ms).ceil() as u32).clamp(16, 80)
        }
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
        (point(side * spacing + x.clamp(-limit, limit), y), scale)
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
                let (rx, ry) = match self.style {
                    EyeStyle::Vector => (27. * size.x, 29. * size.y),
                    EyeStyle::Eilik => (25.27 * size.x + 3.5, 29.78 * size.y + 3.5),
                };
                let (rx, ry) = (rx * scale * stretch, ry * scale * height);
                let brush = target.CreateRadialGradientBrush(
                    &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: point(
                            x + self.gaze.x * 0.30 * scale,
                            y + (self.gaze.y * 0.25 - 3.) * scale * height,
                        ),
                        radiusX: rx * 0.68 * 3.,
                        radiusY: ry * 0.65 * 3.,
                        ..Default::default()
                    },
                    None,
                    &colors,
                )?;
                if self.style == EyeStyle::Vector {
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
                        let v = -angle.sin() + phase.sin() as f32 * 0.0095;
                        point(
                            x + (-side * angle.cos() * rx + v * shear * 33. * size.x * scale)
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
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blinks_squish_rebound_and_resume_at_the_idle_cadence() {
        let mut eyes = Eyes::default();
        let mut count = 0;
        let mut closed = false;
        let mut rebound = false;
        let mut last = 0.;
        for _ in 0..900 {
            let ms = eyes.interval_ms();
            eyes.step(f64::from(ms) / 1000.);
            let b = eyes.blink();
            assert!((-0.076..=1.).contains(&b));
            if b != 0. {
                assert_eq!(eyes.interval_ms(), 16);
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
