//! Direct Android shares use a dedicated, mutually authenticated endpoint.
//! The manual LocalSend receiver never accepts a transfer without a decision.
use super::*;
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use std::{net::UdpSocket, os::windows::io::AsRawSocket};

const PORT: u16 = 53319;

#[derive(Debug)]
struct Phone(String);
impl ClientCertVerifier for Phone {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        if localsend_proto::ct_eq_sha256_hex(&sha256_bytes(cert.as_ref()), &self.0) {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            msg,
            cert,
            sig,
            &crypto_provider().signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            msg,
            cert,
            sig,
            &crypto_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        crypto_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn tls(id: &ClientIdentity, phone: &str) -> Result<Arc<ServerConfig>, rustls::Error> {
    let config = ServerConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(Arc::new(Phone(phone.to_owned())))
        .with_single_cert(id.cert_chain(), id.private_key())?;
    Ok(Arc::new(config))
}

#[derive(Default)]
struct State {
    stopped: bool,
    folder: PathBuf,
    session: Option<Arc<Session>>,
}

impl State {
    fn set_folder(&mut self, folder: PathBuf) {
        if self.folder == folder {
            return;
        }
        self.folder = folder;
        // Retire an idle connection under the same lock as prepare(). A
        // batch that has started keeps its original directory until done.
        if let Some(session) = &self.session {
            let mut s = session.lock();
            if matches!(s.status, Status::Ready(_)) {
                s.status = Status::Stopped;
            }
        }
    }
    fn current(&mut self, hwnd: usize) -> Arc<Session> {
        if self.session.as_ref().is_none_or(|s| !s.active()) {
            let mut s = Session::new(hwnd, self.folder.clone());
            s.paired = true;
            s.lock().status = Status::Ready(String::new());
            self.session = Some(Arc::new(s));
        }
        self.session.as_ref().unwrap().clone()
    }
}

#[derive(PartialEq, Clone)]
struct Config {
    hwnd: usize,
    phone: String,
    alias: String,
}

pub struct Inbox {
    config: Config,
    state: Arc<Mutex<State>>,
}

impl Inbox {
    pub fn configure(slot: &mut Option<Self>, hwnd: HWND, o: &crate::prefs::Options) -> bool {
        let config = paired_phone(o)
            .filter(|_| o.features.tray && o.wifi_transfer && o.wifi_auto)
            .and_then(|peer| {
                Some((
                    Config {
                        hwnd: hwnd.0 as usize,
                        phone: peer.fingerprint.clone(),
                        alias: o.wifi_alias.clone(),
                    },
                    crate::transfer::receive_folder(o).ok()?,
                ))
            });
        if slot.as_ref().map(|s| &s.config) == config.as_ref().map(|(c, _)| c) {
            if let (Some(inbox), Some((_, folder))) = (slot.as_ref(), config) {
                inbox.state.lock().unwrap().set_folder(folder);
            }
            return false;
        }
        *slot = None;
        if let Some((config, folder)) = config {
            let state = Arc::new(Mutex::new(State {
                folder,
                ..Default::default()
            }));
            *slot = Some(Self {
                config: config.clone(),
                state: state.clone(),
            });
            thread::spawn(move || {
                while !state.lock().unwrap().stopped {
                    if let Err(err) = config.listen(&state) {
                        log_warn(format!("Phone shares unavailable: {err}"));
                        thread::sleep(Duration::from_secs(3));
                    }
                }
            });
        }
        true
    }

    pub fn status(&self) -> Option<Status> {
        let state = self.state.lock().unwrap();
        let status = state.session.as_ref()?.lock().status.clone();
        (!matches!(
            status,
            Status::Ready(_) | Status::Starting | Status::Stopped
        ))
        .then_some(status)
    }

    pub fn cancel(&self) {
        if let Some(session) = self.state.lock().unwrap().session.take() {
            session.end(Status::Stopped);
        }
    }

