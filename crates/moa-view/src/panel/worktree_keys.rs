//! The new-worktree popup's keys: the name line's editing, the search for its project, the
//! request Enter sends, and what moa's answer does. Every letter typed goes into the line
//! being edited, as in the picker.

use std::path::{Path, PathBuf};

use moa_core::op::{Done, Op};
use moa_core::worktree::{Refusal, branch_name};

use super::pick_keys::{self, edits};
use super::{Out, Panel};
use crate::ctx::Ctx;
use crate::data::Data;
use crate::keys::Key;
use crate::line::Item;
use crate::list::ListState;
use crate::views::worktree::{Accounts, Chosen, Repos, Start};

impl Panel {
    /// Where the new-worktree popup opened: its project line is decided from it once the
    /// data is in.
    pub fn set_start(&mut self, start: Start) {
        let form = &mut self.ui.worktree;
        form.start = start;
        form.started = false;
    }

    /// What the walk found: the search offers the repositories, and the preview's folder is
    /// under the project's repository from now on.
    pub fn set_repos(&mut self, repos: Repos) {
        self.ui.worktree.repos = Some(repos);
    }

    /// The folder to ask moa the accounts for (`worktree.accounts`): the one on the project
    /// line, once it is there and isn't the folder last asked for. None while the request
    /// waits or an answer shows.
    pub fn wants_accounts(&self, data: &Data) -> Option<PathBuf> {
        let form = &self.ui.worktree;
        if self.view != super::View::Worktree || form.busy || form.done.is_some() {
            return None;
        }
        let folder = form.folder(data)?;
        (form.asked.as_deref() != Some(folder)).then(|| folder.to_path_buf())
    }

    /// The question for `folder`'s accounts went out under `tag`: its reply is taken by
    /// [`Panel::replied`], and what the form held for another folder stays hidden meanwhile.
    pub fn accounts_asked(&mut self, folder: PathBuf, tag: u64) {
        let form = &mut self.ui.worktree;
        // What was held for another folder is of no use again: only a question for the same
        // folder (the connection came back) leaves its answer in place until the new one.
        if form.accounts.as_ref().is_some_and(|a| a.folder != folder) {
            form.accounts = None;
        }
        form.asked = Some(folder);
        form.latest_question = Some(tag);
        form.pending_questions.insert(tag);
    }

    /// Whether `tag` is a question about the accounts that waits for its answer.
    pub fn awaits_accounts(&self, tag: u64) -> bool {
        self.ui.worktree.pending_questions.contains(&tag)
    }

    /// moa's answer about the accounts for the folder last asked: they become the choices,
    /// the rule's pick chosen. An answer that can't be read, or a refusal, leaves none.
    pub(super) fn accounts_replied(&mut self, tag: u64, result: Result<Done, String>) {
        let form = &mut self.ui.worktree;
        // The answer to a folder the line has left since is of no use; the latest question's
        // is the only one taken.
        if form.latest_question != Some(tag) {
            return;
        }
        // A create that is out, or its answer, is shown as it is: nothing changes under it.
        // The answer is dropped, so the folder counts as not asked: a refused create asks
        // again ([`Panel::wants_accounts`]), and its accounts can still be chosen.
        if form.busy || form.done.is_some() {
            form.asked = None;
            form.latest_question = None;
            return;
        }
        let Some(folder) = form.asked.clone() else {
            return;
        };
        let names = |data: &serde_json::Value, key: &str| -> Option<Vec<String>> {
            data.get(key)?
                .as_array()?
                .iter()
                .map(|n| n.as_str().map(String::from))
                .collect()
        };
        let list = result.ok().and_then(|done| {
            let pick = done
                .data
                .get("pick")
                .and_then(|p| p.as_str().map(String::from));
            names(&done.data, "accounts").map(|list| (pick, list))
        });
        // The same folder and the same accounts in the same order as before (the connection
        // came back): what the user stepped to stays.
        let kept = form
            .accounts
            .take()
            .filter(|a| a.stepped && a.folder == folder)
            .and_then(|a| Some((a.at?, a.list)));
        form.accounts = list.map(|(pick, list)| match kept {
            Some((at, before)) if before == list => Accounts {
                at: Some(at),
                stepped: true,
                folder,
                list,
            },
            _ => Accounts {
                at: pick.and_then(|p| list.iter().position(|n| *n == p)),
                stepped: false,
                folder,
                list,
            },
        });
    }

