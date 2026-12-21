//! Where today's plan stands: the `day` topic's one row says whether moa is drafting, a
//! draft is ready, the plan is accepted, the user said no plan today, or there is nothing.

mod common;

use common::at;
use common::central::{Disk, end_turn, hear_at, play, sent, you_row};
use common::tz;
use common::world::{DAY, HOUR, MIN, World, five_due, project, task};
use common::{changes, replies};
use jiff::civil::Date;
use moa_core::UtcMs;
use moa_core::central::channel::Source;
use moa_core::central::opening::BRIEFED_KEY;
use moa_core::central::wire::AcpIn;
use moa_core::change::Change;
use moa_core::day::{DayRow, DayState, PLAN_ASK, ROW_KEY};
use moa_core::effect::{Effect, Input, Publish, TimerKey, handle_checked};
use moa_core::model::HistoryKind;
use moa_core::model::{
    Accepted, DayPlan, Draft, Offer, PlanLine, PlanStatus, ProjectId, Task, TaskId, TaskStatus,
};
use moa_core::op::{ConnId, Done, NoParams, OfferSpec, Op, OpError, PlanLineSpec, ReqId, TaskSet};
use moa_core::publish::Topic;
use moa_core::state::{CallerInfo, State};
use moa_core::time::start_of_next_day;

const ATTACH: &str = "moa:hook client-attached /dev/ttys1";

fn draft() -> Draft {
    Draft {
        lines: vec![PlanLine {
            task: TaskId(1),
            reason: "due soon".into(),
        }],
        spares: vec![],
        offer: None,
        at: UtcMs(5),
    }
}

fn accepted() -> Accepted {
    Accepted {
        drafted: draft(),
        lines: vec![TaskId(1)],
        offer_added: false,
        step: None,
        at: UtcMs(6),
    }
}

fn plan(day: Date, status: PlanStatus, draft: Option<Draft>, a: Option<Accepted>) -> DayPlan {
    DayPlan {
        day,
        status,
        draft,
        accepted: a,
        created_at: UtcMs(1),
        updated_at: UtcMs(2),
    }
}

/// A world whose snapshot holds `plans` (made on its day); moa opened the day, or not.
fn world(plans: impl FnOnce(Date) -> Vec<DayPlan>, opened: bool) -> World {
    let rows = |b: &moa_testkit::brain::TypicalBrain, snap: &mut moa_core::state::Snapshot| {
        let today = b.now().local_day;
        snap.tasks = five_due(today);
        snap.day_plans = plans(today);
        if opened {
            snap.meta.push((BRIEFED_KEY.to_string(), today.to_string()));
        } else {
            let yesterday = today.yesterday().unwrap();
            snap.meta
                .push((BRIEFED_KEY.to_string(), yesterday.to_string()));
        }
    };
    World::shaped(rows, |_| vec![], "")
}

/// The newest `day` row `fx` publishes.
fn day_row(fx: &[Effect]) -> Option<DayRow> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Publish(Publish::Model(m)) => m.topics.get(&Topic::Day),
            _ => None,
        })
        .next_back()
        .map(|rows| serde_json::from_value(rows[ROW_KEY].clone()).unwrap())
}

/// The `day` row as the state last published it.
fn published(st: &State) -> DayRow {
    serde_json::from_value(st.model().topics[&Topic::Day][ROW_KEY].clone()).unwrap()
}

fn row(day: Date, state: DayState, change: bool, plan: Option<DayPlan>) -> DayRow {
    DayRow {
        day,
        state,
        change,
        plan,
    }
}

#[test]
fn with_no_record_the_day_is_no_draft() {
    let w = world(|_| vec![], true);
    let want = row(w.today(), DayState::NoDraft, false, None);
    assert_eq!(day_row(&w.start), Some(want));
}

#[test]
fn a_draft_is_ready_and_an_accepted_plan_says_whether_a_change_waits() {
    let d = |day| plan(day, PlanStatus::Draft, Some(draft()), None);
    let w = world(|t| vec![d(t)], true);
    let want = row(w.today(), DayState::Ready, false, Some(d(w.today())));
    assert_eq!(day_row(&w.start), Some(want));

    let a = |day, draft| plan(day, PlanStatus::Accepted, draft, Some(accepted()));
    let w = world(|t| vec![a(t, None)], true);
    let want = row(
        w.today(),
        DayState::Accepted,
        false,
        Some(a(w.today(), None)),
    );
    assert_eq!(day_row(&w.start), Some(want));

    let w = world(|t| vec![a(t, Some(draft()))], true);
    let want = row(
        w.today(),
        DayState::Accepted,
        true,
        Some(a(w.today(), Some(draft()))),
    );
    assert_eq!(day_row(&w.start), Some(want));
}

#[test]
fn drafting_wins_over_none_today_but_not_over_a_draft() {
    let none = |day| plan(day, PlanStatus::NoneToday, None, None);
    let mut w = world(|t| vec![none(t)], false);
    let ms = w.t(MIN);
    let fx = w.message(ms, ATTACH);
    let fx = play(&mut w.st, ms, fx);
    let want = row(w.today(), DayState::Drafting, false, Some(none(w.today())));
    assert_eq!(day_row(&fx), Some(want));

    let ready = |day| plan(day, PlanStatus::Draft, Some(draft()), None);
    let mut w = world(|t| vec![ready(t)], false);
    let fx = w.message(ms, ATTACH);
    let fx = play(&mut w.st, ms, fx);
    assert!(w.st.central().turn.is_some(), "{fx:?}");
    let want = row(w.today(), DayState::Ready, false, Some(ready(w.today())));
    assert_eq!(published(&w.st), want);
}

#[test]
fn yesterdays_record_isnt_today() {
    let w = world(
        |t| {
            vec![plan(
                t.yesterday().unwrap(),
                PlanStatus::Draft,
                Some(draft()),
                None,
            )]
        },
        true,
    );
    let want = row(w.today(), DayState::NoDraft, false, None);
    assert_eq!(day_row(&w.start), Some(want));
}

#[test]
fn the_opening_turn_is_drafting_until_it_ends() {
    let mut w = world(|_| vec![], false);
    let ms = w.t(MIN);
    let fx = w.message(ms, ATTACH);
    let fx = play(&mut w.st, ms, fx);
    let want = row(w.today(), DayState::Drafting, false, None);
    assert_eq!(day_row(&fx), Some(want));

    let fx = end_turn(&mut w.st, ms + MIN);
    let want = row(w.today(), DayState::NoDraft, false, None);
    assert_eq!(day_row(&fx), Some(want));
}

#[test]
fn a_turn_that_doesnt_open_the_day_isnt_drafting() {
    let mut w = world(|_| vec![], true);
    let ms = w.t(MIN);
    let fx = w.prompt(ms, "what's up with Kite?");
    assert!(w.st.central().turn.is_some(), "{fx:?}");
    let want = row(w.today(), DayState::NoDraft, false, None);
    assert_eq!(published(&w.st), want);
}

#[test]
fn midnight_publishes_the_new_days_row() {
    let a = |day| plan(day, PlanStatus::Accepted, None, Some(accepted()));
    let mut w = world(|t| vec![a(t)], true);
    let today = w.today();
    let want = row(today, DayState::Accepted, false, Some(a(today)));
    assert_eq!(day_row(&w.start), Some(want));

    let next = start_of_next_day(today, &tz());
    let fx = handle_checked(&mut w.st, Input::Timer(TimerKey::Backup), at(next));
    let tomorrow = today.tomorrow().unwrap();
    assert_eq!(
        day_row(&fx),
        Some(row(tomorrow, DayState::NoDraft, false, None))
    );
    assert_eq!(w.st.day_plan(today), Some(&a(today)));
}

