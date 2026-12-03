//! `task ls|add|set` and `note`, on the typical brain (today is Sunday 2026-11-15, noon in
//! New York).

use jiff::civil::date;
use jiff::tz::TimeZone;
use moa_core::change::Change;
use moa_core::config::BrainName;
use moa_core::effect::{Effect, Input, handle_checked, reply_of};
use moa_core::model::{HistoryKind, Priority, TaskId, TaskStatus, Who};
use moa_core::op::{ConnId, Done, Op, OpError, ReqId, TaskAdd, TaskSet};
use moa_core::state::{CallerInfo, LoadNote, State};
use moa_core::{Now, UtcMs};
use moa_testkit::brain::{TypicalBrain, run};
use moa_testkit::ids::*;

fn typical() -> (TypicalBrain, State) {
    let b = TypicalBrain::new();
    let st = b.state();
    (b, st)
}

fn ok(st: &mut State, op: Op, now: &Now) -> Done {
    run(st, op, now).unwrap()
}

fn err(st: &mut State, op: Op, now: &Now) -> String {
    run(st, op, now).unwrap_err().0
}

fn effects(st: &mut State, op: Op, now: &Now) -> Vec<Effect> {
    handle_checked(
        st,
        Input::Client {
            conn: ConnId(1),
            req: ReqId(1),
            caller: CallerInfo::default(),
            op,
        },
        now.clone(),
    )
}

fn changes(fx: &[Effect]) -> Vec<&Change> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(c) => Some(c.iter()),
            _ => None,
        })
        .flatten()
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

fn persisted(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::Persist(_)))
}

fn h(conv: &str) -> &str {
    &conv[..8]
}

fn s(text: &str) -> Option<String> {
    Some(text.to_string())
}

fn task_add(project: &str, title: &str) -> TaskAdd {
    TaskAdd {
        project: project.into(),
        title: title.into(),
        ..TaskAdd::default()
    }
}

fn task_set(id: i64) -> TaskSet {
    TaskSet {
        id,
        ..TaskSet::default()
    }
}

fn ls(st: &mut State, now: &Now, project: Option<&str>, all: bool) -> String {
    ok(
        st,
        Op::TaskLs {
            project: project.map(Into::into),
            all,
        },
        now,
    )
    .text
}

fn task(st: &State, id: i64) -> moa_core::model::Task {
    st.tasks().find(|t| t.id == TaskId(id)).unwrap().clone()
}

// ---------- ls ----------

#[test]
fn task_ls_matches_the_spike_layout() {
    let (b, mut st) = typical();
    let text = ls(&mut st, &b.now(), None, false);
    assert!(text.starts_with("## -\n"), "{text}");
    assert!(
        text.contains(&format!(
            "## Lantern\n- #1 [todo] Order the dimmer board  (P1, today, who=you, due=2026-11-16, session={})",
            h(S1_WORKING)
        )),
        "{text}"
    );
    insta::assert_snapshot!("task_ls", text);
}

#[test]
fn task_ls_all_keeps_done_and_dropped_and_filters_by_project() {
    let (b, mut st) = typical();
    let now = b.now();
    let all = ls(&mut st, &now, None, true);
    assert!(all.contains("- #2 [done] Draft the wiring diagram  (who=agent)"));
    assert!(all.contains("## Driftwood\n- #4 [dropped] Carve the sign"));
    assert!(!ls(&mut st, &now, None, false).contains("Carve the sign"));
    // Exact name, any case.
    let lantern = ls(&mut st, &now, Some("LANTERN"), false);
    assert!(lantern.starts_with("## Lantern\n- #1"), "{lantern}");
    assert!(!lantern.contains("Tidepool") && !lantern.contains("## -"));
    // A part of a name is not a match.
    assert_eq!(ls(&mut st, &now, Some("lant"), false), "no open tasks");
    assert_eq!(ls(&mut st, &now, Some("Driftwood"), false), "no open tasks");
}

#[test]
fn task_ls_data_has_the_rows_and_project_names() {
    let (b, mut st) = typical();
    let d = ok(
        &mut st,
        Op::TaskLs {
            project: None,
            all: false,
        },
        &b.now(),
    )
    .data;
    let rows = d.as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["id"], 5);
    assert!(rows[0]["project"].is_null());
    assert_eq!(rows[1]["id"], 1);
    assert_eq!(rows[1]["project"], "Lantern");
    assert_eq!(rows[1]["due"], "2026-11-16");
}

#[test]
fn today_is_only_shown_for_the_brains_local_day() {
    let (b, mut st) = typical();
    // Task 1 has `today = 2026-11-15`; a day later it isn't today any more.
    let next = Now::at(
        UtcMs(b.now().wall.0 + 24 * 3600 * 1000),
        std::time::Duration::ZERO,
        b.now().tz,
    );
    assert!(!ls(&mut st, &next, None, false).contains("today"));
}

// ---------- add ----------

#[test]
fn task_add_with_relative_due_and_session() {
    let (b, mut st) = typical();
    let now = b.now();
    let fx = effects(
        &mut st,
        Op::TaskAdd(TaskAdd {
            due: s("fri"),
            session: s("dimmer"),
            priority: s("p0"),
            ..task_add("lantern", "Solder the board")
        }),
        &now,
    );
    assert_eq!(
        reply_of(&fx).unwrap().as_ref().unwrap().text,
        "task #6 added"
    );
    let t = task(&st, 6);
    assert_eq!(t.due, Some(date(2026, 11, 20)));
    assert_eq!(t.who, Some(Who::You));
    assert_eq!(t.status, TaskStatus::Todo);
    assert_eq!(t.priority, Some(Priority::P0));
    assert_eq!(t.session_id, Some(st.resolve(h(S1_WORKING)).unwrap()));
    assert_eq!(t.project_id.map(|p| p.0), Some(1));
    assert_eq!((t.created_at, t.updated_at), (now.wall, now.wall));
    assert_eq!((t.today, t.done_at), (None, None));
    assert_eq!(
        activity_texts(&fx),
        ["new task \"Solder the board\" in Lantern"]
    );
}

