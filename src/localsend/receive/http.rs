//! Bounded HTTP/1.1 framing for a single request per TLS connection.
use super::*;
use std::io::ErrorKind;
type Tls = StreamOwned<ServerConnection, TcpStream>;

pub(super) fn param(query: &str, key: &str) -> Result<String, u16> {
    let mut values = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .filter(|(k, _)| *k == key);
    let (_, raw) = values.next().ok_or(400u16)?;
    if values.next().is_some() || raw.is_empty() {
        return Err(400);
    }
    let mut bytes = Vec::new();
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        bytes.push(match b {
            b'%' => {
                let mut digit = || {
                    iter.next()
                        .and_then(|c| (c as char).to_digit(16))
                        .ok_or(400u16)
                };
                (digit()? * 16 + digit()?) as u8
            }
            b'+' => b' ',
            _ => b,
        })
    }
    String::from_utf8(bytes).map_err(|_| 400)
}
fn line(input: &mut impl BufRead, budget: &mut usize) -> Result<String, u16> {
    let mut text = String::new();
    let n = input
        .take(*budget as u64)
        .read_line(&mut text)
        .map_err(|_| 400u16)?;
    if !text.ends_with("\r\n") {
        return Err(400);
    }
    *budget -= n;
    text.truncate(n - 2);
    Ok(text)
}

pub(super) fn read_body(
    input: &mut impl BufRead,
    chunked: bool,
    length: Option<u64>,
    limit: u64,
    mut write: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<(), u16> {
    let mut count = 0u64;
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        let mut left = if chunked {
            let size = line(input, &mut 1024)?;
            u64::from_str_radix(size.split(';').next().unwrap_or_default().trim(), 16)
                .map_err(|_| 400u16)?
        } else {
            length.ok_or(400u16)?
        };
        if left > limit - count {
            return Err(400);
        }
        if chunked && left == 0 {
            let mut budget = MAX_HEADER_BYTES;
            while !line(input, &mut budget)?.is_empty() {}
            break;
        }
        while left > 0 {
            let take = left.min(CHUNK_SIZE as u64) as usize;
            let n = input.read(&mut buf[..take]).map_err(|_| 400u16)?;
            if n == 0 {
                return Err(400);
            }
            write(&buf[..n]).map_err(|_| 500u16)?;
            count += n as u64;
            left -= n as u64;
        }
        if !chunked {
            break;
        }
        if !line(input, &mut 2)?.is_empty() {
            return Err(400);
        }
    }
    if length.is_some_and(|n| count != n) {
        return Err(400);
    }
    Ok(())
}

pub(super) struct Server {
    pub session: Arc<Session>,
    pub tls: Arc<ServerConfig>,
    pub info: Vec<u8>,
    pub discovery: Option<std::sync::Weak<Discovery>>,
}

