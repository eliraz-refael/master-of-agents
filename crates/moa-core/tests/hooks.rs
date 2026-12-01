//! Hook events in the core: what each kind does to a session, in what order, and what is
//! written down. Every input goes through `handle_checked`.

use std::time::Duration;

use jiff::civil::date;
use jiff::tz::TimeZone;
use moa_core::change::Change;
use moa_core::config::{BrainName, Config};
use moa_core::effect::{
    Effect, Input, LogLevel, Publish, RefuseWrites, TimerKey, TmuxIn, TmuxToken, handle_checked,
    reply_of,
};
use moa_core::hook::{HookEnvelope, HookKind, StartSource};
use moa_core::live::{DisplayState, cut_middle, display_state};
use moa_core::model::{
    Activity, ActivityWho, AgentKind, Conversation, ConversationReason, FeedEntry, Lifecycle,
    Location, PaneBinding, Project, ProjectId, ProjectStatus, Session, SessionId, SpikePane,
};
use moa_core::op::{ConnId, ReqId};
use moa_core::publish::{EventRow, Topic};
use moa_core::state::{Deps, EVENTS_KEPT, EventWhat, Snapshot, State};
use moa_core::tmux::ids::{ClientName, Generation};
use moa_core::tmux::notify::Notification;
use moa_core::tmux::status::counts_text;
use moa_core::{Now, UtcMs};
use proptest::prelude::*;
use serde_json::json;

mod common;

const S: &str = "0195f3a2-1111-7000-8000-000000000001";
const C: &str = "a1b2c3d4-0000-4000-8000-000000000001";
const T0: i64 = 1_800_000_000_000;

fn now() -> Now {
    Now::at(
        UtcMs(T0 + 60_000),
        Duration::from_secs(1),
        TimeZone::posix("UTC0").unwrap(),
    )
}

fn sid() -> SessionId {
    S.parse().unwrap()
}

fn seeded() -> State {
    seeded_with(Vec::new())
}

fn seeded_with(pane_bindings: Vec<PaneBinding>) -> State {
    seeded_from(Deps::default(), pane_bindings)
}

fn seeded_from(deps: Deps, pane_bindings: Vec<PaneBinding>) -> State {
    seeded_full(deps, pane_bindings, Vec::new())
}

/// The seeded session, with `spike_panes` rows as an import leaves them.
fn seeded_full(deps: Deps, pane_bindings: Vec<PaneBinding>, spike_panes: Vec<SpikePane>) -> State {
    let session = Session {
        id: sid(),
        agent_kind: AgentKind::Claude,
        account: Some("acct-a".into()),
        cwd: Some("/work/Lantern".into()),
        start_cwd: Some("/work/Lantern".into()),
        project_id: Some(ProjectId(1)),
        title: None,
        title_locked: false,
        group_path: None,
        lifecycle: Lifecycle::Live,
        activity: Activity::Idle,
        activity_at: Some(UtcMs(T0)),
        activity_why: None,
        last_prompt: Some("earlier".into()),
        last_turn_end_at: None,
        seen_at: Some(UtcMs(T0)),
        asleep_at: None,
        archived_at: None,
        location: Location::Here,
        resume_failed: false,
        created_at: UtcMs(1),
        last_seen_at: Some(UtcMs(T0)),
    };
    let conversation = Conversation {
        agent_kind: AgentKind::Claude,
        conversation_id: C.into(),
        session_id: sid(),
        store_dir: None,
        spike_account: None,
        reason: ConversationReason::Start,
        first_seen_at: UtcMs(1),
        last_seen_at: UtcMs(1),
        transcript_path: None,
        transcript_present: None,
        transcript_checked_at: None,
    };
    let project = Project {
        id: ProjectId(1),
        name: "Lantern".into(),
        path: None,
        status: ProjectStatus::Active,
        summary: None,
        last_activity_on: Some(date(2000, 1, 1)),
        created_at: UtcMs(1),
        updated_at: UtcMs(1),
        look_at: None,
        hint: None,
    };
    let mut st = State::new(BrainName::default_brain(), Config::default()).with_deps(deps);
    handle_checked(
        &mut st,
        Input::Startup(Box::new(Snapshot {
            sessions: vec![session],
            conversations: vec![conversation],
            projects: vec![project],
            pane_bindings,
            spike_panes,
            ..Snapshot::default()
        })),
        now(),
    );
    st
}

fn envelope(seq: u32, plus_ms: i64, kind: HookKind) -> HookEnvelope {
    common::envelope(S, C, UtcMs(T0 + plus_ms), seq, kind)
}

fn feed(st: &mut State, env: HookEnvelope) -> Vec<Effect> {
    feed_replying(st, env, None)
}

fn feed_replying(
    st: &mut State,
    envelope: HookEnvelope,
    reply: Option<(ConnId, ReqId)>,
) -> Vec<Effect> {
    handle_checked(st, Input::Hook { reply, envelope }, now())
}

fn session(st: &State) -> Session {
    st.session(sid()).unwrap().clone()
}

fn shown(st: &State) -> (DisplayState, String) {
    display_state(&session(st), now().wall)
}

fn changes(fx: &[Effect]) -> Vec<&Change> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(c) => Some(c),
            _ => None,
        })
        .flatten()
        .collect()
}

fn persists(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Persist(_)))
        .count()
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

fn logs(fx: &[Effect]) -> usize {
    fx.iter().filter(|e| matches!(e, Effect::Log(_))).count()
}

fn prompt(text: &str) -> HookKind {
    HookKind::TurnStarted {
        prompt: text.into(),
    }
}

fn ended(text: &str) -> HookKind {
    HookKind::TurnEnded {
        last_message: text.into(),
    }
}

#[test]
fn a_prompt_makes_it_working() {
    let mut st = seeded();
    let fx = feed(&mut st, envelope(1, 1000, prompt("Fix the lamp")));
    assert_eq!(shown(&st), (DisplayState::Working, "Fix the lamp".into()));
    assert_eq!(session(&st).last_prompt.as_deref(), Some("Fix the lamp"));
    assert_eq!(persists(&fx), 1);
    let cs = changes(&fx);
    assert!(matches!(cs[0], Change::Session(_)));
    assert_eq!(event_kinds(&fx), ["turn.started"]);
    assert_eq!(activity_texts(&fx), ["Lantern › Fix the lamp"]);
    let Some(Change::Activity(a)) = cs.iter().find(|c| matches!(c, Change::Activity(_))) else {
        panic!("no activity row");
    };
    assert_eq!(a.who, ActivityWho::Session);
    assert_eq!(a.ref_kind.as_deref(), Some("session"));
    assert_eq!(a.ref_id.as_deref(), Some(S));
}

#[test]
fn a_long_prompt_is_one_line_of_ninety_characters_in_the_feed() {
    let mut st = seeded();
    let long = format!("first\nsecond {}", "é".repeat(200));
    let fx = feed(&mut st, envelope(1, 1000, prompt(&long)));
    let text = &activity_texts(&fx)[0];
    let want: String = long.replace('\n', " ").chars().take(90).collect();
    assert_eq!(text, &format!("Lantern › {want}"));
}

