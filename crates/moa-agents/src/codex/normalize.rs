//! Codex's hook payloads, normalized into the agent-independent `HookEnvelope` (design
//! section 3, the map). Anything moa doesn't subscribe to, can't attribute to a conversation
//! or that the reviewer or a subagent sends without meaning for the turn is `None`. A prompt
//! and a last message come whole, and the transcript is never read.

use moa_core::hook::{HOOK_LINE_V, HookEnvelope, HookKind, HookLine, StartSource};
use serde_json::Value;

use crate::envelope::{envelope, text};

/// The model of Codex's approval reviewer: its events change nothing.
pub const REVIEWER_MODEL: &str = "codex-auto-review";
/// The tool Codex asks the user a question with.
pub const QUESTION_TOOL: &str = "request_user_input_async";

/// What a failed model request says when it says nothing: `error` is a string, or an object
/// with a `message`; an empty one says nothing.
fn failure(payload: &Value) -> String {
    let error = payload.get("error");
    error
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| error?.get("message")?.as_str().filter(|s| !s.is_empty()))
        .unwrap_or("the model request failed")
        .to_string()
}

/// The question a `PreToolUse` of the question tool asks.
fn question(payload: &Value) -> HookKind {
    HookKind::NeedsAnswer {
        what: payload
            .pointer("/tool_input/questions/0/title")
            .and_then(Value::as_str)
            .unwrap_or("a question")
            .to_string(),
    }
}

/// What a subagent's hook means. It never starts, ends or moves the turn.
fn subagent_kind(payload: &Value, event: &str, thread: &str) -> Option<HookKind> {
    let thread = thread.to_string();
    match event {
        "PermissionRequest" => Some(HookKind::SubagentNeedsPermission {
            thread,
            tool: text(payload, "tool_name").unwrap_or("a tool").to_string(),
        }),
        "PostToolUse" | "PreModelRequest" => Some(HookKind::SubagentCleared { thread }),
        "PreToolUse" if text(payload, "tool_name") == Some(QUESTION_TOOL) => {
            Some(question(payload))
        }
        _ => None,
    }
}

/// What a main-thread hook means, or `None` when it never changes a session's state.
fn main_kind(payload: &Value, event: &str) -> Option<HookKind> {
    Some(match event {
        "SessionStart" => HookKind::SessionStarted {
            source: StartSource::from_word(text(payload, "source").unwrap_or("")),
        },
        "UserPromptSubmit" => HookKind::Prompted {
            turn: text(payload, "turn_id").unwrap_or("").to_string(),
            prompt: text(payload, "prompt").unwrap_or("").to_string(),
        },
        "PermissionRequest" => HookKind::NeedsPermission {
            tool: text(payload, "tool_name").unwrap_or("a tool").to_string(),
        },
        "PreToolUse" if text(payload, "tool_name") == Some(QUESTION_TOOL) => question(payload),
        "PostToolUse" | "PreModelRequest" => HookKind::NeedsCleared,
        "PostModelRequest" if text(payload, "status") == Some("failed") => HookKind::TurnFailed {
            error: failure(payload),
        },
        "Stop" => HookKind::TurnEnded {
            last_message: text(payload, "last_assistant_message")
                .unwrap_or("")
                .to_string(),
        },
        "Interrupt" => HookKind::TurnInterrupted,
        _ => return None,
    })
}

/// Turns one Codex hook line into an envelope. `None` means the line is not for the core:
/// another version, no conversation id (hooks never see `CODEX_THREAD_ID`, so there is no env
/// fallback), the reviewer's, or an event that never changes state.
pub fn normalize(line: &HookLine) -> Option<HookEnvelope> {
    if line.v != HOOK_LINE_V {
        return None;
    }
    let payload = &line.payload;
    let conversation_id = text(payload, "session_id").filter(|id| !id.is_empty())?;
    if text(payload, "model") == Some(REVIEWER_MODEL) {
        return None;
    }
    let event = text(payload, "hook_event_name")?;
    let kind = match text(payload, "agent_id").filter(|id| !id.is_empty()) {
        Some(thread) => subagent_kind(payload, event, thread)?,
        None => main_kind(payload, event)?,
    };
    Some(envelope(
        line,
        conversation_id.to_string(),
        kind,
        line.env.codex_home.clone(),
    ))
}
