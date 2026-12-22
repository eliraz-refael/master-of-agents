//! When a Codex tab takes text: only at its prompt after a turn's end or an interrupt, its
//! hooks reaching moa, and never before. An ask or a send is held until then, pasted as for
//! Claude, and its Enter is held while a turn runs.

mod common;

use moa_core::UtcMs;
use moa_core::asks::ASK_ENTER_MS;
use moa_core::effect::Effect;
use moa_core::hook::HookKind;
use moa_core::model::{Activity, AskStatus};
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
    r.ask(1, from(BEACON), "Kite", TEXT, 540)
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
    let fx = ask_kite(&mut r);
    assert!(typed(&fx).is_empty(), "{fx:?}");
    let fx = r.codex_hook(T0 + 2 * SEC, KITE, interrupted());
    assert_eq!(pastes(&fx), 1, "{fx:?}");
    assert_eq!(status_of(&r, 1), AskStatus::Sent);
}

/// Kite's row after `after_a_turn`, `tweak`ed; an ask is pending to it and the asks timer
/// fires: nothing is typed.
fn takes_nothing(tweak: impl FnOnce(&mut Snapshot)) {
    let mut snap = codex_after_a_turn();
    tweak(&mut snap);
    let mut r = Rig::codex_linked(snap);
    let fx = ask_kite(&mut r);
    assert!(typed(&fx).is_empty(), "{fx:?}");
    let fx = r.fire(T0 + SEC);
    assert!(typed(&fx).is_empty(), "{fx:?}");
    assert_ne!(status_of(&r, 1), AskStatus::Sent);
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
    // (f) a session start was the last event.
    takes_nothing(|s| s.sessions[0].activity_at = Some(UtcMs(T0 - 30 * SEC)));
    // (g) a question is open over the turn's end.
    takes_nothing(|s| {
        s.sessions[0].activity = Activity::NeedsAnswer;
        s.sessions[0].activity_why = Some("Which branch?".into());
    });
}

#[test]
fn a_restart_of_moa_keeps_a_codex_tab_askable() {
    let mut r = Rig::codex_linked(codex_after_a_turn());
    let fx = r.reload(T0 + SEC, Vec::new());
    assert!(typed(&fx).is_empty(), "{fx:?}");
    let fx = r.ask(1, from(BEACON), "Kite", TEXT, 540);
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
