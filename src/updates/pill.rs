//! A transient, non-activating window below the current island. It never
//! participates in the island's hover, drop target or alert replacement.
use crate::{
    Options, Painter, Window,
    draw::{PillFrame, PillHit},
    reduced_motion, shell, ticks,
};
use windows::{
    Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, HSTRING, Result, w},
};

const CLASS: windows::core::PCWSTR = w!("WinIsland.Companion.UpdatePill.v1");
const LIFETIME: u64 = 15_000;
const FRAME: usize = 1;

fn placement(anchor: RECT, area: RECT, scale: f32, label: &str) -> Option<(POINT, SIZE)> {
    let px = |dip: f32| (dip * scale).round() as i32;
    let margin = px(8.);
    let width = 252. + 7. * label.len().saturating_sub(6).min(16) as f32;
    let size = SIZE {
        cx: px(width),
        cy: px(38.),
    };
    let x_max = area.right - margin - size.cx;
    let y = anchor.bottom + margin;
    if x_max < area.left + margin || y + size.cy > area.bottom || anchor.bottom <= area.top {
        return None;
    }
    let x = ((anchor.left + anchor.right - size.cx) / 2).clamp(area.left + margin, x_max);
    Some((POINT { x, y }, size))
}

fn hit(size: SIZE, x: i32, y: i32) -> Option<PillHit> {
    if !(0..size.cx).contains(&x) || !(0..size.cy).contains(&y) {
        None
    } else if x >= size.cx - size.cy {
        Some(PillHit::Dismiss)
    } else {
        Some(PillHit::Review)
    }
}

fn opacity(elapsed: u64, remaining: u64, reduced: bool) -> u8 {
    if reduced {
        return 255;
    }
    let t = (elapsed.min(remaining) as f32 / 180.).min(1.);
    (255. * t * (2. - t)).round().max(1.) as u8
}

pub struct Pill {
    window: Window,
    label: String,
    last: Option<PillFrame>,
    pressed: Option<PillHit>,
    started: u64,
    deadline: u64,
}