#[test]
fn task_add_status_defaults_and_done_at() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(
        &mut st,
        Op::TaskAdd(TaskAdd {
            blocked_on: s("parts"),
            ..task_add("Lantern", "A")
        }),
        &now,
    );
    assert_eq!(task(&st, 6).status, TaskStatus::Blocked);
    assert_eq!(task(&st, 6).blocked_on.as_deref(), Some("parts"));
    ok(
        &mut st,
        Op::TaskAdd(TaskAdd {
            blocked_on: s("parts"),
            status: s("waiting"),
            who: s("agent"),
            priority: s(""),
            ..task_add("Lantern", "B")
        }),
        &now,
    );
    let t = task(&st, 7);
    assert_eq!(
        (t.status, t.who, t.priority),
        (TaskStatus::Waiting, Some(Who::Agent), None)
    );
    ok(
        &mut st,
        Op::TaskAdd(TaskAdd {
            status: s("done"),
            today: true,
            ..task_add("Lantern", "C")
        }),
        &now,
    );
    let t = task(&st, 8);
    assert_eq!(t.done_at, Some(now.wall));
    assert_eq!(t.today, Some(date(2026, 11, 15)));
}

#[test]
fn task_add_refusals() {
    let (b, mut st) = typical();
    let now = b.now();
    let ambiguous = st.resolve("lantern").unwrap_err().0;
    let cases: Vec<(TaskAdd, String)> = vec![
        (
            task_add("nope", "x"),
            "no project 'nope' (moactl project NAME to check)".into(),
        ),
        (task_add("Lantern", ""), "a task needs a title".into()),
        (task_add("Lantern", "   "), "a task needs a title".into()),
        (
            TaskAdd {
                status: s("someday"),
                ..task_add("Lantern", "x")
            },
            "--status: 'someday' isn't one of idea, todo, active, waiting, blocked, done, dropped"
                .into(),
        ),
        (
            TaskAdd {
                due: s("next week"),
                ..task_add("Lantern", "x")
            },
            "--due: 'next week' isn't YYYY-MM-DD, today, tomorrow, +N or a weekday (fri, friday)"
                .into(),
        ),
        (
            TaskAdd {
                session: s("lantern"),
                ..task_add("Lantern", "x")
            },
            ambiguous,
        ),
        (
            TaskAdd {
                session: s("   "),
                ..task_add("Lantern", "x")
            },
            "a session name can't be empty".into(),
        ),
        (
            TaskAdd {
                who: s("robot"),
                ..task_add("Lantern", "x")
            },
            "--who: 'robot' isn't one of you, agent, other".into(),
        ),
        (
            TaskAdd {
                priority: s("p9"),
                ..task_add("Lantern", "x")
            },
            "--priority: 'p9' isn't one of p0, p1, p2 (or empty for none)".into(),
        ),
    ];
    for (a, want) in cases {
        let fx = effects(&mut st, Op::TaskAdd(a.clone()), &now);
        assert_eq!(
            reply_of(&fx).unwrap().as_ref().unwrap_err().0,
            want,
            "{a:?}"
        );
        assert!(!persisted(&fx), "{a:?}");
    }
    assert_eq!(st.tasks().count(), 5);
}

#[test]
fn due_words_are_not_case_sensitive() {
    let (b, mut st) = typical();
    ok(
        &mut st,
        Op::TaskAdd(TaskAdd {
            due: s("TOMORROW"),
            ..task_add("Lantern", "x")
        }),
        &b.now(),
    );
    assert_eq!(task(&st, 6).due, Some(date(2026, 11, 16)));
}

#[test]
fn due_today_at_half_past_eleven_is_today() {
    let (b, mut st) = typical();
    // 04:30 UTC on the 16th is 23:30 on the 15th in New York.
    let at: jiff::Timestamp = "2026-11-16T04:30:00Z".parse().unwrap();
    let now = Now::at(
        UtcMs(at.as_millisecond()),
        std::time::Duration::ZERO,
        TimeZone::posix(moa_testkit::brain::TYPICAL_TZ).unwrap(),
    );
    assert_eq!(now.local_day, date(2026, 11, 15));
    ok(
        &mut st,
        Op::TaskAdd(TaskAdd {
            due: s("today"),
            today: true,
            ..task_add("Lantern", "Late")
        }),
        &now,
    );
    let t = task(&st, 6);
    assert_eq!(t.due, Some(date(2026, 11, 15)));
    assert_eq!(t.today, Some(date(2026, 11, 15)));
    drop(b);
}

// ---------- set ----------

