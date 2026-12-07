# moa as a contact: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** moa reaches the user without a console on screen. Toasts appear for what needs
them, an unread badge counts moa's replies, and `Ctrl-a i` opens a quick chat with a
"needs you" strip.

**Architecture:**
- **moa-core decides everything:**
  - which consoles a user can see;
  - the unread count;
  - toasts, as `display-message` commands to user clients, decided once per input the
    way `tmux/status.rs` decides the status line;
  - what a wake-up says about the sessions the user is looking at.
- **moa-view draws:** the tree's moa row, and the popup console's strip and keys.
- **moa-tmux binds `Ctrl-a i`,** and moa-tui opens the same popup from the tree's moa
  row.

**Tech Stack:** Rust, tmux 3.4+ (`display-message -d`, `display-popup`), ratatui, `insta`.

**Spec:** `docs/superpowers/specs/2026-12-07-moa-as-a-contact-design.md`

## Global Constraints

- **Exact copy:**
  - Toast: `⚠ moa · HEADLINE · Ctrl-a i`, drawn as
    `#[align=centre]#[fg=#ebcb8b,bold]⚠ moa#[nobold,fg=#eceff4] · HEADLINE · #[fg=#88c0d0]Ctrl-a i`.
  - Merged toast headline: `N things need you`.
  - Headlines: `TITLE is waiting on you`, `TITLE asks you something`,
    `moa needs your answer`, `moa answered: FIRST LINE`. A card's headline is its text's
    first line.
  - Key: `Ctrl-a i`, label `moa's inbox`, help `talk to moa in a popup over the tab
    you're on: what needs you, then moa's chat`.
  - New console command `/stop` with help `stop moa's turn`.
- **Config:** `[ui] toast_seconds = 10` (default 10; `0` turns toasts off), held as
  `UiConfig.toast_ms: i64`. Error text:
  `moa.toml: toast_seconds in [ui] must be a number of seconds, 0 or more`.
- **What toasts, only these:**
  - a session that turns `NeedsYou` (`EventWhat::NeedsYou`);
  - a new open suggestion;
  - a new entry in `central.asking` (a permission wait);
  - a reply to a line sent from the popup console.
- **No toast:**
  - about a session whose trusted pane a user can see;
  - for moa's own messages (the suggestion, permission and reply items) while a console a
    user can see is on screen;
  - with `toast_ms == 0`.
- **A console a user can see:** a `View::Console` panel whose pane is in
  `topology.visible()`, or any `once` console panel (an open popup).
- **Merging:** toasts due within 1 s merge into one. A new toast replaces the one showing.
- Toasts go only to user clients of this brain's server, never to control clients.
- Tests never run a real tmux. They assert the `Cmd::line()`s of effects, as
  `crates/moa-core/tests/tmux_status.rs` does.
- **Constitution:** `crates/moa-core/src/central/constitution.md` stays under its
  12,288-byte cap. It's at 11,998 now, so trim words to make room.
- Public MIT repo: no machine or account specifics.
- **Running things:** cargo only via `nix develop --command cargo …`. Tests only under
  `/tmp`. Never `tmux -L moa`, a real tmux, or a blanket `cargo insta accept`.

## Review Focus

1. **A burst:** three sessions turn `NeedsYou` in the same second. That must give exactly
   one `display-message` per client, reading `3 things need you`, not three toasts.
2. **No clients attached** (the user detached). That must give no toast effects, no
   panic, and no toasts piling up to show at the next attach.
3. **The popup closes before moa answers.** The reply still toasts (item 5), because
   "sent from the popup" is recorded on the turn when it's sent, not looked up from the
   panel when it ends.
4. **A headline with tmux format characters** (`#`, `{`, quotes), such as a session titled
   `#1 fix {x}`. It must show literally, never be expanded as a tmux format.
5. **Esc in the popup while moa is thinking:** it closes the popup and sends no
   `ConsoleCancel`. In the cockpit console, Esc while thinking still cancels.

---

### Task 1: visible consoles, unread, the badge in the status line, and `toast_seconds`

**Files:**
- Modify: `crates/moa-core/src/central/mod.rs`: add
  `pub fn console_visible(state: &State) -> bool` beside `console_attached` (:483).
- Modify: `crates/moa-core/src/central/turn.rs`: on `EndTurn` with a non-empty joined
  reply and `turn.counts`, add 1 to unread unless `console_visible`.
- Modify: `crates/moa-core/src/central/mod.rs` (`Turn`, :126): add `pub counts: bool`,
  true by default. Task 4 sets it false.
- Modify: `crates/moa-core/src/core.rs`: after each input, beside `mark_seen_into`
  (:430/:901), clear unread while `console_visible`.
