# Copying text from moa's console: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** the user can copy moa's text. Dragging over the console's rows copies them on
release, and `/copy [N]` copies moa's Nth-from-last reply. Either way the text lands in
tmux's buffer and the system clipboard.

**Architecture:**
- **Task 1:** two new mouse events (`Drag`, `Release`), and an `Out::Copy` that `moa-tui`
  carries out with `tmux load-buffer -w -`, plus `pbcopy` on macOS.
- **Task 2:** the console's drag selection and `/copy`, in `moa-view`. They emit
  `Out::Copy`.

**Tech Stack:** Rust, crossterm, ratatui (`moa-view`, `moa-tui`), `insta`.

**Spec:** `docs/superpowers/specs/2026-12-03-moa-console-copy-design.md`

## Global Constraints

- Copy text, exactly:
  - `copied N lines` (`copied 1 line` for one);
  - `copied moa's reply (N lines)` (`1 line`);
  - `no reply to copy`;
  - `couldn't copy: REASON`;
  - the daemon's `/copy runs in the console`.
- The clipboard is `tmux load-buffer -w -`, with the text on stdin, plus `pbcopy` on macOS.
  Never OSC 52 written by the panel itself.
- The copy never blocks the panel's event loop: spawn it, and report its result back as a
  footer message.
- Views other than the console behave exactly as today: `Drag` is `Move`, and `Release` is
  ignored.