// ---------- plan.draft and plan.show ----------

const HARBOR: i64 = 1;
const KILN: i64 = 2;
const TIDEPOOL: i64 = 3;

/// moa's caller, as `moactl` run by moa's agent says it.
fn moa_caller() -> CallerInfo {
    CallerInfo {
        moa_session: Some("moa".into()),
        ..CallerInfo::default()
    }
}

/// The start of `today` in the test zone, plus `hours`.
fn on(today: Date, hours: i64) -> UtcMs {
    UtcMs(start_of_next_day(today.yesterday().unwrap(), &tz()).0 + hours * HOUR)
}

/// Task `id` of `project`, moved today, or `days` days earlier.
fn task_of(id: i64, title: &str, project: Option<i64>, today: Date, days: i64) -> Task {
    let moved_at = UtcMs(on(today, 1).0 - days * DAY);
    Task {
        project_id: project.map(ProjectId),
        moved_at,
        created_at: moved_at,
        updated_at: moved_at,
        ..task(id, title, TaskStatus::Todo, today, None)
    }
}

fn tasks(today: Date) -> Vec<Task> {
    let step = Task {
        parent_id: Some(TaskId(4)),
        ..task_of(9, "Call the registrar", Some(TIDEPOOL), today, 10)
    };
    vec![
        task_of(1, "Lawyers page", Some(HARBOR), today, 0),
        Task {
            status: TaskStatus::Active,
            ..task_of(2, "Check the import", Some(KILN), today, 0)
        },
        task_of(3, "Try the new popup", Some(HARBOR), today, 0),
        task_of(4, "Pick the domain", Some(TIDEPOOL), today, 10),
        task_of(5, "Write the menu", Some(TIDEPOOL), today, 10),
        Task {
            status: TaskStatus::Done,
            ..task_of(6, "Send the invoice", Some(KILN), today, 0)
        },
        Task {
            status: TaskStatus::Waiting,
            ..task_of(7, "Wait for the printer", Some(KILN), today, 10)
        },
        task_of(8, "Renew the domain", None, today, 10),
        step,
    ]
}

/// A world with Harbor site, Kiln data and Tidepool shop, [`tasks`], and `plans`; moa opened
/// the day.
fn plan_world(plans: impl FnOnce(Date) -> Vec<DayPlan>) -> World {
    let rows = |b: &moa_testkit::brain::TypicalBrain, snap: &mut moa_core::state::Snapshot| {
        let today = b.now().local_day;
        snap.projects = vec![
            project(HARBOR, "Harbor site"),
            project(KILN, "Kiln data"),
            project(TIDEPOOL, "Tidepool shop"),
        ];
        snap.tasks = tasks(today);
        snap.day_plans = plans(today);
        snap.meta.push((BRIEFED_KEY.to_string(), today.to_string()));
    };
    World::shaped(rows, |_| vec![], "")
}

fn line(task: i64, reason: &str) -> PlanLineSpec {
    PlanLineSpec {
        task,
        reason: reason.into(),
    }
}

fn offer(task: i64, step: &str) -> OfferSpec {
    OfferSpec {
        task,
        step: step.into(),
    }
}

fn draft_op(lines: &[(i64, &str)], spares: &[(i64, &str)], offer: Option<OfferSpec>) -> Op {
    let specs = |l: &[(i64, &str)]| l.iter().map(|(t, r)| line(*t, r)).collect();
    Op::PlanDraft {
        lines: specs(lines),
        spares: specs(spares),
        offer,
    }
}

/// `op` from `caller` at `ms`: the answer and every effect.
fn ask(w: &mut World, ms: i64, caller: CallerInfo, op: Op) -> (Result<Done, OpError>, Vec<Effect>) {
    let fx = w.op_from(ms, caller, op);
    let answer = replies(&fx).pop().expect("an answer").1;
    (answer, fx)
}

/// The records `fx` saves.
fn saved(fx: &[Effect]) -> Vec<DayPlan> {
    changes(fx)
        .into_iter()
        .filter_map(|c| match c {
            Change::DayPlan(p) => Some(p.clone()),
            _ => None,
        })
        .collect()
}

fn refusal(r: &Result<Done, OpError>) -> &str {
    &r.as_ref().expect_err("a refusal").0
}

fn text(r: &Result<Done, OpError>) -> &str {
    &r.as_ref().expect("an answer").text
}

#[test]
fn a_draft_from_moa_is_saved_and_ready() {
    let mut w = plan_world(|_| vec![]);
    let ms = w.t(MIN);
    let op = draft_op(
        &[
            (1, "  Harbor site is waiting on you "),
            (2, "moved yesterday"),
            (3, "due today"),
        ],
        &[(5, "if the menu moves")],
        Some(offer(4, " pick the domain ")),
    );
    let (answer, fx) = ask(&mut w, ms, moa_caller(), op);
    assert_eq!(
        text(&answer),
        "today's draft is ready: 3 lines, 1 spare, a parked offer"
    );
    let want = DayPlan {
        day: w.today(),
        status: PlanStatus::Draft,
        draft: Some(Draft {
            lines: vec![
                PlanLine {
                    task: TaskId(1),
                    reason: "Harbor site is waiting on you".into(),
                },
                PlanLine {
                    task: TaskId(2),
                    reason: "moved yesterday".into(),
                },
                PlanLine {
                    task: TaskId(3),
                    reason: "due today".into(),
                },
            ],
            spares: vec![PlanLine {
                task: TaskId(5),
                reason: "if the menu moves".into(),
            }],
            offer: Some(Offer {
                task: TaskId(4),
                step: "pick the domain".into(),
            }),
            at: UtcMs(ms),
        }),
        accepted: None,
        created_at: UtcMs(ms),
        updated_at: UtcMs(ms),
    };
    assert_eq!(saved(&fx), std::slice::from_ref(&want));
    let data = &answer.unwrap().data;
    assert_eq!(data["plan"], serde_json::to_value(&want).unwrap());
    assert!(data["dropped"].is_null());
    assert_eq!(
        published(&w.st),
        row(w.today(), DayState::Ready, false, Some(want))
    );
}

#[test]
fn only_moa_drafts() {
    let mut w = plan_world(|_| vec![]);
    let op = || draft_op(&[(1, "x")], &[], None);
    let session = CallerInfo {
        moa_session: Some(w.session.0.clone()),
        ..CallerInfo::default()
    };
    for caller in [CallerInfo::default(), session] {
        let ms = w.t(MIN);
        let (answer, fx) = ask(&mut w, ms, caller, op());
        assert_eq!(refusal(&answer), "only moa drafts the day's plan");
        assert!(saved(&fx).is_empty());
    }
    assert_eq!(w.st.day_plan(w.today()), None);
}

