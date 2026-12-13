# Layouts Menu Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** reach every layout from a key. `Ctrl-a L` opens a menu, built on the fly, of every layout; `Ctrl-a 5`–`9` apply your own layouts by position; the main menu gets one `Layouts…` entry.

**Architecture:**
- The menu can't live in the generated tmux config, because `layouts.json` reloads live. So `Ctrl-a L` is a daemon key: the core reads the file again and sends `display-menu -c <client>` with the current list.
- Each entry sends a new mailbox line, `moa:layout <name> <session> <client>`. The core applies that layout by name, the same way `moactl layout apply` does.
- Help, the key bindings and the main menu all come from the one key table, `moa_core::keymap::ctrl_a`.

**Tech Stack:** Rust, tmux 3.4+ (control mode), insta snapshots, nextest; real-tmux e2e tests in `crates/moa/tests`.

**Spec:** `docs/superpowers/specs/2026-12-13-moa-layouts-menu-design.md`

## Global Constraints

- **Keys:**
  - `Ctrl-a L` opens the layouts menu.
  - `Ctrl-a 5` to `9` apply your own layouts by position.
  - `Ctrl-a 1` to `4` don't change.
- **"Your own" layouts:** the `layouts.json` entries whose names aren't a preset's (`PRESET_KEYS`), in the file's order.
- **Empty slot toast, verbatim:** `no layout on 7: your own layouts take 5 to 9, in layouts.json's order` (with the pressed digit in place of 7).
- **The menu:**
  - Title ` layouts ` (spaces included).
  - Entries: the four presets, a separator, then your own. The separator is left out when you have none.
  - Shortcuts `1`–`4` for presets and `5`–`9` for your first five; no shortcut past the ninth.
  - Each label is the name prefixed with `● ` for the current layout, or two spaces for the others.
- **Picking an entry:** applies that layout exactly as `moactl layout apply <name>` does, with the same toast (`layout <name> applied`). A name that has vanished gets the existing "no such layout" toast.
- **Main menu:** one `Layouts…` entry, shortcut `L`, replacing the four `Layout: …` entries.
- **Help:** lists `L` and `5`–`9`.
- **Names:** any name `layout::check_name` accepts (one word: it can contain `'`, `"`, `#`, `;`, `{`, `}`) must show and apply correctly. Entries carry the name, never a position.
- **Brains:** the current marker uses this brain's current layout (`layout::current_layout`).
- **Hard project rules:**
  - Cargo only via `nix develop --command`.
  - Tests only under /tmp roots.
  - Never a blanket `cargo insta accept`: review and accept each changed snapshot.
  - Public MIT repo: no machine or account specifics.
  - Never run the real `claude`, `launchctl` or `systemctl`, and never touch the live `-L moa` tmux server or `~/.local/*/moa*`.
  - Never modify `spike/`.

## Review Focus

1. **Awkward layout names** (`#`, `'`, `"`, `;`, `{`, `}`) survive several rounds of quoting and format expansion: the menu's own format expansion of labels and commands, `display-message`'s format expansion of its message, and tmux's command parser. Expect the name to show literally in the menu and apply that exact layout. Pinned by the unit test in Task 1 and the real-tmux e2e test in Task 2.
2. **`layouts.json` edited while moa runs** (a layout added after start): `Ctrl-a L` lists it and `Ctrl-a 5` applies it without a restart. Both read the file again first. Pinned in Task 1.
3. **A `layouts.json` that doesn't parse:** the menu still opens with the last good list, and the keys still work, as layout ops do today (`ops::layout::refresh`). Pinned in Task 1.
4. **A file entry that redefines a preset's name** (say its own `focus`) doesn't count as "own" and doesn't shift `5`–`9`. Ten or more own layouts list them all, with no shortcut past the ninth. Pinned in Task 1 (`menu_order`).
5. **Pressing `Ctrl-a L` while tmux's link is down** does nothing and doesn't panic, as with the other keys that need the link (`prompt::ask`). Pinned in Task 1.

---

