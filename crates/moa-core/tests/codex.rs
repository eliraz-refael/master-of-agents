//! A Codex session in the core: its first event binds its conversation, any later start
//! rotates it, an end is history only, its store defaults to `~/.codex`, it is never free for
//! an ask or a send, and moa puts an idle one to sleep as it does a Claude one. The sessions
//! are loaded from a snapshot.

mod common;

use moa_core::UtcMs;
use moa_core::change::Change;
use moa_core::effect::{Effect, Input, LogLevel, TimerKey, TmuxIn, handle_checked};
use moa_core::hook::{HookKind, StartSource};
use moa_core::live::{DisplayState, display_state};
use moa_core::model::{
    Activity, AgentKind, AskStatus, AskTarget, Conversation, ConversationReason, Lifecycle,
    Location, PaneBinding, Session, SessionId,
};
use moa_core::op::{ConnId, Op, ReqId};
use moa_core::state::{Deps, EventWhat, State};
use moa_core::tmux::notify::Notification;
use moa_testkit::brain::TypicalBrain;
use serde_json::Value;

use common::codex::codex_hook;
use common::*;

const TOML: &str = r#"
[brains.default]
folders = ["~/private"]
open_account = "acct-a"

[accounts.acct-a]
kind = "claude"
store = "~/.claude-a"
launcher = "/opt/claude"

[accounts.acct-c]
kind = "codex"
store = "~/.codex-c"
launcher = "/opt/codex"
"#;

const X: &str = "01b00000-0000-7000-8000-000000000001";
/// A Claude session beside it.
const K: &str = "01b00000-0000-7000-8000-000000000002";
const C1: &str = "01b0c000-0000-7000-8000-000000000001";
const C2: &str = "01b0c000-0000-7000-8000-000000000002";
const C3: &str = "01b0c000-0000-7000-8000-000000000003";
const C4: &str = "01b0c000-0000-7000-8000-000000000004";
const KC: &str = "01b0c000-0000-7000-8000-0000000000ff";
const FOREIGN: &str = "a hook event from another agent in a session's tab was dropped";
const HOUR: i64 = 3_600_000;

fn id(s: &str) -> SessionId {
    s.parse().unwrap()
}

/// One session of a world: its pane, and whether it has been heard from and idle for long.
struct Spec {
    id: &'static str,
    kind: AgentKind,
    pane: &'static str,
    /// Bound to a conversation, heard from after its bind, and idle for `idle_hours`.
    settled: bool,
    idle_hours: i64,
}

impl Spec {
    fn codex(settled: bool) -> Spec {
        Spec {
            id: X,
            kind: AgentKind::Codex,
            pane: "%9",
            settled,
            idle_hours: 12,
        }
    }

    fn idle_for(self, idle_hours: i64) -> Spec {
        Spec { idle_hours, ..self }
    }

    fn claude() -> Spec {
        Spec {
            id: K,
            kind: AgentKind::Claude,
            pane: "%8",
            settled: true,
            idle_hours: 12,
        }
    }
}

