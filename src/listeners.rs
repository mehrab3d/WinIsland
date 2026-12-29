use crate::prefs::Options;
use windows::Win32::{
    Foundation::*,
    System::{DataExchange::*, Power::*, SystemServices::GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS},
    UI::{
        Input::{KeyboardAndMouse::*, *},
        WindowsAndMessaging::*,
    },
};
#[derive(Default)]
pub struct Listeners {
    window: HWND,
    pub hotkey: bool,
    pub mic_key: bool,
    brightness: Option<HPOWERNOTIFY>,
    clipboard: bool,
    caps: bool,
    shortcut: Option<u8>,
}
fn caps(hwnd: HWND, on: bool) -> bool {
    unsafe {
        RegisterRawInputDevices(
            &[RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 6,
                dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
                hwndTarget: if on { hwnd } else { HWND::default() },
            }],
            size_of::<RAWINPUTDEVICE>() as _,
        )
        .is_ok()
    }
}
pub fn caps_changed(lp: LPARAM) -> bool {
    unsafe {
        let mut data = RAWINPUT::default();
        let mut n = size_of::<RAWINPUT>() as u32;
        let size = GetRawInputData(
            HRAWINPUT(lp.0 as _),
            RID_INPUT,
            Some((&raw mut data).cast()),
            &mut n,
            size_of::<RAWINPUTHEADER>() as _,
        );
        size != u32::MAX
            && data.header.dwType == RIM_TYPEKEYBOARD.0
            && data.data.keyboard.VKey == VK_CAPITAL.0
            && data.data.keyboard.Flags & RI_KEY_BREAK as u16 != 0
    }
}
impl Listeners {
    pub fn configure(&mut self, w: HWND, o: &Options) {
        unsafe {
            self.window = w;
            let f = o.features;
            if f.clipboard != self.clipboard {
                if f.clipboard {
                    self.clipboard = AddClipboardFormatListener(w).is_ok();
                } else {
                    let _ = RemoveClipboardFormatListener(w);
                    self.clipboard = false;
                }
            }
            let use_caps = f.indicators && o.caps;
            if use_caps != self.caps && caps(w, use_caps) {
                self.caps = use_caps;
            }
            if f.indicators && o.brightness {
                if self.brightness.is_none() {
                    self.brightness = RegisterPowerSettingNotification(
                        HANDLE(w.0),
                        &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
                        DEVICE_NOTIFY_WINDOW_HANDLE,
                    )
                    .ok();
                }
            } else if let Some(h) = self.brightness.take() {
                let _ = UnregisterPowerSettingNotification(h);
            }
            if self.shortcut != Some(o.shortcut) || !self.hotkey {
                if self.hotkey {
                    let _ = UnregisterHotKey(Some(w), 1);
                }
                self.hotkey = RegisterHotKey(
                    Some(w),
                    1,
                    MOD_ALT | MOD_CONTROL | MOD_NOREPEAT,
                    [32, 73, 78][o.shortcut as usize],
                )
                .is_ok();
                self.shortcut = Some(o.shortcut);
            }
            if f.microphone && o.mic_key {
                if !self.mic_key {
                    self.mic_key =
                        RegisterHotKey(Some(w), 2, MOD_SHIFT | MOD_CONTROL | MOD_NOREPEAT, 77)
                            .is_ok();
                }
            } else if self.mic_key {
                let _ = UnregisterHotKey(Some(w), 2);
                self.mic_key = false;
            }
        }
    }
}
impl Drop for Listeners {
    fn drop(&mut self) {
        unsafe {
            if self.caps {
                caps(self.window, false);
            }
            if self.clipboard {
                let _ = RemoveClipboardFormatListener(self.window);
            }
            if let Some(h) = self.brightness.take() {
                let _ = UnregisterPowerSettingNotification(h);
            }
            for (on, id) in [(self.hotkey, 1), (self.mic_key, 2)] {
                if on {
                    let _ = UnregisterHotKey(Some(self.window), id);
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn brightness_registration() -> windows::core::Result<()> {
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            windows::core::w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )?;
        let result = RegisterPowerSettingNotification(
            HANDLE(hwnd.0),
            &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        println!("Brightness notification registration = {}", result.is_ok());
        if let Ok(handle) = result {
            UnregisterPowerSettingNotification(handle)?;
        }
        DestroyWindow(hwnd)?;
    }
    Ok(())
}
