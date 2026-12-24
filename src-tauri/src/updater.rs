use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/ruxy1212/agy-pop/releases/latest";

static UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    pub release_url: String,
    pub windows_asset_url: Option<String>,
}

pub fn parse_version(raw: &str) -> Vec<u64> {
    raw.trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .map(|part| {
            part.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect()
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    let l = parse_version(latest);
    let c = parse_version(current);
    let max_len = l.len().max(c.len());
    for i in 0..max_len {
        let lv = l.get(i).copied().unwrap_or(0);
        let cv = c.get(i).copied().unwrap_or(0);
        if lv > cv {
            return true;
        }
        if lv < cv {
            return false;
        }
    }
    false
}

pub fn parse_latest_release_json(json_str: &str, current_version: &str) -> Option<UpdateInfo> {
    let value: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let tag = value.get("tag_name")?.as_str()?;
    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    if version.is_empty() || !is_newer_version(&version, current_version) {
        return None;
    }

    let release_url = value
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("https://github.com/ruxy1212/agy-pop/releases/tag/{tag}"));

    let windows_asset_url = value
        .get("assets")
        .and_then(|v| v.as_array())
        .and_then(|assets| {
            assets.iter().find_map(|asset| {
                let name = asset.get("name")?.as_str()?.to_ascii_lowercase();
                if name.ends_with("-setup.exe") {
                    asset
                        .get("browser_download_url")
                        .and_then(|u| u.as_str())
                        .map(|s| s.to_string())
                } else {
                    None
                }
            })
        });

    Some(UpdateInfo {
        version,
        release_url,
        windows_asset_url,
    })
}

fn curl_bin() -> &'static str {
    if cfg!(windows) {
        "curl.exe"
    } else {
        "curl"
    }
}

/// Checks GitHub Releases for a newer version than the running binary.
pub fn check_for_update() -> Option<UpdateInfo> {
    let output = Command::new(curl_bin())
        .args([
            "-fsSL",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: agy-pop",
            "--max-time",
            "10",
            LATEST_RELEASE_URL,
        ])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let body = String::from_utf8(output.stdout).ok()?;
    parse_latest_release_json(&body, env!("CARGO_PKG_VERSION"))
}

pub fn tray_update_label(info: &UpdateInfo) -> String {
    if cfg!(windows) {
        format!("Update to v{}", info.version)
    } else {
        format!("Open v{} Release Page", info.version)
    }
}

/// Starts the OS-appropriate update flow in a background thread.
/// Safe to call from both the bottom pill button and the tray menu item.
pub fn start_update(app: AppHandle, info: UpdateInfo) {
    if UPDATE_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        return;
    }

    std::thread::spawn(move || {
        let result = apply_update(&app, &info);
        if result.is_err() {
            UPDATE_IN_PROGRESS.store(false, Ordering::SeqCst);
        }
    });
}

fn apply_update(app: &AppHandle, info: &UpdateInfo) -> Result<(), String> {
    #[cfg(windows)]
    {
        if let Some(ref asset_url) = info.windows_asset_url {
            let dest = std::env::temp_dir().join(format!("agy-pop-{}-setup.exe", info.version));
            let status = Command::new("curl.exe")
                .args([
                    "-fSL",
                    "--max-time",
                    "120",
                    "-o",
                    &dest.to_string_lossy(),
                    asset_url,
                ])
                .status()
                .map_err(|e| format!("Failed to invoke curl.exe: {e}"))?;

            if !status.success() {
                return Err("Installer download failed".into());
            }

            Command::new(&dest)
                .args(["/P", "/UPDATE", "/R"])
                .spawn()
                .map_err(|e| format!("Failed to launch installer: {e}"))?;

            // Small pause lets the spawned installer initialize before exiting.
            std::thread::sleep(Duration::from_millis(150));
            app.exit(0);
            return Ok(());
        }
    }

    // macOS/other (or Windows fallback if no setup asset was attached): open release page.
    app.opener()
        .open_url(&info.release_url, None::<&str>)
        .map_err(|e| format!("Failed to open release page: {e}"))?;
    UPDATE_IN_PROGRESS.store(false, Ordering::SeqCst);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_handles_v_prefix_and_segments() {
        assert!(is_newer_version("v1.5.0", "1.4.0"));
        assert!(is_newer_version("1.5.1", "1.5.0"));
        assert!(is_newer_version("2.0", "1.9.9"));
        assert!(!is_newer_version("v1.4.0", "1.4.0"));
        assert!(!is_newer_version("1.3.9", "1.4.0"));
    }

    #[test]
    fn parses_latest_release_json_and_picks_setup_exe() {
        let json = r#"{
            "tag_name": "v1.5.0",
            "html_url": "https://github.com/ruxy1212/agy-pop/releases/tag/v1.5.0",
            "assets": [
                {
                    "name": "agy-pop_1.5.0_universal.dmg",
                    "browser_download_url": "https://example.com/agy-pop.dmg"
                },
                {
                    "name": "agy-pop_1.5.0_x64-setup.exe",
                    "browser_download_url": "https://example.com/agy-pop-setup.exe"
                }
            ]
        }"#;

        let info = parse_latest_release_json(json, "1.4.0").expect("should detect update");
        assert_eq!(info.version, "1.5.0");
        assert_eq!(
            info.windows_asset_url.as_deref(),
            Some("https://example.com/agy-pop-setup.exe")
        );

        assert!(parse_latest_release_json(json, "1.5.0").is_none());
        assert!(parse_latest_release_json(json, "2.0.0").is_none());
    }
}