    /// ⇧tab on the name line: the next account, wrapping to the first. Nothing with fewer
    /// than two to choose between.
    fn next_account(&mut self, data: &Data) {
        let Some(len) = self.ui.worktree.choices(data).map(|c| c.list.len()) else {
            return;
        };
        if let Some(a) = &mut self.ui.worktree.accounts {
            a.at = Some(a.at.map_or(0, |i| (i + 1) % len));
            a.stepped = true;
        }
    }

    /// The project line starts on the project [`Form::start_project`](crate::views::worktree::Form::start_project)
    /// finds, else empty with the search open. Decided when the data is in (the brain's row
    /// stands for it, as it comes in the same snapshot as the projects), and once more when
    /// the walk answers with the project folders' canonical forms: then an empty line may
    /// take a project, and the search opened for want of one closes if nothing was done in
    /// it. A project on the line is never changed.
    pub(super) fn start_form(&mut self, data: &Data) {
        let form = &mut self.ui.worktree;
        if !form.started && data.brain.is_some() {
            form.started = true;
            form.chosen = form.start_project(data).map(Chosen::Project);
            if form.chosen.is_none() {
                self.open_search();
                self.ui.worktree.auto_search = true;
            }
        }
        let form = &mut self.ui.worktree;
        if form.started && !form.rechecked && form.repos.is_some() {
            form.rechecked = true;
            if form.chosen.is_none() {
                form.chosen = form.start_project(data).map(Chosen::Project);
                if form.chosen.is_some() && form.auto_search {
                    form.searching = false;
                }
            }
        }
    }

    /// The form's keys. Once moa answered with a note, only Enter, Esc, Ctrl-c and Ctrl-g do
    /// anything: they close it. While the request waits, only Esc and Ctrl-c do (Ctrl-c comes
    /// as an interrupt, [`Panel::interrupt`]).
    pub(super) fn form_key(&mut self, k: Key, data: &Data, ctx: &Ctx, body: usize) -> Vec<Out> {
        let form = &self.ui.worktree;
        if form.done.is_some() {
            return match k == Key::Enter || pick_keys::closes(k) {
                true => vec![Out::Close],
                false => Vec::new(),
            };
        }
        if form.busy {
            return match k {
                Key::Esc => vec![Out::Close],
                _ => Vec::new(),
            };
        }
        if form.searching {
            return self.search_key(k, data, ctx, body);
        }
        self.name_key(k, data)
    }

    /// The name line: Enter asks, Tab opens the search, ⇧Tab steps through the accounts, Esc,
    /// Ctrl-c and Ctrl-g close; the rest
    /// edit the name, which moves its cursor with ←, →, Home and End.
    fn name_key(&mut self, k: Key, data: &Data) -> Vec<Out> {
        match k {
            Key::Enter => return self.create(data),
            k if pick_keys::closes(k) => return vec![Out::Close],
            Key::Tab => self.open_search(),
            Key::BackTab => self.next_account(data),
            k if edits(k) => {
                self.ui.worktree.name.key(k);
                self.ui.worktree.said = None;
            }
            k => {
                self.ui.worktree.name.step(k);
            }
        }
        Vec::new()
    }

