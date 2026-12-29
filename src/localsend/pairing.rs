//! On-demand pairing. Discovery alone never authorizes a file transfer.
use super::*;
use qrcodegen::{QrCode, QrCodeEcc};
use std::{
    cell::RefCell,
    net::{SocketAddr, UdpSocket},
    sync::mpsc,
};
use windows::{
    Win32::{
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::*},
    },
    core::{HSTRING, w},
};

pub const OPEN: u32 = WM_APP + 54;
pub const POLL: usize = 0x574917;
const CLASS: PCWSTR = w!("WinIsland.Companion.Pair.v1");
const APK: &str =
    "https://github.com/mehrab3d/WinIsland/releases/latest/download/WinIsland-Receiver.apk";

struct Codes {
    download: QrCode,
    pair: QrCode,
    manual: String,
}

impl Codes {
    fn new(fp: &str) -> Result<Self, String> {
        if !localsend_proto::is_valid_sha256_hex(fp) {
            return Err("Invalid PC identity".into());
        }
        let qr = |s: &str| QrCode::encode_text(s, QrCodeEcc::Medium).map_err(|e| e.to_string());
        Ok(Self {
            download: qr(APK)?,
            pair: qr(&format!("WINISLAND:1:{}", fp.to_ascii_uppercase()))?,
            manual: format!(
                "{}  {}  {}  {}",
                &fp[..4],
                &fp[4..8],
                &fp[8..12],
                &fp[12..16]
            ),
        })
    }
}

thread_local! {
    static CODES: RefCell<Option<Codes>> = const {RefCell::new(None)};
}

