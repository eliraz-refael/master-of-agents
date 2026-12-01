# The task coach, PR 1: data and verbs — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** add the coach's data (steps, last movement, look dates, hints, history, blocks) and the verbs moa uses as its hands. Nothing shows in the UI yet, and no prompt changes.

**Architecture:** one additive migration (`0002_coach.sql`). Each new column or table flows through the usual five places:
- the model struct;
- a `Change` variant;
- `State::apply` and `Snapshot`;
- `rows.rs` read and write;
- snapshot loading.

Verbs follow the existing path, `Verb` (clap) → `Op` → `ops::*` handler → `tx.commit(changes)`. Every rule (parent closing, history rows, `moved_at`) is applied inside the handler's single commit.

**Tech stack:** Rust, rusqlite + rusqlite_migration, clap, and the existing moa-core / moa-store / moa-proto crates.

**Spec:** `docs/superpowers/specs/2026-11-30-moa-task-coach-design.md`, sections 2, 3 (`moved_at` only) and 5. This plan covers PR 1 of the four: data and verbs.

## Global Constraints

- **The migration is additive.** It goes in a new file, `crates/moa-store/src/sql/0002_coach.sql`. `SCHEMA_VERSION` becomes 2. `0001_v1.sql` is never edited: the switch-over happened on 2026-11-30, so P6's "edit in place" no longer applies.
- **export-spike ignores all new data.** Switch back loses nothing the spike had.
- **Steps are one level deep.** A step's project is its parent's project.
- **A parent becomes done** when all of its steps are closed (done or dropped) and at least one of them is done. This happens in the same commit as the last step's change.
- **Closing a parent** (done or dropped) drops its open steps, in the same commit.
- **`moved_at`** is set when a task is added, and when its status, title or `who` changes, or a step is added under it. `updated_at` keeps its current meaning.
- **`task_history` kinds** are exactly: shown, carded, not_now, ignored, chose, skipped, broke_down, handed, pruned. Only the core writes rows; there is no verb that writes a row directly.
- **`task_blocks` is set only by `task set ID --blocks ID,ID`.** `--blocks ""` clears it. `blocked_on` is unchanged.
- **Dates for `--look`** use the due-date grammar, plus "in N days". `""` clears.
- **A shelved project** uses the existing `paused` status.
- **`send` doesn't wait for a reply.** Every `send` adds a feed line: `sent 'TITLE' to SESSION`.
- **The new verbs are moa's hands.** No UI key reaches them in this PR.
- **Commits:**
  - messages start with `v1: ` and end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`;
  - `scripts/verify quick` passes before each commit;
  - cargo runs only through `nix develop --command`.
- **The repo is public (MIT):** no machine, employer or account specifics. Tests run only under /tmp roots.

## Review Focus

1. **A real v1 database with tasks migrates cleanly.**
   - Every existing task gets `moved_at = updated_at`.
   - The backup is taken first, as for any older database.
   - The daemon starts on the result.
   - Owned by Task 1: `a_v1_db_with_tasks_migrates_and_backfills_moved_at`.
2. **A parent with all steps dropped and none done stays open.** It doesn't flip to done. Owned by Task 2.
3. **A step can't have steps, and can't be placed in another project.** A `--under` on a step, or with a PROJECT different from the parent's, is refused with a clear message. Owned by Task 2.
4. **Renaming a project onto an existing name is refused,** ignoring case. A rename keeps its sessions, tasks and notes linked. Owned by Task 4.
5. **`send` to a name that matches no session, or more than one, is refused.** Nothing is written and no history row is added. Owned by Task 5.

---

### Task 1: The migration and the data model

**Files:**
- Create `crates/moa-store/src/sql/0002_coach.sql`.
- Modify:
  - `crates/moa-store/src/schema.rs` (append `M::up`, `SCHEMA_VERSION = 2`);
  - `crates/moa-core/src/model.rs` (`Task`, `Project`, new `TaskEvent`, `TaskBlock`, `HistoryKind`);
  - `crates/moa-core/src/change.rs`;
  - `crates/moa-core/src/state.rs` (`Table`, `Snapshot`, `load`, `apply`, and lookups);
  - `crates/moa-store/src/rows.rs`;
  - `crates/moa-store/src/snapshot.rs`.
- Test:
  - `crates/moa-store/tests/open.rs`;
  - `crates/moa-store/tests/snapshot.rs`;
  - `crates/moa-store/tests/round_trip.rs`.

**Interfaces (produces):**
- `Task` gains:
  - `parent_id: Option<TaskId>`;
  - `moved_at: UtcMs`;
  - `look_at: Option<Date>`.
- `Project` gains:
  - `look_at: Option<Date>`;
  - `hint: Option<String>`.
- `HistoryKind`, through `str_enum!`: `Shown, Carded, NotNow ("not_now"), Ignored, Chose, Skipped, BrokeDown ("broke_down"), Handed, Pruned`.
- `TaskEvent { id: i64, task_id: TaskId, at: UtcMs, kind: HistoryKind, detail: Option<String> }`.
- `TaskBlock { task_id: TaskId, blocks_id: TaskId }`.
- `Change::TaskEvent(TaskEvent)` and `Change::Blocks { task_id: TaskId, blocks: Vec<TaskId> }` (the latter replaces the task's whole set).
- `Table::TaskHistory` for `tx.next_id`.
- `State` lookups:
  - `steps_of(TaskId) -> Vec<&Task>` (ordered by id);
  - `blocks_of(TaskId) -> &[TaskId]`;
  - `history_of(TaskId, limit: usize) -> Vec<&TaskEvent>` (newest first).

**The SQL, decided:**
- `tasks`:
  - `parent_id INTEGER REFERENCES tasks(id) ON DELETE CASCADE`;
  - `moved_at INTEGER NOT NULL DEFAULT 0`, then `UPDATE tasks SET moved_at = updated_at`;
  - `look_at TEXT`.
- `projects`:
  - `look_at TEXT`;
  - `hint TEXT`.
- `task_history (id INTEGER PRIMARY KEY, task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, at INTEGER NOT NULL, kind TEXT NOT NULL, detail TEXT) STRICT`, with an index on `(task_id, at)`.
- `task_blocks (task_id …, blocks_id …, PRIMARY KEY (task_id, blocks_id)) STRICT`, with both columns referencing `tasks(id) ON DELETE CASCADE`.
- **The CHECK on `kind`** lists the nine kinds.
- **Use the 0001 file's types and STRICT style.** If STRICT forbids `ALTER TABLE … ADD COLUMN … REFERENCES` with a non-null default, keep `parent_id` nullable with no default, which is allowed.

- [ ] **Step 1: write the failing tests.**
  - In `open.rs`:
    - Add `task_blocks` and `task_history` to the table list in `new_db_is_at_the_current_version_with_every_table`.
    - Add `a_v1_db_with_tasks_migrates_and_backfills_moved_at`:
      1. Build a version-1 database through `0001_v1.sql` alone.
      2. Insert a project and two tasks with known `updated_at` values.
      3. Open it with `Store::open`.
      4. Assert that the user version is 2, that each task's `moved_at` equals its `updated_at`, that `parent_id`, `look_at` and `hint` are NULL, and that a backup file exists.
  - In `snapshot.rs`, add `coach_data_round_trips`: commit a task with `parent_id`, `look_at` and `moved_at`; a project with `look_at` and `hint`; two `TaskEvent`s; and a `Blocks` change. Reload the snapshot and assert each field is equal.
  - In `round_trip.rs`, add `export_spike_ignores_coach_data`: a database with steps, history and blocks exports, and the spike database has no new columns or tables.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-store`. Expected: FAIL (the columns and tables are missing).
