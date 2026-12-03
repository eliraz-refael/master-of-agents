//! The look block (the coach's spec, section 3): stalled tasks and due looks ride on moa's
//! prompts, at most three a prompt and three new a local day, each once a day, never on their
//! own. Today is Sunday 2026-11-15, noon in New York.

mod common;

use common::central::{
    body_of, commits, fire, moa_at, play, prompts_sent, sent, wake_timer, you_commit, you_row,
};
use common::world::{
    HOUR, LOOK_BLOCK, MIN, SEC, World, event, five_stalled, look_rows, moved, nag, nags, project,
    task, with_tasks,
};
use common::{at, changes};
use jiff::ToSpan;
use moa_core::UtcMs;
use moa_core::central::look::{self, HEADING, LOOK_DAILY, LOOK_MAX, LOOKED_KEY, Looked};
use moa_core::central::opening::BRIEFED_KEY;
use moa_core::central::wire::AcpCmd;
use moa_core::change::Change;
use moa_core::effect::{Effect, Input, RefuseWrites, handle_checked};
use moa_core::model::{
    CLOSED_IGNORED, HistoryKind, Priority, ProjectId, ProjectStatus, SuggestionId,
    SuggestionStatus, TaskBlock, TaskId, TaskStatus, Who,
};
use moa_core::op::{ConnId, Op, ReqId, TaskSet};
use moa_core::state::{CallerInfo, Snapshot, State};
use moa_core::time::start_of_next_day;
use moa_testkit::brain::TypicalBrain;

const GAP: &str = "\n\n---\n\n";

/// The ids of the tasks `l` tells.
fn ids(l: &Looked) -> Vec<i64> {
    l.tasks.iter().map(|t| t.0).collect()
}

/// The tasks `changes` writes a `shown` row for, in order.
fn shown(changes: &[Change]) -> Vec<i64> {
    changes
        .iter()
        .filter_map(|c| match c {
            Change::TaskEvent(e) if e.kind == HistoryKind::Shown => Some(e.task_id.0),
            _ => None,
        })
        .collect()
}

/// The world `rows` leaves, with no terminals and no settings; moa opened the day already.
fn world(rows: impl FnOnce(&TypicalBrain, &mut Snapshot)) -> World {
    let opened = |b: &TypicalBrain, snap: &mut Snapshot| {
        rows(b, snap);
        snap.meta = vec![(BRIEFED_KEY.into(), b.now().local_day.to_string())];
    };
    World::shaped(opened, |_| vec![], "")
}

/// What the store would load once `fxs`' commits reached it, on top of the world `rows`
/// leaves: the rows the look block reads (history, `meta`, cards, tasks, nags).
fn saved(w: &World, rows: fn(&TypicalBrain, &mut Snapshot), fxs: &[&[Effect]]) -> Snapshot {
    let mut snap = w.b.snapshot();
    rows(&w.b, &mut snap);
    for c in fxs.iter().flat_map(|fx| commits(fx)).flatten() {
        match c {
            Change::TaskEvent(e) => {
                snap.task_history.push(e.clone());
                snap.next_ids.task_history = snap.next_ids.task_history.max(e.id + 1);
            }
            Change::Meta { key, value } => {
                snap.meta.retain(|(k, _)| k != key);
                snap.meta.extend(value.clone().map(|v| (key.clone(), v)));
            }
            Change::Suggestion(s) => {
                snap.suggestions.retain(|o| o.id != s.id);
                snap.suggestions.push(s.clone());
            }
            Change::Task(t) => {
                snap.tasks.retain(|o| o.id != t.id);
                snap.tasks.push(t.clone());
            }
            Change::Nag(n) => snap.nags.push(*n),
            _ => {}
        }
    }
    snap
}

/// The daemon starts again at `ms` from what [`saved`] says.
fn restarted(
    w: &World,
    rows: fn(&TypicalBrain, &mut Snapshot),
    fxs: &[&[Effect]],
    ms: i64,
) -> State {
    let snap = saved(w, rows, fxs);
    moa_at(&w.b, "acct-a", "", snap, at(UtcMs(ms))).0
}

