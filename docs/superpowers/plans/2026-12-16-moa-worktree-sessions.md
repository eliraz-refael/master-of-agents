# Worktree Sessions Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** one key opens a small popup where you pick a project (it starts as the one you're in) and type one name; moa creates a git worktree on a new branch from the project's main branch and opens a new session in it.

**Architecture:**
- **The request** is a new op, `worktree.new`. The core checks everything it can, then asks the daemon to run git through a new effect (`Effect::Git`); the answer comes back as a new input (`Input::Git`), as the conversations scan does. The core then records the worktree, makes the project if the repository wasn't one, and opens the session through the existing launch path, which holds the reply until the tab is up.
- **The popup** is a new popup-only view, `View::Worktree`, special-cased in the panel as the picker is. It runs no git: it sends `worktree.new` and closes on `Ok`.
- **Where you were:** tmux expands `display-popup -d`, so `Ctrl-a w` starts the popup in the pressed pane's folder (`#{pane_current_path}`), and the popup picks the project that folder is under. The tree and projects views open the same popup themselves with `--project ID`.
- **Finding repositories** is done by the popup's own process on a thread: it walks the brain's folders (the `brain` topic carries them) for git repositories.

**Tech Stack:** Rust, the `git` program (run by the daemon through `moa_platform::spawn::Spawner`), tmux 3.4+, SQLite (`rusqlite_migration`), insta snapshots, nextest; real-tmux e2e in `crates/moa/tests`.

**Spec:** `docs/superpowers/specs/2026-12-16-moa-worktree-sessions-design.md`

## Global Constraints

- **The name.** One typed name gives:
  - the branch: the name, trimmed, each space written `-`, nothing else changed (`/` allowed);
  - the folder: `<main checkout>/.claude/worktrees/<name with each / written ->`;
  - the session's title: the branch.
- **The start.** With an `origin` remote: its default branch, after `git fetch origin`. A fetch that fails or passes `FETCH_LIMIT` (8 s) doesn't stop the work. Without `origin`: the main checkout's current branch. The new branch never tracks its start (`--no-track`).
- **Taken** is: a local branch of that name, a remote-tracking branch `origin/<name>`, or the folder existing. Each is refused, naming which.
- **Where.** Always under the repository's main checkout, also when asked from inside another worktree.
- **Ignored.** If git doesn't already ignore the new folder, moa appends `/.claude/worktrees/` to the repository's `info/exclude`. It never edits `.gitignore`.
- **Must never happen:**
  - an existing branch or folder is overwritten or reused;
  - anything in another checkout changes (no checkout, stash, pull, or reset anywhere);
  - a worktree exists that moa's answer didn't name;
  - anything is deleted after a failure.
