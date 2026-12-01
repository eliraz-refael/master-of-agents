//! `send SESSION TEXT --task ID` (task coach §5): work handed to an agent session, returned
//! at once. A live session has the text typed into its tab as an ask is, with no ask row and
//! no marker; an asleep or ended one is resumed with the text as its first prompt; `new`
//! opens a session in the task's project folder. One commit: a `handed` row with `--task`,
//! a system line in moa's feed, and an activity row.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use jiff::civil::date;
use moa_agents::claude::{find_transcript, project_slot};
use moa_core::UtcMs;
use moa_core::change::Change;
use moa_core::effect::{Effect, TmuxIn, TmuxToken};
use moa_core::hook::HookKind;
use moa_core::model::{
    Activity, AgentKind, Conversation, ConversationReason, FeedEntry, HistoryKind, Lifecycle,
    Location, MoaThread, Project, ProjectId, ProjectStatus, Session, SessionId, Task, TaskEvent,
    TaskId, TaskStatus, ThreadKind,
};
use moa_core::op::{Done, Op, OpError};
use moa_core::state::{Deps, Snapshot, State};
use moa_core::tmux::cmd::Cmd;
use moa_core::tmux::ids::PaneId;
use moa_testkit::brain::TypicalBrain;

use common::asks::{self as live, Rig};

/// The task handed off, in project 900.
const SEC: i64 = 1_000;
const TASK: i64 = 900;
const TITLE: &str = "Renew the domain";
const TEXT: &str = "Renew the harbor domain before Friday; the registrar login is in the vault.";

fn the_task(project: Option<i64>) -> Task {
    Task {
        id: TaskId(TASK),
        project_id: project.map(ProjectId),
        title: TITLE.into(),
        status: TaskStatus::Todo,
        blocked_on: None,
        today: None,
        session_id: None,
        note: None,
        who: None,
        due: None,
        priority: None,
        created_at: UtcMs(1),
        updated_at: UtcMs(1),
        done_at: None,
        parent_id: None,
        moved_at: UtcMs(1),
        look_at: None,
    }
}

fn project(id: i64, name: &str, path: Option<String>) -> Project {
    Project {
        id: ProjectId(id),
        name: name.into(),
        path,
        status: ProjectStatus::Active,
        summary: None,
        last_activity_on: None,
        created_at: UtcMs(1),
        updated_at: UtcMs(1),
        look_at: None,
        hint: None,
    }
}

fn send_op(session: &str, text: &str, task: Option<i64>) -> Op {
    Op::Send {
        session: session.into(),
        text: text.into(),
        task,
    }
}

fn feed_rows<'a>(changes: &[&'a Change]) -> Vec<&'a FeedEntry> {
    changes
        .iter()
        .filter_map(|c| match c {
            Change::Feed(r) => Some(r),
            _ => None,
        })
        .collect()
}

fn history<'a>(changes: &[&'a Change]) -> Vec<&'a TaskEvent> {
    changes
        .iter()
        .filter_map(|c| match c {
            Change::TaskEvent(e) => Some(e),
            _ => None,
        })
        .collect()
}

fn activity(changes: &[&Change]) -> Vec<String> {
    changes
        .iter()
        .filter_map(|c| match c {
            Change::Activity(a) => Some(a.text.clone()),
            _ => None,
        })
        .collect()
}

fn body(r: &FeedEntry) -> String {
    serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["text"]
        .as_str()
        .unwrap()
        .to_string()
}

fn persists(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Persist(_)))
        .count()
}

// ---------- a live session ----------

/// The asks rig's sessions (Kite `%1`, Harbor working in `%2`, Beacon `%3`, Lantern ended),
/// the task, and a thread of moa's for the feed line; linked.
fn live_rig() -> Rig {
    let mut snap = live::snapshot();
    snap.projects = vec![project(900, "harbor", None)];
    snap.tasks = vec![the_task(Some(900))];
    snap.threads = vec![MoaThread {
        thread_id: "th-1".into(),
        account: "acct-a".into(),
        day: date(2026, 9, 21),
        kind: ThreadKind::Daily,
        started_at: UtcMs(live::T0 - live::MIN),
    }];
    Rig::linked(snap)
}