### Task 1: The core — keys 5–9, `L`, the menu, and `moa:layout`

**Files:**
- Modify: `crates/moa-core/src/layout.rs` (add `menu_order`)
- Modify: `crates/moa-core/src/tmux/mailbox.rs` (`KeyAction` extended; `Mailbox::Layout`)
- Modify: `crates/moa-core/src/keys.rs` (handle `Layout(5..=9)` and `Layouts`; module doc)
- Create: `crates/moa-core/src/layouts_menu.rs` (builds the menu effect), registered in `crates/moa-core/src/lib.rs`
- Modify: `crates/moa-core/src/core.rs:205-235` (dispatch `Mailbox::Layout`; count it as the user being present, like `Key`)
- Modify: `crates/moa-core/src/keymap.rs` only as far as needed to keep the existing `every_key_action_is_in_the_table` test passing: add the new actions to group 2 with their help texts (the menu and help wiring is Task 2).
- Test: `crates/moa-core/tests/tmux_vocab.rs`, `crates/moa-core/tests/tmux_keys.rs`, `crates/moa-core/src/layout.rs` unit tests, and a new `crates/moa-core/tests/layouts_menu.rs`. Model it on an existing core test that presses a key with the link up and reads the effects, such as `crates/moa-core/tests/prompt.rs`.

**Interfaces:**
- Produces:
  - `pub fn menu_order<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<(&'a str, Option<u8>)>` in `moa_core::layout`. Input: every layout name in the order you're given (file order for your own). Output: the four presets in `PRESET_KEYS` order with `Some(1)`–`Some(4)` (only those present among `names`), then every other name in the given order, `Some(5)`–`Some(9)` for the first five and `None` after.
  - `KeyAction::Layout(n)` for `n` in `1..=9`: word `layout-{n}`, key `"{n}"`, label `Layout {n} (your own)` for 5–9. Labels for 1–4 don't change.
  - `KeyAction::Layouts`: word `layouts`, key `L`, label `Layouts…`.
  - `KeyAction::ALL` has 19 entries, in this order: Console, Tree, Plan, Agent, Find, New, Terminal, Layouts, Layout(1)…Layout(9), Repair, Help.
  - `Mailbox::Layout { name: String, session: TmuxSessionId, client: ClientName }`, parsed from `moa:layout <name> <session> <client>`. The client is the last field (`splitn(3, ' ')`). A name `check_name` refuses parses as `MailboxError::Bad`.
  - `pub(crate) fn open(state: &mut State, session: TmuxSessionId, client: ClientName) -> Vec<Effect>` in `layouts_menu.rs`.

