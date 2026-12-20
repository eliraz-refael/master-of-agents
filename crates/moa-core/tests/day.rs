//! Where today's plan stands: the `day` topic's one row says whether moa is drafting, a
//! draft is ready, the plan is accepted, the user said no plan today, or there is nothing.

mod common;

use common::at;
use common::central::{end_turn, play};
use common::tz;
use common::world::{DAY, HOUR, MIN, World, five_due, project, task};
use common::{changes, replies};
use jiff::civil::Date;
use moa_core::UtcMs;
use moa_core::central::channel::Source;
use moa_core::central::opening::BRIEFED_KEY;
use moa_core::change::Change;
use moa_core::day::{DayRow, DayState, ROW_KEY};
use moa_core::effect::{Effect, Input, Publish, TimerKey, handle_checked};
use moa_core::model::{
    Accepted, DayPlan, Draft, Offer, PlanLine, PlanStatus, ProjectId, Task, TaskId, TaskStatus,
};
use moa_core::op::{Done, NoParams, OfferSpec, Op, OpError, PlanLineSpec};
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
