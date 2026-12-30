//! Shared Direct2D surface for the panel and individual native controls.
use super::*;
use crate::accent::blend;
use windows::Win32::Graphics::{
    Direct2D::{Common::*, *},
    DirectWrite::*,
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows_numerics::Vector2;
const BG: u32 = 0x101114;
const RAIL: u32 = 0x191a1f;
const CARD: u32 = 0x1d1f25;
const EDGE: u32 = 0x303239;
const FG: u32 = 0xf5f5f8;
const MUTED: u32 = 0xa5a9b6;
const DIM: u32 = 0x858996;
const BUTTON: u32 = 0x30323a;
pub(super) const EDIT_BG: u32 = 0x111216;
const NOTES: [&str; 12] = [
    "Visibility, position and shortcuts",
    "Accent color, idle display and island size",
    "Choose how the island expands and settles",
    "Choose what appears on the island",
    "Playback controls and audio output",
    "Volume, brightness and keyboard feedback",
    "Keep items nearby or send them to your phone",
    "Previews and actions for copied items",
    "Input device, activity and mute controls",
    "Folder monitoring and file actions",
    "Timers, charging and headphone alerts",
    "Only sending files to Android requires pairing.",
];
type BoxF = [f32; 4];
fn rect([x, y, w, h]: BoxF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
fn rounded(r: BoxF, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: rect(r),
        radiusX: radius,
        radiusY: radius,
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
#[derive(Clone, Copy)]
enum Face {
    Title,
    Brand,
    Label,
    Normal,
    Small,
    Caption,
    Icon,
    Tiny,
    Mono,
}
use Face::*;
struct Canvas {
    target: ID2D1DCRenderTarget,
    ink: ID2D1SolidColorBrush,
    faces: Vec<IDWriteTextFormat>,
}
thread_local! {
    static CANVAS: RefCell<Option<Canvas>>=const{RefCell::new(None)};
}
pub(super) fn release() {
    CANVAS.replace(None);
}
pub(super) fn render(
    dc: HDC,
    r: RECT,
    id: usize,
    focus: bool,
    hot: bool,
    pressed: bool,
) -> Result<()> {
    CANVAS.with_borrow_mut(|slot| unsafe {
        if slot.is_none() {
            *slot = Some(Canvas::new()?);
        }
        let c = slot.as_ref().unwrap();
        let scale = if matches!(id, update::PANEL | update::LATER | update::UPDATE) {
            update::DPI_SCALE.get()
        } else {
            SCALE.get()
        };
        let dpi = 96. * scale;
        c.target.SetDpi(dpi, dpi);
        c.target.BindDC(dc, &r)?;
        c.target.BeginDraw();
        let width = (r.right - r.left) as f32 / scale;
        let height = (r.bottom - r.top) as f32 / scale;
        if id == 0 {
            c.panel();
        } else if id == update::PANEL {
            c.update_panel(width, height);
        } else {
            c.control(id, width, height, focus, hot || pressed, pressed);
            if pressed && !matches!(id, FIELD | HUE) {
                c.stroke(
                    [1., 1., width - 2., height - 2.],
                    9.,
                    ACCENT.get().foreground(),
                    2.,
                );
            }
        }
        let result = c.target.EndDraw(None, None);
        if result.is_err() {
            *slot = None;
        }
        result
    })
}

impl Canvas {
    fn new() -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                ..Default::default()
            })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let ink = target.CreateSolidColorBrush(&rgba(FG, 1.), None)?;
            let mut faces = Vec::new();
            let ui = w!("Segoe UI Variable Text");
            let icon = w!("Segoe Fluent Icons");
            for (font, size, weight) in [
                (w!("Segoe UI Variable Display"), 26., 650),
                (ui, 17., 650),
                (ui, 14., 600),
                (ui, 14., 450),
                (ui, 13., 430),
                (ui, 12., 600),
                (icon, 16., 400),
                (icon, 11., 400),
                (w!("Consolas"), 14., 400),
            ] {
                let face = write.CreateTextFormat(
                    font,
                    None,
                    DWRITE_FONT_WEIGHT(weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-US"),
                )?;
                face.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                face.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let ellipsis = write.CreateEllipsisTrimmingSign(&face)?;
                face.SetTrimming(
                    &DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        ..Default::default()
                    },
                    &ellipsis,
                )?;
                faces.push(face);
            }
            Ok(Self { target, ink, faces })
        }
    }
    fn clear(&self, rgb: u32) {
        unsafe {
            self.target.Clear(Some(&rgba(rgb, 1.)));
        }
    }
    fn fill(&self, r: BoxF, radius: f32, rgb: u32) {
        unsafe {
            self.ink.SetColor(&rgba(rgb, 1.));
            self.target
                .FillRoundedRectangle(&rounded(r, radius), &self.ink);
        }
    }
    fn stroke(&self, r: BoxF, radius: f32, rgb: u32, width: f32) {
        unsafe {
            self.ink.SetColor(&rgba(rgb, 1.));
            self.target
                .DrawRoundedRectangle(&rounded(r, radius), &self.ink, width, None);
        }
    }
    fn circle(&self, cx: f32, cy: f32, r: f32, rgb: u32) {
        self.fill([cx - r, cy - r, r * 2., r * 2.], r, rgb);
    }
    fn text(&self, s: &str, r: BoxF, rgb: u32, font: Face, center: bool) {
        let f = &self.faces[font as usize];
        unsafe {
            self.ink.SetColor(&rgba(rgb, 1.));
            let _ = f.SetTextAlignment(if center {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            });
            self.target.DrawText(
                &s.encode_utf16().collect::<Vec<_>>(),
                f,
                &rect(r),
                &self.ink,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
    fn gradient(&self, r: BoxF, radius: f32, vertical: bool, colors: &[(u32, f32)]) {
        let [x, y, w, h] = r;
        let stops = colors
            .iter()
            .enumerate()
            .map(|(i, &(color, a))| D2D1_GRADIENT_STOP {
                position: i as f32 / (colors.len() - 1) as f32,
                color: rgba(color, a),
            })
            .collect::<Vec<_>>();
        unsafe {
            if let Ok(collection) = self.target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) && let Ok(brush) = self.target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 { x, y },
                    endPoint: if vertical {
                        Vector2 { x, y: y + h }
                    } else {
                        Vector2 { x: x + w, y }
                    },
                },
                None,
                &collection,
            ) {
                self.target
                    .FillRoundedRectangle(&rounded(r, radius), &brush);
            }
        }
    }
    fn brand(&self, tint: u32) {
        self.fill([21., 21., 40., 40.], 12., blend(RAIL, tint, 0.14));
        self.fill([25., 32., 32., 17.], 8.5, 0x050609);
        self.circle(33., 40.5, 3., tint);
        for (i, h) in [4., 9., 6.].iter().enumerate() {
            self.fill([43. + i as f32 * 3., 40.5 - h * 0.5, 1.6, *h], 0.8, tint);
        }
        self.text("WinIsland", [72., 17., 130., 25.], FG, Brand, false);
        self.text(
            concat!("Companion · v", env!("CARGO_PKG_VERSION")),
            [73., 40., 132., 20.],
            MUTED,
            Small,
            false,
        );
    }
    fn update_panel(&self, width: f32, height: f32) {
        let tint = ACCENT.get().foreground();
        self.clear(BG);
        self.stroke([0.5, 0.5, width - 1., height - 1.], 9., EDGE, 1.);
        self.fill([24., 22., 40., 40.], 12., blend(BG, tint, 0.14));
        self.text("\u{e896}", [24., 22., 40., 40.], tint, Icon, true);
        self.text("Update WinIsland?", [78., 22., 318., 39.], FG, Title, false);
        update::TAG.with_borrow(|tag| {
            self.text(
                &format!("v{}  →  {tag}", env!("CARGO_PKG_VERSION")),
                [24., 72., 372., 22.],
                tint,
                Label,
                false,
            )
        });
        self.text(
            "Download the installer from GitHub now. You’ll be",
            [24., 96., 372., 20.],
            MUTED,
            Normal,
            false,
        );
        self.text(
            "asked before Setup opens.",
            [24., 116., 372., 20.],
            MUTED,
            Normal,
            false,
        );
    }
    fn panel(&self) {
        let page = PAGE.get();
        let tint = ACCENT.get().foreground();
        let x = X as f32;
        let w = CONTENT as f32;
        self.clear(BG);
        self.fill([0., 0., RAIL_W as f32, WINDOW_H as f32], 0., RAIL);
        self.fill([RAIL_W as f32 - 1., 0., 1., WINDOW_H as f32], 0., EDGE);
        self.brand(tint);
        self.text("Settings", [26., 65., 108., 25.], MUTED, Caption, false);
        self.text("Modules", [26., 248., 116., 25.], MUTED, Caption, false);
        self.text(PAGES[page].0, [x, 15., w - 92., 37.], FG, Title, false);
        self.text(NOTES[page], [x, 50., w, 22.], MUTED, Normal, false);
        self.fill([x, 590., w, 1.], 0., EDGE);
        self.fill([20., 590., 176., 1.], 0., EDGE);
        let saved = SAVED.get();
        self.text(
            if saved { "\u{E73E}" } else { "\u{E7BA}" },
            [x, 601., 20., 38.],
            if saved { tint } else { 0xffbc8b },
            Icon,
            true,
        );
        self.text(
            if saved {
                "Saved on this device"
            } else {
                "Couldn’t save changes"
            },
            [x + 28., 601., 280., 38.],
            if saved { MUTED } else { 0xffbc8b },
            Small,
            false,
        );
        if page == 1 {
            if let Some(d) = DRAFT.get() {
                self.custom(d);
            } else {
                self.fill([x, 88., w, 130.], 16., CARD);
                self.stroke([x + 0.5, 88.5, w - 1., 129.], 15.5, EDGE, 1.);
                self.text("Accent color", [x + 21., 101., 180., 24.], FG, Brand, false);
                let (name, rgb) = ACCENT.get().selected();
                self.text(
                    &format!("{name}   ·   #{rgb:06X}"),
                    [x + 21., 126., 240., 21.],
                    MUTED,
                    Small,
                    false,
                );
                self.preview(x + w - 206., 104., tint);
                for (title, dx, y) in [("Idle eyes", 0., 223.), ("Island size", 0., 404.)] {
                    self.text(title, [x + dx + 3., y, 180., 28.], FG, Label, false);
                }
            }
        }
    }
    fn preview(&self, x: f32, y: f32, tint: u32) {
        self.fill([x, y, 184., 40.], 20., 0x020205);
        for (i, h) in [10., 18., 12.].iter().enumerate() {
            self.fill(
                [x + 18. + i as f32 * 5., y + 20. - h / 2., 3., *h],
                1.5,
                tint,
            );
        }
        self.text("WinIsland", [x + 41., y, 100., 40.], tint, Label, false);
        self.circle(x + 162., y + 20., 13., blend(0x020205, tint, 0.20));
        for dx in [158., 163.] {
            self.fill([x + dx, y + 14.5, 3., 11.], 1.25, tint);
        }
    }
    fn eye_preview(&self, style: EyeStyle, x: f32, y: f32, width: f32, tint: u32) {
        self.fill([x - width * 0.5, y - 19., width, 38.], 19., 0x020205);
        let mut eyes = Eyes::new(style);
        eyes.color = tint;
        let _ = eyes.draw(&self.target, Vector2 { x, y }, 0.36, 1.);
    }
    fn custom(&self, d: picker::Draft) {
        let (x, w) = (X as f32, CONTENT as f32);
        let accent = Accent {
            preset: None,
            custom: d.rgb(),
        };
        let tint = accent.foreground();
        self.fill([x, 88., w, 496.], 16., CARD);
        self.stroke([x + 0.5, 88.5, w - 1., 495.], 15.5, EDGE, 1.);
        self.text(
            if d.eyes { "Eye color" } else { "Custom accent" },
            [x + 22., 105., 250., 29.],
            FG,
            Brand,
            false,
        );
        self.text(
            "Choose a shade or enter a hex value.",
            [x + 22., 133., 350., 24.],
            MUTED,
            Normal,
            false,
        );
        self.gradient(
            [x + 22., 168., w - 44., 68.],
            11.,
            false,
            &[(blend(CARD, tint, 0.13), 1.), (blend(CARD, tint, 0.35), 1.)],
        );
        if d.eyes {
            self.eye_preview(EyeStyle::Vector, x + 0.5 * w - 100., 202., 184., tint);
            self.eye_preview(EyeStyle::Eilik, x + 0.5 * w + 100., 202., 184., tint);
        } else {
            self.preview(x + 0.5 * w - 92., 182., tint);
        }
        self.text("Hex color", [x + 394., 260., 181., 26.], FG, Label, false);
        self.fill([x + 394., 296., 190., 44.], 9., EDIT_BG);
        let focused = unsafe { GetDlgCtrlID(GetFocus()) == HEX as i32 };
        self.stroke(
            [x + 394., 296., 190., 44.],
            9.,
            if !d.valid {
                0xff8b8c
            } else if focused {
                tint
            } else {
                0x494b56
            },
            1.5,
        );
        let current = if d.eyes {
            d.original
        } else {
            ACCENT.get().selected().1
        };
        for (i, (name, rgb)) in [("Current", current), ("New", d.rgb())].iter().enumerate() {
            let sx = x + 394. + i as f32 * 100.;
            self.text(name, [sx, 356., 90., 24.], MUTED, Small, false);
            self.fill([sx, 386., 90., 42.], 9., *rgb);
            self.stroke([sx + 0.5, 386.5, 89., 41.], 8.5, blend(*rgb, FG, 0.18), 1.);
        }
        if !d.valid {
            self.text(
                "Enter six hex digits.",
                [x + 394., 439., 200., 23.],
                0xff8b8c,
                Small,
                false,
            );
        } else if tint != d.rgb() {
            self.text(
                "Lightened for readability",
                [x + 394., 439., 200., 23.],
                MUTED,
                Small,
                false,
            );
            self.text(
                &format!("Display   #{tint:06X}"),
                [x + 394., 462., 200., 23.],
                tint,
                Mono,
                false,
            );
        }
        self.fill([x + 22., 515., w - 44., 1.], 0., EDGE);
    }
    fn picker_control(&self, id: usize, d: picker::Draft, w: f32, h: f32, hot: bool) {
        let tint = Accent {
            preset: None,
            custom: d.rgb(),
        }
        .foreground();
        self.clear(CARD);
        let (cx, cy) = match id {
            FIELD => {
                let r = [10., 10., w - 20., h - 20.];
                self.gradient(r, 7., false, &[(0xffffff, 1.), (d.pure(), 1.)]);
                self.gradient(r, 7., true, &[(0, 0.), (0, 1.)]);
                (10. + (w - 20.) * d.s, 10. + (h - 20.) * (1. - d.v))
            }
            HUE => {
                self.gradient(
                    [10., h / 2. - 7., w - 20., 14.],
                    7.,
                    false,
                    &[
                        (0xff0000, 1.),
                        (0xffff00, 1.),
                        (0x00ff00, 1.),
                        (0x00ffff, 1.),
                        (0x0000ff, 1.),
                        (0xff00ff, 1.),
                        (0xff0000, 1.),
                    ],
                );
                (10. + (w - 20.) * d.h, h / 2.)
            }
            _ => {
                let apply = id == APPLY && d.valid;
                let bg = if apply { tint } else { BUTTON };
                self.fill(
                    [0., 0., w, h],
                    10.,
                    if hot && (apply || id == DISCARD) {
                        blend(bg, FG, 0.13)
                    } else {
                        bg
                    },
                );
                self.text(
                    if id == APPLY { "Apply color" } else { "Cancel" },
                    [0., 0., w, h],
                    if apply {
                        BG
                    } else if id == DISCARD {
                        FG
                    } else {
                        DIM
                    },
                    Label,
                    true,
                );
                return;
            }
        };
        self.circle(cx, cy, 9., 0x17181b);
        self.circle(cx, cy, 8., 0xffffff);
        self.circle(cx, cy, 5.5, if id == FIELD { d.rgb() } else { d.pure() });
    }
    fn control(&self, id: usize, w: f32, h: f32, focus: bool, hot: bool, pressed: bool) {
        let accent = ACCENT.get();
        let tint = accent.foreground();
        let full = [0., 0., w, h];
        let hover = if pressed { 0x414450 } else { 0x2b2d35 };
        let mid = h * 0.5;
        if matches!(id, update::LATER | update::UPDATE) {
            let primary = id == update::UPDATE;
            self.clear(BG);
            let color = if primary {
                blend(
                    tint,
                    BG,
                    if pressed {
                        0.32
                    } else if hot {
                        0.12
                    } else {
                        0.
                    },
                )
            } else if hot {
                hover
            } else {
                BUTTON
            };
            self.fill(full, 10., color);
            self.text(
                if primary { "Update" } else { "Later" },
                full,
                if primary { BG } else { FG },
                Label,
                true,
            );
        } else if (NAV..NAV + PAGES.len()).contains(&id) {
            self.clear(RAIL);
            let (title, glyph) = PAGES[id - NAV];
            let active = PAGE.get() + NAV == id;
            if active || hot {
                self.fill(
                    full,
                    10.,
                    if active {
                        blend(RAIL, tint, if hot { 0.20 } else { 0.14 })
                    } else {
                        hover
                    },
                );
            }
            self.text(
                glyph,
                [9., 0., 27., h],
                if active { tint } else { 0xbbbfca },
                Icon,
                true,
            );
            self.text(
                title,
                [45., 0., w - 49., h],
                if active { tint } else { 0xe3e4e9 },
                if active { Label } else { Normal },
                false,
            );
        } else if matches!(id, MINIMIZE | EXIT) {
            self.clear(BG);
            if hot {
                self.fill(full, 8., if id == EXIT { 0xb82b39 } else { hover });
            }
            self.text(
                if id == EXIT { "\u{e8bb}" } else { "\u{e921}" },
                full,
                if hot { FG } else { MUTED },
                Tiny,
                true,
            );
        } else if matches!(id, RESET | RESET_ALL) {
            self.clear(if id == RESET { BG } else { RAIL });
            if id == RESET || hot {
                self.fill(full, 9., if hot { hover } else { CARD });
            }
            if id == RESET_ALL {
                self.text("\u{e72c}", [4., 0., 26., h], MUTED, Icon, true);
                self.text("Reset all", [36., 0., w - 36., h], MUTED, Small, false);
            } else {
                self.stroke([0.5, 0.5, w - 1., h - 1.], 8.5, EDGE, 1.);
                self.text("Reset section", full, 0xd5d7df, Small, true);
            }
        } else if (SWATCH..PICK).contains(&id) {
            self.clear(CARD);
            let rgb = PRESETS[id - SWATCH].1;
            let selected = accent.preset == Some(id - SWATCH);
            let (cx, cy) = (w * 0.5, mid);
            let radius = if pressed {
                13.
            } else if hot {
                17.
            } else {
                15.
            };
            self.circle(cx, cy, radius, rgb);
            if selected {
                self.stroke([cx - 19., cy - 19., 38., 38.], 19., rgb, 2.);
                self.text("\u{e73e}", full, 0x141518, Icon, true);
            }
        } else if id == PICK {
            self.clear(CARD);
            let selected = accent.preset.is_none();
            self.fill(full, 10., if hot { hover } else { BUTTON });
            self.stroke(
                [0.75, 0.75, w - 1.5, h - 1.5],
                9.,
                if selected { tint } else { 0x444750 },
                1.5,
            );
            self.circle(21., mid, 9., 0x888a96);
            self.circle(21., mid, 8., accent.custom);
            self.text("Custom", [38., 0., 62., h], FG, Label, false);
            self.text("\u{e70f}", [96., 0., 20., h], FG, Tiny, true);
        } else if let Some(d) = DRAFT.get() {
            self.picker_control(id, d, w, h, hot);
        } else {
            ROWS.with_borrow(|list| {
                if let Some(i) = list.iter().position(|r| r.id == id) {
                    let row = &list[i];
                    let place = placement(PAGE.get(), list, i);
                    self.clear(BG);
                    if matches!(id, VECTOR | EILIK) {
                        let selected = row.checked == Some(true);
                        let fill = if hot { hover } else { CARD };
                        let surface = [1., 1., w - 2., h - 2.];
                        self.fill(
                            surface,
                            15.,
                            if selected {
                                blend(fill, tint, 0.07)
                            } else {
                                fill
                            },
                        );
                        self.stroke(
                            surface,
                            15.,
                            if selected { tint } else { EDGE },
                            if selected { 1.6 } else { 1. },
                        );
                        let preview_width = f32::from(PREVIEW_WIDTH.get()) * 0.9;
                        let style = if id == VECTOR {
                            EyeStyle::Vector
                        } else {
                            EyeStyle::Eilik
                        };
                        self.eye_preview(style, w * 0.5, 31., preview_width, EYE_TINT.get());
                        self.text(&row.label, [19., 55., w - 70., 29.], FG, Brand, false);
                        let x = w - 30.;
                        if selected {
                            self.circle(x, 70., 10., tint);
                            self.text("\u{e73e}", [x - 10., 60., 20., 20.], 0x141518, Tiny, true);
                        } else {
                            self.stroke([x - 9., 61., 18., 18.], 9., 0x777b89, 1.5);
                        }
                        return;
                    }
                    let top = if place.first { 0.5 } else { -16. };
                    let bottom = if place.last { h - 0.5 } else { h + 16. };
                    let surface = [0.5, top, w - 1., bottom - top];
                    self.fill(
                        surface,
                        14.,
                        if row.enabled && hot {
                            if pressed { 0x333640 } else { 0x262830 }
                        } else {
                            CARD
                        },
                    );
                    self.stroke(surface, 14., EDGE, 1.);
                    if !place.last {
                        self.fill([19., h - 1., w - 38., 1.], 0., EDGE);
                    }
                    let fg = if row.enabled { FG } else { DIM };
                    if id == EYE_COLOR {
                        self.text(&row.label, [19., 0., w - 157., h], fg, Normal, false);
                        let x = w - 136.;
                        if row.enabled {
                            self.fill(
                                [x, mid - 15., 119., 30.],
                                8.,
                                if hot { hover } else { BUTTON },
                            );
                            self.stroke([x, mid - 15., 119., 30.], 8., 0x464953, 1.);
                            self.text("\u{e70f}", [x + 94., 0., 18., h], FG, Tiny, true);
                        }
                        let offset = if row.enabled { 0. } else { 22. };
                        self.circle(x + 16. + offset, mid, 7., EYE_TINT.get());
                        self.text(
                            &row.value,
                            [x + 26. + offset, 0., 68., h],
                            if row.enabled { FG } else { MUTED },
                            Mono,
                            true,
                        );
                        return;
                    }
                    let menu = !row.choices.is_empty();
                    let available = if let Some(on) = row.checked {
                        let x = w - 59.;
                        self.fill(
                            [x, mid - 11., 40., 22.],
                            11.,
                            if !row.enabled {
                                0x40424b
                            } else if on {
                                tint
                            } else {
                                0x555864
                            },
                        );
                        self.circle(
                            x + if on { 29. } else { 11. },
                            mid,
                            8.,
                            if !row.enabled {
                                DIM
                            } else if on {
                                0x141518
                            } else {
                                FG
                            },
                        );
                        x - 32.
                    } else {
                        let width = (row.value.chars().count() as f32 * 7.3
                            + if menu { 51. } else { 34. })
                        .clamp(90., 205.);
                        let x = w - 18. - width;
                        let button = [x, mid - 15., width, 30.];
                        self.fill(
                            button,
                            8.,
                            if hot && row.enabled { 0x3b3e48 } else { BUTTON },
                        );
                        self.stroke(button, 8., if row.enabled { 0x464953 } else { EDGE }, 1.);
                        self.text(
                            &row.value,
                            [x + 9., 0., width - if menu { 37. } else { 18. }, h],
                            if !menu && row.enabled { tint } else { fg },
                            Small,
                            true,
                        );
                        if menu {
                            self.text("\u{e70d}", [x + width - 26., 0., 20., h], fg, Tiny, true);
                        }
                        x - 34.
                    };
                    if row.hint.is_empty() {
                        self.text(&row.label, [19., 0., available, h], fg, Normal, false);
                    } else {
                        self.text(
                            &row.label,
                            [19., mid - 21., available, 22.],
                            fg,
                            Label,
                            false,
                        );
                        self.text(
                            &row.hint,
                            [19., mid - 1., available, 21.],
                            if row.enabled { MUTED } else { DIM },
                            Small,
                            false,
                        );
                    }
                }
            });
        }
        if focus {
            self.stroke(
                [2., 2., w - 4., h - 4.],
                9.,
                if matches!(id, APPLY | update::UPDATE) {
                    BG
                } else {
                    tint
                },
                1.5,
            );
        }
    }
}