#[test]
fn a_draft_is_refused_whole() {
    let mut w = plan_world(|_| vec![]);
    let long = "x".repeat(81);
    let cases: Vec<(Op, String)> = vec![
        (
            draft_op(&[(1, "a"), (2, "a"), (3, "a"), (4, "a")], &[], None),
            "a plan has at most 3 lines".into(),
        ),
        (
            draft_op(&[], &[(1, "a"), (2, "a"), (3, "a"), (5, "a")], None),
            "a plan has at most 3 spares".into(),
        ),
        (
            draft_op(&[(1, "a"), (99, "a")], &[], None),
            "no task #99".into(),
        ),
        (
            draft_op(&[(1, "a")], &[(6, "a")], None),
            "task #6 is done; a plan holds open tasks".into(),
        ),
        (
            draft_op(&[(1, "")], &[], None),
            "task #1 needs a reason".into(),
        ),
        (
            draft_op(&[(1, "  ")], &[], None),
            "task #1 needs a reason".into(),
        ),
        (
            draft_op(&[(1, &long)], &[], None),
            "a reason is at most 80 characters".into(),
        ),
        (
            draft_op(&[(1, "a")], &[(1, "b")], None),
            "task #1 is in the plan twice".into(),
        ),
        (
            draft_op(&[(4, "a")], &[], Some(offer(4, "pick it"))),
            "task #4 is in the plan twice".into(),
        ),
        (
            draft_op(&[(1, "a")], &[], Some(offer(99, "pick it"))),
            "no task #99".into(),
        ),
        (
            draft_op(&[(1, "a")], &[], Some(offer(6, "pick it"))),
            "task #6 is done; a plan holds open tasks".into(),
        ),
    ];
    for (op, want) in cases {
        let ms = w.t(MIN);
        let (answer, fx) = ask(&mut w, ms, moa_caller(), op);
        assert_eq!(refusal(&answer), want);
        assert!(saved(&fx).is_empty(), "{want}: {fx:?}");
        assert_eq!(w.st.day_plan(w.today()), None, "{want}");
    }
    // An 80-character reason is fine.
    let ok = draft_op(&[(1, &"x".repeat(80))], &[], None);
    let ms = w.t(MIN);
    assert!(ask(&mut w, ms, moa_caller(), ok).0.is_ok());
}

/// The limit counts characters, not bytes: 80 characters of CJK text (240 bytes) are fine
/// as a reason and as a first step, 81 are refused.
#[test]
fn the_80_character_limit_counts_characters() {
    let cjk = |n: usize| "日".repeat(n);
    let mut w = plan_world(|_| vec![]);
    let ms = w.t(MIN);
    let (answer, _) = ask(
        &mut w,
        ms,
        moa_caller(),
        draft_op(&[(1, &cjk(81))], &[], None),
    );
    assert_eq!(refusal(&answer), "a reason is at most 80 characters");
    let (answer, fx) = ask(
        &mut w,
        ms,
        moa_caller(),
        draft_op(&[(1, &cjk(80))], &[], Some(offer(4, &cjk(81)))),
    );
    // A step over the limit drops the offer and keeps the rest.
    assert_eq!(
        text(&answer),
        "today's draft is ready: 1 line; the parked offer was dropped: \
         its first step is over 80 characters"
    );
    assert_eq!(saved(&fx).len(), 1);
    let (answer, _) = ask(
        &mut w,
        ms,
        moa_caller(),
        draft_op(&[(1, &cjk(80))], &[], Some(offer(4, &cjk(80)))),
    );
    assert_eq!(
        text(&answer),
        "today's draft is ready: 1 line, a parked offer"
    );
}

#[test]
fn a_new_draft_replaces_the_days_earlier_one() {
    let mut w = plan_world(|_| vec![]);
    let ms = w.t(MIN);
    let first = draft_op(&[(1, "first")], &[], None);
    ask(&mut w, ms, moa_caller(), first).0.unwrap();
    let first = w.st.day_plan(w.today()).cloned().unwrap();
    let op = draft_op(&[(2, "second"), (3, "next")], &[], None);
    let (answer, fx) = ask(&mut w, ms + MIN, moa_caller(), op);
    assert_eq!(text(&answer), "today's draft is ready: 2 lines");
    let got = saved(&fx);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].status, PlanStatus::Draft);
    assert_eq!(got[0].created_at, first.created_at);
    assert_eq!(got[0].updated_at, UtcMs(ms + MIN));
    let draft = got[0].draft.as_ref().unwrap();
    assert_eq!(draft.lines.len(), 2);
    assert_eq!(draft.lines[0].reason, "second");
    assert_eq!(draft.at, UtcMs(ms + MIN));
    assert_eq!(w.st.day_plan(w.today()), Some(&got[0]));
}

#[test]
fn an_offer_that_isnt_parked_is_dropped_and_the_rest_kept() {
    let cases = [
        (offer(1, "start it"), "task #1 hasn't stalled"),
        (offer(7, "ask them"), "task #7 hasn't stalled"),
        (offer(8, "renew it"), "task #8 has no project"),
        (offer(9, "call them"), "task #9 is a step"),
        (offer(4, ""), "it needs a first step"),
        (offer(4, "   "), "it needs a first step"),
        (
            offer(4, &"x".repeat(81)),
            "its first step is over 80 characters",
        ),
    ];
    for (o, why) in cases {
        let mut w = plan_world(|_| vec![]);
        let ms = w.t(MIN);
        let (answer, fx) = ask(
            &mut w,
            ms,
            moa_caller(),
            draft_op(&[(2, "a")], &[], Some(o)),
        );
        assert_eq!(
            text(&answer),
            format!("today's draft is ready: 1 line; the parked offer was dropped: {why}")
        );
        let plan = &saved(&fx)[0];
        let draft = plan.draft.as_ref().unwrap();
        assert_eq!(draft.offer, None, "{why}");
        assert_eq!(draft.lines.len(), 1);
        assert_eq!(answer.unwrap().data["dropped"], why);
    }
    // A stalled task of the user's with a step is kept (task 5, Tidepool, 10 days).
    let mut w = plan_world(|_| vec![]);
    let ms = w.t(MIN);
    let (answer, _) = ask(
        &mut w,
        ms,
        moa_caller(),
        draft_op(&[(2, "a")], &[], Some(offer(5, "pick a dish"))),
    );
    assert_eq!(
        text(&answer),
        "today's draft is ready: 1 line, a parked offer"
    );
}

#[test]
fn an_offer_declined_yesterday_is_dropped() {
    let offered = |t: i64| Draft {
        offer: Some(Offer {
            task: TaskId(t),
            step: "pick the domain".into(),
        }),
        ..draft()
    };
    let accepted_with = |added: bool| Accepted {
        drafted: offered(4),
        offer_added: added,
        step: added.then_some(TaskId(20)),
        ..accepted()
    };
    let yesterday = |status, draft: Option<Draft>, a: Option<Accepted>| {
        move |t: Date| {
            vec![plan(
                t.yesterday().unwrap(),
                status,
                draft.clone(),
                a.clone(),
            )]
        }
    };
    let kept = "today's draft is ready: 1 line, a parked offer";
    let dropped = "today's draft is ready: 1 line; the parked offer was dropped: \
                   task #4 was offered yesterday and not added";

    // Accepted without the offer.
    let mut w = plan_world(yesterday(
        PlanStatus::Accepted,
        None,
        Some(accepted_with(false)),
    ));
    let ms = w.t(MIN);
    let op = |o| draft_op(&[(1, "a")], &[], Some(o));
    let (answer, _) = ask(&mut w, ms, moa_caller(), op(offer(4, "pick it")));
    assert_eq!(text(&answer), dropped);
    let (answer, _) = ask(&mut w, ms, moa_caller(), op(offer(5, "pick a dish")));
    assert_eq!(text(&answer), kept);

    // Accepted with it.
    let mut w = plan_world(yesterday(
        PlanStatus::Accepted,
        None,
        Some(accepted_with(true)),
    ));
    let (answer, _) = ask(&mut w, ms, moa_caller(), op(offer(4, "pick it")));
    assert_eq!(text(&answer), kept);

    // A draft that was never accepted.
    let mut w = plan_world(yesterday(PlanStatus::Draft, Some(offered(4)), None));
    let (answer, _) = ask(&mut w, ms, moa_caller(), op(offer(4, "pick it")));
    assert_eq!(text(&answer), dropped);
}

