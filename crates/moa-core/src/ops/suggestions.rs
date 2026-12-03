//! `suggest`, and `suggestion yes|no|later|ls` and `suggestion.choose`. A suggestion is moa's
//! proposal with buttons; `yes` runs its actions in-process, through the same `ops::run` and
//! the same transaction as a typed command, so the whole answer is one `Persist`. A `yes`
//! with no actions waits for moa instead ([`YES_WAITING`]): the channel carries it to moa's
//! agent (D5). A `term close` is checked here instead, and its terminal starts closing once
//! that `Persist` is made.
//!
//! A card has labelled choices instead of yes, later and no, each with its own actions, and
//! moa's own "not now". Choosing one runs its actions as a yes runs a plain card's. A card
//! may coach a task (`--task`): it writes the task's history (`carded`, then `chose`,
//! `not_now` or `ignored`), and a new card for the task replaces its open one.

use std::path::Path;

use serde_json::json;

use super::launch::title_of;
use super::tasks::history_row;
use super::{brain_row, run, term};
use crate::Now;
use crate::activity;
use crate::central;
use crate::change::Change;
use crate::core::{Tx, unknown_message};
use crate::effect::{Effect, LogLevel};
use crate::model::{
    CLOSED_IGNORED, CLOSED_NOT_NOW, Choice, HistoryKind, SessionId, Suggestion, SuggestionAction,
    SuggestionId, SuggestionStatus, TaskId, YES_DONE, YES_WAITING,
};
use crate::op::{Answer, ChoiceSpec, Done, Op, OpError};
use crate::state::{Caller, State, Table, suggestion_key};
use crate::terminals;
use crate::tmux::link::log;

const ANSWER_USAGE: &str = "moactl suggestion yes|no|later ID";
/// What moa's own `suggestion yes` hears: a yes is the user's word, never moa's.
const ONLY_THE_USER: &str = "only the user says yes to a suggestion";
/// What a yes with no actions to run hears: moa's agent hears of it (D5).
const PLAIN_YES: &str = "yes; moa acts on it when it's free";
/// Why an open suggestion can't be run, as `Startup` records it.
pub(crate) const INVALID: &str = "an action doesn't parse as moactl";
/// What moa's own choice on a card hears: a labelled choice is the user's word.
const ONLY_THE_USER_CHOOSES: &str = "only the user chooses on a card";
/// The most choices a card has: one per key, `1`-`9`.
const MAX_CHOICES: usize = 9;
/// The longest label a choice has, in characters.
const LABEL_MAX: usize = 40;
/// The choice moa adds to every card, answered with `n` too.
const NOT_NOW: &str = "not now";

/// Splits a typed action (or a console command after its `/`) into verb and arguments.
pub(crate) fn split(act: &str) -> Result<SuggestionAction, String> {
    let mut words = shell_words::split(act).map_err(|e| e.to_string())?;
    // An empty action has no verb; the grammar refuses it with its list of verbs.
    let verb = if words.is_empty() {
        String::new()
    } else {
        words.remove(0)
    };
    Ok(SuggestionAction { verb, args: words })
}

/// Whether `Startup` should flag this suggestion: still waiting, not flagged, has actions,
/// and one of them doesn't parse. A row loaded with a default for an unknown value is left
/// alone, since a write would overwrite what the newer build stored.
///
/// Startup flags only once. If its commit later fails and the core reloads, the flag is gone
/// from memory; that is accepted, because `yes` parses every action again and records a bad
/// one as a failure instead of running it.
pub(crate) fn startup_flags(state: &State) -> Vec<Suggestion> {
    let deps = state.deps();
    let Some(parse) = deps.parse_action else {
        return Vec::new();
    };
    state
        .suggestions()
        .filter(|s| waiting(s))
        .filter(|s| s.actions_invalid.is_none() && every_action(s).next().is_some())
        .filter(|s| !state.suggestion_unknown(s.id))
        .filter(|s| every_action(s).any(|a| parse(a, &deps.home).is_err()))
        .map(|s| {
            let mut s = s.clone();
            s.actions_invalid = Some(INVALID.to_string());
            s
        })
        .collect()
}

