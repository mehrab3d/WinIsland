use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::HashMap,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, sync_channel},
    time::{Duration, Instant, SystemTime},
};
use windows::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
pub const READY: u32 = WM_APP + 45;
pub struct Watch {
    pub folder: PathBuf,
    _watcher: RecommendedWatcher,
    pub results: Receiver<PathBuf>,
}
fn candidate(p: &Path) -> bool {
    let Some(name) = p.file_name() else {
        return false;
    };
    let name = name.to_string_lossy().to_lowercase();
    !name.starts_with(['.', '~'])
        && ![
            ".crdownload",
            ".part",
            ".tmp",
            ".download",
            ".partial",
            ".opdownload",
            ".temp",
            ".filepart",
            "desktop.ini",
        ]
        .iter()
        .any(|ext| name.ends_with(ext))
}
fn stamp(p: &Path) -> Option<(u64, SystemTime)> {
    let m = p.symlink_metadata().ok()?;
    (m.is_file() && m.len() > 0).then_some((m.len(), m.modified().ok()?))
}
impl Watch {
    pub fn new(hwnd: HWND, folder: PathBuf) -> notify::Result<Self> {
        let (tx, rx) = sync_channel(128);
        let (out, results) = sync_channel(8);
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            if let Ok(e) = result
                && matches!(e.kind, EventKind::Create(_) | EventKind::Modify(_))
            {
                for path in e.paths.into_iter().filter(|p| candidate(p)) {
                    let _ = tx.try_send(path);
                }
            }
        })?;
        watcher.watch(&folder, RecursiveMode::NonRecursive)?;
        let host = hwnd.0 as usize;
        std::thread::spawn(move || {
            let mut pending = HashMap::new();
            let mut sent: HashMap<PathBuf, ((u64, SystemTime), Instant)> = HashMap::new();
            loop {
                let now = Instant::now();
                let wait = pending
                    .values()
                    .map(|(when, _, _): &(Instant, _, _)| when.saturating_duration_since(now))
                    .min();
                let event = match wait {
                    None => rx.recv().ok(),
                    Some(d) => match rx.recv_timeout(d) {
                        Ok(p) => Some(p),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                        Err(_) => break,
                    },
                };
                if let Some(path) = event {
                    if pending.len() < 64 || pending.contains_key(&path) {
                        pending.insert(
                            path,
                            (Instant::now() + Duration::from_millis(550), None, 0u8),
                        );
                    }
                } else if wait.is_none() {
                    break;
                }
                let now = Instant::now();
                sent.retain(|_, (_, t)| now.duration_since(*t) < Duration::from_secs(30));
                pending.retain(|path, (when, last, attempts)| {
                    if *when > now {
                        return true;
                    }
                    let Some(current) = stamp(path) else {
                        return false;
                    };
                    if sent.get(path).is_some_and(|(s, _)| *s == current) {
                        return false;
                    }
                    if *last == Some(current)
                        && std::fs::OpenOptions::new()
                            .read(true)
                            .share_mode(1)
                            .open(path)
                            .is_ok()
                    {
                        if sent.len() >= 128 {
                            sent.clear();
                        }
                        sent.insert(path.clone(), (current, now));
                        if out.try_send(path.clone()).is_ok() {
                            unsafe {
                                let _ = PostMessageW(
                                    Some(HWND(host as _)),
                                    READY,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                        return false;
                    }
                    *last = Some(current);
                    *when = now + Duration::from_millis(750);
                    *attempts += 1;
                    *attempts < 80
                });
            }
        });
        Ok(Self {
            folder,
            _watcher: watcher,
            results,
        })
    }
}
#[test]
fn partial_names_are_skipped() {
    for name in [
        "a.Part",
        "b.tmp",
        "c.CRDOWNLOAD",
        ".a",
        "~foo",
        "d.download",
    ] {
        assert!(!candidate(Path::new(name)))
    }
    assert!(candidate(Path::new("done.pdf")));
}
#[test]
fn stable_rename() {
    let root = std::env::temp_dir().join(format!("winisland-notify-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let watch = Watch::new(HWND::default(), root.clone()).unwrap();
    let temp = root.join("file.part");
    let done = root.join("file.txt");
    std::thread::sleep(Duration::from_millis(180));
    std::fs::write(&temp, b"synthetic").unwrap();
    std::fs::rename(&temp, &done).unwrap();
    let result = watch.results.recv_timeout(Duration::from_secs(6));
    let duplicate = watch.results.recv_timeout(Duration::from_millis(200));
    drop(watch);
    std::fs::remove_file(&done).unwrap();
    std::fs::remove_dir(&root).unwrap();
    assert_eq!(result.unwrap(), done);
    assert!(duplicate.is_err());
}