- [ ] **Step 1: Write the failing tests**
  - `layout.rs` unit tests:
    - `menu_order_puts_presets_first_then_your_own`: input `["mine","cockpit","focus","classic","triage","b"]` gives `[("cockpit",Some(1)),("focus",Some(2)),("classic",Some(3)),("triage",Some(4)),("mine",Some(5)),("b",Some(6))]`.
    - `a_file_entry_named_like_a_preset_is_not_your_own`: `["focus","x"]` plus the presets gives `x` → `Some(5)`, and `focus` appears once.
    - `your_own_past_the_ninth_have_no_shortcut`: 7 own names give the 6th and 7th `None`.
  - `tmux_vocab.rs`:
    - Update `KeyAction::ALL.len()` to `19`.
    - Add a round trip: `Mailbox::parse("moa:layout w#'x;\"{y} $3 /dev/ttys004")` is `Layout { name: "w#'x;\"{y}", session: $3, client: "/dev/ttys004" }`.
    - `moa:layout '' $3 c` and a missing field are `Bad`.
    - `Layout(7).word()` is `layout-7`, `from_word("layouts")` is `Some(Layouts)`, and `Layouts.key()` is `L`.
  - `layouts_menu.rs`, with the link up and a fake `layouts.json` read via `Deps.read_text`:
    - `ctrl_a_l_opens_a_menu_of_every_layout_on_the_pressing_client`: one `Effect::Tmux` with one `display-menu` cmd targeting the pressing client (`-c`), titled ` layouts `.
      - Items in order: `● cockpit` shortcut `1` (the current one), `  focus` `2`, `  classic` `3`, `  triage` `4`, a separator, then `  mine` `5`.
      - Each item's command, run through tmux's own parsing, sends `moa:layout <name> <session> <client>` to moa's control client.
      - Assert on the `Cmd`'s args, or on its rendered text through the helpers in `crates/moa-core/src/tmux/cmd.rs`. Pin the exact rendered text for the name `w#'x;"{y}` in a second test, `an_awkward_name_is_quoted_for_every_expansion`, and write down in a comment which expansion each escaping layer is for.
    - `no_own_layouts_means_no_separator`.
    - `the_menu_reads_the_file_again`: the file gains `late` after startup, and the next `Ctrl-a L` lists it.
    - `a_broken_file_keeps_the_last_good_list`.
    - `ctrl_a_l_with_the_link_down_does_nothing`: no effects, no panic.
  - Digit keys (`layouts_menu.rs` or `tmux_keys.rs`):
    - `ctrl_a_5_applies_your_first_own_layout`: it queues the same cockpit build `moactl layout apply mine` would, telling the client by notice.
    - `ctrl_a_7_with_two_own_layouts_says_so`: a notice to the client with text `no layout on 7: your own layouts take 5 to 9, in layouts.json's order`.
    - `ctrl_a_5_reads_the_file_again`.
  - `moa_layout_line_applies_that_layout`: `Mailbox::Layout { name: "mine", .. }` through `core` gives the same build as `Ctrl-a 5`. An unknown name gives the existing no-such-layout notice.

- [ ] **Step 2: Run the tests and see them fail**
  Run: `nix develop --command cargo nextest run -p moa-core`. Expected: the new tests fail (missing items or compile errors in the new tests only).

- [ ] **Step 3: Implement**
  - `menu_order` as specified above.
  - The `KeyAction` changes. Replace the `Layout(_) => "4"` catch-alls with exhaustive per-digit arms or a lookup, so `Layout(5)` is never shown as `4`.
  - `Mailbox::Layout` parsing.
  - `keys::run`:
    - `Layout(1..=4)` unchanged.
    - `Layout(5..=9)`: call `ops::layout::refresh`, then `menu_order(state.layouts.names())`, then `CockpitOp::Build { name: Some(..), tell, select: Select::Default }` for the matching digit. With no matching digit, `told(state, tell, Err(OpError(<toast>)))`.
    - `Layouts` calls `layouts_menu::open`.
  - `layouts_menu::open`:
    - Returns nothing unless `Link::Up { conn, ctl, .. }`.
    - Calls `ops::layout::refresh`, then marks the current layout with `current_layout(state)`.
    - Sends `Effect::Tmux { conn, cmds: vec![<display-menu cmd>], token: None }` with `-c <client> -T ' layouts ' -x C -y C`.
    - A separator is tmux's empty-name item.
    - Each item's command is `display-message -c <ctl> <message>`, where `<message>` is the literal `moa:layout <name> <session> <client>`. Escape it for each layer it passes through: `display-message` expands its message as a format, the menu expands item names and commands as formats, then the command parser runs. Use `tmux::cmd::literal_format` and `quote`, and the existing conf menu's escaping (`crates/moa-tmux/src/conf.rs` `menu_command`) as the worked example.
  - `core.rs`: `Mailbox::Layout` counts as present (`opening::present`) and goes to the same `CockpitOp::Build` as above, with `tell: Some(Tell::Notice(client))`.
  - `keymap.rs` group 2: add `Layouts` and `Layout(5..=9)`. Help texts:
    - `L`: `every layout in a menu, the current one marked: pick one to switch`
    - `5`: `switch to your first own layout (layouts.json's order, presets left out)`
    - `6`: `switch to your second own layout`
    - `7`: `switch to your third own layout`
    - `8`: `switch to your fourth own layout`
    - `9`: `switch to your fifth own layout`
  - Update `keys.rs`'s module doc: it now says `1`–`9` apply layouts and `L` opens the layouts menu.