/// Every action a suggestion could run: a plain one's, else every choice's.
fn every_action(s: &Suggestion) -> impl Iterator<Item = &SuggestionAction> {
    s.actions
        .iter()
        .chain(s.choices.iter().flat_map(|c| c.actions.iter()))
}

/// Open or later: not answered for good yet.
fn waiting(s: &Suggestion) -> bool {
    matches!(s.status, SuggestionStatus::Open | SuggestionStatus::Later)
}

pub(crate) fn suggest(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    text: &str,
    actions: &[String],
    task: Option<i64>,
    choices: &[ChoiceSpec],
) -> Result<Done, OpError> {
    let offer = offered(state, actions, task, choices)?;
    let (row, replaced, changes) = match made(state, tx, now, text, offer) {
        Ok(made) => made,
        Err(dup) => {
            return Ok(Done {
                text: format!("already suggested (#{dup})"),
                data: json!({ "id": dup, "duplicate": true }),
            });
        }
    };
    let data = serde_json::to_value(&row).unwrap_or_default();
    tx.commit(state, changes)?;
    let text = if row.choices.is_empty() {
        format!(
            "suggestion #{}: the user sees it with yes / later / no buttons",
            row.id
        )
    } else {
        let mut text = format!(
            "suggestion #{}: the user sees it with buttons {}",
            row.id,
            buttons(&row.choices)
        );
        if !replaced.is_empty() {
            let ids: Vec<String> = replaced.iter().map(|id| format!("#{id}")).collect();
            text.push_str(&format!("; it replaces {}", ids.join(", ")));
        }
        text
    };
    Ok(Done { text, data })
}

/// What a new suggestion offers: a plain one's actions, or a card's choices and the task it
/// coaches.
#[derive(Default)]
struct Offer {
    actions: Vec<SuggestionAction>,
    task: Option<TaskId>,
    choices: Vec<Choice>,
}

/// `suggest`'s offer, checked: the card's shape, its labels, its task and every action. An
/// `Err` is refused before anything is built.
fn offered(
    state: &State,
    actions: &[String],
    task: Option<i64>,
    choices: &[ChoiceSpec],
) -> Result<Offer, OpError> {
    if choices.is_empty() {
        if task.is_some() {
            return Err(OpError("--task needs --choice".into()));
        }
        return Ok(Offer {
            actions: checked(state, actions)?,
            ..Offer::default()
        });
    }
    if !actions.is_empty() {
        return Err(OpError(
            "a card with --choice has no --do of its own: each --do goes with its --choice".into(),
        ));
    }
    if choices.len() > MAX_CHOICES {
        return Err(OpError(format!("a card has at most {MAX_CHOICES} choices")));
    }
    let mut labels: Vec<String> = Vec::with_capacity(choices.len());
    for c in choices {
        let label = c.label.trim();
        label_ok(label)?;
        let lower = label.to_lowercase();
        if labels.iter().any(|l| l.to_lowercase() == lower) {
            return Err(OpError(format!("two choices are labelled '{label}'")));
        }
        labels.push(label.to_string());
    }
    let task = task.map(|id| open_task(state, TaskId(id))).transpose()?;
    let choices = choices
        .iter()
        .zip(labels)
        .map(|(c, label)| {
            Ok(Choice {
                label,
                actions: checked(state, &c.actions)?,
            })
        })
        .collect::<Result<Vec<_>, OpError>>()?;
    Ok(Offer {
        actions: Vec::new(),
        task,
        choices,
    })
}

