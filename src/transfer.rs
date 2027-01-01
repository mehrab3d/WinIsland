//! Copy-only OLE transfers. Original paths are never moved or deleted.
use crate::prefs::Options;
use std::{
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{Com::*, DataExchange::*, Memory::*, Ole::*, SystemServices::MODIFIERKEYS_FLAGS},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::*,
};
pub const DROP: u32 = WM_APP + 43;
pub const OVER: u32 = WM_APP + 44;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DropZone {
    #[default]
    None,
    Tray,
    Send,
}
impl DropZone {
    // Fraction of the complete OLE window, including both transparent shoulders.
    pub const SEND_FRACTION: f32 = 0.25;
    pub fn from_wparam(w: usize) -> Self {
        match w {
            1 => Self::Tray,
            2 => Self::Send,
            _ => Self::None,
        }
    }
    pub fn as_wparam(self) -> usize {
        match self {
            Self::None => 0,
            Self::Tray => 1,
            Self::Send => 2,
        }
    }
}
const MAX_IMAGE: usize = 40 * 1024 * 1024;
const MAX_TEXT: usize = 256 * 1024;
mod browser;
#[derive(Clone, PartialEq, Debug)]
pub enum Item {
    File(PathBuf),
    Browser(Arc<browser::ImageFile>),
    Text(String),
    Image(Arc<[u8]>),
}
impl Item {
    pub fn file_path(&self) -> Option<&Path> {
        match self {
            Self::Browser(image) => Some(&image.path),
            Self::File(path) => Some(path),
            _ => None,
        }
    }
    pub fn label(&self) -> String {
        match self {
            Self::File(_) | Self::Browser(_) => self
                .file_path()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            Self::Text(t) => t
                .lines()
                .next()
                .unwrap_or("Text")
                .chars()
                .take(64)
                .collect(),
            Self::Image(_) => "Image".into(),
        }
    }
    pub fn size(&self) -> usize {
        match self {
            Self::File(_) => 0,
            Self::Browser(image) => image.size,
            Self::Text(s) => s.len(),
            Self::Image(b) => b.len(),
        }
    }
    fn data(&self) -> Result<IDataObject> {
        unsafe {
            match self {
                Self::Browser(image) => Self::File(image.path.clone()).data(),
                Self::File(p) => {
                    if !p.exists() {
                        return Err(Error::from_hresult(E_FAIL));
                    }
                    let item: IShellItem =
                        SHCreateItemFromParsingName(&HSTRING::from(p.as_path()), None)?;
                    item.BindToHandler(None, &BHID_DataObject)
                }
                Self::Text(s) => {
                    let units: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
                    object(
                        CF_UNICODETEXT,
                        std::slice::from_raw_parts(units.as_ptr().cast(), units.len() * 2),
                    )
                }
                Self::Image(b) => object(CF_DIB, b),
            }
        }
    }
}

// Use the same shell representation as Explorer. A batch is one drag, and
// a missing file must not silently turn it into a different selection.
fn selection(items: &[Item]) -> Result<IDataObject> {
    match items {
        [] => return Err(Error::from_hresult(E_INVALIDARG)),
        [one] => return one.data(),
        _ => {}
    }
    let mut ids = Vec::with_capacity(items.len());
    unsafe {
        let result = (|| {
            for item in items {
                let path = item
                    .file_path()
                    .filter(|p| p.exists())
                    .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
                let mut id = std::ptr::null_mut();
                // Shell parsing requires native separators, even for paths
                // that Windows file I/O accepts with mixed slashes.
                let path =
                    std::path::absolute(path).map_err(|_| Error::from_hresult(E_INVALIDARG))?;
                SHParseDisplayName(&HSTRING::from(path.as_path()), None, &mut id, 0, None)?;
                ids.push(id.cast_const());
            }
            SHCreateShellItemArrayFromIDLists(&ids)?.BindToHandler(None, &BHID_DataObject)
        })();
        for id in ids {
            CoTaskMemFree(Some(id.cast()));
        }
        result
    }
}