/// The Claude normalizer hands the core whole texts (an ask's answer is the full message).
/// Everything the core keeps of them is cut as it was when they came cut: the history row,
/// the last prompt, the line beside the state, the feed and the report.
#[test]
fn whole_texts_are_cut_where_they_are_kept() {
    let mut st = seeded();
    let long = format!("start {}\nthe end", "é".repeat(10_000));
    let cut = cut_middle(&long);
    assert!(cut.chars().count() < 2_500);
    let event_texts = |fx: &[Effect]| -> Vec<String> {
        changes(fx)
            .into_iter()
            .filter_map(|c| match c {
                Change::Event(e) => e.text.clone(),
                _ => None,
            })
            .collect()
    };
    let fx = feed(&mut st, envelope(1, 1000, prompt(&long)));
    assert_eq!(event_texts(&fx), std::slice::from_ref(&cut));
    assert_eq!(session(&st).last_prompt.as_deref(), Some(cut.as_str()));
    assert_eq!(session(&st).activity_why.as_deref(), Some(cut.as_str()));
    let line: String = long.chars().take(90).collect();
    assert_eq!(activity_texts(&fx), [format!("Lantern › {line}")]);

    let fx = feed(&mut st, envelope(2, 2000, ended(&long)));
    assert_eq!(event_texts(&fx), std::slice::from_ref(&cut));
    assert_eq!(session(&st).activity_why.as_deref(), Some(cut.as_str()));
    let turns: Vec<Vec<String>> = changes(&fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::Report(r) => Some(r.turns.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(turns, [vec![cut]]);
}

#[test]
fn stop_makes_it_done_until_seen() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, ended("All done.")));
    assert_eq!(shown(&st).0, DisplayState::Done);
    assert_eq!(session(&st).last_turn_end_at, Some(UtcMs(T0 + 1000)));
    let mut s = session(&st);
    s.seen_at = Some(UtcMs(T0 + 2000));
    assert_eq!(display_state(&s, now().wall).0, DisplayState::Idle);
}

#[test]
fn a_reply_ending_in_a_question_asks_you() {
    let mut st = seeded();
    let fx = feed(&mut st, envelope(1, 1000, ended("Looks fine, ship it?")));
    assert_eq!(shown(&st).0, DisplayState::Question);
    assert_eq!(activity_texts(&fx), ["Lantern ✓ turn done"]);
}

#[test]
fn permission_waits_and_post_tool_clears_it() {
    let mut st = seeded();
    let fx = feed(
        &mut st,
        envelope(
            1,
            1000,
            HookKind::NeedsPermission {
                tool: "Bash".into(),
            },
        ),
    );
    assert_eq!(
        shown(&st),
        (DisplayState::Waiting, "permission: Bash".into())
    );
    assert_eq!(activity_texts(&fx), ["Lantern ⚠ needs you"]);
    let fx = feed(&mut st, envelope(2, 2000, HookKind::NeedsCleared));
    assert_eq!(shown(&st).0, DisplayState::Working);
    assert_eq!(session(&st).activity_why.as_deref(), Some("earlier"));
    assert!(event_kinds(&fx).is_empty());
    assert!(activity_texts(&fx).is_empty());
    assert_eq!(persists(&fx), 1);
}

#[test]
fn a_clear_with_nothing_to_clear_only_moves_the_times() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, ended("Done.")));
    feed(&mut st, envelope(2, 2000, HookKind::NeedsCleared));
    let s = session(&st);
    assert_eq!(s.activity, Activity::Idle);
    assert_eq!(s.activity_at, Some(UtcMs(T0 + 2000)));
    assert_eq!(s.activity_why.as_deref(), Some("Done."));
}

#[test]
fn stop_failure_is_failed() {
    let mut st = seeded();
    let fx = feed(
        &mut st,
        envelope(
            1,
            1000,
            HookKind::TurnFailed {
                error: "rate limit".into(),
            },
        ),
    );
    assert_eq!(shown(&st), (DisplayState::Failed, "rate limit".into()));
    assert_eq!(activity_texts(&fx), ["Lantern ✗ failed"]);
}

#[test]
fn a_question_tool_asks_you() {
    let mut st = seeded();
    feed(
        &mut st,
        envelope(
            1,
            1000,
            HookKind::NeedsAnswer {
                what: "Which lamp?".into(),
            },
        ),
    );
    assert_eq!(shown(&st), (DisplayState::Question, "Which lamp?".into()));
}

#[test]
fn a_cwd_change_updates_the_display_only() {
    let mut st = seeded();
    let fx = feed(
        &mut st,
        envelope(
            1,
            1000,
            HookKind::CwdChanged {
                cwd: "/work/Harbour".into(),
            },
        ),
    );
    assert_eq!(session(&st).cwd.as_deref(), Some("/work/Harbour"));
    assert_eq!(session(&st).start_cwd.as_deref(), Some("/work/Lantern"));
    assert_eq!(session(&st).project_id, Some(ProjectId(1)));
    assert!(event_kinds(&fx).is_empty());
}

#[test]
fn an_older_event_only_adds_history() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 5000, ended("Done.")));
    let before = session(&st);
    let fx = feed(&mut st, envelope(2, 4000, HookKind::NeedsCleared));
    assert_eq!(session(&st), before);
    assert!(activity_texts(&fx).is_empty());
    let fx = feed(&mut st, envelope(3, 4000, prompt("late")));
    assert_eq!(session(&st), before);
    assert_eq!(event_kinds(&fx), ["turn.started"]);
    assert!(activity_texts(&fx).is_empty());
    assert!(
        !changes(&fx)
            .iter()
            .any(|c| matches!(c, Change::Session(_) | Change::Project(_)))
    );
}

#[test]
fn equal_times_apply_in_arrival_order() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, prompt("one")));
    feed(&mut st, envelope(2, 1000, ended("two")));
    assert_eq!(session(&st).activity, Activity::Idle);
    assert_eq!(session(&st).activity_why.as_deref(), Some("two"));
}

#[test]
fn a_duplicate_changes_nothing() {
    let mut st = seeded();
    let e = envelope(1, 1000, prompt("Fix the lamp"));
    assert_eq!(persists(&feed(&mut st, e.clone())), 1);
    let before = session(&st);
    let fx = feed(&mut st, e);
    assert_eq!(persists(&fx), 0);
    assert_eq!(session(&st), before);
}

#[test]
fn events_for_other_brains_and_moa_are_dropped() {
    let mut st = seeded();
    let mut other = envelope(1, 1000, prompt("x"));
    other.brain = Some("work".into());
    let fx = feed(&mut st, other);
    assert_eq!((persists(&fx), logs(&fx)), (0, 1));

    let mut moa = envelope(2, 1000, prompt("x"));
    moa.slot = Some("moa".into());
    let fx = feed(&mut st, moa);
    assert_eq!((persists(&fx), logs(&fx)), (0, 0));

    let mut unknown = envelope(3, 1000, prompt("x"));
    unknown.slot = Some("not-a-uuid".into());
    unknown.conversation_id = "unknown-conv".into();
    let fx = feed(&mut st, unknown);
    assert_eq!((persists(&fx), logs(&fx)), (0, 1));
    for e in &fx {
        if let Effect::Log(l) = e {
            assert_eq!(l.level, LogLevel::Info);
            assert!(!l.message.contains("unknown-conv"), "{}", l.message);
        }
    }
    assert_eq!(session(&st).activity, Activity::Idle);
}

#[test]
fn the_conversation_id_finds_a_session_without_a_slot() {
    let mut st = seeded();
    let mut e = envelope(1, 1000, prompt("Fix the lamp"));
    e.slot = None;
    feed(&mut st, e);
    assert_eq!(shown(&st).0, DisplayState::Working);
}