/// A choice's label, trimmed: not empty, on one line with no control character, at most
/// [`LABEL_MAX`] characters, and never a key
/// of its own (`1`-`9`, `n`) or moa's "not now".
fn label_ok(label: &str) -> Result<(), OpError> {
    if label.is_empty() {
        return Err(OpError("a choice needs a label".into()));
    }
    if label.chars().any(char::is_control) {
        return Err(OpError(format!(
            "choice '{}' has a line break or control character",
            label.escape_debug()
        )));
    }
    if label.chars().count() > LABEL_MAX {
        return Err(OpError(format!(
            "choice '{label}' is over {LABEL_MAX} characters"
        )));
    }
    if label.chars().all(|c| c.is_ascii_digit()) {
        return Err(OpError(format!(
            "choice '{label}' can't be a number: 1-9 pick a choice by its place"
        )));
    }
    if is_not_now(label) {
        return Err(OpError(format!(
            "choice '{label}' is moa's own: n and not now are always there"
        )));
    }
    Ok(())
}

/// `n` or `not now`, ignoring case.
fn is_not_now(word: &str) -> bool {
    word.eq_ignore_ascii_case("n") || word.eq_ignore_ascii_case(NOT_NOW)
}

/// Task `id`, which a card coaches: there, and not done or dropped.
fn open_task(state: &State, id: TaskId) -> Result<TaskId, OpError> {
    let t = state
        .tasks
        .get(&id)
        .ok_or_else(|| OpError(format!("no task #{id}")))?;
    if !t.status.is_open() {
        return Err(OpError(format!("task #{id} is closed")));
    }
    Ok(id)
}

/// A card's buttons, as `suggest` and a choice it doesn't know list them: `1 do that, 2 help
/// me buy it, n not now`.
fn buttons(choices: &[Choice]) -> String {
    let mut all: Vec<String> = choices
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{} {}", i + 1, c.label))
        .collect();
    all.push(format!("n {NOT_NOW}"));
    all.join(", ")
}

/// Closes task `task`'s open cards (open or later) as `ignored`, each with an `ignored`
/// history row whose detail is `#ID`: when a new card replaces one, and when the task's next
/// look comes ([`central::look`]). The ids it closes, and the changes, for the caller to
/// commit. A row this build loaded with a default is never written back.
pub(crate) fn close_open_cards(
    state: &State,
    tx: &mut Tx,
    now: &Now,
    task: TaskId,
) -> (Vec<SuggestionId>, Vec<Change>) {
    let open: Vec<Suggestion> = state
        .suggestions()
        .filter(|s| s.task_id == Some(task) && waiting(s))
        .filter(|s| !state.suggestion_unknown(s.id))
        .cloned()
        .collect();
    let mut closed = Vec::new();
    let mut changes = Vec::new();
    for mut old in open {
        old.status = SuggestionStatus::Closed;
        old.result = Some(CLOSED_IGNORED.to_string());
        old.resolved_at = Some(now.wall);
        let detail = Some(format!("#{}", old.id));
        closed.push(old.id);
        changes.push(Change::Suggestion(old));
        changes.push(history_row(
            state,
            tx,
            now,
            task,
            HistoryKind::Ignored,
            detail,
        ));
    }
    (closed, changes)
}

/// `actions` checked against the moactl grammar now, so a bad one fails for moa, not later
/// for the user.
fn checked(state: &State, actions: &[String]) -> Result<Vec<SuggestionAction>, OpError> {
    if actions.is_empty() {
        return Ok(Vec::new());
    }
    let deps = state.deps();
    let Some(parse) = deps.parse_action else {
        return Err(OpError("suggestions need the moactl grammar".into()));
    };
    actions
        .iter()
        .map(|act| {
            split(act)
                .and_then(|a| parse(&a, &deps.home).map(|_| a))
                .map_err(|why| OpError(format!("--do '{act}': {why}")))
        })
        .collect()
}