#[test]
fn task_set_fields_and_clears() {
    let (b, mut st) = typical();
    let now = b.now();
    assert_eq!(task(&st, 1).due, Some(date(2026, 11, 16)));
    assert_eq!(task(&st, 1).priority, Some(Priority::P1));
    let d = ok(
        &mut st,
        Op::TaskSet(TaskSet {
            due: s(""),
            priority: s(""),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(d.text, "ok");
    assert_eq!((task(&st, 1).due, task(&st, 1).priority), (None, None));
    assert_eq!(task(&st, 1).updated_at, now.wall);

    let fx = effects(
        &mut st,
        Op::TaskSet(TaskSet {
            status: s("done"),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(
        activity_texts(&fx),
        ["task \"Order the dimmer board\": todo → done"]
    );
    assert_eq!(task(&st, 1).done_at, Some(now.wall));

    let fx = effects(
        &mut st,
        Op::TaskSet(TaskSet {
            status: s("active"),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(
        activity_texts(&fx),
        ["task \"Order the dimmer board\": done → active"]
    );
    assert_eq!(task(&st, 1).done_at, None);

    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            blocked_on: s("parts"),
            ..task_set(1)
        }),
        &now,
    );
    let t = task(&st, 1);
    assert_eq!(
        (t.status, t.blocked_on.as_deref()),
        (TaskStatus::Blocked, Some("parts"))
    );
    // An explicit status wins over the blocked default; "" clears the reason.
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            blocked_on: s("more parts"),
            status: s("waiting"),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(task(&st, 1).status, TaskStatus::Waiting);
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            blocked_on: s(""),
            session: s(""),
            note: s("n"),
            who: s("other"),
            ..task_set(1)
        }),
        &now,
    );
    let t = task(&st, 1);
    assert_eq!(
        (t.blocked_on, t.session_id, t.who),
        (None, None, Some(Who::Other))
    );
    assert_eq!(t.note.as_deref(), Some("n"));
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            note: s(""),
            session: s("dimmer"),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(task(&st, 1).note, None);
    assert_eq!(
        task(&st, 1).session_id,
        Some(st.resolve(h(S1_WORKING)).unwrap())
    );
}

#[test]
fn task_set_validates_every_value_before_applying_any() {
    let (b, mut st) = typical();
    let now = b.now();
    for (a, want) in [
        (
            TaskSet {
                status: s("someday"),
                title: s("New"),
                ..task_set(1)
            },
            "--status: 'someday' isn't one of idea, todo, active, waiting, blocked, done, dropped",
        ),
        (
            TaskSet {
                priority: s("high"),
                title: s("New"),
                ..task_set(1)
            },
            "--priority: 'high' isn't one of p0, p1, p2 (or empty for none)",
        ),
        (
            TaskSet {
                due: s("soon"),
                title: s("New"),
                ..task_set(1)
            },
            "--due: 'soon' isn't YYYY-MM-DD, today, tomorrow, +N or a weekday (fri, friday)",
        ),
    ] {
        let fx = effects(&mut st, Op::TaskSet(a), &now);
        assert_eq!(reply_of(&fx).unwrap().as_ref().unwrap_err().0, want);
        assert!(!persisted(&fx));
    }
    assert_eq!(task(&st, 1).title, "Order the dimmer board");
}

#[test]
fn task_set_title_and_today_wording() {
    let (b, mut st) = typical();
    let now = b.now();
    let fx = effects(
        &mut st,
        Op::TaskSet(TaskSet {
            title: s("Survey again"),
            today: true,
            ..task_set(3)
        }),
        &now,
    );
    assert_eq!(activity_texts(&fx), ["added to today: \"Survey again\""]);
    assert_eq!(task(&st, 3).today, Some(date(2026, 11, 15)));
    // Already today: no second line. A status change names the title as it was before.
    let fx = effects(
        &mut st,
        Op::TaskSet(TaskSet {
            title: s("Survey once more"),
            today: true,
            status: s("active"),
            ..task_set(3)
        }),
        &now,
    );
    assert_eq!(
        activity_texts(&fx),
        ["task \"Survey again\": blocked → active"]
    );
}

#[test]
fn today_wins_over_not_today() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            not_today: true,
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(task(&st, 1).today, None);
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            today: true,
            not_today: true,
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(task(&st, 1).today, Some(date(2026, 11, 15)));
}

#[test]
fn nothing_changed_keeps_updated_at() {
    let (b, mut st) = typical();
    let before = task(&st, 1);
    let fx = effects(
        &mut st,
        Op::TaskSet(TaskSet {
            status: s("todo"),
            ..task_set(1)
        }),
        &b.now(),
    );
    assert!(reply_of(&fx).unwrap().is_ok());
    assert!(!persisted(&fx));
    assert_eq!(task(&st, 1), before);
}

#[test]
fn no_task_and_empty_title() {
    let (b, mut st) = typical();
    let now = b.now();
    assert_eq!(err(&mut st, Op::TaskSet(task_set(99)), &now), "no task #99");
    for t in ["", "  "] {
        assert_eq!(
            err(
                &mut st,
                Op::TaskSet(TaskSet {
                    title: s(t),
                    ..task_set(1)
                }),
                &now
            ),
            "--title can't be empty"
        );
    }
}

#[test]
fn an_empty_who_is_refused_not_ignored() {
    let (b, mut st) = typical();
    let now = b.now();
    let before = task(&st, 1);
    for w in ["", "  "] {
        let set = TaskSet {
            who: s(w),
            status: s("done"),
            ..task_set(1)
        };
        let fx = effects(&mut st, Op::TaskSet(set), &now);
        assert_eq!(
            reply_of(&fx).unwrap().as_ref().unwrap_err().0,
            "--who can't be empty; a task always has someone on it"
        );
        assert!(!persisted(&fx));
    }
    assert_eq!(task(&st, 1), before);
}

#[test]
fn a_project_name_with_spaces_around_it_still_finds_the_project() {
    let (b, mut st) = typical();
    let now = b.now();
    let text = ok(
        &mut st,
        Op::TaskAdd(task_add("  lantern ", "Trim me")),
        &now,
    )
    .text;
    let id: i64 = text
        .strip_prefix("task #")
        .and_then(|t| t.strip_suffix(" added"))
        .unwrap()
        .parse()
        .unwrap();
    let lantern = st.projects().find(|p| p.name == "Lantern").unwrap().id;
    assert_eq!(task(&st, id).project_id, Some(lantern));
    assert_eq!(
        ok(&mut st, note_op("n", Some(" Lantern "), None), &now).text,
        "noted"
    );
}

#[test]
fn a_task_with_an_unknown_value_is_not_edited() {
    let b = TypicalBrain::new();
    let mut snapshot = b.snapshot();
    snapshot.unknown.push(LoadNote {
        table: "tasks",
        key: "#3".into(),
        reason: "x",
    });
    let mut st = State::new(BrainName::default_brain(), b.config());
    handle_checked(&mut st, Input::Startup(Box::new(snapshot)), b.now());
    let fx = effects(
        &mut st,
        Op::TaskSet(TaskSet {
            status: s("done"),
            ..task_set(3)
        }),
        &b.now(),
    );
    let e: &Result<Done, OpError> = reply_of(&fx).unwrap();
    insta::assert_snapshot!("unknown_task", e.as_ref().unwrap_err().0);
    assert!(!persisted(&fx));
    assert_eq!(task(&st, 3).status, TaskStatus::Blocked);
}

// ---------- steps and last movement ----------

fn step_under(parent: i64, project: &str, title: &str) -> Op {
    Op::TaskAdd(TaskAdd {
        under: Some(TaskId(parent)),
        ..task_add(project, title)
    })
}

fn status_op(id: i64, status: &str) -> Op {
    Op::TaskSet(TaskSet {
        status: s(status),
        ..task_set(id)
    })
}

/// Task `id`'s history rows, oldest first.
fn history(st: &State, id: i64) -> Vec<(HistoryKind, Option<String>)> {
    let mut rows: Vec<_> = st
        .history_of(TaskId(id), 100)
        .into_iter()
        .map(|e| (e.kind, e.detail.clone()))
        .collect();
    rows.reverse();
    rows
}

/// `now`, `minutes` later on the same local day.
fn later(now: &Now, minutes: i64) -> Now {
    let mut n = now.clone();
    n.wall = UtcMs(now.wall.0 + minutes * 60_000);
    n
}

fn commits(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Persist(_)))
        .count()
}

