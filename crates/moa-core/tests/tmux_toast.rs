//! Toasts: one centred line on tmux's message line of every user client, for what needs the
//! user and isn't in front of them, merged within a second. Every input through
//! `handle_checked`; the commands are checked as lines, never run.

mod common;

use std::time::Duration;

use common::central::{caps, first_turn, hear, moa, opened, started as acp_started};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use moa_core::central::wire::{AcpIn, Opened, PermKind, PermOption, StopReason, Update};
use moa_core::config::{BrainName, Config};
use moa_core::effect::{Down, Effect, Input, TimerKey, TmuxIn, TmuxToken, handle_checked};
use moa_core::hook::HookKind;
use moa_core::model::{
    Activity, AgentKind, Conversation, ConversationReason, DayPlan, Draft, Lifecycle, Location,
    PaneBinding, PlanLine, PlanStatus, Session, SessionId, Suggestion, SuggestionId,
    SuggestionStatus, TaskId,
};
use moa_core::op::{ConnId, Op, PlanLineSpec, ReqId};
use moa_core::panel::View;
use moa_core::state::{CallerInfo, Snapshot, State};
use moa_core::tmux::cmd::Cmd;
use moa_core::tmux::ids::{ClientName, Generation};
use moa_core::tmux::toast::{DAY_KEY, INBOX_KEY, toast_line, toast_line_with};
use moa_core::{Now, UtcMs};
use moa_testkit::brain::TypicalBrain;

fn ts(t: &str) -> UtcMs {
    UtcMs(t.parse::<Timestamp>().unwrap().as_millisecond())
}

fn at(wall: UtcMs) -> Now {
    Now::at(
        wall,
        Duration::from_secs(1),
        TimeZone::posix("UTC0").unwrap(),
    )
}

