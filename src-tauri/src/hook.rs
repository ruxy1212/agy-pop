use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::contract::{is_intercepted_tool, FallbackReason, HookDecision};
use crate::ipc::{
    ipc_file_path, request_approval, send_turn_finished, IpcRequest, OriginMetadata, ProcessNode,
    ToolContext,
};

/// Default hold timeout comfortably inside Antigravity's hook timeout (600s/900s).
pub const DEFAULT_HOLD_TIMEOUT_SECS: u64 = 540;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHookPayload {
    #[serde(default)]
    hook_event_name: Option<String>,
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default)]
    root_conversation_id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    workspace_paths: Vec<String>,
    #[serde(default)]
    step_idx: Option<u64>,
    #[serde(default)]
    model_name: Option<String>,
    #[serde(default)]
    last_user_input: Option<String>,
    #[serde(default)]
    transcript_path: Option<String>,
    #[serde(default)]
    tool_call: Option<RawToolCall>,
    #[serde(default)]
    fully_idle: Option<bool>,
    #[serde(default)]
    termination_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawToolCall {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    args: serde_json::Value,
}

/// Returns the configured hold timeout, honoring `AGY_POP_HOLD_TIMEOUT_SECS`.
pub fn configured_hold_timeout() -> Duration {
    if let Ok(val) = std::env::var("AGY_POP_HOLD_TIMEOUT_SECS")
        && let Ok(secs) = val.trim().parse::<u64>()
        && secs > 0
    {
        return Duration::from_secs(secs);
    }
    Duration::from_secs(DEFAULT_HOLD_TIMEOUT_SECS)
}

/// Detect whether an `agy` command line is running in headless (`-p`/`--print`)
/// or `--dangerously-skip-permissions` mode.
pub fn is_headless_cmdline(cmdline: &str) -> bool {
    let mut tokens = split_cmdline_tokens(cmdline).into_iter().peekable();
    // Skip executable token if present.
    if let Some(first) = tokens.peek() {
        let lower = first.to_ascii_lowercase();
        if lower.ends_with("agy") || lower.ends_with("agy.exe") {
            tokens.next();
        }
    }

    for tok in tokens {
        if tok == "-p"
            || tok == "--print"
            || tok == "--prompt"
            || tok == "--dangerously-skip-permissions"
            || tok.starts_with("-p=")
            || tok.starts_with("--print=")
            || tok.starts_with("--prompt=")
        {
            return true;
        }
    }
    false
}