fn ok_text(fx: &[Effect]) -> String {
    match &live::replies(fx)[..] {
        [(_, _, Ok(Done { text, .. }))] => text.clone(),
        other => panic!("not one answer: {other:?}"),
    }
}

#[test]
fn send_to_a_live_session_pastes_and_presses_enter_without_waiting() {
    let mut r = live_rig();
    // Kite is idle: the send is typed at once, and nothing waits for an answer.
    let fx = r.op(1, live::moa(), send_op("Kite", TEXT, Some(TASK)), live::T0);
    assert_eq!(ok_text(&fx), "sent to Kite");
    assert_eq!(
        live::typed(&fx),
        [
            Cmd::set_buffer("moa-send-1", TEXT),
            Cmd::paste_buffer("moa-send-1", PaneId(1)),
        ]
    );
    for c in live::typed(&fx) {
        assert_eq!(c.check(), Ok(()), "{c:?}");
    }
    // Saved before it is typed; no ask, so no marker and no receipt to wait for.
    let persist = fx.iter().position(|e| matches!(e, Effect::Persist(_)));
    let typing = fx.iter().position(|e| matches!(e, Effect::Tmux { .. }));
    assert!(persist < typing, "{fx:?}");
    assert!(live::saved_asks(&fx).is_empty(), "{fx:?}");
    assert!(r.st.asks().next().is_none());
    // Its Enter, half a second later.
    assert_eq!(live::set_at(&fx), Some(UtcMs(live::T0 + 500)));
    let fx = r.fire(live::T0 + 500);
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(1))]);
    assert!(live::replies(&fx).is_empty(), "{fx:?}");
}

/// A send waits for its session to be free, as an ask does, so it never lands mid-turn or
/// at a menu; its rows and answer come at once.
#[test]
fn send_to_a_busy_session_waits_until_it_is_free() {
    let mut r = live_rig();
    // Harbor is mid-turn.
    let fx = r.op(
        1,
        live::moa(),
        send_op("Harbor", TEXT, Some(TASK)),
        live::T0,
    );
    assert_eq!(ok_text(&fx), "queued for Harbor");
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    assert_eq!(history(&common::changes(&fx)).len(), 1);
    // At a menu: still not.
    let menu = HookKind::NeedsPermission {
        tool: "Bash".into(),
    };
    let fx = r.hook(live::T0 + SEC, live::HARBOR, menu);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    // Its turn ends: it is typed now, its Enter half a second later.
    let fx = r.stopped(live::T0 + 2 * SEC, live::HARBOR, "done");
    assert_eq!(
        live::typed(&fx),
        [
            Cmd::set_buffer("moa-send-2", TEXT),
            Cmd::paste_buffer("moa-send-2", PaneId(2)),
        ]
    );
    let fx = r.fire(live::T0 + 2 * SEC + 500);
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(2))]);
}

#[test]
fn an_ask_in_flight_holds_a_send_back() {
    let mut r = live_rig();
    let fx = r.ask(1, live::from(live::KITE), "Beacon", "Which branch?", 540);
    assert_eq!(live::typed(&fx).len(), 2, "{fx:?}");
    let fx = r.op(2, live::moa(), send_op("Beacon", TEXT, None), live::T0);
    assert_eq!(ok_text(&fx), "queued for Beacon");
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    // Only the ask's Enter.
    let fx = r.fire(live::T0 + 500);
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(3))]);
    // Beacon takes the ask and answers it: then the send.
    let framed = live::framed(1, "Kite", "Which branch?");
    let fx = r.started(live::T0 + SEC, live::BEACON, &framed);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    let fx = r.stopped(live::T0 + 2 * SEC, live::BEACON, "main");
    assert_eq!(
        live::typed(&fx),
        [
            Cmd::set_buffer("moa-send-3", TEXT),
            Cmd::paste_buffer("moa-send-3", PaneId(3)),
        ]
    );
}