/// The typical brain plus `specs`, live and idle in `/tmp/lantern`, each bound to its tab on
/// the link's server; linked, reconciled and listed, with the user on the cockpit.
fn world(specs: &[Spec]) -> (TypicalBrain, State) {
    let b = TypicalBrain::new();
    let n = b.now().wall.0;
    let (created, bound) = (UtcMs(n - 20 * HOUR), UtcMs(n - 19 * HOUR));
    let mut snap = b.snapshot();
    let mut info = Vec::new();
    let mut panes = vec!["P %0 @1 $0 1 1 0 1  0 console".to_string()];
    for (i, spec) in specs.iter().enumerate() {
        let (account, store) = match spec.kind {
            AgentKind::Codex => ("acct-c", ".codex-c"),
            AgentKind::Claude => ("acct-a", ".claude-a"),
        };
        let idle = UtcMs(n - spec.idle_hours * HOUR);
        snap.sessions.push(Session {
            id: id(spec.id),
            agent_kind: spec.kind,
            account: Some(account.into()),
            cwd: Some("/tmp/lantern".into()),
            start_cwd: Some("/tmp/lantern".into()),
            project_id: None,
            title: None,
            title_locked: false,
            group_path: None,
            lifecycle: Lifecycle::Live,
            activity: Activity::Idle,
            activity_at: spec.settled.then_some(idle),
            activity_why: (!spec.settled).then(|| moa_core::codex::NOT_STARTED.to_string()),
            last_prompt: None,
            last_turn_end_at: None,
            // Seen once, so a turn that ends shows as done until it is seen again.
            seen_at: Some(created),
            asleep_at: None,
            archived_at: None,
            location: Location::Here,
            resume_failed: false,
            created_at: created,
            last_seen_at: Some(if spec.settled {
                UtcMs(bound.0 + 1000)
            } else {
                created
            }),
        });
        if spec.settled {
            let conversation = if spec.kind == AgentKind::Codex {
                C1
            } else {
                KC
            };
            snap.conversations.push(Conversation {
                agent_kind: spec.kind,
                conversation_id: conversation.into(),
                session_id: id(spec.id),
                store_dir: Some(b.home.join(store).display().to_string()),
                spike_account: None,
                reason: ConversationReason::Start,
                first_seen_at: bound,
                last_seen_at: bound,
                transcript_path: None,
                transcript_present: None,
                transcript_checked_at: None,
            });
        }
        snap.pane_bindings.push(PaneBinding {
            session_id: id(spec.id),
            server_pid: generation().pid,
            server_start: generation().start,
            socket: "moa".into(),
            pane_id: spec.pane.into(),
            pane_pid: 301 + i as i64,
            bound_at: bound,
            tracked: true,
        });
        info.push(format!(
            "I\t{}\t{}\t0\t\t\t{}\t/tmp/lantern",
            spec.pane,
            301 + i,
            spec.id
        ));
        panes.push(format!("P {} @{} $0 1 0 0 0 {}", spec.pane, 2 + i, spec.id));
    }
    let deps = Deps {
        home: b.home.clone(),
        ..Deps::default()
    };
    let mut st = loaded_with(&b, TOML, deps, snap);
    link_up(&b, &mut st);
    handle_checked(&mut st, Input::StartDrained, b.now());
    let info: Vec<&str> = info.iter().map(String::as_str).collect();
    listed(&mut st, &b, &info, &[]);
    let panes: Vec<&str> = panes.iter().map(String::as_str).collect();
    refresh_answered(&mut st, b.now(), lists_with_control(&panes, &[]));
    assert!(st.tmux().reconciled());
    (b, st)
}

/// The typical brain plus a Codex session that moa launched and hasn't heard from.
fn codex_brain() -> (TypicalBrain, State, SessionId) {
    let (b, st) = world(&[Spec::codex(false)]);
    (b, st, id(X))
}

/// `input`, `plus_ms` after the brain's now.
fn go(b: &TypicalBrain, st: &mut State, plus_ms: i64, input: Input) -> Vec<Effect> {
    handle_checked(st, input, at(UtcMs(b.now().wall.0 + plus_ms)))
}

fn start(source: StartSource) -> HookKind {
    HookKind::SessionStarted { source }
}

fn ended(reason: &str) -> HookKind {
    HookKind::SessionEnded {
        reason: reason.into(),
    }
}

fn turn_ended() -> HookKind {
    HookKind::TurnEnded {
        last_message: "Done.".into(),
    }
}

fn session(st: &State, id: SessionId) -> Session {
    st.session(id).unwrap().clone()
}

/// The session's conversation heard from last.
fn current(st: &State, id: SessionId) -> Conversation {
    st.conversations_of(id)
        .max_by_key(|c| (c.last_seen_at, c.first_seen_at))
        .unwrap()
        .clone()
}

fn event_kinds(fx: &[Effect]) -> Vec<String> {
    changes(fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::Event(e) => Some(e.kind.0.clone()),
            _ => None,
        })
        .collect()
}

fn activity_texts(fx: &[Effect]) -> Vec<String> {
    changes(fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::Activity(a) => Some(a.text.clone()),
            _ => None,
        })
        .collect()
}

fn canonical_codex_store(b: &TypicalBrain, dir: &str) -> String {
    std::fs::canonicalize(b.home.join(dir))
        .unwrap_or_else(|_| b.home.join(dir))
        .display()
        .to_string()
}

