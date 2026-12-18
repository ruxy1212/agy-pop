use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use agy_pop_lib::contract::UserAction;
use agy_pop_lib::hook::handle_hook_input;
use agy_pop_lib::ipc::{
    bind_localhost_listener, generate_token, write_endpoint_file, IpcEndpoint, OriginMetadata,
    ToolContext,
};
use agy_pop_lib::server::{start_ipc_server, CardView, PopState, UiNotifier};

struct TestNotifier {
    updates: Mutex<Vec<Vec<CardView>>>,
}

impl TestNotifier {
    fn new() -> Self {
        Self {
            updates: Mutex::new(Vec::new()),
        }
    }
}

impl UiNotifier for TestNotifier {
    fn on_cards_changed(&self, cards: Vec<CardView>) {
        self.updates.lock().unwrap().push(cards);
    }
}

fn temp_ipc_path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "agy-pop-acc-{}-{}-{}.json",
        name,
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn start_test_server(ipc_path: &std::path::Path) -> (Arc<Mutex<PopState>>, Arc<TestNotifier>) {
    // SAFETY: tests use unique AGY_POP_IPC_FILE per test or pass ipc_path directly.
    // Note: start_ipc_server uses ipc_file_path(), so we set AGY_POP_IPC_FILE here
    // and serialize tests that mutate env, OR use a dedicated helper.
    unsafe {
        std::env::set_var("AGY_POP_IPC_FILE", ipc_path);
    }
    let state = Arc::new(Mutex::new(PopState::new(ipc_path.to_path_buf())));
    let notifier = Arc::new(TestNotifier::new());
    start_ipc_server(Arc::clone(&state), Arc::clone(&notifier) as Arc<dyn UiNotifier>).unwrap();
    (state, notifier)
}

