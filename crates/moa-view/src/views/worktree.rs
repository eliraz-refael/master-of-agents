//! The new-worktree popup (`moa panel worktree --once`): the project, which starts as the one
//! the popup opened in, and one typed name; Enter asks moa for a new session in a new git
//! worktree (`worktree.new`). It runs no git: the repositories it offers come from a walk its
//! loop runs on a thread of its own ([`Repos`]).
//!
//! Its head is the project line, the account line (only when more than one account can open
//! there), the name line and a rule. Under them, the name's preview
//! (the branch and the folder) and the last line (the wait, or moa's refusal); in the search,
//! the projects and repositories to pick from.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use moa_core::model::{Project, ProjectId};
use moa_core::panel::View;
use moa_core::worktree::{branch_name, in_main, project_of, worktree_dir};

use crate::ctx::Ctx;
use crate::data::Data;
use crate::editor::Editor;
use crate::keys;
use crate::line::{Item, Line, Span, Tone};
use crate::text::{self, clean, ellipsize, fit, hang, short_path, tilde};
use crate::views::picker::{Head, highlighted, rank_terms, terms};
use crate::views::{ViewUi, projects};

/// What the last line says while the request waits for moa's answer.
pub const BUSY: &str = "creating the worktree…";

/// The hint line in the search.
pub const PICK_HINT: &str = "↵ pick · tab back · esc back";

/// The hint line while an answer with a note is shown.
pub const CLOSE_HINT: &str = "↵ close";

/// The hint line while the request waits: Esc only closes the popup.
pub const BUSY_HINT: &str = "esc close · moa still makes the worktree";

/// What the search lists when what was typed matches nothing.
pub const NO_MATCH: &str = "no project or repository matches";

/// What the search lists with nothing typed and nothing to list, until the walk answers.
pub const LOOKING: &str = "looking for repositories…";

/// What the search lists with nothing typed and nothing to list, once the walk answered.
pub const NOTHING_FOUND: &str = "no projects or repositories under this brain's folders";

/// The project line before a project is chosen.
pub const NO_PROJECT: &str = "none yet: Tab picks one";

/// The account line while no account is chosen yet (moa's rule picks none).
pub const NO_ACCOUNT: &str = "none yet: ⇧tab picks one";

/// The name line's hint when there are accounts to step through: the form's own, with the
/// key between `tab project` and `esc cancel`.
pub const ACCOUNT_HINT: &str = "↵ create · tab project · ⇧tab account · esc cancel";

/// The labels' width: `project › ` and `name    › `.
const LEAD: usize = 10;

/// The narrowest line the labels are drawn on: narrower, only `› ` leads.
const LABELED: usize = LEAD + 8;

/// The fewest cells a folder is shortened into; with fewer, it is left out.
const MIN_FOLDER: usize = 8;

/// Where the popup opened: the folder it started in (canonical) and the project it was asked
/// for (`--project`).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Start {
    pub folder: Option<PathBuf>,
    pub project: Option<ProjectId>,
}

/// What the walk found: the repositories under the brain's folders, and each project
/// folder's repository (`None` when it has none) and canonical form, by the folder as
/// stored.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Repos {
    pub found: Vec<PathBuf>,
    pub roots: BTreeMap<PathBuf, Option<PathBuf>>,
    pub canonical: BTreeMap<PathBuf, PathBuf>,
}

/// What the project line holds: a project, or a repository the walk found.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Chosen {
    Project(ProjectId),
    Repo(PathBuf),
}

/// What moa said the accounts for one folder are (`worktree.accounts`), and which is chosen.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Accounts {
    /// The folder it was asked for.
    pub folder: PathBuf,
    /// The accounts `open` would take there: the rule's pick first, then the others.
    pub list: Vec<String>,
    /// The one chosen, an index into `list`: the rule's pick at first, none when the rule
    /// picks none and ⇧tab hasn't chosen.
    pub at: Option<usize>,
    /// ⇧tab moved `at` since the answer came.
    pub stepped: bool,
}

