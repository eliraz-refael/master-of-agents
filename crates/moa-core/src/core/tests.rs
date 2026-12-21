use super::*;
use crate::change::Change;
use crate::config::{BrainName, Config};
use crate::effect::{RefuseWrites, TmuxIn, check_order};
use crate::model::Group;
use crate::op::{ConnId, Done, ReqId};
use crate::state::{LoadNote, Snapshot};
use crate::tmux::cmd::Cmd;
use crate::tmux::ids::{ClientName, Generation};
use jiff::tz::TimeZone;
use std::time::Duration;

fn now() -> Now {
    Now::at(
        UtcMs(1_000_000),
        Duration::from_secs(1),
        TimeZone::posix("UTC0").unwrap(),
    )
}

fn state_with_unknown(unknown: Vec<LoadNote>) -> State {
    let mut s = State::new(BrainName::default_brain(), Config::default());
    s.load(Snapshot {
        unknown,
        ..Snapshot::default()
    });
    s
}

fn group(path: &str) -> Change {
    Change::Group(Group {
        path: path.into(),
        collapsed: false,
        created_at: UtcMs(1),
    })
}

#[test]
fn a_row_with_an_unknown_value_is_not_edited() {
    let mut s = state_with_unknown(vec![LoadNote {
        table: "groups",
        key: "Private".into(),
        reason: "x",
    }]);
    let mut tx = Tx::new(&now());
    let err = tx.commit(&mut s, vec![group("Other"), group("Private")]);
    assert_eq!(
        err.unwrap_err().0,
        "group Private has a value this build doesn't know; update moa"
    );
    // Everything is checked before anything is applied: "Other" is not there either.
    assert_eq!(s.groups().count(), 0);
    assert!(tx.changes.is_empty());
    assert!(tx.commit(&mut s, vec![group("Other")]).is_ok());
    assert_eq!(s.groups().count(), 1);
}

#[test]
fn unknown_rows_are_named_the_way_people_say_them() {
    let s = state_with_unknown(vec![LoadNote {
        table: "tasks",
        key: "#3".into(),
        reason: "x",
    }]);
    let mut tx = Tx::new(&now());
    let task = Change::Task(crate::model::Task {
        id: crate::model::TaskId(3),
        project_id: None,
        title: "t".into(),
        status: crate::model::TaskStatus::Todo,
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
    });
    let mut s = s;
    assert_eq!(
        tx.commit(&mut s, vec![task]).unwrap_err().0,
        "task #3 has a value this build doesn't know; update moa"
    );
}

#[test]
fn unknown_terminals_are_named_as_terminals() {
    let s = state_with_unknown(vec![]);
    assert_eq!(
        unknown_message(&s, "terminals", "#4"),
        "terminal #4 has a value this build doesn't know; update moa"
    );
}

#[test]
fn unknown_workspaces_are_named_as_worktrees() {
    let s = state_with_unknown(vec![]);
    assert_eq!(
        unknown_message(&s, "workspaces", "#2"),
        "worktree #2 has a value this build doesn't know; update moa"
    );
}

#[test]
fn ids_advance_within_one_transaction() {
    let s = state_with_unknown(vec![]);
    let mut tx = Tx::new(&now());
    assert_eq!(tx.next_id(&s, Table::Event), 1);
    assert_eq!(tx.next_id(&s, Table::Event), 2);
    assert_eq!(tx.next_id(&s, Table::Activity), 1);
}

#[test]
fn a_refused_commit_applies_nothing() {
    let mut s = state_with_unknown(vec![]);
    s.refuse_writes = Some(RefuseWrites {
        until: UtcMs(2_000_000),
        reason: "disk full".into(),
    });
    let mut tx = Tx::new(&now());
    assert!(tx.commit(&mut s, vec![group("A")]).is_err());
    assert_eq!(s.groups().count(), 0);
}