#[test]
fn acceptance_suite_end_to_end() {
    let ipc_path = temp_ipc_path("e2e");
    let (state, _notifier) = start_test_server(&ipc_path);

    // 1. Command approval -> Approve
    {
        let p = ipc_path.clone();
        let h = thread::spawn(move || {
            let stdin = r#"{"hookEventName":"PreToolUse","conversationId":"sess-1","cwd":"C:\\proj","toolCall":{"id":"cmd-1","name":"run_command","args":{"CommandLine":"echo acceptance-one","toolSummary":"Echo"}}}"#;
            handle_hook_input(
                stdin,
                Some("PreToolUse"),
                &p,
                Duration::from_secs(5),
                OriginMetadata::default(),
                false,
            )
        });

        // Wait for card to arrive.
        let mut seen = false;
        for _ in 0..50 {
            let cards = state.lock().unwrap().cards();
            if cards.len() == 1 {
                if let CardView::Approval {
                    request_id,
                    context: ToolContext::Command { command_line, .. },
                    ..
                } = &cards[0]
                {
                    assert_eq!(request_id, "cmd-1");
                    assert_eq!(command_line, "echo acceptance-one");
                    state.lock().unwrap().resolve_approval("cmd-1", UserAction::Approve);
                    seen = true;
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(seen, "command approval card did not appear");
        assert_eq!(h.join().unwrap(), r#"{"decision":"auto_approve"}"#);
    }

    // 2. File approval (write_file) -> Cancel (force_ask, not deny)
    {
        let p = ipc_path.clone();
        let h = thread::spawn(move || {
            let stdin = r#"{"hookEventName":"PreToolUse","conversationId":"sess-1","cwd":"C:\\proj","toolCall":{"id":"wf-1","name":"write_file","args":{"Path":"C:\\proj\\a.txt","Content":"hello","Overwrite":true}}}"#;
            handle_hook_input(
                stdin,
                Some("PreToolUse"),
                &p,
                Duration::from_secs(5),
                OriginMetadata::default(),
                false,
            )
        });

        let mut seen = false;
        for _ in 0..50 {
            let cards = state.lock().unwrap().cards();
            if cards.len() == 1 {
                if let CardView::Approval {
                    context: ToolContext::WriteFile { path, content, .. },
                    ..
                } = &cards[0]
                {
                    assert_eq!(path, "C:\\proj\\a.txt");
                    assert_eq!(content, "hello");
                    state.lock().unwrap().resolve_approval("wf-1", UserAction::Cancel);
                    seen = true;
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(seen, "write_file approval card did not appear");
        assert_eq!(h.join().unwrap(), r#"{"decision":"force_ask"}"#);
    }

    // 3. Stop event -> Completion card, returns {} immediately
    {
        let stdin = r#"{"hookEventName":"Stop","conversationId":"sess-1","cwd":"C:\\proj","fullyIdle":true,"lastUserInput":"Build it","terminationReason":"NO_TOOL_CALL"}"#;
        let out = handle_hook_input(
            stdin,
            Some("Stop"),
            &ipc_path,
            Duration::from_secs(5),
            OriginMetadata::default(),
            false,
        );
        assert_eq!(out, "{}");
        let mut completion_id = None;
        for _ in 0..50 {
            let cards = state.lock().unwrap().cards();
            if let Some(CardView::Completion { request_id, .. }) = cards.first() {
                completion_id = Some(request_id.clone());
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let req_id = completion_id.expect("completion card did not appear");
        assert!(state.lock().unwrap().remove_card(&req_id));
        assert!(state.lock().unwrap().is_empty());
    }

    // 4. Two concurrent sessions -> independent decisions
    {
        let p1 = ipc_path.clone();
        let h1 = thread::spawn(move || {
            let stdin = r#"{"hookEventName":"PreToolUse","conversationId":"sess-A","cwd":"C:\\projA","toolCall":{"id":"req-A","name":"run_command","args":{"CommandLine":"echo A"}}}"#;
            handle_hook_input(
                stdin,
                Some("PreToolUse"),
                &p1,
                Duration::from_secs(5),
                OriginMetadata::default(),
                false,
            )
        });
        let p2 = ipc_path.clone();
        let h2 = thread::spawn(move || {
            let stdin = r#"{"hookEventName":"PreToolUse","conversationId":"sess-B","cwd":"C:\\projB","toolCall":{"id":"req-B","name":"edit_file","args":{"Path":"C:\\projB\\b.txt","Target":"old","Replacement":"new"}}}"#;
            handle_hook_input(
                stdin,
                Some("PreToolUse"),
                &p2,
                Duration::from_secs(5),
                OriginMetadata::default(),
                false,
            )
        });

        let mut both_seen = false;
        for _ in 0..50 {
            let cards = state.lock().unwrap().cards();
            if cards.len() == 2 {
                both_seen = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(both_seen, "two concurrent cards did not appear together");

        // Resolve in reverse order: B -> OpenTerminal, A -> Approve
        state
            .lock()
            .unwrap()
            .resolve_approval("req-B", UserAction::OpenTerminal);
        state
            .lock()
            .unwrap()
            .resolve_approval("req-A", UserAction::Approve);

        assert_eq!(h1.join().unwrap(), r#"{"decision":"auto_approve"}"#);
        let out_b = h2.join().unwrap();
        assert!(out_b.contains(r#""decision":"force_ask""#));
    }

    // 5. Headless session is never held
    {
        let stdin = r#"{"hookEventName":"PreToolUse","conversationId":"sess-h","cwd":"C:\\proj","toolCall":{"id":"h-1","name":"run_command","args":{"CommandLine":"echo headless"}}}"#;
        let out = handle_hook_input(
            stdin,
            Some("PreToolUse"),
            &ipc_path,
            Duration::from_secs(5),
            OriginMetadata::default(),
            true,
        );
        assert_eq!(out, r#"{"decision":"allow"}"#);
        assert!(state.lock().unwrap().is_empty());
    }

    // 6. Mid-hold disconnect / app shutdown returns force_ask
    {
        let drop_path = temp_ipc_path("drop");
        let (listener, port) = bind_localhost_listener().unwrap();
        write_endpoint_file(
            &drop_path,
            &IpcEndpoint {
                port,
                token: generate_token(),
                pid: std::process::id(),
            },
        )
        .unwrap();

        let srv = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            drop(stream); // Simulate app crash/close mid-request
        });

        let stdin = r#"{"hookEventName":"PreToolUse","conversationId":"sess-d","cwd":"C:\\proj","toolCall":{"id":"d-1","name":"run_command","args":{"CommandLine":"echo drop"}}}"#;
        let out = handle_hook_input(
            stdin,
            Some("PreToolUse"),
            &drop_path,
            Duration::from_secs(5),
            OriginMetadata::default(),
            false,
        );
        srv.join().unwrap();
        let _ = std::fs::remove_file(&drop_path);
        assert!(out.contains(r#""decision":"force_ask""#));
    }

    let _ = std::fs::remove_file(&ipc_path);
}
