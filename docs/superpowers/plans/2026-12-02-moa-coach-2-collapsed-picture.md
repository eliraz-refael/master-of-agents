# The task coach, PR 2: the collapsed big picture — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** the plan view (`Ctrl-a p`) shows one line per project by default. The order is needs-you first, then most stuck. A project expands to its tasks, with steps indented under their parent. `s` shelves a project after a y/N confirm.

**Architecture:**
- **Rendering stays in `moa-view/src/views/plan.rs`.** `build` reads a new `ViewUi::plan_open` set to decide which groups are expanded.
- **The panel handles the keys.** Its key handling (`moa-view/src/keys.rs` and `panel/mod.rs`) gains Expand, Collapse and Shelve actions. Shelve uses the panel's existing `confirm` and sends `Op::ProjectSet` with `status: paused`.
- **No daemon or protocol change.** Everything the view needs is already published: `Task.parent_id`, `Task.moved_at`, `Project.status`, `Project.hint`, and `moa_core::stalled::stalled_days`.

**Tech stack:** Rust, the moa-view and moa-tui crates, insta snapshots.

**Spec:** `docs/superpowers/specs/2026-11-30-moa-task-coach-design.md`, section 7 (and the sketch in section 1). PR 1 (#122) added the data this PR reads.

## Global Constraints

- **The collapsed form is the default.**
- **A project row holds:**
  - the project's name;
  - a needs-you mark when one of its sessions waits on the user;
  - counts: on you, agents, waiting;
  - "Nd stalled" for the most stalled open task, at 7 days or more;
  - the spinner when an agent is working;
  - moa's hint, right-aligned and dim.
- **The order:**
  1. projects with a session waiting on the user;
  2. then the most stuck: the longest stalled, then tasks on the user before an agent's, then higher priority, each applied to the project's most stuck task;
  3. then the rest, as today.
- **Keys:**
  - `→`/`l` expands a project and `←`/`h` collapses it;
  - Enter on a project row toggles it, and on a task does what it does today;
  - `s` shelves the project under the cursor after a y/N confirm;
  - `d`, `x`, `a`, `n` and `N` keep their meanings;
  - the hint line shows the new keys.
- **Expanded projects stay expanded while the panel runs.** They don't survive a restart; that's this plan's call.
- **Paused projects are hidden,** the same way projects with nothing open already are.
- **When expanded, a project's steps are indented under their parent.**
- **Commits:**
  - messages start with `v1: ` and end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`;
  - `scripts/verify quick` passes before each commit;
  - cargo runs only through `nix develop --command`.
- **The repo is public MIT:** no machine, employer or account specifics.

## Review Focus

1. **A step whose parent isn't among the view's open tasks,** for example a parent that is an idea, or one in another state the view filters out: the step still shows unindented and is never lost. Owned by Task 1.
2. **A narrow panel (40 columns) with a long name, counts, "stalled" and a hint:** nothing wraps into a second row or panics. The hint is dropped first, then the stall, and the name is cut last. Owned by Task 1.
3. **The picture's Plan tab,** where `h`/`l`/`←`/`→` are tab keys: they stay tab keys there, Enter still toggles a project, and the hint says so. Owned by Task 2.
4. **`s` on the no-project group or on a task row:** `s` on a task row shelves that task's project. On the no-project group it says "no project to shelve" and sends nothing. Owned by Task 2.
5. **A shelved project disappears** from the view on the next publish, its row's selection moves to a neighbour, and nothing panics when the selected row vanishes. Owned by Task 2.

---

### Task 1: The collapsed rows

**Files:**
- Modify:
  - `crates/moa-view/src/views/mod.rs` (`ViewUi` gains `plan_open: BTreeSet<Group>`);
  - `crates/moa-view/src/views/plan.rs`;
  - the `Item` enum, wherever it lives, which gains `Item::NoProject`;
  - `crates/moa-view/src/fixture.rs`.
- Test:
  - `crates/moa-view/tests/plan.rs`;
  - `crates/moa-view/tests/snapshots/*`;
  - `crates/moa-tui/tests/render.rs` snapshots (`render__plan@*`, `render__picture@*`).

**Interfaces (produces):**
- `pub enum Group { Project(ProjectId), None }`. It is `Ord`, and keys both `plan_open` and the grouping in `build`. Grouping moves from the cleaned name to the project id. The name is still what's shown.
- Project rows carry `Item::Project(id)`, and the no-project group carries `Item::NoProject`, so both are selectable.
- `pub fn group_of(item: &Item, data: &Data) -> Option<Group>` is the group of a project row, or the group of a task or session row. Task 2 uses it to expand, collapse and shelve from any row.

**Decided:**
- **The project row format,** at 80 columns:
  ```
  ▸ website          4 on you · 2 agents · 1 waiting · 17d stalled      rename?
  ```
  - `▸` when collapsed and `▾` when expanded.
  - The needs-you mark replaces `▸`/`▾` with the blinking waiting glyph, and the row is bold, in the existing warn tone.
  - Zero counts are left out.
  - The spinner sits after the name when any of the project's tasks has a Working session.
  - The hint is right-aligned and dim.
  - **When the row doesn't fit,** drop the hint first, then the stall, then cut the name with `…`.
- **The no-project group** is named `-`, as today, and behaves like a project row. It has no hint, and it can't be shelved.
- **Stalled** is `moa_core::stalled::stalled_days(task, &Now::at(ctx.now, Duration::ZERO, ctx.tz.clone()))` over the group's open tasks. Open means the view's existing `is_open`, so ideas are excluded. Steps are included.
- **Order:** `(has a waiting session desc, most-stuck key, today's rank, name)`.
  - The most-stuck key comes from the project's most stuck task: `(stalled days desc, on you before agent, priority)`.
  - A project with no stalled task ranks after every project that has one, and those keep today's order among themselves.
- **When expanded,** the rows under the project head are today's task and waiting-session rows, in today's order.
  - Each step sits directly under its parent, indented two more spaces.
  - A step whose parent isn't in the group's open set shows as a normal row.
- **Hiding:** a project with `status == Paused` is left out of the groups entirely, and out of `quiet_projects`.
- **The body's own duplicate hint line** (`plan.rs` ~165) goes away. The footer from `keys::hint` is the one hint.

- [ ] **Step 1: write the failing tests** in `moa-view/tests/plan.rs`, using a fixture extended with: a stalled task (`moved_at` 17 local days ago), a paused project with an open task, a parent with two steps, and a project hint.
  - `collapsed_by_default_one_row_per_project`;
  - `a_project_row_shows_counts_stall_spinner_and_hint`, asserting the exact line at 80 columns;
  - `needs_you_first_then_most_stuck_then_the_rest`;
  - `paused_projects_are_hidden`;
  - `expanded_shows_tasks_with_steps_under_their_parent`;
  - `a_step_without_its_parent_still_shows`;
  - `a_narrow_row_drops_hint_then_stall_then_cuts_the_name`, at 40 columns;
  - update `plan_model` and the sorting test to the collapsed form.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-view --test plan`. Expected: FAIL.
- [ ] **Step 3:** implement.
- [ ] **Step 4:** run the same command, then `nix develop --command cargo insta review`, or accept the moa-view and moa-tui render snapshots after reading each diff. Expected: PASS, with snapshot diffs showing only the collapsed form.
- [ ] **Step 5:** run `scripts/verify quick`, then commit: `v1: the big picture collapsed: one row per project, most stuck first`.

### Task 2: Keys: expand, collapse, shelve

**Files:**
- Modify:
  - `crates/moa-view/src/keys.rs` (`Action::Expand`, `Collapse`, `Shelve`; `rows()` for `View::Plan`; `hint()` and `picture_hint()`);
  - `crates/moa-view/src/panel/mod.rs` (`act()`).
- Test:
  - `crates/moa-view/tests/plan.rs` (the key tests);
  - the picture tests, if they exist.

**Interfaces:**
- Consumes: Task 1's `Group`, `ViewUi::plan_open`, `group_of` and `Item::NoProject`.

**Decided:**
- **In `View::Plan`:**
  - `Right` and `l` expand the selected row's group;
  - `Left` and `h` collapse it, and the selection moves to the project row;
  - Enter on `Item::Project` or `Item::NoProject` toggles the group. Today's Enter toggles `ui.expanded`; for Plan it toggles `plan_open` instead, and the projects view keeps `expanded`;
  - `s` runs `confirm(format!("shelve {name}? y/N"), Op::ProjectSet { name, status: Some("paused".into()), look: None, hint: None })`. `name` is the group's project name, from `group_of` on any row.
  - On the no-project group, `s` says `no project to shelve` and sends nothing.
- **In the picture's Plan tab,** `h`, `l`, `←` and `→` keep switching tabs. Enter toggles, and `s` shelves.
- **Hints:**
  - Plan: `⏎ open · → expand · ← collapse · s shelve · d done · x drop · a archive · n/N new`.
  - Picture's Plan tab: the same, with `→`/`←` left out.
  - If the 80-column footer can't fit the hint, the existing footer fitting applies; check how it cuts today.
- **When the selected row disappears** (shelved, or the last task done), the selection follows the panel's existing reselect behaviour. Test that it lands on a neighbour.

- [ ] **Step 1: write the failing key tests:**
  - `right_and_l_expand_left_and_h_collapse`;
  - `enter_toggles_a_project_row`;
  - `s_asks_then_shelves_the_rows_project`, which checks both `y` and a key that isn't `y`;
  - `s_on_the_no_project_group_says_so`;
  - `a_shelved_project_leaves_and_selection_moves_on`;
  - `in_the_picture_arrows_still_switch_tabs`;
  - `the_hint_shows_the_new_keys`.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-view`. Expected: the new tests FAIL.
- [ ] **Step 3:** implement.
- [ ] **Step 4:** run the same command, and update the moa-tui render snapshots if the footer changed. Expected: PASS.
- [ ] **Step 5:** run `scripts/verify quick`, then commit: `v1: the big picture's keys: expand, collapse, shelve`.
