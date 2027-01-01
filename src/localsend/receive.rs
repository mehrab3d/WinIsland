//! One explicitly requested LocalSend v2 upload session. The listening socket,
//! approval, per-file grants and temporary files belong to this session only.
use super::*;
use graviola::hashing::HashContext;
use std::{io, sync::Condvar};
use windows::{
    Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, MoveFileW},
    core::HSTRING,
};
mod http;
pub mod paired;
#[cfg(test)]
mod tests;
use http::{param, read_body};

pub(super) fn listener(
    session: &Arc<Session>,
    discovery: &Arc<Discovery>,
    lan: &[Ipv4Addr],
    id: Option<&ClientIdentity>,
    alias: &str,
) -> Result<(u16, JoinHandle<()>), &'static str> {
    if !session.active() {
        return Err("Receiving stopped");
    }
    let id = id.ok_or("TLS unavailable")?;
    let tls = build_tls_server_config(id).map_err(|_| "TLS unavailable")?;
    let listener = [DEFAULT_PORT, DEFAULT_PORT + 1, 0]
        .into_iter()
        .find_map(|port| TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).ok())
        .ok_or("Can't listen on Wi-Fi")?;
    listener
        .set_nonblocking(true)
        .map_err(|_| "Can't listen on Wi-Fi")?;
    let port = listener
        .local_addr()
        .map_err(|_| "Can't listen on Wi-Fi")?
        .port();
    let mut info = DeviceInfo::desktop(alias, &id.fingerprint);
    info.port = port;
    let server = Arc::new(http::Server {
        session: session.clone(),
        tls,
        info: serde_json::to_vec(&info).map_err(|_| "Invalid PC name")?,
        discovery: Some(Arc::downgrade(discovery)),
    });
    let lan = lan.to_vec();
    let d = discovery.clone();
    let handle = thread::Builder::new()
        .spawn(move || server.listen(listener, lan, d))
        .map_err(|_| "Can't start receiver")?;
    session.ready(alias.to_string());
    Ok((port, handle))
}
pub const CHANGED: u32 = WM_APP + 52;
const WAIT: Duration = Duration::from_secs(120);
const APPROVAL: Duration = Duration::from_secs(45);
const IDLE: Duration = Duration::from_secs(60);
const MAX_METADATA: usize = 512 * 1024;
const MAX_FILES: usize = 512;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Starting,
    Ready(String),
    Offer {
        sender: String,
        ip: Ipv4Addr,
        first: String,
        count: usize,
        total: u64,
    },
    Saving {
        count: usize,
        finished: usize,
        bytes: u64,
        total: u64,
    },
    Done {
        count: usize,
        paths: Arc<[PathBuf]>,
    },
    Link(WebLink),
    Error(&'static str),
    Stopped,
}
#[derive(Clone, Debug, PartialEq)]
pub struct WebLink(String);
impl WebLink {
    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?.trim();
        let (scheme, tail) = text.split_once("://")?;
        if !matches!(scheme.to_ascii_lowercase().as_str(), "https" | "http")
            || text
                .chars()
                .any(|c| unsafe_char(c) || c.is_whitespace() || r#"\"<>"#.contains(c))
        {
            return None;
        }
        let authority = tail.split(['/', '?', '#']).next()?;
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let uri = windows::Foundation::Uri::CreateUri(&HSTRING::from(text)).ok()?;
        if uri.Host().ok()?.is_empty() || uri.Port().ok()? > 65535 {
            return None;
        }
        Some(Self(text.to_owned()))
    }
    pub fn url(&self) -> &str {
        &self.0
    }
    pub fn site(&self) -> &str {
        self.0
            .split_once("://")
            .unwrap()
            .1
            .split(['/', '?', '#'])
            .next()
            .unwrap()
    }
}
impl Status {
    pub fn active(&self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Ready(_) | Self::Offer { .. } | Self::Saving { .. }
        )
    }
}

