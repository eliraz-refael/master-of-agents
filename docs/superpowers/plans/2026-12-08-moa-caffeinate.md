# Keeping the machine awake while agents work: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A machine-wide keep-awake switch shared by every brain. moa asks to turn it on (`ask`) or turns it on (`auto`) when agents start working, turns it off once every brain's agents have been idle `idle_minutes`, and shows `☕` while it's on. It can also be toggled by hand.

**Architecture:**
- **Shared state:** small marker files in `<state_dir>/caffeinate/`, which every brain's daemon reads and writes.
- **The decisions:** each daemon tells its core what the shared files say, through `Input::Caffeinate(Shared)`. The pure core (`moa_core::caffeinate`) makes every decision and emits effects:
  - write or remove a shared file;
  - hold or release the keep-awake process;
  - show a toast.
- **The keep-awake process:** the daemon runs it (`caffeinate -i -w PID`, or `systemd-inhibit` on Linux) behind a small trait, so tests never run the real one.

**Tech Stack:** Rust workspace, tokio, notify (via the daemon's existing `Settled` watcher), insta, nextest.

**Spec:** `docs/superpowers/specs/2026-12-08-moa-caffeinate-design.md`

## Global Constraints

- The repo is public MIT. No machine, employer or account specifics.
- Tests only under /tmp roots. Never run the real `claude`, the real `caffeinate`, the real `systemd-inhibit`, `launchctl` or `systemctl`. Never modify `spike/`. A bare `tmux -L moa` is the user's live server: never use it.
- Cargo only through `nix develop --command`. Test with `cargo nextest run -p <crate>`.
- Never a blanket `cargo insta accept`. Never a bare `git stash`.
- **Config:** `[caffeinate] mode = "ask" | "auto" | "off"` (default `"ask"`) and `idle_minutes` (default `10`, an integer ≥ 1). A bad value is a config error naming the key.
- **The shared folder** is `<Paths::state_dir()>/caffeinate/`, holding:
  - `on`: present while the switch is on. It holds `hand` when switched on by hand while no brain worked (`Shared.on_by_hand`): every brain that reads a marked `on` while nothing works stops its countdown, and a daemon starting then doesn't count it down as a leftover. The first brain to see work start writes `on` again unmarked, so the stretch's end removes it as usual;
  - `declined`: present while "not now" holds for this stretch of work;
  - `asked`: present once a brain has toasted the question this stretch (`Shared.asked`). A brain that sees it still shows the question in the inbox, but doesn't toast. It goes at the stretch's end with `declined`, and when the switch goes on by hand while nothing works;
  - `busy/<brain>`: present while that brain has working agents; it holds the daemon's pid as decimal text.
- An `on` (unmarked), `declined` or `asked` found at a daemon's first read while nothing works is left over from an ended stretch: it counts down.
- If the keep-awake program fails to start, the daemon reads the folder at once with `available` false, so the core lets go; the next read (every 30 s at most) holds again, which tries again.
- `/caffeinate no` while nothing works records nothing and answers `the machine may sleep`.
- A `busy/<brain>` file whose pid isn't a live process counts as absent.
- **Working** means a session whose display state is `Working` or `Quiet`, or moa's own console turn running (`phase` thinking). `Waiting` and `Question` are not working.
- **Status line:** `☕` in `#[fg=#ebcb8b]`, after the `moa N` part, shown while `on`.
- **Console and CLI:**
  - `/caffeinate` toggles. `/caffeinate on`, `/caffeinate off` and `/caffeinate no` (not now) set it.
  - `moactl caffeinate [on|off|no]` does the same, prints the new state and exits 0.
- **Toasts, verbatim:**
  - asking: `agents are working: keep the machine awake?` (the toast frame adds ` · Ctrl-a i`);
  - `auto` turning on: `keeping the machine awake while agents work`;
  - turning off: `agents are idle: the machine may sleep again`;
  - unavailable: no toast.
- **Inbox strip line, verbatim:** `keep the machine awake while agents work?`, with buttons `☕ keep awake` (`/caffeinate on`) and `not now` (`/caffeinate no`), shown above the sessions while asking.

## Review Focus

1. **A brain's daemon dies while its `busy/<brain>` file is there.** Its pid is dead, so it counts as absent. The switch still turns off after `idle_minutes`. (T1 decision, T3 liveness)
2. **Two brains busy at once in `ask` mode.** Both may show the question, but one answer, on either brain, clears it on both and neither asks again this stretch. (T1, T3)
3. **Agents flap between working and idle within `idle_minutes`.** The switch stays on, and no "idle" toast and no new question appear until a full `idle_minutes` of all-idle has passed. (T1)
4. **No keep-awake program on this machine.** `ask` never asks, `auto` never turns on, and `moactl caffeinate on` says it can't keep this machine awake here, exits non-zero and writes no `on`. (T1, T3)
5. **Switched on by hand while nothing works.** It stays on, the idle countdown starts only after work has started and ended, and turning it off by hand during work counts as "not now". (T1)

---

### Task 1: The decisions, pure

**Files:**
- Create: `crates/moa-core/src/caffeinate.rs` (`pub mod caffeinate;` in lib.rs)
- Modify: `crates/moa-core/src/config.rs` (`CaffeinateConfig { mode: CaffeinateMode, idle_ms: i64 }` at `Config.caffeinate`; `[caffeinate]` parsing beside `[ui]`)
- Test: `crates/moa-core/tests/caffeinate.rs`

**Interfaces:**
- Produces:
  - `pub enum CaffeinateMode { Ask, Auto, Off }`.
  - `#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)] pub struct Shared { pub on: bool, pub on_by_hand: bool, pub declined: bool, pub asked: bool, pub others_busy: bool, pub available: bool }`. `others_busy` means a live brain other than this one has its busy file; the daemon computes it.
  - `#[derive(Default)] pub struct Caffeinate { shared: Shared, busy: bool, worked: bool, idle_since: Option<UtcMs>, asking: bool }`.
  - `pub enum Do { WriteOn, WriteOnByHand, RemoveOn, WriteDeclined, RemoveDeclined, WriteAsked, RemoveAsked, WriteBusy, RemoveBusy, Hold, Release, Toast(&'static str), ArmIdle(UtcMs), CancelIdle }`.
  - `impl Caffeinate`:
    - `pub fn shared(&mut self, s: Shared, cfg: &CaffeinateConfig, now: UtcMs) -> Vec<Do>`
    - `pub fn local(&mut self, busy: bool, cfg: &CaffeinateConfig, now: UtcMs) -> Vec<Do>`
    - `pub fn idle_due(&mut self, cfg: &CaffeinateConfig, now: UtcMs) -> Vec<Do>`
    - `pub fn by_hand(&mut self, to: Hand, cfg: &CaffeinateConfig, now: UtcMs) -> Result<Vec<Do>, &'static str>`, with `pub enum Hand { Toggle, On, Off, No }`
    - `pub fn view(&self) -> CaffeinateView`, with `#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)] pub struct CaffeinateView { pub on: bool, pub asking: bool, pub available: bool }`
  - `pub const TOAST_ASK: &str`, `TOAST_AUTO`, `TOAST_OFF`, `UNAVAILABLE: &str = "can't keep this machine awake here"`, holding the Global Constraints texts.
- Rules:
  - **Work starts** (any brain busy, which is `busy || others_busy`, after none were busy):
    - `Auto` with `available` and not `on`: `WriteOn` and `Toast(TOAST_AUTO)`.
    - `Ask` with `available`, not `on` and not `declined`: `asking = true` and `Toast(TOAST_ASK)`.
  - **`Hold` and `Release`** follow `on && available`.
  - **This brain's busy file:** `WriteBusy` and `RemoveBusy` follow this brain's `busy`.
  - **All idle:**
    - when no brain is busy after work has been seen this stretch (`worked`), arm the idle deadline at `now + idle_ms`;
    - any work cancels it;
    - at the deadline, if `on`: `RemoveOn`, `Toast(TOAST_OFF)`; always `RemoveDeclined`; reset `worked`; `asking = false`.
  - **`by_hand`:**
    - `On` with `available`: `WriteOn`, `RemoveDeclined`, `asking = false`.
    - `On` without `available`: `Err(UNAVAILABLE)`.
    - `Off` during work: `RemoveOn` and `WriteDeclined`. `Off` while idle: `RemoveOn`.
    - `No`: `WriteDeclined`, `asking = false`.
    - `Toggle` acts as `On` or `Off` according to `on`.
  - **Answered elsewhere:** a `Shared` that turns `on` or `declined` clears `asking`.
  - **`Off` mode:** never asks and never turns on by itself, but still turns off at the idle deadline.

- [ ] **Step 1: Write the failing tests** in `crates/moa-core/tests/caffeinate.rs`, one per rule:
  - `ask_asks_once_when_work_starts`
  - `auto_turns_on_when_work_starts`
  - `off_never_asks_or_turns_on`
  - `an_answer_elsewhere_clears_the_question`
  - `declined_holds_until_the_stretch_ends`
  - `idle_minutes_after_the_last_work_turns_it_off`
  - `flapping_within_idle_minutes_keeps_it_on` (Review Focus 3)
  - `on_by_hand_while_idle_waits_for_work_to_end` (Focus 5)
  - `off_by_hand_during_work_is_not_now` (Focus 5)
  - `unavailable_never_asks_and_refuses_on` (Focus 4)
  - `another_brain_busy_keeps_it_on` (Focus 1, 2)
  - `hold_and_release_follow_on`
  - config tests `caffeinate_defaults_to_ask_10` and `a_bad_mode_names_the_key`.
- [ ] **Step 2: Run** `nix develop --command cargo nextest run -p moa-core --test caffeinate`. Expected: FAIL.
- [ ] **Step 3: Implement** to the rules above. The module is pure: no IO and no clock reads.
- [ ] **Step 4: Run** the moa-core tests and clippy `-D warnings`. Expected: PASS.
- [ ] **Step 5: Commit** with the message `v1: caffeinate's decisions, pure`.

### Task 2: The core wires it in: inputs, effects, timer, status line, toasts, op, console

**Files:**
- Modify: `crates/moa-core/src/effect.rs`:
  - `Input::Caffeinate(Shared)`;
  - `Effect::CaffeinateFile { file: CaffeinateFile, present: bool }`, with `pub enum CaffeinateFile { On, Declined, Busy }`;
  - `Effect::KeepAwake(bool)`;
  - `TimerKey::Caffeinate`.
- Modify: `crates/moa-core/src/core.rs` and `state.rs` (a `caffeinate: Caffeinate` in State):
  - after every input, compute this brain's `busy` per Global Constraints and feed `local`;
  - feed `shared` on `Input::Caffeinate`;
  - on the timer, call `idle_due`;
  - map each `Do` to effects. A toast goes through the existing toast path (`tmux/toast.rs`) as a moa toast.
- Modify: `crates/moa-core/src/tmux/status.rs` (`☕` after the unread part while `view().on`).
- Modify: `crates/moa-core/src/publish.rs`: the status topic gains a row keyed `caffeinate` holding `CaffeinateView`. The schema snapshot follows; accept it by name.
- Modify: `crates/moa-core/src/op.rs` (`Op::Caffeinate { to: Option<String> }` with `"caffeinate"` in `METHODS`, and `writes()` true), `ops/mod.rs` (the handler maps `None|"on"|"off"|"no"` to `Hand`, refuses other words with `usage: caffeinate [on|off|no]`, and answers `Done { text }` with `the machine stays awake while agents work`, `the machine may sleep` or `not now: moa won't ask again until agents are idle`), and `console.rs` (`/caffeinate [on|off|no]` parses to the op, beside `"stop"` at :160).
- Modify: `crates/moa-proto/src/cli.rs` (`Verb::Caffeinate { to: Option<String> }` and its lists), `config.rs` `RESERVED_BRAIN_NAMES`, `moa-proto/tests/cli.rs`, and the skeleton op list if it lists every op.
- Test: `crates/moa-core/tests/caffeinate_core.rs` and `crates/moa-proto/tests/cli.rs`.

**Interfaces:**
- Consumes: T1's `Caffeinate`, `Shared`, `Do`, `Hand`, `CaffeinateView` and `CaffeinateConfig`.
- Produces: `Input::Caffeinate`, `Effect::CaffeinateFile`, `Effect::KeepAwake`, `Op::Caffeinate`, and the status row `caffeinate`.

- [ ] **Step 1: Write the failing tests:**
  - `a_session_starting_work_writes_busy_and_asks`: effects hold `CaffeinateFile{Busy,true}` and a toast with `TOAST_ASK`.
  - `the_status_line_shows_a_cup_while_on`.
  - `the_status_row_publishes_the_view`.
  - `console_caffeinate_on_writes_on_and_holds`.
  - `caffeinate_refuses_other_words`.
  - `moa_thinking_counts_as_working`.
  - `a_waiting_session_is_not_working`.
  - `the_idle_timer_turns_it_off`, using the existing timer-arming helper.
  - cli: `moactl caffeinate`, `moactl caffeinate on` and `moactl caffeinate maybe` (a usage error).
- [ ] **Step 2: Run** the moa-core and moa-proto tests. Expected: FAIL.
- [ ] **Step 3: Implement** per Files. The daemon's executor gets no-op `// Task 3` arms for the two new effects so the workspace builds.
- [ ] **Step 4: Run** the tests. Review the schema snapshot diff and accept it by name. Expected: PASS.
- [ ] **Step 5: Commit** with the message `v1: the core asks, holds and lets go of the machine's wakefulness`.

### Task 3: The daemon: the shared folder and the keep-awake process

**Files:**
- Create: `crates/moa-daemon/src/caffeinate.rs`, holding:
  - `trait KeepAwake: Send { fn available(&self) -> bool; fn hold(&mut self) -> io::Result<()>; fn release(&mut self); }`;
  - `struct SystemKeepAwake`. On macOS it spawns `caffeinate -i -w <own pid>`; on Linux, `systemd-inhibit --what=idle --mode=block --who=moa --why="agents are working" tail --pid=<own pid> -f /dev/null`. Either is found on `PATH`, and `available()` is false when it isn't. `hold` is idempotent. `release` kills the child and reaps it. Drop releases.
  - `fn read_shared(dir: &Path, brain: &str) -> Shared`. It checks pid liveness with `kill(pid, 0)` through the platform crate's existing helper if there is one, else `nix`/`libc` as the workspace already does.
  - `fn write(dir, CaffeinateFile, present, brain, pid) -> io::Result<()>`, which creates the folders and writes atomically by temp file plus rename.
- Modify: the daemon's executor (`crates/moa-daemon/src/core_task/drain.rs`, the T2 placeholder arms) and startup (`run.rs`):
  - watch `<state_dir>/caffeinate/` with the existing `Settled` watcher, and also re-read it every 30 s so dead pids are noticed;
  - feed `Input::Caffeinate(read_shared(..))` when it changes;
  - run `CaffeinateFile` effects through `write`, and `KeepAwake` through the trait;
  - remove this brain's `busy/<brain>` on clean shutdown.
- Tests take a `FakeKeepAwake`, which records holds and releases and has a settable `available`, plus a tempdir state dir. The `TempBrain` / run_tests pattern injects the fake, so the system one never runs in tests.
- Test: `crates/moa-daemon/src/caffeinate.rs` unit tests, and a daemon test beside `run_tests.rs`.

**Interfaces:**
- Consumes: T2's `Input` and `Effect` variants and the T1 types.

- [ ] **Step 1: Write the failing tests:**
  - `read_shared_ignores_a_dead_pid` (Focus 1);
  - `read_shared_sees_another_live_brain`;
  - `write_is_atomic_and_creates_the_folder`;
  - `release_kills_the_child` (with a fake program: a `sleep 30` script on a temp PATH);
  - `unavailable_when_the_program_is_missing`;
  - the daemon test `two_brains_share_one_answer`: two cores over one temp state dir and the fake keep-awake. Brain A asks; `moactl caffeinate on` on brain B; A's next read clears its question and both hold (Focus 2).
- [ ] **Step 2: Run** `nix develop --command cargo nextest run -p moa-daemon`. Expected: FAIL.
- [ ] **Step 3: Implement** per Files.
- [ ] **Step 4: Run** the moa-daemon and moa-core tests, plus clippy on the workspace. Expected: PASS.
- [ ] **Step 5: Commit** with the message `v1: the daemon shares the switch between brains and keeps the machine awake`.

### Task 4: The question in moa's inbox

**Files:**
- Modify: `crates/moa-view/src/data.rs` (decode the status topic's `caffeinate` row into `Data.caffeinate: CaffeinateView`).
- Modify: `crates/moa-view/src/views/console.rs` `strip` (:501). While `data.caffeinate.asking`, the strip starts with the line and two buttons from Global Constraints, above the sessions, whether or not any session needs you. It uses the existing `button_span` / `Button` machinery.
- Test: `crates/moa-view/tests/console.rs`, or wherever `strip` is tested.

**Interfaces:**
- Consumes: T2's status row `caffeinate`, and T1's `CaffeinateView`.

- [ ] **Step 1: Write the failing tests:**
  - `the_strip_asks_while_asking`, with both buttons and their commands;
  - `the_strip_shows_the_question_with_no_session_waiting`;
  - `no_question_when_not_asking`;
  - `the_question_fits_a_narrow_popup`, at width 30: no panic, and the buttons are kept before the text.
- [ ] **Step 2: Run** `nix develop --command cargo nextest run -p moa-view`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the moa-view and moa-tui tests. Review any snapshot and accept it by name. Expected: PASS.
- [ ] **Step 5: Commit** with the message `v1: moa's inbox asks to keep the machine awake`.