- Run cargo only as `nix develop --command cargo …`, and tests only under `/tmp`. Never touch
  `tmux -L moa` (the user's live server). Tests never spawn a real tmux or `pbcopy`: the
  runner takes its commands as a parameter.
- Public MIT repo: no machine or account specifics.

## Review Focus

1. **A click that lands on a button inside the drag's start row** still presses the button,
   and starts no selection.
2. **A drag ending above where it started** (dragging upward) selects the same rows as the
   same drag downward.
3. **A wrapped long line:** its continuation rows join with one space, never a newline, and
   the copy carries no trailing spaces.
4. **The content changes during a drag** (a new reply arrives): the selection is kept by
   row on screen. The copy is what was marked when the button came up; nothing panics if
   rows vanish.
5. **`/copy` while a request waits for `y`/`a`/`n`:** `/copy` is typed into the draft, so it
   doesn't answer the request. Enter then runs `/copy` locally.

---

### Task 1: drag and release events, and the copy runner

**Files:**
- Modify: `crates/moa-view/src/panel/mod.rs`:
  - `Mouse` gains `Drag { x: u16, y: u16 }` and `Release { x: u16, y: u16 }`;
  - `Out` gains `Copy(String)`;
  - in `mouse`, until Task 2, `Drag` is handled as `Move` and `Release` does nothing.
- Modify: `crates/moa-tui/src/run.rs`:
  - `mouse_of` maps `Drag(MouseButton::Left)` to `Drag` and `Up(MouseButton::Left)` to
    `Release`. Other buttons' drags stay `Move`, and other ups stay `None`.
  - Carry out `Out::Copy`.
- Create: `crates/moa-tui/src/clipboard.rs`:
  - `pub fn commands(macos: bool) -> Vec<Vec<&'static str>>` returns
    `[["tmux","load-buffer","-w","-"]]`, plus `["pbcopy"]` when `macos`;
  - `pub fn copy(text: String, commands: Vec<Vec<String>>, done: impl FnOnce(Result<(), String>) + Send + 'static)`
    spawns on a thread, writes `text` to each command's stdin and waits for it. The result
    is `Ok` if any command succeeded, else `Err` with the first failure's reason.
  - The panel shows `Err(reason)` as `couldn't copy: REASON` in the footer, the way it shows
    other errors.
- Test:
  - `moa-tui`'s `run.rs` tests for `mouse_of`;
  - `clipboard.rs` unit tests with `["sh","-c","cat > /tmp/…"]` and `["false"]` as the
    commands, under a `/tmp` dir.

- [ ] **Step 1: Write the failing tests.**
  - `mouse_of`: a left drag is `Drag`; a right drag is `Move`; a left up is `Release`; a
    right up is `None`; a plain move is `Move`.
  - `commands(true)` is the two commands, and `commands(false)` the tmux one.
  - `copy`:
    - with a `cat >` command, the file holds the text exactly and `done` gets `Ok`;
    - with `["false"]` alone, `done` gets `Err`, mentioning the exit status;
    - with `["false"]` and then a working command, `done` gets `Ok`.
  - Existing view tests that send `Move` stay green.
- [ ] **Step 2:** Run `nix develop --command cargo test -p moa-tui -p moa-view`. The new
  tests fail.
- [ ] **Step 3:** Implement.
  - The panel's event loop holds the runner's reply channel. When the reply comes, set the
    footer message and redraw.
  - Use the existing message and footer path, the one `console_error` and `say` use.
- [ ] **Step 4:** The same run passes. Also run clippy with `-D warnings` and `fmt --check`.
- [ ] **Step 5: Commit.** Message: `v1: panels hear drags and releases; a copy goes to tmux's
  buffer and the clipboard`.

---

### Task 2: select by dragging, and `/copy`

**Files:**
- Modify: `crates/moa-view/src/panel/mod.rs` (`mouse`, for the console view)
- Modify: `crates/moa-view/src/panel/console_keys.rs`:
  - in `send_line`, `/copy` is local;
  - a key or a wheel clears the selection.
- Modify: `crates/moa-view/src/views/console.rs`:
  - `ConsoleUi` holds the selection (anchor row and end row, on screen);
  - `pub fn copied_text(view: &ConsoleView, rows: Range<usize>) -> String`;
  - `pub fn reply_text(data: &Data, n: usize) -> Option<String>`;
  - drawing marks the selected rows.
- Modify: `crates/moa-core/src/console.rs`:
  - `shown("copy", "[N]: copy moa's last reply (or the Nth from last)")`;
  - the daemon's `/copy` answer is `/copy runs in the console`.
- Test: `crates/moa-view/tests/console.rs` and `console_keys` tests, one new `insta`
  snapshot of a marked selection at width 40, and `moa-core`'s console-command tests.

**Interfaces:**
- Consumes: `Mouse::{Drag, Release}` and `Out::Copy(String)` from Task 1.
- Produces: nothing other tasks use.

- [ ] **Step 1: Write the failing tests.**
  - **Selection** (`console_keys` or panel tests):
    - press, drag and release over three text rows emits exactly one
      `Out::Copy("row1\nrow2\nrow3")`, and the footer says `copied 3 lines`;
    - press and release on one row with no drag emits nothing;
    - a press on a button presses it, and a following drag selects nothing;
    - an upward drag copies the same text as the same rows dragged downward;
    - a wrapped row joins its continuation with one space;
    - a button-only row in the middle is left out;
    - a key after the copy clears the marking.
  - **`copied_text`:** trailing spaces trimmed, and no pane frame characters.
  - **`/copy`:**
    - Enter on `/copy` emits `Out::Copy(raw)`, where `raw` is the newest `moa` feed row's
      `text`, Markdown kept, and sends no `Op`. The footer says
      `copied moa's reply (N lines)`.
    - `/copy 2` copies the reply before that.
    - `/copy` with no reply says `no reply to copy` and emits nothing.
  - **Snapshot:** `console__selected@40` shows three marked rows.
  - **moa-core:** `/copy` sent to the daemon replies `/copy runs in the console`, and
    `COMMANDS` lists `copy`.
- [ ] **Step 2:** Run `nix develop --command cargo test -p moa-view -p moa-core`. The new
  tests fail.
- [ ] **Step 3:** Implement.
  - The selection is in screen rows, in body coordinates. On `Release`, map those rows
    through the window (`window.top`) to `view.lines` indexes, clamping to rows that exist.
  - Mark the rows with the same style as `Mark::Selected`.
- [ ] **Step 4:** The same run passes. Accept only `console__selected@40`, after reading it,
  and no other snapshot. Also run clippy with `-D warnings` and `fmt --check`.
- [ ] **Step 5: Commit.** Message: `v1: copy from moa's console: drag over rows, or /copy`.
