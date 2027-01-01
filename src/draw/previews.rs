//! Shell image providers run off the UI thread. Only small BGRA buffers cross
//! threads, and each Direct2D bitmap stays with the painter that created it.
use super::*;
use crate::transfer::Item;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc,
};
use windows::{
    Win32::{
        System::Ole::{OleInitialize, OleUninitialize},
        UI::Shell::*,
    },
    core::HSTRING,
};

pub const READY: u32 = WM_APP + 57;
const SIDE: i32 = 96;
const PREVIEW_SIZE: f32 = 48.;
const ICON_SIZE: f32 = 40.;

struct Pixels {
    size: D2D_SIZE_U,
    bgra: Vec<u32>,
}

impl Pixels {
    fn from_bitmap(handle: HBITMAP) -> Option<Self> {
        let mut b = BITMAP::default();
        unsafe {
            if GetObjectW(
                handle.into(),
                size_of::<BITMAP>() as _,
                Some((&raw mut b).cast()),
            ) == 0
                || !(1..=SIDE).contains(&b.bmWidth)
                || !(1..=SIDE).contains(&b.bmHeight)
            {
                return None;
            }
            let size = D2D_SIZE_U {
                width: b.bmWidth as _,
                height: b.bmHeight as _,
            };
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as _,
                    biWidth: b.bmWidth,
                    biHeight: -b.bmHeight,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u32; (size.width * size.height) as usize];
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let lines = GetDIBits(
                dc,
                handle,
                0,
                size.height,
                Some(bgra.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(dc);
            if lines != b.bmHeight {
                return None;
            }
            // Some providers return opaque BGRX instead of a premultiplied DIB.
            if bgra.iter().all(|p| p >> 24 == 0) {
                for pixel in &mut bgra {
                    *pixel |= 0xff000000;
                }
            }
            Some(Self { size, bgra })
        }
    }
    fn bitmap(self, target: &ID2D1RenderTarget) -> Option<ID2D1Bitmap> {
        unsafe {
            target
                .CreateBitmap(
                    self.size,
                    Some(self.bgra.as_ptr().cast()),
                    self.size.width * 4,
                    &D2D1_BITMAP_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.,
                        dpiY: 96.,
                    },
                )
                .ok()
        }
    }
}

fn is_image(path: &Path) -> bool {
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "jfif"
            | "bmp"
            | "gif"
            | "tif"
            | "tiff"
            | "webp"
            | "avif"
            | "heic"
            | "heif"
            | "svg"
            | "ico"
            | "jxl"
            | "dng"
            | "raw"
    )
}

fn load(path: &Path) -> Option<Pixels> {
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let size = SIZE { cx: SIDE, cy: SIDE };
        let handle = factory
            .GetImage(
                size,
                if is_image(path) {
                    SIIGBF_RESIZETOFIT
                } else {
                    SIIGBF_ICONONLY
                },
            )
            .ok()?;
        let pixels = Pixels::from_bitmap(handle);
        let _ = DeleteObject(handle.into());
        pixels
    }
}

#[derive(Default)]
pub(super) struct Previews {
    cache: HashMap<PathBuf, Option<ID2D1Bitmap>>,
    pending: Option<mpsc::Receiver<(PathBuf, Option<Pixels>)>>,
    rows: Vec<Option<ID2D1Bitmap>>,
}

