//! `project show|add|set|rename`.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::tasks::parse_due_text;
use super::{brain_row, project_named};
use crate::Now;
use crate::activity;
use crate::change::Change;
use crate::core::Tx;
use crate::live::spike_state;
use crate::model::{Project, ProjectId, ProjectStatus, Session, SessionId};
use crate::names::{label, newest_first};
use crate::op::{Done, OpError};
use crate::route::{deepest_under, is_under, is_under_any};
use crate::state::{State, Table};
use crate::text::cut;
use crate::time::age;

/// How much of a last prompt `show` prints.
const PROMPT_CUT: usize = 80;
/// How much of a note `show` prints.
const NOTE_CUT: usize = 200;
/// How many sessions and notes `show` lists.
const LISTED: usize = 10;
/// The label's cut, as the spike's `label` did.
const LABEL_CUT: usize = 50;

/// The project named `name` exactly (ignoring case and surrounding spaces), else the
/// lowest-id one whose name contains it.
fn find<'a>(state: &'a State, name: &str) -> Option<&'a Project> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    project_named(state, name).or_else(|| {
        let want = name.to_lowercase();
        state
            .projects()
            .find(|p| p.name.to_lowercase().contains(&want))
    })
}

/// The project a session working in `path` belongs to: the one whose folder is the longest
/// whole-component prefix of it. A stored folder is tried as written and canonical
/// ([`State::project_dir`], made so at start), since projects from the spike were never
/// canonicalised.
pub(crate) fn project_for(state: &State, path: &Path) -> Option<ProjectId> {
    // The longest folder; two projects for one folder go to the older one.
    deepest_under(project_folders(state), path)
}

/// Each project's folders, as stored and canonical ([`State::project_dir`]), the oldest
/// project first: what [`project_for`] and [`crate::worktree::project_of`] choose among.
pub(crate) fn project_folders(state: &State) -> Vec<(ProjectId, &Path)> {
    state
        .projects()
        .flat_map(|p| {
            p.path
                .as_deref()
                .map(Path::new)
                .into_iter()
                .chain(state.project_dir(p.id))
                .map(move |f| (p.id, f))
        })
        .collect()
}

/// The project `name` finds as [`find`] does, or why none.
pub(crate) fn matching<'a>(state: &'a State, name: &str) -> Result<&'a Project, OpError> {
    find(state, name).ok_or_else(|| OpError(format!("no project matches '{name}'")))
}

pub(crate) fn show(state: &State, now: &Now, name: &str) -> Result<Done, OpError> {
    let p = matching(state, name)?;
    let mut lines = vec![
        format!(
            "{} [{}] {}  last activity {}",
            p.name,
            p.status,
            p.path.as_deref().unwrap_or("-"),
            p.last_activity_on
                .map_or_else(|| "-".to_string(), |d| d.to_string())
        ),
        p.summary.clone().unwrap_or_default(),
    ];
    let tasks: Vec<_> = state
        .tasks()
        .filter(|t| t.project_id == Some(p.id))
        .filter(|t| t.status.is_open())
        .collect();
    for t in &tasks {
        let blocked = t
            .blocked_on
            .as_deref()
            .filter(|b| !b.is_empty())
            .map(|b| format!(" blocked on {b}"))
            .unwrap_or_default();
        lines.push(format!(
            "  task #{} {} [{}]{blocked}",
            t.id, t.title, t.status
        ));
    }
    let mut sessions: Vec<&Session> = state
        .sessions()
        .filter(|s| s.project_id == Some(p.id))
        .collect();
    newest_first(&mut sessions);
    sessions.truncate(LISTED);
    for s in &sessions {
        lines.push(format!(
            "  session {} {} {} {}  last prompt: {}",
            state.handle_of(s.id),
            label(state, s, LABEL_CUT),
            spike_state(s),
            age(s.last_seen_at, now.wall),
            cut(s.last_prompt.as_deref().unwrap_or(""), PROMPT_CUT)
        ));
    }
    let mut notes: Vec<_> = state
        .notes()
        .filter(|n| n.project_id == Some(p.id))
        .collect();
    notes.sort_by_key(|n| std::cmp::Reverse(n.id));
    notes.truncate(LISTED);
    for n in &notes {
        lines.push(format!("  note ({}) {}", n.kind.0, cut(&n.text, NOTE_CUT)));
    }
    Ok(Done {
        text: lines.join("\n"),
        data: json!({ "project": p, "tasks": tasks, "sessions": sessions, "notes": notes }),
    })
}

