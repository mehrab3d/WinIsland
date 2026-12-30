//! User-initiated LocalSend v2 LAN sender and receiver using pure-Rust `rustls` + `graviola`
//! (TLS 1.2 & 1.3, RSA/ECDSA/Ed25519 peer certs, real ECDSA P-256 mTLS client cert,
//! strict fail-closed DER SHA-256 fingerprint pinning), Winsock2 UDP multicast across
//! all eligible LAN adapters, optional HTTPS TCP `/api/localsend/v2/register` listener
//! while discovery is active, and a rotating diagnostic log.
//! Reference spec: https://github.com/localsend/protocol (Apache-2.0)

use crate::{prefs::SavedPeer, transfer::Item};
use graviola::{
    hashing::{Hash, Sha256},
    signing::ecdsa::{P256, SigningKey},
};
use rustls::{
    ClientConfig, ClientConnection, ProtocolVersion, ServerConfig, ServerConnection,
    SignatureScheme, StreamOwned,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{
        CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
    },
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::{
        Foundation::*,
        NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
        Networking::WinSock::*,
        System::{
            SystemInformation::GetTickCount64,
            Threading::{CreateEventW, SetEvent, WaitForMultipleObjects},
        },
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
    core::PCWSTR,
};
use winisland::localsend_proto::{
    self, DEFAULT_PORT, DeviceInfo, DiscoveryPacket, FileMeta, MULTICAST_ADDR,
    PrepareUploadRequest, PrepareUploadResponse,
};

pub mod identity;
pub mod pairing;
pub mod receive;
pub const CHANGED: u32 = WM_APP + 49;
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(12);
const CHUNK_SIZE: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 128 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_REGISTER_BODY_BYTES: usize = 16 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const LOG_MAX_BYTES: u64 = 512 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub alias: String,
    pub ip: Ipv4Addr,
    pub port: u16,
    pub https: bool,
    pub fingerprint: String,
    pub model: String,
    pub last_seen_ms: u64,
}

fn matches_phone(alias: &str, port: u16, fingerprint: &str) -> bool {
    port == 53318
        && localsend_proto::is_valid_sha256_hex(fingerprint)
        && alias == format!("Island {}", fingerprint[..6].to_ascii_uppercase())
}

// The original Companion saved a favorite only after a successful upload.
// Keep those pairings, but never treat arbitrary LocalSend favorites as phones.
pub fn paired_phone(o: &crate::prefs::Options) -> Option<&SavedPeer> {
    o.favorite_peer.as_ref().filter(|s| {
        o.wifi_favorite_enabled
            && s.https
            && matches_phone(&s.alias, s.port, &s.fingerprint)
            && Peer::from_saved(s).is_some()
    })
}

impl Peer {
    pub fn paired_with(&self, options: &crate::prefs::Options) -> bool {
        paired_phone(options).is_some_and(|saved| {
            self.https
                && self.port == saved.port
                && self.fingerprint.eq_ignore_ascii_case(&saved.fingerprint)
        })
    }

    // Only offer an unconfirmed address if the upload will verify the saved
    // certificate before writing any HTTP headers or file data.
    pub fn saved_target(options: &crate::prefs::Options) -> Option<Self> {
        let saved = options.favorite_peer.as_ref()?;
        if options.wifi_favorite_enabled && saved.https {
            Self::from_saved(saved)
        } else {
            None
        }
    }

    pub fn to_saved(&self) -> SavedPeer {
        SavedPeer {
            alias: self.alias.clone(),
            ip: self.ip.to_string(),
            port: self.port,
            https: self.https,
            fingerprint: self.fingerprint.clone(),
        }
    }
    pub fn from_saved(s: &SavedPeer) -> Option<Self> {
        let ip: Ipv4Addr = s.ip.parse().ok()?;
        if !localsend_proto::is_private_lan_ipv4(ip) || s.port == 0 {
            return None;
        }
        if s.https && !localsend_proto::is_valid_sha256_hex(&s.fingerprint) {
            return None;
        }
        Some(Self {
            alias: s.alias.clone(),
            ip,
            port: s.port,
            https: s.https,
            fingerprint: s.fingerprint.to_ascii_uppercase(),
            model: "Saved".into(),
            last_seen_ms: 0,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ShareState {
    #[default]
    Idle,
    Discovering,
    WaitingAccept {
        alias: String,
    },
    Sending {
        alias: String,
        file_name: String,
        index: usize,
        total: usize,
        sent_bytes: u64,
        total_bytes: u64,
    },
    Done {
        alias: String,
        count: usize,
    },
    Error(String),
}

impl ShareState {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::WaitingAccept { .. } | Self::Sending { .. })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShareSnapshot {
    pub peers: Vec<Peer>,
    pub state: ShareState,
    pub last_error: Option<String>,
    pub discovered_favorite: Option<SavedPeer>,
}

impl ShareSnapshot {
    // Keep the same button while discovery catches up. A matching HTTPS
    // fingerprint lets us follow the phone if its LAN address changed.
    pub fn favorite_target(&self, options: &crate::prefs::Options) -> Option<Peer> {
        let saved = Peer::saved_target(options)?;
        if let Some(live) = self.peers.iter().find(|p| {
            p.https
                && p.port == saved.port
                && p.fingerprint.eq_ignore_ascii_case(&saved.fingerprint)
        }) {
            return Some(live.clone());
        }
        Some(saved)
    }
}

fn ticks() -> u64 {
    unsafe { GetTickCount64() }
}

fn post_changed(hwnd: usize) {
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as _)), CHANGED, WPARAM(0), LPARAM(0));
        }
    }
}

// ---------------------------------------------------------------------------
// Rotating diagnostic logger (%APPDATA%\WinIsland-Companion\localsend.log)
// ---------------------------------------------------------------------------

static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn default_log_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("WinIsland-Companion/localsend.log"))
}

fn format_utc_timestamp(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (year, month, day, hour, minute, second) = unix_to_ymdhms(secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Howard Hinnant's civil-from-days algorithm (UTC, no external crate).
fn unix_to_ymdhms(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = (rem / 3_600) as u32;
    let minute = ((rem % 3_600) / 60) as u32;
    let second = (rem % 60) as u32;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + i64::from(month <= 2);
    (year, month, day, hour, minute, second)
}

fn redact_query_tokens(path: &str) -> String {
    let Some((base, query)) = path.split_once('?') else {
        return path.to_string();
    };
    let mut out = String::with_capacity(path.len());
    out.push_str(base);
    out.push('?');
    for (i, pair) in query.split('&').enumerate() {
        if i > 0 {
            out.push('&');
        }
        if let Some((k, _)) = pair.split_once('=')
            && k.eq_ignore_ascii_case("token")
        {
            out.push_str(k);
            out.push_str("=<redacted>");
        } else {
            out.push_str(pair);
        }
    }
    out
}

fn write_log_line(path: &Path, level: &str, msg: &str) {
    let lock = LOG_LOCK.get_or_init(|| Mutex::new(()));
    let Ok(_guard) = lock.lock() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if fs::metadata(path).is_ok_and(|m| m.len() >= LOG_MAX_BYTES) {
        let backup = path.with_file_name(format!(
            "{}.1",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("localsend.log")
        ));
        let _ = fs::remove_file(&backup);
        let _ = fs::rename(path, &backup);
    }
    let clean: String = msg
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    let ts = format_utc_timestamp(SystemTime::now());
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[{ts}] [{level}] {clean}");
    }
}

fn log_event(level: &str, msg: impl AsRef<str>) {
    if let Some(path) = default_log_path() {
        write_log_line(&path, level, msg.as_ref());
    }
}

fn log_info(msg: impl AsRef<str>) {
    log_event("INFO", msg);
}
fn log_warn(msg: impl AsRef<str>) {
    log_event("WARN", msg);
}
fn log_error(msg: impl AsRef<str>) {
    log_event("ERROR", msg);
}

// ---------------------------------------------------------------------------
// Hashing, RNG & pure-Rust X.509v3 self-signed ECDSA P-256 identity
// ---------------------------------------------------------------------------

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::hash(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

fn random_hex_32() -> String {
    let mut buf = [0u8; 32];
    let _ = graviola::random::fill(&mut buf);
    localsend_proto::hex_upper(&buf)
}

fn der_len(buf: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        buf.push(len as u8);
    } else if len <= 0xff {
        buf.push(0x81);
        buf.push(len as u8);
    } else if len <= 0xffff {
        buf.push(0x82);
        buf.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        buf.push(0x83);
        buf.push((len >> 16) as u8);
        buf.push((len >> 8) as u8);
        buf.push(len as u8);
    }
}

fn der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(tag);
    der_len(&mut out, body.len());
    out.extend_from_slice(body);
    out
}

