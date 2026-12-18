use serde::{Deserialize, Serialize};

/// Tools intercepted by `PreToolUse` for interactive desktop approval.
/// Verified on `agy` 1.5.30 during Phase 0.
pub const INTERCEPTED_TOOLS: &[&str] = &["run_command", "write_file", "edit_file", "ask_question"];

/// Returns `true` if the tool should be held for desktop approval.
pub fn is_intercepted_tool(tool_name: &str) -> bool {
    INTERCEPTED_TOOLS.contains(&tool_name)
}

/// User actions available on an approval card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserAction {
    /// Approve this single request once (option 1: "Yes, run command").
    Approve,
    /// Focus the originating terminal/window and hand back to Antigravity's prompt.
    OpenTerminal,
    /// Dismiss the popup without focusing and hand back to Antigravity's prompt.
    Cancel,
}

/// Reason a hook resolved without an explicit user button click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackReason {
    AppUnavailable,
    IpcError,
    HoldTimeout,
    ConnectionClosed,
}

/// Policy decision returned on stdout to Antigravity (`agy` 1.5.30).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum HookDecision {
    /// One-shot approval; honors explicit `permissions.deny` rules.
    AutoApprove,
    /// Hand the request back to Antigravity's normal terminal prompt.
    ForceAsk {
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Pass through to Antigravity's own policy without holding (e.g., headless or unintercepted tool).
    Allow,
}

impl HookDecision {
    /// Map an explicit user card action to the verified `agy` 1.5.30 hook decision.
    pub fn from_user_action(action: UserAction) -> Self {
        match action {
            UserAction::Approve => HookDecision::AutoApprove,
            UserAction::OpenTerminal => HookDecision::ForceAsk {
                reason: Some("Opened terminal for manual approval".to_string()),
            },
            UserAction::Cancel => HookDecision::ForceAsk {
                reason: None,
            },
        }
    }

    /// Map any failure/timeout to a safe handoff to Antigravity's prompt (never silently approve).
    pub fn from_fallback(reason: FallbackReason) -> Self {
        let msg = match reason {
            FallbackReason::AppUnavailable => "agy-pop desktop app is not running",
            FallbackReason::IpcError => "agy-pop IPC communication failed",
            FallbackReason::HoldTimeout => "agy-pop approval timed out",
            FallbackReason::ConnectionClosed => "agy-pop connection closed before decision",
        };
        HookDecision::ForceAsk {
            reason: Some(msg.to_string()),
        }
    }

    /// Normalize a decision for a specific intercepted tool.
    ///
    /// `ask_question` is an interactive user prompt rather than a permission-gated
    /// tool; returning `force_ask` causes `agy` to show a "grant permission" JSON
    /// prompt instead of its numbered question UI, so map it to `Allow`.
    pub fn for_tool(self, tool_name: &str) -> Self {
        if tool_name == "ask_question" && matches!(self, HookDecision::ForceAsk { .. }) {
            HookDecision::Allow
        } else {
            self
        }
    }

    /// Serialize to compact JSON for `agy` hook stdout.
    pub fn to_stdout_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| r#"{"decision":"force_ask"}"#.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_actions_map_to_verified_decisions() {
        assert_eq!(
            HookDecision::from_user_action(UserAction::Approve).to_stdout_json(),
            r#"{"decision":"auto_approve"}"#
        );
        assert_eq!(
            HookDecision::from_user_action(UserAction::Cancel).to_stdout_json(),
            r#"{"decision":"force_ask"}"#
        );
        let open_term = HookDecision::from_user_action(UserAction::OpenTerminal);
        assert!(matches!(open_term, HookDecision::ForceAsk { reason: Some(_) }));
    }

    #[test]
    fn fallback_never_approves() {
        for reason in [
            FallbackReason::AppUnavailable,
            FallbackReason::IpcError,
            FallbackReason::HoldTimeout,
            FallbackReason::ConnectionClosed,
        ] {
            let decision = HookDecision::from_fallback(reason);
            assert!(matches!(decision, HookDecision::ForceAsk { .. }));
        }
    }

    #[test]
    fn ask_question_never_returns_force_ask() {
        assert_eq!(
            HookDecision::from_user_action(UserAction::OpenTerminal).for_tool("ask_question"),
            HookDecision::Allow
        );
        assert_eq!(
            HookDecision::from_user_action(UserAction::Cancel).for_tool("ask_question"),
            HookDecision::Allow
        );
        assert_eq!(
            HookDecision::from_fallback(FallbackReason::HoldTimeout).for_tool("ask_question"),
            HookDecision::Allow
        );
        assert!(matches!(
            HookDecision::from_user_action(UserAction::Cancel).for_tool("run_command"),
            HookDecision::ForceAsk { .. }
        ));
    }

    #[test]
    fn intercepted_tools_match_phase0() {
        assert!(is_intercepted_tool("run_command"));
        assert!(is_intercepted_tool("write_file"));
        assert!(is_intercepted_tool("edit_file"));
        assert!(is_intercepted_tool("ask_question"));
        assert!(!is_intercepted_tool("read_file"));
    }
}