/// Task `id`, titled `title`, last moved `days` days before the typical time.
fn stale(w: &TypicalBrain, id: i64, title: &str, days: i64) -> moa_core::model::Task {
    moved(id, title, w.now().wall, days)
}

#[test]
fn the_look_block() {
    let w = world(look_rows);
    let now = w.b.now();
    const { assert!(LOOK_MAX == 3 && LOOK_DAILY == 3) };
    let looked = look::look_now(&w.st, &now);
    assert_eq!(ids(&looked), [12, 31, 40]);
    assert!(looked.projects.is_empty(), "{looked:?}");
    assert_eq!(looked.len(), 3);
    let block = look::block(&w.st, &now, &looked);
    assert!(block.starts_with(HEADING), "{block}");
    assert_eq!(block, LOOK_BLOCK);
    insta::assert_snapshot!(block);
    // The project waits for the next prompt: its line.
    let store = Looked {
        tasks: vec![],
        projects: vec![ProjectId(503)],
    };
    assert_eq!(
        look::block(&w.st, &now, &store),
        format!(
            "{HEADING}\n- project store · look was 11-14 · 1 on you, 1 agent's · hint \"rename?\""
        )
    );
}

#[test]
fn what_counts_as_a_look_item() {
    let w = world(|b, snap| {
        let today = b.now().local_day;
        let yesterday = today.yesterday().unwrap();
        let mut paused = project(601, "shelf");
        paused.status = ProjectStatus::Paused;
        paused.look_at = Some(yesterday);
        let mut later = project(602, "later");
        later.look_at = Some(today.tomorrow().unwrap());
        let mut idea = project(603, "notion");
        idea.status = ProjectStatus::Idea;
        idea.look_at = Some(yesterday);
        snap.projects.extend([paused, later, idea]);
        let mut parent = stale(b, 9, "Parent", 1);
        parent.who = Some(Who::You);
        let mut step = stale(b, 1, "A step", 20);
        step.parent_id = Some(TaskId(9));
        let mut idea = stale(b, 2, "An idea", 20);
        idea.status = TaskStatus::Idea;
        let mut waiting = stale(b, 3, "Waiting on Kite", 20);
        waiting.status = TaskStatus::Waiting;
        let mut shelved = stale(b, 4, "On the shelf", 20);
        shelved.project_id = Some(ProjectId(601));
        let mut held = stale(b, 5, "Held back", 20);
        held.look_at = Some(today.tomorrow().unwrap());
        let recent = stale(b, 6, "Moved lately", 3);
        let mut looks = stale(b, 7, "Look today", 3);
        looks.look_at = Some(today);
        let alone = stale(b, 8, "No project", 20);
        let mut blocked = stale(b, 10, "Blocked", 20);
        blocked.status = TaskStatus::Blocked;
        let mut done = stale(b, 11, "Done", 20);
        done.status = TaskStatus::Done;
        let mut theirs = stale(b, 12, "On Kite", 20);
        theirs.who = Some(Who::Other);
        let tasks = vec![
            parent, step, idea, waiting, shelved, held, recent, looks, alone, blocked, done, theirs,
        ];
        with_tasks(snap, tasks);
    });
    let now = w.b.now();
    let looked = look::look_now(&w.st, &now);
    assert_eq!(ids(&looked), [8, 7]);
    assert!(looked.projects.is_empty(), "{looked:?}");
    let block = look::block(&w.st, &now, &looked);
    assert_eq!(
        block,
        format!(
            "{HEADING}\n- task #8 \"No project\" · stalled 20d\n\
             - task #7 \"Look today\" · look was 11-15 · moved 3d ago"
        )
    );
}

