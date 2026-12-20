//! Where today's plan stands: the `day` topic's one row says whether moa is drafting, a
//! draft is ready, the plan is accepted, the user said no plan today, or there is nothing.

mod common;

use common::at;
use common::central::{end_turn, play};
use common::tz;
use common::world::{MIN, World, five_due};
use jiff::civil::Date;
use moa_core::UtcMs;
use moa_core::central::opening::BRIEFED_KEY;
use moa_core::day::{DayRow, DayState, ROW_KEY};
use moa_core::effect::{Effect, Input, Publish, TimerKey, handle_checked};
use moa_core::model::{Accepted, DayPlan, Draft, PlanLine, PlanStatus, TaskId};
use moa_core::publish::Topic;
use moa_core::state::State;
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
