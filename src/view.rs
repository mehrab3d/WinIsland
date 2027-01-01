//! One presentation for drawing, pointer hit testing, and keyboard navigation.
use crate::{
    audio::Snapshot,
    localsend::{ShareSnapshot, ShareState},
    prefs::{IdleDisplay, Options},
    transfer::{DropZone, Item},
};
use std::{borrow::Cow, path::PathBuf};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Action {
    #[default]
    Expand,
    Settings,
    Receive,
    Timer,
    Folders,
    OpenFolder(usize),
    AddFolder,
    ScrollFolders(i32),
    StartTimer(u16),
    CustomTimer,
    EditMinutes,
    AdjustMinutes(i16),
    ConfirmTimer,
    BackToPresets,
    AcceptFiles,
    DeclineFiles,
    StopReceiving,
    ShowReceived,
    OpenLink,
    CopyLink,
    Dismiss,
    OpenPlayer,
    Toggle,
    Next,
    Previous,
    Forward,
    Back,
    Pause,
    Cancel,
    Mute,
    File(usize),
    Remove(usize),
    DragTray,
    StageTray,
    Reveal,
    Open,
    Review,
    DragCard,
    DragReceived,
    OpenReceived,
    Sound,
    PhoneSettings,
    SendToFavorite,
    RefreshPeers,
    CancelSend,
    ClearSend,
}
impl Action {
    pub fn is_folder_item(self) -> bool {
        matches!(
            self,
            Self::OpenFolder(_) | Self::AddFolder | Self::ScrollFolders(_)
        )
    }
    pub fn is_tray(self) -> bool {
        matches!(
            self,
            Self::DragTray | Self::StageTray | Self::Remove(_) | Self::File(_)
        )
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimerPicker {
    #[default]
    Closed,
    Presets,
    Custom {
        minutes: u16,
        replace: bool,
    },
}

impl TimerPicker {
    pub fn edit(&mut self, edit: MinuteEdit) {
        use MinuteEdit::*;
        let Self::Custom { minutes, replace } = self else {
            return;
        };
        let max = winisland::FocusTimer::MAX_MINUTES;
        *minutes = match edit {
            Digit(n) if n <= 9 => {
                let value = if *replace { n } else { *minutes * 10 + n };
                if value > max {
                    return;
                }
                value
            }
            Erase => {
                if *replace {
                    0
                } else {
                    *minutes / 10
                }
            }
            Step(n) => (i32::from(*minutes) + n).clamp(1, i32::from(max)) as u16,
            _ => return,
        };
        *replace = matches!(edit, Step(_));
    }
}
#[derive(Clone, Copy)]
pub enum MinuteEdit {
    Digit(u16),
    Erase,
    Step(i32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Alert {
    Volume(u8, bool),
    Brightness(u8),
    Caps(bool),
    Microphone(bool),
    Charger(bool),
    Headphones(bool),
    Done,
    Ready(PathBuf),
    Image(u32, Item),
    Text(u32, &'static str, String),
    Copied,
    ShareDone(String, usize, Vec<Item>),
    ShareError(String),
    PhoneNeeded,
}
impl Alert {
    pub fn can_replace_hovered(&self, other: &Self) -> bool {
        (self.is_level() && other.is_level())
            || std::mem::discriminant(self) == std::mem::discriminant(other)
    }
    pub fn is_level(&self) -> bool {
        matches!(self, Self::Volume(..) | Self::Brightness(_))
    }

    pub fn valid(&self, o: &Options) -> bool {
        let f = o.features;
        match self {
            Self::Volume(..) => f.indicators && o.volume,
            Self::Brightness(_) => f.indicators && o.brightness,
            Self::Caps(_) => f.indicators && o.caps,
            Self::Microphone(_) => f.microphone,
            Self::Charger(_) => f.focus && o.charger,
            Self::Headphones(_) => f.focus && o.headphones,
            Self::Done => f.focus && o.countdown,
            Self::Ready(_) => f.downloads,
            Self::Image(..) | Self::Copied => f.clipboard,
            Self::Text(_, label, _) => {
                f.clipboard
                    && if *label == "Clean link" {
                        o.links
                    } else {
                        o.json
                    }
            }
            Self::PhoneNeeded | Self::ShareDone(..) | Self::ShareError(_) => {
                f.tray && o.wifi_transfer
            }
        }
    }
    pub fn duration(&self, o: &Options) -> u64 {
        match self {
            Self::Volume(..) | Self::Brightness(_) | Self::Caps(_) | Self::Microphone(_) => {
                o.hud as u64
            }
            Self::Ready(_) | Self::ShareDone(..) => 6000,
            Self::Image(..) | Self::Text(..) => 4000,
            Self::PhoneNeeded | Self::ShareError(_) => 6000,
            _ => 3000,
        }
    }
}
#[derive(Default, Clone, Copy, PartialEq)]
enum Row {
    #[default]
    Label,
    Notice(u16, u16),
    Song {
        title_bytes: usize,
        countdown: bool,
    },
    Playback,
    Minutes {
        valid: bool,
    },
    Focus,
    Share,
    Receive,
    Tray,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Indicator {
    Volume,
    Muted,
    Brightness,
}

#[derive(Default, Clone, PartialEq)]
pub struct Line {
    row: Row,
    pub label: String,
    pub sub: String,
    pub buttons: Vec<(Cow<'static, str>, Action)>,
    pub tint: u32,
    pub primary: Action,
    pub progress: Option<f32>,
}
impl Line {
    fn microphone(muted: bool) -> Self {
        Self::new(
            if muted { "Mic muted" } else { "Mic live" },
            if muted { 0xff807b } else { 0xffb270 },
        )
    }
    pub fn buttons_right(&self, x: f32, width: f32) -> f32 {
        if matches!(self.row, Row::Minutes { .. }) {
            let total: f32 = self
                .buttons
                .iter()
                .map(|(title, a)| button_width(title, *a))
                .sum();
            x + (width + total + 3.) * 0.5
        } else {
            x + width - 10.
        }
    }
    pub fn timer_empty(&self) -> bool {
        matches!(self.row, Row::Minutes { valid: false })
    }
    pub fn song(&self) -> bool {
        matches!(self.row, Row::Song { .. })
    }
    pub fn reveal(&self, width: f32) -> f32 {
        match self.row {
            Row::Notice(w, _) => ((width - f32::from(w) + 64.) / 48.).clamp(0., 1.),
            _ => 1.,
        }
    }
    pub fn receiving(&self) -> bool {
        self.row == Row::Receive
    }
    fn new(title: impl Into<String>, tint: u32) -> Self {
        Self {
            label: title.into(),
            tint,
            ..Self::default()
        }
    }
    fn add(&mut self, title: impl Into<Cow<'static, str>>, action: Action) {
        self.buttons.push((title.into(), action));
    }
}
pub const TRAY_HEIGHT: f32 = 132.;
pub const ROW_HEIGHT: f32 = 46.;
pub const HEADER_HEIGHT: f32 = 60.;

// Use wheel units so a precision touchpad can pan a fraction of a tile.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayMenu {
    pub offset: i32,
}
impl TrayMenu {
    pub fn files(tray: &[Item]) -> Vec<Item> {
        tray.iter()
            .filter(|i| i.file_path().is_some())
            .cloned()
            .collect()
    }
    pub fn scroll(&mut self, delta: i32, view: &View) -> bool {
        let old = self.offset;
        self.offset = self
            .offset
            .saturating_add(delta)
            .clamp(0, view.max_offset());
        old != self.offset
    }
    pub fn remove(&mut self, tray: &mut Vec<Item>, index: usize) {
        if index < tray.len() {
            tray.remove(index);
        }
    }
}

pub struct TrayLayout {
    pub y: f32,
    pub bottom: f32,
    pub divider: f32,
    pub start: f32,
    pub end: f32,
    pub cell: f32,
    pub offset: f32,
}
impl TrayLayout {
    pub fn tile(&self, i: usize) -> f32 {
        self.start + 6. + (i as f32 - self.offset) * self.cell
    }
    pub fn remove(&self, i: usize) -> Region {
        Region {
            action: Action::Remove(i),
            x: self.tile(i) + self.cell - 20.,
            y: self.y + 42.,
            w: 20.,
            h: 20.,
        }
    }
}

pub const FOLDER_HEIGHT: f32 = 60.;
pub const FOLDER_SPACE: f32 = FOLDER_HEIGHT + 6.;

#[derive(Clone, PartialEq)]
pub struct FolderStrip {
    pub first: usize,
    pub labels: Vec<String>,
    pub max_first: usize,
}
impl FolderStrip {
    pub fn new(options: &Options, first: usize) -> Self {
        let paths = &options.pinned_folders;
        let capacity = if options.width >= 340 { 3 } else { 2 };
        let max_first = paths.len().saturating_sub(capacity);
        let first = first.min(max_first);
        let labels = paths
            .iter()
            .skip(first)
            .take(capacity)
            .map(|path| {
                let name = path.file_name().unwrap_or(path.as_os_str());
                short(&name.to_string_lossy(), 64)
            })
            .collect();
        Self {
            first,
            labels,
            max_first,
        }
    }
    pub fn regions(&self, panel: crate::transition::Panel) -> Vec<Region> {
        let mut controls = Vec::with_capacity(6);
        let cy = panel.y + panel.h / 2.;
        let mut push = |action, x, w, h| {
            controls.push(Region {
                action,
                x,
                y: cy - h / 2.,
                w,
                h,
            })
        };
        let add = panel.x + panel.w - 48.;
        let arrow = if self.max_first > 0 { 25. } else { 0. };
        let left = panel.x + 9.;
        let right = add - 5.;
        if self.first > 0 {
            push(Action::ScrollFolders(-1), left, arrow, 36.);
        }
        let width = (right - left - 2. * arrow) / self.labels.len().max(1) as f32;
        for i in 0..self.labels.len() {
            push(
                Action::OpenFolder(self.first + i),
                left + arrow + i as f32 * width,
                width,
                46.,
            );
        }
        if self.first < self.max_first {
            push(Action::ScrollFolders(1), right - arrow, arrow, 36.);
        }
        push(Action::AddFolder, add, 36., 36.);
        controls
    }
}

#[derive(Default, Clone, PartialEq)]
pub struct View {
    pub quick_folders: bool,
    pub folders: Option<FolderStrip>,
    pub accent: u32,
    pub idle_display: IdleDisplay,
    pub status: crate::idle::Status,
    pub lines: Vec<Line>,
    pub tray_menu: TrayMenu,
    pub batch: bool,
    pub bubble: Option<Line>,
    pub card: Option<(u16, u16, Line)>,
    pub level: Option<(Indicator, u8)>,
    pub preview: Option<std::sync::Arc<[u8]>>,
    pub transient: bool,
    pub drop_target: bool,
    pub drop_zone: DropZone,
    pub split_drop: bool,
    pub drop_items: Vec<String>,
    pub drop_count: usize,
    pub equalizer: Option<bool>,
    pub focus: Option<usize>,
    pub floating: bool,
    pub top_radius: u8,
}
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub action: Action,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
// Prefer the exact control. Fill small gaps with the nearest safe target
// without extending destructive actions, approval or file opening.
pub fn hit(areas: &[Region], x: f32, y: f32, height: f32) -> Option<(usize, Action)> {
    // The small remove disk sits inside the file tile.
    if let Some((i, r)) = areas.iter().enumerate().find(|(_, r)| {
        matches!(r.action, Action::Remove(_)) && r.has(x, y) && r.y + r.h <= height + 2.
    }) {
        return Some((i, r.action));
    }
    let mut best = None;
    let mut nearest = 25.01;
    for (i, r) in areas.iter().enumerate() {
        if r.w <= 0. || (r.action.is_tray() && r.y + r.h > height + 2.) {
            continue;
        }
        if r.has(x, y) {
            return Some((i, r.action));
        }
        let dx = (r.x - x).max(x - r.x - r.w).max(0.);
        let dy = (r.y - y).max(y - r.y - r.h).max(0.);
        let distance = dx * dx + dy * dy;
        if distance < nearest {
            nearest = distance;
            best = match r.action {
                Action::AcceptFiles
                | Action::DeclineFiles
                | Action::Open
                | Action::StageTray
                | Action::OpenPlayer
                | Action::OpenReceived
                | Action::OpenLink
                | Action::CopyLink
                | Action::OpenFolder(_)
                | Action::Remove(_)
                | Action::Cancel
                | Action::StopReceiving
                | Action::ClearSend
                | Action::CancelSend
                | Action::SendToFavorite
                | Action::Review => None,
                _ => Some((i, r.action)),
            };
        }
    }
    best
}

impl Region {
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}
const GOLD: u32 = 0xffcc76;
const WHITE: u32 = 0xf2f5f7;
pub fn short(text: &str, n: usize) -> String {
    let mut s = text
        .chars()
        .filter(|c| !c.is_control())
        .take(n + 1)
        .collect::<String>();
    if s.chars().count() > n {
        s.pop();
        s.push('…');
    }
    s
}
/// Keep the extension and distinguishing suffix visible for similar long names.
pub fn item_name(name: &str, limit: usize) -> String {
    let mut chars = name.chars().filter(|c| !c.is_control());
    let n = chars.clone().count();
    if n <= limit || limit < 9 {
        return short(name, limit);
    }
    let tail = 8.min(limit / 2);
    let mut s = chars.by_ref().take(limit - tail - 1).collect::<String>();
    s.push('…');
    s.extend(chars.skip(n - limit + 1));
    s
}
pub fn time(secs: i64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}
pub struct Content<'a> {
    pub audio: &'a Snapshot,
    pub timer: &'a str,
    pub paused: bool,
    pub tray: &'a [Item],
    pub send_queue: &'a [Item],
    pub share: Option<&'a ShareSnapshot>,
    pub alert: Option<&'a Alert>,
    pub drag: DropZone,
    pub open: bool,
    pub focus: Option<usize>,
    pub options: &'a Options,
}
impl View {
    pub fn build(c: Content<'_>) -> Self {
        use Action::*;
        let Content {
            audio,
            timer,
            paused,
            tray,
            send_queue,
            share,
            alert,
            drag,
            open,
            focus,
            options: o,
        } = c;
        let accent = o.accent.foreground();
        let mut v = Self {
            accent,
            idle_display: o.idle_display,
            quick_folders: o.features.quick_folders,
            focus,
            transient: alert.is_some() || drag != DropZone::None,
            // Keep the drop surface attached to the bezel during the drag.
            top_radius: o.top_radius,
            floating: o.floating && !(o.edge_only && drag != DropZone::None),
            ..Self::default()
        };
        if drag != DropZone::None {
            v.drop_target = true;
            v.drop_zone = drag;
            v.split_drop = o.wifi_transfer;
            v.set_tray(tray);
            v.lines.push(Line::new("", accent));
            return v;
        }
        if let Some(a) = alert {
            let mut line = Line::new("", accent);
            match a {
                Alert::Volume(n, _) | Alert::Brightness(n) => {
                    let kind = match a {
                        Alert::Volume(_, true) => Indicator::Muted,
                        Alert::Volume(_, false) => Indicator::Volume,
                        _ => Indicator::Brightness,
                    };
                    line.label = match kind {
                        Indicator::Volume => "Volume",
                        Indicator::Muted => "Muted",
                        Indicator::Brightness => "Brightness",
                    }
                    .into();
                    v.level = Some((kind, *n));
                    v.bubble = Some(Line::new(n.to_string(), WHITE));
                    v.lines.push(line);
                    return v;
                }
                Alert::Microphone(muted) => {
                    v.lines.push(Line::microphone(*muted));
                    return v;
                }
                Alert::Caps(on) => {
                    v.lines.push(Line::new(
                        if *on {
                            "Caps Lock      On"
                        } else {
                            "Caps Lock      Off"
                        },
                        GOLD,
                    ));
                    return v;
                }
                Alert::Charger(on) => {
                    line.label = if *on {
                        "Charger connected"
                    } else {
                        "Charger disconnected"
                    }
                    .into()
                }
                Alert::Headphones(on) => {
                    line.label = if *on {
                        "Headphones connected"
                    } else {
                        "Headphones disconnected"
                    }
                    .into()
                }
                Alert::Done => line.label = "Focus   ·   Done".into(),
                Alert::Ready(p) => {
                    line.label = if o.names {
                        p.file_name().unwrap_or_default().to_string_lossy().into()
                    } else {
                        "Download".into()
                    };
                    line.sub = "Drag to copy".into();
                    line.primary = DragCard;
                    if o.open_file && crate::transfer::allowed(p) {
                        line.add("Open", Open);
                    }
                    line.add("Show", Reveal);
                }
                Alert::Image(_, item) => {
                    line.label = "Image copied".into();
                    line.sub = "Drag to another app".into();
                    line.primary = DragCard;
                    if !o.private
                        && let Item::Image(b) = item
                    {
                        v.preview = Some(b.clone());
                    }
                }
                Alert::Text(_, label, _) => {
                    line.label = (*label).into();
                    line.sub = "Preview changes first".into();
                    line.add("Review", Review);
                }
                Alert::Copied => line.label = "Clipboard updated".into(),
                Alert::ShareDone(alias, count, items) => {
                    line.label = if *count == 1 {
                        format!("Sent 1 item to {}", short(alias, 14))
                    } else {
                        format!("Sent {count} items to {}", short(alias, 14))
                    };
                    if !items.is_empty() {
                        line.primary = DragCard;
                        line.sub = if *count == 1 {
                            "Drag to copy".into()
                        } else {
                            format!("Drag all {count} to copy")
                        };
                    }
                }
                Alert::PhoneNeeded => {
                    line.label = "Connect the phone app first".into();
                    line.sub = "Settings → Phone connection".into();
                    line.primary = PhoneSettings;
                }
                Alert::ShareError(msg) => {
                    line.label = "Send failed".into();
                    line.sub = msg.clone();
                    line.tint = 0xff807b;
                }
            }
            line.add("×", Dismiss);
            let (w, h) = match a {
                Alert::Ready(_) => (368, 64),
                Alert::ShareDone(..) => (328, 64),
                Alert::Image(..) | Alert::Text(..) => (348, 68),
                Alert::PhoneNeeded | Alert::ShareError(_) => (368, 68),
                _ => (282, 58),
            };
            if matches!(
                a,
                Alert::Charger(_) | Alert::Ready(_) | Alert::ShareDone(..)
            ) {
                line.row = Row::Notice(w, h);
                v.lines.push(line);
                return v;
            }
            v.card = Some((w, h, line));
            v.lines.push(Line::new("WinIsland", WHITE));
            return v;
        }
        let music = audio.track.as_ref();
        if let Some(t) = music {
            v.equalizer = o.equalizer.then_some(t.playing);
            let mut l = Line::new(
                if t.title.is_empty() {
                    "Music"
                } else {
                    &t.title
                },
                if t.playing { accent } else { WHITE },
            );
            if open {
                l.primary = OpenPlayer;
                l.sub = short(&t.artist, 22);
                if t.previous {
                    l.add("Ι‹", Previous);
                }
            }
            if t.toggle {
                l.add(if t.playing { "Pause" } else { "Play" }, Toggle);
            }
            if open && t.next {
                l.add("›Ι", Next);
            }
            let countdown = !open && !timer.is_empty();
            if countdown {
                l.label = short(&l.label, 12);
            }
            l.row = Row::Song {
                title_bytes: l.label.len(),
                countdown,
            };
            if countdown {
                l.label.push_str("   ·   ");
                l.label.push_str(timer);
            }
            v.lines.push(l);
            if open {
                let mut l = Line::new(
                    if t.length > 0 {
                        format!("{}  /  {}", time(t.position), time(t.length))
                    } else {
                        "Playback".into()
                    },
                    WHITE,
                );
                l.row = Row::Playback;
                l.sub = audio.output.clone();
                if t.seek {
                    l.add("−10", Back);
                    l.add("+10", Forward);
                }
                l.add("Sound", Sound);
                v.lines.push(l);
            }
        }
        if !timer.is_empty() && (open || music.is_none()) {
            let mut l = Line::new(
                format!("{}  ·  {}", if paused { "Paused" } else { "Focus" }, timer),
                GOLD,
            );
            l.row = Row::Focus;
            l.add(if paused { "Play" } else { "Pause" }, Pause);
            if open {
                l.add("End", Cancel);
            }
            v.lines.push(l);
        }
        if open && let Some(muted) = audio.mute {
            let mut l = Line::microphone(muted);
            l.sub = audio
                .selected
                .map(|i| audio.inputs[i].1.clone())
                .unwrap_or_default();
            l.add(if muted { "Unmute" } else { "Mute" }, Mute);
            v.lines.push(l);
        }
        let share_active = share.is_some_and(|s| s.state.is_active());
        if !open
            && o.features.tray
            && o.wifi_transfer
            && share_active
            && let Some(s) = share
        {
            let mut l = Line::new("", accent);
            l.row = Row::Share;
            match &s.state {
                ShareState::Sending {
                    sent_bytes,
                    total_bytes,
                    ..
                } => {
                    let frac = if *total_bytes > 0 {
                        (*sent_bytes as f32 / *total_bytes as f32).clamp(0., 1.)
                    } else {
                        0.
                    };
                    l.label = format!("Sending  ·  {}%", (frac * 100.).round() as u32);
                    l.progress = Some(frac);
                }
                ShareState::WaitingAccept { alias } => {
                    l.label = format!("Waiting  ·  {}", short(alias, 10));
                }
                _ => {}
            }
            v.lines.push(l);
            return v;
        }
        if open && o.features.tray && o.wifi_transfer && (share_active || !send_queue.is_empty()) {
            let title = if send_queue.len() == 1 {
                format!("Send · {}", item_name(&send_queue[0].label(), 12))
            } else if send_queue.len() > 1 {
                format!("Send {} items", send_queue.len())
            } else {
                "Send to Phone".into()
            };
            let mut l = Line::new(title, accent);
            l.row = Row::Share;
            if let Some(s) = share {
                match &s.state {
                    ShareState::Sending {
                        alias,
                        file_name,
                        index,
                        total,
                        sent_bytes,
                        total_bytes,
                    } => {
                        let frac = if *total_bytes > 0 {
                            (*sent_bytes as f32 / *total_bytes as f32).clamp(0., 1.)
                        } else {
                            0.
                        };
                        l.label = format!("Sending  ·  {}%", (frac * 100.).round() as u32);
                        l.sub = short(
                            &format!("{} · {index}/{total} · {}", short(alias, 12), file_name),
                            34,
                        );
                        l.progress = Some(frac);
                        l.add("Cancel", CancelSend);
                    }
                    ShareState::WaitingAccept { alias } => {
                        l.label = format!("Waiting for {}", short(alias, 14));
                        l.sub = "Connecting to your phone…".into();
                        l.add("Cancel", CancelSend);
                    }
                    _ => {
                        let favorite = s.favorite_target(o).filter(|p| p.paired_with(o));
                        if let Some(err) = &s.last_error {
                            l.sub = short(err, 48);
                        } else if favorite.as_ref().is_some_and(|p| p.last_seen_ms == 0) {
                            l.sub = "Saved phone".into();
                        } else if s.peers.is_empty() {
                            l.sub = if matches!(s.state, ShareState::Discovering) {
                                "Looking on Wi-Fi…".into()
                            } else {
                                "Enable WinIsland on phone".into()
                            };
                        }
                        if let Some(peer) = favorite {
                            l.add(peer.alias, SendToFavorite);
                        }
                        l.add("↻", RefreshPeers);
                        l.add("×", ClearSend);
                    }
                }
            } else {
                l.sub = "Enable WinIsland on phone".into();
                l.add("↻", RefreshPeers);
                l.add("×", ClearSend);
            }
            v.lines.push(l);
        }
        if !tray.is_empty() && (open || v.lines.is_empty()) {
            let mut l = Line::new(format!("File tray   ·   {}", tray.len()), accent);
            l.row = Row::Tray;
            if open {
                v.split_drop = o.wifi_transfer;
                v.set_tray(tray);
            }
            v.lines.push(l);
        }
        v
    }
    pub fn quick_actions(
        &mut self,
        picker: TimerPicker,
        timing: bool,
        o: &Options,
        receive: Option<&crate::localsend::receive::Status>,
    ) {
        use crate::localsend::receive::Status;
        use Action::*;
        if self.transient {
            return;
        }
        let mut actions = vec![];
        if let Some(status) = receive {
            let mut l = Line::new("", self.accent);
            l.row = Row::Receive;
            match status {
                Status::Starting => {
                    l.label = "Starting receiver…".into();
                    l.add("Stop", StopReceiving);
                }
                Status::Ready(alias) => {
                    l.label = alias.clone();
                    l.sub = "Select on your phone".into();
                    l.add("Stop", StopReceiving);
                }
                Status::Offer {
                    sender,
                    ip,
                    first,
                    count,
                    total,
                } => {
                    let mut from = Line::new(
                        if sender.is_empty() {
                            "Incoming files".into()
                        } else {
                            format!("From {}", short(sender, 24))
                        },
                        WHITE,
                    );
                    from.row = Row::Receive;
                    let unit = if *count == 1 { "file" } else { "files" };
                    let size = if *total >= 1024 * 1024 * 1024 {
                        format!("{:.1} GB", *total as f64 / 1073741824.)
                    } else if *total >= 1024 * 1024 {
                        format!("{:.1} MB", *total as f64 / 1048576.)
                    } else if *total >= 1024 {
                        format!("{} KB", total.div_ceil(1024))
                    } else {
                        format!("{total} B")
                    };
                    from.sub = format!("{count} {unit} · {size} · {ip}");
                    actions.push(from);
                    l.label = if *count == 1 {
                        item_name(first, 15)
                    } else {
                        format!("{count} files")
                    };
                    l.sub = if *count == 1 {
                        "Save to PC?".into()
                    } else {
                        item_name(first, 15)
                    };
                    l.add("Decline", DeclineFiles);
                    l.add("Accept", AcceptFiles);
                }
                Status::Saving {
                    count,
                    finished,
                    bytes,
                    total,
                } => {
                    let p = if *total > 0 {
                        *bytes as f32 / *total as f32
                    } else {
                        0.
                    };
                    l.label = format!("Receiving · {:.0}%", p * 100.);
                    if *count > 1 {
                        l.sub = format!("File {} of {count}", finished + 1);
                    }
                    l.progress = Some(p);
                    l.add("Cancel", StopReceiving);
                }
                Status::Link(link) => {
                    l.label = if o.names {
                        link.site().to_owned()
                    } else {
                        "Received link".into()
                    };
                    l.sub = if o.names {
                        link.url().into()
                    } else {
                        "Web link".into()
                    };
                    l.add("Open", OpenLink);
                    l.add("Copy", CopyLink);
                    l.add("×", StopReceiving);
                }
                Status::Done { count, paths } => {
                    l.label = if *count == 1
                        && o.names
                        && let Some(name) = paths.first().and_then(|p| p.file_name())
                    {
                        name.to_string_lossy().into()
                    } else if *count == 1 {
                        "Received 1 file".into()
                    } else {
                        format!("Received {count} files")
                    };
                    l.primary = DragReceived;
                    l.sub = if *count == 1 {
                        "Drag to copy".into()
                    } else {
                        "Drag all to copy".into()
                    };
                    if let [file] = paths.as_ref()
                        && crate::transfer::allowed(file)
                    {
                        l.add("Open", OpenReceived);
                    }
                    l.add("Show", ShowReceived);
                    l.add("×", StopReceiving);
                }
                Status::Error(message) => {
                    l.label = (*message).into();
                    l.tint = 0xff9d8c;
                    if !o.features.tray || !o.wifi_transfer {
                        l.sub = "Settings · File tray".into();
                        l.add("Settings", Settings);
                    } else {
                        l.sub = "Receive files".into();
                        l.add("Retry", Receive);
                    }
                    l.add("×", StopReceiving);
                }
                Status::Stopped => return,
            }
            actions.push(l);
        }
        if picker != TimerPicker::Closed {
            let mut l = Line::new(if timing { "Restart" } else { "Minutes" }, self.accent);
            if o.features.focus && o.countdown {
                if let TimerPicker::Custom { minutes, .. } = picker {
                    l.row = Row::Minutes { valid: minutes > 0 };
                    l.label.clear();
                    l.add("−", AdjustMinutes(-1));
                    l.add(
                        if minutes == 0 {
                            "Min".to_owned()
                        } else {
                            format!("{minutes} min")
                        },
                        EditMinutes,
                    );
                    l.add("+", AdjustMinutes(1));
                    l.add("Cancel", BackToPresets);
                    l.add(if timing { "Restart" } else { "Start" }, ConfirmTimer);
                } else {
                    for n in [5, 15, 25, 45] {
                        l.add(format!("{n}m"), StartTimer(n));
                    }
                    l.add("+", CustomTimer);
                }
            } else {
                l.label = "Timer is off".into();
                l.sub = "Focus and power".into();
                l.add("Settings", Settings);
            }
            actions.push(l);
        }
        self.lines.splice(0..0, actions);
    }
    fn set_tray(&mut self, tray: &[Item]) {
        self.drop_count = tray.len();
        self.drop_items = tray.iter().map(Item::label).collect();
        self.batch = tray
            .iter()
            .filter(|item| item.file_path().is_some())
            .count()
            > 1;
    }
    pub fn columns(&self) -> usize {
        if self.split_drop { 3 } else { 4 }
    }
    pub fn max_offset(&self) -> i32 {
        self.drop_count.saturating_sub(self.columns()) as i32 * 120
    }
    pub fn fit_tray(&mut self, menu: &mut TrayMenu) {
        menu.offset = menu.offset.clamp(0, self.max_offset());
        self.tray_menu = *menu;
    }
    pub fn tray_y(&self) -> f32 {
        if self.drop_target {
            0.
        } else {
            HEADER_HEIGHT - 2. + self.lines.len().saturating_sub(1) as f32 * ROW_HEIGHT
        }
    }
    pub fn panel(&self, layout: crate::transition::Layout) -> TrayLayout {
        let divider = layout.width * DropZone::SEND_FRACTION;
        let start = if self.split_drop {
            divider + 4.
        } else {
            layout.left + 12.
        };
        let end = layout.left + layout.shell.width - 12.;
        TrayLayout {
            y: self.tray_y() + layout.dy,
            bottom: layout.dy + layout.shell.height - 12.,
            divider,
            start,
            end,
            cell: ((end - start - 12.) / self.columns() as f32).max(1.),
            offset: self.tray_menu.offset as f32 / 120.,
        }
    }
    pub fn has_tray(&self) -> bool {
        self.drop_count > 0 && !self.drop_target
    }
    fn tray_regions(&self, layout: crate::transition::Layout, areas: &mut Vec<Region>) {
        let p = self.panel(layout);
        let top = p.y + 38.;
        let height = p.bottom - top;
        if height < 80. {
            return;
        }
        if self.batch {
            areas.push(Region {
                action: Action::DragTray,
                x: layout.left + 12.,
                y: p.y + 3.,
                w: 116.,
                h: 32.,
            });
        }
        if self.split_drop {
            areas.push(Region {
                action: Action::StageTray,
                x: layout.left + 12.,
                y: top,
                w: p.divider - layout.left - 16.,
                h: height,
            });
        }
        for i in 0..self.drop_count {
            let x = p.tile(i);
            let left = x.max(p.start + 6.);
            let right = (x + p.cell).min(p.end - 6.);
            if right - left < p.cell * 0.5 {
                continue;
            }
            areas.push(Region {
                action: Action::File(i),
                x: left,
                y: top + 2.,
                w: right - left,
                h: height - 4.,
            });
            let remove = p.remove(i);
            if remove.x >= left && remove.x + remove.w <= right + 0.01 {
                areas.push(remove);
            }
        }
    }
    pub fn size(&self, open: bool, options: &Options) -> (f64, f64) {
        if self.drop_target {
            return (
                if self.split_drop { 390. } else { 330. },
                TRAY_HEIGHT.into(),
            );
        }
        if self.card.is_some() {
            return (208., 38.);
        }
        if self.level.is_some() {
            return (224., 38.);
        }
        if open {
            return (
                (options.width as f64).max(if self.has_tray() {
                    if self.split_drop { 390. } else { 330. }
                } else {
                    0.
                }),
                (HEADER_HEIGHT
                    + self.lines.len() as f32 * ROW_HEIGHT
                    + if self.has_tray() {
                        TRAY_HEIGHT - ROW_HEIGHT
                    } else {
                        0.
                    }) as f64,
            );
        }
        match self.lines.first().map(|l| l.row) {
            None if self.is_idle(false) => (f64::from(options.display_width()), 38.),
            Some(Row::Notice(w, h)) => (f64::from(w), f64::from(h)),
            Some(Row::Tray | Row::Share) => (216., 42.),
            Some(Row::Focus) => (207., 42.),
            Some(Row::Song {
                countdown: true, ..
            }) => (254., 43.),
            _ => (212., 43.),
        }
    }
    pub fn shows_eyes(&self, open: bool) -> bool {
        self.idle_display != IdleDisplay::ClockBattery && self.is_idle(open)
    }
    pub fn shows_status(&self, open: bool) -> bool {
        self.idle_display != IdleDisplay::Eyes && self.is_idle(open)
    }
    pub fn is_idle(&self, open: bool) -> bool {
        !open
            && self.lines.is_empty()
            && self.card.is_none()
            && self.level.is_none()
            && !self.transient
            && !self.drop_target
    }
    // Ignore time, level, and keyboard focus changes. Compare only visible content.
    pub fn same_activity(&self, other: &Self) -> bool {
        if self.level.is_some() || other.level.is_some() {
            return self.level.map(|x| x.0) == other.level.map(|x| x.0);
        }
        let same_image = match (&self.preview, &other.preview) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same_image && self.bubble == other.bubble && self.same_body(other)
    }
    fn same_body(&self, other: &Self) -> bool {
        self.transient == other.transient
            && self.drop_target == other.drop_target
            && self.split_drop == other.split_drop
            && self.card == other.card
            && self.equalizer == other.equalizer
            && self.lines.len() == other.lines.len()
            && self.lines.iter().zip(&other.lines).all(|(a, b)| {
                // Tray scrolling and removal have local feedback.
                // Do not fade the island header or other activities.
                if matches!(
                    (a.row, b.row),
                    (Row::Tray, Row::Tray) | (Row::Minutes { .. }, Row::Minutes { .. })
                ) {
                    return true;
                }
                a.row == b.row
                    && a.buttons == b.buttons
                    && a.primary == b.primary
                    && a.sub == b.sub
                    && a.tint == b.tint
                    && match a.row {
                        Row::Playback | Row::Focus | Row::Share => true,
                        Row::Receive if a.progress.is_some() && b.progress.is_some() => true,
                        Row::Song { title_bytes, .. } => {
                            a.label[..title_bytes] == b.label[..title_bytes]
                        }
                        _ => a.label == b.label,
                    }
            })
    }
    pub fn clear_private_content(&mut self) {
        self.preview = None;
        self.drop_items.clear();
        self.folders = None;
        self.drop_count = 0;
        self.batch = false;
        for l in &mut self.lines {
            if matches!(l.row, Row::Notice(..)) && l.primary == Action::DragCard {
                l.label.clear();
            } else if l.row == Row::Tray {
                l.sub = String::new();
            } else if matches!(l.row, Row::Share | Row::Receive) {
                l.label = String::new();
                l.sub = String::new();
                l.progress = None;
                for (title, action) in &mut l.buttons {
                    if matches!(action, Action::SendToFavorite) {
                        *title = Cow::Borrowed("");
                    }
                }
            }
        }
        if let Some((_, _, l)) = &mut self.card
            && (l.primary == Action::DragCard || l.label.starts_with("Sent "))
        {
            l.label = String::new();
        }
    }
    pub fn focus_index(
        &self,
        previous: &Self,
        layout: crate::transition::Layout,
        index: usize,
    ) -> usize {
        let areas = self.regions(layout);
        let next = index.min(areas.len().saturating_sub(1));
        // An arrow can disappear at either end. Keep keyboard focus on the
        // same action so repeated Enter presses cannot open another folder.
        if previous.focus == Some(index)
            && previous.folders.is_some()
            && let Some(action) = previous.regions(layout).get(index).map(|r| r.action)
            && action.is_folder_item()
        {
            return areas
                .iter()
                .position(|r| r.action == action)
                .or_else(|| areas.iter().position(|r| r.action == Action::Folders))
                .unwrap_or_default();
        }
        if areas
            .get(next)
            .is_some_and(|r| r.action == Action::AcceptFiles)
            && !previous
                .regions(layout)
                .get(index)
                .is_some_and(|r| r.action == Action::AcceptFiles)
        {
            return 0;
        }
        // A stationary keyboard focus must not end up on a different Remove
        // button when scrolling, removing an item or changing other activities.
        if previous.focus == Some(index)
            && let Some(region) = areas.get(next)
            && let Action::Remove(item) = region.action
            && (previous.drop_count != self.drop_count
                || previous.regions(layout).get(index).map(|r| r.action) != Some(region.action))
        {
            return areas
                .iter()
                .position(|r| r.action == Action::File(item))
                .unwrap_or_default();
        }
        next
    }
    pub fn header(&self, left: f32, width: f32) -> impl Iterator<Item = Region> {
        let gap = 8.;
        let count = if self.quick_folders { 3. } else { 2. };
        let w = ((width - 30. - 32.) / count - gap).clamp(0., 80.);
        let button = |action, x, w| Region {
            action,
            x,
            y: 14.,
            w,
            h: 32.,
        };
        let x = left + 15.;
        [
            Some(button(Action::Receive, x, w)),
            Some(button(Action::Timer, x + w + gap, w)),
            self.quick_folders
                .then(|| button(Action::Folders, x + 2. * (w + gap), w)),
            Some(button(Action::Settings, left + width - 47., 32.)),
        ]
        .into_iter()
        .flatten()
    }

    pub fn regions(&self, layout: crate::transition::Layout) -> Vec<Region> {
        let left = layout.left;
        let (w, h, open) = (layout.shell.width, layout.shell.height, layout.shell.open);
        let mut areas = vec![];
        if self.drop_target {
            return areas;
        }
        if self.card.is_none() && self.level.is_none() && open {
            areas.extend(self.header(left, w));
        }
        let mut row = |line: &Line, x: f32, y: f32, width: f32, height: f32| {
            let start = areas.len();
            let mut right = line.buttons_right(x, width);
            for (title, action) in line.buttons.iter().rev() {
                let bw = button_width(title.as_ref(), *action);
                right -= bw;
                areas.push(Region {
                    action: *action,
                    x: right,
                    y: y + (height - 30.) / 2.,
                    w: bw - 3.,
                    h: 30.,
                });
            }
            // Quick actions follow their visual left-to-right order on Tab.
            if matches!(
                areas.get(start).map(|r| r.action),
                Some(Action::CustomTimer | Action::ConfirmTimer | Action::AcceptFiles)
            ) {
                areas[start..].reverse();
            }
            if line.primary != Action::Expand {
                areas.push(Region {
                    action: line.primary,
                    x: x + 6.,
                    y,
                    w: (right - x - 6.).max(0.),
                    h: height,
                });
            }
        };
        if let Some((_, _, l)) = &self.card {
            let c = layout.card;
            row(l, c.x, c.y + layout.dy, c.w, c.h);
        } else {
            for (i, l) in self.lines.iter().enumerate() {
                if open {
                    row(
                        l,
                        left,
                        HEADER_HEIGHT - 2. + i as f32 * ROW_HEIGHT + layout.dy,
                        w,
                        ROW_HEIGHT,
                    )
                } else if l.reveal(w) >= 0.95 {
                    row(l, left, layout.dy, w, h)
                }
            }
            if open && self.has_tray() {
                self.tray_regions(layout, &mut areas);
            }
        }
        if open
            && layout.folders.y >= h
            && let Some(strip) = &self.folders
        {
            areas.extend(strip.regions(layout.folders));
        }
        areas
    }
}
pub fn button_width(title: &str, action: Action) -> f32 {
    if action == Action::EditMinutes {
        77.
    } else if action == Action::BackToPresets {
        61.
    } else if action == Action::ConfirmTimer {
        62.
    } else if matches!(
        action,
        Action::Toggle
            | Action::Pause
            | Action::Next
            | Action::Previous
            | Action::CustomTimer
            | Action::AdjustMinutes(_)
    ) {
        33.
    } else if title.is_empty() {
        36.
    } else {
        (title.chars().count() as f32 * 7. + 20.).max(32.)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn taps_respect_exact_controls_and_safety_boundaries() {
        let header: Vec<_> = View::default().header(0., 320.).collect();
        let button = header[1];
        let target = |x, y| hit(&header, x, y, 100.).map(|v| v.1);
        assert_eq!(target(button.x - 2., 14.), Some(Action::Timer));
        assert_eq!(target(button.x - 7., 14.), Some(Action::Receive));
        assert_eq!(target(button.x, 9.), Some(Action::Timer));
        assert_eq!(target(button.x, 8.), None);
        for action in [Action::AcceptFiles, Action::Open, Action::Remove(1)] {
            let r = Region { action, ..button };
            assert_eq!(hit(&[r], r.x - 1., 22., 100.), None);
            assert_eq!(hit(&[r], r.x + 1., 22., 100.), Some((0, action)));
        }
    }
    #[test]
    fn executable_and_multi_file_receipts_have_show_only() {
        for paths in [
            vec![std::env::current_exe().unwrap()],
            vec!["one.pdf".into(), "two.pdf".into()],
        ] {
            let status = crate::localsend::receive::Status::Done {
                count: paths.len(),
                paths: paths.into(),
            };
            let mut v = View::default();
            v.quick_actions(
                TimerPicker::Closed,
                false,
                &Options::default(),
                Some(&status),
            );
            assert_eq!(v.lines[0].primary, Action::DragReceived);
            assert_eq!(
                v.lines[0]
                    .buttons
                    .iter()
                    .map(|(_, a)| *a)
                    .collect::<Vec<_>>(),
                [Action::ShowReceived, Action::StopReceiving]
            );
        }
    }
    #[test]
    fn active_mic_keeps_the_island_idle_and_expands_to_quick_actions() {
        let options = Options::default();
        for muted in [false, true] {
            let audio = Snapshot {
                mute: Some(muted),
                ..Default::default()
            };
            let render = |open, alert| {
                View::build(Content {
                    audio: &audio,
                    timer: "",
                    paused: false,
                    tray: &[],
                    send_queue: &[],
                    share: None,
                    alert,
                    drag: DropZone::None,
                    open,
                    focus: None,
                    options: &options,
                })
            };
            let compact = render(false, None);
            assert!(compact.is_idle(false));
            let alert = Alert::Microphone(muted);
            let notice = render(false, Some(&alert));
            assert_eq!(alert.duration(&options), u64::from(options.hud));
            assert!(notice.transient);
            assert_eq!(
                notice.lines[0].label,
                if muted { "Mic muted" } else { "Mic live" }
            );
            let layout =
                crate::transition::Scene::default().layout(crate::idle::Motion::default().step(0.));
            assert!(compact.regions(layout).is_empty());
            assert!(notice.regions(layout).is_empty());
            let actions: Vec<_> = controls(&render(true, None))
                .iter()
                .map(|r| r.action)
                .collect();
            assert_eq!(
                actions,
                [
                    Action::Receive,
                    Action::Timer,
                    Action::Folders,
                    Action::Settings,
                    Action::Mute
                ]
            );
        }
    }

    #[test]
    fn triple_activity_and_alert() {
        let o = Options::default();
        let a = Snapshot {
            track: Some(crate::audio::Track {
                title: "Track".into(),
                ..Default::default()
            }),
            mute: Some(true),
            ..Default::default()
        };
        let render = |alert, open| {
            View::build(Content {
                audio: &a,
                timer: "12:00",
                paused: true,
                tray: &[],
                send_queue: &[],
                share: None,
                alert,
                drag: DropZone::None,
                open,
                focus: None,
                options: &o,
            })
        };
        let v = render(None, false);
        assert!(v.bubble.is_none());
        assert_eq!(v.lines[0].label, "Track   ·   12:00");
        assert_eq!(v.lines[0].primary, Action::Expand);
        assert_eq!(render(None, true).lines[0].primary, Action::OpenPlayer);
        assert!(render(Some(&Alert::Done), false).card.is_some());
        assert!(
            render(None, true)
                .lines
                .iter()
                .any(|l| l.label.contains("12:00"))
        );
    }

    #[test]
    fn level_hud_can_follow_a_different_level_on_hover() {
        let a = Alert::Volume(44, false);
        let b = Alert::Brightness(65);
        assert!(a.can_replace_hovered(&b) && b.can_replace_hovered(&a));
        assert!(!b.can_replace_hovered(&Alert::Done));
    }

    fn tray_view(items: &[Item], menu: &mut TrayMenu, open: bool, _available: f32) -> View {
        let mut v = View::build(Content {
            audio: &Snapshot::default(),
            timer: "",
            paused: false,
            tray: items,
            send_queue: &[],
            share: None,
            alert: None,
            drag: DropZone::None,
            open,
            focus: None,
            options: &Options {
                wifi_transfer: false,
                ..Options::default()
            },
        });
        v.fit_tray(menu);
        v
    }
    fn tray_items(n: usize) -> Vec<Item> {
        (0..n)
            .map(|i| Item::File(format!("file-{i}.pdf").into()))
            .collect()
    }
    fn controls(v: &View) -> Vec<Region> {
        let mut m = crate::idle::Motion::default();
        m.reduced = true;
        m.set_open(true);
        m.expanded = v.size(true, &Default::default());
        let layout = crate::transition::Scene::default().layout(m.step(0.));
        v.regions(layout)
    }
    #[test]
    fn idle_width_only_applies_to_the_eyes() {
        let small = Options {
            idle_width: 96,
            ..Options::default()
        };
        let large = Options {
            idle_width: 280,
            ..Options::default()
        };
        let mut view = View::default();
        assert_eq!(view.size(false, &small), (96., 38.));
        assert_eq!(view.size(false, &large), (280., 38.));
        assert_eq!(view.size(true, &small), view.size(true, &large));
        view.drop_target = true;
        assert_eq!(view.size(false, &small), view.size(false, &large));
        view.drop_target = false;
        view.level = Some((Indicator::Brightness, 46));
        assert_eq!(view.size(false, &small), view.size(false, &large));
        view.level = None;
        view.card = Some((282, 58, Line::default()));
        assert_eq!(view.size(false, &small), view.size(false, &large));
        view.card = None;
        for row in [
            Row::Song {
                title_bytes: 0,
                countdown: false,
            },
            Row::Focus,
            Row::Tray,
            Row::Share,
            Row::Label,
        ] {
            view.lines = vec![Line {
                row,
                ..Default::default()
            }];
            assert_eq!(view.size(false, &small), view.size(false, &large));
        }
    }
    #[test]
    fn minute_entry_replaces_default_and_bounds_input() {
        use MinuteEdit::*;
        let mut picker = TimerPicker::Custom {
            minutes: 25,
            replace: true,
        };
        for (edit, expected) in [
            (Digit(7), 7),
            (Digit(3), 73),
            (Digit(1), 731),
            (Digit(5), 731),
            (Erase, 73),
            (Step(1000), 999),
            (Digit(0), 0),
            (Step(-2), 1),
        ] {
            picker.edit(edit);
            assert!(matches!(picker, TimerPicker::Custom {minutes, ..} if minutes == expected));
        }
        let mut v = View::default();
        v.quick_actions(picker, false, &Options::default(), None);
        assert_eq!(controls(&v)[4].action, Action::EditMinutes);
        let mut next = View::default();
        picker.edit(Digit(5));
        next.quick_actions(picker, false, &Options::default(), None);
        assert!(v.same_body(&next));
    }
    #[test]
    fn quick_actions_preserve_tray_and_require_deliberate_accept() {
        use Action::*;
        let items = tray_items(2);
        let base = tray_view(&items, &mut TrayMenu::default(), true, 750.);
        let mut picker = base.clone();
        picker.quick_actions(TimerPicker::Presets, false, &Options::default(), None);
        let controls_before = controls(&picker);
        assert_eq!(
            controls_before
                .iter()
                .take(9)
                .map(|r| r.action)
                .collect::<Vec<_>>(),
            [
                Receive,
                Timer,
                Folders,
                Settings,
                StartTimer(5),
                StartTimer(15),
                StartTimer(25),
                StartTimer(45),
                CustomTimer
            ]
        );
        assert!(controls_before.iter().any(|r| r.action == File(0)));
        let offer = crate::localsend::receive::Status::Offer {
            sender: "Test phone".into(),
            first: "report.pdf".into(),
            ip: std::net::Ipv4Addr::LOCALHOST,
            count: 1,
            total: 1024,
        };
        let mut incoming = base;
        incoming.quick_actions(
            TimerPicker::Closed,
            false,
            &Options::default(),
            Some(&offer),
        );
        let areas = controls(&incoming);
        assert_eq!(areas[4].action, DeclineFiles);
        assert_eq!(areas[5].action, AcceptFiles);
        assert!(areas[4].x + areas[4].w <= areas[5].x);
        let mut m = crate::idle::Motion::default();
        m.reduced = true;
        m.set_open(true);
        let layout = crate::transition::Scene::default().layout(m.step(0.));
        assert_ne!(incoming.focus_index(&picker, layout, 5), 5);
        assert_eq!(incoming.focus_index(&incoming, layout, 5), 5);
        incoming.clear_private_content();
        assert!(
            incoming
                .lines
                .iter()
                .take(2)
                .all(|l| l.label.is_empty() && l.sub.is_empty())
        );
    }

    #[test]
    fn tray_and_media_controls_coexist_on_reopen() {
        let items = tray_items(4);
        let audio = Snapshot {
            track: Some(crate::audio::Track {
                toggle: true,
                seek: true,
                title: "Track".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut v = View::build(Content {
            audio: &audio,
            timer: "",
            paused: false,
            tray: &items,
            send_queue: &[],
            share: None,
            alert: None,
            drag: DropZone::None,
            open: true,
            focus: None,
            options: &Options::default(),
        });
        assert_eq!(v.max_offset(), 120);
        for offset in [0, 120] {
            v.fit_tray(&mut TrayMenu { offset });
            let areas = controls(&v);
            for action in [
                Action::OpenPlayer,
                Action::Toggle,
                Action::Sound,
                Action::StageTray,
                Action::DragTray,
                Action::File(if offset == 0 { 0 } else { 3 }),
            ] {
                let r = areas.iter().find(|r| r.action == action).unwrap();
                assert_eq!(
                    hit(&areas, r.x + r.w * 0.5, r.y + r.h * 0.5, 300.)
                        .unwrap()
                        .1,
                    action
                );
            }
            assert_eq!(
                areas
                    .iter()
                    .filter(|r| matches!(r.action, Action::File(_)))
                    .count(),
                3
            );
        }
    }
    #[test]
    fn tray_pan_preserves_drag_targets_and_clamps_after_removal() {
        let mut items = tray_items(11);
        items.insert(0, Item::Text("Loose note".into()));
        let mut menu = TrayMenu::default();
        let v = tray_view(&items, &mut menu, true, 750.);
        assert_eq!(TrayMenu::files(&items), items[1..]);
        let height = v.size(true, &Default::default()).1 as f32;
        assert_eq!(height, HEADER_HEIGHT + TRAY_HEIGHT);
        let first = controls(&v)
            .into_iter()
            .find(|r| r.action == Action::File(0))
            .unwrap();
        assert!(menu.scroll(30, &v));
        let moved = tray_view(&items, &mut menu, true, 750.);
        assert!(
            controls(&moved)
                .iter()
                .any(|r| r.action == Action::File(0) && r.w < first.w)
        );
        assert!(menu.scroll(2400, &v));
        let last = tray_view(&items, &mut menu, true, 750.);
        assert_eq!(menu.offset, 8 * 120);
        assert!(!menu.scroll(1, &last));
        let areas = controls(&last);
        for i in 8..12 {
            for action in [Action::File(i), Action::Remove(i)] {
                let r = areas.iter().find(|r| r.action == action).unwrap();
                assert_eq!(
                    hit(&areas, r.x + r.w / 2., r.y + r.h / 2., height)
                        .unwrap()
                        .1,
                    action
                );
            }
        }
        menu.remove(&mut items, 11);
        let after = tray_view(&items, &mut menu, true, 750.);
        assert_eq!(menu.offset, 7 * 120);
        assert_eq!(
            after.size(true, &Default::default()),
            v.size(true, &Default::default())
        );
        assert!(menu.scroll(-2400, &after));
        assert_eq!(menu.offset, 0);
    }
    #[test]
    fn quick_folders_reserve_space_and_keep_keyboard_focus_on_the_arrow() {
        let items = tray_items(12);
        let mut menu = TrayMenu::default();
        let mut v = tray_view(&items, &mut menu, true, 315.);
        let mut options = Options::default();
        for path in [r"C:\One", r"C:\Two", r"C:\Three", r"C:\Four"] {
            options.pin_folder(path.into());
        }
        v.folders = Some(FolderStrip::new(&options, 0));
        v.fit_tray(&mut menu);
        assert_eq!(v.columns(), 4);
        let mut motion = crate::idle::Motion::default();
        motion.reduced = true;
        motion.set_open(true);
        motion.expanded = v.size(true, &options);
        let mut scene = crate::transition::Scene::default();
        scene.update(v.clone(), &motion, false);
        let layout = scene.layout(motion.step(0.));
        assert!(layout.height <= 315.);
        let index = v
            .regions(layout)
            .iter()
            .position(|r| r.action == Action::ScrollFolders(1))
            .unwrap();
        v.focus = Some(index);
        let mut next = v.clone();
        next.folders = Some(FolderStrip::new(&options, 1));
        let new_index = next.focus_index(&v, layout, index);
        assert_eq!(
            next.regions(layout)[new_index].action,
            Action::ScrollFolders(1)
        );
        next.focus = Some(new_index);
        let mut last = next.clone();
        last.folders = Some(FolderStrip::new(&options, 2));
        let end = last.focus_index(&next, layout, new_index);
        assert_eq!(last.regions(layout)[end].action, Action::Folders);
    }
    #[test]
    fn shifting_rows_never_retarget_keyboard_removal() {
        let mut menu = TrayMenu::default();
        let mut items = tray_items(6);
        let mut v = tray_view(&items, &mut menu, true, 200.);
        let mut m = crate::idle::Motion::default();
        m.set_open(true);
        m.reduced = true;
        m.expanded = v.size(true, &Options::default());
        let layout = crate::transition::Scene::default().layout(m.step(0.));
        let remove = controls(&v)
            .iter()
            .position(|r| r.action == Action::Remove(1))
            .unwrap();
        v.focus = Some(remove);
        assert_eq!(v.focus_index(&v, layout, remove), remove);
        assert!(menu.scroll(120, &v));
        let mut scrolled = tray_view(&items, &mut menu, true, 200.);
        let index = scrolled.focus_index(&v, layout, remove);
        assert_eq!(controls(&scrolled)[index].action, Action::File(2));
        scrolled.focus = Some(remove);
        menu.remove(&mut items, 2);
        let after = tray_view(&items, &mut menu, true, 200.);
        let index = after.focus_index(&scrolled, layout, remove);
        assert_eq!(controls(&after)[index].action, Action::File(2));
        assert_eq!(after.focus_index(&after, layout, remove), remove);
    }
    #[test]
    fn private_tray_labels_are_not_retained_on_dismissal() {
        let items = vec![Item::Text("first".into()), Item::Text("second".into())];
        let mut menu = TrayMenu::default();
        let mut v = tray_view(&items, &mut menu, true, 750.);
        v.clear_private_content();
        assert!(v.lines[0].sub.is_empty() && v.drop_items.is_empty());
        let name = item_name("Résumé-2026-12-29-final-🟢.pdf", 16);
        assert!(name.starts_with("Résumé") && name.ends_with("🟢.pdf"));
        assert_eq!(name.chars().count(), 16);
    }
    #[test]
    fn first_drop_frame_offers_saved_phone_before_discovery_replies() {
        let items = tray_items(1);
        let mut options = Options::default();
        let mut snap = ShareSnapshot {
            state: ShareState::Discovering,
            ..Default::default()
        };
        let build = |options: &Options, snap: &ShareSnapshot| {
            View::build(Content {
                audio: &Snapshot::default(),
                timer: "",
                paused: false,
                tray: &[],
                send_queue: &items,
                share: Some(snap),
                alert: None,
                drag: DropZone::None,
                open: true,
                focus: None,
                options,
            })
        };
        let looking = build(&options, &snap);
        assert_eq!(looking.lines[0].sub, "Looking on Wi-Fi…");
        assert!(
            controls(&looking)
                .iter()
                .any(|r| r.action == Action::RefreshPeers)
        );
        assert!(
            controls(&looking)
                .iter()
                .any(|r| r.action == Action::ClearSend)
        );

        options.favorite_peer = Some(crate::prefs::SavedPeer {
            alias: "Island AAAAAA".into(),
            ip: "192.168.1.20".into(),
            port: 53318,
            https: true,
            fingerprint: "A".repeat(64),
        });
        let mut saved = build(&options, &snap);
        assert_eq!(saved.lines[0].sub, "Saved phone");
        assert!(
            controls(&saved)
                .iter()
                .any(|r| r.action == Action::SendToFavorite)
        );
        saved.clear_private_content();
        assert!(saved.lines[0].buttons[0].0.is_empty());

        let mut phone = snap.favorite_target(&options).unwrap();
        let mut other = phone.clone();
        other.alias = "Other".into();
        other.ip = "192.168.1.21".parse().unwrap();
        other.fingerprint = "B".repeat(64);
        other.last_seen_ms = 10;
        let favorite_x = |v: &View| {
            controls(v)
                .into_iter()
                .find(|r| r.action == Action::SendToFavorite)
                .unwrap()
                .x
        };
        let x = favorite_x(&build(&options, &snap));
        snap.peers.push(other);
        assert_eq!(favorite_x(&build(&options, &snap)), x);
        phone.ip = "192.168.1.22".parse().unwrap();
        phone.last_seen_ms = 20;
        snap.peers.push(phone.clone());
        let live = build(&options, &snap);
        assert_eq!(favorite_x(&live), x);
        assert!(live.lines[0].sub.is_empty());
        assert_eq!(snap.favorite_target(&options), Some(phone));
        let buttons = controls(&live);
        assert_eq!(
            buttons
                .iter()
                .filter(|r| r.action == Action::SendToFavorite)
                .count(),
            1
        );
        assert!(!snap.peers[0].paired_with(&options));
        assert!(snap.peers[1].paired_with(&options));
    }

    #[test]
    fn share_row_shows_phones_progress_and_scrubs_private_content() {
        let o = Options::default();
        let items = tray_items(1);
        let snap = ShareSnapshot {
            peers: vec![crate::localsend::Peer {
                alias: "Pixel 8".into(),
                ip: std::net::Ipv4Addr::new(192, 168, 1, 20),
                port: 53317,
                https: true,
                fingerprint: "A".repeat(64),
                model: "Pixel".into(),
                last_seen_ms: 0,
            }],
            state: ShareState::Idle,
            discovered_favorite: None,
            last_error: None,
        };
        let v = View::build(Content {
            audio: &Snapshot::default(),
            timer: "",
            paused: false,
            tray: &[],
            send_queue: &items,
            share: Some(&snap),
            alert: None,
            drag: DropZone::None,
            open: true,
            focus: None,
            options: &o,
        });
        assert!(v.lines.iter().any(|l| l.row == Row::Share));
        assert!(
            !controls(&v)
                .iter()
                .any(|r| r.action == Action::SendToFavorite)
        );
        // Dropping into File tray alone must NOT show the LocalSend row.
        let tray_only = View::build(Content {
            audio: &Snapshot::default(),
            timer: "",
            paused: false,
            tray: &items,
            send_queue: &[],
            share: Some(&snap),
            alert: None,
            drag: DropZone::None,
            open: true,
            focus: None,
            options: &o,
        });
        assert!(!tray_only.lines.iter().any(|l| l.row == Row::Share));
        // Split drop target shows both destinations when wifi_transfer is enabled.
        let split = View::build(Content {
            audio: &Snapshot::default(),
            timer: "",
            paused: false,
            tray: &[],
            send_queue: &[],
            share: None,
            alert: None,
            drag: DropZone::Send,
            open: false,
            focus: None,
            options: &o,
        });
        assert!(split.drop_target && split.split_drop && split.drop_zone == DropZone::Send);
        assert_eq!(split.size(false, &Default::default()), (390., 132.));
        let sending = ShareSnapshot {
            peers: snap.peers.clone(),
            state: ShareState::Sending {
                alias: "Pixel 8".into(),
                file_name: "secret.pdf".into(),
                index: 1,
                total: 1,
                sent_bytes: 50,
                total_bytes: 100,
            },
            discovered_favorite: None,
            last_error: None,
        };
        let mut compact = View::build(Content {
            audio: &Snapshot::default(),
            timer: "",
            paused: false,
            tray: &[],
            send_queue: &items,
            share: Some(&sending),
            alert: None,
            drag: DropZone::None,
            open: false,
            focus: None,
            options: &o,
        });
        assert_eq!(compact.size(false, &Default::default()), (216., 42.));
        assert_eq!(compact.lines[0].progress, Some(0.5));
        compact.clear_private_content();
        assert!(compact.lines[0].label.is_empty() && compact.lines[0].progress.is_none());
    }

    #[test]
    fn unpaired_send_points_to_phone_settings() {
        let options = Options::default();
        let v = View::build(Content {
            audio: &Snapshot::default(),
            timer: "",
            paused: false,
            tray: &[],
            send_queue: &[],
            share: None,
            alert: Some(&Alert::PhoneNeeded),
            drag: DropZone::None,
            open: false,
            focus: None,
            options: &options,
        });
        let (_, _, line) = v.card.expect("missing phone connection prompt");
        assert_eq!(line.label, "Connect the phone app first");
        assert_eq!(line.primary, Action::PhoneSettings);
        assert!(line.sub.contains("Phone connection"));
    }

    #[test]
    fn share_error_card_shows_title_detail_and_longer_duration() {
        let o = Options::default();
        let err_msg = "Cert fingerprint mismatch (exp AAAAAAAA…, got BBBBBBBB…)";
        let alert = Alert::ShareError(err_msg.into());
        assert_eq!(alert.duration(&o), 6000);
        let v = View::build(Content {
            audio: &Snapshot::default(),
            timer: "",
            paused: false,
            tray: &[],
            send_queue: &[],
            share: None,
            alert: Some(&alert),
            drag: DropZone::None,
            open: false,
            focus: None,
            options: &o,
        });
        let (w, h, line) = v.card.expect("ShareError must render card");
        assert_eq!((w, h), (368, 68));
        assert_eq!(line.label, "Send failed");
        assert_eq!(line.sub, err_msg);
        // Expanded share row also displays last_error even when peers exist.
        let snap = ShareSnapshot {
            peers: vec![crate::localsend::Peer {
                alias: "Pixel 8".into(),
                ip: std::net::Ipv4Addr::new(192, 168, 1, 20),
                port: 53317,
                https: true,
                fingerprint: "A".repeat(64),
                model: "Pixel".into(),
                last_seen_ms: 0,
            }],
            state: ShareState::Idle,
            discovered_favorite: None,
            last_error: Some(err_msg.into()),
        };
        let expanded = View::build(Content {
            audio: &Snapshot::default(),
            timer: "",
            paused: false,
            tray: &[],
            send_queue: &tray_items(1),
            share: Some(&snap),
            alert: None,
            drag: DropZone::None,
            open: true,
            focus: None,
            options: &o,
        });
        let share_line = expanded.lines.iter().find(|l| l.row == Row::Share).unwrap();
        assert!(share_line.sub.contains("Cert fingerprint mismatch"));
    }
}