#[test]
fn the_order() {
    let you = Some(Who::You);
    // More days stalled first.
    let w = world(|b, snap| {
        let mut a = stale(b, 1, "Ten days", 10);
        a.who = you;
        let mut c = stale(b, 2, "Twelve days", 12);
        c.who = you;
        with_tasks(snap, vec![a, c]);
    });
    assert_eq!(ids(&look::look_now(&w.st, &w.b.now())), [2, 1]);
    // At equal days, on you before an agent's before no one's.
    let w = world(|b, snap| {
        let mut a = stale(b, 1, "An agent's", 10);
        a.who = Some(Who::Agent);
        let mut c = stale(b, 2, "No one's", 10);
        c.priority = Some(Priority::P0);
        let mut d = stale(b, 3, "Yours", 10);
        d.who = you;
        with_tasks(snap, vec![a, c, d]);
    });
    assert_eq!(ids(&look::look_now(&w.st, &w.b.now())), [3, 1, 2]);
    // At equal days and `who`, the best priority first, then none, then the id.
    let w = world(|b, snap| {
        let mut tasks = Vec::new();
        for (id, p) in [(1, Some(Priority::P2)), (2, None), (3, Some(Priority::P1))] {
            let mut t = stale(b, id, "Yours", 10);
            t.who = you;
            t.priority = p;
            tasks.push(t);
        }
        with_tasks(snap, tasks);
    });
    assert_eq!(ids(&look::look_now(&w.st, &w.b.now())), [3, 1, 2]);
    // Projects come after every task, the oldest look first.
    let w = world(|b, snap| {
        let today = b.now().local_day;
        let mut p = project(701, "older");
        p.look_at = Some(today.checked_add((-3).days()).unwrap());
        let mut q = project(702, "newer");
        q.look_at = Some(today.yesterday().unwrap());
        snap.projects.extend([q, p]);
        let mut t = stale(b, 1, "Fresh look", 0);
        t.look_at = Some(today);
        with_tasks(snap, vec![t]);
    });
    let looked = look::look_now(&w.st, &w.b.now());
    assert_eq!(
        looked,
        Looked {
            tasks: vec![TaskId(1)],
            projects: vec![ProjectId(701), ProjectId(702)],
        }
    );
}

#[test]
fn three_a_prompt_and_three_a_day() {
    let mut w = world(five_stalled);
    let today = w.today();
    let fx = w.wake(w.t(MIN));
    let text = sent(&fx);
    assert!(text.contains(HEADING), "{text}");
    assert!(
        text.contains("- task #3 \"Chore 3\" · stalled 18d"),
        "{text}"
    );
    assert!(!text.contains("#4"), "{text}");
    assert_eq!(shown(you_commit(&fx)), [1, 2, 3]);
    assert_eq!(body_of(you_row(&fx))["looks"], 3);
    // The same day: #4 and #5 are untold, but the day is full.
    let fx = w.wake(w.t(10 * MIN));
    let text = sent(&fx);
    assert!(!text.contains(HEADING), "{text}");
    assert!(shown(you_commit(&fx)).is_empty());
    assert!(body_of(you_row(&fx)).get("looks").is_none());
    assert!(look::look_now(&w.st, &at(UtcMs(w.t(11 * MIN)))).is_empty());
    // moa gives #2 and #3 their next look.
    let next = today.checked_add(5.days()).unwrap().to_string();
    for id in [2, 3] {
        let op = Op::TaskSet(TaskSet {
            id,
            look: Some(next.clone()),
            ..TaskSet::default()
        });
        w.op_from(w.t(12 * MIN), CallerInfo::default(), op);
    }
    // The next local day: the two left, and #1 again: once a day, not once ever.
    let tomorrow = start_of_next_day(today, &common::tz()).0 + HOUR;
    let fx = w.wake(tomorrow);
    let text = sent(&fx);
    assert!(
        text.contains("- task #1 \"Chore 1\" · stalled 21d"),
        "{text}"
    );
    assert_eq!(shown(you_commit(&fx)), [1, 4, 5]);
    assert_eq!(body_of(you_row(&fx))["looks"], 3);
}

