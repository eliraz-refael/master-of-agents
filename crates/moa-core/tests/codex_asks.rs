//! When a Codex tab takes text: only at its prompt after a turn's end or an interrupt, its
//! hooks reaching moa, and never before. An ask or a send is held until then, pasted as for
//! Claude, and its Enter is held while a turn runs.

mod common;

use moa_core::UtcMs;
use moa_core::asks::ASK_ENTER_MS;
use moa_core::effect::Effect;
use moa_core::hook::{HookKind, StartSource};
use moa_core::model::{Activity, AskStatus, ReportKind};
use moa_core::op::ConnId;
use moa_core::op::Op;
use moa_core::state::Snapshot;
use moa_core::tmux::cmd::Cmd;
use moa_core::tmux::ids::PaneId;

use common::asks::*;

const TEXT: &str = "How is it going?";

fn pane() -> PaneId {
    PaneId(1)
}

fn pastes(fx: &[Effect]) -> usize {
    typed(fx)
        .iter()
        .filter(|c| c.name() == "paste-buffer")
        .count()
}

fn status_of(r: &Rig, id: i64) -> AskStatus {
    r.row(id).status
}

fn send(r: &mut Rig, ms: i64) -> Vec<Effect> {
    let op = Op::Send {
        session: "Kite".into(),
        text: TEXT.into(),
        task: None,
    };
    r.op(1, moa(), op, ms)
}

/// Kite is the Codex session; Beacon (Claude) asks it.
fn ask_kite(r: &mut Rig) -> Vec<Effect> {
    ask_kite_at(r, T0)
}

/// [`ask_kite`] at `ms`.
fn ask_kite_at(r: &mut Rig, ms: i64) -> Vec<Effect> {
    let op = Op::Ask {
        to: "Kite".into(),
        text: TEXT.into(),
        timeout_s: 540,
    };
    r.op(1, from(BEACON), op, ms)
}

fn interrupted() -> HookKind {
    HookKind::TurnInterrupted
}

#[test]
fn an_ask_is_typed_once_the_codex_tab_has_ended_a_turn() {
    let mut r = Rig::codex_linked(codex_snapshot());
    let fx = ask_kite(&mut r);
    assert!(typed(&fx).is_empty(), "{fx:?}");
    assert_eq!(status_of(&r, 1), AskStatus::Pending);

    // Its first prompt: a turn runs, nothing is typed.
    let fx = r.codex_prompted(T0 + SEC, KITE, "t1");
    assert!(typed(&fx).is_empty(), "{fx:?}");
    assert_eq!(status_of(&r, 1), AskStatus::Pending);

    let fx = r.codex_stopped(T0 + 2 * SEC, KITE);
    assert_eq!(status_of(&r, 1), AskStatus::Sent);
    assert_eq!(
        typed(&fx),
        [
            Cmd::set_buffer("moa-ask-1", &framed(1, "Beacon", TEXT)),
            Cmd::paste_buffer("moa-ask-1", pane()),
        ]
    );
    assert_eq!(set_at(&fx), Some(UtcMs(T0 + 2 * SEC + ASK_ENTER_MS)));
    let fx = r.fire(T0 + 2 * SEC + ASK_ENTER_MS);
    assert_eq!(typed(&fx), [Cmd::enter(pane())]);
}

#[test]
fn a_send_is_typed_at_the_prompt_after_a_turn() {
    let mut r = Rig::codex_linked(codex_snapshot());
    let fx = send(&mut r, T0);
    assert!(typed(&fx).is_empty(), "{fx:?}");
    let fx = r.codex_prompted(T0 + SEC, KITE, "t1");
    assert!(typed(&fx).is_empty(), "{fx:?}");
    let fx = r.codex_stopped(T0 + 2 * SEC, KITE);
    assert_eq!(
        typed(&fx),
        [
            Cmd::set_buffer("moa-send-1", TEXT),
            Cmd::paste_buffer("moa-send-1", pane()),
        ]
    );
    let fx = r.fire(T0 + 2 * SEC + ASK_ENTER_MS);
    assert_eq!(typed(&fx), [Cmd::enter(pane())]);
}

