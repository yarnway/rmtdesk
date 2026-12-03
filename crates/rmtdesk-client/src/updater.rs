use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use rmtdesk_ffi::http::{http_download_file, http_get_text};

use crate::i18n::{text, Language};

pub const GITHUB_REPO_URL: &str = "https://github.com/yarnway/rmtdesk";
pub const GITHUB_RELEASES_PAGE: &str = "https://github.com/yarnway/rmtdesk/releases";
const GITHUB_LATEST_API: &str = "https://api.github.com/repos/yarnway/rmtdesk/releases/latest";

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub notes: String,
    pub html_url: String,
    pub installer: Option<ReleaseInstaller>,
}

#[derive(Debug, Clone)]
pub struct ReleaseInstaller {
    url: String,
    file_name: String,
    sha256: [u8; 32],
}

impl ReleaseInstaller {
    pub fn verify(&self, path: &Path) -> io::Result<bool> {
        let mut hasher = Sha256::new();
        io::copy(&mut File::open(path)?, &mut hasher)?;
        let actual: [u8; 32] = hasher.finalize().into();
        Ok(actual == self.sha256)
    }
}

#[derive(Debug, Clone)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate {
        latest: String,
    },
    Available(ReleaseInfo),
    Downloading {
        info: ReleaseInfo,
        downloaded: u64,
        total: u64,
    },
    ReadyToInstall {
        info: ReleaseInfo,
        msi_path: PathBuf,
    },
    Error(UpdateError),
}

#[derive(Debug, Clone)]
pub enum UpdateError {
    ReleaseInfo(String),
    Network,
    MissingInstaller,
    Download,
    InstallerIntegrity,
}

impl UpdateError {
    pub fn message(&self, language: Language) -> String {
        match self {
            Self::ReleaseInfo(error) => text!(language, UpdateParseFailed, e = error),
            Self::Network => text!(language, UpdateServerUnavailable).into(),
            Self::MissingInstaller => text!(language, NoMsiForRelease).into(),
            Self::Download => text!(language, MsiDownloadFailed).into(),
            Self::InstallerIntegrity => text!(language, MsiIntegrityFailed).into(),
        }
    }
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

pub fn parse_semver(s: &str) -> Option<(u32, u32, u32)> {
    let clean = s.trim().trim_start_matches(['v', 'V']);
    let core = clean.split('-').next()?;
    let mut parts = core.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    let patch: u32 = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let cur_pre = current.trim().trim_start_matches(['v', 'V']).contains('-');
    let cand_pre = candidate
        .trim()
        .trim_start_matches(['v', 'V'])
        .contains('-');
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(c), Some(n)) if n > c => true,
        (Some(c), Some(n)) if n == c => cur_pre && !cand_pre,
        _ => false,
    }
}

fn is_trusted_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.contains('@') || authority.contains(':') {
        return false;
    }
    matches!(
        authority,
        "github.com"
            | "api.github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
    )
}

fn safe_msi_file_name(name: Option<&str>, version: &str) -> String {
    if let Some(raw) = name {
        if let Some(fname) = Path::new(raw).file_name().and_then(|s| s.to_str()) {
            if !fname.is_empty()
                && fname.len() <= 128
                && fname
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
                && fname.to_ascii_lowercase().ends_with(".msi")
            {
                return fname.to_string();
            }
        }
    }
    let clean_ver: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    format!("RMTDesk-{clean_ver}-x64.msi")
}

fn select_windows_msi(assets: &[GhAsset], windows7: bool) -> Option<&GhAsset> {
    assets.iter().find(|asset| {
        let name = asset.name.to_ascii_lowercase();
        name.ends_with(".msi") && name.ends_with("-win7-x64.msi") == windows7
    })
}

