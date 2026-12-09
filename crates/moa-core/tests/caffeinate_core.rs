//! The keep-awake switch in the core: what this brain's work, the shared folder, the idle
//! timer and a hand on the switch come to as effects, on the status line, in the status
//! topic and as toasts. Every input through `handle_checked`; nothing runs.

mod common;

use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use moa_core::caffeinate::{CaffeinateMode, Shared, TOAST_ASK, TOAST_AUTO, TOAST_OFF, UNAVAILABLE};
use moa_core::config::{BrainName, Config};
use moa_core::effect::{
    CaffeinateFile, Effect, Input, Publish, TimerKey, TmuxIn, TmuxToken, handle_checked,
};
use moa_core::hook::HookKind;
use moa_core::model::{
    Activity, AgentKind, Conversation, ConversationReason, Lifecycle, Location, PaneBinding,
    Session, SessionId,
};
use moa_core::op::{ConnId, Done, Op, OpError, ReqId};
use moa_core::publish::Topic;
use moa_core::state::{CallerInfo, Snapshot, State};
use moa_core::tmux::cmd::Cmd;
use moa_core::tmux::ids::{ClientName, Generation};
use moa_core::tmux::status::counts_text;
use moa_core::tmux::toast::toast_line;
use moa_core::{Now, UtcMs};
use moa_testkit::brain::TypicalBrain;
use serde_json::{Value, json};

use CaffeinateFile::{Asked, Busy, Declined, On, OnByHand};

fn at(wall: UtcMs) -> Now {
    Now::at(
        wall,
        Duration::from_secs(1),
        TimeZone::posix("UTC0").unwrap(),
    )
}

fn now() -> Now {
    at(UtcMs(
        "2026-11-15T14:05:30Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_millisecond(),
    ))
}

/// `ms` milliseconds after [`now`].
fn later(ms: i64) -> Now {
    at(UtcMs(now().wall.0 + ms))
}

fn sid(n: u32) -> SessionId {
    format!("00000000-0000-4000-8000-{n:012}").parse().unwrap()
}

fn conv(n: u32) -> String {
    format!("c0000000-0000-4000-8000-{n:012}")
}

/// Sessions `1..=n`, idle, each bound to its pane `%<n+1>`, in a window nobody looks at.
fn snapshot(n: u32) -> Snapshot {
    let mut snap = Snapshot::default();
    for i in 1..=n {
        snap.sessions.push(Session {
            id: sid(i),
            agent_kind: AgentKind::Claude,
            account: None,
            cwd: None,
            start_cwd: None,
            project_id: None,
            title: Some(format!("s{i}")),
            title_locked: false,
            group_path: None,
            lifecycle: Lifecycle::Live,
            activity: Activity::Idle,
            activity_at: Some(UtcMs(1)),
            activity_why: None,
            last_prompt: None,
            last_turn_end_at: None,
            seen_at: None,
            asleep_at: None,
            archived_at: None,
            location: Location::Here,
            resume_failed: false,
            created_at: UtcMs(1),
            last_seen_at: None,
        });
        snap.conversations.push(Conversation {
            agent_kind: AgentKind::Claude,
            conversation_id: conv(i),
            session_id: sid(i),
            store_dir: None,
            spike_account: None,
            reason: ConversationReason::Start,
            first_seen_at: UtcMs(1),
            last_seen_at: UtcMs(1),
            transcript_path: None,
            transcript_present: None,
            transcript_checked_at: None,
        });
        snap.pane_bindings.push(PaneBinding {
            session_id: sid(i),
            server_pid: 10,
            server_start: 1000,
            socket: "sock".into(),
            pane_id: format!("%{}", i + 1),
            pane_pid: 99,
            bound_at: UtcMs(1),
            tracked: true,
        });
    }
    snap
}