/// The form's own state, kept in the panel ([`ViewUi::worktree`]).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Form {
    pub start: Start,
    /// What the walk found, once it has answered.
    pub repos: Option<Repos>,
    pub chosen: Option<Chosen>,
    /// moa's answer about the accounts, for the folder it was asked for: unused (and not
    /// shown) once the project line is on another folder.
    pub accounts: Option<Accounts>,
    /// The folder the accounts were last asked for, the tag that question went out under, and
    /// the tags of every question still unanswered (an answer to an earlier one is dropped).
    pub(crate) asked: Option<PathBuf>,
    pub(crate) latest_question: Option<u64>,
    pub(crate) pending_questions: BTreeSet<u64>,
    /// The account line is drawn: there are choices and the head has the row for it. Set as
    /// the layout is made.
    pub(crate) account_row: bool,
    /// The search is open on the project line.
    pub searching: bool,
    pub name: Editor,
    /// The request was sent and waits for its answer.
    pub busy: bool,
    /// The last line: moa's refusal, or why nothing was sent.
    pub said: Option<String>,
    /// moa's answer, whole, when it made the worktree but had something to add.
    pub done: Option<String>,
    /// The project line was decided from [`Start`].
    pub(crate) started: bool,
    /// It was decided again once the walk answered (the project folders' canonical forms).
    pub(crate) rechecked: bool,
    /// The search is open because no project was found to start on, and nothing was done in
    /// it yet: a project found once the walk answers closes it.
    pub(crate) auto_search: bool,
}

/// A project's folder; `None` for one without (an idea).
pub fn folder_of(p: &Project) -> Option<&Path> {
    p.path.as_deref().filter(|f| !f.is_empty()).map(Path::new)
}

/// A repository's name: its folder's last part.
fn repo_name(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || folder.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl Form {
    /// The project the line starts on: `start.project` when it names a project with a
    /// folder; else the project of the folder the popup opened in ([`project_of`], over the
    /// projects' folders as stored and canonical, as the core asks it); else none.
    pub fn start_project(&self, data: &Data) -> Option<ProjectId> {
        if let Some(id) = self.start.project
            && data.projects.get(&id).and_then(folder_of).is_some()
        {
            return Some(id);
        }
        let folder = self.start.folder.as_deref()?;
        project_of(&self.project_folders(data), folder)
    }

    /// Each project's folder as stored and, once the walk answered, canonical; the oldest
    /// project first (the data's projects are by id).
    fn project_folders<'a>(&'a self, data: &'a Data) -> Vec<(ProjectId, &'a Path)> {
        let canonical = self.repos.as_ref().map(|r| &r.canonical);
        data.projects
            .values()
            .filter_map(|p| Some((p.id, folder_of(p)?)))
            .flat_map(|(id, folder)| {
                let same = canonical.and_then(|c| c.get(folder)).map(PathBuf::as_path);
                std::iter::once((id, folder)).chain(same.map(|c| (id, c)))
            })
            .collect()
    }

    /// The folder the request names: the chosen project's, or the chosen repository.
    pub fn folder<'a>(&'a self, data: &'a Data) -> Option<&'a Path> {
        self.named(data).map(|(_, folder)| folder)
    }

    /// The chosen project's or repository's name and folder.
    fn named<'a>(&'a self, data: &'a Data) -> Option<(String, &'a Path)> {
        match self.chosen.as_ref()? {
            Chosen::Project(id) => {
                let p = data.projects.get(id)?;
                Some((p.name.clone(), folder_of(p)?))
            }
            Chosen::Repo(folder) => Some((repo_name(folder), folder)),
        }
    }

    /// The accounts to choose between, when moa has answered for the folder on the project
    /// line and more than one account can open there.
    pub fn choices<'a>(&'a self, data: &Data) -> Option<&'a Accounts> {
        let folder = self.folder(data)?;
        self.accounts
            .as_ref()
            .filter(|a| a.folder == folder && a.list.len() > 1)
    }

    /// The account the request names: the one chosen, when there are choices to make.
    pub fn account(&self, data: &Data) -> Option<String> {
        let choices = self.choices(data)?;
        choices.at.map(|i| choices.list[i].clone())
    }

    /// Whether the walk has answered that `folder` is in no repository.
    pub fn no_repository(&self, folder: &Path) -> bool {
        self.repos
            .as_ref()
            .is_some_and(|r| r.roots.get(folder) == Some(&None))
    }

    /// The main checkout a worktree from `folder` goes under: that of the repository the walk
    /// found for it, else (until the walk answers) of the folder itself.
    fn main_checkout(&self, folder: &Path) -> PathBuf {
        let repo = self
            .repos
            .as_ref()
            .and_then(|r| r.roots.get(folder).cloned().flatten());
        in_main(repo.as_deref().unwrap_or(folder))
    }
}

