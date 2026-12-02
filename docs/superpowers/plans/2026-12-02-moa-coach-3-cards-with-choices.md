# The task coach, PR 3: cards with choices — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** moa can make a card with several named choices, each with its own actions, tied to a task.
- The user answers with a click, or Tab and then `1`–`9`/`n`, or `moactl suggestion answer ID CHOICE`.
- The answer writes the task's history.

**Architecture:**
- **The suggestion row** gains `task_id`, `choices` and `chosen` (migration 0003), and a new `closed` status.
- **The core** (`moa-core/src/ops/suggestions.rs`) validates choices, keeps one open card per task, and answers a choice through the same path a `yes` runs today. A choice with no actions is carried to moa through the existing yes channel.
- **The grammar** (`moa-proto/src/cli.rs`) pairs each `--do` with the `--choice` before it, by argv position.
- **The console** (`moa-view`) draws one button per choice and answers with keys when a card's button has focus.

**Tech stack:** Rust: moa-core, moa-store (rusqlite and its migrations), moa-proto (clap), moa-view and moa-tui (insta snapshots).

**Spec:** `docs/superpowers/specs/2026-11-30-moa-task-coach-design.md`, section 4 (and the sketch in section 1). PRs 1 and 2 (#122, #123) are merged. This PR's migration is the only one in flight.

## Global Constraints

- **"not now" is always there,** added by moa, never given.
- **A suggestion with no `--choice` is today's suggestion,** with yes, later and no. Nothing existing changes.
- **`--task ID` ties the card to a task.** Answering it writes that task's history: `chose` with the label, or `not_now`.
- **Keys** are 1–9 in order and `n` for not now; clicking works too. `moactl suggestion answer ID CHOICE` takes the label or its number.
- **Actions are validated as they are today,** when the suggestion is made.
- **A choice with no `--do`** works like today's plain yes. The answer, with the choice's label, is carried to moa and starts a turn. The core writes only `chose`.
- **One open coach card per task:**
  - a new card for a task that still has one open closes the old one and writes `ignored`;
  - "not now" on a coach card closes it, writing `not_now`.
- **Commits:**
  - messages start with `v1: ` and end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`;
  - `scripts/verify quick` passes before each commit;
  - cargo runs only through `nix develop --command`.
- **The repo is public MIT:** no machine, employer or account specifics.
- **Out of scope** (PR 4's look block): "a coach card still open at its task's next look is closed as `ignored`".

## Decided here (the plan's calls)

- **The new status:**
  - `SuggestionStatus::Closed` (`"closed"`) is a card closed without a choice.
  - Its `result` is `"not now"` (`CLOSED_NOT_NOW`) or `"ignored"` (`CLOSED_IGNORED`, for a card replaced by a newer one for the same task).
  - On a card **without** a task, "not now" behaves exactly like today's `later`, as the spec says. Only a task card closes.
- **What's refused, at `suggest` time:**
  - `--task` without any `--choice`: refused with `--task needs --choice`.
  - `--choice` without `--task` is allowed. Such a card writes no history.
  - more than 9 choices;
  - a label that is empty after trimming;
  - a label longer than 40 characters;
  - a label that is all digits, or equals `n` or `not now` (ignoring case);
  - two labels the same (ignoring case);
  - top-level actions next to choices;
  - an unknown task: `no task #N`;
  - a task that is done or dropped: `task #N is closed`.
- **History:**
  - A card made with `--task` writes `carded` (detail `#<suggestion id>`) in the same commit.
  - Replacing a card writes `ignored`.
  - Choosing writes `chose` (detail: the label).
  - "not now" writes `not_now`.
- **The order inside `suggest`:** the duplicate check (same text, still open) comes first, and returns the duplicate without closing anything. Then the task's old open or later card is closed.
- **Who may answer:** moa (`Caller::Moa`) may answer only "not now". A labelled choice is the user's word: `only the user chooses on a card`.
- **Answering a choice card with yes, later or no** is refused: `suggestion #N has choices: moactl suggestion answer N CHOICE`.
- **`answer` on a plain card** is refused: `suggestion #N has no choices: answer yes, later or no`.
- **Keys in the console:**
  - `1`–`9` and `n` answer a card **only while one of that card's buttons has focus** (Tab), and the draft is empty.
  - Why: a coach card can stay open for days. Keys that work whenever a card is merely open would swallow every message that starts with `n` or a digit.
  - Tab already lands on the newest visible card's first button, so a choice is "Tab, then 2".
- **Card copy:**
  - The buttons are labelled `1 do that`, `2 help me buy it`, `n not now`.
  - A task card's head is `moa suggests · #ID TITLE`, cut to width.
  - A choice card has no `yes runs:` line. `suggestion ls` lists each choice's actions.
  - Answered cards:
    - `✓ chose do that: TEXT` in the ok tone, with today's `but:` line when an action failed;
    - `· not now: TEXT`, dim;
    - `· replaced: TEXT`, dim, for an ignored card.
- **Choices whose actions don't parse:** when a card is flagged `actions_invalid` (Startup re-checks every choice's actions), its choices that have actions get no button. A dim line says `some choices can't run their actions`. Choices with no actions, and not now, stay.
- **Export to the spike:**
  - `closed` exports as `rejected`, since the spike has no closed status.
  - The choices are dropped, and the top-level actions export as today.

