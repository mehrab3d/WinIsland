use crate::{
    accent::Accent,
    eyes::{DEFAULT_EYE_COLOR, EyeStyle},
    idle::Position,
};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{Foundation::*, Storage::FileSystem::*, System::Registry::*},
    core::{HSTRING, w},
};
use winisland::SpringPreset;

pub const IDLE_WIDTHS: [u16; 10] = [96, 112, 128, 144, 160, 184, 208, 232, 256, 280];
pub const DEFAULT_IDLE_WIDTH: u16 = 208;
pub const TOP_RADII: [u8; 7] = [0, 4, 6, 8, 10, 12, 14];
pub const DEFAULT_TOP_RADIUS: u8 = 10;

fn default_top_radius(value: &u8) -> bool {
    *value == DEFAULT_TOP_RADIUS
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdleDisplay {
    #[default]
    Eyes,
    ClockBattery,
    Both,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reduced {
    #[default]
    System,
    #[serde(rename = "true")]
    On,
    #[serde(rename = "false")]
    Off,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Features {
    pub music: bool,
    pub indicators: bool,
    pub tray: bool,
    #[serde(skip_serializing_if = "is_enabled")]
    pub quick_folders: bool,
    pub clipboard: bool,
    pub microphone: bool,
    pub downloads: bool,
    pub focus: bool,
}
fn is_enabled(value: &bool) -> bool {
    *value
}
impl Default for Features {
    fn default() -> Self {
        Self {
            music: true,
            indicators: true,
            tray: true,
            quick_folders: true,
            clipboard: false,
            microphone: true,
            downloads: true,
            focus: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedPeer {
    pub alias: String,
    pub ip: String,
    pub port: u16,
    pub https: bool,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub version: u32,
    pub check_updates: bool,
    pub accent: Accent,
    pub position: Position,
    pub idle_display: IdleDisplay,
    pub eye_style: EyeStyle,
    pub match_accent: bool,
    pub eye_color: u32,
    pub idle_width: u16,
    // Older settings also stored separate clock and battery visibility flags.
    pub military: bool,
    pub battery: bool,
    pub hide_full: bool,
    pub hidden: bool,
    pub reduced: Reduced,
    pub preset: SpringPreset,
    pub features: Features,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pinned_folders: Vec<PathBuf>,
    pub floating: bool,
    pub edge_only: bool,
    pub activation: u8,
    pub delay: u32,
    pub shortcut: u8,
    pub hold: bool,
    pub clock: bool,
    pub seconds: bool,
    pub percent: bool,
    pub bolt: bool,
    pub width: u16,
    pub radius: u8,
    #[serde(skip_serializing_if = "default_top_radius")]
    pub top_radius: u8,
    pub custom: bool,
    pub stiffness: u16,
    pub damping: u8,
    pub wheel: u8,
    pub equalizer: bool,
    pub volume: bool,
    pub brightness: bool,
    pub replace_hud: bool,
    pub caps: bool,
    pub hud: u32,
    pub limit: usize,
    pub expiry: u32,
    pub files: bool,
    pub images: bool,
    pub text: bool,
    pub private: bool,
    pub json: bool,
    pub links: bool,
    pub mic_key: bool,
    pub device: String,
    pub names: bool,
    pub folder: PathBuf,
    pub receive_folder: PathBuf,
    pub open_file: bool,
    pub countdown: bool,
    pub dial: bool,
    pub tone: bool,
    pub charger: bool,
    pub headphones: bool,
    pub minutes: u16,
    pub wifi_transfer: bool,
    pub wifi_auto: bool,
    pub wifi_passive: bool,
    pub wifi_alias: String,
    pub wifi_favorite_enabled: bool,
    pub favorite_peer: Option<SavedPeer>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            version: 4,
            check_updates: true,
            accent: Accent::default(),
            position: Position::Center,
            idle_display: IdleDisplay::Eyes,
            eye_style: EyeStyle::default(),
            match_accent: true,
            eye_color: DEFAULT_EYE_COLOR,
            idle_width: DEFAULT_IDLE_WIDTH,
            military: false,
            battery: true,
            hide_full: true,
            hidden: false,
            reduced: Reduced::System,
            preset: SpringPreset::Default,
            features: Features::default(),
            pinned_folders: Vec::new(),
            floating: false,
            edge_only: false,
            activation: 0,
            delay: 250,
            shortcut: 0,
            hold: true,
            clock: true,
            seconds: false,
            percent: true,
            bolt: true,
            width: 328,
            radius: 18,
            top_radius: DEFAULT_TOP_RADIUS,
            custom: false,
            stiffness: 330,
            damping: 19,
            wheel: 2,
            equalizer: true,
            volume: true,
            brightness: true,
            replace_hud: true,
            caps: true,
            hud: 1400,
            limit: 6,
            expiry: 0,
            files: true,
            images: true,
            text: true,
            private: false,
            json: false,
            links: false,
            mic_key: false,
            device: String::new(),
            names: true,
            folder: PathBuf::new(),
            receive_folder: PathBuf::new(),
            open_file: true,
            countdown: true,
            dial: true,
            tone: true,
            charger: true,
            headphones: true,
            minutes: 25,
            wifi_transfer: true,
            wifi_auto: true,
            wifi_passive: false,
            wifi_alias: "WinIsland PC".into(),
            wifi_favorite_enabled: true,
            favorite_peer: None,
        }
    }
}
impl Options {
    // Preserve a preferred narrow width when temporarily switching to a layout
    // that needs space for the time, a full charge and the eyes' sideways gaze.
    pub fn idle_widths(&self) -> &'static [u16] {
        let minimum = match (self.idle_display, self.seconds) {
            (IdleDisplay::Eyes, _) => 96,
            (IdleDisplay::ClockBattery, false) => 160,
            (IdleDisplay::ClockBattery, true) => 184,
            (IdleDisplay::Both, false) => 232,
            (IdleDisplay::Both, true) => 256,
        };
        &IDLE_WIDTHS[IDLE_WIDTHS.partition_point(|w| *w < minimum)..]
    }
    pub fn display_width(&self) -> u16 {
        self.idle_width.max(self.idle_widths()[0])
    }
    pub fn eye_tint(&self) -> u32 {
        if self.match_accent {
            self.accent.foreground()
        } else {
            Accent {
                preset: None,
                custom: self.eye_color,
            }
            .foreground()
        }
    }
    pub fn pin_folder(&mut self, path: PathBuf) -> Option<usize> {
        if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
            return None;
        }
        if let Some(index) = self
            .pinned_folders
            .iter()
            .position(|p| p == &path || p.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
        {
            return Some(index);
        }
        self.pinned_folders.push(path);
        Some(self.pinned_folders.len() - 1)
    }
    fn path() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("WinIsland-Companion/settings.json"))
    }
    pub fn load() -> Self {
        std::env::var_os("APPDATA")
            .and_then(|base| Self::load_from(Path::new(&base)))
            .unwrap_or_default()
    }
    fn load_from(base: &Path) -> Option<Self> {
        ["WinIsland-Companion", "WinIsland-LocalSend", "WinIsland"]
            .into_iter()
            .find_map(|dir| {
                let mut settings =
                    Self::decode(&fs::read(base.join(dir).join("settings.json")).ok()?)?;
                // A LocalSend favorite never went through Companion phone pairing.
                if dir != "WinIsland-Companion" {
                    settings.favorite_peer = None;
                }
                Some(settings)
            })
    }
    fn decode(b: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }
        let version = serde_json::from_slice::<Header>(b).ok()?.version;
        let mut o: Self = serde_json::from_slice(b).ok()?;
        if version == 1 {
            o = Self {
                position: o.position,
                hidden: o.hidden,
                military: o.military,
                battery: o.battery,
                hide_full: o.hide_full,
                reduced: o.reduced,
                preset: o.preset,
                ..Self::default()
            };
        } else if version == 2 {
            o.wifi_transfer = true;
            o.wifi_passive = false;
            o.wifi_alias = "WinIsland PC".into();
            o.wifi_favorite_enabled = true;
            o.favorite_peer = None;
        } else if !matches!(version, 3 | 4) {
            return None;
        }
        // Removable drives may be offline. Validate the path without touching disk.
        for path in std::mem::take(&mut o.pinned_folders) {
            o.pin_folder(path);
        }
        o.version = 4;
        o.accent.validate();
        if o.eye_color > 0xffffff {
            o.eye_color = DEFAULT_EYE_COLOR;
        }
        if !TOP_RADII.contains(&o.top_radius) {
            o.top_radius = DEFAULT_TOP_RADIUS;
        }
        if !IDLE_WIDTHS.contains(&o.idle_width) {
            o.idle_width = DEFAULT_IDLE_WIDTH;
        }
        if !matches!(o.minutes, 5 | 15 | 25 | 45)
            || o.activation > 2
            || o.shortcut > 2
            || o.delay > 1400
            || !(300..=380).contains(&o.width)
            || !(9..=22).contains(&o.radius)
            || !(240..=480).contains(&o.stiffness)
            || !(11..=42).contains(&o.damping)
            || o.wheel > 10
            || !(600..=5000).contains(&o.hud)
            || !(1..=12).contains(&o.limit)
            || o.expiry > 3600
            || (!o.folder.as_os_str().is_empty() && !o.folder.is_absolute())
            || (!o.receive_folder.as_os_str().is_empty() && !o.receive_folder.is_absolute())
            || o.device.len() > 1024
            || o.wifi_alias.is_empty()
            || o.wifi_alias.len() > 48
            || o.favorite_peer.as_ref().is_some_and(|p| {
                let Ok(ip) = p.ip.parse::<std::net::Ipv4Addr>() else {
                    return true;
                };
                !winisland::localsend_proto::is_private_lan_ipv4(ip)
                    || p.port == 0
                    || p.alias.len() > 64
                    || (p.https && !winisland::localsend_proto::is_valid_sha256_hex(&p.fingerprint))
            })
        {
            return None;
        }
        Some(o)
    }
    pub fn save(&self) -> io::Result<()> {
        self.save_to(&Self::path().ok_or(io::ErrorKind::NotFound)?)
    }
    fn save_to(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&temp)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec_pretty(self)?)?;
            file.sync_all()?;
            drop(file);
            unsafe {
                MoveFileExW(
                    &HSTRING::from(temp.as_path()),
                    &HSTRING::from(path),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            }
            .map_err(io::Error::other)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}
