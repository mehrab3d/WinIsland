//! Native controls keep their keyboard and accessibility behavior.
//! Direct2D paints the panel and native control surfaces at the display DPI.
mod picker;
use crate::eyes::{EyeStyle, Eyes};
mod style;
pub mod update;
use crate::accent::{Accent, PRESETS};
use crate::{
    audio::Snapshot,
    idle::Position,
    prefs::{DEFAULT_IDLE_WIDTH, IdleDisplay, Options, Reduced, TOP_RADII, login},
};
use std::cell::{Cell, RefCell};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForSystem,
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};
use winisland::SpringPreset;
pub const OPEN: usize = 112;
pub const ACTION_MESSAGE: u32 = WM_APP + 30;
pub const OPEN_MESSAGE: u32 = WM_APP + 31;
pub const CLOSE: usize = 390;
pub const RESET: usize = 391;
pub const RESET_ALL: usize = 392;
const NAV: usize = 400;
const CLASS: PCWSTR = w!("WinIsland.Companion.Settings.v2");
pub const POSITION: usize = 500;
pub const FLOATING: usize = 501;
pub const EDGE_ONLY: usize = 564;
pub const HIDE_ISLAND: usize = 565;
pub const ACTIVATION: usize = 502;
pub const DELAY: usize = 503;
pub const HOLD: usize = 504;
pub const SHORTCUT: usize = 505;
pub const LOGIN: usize = 506;
pub const HIDE_FULL: usize = 507;
pub const VECTOR: usize = 508;
pub const EILIK: usize = 509;
pub const IDLE_WIDTH: usize = 510;
const MATCH_ACCENT: usize = 511;
const EYE_COLOR: usize = 512;
const REPLACE_HUD: usize = 513;
pub const RADIUS: usize = 514;
pub const WIDTH: usize = 515;
pub const PRESET: usize = 516;
pub const CUSTOM: usize = 517;
pub const STIFFNESS: usize = 518;
pub const DAMPING: usize = 519;
pub const REDUCED: usize = 520;
pub const FEATURES_MUSIC: usize = 521;
pub const FEATURES_INDICATORS: usize = 522;
pub const FEATURES_TRAY: usize = 523;
pub const FEATURES_CLIPBOARD: usize = 524;
pub const FEATURES_MICROPHONE: usize = 525;
pub const FEATURES_DOWNLOADS: usize = 526;
pub const FEATURES_FOCUS: usize = 527;
pub const TRANSPORT: usize = 528;
pub const EQUALIZER: usize = 529;
pub const WHEEL: usize = 530;
pub const SOUND: usize = 531;
pub const VOLUME: usize = 532;
pub const BRIGHTNESS: usize = 533;
pub const CAPS: usize = 534;
pub const HUD: usize = 535;
pub const FILES: usize = 536;
pub const TEXT: usize = 537;
pub const IMAGES: usize = 538;
pub const LIMIT: usize = 539;
pub const EXPIRY: usize = 540;
pub const CLEAR: usize = 541;
pub const PRIVATE: usize = 542;
pub const LINKS: usize = 543;
pub const JSON: usize = 544;
pub const OCR: usize = 545;
pub const DEVICE: usize = 546;
pub const MIC_KEY: usize = 547;
pub const MUTE: usize = 548;
pub const FOLDER: usize = 549;
pub const NAMES: usize = 550;
pub const OPEN_FILE: usize = 551;
pub const COUNTDOWN: usize = 552;
pub const MINUTES: usize = 553;
pub const START: usize = 554;
pub const CANCEL: usize = 555;
pub const DIAL: usize = 556;
pub const TONE: usize = 557;
pub const CHARGER: usize = 558;
pub const HEADPHONES: usize = 559;
pub const WIFI_TRANSFER: usize = 560;
pub const WIFI_PASSIVE: usize = 561;
pub const WIFI_ALIAS: usize = 562;
pub const WIFI_AUTO: usize = 563;
const SWATCH: usize = 570;
const PICK: usize = SWATCH + PRESETS.len();
const FIELD: usize = 580;
const HUE: usize = 581;
const HEX: usize = 582;
const DISCARD: usize = 583;
const APPLY: usize = 584;
pub fn is_color(id: usize) -> bool {
    (SWATCH..PICK).contains(&id) || matches!(id, APPLY | MATCH_ACCENT)
}
pub const PHONE: usize = 566;
pub const FORGET_PHONE: usize = 567;
const IDLE_DISPLAY: usize = 568;
pub const RECEIVE_FOLDER: usize = 569;
const DEFAULT_RECEIVE_FOLDER: usize = 585;
const QUICK_FOLDERS: usize = 586;
const TOP_RADIUS: usize = 587;
const DISPLAYS: [IdleDisplay; 3] = [
    IdleDisplay::Eyes,
    IdleDisplay::ClockBattery,
    IdleDisplay::Both,
];
pub const PHONE_PAGE: usize = NAV + 11;
const PAGES: [(&str, &str); 12] = [
    ("General", "\u{E713}"),
    ("Appearance", "\u{E771}"),
    ("Motion", "\u{E9D9}"),
    ("Features", "\u{E81E}"),
    ("Music", "\u{E8D6}"),
    ("Indicators", "\u{E767}"),
    ("File tray", "\u{E7B8}"),
    ("Clipboard", "\u{E77F}"),
    ("Microphone", "\u{E720}"),
    ("Downloads", "\u{E896}"),
    ("Focus and power", "\u{E916}"),
    ("Phone connection", "\u{E8EA}"),
];
#[derive(Default, Clone)]
pub struct Model {
    pub audio: Snapshot,
    pub hotkey: bool,
    pub mic_key: bool,
    pub timer: String,
    pub paused: bool,
    pub folder: String,
    pub count: String,
    pub share_status: String,
}
#[derive(Clone, PartialEq, Default)]
struct Row {
    id: usize,
    label: String,
    hint: String,
    value: String,
    checked: Option<bool>,
    choices: Vec<String>,
    enabled: bool,
}
impl Row {
    fn action(id: usize, label: &str, hint: &str, value: &str, enabled: bool) -> Self {
        Self {
            id,
            label: label.into(),
            hint: hint.into(),
            value: value.into(),
            enabled,
            ..Self::default()
        }
    }
    fn toggle(id: usize, label: &str, hint: &str, on: bool, enabled: bool) -> Self {
        Self {
            checked: Some(on),
            ..Self::action(id, label, hint, "", enabled)
        }
    }
    fn choice(id: usize, label: &str, hint: &str, v: &[&str], index: usize, enabled: bool) -> Self {
        Self {
            choices: v.iter().map(|s| s.to_string()).collect(),
            ..Self::action(id, label, hint, v[index], enabled)
        }
    }
    fn name(&self) -> String {
        [&self.label, &self.value, &self.hint]
            .into_iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    }
}
fn rows(page: usize, o: &Options, m: &Model) -> Vec<Row> {
    let mut list = match page {
        0 => vec![
            Row::choice(
                POSITION,
                "Screen position",
                "",
                &["Top left", "Top center", "Top right"],
                [Position::Left, Position::Center, Position::Right]
                    .iter()
                    .position(|v| *v == o.position)
                    .unwrap_or(0),
                true,
            ),
            Row::toggle(
                FLOATING,
                "Floating pill",
                if crate::shell::original_bounds().is_some() {
                    "Float below the other WinIsland when the two overlap."
                } else {
                    "Leave a little space above the island."
                },
                o.floating,
                true,
            ),
            Row::toggle(
                EDGE_ONLY,
                "Auto-hide island",
                "Reveal at the top edge or briefly for alerts and indicators.",
                o.edge_only,
                !o.hidden,
            ),
            Row::toggle(
                HIDE_ISLAND,
                "Hide island completely",
                "Turn this off here or choose Show WinIsland in the system tray.",
                o.hidden,
                true,
            ),
            Row::choice(
                ACTIVATION,
                "Expand on",
                "",
                &["Click or pull", "Hover or click", "Keyboard only"],
                [0, 1, 2]
                    .iter()
                    .position(|v| *v == o.activation)
                    .unwrap_or(0),
                true,
            ),
            Row::choice(
                DELAY,
                "Collapse delay",
                "",
                &[
                    "0 ms", "100 ms", "250 ms", "400 ms", "600 ms", "1000 ms", "1400 ms",
                ],
                [0, 100, 250, 400, 600, 1000, 1400]
                    .iter()
                    .position(|v| *v == o.delay)
                    .unwrap_or(0),
                true,
            ),
            Row::toggle(HOLD, "Keep open with keyboard focus", "", o.hold, true),
            Row::choice(
                SHORTCUT,
                "Keyboard shortcut",
                if m.hotkey {
                    ""
                } else {
                    "Shortcut in use. Choose another."
                },
                &["Ctrl + Alt + Space", "Ctrl + Alt + I", "Ctrl + Alt + N"],
                [0, 1, 2].iter().position(|v| *v == o.shortcut).unwrap_or(0),
                true,
            ),
            Row::toggle(LOGIN, "Launch at login", "", login(), true),
            Row::toggle(
                HIDE_FULL,
                "Hide over fullscreen apps",
                "",
                o.hide_full,
                true,
            ),
        ],
        1 => vec![
            Row::choice(
                IDLE_DISPLAY,
                "Idle display",
                "Both puts the eyes between the clock and battery.",
                &["Eyes", "Clock & battery", "Both"],
                DISPLAYS
                    .iter()
                    .position(|mode| *mode == o.idle_display)
                    .unwrap_or(0),
                true,
            ),
            Row::toggle(
                VECTOR,
                "Vector",
                "Rounded rectangles",
                o.eye_style == EyeStyle::Vector,
                true,
            ),
            Row::toggle(
                EILIK,
                "Eilik",
                "Soft ovals",
                o.eye_style == EyeStyle::Eilik,
                true,
            ),
            Row::toggle(MATCH_ACCENT, "Match accent", "", o.match_accent, true),
            Row::action(
                EYE_COLOR,
                "Eye color",
                "",
                &format!(
                    "#{:06X}",
                    if o.match_accent {
                        o.accent.selected().1
                    } else {
                        o.eye_color
                    }
                ),
                !o.match_accent,
            ),
            {
                let mut row = Row::action(
                    TOP_RADIUS,
                    "Top edge radius",
                    "",
                    &format!("{} px", o.top_radius),
                    true,
                );
                row.choices = TOP_RADII.iter().map(|n| format!("{n} px")).collect();
                row
            },
            Row::choice(
                RADIUS,
                "Corner radius",
                "",
                &["10 px", "14 px", "18 px", "20 px", "22 px"],
                [10, 14, 18, 20, 22]
                    .iter()
                    .position(|v| *v == o.radius)
                    .unwrap_or(0),
                true,
            ),
            {
                let mut row = Row::action(
                    IDLE_WIDTH,
                    "Idle width",
                    "",
                    &format!("{} px", o.display_width()),
                    true,
                );
                row.choices = o.idle_widths().iter().map(|n| format!("{n} px")).collect();
                row
            },
            Row::choice(
                WIDTH,
                "Expanded width",
                "",
                &["300 px", "328 px", "350 px", "380 px"],
                [300, 328, 350, 380]
                    .iter()
                    .position(|v| *v == o.width)
                    .unwrap_or(0),
                true,
            ),
        ],
        2 => vec![
            Row::choice(
                PRESET,
                "Bounce",
                "",
                &["Smooth", "Default", "Jelly"],
                [
                    SpringPreset::Smooth,
                    SpringPreset::Default,
                    SpringPreset::Jelly,
                ]
                .iter()
                .position(|v| *v == o.preset)
                .unwrap_or(0),
                true,
            ),
            Row::toggle(CUSTOM, "Custom spring", "", o.custom, true),
            Row::choice(
                STIFFNESS,
                "Spring stiffness",
                "",
                &["240", "290", "330", "360", "400", "440", "480"],
                [240, 290, 330, 360, 400, 440, 480]
                    .iter()
                    .position(|v| *v == o.stiffness)
                    .unwrap_or(0),
                o.custom,
            ),
            Row::choice(
                DAMPING,
                "Damping",
                "",
                &["11", "13", "16", "19", "25", "30", "37", "42"],
                [11, 13, 16, 19, 25, 30, 37, 42]
                    .iter()
                    .position(|v| *v == o.damping)
                    .unwrap_or(0),
                o.custom,
            ),
            Row::choice(
                REDUCED,
                "Reduced motion",
                "",
                &["Follow Windows", "On", "Off"],
                [Reduced::System, Reduced::On, Reduced::Off]
                    .iter()
                    .position(|v| *v == o.reduced)
                    .unwrap_or(0),
                true,
            ),
        ],
        3 => vec![
            Row::toggle(
                FEATURES_MUSIC,
                "Music and output",
                "Use Windows media sessions and playback devices.",
                o.features.music,
                true,
            ),
            Row::toggle(
                FEATURES_INDICATORS,
                "System indicators",
                "Show volume, brightness and Caps Lock changes.",
                o.features.indicators,
                true,
            ),
            Row::toggle(
                FEATURES_TRAY,
                "File tray",
                "Hold items you drop on the island.",
                o.features.tray,
                true,
            ),
            Row::toggle(
                QUICK_FOLDERS,
                "Quick Folders",
                "Pin folders with + and right-click a shortcut to unpin it.",
                o.features.quick_folders,
                true,
            ),
            Row::toggle(
                FEATURES_CLIPBOARD,
                "Clipboard",
                "Read new copies locally. Nothing is saved or sent.",
                o.features.clipboard,
                true,
            ),
            Row::toggle(
                FEATURES_MICROPHONE,
                "Microphone",
                "Check capture activity and mute state without recording.",
                o.features.microphone,
                true,
            ),
            Row::toggle(
                FEATURES_DOWNLOADS,
                "Downloads",
                "Watch the selected folder for completed files.",
                o.features.downloads,
                true,
            ),
            Row::toggle(
                FEATURES_FOCUS,
                "Focus and power",
                "Run timers and show connection alerts.",
                o.features.focus,
                true,
            ),
        ],
        4 => vec![
            Row::toggle(
                FEATURES_MUSIC,
                "Music and output",
                "Use your current Windows media session.",
                o.features.music,
                true,
            ),
            Row::action(
                TRANSPORT,
                "Playback",
                m.audio.track.as_ref().map(|t| t.title.as_str()).unwrap_or(
                    if m.audio.media_available {
                        "No active session"
                    } else {
                        "No session available"
                    },
                ),
                if m.audio.track.as_ref().is_some_and(|t| t.playing) {
                    "Pause"
                } else {
                    "Play"
                },
                o.features.music && (m.audio.track.as_ref().is_some_and(|t| t.toggle)),
            ),
            Row::toggle(
                EQUALIZER,
                "Show equalizer",
                "",
                o.equalizer,
                o.features.music,
            ),
            Row::choice(
                WHEEL,
                "Volume per scroll step",
                "",
                &["Off", "1%", "2%", "3%", "5%", "10%"],
                [0, 1, 2, 3, 5, 10]
                    .iter()
                    .position(|v| *v == o.wheel)
                    .unwrap_or(0),
                o.features.music,
            ),
            Row::action(
                SOUND,
                "Audio output",
                if m.audio.output.is_empty() {
                    "Choose an output in Windows"
                } else {
                    &m.audio.output
                },
                "Sound settings",
                o.features.music,
            ),
        ],
        5 => vec![
            Row::toggle(
                FEATURES_INDICATORS,
                "System indicators",
                "",
                o.features.indicators,
                true,
            ),
            Row::toggle(VOLUME, "Master volume", "", o.volume, o.features.indicators),
            Row::toggle(
                BRIGHTNESS,
                "Screen brightness",
                "On displays that send Windows brightness changes.",
                o.brightness,
                o.features.indicators,
            ),
            Row::toggle(
                REPLACE_HUD,
                "Hide Windows pop-ups",
                "Show volume and brightness in WinIsland only.",
                o.replace_hud,
                o.features.indicators && (o.volume || o.brightness),
            ),
            Row::toggle(
                CAPS,
                "Caps Lock",
                "Only the toggle state is used.",
                o.caps,
                o.features.indicators,
            ),
            Row::choice(
                HUD,
                "Duration",
                "",
                &[
                    "800 ms", "1000 ms", "1400 ms", "2000 ms", "3000 ms", "5000 ms",
                ],
                [800, 1000, 1400, 2000, 3000, 5000]
                    .iter()
                    .position(|v| *v == o.hud)
                    .unwrap_or(0),
                o.features.indicators,
            ),
        ],
        6 => vec![
            Row::toggle(
                FEATURES_TRAY,
                "File tray",
                "Drag a tile for one file or the tray title for all files.",
                o.features.tray,
                true,
            ),
            Row::toggle(
                FILES,
                "Files and folders",
                "Originals remain in place.",
                o.files,
                o.features.tray,
            ),
            Row::toggle(TEXT, "Selected text", "", o.text, o.features.tray),
            Row::toggle(IMAGES, "Images", "", o.images, o.features.tray),
            Row::choice(
                LIMIT,
                "Item limit",
                "",
                &[
                    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12",
                ],
                [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
                    .iter()
                    .position(|v| *v == o.limit)
                    .unwrap_or(0),
                o.features.tray,
            ),
            Row::choice(
                EXPIRY,
                "Remove after",
                "",
                &["Never", "1 minute", "5 minutes", "15 minutes", "1 hour"],
                [0, 60, 300, 900, 3600]
                    .iter()
                    .position(|v| *v == o.expiry)
                    .unwrap_or(0),
                o.features.tray,
            ),
            Row::action(
                CLEAR,
                "Held items",
                &m.count,
                "Clear tray",
                o.features.tray && (m.count != "Empty"),
            ),
            Row::toggle(
                WIFI_TRANSFER,
                "Send and receive over Wi-Fi",
                &m.share_status,
                o.wifi_transfer,
                o.features.tray,
            ),
            Row::action(
                PHONE,
                "Phone connection",
                "Get the Android app or pair a phone.",
                "Show QR",
                true,
            ),
        ],
        11 => vec![
            Row::action(
                PHONE,
                "Pair phone",
                "Download the Android app and scan your PC code.",
                "Show QR",
                true,
            ),
            Row::action(
                FORGET_PHONE,
                "Paired phone",
                crate::localsend::paired_phone(o)
                    .map(|p| p.alias.as_str())
                    .unwrap_or("No phone paired"),
                "Disconnect",
                crate::localsend::paired_phone(o).is_some(),
            ),
            Row::toggle(
                WIFI_TRANSFER,
                "Send and receive over Wi-Fi",
                &m.share_status,
                o.wifi_transfer,
                o.features.tray,
            ),
            Row::toggle(
                WIFI_AUTO,
                "Auto-receive from paired phone",
                "Save files from your paired phone without asking.",
                o.wifi_auto,
                o.features.tray && o.wifi_transfer,
            ),
            Row::toggle(
                WIFI_PASSIVE,
                "Find phone in the background",
                "Keep listening for a paired phone on your network.",
                o.wifi_passive,
                o.features.tray && o.wifi_transfer,
            ),
            Row::choice(
                WIFI_ALIAS,
                "PC name on phone",
                "",
                &["WinIsland PC", "Windows PC", "My PC", "Laptop"],
                ["WinIsland PC", "Windows PC", "My PC", "Laptop"]
                    .iter()
                    .position(|v| *v == o.wifi_alias)
                    .unwrap_or(0),
                o.features.tray && o.wifi_transfer,
            ),
            Row::action(
                RECEIVE_FOLDER,
                "Save received files to",
                &if o.receive_folder.as_os_str().is_empty() {
                    "Downloads / WinIsland".into()
                } else {
                    o.receive_folder.display().to_string()
                },
                "Choose folder",
                true,
            ),
            Row::action(
                DEFAULT_RECEIVE_FOLDER,
                "Use Downloads / WinIsland",
                "",
                "Restore default",
                !o.receive_folder.as_os_str().is_empty(),
            ),
        ],
        7 => vec![
            Row::toggle(
                FEATURES_CLIPBOARD,
                "Monitor clipboard",
                "Read new copies on this device. No history or uploads.",
                o.features.clipboard,
                true,
            ),
            Row::toggle(
                PRIVATE,
                "Hide image previews",
                "",
                o.private,
                o.features.clipboard,
            ),
            Row::toggle(
                LINKS,
                "Clean links",
                "Preview tracking parameters before removing them.",
                o.links,
                o.features.clipboard,
            ),
            Row::toggle(
                JSON,
                "Format JSON",
                "Review the result before replacing copied text.",
                o.json,
                o.features.clipboard,
            ),
            Row::action(
                OCR,
                "Copy text from images",
                "Windows OCR requires a packaged app.",
                "Unavailable",
                false,
            ),
        ],
        8 => vec![
            Row::toggle(
                FEATURES_MICROPHONE,
                "Microphone",
                "Read active sessions and mute state. No audio is recorded.",
                o.features.microphone,
                true,
            ),
            Row::action(
                DEVICE,
                "Input device",
                if m.audio.inputs.is_empty() {
                    "No available input"
                } else {
                    "Select the microphone to control."
                },
                m.audio
                    .selected
                    .map(|i| m.audio.inputs[i].1.as_str())
                    .unwrap_or("Choose input"),
                o.features.microphone && (!m.audio.inputs.is_empty()),
            ),
            Row::toggle(
                MIC_KEY,
                "Ctrl + Shift + M",
                if o.mic_key && !m.mic_key {
                    "Shortcut is already in use."
                } else {
                    "Toggle mute while this input is active."
                },
                o.mic_key,
                o.features.microphone,
            ),
            Row::action(
                MUTE,
                "Device mute",
                if m.audio.mute.is_some() {
                    "Applies to all apps using this microphone."
                } else {
                    "No active capture"
                },
                if m.audio.mute == Some(true) {
                    "Unmute"
                } else {
                    "Mute"
                },
                o.features.microphone && (m.audio.mute.is_some()),
            ),
        ],
        9 => vec![
            Row::toggle(
                FEATURES_DOWNLOADS,
                "Completed downloads",
                "Watch for finished files on this device.",
                o.features.downloads,
                true,
            ),
            Row::action(
                FOLDER,
                "Watch folder",
                &m.folder,
                "Choose folder",
                o.features.downloads,
            ),
            Row::toggle(NAMES, "Show filename", "", o.names, o.features.downloads),
            Row::toggle(
                OPEN_FILE,
                "Show Open file action",
                "Open supported documents only when you click Open.",
                o.open_file,
                o.features.downloads,
            ),
        ],
        10 => vec![
            Row::toggle(
                FEATURES_FOCUS,
                "Focus and power",
                "",
                o.features.focus,
                true,
            ),
            Row::toggle(COUNTDOWN, "Focus timer", "", o.countdown, o.features.focus),
            Row::choice(
                MINUTES,
                "Duration",
                "",
                &["5 min", "15 min", "25 min", "45 min"],
                [5, 15, 25, 45]
                    .iter()
                    .position(|v| *v == o.minutes)
                    .unwrap_or(0),
                o.features.focus,
            ),
            Row::action(
                START,
                "Focus session",
                if m.timer.is_empty() {
                    "Ready"
                } else {
                    &m.timer
                },
                if m.timer.is_empty() {
                    "Start"
                } else if m.paused {
                    "Resume"
                } else {
                    "Pause"
                },
                o.features.focus && (o.countdown),
            ),
            Row::action(
                CANCEL,
                "End session",
                "",
                "Cancel timer",
                o.features.focus && (!m.timer.is_empty()),
            ),
            Row::toggle(DIAL, "Alt + scroll to start", "", o.dial, o.features.focus),
            Row::toggle(TONE, "Completion tone", "", o.tone, o.features.focus),
            Row::toggle(CHARGER, "Charger alerts", "", o.charger, o.features.focus),
            Row::toggle(
                HEADPHONES,
                "Headphone connection alerts",
                "",
                o.headphones,
                o.features.focus,
            ),
        ],
        _ => vec![],
    };
    if let Some(input) = list.iter_mut().find(|r| r.id == DEVICE) {
        input.choices = m.audio.inputs.iter().map(|d| d.1.clone()).collect();
    }
    list
}
pub fn change(page: usize, id: usize, index: usize, o: &mut Options) {
    let d = Options::default();
    match id {
        RESET_ALL => *o = d,
        RESET => match page {
            0 => {
                o.position = d.position;
                o.floating = d.floating;
                o.edge_only = d.edge_only;
                o.hidden = d.hidden;
                o.activation = d.activation;
                o.delay = d.delay;
                o.hold = d.hold;
                o.shortcut = d.shortcut;
                o.hide_full = d.hide_full;
            }
            1 => {
                o.accent = d.accent;
                o.idle_display = d.idle_display;
                o.eye_style = d.eye_style;
                o.eye_color = d.eye_color;
                o.match_accent = d.match_accent;
                o.idle_width = d.idle_width;
                o.radius = d.radius;
                o.top_radius = d.top_radius;
                o.width = d.width;
            }
            2 => {
                o.preset = d.preset;
                o.custom = d.custom;
                o.stiffness = d.stiffness;
                o.damping = d.damping;
                o.reduced = d.reduced;
            }
            3 => o.features = d.features,
            4 => {
                o.equalizer = d.equalizer;
                o.wheel = d.wheel;
            }
            5 => {
                o.volume = d.volume;
                o.brightness = d.brightness;
                o.replace_hud = d.replace_hud;
                o.caps = d.caps;
                o.hud = d.hud;
            }
            6 => {
                o.files = d.files;
                o.text = d.text;
                o.images = d.images;
                o.limit = d.limit;
                o.expiry = d.expiry;
                o.wifi_transfer = d.wifi_transfer;
            }
            11 => {
                o.wifi_transfer = d.wifi_transfer;
                o.wifi_passive = d.wifi_passive;
                o.wifi_auto = d.wifi_auto;
                o.wifi_alias = d.wifi_alias;
                o.receive_folder.clear();
            }
            7 => {
                o.private = d.private;
                o.links = d.links;
                o.json = d.json;
            }
            8 => {
                o.mic_key = d.mic_key;
                o.device.clear();
            }
            9 => {
                o.names = d.names;
                o.open_file = d.open_file;
                o.folder.clear();
            }
            10 => {
                o.countdown = d.countdown;
                o.minutes = d.minutes;
                o.dial = d.dial;
                o.tone = d.tone;
                o.charger = d.charger;
                o.headphones = d.headphones;
            }
            _ => {}
        },
        n if page == 1 && (SWATCH..PICK).contains(&n) => o.accent.preset = Some(id - SWATCH),
        APPLY if page == 1 && index <= 0xffffff => {
            o.accent = Accent {
                preset: None,
                custom: index as u32,
            };
        }
        POSITION => {
            if let Some(v) = [Position::Left, Position::Center, Position::Right].get(index) {
                o.position = *v;
            }
        }
        FLOATING => o.floating = !o.floating,
        EDGE_ONLY => o.edge_only = !o.edge_only,
        HIDE_ISLAND => o.hidden = !o.hidden,
        ACTIVATION => {
            if let Some(v) = [0, 1, 2].get(index) {
                o.activation = *v;
            }
        }
        DELAY => {
            if let Some(v) = [0, 100, 250, 400, 600, 1000, 1400].get(index) {
                o.delay = *v;
            }
        }
        HOLD => o.hold = !o.hold,
        SHORTCUT => {
            if let Some(v) = [0, 1, 2].get(index) {
                o.shortcut = *v;
            }
        }
        HIDE_FULL => o.hide_full = !o.hide_full,
        MATCH_ACCENT => o.match_accent = !o.match_accent,
        EYE_COLOR if page == 1 && !o.match_accent && index <= 0xffffff => {
            o.eye_color = index as u32
        }
        REPLACE_HUD => o.replace_hud = !o.replace_hud,
        VECTOR => o.eye_style = EyeStyle::Vector,
        EILIK => o.eye_style = EyeStyle::Eilik,
        IDLE_DISPLAY => {
            if let Some(&mode) = DISPLAYS.get(index) {
                o.idle_display = mode;
            }
        }
        TOP_RADIUS => {
            if let Some(&radius) = TOP_RADII.get(index) {
                o.top_radius = radius;
            }
        }
        RADIUS => {
            if let Some(v) = [10, 14, 18, 20, 22].get(index) {
                o.radius = *v;
            }
        }
        IDLE_WIDTH => {
            if let Some(width) = o.idle_widths().get(index) {
                o.idle_width = *width;
            }
        }
        WIDTH => {
            if let Some(v) = [300, 328, 350, 380].get(index) {
                o.width = *v;
            }
        }
        PRESET => {
            if let Some(v) = [
                SpringPreset::Smooth,
                SpringPreset::Default,
                SpringPreset::Jelly,
            ]
            .get(index)
            {
                o.preset = *v;
                o.custom = false;
            }
        }
        CUSTOM => o.custom = !o.custom,
        STIFFNESS => {
            if let Some(v) = [240, 290, 330, 360, 400, 440, 480].get(index) {
                o.stiffness = *v;
            }
        }
        DAMPING => {
            if let Some(v) = [11, 13, 16, 19, 25, 30, 37, 42].get(index) {
                o.damping = *v;
            }
        }
        REDUCED => {
            if let Some(v) = [Reduced::System, Reduced::On, Reduced::Off].get(index) {
                o.reduced = *v;
            }
        }
        FEATURES_MUSIC => o.features.music = !o.features.music,
        FEATURES_INDICATORS => o.features.indicators = !o.features.indicators,
        QUICK_FOLDERS => o.features.quick_folders = !o.features.quick_folders,
        FEATURES_TRAY => o.features.tray = !o.features.tray,
        FEATURES_CLIPBOARD => o.features.clipboard = !o.features.clipboard,
        FEATURES_MICROPHONE => o.features.microphone = !o.features.microphone,
        FEATURES_DOWNLOADS => o.features.downloads = !o.features.downloads,
        FEATURES_FOCUS => o.features.focus = !o.features.focus,
        EQUALIZER => o.equalizer = !o.equalizer,
        WHEEL => {
            if let Some(v) = [0, 1, 2, 3, 5, 10].get(index) {
                o.wheel = *v;
            }
        }
        VOLUME => o.volume = !o.volume,
        BRIGHTNESS => o.brightness = !o.brightness,
        CAPS => o.caps = !o.caps,
        HUD => {
            if let Some(v) = [800, 1000, 1400, 2000, 3000, 5000].get(index) {
                o.hud = *v;
            }
        }
        FILES => o.files = !o.files,
        TEXT => o.text = !o.text,
        IMAGES => o.images = !o.images,
        LIMIT => {
            if let Some(v) = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12].get(index) {
                o.limit = *v;
            }
        }
        EXPIRY => {
            if let Some(v) = [0, 60, 300, 900, 3600].get(index) {
                o.expiry = *v;
            }
        }
        PRIVATE => o.private = !o.private,
        LINKS => o.links = !o.links,
        JSON => o.json = !o.json,
        MIC_KEY => o.mic_key = !o.mic_key,
        NAMES => o.names = !o.names,
        OPEN_FILE => o.open_file = !o.open_file,
        COUNTDOWN => o.countdown = !o.countdown,
        MINUTES => {
            if let Some(v) = [5, 15, 25, 45].get(index) {
                o.minutes = *v;
            }
        }
        DIAL => o.dial = !o.dial,
        TONE => o.tone = !o.tone,
        CHARGER => o.charger = !o.charger,
        HEADPHONES => o.headphones = !o.headphones,
        WIFI_TRANSFER => o.wifi_transfer = !o.wifi_transfer,
        WIFI_PASSIVE => o.wifi_passive = !o.wifi_passive,
        WIFI_AUTO => o.wifi_auto = !o.wifi_auto,
        DEFAULT_RECEIVE_FOLDER => o.receive_folder.clear(),
        WIFI_ALIAS => {
            if let Some(v) = ["WinIsland PC", "Windows PC", "My PC", "Laptop"].get(index) {
                o.wifi_alias = (*v).into();
            }
        }
        _ => {}
    }
}

