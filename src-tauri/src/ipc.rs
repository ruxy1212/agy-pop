use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::contract::{FallbackReason, HookDecision, UserAction};

/// Connection info written by the Tauri app and read by the short-lived hook.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcEndpoint {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

/// Process ancestry entry captured from the hook's process tree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessNode {
    pub pid: u32,
    pub ppid: u32,
    pub exe: String,
}

/// Environment and process hints used to identify the originating terminal/editor.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OriginMetadata {
    pub process_chain: Vec<ProcessNode>,
    pub env: HashMap<String, String>,
}

/// Context extracted from a `PreToolUse` payload without truncating commands or paths.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolContext {
    Command {
        command_line: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    WriteFile {
        path: String,
        content: String,
        overwrite: bool,
    },
    EditFile {
        path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        replacement: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        edits_json: Option<serde_json::Value>,
    },
    AskQuestion {
        questions: Vec<String>,
    },
}

/// Payload sent from `agy-pop-hook` to the Tauri app over local IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcRequest {
    Approval {
        token: String,
        request_id: String,
        conversation_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        root_conversation_id: Option<String>,
        cwd: String,
        #[serde(default)]
        workspace_paths: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        step_idx: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model_name: Option<String>,
        tool_name: String,
        context: ToolContext,
        origin: OriginMetadata,
    },
    TurnFinished {
        token: String,
        request_id: String,
        conversation_id: String,
        cwd: String,
        #[serde(default)]
        workspace_paths: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        last_user_input: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        final_output: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        termination_reason: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        transcript_path: Option<String>,
        origin: OriginMetadata,
    },
}

impl IpcRequest {
    pub fn token(&self) -> &str {
        match self {
            IpcRequest::Approval { token, .. } | IpcRequest::TurnFinished { token, .. } => token,
        }
    }

    pub fn request_id(&self) -> &str {
        match self {
            IpcRequest::Approval { request_id, .. }
            | IpcRequest::TurnFinished { request_id, .. } => request_id,
        }
    }
}

/// Messages sent from the Tauri app back to the hook over the same TCP stream.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcServerMessage {
    Ack {
        request_id: String,
        accepted: bool,
    },
    Decision {
        request_id: String,
        action: UserAction,
    },
}

/// Resolve the path to the local IPC discovery file.
/// Honors `AGY_POP_IPC_FILE` for isolated testing.
pub fn ipc_file_path() -> PathBuf {
    if let Ok(custom) = std::env::var("AGY_POP_IPC_FILE")
        && !custom.trim().is_empty()
    {
        return PathBuf::from(custom);
    }

    #[cfg(windows)]
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
        && !local_app_data.trim().is_empty()
    {
        return PathBuf::from(local_app_data)
            .join("agy-pop")
            .join("ipc.json");
    }

    std::env::temp_dir().join("agy-pop-ipc.json")
}

/// Generate a high-entropy per-session token without external RNG crates.
pub fn generate_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let stack_addr = (&nanos as *const u128) as u128;
    // Mix values with SplitMix64-style rounds.
    let mut x = nanos ^ (pid << 64) ^ stack_addr.rotate_left(17);
    let mut out = String::with_capacity(32);
    for _ in 0..4 {
        x = x.wrapping_add(0x9e37_79b9_7f4a_7c15_u128);
        let mut z = (x ^ (x >> 30)) as u64;
        z = z.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z ^= z >> 27;
        z = z.wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        out.push_str(&format!("{z:016x}"));
    }
    out
}

/// Bind a localhost-only TCP listener for the desktop app.
pub fn bind_localhost_listener() -> std::io::Result<(TcpListener, u16)> {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
    let port = listener.local_addr()?.port();
    Ok((listener, port))
}