#[test]
fn a_restart_doesnt_repeat_looks() {
    // The day's three told, then a restart: none comes again that day.
    let mut w = world(five_stalled);
    let fx = w.wake(w.t(MIN));
    assert_eq!(shown(you_commit(&fx)), [1, 2, 3]);
    let later = w.t(HOUR);
    let st = restarted(&w, five_stalled, &[&fx], later);
    assert!(look::look_now(&st, &at(UtcMs(later))).is_empty());
    // A project told before the restart isn't told again that day either: `moa.looked`
    // says so, though the day has room.
    fn rows(b: &TypicalBrain, snap: &mut Snapshot) {
        let today = b.now().local_day;
        let mut p = project(801, "garden");
        p.look_at = Some(today.yesterday().unwrap());
        snap.projects.push(p);
        let t = moved(1, "Chore 1", b.now().wall, 9);
        with_tasks(snap, vec![t]);
    }
    let mut w = world(rows);
    let fx = w.wake(w.t(MIN));
    let text = sent(&fx);
    assert!(text.contains("- project garden · look was 11-14"), "{text}");
    let looked = Change::Meta {
        key: LOOKED_KEY.into(),
        value: Some("2026-11-15 801".into()),
    };
    assert!(you_commit(&fx).contains(&looked), "{:?}", you_commit(&fx));
    let later = w.t(HOUR);
    let st = restarted(&w, rows, &[&fx], later);
    assert_eq!(st.meta(LOOKED_KEY), Some("2026-11-15 801"));
    assert!(look::look_now(&st, &at(UtcMs(later))).is_empty());
    // Without it, the project would be told again.
    let mut snap = saved(&w, rows, &[&fx]);
    snap.meta.retain(|(k, _)| k != LOOKED_KEY);
    let st = moa_at(&w.b, "acct-a", "", snap, at(UtcMs(later))).0;
    assert_eq!(
        look::look_now(&st, &at(UtcMs(later))).projects,
        [ProjectId(801)]
    );
    // The next day it is told again.
    let tomorrow = start_of_next_day(w.today(), &common::tz()).0 + HOUR;
    let st = restarted(&w, rows, &[&fx], tomorrow);
    let looked = look::look_now(&st, &at(UtcMs(tomorrow)));
    assert_eq!(
        (ids(&looked), looked.projects),
        (vec![1], vec![ProjectId(801)])
    );
}

#[test]
fn your_prompt_carries_the_look_block() {
    let mut w = world(look_rows);
    let fx = w.prompt(w.t(MIN), "hi");
    assert_eq!(sent(&fx), format!("{LOOK_BLOCK}{GAP}hi"));
    let body = body_of(you_row(&fx));
    assert_eq!(body["text"], "hi");
    assert_eq!(body["carried"].as_str(), Some(LOOK_BLOCK));
    assert_eq!(body["looks"], 3);
    assert_eq!(shown(you_commit(&fx)), [12, 31, 40]);
    // An ask's prompt never carries it.
    let mut w = world(look_rows);
    let caller = CallerInfo {
        moa_session: Some(w.session.0.clone()),
        ..CallerInfo::default()
    };
    let ask = Op::Ask {
        to: "moa".into(),
        text: "Is the domain renewed?".into(),
        timeout_s: 540,
    };
    let fx = w.op_from(w.t(MIN), caller, ask);
    let text = sent(&fx);
    assert!(text.contains("Is the domain renewed?"), "{text}");
    assert!(!text.contains(HEADING), "{text}");
    assert!(body_of(you_row(&fx)).get("looks").is_none());
    assert!(shown(you_commit(&fx)).is_empty());
    assert_eq!(look::look_now(&w.st, &w.b.now()).len(), 3);
}

/// U18: looks never wake moa; they ride on a prompt that goes anyway.
#[test]
fn looks_never_wake_moa() {
    let mut w = world(look_rows);
    assert!(
        !matches!(wake_timer(&w.start), Some(Some(_))),
        "{:?}",
        w.start
    );
    assert_eq!(w.st.central().wake_armed, None);
    // The timer fires all the same: nothing goes.
    let ms = w.t(HOUR);
    let fx = fire(&mut w.st, ms);
    assert!(prompts_sent(&fx).is_empty(), "{fx:?}");
    let saved: Vec<Change> = changes(&fx).into_iter().cloned().collect();
    assert!(shown(&saved).is_empty(), "{saved:?}");
    assert_eq!(look::look_now(&w.st, &at(UtcMs(ms))).len(), 3);
}

