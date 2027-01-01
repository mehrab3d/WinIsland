use crate::{
    accent::blend,
    eyes::Eyes,
    idle::{Position, Shape},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::*,
        },
        UI::WindowsAndMessaging::*,
    },
    core::{Error, Result, w},
};
use windows_numerics::Vector2;
mod previews;
pub use previews::READY as PREVIEWS_READY;
mod shadow;
mod update;
use crate::{
    transition::{Layout, MAX_HEIGHT, Panel, Scene},
    view::{self, Action, HEADER_HEIGHT, Indicator, Line, ROW_HEIGHT},
};
pub use update::{PillFrame, PillHit};

pub fn work_area() -> RECT {
    let mut area = RECT::default();
    unsafe {
        if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut area).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_err()
        {
            area.right = GetSystemMetrics(SM_CXSCREEN);
            area.bottom = GetSystemMetrics(SM_CYSCREEN);
        }
    }
    area
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}
fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}
fn round(rect: D2D_RECT_F, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect,
        radiusX: r,
        radiusY: r,
    }
}
fn white(a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: 1.,
        g: 1.,
        b: 1.,
        a,
    }
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bounds: RECT,
    pixels: *mut u32,
}

impl Surface {
    fn new(scale: f32, height: f32) -> Result<Self> {
        Self::sized(
            (420.0 * scale).ceil() as i32,
            (height * scale).ceil() as i32,
        )
    }
    fn sized(w: i32, h: i32) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the top-down DIB is selected into our private DC until Drop.
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let err = Error::from_thread();
                let _ = DeleteObject(bitmap.into());
                return Err(err);
            }
            let previous = SelectObject(dc, bitmap.into());
            if previous.is_invalid() {
                let err = Error::from_thread();
                let _ = DeleteDC(dc);
                let _ = DeleteObject(bitmap.into());
                return Err(err);
            }
            Ok(Self {
                dc,
                bitmap,
                previous,
                bounds: RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
                pixels: bits.cast(),
            })
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

pub struct Painter {
    pub top_inset: i32,
    factory: ID2D1Factory,
    target: ID2D1DCRenderTarget,
    ink: ID2D1SolidColorBrush,
    dash: ID2D1StrokeStyle,
    text: IDWriteTextFormat,
    small: IDWriteTextFormat,
    folder_text: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    surface: Surface,
    pub scale: f32,
    shadow: shadow::Shadow,
    previews: previews::Previews,
    pub area: RECT,
    pub scene: Scene,
    pub press: Option<(usize, crate::view::Action, f32)>,
}

