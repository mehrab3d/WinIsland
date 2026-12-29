use std::cell::Cell;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{
            Power::*,
            SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING},
        },
        UI::{Accessibility::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{PCWSTR, Result, w},
};

pub const TRAY: u32 = WM_APP + 1;
const TRAY_ICON_ID: u32 = 1;
pub const CHECK_SCREEN: u32 = WM_APP + 2;
pub const REVEAL: u32 = WM_APP + 3;
pub const OVERLAY_MOVED: u32 = WM_APP + 51;
pub const VISIBILITY: usize = 101;
pub const CANCEL_SHARE: usize = 113;
pub const PAIR_PHONE: usize = 116;
pub const CHECK_UPDATES: usize = 114;
pub const AUTO_UPDATES: usize = 115;
pub const QUIT: usize = 111;
pub const SETTINGS: usize = crate::settings::OPEN;

pub use crate::prefs::Options;
thread_local! {
    static HOST:Cell<HWND>=Cell::new(HWND::default());
    static CHECK_PENDING:Cell<bool>=const { Cell::new(false) };
    static OTHER:Cell<HWND>=Cell::new(HWND::default());
    static MOVE_PENDING:Cell<bool>=const { Cell::new(false) };
}

fn original() -> HWND {
    unsafe { FindWindowW(w!("WinIsland.Overlay.v1"), PCWSTR::null()).unwrap_or_default() }
}

pub fn original_bounds() -> Option<RECT> {
    let window = original();
    let mut r = RECT::default();
    unsafe {
        (!window.is_invalid()
            && IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool()
            && GetWindowRect(window, &mut r).is_ok())
        .then_some(r)
    }
}

unsafe extern "system" fn original_changed(
    _: HWINEVENTHOOK,
    event: u32,
    actor: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if actor == OTHER.get()
        && object == OBJID_WINDOW.0
        && matches!(
            event,
            EVENT_OBJECT_LOCATIONCHANGE
                | EVENT_OBJECT_SHOW
                | EVENT_OBJECT_HIDE
                | EVENT_OBJECT_DESTROY
        )
        && !MOVE_PENDING.replace(true)
        && unsafe { PostMessageW(Some(HOST.get()), OVERLAY_MOVED, WPARAM(0), LPARAM(0)) }.is_err()
    {
        MOVE_PENDING.set(false);
    }
}

unsafe extern "system" fn foreground(
    _: HWINEVENTHOOK,
    event: u32,
    actor: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    unsafe {
        if event == EVENT_OBJECT_LOCATIONCHANGE
            && (object != OBJID_WINDOW.0 || actor != GetForegroundWindow())
        {
            return;
        }
        let host = HOST.get();
        if !host.is_invalid()
            && !CHECK_PENDING.replace(true)
            && PostMessageW(Some(host), CHECK_SCREEN, WPARAM(0), LPARAM(0)).is_err()
        {
            CHECK_PENDING.set(false);
        }
    }
}

pub fn fullscreen(window: HWND) -> bool {
    unsafe {
        let app = GetForegroundWindow();
        if app.is_invalid()
            || app == window
            || app == GetDesktopWindow()
            || app == GetShellWindow()
            || IsIconic(app).as_bool()
        {
            return false;
        }
        let mut name = [0; 64];
        let n = GetClassNameW(app, &mut name) as usize;
        if [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
        ]
        .iter()
        .any(|s| s.encode_utf16().eq(name[..n].iter().copied()))
        {
            return false;
        }
        let mut rect = RECT::default();
        if GetClientRect(app, &mut rect).is_err() {
            return false;
        }
        let mut p = POINT::default();
        if !ClientToScreen(app, &mut p).as_bool() {
            return false;
        }
        p.x <= 0
            && p.y <= 0
            && p.x + rect.right >= GetSystemMetrics(SM_CXSCREEN)
            && p.y + rect.bottom >= GetSystemMetrics(SM_CYSCREEN)
    }
}

