//! Safe, read-only release update checker backed by GitHub Releases.
//!
//! Never downloads or executes code automatically without explicit user action
//! and cryptographic verification. All URLs are strictly restricted to HTTPS
//! on github.com for the Cirro repository.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;

pub const REPO: &str = "LuckyJadhav2808/Cirro";
const API_URL: &str = "https://api.github.com/repos/LuckyJadhav2808/Cirro/releases/latest";
const ALLOWED_URL_PREFIX: &str = "https://github.com/LuckyJadhav2808/Cirro/releases/";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_UPDATE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// Parse `v1.2.3`, `1.2.3`, or `v1.2.3+1` (strips optional build metadata).
    /// Rejects non-semver tags and pre-release suffixes for stable update checks.
    pub fn parse_stable(raw: &str) -> Option<Self> {
        let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let core = s.split('+').next()?.trim();
        if core.contains('-') {
            return None;
        }
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LatestRelease {
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub update_available: bool,
    pub current_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

pub fn is_allowed_release_url(url: &str) -> bool {
    url.starts_with(ALLOWED_URL_PREFIX)
}

pub fn normalize_sha256(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix("sha256:").unwrap_or(trimmed).trim();
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

/// Constant-style lowercase SHA-256 verification for downloaded update bytes.
pub fn verify_sha256(bytes: &[u8], expected: &str) -> bool {
    let Some(want) = normalize_sha256(expected) else {
        return false;
    };
    let got = data_encoding::HEXLOWER.encode(&Sha256::digest(bytes));
    got == want
}

pub fn select_release_asset<'a>(
    assets: &'a [ReleaseAsset],
    platform: &str,
) -> Option<&'a ReleaseAsset> {
    let matcher: fn(&str) -> bool = match platform.to_ascii_lowercase().as_str() {
        "windows" => |n| n.contains("windows") && n.ends_with(".zip"),
        "linux" => |n| n.contains("linux") && n.ends_with(".tar.gz"),
        "macos" => |n| n.contains("macos") && n.ends_with(".zip"),
        "android" => |n| n.contains("android") && n.ends_with(".apk"),
        _ => return None,
    };
    assets.iter().find(|a| {
        let lower = a.name.to_ascii_lowercase();
        matcher(&lower) && is_allowed_release_url(&a.browser_download_url)
    })
}

pub fn evaluate_release(current: &str, platform: &str, release: &LatestRelease) -> UpdateInfo {
    let base = UpdateInfo {
        update_available: false,
        current_version: current.to_string(),
        latest_version: None,
        release_url: None,
        asset_name: None,
        download_url: None,
        sha256: None,
        notes: None,
        reason: None,
    };
    if release.draft || release.prerelease {
        return UpdateInfo {
            reason: Some("no_stable_release".into()),
            ..base
        };
    }
    let Some(cur_ver) = Version::parse_stable(current) else {
        return UpdateInfo {
            reason: Some("invalid_current_version".into()),
            ..base
        };
    };
    let Some(lat_ver) = Version::parse_stable(&release.tag_name) else {
        return UpdateInfo {
            reason: Some("invalid_latest_version".into()),
            ..base
        };
    };
    if lat_ver <= cur_ver {
        return UpdateInfo {
            latest_version: Some(release.tag_name.clone()),
            reason: Some("up_to_date".into()),
            ..base
        };
    }
    let asset = select_release_asset(&release.assets, platform);
    let release_url = is_allowed_release_url(&release.html_url).then(|| release.html_url.clone());
    let notes = {
        let trimmed = release.body.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.chars().take(1200).collect())
        }
    };
    UpdateInfo {
        update_available: true,
        current_version: current.to_string(),
        latest_version: Some(release.tag_name.clone()),
        release_url,
        asset_name: asset.map(|a| a.name.clone()),
        download_url: asset.map(|a| a.browser_download_url.clone()),
        sha256: asset
            .and_then(|a| a.digest.as_deref())
            .and_then(normalize_sha256),
        notes,
        reason: None,
    }
}