#[test]
fn a_step_is_added_under_its_parent() {
    let (b, mut st) = typical();
    let now = b.now();
    let before = task(&st, 1);
    assert_ne!(before.moved_at, now.wall);
    let fx = effects(&mut st, step_under(1, " lantern ", "Find a supplier"), &now);
    assert_eq!(
        reply_of(&fx).unwrap().as_ref().unwrap().text,
        "task #6 added"
    );
    assert_eq!(commits(&fx), 1);
    let step = task(&st, 6);
    assert_eq!(step.parent_id, Some(TaskId(1)));
    assert_eq!(step.project_id, before.project_id);
    assert_eq!(step.moved_at, now.wall);
    let parent = task(&st, 1);
    assert_eq!(parent.moved_at, now.wall);
    assert_eq!(parent.status, before.status);
    assert_eq!(parent.parent_id, None);
    assert_eq!(history(&st, 1), [(HistoryKind::BrokeDown, s("step 6"))]);
    assert!(history(&st, 6).is_empty());
    let steps: Vec<TaskId> = st.steps_of(TaskId(1)).iter().map(|t| t.id).collect();
    assert_eq!(steps, [TaskId(6)]);
}

#[test]
fn a_step_under_a_step_is_refused() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, step_under(1, "Lantern", "Find a supplier"), &now);
    let fx = effects(&mut st, step_under(6, "Lantern", "Call them"), &now);
    let e = reply_of(&fx).unwrap().as_ref().unwrap_err().0.clone();
    assert!(e.contains("steps are one level deep"), "{e}");
    assert!(!persisted(&fx));
    assert_eq!(st.tasks().count(), 6);
    assert_eq!(history(&st, 1).len(), 1);
    assert!(history(&st, 6).is_empty());
}

#[test]
fn a_step_in_another_project_is_refused() {
    let (b, mut st) = typical();
    let now = b.now();
    let moved = task(&st, 1).moved_at;
    // Task 1 is in Lantern; task 5 has no project.
    for (parent, project) in [(1, "Tidepool"), (5, "Lantern")] {
        let fx = effects(&mut st, step_under(parent, project, "x"), &now);
        let e = reply_of(&fx).unwrap().as_ref().unwrap_err().0.clone();
        assert!(e.contains("a step stays in its parent's project"), "{e}");
        assert!(!persisted(&fx));
    }
    // A parent that isn't there, or is closed (2 is done, 4 dropped), is refused too.
    for (parent, project) in [(99, "Lantern"), (2, "Lantern"), (4, "Driftwood")] {
        let fx = effects(&mut st, step_under(parent, project, "x"), &now);
        assert!(reply_of(&fx).unwrap().is_err(), "#{parent}");
        assert!(!persisted(&fx), "#{parent}");
    }
    assert_eq!(
        err(&mut st, step_under(99, "Lantern", "x"), &now),
        "no task #99"
    );
    assert_eq!(st.tasks().count(), 5);
    assert_eq!(task(&st, 1).moved_at, moved);
    assert!(history(&st, 1).is_empty());
}

#[test]
fn the_last_step_done_closes_the_parent() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, step_under(1, "Lantern", "Find a supplier"), &now);
    ok(&mut st, step_under(1, "Lantern", "Pay"), &now);
    ok(&mut st, status_op(6, "dropped"), &later(&now, 1));
    assert_eq!(task(&st, 1).status, TaskStatus::Todo);
    assert_eq!(task(&st, 1).moved_at, now.wall);

    let then = later(&now, 2);
    let fx = effects(&mut st, status_op(7, "done"), &then);
    assert!(reply_of(&fx).unwrap().is_ok());
    // The parent closes in the same commit as its last step.
    assert_eq!(commits(&fx), 1);
    let parent = task(&st, 1);
    assert_eq!(parent.status, TaskStatus::Done);
    assert_eq!(parent.done_at, Some(then.wall));
    assert_eq!(parent.moved_at, then.wall);
    let step = task(&st, 7);
    assert_eq!(
        (step.status, step.done_at),
        (TaskStatus::Done, Some(then.wall))
    );
    assert_eq!(step.moved_at, then.wall);
    // The parent's close is written as a hand `set` writes it.
    assert_eq!(
        activity_texts(&fx),
        [
            "task \"Pay\": todo → done",
            "task \"Order the dimmer board\": todo → done"
        ]
    );
}

#[test]
fn all_steps_dropped_leaves_the_parent_open() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, step_under(1, "Lantern", "Find a supplier"), &now);
    ok(&mut st, step_under(1, "Lantern", "Pay"), &now);
    ok(&mut st, status_op(6, "dropped"), &later(&now, 1));
    ok(&mut st, status_op(7, "dropped"), &later(&now, 2));
    let parent = task(&st, 1);
    assert_eq!((parent.status, parent.done_at), (TaskStatus::Todo, None));
    assert_eq!(parent.moved_at, now.wall);
}