pub fn drag(window: HWND, items: &[Item]) {
    if let Ok(data) = selection(items) {
        unsafe {
            let _ = SHDoDragDrop(Some(window), &data, None, DROPEFFECT_COPY);
        }
    }
}
fn fmt(cf: CLIPBOARD_FORMAT) -> FORMATETC {
    FORMATETC {
        cfFormat: cf.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}
fn object(cf: CLIPBOARD_FORMAT, bytes: &[u8]) -> Result<IDataObject> {
    let data: IDataObject = unsafe { SHCreateDataObject(None, None, None)? };
    add_bytes(&data, fmt(cf), bytes)?;
    Ok(data)
}
fn add_bytes(data: &IDataObject, spec: FORMATETC, bytes: &[u8]) -> Result<()> {
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len())?;
        let dst = GlobalLock(block);
        if dst.is_null() {
            let _ = GlobalFree(Some(block));
            return Err(Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast(), bytes.len());
        let _ = GlobalUnlock(block);
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: block },
            ..Default::default()
        };
        if let Err(e) = data.SetData(&spec, &medium, true) {
            let _ = GlobalFree(Some(block));
            return Err(e);
        }
        Ok(())
    }
}
fn bytes(handle: HGLOBAL, max: usize) -> Option<Vec<u8>> {
    unsafe {
        let size = GlobalSize(handle);
        if size == 0 || size > max {
            return None;
        }
        let ptr = GlobalLock(handle);
        if ptr.is_null() {
            return None;
        }
        let copy = std::slice::from_raw_parts(ptr.cast::<u8>(), size).to_vec();
        let _ = GlobalUnlock(handle);
        Some(copy)
    }
}
fn decode(cf: CLIPBOARD_FORMAT, h: HGLOBAL) -> Option<Item> {
    if cf == CF_UNICODETEXT {
        let b = bytes(h, MAX_TEXT)?;
        let s: Vec<_> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .take_while(|c| *c != 0)
            .collect();
        if s.is_empty() {
            return None;
        }
        Some(Item::Text(String::from_utf16(&s).ok()?))
    } else {
        let data = bytes(h, MAX_IMAGE)?;
        image_info(&data)?;
        Some(Item::Image(data.into()))
    }
}
pub fn image_info(data: &[u8]) -> Option<(usize, usize, bool, usize, usize)> {
    let dword = |i| Some(i32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?));
    let head = dword(0)? as usize;
    let width = dword(4)? as usize;
    let h = dword(8)?;
    let height = h.unsigned_abs() as usize;
    let bpp = u16::from_le_bytes(data.get(14..16)?.try_into().ok()?) as usize;
    if !matches!(head, 40 | 108 | 124)
        || !matches!(bpp, 24 | 32)
        || !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || dword(16)? != 0
        || dword(32)? != 0
    {
        return None;
    }
    let stride = (width * bpp).div_ceil(32) * 4;
    (head + stride * height <= data.len()).then_some((width, height, h > 0, head, bpp / 8))
}
#[derive(Clone, Copy, PartialEq)]
pub struct Rules {
    files: bool,
    images: bool,
    text: bool,
    limit: usize,
    wifi_transfer: bool,
}
impl Rules {
    pub fn from(o: &Options) -> Self {
        Self {
            files: o.files,
            images: o.images,
            text: o.text,
            limit: o.limit,
            wifi_transfer: o.wifi_transfer,
        }
    }
    fn formats(self) -> impl Iterator<Item = CLIPBOARD_FORMAT> {
        [
            (self.files, CF_HDROP),
            (self.images, CF_DIB),
            (self.text, CF_UNICODETEXT),
        ]
        .into_iter()
        .filter_map(|(on, cf)| on.then_some(cf))
    }
}
fn extract(obj: &IDataObject, rules: Rules) -> Vec<Item> {
    unsafe {
        if rules.images
            && let Some(image) = browser::extract(obj)
        {
            return vec![image];
        }
        for cf in rules.formats() {
            let Ok(mut medium) = obj.GetData(&fmt(cf)) else {
                continue;
            };
            let mut result = vec![];
            if medium.tymed == TYMED_HGLOBAL.0 as u32 {
                let h = medium.u.hGlobal;
                if cf == CF_HDROP {
                    let drop = HDROP(h.0);
                    for i in 0..DragQueryFileW(drop, u32::MAX, None).min(rules.limit as _) {
                        let n = DragQueryFileW(drop, i, None);
                        if n == 0 || n > 32767 {
                            continue;
                        }
                        let mut path = vec![0; n as usize + 1];
                        let len = DragQueryFileW(drop, i, Some(&mut path));
                        let p = PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize]));
                        if p.is_absolute() {
                            result.push(Item::File(p));
                        }
                    }
                } else if let Some(item) = decode(cf, h) {
                    if let Item::Image(dib) = &item
                        && let Some(file) = browser::bitmap(dib)
                    {
                        result.push(file);
                    } else {
                        result.push(item);
                    }
                }
            }
            ReleaseStgMedium(&mut medium);
            if !result.is_empty() {
                return result;
            }
        }
        vec![]
    }
}
#[implement(IDropTarget)]
struct Target {
    host: usize,
    edge: usize,
    accept: std::sync::atomic::AtomicBool,
    zone: std::sync::atomic::AtomicUsize,
    rules: Rules,
    inbox: Arc<Mutex<Vec<Item>>>,
}
impl Target_Impl {
    fn post(&self, id: u32, value: usize) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.host as _)), id, WPARAM(value), LPARAM(0));
        }
    }
    fn compute_zone(&self, pt: &POINTL) -> usize {
        if !self.rules.wifi_transfer {
            return DropZone::Tray.as_wparam();
        }
        let mut rect = RECT::default();
        let host = HWND(self.host as _);
        let window = if unsafe { IsWindowVisible(host) }.as_bool() {
            host
        } else {
            HWND(self.edge as _)
        };
        if unsafe { GetWindowRect(window, &mut rect) }.is_ok() {
            let divider = (rect.right - rect.left) as f32 * DropZone::SEND_FRACTION;
            if ((pt.x - rect.left) as f32) < divider {
                return DropZone::Send.as_wparam();
            }
        }
        DropZone::Tray.as_wparam()
    }
    fn effect(&self, out: *mut DROPEFFECT) {
        unsafe {
            if !out.is_null() {
                *out = if self.accept.load(std::sync::atomic::Ordering::Relaxed)
                    && (*out).0 & DROPEFFECT_COPY.0 != 0
                {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
    }
}
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        out: *mut DROPEFFECT,
    ) -> Result<()> {
        let ok = data.as_ref().is_some_and(|d| {
            (self.rules.images && browser::offered(d))
                || self
                    .rules
                    .formats()
                    .any(|cf| unsafe { d.QueryGetData(&fmt(cf)).is_ok() })
        });
        self.accept.store(ok, std::sync::atomic::Ordering::Relaxed);
        self.effect(out);
        let z = if ok { self.compute_zone(pt) } else { 0 };
        self.zone.store(z, std::sync::atomic::Ordering::Relaxed);
        self.post(OVER, z);
        Ok(())
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, pt: &POINTL, out: *mut DROPEFFECT) -> Result<()> {
        self.effect(out);
        if self.accept.load(std::sync::atomic::Ordering::Relaxed) {
            let z = self.compute_zone(pt);
            if self.zone.swap(z, std::sync::atomic::Ordering::Relaxed) != z {
                self.post(OVER, z);
            }
        }
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        self.zone.store(0, std::sync::atomic::Ordering::Relaxed);
        self.post(OVER, 0);
        Ok(())
    }
    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        out: *mut DROPEFFECT,
    ) -> Result<()> {
        let z = self.compute_zone(pt);
        self.zone.store(0, std::sync::atomic::Ordering::Relaxed);
        self.effect(out);
        if let Some(d) = data.as_ref()
            && unsafe { !out.is_null() && *out == DROPEFFECT_COPY }
        {
            let v = extract(d, self.rules);
            if v.is_empty() {
                unsafe {
                    *out = DROPEFFECT_NONE;
                }
            } else if let Ok(mut inbox) = self.inbox.lock() {
                *inbox = v;
                // DROP replaces the drag UI directly. An intervening leave
                // would paint the compact island before the send menu.
                self.post(DROP, z);
                return Ok(());
            }
        }
        self.post(OVER, 0);
        Ok(())
    }
}
pub struct TargetGuard {
    hwnd: HWND,
    edge: HWND,
    #[cfg(test)]
    handler: IDropTarget,
    pub rules: Rules,
    inbox: Arc<Mutex<Vec<Item>>>,
}
impl TargetGuard {
    pub fn new(hwnd: HWND, edge: HWND, rules: Rules) -> Result<Self> {
        let inbox = Arc::default();
        let target: IDropTarget = Target {
            host: hwnd.0 as usize,
            edge: edge.0 as usize,
            accept: false.into(),
            zone: 0.into(),
            rules,
            inbox: Arc::clone(&inbox),
        }
        .into();
        unsafe {
            RegisterDragDrop(hwnd, &target)?;
            if let Err(err) = RegisterDragDrop(edge, &target) {
                let _ = RevokeDragDrop(hwnd);
                return Err(err);
            }
        }
        Ok(Self {
            hwnd,
            edge,
            #[cfg(test)]
            handler: target,
            rules,
            inbox,
        })
    }
    pub fn take(&self) -> Vec<Item> {
        self.inbox
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }
}
impl Drop for TargetGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RevokeDragDrop(self.hwnd);
            let _ = RevokeDragDrop(self.edge);
        }
    }
}
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
pub fn read_clipboard(hwnd: HWND, o: &Options) -> Option<(u32, Item)> {
    unsafe {
        if !o.features.clipboard {
            return None;
        }
        OpenClipboard(Some(hwnd)).ok()?;
        let seq = sequence();
        let item = if IsClipboardFormatAvailable(CF_DIB.0.into()).is_ok() {
            GetClipboardData(CF_DIB.0.into())
                .ok()
                .and_then(|h| decode(CF_DIB, HGLOBAL(h.0)))
        } else if o.json || o.links {
            GetClipboardData(CF_UNICODETEXT.0.into())
                .ok()
                .and_then(|h| decode(CF_UNICODETEXT, HGLOBAL(h.0)))
        } else {
            None
        };
        let _ = CloseClipboard();
        Some((seq, item?))
    }
}
pub fn suggestion(text: &str, o: &Options) -> Option<(&'static str, String)> {
    if o.json
        && (text.trim_start().starts_with('{') || text.trim_start().starts_with('['))
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(text)
        && let Ok(s) = serde_json::to_string_pretty(&json)
        && s != text
        && s.len() <= MAX_TEXT
    {
        return Some(("Format JSON", s));
    }
    if !o.links
        || !text.starts_with("https://") && !text.starts_with("http://")
        || text.contains(char::is_whitespace)
    {
        return None;
    }
    let (url, frag) = text.split_at(text.find('#').unwrap_or(text.len()));
    let (base, q) = url.split_once('?')?;
    let fields: Vec<_> = q
        .split('&')
        .filter(|field| {
            let key = field.split('=').next().unwrap_or("").to_ascii_lowercase();
            !(key.starts_with("utm_")
                || matches!(
                    key.as_str(),
                    "fbclid" | "gclid" | "msclkid" | "mc_cid" | "mc_eid"
                ))
        })
        .collect();
    let result = format!(
        "{base}{}{frag}",
        if fields.is_empty() {
            String::new()
        } else {
            format!("?{}", fields.join("&"))
        }
    );
    (result != text).then_some(("Clean link", result))
}
pub fn replace(seq: u32, s: &str) -> Option<u32> {
    unsafe {
        let object = Item::Text(s.into()).data().ok()?;
        if seq == 0 || sequence() != seq {
            return None;
        }
        OleSetClipboard(&object).ok()?;
        let _ = OleFlushClipboard();
        Some(sequence())
    }
}
pub fn choose_folder(hwnd: HWND) -> Result<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        d.SetOptions(
            d.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_DONTADDTORECENT,
        )?;
        d.Show(Some(hwnd))?;
        path(d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?)
    }
}
fn path(ptr: PWSTR) -> Result<PathBuf> {
    unsafe {
        let result = ptr.to_string();
        CoTaskMemFree(Some(ptr.0.cast()));
        Ok(PathBuf::from(
            result.map_err(|_| Error::from_hresult(E_FAIL))?,
        ))
    }
}
pub fn downloads() -> Result<PathBuf> {
    unsafe {
        path(SHGetKnownFolderPath(
            &FOLDERID_Downloads,
            KF_FLAG_DEFAULT,
            None,
        )?)
    }
}
pub fn receive_folder(options: &Options) -> Result<PathBuf> {
    if options.receive_folder.as_os_str().is_empty() {
        Ok(downloads()?.join("WinIsland"))
    } else {
        Ok(options.receive_folder.clone())
    }
}
pub fn reveal(file: &Path) {
    unsafe {
        if !file.exists() {
            return;
        }
        let mut pidl = std::ptr::null_mut();
        if SHParseDisplayName(&HSTRING::from(file), None, &mut pidl, 0, None).is_ok() {
            let _ = SHOpenFolderAndSelectItems(pidl, None, 0);
            CoTaskMemFree(Some(pidl.cast()));
        }
    }
}
pub fn allowed(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.file_attributes() & 0x400 == 0)
        && path
            .file_name()
            .is_some_and(|n| !n.to_string_lossy().contains([':', '\u{202e}']))
        && path.extension().is_some_and(|e| {
            matches!(
                e.to_string_lossy().to_ascii_lowercase().as_str(),
                "pdf" | "txt" | "png" | "jpg" | "jpeg"
            )
        })
}
pub fn open_link(link: &crate::localsend::receive::WebLink) {
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(link.url()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}
pub fn copy_link(link: &crate::localsend::receive::WebLink) -> Option<u32> {
    unsafe {
        let object = Item::Text(link.url().into()).data().ok()?;
        OleSetClipboard(&object).ok()?;
        let _ = OleFlushClipboard();
        Some(sequence())
    }
}
pub fn open_folder(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_dir() {
        return false;
    }
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(path),
            None,
            None,
            SW_SHOWNORMAL,
        )
        .0 as usize
            > 32
    }
}
pub fn open(file: &Path) {
    if allowed(file) {
        unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(file),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    }
}
pub fn sound() {
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:sound"),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helpers() {
        let o = Options {
            json: true,
            links: true,
            ..Options::default()
        };
        assert_eq!(
            suggestion("https://a.test/?x=2&utm_source=s&x=1#frag", &o)
                .unwrap()
                .1,
            "https://a.test/?x=2&x=1#frag"
        );
        assert!(suggestion("{broken}", &o).is_none());
        assert!(suggestion("[1,2]", &o).is_some());
        assert!(image_info(&[0; 48]).is_none());
    }
    #[test]
    fn ole_roundtrip() -> Result<()> {
        unsafe {
            OleInitialize(None)?;
        }
        {
            let item = Item::Text("Synthetic 🌱".into());
            let obj = item.data()?;
            let rules = Rules::from(&Options::default());
            assert_eq!(extract(&obj, rules), [item]);
            let root = std::env::current_dir().unwrap();
            let batch =
                ["Cargo.toml", "Cargo.lock", "src/view.rs"].map(|name| Item::File(root.join(name)));
            let outgoing = selection(&crate::view::TrayMenu::files(&batch)).expect("selection");
            assert_eq!(extract(&outgoing, rules), batch);
            let dest = std::env::temp_dir().join(format!("wi-batch-copy-{}", std::process::id()));
            std::fs::create_dir(&dest).unwrap();
            unsafe {
                let folder: IShellItem =
                    SHCreateItemFromParsingName(&HSTRING::from(dest.as_path()), None)?;
                let copy: IFileOperation =
                    CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                copy.SetOperationFlags(FOF_NO_UI)?;
                copy.CopyItems(&outgoing, &folder)
                    .expect("queue Shell copy");
                copy.PerformOperations().expect("perform Shell copy");
            }
            for item in &batch {
                let path = item.file_path().unwrap();
                let duplicate = dest.join(path.file_name().unwrap());
                assert!(std::fs::read(&duplicate).unwrap() == std::fs::read(path).unwrap());
                std::fs::remove_file(duplicate).unwrap();
            }
            std::fs::remove_dir(dest).unwrap();
            assert!(selection(&[]).is_err());
            assert!(
                selection(&[
                    batch[0].clone(),
                    Item::File(root.join("wi-test-missing.file"))
                ])
                .is_err()
            );
            unsafe {
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    None,
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    None,
                    None,
                )?;
                let edge = CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    None,
                    WS_POPUP,
                    0,
                    0,
                    200,
                    2,
                    None,
                    None,
                    None,
                    None,
                )?;
                let target = TargetGuard::new(hwnd, edge, rules)?;
                // Exercise the actual OLE callbacks against a Windows Shell
                // file object. Neither window is visible, so use edge bounds.
                let file = Item::File(std::env::current_dir().unwrap().join("Cargo.toml"));
                let file_data = file.data()?;
                let left = POINTL { x: 40, y: 0 };
                let right = POINTL { x: 64, y: 0 };
                let mut effect = DROPEFFECT_COPY;
                let key = MODIFIERKEYS_FLAGS::default();
                let next_zone = |message| {
                    let mut msg = MSG::default();
                    assert!(
                        PeekMessageW(&mut msg, Some(hwnd), message, message, PM_REMOVE).as_bool()
                    );
                    DropZone::from_wparam(msg.wParam.0)
                };
                target
                    .handler
                    .DragEnter(&file_data, key, right, &mut effect)?;
                assert_eq!(effect, DROPEFFECT_COPY);
                assert_eq!(next_zone(OVER), DropZone::Tray);
                target.handler.DragOver(key, left, &mut effect)?;
                assert_eq!(next_zone(OVER), DropZone::Send);
                target.handler.DragLeave()?;
                assert_eq!(next_zone(OVER), DropZone::None);
                assert!(target.take().is_empty());
                target
                    .handler
                    .DragEnter(&file_data, key, left, &mut effect)?;
                assert_eq!(next_zone(OVER), DropZone::Send);
                target.handler.Drop(&file_data, key, left, &mut effect)?;
                assert!(
                    !PeekMessageW(&mut MSG::default(), Some(hwnd), OVER, OVER, PM_REMOVE).as_bool()
                );
                assert_eq!(next_zone(DROP), DropZone::Send);
                assert_eq!(target.take(), [file]);
                assert!(target.take().is_empty());
                drop(target);
                let _ = DestroyWindow(edge);
                let _ = DestroyWindow(hwnd);
            }
        }
        unsafe {
            OleUninitialize();
        }
        Ok(())
    }
}
