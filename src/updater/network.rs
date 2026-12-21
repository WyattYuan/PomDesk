//! Fetch release metadata and stage a hash-checked download. The installer must
//! separately verify Authenticode and the publisher before executing any payload.
use crate::update_protocol::{filename, Release};
use anyhow::{bail, ensure, Context, Result};
use reqwest::blocking::{Client, Response};
use reqwest::{redirect, NoProxy, Proxy, StatusCode, Url};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpGetIEProxyConfigForCurrentUser, WinHttpGetProxyForUrl, WinHttpOpen,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_AUTOPROXY_CONFIG_URL,
    WINHTTP_AUTOPROXY_OPTIONS, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WINHTTP_PROXY_INFO,
};

const LATEST: &str = "https://api.github.com/repos/WyattYuan/PomDesk/releases/latest";
const DOWNLOAD: &str = "https://github.com/WyattYuan/PomDesk/releases/download";
const MANIFEST: &str = "POMDESK_UPDATE_MANIFEST";
const METADATA_TIMEOUT: Duration = Duration::from_secs(12);
const PACKAGE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_PACKAGE: u64 = 128 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    sha256: String,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}

fn https_proxy(list: &str) -> Option<&str> {
    let mut fallback = None;
    for entry in list.split([';', ' ']).filter(|s| !s.is_empty()) {
        match entry.split_once('=') {
            Some((scheme, value)) if scheme.eq_ignore_ascii_case("https") => return Some(value),
            None => fallback = Some(entry),
            _ => {}
        }
    }
    fallback
}

// SAFETY: p must be a WinHTTP-owned, GlobalAlloc-allocated string, used once.
unsafe fn take_string(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let value = String::from_utf16_lossy(unsafe { p.as_wide() });
    let _ = unsafe { GlobalFree(Some(HGLOBAL(p.0.cast()))) };
    value
}

fn system_proxy(url: &Url) -> Result<Option<Proxy>> {
    let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // Copy and free all three strings supplied by the Windows user profile.
    let (mut proxy, mut bypass, pac) = unsafe {
        WinHttpGetIEProxyConfigForCurrentUser(&mut config)?;
        (
            take_string(config.lpszProxy),
            take_string(config.lpszProxyBypass),
            take_string(config.lpszAutoConfigUrl),
        )
    };
    if !pac.is_empty() {
        let pac = HSTRING::from(pac);
        let target = HSTRING::from(url.as_str());
        let mut options = WINHTTP_AUTOPROXY_OPTIONS {
            dwFlags: WINHTTP_AUTOPROXY_CONFIG_URL,
            lpszAutoConfigUrl: PCWSTR(pac.as_ptr()),
            ..Default::default()
        };
        let mut result = WINHTTP_PROXY_INFO::default();
        // Both HSTRINGs live through the synchronous PAC lookup. Never forward
        // credentials to the PAC server. Close the session even on errors.
        unsafe {
            let session = WinHttpOpen(None, WINHTTP_ACCESS_TYPE_NO_PROXY, None, None, 0);
            ensure!(!session.is_null(), "无法初始化系统代理。");
            let resolved = WinHttpSetTimeouts(session, 5000, 5000, 5000, 5000)
                .and_then(|_| WinHttpGetProxyForUrl(session, &target, &mut options, &mut result));
            let _ = WinHttpCloseHandle(session);
            resolved.context("系统代理脚本解析失败。")?;
            proxy = take_string(result.lpszProxy);
            bypass = take_string(result.lpszProxyBypass);
        }
    }
    let Some(server) = https_proxy(&proxy) else {
        return Ok(None);
    };
    let exclusions = bypass
        .split(';')
        .map(|v| v.trim().trim_start_matches("*."))
        .collect::<Vec<_>>()
        .join(",");
    Ok(Some(
        Proxy::https(server)?.no_proxy(NoProxy::from_string(&exclusions)),
    ))
}

