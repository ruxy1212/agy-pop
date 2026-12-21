use std::path::Path;

use serde::Deserialize;

use crate::ipc::OriginMetadata;

/// Physical-pixel shape (in window client coordinates) used to mask the overlay
/// window so transparent areas are natively click-through on Windows.
#[derive(Debug, Clone, Deserialize)]
pub struct WindowRegionRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub radius: i32,
}

/// Positively identified OS window that can be brought to the foreground.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowTarget {
    pub hwnd: isize,
    pub label: String,
}

#[derive(Debug, Clone)]
pub(crate) struct VisibleWindow {
    pub hwnd: isize,
    pub pid: u32,
    pub exe_lower: String,
    pub title: String,
}

const TERMINAL_EXES: &[&str] = &[
    "windowsterminal.exe",
    "powershell.exe",
    "pwsh.exe",
    "cmd.exe",
    "alacritty.exe",
    "wezterm-gui.exe",
    "mintty.exe",
    "conhost.exe",
];

/// Resolve an unambiguous window target from origin metadata and workspace info.
/// Returns `None` if no window is positively identified (never guesses).
pub fn resolve_window_target(
    origin: &OriginMetadata,
    cwd: &str,
    workspace_paths: &[String],
) -> Option<WindowTarget> {
    let windows = enumerate_visible_windows();
    resolve_from_windows(origin, cwd, workspace_paths, &windows)
}

pub(crate) fn resolve_from_windows(
    origin: &OriginMetadata,
    cwd: &str,
    workspace_paths: &[String],
    windows: &[VisibleWindow],
) -> Option<WindowTarget> {
    let is_vscode = origin
        .env
        .get("TERM_PROGRAM")
        .map(|v| v.eq_ignore_ascii_case("vscode"))
        .unwrap_or(false)
        || origin
            .process_chain
            .iter()
            .any(|n| n.exe.eq_ignore_ascii_case("code.exe"));

    if is_vscode {
        let code_windows: Vec<&VisibleWindow> = windows
            .iter()
            .filter(|w| w.exe_lower == "code.exe")
            .collect();

        if code_windows.len() == 1 {
            let w = code_windows[0];
            return Some(WindowTarget {
                hwnd: w.hwnd,
                label: w.title.clone(),
            });
        }

        // With multiple VS Code windows, only match if exactly one window title
        // unambiguously contains the workspace/cwd folder name.
        if code_windows.len() > 1 {
            let folder = primary_folder_name(cwd, workspace_paths)?;
            let matches: Vec<&VisibleWindow> = code_windows
                .into_iter()
                .filter(|w| title_matches_folder(&w.title, &folder))
                .collect();
            if matches.len() == 1 {
                let w = matches[0];
                return Some(WindowTarget {
                    hwnd: w.hwnd,
                    label: w.title.clone(),
                });
            }
        }
        return None;
    }

    // Standalone terminal: walk process_chain from innermost to outermost terminal exe.
    for node in &origin.process_chain {
        let exe_lower = node.exe.to_ascii_lowercase();
        if !TERMINAL_EXES.contains(&exe_lower.as_str()) {
            continue;
        }
        let pid_matches: Vec<&VisibleWindow> = windows
            .iter()
            .filter(|w| w.pid == node.pid)
            .collect();
        if pid_matches.len() == 1 {
            let w = pid_matches[0];
            return Some(WindowTarget {
                hwnd: w.hwnd,
                label: w.title.clone(),
            });
        }
        // Windows Terminal often hosts multiple tabs/windows under one process.
        if exe_lower == "windowsterminal.exe" {
            let wt_windows: Vec<&VisibleWindow> = windows
                .iter()
                .filter(|w| w.exe_lower == "windowsterminal.exe")
                .collect();
            if wt_windows.len() == 1 {
                let w = wt_windows[0];
                return Some(WindowTarget {
                    hwnd: w.hwnd,
                    label: w.title.clone(),
                });
            }
            return None;
        }
    }

    None
}

fn primary_folder_name(cwd: &str, workspace_paths: &[String]) -> Option<String> {
    let candidate = workspace_paths
        .first()
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(cwd);
    Path::new(candidate)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
}

fn title_matches_folder(title: &str, folder: &str) -> bool {
    let t = title.to_ascii_lowercase();
    let f = folder.to_ascii_lowercase();
    t.contains(&format!(" - {f} - "))
        || t.starts_with(&format!("{f} - "))
        || t.contains(&format!(" {f} "))
}

/// Returns `true` if `target` is currently the active foreground OS window.
#[cfg(windows)]
pub fn is_window_foreground(target: &WindowTarget) -> bool {
    unsafe extern "system" {
        fn GetForegroundWindow() -> isize;
    }
    unsafe { GetForegroundWindow() == target.hwnd }
}

#[cfg(not(windows))]
pub fn is_window_foreground(_target: &WindowTarget) -> bool {
    false
}