#[test]
fn the_first_event_binds_its_conversation_whatever_it_is() {
    let (b, mut st, x) = codex_brain();
    go(
        &b,
        &mut st,
        1000,
        codex_hook(&b, x, C1, 1, 1000, turn_ended()),
    );
    let c = current(&st, x);
    assert_eq!(c.conversation_id, C1);
    assert_eq!(c.reason, ConversationReason::Start);
    assert_eq!(c.agent_kind, AgentKind::Codex);
    assert_eq!(session(&st, x).activity_why.as_deref(), Some("Done."));
    assert_eq!(
        c.store_dir.as_deref(),
        Some(canonical_codex_store(&b, ".codex-c").as_str())
    );

    let (b, mut st, x) = codex_brain();
    go(
        &b,
        &mut st,
        1000,
        codex_hook(&b, x, C1, 1, 1000, start(StartSource::Startup)),
    );
    assert_eq!(current(&st, x).conversation_id, C1);
    let s = session(&st, x);
    assert_eq!(s.activity, Activity::Idle);
    assert_eq!(s.activity_why, None);
}

#[test]
fn any_later_start_rotates_whatever_its_word() {
    let (b, mut st, x) = codex_brain();
    go(
        &b,
        &mut st,
        1000,
        codex_hook(&b, x, C1, 1, 1000, turn_ended()),
    );
    let rows = |st: &State| st.conversations_of(x).count();

    let rotations = [
        (C2, StartSource::Startup, ConversationReason::Start),
        (C3, StartSource::Clear, ConversationReason::Clear),
        (C4, StartSource::Fork, ConversationReason::Fork),
    ];
    for (i, (conv, source, reason)) in rotations.into_iter().enumerate() {
        let ms = 2000 + 1000 * i as i64;
        go(
            &b,
            &mut st,
            ms,
            codex_hook(&b, x, conv, 2 + i as u32, ms, start(source)),
        );
        let c = current(&st, x);
        assert_eq!((c.conversation_id.as_str(), c.reason), (conv, reason));
        assert_eq!(session(&st, x).activity, Activity::Idle);
    }
    assert_eq!(rows(&st), 4);

    // A resume of the first: current again, moved, and no new row.
    go(
        &b,
        &mut st,
        9000,
        codex_hook(&b, x, C1, 9, 9000, start(StartSource::Resume)),
    );
    let c = current(&st, x);
    assert_eq!(c.conversation_id, C1);
    assert_eq!(c.last_seen_at, UtcMs(b.now().wall.0 + 9000));
    assert_eq!(rows(&st), 4);
    assert_eq!(session(&st, x).activity, Activity::Idle);
}

#[test]
fn a_start_without_codex_home_is_on_codexs_default_store() {
    let (b, mut st, x) = codex_brain();
    let mut input = codex_hook(&b, x, C1, 1, 1000, start(StartSource::Startup));
    if let Input::Hook { envelope, .. } = &mut input {
        envelope.store_dir = None;
    }
    go(&b, &mut st, 1000, input);
    assert_eq!(
        current(&st, x).store_dir.as_deref(),
        Some(canonical_codex_store(&b, ".codex").as_str())
    );
}

/// `/new` makes Codex end the old conversation a moment after the new one starts: the end
/// is history, never the tab's.
#[test]
fn a_session_end_a_minute_after_new_never_sleeps_the_tab() {
    for ended_conv in [C1, C2] {
        let (b, mut st, x) = codex_brain();
        go(
            &b,
            &mut st,
            1000,
            codex_hook(&b, x, C1, 1, 1000, turn_ended()),
        );
        go(
            &b,
            &mut st,
            2000,
            codex_hook(&b, x, C2, 2, 2000, start(StartSource::Startup)),
        );
        let fx = go(
            &b,
            &mut st,
            60_000,
            codex_hook(&b, x, ended_conv, 3, 60_000, ended("other")),
        );
        let s = session(&st, x);
        assert_eq!(s.lifecycle, Lifecycle::Live, "{ended_conv}");
        assert_eq!(s.asleep_at, None, "{ended_conv}");
        assert!(st.binding(x).is_some(), "{ended_conv}");
        assert_eq!(event_kinds(&fx), ["session.ended"], "{ended_conv}");
        assert!(activity_texts(&fx).is_empty(), "{ended_conv}: {fx:?}");
    }
}

#[test]
fn the_tabs_end_puts_a_codex_session_to_sleep() {
    let (b, mut st, x) = codex_brain();
    go(
        &b,
        &mut st,
        1000,
        codex_hook(&b, x, C1, 1, 1000, turn_ended()),
    );
    feed(
        &b,
        &mut st,
        TmuxIn::Notification(Notification::Message("moa:hook pane-exited %9".into())),
    );
    let s = session(&st, x);
    assert_eq!(s.lifecycle, Lifecycle::Ended);
    assert!(s.asleep_at.is_some());
}

