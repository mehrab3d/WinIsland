//! Desk Bot's pet reaction, fitted to WinIsland's 38 DIP compact face.
use super::*;

const PET_MS: f32 = 3200.;
const STROKE: f32 = 22.;

#[derive(Default)]
pub(super) struct Petting {
    age: Option<f32>,
    last: Option<u64>,
    entries: u8,
    strokes: u8,
    direction: f32,
    extreme: f32,
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * t * (10. + t * (-15. + 6. * t))
}

impl Petting {
    // Re-entering the face and rubbing across it are two separate gestures.
    // Count only real passes, not the number of mouse messages delivered.
    pub fn stroke(&mut self, now: u64, x: f32, entering: bool) -> bool {
        if self.active() {
            return false;
        }
        if self.last.is_none_or(|t| now.saturating_sub(t) > 800) {
            *self = Self {
                extreme: x,
                last: Some(now),
                ..Self::default()
            };
        }
        if entering {
            self.entries += 1;
            self.extreme = x;
            self.direction = 0.;
            self.strokes = 0;
            self.last = Some(now);
        } else {
            let travel = x - self.extreme;
            if travel * self.direction > 0. {
                self.extreme = x;
            } else if travel.abs() >= STROKE {
                self.strokes += 1;
                self.extreme = x;
                self.direction = travel.signum();
                self.last = Some(now);
            }
        }
        if self.strokes >= 3 || self.entries >= 3 {
            self.age = Some(0.);
            return true;
        }
        false
    }

    pub fn active(&self) -> bool {
        self.age.is_some()
    }

    pub fn advance(&mut self, ms: f32) {
        if let Some(age) = &mut self.age {
            *age += ms;
            if *age >= PET_MS {
                *self = Self::default();
            }
        }
    }

    pub fn amount(&self) -> f32 {
        let Some(age) = self.age else { return 0. };
        smooth((age - 160.) / 460.) * (1. - smooth((age - 2150.) / 1050.))
    }

    pub fn offset(&self, gaze: Vector2) -> Vector2 {
        let Some(age) = self.age else { return gaze };
        let t = age - 160.;
        let sway = point((t * 0.0035).sin() * 3., -6. + (t * 0.006).sin() * 1.2);
        gaze + (sway - gaze) * self.amount()
    }
}

fn rgba(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (rgb >> 16) as f32 / 255.,
        g: ((rgb >> 8) & 255) as f32 / 255.,
        b: (rgb & 255) as f32 / 255.,
        a,
    }
}

pub(super) fn blush(
    target: &ID2D1RenderTarget,
    center: Vector2,
    scale: f32,
    opacity: f32,
) -> Result<()> {
    unsafe {
        let brush = target.CreateSolidColorBrush(&rgba(0xff729e, opacity), None)?;
        for radius in [17., 13., 9.] {
            brush.SetOpacity(0.15);
            target.FillEllipse(
                &D2D1_ELLIPSE {
                    point: center,
                    radiusX: radius * scale,
                    radiusY: radius * scale * 0.5,
                },
                &brush,
            );
        }
        brush.SetOpacity(0.90);
        for x in [-4., 4.] {
            target.DrawLine(
                center + point(x - 1.5, 3.5) * scale,
                center + point(x + 1.5, -3.5) * scale,
                &brush,
                scale * 3.5,
                None,
            );
        }
    }
    Ok(())
}

// Start with the Vector rounded rectangle and sweep the lower lid upward.
// Local positive x points toward the nose, so the corners mirror each other.
pub(super) fn squint(
    target: &ID2D1RenderTarget,
    brush: &ID2D1RadialGradientBrush,
    center: Vector2,
    r: Vector2,
    side: f32,
    amount: f32,
) -> Result<()> {
    let p = |x: f32, y: f32| center + point(-side * x * r.x, (y + 0.12 * amount * x) * r.y);
    unsafe {
        let path = target.GetFactory()?.CreatePathGeometry()?;
        let sink = path.Open()?;
        let curve = |a, b, c| {
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: a,
                point2: b,
                point3: c,
            })
        };
        sink.BeginFigure(p(-1., -0.42), D2D1_FIGURE_BEGIN_FILLED);
        curve(p(-1., -0.74), p(-0.74, -1.), p(-0.42, -1.));
        sink.AddLine(p(0.42, -1.));
        curve(p(0.74, -1.), p(1., -0.74), p(1., -0.42));
        sink.AddLine(p(1., 0.42));
        let cheek = 1. - 0.4 * amount;
        curve(p(1., 0.74), p(0.74, 1.), p(0.42, cheek));
        curve(
            p(0.14, cheek - amount * 0.62),
            p(-0.14, cheek - amount * 0.62),
            p(-0.42, cheek),
        );
        curve(p(-0.74, 1.), p(-1., 0.74), p(-1., 0.42));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        target.FillGeometry(&path, brush, None);
    }
    Ok(())
}
