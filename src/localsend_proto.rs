//! Pure-Rust LocalSend v2 protocol DTOs, LAN address guard, and pinning helpers.
//! Specification: https://github.com/localsend/protocol (Apache-2.0)

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, net::Ipv4Addr, path::Path};

pub const DEFAULT_PORT: u16 = 53317;
pub const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
pub const PROTOCOL_VERSION: &str = "2.0";

/// Multicast announcement / response packet exchanged on 224.0.0.167:53317.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryPacket {
    pub alias: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(rename = "deviceModel", default)]
    pub device_model: Option<String>,
    #[serde(rename = "deviceType", default)]
    pub device_type: Option<String>,
    pub fingerprint: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    #[serde(default)]
    pub download: bool,
    #[serde(default, alias = "announcement")]
    pub announce: Option<bool>,
}

fn default_version() -> String {
    PROTOCOL_VERSION.into()
}
fn default_port() -> u16 {
    DEFAULT_PORT
}
fn default_protocol() -> String {
    "https".into()
}

/// Sender identity payload inside `prepare-upload`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub alias: String,
    pub version: String,
    #[serde(rename = "deviceModel")]
    pub device_model: String,
    #[serde(rename = "deviceType")]
    pub device_type: String,
    pub fingerprint: String,
    pub port: u16,
    pub protocol: String,
    pub download: bool,
}

impl DeviceInfo {
    pub fn desktop(alias: impl Into<String>, fingerprint: impl Into<String>) -> Self {
        Self {
            alias: alias.into(),
            version: PROTOCOL_VERSION.into(),
            device_model: "Windows".into(),
            device_type: "desktop".into(),
            fingerprint: fingerprint.into(),
            port: DEFAULT_PORT,
            protocol: "https".into(),
            download: false,
        }
    }
}

/// File metadata entry inside `prepare-upload`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMeta {
    pub id: String,
    #[serde(rename = "fileName")]
    pub file_name: String,
    pub size: u64,
    #[serde(rename = "fileType")]
    pub file_type: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareUploadRequest {
    pub info: DeviceInfo,
    pub files: BTreeMap<String, FileMeta>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareUploadResponse {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub files: BTreeMap<String, String>,
}

/// Restrict all peer discovery and uploads strictly to RFC 1918 private LAN IPv4.
pub fn is_private_lan_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

pub fn hex_upper(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| hex_nibble(b).is_some())
}

/// Constant-time comparison of a raw SHA-256 digest against a 64-char hex string.
pub fn ct_eq_sha256_hex(digest: &[u8; 32], expected_hex: &str) -> bool {
    let bytes = expected_hex.as_bytes();
    if bytes.len() != 64 {
        return false;
    }
    let mut acc = 0u8;
    for (i, &actual) in digest.iter().enumerate() {
        let (Some(hi), Some(lo)) = (hex_nibble(bytes[i * 2]), hex_nibble(bytes[i * 2 + 1])) else {
            return false;
        };
        let expected = (hi << 4) | lo;
        acc |= actual ^ expected;
    }
    acc == 0
}

/// Percent-encode query parameters per RFC 3986 unreserved characters.
pub fn url_encode(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

pub fn mime_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        Some("heic") => "image/heic",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mov") => "video/quicktime",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("ogg") => "audio/ogg",
        Some("pdf") => "application/pdf",
        Some("txt" | "md" | "log" | "csv") => "text/plain",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        Some("7z") => "application/x-7z-compressed",
        Some("rar") => "application/vnd.rar",
        Some("apk") => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}

/// Build a 14-byte BITMAPFILEHEADER so raw CF_DIB bytes stream as a valid .bmp.
pub fn bmp_file_header(dib: &[u8]) -> Option<[u8; 14]> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib.get(0..4)?.try_into().ok()?);
    if !matches!(header_size, 40 | 108 | 124) {
        return None;
    }
    let total_size = u32::try_from(dib.len().checked_add(14)?).ok()?;
    let pixel_offset = header_size.checked_add(14)?;
    let mut header = [0u8; 14];
    header[0] = b'B';
    header[1] = b'M';
    header[2..6].copy_from_slice(&total_size.to_le_bytes());
    header[10..14].copy_from_slice(&pixel_offset.to_le_bytes());
    Some(header)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_announce_and_legacy_announcement() {
        let a = r#"{"alias":"Pixel 8","version":"2.0","deviceModel":"Pixel","deviceType":"mobile","fingerprint":"ABCD","port":53317,"protocol":"https","download":false,"announce":false}"#;
        let b = r#"{"alias":"Galaxy","fingerprint":"1234","announcement":true}"#;
        let pa: DiscoveryPacket = serde_json::from_str(a).unwrap();
        let pb: DiscoveryPacket = serde_json::from_str(b).unwrap();
        assert_eq!(pa.alias, "Pixel 8");
        assert_eq!(pa.announce, Some(false));
        assert_eq!(pb.port, DEFAULT_PORT);
        assert_eq!(pb.protocol, "https");
        assert_eq!(pb.announce, Some(true));
    }

    #[test]
    fn private_lan_guard_accepts_only_rfc1918() {
        for ok in [
            Ipv4Addr::new(192, 168, 1, 50),
            Ipv4Addr::new(192, 168, 137, 1),
            Ipv4Addr::new(10, 0, 0, 5),
            Ipv4Addr::new(172, 16, 0, 1),
            Ipv4Addr::new(172, 31, 255, 254),
        ] {
            assert!(is_private_lan_ipv4(ok), "{ok} should be allowed");
        }
        for bad in [
            Ipv4Addr::new(127, 0, 0, 1),
            Ipv4Addr::new(169, 254, 1, 1),
            Ipv4Addr::new(8, 8, 8, 8),
            Ipv4Addr::new(172, 15, 255, 255),
            Ipv4Addr::new(172, 32, 0, 1),
            Ipv4Addr::new(224, 0, 0, 167),
            Ipv4Addr::new(0, 0, 0, 0),
        ] {
            assert!(!is_private_lan_ipv4(bad), "{bad} should be rejected");
        }
    }

    #[test]
    fn constant_time_sha256_compare() {
        let mut digest = [0u8; 32];
        digest[0] = 0xab;
        digest[31] = 0x0f;
        let upper = hex_upper(&digest);
        let lower = upper.to_ascii_lowercase();
        assert!(ct_eq_sha256_hex(&digest, &upper));
        assert!(ct_eq_sha256_hex(&digest, &lower));
        let mut flipped = upper.clone();
        flipped.replace_range(0..1, "B");
        assert!(!ct_eq_sha256_hex(&digest, &flipped));
        assert!(!ct_eq_sha256_hex(&digest, "ABCD"));
        assert!(!ct_eq_sha256_hex(&digest, &"Z".repeat(64)));
    }

    #[test]
    fn encodes_query_values() {
        assert_eq!(url_encode("a+b/c=d&e f~1"), "a%2Bb%2Fc%3Dd%26e%20f~1");
    }

    #[test]
    fn builds_valid_bmp_header() {
        let mut dib = vec![0u8; 100];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        let h = bmp_file_header(&dib).unwrap();
        assert_eq!(&h[0..2], b"BM");
        assert_eq!(u32::from_le_bytes(h[2..6].try_into().unwrap()), 114);
        assert_eq!(u32::from_le_bytes(h[10..14].try_into().unwrap()), 54);
        assert!(bmp_file_header(&[0u8; 10]).is_none());
        let mut bad = vec![0u8; 100];
        bad[0..4].copy_from_slice(&999u32.to_le_bytes());
        assert!(bmp_file_header(&bad).is_none());
    }
}