impl Server {
    fn request(&self, ip: Ipv4Addr, input: &mut BufReader<Tls>) -> Reply {
        let mut budget = MAX_HEADER_BYTES;
        let start = line(input, &mut budget)?;
        let mut fields = start.split_ascii_whitespace();
        let method = fields.next().ok_or(400u16)?;
        let target = fields
            .next()
            .and_then(|p| p.strip_prefix("/api/localsend/v2/"))
            .ok_or(404u16)?;
        let (route, query) = target.split_once('?').unwrap_or((target, ""));
        let mut length = None;
        let mut chunked = false;
        let mut expect = false;
        loop {
            let header = line(input, &mut budget)?;
            if header.is_empty() {
                break;
            }
            let (k, v) = header.split_once(':').ok_or(400u16)?;
            let v = v.trim();
            if k.eq_ignore_ascii_case("content-length") {
                if length.is_some() || chunked {
                    return Err(400);
                }
                length = Some(v.parse::<u64>().map_err(|_| 400u16)?);
            } else if k.eq_ignore_ascii_case("transfer-encoding") {
                if length.is_some() || chunked || !v.eq_ignore_ascii_case("chunked") {
                    return Err(400);
                }
                chunked = true;
            } else if k.eq_ignore_ascii_case("expect") {
                expect = v.eq_ignore_ascii_case("100-continue");
            }
        }
        if !self.session.active() {
            return Err(403);
        }
        if expect {
            input
                .get_mut()
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .map_err(|_| 400u16)?;
            input.get_mut().flush().map_err(|_| 400u16)?;
        }
        match (method, route) {
            ("GET", "info") => Ok(self.info.clone()),
            ("POST", "register" | "prepare-upload") => {
                let limit = if route == "register" {
                    MAX_REGISTER_BODY_BYTES
                } else {
                    MAX_METADATA
                };
                let mut body = Vec::new();
                read_body(input, chunked, length, limit as u64, |buf| {
                    body.write_all(buf)
                })?;
                if route == "register" {
                    if let Some(d) = self.discovery.as_ref().and_then(|d| d.upgrade())
                        && let Ok(pkt) = serde_json::from_slice::<DiscoveryPacket>(&body)
                        && let Ok(me) = serde_json::from_slice::<DeviceInfo>(&self.info)
                    {
                        d.register(ip, pkt, &me.fingerprint)
                    }
                    Ok(self.info.clone())
                } else {
                    self.session.prepare(ip, &body)
                }
            }
            ("POST", "upload") => {
                if !chunked && length.is_none() {
                    return Err(400);
                }
                let file = self.session.grant(ip, query, length)?;
                let result = self.session.save(file, input, chunked);
                if let Err(code) = result {
                    self.session.fail(match code {
                        422 => "Checksum mismatch",
                        500 => "Check save folder and space",
                        _ => "Transfer interrupted",
                    });
                }
                result
            }
            ("POST", "cancel") => self.session.cancel(ip, query),
            _ => Err(404),
        }
    }
    pub(super) fn handle(&self, tcp: TcpStream, ip: Ipv4Addr) {
        // Accepted sockets inherit the listener's nonblocking mode on Windows.
        // Each TLS connection has its own bounded, blocking worker.
        if tcp.set_nonblocking(false).is_err()
            || tcp.set_read_timeout(Some(WRITE_TIMEOUT)).is_err()
            || tcp.set_write_timeout(Some(WRITE_TIMEOUT)).is_err()
        {
            return;
        }
        let Ok(conn) = ServerConnection::new(self.tls.clone()) else {
            return;
        };
        let mut input = BufReader::new(StreamOwned::new(conn, tcp));
        let reply = self.request(ip, &mut input);
        let tls = input.get_mut();
        match reply {
            Ok(bytes) => {
                let _ = write_simple_http(tls, 200, "OK", &bytes);
            }
            Err(code) => {
                let reason = match code {
                    400 => "Bad Request",
                    403 => "Forbidden",
                    404 => "Not Found",
                    409 => "Conflict",
                    422 => "Unprocessable Entity",
                    _ => "Internal Server Error",
                };
                let _ = write_simple_http(tls, code, reason, b"{}");
            }
        }
        tls.conn.send_close_notify();
        let _ = tls.flush();
    }
    pub(super) fn listen(
        self: Arc<Self>,
        listener: TcpListener,
        lan: Vec<Ipv4Addr>,
        discovery: Arc<Discovery>,
    ) {
        let mut clients: Vec<JoinHandle<()>> = Vec::new();
        while !discovery.stop.load(Ordering::Acquire) && self.session.poll() {
            clients.retain(|t| !t.is_finished());
            match listener.accept() {
                Ok((tcp, addr)) => {
                    if let IpAddr::V4(ip) = addr.ip()
                        && localsend_proto::is_private_lan_ipv4(ip)
                        && tcp
                            .local_addr()
                            .is_ok_and(|a| matches!(a.ip(),IpAddr::V4(bind) if lan.contains(&bind)))
                        && clients.len() < 16
                    {
                        let server = self.clone();
                        if let Ok(t) = thread::Builder::new().spawn(move || server.handle(tcp, ip))
                        {
                            clients.push(t)
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(35))
                }
                Err(_) => {
                    self.session.fail("Connection lost");
                    break;
                }
            }
        }
        drop(listener);
        discovery.finish();
    }
}