#[derive(serde::Deserialize)]
struct Sender {
    alias: String,
}
#[derive(serde::Deserialize)]
struct Incoming {
    info: Sender,
    files: BTreeMap<String, IncomingFile>,
}
#[derive(serde::Deserialize)]
struct IncomingFile {
    #[serde(flatten)]
    meta: FileMeta,
    sha256: Option<String>,
}
struct Grant {
    file: IncomingFile,
    token: String,
}
struct Batch {
    ip: Ipv4Addr,
    id: String,
    pending: BTreeMap<String, Grant>,
    saved: Vec<PathBuf>,
}
struct State {
    status: Status,
    deadline: Instant,
    last_post: Instant,
    batch: Option<Batch>,
}
pub(super) struct Session {
    paired: bool,
    folder: PathBuf,
    hwnd: usize,
    state: Mutex<State>,
    decision: Condvar,
}
pub struct Receiver(Arc<Session>);
impl Receiver {
    pub fn read(&self) -> Status {
        self.0.lock().status.clone()
    }
    pub fn decide(&self, accept: bool) {
        let mut state = self.0.lock();
        if let Status::Offer { count, total, .. } = state.status {
            state.status = if accept && Instant::now() < state.deadline {
                Status::Saving {
                    count,
                    finished: 0,
                    bytes: 0,
                    total,
                }
            } else {
                Status::Stopped
            };
            state.deadline = Instant::now() + IDLE;
            self.0.changed();
        }
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.0.end(Status::Stopped);
    }
}

impl LocalSendWorker {
    pub fn receive(&mut self, alias: String, folder: PathBuf) -> Receiver {
        let session = Arc::new(Session::new(self.hwnd, folder));
        self.begin_discovery(alias, None, true, Some(session.clone()));
        Receiver(session)
    }
}