const RUN: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
pub mod startup;
pub fn login() -> bool {
    unsafe {
        let mut bytes = 0;
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            w!("WinIslandCompanion"),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        ) == ERROR_SUCCESS
            && bytes > 2
    }
}
pub fn set_login(on: bool) -> bool {
    let Ok(path) = std::env::current_exe() else {
        return false;
    };
    let command: Vec<_> = format!("\"{}\" {}\0", path.display(), startup::ARGS)
        .encode_utf16()
        .collect();
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN, None, KEY_SET_VALUE, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let result = if on {
            RegSetValueExW(
                key,
                w!("WinIslandCompanion"),
                None,
                REG_SZ,
                Some(std::slice::from_raw_parts(
                    command.as_ptr().cast(),
                    command.len() * 2,
                )),
            )
        } else {
            RegDeleteValueW(key, w!("WinIslandCompanion"))
        };
        let _ = RegCloseKey(key);
        if result != ERROR_SUCCESS && (on || result != ERROR_FILE_NOT_FOUND) {
            return false;
        }
    }
    // The normal Windows Startup entry still works on managed PCs without task access.
    startup::sync(!on);
    true
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn companion_settings_take_precedence_over_previous_versions() {
        let root = std::env::temp_dir().join(format!("winisland-settings-{}", std::process::id()));
        for (dir, width) in [
            ("WinIsland", 310),
            ("WinIsland-LocalSend", 320),
            ("WinIsland-Companion", 330),
        ] {
            let options = Options {
                width,
                check_updates: false,
                favorite_peer: Some(SavedPeer {
                    alias: "Island AAAAAA".into(),
                    ip: "192.168.1.20".into(),
                    port: 53318,
                    https: true,
                    fingerprint: "A".repeat(64),
                }),
                ..Options::default()
            };
            options
                .save_to(&root.join(dir).join("settings.json"))
                .unwrap();
            let loaded = Options::load_from(&root).unwrap();
            assert_eq!(loaded.width, width);
            assert_eq!(loaded.favorite_peer.is_some(), dir == "WinIsland-Companion");
            assert!(!loaded.check_updates);
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn receive_folder_is_independent_of_download_monitoring() {
        let mut o = Options::decode(br#"{"version":4}"#).unwrap();
        assert!(o.receive_folder.as_os_str().is_empty());
        o.folder = r"C:\Watch".into();
        o.receive_folder = r"D:\Inbox".into();
        assert_eq!(
            Options::decode(&serde_json::to_vec(&o).unwrap()),
            Some(o.clone())
        );
        assert_eq!(
            crate::transfer::receive_folder(&o).unwrap(),
            o.receive_folder
        );
        o.receive_folder = "relative".into();
        assert!(Options::decode(&serde_json::to_vec(&o).unwrap()).is_none());
    }
    #[test]
    fn idle_style_survives_upgrade_and_round_trip() {
        let mut o = Options::decode(br#"{"version":4,"clock":false,"battery":true,"military":true,"seconds":true,"percent":false,"bolt":false,"width":380}"#).unwrap();
        assert_eq!(o.eye_style, EyeStyle::Vector);
        assert_eq!(o.idle_display, IdleDisplay::Eyes);
        assert!(o.check_updates);
        o.check_updates = false;
        assert_eq!(o.width, 380);
        assert_eq!(o.idle_width, 208);
        assert_eq!(o.top_radius, 10);
        o.top_radius = 0;
        assert!(o.match_accent);
        assert_eq!(o.eye_tint(), o.accent.foreground());
        o.match_accent = false;
        o.eye_color = 0xffbbaa;
        assert_eq!(o.eye_tint(), 0xffbbaa);
        o.idle_width = 112;
        o.idle_display = IdleDisplay::Both;
        o.eye_style = EyeStyle::Eilik;
        let json = serde_json::to_vec(&o).unwrap();
        assert_eq!(Options::decode(&json), Some(o));
        let repaired = Options::decode(br#"{"version":4,"width":380,"idle_width":0}"#).unwrap();
        assert_eq!((repaired.width, repaired.idle_width), (380, 208));
    }
    #[test]
    fn folders_migrate_and_survive_disabling() {
        let mut o = Options::decode(br#"{"version":4,"features":{"music":false}}"#).unwrap();
        assert!(o.features.quick_folders && o.pinned_folders.is_empty());
        assert_eq!(o.pin_folder(r"E:\Work".into()), Some(0));
        assert_eq!(o.pin_folder(r"e:\work".into()), Some(0));
        assert_eq!(o.pin_folder(r"F:\".into()), Some(1));
        o.features.quick_folders = false;
        let mut saved = o.clone();
        saved.pinned_folders.push("relative".into());
        assert_eq!(
            Options::decode(&serde_json::to_vec(&saved).unwrap()),
            Some(o)
        );
    }
    #[test]
    fn defaults_and_migration() {
        let o = Options::default();
        assert!(!o.features.clipboard && o.open_file);
        let v = Options::decode(
            br#"{"version":1,"preset":"smooth","reduced":"false","features":{"clipboard":true}}"#,
        )
        .unwrap();
        assert_eq!(v.preset, SpringPreset::Smooth);
        assert_eq!(v.reduced, Reduced::Off);
        assert!(!v.features.clipboard);
        assert_eq!(v.version, 4);
        assert!(v.wifi_transfer && !v.wifi_passive && v.wifi_favorite_enabled);
        let v2 = Options::decode(br#"{"version":2,"width":350,"limit":8}"#).unwrap();
        assert_eq!(v2.version, 4);
        assert_eq!(v2.width, 350);
        assert_eq!(v2.limit, 8);
        assert!(v2.wifi_transfer && !v2.wifi_passive);
        for bad in [
            r#"{"features":{"clipboard":true}}"#,
            r#"{"version":42}"#,
            r#"{"version":2,"limit":0}"#,
            r#"{"version":3,"limit":0}"#,
            r#"{"version":3,"wifi_alias":""}"#,
            r#"{"version":3,"favorite_peer":{"alias":"Phone","ip":"8.8.8.8","port":53317,"https":true,"fingerprint":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}}"#,
            r#"{"version":2,"features":{"clipboard":"true"}}"#,
            "{",
        ] {
            assert!(Options::decode(bad.as_bytes()).is_none());
        }
    }
    #[test]
    fn accent_upgrade_preserves_phone_and_recovers_from_invalid_colors() {
        let old = br#"{"version":3,"width":350,"favorite_peer":{"alias":"Phone","ip":"192.168.0.12","port":53317,"https":true,"fingerprint":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}}"#;
        let mut o = Options::decode(old).unwrap();
        assert_eq!(o.version, 4);
        assert_eq!(o.accent, Accent::default());
        assert!(!o.edge_only);
        o.edge_only = true;
        assert_eq!(o.favorite_peer.as_ref().unwrap().alias, "Phone");
        o.accent = Accent {
            preset: None,
            custom: 0x1357df,
        };
        assert_eq!(
            Options::decode(&serde_json::to_vec(&o).unwrap()),
            Some(o.clone())
        );
        o.accent = Accent {
            preset: Some(100),
            custom: 0x1000000,
        };
        let repaired = Options::decode(&serde_json::to_vec(&o).unwrap()).unwrap();
        assert_eq!(repaired.accent, Accent::default());
        assert_eq!(repaired.favorite_peer, o.favorite_peer);
        assert_eq!(repaired.width, 350);
    }
    #[test]
    fn atomic_replace() {
        let p = std::env::temp_dir().join(format!("winisland-test-{}.json", std::process::id()));
        let mut o = Options::default();
        o.save_to(&p).unwrap();
        o.military = true;
        o.accent = Accent {
            preset: Some(4),
            custom: 0x5522bb,
        };
        o.save_to(&p).unwrap();
        assert_eq!(Some(o), Options::decode(&fs::read(&p).unwrap()));
        fs::remove_file(p).unwrap();
    }
}