fn der_seq(parts: &[&[u8]]) -> Vec<u8> {
    let total: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(total + 5);
    out.push(0x30);
    der_len(&mut out, total);
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

fn der_set(parts: &[&[u8]]) -> Vec<u8> {
    let total: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(total + 5);
    out.push(0x31);
    der_len(&mut out, total);
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

fn der_oid(oid_bytes: &[u8]) -> Vec<u8> {
    der_tlv(0x06, oid_bytes)
}

fn der_integer_positive(raw: &[u8]) -> Vec<u8> {
    let trimmed = match raw.iter().position(|&b| b != 0) {
        Some(i) => &raw[i..],
        None => &[1u8],
    };
    let mut body = Vec::with_capacity(trimmed.len() + 1);
    if trimmed[0] & 0x80 != 0 {
        body.push(0x00);
    }
    body.extend_from_slice(trimmed);
    der_tlv(0x02, &body)
}

fn der_bit_string(bytes: &[u8], unused_bits: u8) -> Vec<u8> {
    let mut body = Vec::with_capacity(bytes.len() + 1);
    body.push(unused_bits);
    body.extend_from_slice(bytes);
    der_tlv(0x03, &body)
}

fn der_x509_time(secs: u64) -> Vec<u8> {
    let (year, month, day, hour, minute, second) = unix_to_ymdhms(secs);
    if (1950..=2049).contains(&year) {
        let s = format!(
            "{:02}{month:02}{day:02}{hour:02}{minute:02}{second:02}Z",
            year % 100
        );
        der_tlv(0x17, s.as_bytes())
    } else {
        let s = format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}Z");
        der_tlv(0x18, s.as_bytes())
    }
}

/// Ephemeral RAM-only ECDSA P-256 self-signed X.509v3 certificate & PKCS#8 private key.
/// Works seamlessly for both LocalSend v1.18+/v1.19+ mTLS client auth and the optional
/// HTTPS `/api/localsend/v2/register` TCP listener — with zero Windows CNG or disk writes.
struct ClientIdentity {
    cert_der: CertificateDer<'static>,
    key_der: PrivatePkcs8KeyDer<'static>,
    fingerprint: String,
}

impl ClientIdentity {
    fn generate() -> Result<Self, String> {
        let key = SigningKey::<P256>::generate()
            .map_err(|e| format!("ECDSA P-256 keygen failed: {e:?}"))?;
        let mut pkcs8_buf = [0u8; 256];
        let pkcs8 = key
            .to_pkcs8_der(&mut pkcs8_buf)
            .map_err(|e| format!("PKCS#8 encode failed: {e:?}"))?
            .to_vec();
        let mut spki_buf = [0u8; 256];
        let spki = key
            .to_spki_der(&mut spki_buf)
            .map_err(|e| format!("SPKI encode failed: {e:?}"))?
            .to_vec();

        let mut serial_raw = [0u8; 16];
        graviola::random::fill(&mut serial_raw).map_err(|e| format!("RNG serial failed: {e:?}"))?;
        serial_raw[0] &= 0x7f;
        serial_raw[15] |= 0x01;

        let version_v3 = der_tlv(0xa0, &der_tlv(0x02, &[2]));
        let serial = der_integer_positive(&serial_raw);
        // ecdsa-with-SHA256 = 1.2.840.10045.4.3.2 (no NULL parameter per RFC 5758)
        let sig_alg = der_seq(&[&der_oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02])]);

        // CN=WinIsland
        let cn_oid = der_oid(&[0x55, 0x04, 0x03]);
        let cn_val = der_tlv(0x0c, b"WinIsland");
        let cn_attr = der_seq(&[&cn_oid, &cn_val]);
        let cn_set = der_set(&[&cn_attr]);
        let name = der_seq(&[&cn_set]);

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(1_735_689_600);
        let not_before = der_x509_time(now_secs.saturating_sub(86_400));
        let not_after = der_x509_time(now_secs.saturating_add(365 * 86_400));
        let validity = der_seq(&[&not_before, &not_after]);

        // BasicConstraints (2.5.29.19), critical, CA:FALSE
        let bc_ext = der_seq(&[
            &der_oid(&[0x55, 0x1d, 0x13]),
            &der_tlv(0x01, &[0xff]),
            &der_tlv(0x04, &der_seq(&[])),
        ]);
        // KeyUsage (2.5.29.15), critical, digitalSignature (bit 0)
        let ku_ext = der_seq(&[
            &der_oid(&[0x55, 0x1d, 0x0f]),
            &der_tlv(0x01, &[0xff]),
            &der_tlv(0x04, &der_bit_string(&[0x80], 7)),
        ]);
        // ExtendedKeyUsage (2.5.29.37): serverAuth + clientAuth
        let eku_seq = der_seq(&[
            &der_oid(&[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01]),
            &der_oid(&[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x02]),
        ]);
        let eku_ext = der_seq(&[&der_oid(&[0x55, 0x1d, 0x25]), &der_tlv(0x04, &eku_seq)]);
        let exts_seq = der_seq(&[&bc_ext, &ku_ext, &eku_ext]);
        let exts_tagged = der_tlv(0xa3, &exts_seq);

        let tbs = der_seq(&[
            &version_v3,
            &serial,
            &sig_alg,
            &name,
            &validity,
            &name,
            &spki,
            &exts_tagged,
        ]);

        let mut sig_buf = [0u8; 128];
        let sig_der = key
            .sign_asn1::<Sha256>(&[&tbs], &mut sig_buf)
            .map_err(|e| format!("cert self-sign failed: {e:?}"))?;
        let sig_bits = der_bit_string(sig_der, 0);
        let cert_bytes = der_seq(&[&tbs, &sig_alg, &sig_bits]);
        let fingerprint = localsend_proto::hex_upper(&sha256_bytes(&cert_bytes));

        Ok(Self {
            cert_der: CertificateDer::from(cert_bytes),
            key_der: PrivatePkcs8KeyDer::from(pkcs8),
            fingerprint,
        })
    }

    fn cert_chain(&self) -> Vec<CertificateDer<'static>> {
        vec![self.cert_der.clone()]
    }

    fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(self.key_der.clone_key())
    }
}

fn crypto_provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER
        .get_or_init(|| Arc::new(rustls_graviola::default_provider()))
        .clone()
}

fn resolve_identity<'a>(
    cell: &'a OnceLock<Option<ClientIdentity>>,
    fallback_fp: &str,
) -> (Option<&'a ClientIdentity>, String) {
    let id = cell
        .get_or_init(|| match identity::load() {
            Ok(id) => {
                log_info(format!(
                    "Loaded protected companion identity fp={}",
                    id.fingerprint
                ));
                Some(id)
            }
            Err(err) => {
                log_error(format!("Identity generation failed: {err}"));
                None
            }
        })
        .as_ref();
    let fp = id
        .map(|c| c.fingerprint.clone())
        .unwrap_or_else(|| fallback_fp.to_string());
    (id, fp)
}

// ---------------------------------------------------------------------------
// Strict fail-closed SHA-256 DER fingerprint pinning verifier
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct PinVerifier {
    expected_hex: String,
    observed_hex: Arc<Mutex<Option<String>>>,
    pin_matched: Arc<AtomicBool>,
    algs: WebPkiSupportedAlgorithms,
}

impl PinVerifier {
    fn new(
        expected_hex: String,
        observed_hex: Arc<Mutex<Option<String>>>,
        pin_matched: Arc<AtomicBool>,
        algs: WebPkiSupportedAlgorithms,
    ) -> Self {
        Self {
            expected_hex: expected_hex.to_ascii_uppercase(),
            observed_hex,
            pin_matched,
            algs,
        }
    }
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let digest = sha256_bytes(end_entity.as_ref());
        let actual_hex = localsend_proto::hex_upper(&digest);
        if let Ok(mut g) = self.observed_hex.lock() {
            *g = Some(actual_hex.clone());
        }
        if localsend_proto::ct_eq_sha256_hex(&digest, &self.expected_hex) {
            self.pin_matched.store(true, Ordering::Release);
            Ok(ServerCertVerified::assertion())
        } else {
            self.pin_matched.store(false, Ordering::Release);
            Err(rustls::Error::General(format!(
                "certificate fingerprint mismatch: expected {}, got {}",
                self.expected_hex, actual_hex
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

fn build_tls_client_config(
    expected_fingerprint: &str,
    client_id: Option<&ClientIdentity>,
    observed_hex: Arc<Mutex<Option<String>>>,
    pin_matched: Arc<AtomicBool>,
) -> Result<Arc<ClientConfig>, String> {
    let provider = crypto_provider();
    let algs = provider.signature_verification_algorithms;
    let verifier = Arc::new(PinVerifier::new(
        expected_fingerprint.to_string(),
        observed_hex,
        pin_matched,
        algs,
    ));
    let builder = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| format!("TLS protocol config error: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(verifier);

    let mut cfg = if let Some(id) = client_id {
        builder
            .with_client_auth_cert(id.cert_chain(), id.private_key())
            .map_err(|e| format!("client auth cert error: {e}"))?
    } else {
        builder.with_no_client_auth()
    };
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

fn build_tls_server_config(id: &ClientIdentity) -> Result<Arc<ServerConfig>, String> {
    let provider = crypto_provider();
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| format!("TLS server config error: {e}"))?
        .with_no_client_auth()
        .with_single_cert(id.cert_chain(), id.private_key())
        .map_err(|e| format!("TLS server cert error: {e}"))?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

// ---------------------------------------------------------------------------
// Winsock / LAN adapter helpers
// ---------------------------------------------------------------------------

struct WsaGuard;
impl WsaGuard {
    fn start() -> bool {
        let mut data = WSADATA::default();
        unsafe { WSAStartup(0x0202, &mut data) == 0 }
    }
}
impl Drop for WsaGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = WSACleanup();
        }
    }
}

struct SockGuard(SOCKET);
impl Drop for SockGuard {
    fn drop(&mut self) {
        if self.0 != INVALID_SOCKET {
            unsafe {
                let _ = closesocket(self.0);
            }
        }
    }
}

struct WsaEventGuard(WSAEVENT);
impl Drop for WsaEventGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = WSACloseEvent(self.0);
        }
    }
}

unsafe fn wide_to_lowercase(ptr: windows::core::PWSTR) -> String {
    if ptr.0.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while len < 512 && *ptr.0.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr.0, len)).to_ascii_lowercase()
    }
}

/// Rank all active physical LAN/Wi-Fi RFC 1918 IPv4 adapters while skipping
/// WSL/Hyper-V/Docker/VPN/virtual adapters.
pub fn pick_all_lan_ipv4() -> Vec<Ipv4Addr> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    unsafe {
        let mut len: u32 = 16 * 1024;
        let mut buf = vec![0u8; len as usize];
        for _ in 0..3 {
            let ret = GetAdaptersAddresses(
                AF_INET.0 as u32,
                flags,
                None,
                Some(buf.as_mut_ptr().cast()),
                &mut len,
            );
            if ret == ERROR_BUFFER_OVERFLOW.0 {
                buf.resize(len as usize, 0);
                continue;
            }
            if ret != ERROR_SUCCESS.0 {
                return Vec::new();
            }
            break;
        }
        let mut candidates: Vec<(i32, Ipv4Addr)> = Vec::new();
        let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !cur.is_null() {
            let adapter = &*cur;
            cur = adapter.Next;
            if adapter.OperStatus != IfOperStatusUp
                || adapter.IfType == IF_TYPE_SOFTWARE_LOOPBACK
                || adapter.IfType == IF_TYPE_TUNNEL
            {
                continue;
            }
            let desc = wide_to_lowercase(adapter.Description);
            let name = wide_to_lowercase(adapter.FriendlyName);
            let is_virtual = [
                "vethernet",
                "wsl",
                "hyper-v",
                "docker",
                "vmware",
                "virtualbox",
                "tap-",
                "tun",
                "wireguard",
                "tailscale",
                "zerotier",
                "nordlynx",
                "bluetooth",
                "npcap",
            ]
            .iter()
            .any(|needle| desc.contains(needle) || name.contains(needle));
            if is_virtual {
                continue;
            }
            let has_gateway = !adapter.FirstGatewayAddress.is_null();
            let mut u = adapter.FirstUnicastAddress;
            while !u.is_null() {
                let sa = (*u).Address.lpSockaddr;
                u = (*u).Next;
                if sa.is_null() || (*sa).sa_family != AF_INET {
                    continue;
                }
                let sin = &*sa.cast::<SOCKADDR_IN>();
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                if !localsend_proto::is_private_lan_ipv4(ip) {
                    continue;
                }
                let mut score = 20;
                if has_gateway {
                    score += 100;
                }
                if adapter.IfType == IF_TYPE_IEEE80211 {
                    score += 50;
                } else if adapter.IfType == IF_TYPE_ETHERNET_CSMACD {
                    score += 40;
                }
                if !candidates.iter().any(|(_, existing)| *existing == ip) {
                    candidates.push((score, ip));
                }
            }
        }
        candidates.sort_by_key(|a| std::cmp::Reverse(a.0));
        candidates.into_iter().map(|(_, ip)| ip).collect()
    }
}

fn upsert_peer(peers: &mut Vec<Peer>, incoming: Peer) {
    if let Some(existing) = peers.iter_mut().find(|p| {
        (!incoming.fingerprint.is_empty()
            && p.fingerprint.eq_ignore_ascii_case(&incoming.fingerprint))
            || (p.ip == incoming.ip && p.port == incoming.port)
    }) {
        *existing = incoming;
    } else {
        if peers.len() >= 16 {
            peers.remove(0);
        }
        peers.push(incoming);
    }
}