#[test]
fn closing_a_parent_drops_its_open_steps() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, step_under(1, "Lantern", "Find a supplier"), &now);
    ok(&mut st, step_under(1, "Lantern", "Pay"), &now);
    ok(&mut st, step_under(1, "Lantern", "Unpack"), &now);
    ok(&mut st, status_op(6, "done"), &now);
    // One step done and two open: the parent stays open.
    assert_eq!(task(&st, 1).status, TaskStatus::Todo);

    let then = later(&now, 5);
    let fx = effects(&mut st, status_op(1, "done"), &then);
    assert!(reply_of(&fx).unwrap().is_ok());
    assert_eq!(commits(&fx), 1);
    assert_eq!(task(&st, 1).status, TaskStatus::Done);
    assert_eq!(
        activity_texts(&fx),
        [
            "task \"Order the dimmer board\": todo → done",
            "task \"Pay\": todo → dropped",
            "task \"Unpack\": todo → dropped"
        ]
    );
    // The done step stays done, as it was.
    let done = task(&st, 6);
    assert_eq!(
        (done.status, done.done_at),
        (TaskStatus::Done, Some(now.wall))
    );
    assert_eq!(done.moved_at, now.wall);
    for id in [7, 8] {
        let t = task(&st, id);
        assert_eq!(t.status, TaskStatus::Dropped, "#{id}");
        // As a step dropped by hand: no `done_at`.
        assert_eq!((t.done_at, t.moved_at), (None, then.wall), "#{id}");
        // Dropped along with the parent, not pruned on their own.
        assert!(history(&st, id).is_empty(), "#{id}");
    }

    // A parent dropped drops its open steps too.
    ok(
        &mut st,
        Op::TaskAdd(task_add("Lantern", "Paint the case")),
        &now,
    );
    ok(&mut st, step_under(9, "Lantern", "Buy paint"), &now);
    ok(&mut st, status_op(9, "dropped"), &then);
    assert_eq!(task(&st, 10).status, TaskStatus::Dropped);
    assert_eq!(history(&st, 9).last(), Some(&(HistoryKind::Pruned, None)));
    assert!(history(&st, 10).is_empty());
}

#[test]
fn reopening_a_step_reopens_its_closed_parent() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, step_under(1, "Lantern", "Find a supplier"), &now);
    ok(&mut st, step_under(1, "Lantern", "Pay"), &now);
    ok(&mut st, status_op(6, "done"), &now);
    ok(&mut st, status_op(7, "done"), &now);
    assert_eq!(task(&st, 1).status, TaskStatus::Done);

    let then = later(&now, 3);
    let fx = effects(&mut st, status_op(7, "active"), &then);
    assert!(reply_of(&fx).unwrap().is_ok());
    assert_eq!(commits(&fx), 1);
    let parent = task(&st, 1);
    assert_eq!(parent.status, TaskStatus::Todo);
    assert_eq!((parent.done_at, parent.moved_at), (None, then.wall));
    assert_eq!(
        activity_texts(&fx),
        [
            "task \"Pay\": done → active",
            "task \"Order the dimmer board\": done → todo"
        ]
    );

    // A dropped parent reopens too, from a step it dropped.
    ok(
        &mut st,
        Op::TaskAdd(task_add("Lantern", "Paint the case")),
        &now,
    );
    ok(&mut st, step_under(8, "Lantern", "Buy paint"), &now);
    ok(&mut st, status_op(8, "dropped"), &now);
    assert_eq!(task(&st, 9).status, TaskStatus::Dropped);
    let fx = effects(&mut st, status_op(9, "todo"), &then);
    assert_eq!(commits(&fx), 1);
    let parent = task(&st, 8);
    assert_eq!(parent.status, TaskStatus::Todo);
    assert_eq!((parent.done_at, parent.moved_at), (None, then.wall));
    assert_eq!(
        activity_texts(&fx),
        [
            "task \"Buy paint\": dropped → todo",
            "task \"Paint the case\": dropped → todo"
        ]
    );

    // A step reopened under an open parent leaves it alone.
    let before = task(&st, 1);
    let fx = effects(&mut st, status_op(6, "active"), &later(&now, 4));
    assert_eq!(task(&st, 1), before);
    assert_eq!(
        activity_texts(&fx),
        ["task \"Find a supplier\": done → active"]
    );
}

#[test]
fn adding_a_done_step_can_close_the_parent() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, step_under(1, "Lantern", "Find a supplier"), &now);
    ok(&mut st, status_op(6, "dropped"), &now);
    // A dropped step added beside a dropped one: nothing is done, the parent stays open.
    ok(
        &mut st,
        Op::TaskAdd(TaskAdd {
            status: s("dropped"),
            ..TaskAdd {
                under: Some(TaskId(1)),
                ..task_add("Lantern", "Ask around")
            }
        }),
        &now,
    );
    assert_eq!(task(&st, 1).status, TaskStatus::Todo);

    let then = later(&now, 2);
    let fx = effects(
        &mut st,
        Op::TaskAdd(TaskAdd {
            status: s("done"),
            ..TaskAdd {
                under: Some(TaskId(1)),
                ..task_add("Lantern", "Bought one")
            }
        }),
        &then,
    );
    assert!(reply_of(&fx).unwrap().is_ok());
    assert_eq!(commits(&fx), 1);
    let parent = task(&st, 1);
    assert_eq!(parent.status, TaskStatus::Done);
    assert_eq!(
        (parent.done_at, parent.moved_at),
        (Some(then.wall), then.wall)
    );
    assert_eq!(
        activity_texts(&fx),
        [
            "new task \"Bought one\" in Lantern",
            "task \"Order the dimmer board\": todo → done"
        ]
    );
    assert_eq!(
        history(&st, 1).last(),
        Some(&(HistoryKind::BrokeDown, s("step 8")))
    );

    // A done step added beside an open one leaves the parent open.
    ok(
        &mut st,
        Op::TaskAdd(task_add("Lantern", "Paint the case")),
        &now,
    );
    ok(&mut st, step_under(9, "Lantern", "Buy paint"), &now);
    ok(
        &mut st,
        Op::TaskAdd(TaskAdd {
            status: s("done"),
            ..TaskAdd {
                under: Some(TaskId(9)),
                ..task_add("Lantern", "Sand it")
            }
        }),
        &now,
    );
    assert_eq!(task(&st, 9).status, TaskStatus::Todo);
}