- [ ] **Step 3: implement the SQL file and the five places.**
  - `Task` and `Project` construction sites across the workspace need the new fields. Use `..` defaults where a test helper builds one.
  - `Change::Blocks` writes as delete-then-insert for that `task_id`, inside the same transaction.
- [ ] **Step 4:** run `nix develop --command cargo nextest run -p moa-store -p moa-core`. Expected: PASS.
- [ ] **Step 5:** run `scripts/verify quick`, then commit: `v1: the coach's data: steps, last movement, look dates, hints, history, blocks`.

### Task 2: Steps and last movement in the task verbs

**Files:**
- Modify:
  - `crates/moa-proto/src/cli.rs` (`Verb::Task` gains `under: Option<String>`; `TASK_ADD_USAGE`);
  - `crates/moa-core/src/op.rs` (`TaskAdd.under: Option<TaskId>`);
  - `crates/moa-core/src/ops/tasks.rs` (`add`, `set`).
- Test:
  - `crates/moa-core/tests/tasks.rs`;
  - `crates/moa-proto/tests/cli.rs`.

**Interfaces:**
- Consumes: Task 1's fields and lookups, and `Change::TaskEvent`.
- Produces `pub(crate) fn history_row(state, tx, now, task: TaskId, kind: HistoryKind, detail: Option<String>) -> Change`, in `ops/tasks.rs`. It builds a row with `tx.next_id(state, Table::TaskHistory)`, and every later task uses it.