impl Painter {
    pub fn new(dpi: u32) -> Result<Self> {
        let scale = dpi as f32 / 96.;
        let surface = Surface::new(scale, 360.)?;
        // SAFETY: All COM resources stay on the window thread. The DC and
        // backing DIB outlive the bound target and cover its entire rect.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |size, weight| -> Result<IDWriteTextFormat> {
                let f = write.CreateTextFormat(
                    w!("Segoe UI Variable Text"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-US"),
                )?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                Ok(f)
            };
            let text = format(13.26, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let small = format(12., DWRITE_FONT_WEIGHT(550))?;
            let folder_text = format(11.5, DWRITE_FONT_WEIGHT(550))?;
            let ellipsis = write.CreateEllipsisTrimmingSign(&folder_text)?;
            folder_text.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                },
                &ellipsis,
            )?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi as f32,
                dpiY: dpi as f32,
                ..Default::default()
            })?;
            target.BindDC(surface.dc, &surface.bounds)?;
            target.SetDpi(dpi as f32, dpi as f32);
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let ink = target.CreateSolidColorBrush(&white(1.), None)?;
            let dash = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    dashStyle: D2D1_DASH_STYLE_CUSTOM,
                    ..Default::default()
                },
                Some(&[4.2, 4.0]),
            )?;
            Ok(Self {
                top_inset: 0,
                factory,
                target,
                ink,
                dash,
                text,
                small,
                folder_text,
                badge: format(8.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                surface,
                scale,
                shadow: shadow::Shadow::new(scale, 360.)?,
                previews: Default::default(),
                area: work_area(),
                scene: Scene::default(),
                press: None,
            })
        }
    }

    fn outline(&self, s: Shape, x: f32) -> Result<ID2D1PathGeometry> {
        let y = s.height;
        let right = x + s.width;
        let r = s.radius.min(y * 0.5);
        let k = 0.5522848;
        let detached = self.scene.view.floating || s.offset > 3.;
        let top = f32::from(self.scene.view.top_radius).min(y - r);
        // Join both shoulders to the body in one path so there is no seam.
        unsafe {
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            let curve = |point1, point2, point3| {
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1,
                    point2,
                    point3,
                })
            };
            if detached {
                sink.BeginFigure(pt(x + r, 0.), D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLine(pt(right - r, 0.));
                curve(
                    pt(right - r * (1. - k), 0.),
                    pt(right, r * (1. - k)),
                    pt(right, r),
                );
            } else {
                sink.BeginFigure(pt(x - top, 0.), D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLine(pt(right + top, 0.));
                curve(
                    pt(right + top * (1. - k), 0.),
                    pt(right, top * (1. - k)),
                    pt(right, top),
                );
            }
            sink.AddLine(pt(right, y - r));
            curve(
                pt(right, y - r * (1. - k)),
                pt(right - r * (1. - k), y),
                pt(right - r, y),
            );
            sink.AddLine(pt(x + r, y));
            curve(
                pt(x + r * (1. - k), y),
                pt(x, y - r * (1. - k)),
                pt(x, y - r),
            );
            if detached {
                sink.AddLine(pt(x, r));
                curve(pt(x, r * (1. - k)), pt(x + r * (1. - k), 0.), pt(x + r, 0.));
            } else {
                sink.AddLine(pt(x, top));
                curve(
                    pt(x, top * (1. - k)),
                    pt(x - top * (1. - k), 0.),
                    pt(x - top, 0.),
                );
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            Ok(path)
        }
    }

    fn label(
        &self,
        content: &str,
        format: &IDWriteTextFormat,
        area: D2D_RECT_F,
        align: DWRITE_TEXT_ALIGNMENT,
    ) -> Result<()> {
        let mut utf16 = [0u16; 96];
        let mut n = 0;
        for unit in content.encode_utf16().take(utf16.len()) {
            utf16[n] = unit;
            n += 1;
        }
        unsafe {
            format.SetTextAlignment(align)?;
            self.target.DrawText(
                &utf16[..n],
                format,
                &area,
                &self.ink,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        Ok(())
    }

    fn expanded(&self, s: Shape, left: f32) {
        let (t, b) = (&self.target, &self.ink);
        let accent = self.scene.displayed().accent;
        for r in self.scene.view.header(left, s.width) {
            let selected = r.action == Action::Folders && self.scene.view.folders.is_some();
            let gear = r.action == Action::Settings;
            let bounds = rect(r.x, r.y, r.x + r.w, r.y + r.h);
            let y = r.y + r.h * 0.5;
            let x = r.x + r.w * 0.5;
            let circle = |cx, cy, radius| D2D1_ELLIPSE {
                point: pt(cx, cy),
                radiusX: radius,
                radiusY: radius,
            };
            unsafe {
                self.color(
                    if gear { 0xffffff } else { accent },
                    s.alpha
                        * if gear {
                            0.1
                        } else if selected {
                            1.
                        } else {
                            0.15
                        },
                );
                t.FillRoundedRectangle(&round(bounds, 16.), b);
                if gear {
                    b.SetColor(&white(s.alpha));
                    for radius in [2.4, 6.] {
                        t.DrawEllipse(&circle(x, y, radius), b, 1.45, None);
                    }
                    for i in 0..8 {
                        let (sin, cos) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                        let radial = |d: f32| pt(x + cos * d, y + sin * d);
                        t.DrawLine(radial(6.), radial(8.), b, 2.4, None);
                    }
                    continue;
                }
                let receive = r.action == Action::Receive;
                if r.action == Action::Folders {
                    self.folder_icon(x, y, if selected { 0 } else { accent }, s.alpha);
                    continue;
                }
                let icon = x;
                self.color(accent, s.alpha);
                let stroke = |ax, ay, bx, by| {
                    t.DrawLine(pt(icon + ax, y + ay), pt(icon + bx, y + by), b, 1.6, None);
                    for p in [
                        circle(icon + ax, y + ay, 0.8),
                        circle(icon + bx, y + by, 0.8),
                    ] {
                        t.FillEllipse(&p, b);
                    }
                };
                if receive {
                    stroke(0., -6.5, 0., 2.);
                    stroke(-3.5, -1.5, 0., 2.);
                    stroke(3.5, -1.5, 0., 2.);
                    stroke(-6., 2.5, -6., 5.5);
                    stroke(-6., 5.5, 6., 5.5);
                    stroke(6., 5.5, 6., 2.5);
                } else {
                    t.DrawEllipse(&circle(icon, y + 1., 5.8), b, 1.5, None);
                    stroke(-1.8, -7., 1.8, -7.);
                    stroke(0., -6.5, 0., -5.);
                    stroke(4.5, -3.5, 5.8, -4.8);
                    stroke(0., 1., 2., -1.5);
                }
            }
        }
    }
    fn folder_icon(&self, x: f32, y: f32, rgb: u32, alpha: f32) {
        self.color(rgb, alpha);
        unsafe {
            self.target.FillRoundedRectangle(
                &round(rect(x - 8., y - 6.5, x - 0.5, y - 1.), 1.8),
                &self.ink,
            );
            self.target.FillRoundedRectangle(
                &round(rect(x - 8., y - 4.5, x + 8., y + 6.5), 2.),
                &self.ink,
            );
            self.color(0, alpha * 0.24);
            self.target
                .DrawLine(pt(x - 8., y - 2.), pt(x + 8., y - 2.), &self.ink, 1., None);
        }
    }
    fn folder_strip(&self, panel: Panel) -> Result<()> {
        let view = &self.scene.view;
        let Some(strip) = &view.folders else {
            return Ok(());
        };
        let a = panel.alpha;
        if a <= 0. {
            return Ok(());
        }
        if strip.labels.is_empty() {
            self.color(0xced5d9, a);
            self.label(
                "Pin your first folder",
                &self.small,
                rect(
                    panel.x + 24.,
                    panel.y,
                    panel.x + panel.w - 54.,
                    panel.y + panel.h,
                ),
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
        }
        for r in strip.regions(panel) {
            let x = r.x + r.w * 0.5;
            let y = r.y + r.h * 0.5;
            let stroke = |ax, ay, bx, by| unsafe {
                self.target
                    .DrawLine(pt(x + ax, y + ay), pt(x + bx, y + by), &self.ink, 1.9, None);
            };
            match r.action {
                Action::OpenFolder(index) => {
                    self.folder_icon(x, y - 9., view.accent, a);
                    self.color(0xf2f5f7, a);
                    self.label(
                        &strip.labels[index - strip.first],
                        &self.folder_text,
                        rect(r.x + 3., y + 1., r.x + r.w - 3., y + 22.),
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    )?;
                }
                Action::ScrollFolders(direction) => {
                    self.color(0xc2c8cc, a);
                    let dx = direction as f32 * 2.5;
                    stroke(-dx, -5., dx, 0.5);
                    stroke(-dx, 5., dx, -0.5);
                }
                Action::AddFolder => {
                    self.color(view.accent, a);
                    unsafe {
                        self.target.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: pt(x, y),
                                radiusX: 17.,
                                radiusY: 17.,
                            },
                            &self.ink,
                        );
                    }
                    self.color(0, a);
                    stroke(-6., 0., 6., 0.);
                    stroke(0., -6., 0., 6.);
                }
                _ => unreachable!(),
            }
        }
        Ok(())
    }

    fn color(&self, rgb: u32, a: f32) {
        unsafe {
            self.ink.SetColor(&D2D1_COLOR_F {
                r: (rgb >> 16) as f32 / 255.,
                g: ((rgb >> 8) & 255) as f32 / 255.,
                b: (rgb & 255) as f32 / 255.,
                a,
            });
        }
    }
    // Draw on the button's center line. A triangle has more visual weight
    // at its base, so shift its bounding box toward the point by one DIP.
    fn transport(&self, bounds: D2D_RECT_F, action: Action, pause: bool) -> Result<()> {
        let x = (bounds.left + bounds.right) * 0.5;
        let y = (bounds.top + bounds.bottom) * 0.5;
        unsafe {
            if pause {
                for dx in [-3.25, 3.25] {
                    self.target.FillRoundedRectangle(
                        &round(rect(x + dx - 1.75, y - 6., x + dx + 1.75, y + 6.), 1.1),
                        &self.ink,
                    );
                }
            } else {
                let skip = matches!(action, Action::Previous | Action::Next);
                let dir = if action == Action::Previous { -1. } else { 1. };
                let map = |dx: f32, dy: f32| {
                    pt(x + dir * (if skip { dx * 0.82 - 2. } else { dx }), y + dy)
                };
                let path = self.factory.CreatePathGeometry()?;
                let sink = path.Open()?;
                sink.BeginFigure(map(-4.5, -5.1), D2D1_FIGURE_BEGIN_FILLED);
                let bend = |ax, ay, bx, by, cx, cy| {
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: map(ax, ay),
                        point2: map(bx, by),
                        point3: map(cx, cy),
                    })
                };
                bend(-4.5, -6.3, -3.5, -6.8, -2.5, -6.2);
                sink.AddLine(map(6.1, -1.1));
                bend(7.1, -0.5, 7.1, 0.5, 6.1, 1.1);
                sink.AddLine(map(-2.5, 6.2));
                bend(-3.5, 6.8, -4.5, 6.3, -4.5, 5.1);
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                sink.Close()?;
                self.target.FillGeometry(&path, &self.ink, None);
                if skip {
                    let x = x + dir * 5.4;
                    self.target.FillRoundedRectangle(
                        &round(rect(x - 1.2, y - 6., x + 1.2, y + 6.), 1.),
                        &self.ink,
                    );
                }
            }
        }
        Ok(())
    }
    fn line(&self, l: &Line, area: D2D_RECT_F, a: f32, preview: bool) -> Result<()> {
        let x = area.left;
        let y = (area.bottom + area.top) * 0.5;
        let mut right = l.buttons_right(x, area.right - x);
        for (title, action) in l.buttons.iter().rev() {
            let title = title.as_ref();
            let w = view::button_width(title, *action);
            right -= w;
            let bounds = rect(right, y - 15., right + w - 3., y + 15.);
            let accept = matches!(
                action,
                Action::AcceptFiles
                    | Action::CustomTimer
                    | Action::ConfirmTimer
                    | Action::EditMinutes
            );
            let a = if *action == Action::ConfirmTimer && l.timer_empty() {
                a * 0.36
            } else {
                a
            };
            self.color(
                if accept {
                    self.scene.displayed().accent
                } else {
                    0xffffff
                },
                a * if accept { 0.24 } else { 0.13 },
            );
            unsafe {
                self.target
                    .FillRoundedRectangle(&round(bounds, 15.), &self.ink);
            }
            self.color(
                if accept {
                    self.scene.displayed().accent
                } else {
                    0xffffff
                },
                a,
            );
            if matches!(
                action,
                Action::Toggle | Action::Pause | Action::Next | Action::Previous
            ) {
                self.transport(bounds, *action, title == "Pause")?;
            } else if matches!(action, Action::CustomTimer | Action::AdjustMinutes(_)) {
                let cx = (bounds.left + bounds.right) * 0.5;
                unsafe {
                    self.target.FillRoundedRectangle(
                        &round(rect(cx - 6., y - 1., cx + 6., y + 1.), 1.),
                        &self.ink,
                    );
                    if *action != Action::AdjustMinutes(-1) {
                        self.target.FillRoundedRectangle(
                            &round(rect(cx - 1., y - 6., cx + 1., y + 6.), 1.),
                            &self.ink,
                        );
                    }
                }
            } else {
                self.label(title, &self.small, bounds, DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
        }
        let mut left = x + 16.;
        if self.scene.displayed().equalizer.is_some() && l.song() {
            self.color(self.scene.displayed().accent, a);
            for (i, m) in self.scene.equalizer_bars().into_iter().enumerate() {
                let dx = left + 5. * i as f32;
                unsafe {
                    self.target.FillRoundedRectangle(
                        &round(rect(dx, y - m, dx + 3., y + m), 1.5),
                        &self.ink,
                    );
                }
            }
            left += 22.;
        }
        if preview
            && let Some(data) = &self.scene.displayed().preview
            && let Some((w, h, flip, head, bpp)) = crate::transfer::image_info(data)
        {
            let stride = (w * bpp).next_multiple_of(4);
            for j in 0..20 {
                for i in 0..24 {
                    let row = j * h / 20;
                    let row = if flip { h - 1 - row } else { row };
                    let k = head + stride * row + (i * w / 24) * bpp;
                    self.color(
                        u32::from_le_bytes([data[k], data[k + 1], data[k + 2], 0]),
                        a,
                    );
                    let (dx, dy) = (left + i as f32 * 2., y - 20. + j as f32 * 2.);
                    unsafe {
                        self.target
                            .FillRectangle(&rect(dx, dy, dx + 2., dy + 2.), &self.ink);
                    }
                }
            }
            left += 60.;
        }
        if right <= left + 8. {
            return Ok(());
        }
        let max = ((right - left - 5.) / 7.5).max(1.) as usize;
        self.color(l.tint, a);
        self.label(
            &view::short(&l.label, max),
            &self.text,
            rect(
                left,
                area.top,
                right - 4.,
                if l.sub.is_empty() {
                    area.bottom
                } else {
                    y + 2.
                },
            ),
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        if !l.sub.is_empty() {
            self.color(0xaebac4, a);
            self.label(
                &view::short(&l.sub, max),
                &self.small,
                rect(
                    left,
                    y - 2.,
                    right - 4.,
                    if l.receiving() && l.progress.is_some() {
                        area.bottom - 7.
                    } else {
                        area.bottom
                    },
                ),
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
        }
        if let Some(p) = l.progress {
            let p = p.clamp(0., 1.);
            let bx0 = area.left + 16.;
            let bx1 = (area.right - 16.).max(bx0 + 1.);
            let by1 = area.bottom - 3.;
            let by0 = by1 - 3.;
            self.color(0x35393e, a);
            unsafe {
                self.target
                    .FillRoundedRectangle(&round(rect(bx0, by0, bx1, by1), 1.5), &self.ink);
            }
            if p > 0. {
                self.color(self.scene.displayed().accent, a);
                unsafe {
                    self.target.FillRoundedRectangle(
                        &round(rect(bx0, by0, bx0 + (bx1 - bx0) * p, by1), 1.5),
                        &self.ink,
                    );
                }
            }
        }
        Ok(())
    }
    fn indicator(&self, kind: Indicator, x: f32, y: f32, a: f32) {
        let (t, b) = (&self.target, &self.ink);
        let dot = |dx: f32, dy: f32| pt(x + dx, y + dy);
        self.color(
            if kind == Indicator::Brightness {
                0xffbc62
            } else {
                self.scene.displayed().accent
            },
            a,
        );
        unsafe {
            let stroke = |p, q| t.DrawLine(p, q, b, 1.65, None);
            if kind == Indicator::Brightness {
                t.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: dot(0., 0.),
                        radiusX: 4.5,
                        radiusY: 4.5,
                    },
                    b,
                    1.6,
                    None,
                );
                for i in 0..8 {
                    let (s, c) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                    stroke(dot(6.6 * c, 6.6 * s), dot(9.3 * c, 9.3 * s));
                }
            } else {
                let outline = [
                    (-8., -3.),
                    (-5., -3.),
                    (-1., -6.5),
                    (-1., 6.5),
                    (-5., 3.),
                    (-8., 3.),
                    (-8., -3.),
                ];
                for pair in outline.windows(2) {
                    stroke(dot(pair[0].0, pair[0].1), dot(pair[1].0, pair[1].1));
                }
                if kind == Indicator::Muted {
                    stroke(dot(2.5, -2.75), dot(8., 2.75));
                    stroke(dot(2.5, 2.75), dot(8., -2.75));
                } else {
                    for r in [5., 9.] {
                        let arc = |i: f32| {
                            let (s, c) = (i * 0.18).sin_cos();
                            dot(-1. + r * c, r * s)
                        };
                        for i in -4..4 {
                            stroke(arc(i as f32), arc((i + 1) as f32));
                        }
                    }
                }
            }
        }
    }
    fn meter(&self, layout: Layout, a: f32) {
        let y = layout.shell.height * 0.5;
        let x = layout.left + 47.;
        let len = (layout.shell.width - 64.).max(1.);
        let warmth = self.scene.warmth();
        let tint = blend(self.scene.displayed().accent, 0xffbc62, warmth);
        for (amount, color) in [(1., 0x35393e), (self.scene.level(), tint)] {
            if amount > 0. {
                self.color(color, a);
                unsafe {
                    self.target.FillRoundedRectangle(
                        &round(rect(x, y - 3.5, x + len * amount, y + 3.5), 3.5),
                        &self.ink,
                    );
                }
            }
        }
    }
    fn tray_icon(&self, cx: f32, cy: f32, rgb: u32, cutout_rgb: u32, a: f32) {
        self.color(rgb, a);
        unsafe {
            let t = &self.target;
            let b = &self.ink;
            let outline = [
                pt(cx - 8.5, cy + 1.0),
                pt(cx - 5.8, cy - 5.2),
                pt(cx + 5.8, cy - 5.2),
                pt(cx + 8.5, cy + 1.0),
            ];
            for pair in outline.windows(2) {
                t.DrawLine(pair[0], pair[1], b, 1.7, None);
            }
            t.FillRoundedRectangle(&round(rect(cx - 8.8, cy + 0.5, cx + 8.8, cy + 7.2), 2.2), b);
            // Cut a clean rounded notch at the top center of the tray front.
            self.color(cutout_rgb, a);
            t.FillRoundedRectangle(&round(rect(cx - 3.3, cy - 1.2, cx + 3.3, cy + 3.0), 1.8), b);
        }
    }
    fn wave_icon(&self, cx: f32, cy: f32, rgb: u32, a: f32) {
        self.color(rgb, a);
        unsafe {
            let t = &self.target;
            let b = &self.ink;
            let cy = cy + 1.5;
            for r in [9.5_f32, 6.4, 3.4] {
                let start = -225.0_f32.to_radians();
                let end = 45.0_f32.to_radians();
                let steps = 16;
                for i in 0..steps {
                    let a0 = start + (end - start) * (i as f32 / steps as f32);
                    let a1 = start + (end - start) * ((i + 1) as f32 / steps as f32);
                    let (s0, c0) = a0.sin_cos();
                    let (s1, c1) = a1.sin_cos();
                    t.DrawLine(
                        pt(cx + r * c0, cy + r * s0),
                        pt(cx + r * c1, cy + r * s1),
                        b,
                        1.45,
                        None,
                    );
                }
            }
            t.FillEllipse(
                &D2D1_ELLIPSE {
                    point: pt(cx, cy),
                    radiusX: 1.5,
                    radiusY: 1.5,
                },
                b,
            );
            if let Ok(path) = self.factory.CreatePathGeometry()
                && let Ok(sink) = path.Open()
            {
                sink.BeginFigure(pt(cx, cy + 2.4), D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLine(pt(cx + 3.1, cy + 7.2));
                sink.AddLine(pt(cx - 3.1, cy + 7.2));
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                if sink.Close().is_ok() {
                    t.FillGeometry(&path, b, None);
                }
            }
        }
    }
    fn drop_panel(&self, layout: Layout, a: f32) -> Result<()> {
        use crate::transfer::DropZone;
        let v = self.scene.displayed();
        let p = v.panel(layout);
        let (left, w, h, dy) = (
            layout.left,
            layout.shell.width,
            layout.shell.height - v.tray_y(),
            p.y,
        );
        let a = a * ((w - 205.) / 92.).clamp(0., 1.) * ((h - 54.) / 40.).clamp(0., 1.);
        if a <= 0. {
            return Ok(());
        }
        let muted = 0xb1b5bd;
        let bright = 0xf2f5fa;
        self.tray_icon(left + 25., dy + 19., v.accent, 0x000000, a);
        self.color(bright, a);
        self.label(
            "File tray",
            &self.small,
            rect(left + 42., dy + 3., left + 130., dy + 35.),
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        self.color(muted, a);
        let count = match v.drop_count {
            0 => "Empty".into(),
            1 => "1 item".into(),
            n => format!("{n} items"),
        };
        self.label(
            &count,
            &self.small,
            rect(left + w - 96., dy + 3., left + w - 18., dy + 35.),
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        )?;
        let (top, bottom) = (dy + 38., p.bottom);
        let mid = (top + bottom) * 0.5;
        let ink = a * ((bottom - top - 45.) / 35.).clamp(0., 1.);
        let divider = p.divider;
        if v.split_drop {
            let active = v.drop_zone == DropZone::Send;
            let area = rect(left + 12., top, divider - 4., bottom);
            let tint = if active { v.accent } else { bright };
            self.color(tint, a * if active { 0.17 } else { 0.045 });
            unsafe {
                self.target
                    .FillRoundedRectangle(&round(area, 16.), &self.ink);
            }
            self.wave_icon((area.left + area.right) * 0.5, mid - 11., tint, ink);
            self.color(tint, ink);
            self.label(
                "Send",
                &self.small,
                rect(area.left, mid + 3., area.right, mid + 25.),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;
        }
        let (x, end) = (p.start, p.end);
        let tray = round(rect(x, top, end, bottom), 16.);
        let active = v.has_tray() || v.drop_zone == DropZone::Tray;
        let tint = if active { v.accent } else { muted };
        let fill = if active {
            blend(0x030405, v.accent, 0.065)
        } else {
            0x090a0c
        };
        unsafe {
            self.color(fill, a);
            self.target.FillRoundedRectangle(&tray, &self.ink);
            self.color(tint, a * if active { 0.75 } else { 0.34 });
            self.target
                .DrawRoundedRectangle(&tray, &self.ink, 1.5, &self.dash);
        }
        if v.drop_count == 0 {
            self.tray_icon((x + end) * 0.5, mid - 11., tint, fill, ink);
            self.color(bright, ink);
            self.label(
                "Drop files here",
                &self.small,
                rect(x, mid + 3., end, mid + 25.),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;
        } else {
            let clip = rect(x + 6., top + 2., end - 6., bottom - 2.);
            unsafe {
                self.target
                    .PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
            }
            let draw = || -> Result<()> {
                for (i, name) in v.drop_items.iter().enumerate() {
                    let start = p.tile(i);
                    if start + p.cell <= clip.left || start >= clip.right {
                        continue;
                    }
                    let cx = start + p.cell * 0.5;
                    self.tray_preview(i, name, cx, mid - 11., p.cell, ink)?;
                    self.color(bright, ink);
                    self.label(
                        &view::item_name(name, 10),
                        &self.small,
                        rect(start + 1., mid + 12., start + p.cell - 1., mid + 34.),
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    )?;
                    if v.has_tray() {
                        let r = p.remove(i);
                        if r.x >= clip.left
                            && r.x + r.w <= clip.right + 0.01
                            && start + p.cell * 0.5 >= clip.left
                        {
                            let (cx, cy) = (r.x + 10., r.y + 10.);
                            unsafe {
                                self.color(0xffffff, 0.09 * ink);
                                self.target.FillRoundedRectangle(
                                    &round(rect(cx - 7., cy - 7., cx + 7., cy + 7.), 7.),
                                    &self.ink,
                                );
                                self.color(muted, ink);
                                for d in [-2.5, 2.5] {
                                    self.target.DrawLine(
                                        pt(cx - 2.5, cy - d),
                                        pt(cx + 2.5, cy + d),
                                        &self.ink,
                                        1.2,
                                        None,
                                    );
                                }
                            }
                        }
                    }
                }
                Ok(())
            };
            let result = draw();
            unsafe {
                self.target.PopAxisAlignedClip();
            }
            result?;
            if v.has_tray() && v.max_offset() > 0 {
                let unit = (end - x - 32.) / v.drop_count as f32;
                let pos = x + 16. + p.offset * unit;
                self.color(tint, 0.52 * ink);
                unsafe {
                    self.target.FillRoundedRectangle(
                        &round(
                            rect(
                                pos,
                                bottom - 6.,
                                pos + unit * v.columns() as f32,
                                bottom - 4.,
                            ),
                            1.,
                        ),
                        &self.ink,
                    );
                }
            }
        }
        Ok(())
    }
    fn idle_status(&self, area: D2D_RECT_F, a: f32, eyes: bool) -> Result<()> {
        let status = &self.scene.displayed().status;
        let y = (area.top + area.bottom) * 0.5;
        let center = (area.left + area.right) * 0.5;
        let gap = if eyes { 38. } else { 2. };
        let inset = ((center - area.left) - gap - 62.).clamp(9., 16.);
        let centered = !eyes && status.battery.is_none();
        self.color(0xf6f7fa, a);
        self.label(
            &status.time,
            &self.text,
            if centered {
                area
            } else {
                rect(area.left + inset, area.top, center - gap, area.bottom)
            },
            if centered {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            },
        )?;
        let Some((pct, charging)) = status.battery else {
            return Ok(());
        };
        let x = area.right - inset - 24.;
        if x < center + gap {
            return Ok(());
        }
        if status.percent && x > center + gap + 30. {
            self.label(
                &format!("{pct}%"),
                &self.small,
                rect(center + gap, area.top, x - 5., area.bottom),
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            )?;
        }
        let color = if charging {
            0x6ee7a4
        } else if pct <= 20 {
            0xff716b
        } else {
            0xf0f3f5
        };
        let (t, ink) = (&self.target, &self.ink);
        unsafe {
            self.color(0xffffff, a * 0.65);
            t.DrawRoundedRectangle(
                &round(rect(x + 0.5, y - 5.5, x + 21.5, y + 5.5), 3.),
                ink,
                1.,
                None,
            );
            t.FillRoundedRectangle(&round(rect(x + 23., y - 2.2, x + 24.5, y + 2.2), 0.7), ink);
            self.color(color, a);
            if pct > 0 {
                let fill = (18. * pct as f32 / 100.).max(1.);
                t.FillRoundedRectangle(
                    &round(rect(x + 2., y - 4., x + 2. + fill, y + 4.), 1.5),
                    ink,
                );
            }
            if charging && status.bolt {
                for (rgb, width) in [(color, 3.2), (0x091a13, 1.5)] {
                    self.color(rgb, a);
                    t.DrawLine(pt(x + 12.5, y - 5.), pt(x + 9., y + 0.4), ink, width, None);
                    t.DrawLine(pt(x + 8.5, y), pt(x + 13.5, y), ink, width, None);
                    t.DrawLine(pt(x + 13., y - 0.4), pt(x + 9.5, y + 5.), ink, width, None);
                }
            }
        }
        Ok(())
    }
    fn live(&self, layout: Layout, eyes: &Eyes) -> Result<()> {
        let scene = &self.scene;
        let v = scene.displayed();
        let mut s = layout.shell;
        let (left, w, h, dy) = (layout.left, s.width, s.height, layout.dy);
        s.alpha = scene.content_opacity(s);
        let a = s.alpha * scene.alpha();
        if v.drop_target {
            self.drop_panel(layout, a)?;
            return Ok(());
        }
        if let Some((kind, _)) = v.level {
            self.meter(layout, s.alpha * scene.bar_alpha());
            self.indicator(kind, left + 25., h * 0.5 + dy, a);
        } else if let Some((_, _, l)) = &v.card {
            let c = layout.card;
            let clear = layout.card_reveal();
            if clear > 0. && c.alpha > 0. {
                self.line(
                    l,
                    rect(c.x, c.y + dy, c.x + c.w, c.y + c.h + dy),
                    a * c.alpha * clear,
                    true,
                )?;
            }
            let (a, dy) = if scene.shared_card() {
                (s.alpha, 0.)
            } else {
                (a, dy)
            };
            self.color(v.accent, a);
            self.label(
                "WinIsland",
                &self.text,
                rect(left, dy, left + w, h + dy),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;
        } else if s.open && !v.drop_target {
            self.expanded(s, left);
            for (i, l) in v.lines.iter().enumerate() {
                let y = HEADER_HEIGHT - 2. + i as f32 * ROW_HEIGHT + dy;
                let reveal = ((h - y - 30.) / 12.).clamp(0., 1.);
                if reveal <= 0. {
                    break;
                }
                self.color(0xffffff, 0.13 * a * reveal);
                unsafe {
                    self.target.DrawLine(
                        pt(left + 16., y),
                        pt(left + w - 16., y),
                        &self.ink,
                        0.8,
                        None,
                    );
                }
                if v.has_tray() && i + 1 == v.lines.len() {
                    self.drop_panel(layout, a)?;
                } else {
                    self.line(
                        l,
                        rect(left, y, left + w, y + ROW_HEIGHT),
                        a * reveal,
                        false,
                    )?;
                }
            }
        } else if let Some(l) = v.lines.first() {
            let reveal = l.reveal(w);
            self.line(l, rect(left, dy, left + w, h + dy), a * reveal, false)?;
        } else if a > 0. && v.is_idle(s.open) {
            if v.shows_status(s.open) {
                self.idle_status(rect(left, 0., left + w, h), a, v.shows_eyes(s.open))?;
            }
            if v.shows_eyes(s.open) {
                eyes.draw(
                    &self.target,
                    pt(left + w * 0.5, h * 0.5),
                    0.36 * (h / 38.).min(1.),
                    a,
                )?;
            }
        }
        if let Some(l) = &v.bubble {
            let p = layout.bubble;
            let (a, dy) = if scene.shared_bubble() {
                (s.alpha, 0.)
            } else {
                (a, dy)
            };
            let appear = layout.bubble_reveal();
            if appear > 0. {
                self.color(l.tint, a * p.alpha * appear);
                self.label(
                    &l.label,
                    &self.small,
                    rect(p.x, p.y + dy, p.x + p.w, p.y + p.h + dy),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                )?;
            }
        }
        if !scene.exiting()
            && let Some((index, action, strength)) = self.press
            && let Some(r) = scene.view.regions(layout).get(index)
            && r.action == action
            && r.w > 2.
            && r.h > 2.
            && (r.y + r.h <= h + 2.
                || v.card.is_some()
                || (r.action.is_folder_item() && layout.folders.alpha > 0.9))
        {
            let outline = round(
                rect(r.x + 1., r.y + 1., r.x + r.w - 1., r.y + r.h - 1.),
                12.,
            );
            unsafe {
                self.color(v.accent, a * strength * 0.29);
                self.target.FillRoundedRectangle(&outline, &self.ink);
                self.color(v.accent, a * strength);
                self.target
                    .DrawRoundedRectangle(&outline, &self.ink, 1.6, None);
            }
        }
        if !scene.exiting()
            && let Some(index) = scene.view.focus
            && let Some(r) = scene.view.regions(layout).get(index)
            && (r.y + r.h <= h + 2.
                || v.card.is_some()
                || (r.action.is_folder_item() && layout.folders.alpha > 0.9))
        {
            self.color(v.accent, a);
            unsafe {
                self.target.DrawRoundedRectangle(
                    &round(rect(r.x, r.y, r.x + r.w, r.y + r.h), 14.),
                    &self.ink,
                    1.,
                    None,
                );
            }
        }
        Ok(())
    }
    fn panel(&self, p: Panel, radius: f32) {
        if p.alpha <= 0. {
            return;
        }
        self.color(0, p.alpha);
        unsafe {
            self.target.FillRoundedRectangle(
                &round(rect(p.x, p.y, p.x + p.w, p.y + p.h), radius),
                &self.ink,
            );
        }
    }
    pub fn layout(&self, mut s: Shape) -> Layout {
        s.width = s
            .width
            .min((self.area.right - self.area.left) as f32 / self.scale - 26.)
            .clamp(48., 400.);
        s.height = s.height.clamp(24., MAX_HEIGHT);
        if self.scene.view.floating {
            s.offset += 10.;
        }
        self.scene.layout(s)
    }
    #[cfg(test)]
    fn paint(&self, s: Shape, eyes: &Eyes) -> Result<()> {
        self.paint_layout(self.layout(s), eyes)
    }
    fn paint_layout(&self, layout: Layout, eyes: &Eyes) -> Result<()> {
        let s = layout.shell;
        let path = self.outline(layout.shell, layout.left)?;
        let strip_result;
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&D2D1_COLOR_F::default()));
            let folders = layout.folders;
            if folders.alpha > 0. {
                // Layered windows pass fully transparent pixels to the desktop.
                // Keep the small gap traversable even with immediate collapse.
                if folders.y > s.height {
                    self.color(0, 1. / 255.);
                    self.target.FillRectangle(
                        &rect(
                            folders.x + 18.,
                            s.height - 1.,
                            folders.x + folders.w - 18.,
                            folders.y + 1.,
                        ),
                        &self.ink,
                    );
                }
                self.panel(folders, folders.h * 0.5);
            }
            strip_result = self.folder_strip(folders);
            self.panel(layout.card, 22.);
            self.panel(layout.bubble, layout.bubble.w * 0.5);
            self.color(0, 1.);
            self.target.FillGeometry(&path, &self.ink, None);
            self.ink.SetColor(&white(0.14));
            self.target.DrawGeometry(&path, &self.ink, 1., None);
        }
        let result = if self.scene.content_opacity(s) <= 0. {
            Ok(())
        } else {
            self.live(layout, eyes)
        };
        unsafe {
            self.target.EndDraw(None, None)?;
        }
        strip_result.and(result)
    }
    // Keep the smaller idle buffers until a tall tray actually needs more space.
    fn ensure_height(&mut self, height: f32) -> Result<()> {
        if (height * self.scale).ceil() as i32 > self.surface.bounds.bottom {
            let next = Surface::new(self.scale, MAX_HEIGHT)?;
            let shadow = shadow::Shadow::new(self.scale, MAX_HEIGHT)?;
            unsafe {
                self.target.BindDC(next.dc, &next.bounds)?;
            }
            self.surface = next;
            self.shadow = shadow;
        }
        Ok(())
    }
    pub fn present(
        &mut self,
        window: HWND,
        shadow_window: HWND,
        shape: Shape,
        eyes: &Eyes,
        position: Position,
        retreat: f32,
    ) -> Result<()> {
        let layout = self.layout(shape);
        self.ensure_height(layout.height)?;
        self.paint_layout(layout, eyes)?;
        let shape = layout.shell;
        let size = SIZE {
            cx: (layout.width * self.scale).round() as _,
            cy: (layout.height * self.scale).round() as _,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: ((1. - retreat) * 255.).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let area = self.area;
            let top = area.top + self.top_inset + (shape.offset * self.scale).round() as i32;
            let dst = POINT {
                x: area.left + position.origin(area.right - area.left, size.cx, self.scale),
                y: top - ((top + size.cy) as f32 * retreat).round() as i32,
            };
            self.shadow
                .present(shadow_window, dst, size, layout, &blend)?;
            UpdateLayeredWindow(
                window,
                None,
                Some(&dst),
                Some(&size),
                Some(self.surface.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{eyes::EyeStyle, idle, view::View};
    pub(super) fn pixels(p: &Painter) -> Vec<u32> {
        unsafe {
            let _ = GdiFlush();
            let count = p.surface.bounds.right as usize * p.surface.bounds.bottom as usize;
            std::slice::from_raw_parts(p.surface.pixels, count).to_vec()
        }
    }

    #[test]
    fn transport_icons_share_the_visual_center_at_each_dpi() -> Result<()> {
        for dpi in [96, 120, 144, 192] {
            let mut p = Painter::new(dpi)?;
            for pause in [false, true] {
                unsafe {
                    p.target.BeginDraw();
                    p.target.Clear(Some(&D2D1_COLOR_F::default()));
                    p.color(0xffffff, 1.);
                    p.transport(rect(1., 1., 31., 31.), Action::Toggle, pause)?;
                    p.target.EndDraw(None, None)?;
                }
                let stride = p.surface.bounds.right as usize;
                let data = pixels(&p);
                let mut total = 0.;
                let mut center = (0., 0.);
                for (i, &pixel) in data.iter().enumerate() {
                    let weight = (pixel >> 24) as f32 / 255.;
                    total += weight;
                    center.0 += weight * ((i % stride) as f32 + 0.5);
                    center.1 += weight * ((i / stride) as f32 + 0.5);
                }
                assert!(total > 55. * p.scale * p.scale);
                assert!((center.0 / total / p.scale - 16.).abs() < 1.);
                assert!((center.1 / total / p.scale - 16.).abs() < 0.25);
                if let Ok(root) = std::env::var("WINISLAND_CAPTURE_DIR") {
                    let mut v = fixture(None, true, None);
                    v.lines[0].label = "Evening light".into();
                    v.lines[0].buttons[0].0 = if pause { "Pause".into() } else { "Play".into() };
                    v.equalizer = Some(pause);
                    p.scene.update(v, &idle::Motion::default(), false);
                    let s = Shape {
                        width: 212.,
                        height: 43.,
                        radius: 18.,
                        offset: 0.,
                        open: false,
                        alpha: 1.,
                    };
                    p.paint(s, &Eyes::default())?;
                    let w = p.surface.bounds.right;
                    let h = p.surface.bounds.bottom;
                    let data = pixels(&p);
                    std::fs::write(format!("{root}/music-{pause}-{dpi}-{w}-{h}.bgra"), unsafe {
                        std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), data.len() * 4)
                    })
                    .unwrap();
                }
            }
        }
        Ok(())
    }

    #[test]
    fn idle_display_modes_keep_eyes_centered_and_indicators_separate() -> Result<()> {
        use crate::prefs::{IdleDisplay, Options};
        for dpi in [96, 120, 144, 192] {
            let mut p = Painter::new(dpi)?;
            for mode in [
                IdleDisplay::Eyes,
                IdleDisplay::ClockBattery,
                IdleDisplay::Both,
            ] {
                let o = Options {
                    idle_display: mode,
                    idle_width: 96,
                    ..Options::default()
                };
                let v = View {
                    idle_display: mode,
                    status: idle::Status {
                        time: "12:58 PM".into(),
                        battery: Some((100, true)),
                        percent: true,
                        bolt: true,
                    },
                    ..Default::default()
                };
                assert!(!v.shows_status(true) && !v.shows_eyes(true));
                let mut m = idle::Motion::default();
                m.prepare_idle(o.display_width());
                let s = m.step(0.);
                p.scene.update(v, &m, false);
                p.paint(s, &Eyes::default())?;
                let frame = pixels(&p);
                capture(&p, &format!("idle-{mode:?}-{dpi}"));
                let center = p.layout(s).left + s.width * 0.5;
                let has_ink = |start: f32, end: f32| {
                    let left = ((center + start) * p.scale) as usize;
                    let right = ((center + end) * p.scale) as usize;
                    frame
                        .chunks_exact(p.surface.bounds.right as usize)
                        .any(|row| row[left..right].iter().any(|px| px & 255 > 100))
                };
                assert_eq!(has_ink(-s.width / 2., -38.), mode != IdleDisplay::Eyes);
                assert_eq!(has_ink(38., s.width / 2.), mode != IdleDisplay::Eyes);
                p.paint(s, &Eyes::new(EyeStyle::Eilik))?;
                assert_eq!(frame != pixels(&p), mode != IdleDisplay::ClockBattery);
                p.scene.view.status.battery = None;
                p.paint(s, &Eyes::default())?;
                capture(&p, &format!("no-battery-{mode:?}-{dpi}"));
            }
        }
        Ok(())
    }
    #[test]
    fn only_compact_frames_draw_eyes() -> Result<()> {
        let p = Painter::new(120)?;
        let a = Eyes::default();
        let b = Eyes::new(EyeStyle::Eilik);
        let mut m = idle::Motion::default();
        let idle = m.step(0.);
        p.paint(idle, &a)?;
        let first = pixels(&p);
        p.paint(idle, &b)?;
        assert_ne!(first, pixels(&p));
        for open in [true, false] {
            m.set_open(open);
            for frame in 0..100 {
                let shape = m.step(1. / 60.);
                if !open && !m.animating {
                    break;
                }
                if frame % 5 == 0 || !m.animating {
                    p.paint(shape, &a)?;
                    let one = pixels(&p);
                    p.paint(shape, &b)?;
                    assert_eq!(one == pixels(&p), open || shape.alpha == 0.);
                }
                if !m.animating {
                    break;
                }
            }
            assert!(!m.animating);
        }
        Ok(())
    }

    #[test]
    fn top_edge_radius_only_changes_the_attached_corners() -> Result<()> {
        let mut p = Painter::new(192)?;
        let eyes = Eyes::default();
        let shape = Shape {
            width: 208.,
            height: 38.,
            radius: 18.,
            offset: 0.,
            open: false,
            alpha: 1.,
        };
        let mut floating = None;
        for top in [0, 10, 14] {
            p.scene.view.top_radius = top;
            p.scene.view.floating = false;
            let layout = p.layout(shape);
            assert!(layout.left >= f32::from(top));
            assert!(
                p.layout(Shape {
                    width: 400.,
                    ..shape
                })
                .width
                    <= 420.
            );
            p.paint(shape, &eyes)?;
            capture(&p, &format!("edge-{top}"));
            let frame = pixels(&p);
            let stride = p.surface.bounds.right as usize;
            let left = (layout.left * p.scale) as usize;
            let right = left + (shape.width * p.scale) as usize;
            for x in [left - 5, right + 4] {
                assert_eq!(frame[3 * stride + x] >> 24 > 128, top > 0);
                assert_eq!(frame[36 * stride + x], 0);
            }
            p.scene.view.floating = true;
            p.paint(shape, &eyes)?;
            let frame = pixels(&p);
            assert!(floating.get_or_insert_with(|| frame.clone()) == &frame);
        }
        Ok(())
    }
    #[test]
    fn rendered_pixels_have_clear_corners_and_an_opaque_body() -> Result<()> {
        let eyes = Eyes::default();
        for dpi in [96, 120, 144] {
            let p = Painter::new(dpi)?;
            for (width, height, radius, open) in [(208., 38., 18., false), (328., 60., 25., true)] {
                p.paint(
                    Shape {
                        width,
                        height,
                        radius,
                        offset: 0.,
                        open,
                        alpha: 1.,
                    },
                    &eyes,
                )?;
                unsafe {
                    let _ = GdiFlush();
                }
                let stride = p.surface.bounds.right as usize;
                let count = stride * p.surface.bounds.bottom as usize;
                // SAFETY: the top-down 32-bit DIB is live and EndDraw has completed.
                let pixels = unsafe { std::slice::from_raw_parts(p.surface.pixels, count) };
                let px = |x: f32, y: f32| {
                    pixels[(y * p.scale) as usize * stride + (x * p.scale) as usize]
                };
                assert_eq!(px(0., height - 1.), 0);
                assert_eq!(px(11., height - 2.), 0);
                assert_eq!(px(13., 12.) >> 24, 255);
                assert_eq!(px(50., height + 2.), 0);
                assert!(pixels.iter().filter(|pixel| **pixel & 255 > 150).count() > 40);
            }
        }
        Ok(())
    }

    #[test]
    fn live_cards_hide_eyes_and_leave_gaps() -> Result<()> {
        let options = crate::prefs::Options::default();
        let audio = crate::audio::Snapshot::default();
        let mut p = Painter::new(120)?;
        for alert in [
            crate::view::Alert::Done,
            crate::view::Alert::Volume(45, false),
        ] {
            let mut eyes = Eyes::default();
            let view = View::build(view::Content {
                audio: &audio,
                timer: "",
                paused: false,
                tray: &[],
                send_queue: &[],
                share: None,
                alert: Some(&alert),
                drag: crate::transfer::DropZone::None,
                open: false,
                focus: None,
                options: &options,
            });
            let size = view.size(false, &Default::default());
            p.scene.update(view, &idle::Motion::default(), false);
            let s = Shape {
                width: size.0 as f32,
                height: size.1 as f32,
                radius: 18.,
                alpha: 1.,
                offset: 0.,
                open: false,
            };
            p.paint(s, &eyes)?;
            let a = pixels(&p);
            let stride = p.surface.bounds.right as usize;
            let test =
                |x: f32, y: f32| a[(y * p.scale) as usize * stride + (x * p.scale) as usize] >> 24;
            if p.scene.view.card.is_some() {
                assert_eq!(test(150., 40.), 0);
                assert_eq!(test(150., 55.), 255);
            } else {
                assert_eq!(test(238., 21.), 0);
                assert_eq!(test(260., 21.), 255);
            }
            eyes.style = EyeStyle::Eilik;
            p.paint(s, &eyes)?;
            assert_eq!(a, pixels(&p));
        }
        Ok(())
    }

    #[test]
    fn both_styles_render_a_visible_squish_and_reopen() -> Result<()> {
        let shape = idle::Motion::default().step(0.);
        for dpi in [96, 120, 144, 192] {
            let p = Painter::new(dpi)?;
            for style in [EyeStyle::Vector, EyeStyle::Eilik] {
                let mut areas = Vec::new();
                for ms in [0, 38, 92, 204, 264] {
                    p.paint(shape, &Eyes::blink_frame(style, ms))?;
                    capture(&p, &format!("blink-{style:?}-{dpi}-{ms}"));
                    areas.push(pixels(&p).iter().filter(|px| **px & 255 > 60).count());
                }
                let [open, halfway, shut, rebound, settled] = areas[..] else {
                    unreachable!()
                };
                assert!(shut > 0 && shut * 3 < open);
                assert!(shut < halfway && halfway < open);
                assert!(rebound > open);
                assert_eq!(settled, open);
            }
        }
        Ok(())
    }

    #[test]
    fn petting_renders_only_the_squint_and_blush_inside_the_idle_face() -> Result<()> {
        let shape = Shape {
            width: 96.,
            ..idle::Motion::default().step(0.)
        };
        for dpi in [96, 120, 144, 192] {
            let p = Painter::new(dpi)?;
            for style in [EyeStyle::Vector, EyeStyle::Eilik] {
                let mut eyes = Eyes::new(style);
                for (i, x) in [0., 40., 0., 40.].into_iter().enumerate() {
                    eyes.stroke(i as u64 * 100, x, i == 0);
                }
                for _ in 0..100 {
                    eyes.step(0.016);
                }
                p.paint(shape, &eyes)?;
                capture(&p, &format!("pet-{style:?}-{dpi}"));
                let data = pixels(&p);
                let mut blush = 0;
                let mut lid = 0;
                let stride = p.surface.bounds.right as usize;
                for (i, pixel) in data.iter().enumerate() {
                    let x = (i % stride) as f32 / p.scale - 58.;
                    let y = (i / stride) as f32 / p.scale;
                    let red = (pixel >> 16) & 255;
                    let green = (pixel >> 8) & 255;
                    if red > green + 20 {
                        blush += 1;
                    } else if green > 80 {
                        assert!((1.0..29.).contains(&x.abs()) && (9.0..23.).contains(&y));
                        if (x - 15.).abs() <= 2. {
                            lid += 1;
                        }
                    }
                }
                assert!(blush > 3 && lid >= 12);
            }
        }
        Ok(())
    }

    #[test]
    fn idle_motion_changes_visible_pixels() -> Result<()> {
        for dpi in [96, 120, 144, 192] {
            let p = Painter::new(dpi)?;
            let s = idle::Motion::default().step(0.);
            for style in [EyeStyle::Vector, EyeStyle::Eilik] {
                let mut face = Eyes::new(style);
                p.paint(s, &face)?;
                let initial = pixels(&p);
                capture(&p, &format!("eyes-{style:?}-{dpi}"));
                for width in [96., 280.] {
                    let shape = Shape { width, ..s };
                    p.paint(shape, &face)?;
                    capture(&p, &format!("width-{style:?}-{width}-{dpi}"));
                    let image = pixels(&p);
                    let colored =
                        |pixels: &[u32]| pixels.iter().filter(|px| **px & 255 > 60).count();
                    assert_eq!(colored(&image), colored(&initial));
                }
                for _ in 0..125 {
                    face.step(0.016);
                }
                p.paint(s, &face)?;
                assert!(initial != pixels(&p));
            }
        }
        Ok(())
    }

    pub(super) fn capture(p: &Painter, name: &str) {
        if let Ok(root) = std::env::var("WINISLAND_CAPTURE_DIR") {
            let w = p.surface.bounds.right;
            let h = p.surface.bounds.bottom;
            let data = pixels(p);
            std::fs::write(format!("{root}/{name}-{w}-{h}.bgra"), unsafe {
                std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), data.len() * 4)
            })
            .unwrap();
        }
    }

    fn fixture(alert: Option<&view::Alert>, music: bool, mic: Option<bool>) -> View {
        let audio = crate::audio::Snapshot {
            mute: mic,
            track: music.then(|| crate::audio::Track {
                title: "Midnight Drive".into(),
                playing: true,
                toggle: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        View::build(view::Content {
            audio: &audio,
            timer: "",
            paused: false,
            tray: &[],
            send_queue: &[],
            share: None,
            alert,
            drag: crate::transfer::DropZone::None,
            open: false,
            focus: None,
            options: &crate::prefs::Options::default(),
        })
    }
    #[test]
    fn same_size_swap_has_intermediate_frames_and_never_leaks_eyes() -> Result<()> {
        use view::Alert::*;
        let m = idle::Motion::default();
        let s = Shape {
            width: 224.,
            height: 38.,
            radius: 18.,
            offset: 0.,
            open: false,
            alpha: 1.,
        };
        for dpi in [96, 120, 144] {
            let mut p = Painter::new(dpi)?;
            let mut eyes = Eyes::default();
            p.scene
                .update(fixture(Some(&Volume(60, false)), false, None), &m, false);
            p.paint(s, &eyes)?;
            let before = pixels(&p);
            p.scene
                .update(fixture(Some(&Brightness(60)), false, None), &m, true);
            p.scene.step(0., &m);
            p.paint(s, &eyes)?;
            assert!(before == pixels(&p));
            let mut midway = vec![];
            for i in 0..25 {
                p.scene.step(1. / 60., &m);
                p.paint(s, &eyes)?;
                let frame = pixels(&p);
                if i == 4 {
                    midway = frame.clone();
                }
                eyes.style = EyeStyle::Eilik;
                p.paint(s, &eyes)?;
                assert!(frame == pixels(&p));
                eyes.style = EyeStyle::Vector;
            }
            assert!(midway != before && midway != pixels(&p));
            assert!(!p.scene.animating);
            p.scene.update(fixture(None, true, Some(false)), &m, false);
            let l = p.layout(s);
            assert_eq!(l.bubble.alpha, 0.);
            assert_eq!(p.scene.view.regions(l).len(), 1);
            assert_eq!(p.scene.view.regions(l)[0].action, Action::Toggle);
        }
        Ok(())
    }

    #[test]
    fn synthetic_motion_replay() -> Result<()> {
        use std::io::Write;
        use view::Alert::*;
        let mut out = std::env::var_os("WINISLAND_MOTION_CAPTURE")
            .map(|path| std::io::BufWriter::new(std::fs::File::create(path).unwrap()));
        let eyes = Eyes::default();
        let mut p = Painter::new(144)?;
        let mut m = idle::Motion::default();
        for frame in 0..366 {
            let alert = match frame {
                24..=66 => Some(Volume((32 + (frame - 24) / 3 * 3) as u8, false)),
                67..=108 => Some(Brightness(28)),
                109..=114 => Some(Volume(83, false)),
                115..=117 => Some(Brightness(60)),
                118..=144 => Some(Volume(70, false)),
                145..=180 => Some(Caps(true)),
                181..=226 => Some(Charger(true)),
                227..=256 => Some(Done),
                _ => None,
            };
            let v = fixture(
                alert.as_ref(),
                (257..293).contains(&frame),
                (257..293).contains(&frame).then_some(false),
            );
            let target = v.size(false, &Default::default());
            if m.compact != target {
                m.compact = target;
                m.wake();
            }
            p.scene.update(v, &m, true);
            let shape = m.step(1. / 60.);
            p.scene.step(1. / 60., &m);
            let layout = p.layout(shape);
            assert!(layout.width <= 420. && layout.height <= 360.);
            if frame == 365 {
                assert!(!p.scene.animating && !m.animating);
            }
            if let Some(out) = &mut out {
                p.paint(shape, &eyes)?;
                let data = pixels(&p);
                let width = (layout.width * p.scale).round() as usize;
                let height = (layout.height * p.scale).round() as usize;
                let mut canvas = vec![0u32; 720 * 210];
                if layout.bridge {
                    super::shadow::bridge(
                        &mut canvas,
                        720,
                        SIZE { cx: 720, cy: 210 },
                        ((720 - width) / 2) as i32,
                        p.scale,
                        layout,
                    );
                }
                for (y, row) in data
                    .chunks_exact(p.surface.bounds.right as usize)
                    .take(height)
                    .enumerate()
                {
                    for (x, &pixel) in row.iter().take(width).enumerate() {
                        let dest = &mut canvas[720 * y + (720 - width) / 2 + x];
                        let a = pixel >> 24;
                        let under = *dest >> 24;
                        *dest = (pixel & 0xffffff) | ((a + under * (255 - a) / 255) << 24);
                    }
                }
                // SAFETY: Win32 DIB storage is native little-endian BGRA.
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        canvas.as_ptr().cast::<u8>(),
                        std::mem::size_of_val(canvas.as_slice()),
                    )
                };
                out.write_all(bytes).unwrap();
            }
        }
        Ok(())
    }

    fn tray_fixture(n: usize, shown: bool, mixed: bool) -> View {
        let items = [
            "gooey-dynamic-island-codex-v3.zip",
            "Project notes.pdf",
            "Island mockup.png",
            "Release checklist.txt",
            "Workspace assets",
            "Frame timing.csv",
            "Test 7.png",
            "Example 8.txt",
            "Draft 9.zip",
            "Plans 10.pdf",
            "Item 11.png",
            "Final 12.pdf",
        ];
        let tray: Vec<_> = items[..n]
            .iter()
            .map(|name| crate::transfer::Item::File(name.into()))
            .collect();
        let audio = crate::audio::Snapshot {
            mute: mixed.then_some(false),
            track: mixed.then(|| crate::audio::Track {
                title: "Sample".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut v = View::build(view::Content {
            audio: &audio,
            timer: if mixed { "05:00" } else { "" },
            paused: false,
            tray: &tray,
            send_queue: &[],
            share: None,
            alert: None,
            drag: crate::transfer::DropZone::None,
            open: true,
            focus: None,
            options: &crate::prefs::Options {
                wifi_transfer: false,
                ..crate::prefs::Options::default()
            },
        });
        v.fit_tray(&mut view::TrayMenu {
            offset: if shown { 120 } else { 0 },
        });
        v
    }
    #[test]
    fn render_update_prompt() -> Result<()> {
        use crate::settings::update::Prompt;
        let prompt = Prompt::new("v0.4.0")?;
        let hwnd = prompt.handle();
        let mut r = RECT::default();
        unsafe {
            GetClientRect(hwnd, &mut r)?;
            let surface = Surface::sized(r.right, r.bottom)?;
            let dc = surface.dc;
            let render = |h| {
                let _ = SendMessageW(h, WM_PRINTCLIENT, Some(WPARAM(dc.0 as _)), None);
                let _ = GdiFlush();
            };
            render(hwnd);
            for name in [w!("Later"), w!("Update")] {
                let button = FindWindowExW(Some(hwnd), None, w!("BUTTON"), name)?;
                let mut bounds = RECT::default();
                GetWindowRect(button, &mut bounds)?;
                let mut pt = POINT {
                    x: bounds.left,
                    y: bounds.top,
                };
                assert!(ScreenToClient(hwnd, &mut pt).as_bool());
                assert!(
                    pt.x >= 0
                        && pt.y >= 0
                        && pt.x + bounds.right - bounds.left <= r.right
                        && pt.y + bounds.bottom - bounds.top <= r.bottom
                );
                let _ = SetViewportOrgEx(dc, pt.x, pt.y, None);
                render(button);
            }
            if let Ok(root) = std::env::var("WINISLAND_CAPTURE_DIR") {
                let bytes = std::slice::from_raw_parts(
                    surface.pixels.cast::<u8>(),
                    (r.right * r.bottom * 4) as usize,
                );
                std::fs::write(
                    format!("{root}/prompt-{}-{}.bgra", r.right, r.bottom),
                    bytes,
                )
                .unwrap();
            }
        }
        Ok(())
    }
    #[test]
    fn received_link_has_open_and_copy() -> Result<()> {
        use crate::localsend::receive::{Status, WebLink};
        let status = Status::Link(WebLink::parse(b"https://example.org/archive?q=1").unwrap());
        let mut p = Painter::new(192)?;
        let options = crate::prefs::Options::default();
        let mut v = fixture(None, false, None);
        v.quick_actions(view::TimerPicker::Closed, false, &options, Some(&status));
        let mut m = idle::Motion::default();
        m.reduced = true;
        m.set_open(true);
        m.expanded = v.size(true, &options);
        p.scene.update(v, &m, false);
        let s = m.step(1.);
        let areas = p.scene.view.regions(p.layout(s));
        for action in [Action::OpenLink, Action::CopyLink, Action::StopReceiving] {
            assert!(areas.iter().any(|r| r.action == action));
        }
        p.paint(s, &Eyes::default())?;
        capture(&p, "link-received");
        Ok(())
    }
    #[test]
    fn file_and_power_notices_have_one_shell() -> Result<()> {
        use view::Alert::*;
        for dpi in [96, 120, 144, 192] {
            let mut p = Painter::new(dpi)?;
            for (kind, alert) in [
                ("connected", Charger(true)),
                ("disconnected", Charger(false)),
                ("installer", Ready("Installer.exe".into())),
            ] {
                let v = fixture(Some(&alert), false, None);
                assert!(v.card.is_none());
                assert_eq!(v.lines.len(), 1);
                assert_ne!(v.lines[0].label, "WinIsland");
                let mut m = idle::Motion::default();
                m.reduced = true;
                m.compact = v.size(false, &Default::default());
                p.scene.update(v, &m, false);
                let s = m.step(0.);
                assert_eq!(p.layout(s).height, s.height);
                p.paint(s, &Eyes::default())?;
                capture(&p, &format!("notice-{kind}-{dpi}"));
            }
        }
        Ok(())
    }
    #[test]
    fn completed_files_and_press_feedback_at_each_scale() -> Result<()> {
        use crate::localsend::receive::Status;
        use crate::view::{Action, Alert, TimerPicker};
        let root = std::env::temp_dir().join(format!("wi-press-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let name = root.join("Presentation notes.pdf");
        std::fs::write(&name, b"test").unwrap();
        let eyes = Eyes::default();
        for dpi in [96, 120, 144, 192] {
            let mut p = Painter::new(dpi)?;
            for width in [300, 380] {
                for (kind, action) in [
                    ("download", Action::Open),
                    ("received", Action::OpenReceived),
                    ("batch", Action::ShowReceived),
                    ("sent", Action::DragCard),
                ] {
                    let options = crate::prefs::Options {
                        width,
                        open_file: true,
                        ..Default::default()
                    };
                    let alert = match kind {
                        "download" => Some(Alert::Ready(name.clone())),
                        "sent" => Some(Alert::ShareDone(
                            "Phone".into(),
                            1,
                            vec![crate::Item::File(name.clone())],
                        )),
                        _ => None,
                    };
                    let open = alert.is_none();
                    let mut v = View::build(view::Content {
                        audio: &Default::default(),
                        timer: "",
                        paused: false,
                        tray: &[],
                        send_queue: &[],
                        share: None,
                        alert: alert.as_ref(),
                        drag: Default::default(),
                        open,
                        focus: None,
                        options: &options,
                    });
                    if open {
                        let mut paths = vec![name.clone()];
                        if kind == "batch" {
                            paths.push("Report.pdf".into());
                        }
                        let status = Status::Done {
                            count: paths.len(),
                            paths: paths.into(),
                        };
                        v.quick_actions(TimerPicker::Closed, false, &options, Some(&status));
                    }
                    let mut m = idle::Motion::default();
                    m.reduced = true;
                    if open {
                        m.expanded = v.size(true, &options);
                    } else {
                        m.compact = v.size(false, &options);
                    }
                    m.set_open(open);
                    p.scene.update(v, &m, true);
                    // Reduced motion still fades the content in when opening.
                    let mut s = m.step(0.);
                    for _ in 0..20 {
                        s = m.step(1. / 60.);
                        p.scene.step(1. / 60., &m);
                    }
                    assert_eq!(s.alpha, 1.);
                    let areas = p.scene.view.regions(p.layout(s));
                    let drag = areas
                        .iter()
                        .find(|r| {
                            r.action
                                == if open {
                                    Action::DragReceived
                                } else {
                                    Action::DragCard
                                }
                        })
                        .unwrap();
                    assert!(drag.w > 80.);
                    for (i, r) in areas.iter().enumerate() {
                        assert_eq!(
                            view::hit(&areas, r.x + r.w / 2., r.y + r.h / 2., s.height),
                            Some((i, r.action))
                        );
                    }
                    let index = areas.iter().position(|r| r.action == action).unwrap();
                    p.press = None;
                    p.paint(s, &eyes)?;
                    let resting = pixels(&p);
                    capture(&p, &format!("files-{kind}-{width}-{dpi}"));
                    p.press = Some((index, action, 1.));
                    p.paint(s, &eyes)?;
                    let pressed = pixels(&p);
                    assert!(
                        resting.iter().zip(&pressed).filter(|(a, b)| a != b).count() > 150,
                        "missing press feedback for {kind} at width {width}, {dpi} dpi"
                    );
                    capture(&p, &format!("down-{kind}-{width}-{dpi}"));
                    p.press = None;
                    p.paint(s, &eyes)?;
                    assert!(resting == pixels(&p));
                }
            }
        }
        std::fs::remove_file(name).unwrap();
        std::fs::remove_dir(root).unwrap();
        Ok(())
    }

    #[test]
    fn quick_folders_at_each_scale() -> Result<()> {
        for dpi in [96, 120, 144, 192] {
            let mut p = Painter::new(dpi)?;
            for width in [300, 328, 350, 380] {
                for (name, count, first) in [
                    ("empty", 0, 0),
                    ("pinned", 3, 0),
                    ("overflow", 5, 1),
                    ("end", 5, 99),
                    ("disabled", 3, 0),
                ] {
                    let mut options = crate::prefs::Options {
                        width,
                        ..Default::default()
                    };
                    options.features.quick_folders = name != "disabled";
                    for path in [
                        r"D:\Projects",
                        r"C:\Downloads",
                        r"C:\Pictures",
                        r"D:\Long folder name for testing",
                        r"E:\",
                    ]
                    .iter()
                    .take(count)
                    {
                        options.pin_folder(path.into());
                    }
                    let mut v = fixture(None, false, None);
                    v.quick_folders = options.features.quick_folders;
                    if v.quick_folders {
                        v.folders = Some(view::FolderStrip::new(&options, first));
                    }
                    let mut m = idle::Motion::default();
                    m.reduced = true;
                    m.set_open(true);
                    m.expanded = v.size(true, &options);
                    p.scene.update(v, &m, false);
                    let mut s = m.step(0.);
                    for _ in 0..20 {
                        s = m.step(1. / 60.);
                        p.scene.step(1. / 60., &m);
                    }
                    let layout = p.layout(s);
                    p.paint(s, &Eyes::default())?;
                    capture(&p, &format!("folders-{name}-{width}-{dpi}"));
                    let controls = p.scene.view.regions(layout);
                    if name == "disabled" {
                        assert_eq!(layout.height, s.height);
                        assert_eq!(
                            controls.iter().map(|r| r.action).collect::<Vec<_>>(),
                            [Action::Receive, Action::Timer, Action::Settings]
                        );
                        continue;
                    }
                    assert_eq!(layout.height, s.height + view::FOLDER_SPACE);
                    assert_eq!(controls[2].action, Action::Folders);
                    let plus = controls.last().unwrap();
                    assert_eq!(plus.action, Action::AddFolder);
                    assert_eq!(plus.x + plus.w + 12., layout.left + s.width);
                    assert_eq!(plus.w, plus.h);
                    let stride = p.surface.bounds.right as usize;
                    let data = pixels(&p);
                    for r in &controls[4..] {
                        assert!(r.y > s.height && r.y + r.h <= layout.height);
                        let center = (r.x + r.w / 2., r.y + r.h / 2.);
                        assert_eq!(
                            view::hit(&controls, center.0, center.1, s.height)
                                .unwrap()
                                .1,
                            r.action
                        );
                        let x = (r.x * p.scale) as usize;
                        let right = ((r.x + r.w) * p.scale) as usize;
                        assert!(
                            ((r.y * p.scale) as usize..((r.y + r.h) * p.scale) as usize).any(|y| {
                                data[y * stride + x..y * stride + right]
                                    .iter()
                                    .any(|px| px & 255 > 100)
                            }),
                            "{:?}",
                            r.action
                        );
                    }
                    if name == "end" {
                        assert!(controls.iter().any(|r| r.action == Action::OpenFolder(4)));
                        assert!(
                            !controls
                                .iter()
                                .any(|r| r.action == Action::ScrollFolders(1))
                        );
                    }
                }
            }
        }
        Ok(())
    }
    #[test]
    fn quick_actions_fit_and_draw_at_each_scale() -> Result<()> {
        let eyes = Eyes::default();
        for dpi in [96, 120, 144, 192] {
            let mut p = Painter::new(dpi)?;
            for width in [300, 380] {
                for (name, picker) in [
                    ("presets", view::TimerPicker::Presets),
                    (
                        "custom",
                        view::TimerPicker::Custom {
                            minutes: 999,
                            replace: false,
                        },
                    ),
                ] {
                    let mut v = fixture(None, false, None);
                    v.quick_actions(picker, false, &crate::prefs::Options::default(), None);
                    let mut m = idle::Motion::default();
                    m.reduced = true;
                    m.set_open(true);
                    m.expanded = v.size(
                        true,
                        &crate::prefs::Options {
                            width,
                            ..Default::default()
                        },
                    );
                    p.scene.update(v, &m, true);
                    let mut s = m.step(0.);
                    for _ in 0..18 {
                        s = m.step(1. / 60.);
                        p.scene.step(1. / 60., &m);
                    }
                    assert_eq!(p.scene.content_opacity(s), 1.);
                    let layout = p.layout(s);
                    p.paint(s, &eyes)?;
                    let stride = p.surface.bounds.right as usize;
                    let image = pixels(&p);
                    let regions = p.scene.view.regions(layout);
                    capture(&p, &format!("{name}-{width}-{dpi}"));
                    if name == "custom" {
                        let first = regions[4];
                        let last = regions[8];
                        assert!(
                            (first.x + last.x + last.w - 2. * layout.left - s.width).abs() < 0.1
                        );
                    }
                    assert_eq!(regions.len(), 9);
                    for (i, r) in regions.iter().enumerate() {
                        assert!(r.x >= layout.left && r.x + r.w <= layout.left + s.width);
                        assert!(r.y >= 0. && r.y + r.h <= s.height);
                        assert!(
                            !regions
                                .iter()
                                .enumerate()
                                .any(|(j, other)| i != j
                                    && other.has(r.x + r.w / 2., r.y + r.h / 2.))
                        );
                        let x = (r.x * p.scale) as usize;
                        let right = ((r.x + r.w) * p.scale) as usize;
                        let y = (r.y * p.scale) as usize;
                        let bottom = ((r.y + r.h) * p.scale) as usize;
                        assert!(
                            (y..bottom).any(|row| image[row * stride + x..row * stride + right]
                                .iter()
                                .any(|px| px & 255 > 100)),
                            "Missing {:?} at {dpi}",
                            r.action
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn render_tray_at_multiple_scales() -> Result<()> {
        let eyes = Eyes::default();
        for dpi in [96, 120, 144] {
            let mut p = Painter::new(dpi)?;
            let mut m = idle::Motion::default();
            m.reduced = true;
            m.set_open(true);
            for (n, shown, mixed) in [
                (2, false, false),
                (2, true, false),
                (6, true, false),
                (12, true, true),
            ] {
                let v = tray_fixture(n, shown, mixed);
                m.expanded = v.size(true, &Default::default());
                p.scene.update(v, &m, true);
                // Reduced motion still fades in the content when other
                // activities appear. Check the fully visible controls.
                let mut s = m.step(0.);
                for _ in 0..15 {
                    s = m.step(1. / 60.);
                    p.scene.step(1. / 60., &m);
                }
                assert_eq!(p.scene.alpha(), 1.);
                let layout = p.layout(s);
                assert_eq!(layout.height, s.height);
                p.ensure_height(layout.height)?;
                p.paint(s, &eyes)?;
                let stride = p.surface.bounds.right as usize;
                let image = pixels(&p);
                let height = (s.height * p.scale).round() as usize;
                let width = (layout.width * p.scale).round() as usize;
                assert!(height <= p.surface.bounds.bottom as usize);
                for r in p
                    .scene
                    .view
                    .regions(layout)
                    .iter()
                    .filter(|r| r.action.is_tray())
                {
                    let x = (r.x * p.scale) as usize;
                    let y = (r.y * p.scale) as usize;
                    let end = ((r.x + r.w) * p.scale) as usize;
                    let bottom = ((r.y + r.h) * p.scale) as usize;
                    assert!(bottom <= height);
                    assert!(
                        (y..bottom).any(|row| image[row * stride + x..row * stride + end]
                            .iter()
                            .any(|px| px & 255 > 110)),
                        "missing {:?} at {dpi} DPI with {n} items (expanded={shown})",
                        r.action
                    );
                }
                if dpi == 120
                    && let Some(dir) = std::env::var_os("WINISLAND_TRAY_CAPTURE")
                {
                    let path = std::path::PathBuf::from(dir)
                        .join(format!("tray-{n}-{shown}-{width}-{height}.bgra"));
                    let mut bytes = Vec::new();
                    for row in image.chunks_exact(stride).take(height) {
                        for px in &row[..width] {
                            bytes.extend_from_slice(&px.to_le_bytes());
                        }
                    }
                    std::fs::write(path, bytes).unwrap();
                }
            }
        }
        Ok(())
    }
    #[test]
    fn tray_scrolling_keeps_the_header_still() -> Result<()> {
        let mut p = Painter::new(120)?;
        let mut m = idle::Motion::default();
        m.set_open(true);
        m.reduced = true;
        let mut header = None;
        let mut initial = None;
        for offset in [0, 30, 120, 240, 0] {
            let mut v = tray_fixture(6, false, false);
            v.fit_tray(&mut view::TrayMenu { offset });
            m.expanded = v.size(true, &Default::default());
            p.scene.update(v, &m, false);
            let shape = m.step(1.);
            p.paint(shape, &Eyes::default())?;
            let data = pixels(&p);
            let top = &data[..p.surface.bounds.right as usize * 70];
            assert_eq!(header.get_or_insert_with(|| top.to_vec()).as_slice(), top);
            assert_eq!(
                initial.get_or_insert_with(|| data.to_vec()).as_slice() == data,
                offset == 0
            );
        }
        Ok(())
    }
    #[test]
    fn saved_phone_button_renders_during_drop_without_network_reply() -> Result<()> {
        use crate::{localsend, prefs, transfer};
        let options = prefs::Options {
            favorite_peer: Some(prefs::SavedPeer {
                alias: "Island AAAAAA".into(),
                ip: "192.168.1.20".into(),
                port: 53318,
                https: true,
                fingerprint: "A".repeat(64),
            }),
            ..Default::default()
        };
        let searching = localsend::ShareSnapshot {
            state: localsend::ShareState::Discovering,
            ..Default::default()
        };
        let items = [transfer::Item::File("notes.pdf".into())];
        let view = |drag, open| {
            View::build(view::Content {
                audio: &crate::audio::Snapshot::default(),
                timer: "",
                paused: false,
                tray: &[],
                send_queue: if open { &items } else { &[] },
                share: Some(&searching),
                alert: None,
                drag,
                open,
                focus: None,
                options: &options,
            })
        };
        let mut p = Painter::new(120)?;
        let mut motion = idle::Motion::default();
        let hover = view(transfer::DropZone::Send, false);
        motion.compact = hover.size(false, &Default::default());
        motion.wake();
        p.scene.update(hover, &motion, true);
        for _ in 0..60 {
            motion.step(1. / 60.);
            p.scene.step(1. / 60., &motion);
        }
        let menu = view(transfer::DropZone::None, true);
        motion.set_open(true);
        motion.expanded = menu.size(true, &Default::default());
        p.scene.update(menu, &motion, true);
        // Simulate 200 ms at 60 Hz with no response from the phone.
        for _ in 0..12 {
            motion.step(1. / 60.);
            p.scene.step(1. / 60., &motion);
        }
        let shape = motion.step(0.);
        let layout = p.layout(shape);
        assert!(!p.scene.exiting() && p.scene.content_opacity(shape) * p.scene.alpha() > 0.95);
        let button = p
            .scene
            .displayed()
            .regions(layout)
            .into_iter()
            .find(|r| r.action == Action::SendToFavorite)
            .unwrap();
        assert!(button.y + button.h <= shape.height);
        p.paint(shape, &Eyes::default())?;
        let stride = p.surface.bounds.right as usize;
        let image = pixels(&p);
        let x = (button.x * p.scale) as usize;
        let end = ((button.x + button.w) * p.scale) as usize;
        let y = (button.y * p.scale) as usize;
        let bottom = ((button.y + button.h) * p.scale) as usize;
        assert!((y..bottom).any(|row| {
            image[row * stride + x..row * stride + end]
                .iter()
                .any(|px| px & 255 > 110)
        }));
        Ok(())
    }

    #[test]
    fn split_drop_cards_render_cleanly() -> Result<()> {
        for dpi in [96, 120, 144, 192] {
            let mut p = Painter::new(dpi)?;
            let items = ["Plan.pdf", "Forest.jpg", "Draft.txt", "Videos"]
                .map(|n| crate::transfer::Item::File(n.into()));
            for count in [0, 2, 4] {
                let options = crate::prefs::Options::default();
                let eyes = Eyes::default();
                for zone in [
                    crate::transfer::DropZone::Tray,
                    crate::transfer::DropZone::Send,
                ] {
                    let v = View::build(view::Content {
                        audio: &crate::audio::Snapshot::default(),
                        timer: "",
                        paused: false,
                        tray: &items[..count],
                        send_queue: &[],
                        share: None,
                        alert: None,
                        drag: zone,
                        open: false,
                        focus: None,
                        options: &options,
                    });
                    let (w, h) = v.size(false, &Default::default());
                    p.scene.update(v, &idle::Motion::default(), false);
                    let s = Shape {
                        width: w as f32,
                        height: h as f32,
                        radius: 24.,
                        alpha: 1.,
                        offset: 0.,
                        open: false,
                    };
                    p.paint(s, &eyes)?;
                    capture(&p, &format!("drop-{zone:?}-{count}-{dpi}"));
                }
            }
        }
        Ok(())
    }
}
