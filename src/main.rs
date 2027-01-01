#![windows_subsystem = "windows"]

mod accent;
mod listeners;
mod player_window;
mod prefs;
mod transition;
mod view;
use listeners::Listeners;
use transfer::Item;
use view::{Action, Alert, MinuteEdit, TimerPicker, View};
use windows::Win32::System::{
    Ole::{OleInitialize, OleUninitialize},
    Power::*,
    SystemServices::{
        GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS, MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MK_XBUTTON1,
        MK_XBUTTON2,
    },
};
use winisland::Timers;
const BRIGHT: u32 = WM_APP + 46;
const CAPS: u32 = WM_APP + 47;
const LOST: u32 = WM_APP + 48;
fn ticks() -> u64 {
    unsafe { GetTickCount64() }
}

mod audio;
mod downloads;
mod draw;
mod eyes;
mod idle;
mod localsend;
#[cfg(feature = "metrics")]
mod metrics;
mod settings;
mod shell;
mod timer_sound;
mod transfer;
mod updates;

use draw::Painter;
use eyes::Eyes;
use idle::Motion;
use shell::{Options, Shell};
use std::path::PathBuf;
use std::time::Instant;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Dwm::DwmFlush,
        System::{
            LibraryLoader::GetModuleHandleW,
            SystemInformation::{GetLocalTime, GetTickCount64},
            Threading::CreateMutexW,
        },
        UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{BOOL, Error, HSTRING, PCWSTR, Result, w},
};

const CLASS: PCWSTR = w!("WinIsland.Companion.Overlay.v1");
const EDGE_CLASS: PCWSTR = w!("WinIsland.Companion.Edge.v1");
const REFRESH: u32 = WM_APP + 4;
const CANCEL_PRESS: u32 = WM_APP + 5;
const POPUP: u32 = WM_APP + 6;
const CHECK_POINTER: u32 = WM_APP + 7;
const SELECT: u32 = WM_APP + 8;
const COLLAPSE: usize = 0x574902;
const MOUSE_LEAVE: u32 = 0x02A3;
const TRAY_CREATED: u32 = WM_APP + 9;
const FOCUS_TIMER: usize = 0x574911;
const CONTENT_TIMER: usize = 0x574912;
const EDGE_TIMER: usize = 0x574913;
const POPUP_TIMER: usize = 0x574914;
const REVEAL_ALERT: u32 = WM_APP + 53;
const SUSPEND: u32 = WM_APP + 50;

