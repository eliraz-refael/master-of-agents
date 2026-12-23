//! Codex's rules in the core: called only for sessions whose `agent_kind` is Codex.

use std::path::{Path, PathBuf};

use crate::change::Change;
use crate::config::AccountName;
use crate::core::{Tx, fold_in, post_commit};
use crate::effect::{Effect, TimerKey, rearm};
use crate::hook::{HookEnvelope, HookKind, StartSource};
use crate::model::{Activity, AgentKind, Lifecycle, PaneBinding, Session, SessionId, Trust};
use crate::state::State;
use crate::worktree::main_checkout;
use crate::{Now, UtcMs};

/// What a Codex tab moa launched shows until its first event.
pub const NOT_STARTED: &str = "not started yet";

/// Whether `q` is a full Codex conversation id, as Codex prints one: a UUID, 36 characters,
/// hex (either case) in groups of 8-4-4-4-12 joined by `-`. Taken as given: nothing is
/// trimmed. Nothing shorter is ever looked up in a Codex folder or made a session.
pub fn full_id(q: &str) -> bool {
    let groups: Vec<&str> = q.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The `-c` setting a resume carries: Codex runs in the folder the session has, not in one
/// it picks from the conversation.
pub const RESUME_CWD: &str = "tui.resume_cwd=\"session\"";

/// moa's own rules file for a Codex account: one `prefix_rule` for each of `moactl`'s peer
/// verbs, so a Codex agent in a moa tab runs them outside its sandbox without an approval.
pub const MOA_RULES: &str = "\
# moa's own rules: they let a Codex agent in a moa tab message its peers without an
# approval each time. moa rewrites this file when its text changes; yours is default.rules.
prefix_rule(pattern=[\"moactl\", \"peers\"], decision=\"allow\")
prefix_rule(pattern=[\"moactl\", \"ask\"], decision=\"allow\")
prefix_rule(pattern=[\"moactl\", \"asks\"], decision=\"allow\")
prefix_rule(pattern=[\"moactl\", \"reply\"], decision=\"allow\")
";

/// Where moa's rules file is in the account whose store folder is `store`.
pub fn rules_file(store: &Path) -> PathBuf {
    store.join("rules").join("moa.rules")
}

/// The write that puts [`MOA_RULES`] in `store`, before the Codex launch that needs it; `None`
/// when the file already holds exactly that. A read that fails counts as a file that differs.
pub(crate) fn rules_write(state: &State, store: &Path) -> Option<Effect> {
    let path = rules_file(store);
    match (state.deps().read_text)(&path) {
        Ok(Some(text)) if text == MOA_RULES => None,
        _ => Some(Effect::WriteFile {
            path,
            text: MOA_RULES.to_string(),
            req: None,
        }),
    }
}

/// What an Esc'd turn shows.
pub const INTERRUPTED: &str = "interrupted";

/// What a Codex tab shows while Codex asks whether to trust its folder: no hook event comes
/// while that screen is up.
pub const TRUST_NEED: &str = "Codex is asking whether to trust this folder";

/// How long after a read that found the entry missing `config.toml` is read again.
pub const TRUST_POLL_MS: i64 = 2_000;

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
    /// The text of the question that is open: it is held until the user's next message.
    pub question: Option<String>,
    /// A resume by id opened the session's tab and nothing has been heard since: if the tab
    /// goes by itself now, Codex had no such conversation to serve.
    pub resuming: bool,
}

/// Whether session `id`'s tab is a resume by id that nothing has been heard from.
pub(crate) fn resuming(state: &State, id: SessionId) -> bool {
    state.codex.get(&id).is_some_and(|m| m.resuming)
}

/// Marks session `id` as resuming by id: [`remember`] clears it with the first event, and a
/// session put to sleep or ended drops its memory altogether.
pub(crate) fn mark_resuming(state: &mut State, id: SessionId) {
    state.codex.entry(id).or_default().resuming = true;
}

/// Takes the resuming mark off session `id`: its launch never happened (a reload dropped the
/// commit, and the window with it), so the tab it still has is not a resume's.
pub(crate) fn unmark_resuming(state: &mut State, id: SessionId) {
    if let Some(mem) = state.codex.get_mut(&id) {
        mem.resuming = false;
    }
}

/// What the activity row of a resume that Codex couldn't serve says, for session `s`.
pub(crate) fn resume_failed_text(s: &Session) -> String {
    let name = s.account.as_deref().unwrap_or("its account");
    format!(
        "Codex stopped before the conversation came back: it may have no such conversation in {name}'s folder; start it fresh with moactl open"
    )
}

/// The question session `id` holds open, if any.
pub(crate) fn question_of(state: &State, id: SessionId) -> Option<&str> {
    state.codex.get(&id)?.question.as_deref()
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
/// it, and a failed request is retried. `question` is the one the session holds open
/// ([`question_of`]): when a need clears or a turn ends, the session goes back to asking it
/// instead of working or idling. The question on show needs no memory to be held.
pub(crate) fn transition(before: &Session, env: &HookEnvelope, question: Option<&str>) -> Session {
    let mut s = crate::hooks::transition(before, env);
    if matches!(env.kind, HookKind::NeedsCleared) && before.activity == Activity::Failed {
        s.activity = Activity::Working;
        s.activity_why = s.last_prompt.clone();
    }
    let on_show = (before.activity == Activity::NeedsAnswer)
        .then(|| before.activity_why.clone())
        .flatten();
    let held = on_show.or_else(|| question.map(str::to_string));
    if let Some(why) = held
        && matches!(
            env.kind,
            HookKind::TurnEnded { .. } | HookKind::NeedsCleared
        )
        && matches!(s.activity, Activity::Working | Activity::Idle)
    {
        s.activity = Activity::NeedsAnswer;
        s.activity_why = Some(why);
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
    mem.resuming = false;
    // A compaction keeps the activity (the turn goes on), so the question and the turn it
    // rests on are kept too.
    let compacted = matches!(
        applied,
        HookKind::SessionStarted {
            source: StartSource::Compact
        }
    );
    match (original, applied) {
        (HookKind::Prompted { turn, .. }, HookKind::TurnStarted { .. }) => {
            mem.turn = Some(turn.clone());
        }
        (HookKind::Prompted { turn, .. }, HookKind::Steered { .. }) if mem.turn.is_none() => {
            mem.turn = Some(turn.clone());
        }
        _ => {}
    }
    if matches!(original, HookKind::Prompted { .. })
        || matches!(applied, HookKind::TurnInterrupted)
        || (matches!(applied, HookKind::SessionStarted { .. }) && !compacted)
    {
        mem.question = None;
    }
    match applied {
        HookKind::NeedsAnswer { what } => mem.question = Some(what.clone()),
        HookKind::SessionStarted { .. } if compacted => {}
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
/// turn finishing (it leaves `last_turn_end_at` alone, as a turn's end moves it); the trust
/// need clearing, which isn't a turn finishing either; or a tab back to not started yet.
pub(crate) fn tells_nothing(before: &Session, after: &Session) -> bool {
    let codex = after.agent_kind == AgentKind::Codex;
    let interrupted = before.lifecycle == Lifecycle::Live
        && after.activity == Activity::Idle
        && after.activity_why.as_deref() == Some(INTERRUPTED)
        && after.last_turn_end_at == before.last_turn_end_at;
    let trusted = shows_trust_need(before)
        && !matches!(
            after.activity,
            Activity::NeedsPermission | Activity::NeedsAnswer
        );
    let not_started = before.lifecycle == Lifecycle::Live
        && after.activity == Activity::Idle
        && after.activity_why.as_deref() == Some(NOT_STARTED);
    codex && (interrupted || trusted || not_started)
}

/// Whether Codex session `s`, in its tab `b`, sits at its prompt, so text pasted there is a
/// prompt: moa started the tab (`tracked`, so its hooks reach moa) and it is `Idle` (a failed
/// request is not a turn's end for Codex), and either its last turn was interrupted since the
/// binding, or a turn has ended in this tab since it was bound and no new conversation has
/// started since. A turn's end always sets a why, a new conversation's start clears it, and a
/// resume or an open sets [`NOT_STARTED`], so an event that changes nothing (a compaction's
/// start, a need cleared) leaves the answer as it was. Read from the saved row and binding
/// alone.
pub(crate) fn at_prompt(s: &Session, b: &PaneBinding) -> bool {
    let since_bound = |t: Option<UtcMs>| t.is_some_and(|t| t >= b.bound_at);
    let why = s.activity_why.as_deref();
    let interrupted = why == Some(INTERRUPTED) && since_bound(s.activity_at);
    let ended = why.is_some_and(|w| w != NOT_STARTED) && since_bound(s.last_turn_end_at);
    b.tracked && s.activity == Activity::Idle && (interrupted || ended)
}

/// Whether `s` shows the trust need: a live Codex session that waits on Codex's question.
fn shows_trust_need(s: &Session) -> bool {
    s.agent_kind == AgentKind::Codex
        && s.lifecycle == Lifecycle::Live
        && s.activity == Activity::NeedsPermission
        && s.activity_why.as_deref() == Some(TRUST_NEED)
}

/// The folder Codex keys its trust on for a session started in `folder`: the main checkout
/// of its repository, else the folder, spelled by `Deps::canonical`.
pub(crate) fn trust_root(state: &State, folder: &Path) -> PathBuf {
    let deps = state.deps();
    let root = main_checkout(folder, deps.is_dir).unwrap_or_else(|| folder.to_path_buf());
    (deps.canonical)(&root)
}

/// What `config.toml` says of the folder session `s` started in, when `s` is a Codex
/// session whose account is listed and which has one.
fn read_trust(state: &State, s: &Session) -> Option<Trust> {
    let name = AccountName::parse(s.account.as_deref()?).ok()?;
    let store = &state.config().accounts.get(&name)?.store;
    let folder = Path::new(s.start_cwd.as_deref()?);
    Some((state.deps().codex_trust)(
        store,
        &trust_root(state, folder),
    ))
}

/// The session `s` as it is saved with its tab just bound, with the trust need, when it is a
/// Codex tab not started yet and Codex has no entry for its folder: Codex asks, and sends
/// no event while it does. Committed with the binding. No time moves.
pub(crate) fn on_bind(state: &State, s: &Session) -> Option<Session> {
    let fresh = s.agent_kind == AgentKind::Codex
        && s.lifecycle == Lifecycle::Live
        && s.activity == Activity::Idle
        && s.activity_why.as_deref() == Some(NOT_STARTED);
    if !fresh || read_trust(state, s)? != Trust::NoEntry {
        return None;
    }
    Some(Session {
        activity: Activity::NeedsPermission,
        activity_why: Some(TRUST_NEED.to_string()),
        ..s.clone()
    })
}

/// Runs at the end of every input. When `fired` (the trust timer), reads `config.toml` again
/// for each live Codex session that shows the trust need: once Codex has the entry, or the
/// file can't be read, the session is not started yet again, in one commit that says
/// nothing to the console. Then the timer is armed [`TRUST_POLL_MS`] on while any session
/// still shows the need, else cancelled. Nothing is read, or logged, when not `fired`.
pub(crate) fn run(state: &mut State, now: &Now, fired: bool, fx: &mut Vec<Effect>) {
    if fired {
        state.trust_at = None;
        clear_trusted(state, now, fx);
    }
    let asking = state.sessions().any(shows_trust_need);
    let next = asking.then(|| state.trust_at.unwrap_or(UtcMs(now.wall.0 + TRUST_POLL_MS)));
    fx.extend(rearm(&mut state.trust_at, TimerKey::Trust, next, fired));
}

/// Gives every session showing the trust need that Codex no longer asks about its idle
/// state back, committed together.
fn clear_trusted(state: &mut State, now: &Now, fx: &mut Vec<Effect>) {
    let changes: Vec<Change> = state
        .sessions()
        .filter(|s| shows_trust_need(s))
        // An account that is gone, or a session with no folder, can't be read: as `Unknown`.
        .filter(|s| read_trust(state, s) != Some(Trust::NoEntry))
        .map(|s| {
            Change::Session(Session {
                activity: Activity::Idle,
                activity_why: Some(NOT_STARTED.to_string()),
                ..s.clone()
            })
        })
        .collect();
    if changes.is_empty() {
        return;
    }
    let mut tx = Tx::new(now);
    // A refused write leaves the need showing, and the timer reads again.
    if tx.commit(state, changes).is_ok() {
        fold_in(fx, post_commit(state, tx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::event_of;
    use crate::live::tests::session;
    use crate::state::EventWhat;

    #[test]
    fn full_id_takes_only_a_whole_uuid() {
        for yes in [
            "01b0c000-0000-7000-8000-000000000001",
            "01B0C000-0000-7000-8000-00000000000A",
        ] {
            assert!(full_id(yes), "{yes}");
        }
        for no in [
            "",
            "01b0c000",
            "01b0c000-0000-7000-8000-000000000001 ",
            " 01b0c000-0000-7000-8000-000000000001",
            "01b0c000-0000-7000-8000-000000000001\n",
            "01b0c000-0000-7000-8000-00000000000g",
            "01b0c000000070008000000000000001----",
            "01b0c000-0000-7000-8000-0000000000012",
            "01b0c000-0000-7000-8000-00000000000/",
            "../b0c000-0000-7000-8000-000000000001",
            "01b0c000-0000-7000-8000-0000000000..",
        ] {
            assert!(!full_id(no), "{no:?}");
        }
    }

    #[test]
    fn moas_rules_allow_the_peer_verbs_the_note_names() {
        let verbs: Vec<&str> = MOA_RULES
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| {
                l.strip_prefix("prefix_rule(pattern=[\"moactl\", \"")
                    .and_then(|r| r.strip_suffix("\"], decision=\"allow\")"))
                    .unwrap_or_else(|| panic!("not a rule or a comment: {l}"))
            })
            .collect();
        assert_eq!(verbs, ["peers", "ask", "asks", "reply"]);
        assert!(MOA_RULES.ends_with(")\n") && !MOA_RULES.ends_with("\n\n"));
        for v in verbs {
            let named = crate::peers::CODEX_PEERS_NOTE;
            assert!(
                named.contains(&format!("`moactl {v}`")) || named.contains(&format!("`{v}`")),
                "the Codex note doesn't name {v}"
            );
        }
    }

    #[test]
    fn the_rules_file_is_in_the_stores_rules_folder() {
        assert_eq!(
            rules_file(Path::new("/h/.codex-c")),
            Path::new("/h/.codex-c/rules/moa.rules")
        );
    }

    #[test]
    fn a_session_coming_back_live_not_started_is_still_announced() {
        let not_started = Session {
            agent_kind: AgentKind::Codex,
            activity: Activity::Idle,
            activity_why: Some(NOT_STARTED.into()),
            ..session()
        };
        let ended = Session {
            lifecycle: Lifecycle::Ended,
            ..not_started.clone()
        };
        let live = Session {
            lifecycle: Lifecycle::Live,
            ..not_started
        };
        assert_eq!(event_of(Some(&ended), &live), Some(EventWhat::Started));
        assert!(!tells_nothing(&ended, &live));
    }

    #[test]
    fn a_session_coming_back_live_interrupted_is_still_announced() {
        let interrupted = Session {
            agent_kind: AgentKind::Codex,
            activity: Activity::Idle,
            activity_why: Some(INTERRUPTED.into()),
            ..session()
        };
        let ended = Session {
            lifecycle: Lifecycle::Ended,
            ..interrupted.clone()
        };
        let live = Session {
            lifecycle: Lifecycle::Live,
            ..interrupted
        };
        assert_eq!(event_of(Some(&ended), &live), Some(EventWhat::Started));
        assert!(!tells_nothing(&ended, &live));
    }
}