/// A new open suggestion `text` and what saves it: its row, moa's activity line and its card
/// in the console (D7), for the caller to commit. A card for a task closes the task's open
/// card first, as `ignored` (the ids it closes come back), and writes `carded`. `Err` is the
/// open suggestion with the same text for the same task (or none), which a new one would
/// only repeat; it closes nothing.
fn made(
    state: &State,
    tx: &mut Tx,
    now: &Now,
    text: &str,
    offer: Offer,
) -> Result<(Suggestion, Vec<SuggestionId>, Vec<Change>), SuggestionId> {
    if let Some(dup) = state
        .suggestions()
        .find(|s| s.status == SuggestionStatus::Open && s.text == text && s.task_id == offer.task)
    {
        return Err(dup.id);
    }
    let (replaced, mut changes) = match offer.task {
        Some(task) => close_open_cards(state, tx, now, task),
        None => (Vec::new(), Vec::new()),
    };
    let id = SuggestionId(tx.next_id(state, Table::Suggestion));
    let row = Suggestion {
        id,
        text: text.to_string(),
        status: SuggestionStatus::Open,
        actions: offer.actions,
        actions_raw: None,
        actions_invalid: None,
        result: None,
        created_at: now.wall,
        resolved_at: None,
        task_id: offer.task,
        choices: offer.choices,
        chosen: None,
    };
    let activity = brain_row(state, tx, now, activity::suggests(id.0, text));
    changes.push(Change::Suggestion(row.clone()));
    changes.push(activity);
    // With no thread, the today view shows it all the same.
    if let Some(thread) = central::card_thread(state) {
        let card = central::suggestion_card(state, tx, &thread, id, text);
        changes.push(Change::Feed(card));
    }
    if let Some(task) = offer.task {
        let detail = Some(format!("#{id}"));
        changes.push(history_row(
            state,
            tx,
            now,
            task,
            HistoryKind::Carded,
            detail,
        ));
    }
    Ok((row, replaced, changes))
}

/// moa's offer to close the open terminals of sessions `ids`, just `done` (`closed` or
/// `archived`) (D9): one suggestion made as [`suggest`] makes it, with a `term close` per
/// terminal, for the caller to commit with what it did. Nothing when they have none open, or
/// an open suggestion has the same text; an action that doesn't check is a warning in
/// `logs`. moa closes none unasked.
pub(crate) fn close_offer(
    state: &State,
    tx: &mut Tx,
    now: &Now,
    ids: &[SessionId],
    done: &str,
    logs: &mut Vec<Effect>,
) -> Vec<Change> {
    let open = terminals::of_sessions(state, ids);
    if open.is_empty() {
        return Vec::new();
    }
    let actions: Vec<String> = open
        .iter()
        .map(|t| format!("term close {}", t.id.0))
        .collect();
    let parsed = match checked(state, &actions) {
        Ok(parsed) => parsed,
        Err(why) => {
            let ids: Vec<String> = ids.iter().map(SessionId::to_string).collect();
            logs.push(log(
                LogLevel::Warn,
                format!(
                    "no offer to close the terminals of sessions {}: {}",
                    ids.join(", "),
                    why.0
                ),
            ));
            return Vec::new();
        }
    };
    let names: Vec<&str> = open.iter().map(|t| t.name.as_str()).collect();
    let mut owners: Vec<SessionId> = open.iter().filter_map(|t| t.session_id).collect();
    owners.sort();
    owners.dedup();
    let text = match owners[..] {
        [one] => {
            let title = state
                .session(one)
                .map(|s| title_of(state, s))
                .unwrap_or_else(|| state.handle_of(one));
            match names[..] {
                [name] => format!("{title} is {done}. Close its terminal {name} too?"),
                _ => format!(
                    "{title} is {done}. Close its {} terminals too ({})?",
                    names.len(),
                    listed(&names)
                ),
            }
        }
        _ => format!(
            "You {done} {} sessions with open terminals. Close their {} terminals too ({})?",
            owners.len(),
            names.len(),
            listed(&names)
        ),
    };
    let offer = Offer {
        actions: parsed,
        ..Offer::default()
    };
    made(state, tx, now, &text, offer)
        .map(|(_, _, changes)| changes)
        .unwrap_or_default()
}

/// An offer's terminal names: the first three, then `…` when there are more.
fn listed(names: &[&str]) -> String {
    let mut list = names.iter().take(3).copied().collect::<Vec<_>>().join(", ");
    if names.len() > 3 {
        list.push('…');
    }
    list
}