/// The form's lines under its head, `width` cells wide: in the search, its rows; once an
/// answer with a note came, that answer whole; else the name's preview and the last line.
/// Nothing is cut: a line too long is wrapped.
pub fn build(data: &Data, ctx: &Ctx, ui: &ViewUi, width: u16) -> Vec<Line> {
    let width = usize::from(width);
    let form = &ui.worktree;
    if form.searching {
        return list(data, ctx, form, &ui.query, width);
    }
    if let Some(answer) = &form.done {
        return said(2, answer, Tone::Warn, width);
    }
    let mut lines = preview(data, ctx, form, width);
    let last = match (form.busy, &form.said) {
        (true, _) => Some((BUSY, Tone::Dim)),
        (false, Some(why)) => Some((why.as_str(), Tone::Warn)),
        (false, None) => None,
    };
    if let Some((words, tone)) = last {
        if !lines.is_empty() {
            lines.push(Line::plain("", Tone::Dim));
        }
        lines.extend(said(2, words, tone, width));
    }
    lines
}

/// Under the name: `branch <branch>, from the main branch` and the folder the worktree goes
/// in, with home as `~`; or why the name can't be a branch, in place of both. Nothing for no
/// name yet.
fn preview(data: &Data, ctx: &Ctx, form: &Form, width: usize) -> Vec<Line> {
    if form.name.text.trim().is_empty() {
        return Vec::new();
    }
    let branch = match branch_name(&form.name.text) {
        Ok(branch) => branch,
        Err(why) => return said(2, &why, Tone::Warn, width),
    };
    let mut lines = said(
        2,
        &format!("branch {branch}, from the main branch"),
        Tone::Dim,
        width,
    );
    if let Some(folder) = form.folder(data) {
        let dir = worktree_dir(&form.main_checkout(folder), &branch);
        let shown = tilde(&dir.display().to_string(), &ctx.home);
        lines.extend(said(2, &shown, Tone::Dim, width));
    }
    lines
}

/// `words` in `tone`, cleaned, wrapped to `width` cells under an `indent`-cell indent (the
/// day popup's lines use it too).
pub(crate) fn said(indent: usize, words: &str, tone: Tone, width: usize) -> Vec<Line> {
    let lead = [Span::new(" ".repeat(indent), tone)];
    let words = [Span::new(clean(words), tone)];
    hang(&lead, &words, width.saturating_sub(indent))
        .into_iter()
        .map(|(lead, row, broken)| {
            let mut spans = lead;
            spans.extend(row);
            let mut line = Line::new(spans);
            line.broken = broken;
            line
        })
        .collect()
}

/// One row of the search, before the query.
struct Row {
    item: Item,
    /// Its name, cleaned.
    name: String,
    folder: PathBuf,
    /// A project whose folder the walk found in no repository.
    dim: bool,
    /// What the query matches: the name and the folder (home as `~`), lowercased.
    hay: String,
}

fn row(item: Item, name: &str, folder: &Path, dim: bool, ctx: &Ctx) -> Row {
    let name = clean(name);
    let shown = clean(&tilde(&folder.display().to_string(), &ctx.home));
    let hay = format!("{name} {shown}").to_lowercase();
    Row {
        item,
        name,
        folder: folder.to_path_buf(),
        dim,
        hay,
    }
}