fn split_cmdline_tokens(cmdline: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in cmdline.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Build a unique request ID for each hook invocation.
fn make_request_id(tool_call_id: Option<&str>) -> String {
    if let Some(id) = tool_call_id
        && !id.is_empty()
    {
        return id.to_string();
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("req-{}-{}", std::process::id(), nanos)
}

/// Collect relevant environment variables for terminal/editor identification.
pub fn collect_origin_env() -> HashMap<String, String> {
    const EXACT_KEYS: &[&str] = &[
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "WT_SESSION",
        "WT_PROFILE_ID",
        "VSCODE_GIT_IPC_HANDLE",
        "VSCODE_NONCE",
        "VSCODE_IPC_HOOK_CLI",
        "ANTIGRAVITY_CONVERSATION_ID",
        "SSH_CONNECTION",
        "SSH_TTY",
        "ConEmuHWND",
        "ALACRITTY_WINDOW_ID",
        "WEZTERM_PANE",
    ];
    let mut env = HashMap::new();
    for key in EXACT_KEYS {
        if let Ok(val) = std::env::var(key)
            && !val.is_empty()
        {
            env.insert((*key).to_string(), val);
        }
    }
    env
}

/// Extract `ToolContext` from a `PreToolUse` tool call without truncating commands or paths.
fn extract_tool_context(tool_name: &str, args: &serde_json::Value) -> Option<ToolContext> {
    match tool_name {
        "run_command" => {
            let cmd = args
                .get("CommandLine")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let summary = args
                .get("toolSummary")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            Some(ToolContext::Command {
                command_line: cmd,
                summary,
            })
        }
        "write_file" => {
            let path = args
                .get("Path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let content = args
                .get("Content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let overwrite = args
                .get("Overwrite")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            Some(ToolContext::WriteFile {
                path,
                content,
                overwrite,
            })
        }
        "edit_file" => {
            let path = args
                .get("Path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let target = args
                .get("Target")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let replacement = args
                .get("Replacement")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let edits_json = args.get("Edits").cloned();
            Some(ToolContext::EditFile {
                path,
                target,
                replacement,
                edits_json,
            })
        }
        "ask_question" => {
            let questions = args
                .get("questions")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|q| {
                            q.get("question")
                                .and_then(|s| s.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Some(ToolContext::AskQuestion { questions })
        }
        _ => None,
    }
}

/// Extract the latest final LLM response text from `transcript.jsonl` (tail-read for speed).
fn extract_final_llm_output(transcript_path: Option<&str>) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};

    let path = transcript_path.filter(|p| !p.trim().is_empty())?;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    const MAX_TAIL_BYTES: u64 = 128 * 1024;
    if len > MAX_TAIL_BYTES {
        let _ = file.seek(SeekFrom::Start(len - MAX_TAIL_BYTES));
    }
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);

    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        if val.get("type").and_then(|v| v.as_str()) != Some("PLANNER_RESPONSE") {
            continue;
        }
        if val.get("tool_calls").is_some() {
            continue;
        }
        if let Some(content) = val.get("content").and_then(|v| v.as_str()) {
            let clean = content.trim();
            if !clean.is_empty() {
                const MAX_CHARS: usize = 2000;
                if clean.chars().count() > MAX_CHARS {
                    let truncated: String = clean.chars().take(MAX_CHARS).collect();
                    return Some(format!("{truncated}..."));
                }
                return Some(clean.to_string());
            }
        }
    }
    None
}

/// Process a hook invocation and return the stdout string to print to Antigravity.
pub fn handle_hook_input(
    raw_stdin: &str,
    event_arg: Option<&str>,
    endpoint_path: &Path,
    hold_timeout: Duration,
    origin: OriginMetadata,
    headless: bool,
) -> String {
    let parsed: Result<RawHookPayload, _> = serde_json::from_str(raw_stdin);
    let Ok(payload) = parsed else {
        // Unreadable payload: if PreToolUse, never silently approve.
        if event_arg == Some("PreToolUse") {
            return HookDecision::from_fallback(FallbackReason::IpcError).to_stdout_json();
        }
        return "{}".to_string();
    };

    let event = payload
        .hook_event_name
        .as_deref()
        .or(event_arg)
        .unwrap_or("");

    match event {
        "PreToolUse" => {
            if headless {
                return HookDecision::Allow.to_stdout_json();
            }

            let Some(tc) = payload.tool_call else {
                return HookDecision::Allow.to_stdout_json();
            };
            let tool_name = tc.name.as_deref().unwrap_or("");
            if !is_intercepted_tool(tool_name) {
                return HookDecision::Allow.to_stdout_json();
            }

            let Some(context) = extract_tool_context(tool_name, &tc.args) else {
                return HookDecision::Allow.to_stdout_json();
            };

            let req = IpcRequest::Approval {
                token: String::new(),
                request_id: make_request_id(tc.id.as_deref()),
                conversation_id: payload.conversation_id.unwrap_or_default(),
                root_conversation_id: payload.root_conversation_id,
                cwd: payload.cwd.unwrap_or_default(),
                workspace_paths: payload.workspace_paths,
                step_idx: payload.step_idx,
                model_name: payload.model_name,
                tool_name: tool_name.to_string(),
                context,
                origin,
            };

            request_approval(endpoint_path, req, hold_timeout).to_stdout_json()
        }
        "Stop" => {
            // Only notify when the turn is genuinely idle/finished.
            if payload.fully_idle == Some(true) {
                let final_output = extract_final_llm_output(payload.transcript_path.as_deref());
                let req = IpcRequest::TurnFinished {
                    token: String::new(),
                    request_id: make_request_id(None),
                    conversation_id: payload.conversation_id.unwrap_or_default(),
                    cwd: payload.cwd.unwrap_or_default(),
                    workspace_paths: payload.workspace_paths,
                    last_user_input: payload.last_user_input,
                    final_output,
                    termination_reason: payload.termination_reason,
                    transcript_path: payload.transcript_path,
                    origin,
                };
                let _ = send_turn_finished(endpoint_path, req);
            }
            "{}".to_string()
        }
        _ => "{}".to_string(),
    }
}

/// Entrypoint for `agy-pop-hook`: reads stdin, spawns a watchdog timer, and prints
/// at most one decision to stdout before exiting 0.
pub fn run_hook_cli(event_arg: Option<String>) -> i32 {
    use std::io::Read;

    let mut raw_stdin = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw_stdin);

    let hold_timeout = configured_hold_timeout();
    let answered = Arc::new(AtomicBool::new(false));

    // Watchdog guarantees we answer before Antigravity's hook timeout kills us.
    if event_arg.as_deref() == Some("PreToolUse") {
        let answered_wd = Arc::clone(&answered);
        let wd_timeout = hold_timeout + Duration::from_secs(2);
        std::thread::spawn(move || {
            std::thread::sleep(wd_timeout);
            if !answered_wd.swap(true, Ordering::SeqCst) {
                let out = HookDecision::from_fallback(FallbackReason::HoldTimeout).to_stdout_json();
                println!("{out}");
                std::process::exit(0);
            }
        });
    }

    let (process_chain, headless) = inspect_process_origin();
    let origin = OriginMetadata {
        process_chain,
        env: collect_origin_env(),
    };

    let endpoint_path = ipc_file_path();
    let out = handle_hook_input(
        &raw_stdin,
        event_arg.as_deref(),
        &endpoint_path,
        hold_timeout,
        origin,
        headless,
    );

    if !answered.swap(true, Ordering::SeqCst) {
        println!("{out}");
    }
    0
}

#[cfg(windows)]
fn inspect_process_origin() -> (Vec<ProcessNode>, bool) {
    let chain = windows_process_chain();
    let mut headless = false;
    for node in &chain {
        let lower = node.exe.to_ascii_lowercase();
        if lower == "agy.exe" || lower == "agy" {
            if let Some(cmdline) = windows_process_cmdline(node.pid) {
                if is_headless_cmdline(&cmdline) {
                    headless = true;
                }
            }
            break;
        }
    }
    (chain, headless)
}

#[cfg(not(windows))]
fn inspect_process_origin() -> (Vec<ProcessNode>, bool) {
    (Vec::new(), false)
}

#[cfg(windows)]
fn windows_process_chain() -> Vec<ProcessNode> {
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

    let mut map: HashMap<u32, (u32, String)> = HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Vec::new();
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
                    .into_owned();
                map.insert(pe.th32_process_id, (pe.th32_parent_process_id, exe));
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }

    let mut chain = Vec::new();
    let mut pid = std::process::id();
    let mut seen = std::collections::HashSet::new();
    while pid != 0 && seen.insert(pid) {
        if let Some((ppid, exe)) = map.get(&pid) {
            chain.push(ProcessNode {
                pid,
                ppid: *ppid,
                exe: exe.clone(),
            });
            pid = *ppid;
        } else {
            break;
        }
    }
    chain
}

#[cfg(windows)]
fn windows_process_cmdline(pid: u32) -> Option<String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *const u16,
    }

    unsafe extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
        fn CloseHandle(h_object: isize) -> i32;
        fn NtQueryInformationProcess(
            process_handle: isize,
            process_information_class: u32,
            process_information: *mut u8,
            process_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle == 0 {
            return None;
        }
        let mut needed: u32 = 0;
        let _ = NtQueryInformationProcess(
            handle,
            PROCESS_COMMAND_LINE_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut needed,
        );
        if needed == 0 || needed > 65_536 {
            CloseHandle(handle);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let status = NtQueryInformationProcess(
            handle,
            PROCESS_COMMAND_LINE_INFORMATION,
            buf.as_mut_ptr(),
            needed,
            &mut needed,
        );
        CloseHandle(handle);
        if status != 0 {
            return None;
        }
        let us = &*(buf.as_ptr() as *const UnicodeString);
        if us.buffer.is_null() || us.length == 0 {
            return None;
        }
        let slice = std::slice::from_raw_parts(us.buffer, (us.length / 2) as usize);
        Some(OsString::from_wide(slice).to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::UserAction;
    use crate::ipc::{
        bind_localhost_listener, generate_token, write_endpoint_file, IpcEndpoint,
        IpcServerMessage,
    };
    use std::io::{BufRead, BufReader, Write};
    use std::thread;

    fn temp_ipc_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "agy-pop-test-{}-{}-{}.json",
            name,
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn headless_cmdline_detection_is_accurate() {
        assert!(is_headless_cmdline("agy -p \"hello\""));
        assert!(is_headless_cmdline("C:\\bin\\agy.exe --print \"hello\""));
        assert!(is_headless_cmdline("agy --settings foo.json -p=\"run\""));
        assert!(is_headless_cmdline("agy --dangerously-skip-permissions"));
        assert!(!is_headless_cmdline("agy"));
        assert!(!is_headless_cmdline("agy -i \"hello\""));
        assert!(!is_headless_cmdline("agy --prompt-interactive \"hello\""));
    }

    #[test]
    fn non_intercepted_tool_returns_allow_without_ipc() {
        let path = temp_ipc_path("read-file");
        let stdin = r#"{"hookEventName":"PreToolUse","toolCall":{"id":"c1","name":"read_file","args":{"Path":"foo.txt"}}}"#;
        let out = handle_hook_input(
            stdin,
            Some("PreToolUse"),
            &path,
            Duration::from_secs(2),
            OriginMetadata::default(),
            false,
        );
        assert_eq!(out, r#"{"decision":"allow"}"#);
    }

    #[test]
    fn headless_pre_tool_use_returns_allow_without_holding() {
        let path = temp_ipc_path("headless");
        let stdin = r#"{"hookEventName":"PreToolUse","toolCall":{"id":"c1","name":"run_command","args":{"CommandLine":"echo hi"}}}"#;
        let out = handle_hook_input(
            stdin,
            Some("PreToolUse"),
            &path,
            Duration::from_secs(2),
            OriginMetadata::default(),
            true,
        );
        assert_eq!(out, r#"{"decision":"allow"}"#);
    }

    #[test]
    fn app_unavailable_falls_back_to_force_ask() {
        let path = temp_ipc_path("missing");
        let stdin = r#"{"hookEventName":"PreToolUse","toolCall":{"id":"c1","name":"run_command","args":{"CommandLine":"echo hi"}}}"#;
        let out = handle_hook_input(
            stdin,
            Some("PreToolUse"),
            &path,
            Duration::from_secs(2),
            OriginMetadata::default(),
            false,
        );
        assert!(out.contains(r#""decision":"force_ask""#));
    }

    #[test]
    fn ipc_round_trip_approve_cancel_and_timeout() {
        let path = temp_ipc_path("roundtrip");
        let (listener, port) = bind_localhost_listener().unwrap();
        let token = generate_token();
        write_endpoint_file(
            &path,
            &IpcEndpoint {
                port,
                token: token.clone(),
                pid: std::process::id(),
            },
        )
        .unwrap();

        let server = thread::spawn(move || {
            // 1. Approve
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: IpcRequest = serde_json::from_str(line.trim()).unwrap();
            assert_eq!(req.token(), token);
            let req_id = req.request_id().to_string();
            let stream = reader.get_mut();
            writeln!(
                stream,
                "{}",
                serde_json::to_string(&IpcServerMessage::Ack {
                    request_id: req_id.clone(),
                    accepted: true
                })
                .unwrap()
            )
            .unwrap();
            writeln!(
                stream,
                "{}",
                serde_json::to_string(&IpcServerMessage::Decision {
                    request_id: req_id,
                    action: UserAction::Approve
                })
                .unwrap()
            )
            .unwrap();

            // 2. Cancel
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: IpcRequest = serde_json::from_str(line.trim()).unwrap();
            let req_id = req.request_id().to_string();
            let stream = reader.get_mut();
            writeln!(
                stream,
                "{}",
                serde_json::to_string(&IpcServerMessage::Ack {
                    request_id: req_id.clone(),
                    accepted: true
                })
                .unwrap()
            )
            .unwrap();
            writeln!(
                stream,
                "{}",
                serde_json::to_string(&IpcServerMessage::Decision {
                    request_id: req_id,
                    action: UserAction::Cancel
                })
                .unwrap()
            )
            .unwrap();

            // 3. Timeout (Ack then sleep past hold timeout)
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: IpcRequest = serde_json::from_str(line.trim()).unwrap();
            let req_id = req.request_id().to_string();
            let stream = reader.get_mut();
            writeln!(
                stream,
                "{}",
                serde_json::to_string(&IpcServerMessage::Ack {
                    request_id: req_id,
                    accepted: true
                })
                .unwrap()
            )
            .unwrap();
            thread::sleep(Duration::from_millis(350));
        });

        let stdin = r#"{"hookEventName":"PreToolUse","cwd":"C:\\proj","toolCall":{"id":"c1","name":"run_command","args":{"CommandLine":"echo 1"}}}"#;
        let out1 = handle_hook_input(
            stdin,
            Some("PreToolUse"),
            &path,
            Duration::from_secs(2),
            OriginMetadata::default(),
            false,
        );
        assert_eq!(out1, r#"{"decision":"auto_approve"}"#);

        let out2 = handle_hook_input(
            stdin,
            Some("PreToolUse"),
            &path,
            Duration::from_secs(2),
            OriginMetadata::default(),
            false,
        );
        assert_eq!(out2, r#"{"decision":"force_ask"}"#);

        let out3 = handle_hook_input(
            stdin,
            Some("PreToolUse"),
            &path,
            Duration::from_millis(120),
            OriginMetadata::default(),
            false,
        );
        assert!(out3.contains(r#""decision":"force_ask""#));

        server.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }
}