fn client(url: &Url) -> Result<Client> {
    // Keep the Windows user's proxy settings independent of the parent shell.
    let mut builder = Client::builder()
        .user_agent(concat!("PomDesk/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .use_native_tls()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8));
    if let Some(proxy) = system_proxy(url)? {
        builder = builder.proxy(proxy);
    }
    Ok(builder.build()?)
}

fn secure(url: &Url) -> bool {
    url.scheme() == "https"
        && url.domain().is_some()
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

fn asset_redirect(url: &Url) -> bool {
    secure(url) && url.domain() == Some("release-assets.githubusercontent.com")
}

fn fetch(mut url: Url, asset: bool, timeout: Duration) -> Result<Response> {
    ensure!(secure(&url), "无效的 HTTPS 更新地址。");
    let start = Instant::now();
    for hop in 0..=3 {
        let client = client(&url)?;
        let remaining = timeout
            .checked_sub(start.elapsed())
            .context("更新请求超时。")?;
        let response = client
            .get(url.clone())
            .timeout(remaining)
            .send()
            .map_err(|e| e.without_url())
            .context("无法连接更新源。")?;
        match response.status() {
            StatusCode::OK => return Ok(response),
            StatusCode::NOT_FOUND if url.as_str() == LATEST => return Ok(response),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::FORBIDDEN => {
                bail!("更新源限制访问，请稍后重试。")
            }
            status if status.is_redirection() && asset && hop < 3 => {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .context("更新地址缺少重定向目标。")?
                    .to_str()?;
                url = url.join(location)?;
                ensure!(asset_redirect(&url), "拒绝不受信任的更新重定向。");
            }
            status => bail!("更新源返回 {status}。"),
        }
    }
    bail!("更新重定向次数过多。")
}

fn metadata(response: Response, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    response.take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "更新清单过大。");
    Ok(data)
}

fn digest(value: &str) -> Result<String> {
    ensure!(
        value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "无效的 SHA-256 摘要。"
    );
    Ok(value.to_ascii_lowercase())
}

fn checksum(data: &[u8], name: &str) -> Result<String> {
    let mut matches = std::str::from_utf8(data)?.lines().filter_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name).then_some(hash)
    });
    let hash = matches.next().context("校验清单中缺少对应的更新包。")?;
    ensure!(matches.next().is_none(), "校验清单包含重复的更新包。");
    digest(hash)
}

fn newer(version: &str) -> Result<bool> {
    let candidate = super::version(version)?;
    ensure!(
        candidate.pre.is_empty() && candidate.build.is_empty(),
        "需要稳定版本号。"
    );
    super::newer(version, env!("CARGO_PKG_VERSION"))
}

fn legacy(data: &[u8], installed: bool) -> Result<Option<Release>> {
    let manifest: Manifest = serde_json::from_slice(data)?;
    let sha256 = digest(&manifest.sha256)?;
    Ok(newer(&manifest.version)?.then_some(Release {
        version: manifest.version,
        sha256,
        url: None,
        installed,
    }))
}

fn asset_name(version: &str, installed: bool) -> String {
    let suffix = if installed {
        "installer.exe"
    } else {
        "portable.zip"
    };
    format!("PomDesk-{version}-windows-x64-{suffix}")
}

fn github(release: GithubRelease, installed: bool) -> Result<Option<Release>> {
    let tag = release.tag_name;
    let version = tag.strip_prefix('v').unwrap_or(&tag);
    if release.draft || release.prerelease || !newer(version)? {
        return Ok(None);
    }
    let preferred = asset_name(version, installed);
    let find = |name: &str| release.assets.iter().find(|asset| asset.name == name);
    let asset = find(&preferred)
        .or_else(|| find(filename(installed)))
        .context("此版本未提供对应的更新包。")?;
    let name = &asset.name;
    // Construct canonical repository URLs instead of following arbitrary asset links.
    let sha256 = match &asset.digest {
        Some(hash) => digest(hash.strip_prefix("sha256:").context("不支持的摘要算法。")?)?,
        None => {
            ensure!(
                release.assets.iter().any(|a| a.name == "SHA256SUMS.txt"),
                "此版本缺少校验清单。"
            );
            let url = Url::parse(&format!("{DOWNLOAD}/{tag}/SHA256SUMS.txt"))?;
            let data = metadata(fetch(url, true, METADATA_TIMEOUT)?, 16 * 1024)?;
            checksum(&data, name)?
        }
    };
    Ok(Some(Release {
        version: version.to_owned(),
        sha256,
        url: Some(format!("{DOWNLOAD}/{tag}/{name}")),
        installed,
    }))
}

