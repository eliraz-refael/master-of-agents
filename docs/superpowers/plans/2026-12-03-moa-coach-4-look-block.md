# The task coach, PR 4: the look block and moa's instructions — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** moa hears about stalled tasks, and tasks and projects whose look date has come, at
the moments it already speaks. Its instructions then tell it how to turn each one into a good
card, a pruning suggestion, or a quiet new date.

**Architecture:**
- **Task 1:** "last movement" gains the spec's two missing terms: an agent's linked session,
  and the steps.
- **Task 2:** a new `central/look.rs` picks the look items, writes their block, and records
  them at the prompt's commit, the same way `central/due.rs` does for due tasks. Recording an
  item writes a `shown` row and closes the task's open card as `ignored`.
- **Task 3:** adds the "Help the user start" section to `central/constitution.md`.

**Tech Stack:** Rust, the `moa-core` central actor, `insta` snapshots.

**Spec:** `docs/superpowers/specs/2026-11-30-moa-task-coach-design.md`: §3 (stalled, the look
block), §4's last bullet (a card open at its task's next look), §6 (moa's instructions). PRs
1–3 (#122, #123, #124) built §2, §4, §5 and §7.

## Global Constraints

- The repo is public MIT. No machine, employer or account specifics in code, tests or the
  constitution. The constitution test refuses `/Users/`, `/home/`, `@` and `.claude-`.
- Run cargo only as `nix develop --command cargo …`. Tests write only under `/tmp` roots.
  Never run the real `claude`, the ACP adapter, `launchctl` or `systemctl`.
- `STALLED_DAYS` stays 7, and "stalled" still excludes `waiting`, `blocked` and `who` = other
  (`Task::on_someone_else`).
- At most **3 look items per prompt** and **3 new items per local day**, each item **at most
  once a day**, and a restart doesn't repeat one.
- The look block never sends a prompt on its own (U18). An automatic prompt with no report and
  no yes still sends nothing.
- A task in the look block leaves that prompt's due block. The due block is otherwise
  unchanged (C20).
- Blocks are never walked transitively. Rows in `task_blocks` can form a cycle, so an item
  lists only its own direct `blocks_of`.
- No new migration. `task_history` (0002) and `meta` already hold everything this PR records.
- Copy rules (the spec's voice): plain, short, no jargon. A title in a block is one line of
  at most 80 characters (`reports::heading_field`).

## Decided here (the plan's calls)

- **Last movement** is the latest of:
  - the task's `moved_at`;
  - when `who` = agent, its linked session's `last_seen_at` (every hook event sets it);
  - each step's `moved_at`, plus its own session's `last_seen_at` for an agent's step.

  `moved_at` = 0 (an older row) still means "unknown", so the task never counts as stalled.
- **Look items:**
  - **Tasks:** open, status `todo` or `active`, not a step, with no project or an `active`
    one. They qualify when `look_at` ≤ today, or when there's no `look_at` and the task is
    stalled. A future `look_at` holds the task back even while it's stalled.
  - **Projects:** status `active`, with `look_at` ≤ today.
- **Order:**
  - Tasks come first, most stuck first: the most days since last movement, then `who` = you
    before agent before unset, then the best priority, then the id.
  - Projects come next, by `look_at` (oldest first), then id. A project item is a pruning
    check, less urgent than a stuck task.
- **"Shown today"** is read from data that's already saved:
  - **a task:** it has a `shown` row whose `at` falls on today's local day;
  - **a project:** its id is in `meta` key `moa.looked`, whose value is `YYYY-MM-DD` followed
    by a space and comma-separated project ids. A value from another day counts as empty.
- **The daily cap** counts the tasks shown today plus the projects in today's `moa.looked`.
  The room for a prompt is `min(3, 3 − shown today)`.
- **Which prompts carry it:**
  - every prompt that isn't an ask: yours, a wake-up and the opening;
  - an automatic prompt still goes only when it has a report or a yes to carry (U18). The
    look block never makes one go.
- **Recording the items** happens in the prompt's commit, as a refused write saves nothing:
  - one `shown` row per task;
  - each of that task's open cards closed as `ignored`, through the same path PR 3 uses when
    a new card replaces an old one (closed, result `ignored`, and an `ignored` history row
    with detail `#ID`);
  - `moa.looked` rewritten to today's date plus the ids it already had today and the new ones.
- **The constitution cap** rises from 10,240 to 12,288 bytes. The new section adds about
  2 KB, and the old "What to suggest" stale-task lines are replaced rather than duplicated.

## Review Focus

1. **A restart in the middle of the day.** Items told before the restart are not told again,
   and the day's cap still holds: everything is read from saved rows, not from memory.
2. **A write refused, or the prompt failing to commit.** No `shown` row is saved, no card is
   closed, and the item is told on the next prompt.
3. **The same task due today and stalled.** It goes in the look block only. The due block
   doesn't list it, and no nag is saved for it, so tomorrow's due block can still name it.
4. **A cycle in `task_blocks`** (3 blocks 4, 4 blocks 3). Each item lists its direct blocks
   once, and nothing loops.
5. **An agent's task whose session was active yesterday.** It's not stalled. A task on you, in
   the same project, whose agents are busy is still stalled.

---

### Task 1: last movement, with the session and the steps

**Files:**
- Modify: `crates/moa-core/src/stalled.rs`
- Modify: `crates/moa-core/src/state.rs` (one helper)
- Modify: `crates/moa-core/src/ops/tasks.rs`: `task show` uses it (~line 533)
- Modify: `crates/moa-view/src/views/plan.rs`: the collapsed rows use it (~line 148)
- Test: `crates/moa-core/src/stalled.rs` (its unit tests), `crates/moa-core/tests/tasks.rs`,
  and `crates/moa-view/tests/` (the plan view's test file)

**Interfaces:**
- Produces:
  - `pub fn last_movement(task: &Task, steps: &[&Task], seen: impl Fn(SessionId) -> Option<UtcMs>) -> UtcMs`
    in `stalled.rs`. `seen` returns a session's `last_seen_at`.
  - `pub fn stalled_days(task: &Task, moved: UtcMs, now: &Now) -> Option<i64>`. Its signature
    changes: `moved` replaces the read of `task.moved_at`. When `task.moved_at.0 == 0` it
    still returns `None`.
  - `impl State { pub fn last_movement(&self, task: &Task) -> UtcMs }`: the steps are
    `self.steps_of(task.id)`, and the
    sessions come from `self.sessions`.

- [ ] **Step 1: Write the failing tests.** These are unit tests in `stalled.rs`, using its
  `task()` helper plus `who` and `session_id`:

```rust
#[test]
fn an_agents_session_moves_its_task() {
    // Moved 20 days ago; its agent's session was seen yesterday.
    let mut t = task(TaskStatus::Active, "2026-10-26 12:00:00");
    t.who = Some(Who::Agent);
    t.session_id = Some(SessionId(9));
    let seen = |id: SessionId| (id == SessionId(9)).then(|| at("2026-11-14 12:00:00"));
    let moved = last_movement(&t, &[], seen);
    assert_eq!(moved, at("2026-11-14 12:00:00"));
    assert_eq!(stalled_days(&t, moved, &now("2026-11-15 12:00:00")), None);
}

#[test]
fn a_session_doesnt_move_your_task() {
    let mut t = task(TaskStatus::Todo, "2026-10-26 12:00:00");
    t.who = Some(Who::You);
    t.session_id = Some(SessionId(9));
    let seen = |_| Some(at("2026-11-14 12:00:00"));
    assert_eq!(last_movement(&t, &[], seen), at("2026-10-26 12:00:00"));
}

#[test]
fn a_step_moves_its_parent() {
    let parent = task(TaskStatus::Todo, "2026-10-26 12:00:00");
    let mut step = task(TaskStatus::Todo, "2026-11-13 09:00:00");
    step.parent_id = Some(parent.id);
    let moved = last_movement(&parent, &[&step], |_| None);
    assert_eq!(moved, at("2026-11-13 09:00:00"));
    assert_eq!(stalled_days(&parent, moved, &now("2026-11-15 12:00:00")), None);
}

#[test]
fn an_unknown_move_never_stalls() {
    let mut t = task(TaskStatus::Todo, "2026-10-01 12:00:00");
    t.moved_at = UtcMs(0);
    let moved = last_movement(&t, &[], |_| Some(at("2026-10-01 12:00:00")));
    assert_eq!(stalled_days(&t, moved, &now("2026-11-15 12:00:00")), None);
}
```

  Update the existing unit tests to the new `stalled_days(&t, t.moved_at, &now)` signature.
  Also add a `task show` test in `tests/tasks.rs`: an agent's task, moved 17 days ago, whose
  linked session was seen 2 days ago, has `stalled_days` null.

- [ ] **Step 2: Run them to see them fail.**
  `nix develop --command cargo test -p moa-core stalled` should fail to compile:
  `last_movement` isn't defined yet.

- [ ] **Step 3: Implement** `last_movement`, the new `stalled_days`, and
  `State::last_movement`. Switch `task show` to `stalled_days(t, state.last_movement(t), now)`.
  - In `plan.rs`, compute the same from `Data`:
    - the steps are the `data.tasks` whose `parent_id` is the task's id;
    - `seen` is `data.sessions.get(&id).and_then(|r| r.session.last_seen_at)`.
  - Add a plan-view test: a project whose only task is an agent's, with a session seen
    yesterday, shows no "Nd stalled".

- [ ] **Step 4: Run.**
  `nix develop --command cargo test -p moa-core -p moa-view` passes, and the existing
  snapshots are unchanged.

- [ ] **Step 5: Commit.** Message: `v1: a task's last movement counts its agent's session
  and its steps`.

---

### Task 2: the look block

**Files:**
- Create: `crates/moa-core/src/central/look.rs`
- Modify: `crates/moa-core/src/central/mod.rs`:
  - `pub mod look;`
  - in `waiting`: the look items, the due list filtered, the `used` sum, the block's place
    and the body's `looks`;
  - `Carried` gains `looked: look::Looked`;
  - in `prompt`: `look::told` goes into the commit.
- Modify: `crates/moa-core/src/ops/suggestions.rs`: pull PR 3's "close a task's open cards as
  `ignored`" loop out of `made` into
  `pub(crate) fn close_open_cards(state: &State, tx: &mut Tx, now: &Now, task: TaskId) -> (Vec<SuggestionId>, Vec<Change>)`,
  which `made` and `look::told` both use.
- Test: create `crates/moa-core/tests/central_look.rs`. Reuse `tests/common` (`World`,
  `wake`, `sent`, `you_commit`, `body_of`, `you_row`), and add a `World` setup with stalled
  tasks next to `five_due`.

**Interfaces:**
- Consumes: `State::last_movement` and `stalled_days` (Task 1); `State::history_of` and
  `State::blocks_of`; `due::due_now`.
- Produces:
  - `pub const LOOK_MAX: usize = 3; pub const LOOK_DAILY: usize = 3; pub const LOOKED_KEY: &str = "moa.looked";`
  - `#[derive(Clone, Debug, Default, PartialEq)] pub struct Looked { pub tasks: Vec<TaskId>, pub projects: Vec<ProjectId> }`,
    plus `is_empty()` and `len()`
  - `pub fn look_now(state: &State, now: &Now) -> Looked`, in the order "Decided here" gives
  - `pub fn block(state: &State, now: &Now, looked: &Looked) -> String`
  - `pub(crate) fn told(state: &State, tx: &mut Tx, now: &Now, looked: &Looked) -> Vec<Change>`

**The block's text.** The facts are fixed by spec §3; this layout is the plan's. Titles go
through `heading_field`. Dates are `MM-DD`. History is the newest 5 rows, oldest first, each
`MM-DD kind[ detail]`. A part with nothing to show is left out. Each item's `who` part is
`on you`, `an agent's` or nothing.

```
Look again (see "Help the user start"; set each one's next look):
- task #12 "Buy the domain" · website · on you · stalled 17d · due 11-12 · blocks #13 "Set up DNS", #14 "HTTPS"
  steps: #20 "Compare registrars" (todo)
  history: 11-20 shown; 11-20 carded #5; 11-22 not_now
- task #31 "Write the launch post" · book · an agent's · look was 12-01 · moved 4d ago
- project store · look was 12-01 · 1 on you, 1 agent's · hint "rename?"
```

- An item due by its `look_at` (not by being stalled) reads `look was MM-DD`, and its age is
  `moved Nd ago`, or `stalled Nd` once that's 7 days or more.
- A project's counts are its open, non-step tasks with `who` = you, then those with
  `who` = agent. A count of 0 is left out.

- [ ] **Step 1: Write the failing tests** in `tests/central_look.rs`:
  - `the_look_block`: a world with tasks stalled 17, 10 and 8 days, a step under the first,
    `task_blocks` 12→13 and 12→14, history rows, and a project whose `look_at` is past.
    - `look_now` gives the 3 tasks, most stuck first.
    - `block(...)` matches an `insta` snapshot, and is also asserted equal to a `LOOK_BLOCK`
      const in `common/world.rs`, the same way `DUE_BLOCK` is.
  - `what_counts_as_a_look_item`. These are all left out:
    - a step;
    - an `idea`;
    - a `waiting` task;
    - a task in a paused project;
    - a stalled task with a future `look_at`;
    - a task moved 3 days ago with no `look_at`.

    These are all included:
    - a task moved 3 days ago whose `look_at` is today;
    - a stalled task with no project.
  - `the_order`:
    - more days stalled comes first;
    - at equal days, `who` = you before agent;
    - at equal days and `who`, priority 1 before 3;
    - projects come after every task.
  - `three_a_prompt_and_three_a_day`, with 5 stalled tasks:
    - The first wake carries 3, and its commit holds 3 `shown` rows.
    - The next wake that day carries no look block, even though 2 are untold, because the day
      is full. Its `body` has no `looks`.
    - The next local day's wake carries the 2 left, and 1 of the first 3 again: an item is
      once a day, not once ever.
  - `a_restart_doesnt_repeat_looks`. After the first wake commits, rebuild `State` from the
    saved rows (the way `nags_are_once_a_day` does).
    - `look_now` that day is empty.
    - `moa.looked` survives as well: a project told today isn't told again that day.
  - `your_prompt_carries_the_look_block`.
    - Your own prompt carries the block before your text, and `body.carried` holds it.
    - `body.looks` is the item count.
    - An ask's prompt never carries it.
  - `looks_never_wake_moa`. With stalled tasks and no report or yes:
    - a wake sends nothing;
    - no `shown` row is saved;
    - the same as `due_tasks_dont_wake_moa`.
  - `a_look_task_leaves_the_due_block`. A task both due today and stalled is in the look
    block, isn't in the due block, and gets no `nag` row. Another due task stays in the due
    block.
  - `a_look_closes_the_tasks_open_card`. Task 12 has an open card #5 (`--task 12` with
    choices).
    - Telling 12 closes #5: status `closed`, result `ignored`.
    - It writes history rows `shown` and then `ignored` with detail `#5`.
    - A card for another task stays open.
  - `a_refused_look_saves_nothing`. As in `a_refused_wake_saves_no_nag`: with writes refused,
    no `shown` row is saved, the card stays open, and the next wake tells the task.
  - `blocks_cycle_once`. With `task_blocks` 12→13 and 13→12, both stalled, the block lists
    12's `blocks #13` and 13's `blocks #12` exactly once each.

- [ ] **Step 2: Run them to see them fail.**
  `nix develop --command cargo test -p moa-core --test central_look` should fail to compile:
  `central::look` doesn't exist yet.

- [ ] **Step 3: Implement** `look.rs` and the `mod.rs` wiring, and refactor
  `close_open_cards`. The block goes after the due block and before the idle block, and it
  counts in `used`. `told` writes, in order:
  - for each task: `shown`, then `close_open_cards`;
  - then the `moa.looked` meta change, if any project was told.

- [ ] **Step 4: Run.**
  `nix develop --command cargo test -p moa-core` passes. The existing `central_due`,
  `central_reports` and suggestion tests stay green unchanged, apart from the
  `close_open_cards` refactor.

- [ ] **Step 5: Commit.** Message: `v1: the look block: stalled tasks and due looks reach moa,
  three a day`.

---

### Task 3: moa's instructions: "Help the user start"

**Files:**
- Modify: `crates/moa-core/src/central/constitution.md`
- Modify: `crates/moa-core/tests/central_launch.rs`: the size cap goes to `12_288`, plus one
  new test

**Interfaces:**
- Consumes: the block's heading from Task 2, `Look again (see "Help the user start"; …)`,
  which must match the section's title exactly.

**What the section says** comes from spec §6, point for point; the wording is the builder's:
- **The trigger:**
  - The look block is the trigger.
  - For each item, decide: a card, a pruning suggestion, or a quiet new date.
  - Always set the next look, with `task set ID --look DATE` or
    `project set NAME --look DATE`.
- **Making a card:** `moactl suggest TEXT --task ID --choice LABEL --do …`, where the
  "not now" choice is added automatically.
  - Lead with what the task blocks, using `--blocks` to record that when you work it out.
  - Give one concrete next step, made small by preparation an agent can do first.
  - When the task looks hard, offer a way around the blocker, or another task in the same
    project.
  - Offer a breakdown into at most 5 steps when the task is big: `task add … --under ID`.
  - Each choice does its whole job in one click.
  - A choice with no `--do` comes back to you to act on.
  - "Only after a yes": `send … --task ID` goes only from a choice or the user's yes.
- **Rhythm, from the history lines:**
  - each "not now" in a row pushes the next look further out: about 2, then 4, then 8 days;
  - a choice that moves the task brings the next look within 1–2 days;
  - `ignored` counts as a mild "not now".
- **The skip guard:** after 3 skips or put-offs of the same task, say so once, plainly, and
  offer exactly three choices: do it, drop it, or shelve the project.
- **Pruning:** propose dropping a task, shelving a project (`project set NAME --status
  paused`), or renaming one (`project rename`). Set the project's `--hint` while the proposal
  is open, and clear it after.
- **Voice:**
  - warm and brief, in the project's own words;
  - never the same sentence twice in a week;
  - never a card about fresh work, or about a task that's honestly waiting on someone else.

The "Be proactive" section's "What to suggest: a new date for overdue tasks, or dropping
them; what to drop among stale tasks" line is replaced by a pointer: "stalled tasks: see
'Help the user start'". Overdue reminders (the due block) are otherwise unchanged.

- [ ] **Step 1: Write the failing test** in `central_launch.rs`:

```rust
#[test]
fn the_constitution_coaches_from_the_look_block() {
    assert!(CONSTITUTION.contains("## Help the user start"));
    assert!(moa_core::central::look::HEADING.contains("\"Help the user start\""));
    for verb in ["--look", "--blocks", "--under", "task skip", "--choice", "--task", "send", "--hint", "--status paused", "project rename"] {
        assert!(CONSTITUTION.contains(verb), "{verb}");
    }
}
```

  This needs `pub const HEADING: &str` in `look.rs`, holding the block's first line. Task 2's
  `block` must use it. If Task 2 didn't name it, add it here.

- [ ] **Step 2: Run it to see it fail.**
  `nix develop --command cargo test -p moa-core --test central_launch` should fail on the
  missing section.

- [ ] **Step 3: Write the section.** Then raise the size cap in
  `the_embedded_constitution_is_short_and_anonymous` to `12_288`.

- [ ] **Step 4: Run.** `nix develop --command cargo test -p moa-core --test central_launch`
  passes: the section is there, the size is under 12,288 bytes, and the file is anonymous.

- [ ] **Step 5: Controller check against real data** (the controller does this, not the
  implementer).
  - Run read-only `moa sql` queries on the user's live brain, with no writes and no daemon
    started, to list what `look_now` would pick today. Use the same rules: open
    `todo`/`active` tasks, not steps, in an active project or none, with `look_at` ≤ today or
    stalled.
  - Read the section against those real items: would it produce a good card for the top 3?
  - Adjust the wording in this task's fix round if needed.
  - Live tuning happens with the user after the upgrade. It needs no release: a
    `constitution.md` in moa's config folder replaces the built-in one.

- [ ] **Step 6: Commit.** Message: `v1: moa's instructions: help the user start`.