fn started_in(mode: CaffeinateMode, sessions: u32) -> State {
    let mut config = Config::default();
    config.caffeinate.mode = mode;
    let mut s = State::new(BrainName::default_brain(), config);
    handle_checked(&mut s, Input::Startup(Box::new(snapshot(sessions))), now());
    s
}

fn lines(l: &[&str]) -> Result<Vec<String>, String> {
    Ok(l.iter().map(|s| s.to_string()).collect())
}

/// The link comes up with a user's terminal, 120 columns wide, on window `@1`; the bound
/// panes are each in a window nobody looks at.
fn up(s: &mut State) {
    let connected = TmuxIn::Connected {
        conn: 1,
        generation: Generation {
            pid: 10,
            start: 1000,
        },
        version: "3.5a".into(),
        ctl: ClientName("client-9".into()),
        socket: "moa".into(),
    };
    handle_checked(s, Input::Tmux(connected), now());
    let listed = TmuxIn::Replies {
        conn: 1,
        token: TmuxToken::Refresh,
        results: vec![
            lines(&["S $0 moa", "S $1 _moa"]),
            lines(&[
                "P %1 @1 $0 1 1 0 0 ",
                "P %2 @2 $0 1 0 0 0 ",
                "P %3 @3 $0 1 0 0 0 ",
            ]),
            lines(&["C 0 120 $0 /dev/ttys001", "C 1 80 $0 client-9"]),
            Ok(Vec::new()),
        ],
    };
    handle_checked(s, Input::Tmux(listed), now());
}

/// The shared folder as read: a keep-awake program here, nothing else.
fn here() -> Shared {
    Shared {
        available: true,
        ..Shared::default()
    }
}

fn read(s: &mut State, shared: Shared, now: Now) -> Vec<Effect> {
    handle_checked(s, Input::Caffeinate(shared), now)
}

/// Session `n`'s agent says `kind` at `now`, as hook `seq`.
fn hook(s: &mut State, n: u32, seq: u32, kind: HookKind, now: Now) -> Vec<Effect> {
    let envelope = common::envelope(&sid(n).to_string(), &conv(n), now.wall, seq, kind);
    handle_checked(
        s,
        Input::Hook {
            reply: None,
            envelope,
        },
        now,
    )
}

fn turn_started() -> HookKind {
    HookKind::TurnStarted {
        prompt: "go".into(),
    }
}

fn op(s: &mut State, op: Op, now: Now) -> Vec<Effect> {
    handle_checked(
        s,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(1),
            caller: CallerInfo::default(),
            op,
        },
        now,
    )
}

fn console(s: &mut State, line: &str) -> Vec<Effect> {
    op(s, Op::ConsoleCommand { line: line.into() }, now())
}

fn reply(fx: &[Effect]) -> Result<Done, OpError> {
    moa_core::effect::reply_of(fx).expect("a reply").clone()
}

/// The shared folder's files `fx` writes (`true`) or removes, in order.
fn files(fx: &[Effect]) -> Vec<(CaffeinateFile, bool)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::CaffeinateFile { file, present } => Some((*file, *present)),
            _ => None,
        })
        .collect()
}

/// Whether `fx` starts (`true`) or stops the keep-awake process, in order.
fn awake(fx: &[Effect]) -> Vec<bool> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::KeepAwake(on) => Some(*on),
            _ => None,
        })
        .collect()
}

/// The idle timer's arms (`Some`) and cancels (`None`) in `fx`.
fn idle_timer(fx: &[Effect]) -> Vec<Option<UtcMs>> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::SetTimer {
                key: TimerKey::Caffeinate,
                at,
            } => Some(Some(*at)),
            Effect::CancelTimer(TimerKey::Caffeinate) => Some(None),
            _ => None,
        })
        .collect()
}

fn written(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Tmux {
                cmds, token: None, ..
            } => Some(cmds),
            _ => None,
        })
        .flatten()
        .map(Cmd::line)
        .collect()
}