/// The search's rows, in order: the projects with a folder, the most recently active first
/// (the projects view's order); then the repositories the walk found that no project's
/// folder is, by folder.
fn rows(data: &Data, ctx: &Ctx, form: &Form) -> Vec<Row> {
    let mut projects: Vec<&Project> = data
        .projects
        .values()
        .filter(|p| folder_of(p).is_some())
        .collect();
    projects.sort_by(|a, b| projects::by_activity(a, b));
    let folders = form.project_folders(data);
    let taken: BTreeSet<&Path> = folders.iter().map(|(_, f)| *f).collect();
    let mut out: Vec<Row> = projects
        .iter()
        .filter_map(|p| {
            let folder = folder_of(p)?;
            let dim = form.no_repository(folder);
            Some(row(Item::Project(p.id), &p.name, folder, dim, ctx))
        })
        .collect();
    let mut found: Vec<&PathBuf> = form
        .repos
        .iter()
        .flat_map(|r| &r.found)
        .filter(|f| !taken.contains(f.as_path()))
        .collect();
    found.sort();
    found.dedup();
    out.extend(found.into_iter().map(|f| {
        let item = Item::Repo(f.display().to_string());
        row(item, &repo_name(f), f, false, ctx)
    }));
    out
}

/// The rows the query keeps, by rank, then in the rows' order, as the picker ranks them; or
/// [`NO_MATCH`]. With nothing typed and nothing to list, [`LOOKING`] until the walk
/// answers, then [`NOTHING_FOUND`].
fn list(data: &Data, ctx: &Ctx, form: &Form, query: &str, width: usize) -> Vec<Line> {
    let terms = terms(query);
    let mut ranked: Vec<(usize, Row)> = rows(data, ctx, form)
        .into_iter()
        .filter_map(|r| rank_terms(&terms, &r.hay).map(|n| (n, r)))
        .collect();
    if ranked.is_empty() {
        let empty = match (terms.is_empty(), form.repos.is_some()) {
            (false, _) => NO_MATCH,
            (true, false) => LOOKING,
            (true, true) => NOTHING_FOUND,
        };
        return said(2, empty, Tone::Dim, width);
    }
    // Stable: rows of one rank keep their order.
    ranked.sort_by_key(|(n, _)| *n);
    let longest = ranked.iter().map(|(_, r)| text::width(&r.name)).max();
    let nw = longest
        .unwrap_or(0)
        .min((width / 3).clamp(10, 30))
        .min(width.saturating_sub(1));
    ranked
        .iter()
        .map(|(_, r)| row_line(r, &terms, nw, width, ctx))
        .collect()
}

/// ` <name>  <folder>`: the name in `nw` cells, shortened with `…` when longer, the query's
/// hits in it marked as the picker marks them; the folder after it, dim, as it fits. A
/// project with no repository is dim throughout.
fn row_line(row: &Row, terms: &[String], nw: usize, width: usize, ctx: &Ctx) -> Line {
    let tone = if row.dim { Tone::Dim } else { Tone::Text };
    let name = fit(&ellipsize(&row.name, nw), nw);
    let mut spans = vec![Span::new(" ", tone)];
    spans.extend(highlighted(&name, terms, tone, false));
    spans.extend(folder_after(&row.folder, &ctx.home, 1 + nw, width));
    Line::new(spans).with_item(row.item.clone())
}

/// `  <folder>`, dim, after `used` cells of a line `width` wide: the gap and the folder as
/// they fit, the gap counted; `None` when there is no room for both, or the folder draws
/// nothing (a gap with nothing after it would only overflow).
fn folder_after(folder: &Path, home: &Path, used: usize, width: usize) -> Option<Span> {
    let room = width.checked_sub(used + 2)?;
    let shown = fit_folder(folder, home, room).filter(|f| !f.is_empty())?;
    Some(Span::new(format!("  {shown}"), Tone::Dim))
}

/// `folder` as it fits `room` cells: with home as `~`; else its last two parts
/// ([`short_path`]); else its end after `…`; `None` with too little room for that.
fn fit_folder(folder: &Path, home: &Path, room: usize) -> Option<String> {
    let path = folder.display().to_string();
    let full = clean(&tilde(&path, home));
    if text::width(&full) <= room {
        return Some(full);
    }
    let short = clean(&short_path(&path, home));
    if text::width(&short) <= room {
        return Some(short);
    }
    (room >= MIN_FOLDER).then(|| format!("…{}", text::tail(&short, room - 1)))
}

/// A head line's label: `project › ` or `name    › `, bright on the line being edited and dim
/// on the other; only `› ` on a line too narrow for the labels.
fn lead(label: &str, on: bool, width: usize) -> Span {
    let words = if width >= LABELED {
        format!("{label:<7} › ")
    } else {
        "› ".to_string()
    };
    match on {
        true => Span::bold(words, Tone::Head),
        false => Span::new(words, Tone::Dim),
    }
}