// Explorer reuses the same XAML host class for Task Switcher and other
// flyouts. Match only a narrow, non-activating hardware meter at an edge.
fn meter_bounds(r: RECT, area: RECT, scale: f32) -> bool {
    let width = (r.right - r.left) as f32 / scale;
    let height = (r.bottom - r.top) as f32 / scale;
    let center = ((r.left - area.left) - (area.right - r.right)).abs() as f32 / (2. * scale);
    let top = (r.top - area.top) as f32 / scale;
    let bottom = (area.bottom - r.bottom) as f32 / scale;
    let right = (area.right - r.right) as f32 / scale;
    (135. ..=300.).contains(&width)
        && (48. ..=82.).contains(&height)
        && ((center <= 8. && (-12. ..=80.).contains(&bottom))
            || ((center <= 8. || (-12. ..=80.).contains(&right)) && (-12. ..=80.).contains(&top)))
}

const METER_CLASS: PCWSTR = w!("XamlExplorerHostIslandWindow");
const MASK_PROPERTY: PCWSTR = w!("WinIsland.Companion.LevelMask.v1");

fn explorer_pid() -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
    }
    pid
}

fn explorer_hosts() -> impl Iterator<Item = HWND> {
    let mut after = None;
    std::iter::from_fn(move || unsafe {
        after = FindWindowExW(None, after, METER_CLASS, PCWSTR::null()).ok();
        after
    })
}

// Retain the wider range for a confirmed level change. Before a change,
// match only the two known sizes of the Windows 11 meter (resting / open).
fn known_meter_size(r: RECT, scale: f32) -> bool {
    let width = (r.right - r.left) as f32 / scale;
    let height = (r.bottom - r.top) as f32 / scale;
    (58. ..=65.).contains(&height)
        && ((165. ..=173.).contains(&width) || (230. ..=238.).contains(&width))
}

fn is_meter(h: HWND, shell_pid: u32, early: bool) -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if shell_pid == 0
            || pid != shell_pid
            || GetWindowTextLengthW(h) != 0
            || h == GetForegroundWindow()
            || GetAncestor(h, GA_ROOT) != h
        {
            return false;
        }
        let flags = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
        let expected =
            WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
        if !flags.contains(expected)
            || (early
                && (flags != expected
                    || GetWindowLongW(h, GWL_STYLE) as u32 & !WS_VISIBLE.0
                        != (WS_POPUP | WS_CLIPSIBLINGS).0))
        {
            return false;
        }
        let mut r = RECT::default();
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as _,
            ..Default::default()
        };
        let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(h) as f32 / 96.;
        scale > 0.
            && GetWindowRect(h, &mut r).is_ok()
            && (!early || known_meter_size(r, scale))
            && GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONULL), &mut monitor).as_bool()
            && meter_bounds(r, monitor.rcWork, scale)
    }
}

// Explorer reuses the meter. Clip it before the first frame, without
// intercepting keys or changing the timing of the underlying audio event.
// Mark only windows that had no region. Never remove another app's shape.
fn mask_meter(h: HWND, owner: HWND) -> bool {
    unsafe {
        let mut r = RECT::default();
        if GetWindowRgnBox(h, &mut r) != RGN_ERROR || !GetPropW(h, MASK_PROPERTY).is_invalid() {
            return false;
        }
        let empty = CreateRectRgn(0, 0, 0, 0);
        if empty.is_invalid() {
            return false;
        }
        if SetPropW(h, MASK_PROPERTY, Some(HANDLE(owner.0))).is_ok() {
            if SetWindowRgn(h, Some(empty), true) != 0 {
                return true; // Windows owns the region after success.
            }
            let _ = RemovePropW(h, MASK_PROPERTY);
        }
        let _ = DeleteObject(empty.into());
        false
    }
}

fn restore_meter(h: HWND) {
    unsafe {
        if h.is_invalid() || GetPropW(h, MASK_PROPERTY).is_invalid() {
            return;
        }
        if GetWindowRgnBox(h, &mut RECT::default()) == NULLREGION
            && SetWindowRgn(h, None, true) == 0
        {
            return;
        }
        let _ = RemovePropW(h, MASK_PROPERTY);
    }
}