impl Previews {
    fn sync(&mut self, window: HWND, target: &ID2D1RenderTarget, tray: &[Item]) {
        self.cache
            .retain(|path, _| tray.iter().any(|item| item.file_path() == Some(path)));
        if let Some(rx) = &self.pending {
            loop {
                match rx.try_recv() {
                    Ok((path, pixels)) => {
                        if tray.iter().any(|item| item.file_path() == Some(&path)) {
                            self.cache
                                .insert(path, pixels.and_then(|p| p.bitmap(target)));
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.pending = None;
                        break;
                    }
                }
            }
        }
        self.rows.clear();
        self.rows.extend(tray.iter().map(|item| {
            item.file_path()
                .and_then(|p| self.cache.get(p))
                .cloned()
                .flatten()
        }));
        if self.pending.is_some() {
            return;
        }
        let paths: Vec<_> = tray
            .iter()
            .filter_map(Item::file_path)
            .filter(|p| !self.cache.contains_key(*p))
            .map(Path::to_owned)
            .collect();
        if paths.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let host = window.0 as usize;
        let worker = std::thread::Builder::new()
            .name("tray-previews".into())
            .spawn(move || {
                let notify = || unsafe {
                    let _ = PostMessageW(Some(HWND(host as _)), READY, WPARAM(0), LPARAM(0));
                };
                let com = unsafe { OleInitialize(None) }.is_ok();
                for path in paths {
                    let pixels = if com { load(&path) } else { None };
                    if tx.send((path, pixels)).is_err() {
                        break;
                    }
                    notify();
                }
                if com {
                    unsafe { OleUninitialize() };
                }
                drop(tx);
                notify();
            });
        if worker.is_ok() {
            self.pending = Some(rx);
        }
    }
}

impl Painter {
    pub fn sync_previews(&mut self, window: HWND, tray: &[Item]) {
        self.previews.sync(window, &self.target, tray);
    }
    pub(super) fn tray_preview(
        &self,
        index: usize,
        name: &str,
        cx: f32,
        y: f32,
        cell: f32,
        alpha: f32,
    ) -> Result<()> {
        // Keep the right edge clear of the remove disk, even with four columns.
        let max_half_width = (cell * 0.5 - 18.).max(0.);
        if let Some(Some(bitmap)) = self.previews.rows.get(index) {
            unsafe {
                let size = bitmap.GetSize();
                let half = if is_image(Path::new(name)) {
                    PREVIEW_SIZE
                } else {
                    ICON_SIZE
                } / 2.;
                let scale = (half.min(max_half_width) / size.width).min(half / size.height);
                let (rx, ry) = (size.width * scale, size.height * scale);
                self.target.DrawBitmap(
                    bitmap,
                    Some(&rect(cx - rx, y - ry, cx + rx, y + ry)),
                    alpha,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        } else {
            let ext = Path::new(name)
                .extension()
                .and_then(|s| s.to_str())
                .filter(|s| s.len() <= 3 && s.chars().all(|c| c.is_ascii_alphanumeric()))
                .map(str::to_ascii_uppercase)
                .unwrap_or_else(|| "···".into());
            let tint = if ext == "PDF" { 0xff8983 } else { 0xb8c8db };
            self.color(tint, 0.18 * alpha);
            let half = (ICON_SIZE / 2.).min(max_half_width);
            let tile = rect(cx - half, y - half, cx + half, y + half);
            unsafe {
                self.target
                    .FillRoundedRectangle(&round(tile, 6.), &self.ink);
            }
            self.color(tint, alpha);
            self.label(&ext, &self.badge, tile, DWRITE_TEXT_ALIGNMENT_CENTER)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        draw::tests::{capture, pixels},
        idle,
    };
    use std::fs;

    #[test]
    fn shell_previews_follow_tray_items_and_clear_on_removal() -> Result<()> {
        let root = std::env::temp_dir().join(format!("wi-icons-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let files = [
            "Sunset.bmp",
            "Project notes.pdf",
            "Release checklist.txt",
            "Workspace",
            "Assets.zip",
        ]
        .map(|s| root.join(s));
        // An asymmetric bitmap makes a thumbnail distinguishable from a type icon.
        let mut dib = vec![0u8; 40];
        dib[..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&96u32.to_le_bytes());
        dib[8..12].copy_from_slice(&64u32.to_le_bytes());
        dib[12..16].copy_from_slice(&[1, 0, 24, 0]);
        for y in 0i32..64 {
            for x in 0i32..96 {
                let color = if (x - 65).pow(2) + (y - 40).pow(2) < 170 {
                    [80, 215, 255]
                } else if y < 25 - (x - 30).abs() / 2 || y < 32 - (x - 87).abs() / 2 {
                    [100, 53, 45]
                } else {
                    [120 + y as u8, 114, 246]
                };
                dib.extend_from_slice(&color);
            }
        }
        let mut bmp = winisland::localsend_proto::bmp_file_header(&dib)
            .unwrap()
            .to_vec();
        bmp.extend_from_slice(&dib);
        fs::write(&files[0], bmp).unwrap();
        for i in [1, 2, 4] {
            fs::write(&files[i], b"sample").unwrap();
        }
        fs::create_dir(&files[3]).unwrap();
        let mut items = files.map(Item::File);
        let mut p = Painter::new(144)?;
        let window = HWND::default();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            p.sync_previews(window, &items);
            if p.previews.pending.is_none() {
                break;
            }
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(p.previews.rows.iter().all(Option::is_some));
        let first = p.previews.rows[0].clone();
        let mut m = idle::Motion::default();
        m.reduced = true;
        m.set_open(true);
        for (wifi_transfer, offset, name) in [
            (true, 0, "previews-false"),
            (true, 240, "previews-true"),
            (false, 0, "four-columns"),
        ] {
            let o = crate::prefs::Options {
                width: 300,
                wifi_transfer,
                ..Default::default()
            };
            let mut v = view::View::build(view::Content {
                audio: &Default::default(),
                timer: "",
                paused: false,
                tray: &items,
                send_queue: &[],
                share: None,
                alert: None,
                drag: Default::default(),
                open: true,
                focus: None,
                options: &o,
            });
            v.fit_tray(&mut view::TrayMenu { offset });
            m.expanded = v.size(true, &o);
            p.scene.update(v, &m, false);
            let s = m.step(1.);
            p.paint(s, &Eyes::default())?;
            capture(&p, name);
            let panel = p.scene.view.panel(p.layout(s));
            let stride = p.surface.bounds.right as usize;
            let mut sunset = 0;
            for (index, pixel) in pixels(&p).iter().enumerate() {
                let [b, g, r, _] = pixel.to_le_bytes();
                if r > 220 && (96..135).contains(&g) && (106..210).contains(&b) {
                    let x = (index % stride) as f32 / p.scale;
                    if x >= panel.start && x < panel.start + 6. + panel.cell {
                        // The first thumbnail must stop before its remove disk.
                        assert!(offset != 0 || x < panel.remove(0).x + 3.);
                        sunset += 1;
                    }
                }
            }
            assert_eq!(sunset > 150, offset == 0);
        }
        if std::env::var_os("WINISLAND_TRAY_REPLAY").is_some() {
            let options = crate::prefs::Options::default();
            let audio = crate::audio::Snapshot {
                track: Some(crate::audio::Track {
                    title: "Midnight Drive".into(),
                    artist: "Studio session".into(),
                    toggle: true,
                    playing: true,
                    seek: true,
                    position: 127,
                    length: 380,
                    ..Default::default()
                }),
                output: "Speakers".into(),
                ..Default::default()
            };
            let mut v = view::View::build(view::Content {
                audio: &audio,
                timer: "",
                paused: false,
                tray: &items,
                send_queue: &[],
                share: None,
                alert: None,
                drag: Default::default(),
                open: true,
                focus: None,
                options: &options,
            });
            m.expanded = v.size(true, &options);
            let shape = m.step(1.);
            p.ensure_height(shape.height)?;
            for i in 0..=60 {
                v.fit_tray(&mut view::TrayMenu { offset: i * 4 });
                p.scene.update(v.clone(), &m, false);
                p.paint(shape, &Eyes::default())?;
                capture(&p, &format!("reopen-{i:02}"));
            }
        }
        for wifi_transfer in [true, false] {
            let options = crate::prefs::Options {
                wifi_transfer,
                ..Default::default()
            };
            let v = view::View::build(view::Content {
                audio: &Default::default(),
                timer: "",
                paused: false,
                tray: &items[..3],
                send_queue: &[],
                share: None,
                alert: None,
                drag: crate::transfer::DropZone::Tray,
                open: false,
                focus: None,
                options: &options,
            });
            m.set_open(false);
            m.compact = v.size(false, &options);
            p.scene.update(v, &m, false);
            p.paint(m.step(1.), &Eyes::default())?;
            capture(&p, &format!("drop-icons-{wifi_transfer}"));
            assert!(
                pixels(&p)
                    .iter()
                    .filter(|px| **px & 0xff0000 > 0xe00000 && **px & 0xff < 200)
                    .count()
                    > 150
            );
        }
        if std::env::var_os("WINISLAND_DROP_REPLAY").is_some() {
            let options = crate::prefs::Options::default();
            let mut motion = idle::Motion::default();
            let eyes = Eyes::default();
            for i in 0..180 {
                let drag = match i {
                    18..=72 | 101..=116 | 134..=155 => crate::transfer::DropZone::Tray,
                    117..=133 => crate::transfer::DropZone::Send,
                    _ => crate::transfer::DropZone::None,
                };
                let count = match i {
                    0..=56 => 0,
                    57..=139 => 1,
                    _ => 2,
                };
                let v = view::View::build(view::Content {
                    audio: &Default::default(),
                    timer: "",
                    paused: false,
                    tray: &items[..count],
                    send_queue: &[],
                    share: None,
                    alert: None,
                    drag,
                    open: false,
                    focus: None,
                    options: &options,
                });
                let target = v.size(false, &options);
                if motion.compact != target {
                    motion.compact = target;
                    motion.wake();
                }
                p.scene.update(v, &motion, i > 0);
                let s = motion.step(1. / 60.);
                p.scene.step(1. / 60., &motion);
                p.paint(s, &eyes)?;
                capture(&p, &format!("drop-motion-{i:03}"));
            }
        }
        items.swap(0, 2);
        p.sync_previews(window, &items);
        assert_eq!(p.previews.rows[2], first);
        p.sync_previews(window, &[]);
        assert!(p.previews.rows.is_empty() && p.previews.cache.is_empty());
        fs::remove_dir_all(root).unwrap();
        Ok(())
    }
}