/// The toast's timer fires at `now`; the toasts it shows.
fn toasts_at(s: &mut State, now: Now) -> Vec<String> {
    let fx = handle_checked(s, Input::Timer(TimerKey::Toast), now);
    written(&fx)
        .into_iter()
        .filter(|l| l.starts_with("display-message"))
        .collect()
}

fn shows(toasts: &[String], headline: &str) -> bool {
    let line = toast_line(headline, 120);
    toasts.iter().any(|t| t.contains(&line))
}

/// The status line's writes in `fx`.
fn status_writes(fx: &[Effect]) -> Vec<String> {
    written(fx)
        .into_iter()
        .filter(|l| l.starts_with("set-option -g @moa_status"))
        .collect()
}

/// The `caffeinate` row of the last status topic `fx` publishes.
fn status_row(fx: &[Effect]) -> Option<Value> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Publish(Publish::Model(m)) => m.topics.get(&Topic::Status),
            _ => None,
        })
        .next_back()
        .map(|rows| rows["caffeinate"].clone())
}

#[test]
fn a_session_starting_work_writes_busy_and_asks() {
    let mut s = started_in(CaffeinateMode::Ask, 1);
    up(&mut s);
    let fx = read(&mut s, here(), now());
    assert!(files(&fx).is_empty(), "{fx:?}");

    let fx = hook(&mut s, 1, 1, turn_started(), now());
    assert_eq!(files(&fx), [(Busy, true), (Asked, true)]);
    assert!(awake(&fx).is_empty(), "asked, not switched: {fx:?}");
    assert!(shows(&toasts_at(&mut s, later(1_000)), TOAST_ASK));

    // Asked once a stretch: more work asks nothing.
    hook(&mut s, 1, 2, turn_started(), later(2_000));
    assert!(toasts_at(&mut s, later(3_000)).is_empty());

    // "Not now" during work holds for the stretch, and says so.
    let fx = console(&mut s, "/caffeinate no");
    assert_eq!(files(&fx), [(Declined, true)]);
    assert_eq!(
        reply(&fx).unwrap().text,
        "not now: moa won't ask again until agents are idle"
    );
}

/// Nothing is written or asked before the shared folder has been read: its first read,
/// in the middle of work, asks.
#[test]
fn work_before_the_first_read_asks_once_read() {
    let mut s = started_in(CaffeinateMode::Ask, 1);
    up(&mut s);
    let fx = hook(&mut s, 1, 1, turn_started(), now());
    assert!(files(&fx).is_empty(), "{fx:?}");

    let fx = read(&mut s, here(), now());
    assert_eq!(files(&fx), [(Busy, true), (Asked, true)]);
    assert!(idle_timer(&fx).is_empty(), "{fx:?}");
    assert!(shows(&toasts_at(&mut s, later(1_000)), TOAST_ASK));
}

#[test]
fn the_status_line_shows_a_cup_while_on() {
    let mut s = started_in(CaffeinateMode::Ask, 1);
    up(&mut s);
    read(&mut s, here(), now());
    assert!(!counts_text(&s).contains('☕'));

    let fx = op(
        &mut s,
        Op::Caffeinate {
            to: Some("on".into()),
        },
        now(),
    );
    let w = status_writes(&fx);
    assert_eq!(w.len(), 1, "{fx:?}");
    assert!(w[0].contains("#[fg=#ebcb8b]☕"), "{w:?}");
    // After the unread part, before the counts.
    assert!(counts_text(&s).starts_with("#[fg=#ebcb8b]☕  #[fg="));

    let fx = op(
        &mut s,
        Op::Caffeinate {
            to: Some("off".into()),
        },
        now(),
    );
    let w = status_writes(&fx);
    assert_eq!(w.len(), 1, "{fx:?}");
    assert!(!w[0].contains('☕'), "{w:?}");
}