fn accepted_today(t: Date) -> Vec<DayPlan> {
    vec![plan(t, PlanStatus::Accepted, None, Some(accepted()))]
}

#[test]
fn after_acceptance_an_automatic_turns_draft_is_refused() {
    let mut w = plan_world(accepted_today);
    let ms = w.t(MIN);
    w.wake(ms);
    assert_eq!(w.st.central().turn.as_ref().unwrap().source, Source::Wake);
    let (answer, fx) = ask(
        &mut w,
        ms + 2 * MIN,
        moa_caller(),
        draft_op(&[(2, "a")], &[], None),
    );
    assert_eq!(
        refusal(&answer),
        "today's plan is set; moa changes it only when the user asks"
    );
    assert!(saved(&fx).is_empty());
    assert_eq!(
        w.st.day_plan(w.today()),
        Some(&accepted_today(w.today())[0])
    );

    // No turn at all is no automatic reason to change it either.
    let mut w = plan_world(accepted_today);
    let (answer, _) = ask(&mut w, ms, moa_caller(), draft_op(&[(2, "a")], &[], None));
    assert_eq!(
        refusal(&answer),
        "today's plan is set; moa changes it only when the user asks"
    );
}

#[test]
fn after_acceptance_a_turn_the_user_started_saves_a_change() {
    let mut w = plan_world(accepted_today);
    let ms = w.t(MIN);
    w.prompt(ms, "swap line 1 for Kiln data");
    assert_eq!(w.st.central().turn.as_ref().unwrap().source, Source::You);
    let (answer, fx) = ask(
        &mut w,
        ms + MIN,
        moa_caller(),
        draft_op(&[(2, "Check the import")], &[], None),
    );
    assert_eq!(text(&answer), "a change to today's plan is ready: 1 line");
    let got = saved(&fx);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].status, PlanStatus::Accepted);
    assert_eq!(got[0].accepted, Some(accepted()));
    assert_eq!(got[0].draft.as_ref().unwrap().lines[0].task, TaskId(2));
    let want = row(w.today(), DayState::Accepted, true, Some(got[0].clone()));
    assert_eq!(published(&w.st), want);
}

/// A turn whose agent exited is over: it is no longer one the user started.
#[test]
fn an_exited_user_turn_is_not_user_started() {
    let mut w = plan_world(accepted_today);
    let ms = w.t(MIN);
    w.prompt(ms, "swap line 1 for Kiln data");
    assert_eq!(w.st.central().turn.as_ref().unwrap().source, Source::You);
    let generation = w.st.central().generation;
    let why = "it crashed".to_string();
    hear_at(
        &mut w.st,
        common::at(UtcMs(ms + MIN)),
        AcpIn::Exited { generation, why },
    );
    assert!(w.st.central().turn.as_ref().unwrap().exited.is_some());
    let (answer, fx) = ask(
        &mut w,
        ms + 2 * MIN,
        moa_caller(),
        draft_op(&[(2, "a")], &[], None),
    );
    assert_eq!(
        refusal(&answer),
        "today's plan is set; moa changes it only when the user asks"
    );
    assert!(saved(&fx).is_empty());
}

#[test]
fn none_today_refuses_an_automatic_draft_and_takes_one_the_user_asked_for() {
    let none = |t: Date| vec![plan(t, PlanStatus::NoneToday, None, None)];
    let mut w = plan_world(none);
    let ms = w.t(MIN);
    w.wake(ms);
    let (answer, fx) = ask(
        &mut w,
        ms + 2 * MIN,
        moa_caller(),
        draft_op(&[(2, "a")], &[], None),
    );
    assert_eq!(
        refusal(&answer),
        "the user said no plan today; moa drafts one only when the user asks"
    );
    assert!(saved(&fx).is_empty());

    let mut w = plan_world(none);
    w.prompt(ms, "/plan");
    let (answer, fx) = ask(
        &mut w,
        ms + MIN,
        moa_caller(),
        draft_op(&[(2, "a")], &[], None),
    );
    assert_eq!(text(&answer), "today's draft is ready: 1 line");
    assert_eq!(saved(&fx)[0].status, PlanStatus::Draft);
    assert_eq!(published(&w.st).state, DayState::Ready);
}

#[test]
fn plan_show_says_where_the_day_stands() {
    let show = |w: &mut World| {
        let ms = w.t(MIN);
        ask(w, ms, moa_caller(), Op::PlanShow(NoParams)).0.unwrap()
    };
    let mut w = plan_world(|_| vec![]);
    let got = show(&mut w);
    assert_eq!(got.text, "today, Sun 15 Nov: no plan yet");
    assert_eq!(
        serde_json::from_value::<DayRow>(got.data).unwrap().state,
        DayState::NoDraft
    );

    let ms = w.t(MIN);
    let drafted = draft_op(
        &[(1, "Harbor site is waiting on you"), (2, "moved today")],
        &[(3, "due Friday")],
        Some(offer(4, "pick the domain")),
    );
    ask(&mut w, ms, moa_caller(), drafted).0.unwrap();
    let got = show(&mut w);
    assert_eq!(
        got.text,
        "today, Sun 15 Nov: moa's draft\n\
         1 #1 Lawyers page · Harbor site is waiting on you\n\
         2 #2 Check the import · moved today\n\
         spare #3 Try the new popup · due Friday\n\
         parked #4 Pick the domain: pick the domain"
    );
    assert_eq!(
        serde_json::from_value::<DayRow>(got.data).unwrap(),
        published(&w.st)
    );

    // Accepted, with a change waiting.
    let a = Accepted {
        drafted: Draft {
            lines: vec![
                PlanLine {
                    task: TaskId(1),
                    reason: "Harbor site is waiting on you".into(),
                },
                PlanLine {
                    task: TaskId(2),
                    reason: "moved today".into(),
                },
            ],
            spares: vec![PlanLine {
                task: TaskId(3),
                reason: "due Friday".into(),
            }],
            offer: Some(Offer {
                task: TaskId(4),
                step: "pick the domain".into(),
            }),
            at: UtcMs(5),
        },
        lines: vec![TaskId(1), TaskId(3)],
        offer_added: true,
        step: Some(TaskId(20)),
        at: UtcMs(6),
    };
    let change = Draft {
        lines: vec![PlanLine {
            task: TaskId(2),
            reason: "Kiln data first".into(),
        }],
        spares: vec![],
        offer: None,
        at: UtcMs(7),
    };
    let mut w = plan_world(|t| vec![plan(t, PlanStatus::Accepted, None, Some(a.clone()))]);
    let got = show(&mut w);
    assert_eq!(
        got.text,
        "today, Sun 15 Nov: accepted\n\
         1 #1 Lawyers page · Harbor site is waiting on you\n\
         2 #3 Try the new popup · due Friday\n\
         parked #4 Pick the domain: pick the domain (added)"
    );
    // The offer was asked for but no step could be made: nothing is "added".
    let no_step = Accepted {
        offer_added: true,
        step: None,
        ..a.clone()
    };
    let mut w = plan_world(|t| vec![plan(t, PlanStatus::Accepted, None, Some(no_step))]);
    let got = show(&mut w);
    assert_eq!(
        got.text,
        "today, Sun 15 Nov: accepted\n\
         1 #1 Lawyers page · Harbor site is waiting on you\n\
         2 #3 Try the new popup · due Friday\n\
         parked #4 Pick the domain: pick the domain"
    );
    let mut w = plan_world(|t| vec![plan(t, PlanStatus::Accepted, Some(change), Some(a.clone()))]);
    let got = show(&mut w);
    assert_eq!(
        got.text,
        "today, Sun 15 Nov: accepted; a change waits\n\
         1 #1 Lawyers page · Harbor site is waiting on you\n\
         2 #3 Try the new popup · due Friday\n\
         parked #4 Pick the domain: pick the domain (added)\n\
         change:\n\
         1 #2 Check the import · Kiln data first"
    );

    let mut w = plan_world(|t| vec![plan(t, PlanStatus::NoneToday, None, None)]);
    assert_eq!(show(&mut w).text, "today, Sun 15 Nov: no plan today");
}

