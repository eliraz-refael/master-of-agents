//! Codex's rules in the core: called only for sessions whose `agent_kind` is Codex.

use crate::hook::{HookEnvelope, HookKind};
use crate::model::{Activity, AgentKind, Session, SessionId};
use crate::state::State;

/// What a Codex tab moa launched shows until its first event.
pub const NOT_STARTED: &str = "not started yet";

/// What an Esc'd turn shows.
pub const INTERRUPTED: &str = "interrupted";

/// What a question's reply shows, instead of its text.
pub const ANSWERED: &str = "answered its question";

/// How the prompt that carries a question's reply starts.
pub const REPLY_MARK: &str = "<send_user_message_question_reply>";

/// What the rules remember of one Codex session between events. In memory only.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) struct CodexMem {
    /// The turn the session is in, by Codex's `turn_id`: a prompt under it is a steer.
    pub turn: Option<String>,
    /// The subagent whose permission request the session waits on; none for the main thread's.
    pub need_thread: Option<String>,
}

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

/// The kind the shared path applies for Codex event `env` of session `id`, now `before`, or
/// `None` when it changes nothing.
pub(crate) fn mapped(
    state: &State,
    id: SessionId,
    before: &Session,
    env: &HookEnvelope,
) -> Option<HookKind> {
    let mem = state.codex.get(&id).cloned().unwrap_or_default();
    let waiting = before.activity == Activity::NeedsPermission;
    match &env.kind {
        HookKind::Prompted { prompt, .. } if prompt.starts_with(REPLY_MARK) => {
            Some(HookKind::Steered {
                prompt: ANSWERED.into(),
            })
        }
        HookKind::Prompted { turn, prompt } if mem.turn.as_ref() == Some(turn) => {
            Some(HookKind::Steered {
                prompt: prompt.clone(),
            })
        }
        HookKind::Prompted { prompt, .. } => Some(HookKind::TurnStarted {
            prompt: prompt.clone(),
        }),
        HookKind::SubagentNeedsPermission { tool, .. } => {
            Some(HookKind::NeedsPermission { tool: tool.clone() })
        }
        HookKind::SubagentCleared { thread } => {
            (waiting && mem.need_thread.as_ref() == Some(thread)).then_some(HookKind::NeedsCleared)
        }
        HookKind::NeedsCleared if waiting && mem.need_thread.is_some() => None,
        kind => Some(kind.clone()),
    }
}

/// [`crate::hooks::transition`] for a Codex session: a question outlives the turn that asked
/// it, and a failed request is retried.
pub(crate) fn transition(before: &Session, env: &HookEnvelope) -> Session {
    let mut s = crate::hooks::transition(before, env);
    let asking = before.activity == Activity::NeedsAnswer;
    match &env.kind {
        HookKind::TurnEnded { .. } | HookKind::NeedsCleared if asking => {
            s.activity = before.activity;
            s.activity_why = before.activity_why.clone();
        }
        HookKind::NeedsCleared if before.activity == Activity::Failed => {
            s.activity = Activity::Working;
            s.activity_why = s.last_prompt.clone();
        }
        _ => {}
    }
    s
}

/// Updates session `id`'s memory after `original`, the kind Codex sent, was applied as
/// `applied` and left the session as `after`. Run only for an event that was applied.
pub(crate) fn remember(
    state: &mut State,
    id: SessionId,
    original: &HookKind,
    applied: &HookKind,
    after: &Session,
) {
    let mem = state.codex.entry(id).or_default();
    match (original, applied) {
        (HookKind::Prompted { turn, .. }, HookKind::TurnStarted { .. }) => {
            mem.turn = Some(turn.clone());
        }
        (HookKind::Prompted { turn, .. }, HookKind::Steered { .. }) if mem.turn.is_none() => {
            mem.turn = Some(turn.clone());
        }
        _ => {}
    }
    match applied {
        HookKind::TurnEnded { .. }
        | HookKind::TurnInterrupted
        | HookKind::SessionStarted { .. } => mem.turn = None,
        HookKind::NeedsPermission { .. } => {
            mem.need_thread = match original {
                HookKind::SubagentNeedsPermission { thread, .. } => Some(thread.clone()),
                _ => None,
            };
        }
        _ => {}
    }
    if after.activity != Activity::NeedsPermission {
        mem.need_thread = None;
    }
}

/// Whether the change to `after` tells the console nothing: an interrupt, which isn't a
/// turn finishing. An interrupt leaves `last_turn_end_at` alone, as a turn's end moves it.
pub(crate) fn tells_nothing(before: &Session, after: &Session) -> bool {
    after.agent_kind == AgentKind::Codex
        && after.activity == Activity::Idle
        && after.activity_why.as_deref() == Some(INTERRUPTED)
        && after.last_turn_end_at == before.last_turn_end_at
}