fn now() -> Now {
    at(ts("2026-11-15T14:05:30Z"))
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

/// Session `n`, titled `title`, idle, and its conversation.
fn session(n: u32, title: &str) -> (Session, Conversation) {
    let s = Session {
        id: sid(n),
        agent_kind: AgentKind::Claude,
        account: None,
        cwd: None,
        start_cwd: None,
        project_id: None,
        title: Some(title.into()),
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
    };
    let c = Conversation {
        agent_kind: AgentKind::Claude,
        conversation_id: conv(n),
        session_id: sid(n),
        store_dir: None,
        spike_account: None,
        reason: ConversationReason::Start,
        first_seen_at: UtcMs(1),
        last_seen_at: UtcMs(1),
        transcript_path: None,
        transcript_present: None,
        transcript_checked_at: None,
    };
    (s, c)
}

/// Session `n` is bound to `pane` on the server the link connects to.
fn binding(n: u32, pane: &str) -> PaneBinding {
    PaneBinding {
        session_id: sid(n),
        server_pid: 10,
        server_start: 1000,
        socket: "sock".into(),
        pane_id: pane.into(),
        pane_pid: 99,
        bound_at: UtcMs(1),
        tracked: true,
    }
}

/// The sessions titled `titles` (session 1 first), each bound to its pane `%<n+1>`.
fn snapshot(titles: &[&str]) -> Snapshot {
    let mut snap = Snapshot::default();
    for (i, title) in titles.iter().enumerate() {
        let n = i as u32 + 1;
        let (s, c) = session(n, title);
        snap.sessions.push(s);
        snap.conversations.push(c);
        snap.pane_bindings.push(binding(n, &format!("%{}", n + 1)));
    }
    snap
}

fn started_with(snap: Snapshot, config: Config) -> State {
    let mut s = State::new(BrainName::default_brain(), config);
    handle_checked(&mut s, Input::Startup(Box::new(snap)), now());
    s
}

fn started(titles: &[&str]) -> State {
    started_with(snapshot(titles), Config::default())
}

fn feed_at(s: &mut State, t: TmuxIn, at: Now) -> Vec<Effect> {
    handle_checked(s, Input::Tmux(t), at)
}

fn connect(s: &mut State) -> Vec<Effect> {
    feed_at(
        s,
        TmuxIn::Connected {
            conn: 1,
            generation: Generation {
                pid: 10,
                start: 1000,
            },
            version: "3.5a".into(),
            ctl: ClientName("client-9".into()),
            socket: "moa".into(),
        },
        now(),
    )
}

fn lines(l: &[&str]) -> Result<Vec<String>, String> {
    Ok(l.iter().map(|s| s.to_string()).collect())
}

fn lists(panes: &[&str], clients: &[&str]) -> TmuxIn {
    TmuxIn::Replies {
        conn: 1,
        token: TmuxToken::Refresh,
        results: vec![
            lines(&["S $0 moa", "S $1 _moa"]),
            lines(panes),
            lines(clients),
            Ok(Vec::new()),
        ],
    }
}

/// A user's terminal, 120 columns wide, and moa's own control client.
const USER: &[&str] = &["C 0 120 $0 /dev/ttys001", "C 1 80 $0 client-9"];
const CONTROL_ONLY: &[&str] = &["C 1 80 $0 client-9"];

/// Window `@1` is the current one, with pane `%1`; the bound panes `%2` to `%4` are each in
/// a window of their own, which nobody looks at.
const AWAY: &[&str] = &[
    "P %1 @1 $0 1 1 0 0 ",
    "P %2 @2 $0 1 0 0 0 ",
    "P %3 @3 $0 1 0 0 0 ",
    "P %4 @4 $0 1 0 0 0 ",
];

/// As [`AWAY`], with `@2` the current window: session 1's pane is on screen.
const AT_TWO: &[&str] = &[
    "P %1 @1 $0 1 0 0 0 ",
    "P %2 @2 $0 1 1 0 0 ",
    "P %3 @3 $0 1 0 0 0 ",
    "P %4 @4 $0 1 0 0 0 ",
];

fn up_at(s: &mut State, panes: &[&str], clients: &[&str], at: Now) -> Vec<Effect> {
    connect(s);
    feed_at(s, lists(panes, clients), at)
}

/// Every command of the untokened `Tmux` effects, as lines.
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

/// The toasts `fx` shows: its `display-message` lines.
fn toasts(fx: &[Effect]) -> Vec<String> {
    written(fx)
        .into_iter()
        .filter(|l| l.starts_with("display-message"))
        .collect()
}

fn timers(fx: &[Effect]) -> Vec<(TimerKey, UtcMs)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::SetTimer { key, at } => Some((*key, *at)),
            _ => None,
        })
        .collect()
}

fn toast_timers(fx: &[Effect]) -> Vec<UtcMs> {
    timers(fx)
        .into_iter()
        .filter(|(k, _)| *k == TimerKey::Toast)
        .map(|(_, at)| at)
        .collect()
}

/// The toast's timer fires at `now`.
fn fire(s: &mut State, now: Now) -> Vec<Effect> {
    handle_checked(s, Input::Timer(TimerKey::Toast), now)
}

/// Session `n` asks for a permission at `now`: it turns `NeedsYou`.
fn needs_you(s: &mut State, n: u32, now: Now) -> Vec<Effect> {
    let kind = HookKind::NeedsPermission {
        tool: "Bash".into(),
    };
    let envelope = common::envelope(&sid(n).to_string(), &conv(n), now.wall, n, kind);
    handle_checked(
        s,
        Input::Hook {
            reply: None,
            envelope,
        },
        now,
    )
}

/// The toast line for `headline` on `/dev/ttys001`, 120 columns wide, for 10 seconds.
fn shown(headline: &str) -> String {
    format!(
        "display-message -c /dev/ttys001 -d 10000 '{}'",
        toast_line(headline, 120)
    )
}

#[test]
fn the_toast_line_is_the_users_demo() {
    assert_eq!(
        toast_line("Kite is waiting on you", 120),
        "#[align=centre]#[fg=#ebcb8b,bold]⚠ moa#[nobold,fg=#eceff4] · Kite is waiting on you · \
         #[fg=#88c0d0]Ctrl-a i"
    );
}