pub fn check(installed: bool) -> Result<Option<Release>> {
    if let Some(source) = env::var_os(MANIFEST).filter(|v| !v.is_empty()) {
        // The legacy manifest is explicitly configured and informational only.
        // No redirects or download URLs are accepted from this source.
        let url = Url::parse(source.to_str().context("无效的清单地址。")?)?;
        let data = metadata(fetch(url, false, METADATA_TIMEOUT)?, 16 * 1024)?;
        return legacy(&data, installed);
    }
    let response = fetch(Url::parse(LATEST)?, false, METADATA_TIMEOUT)?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    github(
        serde_json::from_slice(&metadata(response, 512 * 1024)?)?,
        installed,
    )
}

fn download_url(release: &Release) -> Result<Url> {
    ensure!(newer(&release.version)?, "更新包版本过低。");
    digest(&release.sha256)?;
    let url = release.url.as_deref().context("该更新源只提供版本信息。")?;
    let preferred = asset_name(&release.version, release.installed);
    ensure!(
        [preferred.as_str(), release.filename()].iter().any(|name| {
            ["v", ""]
                .iter()
                .any(|prefix| url == format!("{DOWNLOAD}/{prefix}{}/{name}", release.version))
        }),
        "拒绝不受信任的更新包地址。"
    );
    Ok(Url::parse(url)?)
}

fn copy_package(mut source: impl Read, mut output: impl Write, expected: &str) -> Result<()> {
    let mut buffer = [0; 32 * 1024];
    let mut hash = Sha256::new();
    let mut size = 0_u64;
    loop {
        let len = source.read(&mut buffer)?;
        if len == 0 {
            break;
        }
        size += len as u64;
        ensure!(size <= MAX_PACKAGE, "更新包过大。");
        hash.update(&buffer[..len]);
        output.write_all(&buffer[..len])?;
    }
    let bytes = hash.finalize();
    ensure!(
        size > 0
            && expected.len() == 64
            && expected.is_ascii()
            && bytes.iter().enumerate().all(|(i, byte)| {
                u8::from_str_radix(&expected[i * 2..i * 2 + 2], 16) == Ok(*byte)
            }),
        "更新包 SHA-256 校验失败。"
    );
    Ok(())
}

pub fn download(release: &Release, dest: &Path) -> Result<()> {
    let url = download_url(release)?;
    let response = fetch(url, true, PACKAGE_TIMEOUT)?;
    ensure!(
        response
            .content_length()
            .is_none_or(|size| size <= MAX_PACKAGE),
        "更新包过大。"
    );
    let mut file = File::create_new(dest)?;
    let result =
        copy_package(response, &mut file, &release.sha256).and_then(|_| Ok(file.sync_all()?));
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(dest);
    }
    result
}