#[test]
fn a_send_in_flight_holds_an_ask_back() {
    let mut r = live_rig();
    let fx = r.op(1, live::moa(), send_op("Kite", TEXT, None), live::T0);
    assert_eq!(ok_text(&fx), "sent to Kite");
    // Pasted, its Enter not yet pressed: the ask waits.
    let fx = r.ask(2, live::from(live::BEACON), "Kite", "Which branch?", 540);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    let fx = r.fire(live::T0 + 500);
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(1))]);
    // Entered, but its turn not started yet: still waits.
    assert!(live::typed(&r.fire(live::T0 + 600)).is_empty());
    let fx = r.started(live::T0 + SEC, live::KITE, TEXT);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    // The send's turn ends: now the ask.
    let fx = r.stopped(live::T0 + 2 * SEC, live::KITE, "renewed");
    let typed = live::typed(&fx);
    assert_eq!(typed.len(), 2, "{fx:?}");
    assert_eq!(
        typed[0],
        Cmd::set_buffer("moa-ask-1", &live::framed(1, "Beacon", "Which branch?"))
    );
}

#[test]
fn two_sends_to_one_session_are_two_prompts() {
    let mut r = live_rig();
    let fx = r.op(1, live::moa(), send_op("Kite", "first", None), live::T0);
    assert_eq!(ok_text(&fx), "sent to Kite");
    let fx = r.op(1, live::moa(), send_op("Kite", "second", None), live::T0);
    assert_eq!(ok_text(&fx), "queued for Kite");
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    let fx = r.fire(live::T0 + 500);
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(1))]);
    r.started(live::T0 + SEC, live::KITE, "first");
    let fx = r.stopped(live::T0 + 2 * SEC, live::KITE, "ok");
    assert_eq!(
        live::typed(&fx),
        [
            Cmd::set_buffer("moa-send-1", "second"),
            Cmd::paste_buffer("moa-send-1", PaneId(1)),
        ]
    );
    let fx = r.fire(live::T0 + 2 * SEC + 500);
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(1))]);
}

fn logged(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Log(l) => Some(l.message.clone()),
            _ => None,
        })
        .collect()
}

fn menu() -> HookKind {
    HookKind::NeedsPermission {
        tool: "Bash".into(),
    }
}

/// An Enter goes in only while its session is idle (or its turn failed), the state its claim
/// assumed: not at a menu, and not mid-turn after a menu clears, when another (a parallel
/// tool's) may still be up.
#[test]
fn an_enter_is_held_until_its_session_is_idle() {
    let mut r = live_rig();
    r.op(1, live::moa(), send_op("Kite", TEXT, None), live::T0);
    r.hook(live::T0 + 200, live::KITE, menu());
    let fx = r.fire(live::T0 + 500);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    // The menu clears: Working, still held.
    let fx = r.hook(live::T0 + 3 * SEC, live::KITE, HookKind::NeedsCleared);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    let fx = r.stopped(live::T0 + 5 * SEC, live::KITE, "done");
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(1))]);

    // An ask's Enter too.
    let mut r = live_rig();
    let fx = r.ask(1, live::from(live::KITE), "Beacon", "Which branch?", 540);
    assert_eq!(live::typed(&fx).len(), 2, "{fx:?}");
    r.hook(live::T0 + 200, live::BEACON, menu());
    assert!(live::typed(&r.fire(live::T0 + 500)).is_empty());
    let fx = r.hook(live::T0 + 3 * SEC, live::BEACON, HookKind::NeedsCleared);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    let fx = r.stopped(live::T0 + 5 * SEC, live::BEACON, "done");
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(3))]);
}

/// Claimed on an Idle that was already stale: the session reads Working by the Enter's time,
/// so the Enter waits for its turn to end.
#[test]
fn a_claim_on_a_stale_idle_holds_its_enter() {
    let mut r = live_rig();
    r.op(1, live::moa(), send_op("Kite", TEXT, None), live::T0);
    r.started(live::T0 + 200, live::KITE, "something the user typed");
    let fx = r.fire(live::T0 + 500);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    let fx = r.stopped(live::T0 + 4 * SEC, live::KITE, "done");
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(1))]);
}