- **Answers, verbatim** (`{shown}` is a path with home written `~`):
  - `a worktree needs a name`
  - `a branch name can't have '{bad}' in it` (`{bad}` is the first of: a control character shown as `^?`, `~`, `^`, `:`, `?`, `*`, `[`, `\`, `..`, `//`, `@{`)
  - `'{name}' can't be a branch name` (it starts with `-`, `/` or `.`; ends with `/`, `.` or `.lock`; has a part starting with `.` or ending `.lock`; or is `@` or `HEAD`)
  - `the branch {branch} already exists`
  - `origin already has a branch {branch}`
  - `{shown} already exists`
  - `{shown} isn't a git repository`
  - `{shown} is a bare repository; moa needs a checkout`
  - `can't tell origin's main branch; run: git remote set-head origin --auto`
  - `can't find git`
  - `git said: {line}` (git's first line of stderr, for anything else)
  - success, before the launch's own text: `worktree {branch} created from {base} at {shown}`, then, when the fetch didn't work: ` as of {age} ago: fetch failed` (the age of `FETCH_HEAD`, written as `moa_core::time::age` writes ages) or `, never fetched: fetch failed`
  - joined to the launch's answer with ` · `: on success `{said} · opened {title} with {account} in {cwd}`; on failure `{said} · but its session didn't open: {why}`
- **Hard project rules:**
  - Cargo only via `nix develop --command`.
  - Tests only under /tmp roots. Compare paths canonical (`/tmp` is `/private/tmp` on macOS).
  - Never a blanket `cargo insta accept`: read and accept each changed snapshot.
  - Public MIT repo: no machine or account specifics.
  - Never run the real `claude`, `launchctl` or `systemctl`; never touch the live `-L moa` tmux server or `~/.local/*/moa*`.
  - Never modify `spike/`.
  - Log lines hold ids and fixed sentences only: never a path, a branch, a name or a title (S15).
  - Every child process the daemon starts goes through `Spawner`.
  - Reuse before writing: search for an existing helper first. A duplicated logic block is an Important review finding.
  - A key that's already taken is never reused. `w` is free after `Ctrl-a`, and in the tree and projects views.

## Review Focus

1. **A fetch that hangs** (no network, an ssh passphrase prompt): the work goes on after 8 s from what git already has, git is never left running, and nothing ever waits on a terminal (`GIT_TERMINAL_PROMPT=0`, stdin closed). Pinned in Task 3.
2. **The caller goes away while git runs** (the popup is closed with Esc, or its terminal dies): the worktree and session are still made and recorded, nobody is told, and nothing panics. Pinned in Task 4.
3. **The session refuses or its tab fails after the worktree exists:** the answer names the worktree's folder, the record is kept, and nothing is removed. Pinned in Task 4.
4. **A project whose folder is a subfolder of its repository, and a session that is itself in a worktree:** the worktree goes under the main checkout, and the session opens in the matching subfolder. Pinned in Tasks 3 and 4.
5. **Names at the edges:** `v1/toast width` (a `/` and a space), a name differing only by case from an existing branch on a case-insensitive disk, a 200-character name, CJK. Each is created correctly or refused with one of the answers above; none panics or half-creates. Pinned in Tasks 2 and 3.

---

### Task 1: The record (`workspaces`)

**Files:**
- Create: `crates/moa-store/src/sql/0004_workspaces.sql`
- Modify: `crates/moa-store/src/schema.rs` (the migration, `SCHEMA_VERSION = 4`), `rows.rs` (columns, reader, `write` arm), `snapshot.rs` (`load_snapshot`, the `Snapshot` literal, `next_ids`)
- Modify: `crates/moa-core/src/model.rs`, `change.rs`, `state.rs`
- Test: `crates/moa-store/tests/open.rs`, `crates/moa-store/tests/snapshot.rs`, `crates/moa-store/tests/round_trip.rs`

Follow `terminals` end to end as the worked example (`Terminal`, `Change::Terminal`, `Table::Terminal`, `rows::terminal`).

**Interfaces:**
- Produces:
  - SQL, one statement:
    ```sql
    CREATE TABLE workspaces (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, repo TEXT NOT NULL,
      branch TEXT NOT NULL, base_ref TEXT NOT NULL, base_commit TEXT NOT NULL, created_by TEXT NOT NULL,
      project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL,
      session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL, created_at INTEGER NOT NULL) STRICT;
    ```
  - `WorkspaceId` (through `int_ids!`).
  - `CreatedBy` (through `str_enum!`): `You => "you"`, `Moa => "moa"`, `Agent => "agent"`.
  - `pub struct Workspace { pub id: WorkspaceId, pub path: String, pub repo: String, pub branch: String, pub base_ref: String, pub base_commit: String, pub created_by: CreatedBy, pub project_id: Option<ProjectId>, pub session_id: Option<SessionId>, pub created_at: UtcMs }`, with `Terminal`'s derives.
  - `Change::Workspace(Workspace)`: no topic (`&[]`), row `("workspaces", "#{id}")`.
  - `Table::Workspace`, `NextIds.workspace`, `Snapshot.workspaces: Vec<Workspace>`, `State.workspaces: BTreeMap<WorkspaceId, Workspace>` (`pub(crate)`), and `pub fn workspaces(&self) -> impl Iterator<Item = &Workspace>`.
  - An unknown `created_by` loads as `you`, with a load note, as `opened_by` does.

- [ ] **Step 1: Write the failing tests**
  - `open.rs`: add `workspaces` to the sorted table list in `new_db_is_at_the_current_version_with_every_table`; the version pins become 4; add `a_version_3_db_gains_workspaces`, modelled on the existing upgrade test.
  - `snapshot.rs`: `a_workspace_round_trips` (every field set; then one with `project_id` and `session_id` `None`); `next_ids.workspace` is one past the highest id; `an_unknown_created_by_loads_as_you_with_a_note`.
  - `round_trip.rs`: `workspaces_are_not_exported`, beside `terminals_are_not_exported`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-store`. Expected: compile errors for the missing items.
- [ ] **Step 3: Implement** the migration, model, change, state and store pieces listed above.
- [ ] **Step 4: Run them and see them pass.** `nix develop --command cargo nextest run -p moa-store -p moa-core` and `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`. Expected: all pass.
- [ ] **Step 5: Commit.** `git commit -m "v1: a record for every worktree moa creates"`.

### Task 2: The rules and the words (pure)

**Files:**
- Create: `crates/moa-core/src/worktree.rs`, registered in `lib.rs`
- Test: unit tests in the same file

**Interfaces:**
- Produces, all `pub` in `moa_core::worktree`:
  - `pub const WORKTREES: &str = ".claude/worktrees";`
  - `pub fn branch_name(typed: &str) -> Result<String, String>`: trims, writes each space `-`, then refuses with the three name answers from Global Constraints.
  - `pub fn dir_name(branch: &str) -> String`: each `/` written `-`.
  - `pub fn worktree_dir(main: &Path, branch: &str) -> PathBuf`: `main/.claude/worktrees/<dir_name>`.
  - `pub fn session_dir(main: &Path, worktree: &Path, project: &Path, is_dir: impl Fn(&Path) -> bool) -> PathBuf`: when `project` is strictly under `main` and not under `main/.claude/worktrees`, and the same relative folder is a folder in `worktree`, that folder; else `worktree`.
  - `pub struct GitAsk { pub job: u64, pub folder: PathBuf, pub branch: String }`
  - `pub enum Fetch { Fresh, Stale { last: Option<UtcMs> }, NoRemote }`
  - `pub struct Made { pub main: PathBuf, pub path: PathBuf, pub branch: String, pub base_ref: String, pub base_commit: String, pub fetch: Fetch }`
  - `pub enum Refusal { NotARepo(PathBuf), Bare(PathBuf), BranchTaken(String), RemoteTaken(String), FolderTaken(PathBuf), NoMain, NoGit, Git(String) }`, with `pub fn text(&self, home: &Path, canonical: fn(&Path) -> PathBuf) -> String` giving the answers verbatim (paths through `ops::term::with_tilde`, as `prompt.rs` uses it).
  - `pub struct GitDone { pub job: u64, pub result: Result<Made, Refusal> }`
  - `pub fn said(made: &Made, now: UtcMs, home: &Path, canonical: fn(&Path) -> PathBuf) -> String`: the success sentence, verbatim.
  - All of these derive `Clone, PartialEq, Eq, Debug`.

- [ ] **Step 1: Write the failing tests**
  - `branch_name`:
    - `toast-width` → itself; ` toast width ` → `toast-width`; `v1/toast width` → `v1/toast-width`; `設計` → itself; a 200-character name of `a` → itself.
    - `""` and `"   "` → `a worktree needs a name`.
    - `a..b`, `a~b`, `a^b`, `a:b`, `a?b`, `a*b`, `a[b`, `a\b`, `a//b`, `a@{b`, and `a\u{7}b` → `a branch name can't have '{bad}' in it` with that `bad` (`^?` for the control character).
    - `-x`, `/x`, `.x`, `x/`, `x.`, `x.lock`, `a/.b`, `a.lock/b`, `@`, `HEAD` → `'{name}' can't be a branch name`.
  - `dir_name("v1/a/b")` is `v1-a-b`; `worktree_dir("/r", "v1/x")` is `/r/.claude/worktrees/v1-x`.
  - `session_dir`:
    - project `/r` → the worktree;
    - project `/r/packages/a`, which is a folder in the worktree → `<worktree>/packages/a`;
    - the same when it isn't a folder there → the worktree;
    - project `/r/.claude/worktrees/old` → the worktree;
    - project `/elsewhere` → the worktree.
  - `Refusal::text`: one assertion for each variant against Global Constraints, with a home that shortens the path to `~/…`.
  - `said`: `Fresh` and `NoRemote` end at the path; `Stale { last: Some(three days before now) }` ends ` as of 3d ago: fetch failed` (whatever `time::age` writes for three days; pin its actual output); `Stale { last: None }` ends `, never fetched: fetch failed`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'test(worktree)'`. Expected: compile errors.
- [ ] **Step 3: Implement** the module.
- [ ] **Step 4: Run them and see them pass,** with clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: a worktree's name, folder and answers"`.

### Task 3: The daemon runs git

**Files:**
- Modify: `crates/moa-core/src/effect.rs` (`Effect::Git(GitAsk)`, in `runs_at_once()`; `Input::Git(GitDone)`), `crates/moa-core/src/core.rs` (`Input::Git(_) => Vec::new()` for now: Task 4 replaces it)
- Create: `crates/moa-daemon/src/core_task/git.rs`
- Modify: `crates/moa-daemon/src/core_task/drain.rs` (the effect's arm, the "handled above" list, its name), `core_task/mod.rs` (wiring, where `Scans` is wired)
- Modify: `crates/moa-testkit/src/lib.rs` (or a new `git.rs` there): a test helper
- Modify: `flake.nix`: `git` beside `tmux` wherever tests run (the check's `nativeBuildInputs` and the dev shell)
- Test: unit tests in `git.rs`; `crates/moa-daemon/src/core_task/tests.rs`

**Interfaces:**
- Consumes: `GitAsk`, `GitDone`, `Made`, `Fetch`, `Refusal`, `worktree_dir` from Task 2.
- Produces:
  - `Effect::Git(GitAsk)` and `Input::Git(GitDone)`.
  - In `git.rs`:
    - `pub(super) struct Git { pub exe: Option<PathBuf>, pub spawner: Spawner, pub fetch_limit: Duration, pub add_limit: Duration }` and `pub(super) async fn worktree(git: &Git, ask: &GitAsk) -> Result<Made, Refusal>`: one job, as listed below. `exe` is `git` found on the daemon's `PATH`, `None` when it isn't there.
    - `pub(super) struct Gits` with `pub(super) fn real(spawner: Spawner) -> Gits` (`FETCH_LIMIT`, `ADD_LIMIT`), `pub(super) fn with(run: impl Fn(&GitAsk) -> Result<Made, Refusal> + Send + Sync + 'static) -> Gits` (tests), and `pub(super) fn ask(&self, ask: GitAsk, done: impl FnOnce(GitDone) + Send + 'static)`. Jobs run one at a time, in the order asked; none is dropped (unlike `Scans`). A job that panics is logged with its job number only and answers `Refusal::Git("git couldn't be run".into())`.
  - `pub const FETCH_LIMIT: Duration = Duration::from_secs(8);` and `pub const ADD_LIMIT: Duration = Duration::from_secs(60);` in `git.rs`.
  - `moa_testkit::git_repo(dir: &Path) -> PathBuf`: `git init -b main`, a local identity (`user.name`, `user.email` set in the repo, generic values), one commit; returns the canonical folder. And `moa_testkit::git(dir: &Path, args: &[&str]) -> String` for tests to run git and read its output.

**What a job does, in order** (every git call has `-C`, stdin closed, `GIT_TERMINAL_PROMPT=0`, and is killed at its limit, as `follow.rs`'s `said` kills its child):
1. `exe` is `None` → `NoGit`.
2. `rev-parse --git-common-dir` in `folder` fails → `NotARepo(folder)`. The main checkout is the common dir's parent when the common dir is named `.git`; otherwise `Bare(folder)`. Resolve it against `folder` and make it canonical.
3. `remote get-url origin` fails → no remote: the start is `symbolic-ref --quiet --short HEAD` of the main checkout (a detached HEAD → `NoMain`), and `Fetch::NoRemote`.
4. With a remote: `fetch --quiet origin` within `FETCH_LIMIT`. It worked → `Fetch::Fresh`; otherwise `Fetch::Stale { last }`, `last` being `FETCH_HEAD`'s modified time in the common dir, if the file exists. The start is `symbolic-ref --quiet --short refs/remotes/origin/HEAD`; if that's unset, `origin/main` then `origin/master`, whichever `show-ref --verify` finds; none → `NoMain`.
5. `show-ref --verify --quiet refs/heads/<branch>` succeeds → `BranchTaken`. `refs/remotes/origin/<branch>` → `RemoteTaken`. `worktree_dir(main, branch)` exists (anything at that path) → `FolderTaken`.
6. `check-ignore -q .claude/worktrees/<dir>` in the main checkout exits 1 → append the line `/.claude/worktrees/` to `<common dir>/info/exclude`, creating the folder and file if needed and keeping what's there.
7. `rev-parse --verify <start>^{commit}` is the base commit.
8. `worktree add --no-track -b <branch> <path> <start>` within `ADD_LIMIT`. A failure → `Git(first line of stderr)`.

- [ ] **Step 1: Write the failing tests** (`git.rs`, each in a fresh folder under /tmp with `git_repo`; an "origin" is a second local repository added as the remote):
  - `a_worktree_is_made_from_origins_main`: `Made` has the canonical main checkout, `path` `<main>/.claude/worktrees/toast-width`, `base_ref` `origin/main`, `base_commit` equal to `origin/main`'s, `Fetch::Fresh`. In the worktree `git branch --show-current` is `toast-width`, and `git rev-parse --abbrev-ref toast-width@{upstream}` fails (no tracking).
  - `the_fetch_brings_origins_newest_commit`: a commit made in the origin after the clone is the base commit.
  - `a_slash_in_the_branch_is_a_dash_in_the_folder`: branch `v1/x` → folder `v1-x`, branch `v1/x`.
  - `no_remote_starts_from_the_main_checkouts_branch`: `Fetch::NoRemote`, `base_ref` `main`.
  - `a_fetch_that_fails_uses_what_git_has`: the remote's URL is changed to a folder that doesn't exist → `Fetch::Stale`, the worktree is still made from the old `origin/main`. With no `FETCH_HEAD`, `last` is `None`.
  - `a_fetch_that_hangs_is_cut_at_the_limit`: with a `Git` whose `fetch_limit` is 200 ms and whose `exe` is a script that sleeps on `fetch` and passes everything else to the real git, the job returns `Fetch::Stale` in under 5 s and no sleeping process is left.
  - `a_taken_branch_a_remote_branch_and_a_taken_folder_are_refused`: the three refusals; after each, `git worktree list` has one entry and no new branch exists.
  - `asked_from_inside_a_worktree_it_goes_beside_it`: `folder` is `<main>/.claude/worktrees/first`; the new one is `<main>/.claude/worktrees/second`.
  - `asked_from_a_subfolder_it_goes_under_the_repository`: `folder` is `<main>/packages/a`.
  - `the_folder_is_ignored_locally_once`: after two jobs, `info/exclude` has `/.claude/worktrees/` once, the main checkout's `git status --porcelain` is empty, and `.gitignore` doesn't exist. In a repository whose `.gitignore` already covers it, `info/exclude` isn't touched.
  - `not_a_repository_a_bare_one_and_no_git`: the three refusals (`NoGit` with `exe: None`).
  - `nothing_else_changes`: the main checkout's `HEAD`, branch and `git status --porcelain` are the same before and after a job, with an uncommitted change sitting in it.
  - `a_branch_differing_only_by_case`: with `Fix` existing, asking for `fix` is either made as its own branch or refused with `BranchTaken`, `FolderTaken` or `Git(_)`; in every outcome `git worktree list` matches what the result says.
  - `jobs_run_one_at_a_time_in_order_and_none_is_dropped` and `a_job_that_panics_answers_and_the_next_still_runs`, with `Gits::with`.
  - `tests.rs`: `the_daemon_runs_a_git_job_and_hands_back_its_answer`: an `Effect::Git` through the drain with `Gits::with` gives one `Input::Git` with the same job number.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-daemon -E 'test(git) | test(worktree)'`. Expected: compile errors.
- [ ] **Step 3: Implement** the effect, the input, `git.rs`, the drain arm and the wiring; add `git` to `flake.nix`.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-daemon -p moa-core -p moa-testkit`, clippy as in Task 1, and `nix flake check` to prove the check has git. Hammer `a_fetch_that_hangs_is_cut_at_the_limit` alone 30 times with a counter; it must pass every time.
- [ ] **Step 5: Commit.** `git commit -m "v1: the daemon creates a git worktree for the core"`.

### Task 4: The request (`worktree.new`), and `moactl worktree new`

**Files:**
- Create: `crates/moa-core/src/ops/worktree.rs`, registered in `ops/mod.rs`
- Modify: `crates/moa-core/src/op.rs` (`Op::WorktreeNew`, `METHODS`, `writes()`, `method()`), `core.rs` (the op's arm, beside `SessionOpen`'s; `Input::Git`; `Input::ClientGone`), `state.rs` (the waiting jobs)
- Modify: `crates/moa-core/src/ops/launch.rs` (`OpenArgs.project`, `check_open`, the said sentence), `tmux/link.rs` (`Launching.said`)
- Modify: `crates/moa-core/src/ops/projects.rs` (`create`, taken out of `add`)
- Modify: `crates/moa-proto/src/cli.rs` (`Verb::Worktree`, `VERB_NAMES`, `Verb::name()`, `to_op`), `crates/moa/src/ctl.rs` (brain by folder, as for `SessionOpen`)
- Test: new `crates/moa-core/tests/worktree.rs`; `crates/moa-core/tests/open.rs`; `crates/moa-proto/tests/cli.rs`; the protocol schema snapshot

**Interfaces:**
- Consumes: Task 1's `Workspace`, `CreatedBy`, `Change::Workspace`, `Table::Workspace`; Task 2's whole module; Task 3's `Effect::Git`, `Input::Git`.
- Produces:
  - `#[serde(rename = "worktree.new")] WorktreeNew { #[serde(default)] project: Option<String>, #[serde(default)] folder: Option<PathBuf>, name: String, #[serde(default)] bg: bool }`. It writes.
  - `pub(crate) struct NewArgs { pub project: Option<String>, pub folder: Option<PathBuf>, pub name: String, pub focus: bool }` (`focus` is `!bg`).
  - `pub(crate) fn new(state: &mut State, now: &Now, caller: &Caller, args: NewArgs, tell: Tell) -> Vec<Effect>` and `pub(crate) fn made(state: &mut State, now: &Now, done: GitDone) -> Vec<Effect>` in `ops/worktree.rs`.
  - `OpenArgs` gains `pub project: Option<ProjectId>`: when set it is the session's project; otherwise `project_for`, as today. Every existing caller passes `None`.
  - `pub(crate) fn check_open(state: &State, a: &OpenArgs) -> Result<(), OpError>` in `launch.rs`: the checks `open` runs before it commits (terminal up, full path, account, launcher, route, group), moved out of `open`, which calls it. Same answers, same order.
  - `Launching` gains `pub said: Option<String>`. In `opened`, when set: an `Ok` answer's text becomes `{said} · {text}`, an `Err` becomes `{said} · but its session didn't open: {why}`. Every existing `Launching` has `None`.
  - `pub(crate) fn create(state: &mut State, tx: &mut Tx, now: &Now, name: &str, folder: &Folder, summary: Option<&str>) -> Result<ProjectId, OpError>` in `projects.rs`: the row-building block of `add`, which now calls it. `folder` (the check) becomes `pub(crate)`.
  - `moactl worktree new <project> <name> [--bg]`. `<project>` starting with `/`, `~` or `.` is a folder (`resolve_path`); anything else is a project's name. It prints the op's text; `--json` prints `{"path", "branch", "base", "session"}`.

**What `new` does, in order. Nothing is made until step 6:**
1. `branch_name(name)`; a refusal is the answer.
2. Exactly one of `project` and `folder`, else `worktree new needs a project or a folder`.
   - A project by name, as `project show` finds one: none → `no project matches '{name}'`; no folder → `no folder for {name}`.
   - A folder: made canonical; when `project_for` finds a project for it, that project; otherwise it will become one, so `projects::folder`'s check runs now and its refusal is the answer.
3. `check_open` for that folder with no account named (the brain's `open_account`), title the branch.
4. The job number is the next of a counter in `State` that starts at 1.
5. Who asked: `Caller::Moa` → `CreatedBy::Moa`; `Caller::Session(..)` → `Agent`; otherwise `You`.
6. The job waits in `State` (`worktree_jobs: BTreeMap<u64, WorktreeJob>` holding the `Tell`, the project if any, the folder, the branch, who asked and whether to bring the tab to the screen), and `Effect::Git(GitAsk { job, folder, branch })` goes out.

**What `made` does:** an unknown job number is logged (the number only) and ignored. A refusal is told (`Refusal::text`). Otherwise, in one commit:
1. The project: the waiting one, or `projects::create` for `made.main`, named after its last folder; when that name is taken, the same name followed by ` 2`, ` 3`, … until one is free. `projects::folder` is run again for `made.main`; if it refuses now (the config changed meanwhile, or a project took the folder), no project is made: the session gets whatever `project_for` finds, which may be none.
2. The session: `open` with `path` `session_dir(made.main, made.path, the project's folder, is_dir)`, title the branch, `project` set, and `Launching.said` the `said` sentence. Its reply is the job's `Tell`.
3. The record: a `Workspace` with `path`, `repo` (`made.main`), `branch`, `base_ref`, `base_commit`, who asked, the project, the session (`None` when `open` refused) and `created_at`.
4. When `open` refuses, the record is still committed and the answer is `{said} · but its session didn't open: {why}`.

**`Input::ClientGone`:** a waiting job whose `Tell::Reply` belongs to that connection keeps running with nobody to tell (`Tell::Quiet`).

- [ ] **Step 1: Write the failing tests** (`crates/moa-core/tests/worktree.rs`, on `common::loaded`, feeding `Input::Git` by hand):
  - `a_request_checks_then_asks_git`: one `Effect::Git` with job 1, the project's folder and branch `toast-width`; no change committed; no reply yet.
  - `a_bad_name_an_unknown_project_and_a_folder_outside_the_brain_are_refused_at_once`: each answers with its sentence and emits no `Effect::Git`.
  - `an_account_that_cant_open_there_is_refused_before_git` (an account limited by `only`): `open`'s own sentence, no `Effect::Git`.
  - `gits_answer_records_the_worktree_and_opens_its_session`: after `Input::Git(Ok(made))`, the commit holds a `Workspace` (every field checked, `created_by` `you`) and a session whose `cwd` is `made.path`, title `toast-width` and project the asked one; the `new-window` effect follows. Once the tab is bound the reply's text is `worktree toast-width created from origin/main at ~/… · opened toast-width with … in …`.
  - `a_repository_that_isnt_a_project_becomes_one`: a folder under the brain's folders with no project → a project named after the folder; with that name taken, `<name> 2`.
  - `a_projects_subfolder_is_where_the_session_opens`: project folder `<main>/packages/a` and `is_dir` true for it in the worktree → the session's `cwd` is `<worktree>/packages/a`, and its project is still that project.
  - `a_refusal_from_git_is_the_answer_and_nothing_is_recorded`: `RemoteTaken("x")` → `origin already has a branch x`; no change.
  - `the_session_refusing_after_git_keeps_the_record`: the link goes down between the request and git's answer → the reply is `{said} · but its session didn't open: …`, and a `Workspace` with `session_id: None` is committed.
  - `a_tab_that_fails_says_where_the_worktree_is`: `OpenEnd::Failed` → the reply starts with the said sentence, then ` · but its session didn't open: `.
  - `the_caller_leaving_doesnt_stop_it`: `Input::ClientGone` before git's answer → the worktree is recorded and the session opened, with no `Effect::Reply`.
  - `an_answer_for_an_unknown_job_is_ignored`.
  - `moa_and_an_agent_are_recorded_as_who_asked`: `Caller::Moa` → `moa`; a session caller → `agent`.
  - `bg_leaves_the_tab_in_the_background`.
  - `open.rs`: `check_open_and_open_refuse_alike` (each existing refusal, through both); `an_open_with_a_project_keeps_it`.
  - `cli.rs`: `worktree_new_parses` (`worktree new moa toast-width` → project `moa`; `worktree new ~/x n --bg` → a folder and `bg`; a missing name is a usage error).
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -p moa-proto -E 'test(worktree) | test(check_open) | test(an_open_with)'`. Expected: compile errors.
- [ ] **Step 3: Implement.** The protocol schema snapshot changes by one method: read its diff, then accept it.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-core -p moa-proto -p moa-daemon -p moa`, clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: worktree.new makes a worktree and opens a session in it"`.

### Task 5: The popup

**Files:**
- Modify: `crates/moa-core/src/panel.rs` (`View::Worktree`: `ALL`, `word()` `worktree`, `label()`, `is_popup()` true, `framed()`, `popup_tests`; `WORKTREE_SIZE`, `WORKTREE_TITLE`)
- Create: `crates/moa-view/src/views/worktree.rs`, `crates/moa-view/src/panel/worktree_keys.rs`
- Modify: `crates/moa-view/src/views/mod.rs` (`build`, `not_yet`), `keys.rs` (`hint`, `picture_hint`), `panel/mod.rs` (the form's state, `key`, `quits`, `paste`, `replied`, `screen`), `geometry.rs`
- Create: `crates/moa-tui/src/repos.rs`
- Modify: `crates/moa-tui/src/run.rs` (`topics`, `PanelOptions.start`, the scan), `crates/moa/src/panel.rs` (`--project`, the folder it started in, `once_view`, the `VIEWS`/`ONCE_VIEWS` text)
- Modify: `crates/moa-core/src/route.rs` (`deepest_under`), `crates/moa-core/src/ops/projects.rs` (`project_for` uses it)
- Test: new `crates/moa-view/tests/worktree.rs`; `crates/moa-view/tests/text.rs`, `never_panic.rs`; unit tests in `repos.rs`; `crates/moa-tui/tests/run.rs`; the protocol schema snapshot

**Interfaces:**
- Consumes: `Op::WorktreeNew` from Task 4; `branch_name`, `dir_name`, `worktree_dir` from Task 2.
- Produces:
  - `View::Worktree`, word `worktree`, label `New worktree`. `pub const WORKTREE_SIZE: &str = "-w 70% -h 50%";` and `pub const WORKTREE_TITLE: &str = "⑂ new worktree";` beside `INBOX_SIZE`.
  - `(true, View::Worktree) => &[Topic::Projects, Topic::Brain]` in `topics`.
  - `pub struct Start { pub folder: Option<PathBuf>, pub project: Option<ProjectId> }` in `moa-view`, a `PanelOptions.start: Start` field, and `Panel::set_start(&mut self, start: Start)`.
  - `moa panel worktree --once [--project ID]`: `start.folder` is the folder the process started in, made canonical; `start.project` is the flag.
  - `pub fn find(roots: &[PathBuf], depth: usize) -> Vec<PathBuf>` in `repos.rs`: every folder holding a `.git` (a folder or a file), from each root down to `depth` folders below it; it doesn't look inside a repository, a hidden folder or `node_modules`; canonical, sorted, without duplicates. `pub fn root_of(folder: &Path) -> Option<PathBuf>`: the nearest folder at or above it holding a `.git`. `pub const DEPTH: usize = 3;`
  - `pub fn deepest_under<'a, T>(folders: impl IntoIterator<Item = (T, &'a Path)>, path: &Path) -> Option<T>` in `moa_core::route`: the `T` whose folder is the longest whole-folder prefix of `path` (as `is_under` judges); between equals, the first given. `project_for` calls it with each project's stored and canonical folders, oldest project first, so it answers as it does today (its existing tests must pass unchanged).
  - `pub struct Repos { pub found: Vec<PathBuf>, pub roots: BTreeMap<PathBuf, Option<PathBuf>> }` in `moa-view` (`roots`: each project folder's repository, `None` when it has none) and `Panel::set_repos(&mut self, repos: Repos)`. The panel's loop runs the walk on a thread once the `brain` and `projects` topics have both arrived, and never in its own loop.

**How the form behaves:**
- **The project line** starts as: `start.project` when it names a project with a folder; else the project whose folder `start.folder` is under, the deepest (`deepest_under`, the same rule `project_for` uses; don't write it twice); else empty, with the search open.
- **Tab** opens the search on the project line; Tab or Esc there goes back without changing the project. Typing filters with the picker's `rank`. The list is: projects with a folder, the most recently active first; then found repositories no project's folder equals, by path. Each row shows the name and the folder with `~`. ↑/↓ and Ctrl-p/Ctrl-n move; Enter picks and moves to the name.
- **A project whose folder has no repository** (after the walk has answered) is drawn dim. Picking it shows `{shown} isn't a git repository` and stays in the search.
- **The name line** is an `Editor`. Under it, two lines that follow what's typed: `branch {branch}, from the main branch` and the folder (`worktree_dir` over the project's repository, or over its folder until the walk answers) with `~`; or `branch_name`'s refusal in place of both. With no name yet they're empty.
- **Enter on the name:** with no project, the search opens. With a refused name, nothing is sent. Otherwise `Out::Send(Op::WorktreeNew { project: None, folder: Some(the project's folder, or the repository's), name: the typed text, bg: false })`, the last line says `creating the worktree…`, and keys other than Esc and Ctrl-c wait.
- **The reply:** `Ok` → `Out::Close`. A refusal → its text on the last line, the form as it was, ready for another Enter.
- **Esc, Ctrl-c and Ctrl-g** close the popup from the name line.
- **The hint line:** `⏎ create · Tab project · Esc cancel`; in the search, `⏎ pick · Tab back · Esc back`.
- Every letter typed goes into the line being edited, `j`, `k`, `q` and space included, as in the picker.

- [ ] **Step 1: Write the failing tests**
  - `crates/moa-view/tests/worktree.rs`, with a `T` helper as `tests/picker.rs` has, on `fixture::lantern()`:
    - `it_starts_on_the_project_of_the_folder_it_opened_in`, also for a folder inside `<project>/.claude/worktrees/x`; `a_project_flag_wins_over_the_folder`; `outside_any_project_the_search_is_open`.
    - `typing_a_name_shows_the_branch_and_the_folder`: `v1/toast width` shows `branch v1/toast-width, from the main branch` and `…/.claude/worktrees/v1-toast-width`; `a..b` shows `a branch name can't have '..' in it`.
    - `enter_sends_the_request_and_ok_closes`: the op's `folder` and `name`; `creating the worktree…`; a second Enter sends nothing; `replied(Ok)` gives `Out::Close`.
    - `a_refusal_stays_open_and_can_be_retried`.
    - `tab_searches_projects_then_found_repositories`: the order; typing filters; Enter picks; a found repository's folder is what's sent.
    - `a_project_without_a_repository_is_dim_and_refused`.
    - `j_k_q_and_space_are_typed`; `esc_in_the_search_goes_back_and_on_the_name_closes`.
    - `nothing_is_cut_at_narrow_widths`: at 40 and 20 columns every drawn line fits, with a CJK name.
  - `never_panic.rs` already runs every view of `ALL`; it must pass with the new one. `text.rs:75` gains the view.
  - `repos.rs`, in folders under /tmp: `it_finds_repositories_down_to_the_depth_and_not_past_it`; `it_doesnt_look_inside_a_repository_a_hidden_folder_or_node_modules`; `a_worktrees_git_file_counts`; `a_root_that_is_a_repository_is_found`; `a_root_that_doesnt_exist_is_skipped`; `root_of_finds_the_nearest_one_above`.
  - `crates/moa-tui/tests/run.rs`: `the_worktree_popup_reads_projects_and_the_brain_and_walks_once`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-view -p moa-tui -E 'test(worktree) | test(repos) | test(never_panic)'`. Expected: compile errors.
- [ ] **Step 3: Implement.** Accept the protocol schema snapshot's new view word after reading its diff.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-core -p moa-view -p moa-tui -p moa -p moa-proto -p moa-tmux`, clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: the new-worktree popup"`.

### Task 6: The keys, the menu, help, and the real-tmux test

**Files:**
- Modify: `crates/moa-core/src/keymap.rs` (the `w` row), `crates/moa-tmux/src/conf.rs` (`Popups`: the new view's popup, started in the pressed pane's folder)
- Modify: `crates/moa-view/src/keys.rs` (`Action::NewWorktree`, `w` in the tree and projects views, their hints), `panel/mod.rs` and `panel/tree_keys.rs` (`Out::Popup`), `crates/moa-tui/src/inbox.rs` and `run.rs` (opening it)
- Modify: snapshots: `crates/moa-tmux/tests/snapshots/conf__moa_tmux_{default,work}.snap`; `crates/moa-view/tests/snapshots/help__help_model.snap`, `help__help_screen.snap`, `panel__tree_hovered.snap`; `crates/moa-tui/tests/snapshots/render__help@*.snap`, `render__tree@*.snap`, `render__projects@*.snap`
- Test: `crates/moa-tmux/tests/conf.rs`; `crates/moa-view/tests/` (tree and projects); new `crates/moa/tests/worktree_e2e.rs`; `crates/moa/tests/common/mod.rs` if the rig needs a helper

**Interfaces:**
- Consumes: everything above.
- Produces:
  - In group 1 of `ctrl_a`, right after `n`: `plain("w", "New worktree session…", "a new session in a new worktree of a project: pick the project, type one name", Does::Popup(View::Worktree))`.
  - The popup's command: as the picker's, with `WORKTREE_SIZE`, `WORKTREE_TITLE`, `panel worktree --once --brain B`, and `-d '#{pane_current_path}'` in place of the literal home (in a menu, each `#` doubled once more, as the other popups' formats are).
  - `Action::NewWorktree`; `Out::Popup { view: View, project: Option<ProjectId> }`. `w` on a project's row gives that project; on a session's row, the session's project; on any other row, `None`.
  - `inbox::args` becomes general: `pub fn args(brain: &str, launch: &PanelLaunch, home: &Path, view: View, size: &str, title: &str, more: &[String]) -> Vec<String>`. The inbox calls it with what it has today; the worktree popup with `WORKTREE_SIZE`, `WORKTREE_TITLE` and `["--project", ID]` when there is one. One builder, two callers.
  - Hints: the tree's gains ` · w worktree` after `n new`; the projects view's gains ` · w worktree` after `n new session`; the picture's projects tab is left alone.

- [ ] **Step 1: Write the failing tests**
  - `conf.rs`:
    - `ctrl_a_w_opens_the_worktree_popup_where_you_are`: the `w` bind is a `display-popup` with `-d '#{pane_current_path}'`, the size, the title and `panel worktree --once`, inside the same `if -F '#{@moa_ctl}'` guard as the picker's.
    - `the_menu_has_the_worktree_entry`: `"New worktree session…" w` in the short and the tall menu of all three bindings, its `#{…}` doubled.
    - `the_menu_fits_a_small_terminal`: the table moves by one row (the tall menu from 29 rows); the short menu still draws `Leave moa` at 24.
  - The view: `w_on_a_project_row_asks_for_its_popup`, `w_on_a_session_row_asks_for_its_projects_popup`, `w_elsewhere_asks_with_no_project`; `inbox.rs` unit tests: `the_inbox_popups_arguments_are_what_they_were` (the exact vector, unchanged) and `the_worktree_popups_arguments_carry_the_project`.
  - `crates/moa/tests/worktree_e2e.rs`, on the rig, with a real repository made by `moa_testkit::git_repo` at `<root>/work/lantern`, a second local repository as its `origin`, and `moactl project add` for it:
    - `ctrl_a_w_makes_a_worktree_and_opens_its_session`: open a session in `lantern`; `r.key("w")`; the popup shows `project: lantern`; type `toast width`, Enter; the popup closes; a session titled `toast-width` exists whose folder is `<root>/work/lantern/.claude/worktrees/toast-width`, which is a git worktree on branch `toast-width`; the first session's folder, branch and `git status` are as before; `moactl sql` shows one `workspaces` row with `created_by` `you`.
    - `another_project_is_found_by_typing`: a second repository `<root>/work/kite` that is no project; `r.key("w")`, Tab, type `kit`, Enter, type `x`, Enter; the worktree is under `kite`, and `moactl project show kite` now finds a project.
    - `a_taken_name_stays_open_and_says_why`: with branch `dup` existing, the popup shows `the branch dup already exists` and is still open; Esc closes it; nothing was made.
    - `w_in_the_tree_opens_it_for_that_row`: from the tree, on `lantern`'s session row, `w` opens the popup with `project: lantern`.
    - `moactl_worktree_new_does_the_same`: `moactl worktree new lantern from-cli --bg` prints the said sentence and the worktree exists.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-tmux -p moa-view -p moa-tui -p moa -E 'test(worktree) | test(the_menu) | test(inbox)'`. Expected: FAIL.
- [ ] **Step 3: Implement,** then read and accept each changed snapshot: one new bind, one new menu line in six menus, the threshold from 28 to 29, one help row, two hint lines.
- [ ] **Step 4: Run everything:** `scripts/verify`. Expected: every step passes (the tmux 3.4 step skips where 3.4 isn't installed; CI's Linux job covers it). If a new e2e test fails once, hammer that one test with a counter before changing anything.
- [ ] **Step 5: Commit.** `git commit -m "v1: Ctrl-a w and the tree's w open the new-worktree popup"`.

---

## Where this plan differs from the design, on purpose

- **The popup's preview says `from the main branch`,** not `from origin/main`: the popup runs no git, so it can't know the name. The answer after creation names the real start.
- **One busy line** (`creating the worktree…`), not separate `fetching` and `creating` lines: the request has one answer.
- **A key pressed while a cockpit panel has the keyboard** (the console, the tree) opens the popup with the search open and the most recently active project first, since that pane's folder isn't a project's. From the tree, `w` on a row is the direct way.
- **If moa restarts or upgrades during the few seconds git runs,** the worktree can exist with no record and no session. Asking again with the same name is refused (`… already exists`), and the manager's list will show it as found.
