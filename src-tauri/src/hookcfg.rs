use serde_json::{json, Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Named hook group owned by `agy-pop` in `~/.gemini/config/hooks.json`.
pub const GROUP: &str = "agy-pop";

/// Hook timeout configured in `hooks.json` for `PreToolUse` (comfortably above 540s hold).
pub const PRE_TOOL_TIMEOUT_SECS: u64 = 600;
/// Hook timeout configured in `hooks.json` for `Stop`.
pub const STOP_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    pub hooks_path: PathBuf,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookStatus {
    pub hooks_path: PathBuf,
    pub installed: bool,
    pub up_to_date: bool,
}

/// Resolve `~/.gemini/config/hooks.json`.
pub fn hooks_json_path() -> io::Result<PathBuf> {
    let home = home_dir().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "could not determine home directory")
    })?;
    Ok(home.join(".gemini").join("config").join("hooks.json"))
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    if let Ok(p) = std::env::var("USERPROFILE")
        && !p.trim().is_empty()
    {
        return Some(PathBuf::from(p));
    }
    if let Ok(p) = std::env::var("HOME")
        && !p.trim().is_empty()
    {
        return Some(PathBuf::from(p));
    }
    None
}

/// Resolve the `agy-pop-hook` executable path next to the current binary.
pub fn hook_exe_path() -> io::Result<PathBuf> {
    let cur = std::env::current_exe()?;
    let name = if cfg!(windows) {
        "agy-pop-hook.exe"
    } else {
        "agy-pop-hook"
    };
    if cur
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case(name))
        .unwrap_or(false)
    {
        return Ok(cur);
    }
    let sibling = cur
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "executable has no parent dir"))?
        .join(name);
    Ok(sibling)
}

fn format_hook_command(exe: &Path, event: &str) -> String {
    let exe_str = exe.to_string_lossy();
    if exe_str.contains(' ') {
        format!("\"{exe_str}\" {event}")
    } else {
        format!("{exe_str} {event}")
    }
}

fn build_group_value(exe: &Path) -> Value {
    json!({
        "PreToolUse": [
            {
                "matcher": "*",
                "hooks": [
                    {
                        "type": "command",
                        "command": format_hook_command(exe, "PreToolUse"),
                        "timeout": PRE_TOOL_TIMEOUT_SECS
                    }
                ]
            }
        ],
        "Stop": [
            {
                "type": "command",
                "command": format_hook_command(exe, "Stop"),
                "timeout": STOP_TIMEOUT_SECS
            }
        ]
    })
}

fn read_existing_object(hooks_path: &Path) -> io::Result<(Map<String, Value>, bool)> {
    if !hooks_path.exists() {
        return Ok((Map::new(), false));
    }
    let raw = fs::read_to_string(hooks_path)?;
    if raw.trim().is_empty() {
        return Ok((Map::new(), true));
    }
    let val: Value = serde_json::from_str(&raw).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("refusing to modify invalid JSON in {}: {e}", hooks_path.display()),
        )
    })?;
    let obj = val.as_object().cloned().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("refusing to modify {}: top-level JSON must be an object", hooks_path.display()),
        )
    })?;
    Ok((obj, true))
}

fn ensure_one_time_backup(hooks_path: &Path) -> io::Result<()> {
    if !hooks_path.exists() {
        return Ok(());
    }
    let backup = hooks_path.with_extension("json.bak");
    if !backup.exists() {
        fs::copy(hooks_path, &backup)?;
    }
    Ok(())
}

fn write_atomic_json(hooks_path: &Path, obj: &Map<String, Value>) -> io::Result<()> {
    if let Some(parent) = hooks_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = hooks_path.with_extension("json.tmp");
    let mut formatted = serde_json::to_string_pretty(&Value::Object(obj.clone()))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    formatted.push('\n');
    fs::write(&tmp, formatted)?;
    fs::rename(&tmp, hooks_path)?;
    Ok(())
}