/// Rows the store skips are noted under `Change::row()` keys, so a later write to the same
/// key is refused rather than overwriting what is on disk.
#[test]
fn a_write_to_a_skipped_rows_key_is_refused() {
    use crate::model::*;
    let conv = Change::Conversation(Conversation {
        agent_kind: AgentKind::Codex,
        conversation_id: "c-1".into(),
        session_id: SessionId(uuid::Uuid::from_u128(1)),
        store_dir: None,
        spike_account: None,
        reason: ConversationReason::Fork,
        first_seen_at: UtcMs(1),
        last_seen_at: UtcMs(1),
        transcript_path: None,
        transcript_present: None,
        transcript_checked_at: None,
    });
    let thread = Change::Thread(MoaThread {
        thread_id: "th-1".into(),
        account: "acct-a".into(),
        day: jiff::civil::date(2026, 11, 16),
        kind: ThreadKind::Daily,
        started_at: UtcMs(1),
    });
    let notes = [&conv, &thread].map(|c| {
        let (table, key) = c.row().unwrap();
        LoadNote {
            table,
            key,
            reason: "x",
        }
    });
    let mut s = state_with_unknown(notes.to_vec());
    for change in [conv, thread] {
        let mut tx = Tx::new(&now());
        let err = tx.commit(&mut s, vec![group("Other"), change]).unwrap_err();
        assert!(
            err.0.contains("has a value this build doesn't know"),
            "{}",
            err.0
        );
        assert!(tx.changes.is_empty());
    }
    assert_eq!(s.groups().count(), 0);
}

fn linked() -> State {
    let mut s = state_with_unknown(vec![]);
    handle(
        &mut s,
        Input::Tmux(TmuxIn::Connected {
            conn: 1,
            generation: Generation {
                pid: 10,
                start: 1000,
            },
            version: "3.5a".into(),
            ctl: ClientName("client-9".into()),
            socket: "moa".into(),
        }),
        now(),
    );
    s
}

/// A yes's terminal close starts only after its answer is saved: with the commit refused, or
/// the op's answer `Err`, none starts and nothing is said. (A saved one with no record to
/// close logs that it didn't close: it ran.)
#[test]
fn tx_closes_follow_the_commit() {
    let logs = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::Log(_))).count();
    let mut s = linked();
    s.refuse_writes = Some(RefuseWrites {
        until: UtcMs(2_000_000),
        reason: "disk full".into(),
    });
    let mut tx = Tx::new(&now());
    tx.close_terminal(TermId(1));
    assert!(tx.commit(&mut s, vec![group("A")]).is_err());
    let fx = post_commit(&mut s, tx);
    assert!(sends(&fx).is_empty() && logs(&fx) == 0, "{fx:?}");
    s.refuse_writes = None;

    let mut tx = Tx::new(&now());
    tx.close_terminal(TermId(1));
    let fx = finish_op(&mut s, tx, ConnId(1), ReqId(1), Err(OpError("no".into())));
    assert!(sends(&fx).is_empty() && logs(&fx) == 0, "{fx:?}");

    let mut tx = Tx::new(&now());
    tx.close_terminal(TermId(1));
    tx.commit(&mut s, vec![group("B")]).unwrap();
    let fx = post_commit(&mut s, tx);
    assert_eq!(logs(&fx), 1, "{fx:?}");
}

fn kill() -> Cmd {
    Cmd::new("kill-pane").args(["-t", "%3"])
}

fn sends(fx: &[Effect]) -> Vec<&Effect> {
    fx.iter()
        .filter(|e| matches!(e, Effect::Tmux { .. }))
        .collect()
}

fn done() -> Done {
    Done {
        text: String::new(),
        data: serde_json::Value::Null,
    }
}

/// R15: a plain op's tmux commands go out after its `Persist` and `Publish`, untokened on
/// the link's connection, and only for a change that was saved.
#[test]
fn tx_cmds_follow_the_commit() {
    let mut s = linked();
    let mut tx = Tx::new(&now());
    tx.commit(&mut s, vec![group("A")]).unwrap();
    tx.tmux(kill());
    let fx = finish_op(&mut s, tx, ConnId(1), ReqId(1), Ok(done()));
    check_order(&fx).unwrap();
    match fx.as_slice() {
        [
            Effect::Persist(_),
            Effect::Publish(_),
            Effect::Tmux {
                conn: 1,
                cmds,
                token: None,
            },
            Effect::Reply { .. },
        ] => assert_eq!(cmds, &[kill()]),
        other => panic!("{other:?}"),
    }

    // Writes refused: nothing was saved, so nothing goes out.
    s.refuse_writes = Some(RefuseWrites {
        until: UtcMs(2_000_000),
        reason: "disk full".into(),
    });
    let mut tx = Tx::new(&now());
    assert!(tx.commit(&mut s, vec![group("B")]).is_err());
    tx.cmds.push(kill());
    assert!(sends(&post_commit(&mut s, tx)).is_empty());
    s.refuse_writes = None;

    // An op that returns `Err` says nothing it queued.
    let mut tx = Tx::new(&now());
    tx.cmds.push(kill());
    tx.events.push(CoreEvent::Ui { text: "x".into() });
    let fx = finish_op(&mut s, tx, ConnId(1), ReqId(2), Err(OpError("no".into())));
    assert!(
        matches!(fx.as_slice(), [Effect::Reply { result: Err(_), .. }]),
        "{fx:?}"
    );

    // With the link down they are dropped; the commit still stands.
    let mut s = state_with_unknown(vec![]);
    let mut tx = Tx::new(&now());
    tx.commit(&mut s, vec![group("C")]).unwrap();
    tx.tmux(kill());
    let fx = post_commit(&mut s, tx);
    assert!(sends(&fx).is_empty(), "{fx:?}");
    assert!(matches!(fx[0], Effect::Persist(_)), "{fx:?}");
}