#[test]
fn a_codex_event_under_a_claude_slot_is_dropped() {
    let (b, mut st) = world(&[Spec::claude()]);
    let before = session(&st, id(K));
    let input = codex_hook(&b, id(K), C1, 1, 1000, start(StartSource::Startup));
    let fx = go(&b, &mut st, 1000, input);
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert_eq!(session(&st, id(K)), before);
    assert!(
        fx.iter().any(|e| matches!(e, Effect::Log(l)
            if l.level == LogLevel::Info && l.message == FOREIGN)),
        "{fx:?}"
    );
}

#[test]
fn a_codex_session_takes_no_ask_or_send_yet() {
    let (b, mut st, x) = codex_brain();
    go(
        &b,
        &mut st,
        1000,
        codex_hook(&b, x, C1, 1, 1000, turn_ended()),
    );
    assert!(!st.is_free(x));

    let ask = Op::Ask {
        to: X.into(),
        text: "How is it going?".into(),
        timeout_s: 60,
    };
    let input = Input::Client {
        conn: ConnId(1),
        req: ReqId(1),
        caller: asks::moa(),
        op: ask,
    };
    let fx = handle_checked(&mut st, input, b.now());
    assert!(asks::typed(&fx).is_empty(), "{fx:?}");
    let rows: Vec<_> = st
        .asks()
        .filter(|a| a.to_session == Some(AskTarget::Session(x)))
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, AskStatus::Pending);

    let op = Op::Send {
        session: X.into(),
        text: "Carry on.".into(),
        task: None,
    };
    let fx = send(&b, &mut st, 2, op);
    assert!(asks::typed(&fx).is_empty(), "{fx:?}");
}

/// moa's own timer sleeps an idle Codex session as it does a Claude one: live, idle, heard
/// from after its bind, off screen and past the threshold.
#[test]
fn moa_sleeps_an_idle_codex_session() {
    // Five hours idle: due in an hour, which the timer finds at two.
    let both = [Spec::codex(true).idle_for(5), Spec::claude().idle_for(5)];
    let (b, mut st) = world(&both);
    let due = UtcMs(b.now().wall.0 + 2 * HOUR);
    for who in [X, K] {
        assert_eq!(moa_core::sleep::why_not(&st, id(who), due, 6 * HOUR), None);
    }
    handle_checked(&mut st, Input::Timer(TimerKey::Sleep), at(due));
    for who in [X, K] {
        assert_eq!(session(&st, id(who)).lifecycle, Lifecycle::Ended);
        assert!(session(&st, id(who)).asleep_at.is_some());
        assert!(st.binding(id(who)).is_none());
    }

    // Idle for an hour, it is a deadline: the timer is armed for a Codex session as for a
    // Claude one.
    for spec in [Spec::claude().idle_for(1), Spec::codex(true).idle_for(1)] {
        let (b, mut st) = world(&[spec]);
        let fx = handle_checked(&mut st, Input::Timer(TimerKey::Sleep), b.now());
        assert_eq!(timers_armed(&fx).len(), 1, "{fx:?}");
    }
}

/// A Codex tab moa launched and hasn't heard from may be working: it is kept, as a Claude
/// one is.
#[test]
fn a_codex_tab_not_started_yet_is_never_slept() {
    let (b, mut st) = world(&[Spec::codex(false).idle_for(12)]);
    let due = UtcMs(b.now().wall.0 + 2 * HOUR);
    assert_eq!(
        moa_core::sleep::why_not(&st, id(X), due, 6 * HOUR),
        Some("never heard from")
    );
    handle_checked(&mut st, Input::Timer(TimerKey::Sleep), at(due));
    assert_eq!(session(&st, id(X)).lifecycle, Lifecycle::Live);
    assert!(st.binding(id(X)).is_some());
}

fn timers_armed(fx: &[Effect]) -> Vec<&Effect> {
    fx.iter()
        .filter(|e| {
            matches!(
                e,
                Effect::SetTimer {
                    key: TimerKey::Sleep,
                    ..
                }
            )
        })
        .collect()
}