    // A manual offer may still be waiting for its decision when the phone
    // finishes. Keep that notification until it can be displayed once.
    pub fn take_status(&self) -> Option<Status> {
        let mut state = self.state.lock().unwrap();
        let status = state.session.as_ref()?.lock().status.clone();
        if !status.active() {
            state.session = None;
        }
        matches!(
            status,
            Status::Link(_) | Status::Done { .. } | Status::Saving { .. } | Status::Error(_)
        )
        .then_some(status)
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.state.lock().unwrap().stopped = true;
        self.cancel();
    }
}

impl Config {
    fn listen(&self, state: &Mutex<State>) -> io::Result<()> {
        let id = identity::load().map_err(io::Error::other)?;
        let tls = tls(&id, &self.phone).map_err(io::Error::other)?;
        let mut desktop = DeviceInfo::desktop(&self.alias, &id.fingerprint);
        desktop.port = PORT;
        let info = serde_json::to_vec(&desktop)?;
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
        listener.set_nonblocking(true)?;
        udp.set_nonblocking(true)?;
        let mut clients: Vec<JoinHandle<()>> = Vec::new();
        let mut adapters = Vec::new();
        let mut next = Instant::now();
        let mut buf = [0u8; 256];
        loop {
            {
                let guard = state.lock().unwrap();
                if guard.stopped {
                    return Ok(());
                }
                if let Some(s) = &guard.session {
                    s.poll();
                }
            }
            if Instant::now() >= next {
                let current = pick_all_lan_ipv4();
                for ip in &adapters {
                    if !current.contains(ip) {
                        let _ = udp.leave_multicast_v4(&MULTICAST_ADDR, ip);
                    }
                }
                adapters.retain(|ip| current.contains(ip));
                for ip in current {
                    if !adapters.contains(&ip)
                        && udp.join_multicast_v4(&MULTICAST_ADDR, &ip).is_ok()
                    {
                        adapters.push(ip);
                    }
                }
                next = Instant::now() + Duration::from_secs(5);
            }
            let mut sockets = [udp.as_raw_socket(), listener.as_raw_socket()].map(|fd| WSAPOLLFD {
                fd: SOCKET(fd as usize),
                events: POLLRDNORM,
                ..Default::default()
            });
            match unsafe { WSAPoll(sockets.as_mut_ptr(), 2, 1000) } {
                0 => continue,
                -1 => return Err(io::Error::other("Socket poll failed")),
                _ => {}
            }
            if let Ok((n, SocketAddr::V4(addr))) = udp.recv_from(&mut buf)
                && localsend_proto::is_private_lan_ipv4(*addr.ip())
                && let Ok(query) = std::str::from_utf8(&buf[..n])
                && let Some(fp) = query.strip_prefix("WINISLAND-SHARE:1:")
                && self.phone.eq_ignore_ascii_case(fp)
            {
                let _ = udp.send_to(&info, addr);
            }
            clients.retain(|c| !c.is_finished());
            if let Ok((tcp, SocketAddr::V4(addr))) = listener.accept()
                && clients.len() < 8
                && localsend_proto::is_private_lan_ipv4(*addr.ip())
                && tcp.local_addr().is_ok_and(
                    |a| matches!(a.ip(), IpAddr::V4(ip) if pick_all_lan_ipv4().contains(&ip)),
                )
            {
                let mut guard = state.lock().unwrap();
                if guard.stopped {
                    return Ok(());
                }
                let server = http::Server {
                    session: guard.current(self.hwnd),
                    tls: tls.clone(),
                    info: info.clone(),
                    discovery: None,
                };
                if let Ok(t) = thread::Builder::new().spawn(move || server.handle(tcp, *addr.ip()))
                {
                    clients.push(t);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const IP: Ipv4Addr = Ipv4Addr::LOCALHOST;

    fn serve(
        listener: TcpListener,
        folder: &Path,
        id: &ClientIdentity,
        phone: &str,
        requests: usize,
    ) -> State {
        let mut state = State {
            folder: folder.to_owned(),
            ..Default::default()
        };
        let tls = tls(id, phone).unwrap();
        listener.set_nonblocking(true).unwrap();
        for _ in 0..requests {
            let deadline = Instant::now() + Duration::from_secs(45);
            let tcp = loop {
                if let Ok((tcp, _)) = listener.accept() {
                    break tcp;
                }
                assert!(Instant::now() < deadline, "timed out waiting for share");
                thread::sleep(Duration::from_millis(5));
            };
            http::Server {
                session: state.current(0),
                tls: tls.clone(),
                info: vec![],
                discovery: None,
            }
            .handle(tcp, IP);
        }
        state
    }

    #[test]
    fn paired_phone_only_and_successive_batches_without_a_prompt() {
        let folder = std::env::temp_dir().join(format!("wi-inbox-{}", secret().unwrap()));
        let listener = TcpListener::bind((IP, 0)).unwrap();
        let id = ClientIdentity::generate().unwrap();
        let peer = Peer {
            ip: IP,
            port: listener.local_addr().unwrap().port(),
            alias: "PC".into(),
            https: true,
            fingerprint: id.fingerprint.clone(),
            model: String::new(),
            last_seen_ms: 0,
        };
        let phone = ClientIdentity::generate().unwrap();
        let pin = phone.fingerprint.clone();
        let root = folder.clone();
        let task = thread::spawn(move || serve(listener, &root, &id, &pin, 6));
        let items = [b"one".to_vec(), b"two".to_vec()].map(|bytes| UploadPayload::Text {
            name: "notes.txt".into(),
            bytes,
        });
        let send = |sender: &ClientIdentity, count| {
            run_upload_core(
                &peer,
                &items[..count],
                "Phone",
                Some(sender),
                &phone.fingerprint,
                &ActiveStream::default(),
                &AtomicBool::new(false),
                true,
                || {},
                |_, _, _, _, _| {},
            )
        };
        assert!(send(&ClientIdentity::generate().unwrap(), 1).is_err());
        assert!(!folder.exists());
        assert_eq!(send(&phone, 2), Ok(2));
        assert_eq!(send(&phone, 1), Ok(1));
        let state = task.join().unwrap();
        assert!(matches!(
            state.session.unwrap().lock().status,
            Status::Done { count: 1, .. }
        ));
        for (name, data) in [
            ("notes.txt", "one"),
            ("notes (1).txt", "two"),
            ("notes (2).txt", "one"),
        ] {
            let path = folder.join(name);
            assert_eq!(fs::read_to_string(&path).unwrap(), data);
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn folder_change_applies_from_the_next_batch() {
        let mut state = State::default();
        state.set_folder("first".into());
        let idle = state.current(0);
        state.set_folder("second".into());
        assert!(!idle.active());
        let active = state.current(0);
        active.prepare(IP,br#"{"info":{"alias":"Test"},"files":{"1":{"id":"1","fileName":"notes.txt","size":4,"fileType":"text/plain"}}}"#).unwrap();
        state.set_folder("third".into());
        assert!(Arc::ptr_eq(&active, &state.current(0)));
        assert_eq!(active.folder, Path::new("second"));
        active.end(Status::Stopped);
        assert_eq!(state.current(0).folder, Path::new("third"));
    }

    #[test]
    fn disconnect_revokes_outstanding_uploads() {
        let folder = std::env::temp_dir().join(format!("wi-stopped-{}", secret().unwrap()));
        let inbox = Inbox {
            config: Config {
                hwnd: 0,
                phone: String::new(),
                alias: String::new(),
            },
            state: Arc::new(Mutex::new(State {
                folder: folder.clone(),
                ..Default::default()
            })),
        };
        let session = inbox.state.lock().unwrap().current(0);
        let body = session.prepare(IP,br#"{"info":{"alias":"Test"},"files":{"1":{"id":"1","fileName":"notes.txt","size":4,"fileType":"text/plain"}}}"#).unwrap();
        let grant: PrepareUploadResponse = serde_json::from_slice(&body).unwrap();
        let q = format!(
            "sessionId={}&fileId=1&token={}",
            grant.session_id, grant.files["1"]
        );
        assert!(matches!(inbox.status(), Some(Status::Saving { .. })));
        drop(inbox);
        assert!(matches!(session.grant(IP, &q, Some(4)), Err(403)));
        assert!(!session.active() && !folder.exists());
    }

    #[test]
    #[ignore = "Requires the isolated Android emulator and an adb reverse port"]
    fn emulator_share() {
        let phone = std::env::var("ISLAND_EMULATOR_PIN").unwrap();
        let id = identity::load().unwrap();
        let folder = std::env::temp_dir().join(format!("wi-android-{}", secret().unwrap()));
        let listener = TcpListener::bind((IP, 55319)).unwrap();
        let state = serve(listener, &folder, &id, &phone, 2);
        assert!(matches!(
            state.session.unwrap().lock().status,
            Status::Done { count: 1, .. }
        ));
        let path = folder.join("Shared text.txt");
        assert_eq!(fs::read_to_string(&path).unwrap(), "WinIslandQA");
        fs::remove_file(path).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}