/// A session whose launch is waiting is not put to sleep for a pane the listing doesn't
/// show: its tab may not exist yet. The same binding without a launch waiting is gone.
#[test]
fn a_waiting_launch_keeps_its_session_when_its_pane_is_not_listed() {
    use crate::model::{Lifecycle, PaneBinding};
    use crate::tmux::link::{LaunchKind, Launching};
    let generation = Generation {
        pid: 10,
        start: 1000,
    };
    let session = crate::live::tests::session();
    let id = session.id;
    let mut s = State::new(BrainName::default_brain(), Config::default());
    s.load(Snapshot {
        sessions: vec![session],
        pane_bindings: vec![PaneBinding {
            session_id: id,
            server_pid: generation.pid,
            server_start: generation.start,
            socket: "moa".into(),
            pane_id: "%7".into(),
            pane_pid: 707,
            bound_at: UtcMs(1),
            tracked: true,
        }],
        ..Snapshot::default()
    });
    s.tmux.wait_open(
        id,
        Launching {
            reply: None,
            kind: LaunchKind::Resume,
            focus: false,
            waiters: Vec::new(),
            launched_at: UtcMs(1),
            said: None,
        },
    );
    let mut tx = Tx::new(&now());
    assert_eq!(
        hooks::tabs_gone_from_listing(&mut s, &mut tx, generation),
        (0, true)
    );
    assert!(s.binding(id).is_some());
    assert_eq!(s.session(id).unwrap().lifecycle, Lifecycle::Live);

    s.tmux.forget_open(id);
    let mut tx = Tx::new(&now());
    assert_eq!(
        hooks::tabs_gone_from_listing(&mut s, &mut tx, generation),
        (1, true)
    );
    assert!(s.binding(id).is_none());
    assert_eq!(s.session(id).unwrap().lifecycle, Lifecycle::Ended);
}

/// Writes refused: the listing rule changes nothing and says so (a warn), and a later listing
/// with writes accepted puts the session to sleep.
#[test]
fn a_refused_write_leaves_a_gone_tab_bound_and_warns() {
    use crate::effect::LogLevel;
    use crate::model::{Lifecycle, PaneBinding};
    let generation = Generation {
        pid: 10,
        start: 1000,
    };
    let session = crate::live::tests::session();
    let id = session.id;
    let mut s = State::new(BrainName::default_brain(), Config::default());
    s.load(Snapshot {
        sessions: vec![session],
        pane_bindings: vec![PaneBinding {
            session_id: id,
            server_pid: generation.pid,
            server_start: generation.start,
            socket: "moa".into(),
            pane_id: "%7".into(),
            pane_pid: 707,
            bound_at: UtcMs(1),
            tracked: true,
        }],
        ..Snapshot::default()
    });
    handle(
        &mut s,
        Input::Tmux(TmuxIn::Connected {
            conn: 1,
            generation,
            version: "3.5a".into(),
            ctl: ClientName("client-9".into()),
            socket: "moa".into(),
        }),
        now(),
    );
    s.tmux.set_reconciled();
    s.refuse_writes = Some(RefuseWrites {
        until: UtcMs(2_000_000),
        reason: "disk full".into(),
    });
    let listing = |s: &mut State| {
        handle(
            s,
            Input::Tmux(TmuxIn::Replies {
                conn: 1,
                token: crate::effect::TmuxToken::Refresh,
                results: vec![Ok(vec![]), Ok(vec![]), Ok(vec![]), Ok(vec![])],
            }),
            now(),
        )
    };
    let fx = listing(&mut s);
    assert!(s.binding(id).is_some());
    assert_eq!(s.session(id).unwrap().lifecycle, Lifecycle::Live);
    assert!(
        fx.iter().any(|e| matches!(e, Effect::Log(l)
            if l.level == LogLevel::Warn && l.message.starts_with("tabs gone from the listing were not saved"))),
        "{fx:?}"
    );
    s.refuse_writes = None;
    listing(&mut s);
    assert!(s.binding(id).is_none());
    assert_eq!(s.session(id).unwrap().lifecycle, Lifecycle::Ended);
}