pub(crate) fn ls(state: &State) -> Result<Done, OpError> {
    let open: Vec<&Suggestion> = state.suggestions().filter(|s| waiting(s)).collect();
    let lines: Vec<String> = open
        .iter()
        .map(|s| {
            let mut line = format!("#{} [{}] {}", s.id, s.status, s.text);
            if !s.choices.is_empty() {
                listed_choices(s, &mut line);
            } else if let Some(why) = &s.actions_invalid {
                line.push_str(&format!("  (yes can't run its actions: {why})"));
            } else if !s.actions.is_empty() {
                let acts: Vec<String> = s.actions.iter().map(SuggestionAction::line).collect();
                line.push_str(&format!("  (yes runs: {})", acts.join("; ")));
            }
            line
        })
        .collect();
    Ok(Done {
        text: if lines.is_empty() {
            "no open suggestions".into()
        } else {
            lines.join("\n")
        },
        data: json!({ "suggestions": open }),
    })
}

/// A card's choices under its line in `ls`: the task it coaches, then one line per choice
/// with the actions it runs, then not now.
fn listed_choices(s: &Suggestion, line: &mut String) {
    if let Some(task) = s.task_id {
        line.push_str(&format!("  (task #{task})"));
    }
    if let Some(why) = &s.actions_invalid {
        line.push_str(&format!(
            "\n  (some choices can't run their actions: {why})"
        ));
    }
    for (i, c) in s.choices.iter().enumerate() {
        line.push_str(&format!("\n  {} {}", i + 1, c.label));
        if !c.actions.is_empty() {
            let acts: Vec<String> = c.actions.iter().map(SuggestionAction::line).collect();
            line.push_str(&format!("  (runs: {})", acts.join("; ")));
        }
    }
    line.push_str(&format!("\n  n {NOT_NOW}"));
}

pub(crate) fn answer(
    state: &mut State,
    tx: &mut Tx,
    caller: &Caller,
    now: &Now,
    id: Option<i64>,
    answer: Answer,
    logs: &mut Vec<Effect>,
) -> Result<Done, OpError> {
    let Some(s) = id
        .and_then(|id| state.suggestions().find(|s| s.id.0 == id))
        .cloned()
    else {
        return Err(OpError(ANSWER_USAGE.into()));
    };
    // Before any action runs: the actions would commit and then this row's own write be
    // refused.
    if answer == Answer::Yes && *caller == Caller::Moa {
        return Err(OpError(ONLY_THE_USER.into()));
    }
    if state.suggestion_unknown(s.id) {
        let key = suggestion_key(s.id);
        return Err(OpError(unknown_message(state, "suggestions", &key)));
    }
    if !waiting(&s) {
        return Err(OpError(format!(
            "suggestion #{} is already {}",
            s.id, s.status
        )));
    }
    if !s.choices.is_empty() {
        return Err(OpError(format!(
            "suggestion #{} has choices: moactl suggestion answer {} CHOICE",
            s.id, s.id
        )));
    }
    if answer == Answer::Yes && s.actions_invalid.is_some() {
        return Err(OpError(format!(
            "suggestion #{} has actions moa can't run; answer no or later",
            s.id
        )));
    }
    let ran = (answer == Answer::Yes).then(|| ran(state, tx, caller, now, &s.actions, logs));
    // A yes with nothing to run is a signal for moa: it waits for the channel (D5).
    let plain = answer == Answer::Yes && s.actions.is_empty();
    let (status, word) = match answer {
        Answer::Yes if plain => (SuggestionStatus::Accepted, PLAIN_YES),
        Answer::Yes => (SuggestionStatus::Accepted, YES_DONE),
        Answer::No => (SuggestionStatus::Rejected, "rejected"),
        Answer::Later => (SuggestionStatus::Later, "later"),
    };
    let mut row = s.clone();
    row.status = status;
    row.resolved_at = Some(now.wall);
    let mut ui = format!("{status} suggestion #{}: {}", s.id, s.text);
    let mut text = word.to_string();
    if let Some(ran) = ran {
        ran.tell(&mut ui, &mut text);
        row.result = Some(ran.result);
    }
    let data = serde_json::to_value(&row).unwrap_or_default();
    tx.ui(state, vec![Change::Suggestion(row)], ui)?;
    Ok(Done { text, data })
}