- Modify: `crates/moa-core/src/publish.rs`: `MoaRow` (~:223) gains
  `#[serde(default)] pub unread: u32`, from meta.
- Modify: `crates/moa-view/src/data.rs`: the view's `MoaRow` gains `unread: u32`
  (`#[serde(default)]`).
- Modify: `crates/moa-core/src/tmux/status.rs`:
  - `counts_text` shows `#[fg=#88c0d0]moa N` after `NEEDS_YOU` and before the counts,
    only when unread > 0;
  - `NEEDS_YOU` now shows when `!console_visible`, not `!console_attached`.
- Modify: `crates/moa-core/src/config.rs`: `RawUi.toast_seconds`, `UiConfig.toast_ms`
  (default `10_000`), and its parse with the exact error.
- Test: `crates/moa-core/tests/tmux_status.rs`, `crates/moa-core/tests/config.rs`, and
  the central turn tests (where `ended` is tested today).

**Interfaces:**
- Produces:
  - `pub fn console_visible(state: &State) -> bool` (central);
  - `pub const UNREAD_KEY: &str = "moa.unread"` (meta, decimal count; absent = 0);
  - `pub fn unread(state: &State) -> u32`;
  - `MoaRow.unread: u32` (both crates);
  - `Turn.counts: bool`;
  - `UiConfig.toast_ms: i64`.

- [ ] **Step 1: Write the failing tests.**
  - **`console_visible`:**
    - false with a console panel registered whose pane isn't visible;
    - true when that pane is in a client's current window;
    - true with any `once` console panel registered (`pane: None`).
  - **Unread:**
    - a turn ending with text while no console is visible makes `unread(state) == 1`;
    - a second one makes 2;
    - an input while a console is visible resets it to 0;
    - a turn with `counts == false` adds nothing;
    - an empty reply adds nothing.
  - **Status:**
    - with unread 3, `@moa_status` is
      `'#[fg=#88c0d0]moa 3  #[fg=#88c0d0]◐ 1'` for one working session;
    - with unread 0, the `moa` segment is absent;
    - `⚠ moa needs you` shows with a permission waiting and only an invisible console
      panel registered.
  - **Config:**
    - `toast_seconds` absent gives `10_000`;
    - `= 0` gives `0`;
    - `= 2.5` gives `2_500`;
    - `= -1` and `= "x"` give the exact error.
- [ ] **Step 2:** Run `nix develop --command cargo test -p moa-core`. The new tests fail.
- [ ] **Step 3:** Implement.
  - Read and write the count with the `Change::Meta` pattern of `central/channel.rs:49`
    (`set_auto`). `moa.` keys already route to `Topic::Feed`, so `MoaRow` republishes.
- [ ] **Step 4:** The same run passes; so do `cargo test -p moa-view`, clippy with
  `-D warnings`, and `fmt --check`.
- [ ] **Step 5: Commit.** Message: `v1: moa counts its unread replies; the status line
  shows them, and toast_seconds is read`.

---

### Task 2: toasts

**Files:**
- Create: `crates/moa-core/src/tmux/toast.rs`: the decision and the commands.
- Modify: `crates/moa-core/src/tmux/topology.rs`:
  - `LIST_CLIENTS` gains `#{client_width}`; `from_lists` parses it;
  - add `pub fn user_clients(&self) -> impl Iterator<Item = (&ClientName, u16)>`.
- Modify: `crates/moa-core/src/core.rs`: call `toast::run(state, &now, &mut fx)` right
  after `status::run` (:90).
- Modify: `crates/moa-core/src/central/mod.rs`:
  - `Turn` gains `pub from_popup: bool`, set in `send` from
    `state.panels.get(&waiter.conn)` being a `once` console panel;
  - `ended` pushes item 5's toast when `from_popup` and `!console_visible`.
- Modify: `crates/moa-core/src/effect.rs` (`TimerKey`): add `TimerKey::Toast` for the 1 s
  merge.
- Test: create `crates/moa-core/tests/tmux_toast.rs`, using the helpers of
  `tests/tmux_status.rs` (`started`, `up_at`, `written`, `timers`).

**Interfaces:**
- Consumes: `console_visible`, `UiConfig.toast_ms` (Task 1).
- Produces:
  - `pub(crate) fn run(state: &mut State, now: &Now, fx: &mut Vec<Effect>)`;
  - `pub(crate) fn push(state: &mut State, now: &Now, headline: String)`, for `ended`;
  - `pub fn toast_line(headline: &str, width: u16) -> String`, which returns the full
    format text, headline escaped and cut;
  - `Topology::user_clients`.

**The algorithm:**
- `run` notices what's new since its last call, from marks kept in `state.tmux`:
  - the last `SessionEvent.seq` seen;
  - the highest open `SuggestionId` seen;
  - the `asking` keys seen.