    /// The search on the project line: Enter picks, Tab or Esc goes back without changing the
    /// project, ↑/↓ and Ctrl-p/Ctrl-n move; typing filters, as the picker's query does.
    fn search_key(&mut self, k: Key, data: &Data, ctx: &Ctx, body: usize) -> Vec<Out> {
        self.ui.worktree.auto_search = false;
        match k {
            Key::Enter => return self.form_pick(data, ctx),
            Key::Tab | Key::Esc => self.ui.worktree.searching = false,
            Key::Up | Key::Ctrl('p') => self.list.step(&self.lines, false),
            Key::Down | Key::Ctrl('n') => self.list.step(&self.lines, true),
            Key::PageUp | Key::PageDown => {
                self.list.page(&self.lines, body, k == Key::PageDown);
            }
            k if edits(k) => self.edit_query(|e| {
                e.key(k);
            }),
            _ => {}
        }
        Vec::new()
    }

    /// The search opens on the project line, its query empty and its first row selected.
    fn open_search(&mut self) {
        self.ui.worktree.searching = true;
        self.ui.worktree.auto_search = false;
        self.ui.query.clear();
        self.list = ListState::default();
        self.hover = None;
    }

    /// Enter on the name: with no project, the search opens; with a name git can't take,
    /// nothing is sent (with none, the last line says one is needed); else the request goes,
    /// and the form waits for its answer.
    fn create(&mut self, data: &Data) -> Vec<Out> {
        let form = &mut self.ui.worktree;
        let Some(folder) = form.folder(data).map(PathBuf::from) else {
            self.open_search();
            return Vec::new();
        };
        if let Err(why) = branch_name(&form.name.text) {
            if form.name.text.trim().is_empty() {
                form.said = Some(why);
            }
            return Vec::new();
        }
        form.said = None;
        let account = form.account(data);
        form.busy = true;
        vec![Out::Send(Op::WorktreeNew {
            project: None,
            folder: Some(folder),
            name: form.name.text.clone(),
            bg: false,
            account,
        })]
    }

    /// Enter or a click on a row of the search: the project or repository goes on the
    /// project line, and the name is next. A project the walk found in no repository is
    /// refused, and the search stays.
    pub(super) fn form_pick(&mut self, data: &Data, ctx: &Ctx) -> Vec<Out> {
        let chosen = match self.selected() {
            Some(Item::Project(id)) => Chosen::Project(*id),
            Some(Item::Repo(folder)) => Chosen::Repo(PathBuf::from(folder)),
            _ => return Vec::new(),
        };
        let form = &mut self.ui.worktree;
        let was = form.chosen.replace(chosen);
        let refused = form
            .folder(data)
            .filter(|f| form.no_repository(f))
            .map(|f| Refusal::NotARepo(f.to_path_buf()));
        if let Some(refused) = refused {
            form.chosen = was;
            return self.say(&refused.text(&ctx.home, Path::to_path_buf));
        }
        form.searching = false;
        Vec::new()
    }

    /// Pasted text goes into the line being edited; none while the request waits or an
    /// answer shows.
    pub(super) fn form_paste(&mut self, text: &str) {
        let form = &mut self.ui.worktree;
        if form.busy || form.done.is_some() {
            return;
        }
        if form.searching {
            form.auto_search = false;
            self.edit_query(|e| e.paste(text));
        } else {
            form.name.paste(text);
            form.said = None;
        }
    }

    /// moa's answer to the request: an `Ok` with nothing to add closes the popup; one with a
    /// note (its data's `note`) shows the whole answer until a closing key; a refusal is the
    /// last line, the form as it was, ready for another Enter.
    pub(super) fn form_replied(&mut self, result: Result<Done, String>) -> Option<Out> {
        let form = &mut self.ui.worktree;
        match result {
            Ok(done) if done.data.get("note").is_some_and(|n| !n.is_null()) => {
                form.done = Some(done.text);
                None
            }
            Ok(_) => Some(Out::Close),
            Err(why) => {
                form.said = Some(why);
                None
            }
        }
    }
}