// ---------------------------------------------------------------------------
// Cancellation handle for active TCP stream
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct ActiveStream(Arc<Mutex<Option<TcpStream>>>);

impl ActiveStream {
    fn set(&self, stream: &TcpStream) {
        if let Ok(cloned) = stream.try_clone()
            && let Ok(mut g) = self.0.lock()
        {
            *g = Some(cloned);
        }
    }
    fn clear(&self) {
        if let Ok(mut g) = self.0.lock() {
            *g = None;
        }
    }
    fn abort(&self) {
        let stream = self.0.lock().ok().and_then(|mut g| g.take());
        if let Some(s) = stream {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

struct StreamSlotGuard(ActiveStream);
impl Drop for StreamSlotGuard {
    fn drop(&mut self) {
        self.0.clear();
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust HTTP/1.1 client (HTTPS via rustls + plain HTTP for HTTP peers)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct HttpResponse {
    status: u16,
    body: Vec<u8>,
}

enum CallErr {
    Cancelled,
    Msg(String),
}

enum TransportStream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for TransportStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for TransportStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

fn format_io_err(peer: &Peer, stage: &str, err: &std::io::Error) -> String {
    match err.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
            format!("Timed out waiting for {} ({stage})", peer.alias)
        }
        std::io::ErrorKind::ConnectionRefused => {
            format!("Port {} refused by {} (open LocalSend)", peer.port, peer.ip)
        }
        std::io::ErrorKind::ConnectionReset => {
            format!("Connection reset by {} ({stage})", peer.alias)
        }
        std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::BrokenPipe => {
            format!("Connection lost ({stage}): {err}")
        }
        std::io::ErrorKind::UnexpectedEof => {
            format!("Connection closed early ({stage})")
        }
        _ => format!("{stage} failed: {err}"),
    }
}

fn write_all_checked(
    stream: &mut impl Write,
    mut bytes: &[u8],
    cancel: &AtomicBool,
    on_progress: &mut impl FnMut(u64),
) -> Result<(), CallErr> {
    while !bytes.is_empty() {
        if cancel.load(Ordering::Acquire) {
            return Err(CallErr::Cancelled);
        }
        let chunk = bytes.len().min(CHUNK_SIZE);
        match stream.write(&bytes[..chunk]) {
            Ok(0) => {
                return Err(if cancel.load(Ordering::Acquire) {
                    CallErr::Cancelled
                } else {
                    CallErr::Msg("Connection closed while sending".into())
                });
            }
            Ok(n) => {
                bytes = &bytes[n..];
                on_progress(n as u64);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(if cancel.load(Ordering::Acquire) {
                    CallErr::Cancelled
                } else {
                    CallErr::Msg(format!("Write error: {e}"))
                });
            }
        }
    }
    Ok(())
}

fn read_http_line(
    reader: &mut BufReader<&mut TransportStream>,
    remaining: &mut usize,
) -> Result<String, String> {
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| format!("Read header error: {e}"))?;
    if n == 0 {
        return Err("Connection closed before HTTP response".into());
    }
    if n > *remaining {
        return Err("HTTP response headers too large".into());
    }
    *remaining -= n;
    Ok(line)
}

fn read_chunked_body(reader: &mut BufReader<&mut TransportStream>) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    let mut header_budget = MAX_HEADER_BYTES;
    loop {
        let size_line = read_http_line(reader, &mut header_budget)?;
        let size_token = size_line.trim().split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_token, 16)
            .map_err(|_| format!("Invalid chunk size '{size_token}'"))?;
        if chunk_len == 0 {
            // Drain trailer lines up to blank line.
            loop {
                let trailer = read_http_line(reader, &mut header_budget)?;
                if trailer == "\r\n" || trailer == "\n" {
                    break;
                }
            }
            break;
        }
        let mut remaining = chunk_len;
        let mut buf = [0u8; 4096];
        while remaining > 0 {
            let want = remaining.min(buf.len());
            let n = reader
                .read(&mut buf[..want])
                .map_err(|e| format!("Chunk read error: {e}"))?;
            if n == 0 {
                return Err("Truncated chunked HTTP response".into());
            }
            let take = MAX_RESPONSE_BYTES.saturating_sub(body.len()).min(n);
            body.extend_from_slice(&buf[..take]);
            remaining -= n;
        }
        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .map_err(|e| format!("Missing chunk terminator: {e}"))?;
        if crlf != *b"\r\n" {
            return Err("Invalid chunk terminator".into());
        }
    }
    Ok(body)
}

fn read_http_response(stream: &mut TransportStream) -> Result<HttpResponse, String> {
    let mut reader = BufReader::with_capacity(8192, stream);
    let mut header_budget = MAX_HEADER_BYTES;
    let status_line = read_http_line(&mut reader, &mut header_budget)?;
    let status_trim = status_line.trim();
    let mut parts = status_trim.split_whitespace();
    let proto = parts.next().unwrap_or("");
    if !proto.starts_with("HTTP/1.") {
        return Err(format!("Unexpected protocol response: {status_trim}"));
    }
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("Invalid HTTP status line: {status_trim}"))?;

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    loop {
        let line = read_http_line(&mut reader, &mut header_budget)?;
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("content-length") {
                if let Ok(len) = val.parse::<usize>() {
                    content_length = Some(len);
                }
            } else if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
        }
    }

    if (100..200).contains(&status) || status == 204 || status == 304 {
        return Ok(HttpResponse {
            status,
            body: Vec::new(),
        });
    }
    if (300..400).contains(&status) {
        return Err(format!("Unexpected redirect refused (HTTP {status})"));
    }

    let body = if chunked {
        read_chunked_body(&mut reader)?
    } else if let Some(len) = content_length {
        let mut out = Vec::with_capacity(len.min(MAX_RESPONSE_BYTES));
        let mut remaining = len;
        let mut buf = [0u8; 4096];
        while remaining > 0 {
            let want = remaining.min(buf.len());
            let n = reader
                .read(&mut buf[..want])
                .map_err(|e| format!("Body read error: {e}"))?;
            if n == 0 {
                return Err(format!(
                    "Truncated HTTP response (expected {len} bytes, got {})",
                    len - remaining
                ));
            }
            let take = MAX_RESPONSE_BYTES.saturating_sub(out.len()).min(n);
            out.extend_from_slice(&buf[..take]);
            remaining -= n;
        }
        out
    } else {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let take = MAX_RESPONSE_BYTES.saturating_sub(out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                    if out.len() >= MAX_RESPONSE_BYTES {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("Body read error: {e}")),
            }
        }
        out
    };

    Ok(HttpResponse { status, body })
}

fn tls_version_name(v: Option<ProtocolVersion>) -> &'static str {
    match v {
        Some(ProtocolVersion::TLSv1_3) => "TLSv1.3",
        Some(ProtocolVersion::TLSv1_2) => "TLSv1.2",
        Some(_) => "TLS-other",
        None => "unknown",
    }
}

fn extract_error_detail(body: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct ErrJson {
        message: Option<String>,
        error: Option<String>,
    }
    if let Ok(parsed) = serde_json::from_slice::<ErrJson>(body)
        && let Some(m) = parsed.message.or(parsed.error)
    {
        let trimmed = m.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.chars().take(80).collect());
        }
    }
    let text = std::str::from_utf8(body).ok()?.trim();
    if text.is_empty() || text.starts_with('<') {
        return None;
    }
    Some(text.chars().take(80).collect())
}

#[allow(clippy::too_many_arguments)]
fn http_request_checked(
    peer: &Peer,
    client_id: Option<&ClientIdentity>,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    content_length: u64,
    recv_timeout: Duration,
    active_stream: &ActiveStream,
    cancel: &AtomicBool,
    allow_loopback: bool,
    write_body: impl FnOnce(&mut TransportStream) -> Result<(), CallErr>,
) -> Result<HttpResponse, String> {
    let ip_ok =
        localsend_proto::is_private_lan_ipv4(peer.ip) || (allow_loopback && peer.ip.is_loopback());
    if !ip_ok {
        return Err("LAN devices only".into());
    }
    if peer.port == 0 {
        return Err("Invalid phone port".into());
    }
    if peer.https && !localsend_proto::is_valid_sha256_hex(&peer.fingerprint) {
        return Err("Missing phone certificate fingerprint".into());
    }
    if cancel.load(Ordering::Acquire) {
        return Err("Cancelled".into());
    }

    let scheme = if peer.https { "https" } else { "http" };
    let safe_path = redact_query_tokens(path);
    let addr = SocketAddr::new(IpAddr::V4(peer.ip), peer.port);
    log_info(format!(
        "HTTP {method} {scheme}://{addr}{safe_path} len={content_length}"
    ));

    let tcp = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|e| {
        let msg = format_io_err(peer, "connect", &e);
        log_error(format!("Connect failed to {scheme}://{addr}: {e} -> {msg}"));
        msg
    })?;
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_write_timeout(Some(WRITE_TIMEOUT));
    let _ = tcp.set_read_timeout(Some(recv_timeout));
    active_stream.set(&tcp);
    let _slot = StreamSlotGuard(active_stream.clone());

    if cancel.load(Ordering::Acquire) {
        return Err("Cancelled".into());
    }

    let mut transport = if peer.https {
        let observed_hex = Arc::new(Mutex::new(None::<String>));
        let pin_matched = Arc::new(AtomicBool::new(false));
        let cfg = build_tls_client_config(
            &peer.fingerprint,
            client_id,
            observed_hex.clone(),
            pin_matched.clone(),
        )?;
        let server_name = ServerName::IpAddress(IpAddr::V4(peer.ip).into());
        let mut conn =
            ClientConnection::new(cfg, server_name).map_err(|e| format!("TLS init failed: {e}"))?;
        // Complete the ENTIRE TLS handshake + SHA-256 fingerprint pin check BEFORE
        // building or writing a single byte of HTTP headers (no sessionId/token leak).
        let mut tcp_ref = tcp;
        if let Err(e) = conn.complete_io(&mut tcp_ref) {
            let observed = observed_hex.lock().ok().and_then(|g| g.clone());
            if cancel.load(Ordering::Acquire) {
                return Err("Cancelled".into());
            }
            if !pin_matched.load(Ordering::Acquire)
                && let Some(actual) = observed
            {
                let short_exp = &peer.fingerprint[..8.min(peer.fingerprint.len())];
                let short_act = &actual[..8.min(actual.len())];
                let msg = format!("Cert fingerprint mismatch (exp {short_exp}…, got {short_act}…)");
                log_error(format!(
                    "TLS PIN MISMATCH {addr}: expected={} actual={} err={e}",
                    peer.fingerprint, actual
                ));
                return Err(msg);
            }
            let err_str = e.to_string();
            log_error(format!("TLS handshake failed {addr}: {e}"));
            if err_str
                .to_ascii_lowercase()
                .contains("fingerprint mismatch")
            {
                return Err("Cert fingerprint mismatch".into());
            }
            if err_str
                .to_ascii_lowercase()
                .contains("certificate required")
            {
                return Err("Phone requires client certificate".into());
            }
            return Err(format!("TLS handshake failed: {err_str}"));
        }
        if !pin_matched.load(Ordering::Acquire) {
            log_error(format!("TLS fail-closed guard triggered for {addr}"));
            return Err("Cert fingerprint mismatch".into());
        }
        let ver = tls_version_name(conn.protocol_version());
        let cipher = conn
            .negotiated_cipher_suite()
            .map(|c| format!("{:?}", c.suite()))
            .unwrap_or_else(|| "unknown".into());
        let observed = observed_hex
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_default();
        log_info(format!(
            "TLS OK {addr}: proto={ver} cipher={cipher} cert_sha256={observed} client_cert={}",
            client_id.is_some()
        ));
        TransportStream::Tls(Box::new(StreamOwned::new(conn, tcp_ref)))
    } else {
        log_info(format!(
            "Plain HTTP connected {addr} (peer advertised http)"
        ));
        TransportStream::Plain(tcp)
    };

    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nUser-Agent: WinIsland/1.0\r\nConnection: close\r\n",
        peer.ip, peer.port
    );
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    if content_length > 0 || method == "POST" {
        head.push_str(&format!("Content-Length: {content_length}\r\n"));
    }
    head.push_str("\r\n");

    write_all_checked(&mut transport, head.as_bytes(), cancel, &mut |_| {}).map_err(
        |e| match e {
            CallErr::Cancelled => "Cancelled".into(),
            CallErr::Msg(m) => {
                log_error(format!(
                    "HTTP header write failed {scheme}://{addr}{safe_path}: {m}"
                ));
                m
            }
        },
    )?;

    if content_length > 0 {
        write_body(&mut transport).map_err(|e| match e {
            CallErr::Cancelled => "Cancelled".into(),
            CallErr::Msg(m) => {
                log_error(format!(
                    "HTTP body write failed {scheme}://{addr}{safe_path}: {m}"
                ));
                m
            }
        })?;
    }
    transport.flush().map_err(|e| {
        if cancel.load(Ordering::Acquire) {
            "Cancelled".into()
        } else {
            let msg = format_io_err(peer, "flush", &e);
            log_error(format!(
                "HTTP flush failed {scheme}://{addr}{safe_path}: {e}"
            ));
            msg
        }
    })?;

    let resp = read_http_response(&mut transport).map_err(|e| {
        if cancel.load(Ordering::Acquire) {
            "Cancelled".into()
        } else {
            log_error(format!(
                "HTTP response failed {scheme}://{addr}{safe_path}: {e}"
            ));
            e
        }
    })?;

    log_info(format!(
        "HTTP {} {scheme}://{addr}{safe_path} resp_bytes={}",
        resp.status,
        resp.body.len()
    ));
    Ok(resp)
}