/// Write the IPC endpoint file with user-only permissions where supported.
pub fn write_endpoint_file(path: &Path, endpoint: &IpcEndpoint) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(endpoint)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(&tmp, data)?;
    restrict_file_to_current_user(&tmp);
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(unix)]
fn restrict_file_to_current_user(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_file_to_current_user(_path: &Path) {
    // `%LOCALAPPDATA%` on Windows is already scoped to the current user's profile ACL.
}

/// Read the IPC endpoint file if the app is running.
pub fn read_endpoint_file(path: &Path) -> Option<IpcEndpoint> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Connect to the Tauri app, send a `PreToolUse` approval request, wait for Ack,
/// and then wait up to `hold_timeout` for a single `Decision`.
pub fn request_approval(
    endpoint_path: &Path,
    req: IpcRequest,
    hold_timeout: Duration,
) -> HookDecision {
    let tool_name = match &req {
        IpcRequest::Approval { tool_name, .. } => tool_name.clone(),
        _ => String::new(),
    };
    request_approval_inner(endpoint_path, req, hold_timeout).for_tool(&tool_name)
}

fn request_approval_inner(
    endpoint_path: &Path,
    mut req: IpcRequest,
    hold_timeout: Duration,
) -> HookDecision {
    let Some(endpoint) = read_endpoint_file(endpoint_path) else {
        return HookDecision::from_fallback(FallbackReason::AppUnavailable);
    };

    if let IpcRequest::Approval { token, .. } = &mut req {
        *token = endpoint.token.clone();
    }

    let addr = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        return HookDecision::from_fallback(FallbackReason::AppUnavailable);
    };

    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let expected_req_id = req.request_id().to_string();

    let Ok(mut line) = serde_json::to_string(&req) else {
        return HookDecision::from_fallback(FallbackReason::IpcError);
    };
    line.push('\n');

    if stream.write_all(line.as_bytes()).is_err() || stream.flush().is_err() {
        return HookDecision::from_fallback(FallbackReason::IpcError);
    }

    // Expect Ack quickly (within 3s).
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut reader = BufReader::new(stream);
    let mut buf = String::new();
    match reader.read_line(&mut buf) {
        Ok(0) => return HookDecision::from_fallback(FallbackReason::ConnectionClosed),
        Ok(_) => match serde_json::from_str::<IpcServerMessage>(buf.trim()) {
            Ok(IpcServerMessage::Ack {
                request_id,
                accepted: true,
            }) if request_id == expected_req_id => {}
            _ => return HookDecision::from_fallback(FallbackReason::IpcError),
        },
        Err(_) => return HookDecision::from_fallback(FallbackReason::IpcError),
    }

    // Now wait up to `hold_timeout` for at most one Decision.
    let _ = reader.get_ref().set_read_timeout(Some(hold_timeout));
    buf.clear();
    match reader.read_line(&mut buf) {
        Ok(0) => HookDecision::from_fallback(FallbackReason::ConnectionClosed),
        Ok(_) => match serde_json::from_str::<IpcServerMessage>(buf.trim()) {
            Ok(IpcServerMessage::Decision { request_id, action })
                if request_id == expected_req_id =>
            {
                HookDecision::from_user_action(action)
            }
            _ => HookDecision::from_fallback(FallbackReason::IpcError),
        },
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            HookDecision::from_fallback(FallbackReason::HoldTimeout)
        }
        Err(_) => HookDecision::from_fallback(FallbackReason::ConnectionClosed),
    }
}

/// Send a `TurnFinished` notification and wait briefly for `Ack` without holding.
pub fn send_turn_finished(endpoint_path: &Path, mut req: IpcRequest) -> bool {
    let Some(endpoint) = read_endpoint_file(endpoint_path) else {
        return false;
    };

    if let IpcRequest::TurnFinished { token, .. } = &mut req {
        *token = endpoint.token.clone();
    }

    let addr = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        return false;
    };

    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let Ok(mut line) = serde_json::to_string(&req) else {
        return false;
    };
    line.push('\n');

    if stream.write_all(line.as_bytes()).is_err() || stream.flush().is_err() {
        return false;
    }

    let mut reader = BufReader::new(stream);
    let mut buf = String::new();
    matches!(
        reader.read_line(&mut buf),
        Ok(n) if n > 0
            && matches!(
                serde_json::from_str::<IpcServerMessage>(buf.trim()),
                Ok(IpcServerMessage::Ack { accepted: true, .. })
            )
    )
}