#[test]
fn an_event_bumps_the_projects_last_activity_once_a_day() {
    let mut st = seeded();
    let fx = feed(&mut st, envelope(1, 1000, prompt("one")));
    let bumps: Vec<_> = changes(&fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::Project(p) => Some(p.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(bumps.len(), 1);
    assert_eq!(bumps[0].last_activity_on, Some(now().local_day));
    assert_eq!(bumps[0].updated_at, UtcMs(1));
    let fx = feed(&mut st, envelope(2, 2000, ended("two")));
    assert!(!changes(&fx).iter().any(|c| matches!(c, Change::Project(_))));
}

#[test]
fn a_session_start_request_is_answered_after_the_commit() {
    let mut st = seeded();
    let fx = feed_replying(
        &mut st,
        started(1, 1000, StartSource::Resume),
        Some((ConnId(3), ReqId(9))),
    );
    let done = reply_of(&fx).unwrap().as_ref().unwrap();
    assert_eq!(done.data, json!({"context": PEERS_NOTE}));
    let at = |f: fn(&Effect) -> bool| fx.iter().position(f).unwrap();
    assert!(at(|e| matches!(e, Effect::Persist(_))) < at(|e| matches!(e, Effect::Reply { .. })));
}

#[test]
fn a_dropped_request_is_still_answered() {
    let mut st = seeded();
    let mut moa = envelope(1, 1000, prompt("x"));
    moa.slot = Some("moa".into());
    let fx = feed_replying(&mut st, moa, Some((ConnId(3), ReqId(9))));
    assert_eq!(
        reply_of(&fx).unwrap().as_ref().unwrap().data,
        json!({"context": null})
    );
    assert_eq!(persists(&fx), 0);
}

fn started(seq: u32, plus_ms: i64, source: StartSource) -> HookEnvelope {
    envelope(seq, plus_ms, HookKind::SessionStarted { source })
}

fn ends(seq: u32, plus_ms: i64, reason: &str) -> HookEnvelope {
    envelope(
        seq,
        plus_ms,
        HookKind::SessionEnded {
            reason: reason.into(),
        },
    )
}

fn conversations(st: &State) -> Vec<Conversation> {
    let mut cs: Vec<Conversation> = st.conversations_of(sid()).cloned().collect();
    cs.sort_by_key(|c| c.first_seen_at);
    cs
}

/// Reloads the state with the session edited, as if it had been saved that way.
fn reseed(st: &mut State, refuse_writes: Option<RefuseWrites>, edit: impl FnOnce(&mut Session)) {
    let mut s = session(st);
    edit(&mut s);
    let snapshot = Snapshot {
        sessions: vec![s],
        conversations: conversations(st),
        ..Snapshot::default()
    };
    handle_checked(
        st,
        Input::Reload {
            snapshot: Box::new(snapshot),
            refuse_writes,
        },
        now(),
    );
}

#[test]
fn start_brings_an_ended_session_back_and_clears_asleep() {
    let mut st = seeded();
    reseed(&mut st, None, |s| {
        s.lifecycle = Lifecycle::Ended;
        s.asleep_at = Some(UtcMs(T0 + 500));
        s.resume_failed = true;
        s.location = Location::Elsewhere;
        s.activity = Activity::Failed;
    });
    assert_eq!(shown(&st).0, DisplayState::Asleep);
    let fx = feed(&mut st, started(1, 1000, StartSource::Resume));
    let s = session(&st);
    assert_eq!(s.lifecycle, Lifecycle::Live);
    assert_eq!(s.asleep_at, None);
    assert_eq!(s.location, Location::Here);
    assert_eq!(s.activity, Activity::Idle);
    assert!(!s.resume_failed);
    assert_eq!(event_kinds(&fx), ["session.started"]);
    assert_eq!(shown(&st).0, DisplayState::Idle);
}

#[test]
fn clear_rotates_the_conversation_and_stays_live() {
    let mut st = seeded();
    feed(&mut st, ends(1, 1000, "clear"));
    assert_eq!(session(&st).lifecycle, Lifecycle::Live);
    let mut start = started(2, 1500, StartSource::Clear);
    start.conversation_id = "b2c3d4e5-0000-4000-8000-000000000002".into();
    start.store_dir = Some("/stores/a".into());
    start.transcript_path = Some("/stores/a/t.jsonl".into());
    feed(&mut st, start);
    let cs = conversations(&st);
    assert_eq!(cs.len(), 2);
    assert_eq!(cs[1].reason, ConversationReason::Clear);
    assert_eq!(cs[1].store_dir.as_deref(), Some("/stores/a"));
    assert_eq!(cs[1].transcript_path.as_deref(), Some("/stores/a/t.jsonl"));
    assert_eq!(cs[1].first_seen_at, UtcMs(T0 + 1500));
    assert_eq!(cs[1].last_seen_at, UtcMs(T0 + 1500));
    assert_eq!(session(&st).lifecycle, Lifecycle::Live);
    // A conversation already known only moves its last_seen_at.
    feed(&mut st, started(3, 2500, StartSource::Resume));
    let again = conversations(&st);
    assert_eq!(again.len(), 2);
    assert_eq!(again[0].last_seen_at, UtcMs(T0 + 2500));
    assert_eq!(again[1].last_seen_at, UtcMs(T0 + 1500));
}

/// `/resume` inside Claude back to an older conversation makes that one current: the
/// current conversation is the latest started on, not the latest first seen.
#[test]
fn a_resume_to_an_older_conversation_makes_it_current() {
    let mut st = seeded();
    let mut start = started(1, 1500, StartSource::Clear);
    start.conversation_id = "b2c3d4e5-0000-4000-8000-000000000002".into();
    feed(&mut st, start);
    assert_eq!(st.handle_of(sid()), "b2c3d4e5");
    feed(&mut st, started(2, 2500, StartSource::Resume));
    assert_eq!(st.handle_of(sid()), &C[..8]);
}

/// R32: a session on Claude's own default store runs without `CLAUDE_CONFIG_DIR` (R11), so
/// its hooks carry no store. A rotation still records the store it is in.
#[test]
fn a_rotation_without_the_variable_records_the_default_store() {
    let deps = Deps {
        home: "/h".into(),
        ..Deps::default()
    };
    let mut st = seeded_from(deps, Vec::new());
    feed(&mut st, ends(1, 1000, "clear"));
    let mut start = started(2, 1500, StartSource::Clear);
    start.conversation_id = "b2c3d4e5-0000-4000-8000-000000000002".into();
    assert_eq!(start.store_dir, None);
    feed(&mut st, start);
    let cs = conversations(&st);
    assert_eq!(cs.len(), 2);
    assert_eq!(cs[1].store_dir.as_deref(), Some("/h/.claude"));
    // A conversation already known, heard from again without the variable, gets it too.
    feed(&mut st, started(3, 2500, StartSource::Resume));
    let cs = conversations(&st);
    assert_eq!(cs[0].store_dir.as_deref(), Some("/h/.claude"));
}

#[test]
fn fork_and_compact_reasons() {
    for (source, reason) in [
        (StartSource::Fork, ConversationReason::Fork),
        (StartSource::Compact, ConversationReason::Clear),
    ] {
        let mut st = seeded();
        let mut start = started(1, 1000, source);
        start.conversation_id = "b2c3d4e5-0000-4000-8000-000000000002".into();
        feed(&mut st, start);
        assert_eq!(conversations(&st)[1].reason, reason);
    }
}

#[test]
fn exit_ends_the_session() {
    let mut st = seeded();
    let fx = feed(&mut st, ends(1, 1000, "prompt_input_exit"));
    assert_eq!(session(&st).lifecycle, Lifecycle::Ended);
    assert_eq!(event_kinds(&fx), ["session.ended"]);
    assert_eq!(activity_texts(&fx), ["Lantern ○ ended"]);
    assert_eq!(shown(&st).0, DisplayState::Ended);
}

#[test]
fn a_late_session_end_does_not_end_a_restarted_session() {
    let mut st = seeded();
    feed(&mut st, started(1, 2000, StartSource::Startup));
    let fx = feed(&mut st, ends(2, 1000, "logout"));
    assert_eq!(session(&st).lifecycle, Lifecycle::Live);
    assert_eq!(event_kinds(&fx), ["session.ended"]);
    assert!(activity_texts(&fx).is_empty());
}

#[test]
fn a_compaction_mid_turn_keeps_it_working() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, prompt("Fix the lamp")));
    let fx = feed(&mut st, started(2, 2000, StartSource::Compact));
    assert_eq!(shown(&st), (DisplayState::Working, "Fix the lamp".into()));
    assert_eq!(session(&st).activity_at, Some(UtcMs(T0 + 2000)));
    assert_eq!(quiet_timers(&fx), [&quiet_at(2000 + TEN_MIN)]);
}