impl Pill {
    pub fn new(label: &str) -> Result<Self> {
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                hInstance: instance,
                lpszClassName: CLASS,
                lpfnWndProc: Some(crate::edge_procedure),
                hCursor: LoadCursorW(None, IDC_HAND)?,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Error::from_thread());
            }
            let title = HSTRING::from(format!("WinIsland update available · {label}"));
            let window = Window(CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS,
                &title,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?);
            Ok(Self {
                window,
                label: label.into(),
                last: None,
                pressed: None,
                started: 0,
                deadline: 0,
            })
        }
    }

    pub fn hide(&mut self) {
        if self.last.take().is_some() {
            self.pressed = None;
            unsafe {
                if GetCapture() == self.window.0 {
                    let _ = ReleaseCapture();
                }
                let _ = KillTimer(Some(self.window.0), FRAME);
                let _ = ShowWindow(self.window.0, SW_HIDE);
            }
        }
    }

    pub fn sync(
        &mut self,
        anchor: HWND,
        painter: &Painter,
        options: &Options,
        reduced: bool,
    ) -> bool {
        let mut bounds = RECT::default();
        if unsafe { GetWindowRect(anchor, &mut bounds) }.is_err() {
            return false;
        }
        let Some((mut origin, size)) = placement(bounds, painter.area, painter.scale, &self.label)
        else {
            self.hide();
            return true;
        };
        let hwnd = self.window.0;
        let now = ticks();
        let mut cursor = POINT::default();
        let hover = unsafe {
            (GetCursorPos(&mut cursor).is_ok() && WindowFromPoint(cursor) == hwnd)
                .then(|| hit(size, cursor.x - origin.x, cursor.y - origin.y))
                .flatten()
        };
        if self.last.is_none() {
            self.started = now;
            self.deadline = now + LIFETIME;
        } else if hover.is_some() {
            self.deadline = self.deadline.max(now + 2000);
        } else if now >= self.deadline {
            return false;
        }
        let opacity = opacity(now - self.started, self.deadline - now, reduced);
        origin.y -= ((1. - opacity as f32 / 255.) * 5. * painter.scale).round() as i32;
        if unsafe { GetCapture() } != hwnd {
            self.pressed = None;
        }
        let frame = PillFrame {
            pressed: self.pressed.filter(|p| hover == Some(*p)),
            origin,
            size,
            hover,
            opacity,
            accent: options.accent.foreground(),
        };
        if self.last == Some(frame) {
            return true;
        }
        if painter.present_update(hwnd, frame, &self.label).is_err() {
            return false;
        }
        // The main renderer follows notch movement on every frame. Only
        // the short fades need a fast timer when the island is at rest.
        let interval = |alpha| if alpha == 255 { 80 } else { 16 };
        unsafe {
            if self.last.map(|f| interval(f.opacity)) != Some(interval(opacity))
                && SetTimer(Some(hwnd), FRAME, interval(opacity), None) == 0
            {
                return false;
            }
            if self.last.is_none() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.last = Some(frame);
        true
    }

    pub fn owns(&self, msg: &MSG) -> bool {
        msg.hwnd == self.window.0
    }

    pub fn visible(&self) -> bool {
        self.last.is_some()
    }

    pub fn handle(
        &mut self,
        msg: &MSG,
        anchor: HWND,
        painter: &Painter,
        options: &Options,
        reduced: bool,
    ) -> bool {
        let button = || {
            self.last.and_then(|frame| {
                hit(
                    frame.size,
                    msg.lParam.0 as i16 as i32,
                    (msg.lParam.0 >> 16) as i16 as i32,
                )
            })
        };
        match msg.message {
            WM_TIMER if msg.wParam.0 == FRAME && msg.lParam.0 == 0 => {
                if self.last.is_some() {
                    return self.sync(anchor, painter, options, reduced);
                }
            }
            WM_LBUTTONDOWN => {
                self.pressed = button();
                if self.pressed.is_some() {
                    unsafe {
                        SetCapture(self.window.0);
                    }
                }
                return self.sync(anchor, painter, options, reduced);
            }
            WM_LBUTTONUP => {
                let clicked = button();
                if unsafe { GetCapture() } != self.window.0 {
                    self.pressed = None;
                } else {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                if self.pressed.take() == clicked && clicked.is_some() {
                    if clicked == Some(PillHit::Review) {
                        unsafe {
                            let _ = PostMessageW(
                                Some(anchor),
                                WM_COMMAND,
                                WPARAM(shell::CHECK_UPDATES),
                                LPARAM(0),
                            );
                        }
                    }
                    return false;
                }
                return self.sync(anchor, painter, options, reduced);
            }
            WM_CLOSE | WM_RBUTTONUP => return false,
            _ => unsafe {
                DispatchMessageW(msg);
            },
        }
        true
    }

    // Standalone so no new message protocol or restart is needed to try it.
    pub fn preview(anchor: HWND) -> bool {
        unsafe {
            if !IsWindowVisible(anchor).as_bool() {
                return false;
            }
            let Ok(mut pill) = Self::new("Preview") else {
                return false;
            };
            let Ok(painter) = Painter::new(GetDpiForWindow(anchor)) else {
                return false;
            };
            let options = Options::load();
            let reduced = reduced_motion(&options);
            if !pill.sync(anchor, &painter, &options, reduced) || pill.last.is_none() {
                return false;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if !pill.owns(&msg) {
                    DispatchMessageW(&msg);
                    continue;
                }
                if !IsWindowVisible(anchor).as_bool()
                    || !pill.handle(&msg, anchor, &painter, &options, reduced)
                    || pill.last.is_none()
                {
                    break;
                }
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centered_below_visible_content_at_each_dpi() {
        let area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        for scale in [1., 1.25, 1.5, 2.] {
            for bottom in [38, 85, 315] {
                let anchor = RECT {
                    left: 800,
                    top: 0,
                    right: 1120,
                    bottom,
                };
                let (pos, size) = placement(anchor, area, scale, "v0.3.2").unwrap();
                assert_eq!(pos.y - bottom, (8. * scale).round() as i32);
                assert!((2 * pos.x + size.cx - 1920).abs() <= 1);
                assert_eq!(hit(size, size.cx / 2, size.cy / 2), Some(PillHit::Review));
                assert_eq!(
                    hit(size, size.cx - size.cy / 2, size.cy / 2),
                    Some(PillHit::Dismiss)
                );
                assert_eq!(hit(size, -1, 0), None);
            }
        }
    }

    #[test]
    fn placement_respects_work_area_and_tall_islands() {
        let area = RECT {
            left: 44,
            top: 0,
            right: 1000,
            bottom: 750,
        };
        for left in [45, 910] {
            let anchor = RECT {
                left,
                top: 0,
                right: left + 80,
                bottom: 95,
            };
            let (p, s) = placement(anchor, area, 1.5, "Preview").unwrap();
            assert!(p.x >= area.left && p.x + s.cx <= area.right);
            assert!(
                placement(
                    RECT {
                        bottom: 711,
                        ..anchor
                    },
                    area,
                    1.5,
                    "Preview"
                )
                .is_none()
            );
        }
    }

    #[test]
    fn motion_preference_and_fade_timing() {
        assert_eq!(opacity(1, 15000, true), 255);
        assert_eq!(opacity(15000, 1, true), 255);
        assert!(opacity(25, 15000, false) < opacity(100, 15000, false));
        assert_eq!(opacity(250, 14000, false), 255);
        assert_eq!(opacity(15000, 40, false), opacity(40, 15000, false));
    }
}