/// Bring a positively identified window to the foreground.
#[cfg(windows)]
pub fn focus_window(target: &WindowTarget) -> bool {
    const SW_RESTORE: i32 = 9;

    unsafe extern "system" {
        fn IsWindow(hwnd: isize) -> i32;
        fn IsIconic(hwnd: isize) -> i32;
        fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
        fn GetCurrentThreadId() -> u32;
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        fn BringWindowToTop(hwnd: isize) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
    }

    unsafe {
        if IsWindow(target.hwnd) == 0 {
            return false;
        }
        if IsIconic(target.hwnd) != 0 {
            ShowWindow(target.hwnd, SW_RESTORE);
        }
        let fg = GetForegroundWindow();
        let fg_tid = if fg != 0 {
            GetWindowThreadProcessId(fg, std::ptr::null_mut())
        } else {
            0
        };
        let cur_tid = GetCurrentThreadId();
        let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;

        BringWindowToTop(target.hwnd);
        let ok = SetForegroundWindow(target.hwnd) != 0;

        if attached {
            AttachThreadInput(cur_tid, fg_tid, 0);
        }
        ok
    }
}

#[cfg(not(windows))]
pub fn focus_window(_target: &WindowTarget) -> bool {
    false
}

/// Apply a composite Win32 HRGN mask to `hwnd` so only the given physical-pixel
/// rects receive mouse input and everything else passes straight through to the OS.
#[cfg(windows)]
pub fn apply_window_region(hwnd: isize, rects: &[WindowRegionRect]) {
    const RGN_OR: i32 = 2;

    unsafe extern "system" {
        fn CreateRectRgn(x1: i32, y1: i32, x2: i32, y2: i32) -> isize;
        fn CreateRoundRectRgn(x1: i32, y1: i32, x2: i32, y2: i32, w: i32, h: i32) -> isize;
        fn CreateEllipticRgn(x1: i32, y1: i32, x2: i32, y2: i32) -> isize;
        fn CombineRgn(hrgn_dst: isize, hrgn_src1: isize, hrgn_src2: isize, i_mode: i32) -> i32;
        fn SetWindowRgn(hwnd: isize, hrgn: isize, b_redraw: i32) -> i32;
        fn DeleteObject(ho: isize) -> i32;
    }

    unsafe {
        let combined = CreateRectRgn(0, 0, 0, 0);
        if combined == 0 {
            return;
        }

        for r in rects {
            if r.width <= 0 || r.height <= 0 {
                continue;
            }
            let x1 = r.x;
            let y1 = r.y;
            let x2 = r.x.saturating_add(r.width);
            let y2 = r.y.saturating_add(r.height);
            let diameter = r.radius.saturating_mul(2).min(r.width).min(r.height);

            let part = if r.radius > 0 && r.width == r.height && diameter >= r.width {
                // +1 accounts for GDI excluding the bottom-right pixel row/col.
                CreateEllipticRgn(x1, y1, x2.saturating_add(1), y2.saturating_add(1))
            } else if r.radius > 0 {
                CreateRoundRectRgn(
                    x1,
                    y1,
                    x2.saturating_add(1),
                    y2.saturating_add(1),
                    diameter,
                    diameter,
                )
            } else {
                CreateRectRgn(x1, y1, x2, y2)
            };

            if part != 0 {
                CombineRgn(combined, combined, part, RGN_OR);
                DeleteObject(part);
            }
        }

        // On success, the OS takes ownership of `combined`; do not delete it.
        if SetWindowRgn(hwnd, combined, 1) == 0 {
            DeleteObject(combined);
        }
    }
}

#[cfg(not(windows))]
pub fn apply_window_region(_hwnd: isize, _rects: &[WindowRegionRect]) {}

#[cfg(windows)]
fn enumerate_visible_windows() -> Vec<VisibleWindow> {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    unsafe extern "system" {
        fn EnumWindows(lp_enum_func: unsafe extern "system" fn(isize, isize) -> i32, l_param: isize) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn GetWindowTextLengthW(hwnd: isize) -> i32;
        fn GetWindowTextW(hwnd: isize, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
    }

    struct Ctx {
        raw: Vec<(isize, u32, String)>,
    }

    unsafe extern "system" fn enum_cb(hwnd: isize, l_param: isize) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return 1;
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if copied <= 0 {
                return 1;
            }
            let title = OsString::from_wide(&buf[..copied as usize])
                .to_string_lossy()
                .into_owned();
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let ctx = &mut *(l_param as *mut Ctx);
            ctx.raw.push((hwnd, pid, title));
            1
        }
    }

    let mut ctx = Ctx { raw: Vec::new() };
    unsafe {
        EnumWindows(enum_cb, (&mut ctx as *mut Ctx) as isize);
    }

    let exe_by_pid: HashMap<u32, String> = pid_exe_map();
    ctx.raw
        .into_iter()
        .map(|(hwnd, pid, title)| {
            let exe_lower = exe_by_pid.get(&pid).cloned().unwrap_or_default();
            VisibleWindow {
                hwnd,
                pid,
                exe_lower,
                title,
            }
        })
        .collect()
}