/// U18, at the prompt itself: a wake-up under way whose report it may no longer carry
/// (`/auto` turned off while moa's agent starts) reaches its commit with looks and something
/// due, and no report or yes. It saves and sends nothing; the looks and what's due wait.
#[test]
fn a_wake_with_only_looks_and_due_sends_nothing() {
    let mut w = world(|b, snap| {
        look_rows(b, snap);
        let today = b.now().local_day;
        snap.tasks
            .push(task(60, "Merge PR #3", TaskStatus::Todo, today, Some(0)));
    });
    let ms = w.t(MIN);
    w.report(ms);
    let wake = ms + 45 * SEC;
    let fx = fire(&mut w.st, wake);
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Acp(AcpCmd::Start { .. }))),
        "the wake starts moa's agent: {fx:?}"
    );
    let off = Input::Client {
        conn: ConnId(1),
        req: ReqId(900),
        caller: CallerInfo::default(),
        op: Op::ConsoleCommand {
            line: "/auto off".into(),
        },
    };
    handle_checked(&mut w.st, off, at(UtcMs(wake + SEC)));
    let fx = play(&mut w.st, wake + 2 * SEC, fx);
    assert!(prompts_sent(&fx).is_empty(), "{fx:?}");
    let saved: Vec<Change> = changes(&fx).into_iter().cloned().collect();
    assert!(shown(&saved).is_empty(), "{saved:?}");
    assert!(nags(&saved).is_empty(), "{saved:?}");
    assert!(
        common::central::feed_rows(&fx)
            .iter()
            .all(|r| r.kind != "you"),
        "{fx:?}"
    );
    assert_eq!(w.st.reports().count(), 1);
    let now = at(UtcMs(wake + 2 * SEC));
    assert_eq!(look::look_now(&w.st, &now).len(), 3);
    assert!(!w.st.nagged(TaskId(60), w.today(), w.today()));
}

/// Ruling on review: a task told in a look stays out of that day's due block all day, so it
/// isn't raised twice; the next day's due block names it again when the look doesn't.
#[test]
fn a_look_task_stays_out_of_the_due_block_all_day() {
    let mut w = world(|b, snap| {
        let today = b.now().local_day;
        let mut kite = stale(b, 1, "Reply to Kite", 10);
        kite.due = Some(today.checked_add((-2).days()).unwrap());
        let merge = task(4, "Merge PR #3", TaskStatus::Todo, today, Some(0));
        with_tasks(snap, vec![kite, merge]);
    });
    let today = w.today();
    let kite_due = today.checked_add((-2).days()).unwrap();
    // Wake 1: #1 in the look block, #4 in the due block.
    let fx = w.wake(w.t(MIN));
    assert_eq!(shown(you_commit(&fx)), [1]);
    assert_eq!(nags(you_commit(&fx)), [nag(4, today, today)]);
    // Wake 2, the same day: #1 is shown today, so not due again; nothing nags it.
    let fx = w.wake(w.t(10 * MIN));
    let text = sent(&fx);
    assert!(!text.contains("Reply to Kite"), "{text}");
    assert!(!text.contains("Due by tomorrow"), "{text}");
    assert!(nags(you_commit(&fx)).is_empty());
    assert!(!w.st.nagged(TaskId(1), kite_due, today));
    // moa gives #1 its next look; the next day's due block names it again.
    let op = Op::TaskSet(TaskSet {
        id: 1,
        look: Some(today.checked_add(5.days()).unwrap().to_string()),
        ..TaskSet::default()
    });
    w.op_from(w.t(12 * MIN), CallerInfo::default(), op);
    let tomorrow = start_of_next_day(today, &common::tz()).0 + HOUR;
    let fx = w.wake(tomorrow);
    let text = sent(&fx);
    assert!(!text.contains(HEADING), "{text}");
    assert!(
        text.ends_with(
            "Due by tomorrow (end your reply with these lines as they are):\n\
             ⏰ 3 days overdue: Reply to Kite\n\
             ⏰ 1 day overdue: Merge PR #3"
        ),
        "{text}"
    );
    let next = today.tomorrow().unwrap();
    assert_eq!(
        nags(you_commit(&fx)),
        [nag(1, kite_due, next), nag(4, today, next)]
    );
}