/// A folder for a project, in one spelling: `/a/b/` and `/a/./b` are `/a/b`, then the
/// canonical form, the same step a path in a suggestion's action goes through.
pub(crate) struct Folder {
    /// As typed, with its spelling tidied.
    typed: PathBuf,
    canon: PathBuf,
    /// `canon` as stored.
    shown: String,
}

/// `path` as a folder this brain may give a project: inside its folders, and not one a more
/// specific brain owns.
pub(crate) fn folder(state: &State, path: &Path) -> Result<Folder, OpError> {
    let folders = state
        .config()
        .brain(state.brain())
        .map(|b| b.folders)
        .unwrap_or_default();
    if folders.is_empty() {
        return Err(OpError(format!(
            "the {} brain has no folders yet; add them to moa.toml",
            state.brain().as_str()
        )));
    }
    let typed: PathBuf = path.components().collect();
    let canon = (state.deps().canonical)(&typed);
    let shown = canon.display().to_string();
    if !is_under_any(&canon, &folders) {
        return Err(OpError(format!(
            "{shown} isn't in this brain's folders; this brain doesn't track it"
        )));
    }
    // Brains' folders may nest (`default = ["~"]` beside `work = ["~/work"]`); the most
    // specific one owns the path, so a work folder never lands in the private brain.
    if let Some(owner) = state.config().brain_for_folder(&canon)
        && owner != *state.brain()
    {
        return Err(OpError(format!(
            "{shown} belongs to the {owner} brain; add it from there"
        )));
    }
    Ok(Folder {
        typed,
        canon,
        shown,
    })
}

/// Whether a project other than `except` has folder `f`. Projects imported from the spike
/// were never canonicalised, so a stored path is compared as typed too, and canonical as made
/// so at start (a spike row reached through a symlink).
fn folder_taken(state: &State, f: &Folder, except: Option<ProjectId>) -> bool {
    let typed_shown = f.typed.display().to_string();
    state.projects().filter(|p| Some(p.id) != except).any(|p| {
        p.path
            .as_deref()
            .is_some_and(|q| q == f.shown || q == typed_shown)
            || state.project_dir(p.id) == Some(f.canon.as_path())
    })
}

/// The project named `name` exactly, ignoring case: a change never goes to a lookalike.
fn named(state: &State, name: &str) -> Result<Project, OpError> {
    project_named(state, name)
        .cloned()
        .ok_or_else(|| OpError(format!("no project named '{}'", name.trim())))
}

/// Links the sessions with no project already working in folder `f` (whole components) to
/// project `id`, named `name`: a session change and an activity row each, pushed onto
/// `changes`. The ids linked, in order.
fn link_sessions(
    state: &State,
    tx: &mut Tx,
    now: &Now,
    id: ProjectId,
    name: &str,
    f: &Folder,
    changes: &mut Vec<Change>,
) -> Vec<SessionId> {
    let mut linked: Vec<SessionId> = state
        .sessions()
        .filter(|s| s.project_id.is_none())
        .filter(|s| {
            s.cwd.as_deref().is_some_and(|c| {
                is_under(Path::new(c), &f.canon) || is_under(Path::new(c), &f.typed)
            })
        })
        .map(|s| s.id)
        .collect();
    linked.sort();
    for sid in &linked {
        let Some(mut s) = state.session(*sid).cloned() else {
            continue;
        };
        s.project_id = Some(id);
        changes.push(Change::Session(s));
        let text = activity::linked(&state.handle_of(*sid), name);
        changes.push(brain_row(state, tx, now, text));
    }
    linked
}