thread_local! {
    static MASKED: Cell<HWND> = Cell::new(HWND::default());
    static METER_HOOK: Cell<HWINEVENTHOOK> = Cell::new(HWINEVENTHOOK::default());
}

fn prepare_meter(h: HWND) {
    let old = MASKED.get();
    if h == old
        && unsafe { GetPropW(h, MASK_PROPERTY) }.0 == HOST.get().0
        && unsafe { GetWindowRgnBox(h, &mut RECT::default()) } == NULLREGION
    {
        return;
    }
    restore_meter(MASKED.take());
    if mask_meter(h, HOST.get()) {
        MASKED.set(h);
    }
}

// The host may be created lazily or replaced when the display changes.
// Out-of-context notifications run on the installing UI thread.
unsafe extern "system" fn meter_shown(
    hook: HWINEVENTHOOK,
    _: u32,
    h: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if hook != METER_HOOK.get() || object != OBJID_WINDOW.0 || child != 0 || h.is_invalid() {
        return;
    }
    let mut class = [0; 64];
    let n = unsafe { GetClassNameW(h, &mut class) } as usize;
    if class[..n] == *unsafe { METER_CLASS.as_wide() } && is_meter(h, explorer_pid(), true) {
        prepare_meter(h);
    }
}

// Fallback for other meter sizes or a single enabled indicator, where the
// shared Windows window cannot be identified until the level event arrives.
pub fn hide_level_popup() -> bool {
    let pid = explorer_pid();
    explorer_hosts().any(|h| unsafe {
        IsWindowVisible(h).as_bool()
            && is_meter(h, pid, false)
            && ShowWindowAsync(h, SW_HIDE).as_bool()
    })
}

#[cfg(test)]
#[test]
fn proactive_mask_only_matches_known_sizes() {
    for (w, h, scale, yes) in [
        (211, 76, 1.25, true),
        (292, 77, 1.25, true),
        (234, 62, 1., true),
        (336, 122, 2., true),
        (292, 77, 1., false),
        (211, 92, 1.25, false),
        (258, 76, 1.25, false),
    ] {
        assert_eq!(
            known_meter_size(
                RECT {
                    right: w,
                    bottom: h,
                    ..Default::default()
                },
                scale
            ),
            yes
        );
    }
}

#[cfg(test)]
#[test]
fn meter_mask_restores_only_our_own_empty_region() -> Result<()> {
    unsafe {
        let h = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            234,
            62,
            None,
            None,
            None,
            None,
        )?;
        let region = || GetWindowRgnBox(h, &mut RECT::default());
        assert_eq!(region(), RGN_ERROR);
        assert!(mask_meter(h, h));
        assert_eq!(region(), NULLREGION);
        assert!(!mask_meter(h, h));
        restore_meter(h);
        assert_eq!(region(), RGN_ERROR);
        assert!(GetPropW(h, MASK_PROPERTY).is_invalid());
        assert!(mask_meter(h, h));
        assert_ne!(SetWindowRgn(h, Some(CreateRectRgn(0, 0, 30, 20)), false), 0);
        restore_meter(h);
        assert_eq!(region(), SIMPLEREGION);
        assert!(!mask_meter(h, h));
        assert_ne!(SetWindowRgn(h, Some(CreateRectRgn(0, 0, 0, 0)), false), 0);
        restore_meter(h);
        assert_eq!(region(), NULLREGION);
        DestroyWindow(h)?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn only_meter_sized_popups_at_indicator_positions_match() {
    let work = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1020,
    };
    for (left, top, width, height, expected) in [
        (854, 944, 211, 76, true),
        (814, 943, 292, 77, true),
        (814, 0, 292, 77, true),
        (1628, 12, 292, 77, true),
        (0, 0, 1920, 1020, false),
        (1438, 777, 293, 243, false),
        (814, 610, 292, 77, false),
        (1628, 943, 292, 77, false),
        (814, 978, 292, 42, false),
        (854, 944, 56, 76, false),
    ] {
        let r = RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        assert_eq!(meter_bounds(r, work, 1.25), expected);
    }
}

