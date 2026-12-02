use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::Deserialize;

use rmtdesk_ffi::http::{http_download_file, http_get_text};

pub const GITHUB_REPO_URL: &str = "https://github.com/yarnway/rmtdesk";
pub const GITHUB_RELEASES_PAGE: &str = "https://github.com/yarnway/rmtdesk/releases";
const GITHUB_LATEST_API: &str = "https://api.github.com/repos/yarnway/rmtdesk/releases/latest";

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub notes: String,
    pub html_url: String,
    pub msi_url: Option<String>,
    pub msi_name: Option<String>,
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
    Error(String),
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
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
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => false,
    }
}

fn select_windows_msi(assets: &[GhAsset], windows7: bool) -> Option<&GhAsset> {
    assets.iter().find(|asset| {
        let name = asset.name.to_ascii_lowercase();
        name.ends_with(".msi") && name.ends_with("-win7-x64.msi") == windows7
    })
}

pub fn spawn_check_update(state: Arc<Mutex<UpdateState>>, ctx: egui::Context) {
    if let Ok(mut guard) = state.lock() {
        *guard = UpdateState::Checking;
    }
    ctx.request_repaint();

    std::thread::spawn(move || {
        let current = env!("CARGO_PKG_VERSION");
        let ua = format!("RMTDesk/{current}");
        let result = match http_get_text(GITHUB_LATEST_API, &ua) {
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
                        UpdateState::Available(ReleaseInfo {
                            version: latest_clean,
                            notes: rel.body.trim().to_string(),
                            html_url: rel.html_url,
                            msi_url: msi_asset.map(|a| a.browser_download_url.clone()),
                            msi_name: msi_asset.map(|a| a.name.clone()),
                        })
                    } else {
                        UpdateState::UpToDate {
                            latest: latest_clean,
                        }
                    }
                }
                Err(e) => UpdateState::Error(format!("解析版本信息失败: {e}")),
            },
            Err(rmtdesk_ffi::FfiError::NoFrame) => UpdateState::UpToDate {
                latest: current.to_string(),
            },
            Err(_) => UpdateState::Error("无法连接 GitHub 更新服务器，请检查网络或代理设置".into()),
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
) {
    let Some(url) = info.msi_url.clone() else {
        if let Ok(mut guard) = state.lock() {
            *guard = UpdateState::Error(
                "该版本未提供 Windows MSI 安装包，请前往 GitHub 手动下载".into(),
            );
        }
        ctx.request_repaint();
        return;
    };

    if let Ok(mut guard) = state.lock() {
        *guard = UpdateState::Downloading {
            info: info.clone(),
            downloaded: 0,
            total: 0,
        };
    }
    ctx.request_repaint();

    std::thread::spawn(move || {
        let dir = std::env::temp_dir().join("RMTDesk-Update");
        let _ = std::fs::create_dir_all(&dir);
        let fname = info
            .msi_name
            .clone()
            .unwrap_or_else(|| format!("RMTDesk-{}-x64.msi", info.version));
        let dest = dir.join(fname);
        let ua = format!("RMTDesk/{}", env!("CARGO_PKG_VERSION"));

        let state_prog = Arc::clone(&state);
        let info_prog = info.clone();
        let ctx_prog = ctx.clone();

        let outcome = http_download_file(&url, &ua, &dest, move |downloaded, total| {
            if let Ok(mut guard) = state_prog.lock() {
                *guard = UpdateState::Downloading {
                    info: info_prog.clone(),
                    downloaded,
                    total,
                };
            }
            ctx_prog.request_repaint();
        });

        let final_state = match outcome {
            Ok(()) => UpdateState::ReadyToInstall {
                info,
                msi_path: dest,
            },
            Err(_) => {
                let _ = std::fs::remove_file(&dest);
                UpdateState::Error("下载安装包失败，请检查网络后重试".into())
            }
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
    }

    #[test]
    fn selects_only_the_msi_for_the_installed_windows_variant() {
        let assets =
            ["RMTDesk-0.12.0-win7-x64.msi", "RMTDesk-0.12.0-x64.msi"].map(|name| GhAsset {
                name: name.into(),
                browser_download_url: String::new(),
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
}