/// What a reply adds for `n` sessions linked.
fn linked_tail(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => "; 1 session linked".to_string(),
        n => format!("; {n} sessions linked"),
    }
}

pub(crate) fn add(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    name: &str,
    path: &Path,
    summary: Option<&str>,
) -> Result<Done, OpError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(OpError("a project needs a name".into()));
    }
    let f = folder(state, path)?;
    // A suggestion's actions share one `tx`: what `create` linked is in what it committed.
    let before = tx.changes.len();
    let id = create(state, tx, now, name, &f, summary)?;
    let project = state.projects.get(&id).cloned();
    let linked: Vec<SessionId> = tx.changes[before..]
        .iter()
        .filter_map(|c| match c {
            Change::Session(s) => Some(s.id),
            _ => None,
        })
        .collect();
    let tail = linked_tail(linked.len());
    let shown = &f.shown;
    Ok(Done {
        text: format!("project {name} added for {shown}{tail}"),
        data: json!({ "project": project, "linked": linked }),
    })
}

/// A new project `name` (trimmed, not empty) for folder `f` (checked by [`folder`]),
/// committed in `tx` with its activity row, and the sessions with no project already
/// working there linked to it; or why not: a project already has the name or the folder.
pub(crate) fn create(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    name: &str,
    f: &Folder,
    summary: Option<&str>,
) -> Result<ProjectId, OpError> {
    let shown = &f.shown;
    // The store keeps names unique ignoring case; refuse here so memory never gets ahead of
    // the disk.
    if project_named(state, name).is_some() || folder_taken(state, f, None) {
        return Err(OpError(format!(
            "there's already a project named '{name}' or for {shown}"
        )));
    }
    let id = ProjectId(tx.next_id(state, Table::Project));
    let project = Project {
        id,
        name: name.to_string(),
        path: Some(shown.clone()),
        status: ProjectStatus::Active,
        summary: summary.filter(|s| !s.is_empty()).map(str::to_string),
        last_activity_on: Some(now.local_day),
        created_at: now.wall,
        updated_at: now.wall,
        look_at: None,
        hint: None,
    };
    let mut changes = vec![
        Change::Project(project),
        brain_row(
            state,
            tx,
            now,
            activity::new_project(name, ProjectStatus::Active.as_str()),
        ),
    ];
    link_sessions(state, tx, now, id, name, f, &mut changes);
    tx.ui(state, changes, format!("new project {name} ({shown})"))?;
    Ok(id)
}

/// The statuses `project set` takes; `idea` is only ever where a project starts.
const SETTABLE: &[ProjectStatus] = &[
    ProjectStatus::Paused,
    ProjectStatus::Active,
    ProjectStatus::Done,
];

/// The longest hint, in characters: one short line in the big picture.
const HINT_MAX: usize = 40;

fn parse_status(text: &str) -> Result<ProjectStatus, OpError> {
    let want = text.trim().to_lowercase();
    SETTABLE
        .iter()
        .copied()
        .find(|s| s.as_str() == want)
        .ok_or_else(|| {
            let names: Vec<&str> = SETTABLE.iter().map(ProjectStatus::as_str).collect();
            OpError(format!(
                "--status: '{text}' isn't one of {}",
                names.join(", ")
            ))
        })
}