#[test]
fn a_closed_to_closed_step_edit_leaves_a_reopened_parent_alone() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, step_under(1, "Lantern", "Find a supplier"), &now);
    ok(&mut st, step_under(1, "Lantern", "Pay"), &now);
    ok(&mut st, status_op(6, "done"), &now);
    ok(&mut st, status_op(7, "done"), &now);
    assert_eq!(task(&st, 1).status, TaskStatus::Done);
    // The user reopens the parent by hand; its steps stay closed.
    ok(&mut st, status_op(1, "todo"), &later(&now, 1));
    assert_eq!(task(&st, 1).status, TaskStatus::Todo);

    let fx = effects(&mut st, status_op(7, "dropped"), &later(&now, 2));
    assert!(reply_of(&fx).unwrap().is_ok());
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            title: s("Pay the supplier"),
            ..task_set(6)
        }),
        &later(&now, 3),
    );
    let parent = task(&st, 1);
    assert_eq!((parent.status, parent.done_at), (TaskStatus::Todo, None));
    assert_eq!(parent.moved_at, later(&now, 1).wall);
    assert_eq!(activity_texts(&fx), ["task \"Pay\": done → dropped"]);
}

#[test]
fn moved_at_moves_only_on_status_title_or_who() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(&mut st, Op::TaskAdd(task_add("Lantern", "Solder")), &now);
    assert_eq!(task(&st, 6).moved_at, now.wall);

    let t1 = later(&now, 1);
    for op in [
        TaskSet {
            priority: s("p0"),
            ..task_set(6)
        },
        TaskSet {
            today: true,
            ..task_set(6)
        },
        TaskSet {
            due: s("fri"),
            ..task_set(6)
        },
        TaskSet {
            note: s("use the fine tip"),
            ..task_set(6)
        },
    ] {
        ok(&mut st, Op::TaskSet(op), &t1);
    }
    let t = task(&st, 6);
    assert_eq!(t.updated_at, t1.wall);
    assert_eq!(t.moved_at, now.wall);

    let t2 = later(&now, 2);
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            title: s("Solder the board"),
            ..task_set(6)
        }),
        &t2,
    );
    assert_eq!(task(&st, 6).moved_at, t2.wall);

    let t3 = later(&now, 3);
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            who: s("agent"),
            ..task_set(6)
        }),
        &t3,
    );
    assert_eq!(task(&st, 6).moved_at, t3.wall);

    let t4 = later(&now, 4);
    ok(&mut st, status_op(6, "active"), &t4);
    assert_eq!(task(&st, 6).moved_at, t4.wall);

    // The same title, who and status again move nothing.
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            title: s("Solder the board"),
            who: s("agent"),
            status: s("active"),
            ..task_set(6)
        }),
        &later(&now, 5),
    );
    assert_eq!(task(&st, 6).moved_at, t4.wall);
}

#[test]
fn dropping_a_task_writes_pruned() {
    let (b, mut st) = typical();
    let now = b.now();
    let fx = effects(&mut st, status_op(1, "dropped"), &now);
    assert_eq!(commits(&fx), 1);
    assert_eq!(history(&st, 1), [(HistoryKind::Pruned, None)]);
    // Done isn't pruned, and a task already dropped isn't pruned again.
    ok(&mut st, status_op(3, "done"), &now);
    assert!(history(&st, 3).is_empty());
    ok(&mut st, status_op(4, "dropped"), &now);
    assert!(history(&st, 4).is_empty());
}

// ---------- look, blocks, skip, show ----------

/// `now`, `days` whole days of milliseconds earlier, with that moment's local day.
fn ago(now: &Now, days: i64) -> Now {
    Now::at(
        UtcMs(now.wall.0 - days * 86_400_000),
        now.mono,
        now.tz.clone(),
    )
}

fn blocks(st: &State, id: i64) -> Vec<i64> {
    st.blocks_of(TaskId(id)).iter().map(|t| t.0).collect()
}

fn skip(id: i64) -> Op {
    Op::TaskSkip { id }
}

fn show(st: &mut State, id: i64, now: &Now) -> Done {
    ok(st, Op::TaskShow { id }, now)
}

#[test]
fn look_and_blocks_set_and_clear() {
    let (b, mut st) = typical();
    let now = b.now();
    let before = task(&st, 1);
    let then = later(&now, 1);
    let fx = effects(
        &mut st,
        Op::TaskSet(TaskSet {
            look: s("in 3 days"),
            ..task_set(1)
        }),
        &then,
    );
    assert!(reply_of(&fx).unwrap().is_ok());
    let t = task(&st, 1);
    assert_eq!(t.look_at, Some(date(2026, 11, 18)));
    // Bookkeeping: it changes `updated_at`, never `moved_at`.
    assert_eq!((t.updated_at, t.moved_at), (then.wall, before.moved_at));
    assert!(activity_texts(&fx).is_empty());

    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            look: s("fri"),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(task(&st, 1).look_at, Some(date(2026, 11, 20)));
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            look: s(""),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(task(&st, 1).look_at, None);
    assert_eq!(
        err(
            &mut st,
            Op::TaskSet(TaskSet {
                look: s("soon"),
                ..task_set(1)
            }),
            &now
        ),
        "--look: 'soon' isn't YYYY-MM-DD, today, tomorrow, +N, in N days or a weekday (fri, friday)"
    );
    // `--due` takes "in N days" too.
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            due: s("in 2 days"),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(task(&st, 1).due, Some(date(2026, 11, 17)));

    let fx = effects(
        &mut st,
        Op::TaskSet(TaskSet {
            blocks: s("3, 5,3"),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(commits(&fx), 1);
    assert_eq!(blocks(&st, 1), [3, 5]);
    assert!(changes(&fx).iter().any(|c| matches!(
        c,
        Change::Blocks { task_id, blocks } if *task_id == TaskId(1) && blocks == &[TaskId(3), TaskId(5)]
    )));
    // It replaces the set.
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            blocks: s("5"),
            ..task_set(1)
        }),
        &now,
    );
    assert_eq!(blocks(&st, 1), [5]);
    // The same set again writes nothing.
    let fx = effects(
        &mut st,
        Op::TaskSet(TaskSet {
            blocks: s("5"),
            ..task_set(1)
        }),
        &now,
    );
    assert!(changes(&fx).is_empty());
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            blocks: s(""),
            ..task_set(1)
        }),
        &now,
    );
    assert!(blocks(&st, 1).is_empty());
    assert_eq!(task(&st, 1).moved_at, before.moved_at);
}