fn draw(dc: HDC, r: RECT, codes: &Codes) {
    let scale = (r.right as f32 / 680.).min(r.bottom as f32 / 490.);
    let px = |x: i32| (x as f32 * scale).round() as i32;
    let center = r.right / 2;
    unsafe {
        let bg = CreateSolidBrush(COLORREF(0x181410));
        FillRect(dc, &r, bg);
        let _ = DeleteObject(bg.into());
        SetBkMode(dc, TRANSPARENT);
        let text = |x: i32,
                    y: i32,
                    width: i32,
                    height: i32,
                    size: i32,
                    color: u32,
                    weight: i32,
                    label: &str| {
            let mut rect = RECT {
                left: x - px(width) / 2,
                top: px(y),
                right: x + px(width) / 2,
                bottom: px(y + height),
            };
            let font = CreateFontW(
                -px(size),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let old = SelectObject(dc, font.into());
            SetTextColor(dc, COLORREF(color));
            DrawTextW(
                dc,
                &mut label.encode_utf16().collect::<Vec<_>>(),
                &mut rect,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
        };
        let white = 0xf8f7f6;
        let subtle = 0xc8beb5;
        let mint = 0xd0e995;
        text(center, 15, 640, 40, 26, white, 650, "Phone connection");
        text(
            center,
            56,
            650,
            25,
            16,
            subtle,
            400,
            "Keep your PC and phone on the same Wi-Fi.",
        );
        for (x, qr, title, caption) in [
            (
                center - px(158),
                &codes.download,
                "1   Download APK",
                "Use your phone camera",
            ),
            (
                center + px(158),
                &codes.pair,
                "2   Pair phone",
                "Use Scan QR code in WinIsland",
            ),
        ] {
            text(x, 94, 314, 30, 19, mint, 600, title);
            text(x, 124, 314, 24, 15, white, 400, caption);
            let size = qr.size();
            let step = (px(252) / (size + 8)).max(1);
            let left = x - size * step / 2;
            let top = px(282) - size * step / 2;
            let pad = px(254) / 2;
            let rect = RECT {
                left: x - pad,
                top: px(282) - pad,
                right: x + pad,
                bottom: px(282) + pad,
            };
            FillRect(dc, &rect, HBRUSH(GetStockObject(WHITE_BRUSH).0));
            let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
            for j in 0..size {
                for i in 0..size {
                    if qr.get_module(i, j) {
                        let l = left + i * step;
                        let t = top + j * step;
                        FillRect(
                            dc,
                            &RECT {
                                left: l,
                                top: t,
                                right: l + step,
                                bottom: t + step,
                            },
                            black,
                        );
                    }
                }
            }
        }
        text(
            center,
            420,
            650,
            29,
            18,
            white,
            600,
            &format!("Manual code    {}", codes.manual),
        );
        text(
            center,
            451,
            660,
            25,
            15,
            subtle,
            400,
            "Leave this window open. Confirm your phone name when it appears.",
        );
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT | WM_PRINTCLIENT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = if msg == WM_PAINT {
                    BeginPaint(hwnd, &mut ps)
                } else {
                    HDC(wp.0 as _)
                };
                let mut rect = RECT::default();
                let _ = GetClientRect(hwnd, &mut rect);
                CODES.with_borrow(|c| {
                    if let Some(c) = c {
                        draw(dc, rect, c)
                    }
                });
                if msg == WM_PAINT {
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_KEYDOWN if wp.0 == 27 => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                CODES.set(None);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn create(codes: Codes) -> windows::core::Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != WIN32_ERROR(1410) {
            return Err(windows::core::Error::from_thread());
        }
        let area = crate::draw::work_area();
        let scale = (GetDpiForSystem() as f32 / 96.)
            .min((area.right - area.left - 24) as f32 / 680.)
            .min((area.bottom - area.top - 72) as f32 / 490.);
        let mut r = RECT {
            right: (680. * scale) as i32,
            bottom: (490. * scale) as i32,
            ..Default::default()
        };
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        AdjustWindowRectEx(&mut r, style, false, WS_EX_APPWINDOW)?;
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        CODES.set(Some(codes));
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            w!("WinIsland  ·  Phone connection"),
            style,
            (area.left + area.right - w) / 2,
            (area.top + area.bottom - h) / 2,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        Ok(hwnd)
    }
}

// Send the normal LocalSend announcement from an ephemeral port on each adapter.
// The receiver responds directly only when its configured PC matches ours.
fn candidate(ip: Ipv4Addr, pkt: DiscoveryPacket) -> Option<Peer> {
    if !localsend_proto::is_private_lan_ipv4(ip)
        || pkt.protocol != "https"
        || !matches_phone(&pkt.alias, pkt.port, &pkt.fingerprint)
    {
        return None;
    }
    Some(Peer {
        alias: pkt.alias,
        ip,
        port: pkt.port,
        https: true,
        fingerprint: pkt.fingerprint.to_ascii_uppercase(),
        model: pkt.device_model.unwrap_or_default(),
        last_seen_ms: ticks(),
    })
}

fn search(id: ClientIdentity, alias: String, stop: Arc<AtomicBool>, tx: mpsc::Sender<SavedPeer>) {
    let packet = DiscoveryPacket {
        alias,
        version: "2.0".into(),
        device_model: Some("Windows".into()),
        device_type: Some("desktop".into()),
        fingerprint: id.fingerprint.clone(),
        port: DEFAULT_PORT,
        protocol: "https".into(),
        download: false,
        announce: Some(true),
    };
    let Ok(data) = serde_json::to_vec(&packet) else {
        return;
    };
    let mut seen = std::collections::HashSet::new();
    let mut buf = [0; 4096];
    while !stop.load(Ordering::Acquire) {
        let sockets: Vec<_> = pick_all_lan_ipv4()
            .into_iter()
            .filter_map(|local| {
                let sock = UdpSocket::bind((local, 0)).ok()?;
                sock.set_read_timeout(Some(Duration::from_millis(240)))
                    .ok()?;
                sock.send_to(&data, (MULTICAST_ADDR, DEFAULT_PORT)).ok()?;
                Some(sock)
            })
            .collect();
        for sock in sockets {
            let start = Instant::now();
            while !stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_millis(700) {
                let Ok((n, SocketAddr::V4(src))) = sock.recv_from(&mut buf) else {
                    break;
                };
                let Ok(packet) = serde_json::from_slice(&buf[..n]) else {
                    continue;
                };
                let Some(peer) = candidate(*src.ip(), packet) else {
                    continue;
                };
                if seen.contains(&peer.fingerprint) {
                    continue;
                }
                // Verify the TLS certificate, then ask the user to compare the phone's name.
                if let Some(live) = probe_favorite(&peer.to_saved(), Some(&id), &stop)
                    && live.https
                    && live.port == peer.port
                    && live.alias == peer.alias
                    && live.fingerprint == peer.fingerprint
                {
                    seen.insert(peer.fingerprint.clone());
                    if tx.send(peer.to_saved()).is_err() {
                        return;
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(950));
    }
}

#[derive(Default)]
pub struct Panel {
    hwnd: HWND,
    cancel: Arc<AtomicBool>,
    phones: Option<mpsc::Receiver<SavedPeer>>,
}
impl Panel {
    fn open(&self) -> bool {
        unsafe { IsWindow(Some(self.hwnd)).as_bool() && CODES.with_borrow(Option::is_some) }
    }
    fn close(&mut self, owner: HWND) {
        self.cancel.store(true, Ordering::Release);
        self.phones = None;
        unsafe {
            let _ = KillTimer(Some(owner), POLL);
            if self.open() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
        self.hwnd = HWND::default();
    }
    pub fn show(&mut self, owner: HWND, alias: String) {
        if self.open() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(self.hwnd);
            }
            return;
        }
        self.close(owner);
        let start = || -> Result<_, String> {
            let id = identity::load()?;
            let hwnd = create(Codes::new(&id.fingerprint)?).map_err(|e| e.to_string())?;
            Ok((hwnd, id))
        };
        match start() {
            Ok((hwnd, id)) => {
                self.hwnd = hwnd;
                self.cancel = Arc::new(AtomicBool::new(false));
                let stop = self.cancel.clone();
                let (tx, rx) = mpsc::channel();
                self.phones = Some(rx);
                thread::spawn(move || search(id, alias, stop, tx));
                unsafe {
                    SetTimer(Some(owner), POLL, 350, None);
                }
            }
            Err(error) => unsafe {
                let _ = MessageBoxW(
                    Some(owner),
                    &HSTRING::from(error),
                    w!("Could not open phone connection"),
                    MB_OK | MB_ICONERROR,
                );
            },
        }
    }
    pub fn poll(&mut self, owner: HWND) -> Option<SavedPeer> {
        if !self.open() {
            self.close(owner);
            return None;
        }
        let phone = self.phones.as_ref()?.try_recv().ok()?;
        let message = HSTRING::from(format!(
            "Does your phone show {}?\n\nOnly confirm if this exact name appears in WinIsland on your phone. This will replace any previously paired phone.",
            phone.alias
        ));
        let yes = unsafe {
            MessageBoxW(
                Some(self.hwnd),
                &message,
                w!("Pair this phone?"),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
            ) == IDYES
        };
        if !yes {
            return None;
        }
        self.close(owner);
        Some(phone)
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if self.open() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_phone_codes() -> windows::core::Result<()> {
        let Ok(root) = std::env::var("WINISLAND_CAPTURE_DIR") else {
            return Ok(());
        };
        // Never capture the user's identity in screenshots.
        let codes = Codes::new(&"AB01".repeat(16)).unwrap();
        for (w, h) in [(680, 490), (850, 613), (1020, 735)] {
            unsafe {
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
                let dc = CreateCompatibleDC(None);
                let old = SelectObject(dc, bitmap.into());
                draw(
                    dc,
                    RECT {
                        right: w,
                        bottom: h,
                        ..Default::default()
                    },
                    &codes,
                );
                let _ = GdiFlush();
                let image = std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize);
                let saved = std::fs::write(format!("{root}/codes-{w}-{h}.bgra"), image);
                SelectObject(dc, old);
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
                saved.unwrap();
            }
        }
        Ok(())
    }

    #[test]
    fn pair_requires_matching_win_island_identity() {
        let ip = Ipv4Addr::new(192, 168, 2, 12);
        let mut p = DiscoveryPacket {
            alias: "Island ABCDEF".into(),
            version: "2.0".into(),
            device_model: None,
            device_type: None,
            fingerprint: "ABCDEF01".repeat(8),
            port: 53318,
            protocol: "https".into(),
            download: false,
            announce: Some(false),
        };
        let codes = Codes::new(&p.fingerprint).unwrap();
        assert_eq!(codes.manual, "ABCD  EF01  ABCD  EF01");
        assert!(candidate(ip, p.clone()).is_some());
        assert!(candidate(Ipv4Addr::LOCALHOST, p.clone()).is_none());
        p.protocol = "http".into();
        assert!(candidate(ip, p.clone()).is_none());
        p.protocol = "https".into();
        p.alias = "Island 123456".into();
        assert!(candidate(ip, p).is_none());
    }
}