/// What a yes, or a card's choice, did with its actions: the row's `result` and the failures.
struct Ran {
    /// [`YES_WAITING`] with no actions, [`YES_DONE`] when all ran, else the failures.
    result: String,
    failures: Option<String>,
}

impl Ran {
    /// Adds the failures, if any, to the answer's ui line and its reply.
    fn tell(&self, ui: &mut String, text: &mut String) {
        if let Some(failures) = &self.failures {
            ui.push_str(&format!(" (failed: {failures})"));
            text.push_str(&format!("; but {failures}"));
        }
    }
}

/// Runs `actions`, one after another in this transaction, as a yes does: one that fails is
/// recorded, and the rest still run.
fn ran(
    state: &mut State,
    tx: &mut Tx,
    caller: &Caller,
    now: &Now,
    actions: &[SuggestionAction],
    logs: &mut Vec<Effect>,
) -> Ran {
    let failed: Vec<String> = actions
        .iter()
        .filter_map(|a| {
            run_action(state, tx, caller, now, a, logs)
                .err()
                .map(|why| format!("{}: {why}", a.line()))
        })
        .collect();
    let failures = (!failed.is_empty()).then(|| failed.join("; "));
    let result = match (&failures, actions.is_empty()) {
        (_, true) => YES_WAITING.to_string(),
        (None, false) => YES_DONE.to_string(),
        (Some(f), false) => f.clone(),
    };
    Ran { result, failures }
}

/// One action of a `yes`. An `Err` is the reason it didn't run, and applied nothing. A
/// `term close` is checked now and starts once the answer is saved (D8).
fn run_action(
    state: &mut State,
    tx: &mut Tx,
    caller: &Caller,
    now: &Now,
    a: &SuggestionAction,
    logs: &mut Vec<Effect>,
) -> Result<(), String> {
    let deps = state.deps();
    let Some(parse) = deps.parse_action else {
        return Err("suggestions need the moactl grammar".into());
    };
    let home: &Path = &deps.home;
    let op = parse(a, home)?;
    if let Op::TermClose { target } = &op {
        return term::close_on_yes(state, tx, target).map_err(|e| e.0);
    }
    run(state, tx, caller, op, now, logs)
        .map(|_| ())
        .map_err(|e| e.0)
}