#[test]
fn blocks_refuses_self_and_unknown_ids_and_applies_nothing() {
    let (b, mut st) = typical();
    let now = b.now();
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            blocks: s("3"),
            ..task_set(1)
        }),
        &now,
    );
    let before = task(&st, 1);
    for (given, want) in [
        ("1,3", "--blocks: a task can't block itself"),
        ("3,99", "--blocks: no task #99"),
        ("3,x", "--blocks: 'x' isn't a task id"),
        ("3,,5", "--blocks: '' isn't a task id"),
    ] {
        let set = TaskSet {
            status: s("done"),
            look: s("fri"),
            blocks: s(given),
            ..task_set(1)
        };
        let fx = effects(&mut st, Op::TaskSet(set), &now);
        assert_eq!(
            reply_of(&fx).unwrap().as_ref().unwrap_err().0,
            want,
            "{given}"
        );
        assert!(!persisted(&fx), "{given}");
        assert_eq!(task(&st, 1), before);
        assert_eq!(blocks(&st, 1), [3]);
    }
    // A bad `--look` stops a good `--blocks` too.
    let set = TaskSet {
        look: s("someday"),
        blocks: s("5"),
        ..task_set(1)
    };
    assert!(!persisted(&effects(&mut st, Op::TaskSet(set), &now)));
    assert_eq!(blocks(&st, 1), [3]);
}

#[test]
fn skip_writes_skipped() {
    let (b, mut st) = typical();
    let now = b.now();
    let before = task(&st, 1);
    let fx = effects(&mut st, skip(1), &now);
    assert_eq!(reply_of(&fx).unwrap().as_ref().unwrap().text, "ok");
    assert_eq!(commits(&fx), 1);
    assert_eq!(history(&st, 1), [(HistoryKind::Skipped, None)]);
    assert_eq!(task(&st, 1), before);
    assert!(activity_texts(&fx).is_empty());
    // Waiting and blocked are open too.
    ok(&mut st, skip(3), &now);
    ok(&mut st, skip(5), &now);
    assert_eq!(history(&st, 5), [(HistoryKind::Skipped, None)]);
}

#[test]
fn skip_refuses_a_closed_task() {
    let (b, mut st) = typical();
    let now = b.now();
    for (id, want) in [
        (2, "task #2 is done; only an open task can be skipped"),
        (4, "task #4 is dropped; only an open task can be skipped"),
        (99, "no task #99"),
    ] {
        let fx = effects(&mut st, skip(id), &now);
        assert_eq!(reply_of(&fx).unwrap().as_ref().unwrap_err().0, want);
        assert!(!persisted(&fx));
    }
    assert!(history(&st, 2).is_empty());
}

