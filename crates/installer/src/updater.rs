//! Self-update helper for `setup.exe` / `CrustSetup.exe`.
//!
//! Queries GitHub Releases for `estidley/crust` (supporting both public
//! releases and private-repo releases when `GITHUB_TOKEN` / `GH_TOKEN` is set),
//! downloads `CrustSetup.exe`, verifies its SHA-256 checksum against
//! `SHA256SUMS.txt` when published alongside the release, and hands off to the
//! downloaded installer for a seamless in-place upgrade.

use std::env;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const DEFAULT_UPDATE_REPO: &str = "estidley/crust";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Only trusted GitHub HTTPS endpoints may serve release metadata or binaries.
const TRUSTED_DOWNLOAD_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub setup_asset_url: String,
    pub checksums_asset_url: Option<String>,
    pub use_api_asset_download: bool,
}

/// Validates a GitHub `owner/repo` slug strictly to prevent URL path injection.
pub fn validate_repo(repo: &str) -> Result<(), String> {
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(format!(
            "Invalid --update-repo value {repo:?}: expected owner/repo"
        ));
    };
    let valid_part = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && !s.starts_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    if !valid_part(owner) || !valid_part(name) {
        return Err(format!(
            "Invalid --update-repo value {repo:?}: unsafe characters"
        ));
    }
    Ok(())
}

/// Validates that a download URL is HTTPS on an allowlisted GitHub host with no
/// credentials, whitespace, control characters, or option-injection prefixes.
pub fn validate_asset_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.len() > 2048 || url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err("Refusing unsafe download URL (control/whitespace characters)".to_owned());
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return Err(format!("Refusing non-HTTPS download URL: {url}"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return Err(format!(
            "Refusing download URL with non-standard authority: {url}"
        ));
    }
    let host = authority.to_ascii_lowercase();
    if !TRUSTED_DOWNLOAD_HOSTS
        .iter()
        .any(|allowed| *allowed == host)
    {
        return Err(format!("Refusing untrusted download host: {host}"));
    }
    Ok(())
}

fn constant_time_eq_ascii_ignore_case(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x.to_ascii_lowercase() ^ y.to_ascii_lowercase();
    }
    diff == 0
}

fn system_curl_exe() -> PathBuf {
    env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join(r"System32\curl.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\curl.exe"))
}

fn private_update_dir(tag: &str) -> PathBuf {
    let safe_tag: String = tag
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let base = env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("Crust").join("Temp"))
        .unwrap_or_else(env::temp_dir);
    base.join(format!("crust-update-{}-{safe_tag}", std::process::id()))
}

/// Checks GitHub Releases for the latest Crust release metadata.
pub fn fetch_latest_release(repo: &str) -> Result<ReleaseInfo, String> {
    validate_repo(repo)?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let token = auth_token();
    let json = curl_get_string(&url, token.as_deref(), "application/vnd.github+json")?;
    let info = parse_release_json(&json, token.is_some())?;
    validate_asset_url(&info.setup_asset_url)?;
    if let Some(sum_url) = &info.checksums_asset_url {
        validate_asset_url(sum_url)?;
    }
    Ok(info)
}

/// Downloads the latest `CrustSetup.exe`, requires and verifies its SHA-256
/// checksum against `SHA256SUMS.txt` (failing closed if missing or mismatched),
/// and returns the local private installer path.
pub fn download_and_verify(
    release: &ReleaseInfo,
    progress: impl Fn(&str, u32),
) -> Result<PathBuf, String> {
    validate_asset_url(&release.setup_asset_url)?;
    let sum_url = release.checksums_asset_url.as_deref().ok_or_else(|| {
        format!(
            "Refusing to install unverified update {}: release is missing SHA256SUMS.txt",
            release.tag
        )
    })?;
    validate_asset_url(sum_url)?;

    let token = auth_token();
    let dir = private_update_dir(&release.tag);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create temp update folder: {e}"))?;

    progress("Fetching release checksums...", 22);
    let accept = if release.use_api_asset_download {
        "application/octet-stream"
    } else {
        "*/*"
    };
    let sums = curl_get_string(sum_url, token.as_deref(), accept)?;
    let expected = parse_sha256sums(&sums, "CrustSetup.exe").ok_or_else(|| {
        format!(
            "Refusing to install unverified update {}: SHA256SUMS.txt has no CrustSetup.exe entry",
            release.tag
        )
    })?;

    let dest = dir.join("CrustSetup.exe");
    progress(&format!("Downloading Crust {}...", release.tag), 45);
    curl_download(&release.setup_asset_url, &dest, token.as_deref(), accept)?;

    progress("Verifying SHA-256 signature...", 82);
    let actual =
        sha256_file_hex(&dest).map_err(|e| format!("Could not hash downloaded installer: {e}"))?;
    if !constant_time_eq_ascii_ignore_case(&actual, &expected) {
        let _ = fs::remove_file(&dest);
        return Err(format!(
            "SHA-256 verification failed for CrustSetup.exe (expected {expected}, got {actual})"
        ));
    }

    Ok(dest)
}

