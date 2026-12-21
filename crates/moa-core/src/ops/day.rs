//! `plan.draft` and `plan.show`: moa's agent drafts today's plan (a draft the user accepts),
//! and either side reads where the day stands. A draft is checked whole, and saved by one
//! commit. `plan.accept`, `plan.none` and `plan.ask` are the user's side: one Enter starts the
//! day, "no plan today", and `/plan`, which asks moa for a draft.

use jiff::civil::Date;
use serde_json::json;

use super::tasks;
use crate::Now;
use crate::central::channel::Source;
use crate::central::{self, Waiter};
use crate::change::Change;
use crate::core::{Tx, unknown_message};
use crate::day::{
    self, DayState, MAX_LINES, MAX_SPARES, MAX_TEXT, PLAN_ASK, offer_dropped, user_started,
};
use crate::effect::Effect;
use crate::model::{Accepted, DayPlan, Draft, Offer, PlanLine, PlanStatus, TaskId};
use crate::op::{ConnId, Done, OfferSpec, OpError, PlanLineSpec, ReqId, TaskAdd, TaskSet};
use crate::state::{Caller, State};
use crate::time;

/// What anyone but moa's agent hears of `plan.draft`.
const ONLY_MOA: &str = "only moa drafts the day's plan";
/// What moa's agent hears of a draft after the user accepted today's plan, in a turn the user
/// didn't start.
const SET: &str = "today's plan is set; moa changes it only when the user asks";
/// What it hears after the user said no plan today.
const NONE_TODAY: &str = "the user said no plan today; moa drafts one only when the user asks";

/// What moa's agent hears of `plan.accept` and `plan.none`.
const ONLY_USER: &str = "only the user decides today's plan";
/// What it hears of `plan.ask`.
const ONLY_USER_ASKS: &str = "only the user asks moa for today's plan";
/// What the user hears of a plan for another day.
const OTHER_DAY: &str = "that plan was for another day; look again";
/// What the user hears of "no plan today" once the plan is set.
const ALREADY_SET: &str = "today's plan is set; take a line off in the plan panel with o";

pub(crate) fn draft(
    state: &mut State,
    tx: &mut Tx,
    caller: &Caller,
    now: &Now,
    lines: Vec<PlanLineSpec>,
    spares: Vec<PlanLineSpec>,
    offer: Option<OfferSpec>,
) -> Result<Done, OpError> {
    if *caller != Caller::Moa {
        return Err(OpError(ONLY_MOA.into()));
    }
    if lines.len() > MAX_LINES {
        return Err(OpError(format!("a plan has at most {MAX_LINES} lines")));
    }
    if spares.len() > MAX_SPARES {
        return Err(OpError(format!("a plan has at most {MAX_SPARES} spares")));
    }
    let mut seen = Vec::new();
    let lines = entries(state, lines, &mut seen)?;
    let spares = entries(state, spares, &mut seen)?;
    if let Some(o) = &offer {
        open_task(state, &mut seen, TaskId(o.task))?;
    }
    let today = now.local_day;
    let plan = state.day_plan(today);
    let accepted = plan.is_some_and(|p| p.status == PlanStatus::Accepted);
    if !user_started(state) {
        match plan.map(|p| p.status) {
            Some(PlanStatus::Accepted) => return Err(OpError(SET.into())),
            Some(PlanStatus::NoneToday) => return Err(OpError(NONE_TODAY.into())),
            _ => {}
        }
    }
    let dropped = offer
        .as_ref()
        .and_then(|o| offer_dropped(state, now, today, o));
    let offer = offer.filter(|_| dropped.is_none()).map(|o| Offer {
        task: TaskId(o.task),
        step: o.step.trim().to_string(),
    });
    let summary = summary(lines.len(), spares.len(), offer.is_some());
    let draft = Draft {
        lines,
        spares,
        offer,
        at: now.wall,
    };
    let record = match plan {
        Some(p) => DayPlan {
            status: if accepted {
                PlanStatus::Accepted
            } else {
                PlanStatus::Draft
            },
            draft: Some(draft),
            updated_at: now.wall,
            ..p.clone()
        },
        None => DayPlan {
            day: today,
            status: PlanStatus::Draft,
            draft: Some(draft),
            accepted: None,
            created_at: now.wall,
            updated_at: now.wall,
        },
    };
    let data = json!({ "plan": record, "dropped": dropped });
    tx.commit(state, vec![Change::DayPlan(record)])?;
    let mut text = match accepted {
        true => format!("a change to today's plan is ready: {summary}"),
        false => format!("today's draft is ready: {summary}"),
    };
    if let Some(why) = &dropped {
        text.push_str(&format!("; the parked offer was dropped: {why}"));
    }
    Ok(Done { text, data })
}