/// The answer to a Codex start under `conv`, sent as a request.
fn start_answer(b: &TypicalBrain, st: &mut State, x: SessionId, conv: &str, n: u32) -> Value {
    let mut input = codex_hook(
        b,
        x,
        conv,
        n,
        1000 * i64::from(n),
        start(StartSource::Startup),
    );
    if let Input::Hook { reply, .. } = &mut input {
        *reply = Some((ConnId(5), ReqId(7)));
    }
    let fx = go(b, st, 1000 * i64::from(n), input);
    let replies = replies(&fx);
    let [(_, Ok(done))] = &replies[..] else {
        panic!("one answer: {fx:?}");
    };
    done.data.clone()
}

#[test]
fn a_codex_start_gets_the_codex_note() {
    let (b, mut st, x) = codex_brain();
    assert_eq!(
        start_answer(&b, &mut st, x, C1, 1),
        serde_json::json!({ "context": moa_core::peers::CODEX_PEERS_NOTE })
    );
}

#[test]
fn every_codex_start_gets_the_note() {
    let (b, mut st, x) = codex_brain();
    for (n, conv) in [(1, C1), (2, C2)] {
        assert_eq!(
            start_answer(&b, &mut st, x, conv, n),
            serde_json::json!({ "context": moa_core::peers::CODEX_PEERS_NOTE }),
            "{conv}"
        );
    }
}

/// What the user asks for by name is not moa's own timer: `sleep` puts a live Codex session
/// to sleep and `close` closes one, as they do a Claude session.
#[test]
fn a_sleep_or_close_you_ask_for_still_works_on_a_codex_session() {
    let specs: [fn() -> Spec; 2] = [|| Spec::codex(true), Spec::claude];
    for make in specs {
        for asleep in [true, false] {
            let spec = make().idle_for(1);
            let (kind, name) = (spec.kind, spec.id);
            let (b, mut st) = world(&[spec]);
            let op = match asleep {
                true => Op::SessionSleep {
                    qs: vec![name.into()],
                    idle_ms: None,
                    dry_run: false,
                },
                false => Op::SessionClose { q: name.into() },
            };
            let fx = send(&b, &mut st, 1, op);
            let [(_, reply)] = &replies(&fx)[..] else {
                panic!("one answer: {fx:?}");
            };
            assert!(reply.is_ok(), "{kind:?}: {reply:?}");
            let s = session(&st, id(name));
            assert_eq!(s.lifecycle, Lifecycle::Ended, "{kind:?} asleep={asleep}");
            assert_eq!(s.asleep_at.is_some(), asleep, "{kind:?} asleep={asleep}");
            assert!(st.binding(id(name)).is_none(), "{kind:?} asleep={asleep}");
        }
    }
}

const T1: &str = "turn-1";
const T2: &str = "turn-2";
const A1: &str = "agent-1";
const A2: &str = "agent-2";
const REPLY: &str = "<send_user_message_question_reply>\n[Red]";

fn prompted(turn: &str, prompt: &str) -> HookKind {
    HookKind::Prompted {
        turn: turn.into(),
        prompt: prompt.into(),
    }
}

fn needs_answer(what: &str) -> HookKind {
    HookKind::NeedsAnswer { what: what.into() }
}

fn needs_permission(tool: &str) -> HookKind {
    HookKind::NeedsPermission { tool: tool.into() }
}

fn sub_needs(thread: &str, tool: &str) -> HookKind {
    HookKind::SubagentNeedsPermission {
        thread: thread.into(),
        tool: tool.into(),
    }
}

fn sub_cleared(thread: &str) -> HookKind {
    HookKind::SubagentCleared {
        thread: thread.into(),
    }
}

/// A Codex session's run of events in conversation `C1`: each call is one hook, `ms` after
/// the brain's now, with its own sequence number. What every call committed is kept.
struct Run {
    b: TypicalBrain,
    st: State,
    x: SessionId,
    seq: u32,
    fx: Vec<Effect>,
    /// The session events there were before the run began.
    skip: usize,
}

impl Run {
    /// A fresh Codex session bound to `C1` by a start.
    fn bound() -> Run {
        let (b, st, x) = codex_brain();
        let mut run = Run {
            b,
            st,
            x,
            seq: 0,
            fx: Vec::new(),
            skip: 0,
        };
        run.at(10, start(StartSource::Startup));
        run.skip = run.st.session_events().count();
        run
    }

    /// Hook `kind` at `ms`: what it committed.
    fn at(&mut self, ms: i64, kind: HookKind) -> Vec<Effect> {
        self.seq += 1;
        let input = codex_hook(&self.b, self.x, C1, self.seq, ms, kind);
        let fx = go(&self.b, &mut self.st, ms, input);
        self.fx.extend(fx.clone());
        fx
    }