#[test]
fn the_status_row_publishes_the_view() {
    let mut s = started_in(CaffeinateMode::Ask, 1);
    let fx = read(&mut s, here(), now());
    assert_eq!(
        status_row(&fx),
        Some(json!({"key": "caffeinate", "on": false, "asking": false, "available": true}))
    );
    // Read again, unchanged: nothing is published.
    let fx = read(&mut s, here(), now());
    assert_eq!(status_row(&fx), None);

    let fx = hook(&mut s, 1, 1, turn_started(), now());
    assert_eq!(
        status_row(&fx),
        Some(json!({"key": "caffeinate", "on": false, "asking": true, "available": true}))
    );
    let fx = console(&mut s, "/caffeinate on");
    assert_eq!(
        status_row(&fx),
        Some(json!({"key": "caffeinate", "on": true, "asking": false, "available": true}))
    );
}

#[test]
fn console_caffeinate_on_writes_on_and_holds() {
    let mut s = started_in(CaffeinateMode::Ask, 1);
    read(&mut s, here(), now());

    // Nothing works here: on by hand carries the marker, and the last stretch's question goes.
    let fx = console(&mut s, "/caffeinate on");
    assert_eq!(
        files(&fx),
        [(OnByHand, true), (Declined, false), (Asked, false)]
    );
    assert_eq!(awake(&fx), [true]);
    assert_eq!(
        reply(&fx).unwrap().text,
        "the machine stays awake while agents work"
    );

    // A bare `/caffeinate` toggles.
    let fx = console(&mut s, "/caffeinate");
    assert_eq!(files(&fx), [(On, false)]);
    assert_eq!(awake(&fx), [false]);
    assert_eq!(reply(&fx).unwrap().text, "the machine may sleep");

    // Nothing works here: "not now" has no stretch to hold for, so it writes nothing, and
    // says only that the machine may sleep.
    let fx = console(&mut s, "/caffeinate no");
    assert_eq!(files(&fx), []);
    assert_eq!(reply(&fx).unwrap().text, "the machine may sleep");

    let fx = console(&mut s, "/caffeinate");
    assert_eq!(
        files(&fx),
        [(OnByHand, true), (Declined, false), (Asked, false)]
    );
    let fx = console(&mut s, "/caffeinate off");
    assert_eq!(files(&fx), [(On, false)]);
    assert_eq!(reply(&fx).unwrap().text, "the machine may sleep");
}

#[test]
fn caffeinate_refuses_other_words() {
    let usage = "usage: caffeinate [on|off|no]";
    let mut s = started_in(CaffeinateMode::Ask, 1);
    read(&mut s, here(), now());
    let fx = op(
        &mut s,
        Op::Caffeinate {
            to: Some("maybe".into()),
        },
        now(),
    );
    assert_eq!(reply(&fx), Err(OpError(usage.into())));
    assert!(files(&fx).is_empty());
    for line in ["/caffeinate maybe", "/caffeinate on off"] {
        let fx = console(&mut s, line);
        assert_eq!(reply(&fx), Err(OpError(usage.into())), "{line}");
        assert!(files(&fx).is_empty());
    }
}

/// Review Focus 4: without a keep-awake program, `on` is refused and nothing is written.
#[test]
fn on_is_refused_without_the_program() {
    let mut s = started_in(CaffeinateMode::Ask, 1);
    read(&mut s, Shared::default(), now());
    let fx = console(&mut s, "/caffeinate on");
    assert_eq!(reply(&fx), Err(OpError(UNAVAILABLE.into())));
    assert!(files(&fx).is_empty() && awake(&fx).is_empty(), "{fx:?}");
}