/// A held Enter is never given up while its session is live in that tab, so nothing else
/// is pasted onto its text: not a send, not an ask. Held past the old bound, it is logged.
#[test]
fn no_second_prompt_is_pasted_while_an_enter_is_pending() {
    let mut r = live_rig();
    r.op(1, live::moa(), send_op("Kite", "first", None), live::T0);
    r.hook(live::T0 + 200, live::KITE, menu());
    let fx = r.op(
        1,
        live::moa(),
        send_op("Kite", "second", None),
        live::T0 + 300,
    );
    assert_eq!(ok_text(&fx), "queued for Kite");
    let fx = r.ask(2, live::from(live::BEACON), "Kite", "Which branch?", 540);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    let fx = r.fire(live::T0 + 20 * SEC);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    assert!(
        logged(&fx)
            .iter()
            .any(|l| l.contains("a send's Enter is still held")),
        "{fx:?}"
    );
    assert!(live::typed(&r.fire(live::T0 + 40 * SEC)).is_empty());
    // Idle at last: only the first's Enter, nothing pasted with it.
    let fx = r.stopped(live::T0 + 60 * SEC, live::KITE, "done");
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(1))]);
    // Its turn, then the next in line: the ask, made before the second send.
    r.started(live::T0 + 61 * SEC, live::KITE, "first");
    let fx = r.stopped(live::T0 + 62 * SEC, live::KITE, "ok");
    let typed = live::typed(&fx);
    assert_eq!(typed.len(), 2, "{fx:?}");
    assert_eq!(typed[1], Cmd::paste_buffer("moa-ask-1", PaneId(1)));

    // An ask whose receipt ran out still has its Enter pressed once its peer is idle, so its
    // text isn't left in the box.
    let mut r = live_rig();
    r.ask(1, live::from(live::KITE), "Beacon", "Which branch?", 540);
    r.hook(live::T0 + 200, live::BEACON, menu());
    r.fire(live::T0 + 500);
    r.fire(live::T0 + 20 * SEC);
    assert_eq!(r.row(1).status, moa_core::model::AskStatus::Failed);
    let fx = r.stopped(live::T0 + 30 * SEC, live::BEACON, "done");
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(3))]);
}

/// A held Enter outlives a link that drops and comes back to the same server: its text is
/// still in the box, so it is pressed at the next Idle rather than forgotten.
#[test]
fn a_held_enter_survives_a_reconnect() {
    let mut r = live_rig();
    r.op(1, live::moa(), send_op("Kite", "first", None), live::T0);
    r.hook(live::T0 + 200, live::KITE, menu());
    assert!(live::typed(&r.fire(live::T0 + 500)).is_empty());
    let down = TmuxIn::Down(moa_core::effect::Down::Lost);
    moa_core::effect::handle_checked(
        &mut r.st,
        moa_core::effect::Input::Tmux(down),
        live::now(live::T0 + SEC),
    );
    r.link_up(live::T0 + 2 * SEC);
    // Still held: nothing else goes into Kite's box.
    let fx = r.op(
        1,
        live::moa(),
        send_op("Kite", "second", None),
        live::T0 + 3 * SEC,
    );
    assert_eq!(ok_text(&fx), "queued for Kite");
    let fx = r.stopped(live::T0 + 4 * SEC, live::KITE, "done");
    assert_eq!(live::typed(&fx), [Cmd::enter(PaneId(1))]);
}