#[test]
fn show_lists_steps_blocks_and_history() {
    let (b, mut st) = typical();
    let now = b.now();
    // The last step, added a minute after the first, moves the parent 17 days ago.
    let early = later(&ago(&now, 17), -5);
    ok(&mut st, step_under(1, "Lantern", "Find a supplier"), &early);
    ok(&mut st, step_under(1, "Lantern", "Pay"), &later(&early, 1));
    ok(&mut st, status_op(6, "done"), &later(&early, 2));
    ok(&mut st, Op::TaskAdd(task_add("Lantern", "DNS")), &early);
    ok(&mut st, Op::TaskAdd(task_add("Lantern", "HTTPS")), &early);
    ok(
        &mut st,
        Op::TaskSet(TaskSet {
            look: s("in 3 days"),
            blocks: s("9,8"),
            ..task_set(1)
        }),
        &now,
    );
    ok(&mut st, skip(1), &now);

    let fx = effects(&mut st, Op::TaskShow { id: 1 }, &now);
    assert!(!persisted(&fx));
    let d = reply_of(&fx).unwrap().as_ref().unwrap().clone();
    let lines: Vec<&str> = d.text.lines().collect();
    assert_eq!(
        lines,
        [
            "#1 Order the dimmer board · todo · Lantern · on you · stalled 17d",
            "  blocks: #8 DNS, #9 HTTPS",
            "  look again: 2026-11-18",
            "  steps:",
            "    #6 Find a supplier · done",
            "    #7 Pay · todo",
            "  history (newest first):",
            "    2026-11-15 12:00 skipped",
            "    2026-10-29 12:56 broke_down step 7",
            "    2026-10-29 12:55 broke_down step 6",
        ]
    );
    assert_eq!(d.data["task"]["id"], 1);
    assert_eq!(d.data["task"]["project"], "Lantern");
    assert_eq!(d.data["task"]["look_at"], "2026-11-18");
    assert_eq!(d.data["stalled_days"], 17);
    assert_eq!(
        d.data["blocks"],
        serde_json::json!([{"id": 8, "title": "DNS"}, {"id": 9, "title": "HTTPS"}])
    );
    let steps: Vec<i64> = d.data["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_i64().unwrap())
        .collect();
    assert_eq!(steps, [6, 7]);
    assert_eq!(d.data["steps"][0]["status"], "done");
    let kinds: Vec<&str> = d.data["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["skipped", "broke_down", "broke_down"]);
    assert_eq!(d.data["history"][1]["detail"], "step 7");

    // A bare task: no project, no one on it, nothing to list.
    let bare = show(&mut st, 5, &now);
    assert_eq!(bare.text, "#5 Reply about the lease · waiting");
    assert_eq!(bare.data["stalled_days"], serde_json::Value::Null);
    assert_eq!(bare.data["steps"], serde_json::json!([]));
    assert_eq!(bare.data["blocks"], serde_json::json!([]));
    assert_eq!(bare.data["history"], serde_json::json!([]));

    assert_eq!(err(&mut st, Op::TaskShow { id: 99 }, &now), "no task #99");
}

#[test]
fn show_keeps_the_last_ten_history_rows() {
    let (b, mut st) = typical();
    let now = b.now();
    for i in 0..12 {
        ok(&mut st, skip(1), &later(&now, i));
    }
    let d = show(&mut st, 1, &later(&now, 20));
    let rows: Vec<&str> = d
        .text
        .lines()
        .skip_while(|l| *l != "  history (newest first):")
        .skip(1)
        .collect();
    assert_eq!(rows.len(), 10);
    assert_eq!(rows[0], "    2026-11-15 12:11 skipped");
    assert_eq!(rows[9], "    2026-11-15 12:02 skipped");
    assert_eq!(d.data["history"].as_array().unwrap().len(), 10);
}

#[test]
fn stalled_shows_only_on_an_open_task_on_no_one_else() {
    let (b, mut st) = typical();
    let now = b.now();
    let first =
        |st: &mut State, id: i64| show(st, id, &now).text.lines().next().unwrap().to_string();
    ok(
        &mut st,
        Op::TaskAdd(task_add("Lantern", "Solder")),
        &ago(&now, 7),
    );
    ok(
        &mut st,
        Op::TaskAdd(task_add("Lantern", "Sand")),
        &ago(&now, 6),
    );
    ok(
        &mut st,
        Op::TaskAdd(TaskAdd {
            status: s("waiting"),
            ..task_add("Lantern", "Hear back")
        }),
        &ago(&now, 30),
    );
    ok(
        &mut st,
        Op::TaskAdd(TaskAdd {
            blocked_on: s("a part"),
            ..task_add("Lantern", "Fit the part")
        }),
        &ago(&now, 30),
    );
    ok(
        &mut st,
        Op::TaskAdd(task_add("Lantern", "Ship")),
        &ago(&now, 30),
    );
    ok(&mut st, status_op(10, "done"), &ago(&now, 30));
    assert_eq!(
        first(&mut st, 6),
        "#6 Solder · todo · Lantern · on you · stalled 7d"
    );
    assert_eq!(first(&mut st, 7), "#7 Sand · todo · Lantern · on you");
    assert_eq!(
        first(&mut st, 8),
        "#8 Hear back · waiting · Lantern · on you"
    );
    assert_eq!(
        first(&mut st, 9),
        "#9 Fit the part · blocked · Lantern · on you"
    );
    assert_eq!(first(&mut st, 10), "#10 Ship · done · Lantern · on you");
}

#[test]
fn an_agents_session_seen_lately_keeps_its_task_from_stalling() {
    let b = TypicalBrain::new();
    let now = b.now();
    let dimmer = b.state().resolve(h(S1_WORKING)).unwrap();
    // An agent's task on the "dimmer" session, moved 17 days ago, with the session last seen
    // `seen` days ago.
    let stalled = |seen: i64| {
        let mut snapshot = b.snapshot();
        let session = snapshot.sessions.iter_mut().find(|s| s.id == dimmer);
        session.unwrap().last_seen_at = Some(ago(&now, seen).wall);
        let mut st = State::new(BrainName::default_brain(), b.config());
        handle_checked(&mut st, Input::Startup(Box::new(snapshot)), now.clone());
        ok(
            &mut st,
            Op::TaskAdd(TaskAdd {
                who: s("agent"),
                session: s("dimmer"),
                ..task_add("Lantern", "Solder")
            }),
            &ago(&now, 17),
        );
        show(&mut st, 6, &now).data["stalled_days"].clone()
    };
    assert_eq!(stalled(2), serde_json::Value::Null);
    // A session quiet longer than the task leaves it stalled from its own move.
    assert_eq!(stalled(20), 17);
}

// ---------- notes ----------

fn note_op(text: &str, project: Option<&str>, kind: Option<&str>) -> Op {
    Op::NoteAdd {
        text: text.into(),
        project: project.map(Into::into),
        kind: kind.map(Into::into),
    }
}

#[test]
fn a_note_defaults_to_fact_and_keeps_any_kind() {
    let (b, mut st) = typical();
    let now = b.now();
    let fx = effects(
        &mut st,
        note_op("lamp is 12 V", Some("lantern"), None),
        &now,
    );
    let d = reply_of(&fx).unwrap().as_ref().unwrap();
    assert_eq!(d.text, "noted");
    assert_eq!(d.data["kind"], "fact");
    assert_eq!(d.data["project_id"], 1);
    assert_eq!(activity_texts(&fx), ["noted (fact): lamp is 12 V"]);
    let fx = effects(&mut st, note_op("a thing", None, Some("milestone")), &now);
    assert_eq!(activity_texts(&fx), ["noted (milestone): a thing"]);
    let n = st.notes().last().unwrap();
    assert_eq!((n.kind.0.as_str(), n.project_id), ("milestone", None));
    assert_eq!(n.created_at, now.wall);
    // The activity line keeps 100 characters.
    let long = "x".repeat(150);
    let fx = effects(&mut st, note_op(&long, None, None), &now);
    assert_eq!(
        activity_texts(&fx),
        [format!("noted (fact): {}", "x".repeat(100))]
    );
    assert_eq!(st.notes().last().unwrap().text, long);
}

#[test]
fn note_with_unknown_project_is_kept() {
    let (b, mut st) = typical();
    let fx = effects(
        &mut st,
        note_op("lamp is 12 V", Some("nope"), Some("fact")),
        &b.now(),
    );
    assert_eq!(
        reply_of(&fx).unwrap().as_ref().unwrap().text,
        "noted (no project 'nope'; saved without one)"
    );
    let n = st.notes().last().unwrap();
    assert_eq!((n.text.as_str(), n.project_id), ("lamp is 12 V", None));
    assert_eq!(activity_texts(&fx), ["noted (fact): lamp is 12 V"]);
}

#[test]
fn an_empty_note_is_refused() {
    let (b, mut st) = typical();
    assert_eq!(
        err(&mut st, note_op("  ", None, None), &b.now()),
        "a note needs some text"
    );
    assert_eq!(st.notes().count(), 4);
}