- [ ] **Step 4: Run the tests and see them pass**
  Run: `nix develop --command cargo nextest run -p moa-core` and `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`. Expected: all pass. A `moa-tmux` conf snapshot will now differ (new binds, and the menu still has the old layout items); leave it for Task 2 and say so in the report.

- [ ] **Step 5: Commit**
  `git commit -m "v1: Ctrl-a L opens a layouts menu; Ctrl-a 5-9 apply your own layouts"` (with the Co-Authored-By trailer).

### Task 2: Main menu, help, and the real-tmux test

**Files:**
- Modify: `crates/moa-tmux/src/conf.rs` (`menu_items`: leave out `Does::Moa(KeyAction::Layout(_))` entries; `Layouts…` shows through the table)
- Modify: `crates/moa-tmux/tests/snapshots/conf__moa_tmux_default.snap` and any other conf snapshot that changes: accept each one only after reading its diff
- Modify: `crates/moa-view/src/views/help.rs` (the Layouts section takes its digits from `moa_core::layout::menu_order`, so your own layouts show `5`–`9`)
- Modify: the help view's tests or snapshots in `crates/moa-view/tests/`
- Test: `crates/moa/tests/cockpit_e2e.rs`

**Interfaces:**
- Consumes: `menu_order`, `KeyAction::Layouts`, `KeyAction::Layout(5..=9)`, `Mailbox::Layout` from Task 1.

- [ ] **Step 1: Write the failing tests**
  - conf (`crates/moa-tmux/tests/conf.rs`):
    - `the_menu_has_one_layouts_entry`: neither the tall nor the short menu contains `Layout: cockpit`. Both contain `"Layouts…" L`.
    - `ctrl_a_5_to_9_and_l_are_bound`: the moa key table binds `5`–`9` to `moa:key layout-5`…`layout-9` and `L` to `moa:key layouts`.
  - help (`crates/moa-view/tests/`): `help_numbers_your_own_layouts_5_to_9`. With layouts `cockpit focus classic triage mine other`, the Layouts section shows `5 mine:` and `6 other:`, and the `Ctrl-a keys` section lists `L`, `5` and `9`.
  - e2e (`crates/moa/tests/cockpit_e2e.rs`), `the_layouts_menu_and_keys_reach_your_own_layouts`:
    - Before or right after the cockpit is up, write `layouts.json` under the test brain's config with two own layouts: `mine` (the `focus` preset's JSON) and `w#'x;"{y}` (the `triage` preset's JSON). Use the file format `{"layouts": {...}}`.
    - `r.key("L")`, then press `6` on the terminal: `r.layout_shows("triage")`, and `r.ok(&["layout","list"])` contains `▸ w#'x;"{y}`.
    - `r.key("5")`: `r.layout_shows("focus")`.
    - `r.key("L")`, then wait until the terminal shows `● mine`, then press Escape.
    - `r.key("7")`: `r.says("no layout on 7")`.
- [ ] **Step 2: Run them and see them fail**
  Run: `nix develop --command cargo nextest run -p moa-tmux -p moa-view -p moa -E 'test(layouts) | test(help_numbers) | test(menu_has_one)'`. Expected: FAIL.
- [ ] **Step 3: Implement** the `menu_items` filter, the help digits, and the snapshot updates (review each diff: the four `Layout: …` menu lines go and one `Layouts…` line comes; binds for `L` and `5`–`9` appear). If the e2e test shows a quoting layer is wrong, fix it in Task 1's `layouts_menu.rs` and update that task's pinned-text test.
- [ ] **Step 4: Run them and see them pass**
  Run: `nix develop --command cargo nextest run -p moa-core -p moa-tmux -p moa-view -p moa` and clippy with `-D warnings`. Expected: all pass.
- [ ] **Step 5: Commit**
  `git commit -m "v1: the menu's Layouts… entry; help numbers your own layouts"` (with the trailer).