/// Parse a standard `sha256sum` text file and return the digest for `asset_name`.
pub fn parse_sha256sums(content: &str, asset_name: &str) -> Option<String> {
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(name) = parts.next() else { continue };
        let clean = name.trim_start_matches('*');
        if clean == asset_name {
            return normalize_sha256(hash);
        }
    }
    None
}

/// Download a verified release artifact into `dest_dir` atomically.
///
/// Refuses untrusted URLs, caps maximum size, computes SHA-256 while streaming,
/// removes the `.part` file on any error or checksum mismatch, and renames into
/// place only after verification succeeds.
pub async fn download_update(
    url: &str,
    asset_name: &str,
    expected_sha256: Option<&str>,
    dest_dir: &std::path::Path,
) -> Result<(std::path::PathBuf, String, bool)> {
    use tokio::io::AsyncWriteExt;

    if !is_allowed_release_url(url) {
        return Err(Error::Invalid("untrusted update download URL".into()));
    }
    if let Some(exp) = expected_sha256
        && normalize_sha256(exp).is_none()
    {
        return Err(Error::Invalid("invalid expected SHA-256 digest".into()));
    }
    let safe_name = crate::names::sanitize(asset_name);
    if safe_name.is_empty() || safe_name == "." || safe_name == ".." {
        return Err(Error::Invalid("invalid update asset name".into()));
    }
    std::fs::create_dir_all(dest_dir)?;
    let final_path = dest_dir.join(&safe_name);
    let part_path = dest_dir.join(format!("{safe_name}.part"));

    let outcome: Result<(String, bool)> = async {
        let client = reqwest::Client::builder()
            .timeout(DOWNLOAD_TIMEOUT)
            .https_only(true)
            .user_agent("Cirro-Updater")
            .build()
            .map_err(|e| Error::Network(e.to_string()))?;

        let mut response = client
            .get(url)
            .send()
            .await
            .map_err(|e| Error::Network(e.to_string()))?;
        if !response.status().is_success() {
            return Err(Error::Network(format!(
                "download failed with status {}",
                response.status()
            )));
        }
        if let Some(len) = response.content_length()
            && len > MAX_UPDATE_BYTES
        {
            return Err(Error::Invalid("update file exceeds size limit".into()));
        }

        let mut file = tokio::fs::File::create(&part_path).await?;
        let mut hasher = Sha256::new();
        let mut written = 0u64;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| Error::Network(e.to_string()))?
        {
            written += chunk.len() as u64;
            if written > MAX_UPDATE_BYTES {
                return Err(Error::Invalid("update file exceeds size limit".into()));
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file);

        let actual = data_encoding::HEXLOWER.encode(&hasher.finalize());
        let verified = if let Some(exp) = expected_sha256.and_then(normalize_sha256) {
            if actual != exp {
                return Err(Error::Corrupt(
                    "Update checksum mismatch; download discarded".into(),
                ));
            }
            true
        } else {
            false
        };
        Ok((actual, verified))
    }
    .await;

    match outcome {
        Ok((actual, verified)) => {
            std::fs::rename(&part_path, &final_path)?;
            Ok((final_path, actual, verified))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part_path);
            Err(e)
        }
    }
}