/// The lines or spares `specs` make: each task there and open, each reason trimmed and
/// 1 to [`MAX_TEXT`] characters, no task twice. `seen` holds the tasks of the plan so far.
fn entries(
    state: &State,
    specs: Vec<PlanLineSpec>,
    seen: &mut Vec<TaskId>,
) -> Result<Vec<PlanLine>, OpError> {
    specs
        .into_iter()
        .map(|s| {
            let task = TaskId(s.task);
            open_task(state, seen, task)?;
            let reason = s.reason.trim();
            if reason.is_empty() {
                return Err(OpError(format!("task #{task} needs a reason")));
            }
            if reason.chars().count() > MAX_TEXT {
                return Err(OpError(format!(
                    "a reason is at most {MAX_TEXT} characters"
                )));
            }
            Ok(PlanLine {
                task,
                reason: reason.to_string(),
            })
        })
        .collect()
}

/// Task `id` is there, open, and not in the plan yet; it is noted in `seen`.
fn open_task(state: &State, seen: &mut Vec<TaskId>, id: TaskId) -> Result<(), OpError> {
    let t = state
        .tasks
        .get(&id)
        .ok_or_else(|| OpError(format!("no task #{id}")))?;
    if !t.status.is_open() {
        return Err(OpError(format!(
            "task #{id} is {}; a plan holds open tasks",
            t.status
        )));
    }
    if seen.contains(&id) {
        return Err(OpError(format!("task #{id} is in the plan twice")));
    }
    seen.push(id);
    Ok(())
}

/// `1 line, 2 spares, a parked offer`.
fn summary(lines: usize, spares: usize, offer: bool) -> String {
    let mut text = match lines {
        1 => "1 line".to_string(),
        n => format!("{n} lines"),
    };
    match spares {
        0 => {}
        1 => text.push_str(", 1 spare"),
        n => text.push_str(&format!(", {n} spares")),
    }
    if offer {
        text.push_str(", a parked offer");
    }
    text
}

pub(crate) fn show(state: &State) -> Result<Done, OpError> {
    let row = day::row(state);
    let word = match row.state {
        DayState::Drafting => "moa is drafting",
        DayState::Ready => "moa's draft",
        DayState::Accepted if row.change => "accepted; a change waits",
        DayState::Accepted => "accepted",
        DayState::NoneToday => "no plan today",
        DayState::NoDraft => "no plan yet",
    };
    let mut text = format!("today, {}: {word}", row.day.strftime("%a %d %b"));
    if let Some(plan) = &row.plan {
        match &plan.accepted {
            Some(a) => {
                let drafted = &a.drafted;
                let reasons: Vec<&PlanLine> = drafted.lines.iter().chain(&drafted.spares).collect();
                for (n, id) in a.lines.iter().enumerate() {
                    let reason = reasons
                        .iter()
                        .find(|l| l.task == *id)
                        .map(|l| l.reason.as_str());
                    text.push_str(&format!(
                        "\n{}",
                        entry(state, &format!("{}", n + 1), *id, reason)
                    ));
                }
                // "added" only when the step exists: the offer may have been asked for and
                // no step made.
                if let Some(o) = drafted.offer.as_ref().filter(|_| a.offer_added) {
                    let added = if a.step.is_some() { " (added)" } else { "" };
                    text.push_str(&format!("\n{}{added}", parked(state, o)));
                }
                if let Some(d) = &plan.draft {
                    text.push_str("\nchange:");
                    text.push_str(&draft_lines(state, d));
                }
            }
            None => {
                if let Some(d) = &plan.draft {
                    text.push_str(&draft_lines(state, d));
                }
            }
        }
    }
    Ok(Done {
        text,
        data: serde_json::to_value(&row).unwrap_or_default(),
    })
}

/// A draft's lines, spares and offer, one line each, each after a line break.
fn draft_lines(state: &State, d: &Draft) -> String {
    let lines = d
        .lines
        .iter()
        .enumerate()
        .map(|(n, l)| entry(state, &format!("{}", n + 1), l.task, Some(&l.reason)));
    let spares = d
        .spares
        .iter()
        .map(|l| entry(state, "spare", l.task, Some(&l.reason)));
    let offer = d.offer.iter().map(|o| parked(state, o));
    lines
        .chain(spares)
        .chain(offer)
        .map(|l| format!("\n{l}"))
        .collect()
}