#[allow(clippy::too_many_arguments)]
fn http_request(
    peer: &Peer,
    client_id: Option<&ClientIdentity>,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    content_length: u64,
    recv_timeout: Duration,
    active_stream: &ActiveStream,
    cancel: &AtomicBool,
    write_body: impl FnOnce(&mut TransportStream) -> Result<(), CallErr>,
) -> Result<HttpResponse, String> {
    http_request_checked(
        peer,
        client_id,
        method,
        path,
        content_type,
        content_length,
        recv_timeout,
        active_stream,
        cancel,
        false,
        write_body,
    )
}

// ---------------------------------------------------------------------------
// Payloads
// ---------------------------------------------------------------------------

enum UploadPayload {
    File {
        path: PathBuf,
        name: String,
        size: u64,
        mime: &'static str,
    },
    Text {
        bytes: Vec<u8>,
        name: String,
    },
    Image {
        header: [u8; 14],
        dib: Arc<[u8]>,
        name: String,
    },
}

impl UploadPayload {
    fn name(&self) -> &str {
        match self {
            Self::File { name, .. } | Self::Text { name, .. } | Self::Image { name, .. } => name,
        }
    }
    fn size(&self) -> u64 {
        match self {
            Self::File { size, .. } => *size,
            Self::Text { bytes, .. } => bytes.len() as u64,
            Self::Image { dib, .. } => dib.len() as u64 + 14,
        }
    }
    fn mime(&self) -> &'static str {
        match self {
            Self::File { mime, .. } => mime,
            Self::Text { .. } => "text/plain",
            Self::Image { .. } => "image/bmp",
        }
    }
}

fn build_payloads(items: &[Item]) -> Vec<UploadPayload> {
    let mut out = Vec::new();
    let mut text_n = 0usize;
    let mut img_n = 0usize;
    for item in items {
        match item {
            Item::File(_) | Item::Browser(_) => {
                let Some(path) = item.file_path() else {
                    continue;
                };
                let Ok(meta) = std::fs::metadata(path) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".into());
                let mime = localsend_proto::mime_for_path(path);
                out.push(UploadPayload::File {
                    path: path.to_owned(),
                    name,
                    size: meta.len(),
                    mime,
                });
            }
            Item::Text(text) => {
                text_n += 1;
                let name = if text_n == 1 {
                    "snippet.txt".into()
                } else {
                    format!("snippet-{text_n}.txt")
                };
                out.push(UploadPayload::Text {
                    bytes: text.as_bytes().to_vec(),
                    name,
                });
            }
            Item::Image(dib) => {
                let Some(header) = localsend_proto::bmp_file_header(dib) else {
                    continue;
                };
                img_n += 1;
                let name = if img_n == 1 {
                    "image.bmp".into()
                } else {
                    format!("image-{img_n}.bmp")
                };
                out.push(UploadPayload::Image {
                    header,
                    dib: dib.clone(),
                    name,
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Discovery: Favorite probe + multi-NIC UDP multicast + optional TCP register
// ---------------------------------------------------------------------------

fn probe_favorite(
    fav: &SavedPeer,
    client_id: Option<&ClientIdentity>,
    cancel: &AtomicBool,
) -> Option<Peer> {
    let Some(peer) = Peer::from_saved(fav) else {
        log_warn(format!(
            "Skipping invalid saved favorite peer: ip={} port={} https={}",
            fav.ip, fav.port, fav.https
        ));
        return None;
    };
    let active = ActiveStream::default();
    let resp = match http_request(
        &peer,
        client_id,
        "GET",
        "/api/localsend/v2/info",
        None,
        0,
        Duration::from_millis(2500),
        &active,
        cancel,
        |_| Ok(()),
    ) {
        Ok(r) => r,
        Err(err) => {
            log_warn(format!(
                "Favorite probe failed for {} ({}:{}): {err}",
                peer.alias, peer.ip, peer.port
            ));
            return None;
        }
    };
    if resp.status != 200 {
        log_warn(format!(
            "Favorite probe returned HTTP {} for {} ({}:{})",
            resp.status, peer.alias, peer.ip, peer.port
        ));
        return None;
    }
    let pkt: DiscoveryPacket = match serde_json::from_slice(&resp.body) {
        Ok(p) => p,
        Err(e) => {
            log_warn(format!(
                "Favorite probe invalid JSON from {} ({}:{}): {e}",
                peer.alias, peer.ip, peer.port
            ));
            return None;
        }
    };
    if peer.https
        && !pkt.fingerprint.is_empty()
        && !pkt.fingerprint.eq_ignore_ascii_case(&peer.fingerprint)
    {
        log_warn(format!(
            "Favorite probe fingerprint mismatch for {}: saved={} info={}",
            peer.alias, peer.fingerprint, pkt.fingerprint
        ));
        return None;
    }
    let found = Peer {
        alias: pkt.alias,
        ip: peer.ip,
        port: if pkt.port > 0 { pkt.port } else { peer.port },
        https: pkt.protocol.eq_ignore_ascii_case("https"),
        fingerprint: if pkt.fingerprint.is_empty() {
            peer.fingerprint
        } else {
            pkt.fingerprint.to_ascii_uppercase()
        },
        model: pkt.device_model.unwrap_or_else(|| "Android".into()),
        last_seen_ms: ticks(),
    };
    log_info(format!(
        "Discovered favorite peer via /info: {} ({}:{} {}, model={})",
        found.alias,
        found.ip,
        found.port,
        if found.https { "https" } else { "http" },
        found.model
    ));
    Some(found)
}

// A cancelled search may still be unwinding network I/O. Keep its event
// alive and reject late results under the same lock used to publish peers.
struct Discovery {
    hwnd: usize,
    snapshot: Arc<Mutex<ShareSnapshot>>,
    stop: AtomicBool,
    event: OwnedHandle,
    passive: bool,
    receiver: Option<Arc<receive::Session>>,
}

impl Discovery {
    fn register(&self, ip: Ipv4Addr, pkt: DiscoveryPacket, own_fingerprint: &str) {
        let https = pkt.protocol.eq_ignore_ascii_case("https");
        if !pkt.fingerprint.is_empty()
            && !pkt.fingerprint.eq_ignore_ascii_case(own_fingerprint)
            && (!https || localsend_proto::is_valid_sha256_hex(&pkt.fingerprint))
        {
            self.publish(Peer {
                alias: pkt.alias,
                ip,
                port: if pkt.port > 0 { pkt.port } else { DEFAULT_PORT },
                https,
                fingerprint: pkt.fingerprint.to_ascii_uppercase(),
                model: pkt.device_model.unwrap_or_else(|| "Android".into()),
                last_seen_ms: ticks(),
            });
        }
    }

    fn publish(&self, peer: Peer) {
        if let Ok(mut s) = self.snapshot.lock()
            && !self.stop.load(Ordering::Acquire)
        {
            upsert_peer(&mut s.peers, peer);
            post_changed(self.hwnd);
        }
    }

    fn finish(&self) {
        // An old search must not clear the state of one that just started.
        let mut s = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        unsafe {
            let _ = SetEvent(HANDLE(self.event.as_raw_handle()));
        }
        if matches!(s.state, ShareState::Discovering) {
            s.state = ShareState::Idle;
            post_changed(self.hwnd);
        }
    }
}

fn handle_register_conn(
    tcp: TcpStream,
    peer_ip: Ipv4Addr,
    tls_cfg: Arc<ServerConfig>,
    own_pkt_json: &[u8],
    own_fingerprint: &str,
    discovery: &Discovery,
) {
    if tcp.set_nonblocking(false).is_err() {
        return;
    }
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(3)));
    let Ok(conn) = ServerConnection::new(tls_cfg) else {
        return;
    };
    let mut tls = StreamOwned::new(conn, tcp);
    let mut reader = BufReader::new(&mut tls);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("").split('?').next().unwrap_or("");

    let mut content_length = 0usize;
    let mut budget = MAX_HEADER_BYTES;
    loop {
        let mut line = String::new();
        let Ok(n) = reader.read_line(&mut line) else {
            return;
        };
        if n == 0 || n > budget {
            return;
        }
        budget -= n;
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }

    if method == "POST" && path == "/api/localsend/v2/register" {
        if content_length == 0 || content_length > MAX_REGISTER_BODY_BYTES {
            let _ = write_simple_http(&mut tls, 400, "Bad Request", b"{}");
            return;
        }
        let mut body = vec![0u8; content_length];
        if reader.read_exact(&mut body).is_err() {
            return;
        }
        if let Ok(pkt) = serde_json::from_slice::<DiscoveryPacket>(&body) {
            discovery.register(peer_ip, pkt, own_fingerprint);
        }
        let _ = write_simple_http(&mut tls, 200, "OK", own_pkt_json);
    } else if method == "GET" && path == "/api/localsend/v2/info" {
        let _ = write_simple_http(&mut tls, 200, "OK", own_pkt_json);
    } else {
        let _ = write_simple_http(&mut tls, 404, "Not Found", b"{}");
    }
}

fn write_simple_http(
    w: &mut (impl Write + ?Sized),
    status: u16,
    reason: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    w.write_all(head.as_bytes())?;
    w.write_all(body)?;
    w.flush()
}

fn spawn_register_listener(
    client_id: Option<&ClientIdentity>,
    own_pkt_json: Vec<u8>,
    own_fingerprint: String,
    discovery: Arc<Discovery>,
) -> Option<JoinHandle<()>> {
    let id = client_id?;
    let tls_cfg = match build_tls_server_config(id) {
        Ok(c) => c,
        Err(err) => {
            log_warn(format!(
                "TCP /register listener disabled (TLS config): {err}"
            ));
            return None;
        }
    };
    let listener = match TcpListener::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, DEFAULT_PORT)))
    {
        Ok(l) => l,
        Err(err) => {
            log_warn(format!(
                "TCP /register listener port {DEFAULT_PORT} unavailable (using UDP multicast): {err}"
            ));
            return None;
        }
    };
    let _ = listener.set_nonblocking(true);
    log_info(format!(
        "TCP HTTPS /register listener active on 0.0.0.0:{DEFAULT_PORT}"
    ));
    Some(thread::spawn(move || {
        while !discovery.stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, addr)) => {
                    if let IpAddr::V4(ip) = addr.ip()
                        && localsend_proto::is_private_lan_ipv4(ip)
                    {
                        handle_register_conn(
                            stream,
                            ip,
                            tls_cfg.clone(),
                            &own_pkt_json,
                            &own_fingerprint,
                            &discovery,
                        );
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(_) => break,
            }
        }
        log_info("TCP HTTPS /register listener stopped");
    }))
}