// ---------- plan.accept, plan.none and /plan ----------

/// What the popup shows: lines 1, 2, 3, spare 5, and the parked offer on 4.
fn shown() -> Draft {
    let l = |task, reason: &str| PlanLine {
        task: TaskId(task),
        reason: reason.into(),
    };
    Draft {
        lines: vec![
            l(1, "waiting on you"),
            l(2, "moved today"),
            l(3, "due Friday"),
        ],
        spares: vec![l(5, "if the menu moves")],
        offer: Some(Offer {
            task: TaskId(4),
            step: "pick the domain".into(),
        }),
        at: UtcMs(50),
    }
}

/// A world with [`shown`] as today's draft.
fn draft_world() -> World {
    plan_world(|t| vec![plan(t, PlanStatus::Draft, Some(shown()), None)])
}

fn user() -> CallerInfo {
    CallerInfo::default()
}

/// `plan.accept` for today's `lines` on the draft that says `seen`.
fn accept_op(w: &World, seen: i64, lines: &[i64], offer: bool) -> Op {
    Op::PlanAccept {
        day: w.today().to_string(),
        seen,
        lines: lines.to_vec(),
        offer,
    }
}

/// The user accepts `lines` of the draft [`shown`] at `ms`.
fn accept(
    w: &mut World,
    ms: i64,
    lines: &[i64],
    offer: bool,
) -> (Result<Done, OpError>, Vec<Effect>) {
    let op = accept_op(w, 50, lines, offer);
    ask(w, ms, user(), op)
}

/// The ids of the tasks marked for today.
fn marked(w: &World) -> Vec<i64> {
    let today = w.today();
    w.st.tasks()
        .filter(|t| t.today == Some(today))
        .map(|t| t.id.0)
        .collect()
}

fn record(w: &World) -> DayPlan {
    w.st.day_plan(w.today()).expect("today's record").clone()
}

/// The open steps under task `id`.
fn steps_of(w: &World, id: i64) -> Vec<Task> {
    w.st.tasks()
        .filter(|t| t.parent_id == Some(TaskId(id)))
        .cloned()
        .collect()
}

fn ids(v: &[i64]) -> Vec<TaskId> {
    v.iter().map(|i| TaskId(*i)).collect()
}

#[test]
fn accept_marks_the_lines_in_order_and_records_them() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    let (answer, fx) = accept(&mut w, ms, &[1, 3], false);
    assert_eq!(text(&answer), "today's plan is set: 2 lines");
    assert_eq!(marked(&w), [1, 3]);
    let want = DayPlan {
        day: w.today(),
        status: PlanStatus::Accepted,
        draft: None,
        accepted: Some(Accepted {
            drafted: shown(),
            lines: ids(&[1, 3]),
            offer_added: false,
            step: None,
            at: UtcMs(ms),
        }),
        created_at: UtcMs(1),
        updated_at: UtcMs(ms),
    };
    assert_eq!(record(&w), want);
    // One commit holds the marks and the record.
    assert_eq!(saved(&fx), std::slice::from_ref(&want));
    assert_eq!(
        published(&w.st),
        row(w.today(), DayState::Accepted, false, Some(want.clone()))
    );
    let data = answer.unwrap().data;
    assert_eq!(
        serde_json::from_value::<DayRow>(data).unwrap(),
        published(&w.st)
    );
    // The marks were saved with it.
    let tasks_saved = changes(&fx)
        .into_iter()
        .filter(|c| matches!(c, Change::Task(_)))
        .count();
    assert_eq!(tasks_saved, 2);
}

#[test]
fn accept_with_the_offer_adds_a_step_marked_today() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    let (answer, _) = accept(&mut w, ms, &[1], true);
    assert_eq!(
        text(&answer),
        "today's plan is set: 1 line and a parked thing"
    );
    let steps = steps_of(&w, 4);
    let new: Vec<&Task> = steps
        .iter()
        .filter(|t| t.title == "pick the domain")
        .collect();
    assert_eq!(new.len(), 1, "{steps:?}");
    let step = new[0];
    assert_eq!(step.project_id, Some(ProjectId(TIDEPOOL)));
    assert_eq!(step.today, Some(w.today()));
    assert_eq!(step.status, TaskStatus::Todo);
    let history: Vec<_> =
        w.st.history_of(TaskId(4), 100)
            .into_iter()
            .map(|e| (e.kind, e.detail.clone()))
            .collect();
    assert_eq!(
        history,
        [(HistoryKind::BrokeDown, Some(format!("step {}", step.id)))]
    );
    let a = record(&w).accepted.unwrap();
    assert_eq!(a.step, Some(step.id));
    assert!(a.offer_added);
    assert_eq!(a.lines, ids(&[1]));
    assert_eq!(marked(&w), [1, step.id.0]);
}

#[test]
fn a_swapped_in_spare_is_accepted() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    let (answer, _) = accept(&mut w, ms, &[1, 5, 3], false);
    assert_eq!(text(&answer), "today's plan is set: 3 lines");
    assert_eq!(marked(&w), [1, 3, 5]);
    assert_eq!(record(&w).accepted.unwrap().lines, ids(&[1, 5, 3]));
}

#[test]
fn only_the_user_decides() {
    let mut w = draft_world();
    let before = record(&w);
    for op in [
        accept_op(&w, 50, &[1], false),
        Op::PlanNone {
            day: w.today().to_string(),
        },
    ] {
        let ms = w.t(MIN);
        let (answer, fx) = ask(&mut w, ms, moa_caller(), op);
        assert_eq!(refusal(&answer), "only the user decides today's plan");
        assert!(saved(&fx).is_empty());
    }
    let ms = w.t(MIN);
    let (answer, fx) = ask(&mut w, ms, moa_caller(), Op::PlanAsk(NoParams));
    assert_eq!(refusal(&answer), "only the user asks moa for today's plan");
    assert!(saved(&fx).is_empty());
    assert_eq!(record(&w), before);
    assert!(marked(&w).is_empty());
}

/// Review focus 3: a draft moa replaced while the popup was open is refused, `seen` off by
/// one in either direction.
#[test]
fn a_stale_draft_is_refused() {
    let mut w = draft_world();
    let before = record(&w);
    for seen in [49, 51] {
        let ms = w.t(MIN);
        let op = accept_op(&w, seen, &[1], false);
        let (answer, fx) = ask(&mut w, ms, user(), op);
        assert_eq!(
            refusal(&answer),
            "moa changed the plan while it was open; look again"
        );
        assert!(saved(&fx).is_empty());
        assert_eq!(record(&w), before);
        assert!(marked(&w).is_empty());
    }
}