#[test]
fn a_session_that_needs_you_out_of_sight_toasts() {
    let mut s = started(&["Kite"]);
    up_at(&mut s, AWAY, USER, now());
    let fx = needs_you(&mut s, 1, now());
    assert!(toasts(&fx).is_empty(), "merged for a second first: {fx:?}");
    assert_eq!(toast_timers(&fx), [later(1_000).wall]);

    let fx = fire(&mut s, later(1_000));
    assert_eq!(toasts(&fx), [shown("Kite is waiting on you")]);
    let cmds: Vec<&Cmd> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Tmux { cmds, .. } => Some(cmds),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(cmds.iter().all(|c| c.check().is_ok()), "{cmds:?}");

    // Shown once: the timer firing again finds nothing.
    let fx = fire(&mut s, later(2_000));
    assert!(toasts(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_question_says_it_asks() {
    let mut s = started(&["Kite"]);
    up_at(&mut s, AWAY, USER, now());
    let kind = HookKind::NeedsAnswer {
        what: "Which one?".into(),
    };
    let envelope = common::envelope(&sid(1).to_string(), &conv(1), now().wall, 1, kind);
    handle_checked(
        &mut s,
        Input::Hook {
            reply: None,
            envelope,
        },
        now(),
    );
    let fx = fire(&mut s, later(1_000));
    assert_eq!(toasts(&fx), [shown("Kite asks you something")]);
}

#[test]
fn a_session_on_screen_doesnt_toast() {
    let mut s = started(&["Kite"]);
    up_at(&mut s, AT_TWO, USER, now());
    let fx = needs_you(&mut s, 1, now());
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    let fx = fire(&mut s, later(1_000));
    assert!(toasts(&fx).is_empty(), "{fx:?}");
}

/// Review Focus 1: a burst in one second is one toast per user client.
#[test]
fn a_burst_merges_into_one_toast() {
    let mut s = started(&["Kite", "Lantern", "Moss"]);
    let clients = [
        "C 0 120 $0 /dev/ttys001",
        "C 0 90 $0 /dev/ttys002",
        "C 1 80 $0 client-9",
    ];
    up_at(&mut s, AWAY, &clients, now());
    let a = needs_you(&mut s, 1, now());
    let b = needs_you(&mut s, 2, later(300));
    let c = needs_you(&mut s, 3, later(600));
    assert_eq!(toast_timers(&a), [later(1_000).wall]);
    assert!(toast_timers(&b).is_empty(), "armed once: {b:?}");
    assert!(toast_timers(&c).is_empty(), "armed once: {c:?}");
    assert!(toasts(&[a, b, c].concat()).is_empty());

    let fx = fire(&mut s, later(1_000));
    assert_eq!(
        toasts(&fx),
        [
            format!(
                "display-message -c /dev/ttys001 -d 10000 '{}'",
                toast_line("3 things need you", 120)
            ),
            format!(
                "display-message -c /dev/ttys002 -d 10000 '{}'",
                toast_line("3 things need you", 90)
            ),
        ]
    );
}

fn card(id: i64, text: &str) -> Suggestion {
    Suggestion {
        id: SuggestionId(id),
        text: text.into(),
        status: SuggestionStatus::Open,
        actions: vec![],
        actions_raw: None,
        actions_invalid: None,
        result: None,
        created_at: UtcMs(1),
        resolved_at: None,
        task_id: None,
        choices: vec![],
        chosen: None,
    }
}

fn suggest(s: &mut State, conn: u64, text: &str) -> Vec<Effect> {
    op_on(
        s,
        conn,
        Op::Suggest {
            text: text.into(),
            actions: vec![],
            task: None,
            choices: vec![],
        },
    )
}

fn op_on(s: &mut State, conn: u64, op: Op) -> Vec<Effect> {
    handle_checked(
        s,
        Input::Client {
            conn: ConnId(conn),
            req: ReqId(1),
            caller: CallerInfo::default(),
            op,
        },
        now(),
    )
}

/// Connection `conn` says it is a console panel in `pane`; a popup when `once`.
fn console_on(s: &mut State, conn: u64, pane: Option<&str>, once: bool) -> Vec<Effect> {
    let op = Op::UiPanel {
        pane: pane.map(Into::into),
        view: Some(View::Console),
        placed: false,
        once,
    };
    op_on(s, conn, op)
}

#[test]
fn a_new_card_toasts_its_first_line() {
    let mut s = started(&[]);
    up_at(&mut s, AWAY, USER, now());
    let fx = suggest(&mut s, 1, "Ship v2 today?\nThe tests are green.");
    assert_eq!(toast_timers(&fx), [later(1_000).wall]);
    let fx = fire(&mut s, later(1_000));
    assert_eq!(toasts(&fx), [shown("Ship v2 today?")]);
}

#[test]
fn a_card_with_no_words_still_toasts_something() {
    let mut s = started(&[]);
    up_at(&mut s, AWAY, USER, now());
    suggest(&mut s, 1, "  \n ");
    let fx = fire(&mut s, later(1_000));
    assert_eq!(toasts(&fx), [shown("moa has a question for you")]);
}

#[test]
fn a_new_card_doesnt_toast_with_a_console_on_screen() {
    let mut s = started(&[]);
    up_at(&mut s, AWAY, USER, now());
    // The cockpit's console, on the window the user looks at.
    console_on(&mut s, 2, Some("%1"), false);
    let fx = suggest(&mut s, 1, "Ship v2 today?");
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fire(&mut s, later(1_000))).is_empty());

    // A popup is on screen too.
    let mut s = started(&[]);
    up_at(&mut s, AWAY, USER, now());
    console_on(&mut s, 2, None, true);
    let fx = suggest(&mut s, 1, "Ship v2 today?");
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
}

/// The typical brain's moa with a user attached, nobody looking at a console.
fn moa_attached(b: &TypicalBrain) -> State {
    let mut st = moa(b);
    common::link_up(b, &mut st);
    common::feed(b, &mut st, lists(AWAY, USER));
    st
}

fn b_later(b: &TypicalBrain, ms: i64) -> Now {
    let n = b.now();
    Now::at(UtcMs(n.wall.0 + ms), Duration::ZERO, n.tz.clone())
}

#[test]
fn a_permission_wait_toasts() {
    let b = TypicalBrain::new();
    let mut st = moa_attached(&b);
    first_turn(&mut st, &b.now(), "th-1", false);
    let ask = AcpIn::Permission {
        generation: st.central().generation,
        req: 3,
        thread: "th-1".into(),
        title: "Run git push".into(),
        options: vec![PermOption {
            id: "no".into(),
            kind: PermKind::RejectOnce,
            name: "No".into(),
        }],
    };
    let fx = hear(&b, &mut st, ask);
    assert_eq!(toast_timers(&fx), [b_later(&b, 1_000).wall]);
    let fx = handle_checked(&mut st, Input::Timer(TimerKey::Toast), b_later(&b, 1_000));
    assert_eq!(toasts(&fx), [shown("moa needs your answer")]);
}

/// moa's permission wait with a console on screen shows there, not as a toast.
#[test]
fn a_permission_wait_with_a_console_on_screen_doesnt_toast() {
    let b = TypicalBrain::new();
    let mut st = moa_attached(&b);
    common::send_on(
        &b,
        &mut st,
        2,
        1,
        Op::UiPanel {
            pane: None,
            view: Some(View::Console),
            placed: false,
            once: true,
        },
    );
    first_turn(&mut st, &b.now(), "th-1", false);
    let ask = AcpIn::Permission {
        generation: st.central().generation,
        req: 3,
        thread: "th-1".into(),
        title: "Run git push".into(),
        options: vec![PermOption {
            id: "no".into(),
            kind: PermKind::RejectOnce,
            name: "No".into(),
        }],
    };
    let fx = hear(&b, &mut st, ask);
    assert!(!st.central().asking.is_empty());
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    let fx = handle_checked(&mut st, Input::Timer(TimerKey::Toast), b_later(&b, 1_000));
    assert!(toasts(&fx).is_empty(), "{fx:?}");
}

/// Review Focus 3: the popup closes before moa answers, and the reply still toasts.
#[test]
fn a_reply_to_the_popup_toasts_after_it_closed() {
    let b = TypicalBrain::new();
    let mut st = moa_attached(&b);
    common::send_on(
        &b,
        &mut st,
        2,
        1,
        Op::UiPanel {
            pane: None,
            view: Some(View::Console),
            placed: false,
            once: true,
        },
    );
    let generation = st.central().generation + 1;
    common::send_on(
        &b,
        &mut st,
        2,
        2,
        Op::ConsolePrompt {
            text: "how's Kite?".into(),
            wait: false,
        },
    );
    hear(&b, &mut st, acp_started(generation, caps(true, true, true)));
    hear(&b, &mut st, opened(generation, "th-1", Opened::New));
    assert!(st.central().turn.as_ref().is_some_and(|t| t.from_popup));

    // The popup closes: Esc, then the user moves on.
    handle_checked(&mut st, Input::ClientGone(ConnId(2)), b.now());
    hear(
        &b,
        &mut st,
        AcpIn::Update {
            generation,
            thread: "th-1".into(),
            update: Update::Message {
                id: Some("m-1".into()),
                text: "Fine.\nMore".into(),
            },
        },
    );
    let prompt = st.central().turn.as_ref().unwrap().prompt;
    let fx = hear(
        &b,
        &mut st,
        AcpIn::TurnEnded {
            generation,
            prompt,
            result: Ok(StopReason::EndTurn),
        },
    );
    assert_eq!(toast_timers(&fx), [b_later(&b, 1_000).wall]);
    let fx = handle_checked(&mut st, Input::Timer(TimerKey::Toast), b_later(&b, 1_000));
    assert_eq!(toasts(&fx), [shown("moa answered: Fine.")]);
}

/// A reply to the cockpit's console, not the popup, is only unread.
#[test]
fn a_reply_to_the_console_doesnt_toast() {
    let b = TypicalBrain::new();
    let mut st = moa_attached(&b);
    first_turn(&mut st, &b.now(), "th-1", false);
    assert!(!st.central().turn.as_ref().unwrap().from_popup);
    let generation = st.central().generation;
    hear(
        &b,
        &mut st,
        AcpIn::Update {
            generation,
            thread: "th-1".into(),
            update: Update::Message {
                id: Some("m-1".into()),
                text: "Fine.".into(),
            },
        },
    );
    let fx = common::central::end_turn(&mut st, b.now().wall.0);
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
}

/// Review Focus 2: with no user attached nothing is shown, and nothing waits for the next
/// attach.
#[test]
fn no_clients_no_toast_and_nothing_piles_up() {
    let mut s = started(&["Kite", "Lantern"]);
    up_at(&mut s, AWAY, CONTROL_ONLY, now());
    let fx = needs_you(&mut s, 1, now());
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fx).is_empty());
    assert!(toasts(&fire(&mut s, later(1_000))).is_empty());

    // The user attaches: nothing old shows.
    let fx = feed_at(&mut s, lists(AWAY, USER), later(2_000));
    assert!(toasts(&fx).is_empty(), "{fx:?}");
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fire(&mut s, later(3_000))).is_empty());

    // A toast pending when the user detaches is dropped, and its timer cancelled.
    let fx = needs_you(&mut s, 2, later(4_000));
    assert_eq!(toast_timers(&fx), [later(5_000).wall]);
    let fx = feed_at(&mut s, lists(AWAY, CONTROL_ONLY), later(4_500));
    assert!(fx.contains(&Effect::CancelTimer(TimerKey::Toast)), "{fx:?}");
    feed_at(&mut s, lists(AWAY, USER), later(4_800));
    assert!(toasts(&fire(&mut s, later(5_000))).is_empty());
}