**Rules, decided:**
- **`task add PROJECT TITLE --under ID`:**
  - The parent must exist and be open, and must not itself have a parent.
  - PROJECT must be the parent's project, matched as `project_named` matches.
  - It writes the step with `parent_id = ID`.
  - It sets the parent's `moved_at = now`.
  - It writes one `broke_down` row on the parent, with the detail `step <new id>`.
- **`moved_at`** is set to `now` on add. On set, it changes only when `status`, `title` or `who` changes.
- **After any status change in `set`:**
  - **A parent closing** (done or dropped) sets each open step to `dropped` (`done_at = now`, `moved_at = now`).
  - **A step closing** checks its parent. If every step is closed and at least one is done, the parent becomes `done` (`done_at`, `moved_at`).
  - Everything goes in the same `changes`.
- **`task set ID --status dropped`** writes a `pruned` row on the task.
- **A step's project can't be changed apart from its parent's.** If `set` moves a project, move its steps along in the same commit. Check whether `task set` can change a project today; if it can't, skip this.

- [ ] **Step 1: write the failing tests** in `moa-core/tests/tasks.rs`:
  - `a_step_is_added_under_its_parent`: `parent_id`, the parent's `moved_at` bumped, and one `broke_down` row.
  - `a_step_under_a_step_is_refused`: the error contains "steps are one level deep".
  - `a_step_in_another_project_is_refused`: the error contains "a step stays in its parent's project".
  - `the_last_step_done_closes_the_parent`.
  - `all_steps_dropped_leaves_the_parent_open`.
  - `closing_a_parent_drops_its_open_steps`: done steps stay done.
  - `moved_at_moves_only_on_status_title_or_who`: `--priority`, `--today`, `--due` and `--note` leave it alone.
  - `dropping_a_task_writes_pruned`.

  In `cli.rs`, add the `--under` parse test.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-core --test tasks`. Expected: FAIL.
- [ ] **Step 3: implement.** The handler's signature is unchanged. The rules above go after the existing status block, in the same `changes`.
- [ ] **Step 4:** run the same command. Expected: PASS.
- [ ] **Step 5:** run `scripts/verify quick`, then commit: `v1: steps under a task, and a task's last movement`.

### Task 3: `task set --look/--blocks`, `task skip`, `task show`