/// `{lead} #{id} {title} · {reason}`; a task that is gone has no title.
fn entry(state: &State, lead: &str, id: TaskId, reason: Option<&str>) -> String {
    let mut line = format!("{lead} #{id}{}", title(state, id));
    if let Some(reason) = reason {
        line.push_str(&format!(" · {reason}"));
    }
    line
}

/// `parked #{id} {title}: {step}`.
fn parked(state: &State, o: &Offer) -> String {
    format!("parked #{}{}: {}", o.task, title(state, o.task), o.step)
}

/// ` {title}` of task `id`, or nothing when it is gone.
fn title(state: &State, id: TaskId) -> String {
    state
        .tasks
        .get(&id)
        .map(|t| format!(" {}", t.title))
        .unwrap_or_default()
}

/// `day` is today's date.
fn is_today(now: &Now, day: &str) -> Result<Date, OpError> {
    match time::parse_date(day) {
        Ok(d) if d == now.local_day => Ok(d),
        _ => Err(OpError(OTHER_DAY.into())),
    }
}

/// The user starts the day: `lines` of the draft the popup showed (`seen` is its `at`) are
/// marked for today, and the parked offer's first step is added when `offer`. Every check
/// comes first; after that nothing is refused. A task closed or gone since is skipped, and a
/// sub-op that fails is told in the answer, as a card's yes tells it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn accept(
    state: &mut State,
    tx: &mut Tx,
    caller: &Caller,
    now: &Now,
    day: &str,
    seen: i64,
    lines: &[i64],
    offer: bool,
) -> Result<Done, OpError> {
    if *caller == Caller::Moa {
        return Err(OpError(ONLY_USER.into()));
    }
    let today = is_today(now, day)?;
    let plan = state
        .day_plan(today)
        .and_then(|p| day::base(p).map(|d| (p.clone(), d.clone())));
    let Some((plan, base)) = plan else {
        return Err(OpError("there's no plan for today yet".into()));
    };
    // Before any task is marked: the marks would commit and then the record's own write be
    // refused.
    if state.is_unknown("day_plans", &today.to_string()) {
        return Err(OpError(unknown_message(
            state,
            "day_plans",
            &today.to_string(),
        )));
    }
    if base.at.0 != seen {
        return Err(OpError(
            "moa changed the plan while it was open; look again".into(),
        ));
    }
    if lines.len() > MAX_LINES {
        return Err(OpError(format!("a plan has at most {MAX_LINES} lines")));
    }
    let ids: Vec<TaskId> = lines.iter().map(|id| TaskId(*id)).collect();
    for (n, id) in ids.iter().enumerate() {
        if ids[..n].contains(id) {
            return Err(OpError(format!("task #{id} is in the plan twice")));
        }
    }
    let drafted = |id: &TaskId| base.lines.iter().chain(&base.spares).any(|l| l.task == *id);
    if let Some(id) = ids.iter().find(|id| !drafted(id)) {
        return Err(OpError(format!("task #{id} isn't in moa's draft")));
    }
    let parked = base.offer.as_ref().filter(|_| offer);
    if offer && parked.is_none() {
        return Err(OpError("this plan has no parked offer".into()));
    }

    let previous = plan.accepted.as_ref();
    let mut failed = Vec::new();
    // The lines first, in order; then what the last Enter marked and this one doesn't.
    for id in &ids {
        mark(state, tx, now, today, *id, true, &mut failed);
    }
    for id in previous
        .iter()
        .flat_map(|a| &a.lines)
        .filter(|id| !ids.contains(id))
    {
        mark(state, tx, now, today, *id, false, &mut failed);
    }
    let old_step = previous.and_then(|a| a.step);
    let step = match parked {
        Some(o) => parked_step(state, tx, now, today, o, old_step, &mut failed),
        None => {
            if let Some(id) = old_step {
                mark(state, tx, now, today, id, false, &mut failed);
            }
            None
        }
    };

    let record = DayPlan {
        status: PlanStatus::Accepted,
        draft: None,
        accepted: Some(Accepted {
            drafted: base,
            lines: ids,
            offer_added: offer,
            step,
            at: now.wall,
        }),
        updated_at: now.wall,
        ..plan
    };
    tx.commit(state, vec![Change::DayPlan(record)])?;
    let mut text = format!("today's plan is set: {}", summary(lines.len(), 0, false));
    if step.is_some() {
        text.push_str(" and a parked thing");
    }
    if !failed.is_empty() {
        text.push_str(&format!("; but {}", failed.join("; ")));
    }
    let data = serde_json::to_value(day::row(state)).unwrap_or_default();
    Ok(Done { text, data })
}

