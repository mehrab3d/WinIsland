use super::*;

fn fixture() -> Receiver {
    let path = std::env::temp_dir().join(format!("winisland-test-{}", secret().unwrap()));
    let rx = Receiver(Arc::new(Session::new(0, path)));
    rx.0.ready("Island".into());
    rx
}

fn await_offer(rx: &Receiver) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !matches!(rx.read(), Status::Offer { .. }) {
        assert!(Instant::now() < deadline, "no offer: {:?}", rx.read());
        thread::sleep(Duration::from_millis(5));
    }
}

const IP: Ipv4Addr = Ipv4Addr::LOCALHOST;
fn offer(rx: &Receiver, approve: bool) -> Reply {
    let s = rx.0.clone();
    let handle = thread::spawn(move || {
        s.prepare(IP,br#"{
        "info":{"alias":"Phone","deviceModel":null},
        "files":{"a+b":{"id":"a+b","fileName":"item.txt","size":3,"fileType":"text/plain","sha256":null}}
    }"#)
    });
    await_offer(rx);
    assert!(!rx.0.folder.exists());
    assert!(rx.0.lock().batch.is_none());
    rx.decide(approve);
    handle.join().unwrap()
}

#[test]
fn decline_and_timeout_make_no_files() {
    let rx = fixture();
    assert_eq!(offer(&rx, false), Err(403));
    assert_eq!(rx.read(), Status::Stopped);
    assert!(!rx.0.folder.exists());
    let rx = fixture();
    rx.0.lock().deadline = Instant::now();
    assert!(!rx.0.poll());
    assert_eq!(rx.read(), Status::Error("Timed out"));
    assert!(!rx.0.folder.exists());
}

#[test]
fn approvals_are_per_peer_session_and_file() {
    let rx = fixture();
    let body = offer(&rx, true).unwrap();
    let grants: PrepareUploadResponse = serde_json::from_slice(&body).unwrap();
    let q = format!(
        "sessionId={}&fileId=a%2Bb&token={}",
        grants.session_id, grants.files["a+b"]
    );
    assert!(matches!(rx.0.grant(IP, &q, Some(5)), Err(400)));
    assert!(matches!(
        rx.0.grant(Ipv4Addr::new(127, 0, 0, 2), &q, Some(3)),
        Err(403)
    ));
    assert!(matches!(
        rx.0.grant(IP, &format!("{q}a"), Some(3)),
        Err(403)
    ));
    assert!(rx.0.grant(IP, &q, Some(3)).is_ok());
    assert!(matches!(rx.0.grant(IP, &q, Some(3)), Err(403)));
    assert_eq!(rx.0.cancel(IP, &q), Ok(Vec::new()));
    assert!(!rx.0.active());
}

#[test]
fn rejects_windows_paths_and_preserves_unicode_names() {
    for bad in [
        "..",
        "../other",
        r"folder\file",
        "C:file.txt",
        "file:stream",
        "AUX.txt",
        "LPT1",
        "nul ",
        "test.",
        "desktop.ini",
        "a\u{202e}txt.exe",
    ] {
        assert!(!safe_name(bad), "{bad}");
    }
    assert!(safe_name("Summer 🌿 (1).jpg"));
}

#[test]
fn bad_or_incomplete_body_never_becomes_a_file() {
    let rx = fixture();
    offer(&rx, true).unwrap();
    let mut incoming =
        rx.0.lock()
            .batch
            .as_mut()
            .unwrap()
            .pending
            .remove("a+b")
            .unwrap()
            .file;
    incoming.sha256 = Some("0".repeat(64));
    assert_eq!(
        rx.0.save(incoming, &mut &b"3\r\nabc\r\n0\r\n\r\n"[..], true),
        Err(422)
    );
    assert_eq!(fs::read_dir(&rx.0.folder).unwrap().count(), 0);
    fs::remove_dir(&rx.0.folder).unwrap();
    assert_eq!(
        read_body(&mut &b"ab"[..], false, Some(3), 3, |_| Ok(())),
        Err(400)
    );
    assert_eq!(
        read_body(
            &mut &b"4\r\nabcd\r\n0\r\n\r\n"[..],
            true,
            Some(3),
            3,
            |_| Ok(())
        ),
        Err(400)
    );
}

#[test]
fn buffered_receive_commits_the_tail_and_discards_aborted_writes() {
    let rx = fixture();
    let folder = &rx.0.folder;
    let bytes = vec![0x5a; 128 * 1024 + 37];
    for complete in [false, true] {
        let mut temp = Temporary::new(folder, bytes.len() as u64).unwrap();
        for chunk in bytes.chunks(4096) {
            temp.out.as_mut().unwrap().write_all(chunk).unwrap();
        }
        assert_eq!(temp.out.as_ref().unwrap().buffer().len(), 37);
        if complete {
            temp.finish().unwrap();
            let path = temp.publish(folder, "received.bin").unwrap();
            assert_eq!(fs::read(&path).unwrap(), bytes);
            fs::remove_file(path).unwrap();
        }
        drop(temp);
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    }
    fs::remove_dir(folder).unwrap();
}