fn run_discovery(
    discovery: Arc<Discovery>,
    identity: Arc<OnceLock<Option<ClientIdentity>>>,
    fallback_fp: String,
    alias: String,
    favorite: Option<SavedPeer>,
) {
    let (client_id, own_fingerprint) = resolve_identity(&identity, &fallback_fp);
    let passive = discovery.passive;
    log_info(format!(
        "Discovery started (passive={passive}, alias={alias}, fp={})",
        &own_fingerprint[..8.min(own_fingerprint.len())]
    ));

    // A saved address can take several seconds to time out. Start LAN
    // discovery independently so another device can answer immediately.
    thread::scope(|scope| {
        if let Some(fav) = &favorite {
            scope.spawn(|| {
                if let Some(peer) = probe_favorite(fav, client_id, &discovery.stop) {
                    discovery.publish(peer);
                }
            });
        }
        discover_lan(&discovery, client_id, own_fingerprint, alias);
    });
    discovery.finish();
    log_info("Discovery stopped");
}

fn discover_lan(
    discovery: &Arc<Discovery>,
    client_id: Option<&ClientIdentity>,
    own_fingerprint: String,
    alias: String,
) {
    let lan_ips = pick_all_lan_ipv4();
    if lan_ips.is_empty() {
        if let Some(session) = &discovery.receiver {
            session.fail("Connect to Wi-Fi");
        }
        log_warn("Discovery found no active private LAN IPv4 adapters");
        return;
    }
    if discovery.stop.load(Ordering::Acquire) {
        return;
    }
    log_info(format!("Discovery LAN adapters: {lan_ips:?}"));

    let (port, rx) = if let Some(session) = &discovery.receiver {
        match receive::listener(session, discovery, &lan_ips, client_id, &alias) {
            Ok((port, t)) => (port, Some(t)),
            Err(msg) => {
                session.fail(msg);
                return;
            }
        }
    } else {
        (DEFAULT_PORT, None)
    };
    let announce = DiscoveryPacket {
        alias,
        version: localsend_proto::PROTOCOL_VERSION.into(),
        device_model: Some("Windows".into()),
        device_type: Some("desktop".into()),
        fingerprint: own_fingerprint.clone(),
        port,
        protocol: "https".into(),
        download: false,
        announce: Some(true),
    };
    let announce_bytes = serde_json::to_vec(&announce).unwrap_or_default();

    let reg_thread = rx.or_else(|| {
        spawn_register_listener(
            client_id,
            announce_bytes.clone(),
            own_fingerprint.clone(),
            discovery.clone(),
        )
    });

    listen_for_peers(discovery, &lan_ips, &announce_bytes, &own_fingerprint);
    if let Some(session) = &discovery.receiver {
        session.fail("Discovery stopped");
    }
    discovery.finish();
    if let Some(t) = reg_thread {
        let _ = t.join();
    }
}

fn listen_for_peers(
    discovery: &Discovery,
    lan_ips: &[Ipv4Addr],
    announce_bytes: &[u8],
    own_fingerprint: &str,
) {
    let passive = discovery.passive;
    if !WsaGuard::start() {
        log_error("WSAStartup failed during discovery");
        return;
    }
    let _wsa = WsaGuard;

    let raw_sock = unsafe { socket(AF_INET.0 as i32, SOCK_DGRAM, IPPROTO_UDP.0) };
    let Ok(sock) = raw_sock else {
        log_error("Winsock UDP socket creation failed");
        return;
    };
    let _sock = SockGuard(sock);

    unsafe {
        let reuse: i32 = 1;
        let _ = setsockopt(sock, SOL_SOCKET, SO_REUSEADDR, Some(&reuse.to_ne_bytes()));
        let bind_addr = SOCKADDR_IN {
            sin_family: AF_INET,
            sin_port: DEFAULT_PORT.to_be(),
            sin_addr: IN_ADDR {
                S_un: IN_ADDR_0 { S_addr: 0 },
            },
            sin_zero: [0; 8],
        };
        if bind(
            sock,
            (&raw const bind_addr).cast(),
            size_of::<SOCKADDR_IN>() as i32,
        ) != 0
        {
            let err = WSAGetLastError().0;
            log_warn(format!(
                "UDP bind port {DEFAULT_PORT} failed (WSA {err}); falling back to ephemeral port"
            ));
            let any_addr = SOCKADDR_IN {
                sin_port: 0,
                ..bind_addr
            };
            if bind(
                sock,
                (&raw const any_addr).cast(),
                size_of::<SOCKADDR_IN>() as i32,
            ) != 0
            {
                let err2 = WSAGetLastError().0;
                log_error(format!("UDP ephemeral bind failed (WSA {err2})"));
                return;
            }
        }
        let ttl: u32 = 1;
        let _ = setsockopt(
            sock,
            IPPROTO_IP.0,
            IP_MULTICAST_TTL,
            Some(&ttl.to_ne_bytes()),
        );
        for &lan_ip in lan_ips {
            let iface = u32::from_ne_bytes(lan_ip.octets());
            let mreq = IP_MREQ {
                imr_multiaddr: IN_ADDR {
                    S_un: IN_ADDR_0 {
                        S_addr: u32::from_ne_bytes(MULTICAST_ADDR.octets()),
                    },
                },
                imr_interface: IN_ADDR {
                    S_un: IN_ADDR_0 { S_addr: iface },
                },
            };
            let mreq_bytes =
                std::slice::from_raw_parts((&raw const mreq).cast::<u8>(), size_of::<IP_MREQ>());
            if setsockopt(sock, IPPROTO_IP.0, IP_ADD_MEMBERSHIP, Some(mreq_bytes)) != 0 {
                log_warn(format!(
                    "Multicast join failed on {lan_ip} (WSA {})",
                    WSAGetLastError().0
                ));
            }
        }
    }

    let Ok(sock_ev) = (unsafe { WSACreateEvent() }) else {
        return;
    };
    let _sock_ev = WsaEventGuard(sock_ev);
    if unsafe { WSAEventSelect(sock, Some(sock_ev), FD_READ as i32) } != 0 {
        return;
    }

    let dest = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: DEFAULT_PORT.to_be(),
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes(MULTICAST_ADDR.octets()),
            },
        },
        sin_zero: [0; 8],
    };
    let send_announce = || unsafe {
        for &lan_ip in lan_ips {
            let iface = u32::from_ne_bytes(lan_ip.octets());
            let _ = setsockopt(
                sock,
                IPPROTO_IP.0,
                IP_MULTICAST_IF,
                Some(&iface.to_ne_bytes()),
            );
            let sent = sendto(
                sock,
                announce_bytes,
                0,
                (&raw const dest).cast(),
                size_of::<SOCKADDR_IN>() as i32,
            );
            if sent < 0 {
                log_warn(format!(
                    "Multicast announce failed on {lan_ip} (WSA {})",
                    WSAGetLastError().0
                ));
            }
        }
    };

    let started = Instant::now();
    let burst_offsets = [
        Duration::ZERO,
        Duration::from_millis(400),
        Duration::from_millis(1200),
        Duration::from_millis(3000),
        Duration::from_millis(6000),
    ];
    let mut next_burst = 0usize;
    let mut repeat = Duration::from_secs(10);
    let handles = [
        HANDLE(discovery.event.as_raw_handle()),
        HANDLE(sock_ev.0 as _),
    ];
    let mut recv_buf = [0u8; 4096];

    while !discovery.stop.load(Ordering::Acquire) {
        let elapsed = started.elapsed();
        while next_burst < burst_offsets.len() && elapsed >= burst_offsets[next_burst] {
            send_announce();
            next_burst += 1;
        }
        if let Some(session) = &discovery.receiver
            && elapsed >= repeat
        {
            if session.waiting() {
                send_announce();
            }
            repeat = elapsed + Duration::from_secs(4);
        }
        if !passive && elapsed >= DISCOVERY_TIMEOUT {
            break;
        }
        let wait_ms = if next_burst < burst_offsets.len() {
            burst_offsets[next_burst]
                .saturating_sub(elapsed)
                .as_millis()
                .max(1) as u32
        } else if discovery.receiver.is_some() {
            repeat.saturating_sub(elapsed).as_millis().max(1) as u32
        } else if passive {
            windows::Win32::System::Threading::INFINITE
        } else {
            DISCOVERY_TIMEOUT.saturating_sub(elapsed).as_millis().max(1) as u32
        };

        let waited = unsafe { WaitForMultipleObjects(&handles, false, wait_ms) };
        if waited == WAIT_OBJECT_0 {
            break;
        }
        if waited == WAIT_OBJECT_0_1() {
            unsafe {
                let mut events = WSANETWORKEVENTS::default();
                let _ = WSAEnumNetworkEvents(sock, sock_ev, &mut events);
                loop {
                    let mut from = SOCKADDR_IN::default();
                    let mut from_len = size_of::<SOCKADDR_IN>() as i32;
                    let n = recvfrom(
                        sock,
                        &mut recv_buf,
                        0,
                        Some((&raw mut from).cast()),
                        Some(&mut from_len),
                    );
                    if n <= 0 {
                        break;
                    }
                    let src_ip = Ipv4Addr::from(u32::from_be(from.sin_addr.S_un.S_addr));
                    if !localsend_proto::is_private_lan_ipv4(src_ip) {
                        continue;
                    }
                    let Ok(pkt) =
                        serde_json::from_slice::<DiscoveryPacket>(&recv_buf[..n as usize])
                    else {
                        continue;
                    };
                    discovery.register(src_ip, pkt, own_fingerprint);
                }
            }
        }
    }
}