#[cfg(windows)]
fn pid_exe_map() -> std::collections::HashMap<u32, String> {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: isize = -1;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> isize;
        fn Process32FirstW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
    }

    let mut map = HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return map;
        }
        let mut pe: ProcessEntry32W = std::mem::zeroed();
        pe.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let len = pe
                    .sz_exe_file
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pe.sz_exe_file.len());
                let exe = OsString::from_wide(&pe.sz_exe_file[..len])
                    .to_string_lossy()
                    .to_ascii_lowercase();
                map.insert(pe.th32_process_id, exe);
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    map
}

#[cfg(not(windows))]
fn enumerate_visible_windows() -> Vec<VisibleWindow> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::ProcessNode;
    use std::collections::HashMap;

    #[test]
    fn single_vscode_window_is_positively_identified() {
        let mut env = HashMap::new();
        env.insert("TERM_PROGRAM".into(), "vscode".into());
        let origin = OriginMetadata {
            process_chain: vec![],
            env,
        };
        let windows = vec![VisibleWindow {
            hwnd: 101,
            pid: 6044,
            exe_lower: "code.exe".into(),
            title: "app.tsx - agy-pop - Visual Studio Code".into(),
        }];
        let target = resolve_from_windows(&origin, "C:\\proj\\agy-pop", &[], &windows);
        assert_eq!(
            target,
            Some(WindowTarget {
                hwnd: 101,
                label: "app.tsx - agy-pop - Visual Studio Code".into(),
            })
        );
    }

    #[test]
    fn multiple_vscode_windows_match_only_when_unique_folder_matches() {
        let mut env = HashMap::new();
        env.insert("TERM_PROGRAM".into(), "vscode".into());
        let origin = OriginMetadata {
            process_chain: vec![],
            env,
        };
        let windows = vec![
            VisibleWindow {
                hwnd: 101,
                pid: 6044,
                exe_lower: "code.exe".into(),
                title: "plan.md - agy-pop - Visual Studio Code".into(),
            },
            VisibleWindow {
                hwnd: 202,
                pid: 6044,
                exe_lower: "code.exe".into(),
                title: "index.ts - other-repo - Visual Studio Code".into(),
            },
        ];

        let target = resolve_from_windows(
            &origin,
            "C:\\laragon\\www\\cli\\agy-pop",
            &["C:\\laragon\\www\\cli\\agy-pop".into()],
            &windows,
        );
        assert_eq!(target.map(|t| t.hwnd), Some(101));

        // Ambiguous: two windows with same folder name -> returns None (never guesses).
        let dup_windows = vec![
            VisibleWindow {
                hwnd: 101,
                pid: 6044,
                exe_lower: "code.exe".into(),
                title: "a.ts - agy-pop - Visual Studio Code".into(),
            },
            VisibleWindow {
                hwnd: 202,
                pid: 6044,
                exe_lower: "code.exe".into(),
                title: "b.ts - agy-pop - Visual Studio Code".into(),
            },
        ];
        assert_eq!(
            resolve_from_windows(&origin, "C:\\laragon\\www\\cli\\agy-pop", &[], &dup_windows),
            None
        );
    }

    #[test]
    fn standalone_terminal_matches_by_pid_and_refuses_ambiguous_wt() {
        let origin = OriginMetadata {
            process_chain: vec![
                ProcessNode {
                    pid: 10,
                    ppid: 20,
                    exe: "agy.exe".into(),
                },
                ProcessNode {
                    pid: 20,
                    ppid: 30,
                    exe: "powershell.exe".into(),
                },
            ],
            env: HashMap::new(),
        };
        let windows = vec![VisibleWindow {
            hwnd: 555,
            pid: 20,
            exe_lower: "powershell.exe".into(),
            title: "Windows PowerShell".into(),
        }];
        assert_eq!(
            resolve_from_windows(&origin, "C:\\proj", &[], &windows).map(|t| t.hwnd),
            Some(555)
        );

        let wt_origin = OriginMetadata {
            process_chain: vec![ProcessNode {
                pid: 99,
                ppid: 1,
                exe: "WindowsTerminal.exe".into(),
            }],
            env: HashMap::new(),
        };
        let multi_wt = vec![
            VisibleWindow {
                hwnd: 1,
                pid: 500,
                exe_lower: "windowsterminal.exe".into(),
                title: "PowerShell".into(),
            },
            VisibleWindow {
                hwnd: 2,
                pid: 500,
                exe_lower: "windowsterminal.exe".into(),
                title: "Command Prompt".into(),
            },
        ];
        assert_eq!(
            resolve_from_windows(&wt_origin, "C:\\proj", &[], &multi_wt),
            None
        );
    }
}
