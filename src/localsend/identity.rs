//! A per-user identity. Only the DPAPI-protected envelope is stored on disk.
use super::*;
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

fn protect(input: &mut [u8], encrypt: bool) -> Result<Vec<u8>, String> {
    let src = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into().map_err(|_| "Identity too large")?,
        pbData: input.as_mut_ptr(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // DPAPI owns the output buffer and uses the current Windows user's credentials.
    unsafe {
        if encrypt {
            CryptProtectData(
                &src,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &src,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
        .map_err(|e| format!("Windows identity protection failed ({e})"))?;
        let bytes = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let result = bytes.to_vec();
        bytes.fill(0);
        let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(result)
    }
}

fn decode(mut packed: Vec<u8>) -> Result<ClientIdentity, String> {
    if packed.len() > 16384 {
        return Err("Invalid identity size".into());
    }
    let mut data = protect(&mut packed, false)?;
    let n = u32::from_le_bytes(data.get(..4).ok_or("Missing length")?.try_into().unwrap()) as usize;
    if n == 0 || n > 8192 || data.len() <= 4 + n {
        return Err("Invalid identity".into());
    }
    let cert = data[4..4 + n].to_vec();
    let id = ClientIdentity {
        fingerprint: localsend_proto::hex_upper(&sha256_bytes(&cert)),
        cert_der: CertificateDer::from(cert),
        key_der: PrivatePkcs8KeyDer::from(data[4 + n..].to_vec()),
    };
    data.fill(0);
    build_tls_server_config(&id)?;
    Ok(id)
}

fn open(path: &Path) -> Result<ClientIdentity, String> {
    match fs::read(path) {
        Ok(data) => return decode(data),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    fs::create_dir_all(path.parent().ok_or("No identity directory")?).map_err(|e| e.to_string())?;
    let new = ClientIdentity::generate()?;
    let mut raw = (new.cert_der.len() as u32).to_le_bytes().to_vec();
    raw.extend_from_slice(&new.cert_der);
    raw.extend_from_slice(new.key_der.secret_pkcs8_der());
    let packed = protect(&mut raw, true)?;
    raw.fill(0);
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, packed).map_err(|e| e.to_string())?;
    // Windows rename may replace the destination. Use a non-overwriting link instead.
    let linked = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(tmp);
    match linked {
        Ok(_) => Ok(new),
        Err(_) if path.exists() => decode(fs::read(path).map_err(|e| e.to_string())?),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn load() -> Result<ClientIdentity, String> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA missing")?);
    open(&base.join("WinIsland-Companion/pc.dpapi"))
}

#[cfg(test)]
mod checks {
    use super::*;
    #[test]
    fn protected_identity_reloads_and_rejects_damaged_file() {
        let path =
            std::env::temp_dir().join(format!("island-{}-{}.dpapi", std::process::id(), unsafe {
                GetTickCount64()
            }));
        let a = open(&path).unwrap();
        let b = open(&path).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        assert_eq!(a.key_der.secret_pkcs8_der(), b.key_der.secret_pkcs8_der());
        let mut bytes = fs::read(&path).unwrap();
        assert!(
            !bytes
                .windows(a.cert_der.len())
                .any(|v| v == a.cert_der.as_ref())
        );
        *bytes.last_mut().unwrap() ^= 1;
        assert!(decode(bytes).is_err());
        fs::remove_file(path).unwrap();
    }
    #[test]
    #[ignore = "Requires a receiver in the isolated Android emulator"]
    fn emulator_transfer() {
        let id = open(&std::env::temp_dir().join("island-emulator-test.dpapi")).unwrap();
        let Some(pin) = std::env::var_os("ISLAND_EMULATOR_PIN") else {
            println!("QA_CODE={}", &id.fingerprint[..16]);
            println!("QA_FINGERPRINT={}", id.fingerprint);
            return;
        };
        let peer = Peer {
            ip: Ipv4Addr::LOCALHOST,
            port: 55318,
            alias: "Emulator".into(),
            https: true,
            fingerprint: pin.to_string_lossy().into_owned(),
            model: "Android".into(),
            last_seen_ms: 0,
        };
        let (data, mut files) = super::super::tests::test_payload(4 * 1024 * 1024 + 313);
        let other = ClientIdentity::generate().unwrap();
        let send = |sender: &ClientIdentity, payloads: &[UploadPayload]| {
            let start = Instant::now();
            let mut prepared = None;
            let result = run_upload_core(
                &peer,
                payloads,
                "WinIsland QA",
                Some(sender),
                &sender.fingerprint,
                &ActiveStream::default(),
                &AtomicBool::new(false),
                true,
                || {},
                |_, _, _, _, _| {
                    prepared.get_or_insert_with(|| start.elapsed());
                },
            );
            if result.is_ok()
                && let Some(prepare) = prepared
            {
                let upload = start.elapsed() - prepare;
                println!(
                    "prepare_ms={} upload_ms={}",
                    prepare.as_millis(),
                    upload.as_millis()
                );
            }
            result
        };
        assert!(send(&other, &files).is_err());
        println!(
            "DATA={} HASH={}",
            files[0].name(),
            localsend_proto::hex_upper(&sha256_bytes(&data))
        );
        println!("FILE_COUNT={}", files.len());
        assert_eq!(send(&id, &files).unwrap(), files.len());
        files.clear();
    }
}