**Files:**
- Modify:
  - `crates/moa-core/src/due.rs` (accept `in N day`/`in N days`, and the flag's name in errors);
  - `crates/moa-proto/src/cli.rs` (`look`, `blocks`; `TaskOp::Skip`, `TaskOp::Show`);
  - `crates/moa-core/src/op.rs` (`TaskSet.look`, `TaskSet.blocks: Option<String>`; `Op::TaskSkip{id}` `"task.skip"`, writes; `Op::TaskShow{id}` `"task.show"`, read-only);
  - `crates/moa-core/src/ops/tasks.rs`;
  - `crates/moa-core/src/config.rs` (reserved names);
  - `Op::METHODS` / `writes()`.
- Test:
  - `due.rs` unit tests;
  - `moa-core/tests/tasks.rs`;
  - `moa-proto/tests/cli.rs` (`EACH_VERB` and the reserved-name tests).

**Interfaces:**
- `parse_due(text, today) -> Result<Due, DueError>` keeps its signature, and `in N days` is accepted for both `--due` and `--look`.
- `DueError`'s display takes the flag's name. Today's `--due` wording stays word for word for `--due`.

**Rules, decided:**
- **`--look`:** parsed like `--due`, and `""` clears it. It doesn't touch `moved_at`.
- **`--blocks "3,7"`:**
  - It replaces the set, and `""` clears it.
  - Every id must exist.
  - A task can't block itself. The error contains "a task can't block itself".
  - Validation happens before anything is applied, the same way `set` validates today.
- **`task skip ID`:** the task must be open. It writes `skipped` and changes nothing else.
- **`task show ID`:** read-only. `Done.text`, in this layout:
  ```
  #12 Buy the domain · todo · website · on you · stalled 17d
    blocks: #13 DNS, #14 HTTPS
    look again: 2026-12-04
    steps:
      #31 compare registrars · done
      #32 pick one · todo
    history (newest first):
      2026-12-01 14:02 broke_down step 32
  ```
  - "stalled Nd" appears only for an open task with 7 or more days since `moved_at`. This PR uses `moved_at` alone; the session and steps terms arrive with the look block.
  - History shows the last 10 rows.
  - `Done.data` holds the same facts as JSON: the task, its steps, its blocks and its history.

- [ ] **Step 1: write the failing tests:**
  - in `due.rs`, `in_n_days`, which also checks that `in 0 days` = today;
  - in `tasks.rs`:
    - `look_and_blocks_set_and_clear`;
    - `blocks_refuses_self_and_unknown_ids_and_applies_nothing`;
    - `skip_writes_skipped`;
    - `skip_refuses_a_closed_task`;
    - `show_lists_steps_blocks_and_history`, which asserts the text above line by line;
  - in `cli.rs`, the new verbs in `EACH_VERB` and their parse tests.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-core -p moa-proto`. Expected: FAIL.
- [ ] **Step 3: implement.**
- [ ] **Step 4:** run the same command. Expected: PASS.
- [ ] **Step 5:** run `scripts/verify quick`, then commit: `v1: task set --look/--blocks, task skip, task show`.

### Task 4: `project set` and `project rename`

**Files:**
- Modify:
  - `crates/moa-proto/src/cli.rs`: `project NAME` keeps its current forms, plus two subcommands. Use subcommand form only if it parses without breaking `project NAME --add PATH`; otherwise flags on the existing variant: `--status`, `--look`, `--hint`, `--rename NEW [--path PATH]`. State your choice in the report.
  - `crates/moa-core/src/op.rs`:
    - `Op::ProjectSet{name, status, look, hint}` `"project.set"`;
    - `Op::ProjectRename{name, new, path}` `"project.rename"`;
    - both write.
  - `crates/moa-core/src/ops/projects.rs`.
- Test:
  - `moa-core/tests/projects.rs`;
  - `moa-proto/tests/cli.rs`.

**Rules, decided:**
- **`--status`** takes `paused`, `active` or `done`. `idea` is refused here. It sets `updated_at`.
- **`--look`** uses the Task 3 grammar.
- **`--hint TEXT`** is at most 40 chars (longer is refused), and `""` clears it.
- **`rename OLD NEW`:**
  - NEW must be non-empty, and must not name another project, ignoring case. The error contains "already a project".
  - It changes only `projects.name`; references are by id.
  - **With `--path`,** it runs the same checks as `projects::add`: inside the brain's folders, not owned by another brain, not another project's path. Then it sets `path`, and `project_dirs` follows through `State::apply`.
  - It writes one activity row: `renamed project OLD → NEW`.

- [ ] **Step 1: write the failing tests:**
  - `project_set_status_look_hint`;
  - `project_set_refuses_idea_and_a_long_hint`;
  - `rename_keeps_sessions_and_tasks`: the same ids, found under the new name;
  - `rename_onto_an_existing_name_is_refused`: the existing name in a different case;
  - `rename_with_path_checks_like_add`: a path outside the brain's folders is refused.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-core --test projects`. Expected: FAIL.
- [ ] **Step 3: implement.**
- [ ] **Step 4:** run the same command. Expected: PASS.
- [ ] **Step 5:** run `scripts/verify quick`, then commit: `v1: project set (status, look, hint) and project rename`.

### Task 5: `send SESSION TEXT --task ID`

**Files:**
- Modify:
  - `crates/moa-proto/src/cli.rs` (`Verb::Send{session, text, task: Option<String>}`; `VERB_NAMES`);
  - `crates/moa-core/src/op.rs` (`Op::Send{session, text, task}` `"send"`, writes);
  - `crates/moa-core/src/config.rs` (reserve `send`);
  - `crates/moa-core/src/model.rs` (`ACTION_VERBS` gains `"send"`, so PR 3's cards can hand off);
  - a new `crates/moa-core/src/ops/send.rs`, wired in `ops::run` or `core.rs::handle`;
  - `crates/moa-core/src/ops/asks.rs` (extract the paste-and-Enter delivery so both use it);
  - `crates/moa-core/src/ops/launch.rs` (resume with a prompt).
- Test:
  - `crates/moa-core/tests/send.rs` (new);
  - `moa-proto/tests/cli.rs`.

**Delivery, decided** (this answers the spec's "reuse ask or resume"):
- **A live session:** reuse the ask's paste path (`set_buffer`, `paste_buffer` and the delayed Enter). There is no `Ask` row, no receipt marker and no wait. Extract `fn deliver(tx, pane, text) -> …` from `asks::claim`, and have `claim` call it. The ask tests must still pass unchanged.
- **An asleep or ended session:** resume it with TEXT as its first prompt.
  - `LaunchSpec.prompt` with `Conv::Resume`, through `resume(…)`.
  - Add a `prompt: Option<String>` to the resume path rather than a new launcher.
  - If the agent's resume can't take a prompt, deliver once it's live, using the same pending mechanism resume already has for its focus. Say which in the report.
- **SESSION = `new`:** requires `--task`, and the task must have a project with a folder. Start an agent through `open_told` with `path = project_dir`, `prompt = TEXT`, and the default account for that folder.
- **SESSION matching:** use the same lookup as `ask` (`state.peer`). If no session matches, or more than one does, the verb is refused, and nothing is written.
- **Writes, in one commit:**
  - with `--task`, a `handed` row with detail = the session's name;
  - a SYSTEM feed line in `central::card_thread`: `sent 'TITLE' to SESSION`, where TITLE is the task's title, or else the first 40 chars of TEXT.

  It returns at once: `Done.text` = `sent to SESSION`.

- [ ] **Step 1: write the failing tests** in `send.rs`, using the effects helpers that `asks.rs` and `resume.rs` tests use:
  - `send_to_a_live_session_pastes_and_presses_enter_without_waiting`;
  - `send_resumes_an_ended_session_with_the_text`;
  - `send_new_opens_in_the_tasks_project_folder`;
  - `send_new_without_a_task_is_refused`;
  - `send_writes_handed_and_a_feed_line`;
  - `send_to_an_unknown_or_ambiguous_session_writes_nothing`.

  In `cli.rs`, add the parse test and the `EACH_VERB` and reserved-name entries.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-core --test send --test asks --test resume`. Expected: the new tests FAIL, and the old tests pass.
- [ ] **Step 3: implement.**
- [ ] **Step 4:** run the same command. Expected: PASS.
- [ ] **Step 5:** run `scripts/verify quick`, then commit: `v1: send hands work to a session without waiting`.

### Task 6: moactl's help, and one end-to-end pass

**Files:**
- Modify:
  - the moactl verb help or usage text, wherever `TASK_ADD_USAGE` and friends are listed for `moactl --help`;
  - the constitution's verb list, **only** if it lists verbs exhaustively. If it does, add the new verbs with one line each. Don't add guidance: that's PR 4.
- Test: `crates/moa/tests/local_verbs.rs` (or `ctl.rs`), with one e2e against a /tmp root:
  1. `task add` a parent, and two steps `--under` it;
  2. `task set --blocks`, then `--look "in 3 days"`;
  3. `task skip`;
  4. finish both steps (the parent turns done);
  5. `task show` (assert the steps, blocks and history lines);
  6. `project set --hint`, then `project rename`.

  `send` is covered by Task 5's core tests. It isn't run end to end here, because that would need a live agent.

- [ ] **Step 1:** write the e2e test `coach_verbs_end_to_end`.
- [ ] **Step 2:** run it. It should pass if Tasks 1–5 are right; if it fails, fix the cause in the owning task's code.
- [ ] **Step 3:** update the help text.
- [ ] **Step 4:** run `scripts/verify quick`, then commit: `v1: the coach's verbs in moactl's help, and an end-to-end pass`.