/// The record is one this build doesn't know (a newer build saved it): nothing is applied.
#[test]
fn accept_refuses_a_record_this_build_doesnt_know() {
    let rows = |b: &moa_testkit::brain::TypicalBrain, snap: &mut moa_core::state::Snapshot| {
        let today = b.now().local_day;
        snap.projects = vec![project(HARBOR, "Harbor site")];
        snap.tasks = tasks(today);
        snap.day_plans = vec![plan(today, PlanStatus::Draft, Some(shown()), None)];
        snap.unknown.push(moa_core::state::LoadNote {
            table: "day_plans",
            key: today.to_string(),
            reason: "status",
        });
        snap.meta.push((BRIEFED_KEY.to_string(), today.to_string()));
    };
    let mut w = World::shaped(rows, |_| vec![], "");
    let before = record(&w);
    let ms = w.t(MIN);
    let (answer, fx) = accept(&mut w, ms, &[1, 3], true);
    assert_eq!(
        refusal(&answer),
        format!(
            "day plan {} has a value this build doesn't know; update moa",
            w.today()
        )
    );
    assert!(changes(&fx).is_empty(), "{fx:?}");
    assert!(marked(&w).is_empty());
    assert_eq!(record(&w), before);
}

/// Review focus 1: each refusal says its sentence and changes nothing.
#[test]
fn a_wrong_day_or_malformed_accept_is_refused() {
    let mut w = draft_world();
    let before = record(&w);
    let tomorrow = w.today().tomorrow().unwrap().to_string();
    let yesterday = w.today().yesterday().unwrap().to_string();
    let accept = |day: &str, seen, lines: &[i64], offer| Op::PlanAccept {
        day: day.to_string(),
        seen,
        lines: lines.to_vec(),
        offer,
    };
    let today = w.today().to_string();
    let cases = [
        (
            accept(&tomorrow, 50, &[1], false),
            "that plan was for another day; look again",
        ),
        (
            accept(&yesterday, 50, &[1], false),
            "that plan was for another day; look again",
        ),
        (
            accept(&today, 50, &[1, 2, 3, 5], false),
            "a plan has at most 3 lines",
        ),
        (
            accept(&today, 50, &[1, 1], false),
            "task #1 is in the plan twice",
        ),
        (
            accept(&today, 50, &[1, 4], false),
            "task #4 isn't in moa's draft",
        ),
        (
            accept(&today, 50, &[99], false),
            "task #99 isn't in moa's draft",
        ),
    ];
    for (op, want) in cases {
        let ms = w.t(MIN);
        let (answer, fx) = ask(&mut w, ms, user(), op);
        assert_eq!(refusal(&answer), want);
        assert!(saved(&fx).is_empty(), "{want}");
        assert_eq!(record(&w), before, "{want}");
        assert!(marked(&w).is_empty(), "{want}");
    }
}

#[test]
fn another_day_is_refused() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    let op = Op::PlanNone {
        day: w.today().yesterday().unwrap().to_string(),
    };
    let (answer, fx) = ask(&mut w, ms, user(), op);
    assert_eq!(
        refusal(&answer),
        "that plan was for another day; look again"
    );
    assert!(saved(&fx).is_empty());
    let op = Op::PlanAccept {
        day: "not a day".into(),
        seen: 50,
        lines: vec![],
        offer: false,
    };
    let (answer, _) = ask(&mut w, ms, user(), op);
    assert_eq!(
        refusal(&answer),
        "that plan was for another day; look again"
    );
}

#[test]
fn a_line_moa_didnt_draft_is_refused() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    let (answer, fx) = accept(&mut w, ms, &[1, 6], false);
    assert_eq!(refusal(&answer), "task #6 isn't in moa's draft");
    assert!(saved(&fx).is_empty());
    assert!(marked(&w).is_empty());
}

#[test]
fn no_offer_to_add_is_refused() {
    let none = Draft {
        offer: None,
        ..shown()
    };
    let mut w = plan_world(|t| vec![plan(t, PlanStatus::Draft, Some(none), None)]);
    let ms = w.t(MIN);
    let (answer, fx) = accept(&mut w, ms, &[1], true);
    assert_eq!(refusal(&answer), "this plan has no parked offer");
    assert!(saved(&fx).is_empty());
    assert!(marked(&w).is_empty());
}

#[test]
fn there_is_no_plan_to_accept_before_moa_drafts() {
    let mut w = plan_world(|_| vec![]);
    let ms = w.t(MIN);
    let (answer, fx) = accept(&mut w, ms, &[], false);
    assert_eq!(refusal(&answer), "there's no plan for today yet");
    assert!(saved(&fx).is_empty());
    // A record that holds no draft at all (no plan today) has nothing to accept either.
    let mut w = plan_world(|t| vec![plan(t, PlanStatus::NoneToday, None, None)]);
    let (answer, _) = accept(&mut w, ms, &[], false);
    assert_eq!(refusal(&answer), "there's no plan for today yet");
}

/// Review focus 2.
#[test]
fn a_task_closed_or_gone_before_enter_is_skipped() {
    // Task 2 closed and task 3 gone, as the user was looking at the popup.
    let rig = |b: &moa_testkit::brain::TypicalBrain, snap: &mut moa_core::state::Snapshot| {
        let today = b.now().local_day;
        snap.projects = vec![
            project(HARBOR, "Harbor site"),
            project(KILN, "Kiln data"),
            project(TIDEPOOL, "Tidepool shop"),
        ];
        snap.tasks = tasks(today)
            .into_iter()
            .filter(|t| t.id != TaskId(3))
            .map(|t| match t.id {
                TaskId(2) => Task {
                    status: TaskStatus::Done,
                    ..t
                },
                // Task 1 moved to Kiln data since moa drafted.
                TaskId(1) => Task {
                    project_id: Some(ProjectId(KILN)),
                    ..t
                },
                _ => t,
            })
            .collect();
        snap.day_plans = vec![plan(today, PlanStatus::Draft, Some(shown()), None)];
        snap.meta.push((BRIEFED_KEY.to_string(), today.to_string()));
    };
    let mut w = World::shaped(rig, |_| vec![], "");
    let ms = w.t(MIN);
    let (answer, _) = accept(&mut w, ms, &[1, 2, 3], false);
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(marked(&w), [1]);
    assert_eq!(record(&w).accepted.unwrap().lines, ids(&[1, 2, 3]));
}

#[test]
fn reapplying_swaps_the_marks_and_reuses_the_step() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    accept(&mut w, ms, &[1, 3], true).0.unwrap();
    let first = record(&w).accepted.unwrap().step.expect("a step");
    assert_eq!(marked(&w), [1, 3, first.0]);

    // The popup opens the accepted plan: its base is the draft as drafted, same `at`.
    let (answer, _) = accept(&mut w, ms + MIN, &[1, 5], true);
    assert_eq!(
        text(&answer),
        "today's plan is set: 2 lines and a parked thing"
    );
    assert_eq!(marked(&w), [1, 5, first.0]);
    let a = record(&w).accepted.unwrap();
    assert_eq!(a.step, Some(first));
    assert_eq!(a.lines, ids(&[1, 5]));
    assert_eq!(steps_of(&w, 4).len(), 2, "the old step 9 and one new");
    let broke: Vec<_> =
        w.st.history_of(TaskId(4), 100)
            .into_iter()
            .filter(|e| e.kind == HistoryKind::BrokeDown)
            .collect();
    assert_eq!(broke.len(), 1);
}