#[allow(non_snake_case)]
fn WAIT_OBJECT_0_1() -> WAIT_EVENT {
    WAIT_EVENT(WAIT_OBJECT_0.0 + 1)
}

// ---------------------------------------------------------------------------
// Transfer runner (prepare-upload + streaming upload + cancel)
// ---------------------------------------------------------------------------

fn format_status_error(action: &str, status: u16, body: &[u8]) -> String {
    let base = match status {
        204 => "Phone skipped transfer (204)".into(),
        401 => "PIN required on phone (401)".into(),
        403 => "Declined on phone (403)".into(),
        409 => "Phone busy (409)".into(),
        429 => "Too many requests (429)".into(),
        _ => format!("{action} failed (HTTP {status})"),
    };
    if let Some(detail) = extract_error_detail(body)
        && !matches!(status, 204 | 401 | 403 | 409)
    {
        format!("{base}: {detail}")
    } else {
        base
    }
}

#[allow(clippy::too_many_arguments)]
fn run_upload_core(
    peer: &Peer,
    payloads: &[UploadPayload],
    alias: &str,
    client_id: Option<&ClientIdentity>,
    own_fingerprint: &str,
    active_stream: &ActiveStream,
    cancel: &AtomicBool,
    allow_loopback: bool,
    mut on_waiting: impl FnMut(),
    mut on_progress: impl FnMut(&str, usize, usize, u64, u64),
) -> Result<usize, String> {
    let total_files = payloads.len();
    let total_bytes: u64 = payloads.iter().map(UploadPayload::size).sum();

    let mut files_map = BTreeMap::new();
    for (i, p) in payloads.iter().enumerate() {
        let id = i.to_string();
        files_map.insert(
            id.clone(),
            FileMeta {
                id,
                file_name: p.name().to_string(),
                size: p.size(),
                file_type: p.mime().to_string(),
            },
        );
    }
    let req_body = PrepareUploadRequest {
        info: DeviceInfo::desktop(alias.to_string(), own_fingerprint.to_string()),
        files: files_map,
    };
    let json_bytes = serde_json::to_vec(&req_body).map_err(|e| format!("Prepare failed: {e}"))?;

    on_waiting();
    let resp = http_request_checked(
        peer,
        client_id,
        "POST",
        "/api/localsend/v2/prepare-upload",
        Some("application/json"),
        json_bytes.len() as u64,
        Duration::from_secs(45),
        active_stream,
        cancel,
        allow_loopback,
        |stream| write_all_checked(stream, &json_bytes, cancel, &mut |_| {}),
    )?;

    if resp.status != 200 {
        return Err(format_status_error(
            "Phone rejected",
            resp.status,
            &resp.body,
        ));
    }
    let prepared: PrepareUploadResponse = serde_json::from_slice(&resp.body)
        .map_err(|e| format!("Invalid phone response JSON: {e}"))?;

    let mut sent_bytes = 0u64;
    let mut uploaded_count = 0usize;
    let mut last_post = Instant::now() - PROGRESS_INTERVAL;
    let mut buf = vec![0u8; CHUNK_SIZE];

    for (i, payload) in payloads.iter().enumerate() {
        let id = i.to_string();
        let Some(token) = prepared.files.get(&id) else {
            log_warn(format!(
                "Phone omitted token for file id={id} ({}); skipping",
                payload.name()
            ));
            continue;
        };
        // Open file BEFORE sending HTTP headers so a missing file never emits a bogus Content-Length.
        let mut opened_file = match payload {
            UploadPayload::File { path, .. } => {
                Some(File::open(path).map_err(|e| format!("Cannot open {}: {e}", payload.name()))?)
            }
            _ => None,
        };
        let path = format!(
            "/api/localsend/v2/upload?sessionId={}&fileId={}&token={}",
            localsend_proto::url_encode(&prepared.session_id),
            localsend_proto::url_encode(&id),
            localsend_proto::url_encode(token),
        );
        let file_name = payload.name().to_string();
        let mut emit = |delta: u64, force: bool| {
            sent_bytes = sent_bytes.saturating_add(delta);
            if force || last_post.elapsed() >= PROGRESS_INTERVAL {
                last_post = Instant::now();
                on_progress(&file_name, i + 1, total_files, sent_bytes, total_bytes);
            }
        };
        emit(0, true);

        let up = http_request_checked(
            peer,
            client_id,
            "POST",
            &path,
            Some("application/octet-stream"),
            payload.size(),
            Duration::from_secs(30),
            active_stream,
            cancel,
            allow_loopback,
            |stream| match payload {
                UploadPayload::File { .. } => {
                    let file = opened_file
                        .as_mut()
                        .ok_or_else(|| CallErr::Msg("File handle missing".into()))?;
                    loop {
                        if cancel.load(Ordering::Acquire) {
                            return Err(CallErr::Cancelled);
                        }
                        let n = file
                            .read(&mut buf)
                            .map_err(|e| CallErr::Msg(format!("Read failed: {e}")))?;
                        if n == 0 {
                            break;
                        }
                        write_all_checked(stream, &buf[..n], cancel, &mut |d| emit(d, false))?;
                    }
                    Ok(())
                }
                UploadPayload::Text { bytes, .. } => {
                    write_all_checked(stream, bytes, cancel, &mut |d| emit(d, false))
                }
                UploadPayload::Image { header, dib, .. } => {
                    write_all_checked(stream, header, cancel, &mut |d| emit(d, false))?;
                    write_all_checked(stream, dib, cancel, &mut |d| emit(d, false))
                }
            },
        );
        match up {
            Ok(r) if matches!(r.status, 200 | 204) => {
                uploaded_count += 1;
            }
            Err(ref s) if s == "Cancelled" => {
                let cancel_path = format!(
                    "/api/localsend/v2/cancel?sessionId={}",
                    localsend_proto::url_encode(&prepared.session_id)
                );
                let always_off = AtomicBool::new(false);
                let _ = http_request_checked(
                    peer,
                    client_id,
                    "POST",
                    &cancel_path,
                    None,
                    0,
                    Duration::from_millis(1500),
                    active_stream,
                    &always_off,
                    allow_loopback,
                    |_| Ok(()),
                );
                return Err("Cancelled".into());
            }
            Ok(r) => {
                return Err(format_status_error("Upload", r.status, &r.body));
            }
            Err(msg) => return Err(msg),
        }
    }

    if uploaded_count == 0 {
        return Err("Phone accepted no files".into());
    }
    Ok(uploaded_count)
}

#[allow(clippy::too_many_arguments)]
fn run_upload(
    hwnd: usize,
    snapshot: Arc<Mutex<ShareSnapshot>>,
    cancel: Arc<AtomicBool>,
    active_stream: ActiveStream,
    identity: Arc<OnceLock<Option<ClientIdentity>>>,
    fallback_fp: String,
    alias: String,
    peer: Peer,
    items: Vec<Item>,
) {
    let set_state = |st: ShareState| {
        if let Ok(mut s) = snapshot.lock() {
            match &st {
                ShareState::Error(msg) => {
                    log_error(format!(
                        "Transfer error to {} ({}): {msg}",
                        peer.alias, peer.ip
                    ));
                    s.last_error = Some(msg.clone());
                }
                ShareState::WaitingAccept { .. } | ShareState::Done { .. } => s.last_error = None,
                _ => {}
            }
            s.state = st;
        }
        post_changed(hwnd);
    };

    let payloads = build_payloads(&items);
    if payloads.is_empty() {
        set_state(ShareState::Error("No sendable files".into()));
        return;
    }
    let total_bytes: u64 = payloads.iter().map(UploadPayload::size).sum();
    let (client_id, own_fingerprint) = resolve_identity(&identity, &fallback_fp);

    log_info(format!(
        "Transfer started: peer={} ({}:{} {}), items={}, total_bytes={}, peer_fp={}",
        peer.alias,
        peer.ip,
        peer.port,
        if peer.https { "https" } else { "http" },
        payloads.len(),
        total_bytes,
        peer.fingerprint
    ));

    let result = run_upload_core(
        &peer,
        &payloads,
        &alias,
        client_id,
        &own_fingerprint,
        &active_stream,
        &cancel,
        false,
        || {
            set_state(ShareState::WaitingAccept {
                alias: peer.alias.clone(),
            });
        },
        |file_name, index, total, sent_bytes, total_bytes| {
            if let Ok(mut s) = snapshot.lock() {
                s.state = ShareState::Sending {
                    alias: peer.alias.clone(),
                    file_name: file_name.to_string(),
                    index,
                    total,
                    sent_bytes,
                    total_bytes,
                };
            }
            post_changed(hwnd);
        },
    );

    match result {
        Ok(count) => {
            log_info(format!(
                "Transfer completed: {} item(s) sent to {} ({})",
                count, peer.alias, peer.ip
            ));
            if let Ok(mut s) = snapshot.lock() {
                s.last_error = None;
                s.discovered_favorite = Some(peer.to_saved());
                s.state = ShareState::Done {
                    alias: peer.alias,
                    count,
                };
            }
            post_changed(hwnd);
        }
        Err(ref s) if s == "Cancelled" => {
            log_info(format!("Transfer cancelled for {}", peer.alias));
            set_state(ShareState::Idle);
        }
        Err(msg) => {
            set_state(ShareState::Error(msg));
        }
    }
}

pub struct LocalSendWorker {
    hwnd: usize,
    snapshot: Arc<Mutex<ShareSnapshot>>,
    identity: Arc<OnceLock<Option<ClientIdentity>>>,
    fallback_fp: String,
    discovery: Option<Arc<Discovery>>,
    disc_thread: Option<JoinHandle<()>>,
    cancel_send: Arc<AtomicBool>,
    active_stream: ActiveStream,
    send_thread: Option<JoinHandle<()>>,
}