#[test]
fn a_resume_does_not_read_the_old_prompt_as_a_reply() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, prompt("Shall we?")));
    feed(&mut st, started(2, 2000, StartSource::Resume));
    assert_eq!(shown(&st).0, DisplayState::Idle);
}

#[test]
fn a_start_on_another_sessions_conversation_moves_it_without_resetting_it() {
    let mut st = seeded();
    let mut other = session(&st);
    other.id = "0195f3a2-1111-7000-8000-000000000002".parse().unwrap();
    let mut k = conversations(&st)[0].clone();
    k.conversation_id = "k-1".into();
    k.session_id = other.id;
    k.first_seen_at = UtcMs(77);
    k.transcript_path = Some("/stores/b/k.jsonl".into());
    let snapshot = Snapshot {
        sessions: vec![session(&st), other],
        conversations: vec![conversations(&st)[0].clone(), k],
        ..Snapshot::default()
    };
    handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::new(snapshot),
            refuse_writes: None,
        },
        now(),
    );
    let mut start = started(1, 1000, StartSource::Resume);
    start.conversation_id = "k-1".into();
    feed(&mut st, start);
    let moved: Vec<Conversation> = st
        .conversations_of(sid())
        .filter(|c| c.conversation_id == "k-1")
        .cloned()
        .collect();
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].first_seen_at, UtcMs(77));
    assert_eq!(
        moved[0].transcript_path.as_deref(),
        Some("/stores/b/k.jsonl")
    );
    assert_eq!(moved[0].last_seen_at, UtcMs(T0 + 1000));
    let other_id = "0195f3a2-1111-7000-8000-000000000002".parse().unwrap();
    assert_eq!(st.conversations_of(other_id).count(), 0);
}

const NESTED: &str = "c0ffee00-0000-4000-8000-000000000009";
const FOREIGN: &str = "a hook event from another agent in a session's tab was dropped";

/// An event from a second `claude` started inside the session's tab (a `claude -p` in its
/// Bash tool): it has the tab's `MOA_SESSION`, and a conversation of its own.
fn nested(seq: u32, plus_ms: i64, kind: HookKind) -> HookEnvelope {
    let mut e = envelope(seq, plus_ms, kind);
    e.conversation_id = NESTED.into();
    e
}

fn dropped_as_foreign(fx: &[Effect]) -> bool {
    fx.iter()
        .any(|e| matches!(e, Effect::Log(l) if l.level == LogLevel::Info && l.message == FOREIGN))
}

#[test]
fn another_agent_in_a_sessions_tab_changes_nothing() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, prompt("Fix the lamp")));
    let before = session(&st);
    let convs = conversations(&st);
    let kinds = [
        HookKind::SessionStarted {
            source: StartSource::Startup,
        },
        prompt("list the files"),
        ended("Three files."),
        HookKind::SessionEnded {
            reason: "other".into(),
        },
    ];
    for (seq, kind) in (2..).zip(kinds) {
        let fx = feed(&mut st, nested(seq, 1000 + 100 * i64::from(seq), kind));
        assert_eq!(persists(&fx), 0, "{fx:?}");
        assert!(dropped_as_foreign(&fx), "{fx:?}");
    }
    assert_eq!(session(&st), before);
    assert_eq!(session(&st).lifecycle, Lifecycle::Live);
    assert_eq!(conversations(&st), convs);
    // The tab's own agent goes on as before.
    feed(&mut st, envelope(6, 2000, ended("Lit.")));
    assert_eq!(shown(&st), (DisplayState::Done, "Lit.".into()));
}

#[test]
fn a_rotation_into_a_new_conversation_is_the_tabs_own() {
    for source in [
        StartSource::Clear,
        StartSource::Resume,
        StartSource::Fork,
        StartSource::Compact,
    ] {
        let mut st = seeded();
        let fx = feed(
            &mut st,
            nested(1, 1000, HookKind::SessionStarted { source }),
        );
        assert!(!dropped_as_foreign(&fx), "{source:?}: {fx:?}");
        assert_eq!(conversations(&st).len(), 2, "{source:?}");
        let fx = feed(&mut st, nested(2, 2000, prompt("go on")));
        assert_eq!(event_kinds(&fx), ["turn.started"], "{source:?}");
    }
}

fn at(plus_ms: i64) -> Now {
    Now::at(
        UtcMs(T0 + plus_ms),
        Duration::from_secs(1),
        TimeZone::posix("UTC0").unwrap(),
    )
}

fn quiet_timers(fx: &[Effect]) -> Vec<&Effect> {
    fx.iter()
        .filter(|e| {
            matches!(
                e,
                Effect::SetTimer {
                    key: TimerKey::Quiet,
                    ..
                } | Effect::CancelTimer(TimerKey::Quiet)
            )
        })
        .collect()
}

fn quiet_at(plus_ms: i64) -> Effect {
    Effect::SetTimer {
        key: TimerKey::Quiet,
        at: UtcMs(T0 + plus_ms),
    }
}

const TEN_MIN: i64 = 600_000;

#[test]
fn quiet_after_ten_minutes_of_silence() {
    let mut st = seeded();
    let fx = feed(&mut st, envelope(1, 1000, prompt("Fix the lamp")));
    assert_eq!(quiet_timers(&fx), [&quiet_at(1000 + TEN_MIN)]);
    let s = session(&st);
    let shown_at = |plus| display_state(&s, at(plus).wall);
    assert_eq!(shown_at(1000 + TEN_MIN - 1).0, DisplayState::Working);
    assert_eq!(
        shown_at(1000 + TEN_MIN),
        (DisplayState::Quiet, "quiet 10m".into())
    );
    assert_eq!(DisplayState::Quiet.word(), "quiet");
    assert_eq!(DisplayState::Quiet.glyph(), "◌");
}

#[test]
fn the_quiet_timer_firing_publishes_and_has_nothing_left_to_wait_for() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, prompt("a")));
    let fx = handle_checked(&mut st, Input::Timer(TimerKey::Quiet), at(1000 + TEN_MIN));
    assert_eq!(quiet_timers(&fx), [&Effect::CancelTimer(TimerKey::Quiet)]);
    assert!(fx.iter().any(|e| matches!(e, Effect::Publish(_))));
}

#[test]
fn the_quiet_timer_follows_the_earliest_working_session() {
    let mut st = seeded();
    let mut other = session(&st);
    other.id = "0195f3a2-1111-7000-8000-000000000002".parse().unwrap();
    other.activity = Activity::Working;
    other.activity_at = Some(UtcMs(T0 + 5000));
    let snapshot = Snapshot {
        sessions: vec![session(&st), other],
        conversations: conversations(&st),
        ..Snapshot::default()
    };
    handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::new(snapshot),
            refuse_writes: None,
        },
        now(),
    );
    let fx = feed(&mut st, envelope(1, 9000, prompt("later")));
    assert_eq!(quiet_timers(&fx), [&quiet_at(5000 + TEN_MIN)]);
    // Ending the later turn leaves the earlier one waiting.
    let fx = feed(&mut st, envelope(2, 10_000, ended("done")));
    assert_eq!(quiet_timers(&fx), [&quiet_at(5000 + TEN_MIN)]);
}

#[test]
fn the_quiet_timer_is_cancelled_when_none_is_working() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, prompt("a")));
    let fx = feed(&mut st, envelope(2, 2000, ended("b")));
    assert_eq!(quiet_timers(&fx), [&Effect::CancelTimer(TimerKey::Quiet)]);
}

