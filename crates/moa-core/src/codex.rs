//! Codex's rules in the core: called only for sessions whose `agent_kind` is Codex.

use crate::hook::{HookEnvelope, HookKind};
use crate::model::{AgentKind, SessionId};
use crate::state::State;

/// What a Codex tab moa launched shows until its first event.
pub const NOT_STARTED: &str = "not started yet";

/// Whether session `id` is a Codex session.
pub(crate) fn is_codex(state: &State, id: SessionId) -> bool {
    state
        .session(id)
        .is_some_and(|s| s.agent_kind == AgentKind::Codex)
}

/// Whether Codex event `env` under session `id`'s slot binds a conversation the session
/// hasn't got: `MOA_SESSION` is trusted for Codex, so the first event of any kind binds its
/// conversation, and so does a later one under an id the session hasn't had. A start is not
/// this: it rotates already.
pub(crate) fn binds(state: &State, id: SessionId, env: &HookEnvelope) -> bool {
    is_codex(state, id)
        && env.agent == AgentKind::Codex
        && !matches!(env.kind, HookKind::SessionStarted { .. })
        && !state
            .conversations_of(id)
            .any(|c| c.conversation_id == env.conversation_id)
}
