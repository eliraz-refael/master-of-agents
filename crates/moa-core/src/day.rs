//! Where today's plan stands: the `day` topic's one row says whether moa is drafting the
//! plan, a draft is ready, the user accepted it, or said no plan today.

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::Now;
use crate::central::channel::Source;
use crate::model::{DayPlan, Draft, PlanStatus, TaskId};
use crate::op::OfferSpec;
use crate::stalled;
use crate::state::State;
use crate::time;

/// A plan has at most this many lines, spares, and characters in a reason or a step.
pub const MAX_LINES: usize = 3;
/// A plan has at most this many spares to swap in.
pub const MAX_SPARES: usize = 3;
/// A reason or a first step has at most this many characters.
pub const MAX_TEXT: usize = 80;

/// What `/plan` sends moa's agent, as the user's own prompt.
pub const PLAN_ASK: &str = "Please draft today's plan.";

/// The key of the `day` topic's one row.
pub const ROW_KEY: &str = "today";

/// Which state today's plan is in.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayState {
    /// moa's turn that drafts the plan is under way.
    Drafting,
    /// A draft waits for the user.
    Ready,
    /// The user accepted a plan.
    Accepted,
    /// The user said no plan today.
    NoneToday,
    /// Nothing yet.
    NoDraft,
}

/// The `day` topic's row (key [`ROW_KEY`]): today, where its plan stands, whether a change
/// to an accepted plan waits, and today's record.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DayRow {
    /// The local day the row is for.
    pub day: Date,
    pub state: DayState,
    /// A change to an accepted plan waits for the user.
    #[serde(default)]
    pub change: bool,
    /// Today's record, when there is one.
    #[serde(default)]
    pub plan: Option<DayPlan>,
}

/// The local day now.
pub fn today(state: &State) -> Date {
    time::local_day(state.now, &state.tz)
}

/// The draft the popup shows and Enter answers: the newest one, else the one accepted.
pub fn base(plan: &DayPlan) -> Option<&Draft> {
    plan.draft
        .as_ref()
        .or(plan.accepted.as_ref().map(|a| &a.drafted))
}

/// The prompt that drafts today's plan ([`crate::central::Moa::drafting`]) is pending, or
/// its turn is live.
pub fn drafting(state: &State) -> bool {
    let moa = state.central();
    let Some(n) = moa.drafting else {
        return false;
    };
    moa.pending.as_ref().is_some_and(|p| p.prompt == n)
        || moa
            .turn
            .as_ref()
            .is_some_and(|t| t.prompt == n && t.exited.is_none())
}

/// The `day` row now.
pub fn row(state: &State) -> DayRow {
    let day = today(state);
    let plan = state.day_plan(day);
    let (kind, change) = match plan {
        Some(p) if p.status == PlanStatus::Accepted => (DayState::Accepted, p.draft.is_some()),
        Some(p) if p.status == PlanStatus::Draft && p.draft.is_some() => (DayState::Ready, false),
        _ if drafting(state) => (DayState::Drafting, false),
        Some(p) if p.status == PlanStatus::NoneToday => (DayState::NoneToday, false),
        _ => (DayState::NoDraft, false),
    };
    DayRow {
        day,
        state: kind,
        change,
        plan: plan.cloned(),
    }
}

/// The live turn is one the user started (their prompt, or `/plan`), and its agent hasn't
/// exited: only then may moa change a plan the user already settled.
pub(crate) fn user_started(state: &State) -> bool {
    let turn = &state.central().turn;
    turn.as_ref()
        .is_some_and(|t| t.source == Source::You && t.exited.is_none())
}

/// The task yesterday's plan offered and the user didn't add: with an accepted plan, its
/// drafted offer unless it was added; with none, its draft's offer.
pub(crate) fn declined_yesterday(state: &State, today: Date) -> Option<TaskId> {
    let plan = state.day_plan(today.yesterday().ok()?)?;
    match &plan.accepted {
        Some(a) => a.drafted.offer.as_ref().filter(|_| !a.offer_added),
        None => plan.draft.as_ref()?.offer.as_ref(),
    }
    .map(|o| o.task)
}

/// Today's accepted plan added the parked offer of task `id`: its step moved the task, so it
/// no longer counts as stalled, and a change to the plan may still carry the offer.
fn added_today(state: &State, today: Date, id: TaskId) -> bool {
    state
        .day_plan(today)
        .and_then(|p| p.accepted.as_ref())
        .is_some_and(|a| a.offer_added && a.drafted.offer.as_ref().is_some_and(|o| o.task == id))
}

/// Why `offer` can't be kept, the first of: no first step, too long a step, a step of a
/// task, no project, not stalled, declined yesterday. The task is there and open already.
/// The offer today's plan was accepted with is neither unstalled nor declined.
pub(crate) fn offer_dropped(
    state: &State,
    now: &Now,
    today: Date,
    offer: &OfferSpec,
) -> Option<String> {
    let id = TaskId(offer.task);
    let task = state.tasks.get(&id)?;
    let step = offer.step.trim();
    Some(if step.is_empty() {
        "it needs a first step".to_string()
    } else if step.chars().count() > MAX_TEXT {
        format!("its first step is over {MAX_TEXT} characters")
    } else if task.parent_id.is_some() {
        format!("task #{id} is a step")
    } else if task.project_id.is_none() {
        format!("task #{id} has no project")
    } else if added_today(state, today, id) {
        return None;
    } else if stalled::stalled_days(task, state.last_movement(task), now).is_none() {
        format!("task #{id} hasn't stalled")
    } else if declined_yesterday(state, today) == Some(id) {
        format!("task #{id} was offered yesterday and not added")
    } else {
        return None;
    })
}