/// Returns true if `candidate` represents a strictly newer semver than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let parse = |s: &str| -> Option<(u64, u64, u64)> {
        let trimmed = s.trim().trim_start_matches(['v', 'V']);
        let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().unwrap_or("0").parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        Some((major, minor, patch))
    };
    match (parse(current), parse(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => candidate.trim() != current.trim() && !candidate.trim().is_empty(),
    }
}

fn auth_token() -> Option<String> {
    env::var("GITHUB_TOKEN")
        .or_else(|_| env::var("GH_TOKEN"))
        .ok()
        .filter(|s| !s.trim().is_empty())
}

fn curl_base(token: Option<&str>, accept: &str) -> Command {
    let mut cmd = Command::new(system_curl_exe());
    cmd.args([
        "-fsSL",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--tlsv1.2",
        "--max-filesize",
        "536870912",
        "--retry",
        "2",
        "--connect-timeout",
        "15",
        "-H",
        "User-Agent: Crust-Updater",
        "-H",
        &format!("Accept: {accept}"),
    ]);
    if let Some(tok) = token {
        cmd.args(["-H", &format!("Authorization: Bearer {tok}")]);
    }
    cmd.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null());
    cmd
}

fn curl_get_string(url: &str, token: Option<&str>, accept: &str) -> Result<String, String> {
    validate_asset_url(url)?;
    let out = curl_base(token, accept)
        .args(["--", url])
        .output()
        .map_err(|e| format!("Failed to invoke curl.exe: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "Update check failed ({}): {}",
            out.status,
            stderr.trim()
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("Invalid UTF-8 in release metadata: {e}"))
}

fn curl_download(url: &str, dest: &Path, token: Option<&str>, accept: &str) -> Result<(), String> {
    validate_asset_url(url)?;
    let out = curl_base(token, accept)
        .arg("-o")
        .arg(dest)
        .args(["--", url])
        .output()
        .map_err(|e| format!("Failed to invoke curl.exe: {e}"))?;
    if !out.status.success() {
        let _ = fs::remove_file(dest);
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "Failed to download update ({}): {}",
            out.status,
            stderr.trim()
        ));
    }
    Ok(())
}

