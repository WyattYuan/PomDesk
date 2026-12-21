//! Run explicitly after packaging. No network overrides exist in the shipped updater.
use super::*;
use std::io::BufRead;
use std::net::TcpListener;

// Serve a single response on a private loopback socket. Exercise the real response
// reader and digest checks without publishing an asset or trusting a test signer.
fn serve(bytes: &[u8]) -> Result<Vec<u8>> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let client = Client::builder().no_proxy().build()?;
    listener.set_nonblocking(true)?;
    std::thread::scope(|scope| {
        let tx = scope.spawn(move || -> Result<()> {
            let start = Instant::now();
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(5) =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            socket.set_nonblocking(false)?;
            socket.set_write_timeout(Some(Duration::from_secs(10)))?;
            socket.set_read_timeout(Some(Duration::from_secs(5)))?;
            for line in std::io::BufReader::new(&socket).lines() {
                if line?.is_empty() {
                    break;
                }
            }
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                bytes.len()
            )?;
            socket.write_all(bytes)?;
            Ok(())
        });
        let mut response = client
            .get(format!("http://{addr}/asset"))
            .timeout(Duration::from_secs(30))
            .send()?;
        let mut data = Vec::new();
        let status = response.status();
        ensure!(status == StatusCode::OK);
        response.read_to_end(&mut data)?;
        tx.join().unwrap()?;
        Ok(data)
    })
}

#[test]
#[ignore = "needs POMDESK_DIST and POMDESK_BIN after release packaging"]
fn release_download() -> Result<()> {
    let dist = std::path::PathBuf::from(env::var_os("POMDESK_DIST").unwrap());
    let bin = std::path::PathBuf::from(env::var_os("POMDESK_BIN").unwrap());
    let publisher = bin.join("PomDesk.exe");
    let sums = serve(&fs::read(dist.join("SHA256SUMS.txt"))?)?;
    let mut assets = Vec::new();
    let version = env!("CARGO_PKG_VERSION");
    for installed in [true, false] {
        let name = &asset_name(version, installed);
        let sha = checksum(&sums, name)?;
        assets.push(serde_json::json!({"name": name, "digest": format!("sha256:{sha}")}));
    }
    let body = serde_json::to_vec(&serde_json::json!({
        "tag_name": format!("v{version}"), "draft": false, "prerelease": false, "assets": assets
    }))?;
    let body = serve(&body)?;
    for installed in [true, false] {
        let release: GithubRelease = serde_json::from_slice(&body)?;
        // An updater of this same version must not offer the candidate again.
        assert!(github(release, installed)?.is_none());
        let name = &asset_name(version, installed);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(name);
        let mut data = serve(&fs::read(dist.join(name))?)?;
        let sha = checksum(&sums, name)?;
        copy_package(&data[..], File::create_new(&path)?, &sha)?;
        if installed {
            assert!(crate::signature::verify(&path, &publisher).is_err());
        } else {
            fs::write(dir.path().join("SHA256SUMS.txt"), &sums)?;
            let pkg = crate::package::read_package(&path, "1.0.9", None)?;
            assert_eq!(pkg.version, version);
            let err = crate::package::verify_signed_payload(&path, "1.0.9", &publisher)
                .err()
                .expect("unsigned release should be rejected");
            assert!(err.to_string().contains("签名"), "{err:#}");
        }
        data[0] ^= 1;
        assert!(copy_package(&data[..], std::io::sink(), &sha).is_err());
        println!("Verified {name}, tamper rejection and unsigned rejection");
    }
    Ok(())
}