/// Install only the `agy-pop` hook group, preserving all other groups and creating a one-time backup.
pub fn install_at(hooks_path: &Path, hook_exe: &Path) -> io::Result<InstallReport> {
    let (mut root, existed) = read_existing_object(hooks_path)?;
    let desired = build_group_value(hook_exe);

    if root.get(GROUP) == Some(&desired) {
        return Ok(InstallReport {
            hooks_path: hooks_path.to_path_buf(),
            changed: false,
        });
    }

    if existed {
        ensure_one_time_backup(hooks_path)?;
    }
    root.insert(GROUP.to_string(), desired);
    write_atomic_json(hooks_path, &root)?;

    Ok(InstallReport {
        hooks_path: hooks_path.to_path_buf(),
        changed: true,
    })
}

/// Remove only the `agy-pop` hook group, preserving all other configuration.
pub fn uninstall_at(hooks_path: &Path) -> io::Result<InstallReport> {
    if !hooks_path.exists() {
        return Ok(InstallReport {
            hooks_path: hooks_path.to_path_buf(),
            changed: false,
        });
    }
    let (mut root, _) = read_existing_object(hooks_path)?;
    if !root.contains_key(GROUP) {
        return Ok(InstallReport {
            hooks_path: hooks_path.to_path_buf(),
            changed: false,
        });
    }

    ensure_one_time_backup(hooks_path)?;
    root.remove(GROUP);
    write_atomic_json(hooks_path, &root)?;

    Ok(InstallReport {
        hooks_path: hooks_path.to_path_buf(),
        changed: true,
    })
}

/// Inspect whether the `agy-pop` hook group is installed and matches `hook_exe`.
pub fn status_at(hooks_path: &Path, hook_exe: &Path) -> io::Result<HookStatus> {
    if !hooks_path.exists() {
        return Ok(HookStatus {
            hooks_path: hooks_path.to_path_buf(),
            installed: false,
            up_to_date: false,
        });
    }
    let (root, _) = read_existing_object(hooks_path)?;
    let installed = root.contains_key(GROUP);
    let up_to_date = root.get(GROUP) == Some(&build_group_value(hook_exe));
    Ok(HookStatus {
        hooks_path: hooks_path.to_path_buf(),
        installed,
        up_to_date,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_hooks_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "agy-pop-hookcfg-{}-{}-{}",
            name,
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn install_preserves_other_groups_creates_backup_and_uninstalls_cleanly() {
        let dir = temp_hooks_dir("preserve");
        let hooks_path = dir.join("hooks.json");
        let exe = PathBuf::from("C:\\Program Files\\agy-pop\\agy-pop-hook.exe");

        fs::write(&hooks_path, r#"{"other-tool":{"Stop":[{"type":"command","command":"echo hi","timeout":5}]}}"#).unwrap();

        let r1 = install_at(&hooks_path, &exe).unwrap();
        assert!(r1.changed);
        assert!(hooks_path.with_extension("json.bak").exists());

        let r2 = install_at(&hooks_path, &exe).unwrap();
        assert!(!r2.changed);

        let st = status_at(&hooks_path, &exe).unwrap();
        assert!(st.installed);
        assert!(st.up_to_date);

        let parsed: Value = serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
        assert!(parsed.get("other-tool").is_some());
        assert!(parsed.get(GROUP).is_some());

        let u = uninstall_at(&hooks_path).unwrap();
        assert!(u.changed);

        let after: Value = serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
        assert!(after.get("other-tool").is_some());
        assert!(after.get(GROUP).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_invalid_json() {
        let dir = temp_hooks_dir("invalid");
        let hooks_path = dir.join("hooks.json");
        let exe = PathBuf::from("C:\\agy-pop-hook.exe");

        fs::write(&hooks_path, "{ not valid json").unwrap();
        assert!(install_at(&hooks_path, &exe).is_err());
        assert!(uninstall_at(&hooks_path).is_err());
        assert!(!hooks_path.with_extension("json.bak").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