#[test]
fn quiet_is_not_counted_in_the_status_line() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, prompt("a")));
    let later = at(1000 + TEN_MIN);
    let data = st.status(&Default::default(), later.wall);
    for word in ["working", "waiting", "question", "failed", "done"] {
        assert_eq!(data.sessions[word], 0, "{word}");
    }
    assert_eq!(data.sessions["quiet"], 1);
    handle_checked(&mut st, Input::Timer(TimerKey::Quiet), later);
    assert_eq!(counts_text(&st), "");
}

fn pane_binding(pid: i64) -> PaneBinding {
    PaneBinding {
        session_id: sid(),
        server_pid: pid,
        server_start: 1000,
        socket: "sock".into(),
        pane_id: "%5".into(),
        pane_pid: 99,
        bound_at: UtcMs(1),
        tracked: true,
    }
}

/// The link up on the server generation `10`/`1000`, with `%5` in a window.
fn link_up(st: &mut State) {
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
    handle_checked(st, Input::Tmux(connected), now());
    let lines = |l: &[&str]| Ok(l.iter().map(|s| s.to_string()).collect());
    let lists = TmuxIn::Replies {
        conn: 1,
        token: TmuxToken::Refresh,
        results: vec![
            lines(&["S $0 moa", "S $1 _moa"]),
            lines(&["P %5 @1 $0 1 1 0 0 "]),
            lines(&["C 0 $0 /dev/ttys1"]),
            Ok(Vec::new()),
        ],
    };
    handle_checked(st, Input::Tmux(lists), now());
}

fn pane_message(word: &str) -> Input {
    Input::Tmux(TmuxIn::Notification(Notification::Message(format!(
        "moa:hook {word} %5"
    ))))
}

fn unbinds(fx: &[Effect]) -> usize {
    changes(fx)
        .iter()
        .filter(|c| matches!(c, Change::DeletePaneBinding(s) if *s == sid()))
        .count()
}

/// A pane exit with no `SessionEnd` before it (a crash, a kill, a reboot): moa can't tell
/// it from a choice, so the session goes to sleep. Its activity and `activity_at` stay, and
/// no "ended" row is written.
#[test]
fn a_pane_exit_with_no_end_is_asleep() {
    for word in ["pane-exited", "pane-died"] {
        let mut st = seeded_with(vec![pane_binding(10)]);
        link_up(&mut st);
        let fx = handle_checked(&mut st, pane_message(word), now());
        let s = session(&st);
        assert_eq!(shown(&st).0, DisplayState::Asleep, "{word}");
        assert_eq!(s.lifecycle, Lifecycle::Ended);
        assert_eq!(s.asleep_at, Some(now().wall));
        assert_eq!(s.activity_at, Some(UtcMs(T0)));
        assert!(activity_texts(&fx).is_empty(), "{fx:?}");
        assert_eq!(unbinds(&fx), 1, "{fx:?}");
    }
}