/// Answers card `id` with `choice` (its place, its label, or not now). A labelled choice runs
/// its actions as a yes runs a plain card's, in this one transaction; with none it waits for
/// moa ([`YES_WAITING`]). Not now closes a task's card, and is a later on any other.
pub(crate) fn choose(
    state: &mut State,
    tx: &mut Tx,
    caller: &Caller,
    now: &Now,
    id: i64,
    choice: &str,
    logs: &mut Vec<Effect>,
) -> Result<Done, OpError> {
    let Some(s) = state.suggestions().find(|s| s.id.0 == id).cloned() else {
        return Err(OpError(format!("no suggestion #{id}")));
    };
    if state.suggestion_unknown(s.id) {
        let key = suggestion_key(s.id);
        return Err(OpError(unknown_message(state, "suggestions", &key)));
    }
    if s.choices.is_empty() {
        return Err(OpError(format!(
            "suggestion #{} has no choices: answer yes, later or no",
            s.id
        )));
    }
    if !waiting(&s) {
        return Err(OpError(format!(
            "suggestion #{} is already {}",
            s.id, s.status
        )));
    }
    let Some(i) = picked(&s, choice)? else {
        return not_now(state, tx, now, s);
    };
    // Before any action runs: the actions would commit and then this row's own write be
    // refused.
    if *caller == Caller::Moa {
        return Err(OpError(ONLY_THE_USER_CHOOSES.into()));
    }
    let c = s.choices[i].clone();
    if s.actions_invalid.is_some() && !c.actions.is_empty() {
        return Err(OpError(format!(
            "suggestion #{} can't run that choice's actions; choose another or not now",
            s.id
        )));
    }
    let ran = ran(state, tx, caller, now, &c.actions, logs);
    // A choice with nothing to run is a yes for moa: it waits for the channel (D5).
    let plain = c.actions.is_empty();
    let mut row = s.clone();
    row.status = SuggestionStatus::Accepted;
    row.chosen = Some(c.label.clone());
    row.resolved_at = Some(now.wall);
    let mut ui = format!(
        "{} suggestion #{}: {} (chose {})",
        row.status, s.id, s.text, c.label
    );
    let mut text = if plain {
        format!("chose {}: moa acts on it when it's free", c.label)
    } else {
        format!("chose {}: {YES_DONE}", c.label)
    };
    ran.tell(&mut ui, &mut text);
    row.result = Some(ran.result);
    let data = serde_json::to_value(&row).unwrap_or_default();
    let mut changes = vec![Change::Suggestion(row)];
    if let Some(task) = s.task_id.filter(|t| state.tasks.contains_key(t)) {
        changes.push(history_row(
            state,
            tx,
            now,
            task,
            HistoryKind::Chose,
            Some(c.label.clone()),
        ));
    }
    tx.ui(state, changes, ui)?;
    Ok(Done { text, data })
}

/// The choice `choice` names on card `s`: its place (`1`-`9`), its label exactly, else its
/// label ignoring case. `None` is not now. Anything else is refused with the card's choices.
fn picked(s: &Suggestion, choice: &str) -> Result<Option<usize>, OpError> {
    let word = choice.trim();
    if is_not_now(word) {
        return Ok(None);
    }
    let by_place = match word.as_bytes() {
        [d @ b'1'..=b'9'] => Some(usize::from(d - b'1')).filter(|&i| i < s.choices.len()),
        _ => None,
    };
    let lower = word.to_lowercase();
    by_place
        .or_else(|| s.choices.iter().position(|c| c.label == word))
        .or_else(|| {
            s.choices
                .iter()
                .position(|c| c.label.to_lowercase() == lower)
        })
        .map(Some)
        .ok_or_else(|| {
            OpError(format!(
                "suggestion #{}'s choices: {}",
                s.id,
                buttons(&s.choices)
            ))
        })
}

/// Not now on card `s`: a task's card closes ([`CLOSED_NOT_NOW`]) and writes `not_now`; any
/// other waits, as today's later does. moa may say it too.
fn not_now(state: &mut State, tx: &mut Tx, now: &Now, s: Suggestion) -> Result<Done, OpError> {
    let mut row = s.clone();
    row.resolved_at = Some(now.wall);
    let mut changes = Vec::new();
    let (ui, text) = match s.task_id {
        Some(task) => {
            row.status = SuggestionStatus::Closed;
            row.result = Some(CLOSED_NOT_NOW.to_string());
            if state.tasks.contains_key(&task) {
                let detail = Some(format!("#{}", s.id));
                changes.push(history_row(
                    state,
                    tx,
                    now,
                    task,
                    HistoryKind::NotNow,
                    detail,
                ));
            }
            (
                format!(
                    "{} suggestion #{}: {} ({NOT_NOW})",
                    row.status, s.id, s.text
                ),
                NOT_NOW,
            )
        }
        None => {
            row.status = SuggestionStatus::Later;
            (
                format!("{} suggestion #{}: {}", row.status, s.id, s.text),
                "later",
            )
        }
    };
    let data = serde_json::to_value(&row).unwrap_or_default();
    changes.insert(0, Change::Suggestion(row));
    tx.ui(state, changes, ui)?;
    Ok(Done {
        text: text.into(),
        data,
    })
}