/// Review focus 3: a task due and stalled goes in the look block only, and gets no nag; the
/// due block keeps the others, as it was.
#[test]
fn a_look_task_leaves_the_due_block() {
    let mut w = world(|b, snap| {
        let today = b.now().local_day;
        let mut kite = stale(b, 1, "Reply to Kite", 10);
        kite.due = Some(today.checked_add((-2).days()).unwrap());
        let merge = task(4, "Merge PR #3", TaskStatus::Todo, today, Some(0));
        with_tasks(snap, vec![kite, merge]);
    });
    let today = w.today();
    let fx = w.wake(w.t(MIN));
    let text = sent(&fx);
    let due = "Due by tomorrow (end your reply with these lines as they are):\n\
               ⏰ Due today: Merge PR #3";
    let look = format!("{HEADING}\n- task #1 \"Reply to Kite\" · stalled 10d · due 11-13");
    assert!(text.ends_with(&format!("{GAP}{due}{GAP}{look}")), "{text}");
    assert_eq!(nags(you_commit(&fx)), [nag(4, today, today)]);
    assert_eq!(shown(you_commit(&fx)), [1]);
    let body = body_of(you_row(&fx));
    assert_eq!(
        (body["nags"].clone(), body["looks"].clone()),
        (1.into(), 1.into())
    );
    // Not nagged, so a due block can still name it.
    let kite_due = today.checked_add((-2).days()).unwrap();
    assert!(!w.st.nagged(TaskId(1), kite_due, today));
}