- It pushes one pending headline per new item that passes the "no toast" rules.
- The first pending item arms `TimerKey::Toast` at `now + 1 s`.
- When the timer fires, it emits one `Effect::Tmux` with, per user client,
  `display-message -c CLIENT -d toast_ms TEXT`. TEXT is the single headline, or
  `N things need you`. Then it clears the pending list.
- The marks advance even when no toast is due. Nothing is pending while no user client is
  attached or `toast_ms == 0`, so nothing piles up.
- The first run after a daemon start sets the marks without toasting.
- `toast_line` doubles every `#` in the headline and cuts it with `…`, so that
  `⚠ moa · HEADLINE · Ctrl-a i` fits `width`.

- [ ] **Step 1: Write the failing tests.**
  - A session `NeedsYou` while its pane isn't visible: after the timer fires, exactly
    `display-message -c /dev/ttys001 -d 10000 '<toast_line("Kite is waiting on you", 120)>'`.
  - The same session visible: no toast.
  - **Review Focus 1:** three `NeedsYou` events in one second give one toast reading
    `3 things need you`.
  - A new open suggestion:
    - toasts its first line;
    - doesn't toast with a console visible.
  - A permission wait: toasts `moa needs your answer`.
  - **Review Focus 3:** a prompt from a `once` console panel, the panel gone, then the turn
    ends with `Fine.\nMore`: toasts `moa answered: Fine.`.
  - **Review Focus 2:** no clients gives no toast effect, and a later attach shows
    nothing old.
  - `toast_ms == 0` gives no toast.
  - **Review Focus 4:** `toast_line("#1 fix {x}", 80)` contains `##1 fix {x}`, and a
    300-character headline is cut to fit 80 columns, ending `…`.
  - A daemon start with existing events and suggestions gives no toast.
- [ ] **Step 2:** Run `nix develop --command cargo test -p moa-core --test tmux_toast`.
  The new tests fail.