fn release_installer(asset: &GhAsset, tag: &str, version: &str) -> Option<ReleaseInstaller> {
    let file_name = safe_msi_file_name(Some(&asset.name), version);
    let expected_url = format!("{GITHUB_RELEASES_PAGE}/download/{tag}/{file_name}");
    if file_name != asset.name || asset.browser_download_url != expected_url {
        return None;
    }
    let digest = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut sha256 = [0; 32];
    for (i, byte) in sha256.iter_mut().enumerate() {
        *byte = u8::from_str_radix(digest.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(ReleaseInstaller {
        url: expected_url,
        file_name,
        sha256,
    })
}

pub fn spawn_check_update(
    state: Arc<Mutex<UpdateState>>,
    ctx: egui::Context,
    use_system_proxy: bool,
) {
    if let Ok(mut guard) = state.lock() {
        if matches!(
            *guard,
            UpdateState::Checking | UpdateState::Downloading { .. }
        ) {
            return;
        }
        *guard = UpdateState::Checking;
    }
    ctx.request_repaint();

    std::thread::spawn(move || {
        let current = env!("CARGO_PKG_VERSION");
        let ua = format!("RMTDesk/{current}");
        let result = match http_get_text(GITHUB_LATEST_API, &ua, use_system_proxy) {
            Ok(json) => match serde_json::from_str::<GhRelease>(&json) {
                Ok(rel) => {
                    let latest_clean = rel
                        .tag_name
                        .trim()
                        .trim_start_matches(['v', 'V'])
                        .to_string();
                    if is_newer_version(current, &latest_clean) {
                        let msi_asset = if cfg!(windows) {
                            select_windows_msi(&rel.assets, cfg!(target_vendor = "win7"))
                        } else {
                            None
                        };
                        let installer = msi_asset.and_then(|asset| {
                            release_installer(asset, &rel.tag_name, &latest_clean)
                        });
                        let html_url = if is_trusted_url(&rel.html_url) {
                            rel.html_url
                        } else {
                            GITHUB_RELEASES_PAGE.to_string()
                        };
                        UpdateState::Available(ReleaseInfo {
                            version: latest_clean,
                            notes: rel.body.trim().to_string(),
                            html_url,
                            installer,
                        })
                    } else {
                        UpdateState::UpToDate {
                            latest: latest_clean,
                        }
                    }
                }
                Err(e) => UpdateState::Error(UpdateError::ReleaseInfo(e.to_string())),
            },
            Err(rmtdesk_ffi::FfiError::NoFrame) => UpdateState::UpToDate {
                latest: current.to_string(),
            },
            Err(_) => UpdateState::Error(UpdateError::Network),
        };

        if let Ok(mut guard) = state.lock() {
            *guard = result;
        }
        ctx.request_repaint();
    });
}

pub fn spawn_download_update(
    info: ReleaseInfo,
    state: Arc<Mutex<UpdateState>>,
    ctx: egui::Context,
    use_system_proxy: bool,
) {
    let Some(installer) = info.installer.clone() else {
        if let Ok(mut guard) = state.lock() {
            if !matches!(
                *guard,
                UpdateState::Checking | UpdateState::Downloading { .. }
            ) {
                *guard = UpdateState::Error(UpdateError::MissingInstaller);
            }
        }
        ctx.request_repaint();
        return;
    };

    if let Ok(mut guard) = state.lock() {
        if matches!(
            *guard,
            UpdateState::Checking | UpdateState::Downloading { .. }
        ) {
            return;
        }
        *guard = UpdateState::Downloading {
            info: info.clone(),
            downloaded: 0,
            total: 0,
        };
    }
    ctx.request_repaint();

    std::thread::spawn(move || {
        let ua = format!("RMTDesk/{}", env!("CARGO_PKG_VERSION"));

        let state_prog = Arc::clone(&state);
        let info_prog = info.clone();
        let ctx_prog = ctx.clone();
        let last_emit = Mutex::new(None::<Instant>);

        let on_progress = move |downloaded, total| {
            let emit = {
                let mut guard = last_emit.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let done = total > 0 && downloaded >= total;
                let due =
                    guard.is_none_or(|prev| now.duration_since(prev) >= Duration::from_millis(100));
                if done || due {
                    *guard = Some(now);
                    true
                } else {
                    false
                }
            };
            if emit {
                if let Ok(mut guard) = state_prog.lock() {
                    *guard = UpdateState::Downloading {
                        info: info_prog.clone(),
                        downloaded,
                        total,
                    };
                }
                ctx_prog.request_repaint();
            }
        };

        let final_state = match (|| {
            let dir = tempfile::Builder::new()
                .prefix("RMTDesk-Update-")
                .tempdir()
                .map_err(|_| UpdateError::Download)?;
            let dest = dir.path().join(&installer.file_name);
            let part = dest.with_extension("msi.part");
            http_download_file(&installer.url, &ua, use_system_proxy, &part, on_progress)
                .map_err(|_| UpdateError::Download)?;
            if !matches!(installer.verify(&part), Ok(true)) {
                return Err(UpdateError::InstallerIntegrity);
            }
            std::fs::rename(&part, &dest).map_err(|_| UpdateError::Download)?;
            Ok(dir.keep().join(&installer.file_name))
        })() {
            Ok(msi_path) => UpdateState::ReadyToInstall { info, msi_path },
            Err(error) => UpdateState::Error(error),
        };

        if let Ok(mut guard) = state.lock() {
            *guard = final_state;
        }
        ctx.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert_eq!(parse_semver("v0.7.0"), Some((0, 7, 0)));
        assert_eq!(parse_semver("1.2.3-rc1"), Some((1, 2, 3)));
        assert!(is_newer_version("0.7.0", "v0.7.1"));
        assert!(is_newer_version("0.7.0", "0.8.0"));
        assert!(!is_newer_version("0.7.0", "v0.7.0"));
        assert!(!is_newer_version("0.7.0", "0.6.9"));
        assert!(is_newer_version("0.7.0-rc1", "0.7.0"));
        assert!(!is_newer_version("0.7.0", "0.7.0-rc1"));
    }

    #[test]
    fn selects_only_the_msi_for_the_installed_windows_variant() {
        let assets =
            ["RMTDesk-0.12.0-win7-x64.msi", "RMTDesk-0.12.0-x64.msi"].map(|name| GhAsset {
                name: name.into(),
                browser_download_url: String::new(),
                digest: None,
            });
        assert_eq!(
            select_windows_msi(&assets, true).unwrap().name,
            assets[0].name
        );
        assert_eq!(
            select_windows_msi(&assets, false).unwrap().name,
            assets[1].name
        );
        assert!(select_windows_msi(&assets[1..], true).is_none());
    }

    #[test]
    fn trusted_url_validation_accepts_github_and_rejects_others() {
        assert!(is_trusted_url(
            "https://github.com/yarnway/rmtdesk/releases/download/v0.20.0/RMTDesk-0.20.0-x64.msi"
        ));
        assert!(!is_trusted_url("http://github.com/yarnway/rmtdesk"));
        assert!(!is_trusted_url("https://evil.com/RMTDesk.msi"));
        assert!(!is_trusted_url("https://github.com@evil.com/RMTDesk.msi"));
        assert!(!is_trusted_url("https://github.com:8443/RMTDesk.msi"));
    }

    #[test]
    fn safe_msi_file_name_sanitizes_and_falls_back() {
        assert_eq!(safe_msi_file_name(Some("..\\..\\x.msi"), "0.20.0"), "x.msi");
        assert_eq!(
            safe_msi_file_name(Some("a b.msi"), "0.20.0"),
            "RMTDesk-0.20.0-x64.msi"
        );
        assert_eq!(
            safe_msi_file_name(Some("x.exe"), "0.20.0"),
            "RMTDesk-0.20.0-x64.msi"
        );
        assert_eq!(safe_msi_file_name(None, "0.20.0"), "RMTDesk-0.20.0-x64.msi");
    }

    #[test]
    fn installer_requires_the_repository_asset_and_matches_the_download() {
        let mut asset = GhAsset {
            name: "RMTDesk-1.0.0-x64.msi".into(),
            browser_download_url: format!(
                "{GITHUB_RELEASES_PAGE}/download/v1.0.0/RMTDesk-1.0.0-x64.msi"
            ),
            digest: None,
        };
        assert!(release_installer(&asset, "v1.0.0", "1.0.0").is_none());
        asset.digest =
            Some("sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into());
        assert!(release_installer(&asset, "v2.0.0", "2.0.0").is_none());
        let installer = release_installer(&asset, "v1.0.0", "1.0.0").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(&installer.file_name);
        std::fs::write(&path, b"abc").unwrap();
        assert!(installer.verify(&path).unwrap());
        std::fs::write(&path, b"abd").unwrap();
        assert!(!installer.verify(&path).unwrap());
    }
}