const EXIT: usize = 393;
const MINIMIZE: usize = 394;
const WINDOW_W: i32 = 884;
const WINDOW_H: i32 = 656;
const RAIL_W: i32 = 218;
const X: i32 = RAIL_W + 30;
const CONTENT: i32 = WINDOW_W - X - 30;
const HALF: i32 = (CONTENT - 14) / 2;

thread_local! {
    static OWNER:Cell<HWND>=Cell::new(HWND::default());
    static PAGE:Cell<usize>=const{Cell::new(0)};
    static SAVED:Cell<bool>=const{Cell::new(true)};
    static SCALE:Cell<f32>=const{Cell::new(1.)};
    static ROWS:RefCell<Vec<Row>>=const{RefCell::new(Vec::new())};
    static EYE_TINT:Cell<u32>=const{Cell::new(PRESETS[0].1)};
    static PREVIEW_WIDTH:Cell<u16>=const{Cell::new(DEFAULT_IDLE_WIDTH)};
    static ACCENT:Cell<Accent>=Cell::new(Accent::default());
    static DRAFT:Cell<Option<picker::Draft>>=const{Cell::new(None)};
    static KEYBOARD:Cell<bool>=const{Cell::new(false)};
    static HOVER:Cell<HWND>=Cell::new(HWND::default());
}
fn px(v: i32) -> i32 {
    (v as f32 * SCALE.get()).round() as i32
}
fn color(rgb: u32) -> COLORREF {
    COLORREF(rgb.swap_bytes() >> 8)
}
fn bound(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: px(x),
        top: px(y),
        right: px(x + w),
        bottom: px(y + h),
    }
}
fn nav_rect(i: usize) -> RECT {
    bound(
        12,
        94 + i as i32 * 38 + if i >= 4 { 34 } else { 0 },
        RAIL_W - 24,
        37,
    )
}
const FIXED: [(usize, &str); 4] = [
    (RESET, "Reset section"),
    (RESET_ALL, "Reset all"),
    (MINIMIZE, "Minimize"),
    (EXIT, "Close"),
];
fn fixed_rect(id: usize) -> RECT {
    match id {
        RESET => bound(X + CONTENT - 128, 603, 128, 34),
        RESET_ALL => bound(18, 603, 111, 34),
        MINIMIZE => bound(WINDOW_W - 94, 12, 36, 32),
        _ => bound(WINDOW_W - 52, 12, 36, 32),
    }
}
fn swatch_rect(i: usize) -> RECT {
    if i == PRESETS.len() {
        bound(X + CONTENT - 148, 162, 126, 38)
    } else {
        bound(X + 14 + i as i32 * 51, 159, 44, 44)
    }
}
const PICKER: [(usize, &str); 5] = [
    (FIELD, "Saturation and brightness. Adjust with arrow keys."),
    (HUE, "Hue. Adjust with arrow keys."),
    (HEX, "Hex color"),
    (DISCARD, "Cancel"),
    (APPLY, "Apply color"),
];
fn picker_rect(id: usize) -> RECT {
    match id {
        FIELD => bound(X + 12, 253, 360, 209),
        HUE => bound(X + 12, 466, 360, 38),
        HEX => bound(X + 407, 307, 150, 22),
        DISCARD => bound(X + 344, 532, 106, 38),
        _ => bound(X + 462, 532, 122, 38),
    }
}
#[derive(Clone, Copy)]
struct Placement {
    rect: RECT,
    first: bool,
    last: bool,
}
fn starts_group(page: usize, i: usize) -> bool {
    i == 0
        || matches!(
            (page, i),
            (0, 4 | 8)
                | (1, 1..=7)
                | (2, 4)
                | (4, 2)
                | (5, 1)
                | (6, 7)
                | (7, 4)
                | (8, 1)
                | (9, 2)
                | (10, 7)
                | (11, 2 | 6)
        )
}
fn placement(page: usize, list: &[Row], index: usize) -> Placement {
    let rect = if page == 1 {
        match index {
            0 => bound(X, 228, CONTENT, 48),
            1..=2 => bound(X + (index as i32 - 1) * (HALF + 14), 284, HALF, 92),
            3..=4 => bound(X + (index as i32 - 3) * (HALF + 14), 384, HALF, 42),
            5..=6 => bound(X + (index as i32 - 5) * (HALF + 14), 454, HALF, 42),
            _ => bound(X, 504 + (index - 7) as i32 * 42, CONTENT, 42),
        }
    } else {
        let mut y = 88;
        let mut rect = RECT::default();
        for (i, row) in list.iter().enumerate().take(index + 1) {
            if i > 0 && starts_group(page, i) {
                y += 14;
            }
            let h = match page {
                6 if matches!(
                    row.id,
                    FEATURES_TRAY | FILES | CLEAR | WIFI_TRANSFER | WIFI_PASSIVE
                ) =>
                {
                    50
                }
                6 if row.id == PHONE => 50,
                6 => 36,
                0 if matches!(row.id, FLOATING | EDGE_ONLY | HIDE_ISLAND) => 53,
                0 => 43,
                3 => 60,
                10 => 52,
                11 => 58,
                _ => 72,
            };
            rect = bound(X, y, CONTENT, h);
            y += h;
        }
        rect
    };
    Placement {
        rect,
        first: starts_group(page, index),
        last: index + 1 == list.len() || starts_group(page, index + 1),
    }
}
fn paint(hwnd: HWND, msg: u32, wp: WPARAM, id: usize) -> LRESULT {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = if msg == WM_PAINT {
            BeginPaint(hwnd, &mut ps)
        } else {
            HDC(wp.0 as _)
        };
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        let focus = GetFocus() == hwnd && KEYBOARD.get();
        let hot = HOVER.get() == hwnd;
        let pressed = !matches!(id, 0 | update::PANEL)
            && if matches!(id, FIELD | HUE) {
                GetCapture() == hwnd
            } else {
                SendMessageW(hwnd, BM_GETSTATE, None, None).0 & 4 != 0 // BST_PUSHED
            };
        if r.right > 0 && r.bottom > 0 && !dc.is_invalid() {
            let _ = style::render(dc, r, id, focus, hot, pressed);
        }
        if msg == WM_PAINT {
            let _ = EndPaint(hwnd, &ps);
        }
        LRESULT(0)
    }
}
unsafe extern "system" fn child(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        let slider = matches!(id, FIELD | HUE);
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT | WM_PRINTCLIENT => return paint(hwnd, msg, wp, id),
            WM_SETCURSOR if IsWindowEnabled(hwnd).as_bool() => {
                if let Ok(cursor) = LoadCursorW(None, if slider { IDC_CROSS } else { IDC_HAND }) {
                    SetCursor(Some(cursor));
                    return LRESULT(1);
                }
            }
            WM_MOUSEMOVE => {
                if HOVER.replace(hwnd) != hwnd {
                    let mut ev = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        ..Default::default()
                    };
                    let _ = TrackMouseEvent(&mut ev);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                if slider && GetCapture() == hwnd {
                    picker::drag(hwnd, id, lp);
                    return LRESULT(0);
                }
            }
            WM_LBUTTONDOWN if slider => {
                KEYBOARD.set(false);
                let _ = SetFocus(Some(hwnd));
                SetCapture(hwnd);
                picker::drag(hwnd, id, lp);
                return LRESULT(0);
            }
            WM_LBUTTONUP if slider => {
                if GetCapture() == hwnd {
                    picker::drag(hwnd, id, lp);
                    let _ = ReleaseCapture();
                }
                return LRESULT(0);
            }
            0x02a3 | WM_SETFOCUS | WM_KILLFOCUS | WM_ENABLE | BM_SETCHECK | WM_LBUTTONUP
            | WM_LBUTTONDOWN | WM_CAPTURECHANGED => {
                if msg == 0x02a3 && HOVER.get() == hwnd {
                    HOVER.set(HWND::default());
                }
                if msg == WM_LBUTTONDOWN {
                    KEYBOARD.set(false);
                }
                let result = DefSubclassProc(hwnd, msg, wp, lp);
                let _ = InvalidateRect(Some(hwnd), None, false);
                if msg == WM_LBUTTONDOWN {
                    let _ = UpdateWindow(hwnd);
                }
                return result;
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
fn send(id: usize) {
    unsafe {
        let _ = PostMessageW(Some(OWNER.get()), ACTION_MESSAGE, WPARAM(id), LPARAM(0));
    }
}
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CLOSE => send(CLOSE),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT | WM_PRINTCLIENT => return paint(hwnd, msg, wp, 0),
            WM_CTLCOLOREDIT => {
                let dc = HDC(wp.0 as _);
                SetTextColor(dc, color(0xf6f7fa));
                SetBkColor(dc, color(style::EDIT_BG));
                SetDCBrushColor(dc, color(style::EDIT_BG));
                return LRESULT(GetStockObject(DC_BRUSH).0 as _);
            }
            WM_COMMAND if wp.0 & 0xffff == HEX && wp.0 >> 16 == EN_CHANGE as usize => {
                picker::typed(hwnd, HWND(lp.0 as _));
            }
            WM_COMMAND if wp.0 >> 16 == 0 => {
                let id = wp.0 & 0xffff;
                send(if id == EXIT || id == 2 { CLOSE } else { id });
            }
            WM_LBUTTONDOWN if ((lp.0 >> 16) as i16 as i32) < px(53) => {
                let _ = SendMessageW(
                    hwnd,
                    WM_NCLBUTTONDOWN,
                    Some(WPARAM(HTCAPTION as _)),
                    Some(lp),
                );
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}
fn make(hwnd: HWND, id: usize, title: &str, r: RECT, check: bool) -> Result<HWND> {
    unsafe {
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            &HSTRING::from(title),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WINDOW_STYLE(if check { BS_CHECKBOX } else { BS_PUSHBUTTON } as _),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            Some(hwnd),
            Some(HMENU(id as _)),
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?;
        if !SetWindowSubclass(window, Some(child), id, 0).as_bool() {
            return Err(Error::from_thread());
        }
        Ok(window)
    }
}
#[derive(Default)]
pub struct Settings {
    pub hwnd: HWND,
    pub page: usize,
    items: Vec<HWND>,
}
impl Drop for Settings {
    fn drop(&mut self) {
        self.close();
    }
}
impl Settings {
    pub fn is_open(&self) -> bool {
        !self.hwnd.is_invalid()
    }
    pub fn close(&mut self) {
        if self.is_open() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
            self.items.clear();
            DRAFT.set(None);
            KEYBOARD.set(false);
            HOVER.set(HWND::default());
            picker::release_font();
            style::release();
            ROWS.with_borrow_mut(Vec::clear);
            OWNER.set(HWND::default());
        }
    }
    pub fn show(&mut self, owner: HWND, o: &Options, m: &Model) -> Result<()> {
        unsafe {
            if !self.is_open() {
                let instance = GetModuleHandleW(None)?.into();
                let class = WNDCLASSW {
                    hInstance: instance,
                    lpszClassName: CLASS,
                    lpfnWndProc: Some(procedure),
                    hCursor: LoadCursorW(None, IDC_ARROW)?,
                    ..Default::default()
                };
                if RegisterClassW(&class) == 0 && GetLastError() != WIN32_ERROR(1410) {
                    return Err(Error::from_thread());
                }
                let area = crate::draw::work_area();
                SCALE.set(
                    (GetDpiForSystem() as f32 / 96.)
                        .min((area.right - area.left) as f32 / WINDOW_W as f32)
                        .min((area.bottom - area.top) as f32 / WINDOW_H as f32),
                );
                OWNER.set(owner);
                PAGE.set(self.page);
                self.hwnd = CreateWindowExW(
                    WS_EX_APPWINDOW,
                    CLASS,
                    w!("WinIsland · Companion Settings"),
                    WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
                    (area.left + area.right - px(WINDOW_W)) / 2,
                    (area.top + area.bottom - px(WINDOW_H)) / 2,
                    px(WINDOW_W),
                    px(WINDOW_H),
                    None,
                    None,
                    Some(instance),
                    None,
                )?;
                let round = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(
                    self.hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&raw const round).cast(),
                    std::mem::size_of_val(&round) as _,
                );
                for (i, (name, _)) in PAGES.iter().enumerate() {
                    make(self.hwnd, NAV + i, name, nav_rect(i), false)?;
                }
                self.sync(o, m)?;
                for (id, name) in FIXED {
                    make(self.hwnd, id, name, fixed_rect(id), false)?;
                }
            }
            if cfg!(test) {
                return Ok(());
            }
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(self.hwnd);
            Ok(())
        }
    }
    pub fn sync(&mut self, o: &Options, m: &Model) -> Result<()> {
        if !self.is_open() {
            return Ok(());
        }
        let editing = DRAFT.get().is_some();
        let list = if editing {
            Vec::new()
        } else {
            rows(self.page, o, m)
        };
        let old = ROWS.replace(list.clone());
        let resized = PREVIEW_WIDTH.replace(o.display_width()) != o.display_width();
        let tint = o.eye_tint();
        let eyes_changed = EYE_TINT.replace(tint) != tint;
        let recolor = ACCENT.replace(o.accent) != o.accent;
        let rebuild = old.iter().map(|r| r.id).ne(list.iter().map(|r| r.id));
        unsafe {
            if rebuild {
                HOVER.set(HWND::default());
                for item in self.items.drain(..) {
                    let _ = DestroyWindow(item);
                }
                picker::release_font();
                if let Some(draft) = DRAFT.get() {
                    for (id, name) in PICKER {
                        let r = picker_rect(id);
                        self.items.push(if id == HEX {
                            picker::edit(self.hwnd, r, draft.rgb())?
                        } else {
                            make(self.hwnd, id, name, r, false)?
                        });
                    }
                    let _ = SetFocus(Some(GetDlgItem(Some(self.hwnd), HEX as i32)?));
                } else {
                    if self.page == 1 {
                        for (i, (name, _)) in PRESETS.iter().enumerate() {
                            self.items.push(make(
                                self.hwnd,
                                SWATCH + i,
                                &format!("{name} accent"),
                                swatch_rect(i),
                                true,
                            )?);
                        }
                        self.items.push(make(
                            self.hwnd,
                            PICK,
                            "Custom color",
                            swatch_rect(PRESETS.len()),
                            false,
                        )?);
                    }
                    for (i, row) in list.iter().enumerate() {
                        self.items.push(make(
                            self.hwnd,
                            row.id,
                            &row.name(),
                            placement(self.page, &list, i).rect,
                            row.checked.is_some(),
                        )?);
                    }
                }
            }
            if rebuild || recolor || resized || eyes_changed {
                if self.page == 1 && !editing {
                    for (i, h) in self.items.iter().take(PRESETS.len()).enumerate() {
                        SendMessageW(
                            *h,
                            BM_SETCHECK,
                            Some(WPARAM((o.accent.preset == Some(i)) as usize)),
                            None,
                        );
                    }
                    let custom = GetDlgItem(Some(self.hwnd), PICK as i32)?;
                    let suffix = if o.accent.preset.is_none() {
                        ", selected"
                    } else {
                        ""
                    };
                    let _ = SetWindowTextW(
                        custom,
                        &HSTRING::from(format!("Custom color, #{:06X}{suffix}", o.accent.custom)),
                    );
                }
                let _ = RedrawWindow(
                    Some(self.hwnd),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ALLCHILDREN,
                );
            }
            let start = self.items.len() - list.len();
            for (i, (item, row)) in self.items[start..].iter().zip(&list).enumerate() {
                if !rebuild && old.get(i) == Some(row) {
                    continue;
                }
                let _ = EnableWindow(*item, row.enabled);
                let _ = SetWindowTextW(*item, &HSTRING::from(row.name()));
                if let Some(on) = row.checked {
                    SendMessageW(*item, BM_SETCHECK, Some(WPARAM(on as usize)), None);
                }
                let _ = InvalidateRect(Some(*item), None, false);
            }
        }
        Ok(())
    }
    pub fn action(
        &mut self,
        id: usize,
        o: &mut Options,
        m: &Model,
    ) -> Result<Option<(usize, usize)>> {
        if id == CLOSE {
            self.close();
            return Ok(None);
        }
        if !self.is_open() {
            return Ok(None);
        }
        if id == MINIMIZE {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            }
            return Ok(None);
        }
        if (NAV..NAV + PAGES.len()).contains(&id) {
            DRAFT.set(None);
            self.page = id - NAV;
            PAGE.set(self.page);
            self.sync(o, m)?;
            return Ok(None);
        }
        if self.page == 1 && matches!(id, PICK | EYE_COLOR) && DRAFT.get().is_none() {
            let eyes = id == EYE_COLOR;
            if eyes && o.match_accent {
                return Ok(None);
            }
            let rgb = if eyes { o.eye_color } else { o.accent.custom };
            DRAFT.set(Some(picker::Draft {
                eyes,
                ..picker::Draft::new(rgb)
            }));
            self.sync(o, m)?;
            return Ok(None);
        }
        if let Some(draft) = DRAFT.get() {
            match id {
                APPLY if draft.valid => change(
                    1,
                    if draft.eyes { EYE_COLOR } else { APPLY },
                    draft.rgb() as usize,
                    o,
                ),
                DISCARD | RESET | RESET_ALL => {}
                _ => return Ok(None),
            }
            DRAFT.set(None);
            self.sync(o, m)?;
            unsafe {
                let button = if draft.eyes { EYE_COLOR } else { PICK };
                let _ = SetFocus(Some(GetDlgItem(Some(self.hwnd), button as i32)?));
            }
            if id == DISCARD {
                return Ok(None);
            }
            if id == APPLY {
                return Ok(Some((id, draft.rgb() as usize)));
            }
        }
        if self.page == 1 && (SWATCH..PICK).contains(&id) {
            change(self.page, id, 0, o);
            return Ok(Some((id, 0)));
        }
        let row = ROWS.with_borrow(|v| v.iter().find(|r| r.id == id).cloned());
        let mut index = 0;
        if let Some(row) = row {
            if !row.enabled {
                return Ok(None);
            }
            if !row.choices.is_empty() {
                unsafe {
                    let h = GetDlgItem(Some(self.hwnd), id as _)?;
                    let mut r = RECT::default();
                    GetWindowRect(h, &mut r)?;
                    let menu = CreatePopupMenu()?;
                    for (i, title) in row.choices.iter().enumerate() {
                        let _ = AppendMenuW(
                            menu,
                            if *title == row.value {
                                MF_CHECKED
                            } else {
                                MF_STRING
                            },
                            i + 1,
                            &HSTRING::from(title.replace('&', "&&")),
                        );
                    }
                    let n = TrackPopupMenu(
                        menu,
                        TPM_RIGHTALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
                        r.right - px(4),
                        r.bottom,
                        None,
                        self.hwnd,
                        None,
                    )
                    .0;
                    let _ = DestroyMenu(menu);
                    if n <= 0 {
                        return Ok(None);
                    }
                    index = n as usize - 1;
                }
            }
        } else if !matches!(id, RESET | RESET_ALL) {
            return Ok(None);
        }
        change(self.page, id, index, o);
        Ok(Some((id, index)))
    }
    pub fn set_storage_status(&self, saved: bool) {
        if SAVED.replace(saved) != saved && self.is_open() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }
    pub fn dispatch_messages(&self, msg: &MSG) -> bool {
        unsafe {
            if !self.is_open() || !(msg.hwnd == self.hwnd || IsChild(self.hwnd, msg.hwnd).as_bool())
            {
                return false;
            }
            if msg.message == WM_KEYDOWN {
                KEYBOARD.set(true);
                let key = VIRTUAL_KEY(msg.wParam.0 as _);
                let id = GetDlgCtrlID(msg.hwnd) as usize;
                match key {
                    VK_ESCAPE => {
                        send(if DRAFT.get().is_some() {
                            DISCARD
                        } else {
                            CLOSE
                        });
                        return true;
                    }
                    VK_RETURN if matches!(id, HEX | FIELD | HUE) => {
                        send(APPLY);
                        return true;
                    }
                    VK_SPACE if id == HEX => return false,
                    VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN if matches!(id, FIELD | HUE) => {
                        picker::arrow(self.hwnd, id, key);
                        return true;
                    }
                    VK_LEFT | VK_RIGHT if matches!(id, VECTOR | EILIK) => {
                        let next = if key == VK_LEFT { VECTOR } else { EILIK };
                        if let Ok(h) = GetDlgItem(Some(self.hwnd), next as i32) {
                            let _ = SetFocus(Some(h));
                            send(next);
                        }
                        return true;
                    }
                    VK_LEFT | VK_RIGHT if (SWATCH..=PICK).contains(&id) => {
                        let next = if key == VK_RIGHT {
                            (id + 1).min(PICK)
                        } else {
                            (id - 1).max(SWATCH)
                        };
                        if let Ok(h) = GetDlgItem(Some(self.hwnd), next as i32) {
                            let _ = SetFocus(Some(h));
                        }
                        return true;
                    }
                    VK_RETURN | VK_SPACE if id > 0 && id < 1000 => {
                        if msg.lParam.0 & (1 << 30) == 0 {
                            send(if id == EXIT { CLOSE } else { id });
                        }
                        return true;
                    }
                    VK_UP | VK_DOWN if (NAV..NAV + PAGES.len()).contains(&id) => {
                        let next = NAV
                            + (id - NAV + if key == VK_UP { PAGES.len() - 1 } else { 1 })
                                % PAGES.len();
                        if let Ok(h) = GetDlgItem(Some(self.hwnd), next as _) {
                            let _ = SetFocus(Some(h));
                            send(next);
                        }
                        return true;
                    }
                    _ => {}
                }
            }
            IsDialogMessageW(self.hwnd, msg).as_bool()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_lifecycle_and_accessibility() -> Result<()> {
        let mut settings = Settings::default();
        let mut o = Options::default();
        let m = Model::default();
        for _ in 0..3 {
            settings.show(HWND::default(), &o, &m)?;
            let hwnd = settings.hwnd;
            for i in 0..PAGES.len() {
                let _ = settings.action(NAV + i, &mut o, &m)?;
                for row in rows(i, &o, &m) {
                    unsafe {
                        let item = GetDlgItem(Some(hwnd), row.id as _)?;
                        assert_ne!(GetWindowLongW(item, GWL_STYLE) as u32 & WS_TABSTOP.0, 0);
                        assert!(GetWindowTextLengthW(item) > 0);
                        if let Some(checked) = row.checked {
                            assert_eq!(
                                SendMessageW(item, BM_GETCHECK, None, None).0,
                                checked as isize
                            );
                        }
                    }
                }
            }
            settings.close();
            assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        }
        Ok(())
    }
    #[test]
    fn display_choices_keep_the_preferred_width_and_reset_with_appearance() {
        let mut o = Options {
            idle_width: 96,
            ..Options::default()
        };
        for (i, expected) in [96, 160, 232].into_iter().enumerate() {
            change(1, IDLE_DISPLAY, i, &mut o);
            let list = rows(1, &o, &Model::default());
            let mode = list.iter().find(|r| r.id == IDLE_DISPLAY).unwrap();
            assert_eq!(mode.value, mode.choices[i]);
            let width = list.iter().find(|r| r.id == IDLE_WIDTH).unwrap();
            assert_eq!(width.value, format!("{expected} px"));
            assert_eq!(width.choices[0], width.value);
            assert_eq!(o.idle_width, 96);
        }
        change(1, IDLE_WIDTH, 1, &mut o);
        assert_eq!(o.display_width(), 256);
        change(1, RESET, 0, &mut o);
        assert_eq!(o, Options::default());
    }
    #[test]
    fn top_edge_radius_is_independent_and_resets_with_appearance() {
        let mut o = Options::default();
        change(1, RADIUS, 1, &mut o);
        for (i, &radius) in TOP_RADII.iter().enumerate() {
            change(1, TOP_RADIUS, i, &mut o);
            assert_eq!((o.top_radius, o.radius), (radius, 14));
            let list = rows(1, &o, &Model::default());
            let row = list.iter().find(|r| r.id == TOP_RADIUS).unwrap();
            assert_eq!(row.value, row.choices[i]);
            assert!(placement(1, &list, list.len() - 1).rect.bottom <= px(589));
        }
        change(1, RESET, 0, &mut o);
        assert_eq!(o.top_radius, 10);
    }
    #[test]
    fn width_choices_are_independent_and_reset_with_appearance() {
        let mut o = Options::default();
        change(1, WIDTH, 3, &mut o);
        for (i, width) in crate::prefs::IDLE_WIDTHS.iter().enumerate() {
            change(1, IDLE_WIDTH, i, &mut o);
            assert_eq!(o.idle_width, *width);
            assert_eq!(o.width, 380);
        }
        change(1, RESET, 0, &mut o);
        assert_eq!(o.idle_width, 208);
    }
    #[test]
    fn hiding_preserves_auto_hide_and_can_be_undone() {
        let mut o = Options::default();
        let model = Model::default();
        change(0, EDGE_ONLY, 0, &mut o);
        change(0, HIDE_ISLAND, 0, &mut o);
        assert!(o.hidden && o.edge_only);
        let general = rows(0, &o, &model);
        let edge = general.iter().find(|r| r.id == EDGE_ONLY).unwrap();
        assert_eq!(edge.label, "Auto-hide island");
        assert!(!edge.enabled);
        let hide = general.iter().find(|r| r.id == HIDE_ISLAND).unwrap();
        assert_eq!(hide.checked, Some(true));
        assert!(hide.enabled);
        change(0, HIDE_ISLAND, 0, &mut o);
        assert!(!o.hidden && o.edge_only);
        change(0, HIDE_ISLAND, 0, &mut o);
        change(0, RESET, 0, &mut o);
        assert!(!o.hidden && !o.edge_only);
    }
    #[test]
    fn sections() {
        let mut o = Options::default();
        let m = Model::default();
        let features = rows(3, &o, &m);
        assert_eq!(features.len(), 8);
        assert!(placement(3, &features, features.len() - 1).rect.bottom <= px(589));
        change(0, EDGE_ONLY, 0, &mut o);
        assert!(o.edge_only);
        change(0, RESET, 0, &mut o);
        assert!(!o.edge_only);
        for page in 0..PAGES.len() {
            assert!((1..=11).contains(&rows(page, &o, &m).len()));
        }
        change(6, WIFI_TRANSFER, 0, &mut o);
        assert!(!o.wifi_transfer);
        o.favorite_peer = Some(crate::prefs::SavedPeer {
            alias: "Pixel 8".into(),
            ip: "192.168.1.25".into(),
            port: 53317,
            https: true,
            fingerprint: "A".repeat(64),
        });
        assert!(rows(11, &o, &m).iter().any(|r| r.id == PHONE && r.enabled));
        assert!(
            !rows(11, &o, &m)
                .iter()
                .any(|r| r.id == FORGET_PHONE && r.enabled)
        );
        change(6, RESET, 0, &mut o);
        assert!(o.wifi_transfer && o.wifi_favorite_enabled);
        o.pin_folder(r"C:\Work".into());
        change(3, QUICK_FOLDERS, 0, &mut o);
        assert!(!o.features.quick_folders && o.pinned_folders.len() == 1);
        change(3, FEATURES_CLIPBOARD, 0, &mut o);
        assert!(o.features.clipboard);
        change(1, EILIK, 0, &mut o);
        change(3, RESET, 0, &mut o);
        assert!(!o.features.clipboard && o.eye_style == EyeStyle::Eilik);
        assert!(o.features.quick_folders && o.pinned_folders.len() == 1);
        change(1, VECTOR, 0, &mut o);
        assert_eq!(o.eye_style, EyeStyle::Vector);
        change(1, EILIK, 0, &mut o);
        change(1, RESET, 0, &mut o);
        assert_eq!(o.eye_style, EyeStyle::Vector);
        change(0, RESET_ALL, 0, &mut o);
        assert_eq!(o, Options::default());
    }
    #[test]
    fn render_settings() -> Result<()> {
        let Ok(root) = std::env::var("WINISLAND_CAPTURE_DIR") else {
            return Ok(());
        };
        for scale in [1., 1.25, 1.5] {
            SCALE.set(scale);
            unsafe {
                let dc = CreateCompatibleDC(None);
                let w = px(WINDOW_W);
                let h = px(WINDOW_H);
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as _,
                        biWidth: w,
                        biHeight: -h,
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits = std::ptr::null_mut();
                let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
                let old = SelectObject(dc, bitmap.into());
                for case in 0..16 {
                    let page = match case {
                        11..=14 => 1,
                        15 => 11,
                        _ => case,
                    };
                    PAGE.set(page);
                    let accent = if case == 12 {
                        Accent {
                            preset: None,
                            custom: 0x829fff,
                        }
                    } else {
                        Accent::default()
                    };
                    ACCENT.set(accent);
                    let options = Options {
                        accent,
                        idle_display: match case {
                            12 => IdleDisplay::ClockBattery,
                            13 => IdleDisplay::Both,
                            _ => IdleDisplay::Eyes,
                        },
                        match_accent: case < 13,
                        eye_color: 0xffb077,
                        ..Default::default()
                    };
                    EYE_TINT.set(options.eye_tint());
                    PREVIEW_WIDTH.set(options.display_width());
                    DRAFT.set(matches!(case, 11 | 14).then(|| picker::Draft {
                        eyes: case == 14,
                        ..picker::Draft::new(0xba75ff)
                    }));
                    let list = rows(
                        page,
                        &options,
                        &Model {
                            hotkey: true,
                            folder: "Downloads".into(),
                            count: "Empty".into(),
                            share_status: "LAN HTTPS with SHA-256 pinning. No cloud.".into(),
                            ..Default::default()
                        },
                    );
                    ROWS.replace(list.clone());
                    let draw = |id, r| style::render(dc, r, id, false, false, false);
                    draw(0, bound(0, 0, WINDOW_W, WINDOW_H))?;
                    for i in 0..PAGES.len() {
                        draw(NAV + i, nav_rect(i))?;
                    }
                    if matches!(case, 11 | 14) {
                        for (id, _) in PICKER {
                            if id != HEX {
                                draw(id, picker_rect(id))?;
                            }
                        }
                    } else {
                        if page == 1 {
                            for i in 0..=PRESETS.len() {
                                draw(SWATCH + i, swatch_rect(i))?;
                            }
                        }
                        for (i, row) in list.iter().enumerate() {
                            let r = placement(page, &list, i).rect;
                            assert!(r.bottom <= px(589));
                            draw(row.id, r)?;
                        }
                    }
                    for (id, _) in FIXED {
                        draw(id, fixed_rect(id))?;
                    }
                    let _ = GdiFlush();
                    std::fs::write(
                        format!("{root}/page-{case}-{w}-{h}.bgra"),
                        std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize),
                    )
                    .unwrap();
                }
                style::release();
                SelectObject(dc, old);
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
            }
        }
        Ok(())
    }
    #[test]
    fn matching_eyes_follow_accent_and_retain_their_separate_color() -> Result<()> {
        let mut settings = Settings::default();
        let mut o = Options::default();
        let m = Model::default();
        settings.show(HWND::default(), &o, &m)?;
        settings.action(NAV + 1, &mut o, &m)?;
        settings.action(SWATCH + 5, &mut o, &m)?;
        settings.sync(&o, &m)?;
        assert_eq!(EYE_TINT.get(), PRESETS[5].1);
        settings.action(EYE_COLOR, &mut o, &m)?;
        assert!(DRAFT.get().is_none());
        settings.action(MATCH_ACCENT, &mut o, &m)?;
        settings.sync(&o, &m)?;
        let separate = o.clone();
        for action in [DISCARD, APPLY] {
            settings.action(EYE_COLOR, &mut o, &m)?;
            unsafe {
                let edit = GetDlgItem(Some(settings.hwnd), HEX as i32)?;
                SetWindowTextW(edit, w!("bad"))?;
                assert!(settings.action(APPLY, &mut o, &m)?.is_none());
                SetWindowTextW(edit, w!("#fca5ee"))?;
            }
            assert!(DRAFT.get().unwrap().eyes);
            settings.action(action, &mut o, &m)?;
            if action == DISCARD {
                assert_eq!(o, separate);
            }
        }
        assert_eq!(o.accent, separate.accent);
        assert_eq!(o.eye_tint(), 0xfca5ee);
        assert_eq!(o.eye_tint(), EYE_TINT.get());
        settings.action(SWATCH + 2, &mut o, &m)?;
        assert_eq!(o.eye_tint(), 0xfca5ee);
        settings.action(MATCH_ACCENT, &mut o, &m)?;
        assert_eq!(o.eye_tint(), PRESETS[2].1);
        change(1, APPLY, 0x10203, &mut o);
        assert_eq!(o.eye_tint(), o.accent.foreground());
        settings.action(MATCH_ACCENT, &mut o, &m)?;
        assert_eq!(o.eye_tint(), 0xfca5ee);
        settings.action(RESET, &mut o, &m)?;
        assert_eq!(o, Options::default());
        Ok(())
    }

    #[test]
    fn picker_cancel_apply_and_reset() -> Result<()> {
        let mut settings = Settings::default();
        let mut o = Options::default();
        let m = Model::default();
        settings.show(HWND::default(), &o, &m)?;
        settings.action(NAV + 1, &mut o, &m)?;
        for i in 0..PRESETS.len() {
            settings.action(SWATCH + i, &mut o, &m)?;
            settings.sync(&o, &m)?;
            assert_eq!(o.accent.preset, Some(i));
            unsafe {
                let swatch = GetDlgItem(Some(settings.hwnd), (SWATCH + i) as i32)?;
                assert_eq!(SendMessageW(swatch, BM_GETCHECK, None, None).0, 1);
            }
        }
        for (active, other, style) in [
            (EILIK, VECTOR, EyeStyle::Eilik),
            (VECTOR, EILIK, EyeStyle::Vector),
        ] {
            settings.action(active, &mut o, &m)?;
            settings.sync(&o, &m)?;
            assert_eq!(o.eye_style, style);
            for id in [active, other] {
                unsafe {
                    let control = GetDlgItem(Some(settings.hwnd), id as i32)?;
                    assert_eq!(
                        SendMessageW(control, BM_GETCHECK, None, None).0,
                        isize::from(id == active)
                    );
                }
            }
        }
        let original = o.clone();
        settings.action(PICK, &mut o, &m)?;
        let edit = unsafe { GetDlgItem(Some(settings.hwnd), HEX as i32)? };
        unsafe {
            SetWindowTextW(edit, w!("xyz"))?;
        }
        assert!(settings.action(APPLY, &mut o, &m)?.is_none());
        assert_eq!(o, original);
        picker::arrow(settings.hwnd, HUE, VK_RIGHT);
        assert!(DRAFT.get().unwrap().valid);
        settings.action(DISCARD, &mut o, &m)?;
        assert_eq!(o, original);
        settings.action(PICK, &mut o, &m)?;
        unsafe {
            let edit = GetDlgItem(Some(settings.hwnd), HEX as i32)?;
            SetWindowTextW(edit, w!("#f1a3bc"))?;
        }
        settings.sync(&o, &m)?;
        settings.action(APPLY, &mut o, &m)?;
        assert_eq!(o.accent.selected(), ("Custom", 0xf1a3bc));
        settings.action(SWATCH + 3, &mut o, &m)?;
        settings.action(PICK, &mut o, &m)?;
        assert_eq!(DRAFT.get().unwrap().rgb(), 0xf1a3bc);
        settings.action(DISCARD, &mut o, &m)?;
        settings.action(RESET, &mut o, &m)?;
        assert_eq!(o.accent, Accent::default());
        Ok(())
    }
}
