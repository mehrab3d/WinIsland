//! Only the fixed GitHub API endpoint and a versioned installer in our own
//! repository are requested. No executable URL is taken from release notes.
use graviola::hashing::{Hash, Sha256};
use serde::Deserialize;
use std::{
    ffi::c_void,
    ptr,
    time::{Duration, Instant},
};
use windows::{
    Win32::Networking::WinHttp::*,
    core::{HSTRING, PCWSTR, w},
};
use winisland::localsend_proto::{hex_upper, is_valid_sha256_hex};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "/repos/mehrab3d/WinIsland/releases/latest";
const MAX_SETUP: usize = 64 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: usize,
    digest: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Update {
    pub tag: String,
    size: usize,
    sha256: String,
}

fn version(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next()?;
        *n = part.parse().ok()?;
        if n.to_string() != part {
            return None;
        }
    }
    parts.next().is_none().then_some(numbers)
}

pub(super) fn parse(bytes: &[u8], current: &str) -> Result<Option<Update>> {
    let release: Release =
        serde_json::from_slice(bytes).map_err(|_| "GitHub returned an unreadable release.")?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let tag = release.tag_name;
    let latest = tag
        .strip_prefix('v')
        .and_then(version)
        .ok_or("Invalid release tag.")?;
    if latest <= version(current).ok_or("Invalid installed version.")? {
        return Ok(None);
    }
    let asset = release
        .assets
        .into_iter()
        .find(|a| {
            a.name == "WinIsland-Setup.exe"
                && a.state == "uploaded"
                && (1..=MAX_SETUP).contains(&a.size)
        })
        .ok_or("The release does not have a usable installer yet.")?;
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|s| is_valid_sha256_hex(s))
        .ok_or("GitHub did not provide the installer checksum.")?
        .to_owned();
    Ok(Some(Update {
        tag,
        size: asset.size,
        sha256,
    }))
}

pub fn check() -> Result<Option<Update>> {
    parse(
        &get(w!("api.github.com"), LATEST, 512 * 1024, false)?,
        CURRENT,
    )
}

impl Update {
    pub fn matches(&self, bytes: &[u8]) -> bool {
        bytes.len() == self.size
            && hex_upper(Sha256::hash(bytes).as_ref()).eq_ignore_ascii_case(&self.sha256)
    }

    pub fn download(&self) -> Result<Vec<u8>> {
        let path = format!(
            "/mehrab3d/WinIsland/releases/download/{}/WinIsland-Setup.exe",
            self.tag
        );
        let bytes = get(w!("github.com"), &path, self.size, true)?;
        if !self.matches(&bytes) {
            return Err("The installer failed verification. Nothing was installed.".into());
        }
        Ok(bytes)
    }
}

struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> windows::core::Result<Self> {
        if raw.is_null() {
            Err(windows::core::Error::from_thread())
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn get(host: PCWSTR, path: &str, limit: usize, asset: bool) -> Result<Vec<u8>> {
    let started = Instant::now();
    let request = || -> windows::core::Result<_> {
        unsafe {
            let session = Handle::new(WinHttpOpen(
                w!("WinIsland/Updater"),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ))?;
            WinHttpSetTimeouts(session.0, 8000, 8000, 10000, 20000)?;
            let connection = Handle::new(WinHttpConnect(session.0, host, 443, 0))?;
            let req = Handle::new(WinHttpOpenRequest(
                connection.0,
                w!("GET"),
                &HSTRING::from(path),
                PCWSTR::null(),
                PCWSTR::null(),
                ptr::null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            let flags = WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_COOKIES;
            WinHttpSetOption(
                Some(req.0),
                WINHTTP_OPTION_DISABLE_FEATURE,
                Some(&flags.to_ne_bytes()),
            )?;
            // GitHub redirects release assets to its CDN. Never allow HTTPS to HTTP.
            let policy = if asset {
                WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP
            } else {
                WINHTTP_OPTION_REDIRECT_POLICY_NEVER
            };
            WinHttpSetOption(
                Some(req.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy.to_ne_bytes()),
            )?;
            WinHttpSendRequest(req.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(req.0, ptr::null_mut())?;
            let mut status = 0u32;
            let mut length = size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut status).cast()),
                &mut length,
                ptr::null_mut(),
            )?;
            Ok((session, connection, req, status))
        }
    };
    let (_session, _connection, req, status) =
        request().map_err(|e| format!("Could not reach GitHub. {e}"))?;
    match status {
        200 => {}
        403 | 429 => return Err("GitHub has limited update requests. Try again later.".into()),
        404 => return Err("The release is not available on GitHub yet.".into()),
        code => return Err(format!("GitHub returned HTTP {code}. Try again later.")),
    }
    let mut data = Vec::new();
    let mut buf = [0u8; 16384];
    loop {
        if started.elapsed() > Duration::from_secs(120) {
            return Err("The connection to GitHub timed out.".into());
        }
        let mut read = 0;
        unsafe {
            WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read)
                .map_err(|e| format!("The download was interrupted. {e}"))?;
        }
        if read == 0 {
            return Ok(data);
        }
        if data.len() + read as usize > limit {
            return Err("GitHub sent more data than expected.".into());
        }
        data.extend_from_slice(&buf[..read as usize]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release() -> serde_json::Value {
        json!({"tag_name":"v0.10.0","draft":false,"prerelease":false,
            "assets":[{"name":"WinIsland-Setup.exe","state":"uploaded","size":3,
                "digest":"sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]})
    }
    #[test]
    fn only_newer_stable_versions() {
        let mut r = release();
        let bytes = r.to_string();
        assert!(parse(bytes.as_bytes(), "0.9.9").unwrap().is_some());
        assert!(parse(bytes.as_bytes(), "0.10.0").unwrap().is_none());
        assert!(parse(bytes.as_bytes(), "1.0.0").unwrap().is_none());
        for key in ["draft", "prerelease"] {
            r[key] = json!(true);
            assert!(parse(r.to_string().as_bytes(), "0.1.0").unwrap().is_none());
            r[key] = json!(false);
        }
        for tag in [
            "v0.2.0/other",
            "v+1.2.3",
            "v1.2.3-rc",
            "v1.2",
            "v01.2.3",
            "v1.2.3.4",
        ] {
            r["tag_name"] = json!(tag);
            assert!(parse(r.to_string().as_bytes(), "0.1.0").is_err());
        }
    }
    #[test]
    fn rejects_incomplete_or_unverifiable_installer() {
        let update = parse(release().to_string().as_bytes(), "0.1.0")
            .unwrap()
            .unwrap();
        assert!(update.matches(b"abc"));
        assert!(!update.matches(b"abd"));
        assert!(!update.matches(b"ab"));
        for (key, bad) in [
            ("name", json!("other.exe")),
            ("state", json!("new")),
            ("size", json!(0)),
            ("size", json!(MAX_SETUP + 1)),
            ("digest", json!(null)),
            ("digest", json!("sha256:ab")),
        ] {
            let mut r = release();
            r["assets"][0][key] = bad;
            assert!(parse(r.to_string().as_bytes(), "0.1.0").is_err());
        }
    }
    #[test]
    #[ignore = "uses the public release after publishing"]
    fn live_release() {
        let raw = get(w!("api.github.com"), LATEST, 512 * 1024, false).unwrap();
        let update = parse(&raw, "0.3.2").unwrap().unwrap();
        assert_eq!(update.tag, format!("v{CURRENT}"));
        assert_eq!(parse(&raw, CURRENT).unwrap(), None);
        let bytes = update.download().unwrap();
        assert_eq!(&bytes[..2], b"MZ");
        assert_eq!(bytes, std::fs::read("WinIsland-Setup.exe").unwrap());
    }
}