/// `project set NAME`: shelve or bring back (`status`), the day to look again (`look`), and
/// moa's note for its row (`hint`). Every value is checked before any is applied. A status
/// change is the project moving: it sets `updated_at` and writes a row. The look day and the
/// hint are moa's bookkeeping, and leave both alone.
pub(crate) fn set(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    name: &str,
    status: Option<&str>,
    look: Option<&str>,
    hint: Option<&str>,
) -> Result<Done, OpError> {
    let old = named(state, name)?;
    let status = status.map(parse_status).transpose()?;
    let look = look.map(|d| parse_due_text(d, now, "--look")).transpose()?;
    let hint = hint.map(str::trim);
    if hint.is_some_and(|h| h.contains(['\n', '\r'])) {
        return Err(OpError(
            "--hint is one line; it can't hold a line break".into(),
        ));
    }
    if let Some(h) = hint
        && h.chars().count() > HINT_MAX
    {
        return Err(OpError(format!(
            "--hint is at most {HINT_MAX} characters; that one is {}",
            h.chars().count()
        )));
    }

    let mut p = old.clone();
    if let Some(s) = status {
        p.status = s;
    }
    if let Some(l) = look {
        p.look_at = l;
    }
    if let Some(h) = hint {
        p.hint = (!h.is_empty()).then(|| h.to_string());
    }
    let mut changes = Vec::new();
    if p.status != old.status {
        p.updated_at = now.wall;
        let text = activity::project_status(&p.name, old.status.as_str(), p.status.as_str());
        changes.push(brain_row(state, tx, now, text));
    }
    if p != old {
        changes.insert(0, Change::Project(p.clone()));
    }
    tx.commit(state, changes)?;
    Ok(Done {
        text: "ok".into(),
        data: json!({ "project": p }),
    })
}

/// `project rename OLD NEW [--path PATH]`: only the name changes (sessions, tasks and notes
/// point at the project's id), and with `path` the folder link moves, checked as `add`
/// checks a folder, and the sessions with no project already working there join it, as
/// `add` links them. One activity row for the rename or the move, and one per session.
pub(crate) fn rename(
    state: &mut State,
    tx: &mut Tx,
    now: &Now,
    name: &str,
    new: &str,
    path: Option<&Path>,
) -> Result<Done, OpError> {
    let old = named(state, name)?;
    let new = new.trim();
    if new.is_empty() {
        return Err(OpError("a project needs a name".into()));
    }
    // The store keeps names unique ignoring case; only the project's own name may match.
    if project_named(state, new).is_some_and(|p| p.id != old.id) {
        return Err(OpError(format!("there's already a project named '{new}'")));
    }
    let target = match path {
        Some(path) => {
            let f = folder(state, path)?;
            if folder_taken(state, &f, Some(old.id)) {
                return Err(OpError(format!(
                    "there's already a project for {}",
                    f.shown
                )));
            }
            Some(f)
        }
        None => None,
    };

    let mut p = old.clone();
    p.name = new.to_string();
    // A folder it already has isn't a move.
    let moved = target
        .as_ref()
        .filter(|f| old.path.as_deref() != Some(f.shown.as_str()));
    if let Some(f) = moved {
        p.path = Some(f.shown.clone());
    }
    if p == old {
        return Ok(Done {
            text: format!("project {} is already called that", old.name),
            data: json!({ "project": p }),
        });
    }
    p.updated_at = now.wall;
    // A new name says so; the same name with a new folder says where it moved.
    let text = match moved {
        Some(f) if p.name == old.name => activity::moved_project(&p.name, &f.shown),
        _ => activity::renamed_project(&old.name, new),
    };
    let mut changes = vec![
        Change::Project(p.clone()),
        brain_row(state, tx, now, text.clone()),
    ];
    let linked = match moved {
        Some(f) => link_sessions(state, tx, now, p.id, new, f, &mut changes),
        None => Vec::new(),
    };
    tx.commit(state, changes)?;
    let place = match moved {
        Some(f) if p.name != old.name => format!(" ({})", f.shown),
        _ => String::new(),
    };
    Ok(Done {
        text: format!("{text}{place}{}", linked_tail(linked.len())),
        data: json!({ "project": p, "linked": linked }),
    })
}