#[test]
fn toast_seconds_0_turns_toasts_off() {
    let mut config = Config::default();
    config.ui.toast_ms = 0;
    let mut s = started_with(snapshot(&["Kite"]), config);
    up_at(&mut s, AWAY, USER, now());
    let fx = needs_you(&mut s, 1, now());
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fire(&mut s, later(1_000))).is_empty());
}

/// A huge `toast_seconds` stays a number tmux takes.
#[test]
fn a_huge_toast_time_is_capped() {
    let mut config = Config::default();
    config.ui.toast_ms = i64::MAX;
    let mut s = started_with(snapshot(&["Kite"]), config);
    up_at(&mut s, AWAY, USER, now());
    needs_you(&mut s, 1, now());
    let fx = fire(&mut s, later(1_000));
    assert_eq!(
        toasts(&fx),
        [format!(
            "display-message -c /dev/ttys001 -d {} '{}'",
            u32::MAX,
            toast_line("Kite is waiting on you", 120)
        )]
    );
}

/// Review Focus 4: a headline shows literally, never expanded as a tmux format.
#[test]
fn a_headline_is_escaped_and_cut() {
    let line = toast_line("#1 fix {x}", 80);
    assert!(line.contains(" · ##1 fix {x} · "), "{line}");
    // strftime runs over the message first: a `%` is doubled too.
    assert!(toast_line("100% done", 80).contains(" · 100%% done · "));

    let long = "a".repeat(300);
    let line = toast_line(&long, 80);
    let shown = "⚠ moa ·  · Ctrl-a i".chars().count();
    let head = format!("{}…", "a".repeat(80 - shown - 1));
    assert!(line.contains(&format!(" · {head} · ")), "{line}");
    let visible = line
        .replace("#[align=centre]", "")
        .replace("#[fg=#ebcb8b,bold]", "")
        .replace("#[nobold,fg=#eceff4]", "")
        .replace("#[fg=#88c0d0]", "");
    assert_eq!(visible.chars().count(), 80, "{visible}");
    // A wide character takes two columns: the cut counts columns, not characters.
    let wide = "漢".repeat(300);
    let line = toast_line(&wide, 80);
    let head = format!("{}…", "漢".repeat((80 - shown - 1) / 2));
    assert!(line.contains(&format!(" · {head} · ")), "{line}");

    // A title with tmux's format characters, end to end: shown as typed.
    let mut s = started(&["#1 fix {x} 'now'"]);
    up_at(&mut s, AWAY, USER, now());
    needs_you(&mut s, 1, now());
    let fx = fire(&mut s, later(1_000));
    assert_eq!(
        toasts(&fx),
        [
            "display-message -c /dev/ttys001 -d 10000 '#[align=centre]#[fg=#ebcb8b,bold]⚠ moa\
             #[nobold,fg=#eceff4] · ##1 fix {x} '\\''now'\\'' is waiting on you · \
             #[fg=#88c0d0]Ctrl-a i'"
        ]
    );
}