    fn session(&self) -> Session {
        session(&self.st, self.x)
    }

    /// How the session shows `ms` after the brain's now.
    fn shown(&self, ms: i64) -> (DisplayState, String) {
        display_state(&self.session(), UtcMs(self.b.now().wall.0 + ms))
    }

    /// How many `kind` rows of the events table every call has committed.
    fn rows(&self, kind: &str) -> usize {
        event_kinds(&self.fx).iter().filter(|k| *k == kind).count()
    }

    fn whats(&self) -> Vec<EventWhat> {
        self.st
            .session_events()
            .skip(self.skip)
            .map(|e| e.what)
            .collect()
    }
}

#[test]
fn a_prompt_that_overtakes_the_first_start_binds_and_the_start_is_history() {
    let (b, mut st, x) = codex_brain();
    go(
        &b,
        &mut st,
        200,
        codex_hook(&b, x, C1, 1, 200, prompted(T1, "tidy the notes")),
    );
    let fx = go(
        &b,
        &mut st,
        300,
        codex_hook(&b, x, C1, 2, 50, start(StartSource::Startup)),
    );
    let s = session(&st, x);
    assert_eq!(s.activity, Activity::Working);
    assert_eq!(s.activity_why.as_deref(), Some("tidy the notes"));
    let rows: Vec<_> = st.conversations_of(x).collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].conversation_id, C1);
    assert_eq!(rows[0].reason, ConversationReason::Start);
    assert_eq!(event_kinds(&fx), ["session.started"]);
}

#[test]
fn a_steer_keeps_the_turn_and_starts_nothing() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, prompted(T1, "also check the docs"));
    let s = r.session();
    assert_eq!(s.activity, Activity::Working);
    assert_eq!(s.activity_why.as_deref(), Some("also check the docs"));
    assert_eq!(s.last_prompt.as_deref(), Some("also check the docs"));
    assert_eq!(r.rows("turn.started"), 1);
    let steered = activity_texts(&r.fx);
    assert_eq!(
        steered.iter().filter(|t| t.contains('›')).count(),
        1,
        "{steered:?}"
    );

    r.at(
        300,
        HookKind::TurnEnded {
            last_message: "All tidy.".into(),
        },
    );
    assert_eq!(r.session().activity, Activity::Idle);
    assert_eq!(r.session().activity_why.as_deref(), Some("All tidy."));
    assert_eq!(r.shown(300), (DisplayState::Done, "All tidy.".into()));
}

#[test]
fn a_new_turn_after_the_last_ended_is_a_turn() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, turn_ended());
    r.at(300, prompted(T2, "now the docs"));
    assert_eq!(r.rows("turn.started"), 2);
    assert_eq!(r.session().activity_why.as_deref(), Some("now the docs"));
}

#[test]
fn a_question_outlives_its_turn() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, needs_answer("Red or blue?"));
    assert_eq!(
        r.shown(200),
        (DisplayState::Question, "Red or blue?".into())
    );
    assert_eq!(r.whats(), [EventWhat::NeedsYou]);

    r.at(300, HookKind::NeedsCleared);
    r.at(
        400,
        HookKind::TurnEnded {
            last_message: "I sent the poll.".into(),
        },
    );
    assert_eq!(
        r.shown(400),
        (DisplayState::Question, "Red or blue?".into())
    );
    assert_eq!(
        r.session().last_turn_end_at,
        Some(UtcMs(r.b.now().wall.0 + 400))
    );
    assert_eq!(r.whats(), [EventWhat::NeedsYou]);

    r.at(500, prompted(T2, "blue"));
    assert_eq!(r.session().activity, Activity::Working);
}

#[test]
fn a_reply_is_shown_as_answered_and_starts_nothing() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, needs_answer("Red or blue?"));
    r.at(300, prompted(T1, REPLY));
    let s = r.session();
    assert_eq!(s.activity, Activity::Working);
    assert_eq!(s.activity_why.as_deref(), Some("answered its question"));
    assert_eq!(r.rows("turn.started"), 1);
    r.at(400, turn_ended());
    assert_eq!(r.session().activity, Activity::Idle);
}