## Review Focus

1. **A card answered twice:** two panels, or a click on a card a newer one just replaced. The second answer is refused with `suggestion #N is already closed` (or `accepted`), and no history row is written twice. Owned by Task 2.
2. **A choice whose second action fails** (its task is already done): the earlier actions stay applied, the row is `accepted` with the failure in `result`, `chose` is still written, and everything is one commit, exactly as a failing `yes` behaves today. Owned by Task 2.
3. **A rollback to an older build that meets `closed`, or meets rows with choices:** the existing unknown-value path loads the row with a default and never writes it back. Export maps `closed` to `rejected`. Owned by Task 1.
4. **Bad labels and a bad layout:**
   - a label that is a number, `n`, `not now`, a duplicate, empty, over 40 characters, or a tenth choice is refused (Task 2);
   - a `--do` before the first `--choice` is refused by the grammar (Task 3).
5. **A 40-column console with long labels:** the buttons wrap between buttons, never cut a label, and never panic. A key pressed on a card that was answered meanwhile sends nothing (`pressed` holds it). Owned by Task 4.

---

### Task 1: The data — choices, task and `closed` on a suggestion

**Files:**
- Create: `crates/moa-store/src/sql/0003_choices.sql`.
- Modify:
  - `crates/moa-store/src/schema.rs` (add the migration, `SCHEMA_VERSION = 3`);
  - `crates/moa-store/src/rows.rs` (`SUGGESTIONS` columns and their read and write);
  - `crates/moa-store/src/snapshot.rs` if its column reads need it;
  - `crates/moa-store/src/compare.rs` (the new columns are v1-only);
  - `crates/moa-store/src/export/tables.rs` (`closed` → `rejected`);
  - `crates/moa-core/src/model.rs`;
  - every `Suggestion { … }` literal in the crates and tests (new fields default empty).
- Test:
  - `crates/moa-store/tests/round_trip.rs`;
  - `crates/moa-store/tests/open.rs` (a v2 database migrates to v3);
  - the export tests next to `export/tables.rs`.

**Interfaces (produces):**
- In `moa_core::model`:
  ```rust
  pub struct Choice { pub label: String, pub actions: Vec<SuggestionAction> }   // Serialize, Deserialize, Clone, PartialEq, Eq, Debug
  // Suggestion gains:
  pub task_id: Option<TaskId>,
  pub choices: Vec<Choice>,        // empty: a plain card
  pub chosen: Option<String>,      // the label answered, once accepted through a choice
  // SuggestionStatus gains Closed => "closed"
  pub const CLOSED_NOT_NOW: &str = "not now";
  pub const CLOSED_IGNORED: &str = "ignored";
  impl Suggestion {
      /// The actions a yes or the chosen choice runs: `actions` for a plain card, the chosen choice's for a choice card.
      pub fn chosen_actions(&self) -> &[SuggestionAction];
  }
  ```
- In SQL (`0003_choices.sql`):
  ```sql
  ALTER TABLE suggestions ADD COLUMN task_id INTEGER REFERENCES tasks(id) ON DELETE SET NULL;
  ALTER TABLE suggestions ADD COLUMN choices TEXT NOT NULL DEFAULT '[]';
  ALTER TABLE suggestions ADD COLUMN chosen TEXT;
  ```
  `choices` is JSON, like `actions`.

