//! Decorative black shadow on a separate WS_EX_TRANSPARENT window.
//! Approximate the preview's 17 DIP Gaussian with a separable rectangle
//! integral. Cache the CDF at this DPI, then reuse the bitmap at rest.
use super::*;

pub(super) struct Shadow {
    surface: Surface,
    margin: i32,
    inset: i32,
    shift: i32,
    cdf: Vec<f32>,
    last: Option<(POINT, SIZE, bool, u8)>,
    scale: f32,
}

impl Shadow {
    pub(super) fn new(scale: f32, height: f32) -> Result<Self> {
        let sigma = 17. * scale;
        let radius = (3. * sigma).ceil() as i32;
        let shift = (9. * scale).round() as i32;
        let inset = (10. * scale).round() as i32;
        let margin = radius - inset;
        let surface = Surface::sized(
            (420. * scale).ceil() as i32 + margin * 2,
            (height * scale).ceil() as i32 + shift + radius,
        )?;
        let mut sum = 0.;
        let mut cdf: Vec<_> = (-radius..=radius)
            .map(|i| {
                sum += (-0.5 * (i as f32 / sigma).powi(2)).exp();
                sum
            })
            .collect();
        cdf.iter_mut().for_each(|x| *x /= sum);
        Ok(Self {
            surface,
            margin,
            inset,
            shift,
            cdf,
            last: None,
            scale,
        })
    }

    pub(super) fn present(
        &mut self,
        window: HWND,
        origin: POINT,
        body: SIZE,
        layout: Layout,
        blend: &BLENDFUNCTION,
    ) -> Result<()> {
        let shape = layout.shell;
        let key = (origin, body, layout.bridge, blend.SourceConstantAlpha);
        if !layout.bridge && self.last == Some(key) {
            return Ok(());
        }
        let radius = self.margin + self.inset;
        let size = SIZE {
            cx: body.cx + 2 * self.margin,
            cy: body.cy + self.shift + radius,
        };
        let dst = POINT {
            x: origin.x - self.margin,
            y: origin.y,
        };
        let stride = self.surface.bounds.right as usize;
        if size.cx > self.surface.bounds.right || size.cy > self.surface.bounds.bottom {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let cdf = |d: i32| self.cdf[(d + radius).clamp(0, 2 * radius) as usize];
        // SAFETY: fixed stride, bounded size, exclusively held DIB. Finish
        // all previous GDI use before writing to its storage from the CPU.
        let data = unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.surface.pixels, stride * size.cy as usize)
        };
        // A small inset softens the shadow at the rounded lower corners.
        let curve = (shape.radius * 0.20 * self.inset as f32 / 10.).round() as i32;
        for (y, row) in data.chunks_exact_mut(stride).enumerate() {
            let dy = y as i32 - self.shift;
            let v = 97. * (cdf(dy) - cdf(dy - body.cy));
            let trim = curve * (dy - body.cy / 2).clamp(0, body.cy / 2) / (body.cy / 2).max(1);
            let begin = radius + trim;
            let end = size.cx - begin;
            let flat_start = (begin + radius).min(size.cx / 2);
            row[flat_start as usize..(size.cx - flat_start) as usize]
                .fill((v.round() as u32) << 24);
            for x in 0..flat_start {
                let a = ((v * (cdf(x - begin) - cdf(x - end))).round() as u32) << 24;
                row[x as usize] = a;
                row[(size.cx - x - 1) as usize] = a;
            }
        }
        if layout.bridge {
            bridge(data, stride, size, self.margin, self.scale, layout);
        }
        unsafe {
            UpdateLayeredWindow(
                window,
                None,
                Some(&dst),
                Some(&size),
                Some(self.surface.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(blend),
                ULW_ALPHA,
            )?;
        }
        self.last = Some(key);
        Ok(())
    }
}

// Paint only the narrow join behind the controls. This surface is click-through.
// Smooth union of the two edge distances vanishes as the panels separate.
pub(super) fn bridge(
    data: &mut [u32],
    stride: usize,
    size: SIZE,
    margin: i32,
    scale: f32,
    l: Layout,
) {
    let right = l.left + l.shell.width;
    let bottom = l.shell.height;
    let b = l.bubble;
    let c = l.card;
    let taper = |gap: f32, limit: f32| {
        let x = ((limit - gap) / 8.).clamp(0., 1.);
        x * x * (3. - 2. * x)
    };
    let side = taper(b.x - right, 6.) * b.alpha;
    let lower = taper(c.y - bottom, 3.) * c.alpha;
    let smooth = |a: f32, b: f32, k: f32| a.min(b) - (k - (a - b).abs()).max(0.).powi(2) / (4. * k);
    let mut join = |bounds: [f32; 4], amount: f32, vertical: bool| {
        if amount <= 0.001 {
            return;
        }
        let [x0, y0, x1, y1] = bounds;
        let px = |x: f32| (margin + (x * scale).round() as i32).clamp(0, size.cx) as usize;
        let py = |y: f32| (y * scale).round().clamp(0., size.cy as f32) as usize;
        for j in py(y0)..py(y1) {
            let y = (j as f32 + 0.5) / scale;
            for i in px(x0)..px(x1) {
                let x = (i as f32 + 0.5 - margin as f32) / scale;
                let (a, d) = if vertical {
                    let dx = (x - (l.left + right) * 0.5).abs();
                    let r = l.shell.radius.min(bottom * 0.5);
                    let edge = (dx - l.shell.width * 0.5 + r).max(0.);
                    let upper = edge.hypot((y - bottom + r).max(0.)) - r;
                    let lower = (dx - c.w * 0.5 + 22.)
                        .max(0.)
                        .hypot((c.y + 22. - y).max(0.))
                        - 22.;
                    (upper, lower)
                } else {
                    let dy = y - bottom * 0.5;
                    let r = b.w * 0.5;
                    let end = (x - b.x - r).hypot(dy) - r;
                    (x - right, end)
                };
                if a < -1. || d < -1. {
                    continue;
                }
                let blend = (0.5 - smooth(a, d, 11. * amount) * scale).clamp(0., 1.) * amount;
                let pixel = &mut data[j * stride + i];
                let alpha = (*pixel >> 24) as f32;
                *pixel = ((alpha + (255. - alpha) * blend).round() as u32) << 24;
            }
        }
    };
    join(
        [
            right - 2.,
            bottom * 0.5 - 13.,
            right + 12.,
            bottom * 0.5 + 13.,
        ],
        side,
        false,
    );
    join(
        [l.left - 5., bottom - 6., right + 5., bottom + 9.],
        lower,
        true,
    );
}