#[test]
fn an_interrupted_codex_tab_takes_text() {
    let mut r = Rig::codex_linked(codex_snapshot());
    r.codex_prompted(T0 + SEC, KITE, "t1");
    let fx = ask_kite_at(&mut r, T0 + 2 * SEC);
    assert!(typed(&fx).is_empty(), "{fx:?}");
    let fx = r.codex_hook(T0 + 3 * SEC, KITE, interrupted());
    assert_eq!(pastes(&fx), 1, "{fx:?}");
    assert_eq!(status_of(&r, 1), AskStatus::Sent);
}

/// Kite's row after `after_a_turn`, `tweak`ed; an ask is pending to it and the asks timer
/// fires: nothing is typed.
fn takes_nothing(tweak: impl FnOnce(&mut Snapshot)) {
    let mut snap = codex_after_a_turn();
    tweak(&mut snap);
    takes_nothing_in(Rig::codex_linked(snap), T0);
}

/// An ask is pending to Kite in `r` at `ms` and the asks timer fires: nothing is typed.
fn takes_nothing_in(mut r: Rig, ms: i64) {
    let r = &mut r;
    let fx = ask_kite_at(r, ms);
    assert!(typed(&fx).is_empty(), "{fx:?}");
    let fx = r.fire(ms + SEC);
    assert!(typed(&fx).is_empty(), "{fx:?}");
    assert_eq!(status_of(r, 1), AskStatus::Pending);
}

#[test]
fn the_untouched_codex_tab_after_a_turn_takes_the_ask() {
    let mut r = Rig::codex_linked(codex_after_a_turn());
    let fx = ask_kite(&mut r);
    assert_eq!(pastes(&fx), 1, "{fx:?}");
}

#[test]
fn a_codex_tab_not_at_its_prompt_takes_nothing() {
    // (a) not started yet.
    takes_nothing(|s| *s = codex_snapshot());
    // (b) a turn ended, and the tab was bound after (slept and resumed).
    takes_nothing(|s| s.pane_bindings[0].bound_at = UtcMs(T0));
    // (c) the trust need shows.
    takes_nothing(|s| {
        s.sessions[0].activity = Activity::NeedsPermission;
        s.sessions[0].activity_why = Some(moa_core::codex::TRUST_NEED.into());
    });
    // (d) a request failed.
    takes_nothing(|s| {
        s.sessions[0].activity = Activity::Failed;
        s.sessions[0].activity_why = Some("rate limited".into());
    });
    // (e) moa did not start the tab.
    takes_nothing(|s| s.pane_bindings[0].tracked = false);
    // (f) a new conversation's start was the last event.
    let mut r = Rig::codex_linked(codex_after_a_turn());
    let start = HookKind::SessionStarted {
        source: StartSource::Clear,
    };
    r.codex_hook(T0 + SEC, KITE, start);
    takes_nothing_in(r, T0 + 2 * SEC);
    // (g) a question is open over the turn's end.
    takes_nothing(|s| {
        s.sessions[0].activity = Activity::NeedsAnswer;
        s.sessions[0].activity_why = Some("Which branch?".into());
    });
}

#[test]
fn a_codex_tab_stays_askable_after_an_event_that_changes_nothing() {
    // (a) a compaction's start, (b) a need cleared, each after a turn's end.
    let compact = HookKind::SessionStarted {
        source: StartSource::Compact,
    };
    for kind in [compact, HookKind::NeedsCleared] {
        let mut r = Rig::codex_linked(codex_after_a_turn());
        let fx = r.codex_hook(T0 + SEC, KITE, kind.clone());
        assert!(typed(&fx).is_empty(), "{fx:?}");
        let fx = ask_kite_at(&mut r, T0 + 2 * SEC);
        assert_eq!(pastes(&fx), 1, "{kind:?}: {fx:?}");
    }
}