/// A start with open cards toasts none of them, and a reload toasts nothing again.
#[test]
fn a_start_toasts_nothing_old() {
    let mut snap = snapshot(&["Kite", "Lantern"]);
    snap.suggestions = vec![card(1, "Ship v2?"), card(2, "Archive Moss?")];
    snap.next_ids.suggestion = 3;
    let mut s = started_with(snap.clone(), Config::default());
    let fx = up_at(&mut s, AWAY, USER, now());
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fire(&mut s, later(1_000))).is_empty());

    // An event, toasted; then a reload: the events kept and the cards loaded again toast
    // nothing more.
    needs_you(&mut s, 1, later(2_000));
    assert_eq!(
        toasts(&fire(&mut s, later(3_000))),
        [shown("Kite is waiting on you")]
    );
    let fx = handle_checked(
        &mut s,
        Input::Reload {
            snapshot: Box::new(snap),
            refuse_writes: None,
        },
        later(4_000),
    );
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fire(&mut s, later(5_000))).is_empty());

    // A new event after the reload still toasts.
    let fx = needs_you(&mut s, 2, later(6_000));
    assert_eq!(toast_timers(&fx), [later(7_000).wall]);
    assert_eq!(
        toasts(&fire(&mut s, later(7_000))),
        [shown("Lantern is waiting on you")]
    );
}