#[test]
fn a_look_closes_the_tasks_open_card() {
    let mut w = world(look_rows);
    let fx = w.wake(w.t(MIN));
    let commit = you_commit(&fx);
    let history: Vec<(HistoryKind, Option<String>)> = commit
        .iter()
        .filter_map(|c| match c {
            Change::TaskEvent(e) if e.task_id == TaskId(12) => Some((e.kind, e.detail.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        history,
        [
            (HistoryKind::Shown, None),
            (HistoryKind::Ignored, Some("#5".into()))
        ]
    );
    let card = |id: i64| {
        w.st.suggestions()
            .find(|s| s.id == SuggestionId(id))
            .unwrap()
            .clone()
    };
    let five = card(5);
    assert_eq!(five.status, SuggestionStatus::Closed);
    assert_eq!(five.result.as_deref(), Some(CLOSED_IGNORED));
    assert!(commit.contains(&Change::Suggestion(five)));
    // #13's card stays open.
    assert_eq!(card(6).status, SuggestionStatus::Open);
}

/// Review focus 2: a prompt whose commit is refused saves no `shown` row and closes no card;
/// the next one tells the task.
#[test]
fn a_refused_look_saves_nothing() {
    let mut w = world(look_rows);
    let ms = w.t(MIN);
    w.report(ms);
    let wake = ms + 45 * SEC;
    let fx = fire(&mut w.st, wake);
    // Writes are refused while moa's agent starts for the wake.
    let mut snapshot = saved(&w, look_rows, &[]);
    snapshot.suggestions = w.st.suggestions().cloned().collect();
    snapshot.reports = w.st.reports().cloned().collect();
    snapshot.threads = w.st.threads().cloned().collect();
    snapshot.meta = vec![(BRIEFED_KEY.into(), w.today().to_string())];
    let reload = Input::Reload {
        snapshot: Box::new(snapshot),
        refuse_writes: Some(RefuseWrites {
            until: UtcMs(wake + 10 * MIN),
            reason: "the disk is full".into(),
        }),
    };
    handle_checked(&mut w.st, reload, at(UtcMs(wake)));
    let fx = play(&mut w.st, wake, fx);
    assert!(prompts_sent(&fx).is_empty(), "{fx:?}");
    let saved: Vec<Change> = changes(&fx).into_iter().cloned().collect();
    assert!(shown(&saved).is_empty(), "{saved:?}");
    let five =
        w.st.suggestions()
            .find(|s| s.id == SuggestionId(5))
            .unwrap();
    assert_eq!(five.status, SuggestionStatus::Open);
    assert_eq!(look::look_now(&w.st, &at(UtcMs(wake))).len(), 3);
    // Writes are back: the wake goes, and tells #12.
    let back = wake + 10 * MIN;
    let fx = fire(&mut w.st, back);
    let fx = play(&mut w.st, back, fx);
    assert!(sent(&fx).contains("- task #12 \"Buy the domain\""));
    assert_eq!(shown(you_commit(&fx)), [12, 31, 40]);
}

/// Review focus 4: blocks are never walked: a cycle lists each task's direct block once.
#[test]
fn blocks_cycle_once() {
    let w = world(|b, snap| {
        let tasks = vec![stale(b, 12, "Alpha", 10), stale(b, 13, "Beta", 9)];
        with_tasks(snap, tasks);
        snap.task_blocks = [(12, 13), (13, 12)]
            .into_iter()
            .map(|(t, b)| TaskBlock {
                task_id: TaskId(t),
                blocks_id: TaskId(b),
            })
            .collect();
    });
    let now = w.b.now();
    let block = look::block(&w.st, &now, &look::look_now(&w.st, &now));
    assert_eq!(
        block,
        format!(
            "{HEADING}\n- task #12 \"Alpha\" · stalled 10d · blocks #13 \"Beta\"\n\
             - task #13 \"Beta\" · stalled 9d · blocks #12 \"Alpha\""
        )
    );
}

/// The put-off count: each moment with a `not_now`, `ignored` or `skipped` counts once (a
/// "something else" choice writes `skipped` and `chose` together), and a choice that moved
/// the task ends the run. The history line alone holds too few rows for it.
#[test]
fn put_offs_count_in_a_row() {
    let w = world(|b, snap| {
        with_tasks(snap, vec![stale(b, 12, "Alpha", 30)]);
        let now = b.now().wall;
        let day = |d: i64| UtcMs(now.0 - d * 24 * HOUR);
        let rows = [
            (20, HistoryKind::Chose, Some("do that")),
            (16, HistoryKind::NotNow, None),
            (12, HistoryKind::Shown, None),
            (12, HistoryKind::Ignored, Some("#4")),
            (8, HistoryKind::Skipped, None),
            (8, HistoryKind::Chose, Some("something else")),
            (4, HistoryKind::Shown, None),
            (4, HistoryKind::Carded, Some("#6")),
        ];
        snap.task_history = rows
            .iter()
            .enumerate()
            .map(|(i, (d, kind, detail))| event(i as i64 + 1, 12, day(*d), *kind, *detail))
            .collect();
        snap.next_ids.task_history = rows.len() as i64 + 1;
    });
    let now = w.b.now();
    let block = look::block(&w.st, &now, &look::look_now(&w.st, &now));
    let line = block.lines().nth(1).unwrap();
    assert!(line.ends_with(" · put off 3× in a row"), "{block}");
}

/// What a look item says of its links and its owner: a blocked task that's closed is left
/// out, and a task on someone else says so, since it gets no card.
#[test]
fn a_look_item_says_whats_still_open_and_whose_it_is() {
    let w = world(|b, snap| {
        let mut other = stale(b, 13, "Get the contract signed", 9);
        other.who = Some(Who::Other);
        other.look_at = Some(b.now().local_day);
        let mut done = stale(b, 14, "Set up DNS", 9);
        done.status = TaskStatus::Done;
        let tasks = vec![
            stale(b, 12, "Buy the domain", 10),
            other,
            done,
            stale(b, 15, "HTTPS", 9),
        ];
        with_tasks(snap, tasks);
        snap.task_blocks = [(12, 14), (12, 15)]
            .into_iter()
            .map(|(t, b)| TaskBlock {
                task_id: TaskId(t),
                blocks_id: TaskId(b),
            })
            .collect();
    });
    let now = w.b.now();
    let looked = Looked {
        tasks: vec![TaskId(12), TaskId(13)],
        projects: vec![],
    };
    assert_eq!(
        look::block(&w.st, &now, &looked),
        format!(
            "{HEADING}\n- task #12 \"Buy the domain\" · stalled 10d · blocks #15 \"HTTPS\"\n\
             - task #13 \"Get the contract signed\" · on someone else · look was 11-15 · moved 9d ago"
        )
    );
}