#[test]
fn a_restart_of_moa_keeps_a_codex_tab_askable() {
    let mut r = Rig::codex_linked(codex_after_a_turn());
    let fx = r.reload(T0 + SEC, Vec::new());
    assert!(typed(&fx).is_empty(), "{fx:?}");
    let fx = ask_kite_at(&mut r, T0 + 2 * SEC);
    assert_eq!(pastes(&fx), 1, "{fx:?}");
}

#[test]
fn the_enter_is_held_while_a_codex_turn_runs() {
    let mut r = Rig::codex_linked(codex_after_a_turn());
    let fx = ask_kite(&mut r);
    assert_eq!(pastes(&fx), 1, "{fx:?}");
    let mut all = pastes(&fx);

    // A turn starts under a new id before the Enter is due.
    let fx = r.codex_prompted(T0 + 200, KITE, "t2");
    all += pastes(&fx);
    let fx = r.fire(T0 + ASK_ENTER_MS);
    assert!(typed(&fx).is_empty(), "no Enter while it works: {fx:?}");
    all += pastes(&fx);

    // Its turn ends: one Enter goes, and the ask is not pasted again.
    let mut keys = typed(&r.codex_stopped(T0 + 2 * SEC, KITE));
    keys.extend(typed(&r.fire(T0 + 2 * SEC)));
    keys.extend(typed(&r.fire(T0 + 3 * SEC)));
    assert_eq!(keys, [Cmd::enter(pane())]);
    all += keys.iter().filter(|c| c.name() == "paste-buffer").count();
    assert_eq!(all, 1);
}

// ---------- what only Codex sends: a steer, an interrupt, a question's reply ----------

/// Kite (Codex, at its prompt after a turn) is asked #1 by Beacon, and pastes it; the user's
/// own prompt starts turn `t2`, which is running.
fn kite_running_with_the_ask() -> Rig {
    let mut r = Rig::codex_linked(codex_after_a_turn());
    let fx = ask_kite(&mut r);
    assert_eq!(pastes(&fx), 1, "{fx:?}");
    assert_eq!(status_of(&r, 1), AskStatus::Sent);
    r.codex_prompted_with(T0 + SEC, KITE, "t2", "Look at the tide tables");
    assert_eq!(status_of(&r, 1), AskStatus::Sent);
    r
}

/// [`kite_running_with_the_ask`], then a steer under `t2` with the ask's marker: received.
fn kite_answering() -> Rig {
    let mut r = kite_running_with_the_ask();
    r.codex_prompted_with(T0 + 2 * SEC, KITE, "t2", &framed(1, "Beacon", TEXT));
    assert_eq!(status_of(&r, 1), AskStatus::Received);
    r
}

#[test]
fn a_marker_in_a_steer_is_the_asks_receipt() {
    let mut r = kite_answering();
    let fx = r.codex_stopped_with(T0 + 9 * SEC, KITE, "Going fine.");
    let row = r.row(1);
    assert_eq!(row.status, AskStatus::Answered);
    assert_eq!(row.reply.as_deref(), Some("Going fine."));
    assert!(
        matches!(&replies(&fx)[..], [(ConnId(1), _, Ok(_))]),
        "{fx:?}"
    );
}

#[test]
fn another_message_into_the_turn_ends_the_ask() {
    let mut r = kite_answering();
    let fx = r.codex_prompted_with(T0 + 3 * SEC, KITE, "t2", "Actually, do this instead");
    let row = r.row(1);
    assert_eq!(row.status, AskStatus::Failed);
    assert_eq!(row.reply.as_deref(), Some("Kite moved on before answering"));
    assert!(
        the_error(&fx).ends_with("Kite moved on before answering"),
        "{fx:?}"
    );
    r.codex_stopped_with(T0 + 9 * SEC, KITE, "Done differently.");
    let row = r.row(1);
    assert_eq!(row.status, AskStatus::Failed);
    assert_eq!(row.reply.as_deref(), Some("Kite moved on before answering"));
}

#[test]
fn a_questions_reply_changes_no_ask() {
    let mut r = kite_answering();
    let reply = format!("{}Use main.", moa_core::codex::REPLY_MARK);
    r.codex_prompted_with(T0 + 3 * SEC, KITE, "t2", &reply);
    assert_eq!(status_of(&r, 1), AskStatus::Received);
    r.codex_stopped_with(T0 + 9 * SEC, KITE, "Going fine.");
    assert_eq!(status_of(&r, 1), AskStatus::Answered);
}