/// The head, `width` cells wide: the project line (the chosen project's name and folder, or
/// the search's query), the name line, and a rule. The cursor's column is on the line being
/// edited ([`cursor_row`]); a query or a name too long for its room keeps the cursor's end.
pub fn head(data: &Data, ctx: &Ctx, ui: &ViewUi, width: u16) -> Head {
    let width = usize::from(width);
    let form = &ui.worktree;
    let project_lead = lead("project", form.searching, width);
    let lead_w = text::width(&project_lead.text);
    let room = width.saturating_sub(lead_w);
    let (shown, at) = form.name.view(room);
    let account = account_line(data, form, width, room);
    let (project, name, cursor) = if form.searching {
        let query = text::tail(&clean(&ui.query), room.saturating_sub(1));
        let cursor = lead_w + text::width(&query);
        let project = Line::new(vec![project_lead, Span::bold(query, Tone::Text)]);
        let name = Line::new(vec![
            lead("name", false, width),
            Span::new(shown, Tone::Dim),
        ]);
        (project, name, cursor)
    } else {
        let mut spans = vec![project_lead];
        spans.extend(chosen(data, ctx, form, room));
        let name = Line::new(vec![
            lead("name", true, width),
            Span::bold(shown, Tone::Text),
        ]);
        (Line::new(spans), name, lead_w + at)
    };
    let mut lines = vec![project];
    lines.extend(account);
    lines.push(name);
    lines.push(Line::plain("─".repeat(width), Tone::Dim));
    Head {
        lines,
        cursor: cursor.min(width.saturating_sub(1)),
    }
}

/// The account line, between the project and the name: the account chosen, bright (or
/// [`NO_ACCOUNT`], dim), as it fits `room` cells. Only when there are accounts to choose
/// between ([`Form::choices`]) and the head has a row for it ([`Form::account_row`]).
fn account_line(data: &Data, form: &Form, width: usize, room: usize) -> Option<Line> {
    if !form.account_row {
        return None;
    }
    let choices = form.choices(data)?;
    let span = match choices.at {
        Some(i) => Span::bold(ellipsize(&clean(&choices.list[i]), room), Tone::Text),
        None => Span::new(ellipsize(NO_ACCOUNT, room), Tone::Dim),
    };
    Some(Line::new(vec![lead("account", false, width), span]))
}

/// The chosen project's or repository's name, bright, and its folder, dim, as they fit
/// `room` cells: the name shortened first, then the folder shortened or left out.
fn chosen(data: &Data, ctx: &Ctx, form: &Form, room: usize) -> Vec<Span> {
    let Some((name, folder)) = form.named(data) else {
        return vec![Span::new(ellipsize(NO_PROJECT, room), Tone::Dim)];
    };
    let name = ellipsize(&clean(&name), room);
    let used = text::width(&name);
    let mut spans = vec![Span::bold(name, Tone::Text)];
    spans.extend(folder_after(folder, &ctx.home, used, room));
    spans
}

/// The head row the terminal's cursor stands in: the project line's in the search, the name
/// line's otherwise; none while an answer with a note is shown.
pub fn cursor_row(form: &Form) -> Option<u16> {
    let name = if form.account_row { 2 } else { 1 };
    match (form.done.is_some(), form.searching) {
        (true, _) => None,
        (false, true) => Some(0),
        (false, false) => Some(name),
    }
}

/// The hint line for the form as it stands, as many of its keys as fit `width` cells, each
/// whole.
pub fn hint(form: &Form, data: &Data, width: usize) -> String {
    let hint = if form.done.is_some() {
        CLOSE_HINT
    } else if form.busy {
        BUSY_HINT
    } else if form.searching {
        PICK_HINT
    } else if form.choices(data).is_some() {
        ACCOUNT_HINT
    } else {
        keys::hint(View::Worktree, false)
    };
    let mut out = String::new();
    for key in hint.split(" · ") {
        let next = match out.is_empty() {
            true => key.to_string(),
            false => format!("{out} · {key}"),
        };
        if text::width(&next) > width {
            break;
        }
        out = next;
    }
    match out.is_empty() {
        true => ellipsize(hint, width),
        false => out,
    }
}