#[test]
fn taking_the_offer_off_leaves_an_ordinary_step() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    accept(&mut w, ms, &[1], true).0.unwrap();
    let step = record(&w).accepted.unwrap().step.expect("a step");
    let (answer, _) = accept(&mut w, ms + MIN, &[1], false);
    assert_eq!(text(&answer), "today's plan is set: 1 line");
    let t = w.st.tasks().find(|t| t.id == step).unwrap();
    assert!(t.status.is_open());
    assert_eq!(t.today, None);
    assert_eq!(t.parent_id, Some(TaskId(4)));
    let a = record(&w).accepted.unwrap();
    assert!(!a.offer_added);
    assert_eq!(a.step, None);
    assert_eq!(marked(&w), [1]);
}

#[test]
fn a_change_is_accepted_like_a_draft() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    accept(&mut w, ms, &[1], false).0.unwrap();
    // A change in a turn the user started.
    w.prompt(ms + MIN, "swap line 1 for Kiln data");
    let change = draft_op(&[(2, "Check the import")], &[(3, "later")], None);
    let (answer, _) = ask(&mut w, ms + 2 * MIN, moa_caller(), change);
    assert_eq!(
        text(&answer),
        "a change to today's plan is ready: 1 line, 1 spare"
    );
    let drafted = record(&w).draft.clone().expect("a change");
    let op = accept_op(&w, drafted.at.0, &[2], false);
    let (answer, _) = ask(&mut w, ms + 3 * MIN, user(), op);
    assert_eq!(text(&answer), "today's plan is set: 1 line");
    let r = record(&w);
    assert_eq!(r.draft, None);
    assert_eq!(r.accepted.unwrap().drafted, drafted);
    assert_eq!(marked(&w), [2]);
}

/// Review focus 3: both Enters carry the same `seen`; both are `Ok`, the second's lines win.
#[test]
fn two_enters_on_one_draft_the_last_wins() {
    let mut w = draft_world();
    let today = w.today();
    let ms = w.t(MIN);
    let mut enter = |conn: u64, ms: i64, lines: &[i64]| {
        let input = Input::Client {
            conn: ConnId(conn),
            req: ReqId(100 + conn),
            caller: user(),
            op: accept_op_for(today, 50, lines),
        };
        let fx = handle_checked(&mut w.st, input, common::at(UtcMs(ms)));
        replies(&fx).pop().expect("an answer").1
    };
    assert!(enter(1, ms, &[1, 2]).is_ok());
    assert!(enter(2, ms + 1, &[3, 5]).is_ok());
    assert_eq!(marked(&w), [3, 5]);
    assert_eq!(record(&w).accepted.unwrap().lines, ids(&[3, 5]));
}

fn accept_op_for(day: Date, seen: i64, lines: &[i64]) -> Op {
    Op::PlanAccept {
        day: day.to_string(),
        seen,
        lines: lines.to_vec(),
        offer: false,
    }
}

/// Review focus 4.
#[test]
fn an_empty_plan_can_be_accepted() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    let (answer, _) = accept(&mut w, ms, &[], false);
    assert_eq!(text(&answer), "today's plan is set: 0 lines");
    assert!(marked(&w).is_empty());
    assert_eq!(record(&w).status, PlanStatus::Accepted);
}

/// Review focus 5.
#[test]
fn the_draft_survives_a_restart() {
    let mut w = plan_world(|_| vec![]);
    let mut disk = Disk::new(&w.b, "");
    let ms = w.t(MIN);
    let lines: Vec<(i64, &str)> = vec![(1, "waiting on you"), (3, "due Friday")];
    let (answer, fx) = ask(&mut w, ms, moa_caller(), draft_op(&lines, &[], None));
    assert!(answer.is_ok());
    for c in common::central::commits(&fx) {
        disk.apply(c);
    }
    let at_ms = record(&w).draft.unwrap().at;
    let later = common::at(UtcMs(ms + HOUR));
    let (mut st, _) = disk.restart(&w.b, later.clone());
    let input = Input::Client {
        conn: ConnId(1),
        req: ReqId(1),
        caller: user(),
        op: accept_op_for(w.today(), at_ms.0, &[1, 3]),
    };
    let fx = handle_checked(&mut st, input, later);
    let answer = replies(&fx).pop().expect("an answer").1;
    assert_eq!(text(&answer), "today's plan is set: 2 lines");
    assert_eq!(st.day_plan(w.today()).unwrap().status, PlanStatus::Accepted);
}

#[test]
fn none_today_is_recorded_and_refused_once_accepted() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    let none = |day: Date| Op::PlanNone {
        day: day.to_string(),
    };
    let day = w.today();
    let (answer, fx) = ask(&mut w, ms, user(), none(day));
    assert_eq!(text(&answer), "no plan today");
    let r = record(&w);
    assert_eq!(r.status, PlanStatus::NoneToday);
    // The draft stays as it was, for tomorrow's rotation.
    assert_eq!(r.draft, Some(shown()));
    assert_eq!(saved(&fx), std::slice::from_ref(&r));
    assert_eq!(published(&w.st).state, DayState::NoneToday);

    // No record yet: one is made.
    let mut w = plan_world(|_| vec![]);
    let day = w.today();
    let (answer, _) = ask(&mut w, ms, user(), none(day));
    assert_eq!(text(&answer), "no plan today");
    assert_eq!(record(&w).status, PlanStatus::NoneToday);
    assert_eq!(record(&w).created_at, UtcMs(ms));

    // Accepted: refused, nothing changed.
    let mut w = draft_world();
    accept(&mut w, ms, &[1], false).0.unwrap();
    let before = record(&w);
    let day = w.today();
    let (answer, fx) = ask(&mut w, ms + MIN, user(), none(day));
    assert_eq!(
        refusal(&answer),
        "today's plan is set; take a line off in the plan panel with o"
    );
    assert!(saved(&fx).is_empty());
    assert_eq!(record(&w), before);

    // Another day.
    let mut w = draft_world();
    let op = Op::PlanNone {
        day: w.today().tomorrow().unwrap().to_string(),
    };
    let (answer, _) = ask(&mut w, ms, user(), op);
    assert_eq!(
        refusal(&answer),
        "that plan was for another day; look again"
    );
}

#[test]
fn slash_plan_asks_moa_as_the_user_and_is_drafting() {
    let mut w = plan_world(|_| vec![]);
    let ms = w.t(MIN);
    let command = |line: &str| Op::ConsoleCommand { line: line.into() };
    let (answer, fx) = ask(&mut w, ms, user(), command("/plan"));
    assert!(answer.is_ok(), "{answer:?}");
    // The user's own words, after whatever the opening carries; and the row says so.
    assert!(sent(&fx).ends_with(PLAN_ASK), "{}", sent(&fx));
    let you = you_row(&fx);
    let body: serde_json::Value = serde_json::from_str(&you.body).unwrap();
    assert_eq!(
        (body["text"].as_str(), you.automatic),
        (Some(PLAN_ASK), false)
    );
    let turn = w.st.central().turn.as_ref().expect("a turn");
    assert_eq!(turn.source, Source::You);
    assert_eq!(published(&w.st).state, DayState::Drafting);

    // It ends with no draft.
    let fx = end_turn(&mut w.st, ms + MIN);
    assert_eq!(day_row(&fx).map(|r| r.state), Some(DayState::NoDraft));

    // Takes nothing after it.
    let (answer, _) = ask(&mut w, ms + 2 * MIN, user(), command("/plan x"));
    assert_eq!(refusal(&answer), "/plan takes nothing after it");

    // While moa answers, its busy answer; the row isn't drafting for it.
    let mut w = plan_world(|_| vec![]);
    w.prompt(ms, "what's up with Harbor site?");
    let before = w.st.central().prompts;
    let (answer, fx) = ask(&mut w, ms + MIN, user(), command("/plan"));
    assert_eq!(
        refusal(&answer),
        "moa is still answering; wait for it, or cancel it"
    );
    assert!(common::central::prompts_sent(&fx).is_empty());
    assert_eq!(w.st.central().prompts, before);
    assert_ne!(published(&w.st).state, DayState::Drafting);
}