/// tmux restarts (the link drops, connects again, lists): nothing old toasts, and a toast
/// pending when it dropped is gone.
#[test]
fn a_tmux_restart_toasts_nothing_old() {
    let mut snap = snapshot(&["Kite", "Lantern"]);
    snap.suggestions = vec![card(1, "Ship v2?")];
    snap.next_ids.suggestion = 2;
    let mut s = started_with(snap, Config::default());
    up_at(&mut s, AWAY, USER, now());
    needs_you(&mut s, 1, now());
    assert_eq!(
        toasts(&fire(&mut s, later(1_000))),
        [shown("Kite is waiting on you")]
    );
    let fx = needs_you(&mut s, 2, later(2_000));
    assert_eq!(toast_timers(&fx), [later(3_000).wall]);

    let fx = feed_at(&mut s, TmuxIn::Down(Down::NoServer), later(2_500));
    assert!(fx.contains(&Effect::CancelTimer(TimerKey::Toast)), "{fx:?}");
    let fx = [
        connect(&mut s),
        feed_at(&mut s, lists(AWAY, USER), later(2_800)),
    ]
    .concat();
    assert!(toasts(&fx).is_empty(), "{fx:?}");
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fire(&mut s, later(3_000))).is_empty());
}

/// A user client whose width tmux printed oddly is still attached: its toast is cut to
/// tmux's default 80 columns.
#[test]
fn a_client_with_a_bad_width_still_gets_its_toast() {
    let mut s = started(&["Kite"]);
    up_at(&mut s, AWAY, &["C 0 wide $0 /dev/ttys001"], now());
    needs_you(&mut s, 1, now());
    let fx = fire(&mut s, later(1_000));
    assert_eq!(
        toasts(&fx),
        [format!(
            "display-message -c /dev/ttys001 -d 10000 '{}'",
            toast_line("Kite is waiting on you", 80)
        )]
    );
}

