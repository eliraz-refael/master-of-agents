# The tree shows which session is on screen: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The tree marks the session in its window's agent spot, and its cursor returns there when the tree loses focus.

**Architecture:** Each `panels` topic row gains `spot`: the session in the agent spot of that panel's window, computed from the core's tmux `Topology` (`@moa_view agent` pane → its moa session). The view reads its own panel row's `spot`; the tree draws a bar on that row, and `Panel::blur` moves a tree's cursor to it.

**Tech Stack:** Rust workspace, insta, nextest.

**Spec:** `docs/superpowers/specs/2026-12-08-moa-tree-on-screen-design.md`

## Global Constraints

- The repo is public MIT: no machine, employer or account specifics.
- Tests only under /tmp roots. Never run the real `claude`, `launchctl` or `systemctl`. Never modify `spike/`. A bare `tmux -L moa` is the user's live server: never use it.
- Cargo only through `nix develop --command`; test with `cargo nextest run -p <crate>`.
- Never a blanket `cargo insta accept`; review each snapshot and accept by name.
- The marker is `▌` in the first column, in the theme's accent tone.
- An older daemon's panel rows have no `spot`: it must default to none (`#[serde(default)]`).

## Review Focus

1. **The spot changes** (Enter on another session, a swap, the spot's agent ending): the marker follows within the same publish, and a panel row is republished only when its `spot` changed. (T1)
2. **Two cockpit windows** (two brains' cockpits, or a sheet window): each tree marks its own window's spot, never another's. (T1)
3. **The spot's session hidden in a collapsed group:** the group's row is marked, and leaving puts the cursor on it. (T2)
4. **The tree loses focus while a prompt or a y/N question is open in its footer:** the cursor doesn't move under it. (T2)
5. **No session in the spot** (empty slot): nothing is marked and leaving doesn't move the cursor. (T1, T2)

---

### Task 1: Each panel row says which session is in its window's spot

**Files:**
- Modify: `crates/moa-core/src/publish.rs` (`PanelRow` :98 gains `#[serde(default, skip_serializing_if = "Option::is_none")] pub spot: Option<SessionId>`; `panels_rows` :397)
- Modify: `crates/moa-core/src/tmux/topology.rs` (an accessor `pub fn spot_session(&self, w: WindowId) -> Option<SessionId>`: the session of the pane in window `w` whose `@moa_view` is `agent`, via `views` and `moa_sessions`)
- Make sure the `panels` topic is republished when a topology change moves the spot (find where topology updates trigger publishing; add `Topic::Panels` there if missing).
- Test: `crates/moa-core/tests/` (beside the existing panel/topology tests); the protocol schema snapshot.

**Interfaces:**
- Produces: `PanelRow.spot: Option<SessionId>` and `Topology::spot_session(WindowId) -> Option<SessionId>`.

- [ ] **Step 1: Write the failing tests:** `a_panel_row_names_its_windows_spot_session`; `two_cockpits_each_name_their_own_spot`; `an_empty_slot_names_none`; `the_panels_topic_republishes_when_the_spot_changes` (a topology update that swaps the spot's session publishes the panel row with the new `spot`; one that doesn't move it publishes nothing for `panels`).
- [ ] **Step 2: Run** `nix develop --command cargo nextest run -p moa-core` — FAIL.
- [ ] **Step 3: Implement** as in Files.
- [ ] **Step 4: Run** moa-core and moa-proto tests; review the schema snapshot diff and accept it by name — PASS.
- [ ] **Step 5: Commit** `v1: each panel is told which session its window's spot shows`.

### Task 2: The tree marks the spot's session and goes back to it on leaving

**Files:**
- Modify: `crates/moa-view/src/data.rs` (decode `spot` from this panel's own `panels` row: the row whose `pane` is the panel's pane; expose `pub fn spot(&self) -> Option<SessionId>` on `Data` or on the view context, whichever the panel already uses to know its own pane)
- Modify: `crates/moa-view/src/views/tree.rs` (draw `▌` in the accent tone in column 0 of the spot's row, or of its collapsed group's row)
- Modify: `crates/moa-view/src/panel/mod.rs` `blur` (:665): for a tree panel with no prompt or question open, select the spot's row (or its collapsed group's row) when there is one; still clears hover; returns whether anything changed
- Test: `crates/moa-view/tests/tree.rs` (or the tree tests' file) and the panel tests; tree snapshots if the fixture gains a spot

**Interfaces:**
- Consumes: `PanelRow.spot` (T1).

- [ ] **Step 1: Write the failing tests:** `the_spot_session_is_marked_whatever_the_cursor`; `a_spot_in_a_collapsed_group_marks_the_group`; `leaving_the_tree_puts_the_cursor_on_the_spot`; `leaving_with_an_empty_spot_keeps_the_cursor`; `leaving_with_a_prompt_open_keeps_the_cursor`; `another_panels_spot_is_not_ours` (a row for a different pane is ignored).
- [ ] **Step 2: Run** `nix develop --command cargo nextest run -p moa-view` — FAIL.
- [ ] **Step 3: Implement** as in Files.
- [ ] **Step 4: Run** `nix develop --command cargo nextest run -p moa-view -p moa-tui`; review any snapshot diff and accept by name — PASS.
- [ ] **Step 5: Commit** `v1: the tree marks the session on screen and returns to it`.