/// `/plan` is sent as the user's own prompt, so a draft in its turn is a change even after
/// acceptance.
#[test]
fn a_draft_in_a_slash_plan_turn_is_a_change() {
    let mut w = plan_world(accepted_today);
    let ms = w.t(MIN);
    ask(&mut w, ms, user(), Op::PlanAsk(NoParams)).0.unwrap();
    let (answer, _) = ask(
        &mut w,
        ms + MIN,
        moa_caller(),
        draft_op(&[(2, "a")], &[], None),
    );
    assert_eq!(text(&answer), "a change to today's plan is ready: 1 line");
}

// ---------- the parked thing across a change and a re-apply ----------

/// Today's plan accepted with the parked offer of [`shown`] (task 4, a stalled one) at `ms`.
fn accepted_with_the_offer(ms: i64) -> World {
    let mut w = draft_world();
    assert_eq!(ms, w.t(MIN));
    accept(&mut w, ms, &[1], true).0.unwrap();
    assert!(record(&w).accepted.unwrap().offer_added);
    w
}

#[test]
fn a_redraft_keeps_the_offer_the_plan_was_accepted_with() {
    let mut w = draft_world();
    let ms = w.t(MIN);
    accept(&mut w, ms, &[1], true).0.unwrap();
    w.prompt(ms + MIN, "swap line 1 for Kiln data");
    // Task 4's new step moved it, so it hasn't stalled; the plan it was added by keeps it.
    let (answer, fx) = ask(
        &mut w,
        ms + 2 * MIN,
        moa_caller(),
        draft_op(
            &[(2, "Check the import")],
            &[],
            Some(offer(4, "pick the domain")),
        ),
    );
    assert_eq!(
        text(&answer),
        "a change to today's plan is ready: 1 line, a parked offer"
    );
    let change = saved(&fx).pop().unwrap().draft.unwrap();
    assert_eq!(change.offer.map(|o| o.task), Some(TaskId(4)));

    // Another fresh offer is still held to the rules.
    let (answer, fx) = ask(
        &mut w,
        ms + 3 * MIN,
        moa_caller(),
        draft_op(&[(2, "Check the import")], &[], Some(offer(1, "start it"))),
    );
    assert_eq!(
        text(&answer),
        "a change to today's plan is ready: 1 line; the parked offer was dropped: \
         task #1 hasn't stalled"
    );
    assert_eq!(saved(&fx).pop().unwrap().draft.unwrap().offer, None);
}

#[test]
fn reapplying_after_the_step_is_done_adds_no_second_step() {
    let done = |w: &mut World, ms: i64, id: i64| {
        let set = TaskSet {
            id,
            status: Some("done".into()),
            ..TaskSet::default()
        };
        ask(w, ms, user(), Op::TaskSet(set)).0.unwrap();
    };
    let ms = draft_world().t(MIN);

    // The parent is still open: the finished step stays the step.
    let mut w = accepted_with_the_offer(ms);
    let step = record(&w).accepted.unwrap().step.expect("a step");
    done(&mut w, ms + MIN, step.0);
    assert!(
        w.st.tasks()
            .any(|t| t.id == TaskId(4) && t.status.is_open())
    );
    let before = steps_of(&w, 4).len();
    let (answer, _) = accept(&mut w, ms + 2 * MIN, &[1, 3], true);
    assert_eq!(
        text(&answer),
        "today's plan is set: 2 lines and a parked thing"
    );
    assert_eq!(steps_of(&w, 4).len(), before, "no new task");
    assert_eq!(record(&w).accepted.unwrap().step, Some(step));

    // The parent closed with it: the step is kept as it is.
    let mut w = accepted_with_the_offer(ms);
    let step = record(&w).accepted.unwrap().step.expect("a step");
    done(&mut w, ms + MIN, 4);
    let (answer, _) = accept(&mut w, ms + 2 * MIN, &[1, 3], true);
    assert_eq!(
        text(&answer),
        "today's plan is set: 2 lines and a parked thing"
    );
    assert_eq!(record(&w).accepted.unwrap().step, Some(step));
}

#[test]
fn the_offer_taken_off_and_added_back_reuses_its_step() {
    let ms = draft_world().t(MIN);
    let mut w = accepted_with_the_offer(ms);
    let step = record(&w).accepted.unwrap().step.expect("a step");
    accept(&mut w, ms + MIN, &[1], false).0.unwrap();
    assert_eq!(record(&w).accepted.unwrap().step, None);
    accept(&mut w, ms + 2 * MIN, &[1], true).0.unwrap();

    let own: Vec<Task> = steps_of(&w, 4)
        .into_iter()
        .filter(|t| t.title == "pick the domain")
        .collect();
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(own[0].id, step);
    assert_eq!(own[0].today, Some(w.today()));
    assert_eq!(record(&w).accepted.unwrap().step, Some(step));
}

#[test]
fn a_new_first_step_for_the_same_task_is_created() {
    for finished in [true, false] {
        let ms = draft_world().t(MIN);
        let mut w = accepted_with_the_offer(ms);
        let old = record(&w).accepted.unwrap().step.expect("a step");
        if finished {
            let set = TaskSet {
                id: old.0,
                status: Some("done".into()),
                ..TaskSet::default()
            };
            ask(&mut w, ms + MIN, user(), Op::TaskSet(set)).0.unwrap();
        }
        // A change in a turn the user started offers task 4 with other words.
        w.prompt(ms + 2 * MIN, "give me another first step");
        let change = draft_op(&[(1, "a")], &[], Some(offer(4, "write the domain doc")));
        let (answer, _) = ask(&mut w, ms + 3 * MIN, moa_caller(), change);
        assert!(text(&answer).ends_with("a parked offer"), "{finished}");
        let seen = record(&w).draft.expect("a change").at.0;
        let op = accept_op(&w, seen, &[1], true);
        let (answer, _) = ask(&mut w, ms + 4 * MIN, user(), op);
        assert!(text(&answer).ends_with(" and a parked thing"), "{finished}");

        let new: Vec<Task> = steps_of(&w, 4)
            .into_iter()
            .filter(|t| t.title == "write the domain doc")
            .collect();
        assert_eq!(new.len(), 1, "{finished}: {new:?}");
        assert_eq!(new[0].today, Some(w.today()));
        assert_eq!(record(&w).accepted.unwrap().step, Some(new[0].id));
        let before = w.st.tasks().find(|t| t.id == old).unwrap();
        assert_eq!(before.title, "pick the domain");
        assert_eq!(before.status.is_open(), !finished, "{finished}");
        // A finished step is left as it is; an open one loses today's mark.
        assert_eq!(before.today, finished.then_some(w.today()), "{finished}");
    }
}