pub struct Shell {
    data: NOTIFYICONDATAW,
    notifications: [Option<HPOWERNOTIFY>; 2],
    events: [HWINEVENTHOOK; 2],
    observed_thread: u32,
    original_event: HWINEVENTHOOK,
    meter_enabled: bool,
}

impl Shell {
    pub fn new(window: HWND, instance: HINSTANCE) -> Result<Self> {
        let mut pixels = [0u32; 32 * 32];
        for y in 0..32_i32 {
            for x in 0..32_i32 {
                let dx = (x - 16).abs().saturating_sub(7).max(0);
                let dy = (y - 16).abs().saturating_sub(3).max(0);
                if dx * dx + dy * dy <= 49 {
                    pixels[(y * 32 + x) as usize] = if dx * dx + dy * dy > 28 {
                        0xfff1f4f6
                    } else if (x - 10).pow(2) + (y - 16).pow(2) <= 9 {
                        0xff9cead6
                    } else {
                        0xff101316
                    };
                }
            }
        }
        unsafe {
            let icon = CreateIcon(
                Some(instance),
                32,
                32,
                1,
                32,
                [0u8; 128].as_ptr(),
                pixels.as_ptr().cast(),
            )?;
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: window,
                uID: TRAY_ICON_ID,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: TRAY,
                hIcon: icon,
                ..Default::default()
            };
            for (dst, src) in data
                .szTip
                .iter_mut()
                .zip("WinIsland · LocalSend".encode_utf16())
            {
                *dst = src;
            }
            HOST.set(window);
            // The single-instance mutex is held. Recover any mask left by
            // an interrupted previous run, even if the setting is now off.
            for h in explorer_hosts() {
                restore_meter(h);
            }
            let notifications =
                [GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING].map(|guid| {
                    RegisterPowerSettingNotification(
                        HANDLE(window.0),
                        &guid,
                        DEVICE_NOTIFY_WINDOW_HANDLE,
                    )
                    .ok()
                });
            let events = [HWINEVENTHOOK::default(); 2];
            let shell = Self {
                data,
                notifications,
                events,
                observed_thread: 0,
                original_event: HWINEVENTHOOK::default(),
                meter_enabled: false,
            };
            shell.register();
            Ok(shell)
        }
    }
    pub fn watch_meter(&mut self, enabled: bool) {
        if self.meter_enabled == enabled {
            return;
        }
        self.meter_enabled = enabled;
        if !enabled {
            let hook = METER_HOOK.take();
            if !hook.0.is_null() {
                unsafe {
                    let _ = UnhookWinEvent(hook);
                }
            }
            restore_meter(MASKED.take());
            return;
        }
        let pid = explorer_pid();
        if pid != 0 {
            METER_HOOK.set(unsafe {
                SetWinEventHook(
                    EVENT_OBJECT_SHOW,
                    EVENT_OBJECT_SHOW,
                    None,
                    Some(meter_shown),
                    pid,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            });
            if let Some(h) = explorer_hosts().find(|&h| is_meter(h, pid, true)) {
                prepare_meter(h);
            }
        }
    }

    // Track the original overlay only while floating. No desktop polling.
    pub fn watch_original(&mut self, floating: bool) {
        MOVE_PENDING.set(false);
        let other = if floating {
            original()
        } else {
            HWND::default()
        };
        if OTHER.replace(other) == other {
            return;
        }
        unsafe {
            if !self.original_event.0.is_null() {
                let _ = UnhookWinEvent(self.original_event);
                self.original_event = HWINEVENTHOOK::default();
            }
            if !other.is_invalid() {
                let thread = GetWindowThreadProcessId(other, None);
                if thread != 0 {
                    self.original_event = SetWinEventHook(
                        EVENT_OBJECT_DESTROY,
                        EVENT_OBJECT_LOCATIONCHANGE,
                        None,
                        Some(original_changed),
                        0,
                        thread,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    );
                }
            }
        }
    }
    /// Observe location changes only on the foreground thread. A global
    /// location hook wakes the process for unrelated controls and animations.
    pub fn watch_fullscreen(&mut self, enabled: bool) {
        CHECK_PENDING.set(false);
        unsafe {
            let hook = |event, thread| {
                SetWinEventHook(
                    event,
                    event,
                    None,
                    Some(foreground),
                    0,
                    thread,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            let unhook = |h: &mut HWINEVENTHOOK| {
                if !h.0.is_null() {
                    let _ = UnhookWinEvent(*h);
                    *h = HWINEVENTHOOK::default();
                }
            };
            if !enabled {
                for h in &mut self.events {
                    unhook(h);
                }
                self.observed_thread = 0;
                return;
            }
            if self.events[0].0.is_null() {
                self.events[0] = hook(EVENT_SYSTEM_FOREGROUND, 0);
            }
            let app = GetForegroundWindow();
            let thread = if app.is_invalid() || app == self.data.hWnd {
                0
            } else {
                GetWindowThreadProcessId(app, None)
            };
            if thread != self.observed_thread || (thread != 0 && self.events[1].0.is_null()) {
                unhook(&mut self.events[1]);
                self.observed_thread = thread;
                if thread != 0 {
                    self.events[1] = hook(EVENT_OBJECT_LOCATIONCHANGE, thread);
                }
            }
        }
    }

    pub fn register(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &self.data);
        }
    }

    pub fn update_notice(&self, tag: &str) -> bool {
        Self::notify_update(
            self.data.hWnd,
            &format!("WinIsland {tag} is available"),
            "Click to review the update and download it from GitHub.",
        )
    }

    pub fn preview_update(window: HWND) -> bool {
        Self::notify_update(
            window,
            "WinIsland update available (test)",
            "This is a preview. Click to check for real updates.",
        )
    }

    fn notify_update(window: HWND, title: &str, body: &str) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: TRAY_ICON_ID,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO | NIIF_RESPECT_QUIET_TIME,
            ..Default::default()
        };
        for (dst, src) in data.szInfoTitle.iter_mut().zip(title.encode_utf16()) {
            *dst = src;
        }
        for (dst, src) in data.szInfo.iter_mut().zip(body.encode_utf16()) {
            *dst = src;
        }
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.watch_meter(false);
        HOST.set(HWND::default());
        unsafe {
            self.watch_original(false);
            self.watch_fullscreen(false);
            for handle in self.notifications.iter().flatten() {
                let _ = UnregisterPowerSettingNotification(*handle);
            }
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
            let _ = DestroyIcon(self.data.hIcon);
        }
    }
}