impl Session {
    fn new(hwnd: usize, folder: PathBuf) -> Self {
        Self {
            paired: false,
            hwnd,
            folder,
            decision: Condvar::new(),
            state: Mutex::new(State {
                status: Status::Starting,
                batch: None,
                deadline: Instant::now() + WAIT,
                last_post: Instant::now(),
            }),
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn changed(&self) {
        self.decision.notify_all();
        if self.hwnd != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.hwnd as _)), CHANGED, WPARAM(0), LPARAM(0));
            }
        }
    }
    pub(super) fn active(&self) -> bool {
        self.lock().status.active()
    }
    fn end(&self, status: Status) {
        let mut s = self.lock();
        if s.status.active() {
            s.status = status;
            s.batch = None;
            self.changed();
        }
    }
    pub(super) fn fail(&self, msg: &'static str) {
        self.end(Status::Error(msg))
    }
    fn ready(&self, alias: String) {
        let mut s = self.lock();
        if s.status == Status::Starting {
            s.status = Status::Ready(alias);
            s.deadline = Instant::now() + WAIT;
            self.changed();
        }
    }
    pub(super) fn waiting(&self) -> bool {
        matches!(self.lock().status, Status::Ready(_))
    }
    fn poll(&self) -> bool {
        let mut s = self.lock();
        if self.paired && matches!(s.status, Status::Ready(_)) {
            return true;
        }
        if s.status.active() && Instant::now() >= s.deadline {
            s.status = Status::Error("Timed out");
            s.batch = None;
            self.changed();
        }
        s.status.active()
    }
    fn prepare(&self, ip: Ipv4Addr, body: &[u8]) -> Reply {
        let incoming: Incoming = serde_json::from_slice(body).map_err(|_| 400u16)?;
        let count = incoming.files.len();
        if !(1..=MAX_FILES).contains(&count) {
            return Err(400);
        }
        if !self.waiting() {
            return Err(409);
        }
        let first = incoming
            .files
            .values()
            .next()
            .ok_or(400u16)?
            .meta
            .file_name
            .clone();
        let mut batch = Batch {
            ip,
            id: secret()?,
            pending: BTreeMap::new(),
            saved: Vec::with_capacity(count),
        };
        let mut response = PrepareUploadResponse {
            session_id: batch.id.clone(),
            files: BTreeMap::new(),
        };
        let mut total = 0u64;
        for (id, file) in incoming.files {
            if id.is_empty()
                || id.len() > 256
                || file.meta.id != id
                || !safe_name(&file.meta.file_name)
                || file
                    .sha256
                    .as_ref()
                    .is_some_and(|v| !localsend_proto::is_valid_sha256_hex(v))
            {
                return Err(400);
            }
            total = total.checked_add(file.meta.size).ok_or(400u16)?;
            let token = secret()?;
            response.files.insert(id.clone(), token.clone());
            batch.pending.insert(id, Grant { file, token });
        }
        let mut s = self.lock();
        if !matches!(s.status, Status::Ready(_)) {
            return Err(409);
        }
        // Only the separate listener requiring the saved phone's TLS certificate
        // creates paired sessions. An alias or fingerprint in JSON proves nothing.
        if self.paired {
            s.status = Status::Saving {
                count,
                finished: 0,
                bytes: 0,
                total,
            };
            s.deadline = Instant::now() + IDLE;
            s.batch = Some(batch);
            self.changed();
            return serde_json::to_vec(&response).map_err(|_| 500);
        }
        let sender = incoming
            .info
            .alias
            .chars()
            .filter(|c| !unsafe_char(*c))
            .take(48)
            .collect::<String>();
        s.status = Status::Offer {
            sender,
            ip,
            first,
            count,
            total,
        };
        s.deadline = Instant::now() + APPROVAL;
        self.changed();
        let (mut s, _) = self
            .decision
            .wait_timeout_while(s, APPROVAL, |s| matches!(s.status, Status::Offer { .. }))
            .unwrap_or_else(|e| e.into_inner());
        if !matches!(s.status, Status::Saving { .. }) {
            if matches!(s.status, Status::Offer { .. }) {
                s.status = Status::Error("Offer expired");
                self.changed();
            }
            return Err(403);
        }
        s.batch = Some(batch);
        serde_json::to_vec(&response).map_err(|_| 500)
    }

    fn grant(&self, ip: Ipv4Addr, query: &str, length: Option<u64>) -> Result<IncomingFile, u16> {
        let sid = param(query, "sessionId")?;
        let id = param(query, "fileId")?;
        let token = param(query, "token")?;
        let mut s = self.lock();
        let batch = s.batch.as_mut().ok_or(403u16)?;
        if ip != batch.ip || sid != batch.id {
            return Err(403);
        }
        let grant = batch.pending.get(&id).ok_or(403u16)?;
        if grant.token != token {
            return Err(403);
        }
        if length.is_some_and(|n| n != grant.file.meta.size) {
            return Err(400);
        }
        // Claim before reading the body. Parallel connections may use other grants.
        Ok(batch.pending.remove(&id).unwrap().file)
    }

    fn progress(&self, n: u64) -> io::Result<()> {
        let mut s = self.lock();
        if let Status::Saving { bytes, .. } = &mut s.status {
            *bytes += n;
            s.deadline = Instant::now() + IDLE;
            if s.last_post.elapsed() >= PROGRESS_INTERVAL {
                s.last_post = Instant::now();
                self.changed();
            }
            Ok(())
        } else {
            Err(io::ErrorKind::Interrupted.into())
        }
    }
    fn save(&self, file: IncomingFile, input: &mut impl BufRead, chunked: bool) -> Reply {
        // Older paired Android builds had no URI metadata. Only inspect the
        // single small text payload they generated, never arbitrary documents.
        let candidate = file.meta.size <= 8192
            && (file.meta.file_type == "text/uri-list"
                || (self.paired
                    && file.meta.file_type == "application/octet-stream"
                    && file.meta.file_name == "Shared text.txt"))
            && matches!(self.lock().status, Status::Saving { count: 1, .. });
        let create = || Temporary::new(&self.folder, file.meta.size).map_err(|_| 500u16);
        let mut temp = if candidate { None } else { Some(create()?) };
        let mut text = Vec::new();
        let mut hash = Sha256::new();
        read_body(
            input,
            chunked,
            Some(file.meta.size),
            file.meta.size,
            |buf| {
                self.progress(buf.len() as u64)?;
                if file.sha256.is_some() {
                    hash.update(buf);
                }
                if let Some(t) = &mut temp {
                    t.out.as_mut().unwrap().write_all(buf)
                } else {
                    text.extend_from_slice(buf);
                    Ok(())
                }
            },
        )?;
        if let Some(expected) = file.sha256
            && !localsend_proto::hex_upper(hash.finish().as_ref()).eq_ignore_ascii_case(&expected)
        {
            return Err(422);
        }
        let mut temp = if let Some(t) = temp {
            t
        } else if let Some(link) = WebLink::parse(&text) {
            let mut s = self.lock();
            if !matches!(s.status, Status::Saving { count: 1, .. }) || s.batch.is_none() {
                return Err(403);
            }
            s.status = Status::Link(link);
            s.batch = None;
            self.changed();
            return Ok(Vec::new());
        } else {
            let mut t = create()?;
            t.out
                .as_mut()
                .unwrap()
                .write_all(&text)
                .map_err(|_| 500u16)?;
            t
        };
        temp.finish().map_err(|_| 500u16)?;
        let mut s = self.lock();
        let State {
            status: Status::Saving {
                finished, count, ..
            },
            batch: Some(batch),
            ..
        } = &mut *s
        else {
            return Err(403);
        };
        let path = temp
            .publish(&self.folder, &file.meta.file_name)
            .map_err(|_| 500u16)?;
        // Keep the actual names selected by publish, including collision suffixes.
        batch.saved.push(path);
        *finished = batch.saved.len();
        if *finished == *count {
            s.status = Status::Done {
                count: *count,
                paths: std::mem::take(&mut batch.saved).into(),
            };
            s.batch = None;
        }
        self.changed();
        Ok(Vec::new())
    }
    fn cancel(&self, ip: Ipv4Addr, query: &str) -> Reply {
        let id = param(query, "sessionId")?;
        let mut s = self.lock();
        if !s.batch.as_ref().is_some_and(|b| b.ip == ip && b.id == id) {
            return Err(403);
        }
        s.status = Status::Error("Sender cancelled");
        s.batch = None;
        self.changed();
        Ok(Vec::new())
    }
}