#[test]
fn an_interrupt_is_idle_interrupted_not_failed() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, HookKind::TurnInterrupted);
    let s = r.session();
    assert_eq!(
        (s.activity, s.activity_why.as_deref()),
        (Activity::Idle, Some("interrupted"))
    );
    assert_eq!(s.last_turn_end_at, None);
    assert_eq!(r.rows("turn.interrupted"), 1);
    assert_eq!(r.whats(), []);

    r.at(300, prompted(T2, "again"));
    assert_eq!(r.rows("turn.started"), 2);
}

#[test]
fn a_subagents_permission_is_cleared_only_by_its_own_thread() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, sub_needs(A1, "Bash"));
    assert_eq!(
        r.shown(200),
        (DisplayState::Waiting, "permission: Bash".into())
    );
    assert_eq!(r.whats(), [EventWhat::NeedsYou]);

    r.at(300, HookKind::NeedsCleared);
    assert_eq!(r.shown(300).0, DisplayState::Waiting);
    r.at(400, sub_cleared(A2));
    assert_eq!(r.shown(400).0, DisplayState::Waiting);

    r.at(500, sub_cleared(A1));
    assert_eq!(
        r.shown(500),
        (DisplayState::Working, "tidy the notes".into())
    );
}

#[test]
fn a_subagents_model_request_never_answers_a_main_permission() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, needs_permission("Bash"));
    r.at(300, sub_cleared(A1));
    assert_eq!(r.shown(300).0, DisplayState::Waiting);
    r.at(400, HookKind::NeedsCleared);
    assert_eq!(r.shown(400).0, DisplayState::Working);
}

#[test]
fn a_subagents_events_mid_turn_change_nothing() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    let before = r.session();
    let conversation = current(&r.st, r.x);
    let fx = r.at(200, sub_cleared(A1));
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert_eq!(r.session(), before);
    assert_eq!(r.session().activity_at, before.activity_at);
    assert_eq!(current(&r.st, r.x), conversation);
}

#[test]
fn a_failed_request_fails_and_a_later_request_recovers() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(
        200,
        HookKind::TurnFailed {
            error: "the model was unreachable".into(),
        },
    );
    assert_eq!(
        r.shown(200),
        (DisplayState::Failed, "the model was unreachable".into())
    );
    r.at(300, HookKind::NeedsCleared);
    assert_eq!(
        r.shown(300),
        (DisplayState::Working, "tidy the notes".into())
    );
}

#[test]
fn a_new_conversation_clears_the_question() {
    let mut r = Run::bound();
    r.at(100, needs_answer("Red or blue?"));
    assert_eq!(r.session().activity, Activity::NeedsAnswer);
    let input = codex_hook(&r.b, r.x, C2, 50, 200, start(StartSource::Startup));
    go(&r.b, &mut r.st, 200, input);
    assert_eq!(r.session().activity, Activity::Idle);
}

#[test]
fn a_turn_that_says_interrupted_is_still_a_finished_turn() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(
        200,
        HookKind::TurnEnded {
            last_message: "interrupted".into(),
        },
    );
    assert_eq!(r.whats(), [EventWhat::Finished]);
}

#[test]
fn a_turn_id_is_forgotten_when_the_tab_ends() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    assert_eq!(r.rows("turn.started"), 1);
    feed(
        &r.b,
        &mut r.st,
        TmuxIn::Notification(Notification::Message("moa:hook pane-exited %9".into())),
    );
    assert_eq!(r.session().lifecycle, Lifecycle::Ended);
    r.at(400, prompted(T1, "carry on"));
    assert_eq!(r.rows("turn.started"), 2);
}

#[test]
fn a_claude_event_under_a_codex_slot_is_dropped() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    let before = r.session();
    let rows = r.st.conversations_of(r.x).count();
    for (seq, kind) in [(90, start(StartSource::Resume)), (91, turn_ended())] {
        let at = UtcMs(r.b.now().wall.0 + 200);
        let claude = envelope(&r.x.to_string(), C2, at, seq, kind);
        let fx = go(
            &r.b,
            &mut r.st,
            200,
            Input::Hook {
                reply: None,
                envelope: claude,
            },
        );
        assert!(changes(&fx).is_empty(), "{fx:?}");
        assert!(
            fx.iter()
                .any(|e| matches!(e, Effect::Log(l) if l.message == FOREIGN)),
            "{fx:?}"
        );
    }
    assert_eq!(r.session(), before);
    assert_eq!(r.shown(200).0, DisplayState::Working);
    assert_eq!(r.st.conversations_of(r.x).count(), rows);
    assert_eq!(current(&r.st, r.x).conversation_id, C1);
}

