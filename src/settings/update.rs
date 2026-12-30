//! Modeless update prompt. The overlay, pill and file transfers keep using
//! the main message loop while the user decides.
use super::*;
use crate::Window;

const PROMPT_CLASS: PCWSTR = w!("WinIsland.Companion.UpdateDialog.v1");
const CHOICE: u32 = WM_APP + 56;
pub(super) const PANEL: usize = 710;
pub(super) const LATER: usize = 711;
pub(super) const UPDATE: usize = 712;
const WIDTH_DIP: i32 = 420;
const HEIGHT_DIP: i32 = 212;
thread_local! {
    pub(super) static TAG: RefCell<String> = const { RefCell::new(String::new()) };
    pub(super) static DPI_SCALE: Cell<f32> = const { Cell::new(1.) };
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT | WM_PRINTCLIENT => return paint(hwnd, msg, wp, PANEL),
            WM_ERASEBKGND => return LRESULT(1),
            // Neither the short-lived pill, focus loss nor Alt+F4 decides for the user.
            WM_CLOSE => {}
            WM_LBUTTONDOWN => {
                let _ = ReleaseCapture();
                let _ = SendMessageW(
                    hwnd,
                    WM_NCLBUTTONDOWN,
                    Some(WPARAM(HTCAPTION as _)),
                    Some(lp),
                );
            }
            WM_COMMAND
                if matches!(wp.0, LATER | UPDATE)
                    && GetDlgItem(Some(hwnd), wp.0 as i32)
                        .is_ok_and(|button| button.0 as isize == lp.0) =>
            {
                let _ = PostMessageW(Some(hwnd), CHOICE, wp, LPARAM(0));
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

pub struct Prompt {
    window: Window,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    Later,
    Update,
}

impl Prompt {
    pub fn new(tag: &str) -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                hInstance: instance,
                lpszClassName: PROMPT_CLASS,
                lpfnWndProc: Some(procedure),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Error::from_thread());
            }
            let area = crate::draw::work_area();
            let scale = (GetDpiForSystem() as f32 / 96.)
                .min((area.right - area.left) as f32 / WIDTH_DIP as f32)
                .min((area.bottom - area.top) as f32 / HEIGHT_DIP as f32);
            let px = |n: i32| (n as f32 * scale).round() as i32;
            DPI_SCALE.set(scale);
            TAG.set(tag.to_owned());
            let window = Window(CreateWindowExW(
                WS_EX_APPWINDOW,
                PROMPT_CLASS,
                &HSTRING::from(format!("Update WinIsland to {tag}")),
                WS_POPUP | WS_CLIPCHILDREN,
                (area.left + area.right - px(WIDTH_DIP)) / 2,
                (area.top + area.bottom - px(HEIGHT_DIP)) / 2,
                px(WIDTH_DIP),
                px(HEIGHT_DIP),
                None,
                None,
                Some(instance),
                None,
            )?);
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                window.0,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round).cast(),
                std::mem::size_of_val(&round) as _,
            );
            for (id, label, x) in [(LATER, "Later", 24), (UPDATE, "Update", 216)] {
                make(
                    window.0,
                    id,
                    label,
                    RECT {
                        left: px(x),
                        top: px(146),
                        right: px(x + 180),
                        bottom: px(188),
                    },
                    false,
                )?;
            }
            Ok(Self { window })
        }
    }

    pub fn show(&self, manual: bool) {
        if cfg!(test) {
            return;
        }
        unsafe {
            let hwnd = self.window.0;
            let _ = ShowWindow(
                hwnd,
                if manual {
                    SW_SHOWNORMAL
                } else {
                    SW_SHOWNOACTIVATE
                },
            );
            if manual {
                let _ = SetForegroundWindow(hwnd);
                if let Ok(later) = GetDlgItem(Some(hwnd), LATER as _) {
                    let _ = SetFocus(Some(later));
                }
            } else {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    }

    pub fn dispatch(&self, msg: &MSG) -> Option<Choice> {
        unsafe {
            let hwnd = self.window.0;
            if msg.hwnd == hwnd && msg.message == CHOICE {
                return match msg.wParam.0 {
                    UPDATE => Some(Choice::Update),
                    LATER => Some(Choice::Later),
                    _ => None,
                };
            }
            if msg.message == WM_KEYDOWN {
                KEYBOARD.set(true);
                if msg.wParam.0 == VK_RETURN.0 as usize {
                    if msg.lParam.0 & (1 << 30) == 0 && msg.hwnd != hwnd {
                        let _ = SendMessageW(msg.hwnd, BM_CLICK, None, None);
                    }
                    return None;
                }
            }
            if !IsDialogMessageW(hwnd, msg).as_bool() {
                let _ = TranslateMessage(msg);
                DispatchMessageW(msg);
            }
            None
        }
    }

    pub fn owns(&self, msg: &MSG) -> bool {
        let hwnd = self.window.0;
        msg.hwnd == hwnd || unsafe { IsChild(hwnd, msg.hwnd).as_bool() }
    }

    #[cfg(test)]
    pub(crate) fn handle(&self) -> HWND {
        self.window.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_named_buttons_choose_an_update_action() -> Result<()> {
        for (id, name, choice) in [
            (LATER, "Later", Choice::Later),
            (UPDATE, "Update", Choice::Update),
        ] {
            let prompt = Prompt::new("v0.4.0")?;
            let hwnd = prompt.handle();
            unsafe {
                let mut msg = MSG::default();
                for event in [WM_KILLFOCUS, WM_CLOSE, WM_TIMER] {
                    let _ = SendMessageW(hwnd, event, None, None);
                    assert!(IsWindow(Some(hwnd)).as_bool());
                    assert!(
                        !PeekMessageW(&mut msg, Some(hwnd), CHOICE, CHOICE, PM_REMOVE).as_bool()
                    );
                }
                let button = GetDlgItem(Some(hwnd), id as _)?;
                let mut title = [0; 32];
                let n = GetWindowTextW(button, &mut title);
                assert_eq!(String::from_utf16_lossy(&title[..n as usize]), name);
                assert_ne!(GetWindowLongW(button, GWL_STYLE) as u32 & WS_TABSTOP.0, 0);
                let _ = SendMessageW(button, BM_CLICK, None, None);
                assert!(PeekMessageW(&mut msg, Some(hwnd), CHOICE, CHOICE, PM_REMOVE).as_bool());
                assert!(prompt.owns(&msg));
                assert_eq!(prompt.dispatch(&msg), Some(choice));
            }
        }
        Ok(())
    }
}