fn secret() -> Result<String, u16> {
    let mut bytes = [0; 32];
    graviola::random::fill(&mut bytes).map_err(|_| 500u16)?;
    Ok(localsend_proto::hex_upper(&bytes))
}

fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}')
}
pub(crate) fn safe_name(name: &str) -> bool {
    if name.trim().is_empty()
        || name.encode_utf16().count() > 230
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| unsafe_char(c) || r#"\/:*?"<>|"#.contains(c))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) && !["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
    }) && !matches!(
        name.to_ascii_lowercase().as_str(),
        "desktop.ini" | "autorun.inf"
    )
}

struct Temporary {
    path: PathBuf,
    out: Option<io::BufWriter<File>>,
}
impl Temporary {
    fn new(folder: &Path, size: u64) -> io::Result<Self> {
        use std::os::windows::fs::MetadataExt;
        fs::create_dir_all(folder)?;
        if fs::symlink_metadata(folder)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = folder.join(format!(
            ".{}.part",
            secret().map_err(|_| io::Error::other("Random name unavailable"))?
        ));
        let out = File::create_new(&path)?;
        // TLS often yields short reads. Coalesce disk writes while still
        // checking cancellation and the checksum on every read.
        let capacity = size.min(128 * 1024) as usize;
        Ok(Self {
            path,
            out: Some(io::BufWriter::with_capacity(capacity, out)),
        })
    }
    fn finish(&mut self) -> io::Result<()> {
        // Drain the final partial buffer before syncing or publishing.
        let mut out = self.out.take().unwrap();
        out.flush()?;
        out.get_ref().sync_all()?;
        drop(out);
        // Keep Windows' downloaded-file warning when the volume supports streams.
        let mut zone = self.path.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        let _ = fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n");
        Ok(())
    }
    fn publish(&mut self, folder: &Path, name: &str) -> io::Result<PathBuf> {
        let path = Path::new(name);
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let ext = &name[stem.len()..];
        for i in 0..10000 {
            let dest = if i == 0 {
                folder.join(name)
            } else {
                folder.join(format!("{stem} ({i}){ext}"))
            };
            // Same-directory move without REPLACE_EXISTING, including concurrent duplicates.
            match unsafe {
                MoveFileW(
                    &HSTRING::from(self.path.as_path()),
                    &HSTRING::from(dest.as_path()),
                )
            } {
                Ok(()) => {
                    self.path.clear();
                    return Ok(dest);
                }
                Err(err)
                    if err.code() == ERROR_ALREADY_EXISTS.to_hresult()
                        || err.code() == ERROR_FILE_EXISTS.to_hresult() =>
                {
                    continue;
                }
                Err(err) => return Err(io::Error::other(err)),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}
impl Drop for Temporary {
    fn drop(&mut self) {
        // An aborted transfer has no reason to flush its pending bytes.
        if let Some(out) = self.out.take() {
            drop(out.into_parts());
        }
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}
type Reply = Result<Vec<u8>, u16>;