/// An agent's end is two messages, its `SessionEnd` and its pane's exit, and either can
/// arrive first. Both orders, on a bound session: the hook first (at +1s), or the exit
/// first and the hook, sent just before it, after (at +59s: older than the exit, newer than
/// the session's last activity). Each case is named, with the effects of both messages.
fn ended_both_ways(reason: &str) -> [(&'static str, State, Vec<Effect>); 2] {
    let run = |hook_first: bool| {
        let mut st = seeded_with(vec![pane_binding(10)]);
        link_up(&mut st);
        let mut fx = Vec::new();
        if hook_first {
            fx.extend(feed(&mut st, ends(1, 1000, reason)));
            fx.extend(handle_checked(&mut st, pane_message("pane-exited"), now()));
        } else {
            fx.extend(handle_checked(&mut st, pane_message("pane-exited"), now()));
            fx.extend(feed(&mut st, ends(1, 59_000, reason)));
        }
        (st, fx)
    };
    let (a, fa) = run(true);
    let (b, fb) = run(false);
    [("hook first", a, fa), ("exit first", b, fb)]
}

#[test]
fn an_unexpected_exit_is_asleep_whichever_message_comes_first() {
    for (case, st, fx) in ended_both_ways("other") {
        let s = session(&st);
        assert_eq!(shown(&st).0, DisplayState::Asleep, "{case}");
        assert_eq!(s.lifecycle, Lifecycle::Ended, "{case}");
        assert!(s.asleep_at.is_some(), "{case}");
        assert_eq!(unbinds(&fx), 1, "{case}: {fx:?}");
        assert_eq!(event_kinds(&fx), ["session.ended"], "{case}");
        assert!(activity_texts(&fx).is_empty(), "{case}: {fx:?}");
    }
}

/// A late clean end wins over the asleep its pane's exit left.
#[test]
fn a_clean_quit_ends_whichever_message_comes_first() {
    for (case, st, fx) in ended_both_ways("prompt_input_exit") {
        let s = session(&st);
        assert_eq!(shown(&st).0, DisplayState::Ended, "{case}");
        assert_eq!(s.lifecycle, Lifecycle::Ended, "{case}");
        assert_eq!(s.asleep_at, None, "{case}");
        assert_eq!(unbinds(&fx), 1, "{case}: {fx:?}");
        assert_eq!(event_kinds(&fx), ["session.ended"], "{case}");
        assert_eq!(activity_texts(&fx), ["Lantern ○ ended"], "{case}");
    }
}

/// A clean end ends an asleep session even when it is older than the session's last
/// activity, and `activity_at` stays the later of the two. Ended then, a second clean end
/// is history only.
#[test]
fn a_clean_end_older_than_the_sleep_still_ends_it() {
    let mut st = seeded();
    reseed(&mut st, None, |s| {
        s.lifecycle = Lifecycle::Ended;
        s.asleep_at = Some(UtcMs(T0 + 6000));
        s.activity_at = Some(UtcMs(T0 + 5000));
    });
    let fx = feed(&mut st, ends(1, 1000, "prompt_input_exit"));
    let s = session(&st);
    assert_eq!((s.lifecycle, s.asleep_at), (Lifecycle::Ended, None));
    assert_eq!(s.activity_at, Some(UtcMs(T0 + 5000)));
    assert_eq!(activity_texts(&fx), ["Lantern ○ ended"]);
    let fx = feed(&mut st, ends(2, 7000, "logout"));
    assert_eq!(event_kinds(&fx), ["session.ended"]);
    assert!(activity_texts(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_session_end_after_sleep_keeps_it_asleep() {
    let mut st = seeded();
    reseed(&mut st, None, |s| {
        s.lifecycle = Lifecycle::Ended;
        s.asleep_at = Some(UtcMs(T0 + 500));
    });
    let fx = feed(&mut st, ends(1, 1000, "other"));
    assert_eq!(shown(&st).0, DisplayState::Asleep);
    assert_eq!(session(&st).asleep_at, Some(UtcMs(T0 + 500)));
    assert_eq!(event_kinds(&fx), ["session.ended"]);
    assert!(activity_texts(&fx).is_empty(), "{fx:?}");
}

/// Hooks fired before the agent died can land after it went to sleep (all but SessionStart
/// are async). Older than the sleep, they are history only: the session stays asleep, as it
/// was left, with no feed row. A start from before the sleep doesn't bring it back either.
#[test]
fn late_events_from_before_an_unexpected_end_are_history_only() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, prompt("Fix the lamp")));
    feed(&mut st, ends(2, 5000, "other"));
    let asleep = session(&st);
    assert_eq!(asleep.asleep_at, Some(UtcMs(T0 + 5000)));
    let late = [
        envelope(3, 3000, ended("Lit.")),
        envelope(
            4,
            3500,
            HookKind::NeedsAnswer {
                what: "Which lamp?".into(),
            },
        ),
        started(5, 4000, StartSource::Startup),
    ];
    for env in late {
        let kind = env.kind.event_kind();
        let fx = feed(&mut st, env);
        assert_eq!(event_kinds(&fx), [kind]);
        assert!(activity_texts(&fx).is_empty(), "{kind}: {fx:?}");
        assert_eq!(session(&st), asleep, "{kind}");
    }
    assert_eq!(shown(&st).0, DisplayState::Asleep);
    let s = session(&st);
    assert_eq!(s.activity, Activity::Working);
    assert_eq!(s.activity_why.as_deref(), Some("Fix the lamp"));
    assert_eq!(s.activity_at, Some(UtcMs(T0 + 1000)));
}

/// The same after a pane exit: a Stop sent just before it, arriving after, is history only.
#[test]
fn a_late_stop_after_a_pane_exit_is_history_only() {
    let mut st = seeded_with(vec![pane_binding(10)]);
    link_up(&mut st);
    handle_checked(&mut st, pane_message("pane-exited"), now());
    let asleep = session(&st);
    let fx = feed(&mut st, envelope(1, 59_000, ended("Lit.")));
    assert_eq!(event_kinds(&fx), ["turn.ended"]);
    assert!(activity_texts(&fx).is_empty(), "{fx:?}");
    assert_eq!(session(&st), asleep);
}

/// `logout` is a clean quit; a reason moa doesn't know is not.
#[test]
fn logout_and_unknown_reasons() {
    let mut st = seeded();
    let fx = feed(&mut st, ends(1, 1000, "logout"));
    assert_eq!(shown(&st).0, DisplayState::Ended);
    assert_eq!(session(&st).asleep_at, None);
    assert_eq!(activity_texts(&fx), ["Lantern ○ ended"]);

    let mut st = seeded();
    let fx = feed(&mut st, ends(1, 1000, "bye"));
    assert_eq!(shown(&st).0, DisplayState::Asleep);
    assert_eq!(session(&st).asleep_at, Some(UtcMs(T0 + 1000)));
    assert!(activity_texts(&fx).is_empty(), "{fx:?}");
}

/// M8: a session with no folder has no folder in its feed line, and no space before it.
#[test]
fn a_feed_line_without_a_folder_has_no_leading_space() {
    let mut st = seeded();
    reseed(&mut st, None, |s| s.cwd = None);
    let fx = feed(&mut st, envelope(1, 1000, prompt("Fix the lamp")));
    assert_eq!(activity_texts(&fx), ["› Fix the lamp"]);
}

#[test]
fn a_pane_exit_under_refused_writes_changes_nothing_and_is_logged() {
    let mut st = seeded_with(vec![pane_binding(10)]);
    let snapshot = Snapshot {
        sessions: vec![session(&st)],
        conversations: conversations(&st),
        pane_bindings: vec![pane_binding(10)],
        ..Snapshot::default()
    };
    let reload = Input::Reload {
        snapshot: Box::new(snapshot),
        refuse_writes: Some(RefuseWrites {
            until: UtcMs(i64::MAX),
            reason: "disk".into(),
        }),
    };
    handle_checked(&mut st, reload, now());
    link_up(&mut st);
    let fx = handle_checked(&mut st, pane_message("pane-exited"), now());
    assert_eq!(session(&st).lifecycle, Lifecycle::Live);
    assert_eq!(persists(&fx), 0);
    let warned = fx.iter().any(|e| {
        matches!(e, Effect::Log(l) if l.level == LogLevel::Warn
            && l.message == "a pane exit was not saved; reconcile puts its session to sleep once moa can save again")
    });
    assert!(warned, "{fx:?}");
}

#[test]
fn a_pane_exit_from_an_old_generation_changes_nothing() {
    let mut st = seeded_with(vec![pane_binding(9)]);
    link_up(&mut st);
    let fx = handle_checked(&mut st, pane_message("pane-exited"), now());
    assert_eq!(session(&st).lifecycle, Lifecycle::Live);
    assert_eq!(persists(&fx), 0);
}

/// A13's note, exactly as a moa-launched session gets it.
const PEERS_NOTE: &str = "\
moa: you can message the other agents in this cockpit, and moa itself.
- `moactl peers` lists them. `moactl ask NAME \"TEXT\"` asks one and waits for the reply,
  up to 9 minutes: run it with a Bash timeout of 600000 ms.
- \"no reply yet\" means it's still open: `moactl reply ID` waits again. `moactl asks`
  lists recent asks.
- A message starting `[moa · message from NAME · ask #N]` is an ask to you: your reply
  that turn goes back to NAME as the answer.";

/// The `context` a `SessionStart` of the session bound by `bindings` is answered with, from
/// an agent whose `MOA_SESSION` is `slot`.
fn start_context(slot: Option<&str>, bindings: Vec<PaneBinding>) -> serde_json::Value {
    let mut st = seeded_with(bindings);
    let env = HookEnvelope {
        slot: slot.map(str::to_string),
        ..started(1, 1000, StartSource::Startup)
    };
    let fx = feed_replying(&mut st, env, Some((ConnId(3), ReqId(9))));
    reply_of(&fx).unwrap().as_ref().unwrap().data["context"].clone()
}

#[test]
fn session_start_gets_the_peers_note() {
    // moa launched it: its agent carries `MOA_SESSION`, and moa's plugin with it.
    assert_eq!(
        start_context(Some(S), vec![pane_binding(10)]),
        json!(PEERS_NOTE)
    );
    assert_eq!(moa_core::peers::PEERS_NOTE, PEERS_NOTE);
    // Before tmux says which pane its tab has (a fast agent's start): still moa's launch.
    assert_eq!(start_context(Some(S), Vec::new()), json!(PEERS_NOTE));
    let adopted = || PaneBinding {
        tracked: false,
        ..pane_binding(10)
    };
    // moa's own agent, adopted back into an untracked tab: it still carries `MOA_SESSION`,
    // and moa's plugin with it.
    assert_eq!(start_context(Some(S), vec![adopted()]), json!(PEERS_NOTE));
    // Adopted, and moa didn't start it: it has no plugin and no skill to go with the note.
    // Its hooks (an account's own) carry no `MOA_SESSION`; it is known by its conversation.
    assert_eq!(start_context(None, vec![adopted()]), json!(null));
}

#[test]
fn an_event_with_nothing_to_write_is_no_failed_write() {
    let mut st = seeded();
    reseed(
        &mut st,
        Some(RefuseWrites {
            until: UtcMs(T0 + 3_600_000),
            reason: "test".into(),
        }),
        |s| s.activity_at = Some(UtcMs(T0 + 5000)),
    );
    let fx = feed(&mut st, envelope(2, 1000, HookKind::NeedsCleared));
    assert_eq!(logs(&fx), 0);
}

/// The session events kept, as `(seq, what)`, oldest first.
fn session_events(st: &State) -> Vec<(u64, EventWhat)> {
    st.session_events().map(|e| (e.seq, e.what)).collect()
}

fn whats(st: &State) -> Vec<EventWhat> {
    session_events(st).into_iter().map(|(_, w)| w).collect()
}

#[test]
fn each_change_makes_one_event() {
    // A start brings an ended session back: one already live only moves its times.
    let mut st = seeded();
    reseed(&mut st, None, |s| s.lifecycle = Lifecycle::Ended);
    feed(&mut st, started(1, 1000, StartSource::Resume));
    feed(&mut st, envelope(2, 2000, prompt("Fix the lamp")));
    feed(&mut st, envelope(3, 3000, ended("All done.")));
    feed(
        &mut st,
        envelope(
            4,
            4000,
            HookKind::NeedsPermission {
                tool: "Bash".into(),
            },
        ),
    );
    feed(&mut st, ends(5, 5000, "prompt_input_exit"));
    let events = session_events(&st);
    assert_eq!(
        whats(&st),
        [
            EventWhat::Started,
            EventWhat::Finished,
            EventWhat::NeedsYou,
            EventWhat::Ended
        ]
    );
    assert!(events.windows(2).all(|w| w[0].0 < w[1].0));
    let e = st.session_events().next().unwrap();
    assert_eq!((e.session, e.at), (sid(), now().wall));
}

#[test]
fn a_turn_ending_in_a_question_needs_you() {
    let mut st = seeded();
    feed(&mut st, envelope(1, 1000, prompt("Fix the lamp")));
    feed(&mut st, envelope(2, 2000, ended("Ship it?")));
    assert_eq!(whats(&st), [EventWhat::NeedsYou]);
}

#[test]
fn a_duplicate_hook_makes_no_event() {
    // All at one time, so only the dedupe stops the copy: applied again, the permission
    // would need you again after the clear.
    let mut st = seeded();
    let e = envelope(
        1,
        1000,
        HookKind::NeedsPermission {
            tool: "Bash".into(),
        },
    );
    feed(&mut st, e.clone());
    feed(&mut st, envelope(2, 1000, HookKind::NeedsCleared));
    assert_eq!(session(&st).activity, Activity::Working);
    feed(&mut st, e);
    assert_eq!(session(&st).activity, Activity::Working);
    assert_eq!(whats(&st), [EventWhat::NeedsYou]);
}

#[test]
fn a_turn_ending_in_a_question_after_a_permission_still_needs_you() {
    let mut st = seeded();
    feed(
        &mut st,
        envelope(
            1,
            1000,
            HookKind::NeedsPermission {
                tool: "Bash".into(),
            },
        ),
    );
    feed(&mut st, envelope(2, 2000, ended("Ship it?")));
    assert_eq!(whats(&st), [EventWhat::NeedsYou]);
}

#[test]
fn a_turn_ending_while_it_needs_you_is_finished() {
    // A denied permission ends the turn with nothing clearing it first.
    let mut st = seeded();
    feed(
        &mut st,
        envelope(
            1,
            1000,
            HookKind::NeedsPermission {
                tool: "Bash".into(),
            },
        ),
    );
    feed(&mut st, envelope(2, 2000, ended("Stopped there.")));
    feed(
        &mut st,
        envelope(
            3,
            3000,
            HookKind::NeedsAnswer {
                what: "a form".into(),
            },
        ),
    );
    feed(&mut st, envelope(4, 4000, ended("Done.")));
    assert_eq!(
        whats(&st),
        [
            EventWhat::NeedsYou,
            EventWhat::Finished,
            EventWhat::NeedsYou,
            EventWhat::Finished
        ]
    );
}

#[test]
fn a_refused_write_makes_no_event() {
    let mut st = seeded();
    reseed(
        &mut st,
        Some(RefuseWrites {
            until: UtcMs(T0 + 3_600_000),
            reason: "test".into(),
        }),
        |_| {},
    );
    feed(&mut st, ends(1, 1000, "prompt_input_exit"));
    assert_eq!(session(&st).lifecycle, Lifecycle::Live);
    assert_eq!(whats(&st), []);
}

#[test]
fn going_to_sleep_is_asleep() {
    let mut st = seeded();
    // An end that isn't a clean quit puts the session to sleep; the quit that follows it
    // ends the session.
    feed(&mut st, ends(1, 1000, "other"));
    assert_eq!(shown(&st).0, DisplayState::Asleep);
    feed(&mut st, ends(2, 2000, "prompt_input_exit"));
    assert_eq!(whats(&st), [EventWhat::Asleep, EventWhat::Ended]);
}

#[test]
fn events_ride_the_feed_topic() {
    let mut st = seeded();
    // One line of moa's conversation, to sit beside the event.
    let line = FeedEntry {
        id: 7,
        thread_id: "th-1".into(),
        at: UtcMs(T0),
        kind: "moa".into(),
        message_id: None,
        automatic: false,
        body: json!({"text": "hello"}).to_string(),
        state: None,
    };
    let snapshot = Snapshot {
        sessions: vec![session(&st)],
        conversations: conversations(&st),
        feed_tail: vec![line],
        ..Snapshot::default()
    };
    handle_checked(
        &mut st,
        Input::Reload {
            snapshot: Box::new(snapshot),
            refuse_writes: None,
        },
        now(),
    );
    let fx = feed(&mut st, ends(1, 1000, "prompt_input_exit"));
    let published = fx.iter().any(|e| {
        matches!(e, Effect::Publish(Publish::Model(m)) if m.topics[&Topic::Feed].contains_key("ev:1"))
    });
    assert!(published, "the commit publishes the feed topic");
    let rows = st.model().topics[&Topic::Feed].clone();
    assert!(rows.contains_key("state") && rows.contains_key("#7"));
    assert_eq!(
        rows["ev:1"],
        json!({"key": "ev:1", "seq": 1, "at": now().wall.0, "session": S, "what": "ended"})
    );
    let row: EventRow = serde_json::from_value(rows["ev:1"].clone()).unwrap();
    assert_eq!(row.what, EventWhat::Ended);
}

#[test]
fn needs_you_is_snake_case() {
    assert_eq!(json!(EventWhat::NeedsYou), json!("needs_you"));
}

#[test]
fn only_200_are_kept() {
    let mut st = seeded();
    // Each clean quit ends the session and each start brings it back: one event a hook.
    let n = EVENTS_KEPT as u32 + 1;
    for seq in 1..=n {
        let at = 1000 * i64::from(seq);
        if seq % 2 == 1 {
            feed(&mut st, ends(seq, at, "prompt_input_exit"));
        } else {
            feed(&mut st, started(seq, at, StartSource::Resume));
        }
    }
    let events = session_events(&st);
    assert_eq!(events.len(), EVENTS_KEPT);
    assert_eq!(events[0].0, 2);
    assert_eq!(events.last().unwrap().0, u64::from(n));
    let rows = st.model().topics[&Topic::Feed].clone();
    assert!(!rows.contains_key("ev:1"));
    assert!(rows.contains_key("ev:2") && rows.contains_key(&format!("ev:{n}")));
}

fn kind_strategy() -> impl Strategy<Value = HookKind> {
    prop_oneof![
        "[a-z]{1,8}".prop_map(|p| HookKind::TurnStarted { prompt: p }),
        "[a-z]{1,8}".prop_map(|m| HookKind::TurnEnded { last_message: m }),
        "[a-z]{1,8}".prop_map(|e| HookKind::TurnFailed { error: e }),
        "[a-z]{1,8}".prop_map(|t| HookKind::NeedsPermission { tool: t }),
        "[a-z]{1,8}".prop_map(|w| HookKind::NeedsAnswer { what: w }),
    ]
}

/// Envelopes with distinct times 1s apart, in time order, and the same in any other order.
fn envelopes_and_a_shuffle() -> impl Strategy<Value = (Vec<HookEnvelope>, Vec<HookEnvelope>)> {
    proptest::collection::vec(kind_strategy(), 1..6).prop_flat_map(|kinds| {
        let envs: Vec<HookEnvelope> = kinds
            .into_iter()
            .enumerate()
            .map(|(i, k)| envelope(i as u32, 1000 * (i as i64 + 1), k))
            .collect();
        (Just(envs.clone()), Just(envs).prop_shuffle())
    })
}

proptest! {
    #[test]
    fn no_order_of_events_regresses_state((envs, shuffled) in envelopes_and_a_shuffle()) {
        let newest = envs.last().unwrap().clone();
        let mut alone = seeded();
        feed(&mut alone, newest.clone());
        let mut st = seeded();
        for e in shuffled {
            feed(&mut st, e);
        }
        prop_assert_eq!(session(&st).activity, session(&alone).activity);
        prop_assert_eq!(session(&st).activity_why, session(&alone).activity_why);
        prop_assert_eq!(session(&st).activity_at, Some(newest.at));
    }
}

/// The conversation a `/clear` (or a compaction, a resume or a fork) moves to.
const NEXT: &str = "b2c3d4e5-0000-4000-8000-000000000002";
/// The socket of the link's server (`link_up`'s `moa`), as `TMUX` spells it.
const HERE: &str = "/private/tmp/tmux-501/moa";
/// Another server's socket, where pane ids are the same `%N`s.
const THERE: &str = "/private/tmp/tmux-501/moa-work";

/// A spike-launched agent's event in tab `pane` of the server at `socket`, under the new
/// conversation: no `MOA_SESSION`, since the spike launched it, so the conversation id and
/// the tab are all it says.
fn spike_event(pane: &str, socket: Option<&str>, kind: HookKind) -> HookEnvelope {
    HookEnvelope {
        slot: None,
        pane: Some(pane.into()),
        tmux_socket: socket.map(str::to_string),
        conversation_id: NEXT.into(),
        ..envelope(1, 1500, kind)
    }
}

fn spike_start(pane: &str, socket: Option<&str>, source: StartSource) -> HookEnvelope {
    spike_event(pane, socket, HookKind::SessionStarted { source })
}

/// The seeded session bound to `%5` on the link's server, which is up.
fn bound() -> State {
    let mut st = seeded_with(vec![pane_binding(10)]);
    link_up(&mut st);
    st
}

/// The seeded session as the import leaves a spike session: its spike tab `%5` on the
/// server at `tmux`, no binding, and no link yet.
fn imported(deps: Deps, tmux: Option<&str>) -> State {
    let row = SpikePane {
        session_id: sid(),
        pane_id: "%5".into(),
        tmux: tmux.map(str::to_string),
        imported_at: UtcMs(1),
    };
    seeded_full(deps, Vec::new(), vec![row])
}

/// Whether `env` was dropped, with nothing written and one line logged.
fn dropped(st: &mut State, env: HookEnvelope) -> bool {
    let fx = feed(st, env);
    (persists(&fx), logs(&fx)) == (0, 1) && conversations(st).len() == 1
}

/// Spec §6.7: a spike-launched session has no `MOA_SESSION`. Its `/clear` starts a new
/// conversation, which only its tab, on its own server, ties to the session.
#[test]
fn a_bound_tabs_start_without_a_slot_rotates_its_session() {
    for (source, reason) in [
        (StartSource::Clear, ConversationReason::Clear),
        (StartSource::Compact, ConversationReason::Clear),
        (StartSource::Resume, ConversationReason::Resume),
        (StartSource::Fork, ConversationReason::Fork),
    ] {
        let mut st = bound();
        feed(&mut st, spike_start("%5", Some(HERE), source));
        let cs = conversations(&st);
        assert_eq!(cs.len(), 2, "{source:?}");
        assert_eq!(cs[1].conversation_id, NEXT);
        assert_eq!(cs[1].reason, reason, "{source:?}");
        assert_eq!(session(&st).lifecycle, Lifecycle::Live);
        assert_eq!(st.handle_of(sid()), &NEXT[..8]);
    }
}

/// Pane ids are `%N` on every server: the bound tab's id on another server, or a tab that
/// doesn't say its server, is no tab of this session.
#[test]
fn a_bound_tabs_id_on_another_server_is_dropped() {
    assert!(dropped(
        &mut bound(),
        spike_start("%5", Some(THERE), StartSource::Clear)
    ));
    assert!(dropped(
        &mut bound(),
        spike_start("%5", None, StartSource::Clear)
    ));
}

/// The same start from a tab no session is bound to is for no known session.
#[test]
fn an_unbound_tabs_start_without_a_slot_is_dropped() {
    assert!(dropped(
        &mut bound(),
        spike_start("%6", Some(HERE), StartSource::Clear)
    ));
}

/// A fresh `claude` in a bound tab is a new session, not the tab's: a `Startup` isn't tied to
/// the tab's session by its binding.
#[test]
fn a_startup_in_a_bound_tab_without_a_slot_is_dropped() {
    assert!(dropped(
        &mut bound(),
        spike_start("%5", Some(HERE), StartSource::Startup)
    ));
}

/// Only a start moves a tab to a new conversation: any other event under one moa doesn't
/// know is still for no known session.
#[test]
fn a_bound_tabs_other_events_under_a_new_conversation_are_dropped() {
    assert!(dropped(
        &mut bound(),
        spike_event("%5", Some(HERE), prompt("x"))
    ));
    assert!(dropped(
        &mut bound(),
        spike_event("%5", Some(HERE), ended("x"))
    ));
}

/// A binding counts only on the server the link is up on: not one from an older server's
/// life, and not while the link is down.
#[test]
fn a_binding_of_another_server_life_or_with_the_link_down_is_no_match() {
    let mut old = seeded_with(vec![pane_binding(9)]);
    link_up(&mut old);
    assert!(dropped(
        &mut old,
        spike_start("%5", Some(HERE), StartSource::Clear)
    ));
    let mut down = seeded_with(vec![pane_binding(10)]);
    assert!(dropped(
        &mut down,
        spike_start("%5", Some(HERE), StartSource::Clear)
    ));
}

/// An imported spike session has only its spike tab's row until the first look at the tabs
/// binds it, and the spool is drained before the link is up: its `/clear` then is matched
/// by that row, on the server the row records.
#[test]
fn a_spike_tabs_start_rotates_its_session_before_any_binding() {
    let mut st = imported(Deps::default(), Some("/tmp/tmux-501/moa"));
    feed(&mut st, spike_start("%5", Some(HERE), StartSource::Clear));
    let cs = conversations(&st);
    assert_eq!(cs.len(), 2);
    assert_eq!(cs[1].conversation_id, NEXT);
    assert_eq!(cs[1].reason, ConversationReason::Clear);
}

/// The spike tab's id on another server, a start that doesn't say its server, a row that
/// records none, and a `Startup`, are no match.
#[test]
fn a_spike_tabs_id_on_another_server_is_dropped() {
    let row = Some("/tmp/tmux-501/moa");
    let mut st = imported(Deps::default(), row);
    assert!(dropped(
        &mut st,
        spike_start("%5", Some(THERE), StartSource::Clear)
    ));
    assert!(dropped(
        &mut st,
        spike_start("%5", None, StartSource::Clear)
    ));
    assert!(dropped(
        &mut st,
        spike_start("%5", Some(HERE), StartSource::Startup)
    ));
    assert!(dropped(
        &mut st,
        spike_start("%6", Some(HERE), StartSource::Clear)
    ));
    let mut unnamed = imported(Deps::default(), None);
    assert!(dropped(
        &mut unnamed,
        spike_start("%5", Some(HERE), StartSource::Clear)
    ));
}

/// In a sandbox, servers have the real names in its own folder (L9): a spike tab is on the
/// event's server only when the whole socket path is the same, made canonical.
#[test]
fn in_a_sandbox_a_spike_tab_matches_by_the_whole_socket_path() {
    let sandbox = || Deps {
        sandboxed: true,
        ..Deps::default()
    };
    let row = "/tmp/moa-x/.local/state/moa/run/tmux-501/moa";
    let mut st = imported(sandbox(), Some(row));
    assert!(dropped(
        &mut st,
        spike_start("%5", Some(HERE), StartSource::Clear)
    ));
    feed(&mut st, spike_start("%5", Some(row), StartSource::Clear));
    assert_eq!(conversations(&st).len(), 2);
}
