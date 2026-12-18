use serde::Serialize;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::contract::UserAction;
use crate::focus::{is_window_foreground, resolve_window_target, WindowTarget};
use crate::ipc::{
    bind_localhost_listener, generate_token, ipc_file_path, write_endpoint_file, IpcEndpoint,
    IpcRequest, IpcServerMessage, ToolContext,
};

/// View model sent to the Tauri frontend for each active card.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CardView {
    Approval {
        request_id: String,
        conversation_id: String,
        cwd: String,
        tool_name: String,
        context: ToolContext,
        model_name: Option<String>,
        created_at_ms: u64,
        can_open_terminal: bool,
    },
    Completion {
        request_id: String,
        conversation_id: String,
        cwd: String,
        last_user_input: Option<String>,
        final_output: Option<String>,
        termination_reason: Option<String>,
        created_at_ms: u64,
        can_open_terminal: bool,
    },
}

impl CardView {
    pub fn request_id(&self) -> &str {
        match self {
            CardView::Approval { request_id, .. }
            | CardView::Completion { request_id, .. } => request_id,
        }
    }
}

struct PendingApproval {
    sender: SyncSender<UserAction>,
    target: Option<WindowTarget>,
}

/// Shared state for all active approval and completion cards.
pub struct PopState {
    cards: Vec<CardView>,
    pending: HashMap<String, PendingApproval>,
    completion_targets: HashMap<String, WindowTarget>,
    ipc_path: PathBuf,
    paused: bool,
}

impl PopState {
    pub fn new(ipc_path: PathBuf) -> Self {
        Self {
            cards: Vec::new(),
            pending: HashMap::new(),
            completion_targets: HashMap::new(),
            ipc_path,
            paused: false,
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn cards(&self) -> Vec<CardView> {
        self.cards.clone()
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    fn insert_approval(
        &mut self,
        card: CardView,
        sender: SyncSender<UserAction>,
        target: Option<WindowTarget>,
    ) {
        let id = card.request_id().to_string();
        self.pending.insert(id, PendingApproval { sender, target });
        self.cards.push(card);
    }

    fn insert_completion(&mut self, card: CardView, target: Option<WindowTarget>) {
        let id = card.request_id().to_string();
        if let Some(t) = target {
            self.completion_targets.insert(id, t);
        }
        self.cards.push(card);
    }

    /// Take the window target for a pending approval (before resolving).
    pub fn take_window_target(&mut self, request_id: &str) -> Option<WindowTarget> {
        self.pending
            .get_mut(request_id)
            .and_then(|entry| entry.target.take())
    }

    /// Take the window target for a completion card (before dismissing).
    pub fn take_completion_target(&mut self, request_id: &str) -> Option<WindowTarget> {
        self.completion_targets.remove(request_id)
    }

    /// Resolve a pending approval at most once and remove its card.
    pub fn resolve_approval(&mut self, request_id: &str, action: UserAction) -> bool {
        self.cards.retain(|c| c.request_id() != request_id);
        if let Some(entry) = self.pending.remove(request_id) {
            let _ = entry.sender.try_send(action);
            true
        } else {
            false
        }
    }

    /// Remove a card when its hook connection closes or a completion card is dismissed.
    pub fn remove_card(&mut self, request_id: &str) -> bool {
        let before = self.cards.len();
        self.cards.retain(|c| c.request_id() != request_id);
        self.pending.remove(request_id);
        self.completion_targets.remove(request_id);
        self.cards.len() != before
    }

    pub fn cleanup_ipc_file(&self) {
        let _ = std::fs::remove_file(&self.ipc_path);
    }
}

/// Callbacks to notify the Tauri window when cards change.
pub trait UiNotifier: Send + Sync + 'static {
    fn on_cards_changed(&self, cards: Vec<CardView>);
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Start the localhost IPC server on a background thread.
pub fn start_ipc_server(
    state: Arc<Mutex<PopState>>,
    notifier: Arc<dyn UiNotifier>,
) -> std::io::Result<IpcEndpoint> {
    let (listener, port) = bind_localhost_listener()?;
    let token = generate_token();
    let endpoint = IpcEndpoint {
        port,
        token: token.clone(),
        pid: std::process::id(),
    };

    let ipc_path = ipc_file_path();
    write_endpoint_file(&ipc_path, &endpoint)?;

    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                continue;
            };
            let state_c = Arc::clone(&state);
            let notifier_c = Arc::clone(&notifier);
            let token_c = token.clone();
            thread::spawn(move || {
                handle_client(stream, &token_c, state_c, notifier_c);
            });
        }
    });

    Ok(endpoint)
}