impl LocalSendWorker {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd: hwnd.0 as usize,
            snapshot: Arc::new(Mutex::new(ShareSnapshot::default())),
            identity: Arc::new(OnceLock::new()),
            fallback_fp: random_hex_32(),
            discovery: None,
            disc_thread: None,
            cancel_send: Arc::new(AtomicBool::new(false)),
            active_stream: ActiveStream::default(),
            send_thread: None,
        }
    }

    pub fn read(&self) -> ShareSnapshot {
        self.snapshot.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn take_favorite(&self) -> Option<SavedPeer> {
        self.snapshot
            .lock()
            .ok()
            .and_then(|mut s| s.discovered_favorite.take())
    }

    pub fn clear_terminal_state(&self) {
        if let Ok(mut s) = self.snapshot.lock()
            && matches!(s.state, ShareState::Done { .. } | ShareState::Error(_))
        {
            s.state = ShareState::Idle;
        }
    }

    pub fn is_discovering(&self) -> bool {
        self.discovery
            .as_ref()
            .is_some_and(|d| !d.stop.load(Ordering::Acquire))
            && self.disc_thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn start_discovery(&mut self, alias: String, favorite: Option<SavedPeer>, passive: bool) {
        if self.receiving() {
            return;
        }
        self.begin_discovery(alias, favorite, passive, None);
    }

    pub fn receiving(&self) -> bool {
        self.discovery
            .as_ref()
            .and_then(|d| d.receiver.as_ref())
            .is_some_and(|s| s.active())
    }

    fn begin_discovery(
        &mut self,
        alias: String,
        favorite: Option<SavedPeer>,
        passive: bool,
        receiver: Option<Arc<receive::Session>>,
    ) {
        // Drag-over, drop and expand are requests for the same search.
        if receiver.is_none()
            && self.is_discovering()
            && self
                .discovery
                .as_ref()
                .is_some_and(|d| d.passive == passive && d.receiver.is_none())
        {
            return;
        }
        self.stop_discovery();
        let Ok(ev) = (unsafe { CreateEventW(None, true, false, PCWSTR::null()) }) else {
            if let Some(session) = receiver {
                session.fail("Can't start receiver");
            }
            return;
        };
        let discovery = Arc::new(Discovery {
            hwnd: self.hwnd,
            snapshot: self.snapshot.clone(),
            stop: AtomicBool::new(false),
            // CreateEventW transfers ownership of a fresh handle.
            event: unsafe { OwnedHandle::from_raw_handle(ev.0) },
            passive,
            receiver,
        });
        if let Ok(mut s) = self.snapshot.lock() {
            // Peers from an earlier search may have changed networks. The
            // view offers a pinned favorite separately while we await replies.
            s.peers.clear();
            if !passive && matches!(s.state, ShareState::Idle) {
                s.state = ShareState::Discovering;
            }
        }
        self.discovery = Some(discovery.clone());
        let identity = self.identity.clone();
        let fallback_fp = self.fallback_fp.clone();
        let previous = self.disc_thread.take();
        self.disc_thread = Some(thread::spawn(move || {
            // Receive can advertise a fallback port while an old search shuts down.
            if let Some(t) = previous
                && discovery.receiver.is_none()
            {
                let _ = t.join();
            }
            if !discovery.stop.load(Ordering::Acquire) {
                run_discovery(discovery, identity, fallback_fp, alias, favorite);
            }
        }));
    }

    pub fn stop_discovery(&mut self) {
        if let Some(discovery) = self.discovery.take() {
            if let Some(session) = &discovery.receiver {
                session.fail("Receiving stopped");
            }
            discovery.finish();
        }
    }

    pub fn send_items(&mut self, peer: Peer, items: Vec<Item>, alias: String) {
        self.cancel_send();
        self.cancel_send = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel_send.clone();
        let active_stream = self.active_stream.clone();
        let snap = self.snapshot.clone();
        let hwnd = self.hwnd;
        let identity = self.identity.clone();
        let fallback_fp = self.fallback_fp.clone();
        self.send_thread = Some(thread::spawn(move || {
            run_upload(
                hwnd,
                snap,
                cancel,
                active_stream,
                identity,
                fallback_fp,
                alias,
                peer,
                items,
            );
        }));
    }

    pub fn cancel_send(&mut self) {
        self.cancel_send.store(true, Ordering::Release);
        self.active_stream.abort();
        if let Some(t) = self.send_thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for LocalSendWorker {
    fn drop(&mut self) {
        self.cancel_send();
        self.stop_discovery();
    }
}

// ---------------------------------------------------------------------------
// Comprehensive unit + local HTTPS/HTTP integration tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::RootCertStore;
    use rustls::server::WebPkiClientVerifier;

    #[test]
    fn drop_reuses_hover_search_without_waiting_for_network_cleanup() {
        // Hold the old worker until the UI has handled hover, drop and
        // refresh. No actual network traffic is needed for this test.
        let mut worker = LocalSendWorker::new(HWND::default());
        let (release, blocked) = std::sync::mpsc::channel();
        worker.disc_thread = Some(thread::spawn(move || {
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
        }));
        let alias = "Test PC".to_string();
        worker.start_discovery(alias.clone(), None, false);
        let hover = worker.discovery.clone().unwrap();
        let started = Instant::now();
        worker.start_discovery(alias.clone(), None, false);
        assert_eq!(worker.read().state, ShareState::Discovering);
        assert!(Arc::ptr_eq(&hover, worker.discovery.as_ref().unwrap()));
        println!("Drop with a blocked worker took {:?}", started.elapsed());

        worker.stop_discovery();
        assert_eq!(worker.read().state, ShareState::Idle);
        worker.start_discovery(alias, None, false);
        hover.publish(Peer {
            alias: "Late phone".into(),
            ip: Ipv4Addr::new(192, 168, 1, 20),
            port: DEFAULT_PORT,
            https: true,
            fingerprint: "A".repeat(64),
            model: "Test".into(),
            last_seen_ms: 1,
        });
        hover.finish();
        assert!(worker.read().peers.is_empty());
        assert_eq!(worker.read().state, ShareState::Discovering);
        worker.stop_discovery();
        release.send(()).expect("UI waited for a blocked search");
        worker.disc_thread.take().unwrap().join().unwrap();
    }

    #[test]
    fn saved_target_requires_enabled_favorite_and_valid_pinned_https() {
        let mut options = crate::prefs::Options {
            favorite_peer: Some(SavedPeer {
                alias: "Test phone".into(),
                ip: "192.168.1.20".into(),
                port: DEFAULT_PORT,
                https: true,
                fingerprint: "A".repeat(64),
            }),
            ..Default::default()
        };
        assert_eq!(
            Peer::saved_target(&options).unwrap().fingerprint,
            "A".repeat(64)
        );
        options.wifi_favorite_enabled = false;
        assert!(Peer::saved_target(&options).is_none());
        options.wifi_favorite_enabled = true;
        options.favorite_peer.as_mut().unwrap().https = false;
        assert!(Peer::saved_target(&options).is_none());
        let saved = options.favorite_peer.as_mut().unwrap();
        saved.https = true;
        saved.fingerprint.clear();
        assert!(Peer::saved_target(&options).is_none());
    }

    fn make_server_config(
        id: &ClientIdentity,
        versions: &[&'static rustls::SupportedProtocolVersion],
        require_client_cert: Option<&ClientIdentity>,
    ) -> Arc<ServerConfig> {
        let provider = crypto_provider();
        let builder = ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(versions)
            .unwrap();
        let cfg = if let Some(client_id) = require_client_cert {
            let mut roots = RootCertStore::empty();
            roots.add(client_id.cert_der.clone()).unwrap();
            let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
                .build()
                .unwrap();
            builder
                .with_client_cert_verifier(verifier)
                .with_single_cert(id.cert_chain(), id.private_key())
                .unwrap()
        } else {
            builder
                .with_no_client_auth()
                .with_single_cert(id.cert_chain(), id.private_key())
                .unwrap()
        };
        Arc::new(cfg)
    }

    #[derive(Clone)]
    enum MockBehavior {
        AcceptAndReceive { chunked_prepare: bool },
        StatusOnPrepare(u16, &'static str),
        RedirectOnPrepare,
        EmptyFilesOnPrepare,
        TruncateBody,
    }

    fn read_req_headers_and_body<S: Read + ?Sized>(
        stream: &mut S,
    ) -> Option<(String, String, Vec<u8>)> {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();
        let mut content_length = 0usize;
        loop {
            let mut h = String::new();
            let n = reader.read_line(&mut h).ok()?;
            if n == 0 || h == "\r\n" || h == "\n" {
                break;
            }
            if let Some((k, v)) = h.split_once(':')
                && k.trim().eq_ignore_ascii_case("content-length")
            {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body).ok()?;
        }
        Some((method, path, body))
    }

    type ReceivedFiles = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    fn spawn_mock_peer(
        tls_cfg: Option<Arc<ServerConfig>>,
        behavior: MockBehavior,
        expected_conns: usize,
    ) -> (u16, ReceivedFiles, JoinHandle<()>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let recv_clone = received.clone();

        let handle = thread::spawn(move || {
            for _ in 0..expected_conns {
                let Ok((tcp, _)) = listener.accept() else {
                    break;
                };
                let _ = tcp.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = tcp.set_write_timeout(Some(Duration::from_secs(5)));
                let serve = |io: &mut dyn ReadWrite| {
                    let Some((_method, path, body)) = read_req_headers_and_body(io) else {
                        return;
                    };
                    if path == "/api/localsend/v2/prepare-upload" {
                        match behavior {
                            MockBehavior::AcceptAndReceive { chunked_prepare } => {
                                let json = br#"{"sessionId":"sess-1","files":{"0":"tok+1/a=b"}}"#;
                                if chunked_prepare {
                                    let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                                    let _ = io.write_all(head.as_bytes());
                                    let _ = write!(io, "{:x}\r\n", json.len());
                                    let _ = io.write_all(json);
                                    let _ = io.write_all(b"\r\n0\r\n\r\n");
                                    let _ = io.flush();
                                } else {
                                    let _ = write_simple_http(io, 200, "OK", json);
                                }
                            }
                            MockBehavior::StatusOnPrepare(code, body_txt) => {
                                let _ = write_simple_http(io, code, "ERR", body_txt.as_bytes());
                            }
                            MockBehavior::RedirectOnPrepare => {
                                let _ = io.write_all(
                                    b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                );
                                let _ = io.flush();
                            }
                            MockBehavior::EmptyFilesOnPrepare => {
                                let _ = write_simple_http(
                                    io,
                                    200,
                                    "OK",
                                    br#"{"sessionId":"sess-empty","files":{}}"#,
                                );
                            }
                            MockBehavior::TruncateBody => {
                                let _ = io.write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{\"partial\":1",
                                );
                                let _ = io.flush();
                            }
                        }
                    } else if path.starts_with("/api/localsend/v2/upload?") {
                        assert!(path.contains("sessionId=sess-1"));
                        assert!(path.contains("fileId=0"));
                        assert!(path.contains("token=tok%2B1%2Fa%3Db"));
                        recv_clone.lock().unwrap().push((path, body));
                        let _ = write_simple_http(io, 200, "OK", b"{}");
                    } else if path == "/api/localsend/v2/info" {
                        let _ = write_simple_http(
                            io,
                            200,
                            "OK",
                            br#"{"alias":"TestPhone","version":"2.0","fingerprint":"ABCD","port":53317,"protocol":"http"}"#,
                        );
                    }
                };

                if let Some(cfg) = &tls_cfg {
                    if let Ok(conn) = ServerConnection::new(cfg.clone()) {
                        let mut tls = StreamOwned::new(conn, tcp);
                        serve(&mut tls);
                    }
                } else {
                    let mut plain = tcp;
                    serve(&mut plain);
                }
            }
        });
        (port, received, handle)
    }

    trait ReadWrite: Read + Write {}
    impl<T: Read + Write> ReadWrite for T {}

    pub(super) fn test_payload(size: usize) -> (Vec<u8>, Vec<UploadPayload>) {
        let mut data = vec![0u8; size];
        for (i, b) in data.iter_mut().enumerate() {
            *b = (i.wrapping_mul(37).wrapping_add(13)) as u8;
        }
        let payloads = vec![UploadPayload::Text {
            bytes: data.clone(),
            name: "blob.bin".into(),
        }];
        (data, payloads)
    }

    #[test]
    fn client_identity_generates_valid_ecdsa_p256_cert() {
        let id = ClientIdentity::generate().expect("ECDSA P-256 cert gen failed");
        assert!(localsend_proto::is_valid_sha256_hex(&id.fingerprint));
        let digest = sha256_bytes(id.cert_der.as_ref());
        assert_eq!(id.fingerprint, localsend_proto::hex_upper(&digest));
        // Ensure rustls accepts the cert + key for both client and server configs.
        let _ = build_tls_server_config(&id).expect("server config must accept generated identity");
        let _ = build_tls_client_config(
            &id.fingerprint,
            Some(&id),
            Arc::new(Mutex::new(None)),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("client config must accept generated identity");
    }

    #[test]
    fn https_roundtrip_tls12_and_tls13_with_chunked_and_mtls() {
        let server_id = ClientIdentity::generate().unwrap();
        let client_id = ClientIdentity::generate().unwrap();
        let (expected_data, payloads) = test_payload(256 * 1024 + 777);
        let expected_hash = sha256_bytes(&expected_data);

        for (label, versions, mtls, chunked) in [
            (
                "tls13_no_mtls",
                &[&rustls::version::TLS13][..],
                false,
                false,
            ),
            ("tls12_no_mtls", &[&rustls::version::TLS12][..], false, true),
            (
                "tls13_required_mtls",
                &[&rustls::version::TLS13][..],
                true,
                true,
            ),
            (
                "tls12_required_mtls",
                &[&rustls::version::TLS12][..],
                true,
                false,
            ),
        ] {
            let tls_cfg = make_server_config(&server_id, versions, mtls.then_some(&client_id));
            let (port, received, server) = spawn_mock_peer(
                Some(tls_cfg),
                MockBehavior::AcceptAndReceive {
                    chunked_prepare: chunked,
                },
                2,
            );
            let peer = Peer {
                alias: "MockPhone".into(),
                ip: Ipv4Addr::LOCALHOST,
                port,
                https: true,
                fingerprint: server_id.fingerprint.clone(),
                model: "Pixel".into(),
                last_seen_ms: 0,
            };
            let cancel = AtomicBool::new(false);
            let active = ActiveStream::default();
            let count = run_upload_core(
                &peer,
                &payloads,
                "WinIsland Test",
                Some(&client_id),
                &client_id.fingerprint,
                &active,
                &cancel,
                true,
                || {},
                |_, _, _, _, _| {},
            )
            .unwrap_or_else(|e| panic!("{label} failed: {e}"));
            server.join().unwrap();
            assert_eq!(count, 1, "{label}");
            let got = received.lock().unwrap();
            assert_eq!(got.len(), 1, "{label}");
            assert_eq!(
                sha256_bytes(&got[0].1),
                expected_hash,
                "{label} integrity mismatch"
            );
        }
    }

    #[test]
    fn rejects_fingerprint_mismatch_before_sending_http_bytes() {
        let server_id = ClientIdentity::generate().unwrap();
        let client_id = ClientIdentity::generate().unwrap();
        let tls_cfg = make_server_config(&server_id, &[&rustls::version::TLS13], None);
        let (port, received, server) = spawn_mock_peer(
            Some(tls_cfg),
            MockBehavior::AcceptAndReceive {
                chunked_prepare: false,
            },
            1,
        );
        let wrong_fp = "0".repeat(64);
        let peer = Peer {
            alias: "SpoofPhone".into(),
            ip: Ipv4Addr::LOCALHOST,
            port,
            https: true,
            fingerprint: wrong_fp,
            model: "Unknown".into(),
            last_seen_ms: 0,
        };
        let (_data, payloads) = test_payload(1024);
        let err = run_upload_core(
            &peer,
            &payloads,
            "WinIsland",
            Some(&client_id),
            &client_id.fingerprint,
            &ActiveStream::default(),
            &AtomicBool::new(false),
            true,
            || {},
            |_, _, _, _, _| {},
        )
        .unwrap_err();
        server.join().unwrap();
        assert!(
            err.to_ascii_lowercase().contains("fingerprint mismatch"),
            "got: {err}"
        );
        assert!(received.lock().unwrap().is_empty());
    }

    #[test]
    fn plain_http_peer_fallback_works() {
        let (expected_data, payloads) = test_payload(32 * 1024);
        let (port, received, server) = spawn_mock_peer(
            None,
            MockBehavior::AcceptAndReceive {
                chunked_prepare: false,
            },
            2,
        );
        let peer = Peer {
            alias: "HttpPhone".into(),
            ip: Ipv4Addr::LOCALHOST,
            port,
            https: false,
            fingerprint: "RANDOM-NON-HEX-OK-FOR-HTTP".into(),
            model: "Legacy".into(),
            last_seen_ms: 0,
        };
        let count = run_upload_core(
            &peer,
            &payloads,
            "WinIsland",
            None,
            "WINISLAND",
            &ActiveStream::default(),
            &AtomicBool::new(false),
            true,
            || {},
            |_, _, _, _, _| {},
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(count, 1);
        assert_eq!(received.lock().unwrap()[0].1, expected_data);
    }

    #[test]
    fn handles_decline_pin_busy_nocontent_empty_redirect_and_truncation() {
        let client_id = ClientIdentity::generate().unwrap();
        let (_data, payloads) = test_payload(128);
        let cases = [
            (MockBehavior::StatusOnPrepare(403, "{}"), "Declined"),
            (MockBehavior::StatusOnPrepare(401, "{}"), "PIN"),
            (MockBehavior::StatusOnPrepare(409, "{}"), "busy"),
            (MockBehavior::StatusOnPrepare(204, ""), "204"),
            (
                MockBehavior::StatusOnPrepare(500, r#"{"message":"disk full"}"#),
                "disk full",
            ),
            (MockBehavior::EmptyFilesOnPrepare, "no files"),
            (MockBehavior::RedirectOnPrepare, "redirect"),
            (MockBehavior::TruncateBody, "Truncated"),
        ];
        for (behavior, needle) in cases {
            let (port, _recv, server) = spawn_mock_peer(None, behavior, 1);
            let peer = Peer {
                alias: "Mock".into(),
                ip: Ipv4Addr::LOCALHOST,
                port,
                https: false,
                fingerprint: "HTTP".into(),
                model: "Test".into(),
                last_seen_ms: 0,
            };
            let err = run_upload_core(
                &peer,
                &payloads,
                "WinIsland",
                Some(&client_id),
                &client_id.fingerprint,
                &ActiveStream::default(),
                &AtomicBool::new(false),
                true,
                || {},
                |_, _, _, _, _| {},
            )
            .unwrap_err();
            server.join().unwrap();
            assert!(
                err.to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase()),
                "expected '{needle}' in '{err}'"
            );
        }
    }

    #[test]
    fn logger_redacts_tokens_and_rotates() {
        assert_eq!(
            redact_query_tokens("/api/localsend/v2/upload?sessionId=s1&fileId=0&token=secret123"),
            "/api/localsend/v2/upload?sessionId=s1&fileId=0&token=<redacted>"
        );
        let dir = std::env::temp_dir().join(format!("winisland-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log_path = dir.join("localsend.log");
        let backup_path = dir.join("localsend.log.1");
        let big = "X".repeat(600 * 1024);
        write_log_line(&log_path, "INFO", &big);
        write_log_line(&log_path, "INFO", "after rotation");
        assert!(backup_path.exists());
        let latest = fs::read_to_string(&log_path).unwrap();
        assert!(latest.contains("[INFO] after rotation"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_streaming_upload_integrity_and_missing_file_guard() {
        let dir = std::env::temp_dir().join(format!("winisland-file-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("sample.bin");
        let mut content = vec![0u8; 300 * 1024 + 19];
        for (i, b) in content.iter_mut().enumerate() {
            *b = (i.wrapping_mul(131).wrapping_add(7)) as u8;
        }
        fs::write(&file_path, &content).unwrap();
        let expected_hash = sha256_bytes(&content);

        let server_id = ClientIdentity::generate().unwrap();
        let client_id = ClientIdentity::generate().unwrap();
        let tls_cfg = make_server_config(&server_id, &[&rustls::version::TLS13], None);
        let (port, received, server) = spawn_mock_peer(
            Some(tls_cfg),
            MockBehavior::AcceptAndReceive {
                chunked_prepare: false,
            },
            2,
        );
        let peer = Peer {
            alias: "StreamPhone".into(),
            ip: Ipv4Addr::LOCALHOST,
            port,
            https: true,
            fingerprint: server_id.fingerprint.clone(),
            model: "Pixel".into(),
            last_seen_ms: 0,
        };
        let payloads = vec![UploadPayload::File {
            path: file_path.clone(),
            name: "sample.bin".into(),
            size: content.len() as u64,
            mime: "application/octet-stream",
        }];
        let count = run_upload_core(
            &peer,
            &payloads,
            "WinIsland",
            Some(&client_id),
            &client_id.fingerprint,
            &ActiveStream::default(),
            &AtomicBool::new(false),
            true,
            || {},
            |_, _, _, _, _| {},
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(count, 1);
        assert_eq!(sha256_bytes(&received.lock().unwrap()[0].1), expected_hash);

        // Missing file fails cleanly on prepare -> upload before sending HTTP upload headers.
        let (port2, received2, server2) = spawn_mock_peer(
            None,
            MockBehavior::AcceptAndReceive {
                chunked_prepare: false,
            },
            1,
        );
        let peer2 = Peer {
            https: false,
            port: port2,
            ..peer
        };
        let missing = vec![UploadPayload::File {
            path: dir.join("deleted.bin"),
            name: "deleted.bin".into(),
            size: 100,
            mime: "application/octet-stream",
        }];
        let err = run_upload_core(
            &peer2,
            &missing,
            "WinIsland",
            None,
            "WINISLAND",
            &ActiveStream::default(),
            &AtomicBool::new(false),
            true,
            || {},
            |_, _, _, _, _| {},
        )
        .unwrap_err();
        server2.join().unwrap();
        assert!(err.contains("Cannot open deleted.bin"), "got: {err}");
        assert!(received2.lock().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelled_upload_stops_cleanly() {
        let cancel = AtomicBool::new(true);
        let (_data, payloads) = test_payload(64);
        let peer = Peer {
            alias: "Phone".into(),
            ip: Ipv4Addr::LOCALHOST,
            port: 53317,
            https: false,
            fingerprint: "HTTP".into(),
            model: "Test".into(),
            last_seen_ms: 0,
        };
        let err = run_upload_core(
            &peer,
            &payloads,
            "WinIsland",
            None,
            "FP",
            &ActiveStream::default(),
            &cancel,
            true,
            || {},
            |_, _, _, _, _| {},
        )
        .unwrap_err();
        assert_eq!(err, "Cancelled");
    }
}
