//! Network and file work stays off the overlay thread. Poll only while a
//! worker is running so nested Win32 menus can't consume a completion message.
mod github;
mod pill;
use crate::{
    settings::update::{Choice, Prompt},
    transfer,
};
use github::{CURRENT, Update};
pub use pill::Pill;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
};
use windows::{
    Win32::{
        Foundation::HWND,
        Storage::FileSystem::FILE_SHARE_READ,
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::{HSTRING, w},
};

pub const CHECK: usize = 0x574915;
pub const POLL: usize = 0x574916;
const DAY: u32 = 24 * 60 * 60 * 1000;

pub struct Installer {
    path: PathBuf,
    // Keep the verified file read-only until Windows has opened Setup.
    _guard: File,
}

impl Installer {
    fn download(update: Update) -> Result<Self, String> {
        let bytes = update.download()?;
        let dir = transfer::downloads().map_err(|e| format!("Cannot find Downloads. {e}"))?;
        let mut suffix = [0; 6];
        graviola::random::fill(&mut suffix)
            .map_err(|_| "Cannot create a unique installer name.")?;
        let path = dir.join(format!(
            "WinIsland-Setup-{}-{}.exe",
            update.tag,
            winisland::localsend_proto::hex_upper(&suffix)
        ));
        Self::save(&path, &bytes)
            .map_err(|e| format!("Cannot save and verify the installer in Downloads. {e}"))
    }

    fn save(path: &Path, bytes: &[u8]) -> io::Result<Self> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(path)?;
        let result = (|| {
            // Preserve Windows' Internet security prompts for this download.
            let mut zone = path.as_os_str().to_owned();
            zone.push(":Zone.Identifier");
            fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            let mut guard = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .open(path)?;
            let mut saved = Vec::new();
            (&mut guard)
                .take(bytes.len() as u64 + 1)
                .read_to_end(&mut saved)?;
            if saved != bytes {
                return Err(io::Error::other("The saved file changed."));
            }
            Ok(Self {
                path: path.to_owned(),
                _guard: guard,
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }

    // Called only after explicit confirmation and normal overlay shutdown.
    pub fn open(self) {
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(self.path.as_path()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            info(
                HWND::default(),
                &format!(
                    "Setup did not open. You can run it from Downloads.\n\n{}",
                    self.path.display()
                ),
            );
        }
    }
}

fn info(window: HWND, message: &str) {
    unsafe {
        let _ = MessageBoxW(
            Some(window),
            &HSTRING::from(message),
            w!("WinIsland updates"),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        );
    }
}
fn confirm(window: HWND, message: &str) -> bool {
    unsafe {
        MessageBoxW(
            Some(window),
            &HSTRING::from(message),
            w!("WinIsland updates"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_SETFOREGROUND,
        ) == IDYES
    }
}

enum Response {
    Checked(Option<Update>),
    Saved(Installer),
}

#[derive(Default)]
pub struct Updater {
    worker: Option<JoinHandle<Result<Response, String>>>,
    manual: bool,
    downloading: bool,
    available: Option<Update>,
    pending_prompt: bool,
    prompt: Option<Prompt>,
    pub pill: Option<Pill>,
    pub install: Option<Installer>,
}

impl Updater {
    pub fn label(&self) -> String {
        if self.downloading {
            "Downloading update…".into()
        } else if self.worker.is_some() {
            "Checking for updates…".into()
        } else if let Some(u) = &self.available {
            format!("Download WinIsland {}…", u.tag)
        } else {
            "Check for updates…".into()
        }
    }

    pub fn schedule(window: HWND, enabled: bool) {
        unsafe {
            if enabled {
                SetTimer(Some(window), CHECK, 30_000, None);
            } else {
                let _ = KillTimer(Some(window), CHECK);
            }
        }
    }

    fn start(&mut self, window: HWND, update: Option<Update>, manual: bool) {
        let downloading = update.is_some();
        let worker = thread::Builder::new()
            .name("updates".into())
            .spawn(move || match update {
                None => github::check().map(Response::Checked),
                Some(u) => Installer::download(u).map(Response::Saved),
            });
        match worker {
            Ok(worker) => {
                self.worker = Some(worker);
                self.manual = manual;
                self.downloading = downloading;
                unsafe {
                    SetTimer(Some(window), POLL, 300, None);
                }
            }
            Err(e) if manual => info(window, &format!("Could not start the updater. {e}")),
            Err(_) => {}
        }
    }

    pub fn automatic(&mut self, window: HWND, enabled: bool) {
        if enabled {
            unsafe {
                SetTimer(Some(window), CHECK, DAY, None);
            }
            if self.worker.is_none() && self.prompt.is_none() {
                self.start(window, None, false);
            }
        }
    }

    pub fn request(&mut self, window: HWND) {
        self.pill = None;
        if self.worker.is_some() {
            self.manual = true;
            return;
        }
        if self.available.is_some() {
            self.show_prompt(window, true);
        } else {
            self.start(window, None, true);
        }
    }

    pub fn present_pending(&mut self, window: HWND, enabled: bool, allowed: bool) {
        if !enabled {
            self.pending_prompt = false;
        } else if self.pending_prompt && allowed {
            self.show_prompt(window, false);
        }
    }

    fn show_prompt(&mut self, window: HWND, manual: bool) {
        self.pending_prompt = false;
        let Some(update) = &self.available else {
            return;
        };
        if self.prompt.is_none() {
            self.prompt = Prompt::new(&update.tag).ok();
        }
        if let Some(prompt) = &self.prompt {
            prompt.show(manual);
        } else if confirm(
            window,
            &format!(
                "WinIsland {} is available. You have v{CURRENT}.\n\nDownload the installer from github.com/mehrab3d/WinIsland? You can choose when to install it.",
                update.tag
            ),
        ) {
            self.choose(window, Choice::Update);
        }
    }

    fn choose(&mut self, window: HWND, choice: Choice) {
        self.prompt = None;
        self.pill = None;
        if choice == Choice::Update
            && let Some(update) = self.available.take()
        {
            self.start(window, Some(update), true);
        }
    }

    pub fn dispatch_prompt(&mut self, window: HWND, msg: &MSG) -> bool {
        let Some(prompt) = &self.prompt else {
            return false;
        };
        if !prompt.owns(msg) {
            return false;
        }
        if let Some(choice) = prompt.dispatch(msg) {
            self.choose(window, choice);
        }
        true
    }

    pub fn poll(&mut self, window: HWND, enabled: bool, busy: impl Fn() -> bool) {
        if !self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(window), POLL);
        }
        self.downloading = false;
        let result = self
            .worker
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err("The update check stopped unexpectedly.".into()));
        if !enabled && !self.manual {
            return;
        }
        match result {
            Ok(Response::Checked(None)) => {
                self.pending_prompt = false;
                self.pill = None;
                self.available = None;
                if self.manual {
                    info(window, &format!("WinIsland v{CURRENT} is up to date."));
                }
            }
            Ok(Response::Checked(Some(update))) => {
                // The notification has a short lifetime. The independent prompt
                // stays open until a choice, even if the pill is dismissed.
                if !self.manual {
                    self.pill = Pill::new(&update.tag).ok();
                    self.pending_prompt = true;
                }
                self.available = Some(update);
                if self.manual {
                    self.request(window);
                }
            }
            Ok(Response::Saved(setup)) => {
                let later = format!(
                    "Finish the Wi-Fi transfer first. Then quit WinIsland and run the verified installer.\n\n{}",
                    setup.path.display()
                );
                if busy() {
                    info(window, &later);
                } else if confirm(
                    window,
                    &format!(
                        "The installer passed verification.\n\nClose WinIsland and open Setup now? Your settings will be kept. To install later, choose No and run this file after quitting WinIsland.\n\n{}",
                        setup.path.display()
                    ),
                ) {
                    if busy() {
                        info(window, &later);
                    } else {
                        self.install = Some(setup);
                    }
                }
            }
            Err(e) if self.manual => info(
                window,
                &format!(
                    "{e}\n\nYou can also visit github.com/mehrab3d/WinIsland/releases/latest."
                ),
            ),
            Err(_) => unsafe {
                SetTimer(Some(window), CHECK, 60 * 60 * 1000, None);
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checked(manual: bool, enabled: bool) -> Updater {
        let mut updater = Updater {
            manual,
            worker: Some(thread::spawn(|| {
                let release = serde_json::json!({
                    "tag_name":"v0.4.0", "draft":false, "prerelease":false,
                    "assets":[{"name":"WinIsland-Setup.exe","state":"uploaded","size":3,
                        "digest":format!("sha256:{}", "a".repeat(64))}]
                });
                github::parse(release.to_string().as_bytes(), CURRENT).map(Response::Checked)
            })),
            ..Default::default()
        };
        while !updater.worker.as_ref().unwrap().is_finished() {
            thread::yield_now();
        }
        updater.poll(HWND::default(), enabled, || false);
        updater
    }

    #[test]
    fn automatic_prompt_survives_pill_and_later_keeps_tray_download() {
        let w = HWND::default();
        let mut updater = checked(false, true);
        assert!(updater.pill.is_some());
        updater.present_pending(w, true, false);
        assert!(updater.prompt.is_none());
        updater.present_pending(w, true, true);
        let hwnd = updater.prompt.as_ref().unwrap().handle();
        updater.pill = None;
        updater.present_pending(w, true, false);
        updater.present_pending(w, true, true);
        assert!(unsafe { IsWindow(Some(hwnd)) }.as_bool());
        updater.request(w);
        assert_eq!(updater.prompt.as_ref().unwrap().handle(), hwnd);
        updater.choose(w, Choice::Later);
        assert!(updater.worker.is_none() && updater.install.is_none());
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        updater.present_pending(w, true, true);
        assert!(updater.prompt.is_none());
        assert_eq!(updater.label(), "Download WinIsland v0.4.0…");
        updater.request(w);
        assert!(updater.prompt.is_some());
    }

    #[test]
    fn disabling_checks_suppresses_pending_prompts_but_allows_manual_checks() {
        let mut updater = checked(false, false);
        updater.present_pending(HWND::default(), true, true);
        assert!(updater.prompt.is_none() && updater.pill.is_none());
        let mut updater = checked(false, true);
        updater.present_pending(HWND::default(), false, true);
        updater.present_pending(HWND::default(), true, true);
        assert!(updater.prompt.is_none());
        let updater = checked(true, false);
        assert!(updater.prompt.is_some() && updater.pill.is_none());
    }

    #[test]
    fn saved_file_retains_internet_zone_and_is_never_overwritten() {
        let path = std::env::temp_dir().join(format!("WinIsland-{}-test.bin", std::process::id()));
        let saved = Installer::save(&path, b"test").unwrap();
        let mut zone = path.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        assert!(fs::read_to_string(zone).unwrap().contains("ZoneId=3"));
        assert!(fs::write(&path, b"replace").is_err());
        drop(saved);
        assert!(Installer::save(&path, b"replace").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"test");
        fs::remove_file(path).unwrap();
    }
}
