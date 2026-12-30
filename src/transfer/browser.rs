//! A browser can offer an image as a virtual shell file and its page as text.
use super::*;
use std::{fs, io::Write};

#[derive(Debug, PartialEq)]
pub struct ImageFile {
    pub path: PathBuf,
    pub size: usize,
}

impl Drop for ImageFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        if let Some(parent) = self.path.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

fn store(name: &str, data: &[u8]) -> Option<Item> {
    let ext = match data {
        [0xff, 0xd8, 0xff, ..] => "jpg",
        [137, 80, 78, 71, 13, 10, 26, 10, ..] => "png",
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => "gif",
        _ if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") => "webp",
        [b'B', b'M', ..] if data.len() >= 54 => "bmp",
        _ if matches!(data.get(4..12), Some(b"ftypavif" | b"ftypavis")) => "avif",
        _ => return None,
    };
    let safe = name.rsplit(['/', '\\']).next()?.split(':').next()?;
    let stem = Path::new(safe)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image")
        .chars()
        .filter(|c| c.is_alphanumeric() || " -_().".contains(*c))
        .take(90)
        .collect::<String>();
    let stem = stem.trim_matches([' ', '.']);
    let filename = format!("{stem}.{ext}");
    let filename = if stem.is_empty() || !crate::localsend::receive::safe_name(&filename) {
        format!("image.{ext}")
    } else {
        filename
    };
    let mut nonce = [0; 16];
    graviola::random::fill(&mut nonce).ok()?;
    let dir = std::env::temp_dir().join(format!(
        "WinIsland-{}",
        winisland::localsend_proto::hex_upper(&nonce)
    ));
    fs::create_dir(&dir).ok()?;
    let image = ImageFile {
        path: dir.join(filename),
        size: data.len(),
    };
    let mut file = fs::File::create_new(&image.path).ok()?;
    file.write_all(data).ok()?;
    drop(file);
    let mut zone = image.path.as_os_str().to_owned();
    zone.push(":Zone.Identifier");
    let _ = fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n");
    Some(Item::Browser(Arc::new(image)))
}

pub(super) fn bitmap(dib: &[u8]) -> Option<Item> {
    let mut data = winisland::localsend_proto::bmp_file_header(dib)?.to_vec();
    data.extend_from_slice(dib);
    store("image.bmp", &data)
}

fn format(name: PCWSTR) -> FORMATETC {
    fmt(CLIPBOARD_FORMAT(
        unsafe { RegisterClipboardFormatW(name) } as u16
    ))
}

pub(super) fn offered(obj: &IDataObject) -> bool {
    [
        CFSTR_FILEDESCRIPTORW,
        w!("PNG"),
        w!("image/png"),
        w!("JFIF"),
    ]
    .into_iter()
    .any(|name| unsafe { obj.QueryGetData(&format(name)).is_ok() })
}

fn medium_bytes(obj: &IDataObject, spec: FORMATETC, limit: usize) -> Option<Vec<u8>> {
    unsafe {
        let mut medium = obj.GetData(&spec).ok()?;
        let data = (|| {
            if medium.tymed == TYMED_HGLOBAL.0 as u32 {
                return bytes(medium.u.hGlobal, limit);
            }
            if medium.tymed != TYMED_ISTREAM.0 as u32 {
                return None;
            }
            let stream = medium.u.pstm.as_ref()?;
            // Shell providers can leave seekable streams at the end after writing.
            let _ = stream.Seek(0, STREAM_SEEK_SET, None);
            let mut out = Vec::new();
            let mut buf = vec![0u8; 65536];
            loop {
                let mut n = 0;
                stream
                    .Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n))
                    .ok()
                    .ok()?;
                if n == 0 {
                    return Some(out);
                }
                if out.len() + n as usize > limit {
                    return None;
                }
                out.extend_from_slice(buf.get(..n as usize)?);
            }
        })();
        ReleaseStgMedium(&mut medium);
        data
    }
}

fn virtual_image(obj: &IDataObject) -> Option<Item> {
    let descriptor = medium_bytes(obj, format(CFSTR_FILEDESCRIPTORW), 65536)?;
    if descriptor.get(..4)? != 1u32.to_le_bytes() {
        return None;
    }
    let raw = descriptor.get(4..4 + size_of::<FILEDESCRIPTORW>())?;
    let desc = unsafe { raw.as_ptr().cast::<FILEDESCRIPTORW>().read_unaligned() };
    let units = desc.cFileName;
    let name = String::from_utf16_lossy(&units[..units.iter().position(|u| *u == 0)?]);
    if name.to_ascii_lowercase().ends_with(".url") {
        return None;
    }
    let size = (desc.dwFlags & FD_FILESIZE.0 as u32 != 0)
        .then_some(((desc.nFileSizeHigh as u64) << 32) | desc.nFileSizeLow as u64);
    if size.is_some_and(|n| n > MAX_IMAGE as u64) {
        return None;
    }
    let mut contents = format(CFSTR_FILECONTENTS);
    contents.lindex = 0;
    let mut data = [TYMED_ISTREAM, TYMED_HGLOBAL]
        .into_iter()
        .find_map(|kind| {
            contents.tymed = kind.0 as u32;
            medium_bytes(obj, contents, MAX_IMAGE)
        })?;
    if let Some(n) = size.filter(|n| *n != 0) {
        if n as usize > data.len() {
            return None;
        }
        data.truncate(n as usize);
    }
    store(&name, &data)
}

