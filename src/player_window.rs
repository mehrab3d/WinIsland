//! Bring an existing media window forward. Never execute a session ID or a title.
use crate::audio::Track;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Storage::{
            EnhancedStorage::PKEY_AppUserModel_ID, Packaging::Appx::GetApplicationUserModelId,
        },
        System::{
            Com::StructuredStorage::{PropVariantClear, PropVariantToString},
            Threading::*,
        },
        UI::{Shell::PropertiesSystem::*, WindowsAndMessaging::*},
    },
    core::{BOOL, PWSTR},
};

fn window_id(hwnd: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let mut value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let mut buf = [0; 256];
        let result = PropVariantToString(&value, &mut buf);
        let _ = PropVariantClear(&mut value);
        result.ok()?;
        let end = buf.iter().position(|c| *c == 0)?;
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

fn process_info(hwnd: HWND) -> Option<(String, String)> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut id = [0; 256];
        let mut len = id.len() as u32;
        let packaged =
            GetApplicationUserModelId(process, &mut len, Some(PWSTR(id.as_mut_ptr()))).is_ok();
        let app = if packaged {
            String::from_utf16_lossy(&id[..len.saturating_sub(1) as usize])
        } else {
            String::new()
        };
        let mut path = [0; 1024];
        let mut len = path.len() as u32;
        // Get the executable name from the same process used for the app ID.
        let exe = if QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
        {
            String::from_utf16_lossy(&path[..len as usize])
                .rsplit('\\')
                .next()
                .unwrap_or_default()
                .to_lowercase()
        } else {
            String::new()
        };
        let _ = CloseHandle(process);
        Some((app, exe))
    }
}

// Media sessions identify an application, not a particular browser tab. Prefer
// a matching caption within that application, then the topmost matching window.
fn rank(track: &Track, id: &str, exe: &str, caption: &str) -> u8 {
    let source = track.source.to_lowercase();
    if source.is_empty() {
        return 0;
    }
    let name = exe.strip_suffix(".exe").unwrap_or(exe);
    let alias = match name {
        "chrome" => source == "google chrome" || source.starts_with("chrome."),
        "msedge" => source == "microsoft edge" || source.starts_with("msedge."),
        "firefox" => source.starts_with("mozilla.firefox"),
        "brave" => source.starts_with("brave."),
        _ => false,
    };
    let exact = track.source.eq_ignore_ascii_case(id);
    if !(exact || alias || source == name || source.rsplit('\\').next() == Some(exe)) {
        return 0;
    }
    let title = track.title.trim().to_lowercase();
    let matches = !title.is_empty() && caption.to_lowercase().contains(&title);
    1 + u8::from(exact) + 2 * u8::from(matches)
}

struct Search<'a> {
    track: &'a Track,
    best: HWND,
    score: u8,
}
unsafe extern "system" fn consider(hwnd: HWND, data: LPARAM) -> BOOL {
    unsafe {
        let search = &mut *(data.0 as *mut Search<'_>);
        if !IsWindowVisible(hwnd).as_bool()
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0
        {
            return TRUE;
        }
        let mut title = [0; 512];
        let n = GetWindowTextW(hwnd, &mut title) as usize;
        let mut cloaked: u32 = 0;
        if n == 0
            || (DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4).is_ok()
                && cloaked != 0)
        {
            return TRUE;
        }
        let Some((app, exe)) = process_info(hwnd) else {
            return TRUE;
        };
        let id = if app.is_empty() {
            window_id(hwnd).unwrap_or_default()
        } else {
            app
        };
        let score = rank(
            search.track,
            &id,
            &exe,
            &String::from_utf16_lossy(&title[..n]),
        );
        if score > search.score {
            search.best = hwnd;
            search.score = score;
        }
        BOOL::from(score < 4)
    }
}

pub fn activate(track: &Track) -> bool {
    let mut search = Search {
        track,
        best: HWND::default(),
        score: 0,
    };
    unsafe {
        let _ = EnumWindows(Some(consider), LPARAM((&raw mut search) as isize));
        if search.score == 0 {
            return false;
        }
        if IsIconic(search.best).as_bool() {
            let _ = ShowWindowAsync(search.best, SW_RESTORE);
        }
        SetForegroundWindow(search.best).as_bool()
    }
}

#[test]
fn prefers_playing_browser_window_and_ignores_unrelated_titles() {
    let mut track = Track {
        source: "chrome.exe".into(),
        title: "My Video".into(),
        ..Default::default()
    };
    let score = |exe, title| rank(&track, "", exe, title);
    assert!(score("chrome.exe", "My Video - YouTube") > score("chrome.exe", "Mail"));
    assert_eq!(score("notepad.exe", "My Video"), 0);
    track.source = "ExampleApp_abc!Music".into();
    assert!(rank(&track, "ExampleApp_abc!Music", "host.exe", "Music") > 0);
    track.source.clear();
    assert_eq!(rank(&track, "", "", "My Video"), 0);
}