/// A queued send whose session ends before it is free is dropped, with a line.
#[test]
fn a_queued_send_to_a_session_that_ends_is_dropped() {
    let mut r = live_rig();
    let fx = r.op(
        1,
        live::moa(),
        send_op("Harbor", TEXT, Some(TASK)),
        live::T0,
    );
    assert_eq!(ok_text(&fx), "queued for Harbor");
    let ended = HookKind::SessionEnded {
        reason: "prompt_input_exit".into(),
    };
    let fx = r.hook(live::T0 + SEC, live::HARBOR, ended);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
    let saved = common::changes(&fx);
    let line = format!("couldn't send '{TITLE}' to Harbor: it stopped before it was free");
    assert!(
        feed_rows(&saved).iter().any(|f| body(f) == line),
        "{saved:?}"
    );
    assert!(live::typed(&r.fire(live::T0 + 10 * SEC)).is_empty());
}

/// A queued send never typed is dropped once it waited as long as an ask does, with a line.
#[test]
fn a_queued_send_that_stays_busy_is_dropped() {
    let mut r = live_rig();
    let fx = r.op(
        1,
        live::moa(),
        send_op("Harbor", TEXT, Some(TASK)),
        live::T0,
    );
    assert_eq!(ok_text(&fx), "queued for Harbor");
    let at = live::T0 + moa_core::asks::ASK_WAIT_DEFAULT_MS;
    assert_eq!(live::set_at(&fx), Some(UtcMs(at)));
    let fx = r.fire(at);
    let saved = common::changes(&fx);
    let line = format!("couldn't send '{TITLE}' to Harbor: it stayed busy");
    assert!(
        feed_rows(&saved).iter().any(|f| body(f) == line),
        "{saved:?}"
    );
    let fx = r.stopped(at + SEC, live::HARBOR, "done");
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
}

/// A session whose tab moa tracks but which isn't live (here archived) can't be resumed with
/// the text, nor typed into: refused up front, nothing written.
#[test]
fn a_send_to_a_tab_whose_session_isnt_live_is_refused() {
    let mut snap = live::snapshot();
    let beacon = snap
        .sessions
        .iter_mut()
        .find(|s| s.id == live::sid(live::BEACON))
        .unwrap();
    beacon.archived_at = Some(UtcMs(live::T0 - live::MIN));
    let mut r = Rig::reconciled(snap);
    let fx = r.op(1, live::moa(), send_op(live::BEACON, TEXT, None), live::T0);
    let e = live::the_error(&fx);
    assert!(e.starts_with("Beacon's tab is still open"), "{e}");
    assert!(!live::persisted(&fx), "{fx:?}");
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
}