// Keep mutable Rust state in the outer event loop. Win32 may synchronously
// reenter this procedure during a move, redraw or popup menu.
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let post = |id| {
            let _ = PostMessageW(Some(hwnd), id, wp, lp);
        };
        match msg {
            WM_CLOSE => PostQuitMessage(0),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_CAPTURECHANGED => post(CANCEL_PRESS),
            WM_CANCELMODE => {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                post(CANCEL_PRESS);
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_RBUTTONUP => post(POPUP),
            WM_COMMAND => post(SELECT),
            MOUSE_LEAVE => post(CHECK_POINTER),
            WM_TIMECHANGE | WM_SETTINGCHANGE | WM_DPICHANGED | WM_DISPLAYCHANGE => post(REFRESH),
            WM_KILLFOCUS => post(LOST),
            WM_INPUT => {
                if listeners::caps_changed(lp) {
                    post(CAPS);
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_POWERBROADCAST => {
                if wp.0 == PBT_POWERSETTINGCHANGE as usize && lp.0 != 0 {
                    let data = lp.0 as *const POWERBROADCAST_SETTING;
                    if (*data).PowerSetting == GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS
                        && (*data).DataLength == 4
                    {
                        let n = std::ptr::read_unaligned((&raw const (*data).Data).cast::<u32>());
                        if n <= 100 {
                            let _ = PostMessageW(Some(hwnd), BRIGHT, WPARAM(n as _), LPARAM(0));
                        }
                        return LRESULT(1);
                    }
                }
                if wp.0 == PBT_APMSUSPEND as usize {
                    post(SUSPEND);
                } else {
                    post(REFRESH);
                }
                return LRESULT(1);
            }
            WM_ENDSESSION if wp.0 != 0 => PostQuitMessage(0),
            shell::TRAY => match lp.0 as u32 {
                WM_RBUTTONUP | WM_CONTEXTMENU => post(POPUP),
                WM_LBUTTONUP => post(settings::OPEN_MESSAGE),
                _ => {}
            },
            _ if msg >= 0xc000 && msg == taskbar_id() => post(TRAY_CREATED),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

unsafe extern "system" fn edge_procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn taskbar_id() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

struct Press {
    target: Option<(usize, Action)>,
    start: (f32, f32),
    items: Vec<Item>,
}
impl Press {
    fn dragging(&self, x: f32, y: f32) -> bool {
        matches!(
            self.target,
            Some((
                _,
                Action::DragCard | Action::DragReceived | Action::DragTray | Action::File(_)
            ))
        ) && !self.items.is_empty()
            && (x - self.start.0).hypot(y - self.start.1) >= 6.
    }
}

struct App {
    window: HWND,
    edge: HWND,
    edge_revealed: bool,
    edge_exit: idle::EdgeExit,
    edge_slide: idle::EdgeSlide,
    shade: HWND,
    shell: Shell,
    painter: Painter,
    motion: Motion,
    eyes: Eyes,
    options: Options,
    settings: settings::Settings,
    updates: updates::Updater,
    pairing: localsend::pairing::Panel,
    timers: Timers,
    alert: Option<Alert>,
    pending: Option<(Alert, u64)>,
    audio: audio::Snapshot,
    worker: Option<audio::Worker>,
    listeners: Listeners,
    tray: Vec<Item>,
    send_queue: Vec<Item>,
    tray_menu: view::TrayMenu,
    share: Option<localsend::LocalSendWorker>,
    share_snap: localsend::ShareSnapshot,
    receiver: Option<localsend::receive::Receiver>,
    inbox: Option<localsend::receive::paired::Inbox>,
    receive_state: Option<localsend::receive::Status>,
    timer_picker: TimerPicker,
    folder_first: Option<usize>,
    timer_focus: bool,
    expires: Option<u64>,
    drag: transfer::DropZone,
    drop_preview_until: Option<u64>,
    pressed: Option<Press>,
    flash_until: Option<u64>,
    received_until: Option<u64>,
    shape: idle::Shape,
    keyboard: Option<usize>,
    previous: HWND,
    folder: PathBuf,
    downloads: Option<downloads::Watch>,
    target: Option<transfer::TargetGuard>,
    power: Option<bool>,
    light: Option<u8>,
    own_copy: u32,
    duration: u16,
    scroll: i32,
    initial_audio: bool,
    media_anchor: u64,
    visible: bool,
    content_interval: u32,
    popup_until: u64,
    last: Instant,

    #[cfg(feature = "metrics")]
    trace: metrics::Trace,
}

impl App {
    fn paint(&mut self) -> Result<()> {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64();
        if let Some(end) = self.flash_until {
            let remaining = end.saturating_sub(ticks());
            if remaining == 0 {
                self.painter.press = None;
                self.flash_until = None;
            } else if let Some((_, _, strength)) = &mut self.painter.press
                && !self.motion.reduced
            {
                *strength = (remaining as f32 / 90.).min(1.);
            }
        }
        let retreat = self.edge_slide.step(dt, self.motion.reduced);
        if retreat >= 1. {
            self.edge_revealed = false;
            return self.visibility(false);
        }
        let shape = self.motion.step(dt);
        self.painter.scene.step(dt, &self.motion);
        if self.eyes_active() && !self.painter.scene.exiting() && shape.alpha > 0. {
            // Sample only while the eyes are being drawn, using the actual
            // window position for all monitor scales and island alignments.
            let mut cursor = POINT::default();
            let mut bounds = RECT::default();
            if unsafe {
                GetCursorPos(&mut cursor).is_ok() && GetWindowRect(self.window, &mut bounds).is_ok()
            } {
                let scale = self.painter.scale;
                self.eyes.pointer(
                    ticks(),
                    (cursor.x, cursor.y),
                    (cursor.x - (bounds.left + bounds.right) / 2) as f32 / scale,
                    (cursor.y - (bounds.top + bounds.bottom) / 2) as f32 / scale,
                );
            }
            self.eyes.step(dt);
            self.schedule_content();
        }
        self.last = now;
        self.shape = shape;
        let pos = self.options.position;
        if self
            .painter
            .present(self.window, self.shade, shape, &self.eyes, pos, retreat)
            .is_err()
        {
            // Device changes can invalidate the drawing target.
            let mut replacement = Painter::new(unsafe { GetDpiForWindow(self.window) })?;
            replacement.scene = std::mem::take(&mut self.painter.scene);
            replacement.top_inset = self.painter.top_inset;
            replacement.sync_previews(self.window, &self.tray);
            self.painter = replacement;
            self.painter
                .present(self.window, self.shade, shape, &self.eyes, pos, retreat)?;
        }
        #[cfg(feature = "metrics")]
        self.trace.frame(now, shape, self.animating());
        self.sync_update_pill();
        Ok(())
    }

    fn sync_update_pill(&mut self) {
        if self.visible
            && let Some(pill) = &mut self.updates.pill
            && !pill.sync(
                self.window,
                &self.painter,
                &self.options,
                self.motion.reduced,
            )
        {
            self.updates.pill = None;
        }
    }

    fn refresh(&mut self) -> Result<()> {
        unsafe {
            let reduced = reduced_motion(&self.options);
            if self.motion.reduced != reduced {
                self.motion.reduced = reduced;
                if reduced {
                    self.eyes = Eyes::new(self.options.eye_style);
                }
                self.wake_motion();
            }
            self.painter.area = draw::work_area();
            let dpi = GetDpiForWindow(self.window);
            if (self.painter.scale * 96.).round() as u32 != dpi {
                let scene = std::mem::take(&mut self.painter.scene);
                self.painter = Painter::new(dpi)?;
                self.painter.scene = scene;
            }
            self.update_state();
            let mut p = SYSTEM_POWER_STATUS::default();
            if GetSystemPowerStatus(&mut p).is_ok() && p.ACLineStatus <= 1 {
                let plugged = p.ACLineStatus == 1;
                if self
                    .power
                    .replace(plugged)
                    .is_some_and(|last| last != plugged)
                {
                    self.notify(Alert::Charger(plugged));
                    self.update_state();
                }
            }
            if self.visible {
                self.paint()?;
            }
        }
        Ok(())
    }

    fn reveal_edge(&mut self) -> Result<()> {
        self.edge_slide.resume();
        if !self.options.edge_only
            || self.visible
            || !unsafe { IsWindowVisible(self.edge) }.as_bool()
        {
            return Ok(());
        }
        self.edge_revealed = true;
        self.edge_exit = Default::default();
        self.motion.reveal(self.drag != transfer::DropZone::None);
        self.last = Instant::now();
        self.visibility(true)?;
        if self.visible && self.drag == transfer::DropZone::None {
            self.check_pointer();
            if self.options.activation == 1 && self.can_expand() {
                self.expand(true)?;
            }
        }
        Ok(())
    }

    // The cursor may have to cross a gap to reach a floating pill. OLE
    // drags also don't deliver ordinary mouse-leave messages to the target.
    fn check_edge(&mut self) -> Result<()> {
        if !self.edge_revealed || !self.visible {
            return Ok(());
        }
        let mut pt = POINT::default();
        let mut rect = RECT::default();
        let mut strip = RECT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_err() {
                return Ok(());
            }
            GetWindowRect(self.window, &mut rect)?;
            GetWindowRect(self.edge, &mut strip)?;
        }
        let over = idle::inside_edge(pt, strip, rect);
        if self.drag == transfer::DropZone::None && !self.motion.gesture.active() {
            self.set_hover(over);
        }
        let inside = ((self.receiving() || self.received_until.is_some()) && self.motion.open)
            || self.motion.gesture.active()
            || (self.keyboard.is_some() && self.options.hold)
            || over;
        // Alerts have their own lifetime. Do not add the pointer's collapse
        // delay or cut off a level indicator during repeated adjustments.
        let showing_alert = (self.alert.is_some()
            || self
                .updates
                .pill
                .as_ref()
                .is_some_and(updates::Pill::visible))
            && self.drag == transfer::DropZone::None;
        let retiring = self.retiring_alert();
        match self.edge_exit.poll(
            ticks(),
            if retiring { 0 } else { self.options.delay },
            inside || showing_alert,
            self.drag != transfer::DropZone::None,
        ) {
            idle::EdgeAction::Keep => self.edge_slide.resume(),
            idle::EdgeAction::CancelDrag => {
                self.edge_slide.resume();
                self.drag = transfer::DropZone::None;
                self.check_pointer();
                self.redraw()?;
            }
            idle::EdgeAction::Hide => {
                if !self.animating() {
                    self.last = Instant::now();
                }
                self.edge_slide.hide();
                if self.motion.reduced {
                    self.paint()?;
                }
            }
        }
        Ok(())
    }

    fn visibility(&mut self, force: bool) -> Result<()> {
        self.shell
            .watch_fullscreen(self.options.hide_full && !self.options.hidden);
        let allowed =
            !(self.options.hidden || (self.options.hide_full && shell::fullscreen(self.window)));
        self.updates
            .present_pending(self.window, self.options.check_updates, allowed);
        let armed = allowed && self.options.edge_only;
        let was_armed = unsafe { IsWindowVisible(self.edge) }.as_bool();
        if armed && (force || !was_armed || !self.edge_revealed && self.visible) {
            // Keep the hit surface at the physical top, independent of the
            // work area's top inset and of the floating pill's offset.
            let scale = unsafe { GetDpiForWindow(self.window) } as f32 / 96.;
            let r = self.options.position.edge_rect(draw::work_area(), scale);
            unsafe {
                SetWindowPos(
                    self.edge,
                    Some(HWND_TOPMOST),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE
                        | SWP_SHOWWINDOW
                        | if self.visible && self.edge_revealed {
                            SWP_NOZORDER
                        } else {
                            SET_WINDOW_POS_FLAGS(0)
                        },
                )?;
            }
        } else if !armed && was_armed {
            unsafe {
                let _ = ShowWindow(self.edge, SW_HIDE);
            }
        }
        if !armed {
            self.edge_revealed = false;
        }
        let show = allowed && (!armed || self.edge_revealed);
        if !show || !armed {
            self.edge_slide = Default::default();
            if self.edge_exit.leaving_drag() {
                self.drag = transfer::DropZone::None;
            }
            self.edge_exit = Default::default();
            unsafe {
                let _ = KillTimer(Some(self.window), EDGE_TIMER);
            }
        }
        if self.visible == show {
            return if force { self.refresh() } else { Ok(()) };
        }
        self.visible = show;
        if show {
            if self.alert.is_none()
                && self.drag == transfer::DropZone::None
                && self.painter.scene.view.is_idle(self.motion.open)
            {
                self.motion.prepare_idle(self.options.display_width());
            }
            self.refresh()?;
            unsafe {
                SetWindowPos(
                    self.shade,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE,
                )?;
                SetWindowPos(
                    self.window,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE,
                )?;
                if armed {
                    SetTimer(Some(self.window), EDGE_TIMER, 60, None);
                }
            }
        } else {
            self.motion.reset();
            self.close_picker();
            self.keyboard = None;
            self.drag = transfer::DropZone::None;
            self.pressed = None;
            self.flash_until = None;
            self.painter.press = None;
            self.update_state();
            unsafe {
                if GetCapture() == self.window {
                    let _ = ReleaseCapture();
                }
                let _ = ShowWindow(self.window, SW_HIDE);
                let _ = ShowWindow(self.shade, SW_HIDE);
                if let Some(pill) = &mut self.updates.pill {
                    pill.hide();
                }
                let _ = KillTimer(Some(self.window), COLLAPSE);
            }
        }
        Ok(())
    }

    fn can_expand(&self) -> bool {
        matches!(self.alert, None | Some(Alert::Microphone(_)))
    }

    fn expand(&mut self, open: bool) -> Result<()> {
        if !self.visible || self.motion.open == open {
            return Ok(());
        }
        if open && matches!(self.alert, Some(Alert::Microphone(_))) {
            self.dismiss();
        }
        self.motion.set_open(open);
        if !open {
            self.close_picker();
        }
        if open
            && self.options.features.tray
            && self.options.wifi_transfer
            && !self.send_queue.is_empty()
        {
            self.discover_phones();
        }
        self.update_state();
        self.last = Instant::now();
        self.paint()
    }

    fn animating(&self) -> bool {
        self.motion.animating
            || self.painter.scene.animating
            || self.edge_slide.moving()
            || self.flash_until.is_some()
    }

    fn wake_motion(&mut self) {
        if !self.animating() {
            self.last = Instant::now();
        }
        self.motion.wake();
    }

    fn action_items(&self, action: Action) -> Vec<Item> {
        use Action::*;
        match action {
            DragCard | Reveal | Open => match &self.alert {
                Some(Alert::Ready(p)) => vec![Item::File(p.clone())],
                Some(Alert::Image(_, item)) => vec![item.clone()],
                Some(Alert::ShareDone(_, _, items)) => items.clone(),
                _ => vec![],
            },
            OpenLink | CopyLink | DragReceived | OpenReceived | ShowReceived | StopReceiving => {
                match &self.receive_state {
                    Some(localsend::receive::Status::Link(link)) => {
                        vec![Item::Text(link.url().into())]
                    }
                    Some(localsend::receive::Status::Done { paths, .. }) => {
                        paths.iter().cloned().map(Item::File).collect()
                    }
                    _ => vec![],
                }
            }
            DragTray => view::TrayMenu::files(&self.tray),
            StageTray => self.tray.clone(),
            File(i) | Remove(i) => self.tray.get(i).cloned().into_iter().collect(),
            _ => vec![],
        }
    }

    fn set_hover(&mut self, inside: bool) {
        if inside != self.motion.hover {
            self.motion.hover = inside;
            self.update_state();
            self.wake_motion();
        }
    }

    // Capture can keep delivering moves outside the island and swallow
    // the leave notification. Reconcile with the current hit test on release,
    // after menus, and when consuming a queued leave or cancellation.
    fn check_pointer(&mut self) {
        if !self.visible || self.motion.gesture.active() {
            return;
        }
        let mut pt = POINT::default();
        let inside = unsafe { GetCursorPos(&mut pt).is_ok() && WindowFromPoint(pt) == self.window };
        self.set_hover(inside);
        if inside {
            self.arm_leave();
        } else if !self.options.edge_only
            && self.received_until.is_none()
            && self.motion.open
            && (!self.options.hold || self.keyboard.is_none())
        {
            unsafe {
                SetTimer(
                    Some(self.window),
                    COLLAPSE,
                    self.options.delay.max(10),
                    None,
                );
            }
        }
    }

    fn arm_leave(&self) {
        // The edge timer already tracks both windows, including their gap.
        // Re-arming TrackMouseEvent on the newly exposed window at y=0 can
        // loop WM_MOUSELEAVE -> CHECK_POINTER and starve every paint.
        if self.options.edge_only {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.window), COLLAPSE);
            let mut tracking = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.window,
                ..Default::default()
            };
            let _ = TrackMouseEvent(&mut tracking);
        }
    }

    fn mouse(&mut self, msg: &MSG) -> Result<()> {
        if !self.visible {
            return Ok(());
        }
        let x = msg.lParam.0 as i16 as f32 / self.painter.scale;
        let y = (msg.lParam.0 >> 16) as i16 as f32 / self.painter.scale;
        let target = view::hit(&self.regions(), x, y, self.shape.height);
        let hit = target.map_or(Action::Expand, |(_, a)| a);
        // The window can move between events while the notch resizes.
        let screen_x = msg.pt.x as f32 / self.painter.scale;
        let screen_y = msg.pt.y as f32 / self.painter.scale;
        match msg.message {
            WM_MOUSEMOVE => {
                self.edge_slide.resume();
                let buttons = MK_LBUTTON | MK_MBUTTON | MK_RBUTTON | MK_XBUTTON1 | MK_XBUTTON2;
                if self.eyes_active()
                    && !self.painter.scene.exiting()
                    && msg.wParam.0 & buttons.0 as usize == 0
                {
                    self.eyes.stroke(ticks(), screen_x, !self.motion.hover);
                    self.schedule_content();
                }
                if !self.motion.hover && !self.motion.gesture.active() {
                    self.arm_leave();
                    self.set_hover(true);
                    if self.options.activation == 1
                        && self.can_expand()
                        && self.drag == transfer::DropZone::None
                    {
                        self.expand(true)?;
                    }
                }
                if let Some(press) = &self.pressed {
                    let feedback = target
                        .filter(|t| Some(*t) == press.target)
                        .map(|(i, a)| (i, a, 1.));
                    if self.painter.press != feedback {
                        self.painter.press = feedback;
                        self.paint()?;
                    }
                }
                if self
                    .pressed
                    .as_ref()
                    .is_some_and(|p| p.dragging(screen_x, screen_y))
                {
                    let press = self.pressed.take().unwrap();
                    self.painter.press = None;
                    self.motion.gesture = idle::Gesture::default();
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    self.paint()?;
                    transfer::drag(self.window, &press.items);
                    self.check_pointer();
                    self.redraw()?;
                } else if self.motion.gesture.update(screen_y) {
                    self.wake_motion();
                }
            }
            WM_RBUTTONUP => {
                if let Action::OpenFolder(index) = hit {
                    return self.unpin_folder(index);
                }
                return self.popup();
            }
            WM_LBUTTONDOWN => {
                let scene = &self.painter.scene;
                let layout = self.painter.layout(self.shape);
                if (hit == Action::AcceptFiles && (scene.alpha() < 0.95 || scene.exiting()))
                    || (scene.exiting() && !matches!(self.alert, Some(Alert::Microphone(_))))
                    || (scene.view.card.is_some() && layout.card_reveal() < 0.35)
                {
                    return Ok(());
                }
                if self.options.activation == 2
                    && self.keyboard.is_none()
                    && self.can_expand()
                    && !self.motion.open
                {
                    return Ok(());
                }
                unsafe {
                    let _ = KillTimer(Some(self.window), COLLAPSE);
                    SetCapture(self.window);
                }
                self.pressed = Some(Press {
                    target,
                    start: (screen_x, screen_y),
                    items: self.action_items(hit),
                });
                self.flash_until = None;
                self.painter.press = target.map(|(i, a)| (i, a, 1.));
                if target.is_some() {
                    self.motion.gesture.begin_control(screen_y);
                } else {
                    self.motion.gesture.begin(screen_y);
                }
                self.wake_motion();
                self.paint()?;
            }
            WM_LBUTTONUP => {
                let pressed = self.pressed.take();
                let Some(next) = self.motion.gesture.release(screen_y, self.motion.open) else {
                    return Ok(());
                };
                unsafe {
                    if GetCapture() == self.window {
                        let _ = ReleaseCapture();
                    }
                }
                self.wake_motion();
                self.painter.press = None;
                if let Some(Press {
                    target: Some((index, action)),
                    items,
                    ..
                }) = pressed
                {
                    if target == Some((index, action)) && self.action_items(action) == items {
                        self.painter.press = Some((index, action, 1.));
                        self.flash_until = Some(ticks() + 150);
                        self.act(action)?;
                    }
                } else if self.can_expand() {
                    self.expand(next)?;
                } else {
                    self.dismiss();
                    self.redraw()?;
                }
                self.check_pointer();
                self.redraw()?;
            }
            CANCEL_PRESS
                if self.motion.gesture.active() && unsafe { GetCapture() } != self.window =>
            {
                self.pressed = None;
                self.painter.press = None;
                self.motion.gesture = idle::Gesture::default();
                self.wake_motion();
                self.check_pointer();
            }
            _ => {}
        }
        Ok(())
    }
    fn regions(&self) -> Vec<view::Region> {
        let scene = &self.painter.scene;
        if self.retiring_alert() {
            return Vec::new();
        }
        scene.view.regions(self.painter.layout(self.shape))
    }
    fn timer_text(&self) -> String {
        let n = self.timers.focus.remaining_ms(ticks()).div_ceil(1000);
        if n == 0 {
            String::new()
        } else {
            format!("{:02}:{:02}", n / 60, n % 60)
        }
    }
    fn model(&self) -> settings::Model {
        settings::Model {
            audio: self.audio.clone(),
            hotkey: self.listeners.hotkey,
            mic_key: self.listeners.mic_key,
            timer: self.timer_text(),
            paused: self.timers.focus.is_paused(),
            folder: if self.downloads.is_none() && self.options.features.downloads {
                "Folder unavailable".into()
            } else {
                self.folder.display().to_string()
            },
            count: if self.tray.is_empty() {
                "Empty".into()
            } else {
                format!("{} held", self.tray.len())
            },
            share_status: if !self.options.wifi_transfer {
                "Enable transfers to use Receive on the island.".into()
            } else if let Some(err) = &self.share_snap.last_error {
                format!("Last error: {err}")
            } else if localsend::paired_phone(&self.options).is_none() {
                "Connect the phone app before sending files.".into()
            } else {
                "Send to your phone or receive files on this PC.".into()
            },
        }
    }
    fn sync_settings(&mut self) -> Result<()> {
        if self.settings.is_open() {
            let model = self.model();
            self.settings.sync(&self.options, &model)?;
        }
        Ok(())
    }
    fn open_pairing(&mut self) {
        if self.receiving() || self.share_snap.state.is_active() {
            unsafe {
                let _ = MessageBoxW(
                    Some(self.window),
                    w!("Finish your transfer before pairing a phone."),
                    w!("WinIsland"),
                    MB_OK,
                );
            }
            return;
        }
        self.pairing
            .show(self.window, self.options.wifi_alias.clone());
    }
    fn open_settings(&mut self) -> Result<()> {
        self.leave_keyboard();
        self.expand(false)?;
        let m = self.model();
        self.settings.show(self.window, &self.options, &m)
    }
    fn sync_meter(&mut self) {
        // Both indicators share one shell window. Only pre-mask it when
        // either change can be handled immediately, including in auto-hide.
        let ready = self.options.replace_hud
            && self.options.features.indicators
            && self.options.volume
            && self.options.brightness
            && !self.options.hidden
            && self.audio.level.is_some()
            && self.light.is_some()
            && (self.visible
                || (self.options.edge_only && unsafe { IsWindowVisible(self.edge) }.as_bool()))
            && !self.receiving()
            && self.drag == transfer::DropZone::None
            && self.pressed.is_none()
            && self.keyboard.is_none()
            && !(self.motion.hover && self.alert.as_ref().is_some_and(|old| !old.is_level()));
        self.shell.watch_meter(ready);
    }
    // The shell can show its meter just before or just after a level change.
    // Only retry for the first few frames, never poll while idle.
    fn replace_level_popup(&mut self, new_level: bool) {
        let now = ticks();
        let eligible = self.options.replace_hud
            && !self.options.hidden
            && (self.visible
                || (self.options.edge_only && unsafe { IsWindowVisible(self.edge) }.as_bool()))
            && self
                .alert
                .as_ref()
                .is_some_and(|a| a.is_level() && a.valid(&self.options));
        if eligible && (new_level || now < self.popup_until) && !shell::hide_level_popup() {
            if new_level {
                self.popup_until = now + 240;
                unsafe {
                    SetTimer(Some(self.window), POPUP_TIMER, 16, None);
                }
            }
            return;
        }
        if self.popup_until != 0 {
            self.popup_until = 0;
            unsafe {
                let _ = KillTimer(Some(self.window), POPUP_TIMER);
            }
        }
    }
    fn notify(&mut self, a: Alert) {
        if !a.valid(&self.options) || self.receiving() {
            return;
        }
        let mic = matches!(a, Alert::Microphone(_));
        // The expanded row already shows the state. Don't interrupt another alert.
        if mic && (self.motion.open || !self.can_expand() || self.pending.is_some()) {
            return;
        }
        if self.drag != transfer::DropZone::None
            || self.pressed.is_some()
            || self.keyboard.is_some()
            || (self.motion.hover
                && self
                    .alert
                    .as_ref()
                    .is_some_and(|old| !a.can_replace_hovered(old)))
        {
            if !mic && !matches!(a, Alert::Text(..) | Alert::Image(..)) {
                let deadline = ticks() + a.duration(&self.options);
                self.pending = Some((a, deadline));
            }
            return;
        }
        self.pending = None;
        self.motion.set_open(false);
        let now = ticks();
        if mic {
            self.timers.alert.set_interaction(false, false, now);
        }
        self.timers.alert.show(a.duration(&self.options), now);
        let level = a.is_level();
        self.alert = Some(a);
        if level && self.options.replace_hud {
            self.replace_level_popup(true);
        }
        if self.options.edge_only && !self.options.hidden {
            self.edge_slide.resume();
            self.edge_exit = Default::default();
            if !self.visible {
                // notify can itself run during refresh (power or timer events).
                // Reveal after that pass, through the normal fullscreen gate.
                unsafe {
                    let _ = PostMessageW(Some(self.window), REVEAL_ALERT, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
    fn retiring_alert(&self) -> bool {
        let view = &self.painter.scene.view;
        self.edge_revealed
            && self.visible
            && self.alert.is_none()
            && view.transient
            && !view.drop_target
            && !self.motion.open
            && self.drag == transfer::DropZone::None
            && !self.motion.hover
            && self.keyboard.is_none()
            && !self.motion.gesture.active()
    }
    fn dismiss(&mut self) {
        self.timers.alert.dismiss();
        self.alert = None;
    }
    fn update_state(&mut self) {
        self.eyes.color = self.options.eye_tint();
        let now = ticks();
        if !matches!(
            self.receive_state,
            Some(localsend::receive::Status::Done { .. } | localsend::receive::Status::Link(_))
        ) {
            self.received_until = None;
        }
        let holdable = !matches!(self.alert, Some(Alert::Microphone(_)));
        self.timers.alert.set_interaction(
            holdable && self.visible && (self.motion.hover || self.pressed.is_some()),
            holdable && self.keyboard.is_some(),
            now,
        );
        let update = self.timers.advance(now);
        if update.alert_expired {
            self.alert = None;
        }
        if update.focus_finished {
            if self.options.tone {
                timer_sound::play();
            }
            self.notify(Alert::Done);
        }
        if let Some((alert, until)) = self.pending.take()
            && until > now
            && alert.valid(&self.options)
        {
            if self.drag != transfer::DropZone::None
                || self.pressed.is_some()
                || self.keyboard.is_some()
                || (self.motion.hover
                    && self
                        .alert
                        .as_ref()
                        .is_some_and(|old| !alert.can_replace_hovered(old)))
            {
                self.pending = Some((alert, until));
            } else {
                self.notify(alert);
                self.timers.alert.show(until - now, now);
            }
        }
        if self.expires.is_some_and(|t| t <= now) {
            self.tray.clear();
            self.expires = None;
        }
        if self.motion.open
            || self.alert.is_some()
            || self.drag != transfer::DropZone::None
            || self.drop_preview_until.is_some_and(|until| until <= now)
        {
            self.drop_preview_until = None;
        }
        self.painter.sync_previews(self.window, &self.tray);
        let timer = self.timer_text();
        let mut current = self.audio.clone();
        if let Some(track) = current.track.as_mut()
            && track.playing
            && track.length > 0
        {
            track.position = (track.position
                + (now.saturating_sub(self.media_anchor) / 1000) as i64)
                .clamp(0, track.length);
        }
        let playing = current
            .track
            .as_ref()
            .is_some_and(|t| t.playing && t.position < t.length);
        let mut v = View::build(view::Content {
            audio: &current,
            timer: &timer,
            paused: self.timers.focus.is_paused(),
            tray: &self.tray,
            send_queue: &self.send_queue,
            share: Some(&self.share_snap),
            alert: self.alert.as_ref(),
            drag: if self.drop_preview_until.is_some() {
                transfer::DropZone::Tray
            } else {
                self.drag
            },
            open: self.motion.open,
            focus: self.keyboard,
            options: &self.options,
        });
        if self.motion.open {
            v.quick_actions(
                self.timer_picker,
                !timer.is_empty(),
                &self.options,
                self.receive_state.as_ref(),
            );
        } else {
            self.close_picker();
        }
        if !self.motion.open || !v.quick_folders {
            self.folder_first = None;
        } else if !v.transient
            && let Some(first) = &mut self.folder_first
        {
            let strip = view::FolderStrip::new(&self.options, *first);
            *first = strip.first;
            v.folders = Some(strip);
        }
        let area = self.painter.area;
        self.shell.watch_original(v.floating && self.visible);
        self.painter.top_inset = if v.floating {
            self.options
                .position
                .floating_inset(area, self.painter.scale, shell::original_bounds())
        } else {
            0
        };
        v.fit_tray(&mut self.tray_menu);
        if let Some(index) = &mut self.keyboard {
            let layout = self.painter.layout(idle::Shape {
                open: self.motion.open,
                ..self.shape
            });
            *index = v.focus_index(&self.painter.scene.view, layout, *index);
            v.focus = Some(*index);
        }
        // Slide the last alert out intact, without flashing the idle face
        // or music underneath it. Re-entering the edge restores live content.
        if self.retiring_alert() {
            if !self.animating() {
                self.last = Instant::now();
            }
            self.edge_slide.hide();
            v = self.painter.scene.view.clone();
        }
        let clock_tick = (self.visible && v.shows_status(self.motion.open)).then(|| {
            let mut power = SYSTEM_POWER_STATUS::default();
            let power = unsafe { GetSystemPowerStatus(&mut power) }
                .ok()
                .map(|_| power);
            let (status, delay) =
                idle::Status::read(unsafe { GetLocalTime() }, power, &self.options);
            v.status = status;
            now + delay
        });
        let size = v.size(self.motion.open, &self.options);
        if self.motion.open && v.has_tray() != self.painter.scene.view.has_tray() {
            self.motion.resize_tray();
        }
        let target = if self.motion.open {
            &mut self.motion.expanded
        } else {
            &mut self.motion.compact
        };
        if *target != size {
            *target = size;
            self.wake_motion();
        }
        let at_rest = !self.animating();
        self.painter.scene.update(v, &self.motion, self.visible);
        self.schedule_content();
        if at_rest && self.animating() {
            self.last = Instant::now();
        }
        let media_tick = (playing && self.motion.open && self.visible).then(|| now + 1000);
        let deadline = self
            .timers
            .focus
            .deadline_ms()
            .map(|t| {
                if (self.visible && self.alert.is_none())
                    || (self.settings.is_open() && self.settings.page == 10)
                {
                    now + 1 + t.saturating_sub(now + 1) % 1000
                } else {
                    t
                }
            })
            .into_iter()
            .chain(self.timers.alert.deadline_ms())
            .chain(self.pending.as_ref().map(|(_, t)| *t))
            .chain(self.expires)
            .chain(self.drop_preview_until)
            .chain(self.received_until)
            .chain(clock_tick)
            .chain(media_tick)
            .min();
        unsafe {
            let _ = KillTimer(Some(self.window), FOCUS_TIMER);
            if let Some(at) = deadline {
                SetTimer(
                    Some(self.window),
                    FOCUS_TIMER,
                    at.saturating_sub(now).clamp(10, u32::MAX as u64) as u32,
                    None,
                );
            }
        }
    }
    fn redraw(&mut self) -> Result<()> {
        self.update_state();
        self.sync_settings()?;
        if self.visible {
            self.paint()?;
        }
        Ok(())
    }
    fn eyes_active(&self) -> bool {
        self.visible
            && !self.motion.reduced
            && !self.motion.gesture.active()
            && self.painter.scene.view.shows_eyes(self.motion.open)
    }
    // Share a timer with the equalizer. The transition loop takes over
    // while the shell is moving, and hidden windows have no animation timer.
    fn schedule_content(&mut self) {
        let eyes_active = self.eyes_active();
        if !eyes_active {
            self.eyes.interrupt();
        }
        let interval = if eyes_active {
            self.eyes.interval_ms(ticks())
        } else if self.visible && self.painter.scene.equalizer_active(&self.motion) {
            32
        } else {
            0
        };
        if interval == self.content_interval {
            return;
        }
        unsafe {
            if interval == 0 {
                let _ = KillTimer(Some(self.window), CONTENT_TIMER);
            } else if SetTimer(Some(self.window), CONTENT_TIMER, interval, None) == 0 {
                return;
            }
        }
        self.content_interval = interval;
    }
    fn configure(&mut self) {
        if !self.options.features.focus || !self.options.countdown {
            self.timers.focus.cancel();
            self.close_picker();
        }
        self.eyes.style = self.options.eye_style;
        let o = &self.options;
        let f = o.features;
        self.motion.preset = o.preset;
        self.motion.corner = o.radius as f64;
        self.motion.custom = o.custom.then_some((o.stiffness as f64, o.damping as f64));
        self.listeners.configure(self.window, o);
        if !(f.indicators && o.brightness) {
            self.light = None;
        }
        if audio::Worker::configure(&mut self.worker, o, self.window) {
            self.audio = audio::Snapshot::default();
            self.initial_audio = true;
        }
        self.folder = if o.folder.as_os_str().is_empty() {
            transfer::downloads().unwrap_or_default()
        } else {
            o.folder.clone()
        };
        if !f.downloads
            || self
                .downloads
                .as_ref()
                .is_some_and(|w| w.folder != self.folder)
        {
            self.downloads = None;
        }
        if f.downloads && self.downloads.is_none() && !self.folder.as_os_str().is_empty() {
            self.downloads = downloads::Watch::new(self.window, self.folder.clone()).ok();
        }
        let rules = transfer::Rules::from(o);
        if !f.tray || self.target.as_ref().is_some_and(|t| t.rules != rules) {
            self.target = None;
            self.drag = transfer::DropZone::None;
            self.edge_exit = Default::default();
        }
        if f.tray && self.target.is_none() {
            self.target = transfer::TargetGuard::new(self.window, self.edge, rules).ok();
        }
        if !f.tray {
            self.tray.clear();
        }
        let inbox_changed =
            localsend::receive::paired::Inbox::configure(&mut self.inbox, self.window, o);
        if o.hidden || !(f.tray && o.wifi_transfer) || (inbox_changed && self.receiver.is_none()) {
            self.receiver = None;
            self.receive_state = None;
        }
        if !(f.tray && o.wifi_transfer) {
            self.send_queue.clear();
            self.share = None;
            self.share_snap = localsend::ShareSnapshot::default();
        } else if o.wifi_passive && localsend::paired_phone(o).is_some() {
            if self
                .share
                .as_ref()
                .is_none_or(|w| !w.is_discovering() && !self.share_snap.state.is_active())
            {
                let alias = o.wifi_alias.clone();
                let fav = o
                    .wifi_favorite_enabled
                    .then(|| o.favorite_peer.clone())
                    .flatten();
                let worker = self
                    .share
                    .get_or_insert_with(|| localsend::LocalSendWorker::new(self.window));
                worker.start_discovery(alias, fav, true);
            }
        } else if let Some(worker) = &mut self.share
            && !worker.receiving()
            && !self.share_snap.state.is_active()
            && self.send_queue.is_empty()
        {
            worker.stop_discovery();
        }
        self.tray.truncate(o.limit);
        self.expires =
            (!self.tray.is_empty() && o.expiry > 0).then(|| ticks() + o.expiry as u64 * 1000);
        if self.alert.as_ref().is_some_and(|a| {
            !a.valid(o) || matches!(a,Alert::Ready(p)if p.parent()!=Some(self.folder.as_path()))
        }) {
            self.dismiss();
        }
        self.wake_motion();
    }
    fn audio_command(&self, c: audio::Command) {
        if let Some(w) = &self.worker {
            w.send(c)
        }
    }
    fn audio_changed(&mut self) -> Result<()> {
        let Some(value) = self.worker.as_ref().and_then(audio::Worker::read) else {
            return Ok(());
        };
        if !self.initial_audio {
            if let Some(level) = value.level
                && self.audio.level.is_some_and(|old| old != level)
            {
                self.notify(Alert::Volume(level.0, level.1));
            }
            if self.audio.headphones != value.headphones {
                self.notify(Alert::Headphones(
                    value.headphones.len() > self.audio.headphones.len(),
                ));
            }
            if let Some(muted) = value.mute_change_from(&self.audio) {
                self.notify(Alert::Microphone(muted));
            } else if matches!(self.alert, Some(Alert::Microphone(muted)) if value.mute != Some(muted))
            {
                self.dismiss();
            }
        }
        if value.track != self.audio.track {
            self.media_anchor = ticks();
        }
        self.initial_audio = false;
        self.audio = value;
        self.redraw()
    }
    fn receiving(&self) -> bool {
        self.receive_state
            .as_ref()
            .is_some_and(localsend::receive::Status::active)
    }
    fn receive_changed(&mut self) -> Result<()> {
        use localsend::receive::Status;
        let manual = self.receiver.as_ref().map(|rx| rx.read());
        let busy = matches!(manual, Some(Status::Offer { .. } | Status::Saving { .. }));
        let phone = self
            .inbox
            .as_ref()
            .filter(|_| !busy)
            .and_then(|i| i.take_status());
        let direct = phone.is_some();
        let Some(state) = phone.or(manual) else {
            return Ok(());
        };
        if (direct || !state.active()) && self.receiver.is_some() {
            self.receiver = None;
            if self.options.wifi_passive || !self.send_queue.is_empty() {
                self.discover_phones();
            }
        }
        let offer = matches!(state, Status::Offer { .. })
            || (direct
                && matches!(
                    state,
                    Status::Saving { .. } | Status::Done { .. } | Status::Link(_)
                )
                && !matches!(self.receive_state, Some(Status::Saving { .. }))
                && self.receive_state.as_ref() != Some(&state));
        self.received_until =
            matches!(state, Status::Done { .. } | Status::Link(_)).then(|| ticks() + 6000);
        self.receive_state = (!matches!(state, Status::Stopped)).then_some(state);
        if offer && self.drag == transfer::DropZone::None && !self.options.hidden {
            self.close_picker();
            self.dismiss();
            if !self.visible && self.options.edge_only {
                self.reveal_edge()?;
            }
            self.expand(true)?;
        }
        if !self.receiving() {
            self.check_pointer();
        }
        self.redraw()
    }
    fn discover_phones(&mut self) {
        if !(self.options.features.tray && self.options.wifi_transfer)
            || localsend::paired_phone(&self.options).is_none()
        {
            return;
        }
        let alias = self.options.wifi_alias.clone();
        let fav = self
            .options
            .wifi_favorite_enabled
            .then(|| self.options.favorite_peer.clone())
            .flatten();
        let passive = self.options.wifi_passive;
        let worker = self
            .share
            .get_or_insert_with(|| localsend::LocalSendWorker::new(self.window));
        worker.start_discovery(alias, fav, passive);
        // The drop can paint before the worker's first window message.
        self.share_snap = worker.read();
    }
    fn share_changed(&mut self) -> Result<()> {
        let (snap, fav, alert) = {
            let Some(worker) = &self.share else {
                return Ok(());
            };
            let snap = worker.read();
            let fav = worker.take_favorite();
            let alert = match &snap.state {
                localsend::ShareState::Done { alias, count } => {
                    worker.clear_terminal_state();
                    let items = if self.send_queue.len() == *count
                        && self.send_queue.iter().all(|i| i.file_path().is_some())
                    {
                        std::mem::take(&mut self.send_queue)
                    } else {
                        vec![]
                    };
                    Some(Alert::ShareDone(alias.clone(), *count, items))
                }
                localsend::ShareState::Error(msg) => {
                    worker.clear_terminal_state();
                    Some(Alert::ShareError(msg.clone()))
                }
                _ => None,
            };
            (worker.read(), fav, alert)
        };
        if let Some(fav) = fav
            && localsend::paired_phone(&self.options)
                .is_some_and(|p| p.fingerprint.eq_ignore_ascii_case(&fav.fingerprint))
            && self.options.favorite_peer.as_ref() != Some(&fav)
        {
            self.options.favorite_peer = Some(fav);
            let _ = self.options.save();
        }
        if let Some(a) = alert {
            if matches!(a, Alert::ShareDone(..)) {
                self.send_queue.clear();
            }
            self.notify(a);
        }
        self.share_snap = snap;
        self.redraw()
    }
    fn toggle_mic(&self) {
        if self.audio.mute.is_some()
            && let Some(i) = self.audio.selected
        {
            self.audio_command(audio::Command::Mute(self.audio.inputs[i].0.clone()));
        }
    }
    fn close_picker(&mut self) {
        self.timer_picker = TimerPicker::Closed;
        if std::mem::take(&mut self.timer_focus) {
            self.leave_keyboard();
        }
    }
    fn focus_minutes(&mut self) -> Result<()> {
        if self.keyboard.is_none() {
            self.previous = unsafe { GetForegroundWindow() };
            unsafe {
                let _ = SetForegroundWindow(self.window);
                let _ = SetFocus(Some(self.window));
                if GetFocus() != self.window {
                    return Ok(());
                }
            }
            self.timer_focus = true;
        }
        self.keyboard = self
            .regions()
            .iter()
            .position(|r| r.action == Action::EditMinutes);
        self.redraw()
    }
    fn start(&mut self, minutes: u16) {
        if self.options.features.focus
            && self.options.countdown
            && self.timers.focus.start(minutes, ticks())
        {
            self.duration = minutes;
            self.dismiss();
        }
    }
    fn scroll(&mut self, delta: i32, pointer: POINT, horizontal: bool) -> Result<()> {
        let v = &self.painter.scene.view;
        let mut bounds = RECT::default();
        let y = if unsafe { GetWindowRect(self.window, &mut bounds) }.is_ok() {
            (pointer.y - bounds.top) as f32 / self.painter.scale
        } else {
            -1.
        };
        let layout = self.painter.layout(self.shape);
        let folders = v.folders.is_some() && y >= layout.shell.height;
        if !folders && v.has_tray() && y >= v.tray_y() + layout.dy && y < layout.shell.height {
            if self.pressed.is_none()
                && self
                    .tray_menu
                    .scroll(if horizontal { delta } else { -delta }, v)
            {
                self.redraw()?;
            }
            return Ok(());
        }
        if horizontal && !folders {
            return Ok(());
        }
        self.scroll += if horizontal { -delta } else { delta };
        let steps = self.scroll / 120;
        self.scroll %= 120;
        if steps == 0 {
            return Ok(());
        }
        if folders {
            return self.act(Action::ScrollFolders(-steps));
        }
        if matches!(self.timer_picker, TimerPicker::Custom { .. }) {
            self.timer_picker.edit(MinuteEdit::Step(steps));
            return self.redraw();
        }
        if unsafe { GetKeyState(VK_MENU.0 as _) } < 0 && self.options.dial {
            let list = [5, 15, 25, 45];
            let current = if self.timer_text().is_empty() {
                if steps > 0 { -1 } else { 4 }
            } else {
                list.iter().position(|m| *m == self.duration).unwrap_or(2) as i32
            };
            self.start(list[(current + steps).clamp(0, 3) as usize]);
            self.redraw()?;
        } else if self.audio.track.is_some() && self.options.wheel > 0 {
            self.audio_command(audio::Command::Volume(steps * self.options.wheel as i32));
        }
        Ok(())
    }
    fn pause(&mut self) {
        if self.timers.focus.is_paused() {
            self.timers.focus.resume(ticks());
        } else if self.timers.focus.deadline_ms().is_some() {
            self.timers.focus.pause(ticks());
        } else {
            self.start(self.options.minutes);
        }
    }
    fn save_folders(&mut self) {
        self.settings
            .set_storage_status(self.options.save().is_ok());
        if self.keyboard.is_some() {
            self.keyboard = self
                .regions()
                .iter()
                .position(|r| r.action == Action::Folders);
        }
    }
    fn unpin_folder(&mut self, index: usize) -> Result<()> {
        let Some(path) = self.options.pinned_folders.get(index) else {
            return Ok(());
        };
        let prompt = format!(
            "Unpin this shortcut from Quick Folders?\n\n{}\n\nThe folder and its files will stay where they are.",
            path.display()
        );
        if unsafe {
            MessageBoxW(
                Some(self.window),
                &HSTRING::from(prompt),
                w!("Quick Folders"),
                MB_YESNO | MB_DEFBUTTON2,
            )
        } == IDYES
        {
            self.options.pinned_folders.remove(index);
            self.save_folders();
        }
        self.check_pointer();
        self.redraw()
    }
    fn act(&mut self, action: Action) -> Result<()> {
        use Action::*;
        match action {
            Settings => return self.open_settings(),
            Expand => return self.expand(true),
            Folders => {
                if self.folder_first.take().is_none() && self.options.features.quick_folders {
                    self.close_picker();
                    self.folder_first = Some(0);
                }
                if self.keyboard.is_some() {
                    self.keyboard = self.regions().iter().position(|r| r.action == Folders);
                }
            }
            ScrollFolders(change) => {
                if let Some(strip) = &self.painter.scene.view.folders
                    && self.pressed.is_none()
                {
                    self.folder_first = Some(
                        strip
                            .first
                            .saturating_add_signed(change as isize)
                            .min(strip.max_first),
                    );
                }
            }
            AddFolder => {
                if let Ok(path) = transfer::choose_folder(self.window)
                    && let Some(index) = self.options.pin_folder(path)
                {
                    self.folder_first = Some(index);
                    self.save_folders();
                }
                self.check_pointer();
            }
            OpenFolder(index) => {
                if let Some(path) = self.options.pinned_folders.get(index) {
                    if transfer::open_folder(path) {
                        self.leave_keyboard();
                        return self.expand(false);
                    }
                    let message = format!(
                        "This folder is unavailable.\n\n{}\n\nCheck the drive or right-click the shortcut to unpin it.",
                        path.display()
                    );
                    unsafe {
                        MessageBoxW(
                            Some(self.window),
                            &HSTRING::from(message),
                            w!("Quick Folders"),
                            MB_OK | MB_ICONWARNING,
                        );
                    }
                    self.check_pointer();
                }
            }
            Timer => {
                self.folder_first = None;
                if self.timer_picker == TimerPicker::Closed {
                    self.timer_picker = TimerPicker::Presets;
                } else {
                    self.close_picker();
                }
            }
            CustomTimer | EditMinutes => {
                let minutes = match self.timer_picker {
                    TimerPicker::Presets => self.options.minutes,
                    TimerPicker::Custom { minutes, .. } => minutes,
                    TimerPicker::Closed => return Ok(()),
                };
                self.timer_picker = TimerPicker::Custom {
                    minutes,
                    replace: true,
                };
                self.update_state();
                return self.focus_minutes();
            }
            AdjustMinutes(delta) => self.timer_picker.edit(MinuteEdit::Step(delta.into())),
            BackToPresets => {
                self.close_picker();
                self.timer_picker = TimerPicker::Presets;
                if self.keyboard.is_some() {
                    self.keyboard = Some(1);
                }
            }
            ConfirmTimer => {
                if let TimerPicker::Custom { minutes, .. } = self.timer_picker
                    && minutes > 0
                {
                    self.close_picker();
                    self.start(minutes);
                }
            }
            StartTimer(minutes) => {
                if self.timer_picker == TimerPicker::Presets {
                    self.close_picker();
                    self.start(minutes);
                }
            }
            Receive => {
                self.folder_first = None;
                self.close_picker();
                if !self.receiving() {
                    use localsend::receive::Status;
                    self.dismiss();
                    self.pending = None;
                    self.receive_state = Some(
                        if !self.options.features.tray || !self.options.wifi_transfer {
                            Status::Error("Wi-Fi transfer is off")
                        } else if let Ok(path) = transfer::receive_folder(&self.options) {
                            let worker = self.share.get_or_insert_with(|| {
                                localsend::LocalSendWorker::new(self.window)
                            });
                            let rx = worker.receive(self.options.wifi_alias.clone(), path);
                            let status = rx.read();
                            self.receiver = Some(rx);
                            status
                        } else {
                            Status::Error("Save folder unavailable")
                        },
                    );
                }
            }
            AcceptFiles | DeclineFiles => {
                if let Some(rx) = &self.receiver {
                    rx.decide(action == AcceptFiles);
                    return self.receive_changed();
                }
            }
            OpenReceived => {
                if let Some(localsend::receive::Status::Done { paths, .. }) = &self.receive_state
                    && let [file] = paths.as_ref()
                {
                    transfer::open(file);
                }
            }
            OpenLink | CopyLink => {
                if let Some(localsend::receive::Status::Link(link)) = &self.receive_state {
                    if action == OpenLink {
                        transfer::open_link(link);
                    } else if let Some(seq) = transfer::copy_link(link) {
                        self.own_copy = seq;
                    }
                }
            }
            StopReceiving | ShowReceived => {
                if self.receiver.is_none()
                    && action == StopReceiving
                    && self.receiving()
                    && let Some(inbox) = &self.inbox
                {
                    inbox.cancel();
                }
                if action == ShowReceived
                    && let Some(localsend::receive::Status::Done { paths, .. }) =
                        &self.receive_state
                    && let Some(last) = paths.last()
                {
                    transfer::reveal(last);
                }
                self.receiver = None;
                self.receive_state = None;
                if self.options.wifi_passive || !self.send_queue.is_empty() {
                    self.discover_phones();
                }
                self.receive_changed()?;
                self.check_pointer();
            }
            Dismiss => {
                self.leave_keyboard();
                self.dismiss();
            }
            Pause => self.pause(),
            Cancel => self.timers.focus.cancel(),
            Mute => self.toggle_mic(),
            OpenPlayer => {
                if let Some(track) = &self.audio.track
                    && player_window::activate(track)
                {
                    self.keyboard = None;
                    self.motion.set_open(false);
                }
            }
            Toggle => self.audio_command(audio::Command::Toggle),
            Previous => self.audio_command(audio::Command::Previous),
            Next => self.audio_command(audio::Command::Next),
            Back | Forward => {
                if let Some(t) = &self.audio.track
                    && t.seek
                {
                    self.audio_command(audio::Command::Seek(
                        (t.position
                            + if t.playing {
                                (ticks().saturating_sub(self.media_anchor) / 1000) as i64
                            } else {
                                0
                            }
                            + if action == Forward { 10 } else { -10 })
                        .clamp(0, t.length),
                    ));
                }
            }
            Sound => transfer::sound(),
            Remove(i) => {
                self.tray_menu.remove(&mut self.tray, i);
                if self.tray.is_empty() {
                    self.expires = None;
                }
            }
            DragTray => {}
            StageTray => {
                if self.options.wifi_transfer
                    && !self.share_snap.state.is_active()
                    && !self.receiving()
                {
                    if localsend::paired_phone(&self.options).is_none() {
                        self.notify(Alert::PhoneNeeded);
                    } else {
                        for item in &self.tray {
                            if self.send_queue.len() < self.options.limit
                                && !self.send_queue.contains(item)
                                && self.send_queue.iter().map(Item::size).sum::<usize>()
                                    + item.size()
                                    <= 48 * 1024 * 1024
                            {
                                self.send_queue.push(item.clone());
                            }
                        }
                        self.discover_phones();
                    }
                }
            }
            File(i) => {
                if let Some(p) = self.tray.get(i).and_then(Item::file_path) {
                    transfer::reveal(p);
                }
            }
            Reveal => {
                if let Some(Alert::Ready(p)) = &self.alert {
                    transfer::reveal(p);
                }
            }
            Open => {
                if self.options.open_file
                    && let Some(Alert::Ready(p)) = &self.alert
                {
                    transfer::open(p);
                }
            }
            Review => {
                if let Some(Alert::Text(seq, title, result)) = &self.alert {
                    let preview = format!(
                        "{}\n\nReplace the copied text with this result?",
                        if result.chars().count() > 1000 {
                            format!("{}…", result.chars().take(1000).collect::<String>())
                        } else {
                            result.clone()
                        }
                    );
                    if unsafe {
                        MessageBoxW(
                            Some(self.window),
                            &HSTRING::from(preview),
                            &HSTRING::from(*title),
                            MB_YESNO | MB_DEFBUTTON2,
                        )
                    } == IDYES
                        && let Some(s) = transfer::replace(*seq, result)
                    {
                        self.own_copy = s;
                        self.dismiss();
                        self.notify(Alert::Copied);
                    }
                }
            }
            DragCard | DragReceived => {}
            PhoneSettings => {
                self.dismiss();
                self.open_settings()?;
                return self.command(settings::PHONE_PAGE);
            }
            SendToFavorite => {
                let peer = self.share_snap.favorite_target(&self.options);
                if !peer.as_ref().is_some_and(|p| p.paired_with(&self.options)) {
                    self.notify(Alert::PhoneNeeded);
                    return self.redraw();
                }
                if self.options.features.tray
                    && self.options.wifi_transfer
                    && !self.send_queue.is_empty()
                    && let Some(peer) = peer
                {
                    let items = self.send_queue.clone();
                    let alias = self.options.wifi_alias.clone();
                    let worker = self
                        .share
                        .get_or_insert_with(|| localsend::LocalSendWorker::new(self.window));
                    worker.send_items(peer, items, alias);
                }
            }
            RefreshPeers => {
                if let Some(worker) = &mut self.share
                    && !worker.receiving()
                {
                    worker.stop_discovery();
                }
                self.discover_phones();
            }
            CancelSend => {
                if let Some(worker) = &mut self.share {
                    worker.cancel_send();
                    worker.clear_terminal_state();
                    self.share_snap = worker.read();
                }
            }
            ClearSend => {
                self.send_queue.clear();
                if let Some(worker) = &mut self.share {
                    worker.cancel_send();
                    if !self.options.wifi_passive && !worker.receiving() {
                        worker.stop_discovery();
                    }
                    worker.clear_terminal_state();
                    self.share_snap = worker.read();
                }
                if !self.receiving()
                    && self.tray.is_empty()
                    && self.audio.track.is_none()
                    && self.timer_text().is_empty()
                {
                    self.motion.set_open(false);
                }
            }
        }
        self.redraw()
    }
    fn command(&mut self, id: usize) -> Result<()> {
        let previous_checks = self.options.check_updates;
        match id {
            settings::OPEN => return self.open_settings(),
            shell::PAIR_PHONE => {
                self.open_pairing();
                return Ok(());
            }
            shell::CHECK_UPDATES => {
                self.updates.request(self.window);
                return Ok(());
            }
            shell::AUTO_UPDATES => self.options.check_updates = !self.options.check_updates,
            shell::QUIT => {
                unsafe { PostQuitMessage(0) }
                return Ok(());
            }
            shell::VISIBILITY => self.options.hidden = !self.options.hidden,
            shell::CANCEL_SHARE => {
                if let Some(worker) = &mut self.share {
                    worker.cancel_send();
                    self.share_snap = worker.read();
                }
                return self.redraw();
            }
            settings::LOGIN => {
                let success = prefs::set_login(!prefs::login());
                self.settings.set_storage_status(success);
                return self.sync_settings();
            }
            _ => {
                let model = self.model();
                let Some((id, index)) = self.settings.action(id, &mut self.options, &model)? else {
                    return self.redraw();
                };
                match id {
                    settings::PHONE => {
                        self.open_pairing();
                        return Ok(());
                    }
                    settings::FORGET_PHONE => {
                        if self.share_snap.state.is_active() {
                            return Ok(());
                        }
                        if unsafe {
                            MessageBoxW(
                                Some(self.settings.hwnd),
                                w!(
                                    "Disconnect this phone? To remove the PC on Android, tap Forget PC there too."
                                ),
                                w!("WinIsland"),
                                MB_YESNO | MB_DEFBUTTON2,
                            )
                        } != IDYES
                        {
                            return Ok(());
                        }
                        self.options.favorite_peer = None;
                        self.send_queue.clear();
                    }
                    settings::START => return self.act(Action::Pause),
                    settings::CANCEL => return self.act(Action::Cancel),
                    settings::MUTE => return self.act(Action::Mute),
                    settings::TRANSPORT => return self.act(Action::Toggle),
                    settings::SOUND => return self.act(Action::Sound),
                    settings::CLEAR => {
                        self.tray.clear();
                        self.expires = None;
                        return self.redraw();
                    }
                    settings::DEVICE => {
                        if let Some((id, _)) = self.audio.inputs.get(index) {
                            self.options.device = id.clone();
                        }
                    }
                    settings::FOLDER | settings::RECEIVE_FOLDER => {
                        if let Ok(p) = transfer::choose_folder(self.settings.hwnd) {
                            if id == settings::RECEIVE_FOLDER {
                                self.options.receive_folder = p;
                            } else {
                                self.options.folder = p;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if self.options.check_updates != previous_checks {
            if !self.options.check_updates {
                self.updates.pill = None;
            }
            updates::Updater::schedule(self.window, self.options.check_updates);
        }
        self.settings
            .set_storage_status(self.options.save().is_ok());
        if settings::is_color(id) {
            return self.redraw();
        }
        self.configure();
        self.visibility(true)?;
        self.sync_settings()
    }
    fn leave_keyboard(&mut self) {
        if self.keyboard.take().is_some() {
            unsafe {
                if GetForegroundWindow() == self.window && IsWindow(Some(self.previous)).as_bool() {
                    let _ = SetForegroundWindow(self.previous);
                }
            }
        }
    }
    fn key(&mut self, key: VIRTUAL_KEY) -> Result<()> {
        let Some(index) = self.keyboard else {
            return Ok(());
        };
        let areas = self.regions();
        let count = areas.len().max(1);
        if areas
            .get(index)
            .is_some_and(|r| r.action == Action::EditMinutes)
        {
            let edit = match key {
                VK_RETURN => return self.act(Action::ConfirmTimer),
                VK_BACK | VK_DELETE => Some(MinuteEdit::Erase),
                VK_UP => Some(MinuteEdit::Step(1)),
                VK_DOWN => Some(MinuteEdit::Step(-1)),
                VIRTUAL_KEY(n @ 0x30..=0x39) => Some(MinuteEdit::Digit(n - 0x30)),
                VIRTUAL_KEY(n @ 0x60..=0x69) => Some(MinuteEdit::Digit(n - 0x60)),
                _ => None,
            };
            if let Some(edit) = edit {
                self.timer_picker.edit(edit);
                return self.redraw();
            }
        }
        match key {
            VK_ESCAPE if self.folder_first.is_some() => return self.act(Action::Folders),
            VK_DELETE if self.pressed.is_none() && !self.painter.scene.exiting() => {
                if let Some(Action::OpenFolder(i)) = areas.get(index).map(|r| r.action) {
                    return self.unpin_folder(i);
                }
            }
            VK_ESCAPE if matches!(self.timer_picker, TimerPicker::Custom { .. }) => {
                return self.act(Action::BackToPresets);
            }
            VK_ESCAPE if self.timer_picker != TimerPicker::Closed => {
                return self.act(Action::Timer);
            }
            VK_ESCAPE if self.receiving() => return self.act(Action::StopReceiving),
            VK_ESCAPE => {
                self.leave_keyboard();
                self.dismiss();
                self.expand(false)?;
            }
            VK_SPACE | VK_RETURN if self.pressed.is_none() && !self.painter.scene.exiting() => {
                if let Some(r) = areas.get(index) {
                    return self.act(r.action);
                }
            }
            VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN | VK_TAB if self.pressed.is_none() => {
                let back = matches!(key, VK_LEFT | VK_UP)
                    || (key == VK_TAB && unsafe { GetKeyState(VK_SHIFT.0 as _) } < 0);
                let v = &self.painter.scene.view;
                if v.has_tray() {
                    let first = areas
                        .iter()
                        .position(|r| matches!(r.action, Action::File(_)));
                    let last = areas.iter().rposition(|r| r.action.is_tray());
                    if !back && Some(index) == last && self.tray_menu.scroll(120, v) {
                        self.keyboard = Some(index.saturating_sub(1));
                        return self.redraw();
                    }
                    if back && Some(index) == first && self.tray_menu.scroll(-120, v) {
                        return self.redraw();
                    }
                }
                self.keyboard = Some((index + if back { count - 1 } else { 1 }) % count);
            }
            _ => {}
        }
        self.redraw()
    }
    fn popup(&mut self) -> Result<()> {
        let previous = unsafe { GetForegroundWindow() };
        let id = shell::menu(
            self.window,
            &self.options,
            self.share_snap.state.is_active(),
            &self.updates.label(),
        )?;
        unsafe {
            if GetForegroundWindow() == self.window
                && !previous.is_invalid()
                && previous != self.window
                && IsWindow(Some(previous)).as_bool()
            {
                let _ = SetForegroundWindow(previous);
            }
        }
        self.command(id)?;
        // The native menu owns a nested message loop. Re-arm deadlines
        // in case a wake was consumed while a menu was open.
        self.visibility(true)?;
        self.check_pointer();
        Ok(())
    }

    fn handle(&mut self, msg: &MSG) -> Result<()> {
        if self.updates.dispatch_prompt(self.window, msg) {
            return Ok(());
        }
        if let Some(pill) = &mut self.updates.pill
            && pill.owns(msg)
        {
            if !pill.handle(
                msg,
                self.window,
                &self.painter,
                &self.options,
                self.motion.reduced,
            ) {
                self.updates.pill = None;
            }
            return Ok(());
        }
        if msg.hwnd == self.edge && msg.message == WM_MOUSEMOVE {
            return self.reveal_edge();
        }
        // GetMessageW retrieves every window on this thread. Native menus
        // and IME helpers have their own timer IDs and WM_APP messages.
        if !owns_message(self.window, msg) {
            if self.settings.dispatch_messages(msg) {
                return Ok(());
            }
            unsafe {
                let _ = TranslateMessage(msg);
                DispatchMessageW(msg);
            }
            return Ok(());
        }
        match msg.message {
            // The diagnostic executable can replay a target without moving
            // the user's pointer or putting synthetic input in other apps.
            #[cfg(feature = "metrics")]
            id if id == WM_APP + 20 => {
                self.expand(msg.wParam.0 != 0)?;
            }
            TRAY_CREATED => {
                self.shell.watch_meter(false);
                self.shell.register();
            }
            REFRESH => {
                self.visibility(true)?;
                self.sync_settings()?;
            }
            shell::CHECK_SCREEN => self.visibility(false)?,
            shell::OVERLAY_MOVED => self.redraw()?,
            draw::PREVIEWS_READY => {
                self.painter.sync_previews(self.window, &self.tray);
                if self.visible && self.motion.open {
                    self.paint()?;
                }
            }
            settings::OPEN_MESSAGE => self.open_settings()?,
            localsend::pairing::OPEN => self.open_pairing(),
            WM_TIMER if msg.wParam.0 == localsend::pairing::POLL => {
                if let Some(phone) = self.pairing.poll(self.window) {
                    self.options.wifi_favorite_enabled = true;
                    self.options.favorite_peer = Some(phone);
                    self.settings
                        .set_storage_status(self.options.save().is_ok());
                    self.send_queue.clear();
                    self.configure();
                    self.redraw()?;
                }
            }
            settings::ACTION_MESSAGE => self.command(msg.wParam.0)?,
            audio::CHANGED => self.audio_changed()?,
            localsend::CHANGED => self.share_changed()?,
            localsend::receive::CHANGED => self.receive_changed()?,
            SUSPEND => {
                if let Some(inbox) = &self.inbox {
                    inbox.cancel();
                }
                self.receiver = None;
                self.receive_state = None;
                if let Some(worker) = &mut self.share {
                    worker.cancel_send();
                    worker.stop_discovery();
                    self.share_snap = worker.read();
                }
                self.redraw()?;
            }
            BRIGHT => {
                let n = msg.wParam.0 as u8;
                if self.light.replace(n).is_some_and(|old| old != n) {
                    self.notify(Alert::Brightness(n));
                    self.redraw()?;
                }
            }
            CAPS => {
                self.notify(Alert::Caps(
                    unsafe { GetKeyState(VK_CAPITAL.0.into()) } & 1 != 0,
                ));
                self.redraw()?;
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => self.scroll(
                (msg.wParam.0 >> 16) as i16 as i32,
                msg.pt,
                msg.message == WM_MOUSEHWHEEL,
            )?,
            WM_CLIPBOARDUPDATE if self.options.features.clipboard => {
                if transfer::sequence() != self.own_copy {
                    if matches!(self.alert, Some(Alert::Image(..) | Alert::Text(..))) {
                        self.dismiss();
                    }
                    if let Some((seq, item)) = transfer::read_clipboard(self.window, &self.options)
                    {
                        match item {
                            Item::Image(_) => self.notify(Alert::Image(seq, item)),
                            Item::Text(s) => {
                                if let Some((label, new)) = transfer::suggestion(&s, &self.options)
                                {
                                    self.notify(Alert::Text(seq, label, new));
                                }
                            }
                            _ => {}
                        }
                    }
                    self.redraw()?;
                }
            }
            transfer::OVER if self.target.is_some() => {
                let zone = transfer::DropZone::from_wparam(msg.wParam.0);
                if self.edge_revealed && zone == transfer::DropZone::None {
                    if self.drag != transfer::DropZone::None {
                        self.edge_exit.leave_drag(ticks());
                        self.check_edge()?;
                    }
                    return Ok(());
                }
                self.edge_exit = Default::default();
                self.edge_slide.resume();
                if self.drag == zone {
                    return Ok(());
                }
                self.drag = zone;
                if zone != transfer::DropZone::None {
                    self.reveal_edge()?;
                    self.motion.set_open(false);
                    if zone == transfer::DropZone::Send && self.options.wifi_transfer {
                        self.discover_phones();
                    }
                }
                self.redraw()?;
            }
            transfer::DROP => {
                if let Some(target) = &self.target {
                    let zone = transfer::DropZone::from_wparam(msg.wParam.0);
                    self.drag = transfer::DropZone::None;
                    self.edge_exit = Default::default();
                    self.edge_slide.resume();
                    let items = target.take();
                    if zone == transfer::DropZone::Send && self.options.wifi_transfer {
                        if localsend::paired_phone(&self.options).is_none() {
                            self.send_queue.clear();
                            self.dismiss();
                            self.notify(Alert::PhoneNeeded);
                            return self.redraw();
                        }
                        if !self.share_snap.state.is_active() {
                            self.send_queue.clear();
                        }
                        for item in items {
                            if self.send_queue.len() < self.options.limit
                                && !self.send_queue.contains(&item)
                                && self.send_queue.iter().map(Item::size).sum::<usize>()
                                    + item.size()
                                    <= 48 * 1024 * 1024
                            {
                                self.send_queue.push(item);
                            }
                        }
                        self.dismiss();
                        if !self.send_queue.is_empty() {
                            self.motion.set_open(true);
                            self.discover_phones();
                        }
                    } else {
                        let before = self.tray.len();
                        for item in items {
                            if self.tray.len() < self.options.limit
                                && !self.tray.contains(&item)
                                && self.tray.iter().map(Item::size).sum::<usize>() + item.size()
                                    <= 48 * 1024 * 1024
                            {
                                self.tray.insert(0, item);
                            }
                        }
                        if self.tray.len() > before && !self.motion.reduced {
                            self.drop_preview_until = Some(ticks() + 260);
                        }
                        self.expires = (self.options.expiry > 0)
                            .then(|| ticks() + self.options.expiry as u64 * 1000);
                        self.dismiss();
                    }
                    self.redraw()?;
                }
            }
            downloads::READY => {
                if let Some(p) = self
                    .downloads
                    .as_ref()
                    .and_then(|w| w.results.try_recv().ok())
                {
                    self.notify(Alert::Ready(p));
                    self.redraw()?;
                }
            }
            WM_HOTKEY if msg.wParam.0 == 1 => {
                self.reveal_edge()?;
                if !self.visible {
                    return Ok(());
                }
                if self.keyboard.is_some() {
                    self.key(VK_ESCAPE)?;
                } else {
                    self.previous = unsafe { GetForegroundWindow() };
                    self.keyboard = Some(0);
                    unsafe {
                        let _ = SetForegroundWindow(self.window);
                        let _ = SetFocus(Some(self.window));
                    }
                    if self.can_expand() {
                        self.expand(true)?;
                    }
                    self.redraw()?;
                }
            }
            WM_HOTKEY if msg.wParam.0 == 2 && self.listeners.mic_key => self.toggle_mic(),
            WM_KEYDOWN => self.key(VIRTUAL_KEY(msg.wParam.0 as _))?,
            LOST if self.keyboard.is_some() && unsafe { GetFocus() } != self.window => {
                self.keyboard = None;
                self.expand(false)?;
                self.redraw()?;
            }
            REVEAL_ALERT if self.alert.is_some() && !self.options.hidden => self.reveal_edge()?,
            shell::REVEAL if !self.options.hidden => self.visibility(true)?,
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | CANCEL_PRESS => {
                self.mouse(msg)?
            }
            CHECK_POINTER => self.check_pointer(),
            POPUP => self.popup()?,
            SELECT => self.command(msg.wParam.0 & 0xffff)?,
            WM_TIMER if msg.wParam.0 == updates::CHECK => {
                self.updates
                    .automatic(self.window, self.options.check_updates);
            }
            WM_TIMER if msg.wParam.0 == updates::POLL => {
                self.updates
                    .poll(self.window, self.options.check_updates, || {
                        self.share
                            .as_ref()
                            .is_some_and(|s| s.read().state.is_active() || s.receiving())
                            || self.receiver.as_ref().is_some_and(|r| r.read().active())
                            || self
                                .inbox
                                .as_ref()
                                .and_then(|inbox| inbox.status())
                                .is_some_and(|s| s.active())
                    });
                if self.updates.pill.is_some() {
                    self.reveal_edge()?;
                    self.sync_update_pill();
                }
                self.updates
                    .present_pending(self.window, self.options.check_updates, self.visible);
            }
            WM_TIMER if msg.wParam.0 == EDGE_TIMER => self.check_edge()?,
            WM_TIMER if msg.wParam.0 == POPUP_TIMER => self.replace_level_popup(false),
            WM_TIMER if msg.wParam.0 == COLLAPSE => {
                unsafe {
                    let _ = KillTimer(Some(self.window), COLLAPSE);
                }
                if !self.options.edge_only
                    && !self.receiving()
                    && self.received_until.is_none()
                    && !self.motion.hover
                    && !self.motion.gesture.active()
                    && (!self.options.hold || self.keyboard.is_none())
                {
                    self.expand(false)?;
                }
            }
            WM_TIMER if msg.wParam.0 == FOCUS_TIMER => {
                if self.received_until.is_some_and(|until| ticks() >= until) {
                    self.received_until = None;
                    self.check_pointer();
                }
                self.redraw()?;
            }
            WM_TIMER if msg.wParam.0 == CONTENT_TIMER => {
                if self.content_interval != 0 && self.visible && !self.animating() {
                    self.paint()?;
                }
            }
            _ => unsafe {
                let _ = TranslateMessage(msg);
                DispatchMessageW(msg);
            },
        }
        Ok(())
    }

    fn run(&mut self) -> Result<Option<updates::Installer>> {
        self.visibility(true)?;
        self.configure();
        updates::Updater::schedule(self.window, self.options.check_updates);
        self.redraw()?;
        if std::env::args().any(|a| a == "--pair") {
            self.open_pairing();
        } else if !std::env::args().any(|a| a == "--background") {
            self.open_settings()?;
        }
        let mut msg = MSG::default();
        loop {
            if self.animating() && self.visible {
                // Pace only during a transition. No persistent frame timer.
                if !unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                    if unsafe { DwmFlush() }.is_err() {
                        std::thread::sleep(std::time::Duration::from_millis(16));
                    }
                    self.paint()?;
                    continue;
                }
                if msg.message == WM_QUIT {
                    break;
                }
            } else {
                match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
                    -1 => return Err(Error::from_thread()),
                    0 => break,
                    _ => {}
                }
            }
            #[cfg(feature = "metrics")]
            {
                self.trace.messages += 1;
            }
            self.handle(&msg)?;
            if self.updates.install.is_some() {
                return Ok(self.updates.install.take());
            }
            self.sync_meter();
        }
        Ok(None)
    }
}

struct Singleton(HANDLE);
impl Drop for Singleton {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

fn run() -> Result<Option<updates::Installer>> {
    unsafe {
        OleInitialize(None)?;
        struct Ole;
        impl Drop for Ole {
            fn drop(&mut self) {
                unsafe { OleUninitialize() }
            }
        }
        let _ole = Ole;
        SetLastError(WIN32_ERROR(0));
        let _guard = Singleton(CreateMutexW(
            None,
            false,
            w!("Local\\WinIsland.Companion.v1"),
        )?);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(hwnd) = FindWindowW(CLASS, PCWSTR::null()) {
                let message = if std::env::args().any(|arg| arg == "--quit") {
                    WM_CLOSE
                } else if std::env::args().any(|arg| arg == "--pair") {
                    localsend::pairing::OPEN
                } else if !std::env::args().any(|arg| arg == "--background") {
                    settings::OPEN_MESSAGE
                } else {
                    shell::REVEAL
                };
                let _ = PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0));
            }
            return Ok(None);
        }
        if std::env::args().any(|arg| arg == "--quit") {
            return Ok(None);
        }
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(None, IDC_HAND)?,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        let edge_class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: EDGE_CLASS,
            lpfnWndProc: Some(edge_procedure),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&edge_class) == 0 {
            return Err(Error::from_thread());
        }
        let edge = Window(CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            EDGE_CLASS,
            w!(""),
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
        // Alpha zero makes layered windows click-through, including OLE.
        SetLayeredWindowAttributes(edge.0, COLORREF(0), 1, LWA_ALPHA)?;
        let _shade = Window(CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            w!("STATIC"),
            w!(""),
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
        let _window = Window(CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CLASS,
            w!("WinIsland"),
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
        let window = _window.0;
        let options = Options::load();
        let motion = Motion::default();
        let mut app = App {
            window,
            edge: edge.0,
            edge_revealed: false,
            edge_exit: Default::default(),
            edge_slide: Default::default(),
            shade: _shade.0,
            shell: Shell::new(window, instance)?,
            painter: Painter::new(GetDpiForWindow(window))?,
            eyes: Eyes::new(options.eye_style),
            options,
            settings: settings::Settings::default(),
            updates: updates::Updater::default(),
            pairing: Default::default(),
            timers: Timers::default(),
            alert: None,
            pending: None,
            audio: Default::default(),
            worker: None,
            listeners: Default::default(),
            tray: vec![],
            send_queue: vec![],
            tray_menu: Default::default(),
            share: None,
            share_snap: Default::default(),
            receiver: None,
            inbox: None,
            receive_state: None,
            timer_picker: TimerPicker::Closed,
            folder_first: None,
            timer_focus: false,
            expires: None,
            drag: transfer::DropZone::None,
            drop_preview_until: None,
            pressed: None,
            flash_until: None,
            received_until: None,
            shape: Motion::default().step(0.),
            keyboard: None,
            previous: HWND::default(),
            folder: PathBuf::new(),
            downloads: None,
            target: None,
            power: None,
            light: None,
            own_copy: 0,
            duration: 25,
            scroll: 0,
            initial_audio: true,
            media_anchor: 0,
            motion,
            visible: false,
            content_interval: 0,
            popup_until: 0,
            last: Instant::now(),

            #[cfg(feature = "metrics")]
            trace: metrics::Trace::new(),
        };
        app.run()
    }
}

fn owns_message(window: HWND, msg: &MSG) -> bool {
    msg.hwnd == window && (msg.message != WM_TIMER || msg.lParam.0 == 0)
}

fn reduced_motion(options: &Options) -> bool {
    match options.reduced {
        prefs::Reduced::System => unsafe {
            let mut animation = BOOL(1);
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut animation).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            !animation.as_bool()
        },
        prefs::Reduced::On => true,
        prefs::Reduced::Off => false,
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--sync-login") => return prefs::startup::sync(!prefs::login()),
        Some("--remove-login") => return prefs::startup::sync(true),
        _ => {}
    }
    if std::env::args().any(|arg| arg == "--login")
        && (!prefs::startup::allowed() || !prefs::startup::first_launch())
    {
        return;
    }
    // The local preview also works with an older copy already running.
    if std::env::args().any(|arg| arg == "--preview-update") {
        unsafe {
            if !FindWindowW(CLASS, PCWSTR::null()).is_ok_and(updates::Pill::preview) {
                let _ = MessageBoxW(
                    None,
                    w!("Show the WinIsland notch, then try the update preview again."),
                    w!("WinIsland updates"),
                    MB_OK | MB_ICONINFORMATION,
                );
                std::process::exit(1);
            }
        }
        return;
    }
    match run() {
        Ok(Some(installer)) => installer.open(),
        Ok(None) => {}
        Err(err) => {
            let text = HSTRING::from(format!("WinIsland could not display the overlay.\n{err}"));
            unsafe {
                let _ = MessageBoxW(None, &text, w!("WinIsland"), MB_ICONERROR | MB_OK);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn drag_threshold_only_applies_to_file_surfaces() {
        let mut p = super::Press {
            target: Some((1, super::Action::DragReceived)),
            start: (10., 20.),
            items: vec![super::Item::File("notes.txt".into())],
        };
        assert!(!p.dragging(14., 24.));
        for a in [
            super::Action::DragCard,
            super::Action::DragReceived,
            super::Action::File(0),
        ] {
            p.target = Some((1, a));
            assert!(p.dragging(10., 26.));
            assert!(p.dragging(3., 20.));
        }
        p.target = Some((1, super::Action::OpenReceived));
        assert!(!p.dragging(90., 24.));
    }

    use super::*;

    #[test]
    fn helper_timers_cannot_trigger_animation_or_collapse() {
        let overlay = HWND(std::ptr::dangling_mut());
        for timer in [
            FOCUS_TIMER,
            COLLAPSE,
            CONTENT_TIMER,
            EDGE_TIMER,
            POPUP_TIMER,
        ] {
            let mut msg = MSG {
                hwnd: overlay,
                message: WM_TIMER,
                wParam: WPARAM(timer),
                ..Default::default()
            };
            assert!(owns_message(overlay, &msg));
            msg.hwnd = HWND::default();
            assert!(!owns_message(overlay, &msg));
            msg.hwnd = HWND(std::ptr::dangling_mut::<u32>().cast());
            assert!(!owns_message(overlay, &msg));
            msg.hwnd = overlay;
            msg.lParam = LPARAM(1);
            assert!(!owns_message(overlay, &msg));
        }
    }
}