/// Task `id`, when it is open, is marked for today (`on`) or not. One that is closed or gone,
/// or already so, is left alone. A `task set` that fails is noted in `failed`.
fn mark(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    today: Date,
    id: TaskId,
    on: bool,
    failed: &mut Vec<String>,
) {
    let Some(t) = state.tasks.get(&id) else {
        return;
    };
    if !t.status.is_open() || (t.today == Some(today)) == on {
        return;
    }
    let set = TaskSet {
        id: id.0,
        today: on,
        not_today: !on,
        ..TaskSet::default()
    };
    if let Err(why) = tasks::set(state, tx, now, &set) {
        let flag = if on { "--today" } else { "--not-today" };
        failed.push(format!("task set {id} {flag}: {why}", why = why.0));
    }
}

/// The offer's first step, marked for today: the one the last Enter added when it is still
/// there, under the offer's task and with the offer's words (one closed since stays the step,
/// as it is); else an open step of the task with the offer's words (one an earlier Enter added and a later one took
/// off); else a new one under the task, when the task is open and in a project. A step the
/// last Enter added and this one doesn't keep is let go.
fn parked_step(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    today: Date,
    o: &Offer,
    old: Option<TaskId>,
    failed: &mut Vec<String>,
) -> Option<TaskId> {
    let kept = old.filter(|id| {
        state
            .tasks
            .get(id)
            .is_some_and(|t| t.parent_id == Some(o.task) && t.title == o.step)
    });
    let reusable = kept.or_else(|| {
        state
            .steps_of(o.task)
            .iter()
            .find(|t| t.status.is_open() && t.title == o.step)
            .map(|t| t.id)
    });
    if let Some(id) = old.filter(|id| Some(*id) != reusable) {
        mark(state, tx, now, today, id, false, failed);
    }
    if let Some(id) = reusable {
        mark(state, tx, now, today, id, true, failed);
        return Some(id);
    }
    let parent = state.tasks.get(&o.task).filter(|t| t.status.is_open())?;
    let project = state.projects.get(&parent.project_id?)?.name.clone();
    let add = TaskAdd {
        project,
        title: o.step.clone(),
        today: true,
        under: Some(o.task),
        ..TaskAdd::default()
    };
    match tasks::add(state, tx, now, &add) {
        Ok(done) => done.data["id"].as_i64().map(TaskId),
        Err(why) => {
            failed.push(format!("task add --under {}: {}", o.task, why.0));
            None
        }
    }
}

/// The user says no plan today. A draft stays as it was, for tomorrow's rotation.
pub(crate) fn none(
    state: &mut State,
    tx: &mut Tx,
    caller: &Caller,
    now: &Now,
    day: &str,
) -> Result<Done, OpError> {
    if *caller == Caller::Moa {
        return Err(OpError(ONLY_USER.into()));
    }
    let today = is_today(now, day)?;
    let plan = state.day_plan(today);
    if plan.is_some_and(|p| p.status == PlanStatus::Accepted) {
        return Err(OpError(ALREADY_SET.into()));
    }
    let record = match plan {
        Some(p) => DayPlan {
            status: PlanStatus::NoneToday,
            updated_at: now.wall,
            ..p.clone()
        },
        None => DayPlan {
            day: today,
            status: PlanStatus::NoneToday,
            draft: None,
            accepted: None,
            created_at: now.wall,
            updated_at: now.wall,
        },
    };
    tx.commit(state, vec![Change::DayPlan(record)])?;
    let data = serde_json::to_value(day::row(state)).unwrap_or_default();
    Ok(Done {
        text: "no plan today".into(),
        data,
    })
}

/// `/plan`: moa's agent is asked, as the user, to draft today's plan. When it takes the
/// prompt, that prompt is the one drafting the day. Answered as a console prompt is.
pub(crate) fn ask(
    state: &mut State,
    now: &Now,
    conn: ConnId,
    req: ReqId,
    caller: &Caller,
) -> Vec<Effect> {
    if *caller == Caller::Moa {
        let result = Err(OpError(ONLY_USER_ASKS.into()));
        return vec![Effect::Reply { conn, req, result }];
    }
    let before = state.central.prompts;
    let waiter = Waiter {
        conn,
        req,
        wait: false,
    };
    let fx = central::send(state, now, Source::You, PLAN_ASK.into(), Some(waiter));
    if state.central.prompts != before {
        state.central.drafting = Some(state.central.prompts);
    }
    fx
}