- [ ] **Step 1: write the failing tests:**
  - the round trip (proptest or example) carries `task_id`, `choices` and `chosen`;
  - `a_v2_database_opens_as_v3_with_plain_suggestions`: the old rows read with `choices == []`, `task_id == None` and `chosen == None`;
  - `closed_exports_as_rejected_and_drops_choices`;
  - the `suggestion_status_round_trips` macro test covers `closed`.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-store -p moa-core`. Expected: FAIL.
- [ ] **Step 3:** implement. Other crates compile with empty defaults. No behaviour changes yet.
- [ ] **Step 4:** run the same command. Expected: PASS. Then run `scripts/verify quick`.
- [ ] **Step 5:** commit: `v1: a suggestion can carry choices and a task (migration 0003)`.

### Task 2: The core — make, answer and carry choice cards

**Files:**
- Modify:
  - `crates/moa-core/src/op.rs` (`Op::Suggest` gains fields; the new `Op::SuggestionChoose`; its name, `"suggestion.choose"`, joins the write list next to `suggestion.answer`);
  - `crates/moa-core/src/ops/mod.rs` (dispatch);
  - `crates/moa-core/src/ops/suggestions.rs`;
  - `crates/moa-core/src/state.rs` (`yeses()`);
  - `crates/moa-core/src/central/carry.rs` (`yes_text`).
- Test:
  - `crates/moa-core/tests/suggestions.rs`;
  - `crates/moa-core/tests/central_reports.rs` (the carried choice).

**Interfaces:**
- Consumes: Task 1's `Choice`, `Suggestion.{task_id, choices, chosen}`, `SuggestionStatus::Closed`, `CLOSED_*`, `chosen_actions()`, and `ops::tasks::history_row`.
- Produces:
  ```rust
  // Op::Suggest gains (serde default, so old clients still work):
  #[serde(default)] task: Option<i64>,
  #[serde(default)] choices: Vec<ChoiceSpec>,
  pub struct ChoiceSpec { pub label: String, #[serde(default)] pub actions: Vec<String> }  // in op.rs
  #[serde(rename = "suggestion.choose")]
  SuggestionChoose { id: i64, choice: String },
  ```
- **`choice` resolves** as follows:
  - `"1"`–`"9"` pick by position;
  - `"n"` or `"not now"` (ignoring case) is not now;
  - anything else is an exact label match, with a case-insensitive match as the fallback;
  - otherwise it's an error listing the choices: `suggestion #12's choices: 1 do that, 2 help me buy it, n not now`.

- [ ] **Step 1: write the failing tests** in `moa-core/tests/suggestions.rs`:
  - `a_card_with_choices_is_made_and_carded`: the row has its choices, and with `--task` there is a `carded` history row in the same Persist;
  - `choices_are_validated`: each refusal in "Decided here", each with its exact message. An invalid `--do` inside a choice fails the whole suggestion, as today;
  - `a_new_card_for_the_task_replaces_the_open_one`: the old one is `closed`/`ignored` with an `ignored` row, all in one Persist. The same text instead returns `already suggested (#N)` and closes nothing;
  - `choosing_runs_that_choice_only_and_writes_chose`, by number and by label;
  - `not_now_closes_a_task_card_and_is_later_without_a_task`;
  - `a_failing_action_still_records_the_choice` (Review Focus 2);
  - `a_card_answered_twice_is_refused` (Review Focus 1);
  - `only_the_user_chooses`: moa may say not now;
  - `yes_on_a_choice_card_and_choose_on_a_plain_one_are_refused`;
  - `ls_lists_choices_and_their_actions`;
  - `startup_flags_a_choice_action_that_no_longer_parses`.
  - In `central_reports.rs`: `a_choice_with_no_actions_is_carried_with_its_label`. `yeses()` includes it, `yes_text` shows `- #12: TEXT (chose: help me buy it)`, and the commit marks it `told moa`.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-core`. Expected: the new tests FAIL.
- [ ] **Step 3:** implement:
  - **`ops::suggestions::choose(state, tx, caller, now, id, choice, logs) -> Result<Done, OpError>`** runs the chosen choice's actions with the existing `run_action` loop. It sets `status = Accepted`, `chosen = Some(label)`, and `result` the way `yes` sets it: `YES_WAITING` when the choice has no actions.
  - **`yeses()`** tests `chosen_actions().is_empty()` instead of `actions.is_empty()`.
  - **`startup_flags`** checks every choice's actions too.
- [ ] **Step 4:** run the same command. Expected: PASS. Then run `scripts/verify quick`.
- [ ] **Step 5:** commit: `v1: cards with choices in the core: one per task, history, carried to moa`.

### Task 3: The grammar — `suggest --task --choice --do`, `suggestion answer`

**Files:**
- Modify:
  - `crates/moa-proto/src/cli.rs` (`Verb::Suggest`, `SuggestionOp::Answer`, `to_op`, `parse_verb`, and a new `Moactl::from_argv`);
  - `crates/moa/src/main.rs:94` (use `from_argv`).
- Test:
  - `crates/moa-proto/tests/cli.rs`;
  - `crates/moa/tests/ctl.rs` (one end-to-end test).

**Interfaces:**
- Consumes: Task 2's `Op::Suggest { task, choices }`, `ChoiceSpec` and `Op::SuggestionChoose`.
- Produces:
  ```rust
  impl Moactl {
      /// clap's parse, then each --do paired with the --choice before it by argv position
      /// (ArgMatches::indices_of), then `settled()`. Every parse of a Moactl goes through it.
      pub fn from_argv<I, T>(argv: I) -> Result<Moactl, clap::Error>
      where I: IntoIterator<Item = T>, T: Into<std::ffi::OsString> + Clone;
  }
  // Verb::Suggest { text, #[arg(long="do")] actions, #[arg(long)] task: Option<i64>,
  //                 #[arg(long="choice")] choices: Vec<String>, #[arg(skip)] order: Vec<Part> }
  // pub enum Part { Choice(String), Do(String) }: the flags in argv order, filled by from_argv
  // Verb::Suggestion { op, id, choice: Option<String> }, with SuggestionOp::Answer
  ```
- **What `to_op` does with `--choice`:**
  - A `--do` before the first `--choice` is refused: `a --do before the first --choice belongs to no choice`.
  - `choices` non-empty with `order` empty (a parse that skipped `from_argv`) is an internal error, never a silent drop.
  - `suggestion answer` without both an ID and a CHOICE gives `moactl suggestion answer ID CHOICE`.

- [ ] **Step 1: write the failing tests:**
  - `suggest_pairs_each_do_with_its_choice`, with three choices where the middle one has no `--do`;
  - `a_do_before_the_first_choice_is_refused`;
  - `plain_suggest_is_unchanged`;
  - `suggestion_answer_takes_a_label_or_a_number`;
  - `a_suggestion_action_and_a_console_command_pair_choices_too` (through `parse_action` and `parse_command`);
  - in `ctl.rs`, `a_choice_card_from_moactl_to_history`: `moactl suggest … --task N --choice … --do …`, then `moactl suggestion answer ID 1`, then `moactl task show N` shows `carded` and `chose`. Use a /tmp root and `MOA_ROOT`, as the file already does.
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-proto -p moa`. Expected: the new tests FAIL.
- [ ] **Step 3:** implement. Add a help line on `Suggest`: `Propose something. Each --do is an action of yes, or of the --choice before it; "not now" is added.`
- [ ] **Step 4:** run the same command. Expected: PASS. Then run `scripts/verify quick`.
- [ ] **Step 5:** commit: `v1: moactl suggest --task --choice, and suggestion answer`.

### Task 4: The console — choice buttons and keys

**Files:**
- Modify:
  - `crates/moa-view/src/views/console.rs` (`suggestion()`, `suggestion_answer()`, a `choice_line(id, key)` that sends `/suggestion answer ID KEY`);
  - `crates/moa-view/src/panel/console_keys.rs` (the keys);
  - `crates/moa-view/src/fixture.rs` (a task card with three choices, one answered card, one closed card).
- Test:
  - `crates/moa-view/tests/console.rs`;
  - `crates/moa-view/tests/console_keys.rs`;
  - their snapshots;
  - the `moa-tui` render snapshots, if the fixture shows in them.

**Interfaces:**
- Consumes: Task 1's fields and `CLOSED_*`. The command the buttons send is the one Task 3 parses: `/suggestion answer ID KEY`, where KEY is `1`–`9` or `n`.

- [ ] **Step 1: write the failing tests:**
  - `a_choice_card_draws_a_button_per_choice_and_not_now`, at 80 columns: the head `moa suggests · #ID TITLE`, then `1 do that`, `2 help me buy it`, `3 something else in this project` and `n not now`;
  - `answered_choice_cards_read_chose_not_now_and_replaced`;
  - `a_flagged_choice_card_offers_only_what_can_run`;
  - `long_labels_wrap_between_buttons_at_40_columns` (Review Focus 5);
  - in `console_keys.rs`:
    - `tab_then_a_digit_answers_the_focused_card`;
    - `n_with_a_card_focused_is_not_now`;
    - `a_digit_without_focus_is_typed`;
    - `a_key_on_a_pressed_card_sends_nothing`;
    - `a_click_on_a_choice_sends_its_line` (its reply makes no extra card, as `pressed` does for yes today).
- [ ] **Step 2:** run `nix develop --command cargo nextest run -p moa-view`. Expected: the new tests FAIL.
- [ ] **Step 3:** implement:
  - **The keys** are checked before the draft takes the key. They apply only when the draft is empty and the focused button's command is a `/suggestion answer ID …` line. They then send `/suggestion answer ID <key>` through `press`.
  - **`suggestion_answer()`** recognises the new line, so `pressed` covers it.
- [ ] **Step 4:** run the same command. Accept the moa-view and moa-tui snapshots after reading each diff. Expected: PASS. Then run `scripts/verify quick`.
- [ ] **Step 5:** commit: `v1: choice cards in the console: a button per choice, Tab then 1–9 or n`.