struct Menu(HMENU);
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

pub fn menu(window: HWND, opts: &Options, sharing: bool, update_label: &str) -> Result<usize> {
    unsafe {
        let menu = Menu(CreatePopupMenu()?);
        let add = |id: usize, label: PCWSTR, selected: bool| {
            AppendMenuW(
                menu.0,
                if selected { MF_CHECKED } else { MF_STRING },
                id,
                label,
            )
        };
        let divider = || AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null());
        add(
            VISIBILITY,
            if opts.hidden {
                w!("Show WinIsland")
            } else {
                w!("Hide WinIsland")
            },
            false,
        )?;
        if sharing {
            add(CANCEL_SHARE, w!("Cancel Wi-Fi transfer"), false)?;
        }
        divider()?;
        add(
            crate::settings::LOGIN,
            w!("Launch at login"),
            crate::prefs::login(),
        )?;
        add(PAIR_PHONE, w!("Pair phone…"), false)?;
        add(SETTINGS, w!("Settings…"), false)?;
        divider()?;
        let label = windows::core::HSTRING::from(update_label);
        add(CHECK_UPDATES, PCWSTR(label.as_ptr()), false)?;
        add(AUTO_UPDATES, w!("Check automatically"), opts.check_updates)?;
        divider()?;
        add(QUIT, w!("Quit WinIsland"), false)?;
        let mut p = POINT::default();
        GetCursorPos(&mut p)?;
        let _ = SetForegroundWindow(window);
        let cmd = TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            None,
            window,
            None,
        );
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        Ok(cmd.0 as usize)
    }
}