#[cfg(test)]
#[path = "release_test.rs"]
mod release_test;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_is_informational_and_strict() {
        let hash = "aa".repeat(32);
        let raw = format!(r#"{{"version":"99.1.2","sha256":"{hash}"}}"#);
        let release = legacy(raw.as_bytes(), true).unwrap().unwrap();
        assert!(download_url(&release).is_err());
        for invalid in [
            raw.replace("99.1.2", "99.1.2-beta"),
            raw.replace("99.1.2", "99.1.2+meta"),
            raw.replace(&hash, "123"),
            raw.replace('{', r#"{"command":"run","#),
            raw.replace('{', r#"{"version":"99.1.3","#),
        ] {
            assert!(legacy(invalid.as_bytes(), false).is_err());
        }
    }

    #[test]
    fn github_selects_the_native_digest_for_each_edition() {
        let data = serde_json::json!({
            "tag_name": "v99.1.2",
            "prerelease": false,
            "draft": false,
            "assets": [
                {"name": "PomDesk-Setup-x64.exe", "digest": format!("sha256:{}", "ac".repeat(32))},
                {"name": "PomDesk-Windows-Portable-x64.zip", "digest": format!("sha256:{}", "bc".repeat(32))},
            ]
        });
        for (installed, expected) in [(true, "ac"), (false, "bc")] {
            let release = github(serde_json::from_value(data.clone()).unwrap(), installed)
                .unwrap()
                .unwrap();
            assert_eq!(release.sha256, expected.repeat(32));
            assert!(download_url(&release).is_ok());
        }
    }

    #[test]
    fn versioned_assets_take_precedence_and_must_match_the_tag() {
        for installed in [true, false] {
            let name = asset_name("99.1.2", installed);
            let mut data = serde_json::json!({
                "tag_name":"v99.1.2", "prerelease":false, "draft":false,
                "assets":[
                    {"name":filename(installed),"digest":format!("sha256:{}", "ab".repeat(32))},
                    {"name":name,"digest":format!("sha256:{}", "cd".repeat(32))}
                ]
            });
            let mut release = github(serde_json::from_value(data.clone()).unwrap(), installed)
                .unwrap()
                .unwrap();
            assert_eq!(release.sha256, "cd".repeat(32));
            assert_eq!(
                download_url(&release).unwrap().as_str(),
                format!("{DOWNLOAD}/v99.1.2/{name}")
            );
            release.url = Some(format!(
                "{DOWNLOAD}/v99.1.2/{}",
                asset_name("99.1.3", installed)
            ));
            assert!(download_url(&release).is_err());
            data["assets"].as_array_mut().unwrap().remove(0);
            data["tag_name"] = "v99.1.3".into();
            assert!(github(serde_json::from_value(data).unwrap(), installed).is_err());
        }
    }

    #[test]
    fn downloads_bound_to_version_repository_and_edition() {
        let mut release = Release {
            version: "99.1.2".into(),
            sha256: "ab".repeat(32),
            url: Some(format!(
                "{DOWNLOAD}/v99.1.2/PomDesk-Windows-Portable-x64.zip"
            )),
            installed: false,
        };
        assert!(download_url(&release).is_ok());
        release.installed = true;
        assert!(download_url(&release).is_err());
        release.url = Some(format!("{DOWNLOAD}/99.1.2/PomDesk-Setup-x64.exe"));
        assert!(download_url(&release).is_ok());
        release.version = "99.1.3".into();
        assert!(download_url(&release).is_err());
        release.url = Some(
            "https://github.com/other/PomDesk/releases/download/v99.1.3/PomDesk-Setup-x64.exe"
                .into(),
        );
        assert!(download_url(&release).is_err());
    }

    #[test]
    fn only_github_asset_cdn_accepts_redirects() {
        let cdn = "https://release-assets.githubusercontent.com/file?token=example";
        assert!(asset_redirect(&Url::parse(cdn).unwrap()));
        for invalid in [
            cdn.replace("https:", "http:"),
            cdn.replace(".com", ".com.other.test"),
            cdn.replace(".com", ".com:8443"),
            cdn.replace("https://", "https://user@"),
            format!("{cdn}#fragment"),
        ] {
            assert!(!asset_redirect(&Url::parse(&invalid).unwrap()));
        }
    }

    #[test]
    fn checksums_reject_ambiguity_and_changed_content() {
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let row = format!("{hash}  test.zip\r\n");
        assert_eq!(checksum(row.as_bytes(), "test.zip").unwrap(), hash);
        assert!(checksum(row.repeat(2).as_bytes(), "test.zip").is_err());
        assert!(checksum(row.as_bytes(), "setup.exe").is_err());
        copy_package(&b"abc"[..], std::io::sink(), hash).unwrap();
        assert!(copy_package(&b"abd"[..], std::io::sink(), hash).is_err());
    }

    #[test]
    fn proxy_selects_https_setting_only() {
        assert_eq!(https_proxy("http=one;https=two:443"), Some("two:443"));
        assert_eq!(https_proxy("proxy:8080"), Some("proxy:8080"));
        assert_eq!(https_proxy("http=one"), None);
    }
}