fn handle_client(
    stream: TcpStream,
    expected_token: &str,
    state: Arc<Mutex<PopState>>,
    notifier: Arc<dyn UiNotifier>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }

    let Ok(req) = serde_json::from_str::<IpcRequest>(line.trim()) else {
        return;
    };

    if req.token() != expected_token {
        let stream = reader.get_mut();
        let _ = write_server_msg(
            stream,
            &IpcServerMessage::Ack {
                request_id: req.request_id().to_string(),
                accepted: false,
            },
        );
        return;
    }

    let req_id = req.request_id().to_string();
    let stream = reader.into_inner();
    if write_server_msg(
        &stream,
        &IpcServerMessage::Ack {
            request_id: req_id.clone(),
            accepted: true,
        },
    )
    .is_err()
    {
        return;
    }

    match req {
        IpcRequest::Approval {
            request_id,
            conversation_id,
            cwd,
            workspace_paths,
            model_name,
            tool_name,
            context,
            origin,
            ..
        } => {
            let paused = state.lock().unwrap().is_paused();
            let target = if paused {
                None
            } else {
                resolve_window_target(&origin, &cwd, &workspace_paths)
            };
            let already_active = target.as_ref().is_some_and(is_window_foreground);

            if paused || already_active {
                let _ = write_server_msg(
                    &stream,
                    &IpcServerMessage::Decision {
                        request_id,
                        action: UserAction::Cancel,
                    },
                );
                return;
            }

            let (tx, rx) = mpsc::sync_channel::<UserAction>(1);
            let card = CardView::Approval {
                request_id: request_id.clone(),
                conversation_id,
                cwd,
                tool_name,
                context,
                model_name,
                created_at_ms: now_ms(),
                can_open_terminal: target.is_some(),
            };

            let snapshot = {
                let mut guard = state.lock().unwrap();
                guard.insert_approval(card, tx, target);
                guard.cards()
            };
            notifier.on_cards_changed(snapshot);

            // Wait for either a user decision or the hook disconnecting.
            let _ = stream.set_nonblocking(true);
            let mut probe = [0u8; 1];
            loop {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(action) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = write_server_msg(
                            &stream,
                            &IpcServerMessage::Decision {
                                request_id: request_id.clone(),
                                action,
                            },
                        );
                        break;
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        // Check if the hook closed its side of the socket.
                        match (&stream).read(&mut probe) {
                            Ok(0) => break,
                            Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => break,
                            _ => {}
                        }
                    }
                }
            }

            let removed_snapshot = {
                let mut guard = state.lock().unwrap();
                if guard.remove_card(&request_id) {
                    Some(guard.cards())
                } else {
                    None
                }
            };
            if let Some(snapshot) = removed_snapshot {
                notifier.on_cards_changed(snapshot);
            }
        }
        IpcRequest::TurnFinished {
            request_id,
            conversation_id,
            cwd,
            workspace_paths,
            last_user_input,
            final_output,
            termination_reason,
            origin,
            ..
        } => {
            if state.lock().unwrap().is_paused() {
                return;
            }
            let target = resolve_window_target(&origin, &cwd, &workspace_paths);
            if target.as_ref().is_some_and(is_window_foreground) {
                return;
            }
            let can_open_terminal = target.is_some();
            let card = CardView::Completion {
                request_id,
                conversation_id,
                cwd,
                last_user_input,
                final_output,
                termination_reason,
                created_at_ms: now_ms(),
                can_open_terminal,
            };
            let snapshot = {
                let mut guard = state.lock().unwrap();
                guard.insert_completion(card, target);
                guard.cards()
            };
            notifier.on_cards_changed(snapshot);
        }
    }
}

fn write_server_msg(mut stream: &TcpStream, msg: &IpcServerMessage) -> std::io::Result<()> {
    let mut json = serde_json::to_string(msg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    json.push('\n');
    stream.write_all(json.as_bytes())?;
    stream.flush()
}