#[test]
fn island_sender_and_receiver_transfer_two_files_over_tls() {
    let rx = fixture();
    let listener = TcpListener::bind((IP, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let id = ClientIdentity::generate().unwrap();
    let server = http::Server {
        tls: build_tls_server_config(&id).unwrap(),
        session: rx.0.clone(),
        info: vec![],
        discovery: None,
    };
    let peer = Peer {
        ip: IP,
        port,
        alias: "Test".into(),
        https: true,
        fingerprint: id.fingerprint,
        model: String::new(),
        last_seen_ms: 0,
    };
    let listener_task = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        for _ in 0..3 {
            loop {
                if let Ok((tcp, _)) = listener.accept() {
                    server.handle(tcp, IP);
                    break;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(2));
            }
        }
    });
    let send = thread::spawn(move || {
        let client = ClientIdentity::generate().unwrap();
        let items = [vec![42; CHUNK_SIZE * 3 + 1], vec![]].map(|bytes| UploadPayload::Text {
            name: "notes.txt".into(),
            bytes,
        });
        run_upload_core(
            &peer,
            &items,
            "My phone",
            Some(&client),
            &client.fingerprint,
            &ActiveStream::default(),
            &AtomicBool::new(false),
            true,
            || {},
            |_, _, _, _, _| {},
        )
    });
    await_offer(&rx);
    assert!(matches!(rx.read(), Status::Offer { count: 2, .. }));
    assert!(!rx.0.folder.exists());
    rx.decide(true);
    assert_eq!(send.join().unwrap(), Ok(2));
    listener_task.join().unwrap();
    assert!(matches!(rx.read(), Status::Done { count: 2, .. }));
    let path = rx.0.folder.join("notes.txt");
    let second = rx.0.folder.join("notes (1).txt");
    let Status::Done { paths, .. } = rx.read() else {
        panic!("No completed transfer")
    };
    assert_eq!(paths.as_ref(), &[path.clone(), second.clone()]);
    assert_eq!(fs::read(&path).unwrap(), vec![42; CHUNK_SIZE * 3 + 1]);
    assert!(fs::read(&second).unwrap().is_empty());
    fs::remove_file(path).unwrap();
    fs::remove_file(second).unwrap();
    fs::remove_dir(&rx.0.folder).unwrap();
}

#[test]
fn phone_links_preserve_urls_and_leave_documents_alone() {
    let url = "https://example.org/p?q=2&lang=en#part";
    for (name, mime, data, is_link) in [
        ("Shared link.txt", "text/uri-list", url, true),
        ("Shared text.txt", "application/octet-stream", url, true),
        ("Shared text.txt", "application/octet-stream", "text", false),
        ("Shared text.txt", "text/plain", url, false),
        ("notes.txt", "application/octet-stream", url, false),
        ("Shared link.txt", "text/uri-list", "file:///hello", false),
    ] {
        let mut session = Session::new(0, std::env::temp_dir().join(secret().unwrap()));
        session.paired = true;
        session.ready("PC".into());
        let offer = serde_json::json!({"info":{"alias":"Phone"},"files":{"0":{"id":"0","fileName":name,"size":data.len(),"fileType":mime}}});
        let response = session.prepare(IP, offer.to_string().as_bytes()).unwrap();
        let grants: PrepareUploadResponse = serde_json::from_slice(&response).unwrap();
        let q = format!(
            "sessionId={}&fileId=0&token={}",
            grants.session_id, grants.files["0"]
        );
        let file = session.grant(IP, &q, Some(data.len() as u64)).unwrap();
        session.save(file, &mut data.as_bytes(), false).unwrap();
        if is_link {
            let Status::Link(link) = session.lock().status.clone() else {
                panic!("URL became a file")
            };
            assert_eq!(link.url(), url);
            assert_eq!(link.site(), "example.org");
            assert!(!session.folder.exists());
        } else {
            let path = session.folder.join(name);
            assert_eq!(fs::read_to_string(&path).unwrap(), data);
            fs::remove_file(path).unwrap();
            fs::remove_dir(session.folder).unwrap();
        }
    }
    for bad in [
        "https://",
        "https:///path",
        "ftp://host",
        "https://a@b",
        "http://a\nhttps://b",
        "https://a\\b",
        "https://a:99999",
        "https://a/\u{202e}b",
    ] {
        assert!(WebLink::parse(bad.as_bytes()).is_none(), "{bad}");
    }
}
