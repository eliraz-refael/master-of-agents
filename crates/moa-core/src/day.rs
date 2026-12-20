//! Where today's plan stands: the `day` topic's one row says whether moa is drafting the
//! plan, a draft is ready, the user accepted it, or said no plan today.

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::model::{DayPlan, Draft, PlanStatus};
use crate::state::State;
use crate::time;

/// A plan has at most this many lines, spares, and characters in a reason or a step.
pub const MAX_LINES: usize = 3;
pub const MAX_SPARES: usize = 3;
pub const MAX_TEXT: usize = 80;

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
    pub day: Date,
    pub state: DayState,
    #[serde(default)]
    pub change: bool,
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
    let (state, change) = match plan {
        Some(p) if p.status == PlanStatus::Accepted => (DayState::Accepted, p.draft.is_some()),
        Some(p) if p.status == PlanStatus::Draft && p.draft.is_some() => (DayState::Ready, false),
        _ if drafting(state) => (DayState::Drafting, false),
        Some(p) if p.status == PlanStatus::NoneToday => (DayState::NoneToday, false),
        _ => (DayState::NoDraft, false),
    };
    DayRow {
        day,
        state,
        change,
        plan: plan.cloned(),
    }
}