/// Minimal dependency-free parser for GitHub's `/releases/latest` JSON payload.
pub fn parse_release_json(json: &str, has_token: bool) -> Result<ReleaseInfo, String> {
    let tag = extract_json_string(json, "\"tag_name\"")
        .ok_or_else(|| "Release metadata is missing tag_name".to_owned())?;

    let assets_start = json
        .find("\"assets\"")
        .ok_or_else(|| "Release metadata is missing assets".to_owned())?;
    let arr_open = json[assets_start..]
        .find('[')
        .ok_or_else(|| "Release metadata assets is not an array".to_owned())?;
    let assets_slice = &json[assets_start + arr_open + 1..];

    let mut setup_url = None;
    let mut checksums_url = None;

    // Split top-level asset objects `{ ... }` inside `"assets": [ ... ]`.
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    let mut obj_start = None;
    for (idx, ch) in assets_slice.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            ']' if depth == 0 => break,
            '{' => {
                if depth == 0 {
                    obj_start = Some(idx);
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0
                    && let Some(start) = obj_start.take()
                {
                    let obj = &assets_slice[start..=idx];
                    if let Some(asset_name) = extract_json_string(obj, "\"name\"") {
                        // For private repos authenticated via Bearer token, GitHub requires
                        // downloading from the API asset `url` with `Accept: application/octet-stream`.
                        let dl_url = if has_token {
                            extract_json_string(obj, "\"url\"")
                                .or_else(|| extract_json_string(obj, "\"browser_download_url\""))
                        } else {
                            extract_json_string(obj, "\"browser_download_url\"")
                                .or_else(|| extract_json_string(obj, "\"url\""))
                        };
                        if let Some(url) = dl_url {
                            if asset_name.eq_ignore_ascii_case("CrustSetup.exe") {
                                setup_url = Some(url);
                            } else if asset_name.eq_ignore_ascii_case("SHA256SUMS.txt") {
                                checksums_url = Some(url);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let setup_asset_url =
        setup_url.ok_or_else(|| format!("Release {tag} has no CrustSetup.exe asset"))?;
    Ok(ReleaseInfo {
        tag,
        setup_asset_url,
        checksums_asset_url: checksums_url,
        use_api_asset_download: has_token,
    })
}

fn extract_json_string(haystack: &str, key: &str) -> Option<String> {
    let idx = haystack.find(key)?;
    let after_key = &haystack[idx + key.len()..];
    let colon = after_key.find(':')?;
    let after_colon = after_key[colon + 1..].trim_start();
    let rest = after_colon.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

pub fn parse_sha256sums(contents: &str, filename: &str) -> Option<String> {
    for line in contents.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
            && name.eq_ignore_ascii_case(filename)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Pure-Rust FIPS 180-4 SHA-256 (zero external crate dependencies).
pub fn sha256_file_hex(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finish_hex())
}

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for (k, word) in Self::K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(*k)
                .wrapping_add(*word);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    fn finish_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        if self.buf_len > 56 {
            let pad = [0u8; 64];
            self.update(&pad[..64 - self.buf_len]);
        }
        let zeros = 56 - self.buf_len;
        if zeros > 0 {
            let pad = [0u8; 56];
            self.update(&pad[..zeros]);
        }
        self.update(&bit_len.to_be_bytes());
        self.state.iter().map(|w| format!("{w:08x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions() {
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.1.9", "1.0.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
    }

    #[test]
    fn parses_github_release_assets() {
        let json = r#"{
            "tag_name": "v0.2.0",
            "assets": [
                {"url": "https://api.github.com/repos/a/b/releases/assets/1", "name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/a/b/releases/download/v0.2.0/SHA256SUMS.txt"},
                {"url": "https://api.github.com/repos/a/b/releases/assets/2", "name": "CrustSetup.exe", "browser_download_url": "https://github.com/a/b/releases/download/v0.2.0/CrustSetup.exe"}
            ]
        }"#;
        let pub_rel = parse_release_json(json, false).unwrap();
        assert_eq!(pub_rel.tag, "v0.2.0");
        assert!(pub_rel.setup_asset_url.ends_with("/CrustSetup.exe"));
        assert!(
            pub_rel
                .checksums_asset_url
                .as_deref()
                .unwrap()
                .ends_with("/SHA256SUMS.txt")
        );
        let priv_rel = parse_release_json(json, true).unwrap();
        assert!(priv_rel.setup_asset_url.ends_with("/assets/2"));
        assert!(priv_rel.use_api_asset_download);
    }

    #[test]
    fn computes_standard_sha256_vectors() {
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            h.finish_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let sums =
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  CrustSetup.exe\n";
        assert_eq!(
            parse_sha256sums(sums, "CrustSetup.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }

    #[test]
    fn rejects_untrusted_repos_urls_and_missing_checksums() {
        assert!(validate_repo("estidley/crust").is_ok());
        assert!(validate_repo("evil/repo/extra").is_err());
        assert!(validate_repo("../crust").is_err());
        assert!(validate_repo("estidley/crust?foo=bar").is_err());
        assert!(validate_repo("-flag/crust").is_err());

        assert!(
            validate_asset_url(
                "https://github.com/estidley/crust/releases/download/v0.1.0/CrustSetup.exe"
            )
            .is_ok()
        );
        assert!(
            validate_asset_url("https://api.github.com/repos/estidley/crust/releases/assets/1")
                .is_ok()
        );
        assert!(validate_asset_url("http://github.com/estidley/crust/CrustSetup.exe").is_err());
        assert!(validate_asset_url("https://evil.example/CrustSetup.exe").is_err());
        assert!(validate_asset_url("https://github.com@evil.example/CrustSetup.exe").is_err());
        assert!(validate_asset_url("https://github.com/a\nb").is_err());

        let missing_sums = ReleaseInfo {
            tag: "v9.9.9".to_owned(),
            setup_asset_url:
                "https://github.com/estidley/crust/releases/download/v9.9.9/CrustSetup.exe"
                    .to_owned(),
            checksums_asset_url: None,
            use_api_asset_download: false,
        };
        let err = download_and_verify(&missing_sums, |_, _| {}).unwrap_err();
        assert!(err.contains("SHA256SUMS.txt"), "unexpected err: {err}");
    }
}
