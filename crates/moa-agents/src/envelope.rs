//! The envelope fields every agent's normalizer fills the same way.

use moa_core::UtcMs;
use moa_core::hook::{HookEnvelope, HookKind, HookLine, tmux_socket};
use serde_json::Value;

/// A string field of a payload.
pub(crate) fn text<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload.get(key)?.as_str()
}

/// The envelope of `line` for a conversation and what its hook means. The agent supplies
/// what only it knows: its `store_dir`, from its own env var.
pub(crate) fn envelope(
    line: &HookLine,
    conversation_id: String,
    kind: HookKind,
    store_dir: Option<String>,
) -> HookEnvelope {
    HookEnvelope {
        agent: line.agent,
        slot: line.env.moa_session.clone(),
        pane: line.env.tmux_pane.clone(),
        tmux_socket: line
            .env
            .tmux
            .as_deref()
            .and_then(tmux_socket)
            .map(str::to_string),
        brain: line.env.moa_brain.clone(),
        store_dir,
        conversation_id,
        kind,
        at: UtcMs(line.at_ns / 1_000_000),
        at_ns: line.at_ns,
        pid: line.pid,
        seq: line.seq,
        cwd: text(&line.payload, "cwd").map(str::to_string),
        transcript_path: text(&line.payload, "transcript_path").map(str::to_string),
    }
}