#[test]
fn moa_thinking_counts_as_working() {
    use common::central::{caps, end_turn, hear_at, moa_from, opened, prompt_at, started};
    use moa_core::central::wire::Opened;

    let b = TypicalBrain::new();
    let mut st = moa_from(&b, "acct-a", Snapshot::default());
    read(&mut st, here(), b.now());
    let generation = st.central().generation + 1;
    let mut fx = prompt_at(&mut st, b.now(), 1, "hello", false);
    fx.extend(hear_at(
        &mut st,
        b.now(),
        started(generation, caps(true, true, true)),
    ));
    assert!(files(&fx).is_empty(), "starting isn't thinking: {fx:?}");
    let fx = hear_at(&mut st, b.now(), opened(generation, "t-1", Opened::New));
    assert_eq!(files(&fx), [(Busy, true), (Asked, true)]);

    let fx = end_turn(&mut st, b.now().wall.0 + 1_000);
    assert_eq!(files(&fx), [(Busy, false)]);
}

#[test]
fn a_waiting_session_is_not_working() {
    let mut s = started_in(CaffeinateMode::Off, 2);
    read(&mut s, here(), now());
    let fx = hook(&mut s, 1, 1, turn_started(), now());
    assert_eq!(files(&fx), [(Busy, true)]);
    let kind = HookKind::NeedsPermission {
        tool: "Bash".into(),
    };
    let fx = hook(&mut s, 1, 2, kind, later(1_000));
    assert_eq!(files(&fx), [(Busy, false)]);

    let fx = hook(&mut s, 2, 1, turn_started(), later(2_000));
    assert_eq!(files(&fx), [(Busy, true)]);
    let kind = HookKind::NeedsAnswer {
        what: "Which?".into(),
    };
    let fx = hook(&mut s, 2, 2, kind, later(3_000));
    assert_eq!(files(&fx), [(Busy, false)]);
}

#[test]
fn the_idle_timer_turns_it_off() {
    let mut s = started_in(CaffeinateMode::Auto, 1);
    up(&mut s);
    read(&mut s, here(), now());

    let fx = hook(&mut s, 1, 1, turn_started(), now());
    assert_eq!(files(&fx), [(Busy, true), (On, true)]);
    assert_eq!(awake(&fx), [true]);
    assert!(shows(&toasts_at(&mut s, later(1_000)), TOAST_AUTO));

    let ended = HookKind::TurnEnded {
        last_message: "done".into(),
    };
    let fx = hook(&mut s, 1, 2, ended, later(2_000));
    assert_eq!(files(&fx), [(Busy, false)]);
    let due = UtcMs(later(2_000).wall.0 + 10 * 60_000);
    assert_eq!(idle_timer(&fx), [Some(due)]);
    assert!(awake(&fx).is_empty(), "still held: {fx:?}");

    // Early, it is armed again for the deadline that stands.
    let fx = handle_checked(&mut s, Input::Timer(TimerKey::Caffeinate), later(60_000));
    assert_eq!(idle_timer(&fx), [Some(due)]);
    assert!(files(&fx).is_empty());

    let fx = handle_checked(&mut s, Input::Timer(TimerKey::Caffeinate), at(due));
    assert_eq!(files(&fx), [(On, false), (Declined, false), (Asked, false)]);
    assert_eq!(awake(&fx), [false]);
    assert!(shows(
        &toasts_at(&mut s, at(UtcMs(due.0 + 1_000))),
        TOAST_OFF
    ));
}

/// A reload may have lost the idle timer: it is armed again.
#[test]
fn a_reload_arms_the_idle_timer_again() {
    let mut s = started_in(CaffeinateMode::Auto, 1);
    read(&mut s, here(), now());
    hook(&mut s, 1, 1, turn_started(), now());
    let ended = HookKind::TurnEnded {
        last_message: "done".into(),
    };
    hook(&mut s, 1, 2, ended, later(1_000));
    let due = UtcMs(later(1_000).wall.0 + 10 * 60_000);

    let reload = Input::Reload {
        snapshot: Box::new(snapshot(1)),
        refuse_writes: None,
    };
    let fx = handle_checked(&mut s, reload, later(2_000));
    assert!(idle_timer(&fx).contains(&Some(due)), "{fx:?}");
}