/// Build a PowerShell script that waits for `exe_name` to exit, extracts the
/// verified `.zip` into `target_dir`, relaunches the app, and removes itself.
pub fn windows_update_script(
    zip_path: &std::path::Path,
    target_dir: &std::path::Path,
    exe_name: &str,
) -> String {
    let esc = |s: &str| s.replace('\'', "''");
    let zip = esc(&zip_path.to_string_lossy());
    let dest = esc(&target_dir.to_string_lossy());
    let exe = esc(exe_name);
    let stem = exe_name.strip_suffix(".exe").unwrap_or(exe_name);
    let proc_name = esc(stem);
    format!(
        r#"$ErrorActionPreference = 'Stop'
$zip = '{zip}'
$dest = '{dest}'
$exe = Join-Path $dest '{exe}'
for ($i = 0; $i -lt 30; $i++) {{
    if (-not (Get-Process -Name '{proc_name}' -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 500
}}
$tmp = Join-Path $env:TEMP ('cirro-update-' + [guid]::NewGuid().ToString('N'))
try {{
    Expand-Archive -LiteralPath $zip -DestinationPath $tmp -Force
    $src = $tmp
    if (-not (Test-Path (Join-Path $tmp '{exe}'))) {{
        $found = Get-ChildItem -LiteralPath $tmp -Recurse -Filter '{exe}' | Select-Object -First 1
        if ($found) {{ $src = $found.DirectoryName }}
    }}
    Copy-Item -Path (Join-Path $src '*') -Destination $dest -Recurse -Force
    if (Test-Path $exe) {{
        Start-Process -FilePath $exe -WorkingDirectory $dest
    }}
}} finally {{
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force -ErrorAction SilentlyContinue
}}
"#
    )
}

/// Launch a detached PowerShell updater on Windows so the running `.exe` can exit
/// and be replaced safely in its current directory (C:, D:, Desktop, etc.).
pub fn spawn_windows_update(
    zip_path: &std::path::Path,
    target_dir: &std::path::Path,
    exe_name: &str,
) -> Result<()> {
    if !zip_path.exists() {
        return Err(Error::NotFound("downloaded update archive".into()));
    }
    if !target_dir.is_dir() {
        return Err(Error::Invalid("invalid install directory".into()));
    }
    #[cfg(windows)]
    {
        let script = windows_update_script(zip_path, target_dir, exe_name);
        let script_path =
            std::env::temp_dir().join(format!("cirro-apply-{}.ps1", crate::crypto::random_id()));
        std::fs::write(&script_path, script)?;
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&script_path)
            .spawn()?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (zip_path, target_dir, exe_name);
        Err(Error::Invalid(
            "In-place restart updater is only available on Windows".into(),
        ))
    }
}

pub async fn check_for_update(current_version: &str, platform: &str) -> Result<UpdateInfo> {
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .https_only(true)
        .user_agent(format!("Cirro-Updater/{current_version}"))
        .build()
        .map_err(|e| Error::Network(e.to_string()))?;

    let response = client
        .get(API_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| Error::Network(e.to_string()))?;

    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(UpdateInfo {
            update_available: false,
            current_version: current_version.to_string(),
            latest_version: None,
            release_url: None,
            asset_name: None,
            download_url: None,
            sha256: None,
            notes: None,
            reason: Some("no_releases".into()),
        });
    }
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
        || response.status() == reqwest::StatusCode::FORBIDDEN
    {
        return Ok(UpdateInfo {
            update_available: false,
            current_version: current_version.to_string(),
            latest_version: None,
            release_url: None,
            asset_name: None,
            download_url: None,
            sha256: None,
            notes: None,
            reason: Some("rate_limited".into()),
        });
    }
    if !response.status().is_success() {
        return Err(Error::Network(format!(
            "update check failed with status {}",
            response.status()
        )));
    }
    let release: LatestRelease = response
        .json()
        .await
        .map_err(|e| Error::Corrupt(format!("invalid release metadata: {e}")))?;
    Ok(evaluate_release(current_version, platform, &release))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_release(tag: &str) -> LatestRelease {
        LatestRelease {
            tag_name: tag.into(),
            html_url: "https://github.com/LuckyJadhav2808/Cirro/releases/tag/v1.1.0".into(),
            body: "Bug fixes and performance improvements.".into(),
            prerelease: false,
            draft: false,
            assets: vec![
                ReleaseAsset {
                    name: "cirro-v1.1.0-windows-x64.zip".into(),
                    browser_download_url:
                        "https://github.com/LuckyJadhav2808/Cirro/releases/download/v1.1.0/cirro-v1.1.0-windows-x64.zip"
                            .into(),
                    size: 100,
                    digest: Some(
                        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                            .into(),
                    ),
                },
                ReleaseAsset {
                    name: "cirro-v1.1.0-android.apk".into(),
                    browser_download_url: "https://evil.example/fake.apk".into(),
                    size: 100,
                    digest: None,
                },
                ReleaseAsset {
                    name: "cirro-v1.1.0-linux-x64.tar.gz".into(),
                    browser_download_url:
                        "https://github.com/LuckyJadhav2808/Cirro/releases/download/v1.1.0/cirro-v1.1.0-linux-x64.tar.gz"
                            .into(),
                    size: 100,
                    digest: None,
                },
            ],
        }
    }

    #[test]
    fn parses_stable_semver_and_rejects_prerelease_or_garbage() {
        assert_eq!(
            Version::parse_stable("v1.2.3+4"),
            Some(Version {
                major: 1,
                minor: 2,
                patch: 3
            })
        );
        assert_eq!(
            Version::parse_stable("2.0.0"),
            Some(Version {
                major: 2,
                minor: 0,
                patch: 0
            })
        );
        assert_eq!(Version::parse_stable("v1.2.3-beta.1"), None);
        assert_eq!(Version::parse_stable("1.2"), None);
        assert_eq!(Version::parse_stable("latest"), None);
    }

    #[test]
    fn reports_update_with_matching_trusted_asset_and_sha256() {
        let info = evaluate_release("1.0.0", "windows", &sample_release("v1.1.0"));
        assert!(info.update_available);
        assert_eq!(info.latest_version.as_deref(), Some("v1.1.0"));
        assert_eq!(
            info.asset_name.as_deref(),
            Some("cirro-v1.1.0-windows-x64.zip")
        );
        assert_eq!(
            info.sha256.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }

    #[test]
    fn rejects_untrusted_download_urls() {
        let info = evaluate_release("1.0.0", "android", &sample_release("v1.1.0"));
        assert!(info.update_available);
        assert!(info.download_url.is_none());
        assert!(info.asset_name.is_none());
    }

    #[test]
    fn reports_up_to_date_and_skips_prereleases() {
        let up = evaluate_release("1.1.0", "linux", &sample_release("v1.1.0"));
        assert!(!up.update_available);
        assert_eq!(up.reason.as_deref(), Some("up_to_date"));

        let mut pre = sample_release("v2.0.0");
        pre.prerelease = true;
        let info = evaluate_release("1.0.0", "linux", &pre);
        assert!(!info.update_available);
        assert_eq!(info.reason.as_deref(), Some("no_stable_release"));
    }

    #[test]
    fn verifies_sha256_correctly() {
        let expected = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(verify_sha256(b"hello", expected));
        assert!(verify_sha256(b"hello", &format!("sha256:{expected}")));
        assert!(!verify_sha256(b"hello!", expected));
        assert!(!verify_sha256(b"hello", "not-a-hash"));
    }

    #[test]
    fn parses_sha256sums_file() {
        let hash = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let text = format!("{hash}  cirro-v1.0.2-android.apk\n0000  other.zip\n");
        assert_eq!(
            parse_sha256sums(&text, "cirro-v1.0.2-android.apk").as_deref(),
            Some(hash)
        );
        assert_eq!(parse_sha256sums(&text, "missing.apk"), None);
    }

    #[tokio::test]
    async fn download_update_rejects_untrusted_url_and_bad_digest() {
        let dir = std::env::temp_dir().join(format!("cirro-upd-{}", crate::crypto::random_id()));
        let bad_url = download_update("https://evil.example/app.apk", "app.apk", None, &dir).await;
        assert!(bad_url.is_err());

        let bad_sha = download_update(
            "https://github.com/LuckyJadhav2808/Cirro/releases/download/v1.0.2/cirro.apk",
            "cirro.apk",
            Some("not-valid-hex"),
            &dir,
        )
        .await;
        assert!(bad_sha.is_err());
        assert!(!dir.exists());
    }

    #[test]
    fn windows_update_script_escapes_paths_and_restarts_exe() {
        let script = windows_update_script(
            std::path::Path::new(r"C:\Users\o'brien\Downloads\cirro.zip"),
            std::path::Path::new(r"D:\My Apps\Cirro"),
            "cirro.exe",
        );
        assert!(script.contains("C:\\Users\\o''brien\\Downloads\\cirro.zip"));
        assert!(script.contains("D:\\My Apps\\Cirro"));
        assert!(script.contains("Expand-Archive -LiteralPath $zip"));
        assert!(script.contains("Get-ChildItem -LiteralPath $tmp -Recurse -Filter 'cirro.exe'"));
        assert!(script.contains("Get-Process -Name 'cirro'"));
        assert!(script.contains("Start-Process -FilePath $exe"));
    }
}