/// A question open, a permission asked and cleared by `ask` and `clear`: the question is
/// back, through the turn's end too, until the user's next message.
fn a_question_survives(ask: HookKind, clear: HookKind) {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, needs_answer("Red or blue?"));
    r.at(300, ask.clone());
    assert_eq!(
        r.shown(300),
        (DisplayState::Waiting, "permission: Bash".into())
    );
    r.at(400, clear.clone());
    assert_eq!(
        r.shown(400),
        (DisplayState::Question, "Red or blue?".into())
    );
    r.at(
        500,
        HookKind::TurnEnded {
            last_message: "I sent the poll.".into(),
        },
    );
    assert_eq!(
        r.shown(500),
        (DisplayState::Question, "Red or blue?".into())
    );
    assert_eq!(
        r.session().last_turn_end_at,
        Some(UtcMs(r.b.now().wall.0 + 500))
    );
    assert_eq!(r.whats(), [EventWhat::NeedsYou]);

    r.at(600, prompted(T2, "blue"));
    assert_eq!(r.session().activity, Activity::Working);
    r.at(700, ask);
    r.at(800, clear);
    assert_eq!(r.shown(800).0, DisplayState::Working);
}

#[test]
fn a_question_survives_a_permission_asked_while_it_is_open() {
    a_question_survives(needs_permission("Bash"), HookKind::NeedsCleared);
}

#[test]
fn a_question_survives_a_subagents_permission() {
    a_question_survives(sub_needs(A1, "Bash"), sub_cleared(A1));
}

#[test]
fn an_interrupt_or_a_new_conversation_forgets_the_question() {
    let mut r = Run::bound();
    r.at(100, needs_answer("Red or blue?"));
    r.at(200, needs_permission("Bash"));
    r.at(300, HookKind::TurnInterrupted);
    assert_eq!(r.shown(300), (DisplayState::Idle, "interrupted".into()));
    r.at(400, HookKind::NeedsCleared);
    assert_ne!(r.session().activity, Activity::NeedsAnswer);

    let mut r = Run::bound();
    r.at(100, needs_answer("Red or blue?"));
    r.at(200, needs_permission("Bash"));
    let input = codex_hook(&r.b, r.x, C2, 50, 300, start(StartSource::Startup));
    go(&r.b, &mut r.st, 300, input);
    r.at(400, HookKind::NeedsCleared);
    assert_ne!(r.session().activity, Activity::NeedsAnswer);
}

/// A Claude `kind` start in the tab `%9` of the link's server, with no slot.
fn claude_start_in_tab(r: &mut Run, seq: u32, kind: HookKind) -> Vec<Effect> {
    let at = UtcMs(r.b.now().wall.0 + 200);
    let mut env = envelope("", C2, at, seq, kind);
    env.slot = None;
    env.pane = Some("%9".into());
    env.tmux_socket = Some("moa".into());
    go(
        &r.b,
        &mut r.st,
        200,
        Input::Hook {
            reply: None,
            envelope: env,
        },
    )
}

#[test]
fn a_claude_start_in_a_codex_tab_never_rotates_it() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    let before = r.session();
    let rows = r.st.conversations_of(r.x).count();
    let fx = claude_start_in_tab(&mut r, 90, start(StartSource::Clear));
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert_eq!(r.session(), before);
    assert_eq!(r.st.conversations_of(r.x).count(), rows);
    assert_eq!(current(&r.st, r.x).conversation_id, C1);
}

#[test]
fn a_compaction_keeps_the_open_question() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, needs_answer("Red or blue?"));
    r.at(300, needs_permission("Bash"));
    r.at(400, start(StartSource::Compact));
    r.at(500, HookKind::NeedsCleared);
    assert_eq!(
        r.shown(500),
        (DisplayState::Question, "Red or blue?".into())
    );
}

#[test]
fn a_reply_clears_the_open_question() {
    let mut r = Run::bound();
    r.at(100, prompted(T1, "tidy the notes"));
    r.at(200, needs_answer("Red or blue?"));
    r.at(300, prompted(T1, REPLY));
    r.at(400, turn_ended());
    let s = r.session();
    assert_eq!(s.activity, Activity::Idle);
    assert_ne!(r.shown(400).0, DisplayState::Question);
}