/// A stale ask in the way whose failure the store refuses: nothing is pasted over it.
#[test]
fn a_send_behind_a_stale_ask_the_store_wont_fail_waits() {
    let mut snap = live::snapshot();
    snap.projects = vec![project(900, "harbor", None)];
    snap.tasks = vec![the_task(Some(900))];
    let stale_at = live::T0 - moa_core::asks::STALE_AFTER_MS - live::MIN;
    let mut stale = live::ask_row(
        9,
        live::to(live::BEACON),
        "Beacon",
        live::to(live::KITE),
        "Which branch?",
        stale_at,
    );
    stale.status = moa_core::model::AskStatus::Sent;
    stale.claimed_at = Some(UtcMs(stale_at));
    snap.asks = vec![stale];
    snap.next_ids.ask = 10;
    snap.unknown.push(moa_core::state::LoadNote {
        table: "asks",
        key: "#9".into(),
        reason: "a status this build doesn't know",
    });
    let mut r = Rig::linked(snap);
    let fx = r.op(1, live::moa(), send_op("Kite", TEXT, None), live::T0);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_sends_enter_goes_only_to_its_own_tab() {
    let mut r = live_rig();
    let fx = r.op(1, live::moa(), send_op("Kite", "look", None), live::T0);
    assert_eq!(ok_text(&fx), "sent to Kite");
    // Kite's tab closes before the Enter is due: nothing is pressed into the pane that went.
    let mut snap = r.base.clone();
    snap.pane_bindings.retain(|b| b.pane_id != "%1");
    r.base = snap;
    r.reload(live::T0 + 100, Vec::new());
    let fx = r.fire(live::T0 + 500);
    assert!(live::typed(&fx).is_empty(), "{fx:?}");
}

#[test]
fn send_writes_handed_and_a_feed_line() {
    let mut r = live_rig();
    let fx = r.op(
        1,
        live::moa(),
        send_op("harbor", TEXT, Some(TASK)),
        live::T0,
    );
    // Harbor is busy: the send waits, but its rows are saved now.
    assert_eq!(ok_text(&fx), "queued for Harbor");
    // One commit.
    assert_eq!(persists(&fx), 1, "{fx:?}");
    let saved = common::changes(&fx);
    let handed = history(&saved);
    assert_eq!(handed.len(), 1, "{saved:?}");
    assert_eq!(handed[0].task_id, TaskId(TASK));
    assert_eq!(handed[0].kind, HistoryKind::Handed);
    assert_eq!(handed[0].detail.as_deref(), Some("Harbor"));
    assert_eq!(handed[0].at, UtcMs(live::T0));
    let line = format!("sent '{TITLE}' to Harbor");
    let feed = feed_rows(&saved);
    assert_eq!(feed.len(), 1, "{saved:?}");
    assert_eq!(feed[0].thread_id, "th-1");
    assert_eq!(feed[0].kind, "system");
    assert_eq!(body(feed[0]), line);
    assert_eq!(activity(&saved), [line]);

    // With no task: no `handed` row, and the text's start names it.
    let fx = r.op(1, live::moa(), send_op("Kite", TEXT, None), live::T0);
    assert_eq!(ok_text(&fx), "sent to Kite");
    let saved = common::changes(&fx);
    assert!(history(&saved).is_empty(), "{saved:?}");
    let first_40: String = TEXT.chars().take(40).collect();
    assert_eq!(
        body(feed_rows(&saved)[0]),
        format!("sent '{first_40}' to Kite")
    );
}

#[test]
fn send_to_an_unknown_or_ambiguous_session_writes_nothing() {
    let mut r = live_rig();
    for (to, task, why) in [
        ("Nobody", Some(TASK), "no session matches 'Nobody'"),
        // Harbor and Beacon are both live.
        ("a", Some(TASK), "2 sessions match 'a'"),
        ("moa", None, "send hands work to an agent session"),
        ("Harbor", Some(4242), "no task #4242"),
    ] {
        let fx = r.op(1, live::moa(), send_op(to, TEXT, task), live::T0);
        let e = live::the_error(&fx);
        assert!(e.starts_with(why), "{to}: {e}");
        assert!(!live::persisted(&fx), "{to}: {fx:?}");
        assert!(live::typed(&fx).is_empty(), "{to}: {fx:?}");
        assert!(!live::launches(&fx), "{to}: {fx:?}");
    }
    // An empty text, after cleaning.
    let fx = r.op(1, live::moa(), send_op("Kite", " \u{1b} ", None), live::T0);
    assert_eq!(live::the_error(&fx), "there's nothing to send");
    assert!(!live::persisted(&fx), "{fx:?}");
}

// ---------- resume and new ----------

const TOML: &str = r#"
[brains.default]
folders = ["~/work"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"
"#;

/// The asleep session S, in `<home>/work/lantern` on conversation C, recorded in acct-a's
/// store, whose transcript is there.
const S: &str = "00000000-0000-4000-8000-0000000000a1";
const C: &str = "c0000000-0000-4000-8000-0000000000a1";

fn s_id() -> SessionId {
    S.parse().unwrap()
}

fn shown(p: &Path) -> String {
    p.display().to_string()
}

/// The typical brain under [`TOML`], with S asleep, project 900 in `<home>/work/kite` and
/// the task in it, task 901 in no project and task 902 in project 902, which has no folder;
/// linked, drained and reconciled with no tabs.
fn world() -> (TypicalBrain, State) {
    let b = TypicalBrain::new();
    let lantern = b.home.join("work/lantern");
    let kite = b.home.join("work/kite");
    fs::create_dir_all(&lantern).unwrap();
    fs::create_dir_all(&kite).unwrap();
    let dir = b
        .home
        .join(".claude-a/projects")
        .join(project_slot(&lantern));
    fs::create_dir_all(&dir).unwrap();
    let transcript = dir.join(format!("{C}.jsonl"));
    fs::write(&transcript, "{\"type\":\"summary\",\"summary\":\"fake\"}\n").unwrap();
    let at = UtcMs(b.now().wall.0 - 3_600_000);
    let s = Session {
        id: s_id(),
        agent_kind: AgentKind::Claude,
        account: Some("acct-a".into()),
        cwd: Some(shown(&lantern)),
        start_cwd: Some(shown(&lantern)),
        project_id: None,
        title: Some("boards".into()),
        title_locked: false,
        group_path: None,
        lifecycle: Lifecycle::Ended,
        activity: Activity::Idle,
        activity_at: Some(at),
        activity_why: None,
        last_prompt: None,
        last_turn_end_at: None,
        seen_at: None,
        asleep_at: Some(at),
        archived_at: None,
        location: Location::Here,
        resume_failed: false,
        created_at: UtcMs(1),
        last_seen_at: Some(at),
    };
    let conv = Conversation {
        agent_kind: AgentKind::Claude,
        conversation_id: C.into(),
        session_id: s_id(),
        store_dir: Some(shown(&b.home.join(".claude-a"))),
        spike_account: None,
        reason: ConversationReason::Start,
        first_seen_at: at,
        last_seen_at: at,
        transcript_path: Some(shown(&transcript)),
        transcript_present: None,
        transcript_checked_at: None,
    };
    let mut snap: Snapshot = b.snapshot();
    snap.sessions.push(s);
    snap.conversations.push(conv);
    snap.projects.push(project(900, "kite", Some(shown(&kite))));
    snap.tasks.push(the_task(Some(900)));
    snap.projects.push(project(902, "drafts", None));
    for (id, project) in [(901, None), (902, Some(902))] {
        let mut t = the_task(project);
        t.id = TaskId(id);
        snap.tasks.push(t);
    }
    let deps = Deps {
        session_plugin: PathBuf::from(common::PLUGIN),
        home: b.home.clone(),
        transcript: find_transcript,
        is_dir: Path::is_dir,
        ..Deps::default()
    };
    let mut st = common::loaded_with(&b, TOML, deps, snap);
    common::link_up(&b, &mut st);
    moa_core::effect::handle_checked(&mut st, moa_core::effect::Input::StartDrained, b.now());
    common::listed(&mut st, &b, &[], &[]);
    assert!(st.tmux().reconciled());
    (b, st)
}

fn queried(fx: &[Effect]) -> bool {
    !common::queries(fx).is_empty()
}

/// The one answer in `fx`.
fn answer(fx: &[Effect]) -> Result<Done, OpError> {
    match &common::replies(fx)[..] {
        [(_, result)] => result.clone(),
        other => panic!("not one answer: {other:?}"),
    }
}

#[test]
fn send_resumes_an_ended_session_with_the_text() {
    let (b, mut st) = world();
    let fx = common::send(&b, &mut st, 1, send_op(S, TEXT, Some(TASK)));
    // Answered at once; the resume's pane query goes out after the commit.
    assert_eq!(answer(&fx).unwrap().text, "sent to boards");
    assert!(queried(&fx), "{fx:?}");
    let saved = common::changes(&fx);
    assert_eq!(history(&saved)[0].detail.as_deref(), Some("boards"));
    let persist = fx.iter().position(|e| matches!(e, Effect::Persist(_)));
    let query = fx.iter().position(|e| {
        matches!(
            e,
            Effect::Tmux {
                token: Some(TmuxToken::Query(_)),
                ..
            }
        )
    });
    assert!(persist < query, "{fx:?}");

    // No tab runs it: the resume window carries the text as its first prompt, and tells
    // nobody.
    let fx = common::listed(&mut st, &b, &[], &[]);
    let (id, cmds) = common::the_open(&fx);
    assert_eq!(id, s_id());
    let argv = cmds[0].argv();
    let at = argv.iter().position(|a| a == "--resume").unwrap();
    assert_eq!(argv[at + 1], C);
    assert_eq!(&argv[argv.len() - 2..], ["--", TEXT]);
    assert_eq!(cmds[0].check(), Ok(()));
    assert!(common::replies(&fx).is_empty(), "{fx:?}");
    assert_eq!(st.session(s_id()).unwrap().lifecycle, Lifecycle::Live);

    // Its tab is bound: still nobody to tell.
    let bound = TmuxIn::Replies {
        conn: 1,
        token: TmuxToken::Open(s_id()),
        results: vec![Ok(vec!["P %7 4242".into()])],
    };
    let fx = common::feed(&b, &mut st, bound);
    assert!(common::replies(&fx).is_empty(), "{fx:?}");
}

#[test]
fn send_new_opens_in_the_tasks_project_folder() {
    let (b, mut st) = world();
    let fx = common::send(&b, &mut st, 1, send_op("new", TEXT, Some(TASK)));
    assert_eq!(answer(&fx).unwrap().text, "sent to kite");
    let (id, cmds) = common::the_open(&fx);
    let argv = cmds[0].argv();
    let after = |flag: &str| {
        let at = argv.iter().position(|a| a == flag).unwrap();
        argv[at + 1].clone()
    };
    assert_eq!(after("-c"), shown(&b.home.join("work/kite")));
    // The folder's default account: acct-a's launcher and store.
    assert!(argv.contains(&"/opt/claude".to_string()), "{argv:?}");
    assert!(
        argv.contains(&format!(
            "CLAUDE_CONFIG_DIR={}",
            shown(&b.home.join(".claude-a"))
        )),
        "{argv:?}"
    );
    assert!(argv.contains(&"--session-id".to_string()), "{argv:?}");
    assert_eq!(&argv[argv.len() - 2..], ["--", TEXT]);
    assert_eq!(cmds[0].check(), Ok(()));
    // The session, then the send's rows, saved before the window.
    let saved = common::changes(&fx);
    assert!(
        saved
            .iter()
            .any(|c| matches!(c, Change::Session(s) if s.id == id && s.cwd == Some(shown(&b.home.join("work/kite"))))),
        "{saved:?}"
    );
    assert_eq!(history(&saved)[0].detail.as_deref(), Some("kite"));
    let persist = fx.iter().position(|e| matches!(e, Effect::Persist(_)));
    let window = fx.iter().position(|e| {
        matches!(
            e,
            Effect::Tmux {
                token: Some(TmuxToken::Open(_)),
                ..
            }
        )
    });
    assert!(persist < window, "{fx:?}");
    // The new tab stays where it opened, and its binding tells nobody.
    let bound = TmuxIn::Replies {
        conn: 1,
        token: TmuxToken::Open(id),
        results: vec![Ok(vec!["P %9 4242".into()])],
    };
    let fx = common::feed(&b, &mut st, bound);
    assert!(common::replies(&fx).is_empty(), "{fx:?}");
}

#[test]
fn send_new_without_a_task_is_refused() {
    let (b, mut st) = world();
    let fx = common::send(&b, &mut st, 1, send_op("new", TEXT, None));
    assert_eq!(
        answer(&fx).unwrap_err().0,
        "send new needs --task ID: the task's project folder is where it opens"
    );
    assert!(common::changes(&fx).is_empty(), "{fx:?}");
    assert!(!live::launches(&fx), "{fx:?}");

    // A task with no project, or in a project with no folder, has nowhere to open; nor has
    // one that isn't there.
    for (task, why) in [
        (
            901,
            "task #901 has no project, so there's no folder to open in",
        ),
        (902, "project drafts has no folder to open in"),
        (4242, "no task #4242"),
    ] {
        let fx = common::send(&b, &mut st, 2, send_op("New", TEXT, Some(task)));
        assert_eq!(answer(&fx).unwrap_err().0, why);
        assert!(common::changes(&fx).is_empty(), "{fx:?}");
        assert!(!live::launches(&fx), "{fx:?}");
    }
}
