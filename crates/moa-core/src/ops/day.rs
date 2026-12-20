//! `plan.draft` and `plan.show`: moa's agent drafts today's plan (a draft the user accepts),
//! and either side reads where the day stands. A draft is checked whole, and saved by one
//! commit.

use serde_json::json;

use crate::Now;
use crate::change::Change;
use crate::core::Tx;
use crate::day::{self, DayState, MAX_LINES, MAX_SPARES, MAX_TEXT, offer_dropped, user_started};
use crate::model::{DayPlan, Draft, Offer, PlanLine, PlanStatus, TaskId};
use crate::op::{Done, OfferSpec, OpError, PlanLineSpec};
use crate::state::{Caller, State};

/// What anyone but moa's agent hears of `plan.draft`.
const ONLY_MOA: &str = "only moa drafts the day's plan";
/// What moa's agent hears of a draft after the user accepted today's plan, in a turn the user
/// didn't start.
const SET: &str = "today's plan is set; moa changes it only when the user asks";
/// What it hears after the user said no plan today.
const NONE_TODAY: &str = "the user said no plan today; moa drafts one only when the user asks";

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
                if let Some(o) = drafted.offer.as_ref().filter(|_| a.offer_added) {
                    text.push_str(&format!("\n{} (added)", parked(state, o)));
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