#[test]
fn a_steer_with_the_asks_own_marker_changes_nothing() {
    let mut r = kite_answering();
    r.codex_prompted_with(T0 + 3 * SEC, KITE, "t2", &framed(1, "Beacon", TEXT));
    assert_eq!(status_of(&r, 1), AskStatus::Received);
}

#[test]
fn an_interrupt_leaves_the_ask_unanswered() {
    let mut r = kite_answering();
    let fx = r.codex_hook(T0 + 3 * SEC, KITE, interrupted());
    let row = r.row(1);
    assert_eq!(row.status, AskStatus::Failed);
    assert_eq!(row.reply.as_deref(), Some("Kite's turn was interrupted"));
    assert!(
        the_error(&fx).ends_with("Kite's turn was interrupted"),
        "{fx:?}"
    );
}

#[test]
fn an_ask_a_failed_request_ended_stays_ended() {
    let mut r = kite_answering();
    let failed = HookKind::TurnFailed {
        error: "rate limited".into(),
    };
    r.codex_hook(T0 + 3 * SEC, KITE, failed);
    let row = r.row(1);
    assert_eq!(row.status, AskStatus::Failed);
    assert_eq!(row.reply.as_deref(), Some("Kite's turn failed"));
    r.codex_hook(T0 + 4 * SEC, KITE, HookKind::NeedsCleared);
    r.codex_stopped_with(T0 + 5 * SEC, KITE, "Done.");
    assert_eq!(r.row(1), row);
}

fn question() -> HookKind {
    HookKind::NeedsAnswer {
        what: "Which branch?".into(),
    }
}

#[test]
fn a_turns_end_over_a_held_question_queues_no_turn_report() {
    let mut r = Rig::codex_linked(codex_after_a_turn());
    r.codex_prompted_with(T0 + SEC, KITE, "t2", "Pick a branch");
    let fx = r.codex_hook(T0 + 2 * SEC, KITE, question());
    assert_eq!(common::reports(&fx).len(), 1, "{fx:?}");
    let fx = r.codex_stopped_with(T0 + 3 * SEC, KITE, "I asked you.");
    assert!(common::reports(&fx).is_empty(), "{fx:?}");
    let kinds: Vec<_> = r.st.reports().map(|x| x.kind).collect();
    assert_eq!(kinds, [ReportKind::NeedsYou]);
}

/// A permission need that came and went while the question was open rewrote the `needs_you`
/// row; back at the question, the row says the question again, so the turn's end, which queues
/// no report of its own, leaves moa told what the session waits on.
#[test]
fn a_held_questions_report_says_the_question_after_a_permission_need() {
    let mut r = Rig::codex_linked(codex_after_a_turn());
    r.codex_prompted_with(T0 + SEC, KITE, "t2", "Pick a branch");
    r.codex_hook(T0 + 2 * SEC, KITE, question());
    let needs = HookKind::NeedsPermission {
        tool: "Bash".into(),
    };
    r.codex_hook(T0 + 3 * SEC, KITE, needs);
    r.codex_hook(T0 + 4 * SEC, KITE, HookKind::NeedsCleared);
    r.codex_stopped_with(T0 + 5 * SEC, KITE, "I asked you.");
    let rows: Vec<_> = r.st.reports().map(|x| (x.kind, x.turns.clone())).collect();
    assert_eq!(
        rows,
        [(ReportKind::NeedsYou, vec!["Which branch?".to_string()])]
    );
}

#[test]
fn a_turn_that_asked_a_question_still_answers_its_ask() {
    let mut r = kite_answering();
    r.codex_hook(T0 + 3 * SEC, KITE, question());
    r.codex_stopped_with(T0 + 9 * SEC, KITE, "I asked the user, too.");
    let row = r.row(1);
    assert_eq!(row.status, AskStatus::Answered);
    assert_eq!(row.reply.as_deref(), Some("I asked the user, too."));
}
