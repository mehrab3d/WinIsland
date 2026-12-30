use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PillHit {
    Review,
    Dismiss,
}

#[derive(Clone, Copy, PartialEq)]
pub struct PillFrame {
    pub origin: POINT,
    pub size: SIZE,
    pub accent: u32,
    pub hover: Option<PillHit>,
    pub pressed: Option<PillHit>,
    pub opacity: u8,
}

impl Painter {
    // UpdateLayeredWindow makes its own copy. The island can reuse the DC
    // immediately without affecting the pill or extending its hit region.
    pub fn present_update(&self, window: HWND, frame: PillFrame, version: &str) -> Result<()> {
        let w = frame.size.cx as f32 / self.scale;
        let h = frame.size.cy as f32 / self.scale;
        let mid = h / 2.;
        let (t, b) = (&self.target, &self.ink);
        let hover = frame.hover == Some(PillHit::Review);
        let close = frame.hover == Some(PillHit::Dismiss);
        let circle = |x, r| D2D1_ELLIPSE {
            point: pt(x, mid),
            radiusX: r,
            radiusY: r,
        };
        let stroke = |x, y, x2, y2| unsafe {
            t.DrawLine(pt(x, mid + y), pt(x2, mid + y2), b, 1.55, None);
            for point in [pt(x, mid + y), pt(x2, mid + y2)] {
                t.FillEllipse(
                    &D2D1_ELLIPSE {
                        point,
                        radiusX: 0.775,
                        radiusY: 0.775,
                    },
                    b,
                );
            }
        };
        unsafe {
            t.BeginDraw();
            t.Clear(Some(&D2D1_COLOR_F::default()));
            let pill = round(rect(0.5, 0.5, w - 0.5, h - 0.5), mid - 0.5);
            self.color(
                if frame.pressed == Some(PillHit::Review) {
                    blend(0, frame.accent, 0.32)
                } else if hover {
                    blend(0, frame.accent, 0.07)
                } else {
                    0
                },
                1.,
            );
            t.FillRoundedRectangle(&pill, b);
            self.color(
                if hover { frame.accent } else { 0xffffff },
                if hover { 0.4 } else { 0.17 },
            );
            t.DrawRoundedRectangle(&pill, b, 1., None);
            self.color(frame.accent, 0.16);
            t.FillEllipse(&circle(mid, 13.), b);
            self.color(frame.accent, 1.);
            stroke(mid, -6., mid, 2.);
            stroke(mid - 3.5, -1.5, mid, 2.);
            stroke(mid + 3.5, -1.5, mid, 2.);
            stroke(mid - 5., 5., mid + 5., 5.);
            let chevron = w - 48.;
            stroke(chevron - 1.8, -3.5, chevron + 1.7, 0.);
            stroke(chevron + 1.7, 0., chevron - 1.8, 3.5);
            let x = w - mid;
            self.color(
                0xffffff,
                if frame.pressed == Some(PillHit::Dismiss) {
                    0.54
                } else if close {
                    0.23
                } else {
                    0.09
                },
            );
            t.FillEllipse(&circle(x, 11.), b);
            self.color(0xffffff, if close { 1. } else { 0.73 });
            stroke(x - 3., -3., x + 3., 3.);
            stroke(x - 3., 3., x + 3., -3.);
            let labels = (|| {
                self.color(0xffffff, 1.);
                self.label(
                    "Update available",
                    &self.text,
                    rect(39., 0., 149., h),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                )?;
                self.color(frame.accent, 1.);
                self.label(
                    version,
                    &self.small,
                    rect(149., 0., chevron - 9., h),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                )
            })();
            t.EndDraw(None, None)?;
            labels?;
            UpdateLayeredWindow(
                window,
                None,
                Some(&frame.origin),
                Some(&frame.size),
                Some(self.surface.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: frame.opacity,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                }),
                ULW_ALPHA,
            )
        }
    }
}