- [ ] **Step 3:** Implement as above.
  - `display-message` with `-c` and `-d` passes `Cmd::check` today (see
    `cmd.rs:951`'s test).
  - Keep the vocabulary tests (`tests/tmux_vocab.rs`) green.
- [ ] **Step 4:** All of `moa-core` passes. Also run clippy with `-D warnings` and
  `fmt --check`.
- [ ] **Step 5: Commit.** Message: `v1: moa toasts what needs you, on tmux's message line`.

---

### Task 3: the quick chat: `Ctrl-a i`, the popup console, its strip, `/stop`, and the tree's moa row

**Files:**
- Modify: `crates/moa-core/src/panel.rs`:
  - add `pub const INBOX_SIZE: &str = "-w 70% -h 70%"` and
    `pub const INBOX_TITLE: &str = "moa"`;
  - `View::is_popup` stays as it is: the console is not a pick popup.
- Modify: `crates/moa/src/panel.rs`: `once_view` allows `View::Console`; update
  `ONCE_VIEWS`'s text to include "moa's inbox".
- Modify: `crates/moa-tmux/src/conf.rs`: `Popups::command` gains a `View::Console` arm,
  `popup(INBOX_SIZE, INBOX_TITLE)`.
- Modify: `crates/moa-core/src/keymap.rs`: `plain("i", "moa's inbox", <help>,
  Does::Popup(View::Console))` in group 1, after `T`.
- Modify: `crates/moa-tui/src/run.rs`: `topics(View::Console, true)` subscribes to the
  console's topics plus `Sessions`.
- Modify: `crates/moa-view/src/panel/console_keys.rs`. When `self.popup`:
  - Esc with a draft clears it;
  - otherwise Esc returns `Out::Close`, even while thinking;
  - Ctrl-c returns `Out::Close`.
  The cockpit console is unchanged.
- Modify: `crates/moa-view/src/views/console.rs`: when the panel is a popup, a strip
  above the feed:
  - a dim `needs you` heading;
  - then up to 5 sessions in `Waiting` or `Question`, by urgency, each a line with a
    button running `/focus <id>`;
  - `N more` after 5;
  - nothing when none.
- Modify: `crates/moa-view/src/panel/mod.rs`: pressing a strip button in a popup sends
  its op, then `Out::Close`.
- Modify: `crates/moa-core/src/console.rs`:
  - `shown("stop", "stop moa's turn")`;
  - `/stop` runs `central::cancel`'s path.
- Modify: `crates/moa-view/src/line.rs`: `Item::Moa`, and its `kind()` arm.
- Modify: `crates/moa-view/src/views/tree.rs`: the first row is `moa`, plus ` · N` when
  `data.moa.unread > 0`, with `Item::Moa`.
- Modify: `crates/moa-view/src/panel/mod.rs`: activating `Item::Moa` emits a new
  `Out::Inbox`.
- Modify: `crates/moa-tui/src/run.rs`: `Out::Inbox` spawns, off the loop (like
  `Out::Copy`), `tmux display-popup -EE INBOX_SIZE -T " moa " -d $HOME <current_exe>
  panel console --once --brain <brain>`. A failure goes to `Panel::note`.
- Test:
  - `crates/moa-core/src/keymap.rs` tests (no key twice; help without "pane" or
    "window");
  - `crates/moa-tmux/tests/conf.rs` (the console popup line);
  - `crates/moa-view/tests/console_keys.rs`;
  - `crates/moa-view/tests/tree.rs`;
  - `moa-core`'s console-command tests;
  - new snapshots `console__inbox@60` and `tree__moa_row`.

**Interfaces:**
- Consumes: `MoaRow.unread` (Task 1).
- Produces: `Out::Inbox`, `Item::Moa`, `INBOX_SIZE`, `INBOX_TITLE`.

- [ ] **Step 1: Write the failing tests.**
  - **Keymap:** `binding(Form::Popup, "i").does == Does::Popup(View::Console)`.
  - **conf:** the `i` binding's line contains `display-popup -EE -w 70% -h 70%` and
    `panel console --once`.
  - **Popup keys:**
    - Esc with an empty draft while `phase == "thinking"` returns `[Out::Close]` and no
      `ConsoleCancel` (Review Focus 5);
    - Esc with a draft clears it and stays open;
    - the same Esc in a non-popup console while thinking still sends `ConsoleCancel`.
  - **Strip:**
    - with 7 sessions waiting, the popup shows 5 lines and `2 more`;
    - with none, no `needs you` heading;
    - pressing the first button emits `Send(ConsoleCommand{"/focus <id>"})` then `Close`.
  - **Tree:**
    - row 0 is `moa · 3` with `Item::Moa` when unread is 3, and `moa` when 0;
    - Enter on it emits `Out::Inbox`.
  - **`/stop`:** while thinking, it cancels like `console.cancel`. `COMMANDS` lists it.
- [ ] **Step 2:** Run `nix develop --command cargo test -p moa-core -p moa-view -p moa-tmux
  -p moa-tui -p moa`. The new tests fail.
- [ ] **Step 3:** Implement.
  - The strip reads `display_state` from the sessions rows the view already has. If a
    session row lacks its state word, add it to `sessions_rows`.
  - Accept only the two new snapshots, after reading them.
- [ ] **Step 4:** The same run passes. Also run clippy with `-D warnings` and
  `fmt --check`.
- [ ] **Step 5: Commit.** Message: `v1: Ctrl-a i opens moa's inbox: what needs you, then
  moa's chat`.

---

### Task 4: wake-ups leave out what the user is looking at

**Files:**
- Modify: `crates/moa-core/src/central/reports.rs`: `wake_text` and `prefix_text` end with
  `The user is looking at: TITLE (session HANDLE)[, …]. Leave those out of your reply.`
  when any session in the batch, or any other session, is visible.
- Modify: `crates/moa-core/src/central/mod.rs` (`waiting`, ~:870): set
  `Turn.counts = false` for a `Source::Wake` whose carried reports are all about visible
  sessions and which carries no other block (opening, due, look, idle).
- Modify: `crates/moa-core/src/central/constitution.md`, in "Wake-ups" step 4: one line,
  "Sessions the prompt says the user is looking at: leave them out; if that's all there
  is, reply with nothing." Trim elsewhere to stay under 12,288 bytes.
- Test: the central wake tests (where `wake_text` is tested), and the constitution size
  test.

**Interfaces:**
- Consumes: `Turn.counts` (Task 1).
- Produces: `pub(crate) fn visible_sessions(state: &State) -> Vec<SessionId>` in
  `tmux/focus.rs`, from `trusted_panes` ∩ `topology.visible()`.

- [ ] **Step 1: Write the failing tests.**
  - `wake_text` with Kite visible ends with
    `The user is looking at: Kite (session 3f2a). Leave those out of your reply.`
  - With nothing visible, there's no such line.
  - A wake carrying only Kite's report while Kite is visible gives `counts == false`.
    Then that turn's ending reply leaves unread unchanged.
  - The same wake with a due block gives `counts == true`.
  - The constitution is under its cap and contains `leave them out`.
- [ ] **Step 2:** Run `nix develop --command cargo test -p moa-core`. The new tests fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** The same run passes. Also run clippy with `-D warnings` and
  `fmt --check`.
- [ ] **Step 5: Commit.** Message: `v1: wake-ups leave out the sessions the user is looking
  at`.