// ---------- the day's plan ----------

/// A user attached to the typical brain's moa with `plans` saved and the day opened.
fn day_world(plans: Vec<DayPlan>) -> (TypicalBrain, State) {
    let b = TypicalBrain::new();
    let mut snap = b.snapshot();
    snap.tasks = common::world::five_due(b.now().local_day);
    snap.day_plans = plans;
    let mut st = common::central::moa_from(&b, "acct-a", snap);
    common::link_up(&b, &mut st);
    common::feed(&b, &mut st, lists(AWAY, USER));
    (b, st)
}

/// `op` from moa's agent, `ms` after the brain's now.
fn from_moa(b: &TypicalBrain, st: &mut State, ms: i64, op: Op) -> Vec<Effect> {
    let input = Input::Client {
        conn: ConnId(1),
        req: ReqId(ms as u64),
        caller: CallerInfo {
            moa_session: Some("moa".into()),
            ..CallerInfo::default()
        },
        op,
    };
    handle_checked(st, input, b_later(b, ms))
}

/// moa drafts a plan of task 1, `ms` after the brain's now.
fn draft_at(b: &TypicalBrain, st: &mut State, ms: i64) -> Vec<Effect> {
    let op = Op::PlanDraft {
        lines: vec![PlanLineSpec {
            task: 1,
            reason: "due".into(),
        }],
        spares: vec![],
        offer: None,
    };
    from_moa(b, st, ms, op)
}

/// The toast fires `ms` after the brain's now.
fn fire_at(b: &TypicalBrain, st: &mut State, ms: i64) -> Vec<Effect> {
    handle_checked(st, Input::Timer(TimerKey::Toast), b_later(b, ms))
}

fn day_shown(headline: &str, key: &str) -> String {
    format!(
        "display-message -c /dev/ttys001 -d 10000 '{}'",
        toast_line_with(headline, key, 120)
    )
}

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