pub(super) fn extract(obj: &IDataObject) -> Option<Item> {
    virtual_image(obj).or_else(|| {
        [w!("PNG"), w!("image/png"), w!("JFIF")]
            .into_iter()
            .find_map(|name| store("image", &medium_bytes(obj, format(name), MAX_IMAGE)?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIF: &[u8] =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";

    fn web_drop(name: &str, image: &[u8], stream: bool) -> Result<IDataObject> {
        let data = Item::Text("https://example.org/page".into()).data()?;
        let mut descriptor = vec![0; 4 + size_of::<FILEDESCRIPTORW>()];
        descriptor[..4].copy_from_slice(&1u32.to_le_bytes());
        let mut desc = FILEDESCRIPTORW {
            dwFlags: FD_FILESIZE.0 as _,
            nFileSizeLow: image.len() as _,
            ..Default::default()
        };
        let mut units = [0u16; 260];
        for (dst, src) in units.iter_mut().zip(name.encode_utf16()) {
            *dst = src;
        }
        desc.cFileName = units;
        unsafe {
            descriptor
                .as_mut_ptr()
                .add(4)
                .cast::<FILEDESCRIPTORW>()
                .write_unaligned(desc);
        }
        add_bytes(&data, format(CFSTR_FILEDESCRIPTORW), &descriptor)?;
        let mut spec = format(CFSTR_FILECONTENTS);
        spec.lindex = 0;
        if stream {
            unsafe {
                spec.tymed = TYMED_ISTREAM.0 as _;
                let stream = SHCreateMemStream(Some(image)).unwrap();
                stream.Seek(0, STREAM_SEEK_END, None)?;
                let mut medium = STGMEDIUM {
                    tymed: spec.tymed,
                    u: STGMEDIUM_0 {
                        pstm: std::mem::ManuallyDrop::new(Some(stream)),
                    },
                    ..Default::default()
                };
                if let Err(err) = data.SetData(&spec, &medium, true) {
                    ReleaseStgMedium(&mut medium);
                    return Err(err);
                }
            }
        } else {
            add_bytes(&data, spec, image)?;
        }
        Ok(data)
    }

    #[test]
    fn browser_file_beats_url_and_copies_through_the_windows_shell() -> Result<()> {
        unsafe {
            OleInitialize(None)?;
        }
        for stream in [false, true] {
            let data = web_drop(r"..\diagram.exe", GIF, stream).expect("web data object");
            assert!(offered(&data));
            let rules = Rules::from(&Options::default());
            let items = super::super::extract(&data, rules);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].label(), "diagram.gif");
            let path = items[0].file_path().unwrap().to_owned();
            let drag = items[0].clone();
            drop(items);
            assert_eq!(fs::read(&path).unwrap(), GIF);
            let dest = path.with_extension("copy");
            fs::create_dir(&dest).unwrap();
            unsafe {
                let outgoing = drag.data()?;
                assert!(outgoing.QueryGetData(&fmt(CF_HDROP)).is_ok());
                let folder: IShellItem =
                    SHCreateItemFromParsingName(&HSTRING::from(dest.as_path()), None)?;
                let copy: IFileOperation =
                    CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                copy.SetOperationFlags(FOF_NO_UI)?;
                copy.CopyItems(&outgoing, &folder).expect("schedule copy");
                copy.PerformOperations().expect("copy through shell");
            }
            drop(drag);
            assert!(!path.exists());
            let copied = dest.join("diagram.gif");
            assert_eq!(fs::read(&copied).unwrap(), GIF);
            fs::remove_file(copied).unwrap();
            fs::remove_dir(dest).unwrap();
            fs::remove_dir(path.parent().unwrap()).unwrap();
        }
        unsafe {
            OleUninitialize();
        }
        Ok(())
    }

    #[test]
    fn keep_links_and_respect_image_preferences() -> Result<()> {
        unsafe {
            OleInitialize(None)?;
        }
        {
            let rules = Rules::from(&Options::default());
            let url = Item::Text("https://example.org/page".into());
            let link = web_drop("page.url", b"[InternetShortcut]", false)?;
            assert_eq!(
                super::super::extract(&link, rules),
                std::slice::from_ref(&url)
            );
            let data = web_drop("file.jpg", GIF, false)?;
            assert_eq!(
                super::super::extract(
                    &data,
                    Rules {
                        images: false,
                        ..rules
                    }
                ),
                std::slice::from_ref(&url)
            );
            let invalid = web_drop("file.jpg", b"<html>", false)?;
            assert_eq!(super::super::extract(&invalid, rules), [url]);
            let raw = store("CON.txt", b"\xff\xd8\xff\xe0").unwrap();
            assert_eq!(raw.label(), "image.jpg");
            let path = raw.file_path().unwrap().to_owned();
            drop(raw);
            assert!(!path.parent().unwrap().exists());
        }
        unsafe {
            OleUninitialize();
        }
        Ok(())
    }
}