#[test]
fn a_ready_draft_toasts_once_naming_the_day_key() {
    let (b, mut st) = day_world(vec![]);
    let fx = draft_at(&b, &mut st, 1_000);
    assert_eq!(toast_timers(&fx), [b_later(&b, 2_000).wall]);
    let fx = fire_at(&b, &mut st, 2_000);
    assert_eq!(toasts(&fx), [day_shown("moa drafted your day", DAY_KEY)]);
    assert!(day_shown("moa drafted your day", DAY_KEY).contains("Ctrl-a y"));

    // A second draft that day doesn't toast.
    let fx = draft_at(&b, &mut st, 10_000);
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fire_at(&b, &mut st, 11_000)).is_empty());

    // The next day's does.
    let fx = draft_at(&b, &mut st, DAY_MS + 1_000);
    assert_eq!(toast_timers(&fx), [b_later(&b, DAY_MS + 2_000).wall]);
    let fx = fire_at(&b, &mut st, DAY_MS + 2_000);
    assert_eq!(toasts(&fx), [day_shown("moa drafted your day", DAY_KEY)]);
}

#[test]
fn a_draft_ready_at_the_start_doesnt_toast() {
    let today = TypicalBrain::new().now().local_day;
    let ready = DayPlan {
        day: today,
        status: PlanStatus::Draft,
        draft: Some(Draft {
            lines: vec![PlanLine {
                task: TaskId(1),
                reason: "due".into(),
            }],
            spares: vec![],
            offer: None,
            at: UtcMs(5),
        }),
        accepted: None,
        created_at: UtcMs(1),
        updated_at: UtcMs(2),
    };
    let (b, mut st) = day_world(vec![ready]);
    assert!(toasts(&fire_at(&b, &mut st, 1_000)).is_empty());
    // The same day's later draft doesn't toast either: the day was told at the start.
    let fx = draft_at(&b, &mut st, 2_000);
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_day_toast_merged_with_another_names_the_inbox() {
    let (b, mut st) = day_world(vec![]);
    draft_at(&b, &mut st, 1_000);
    let card = Op::Suggest {
        text: "Ship v2 today?".into(),
        actions: vec![],
        task: None,
        choices: vec![],
    };
    from_moa(&b, &mut st, 1_300, card);
    let fx = fire_at(&b, &mut st, 2_000);
    assert_eq!(toasts(&fx), [day_shown("2 things need you", INBOX_KEY)]);
    assert!(day_shown("2 things need you", INBOX_KEY).contains("Ctrl-a i"));
}

/// The tmux lists `t` arrive `ms` after the brain's now.
fn lists_at(b: &TypicalBrain, st: &mut State, ms: i64, t: TmuxIn) -> Vec<Effect> {
    handle_checked(st, Input::Tmux(t), b_later(b, ms))
}

#[test]
fn a_draft_ready_with_nobody_attached_toasts_when_someone_attaches() {
    let (b, mut st) = day_world(vec![]);
    // The user's terminal goes away: only moa's own control client is left.
    lists_at(&b, &mut st, 500, lists(AWAY, CONTROL_ONLY));
    let fx = draft_at(&b, &mut st, 1_000);
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fire_at(&b, &mut st, 2_000)).is_empty());

    // Someone attaches: the draft is told now, once.
    let fx = lists_at(&b, &mut st, 3_000, lists(AWAY, USER));
    assert_eq!(toast_timers(&fx), [b_later(&b, 4_000).wall]);
    let fx = fire_at(&b, &mut st, 4_000);
    assert_eq!(toasts(&fx), [day_shown("moa drafted your day", DAY_KEY)]);
    assert!(toasts(&fire_at(&b, &mut st, 5_000)).is_empty());
    let fx = lists_at(&b, &mut st, 6_000, lists(AWAY, USER));
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");

    // Still once a day: another draft the same day doesn't toast again.
    let fx = draft_at(&b, &mut st, 10_000);
    assert!(toast_timers(&fx).is_empty(), "{fx:?}");
    assert!(toasts(&fire_at(&b, &mut st, 11_000)).is_empty());
}
