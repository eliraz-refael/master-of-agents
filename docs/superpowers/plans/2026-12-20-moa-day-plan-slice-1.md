# The Day's Plan, Slice 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** when the user first shows up, moa's agent drafts the day (up to three lines, three spares, one parked offer); the `plan` panel shows that a draft is ready; `Ctrl-a y` opens a popup where one Enter starts the day (marking the chosen tasks for today), digits swap lines and `a` adds the parked offer as a 20-minute step; the panel then shows the day, not the pile.

**Architecture:**
- **The record** is a new table, `day_plans`, one row per local day, with the draft and what was accepted kept as JSON (the precedent: a suggestion's `actions`). It reaches the views on a new topic, `day`, whose one row (`today`) says which state today is in: the core works that out (`moa_core::day::row`), the views never guess.
- **The ops:** `plan.draft` and `plan.show` for moa's agent (`moactl plan draft|show`); `plan.accept`, `plan.none` and `plan.ask` for the user's keys (`/plan` is `plan.ask`). Accepting runs the existing `task set` / `task add` ops in its transaction, as a card's yes runs its actions.
- **Drafting** is the turn under way that the day's opening or `plan.ask` started (`Moa::drafting`). The `day` topic is compared and republished at the end of every input, as `terms` is, so midnight and a turn's start and end reach the views without a commit.
- **The views:** a new popup view, `View::Day` (`moa panel day --once`), owns its swaps until Enter. The `plan` and `today` panels get two faces: the day (default, drawn by a rewritten `views/today.rs`) and the big picture (`views/plan.rs`, unchanged); `Tab` flips.

**Tech Stack:** Rust, SQLite (`rusqlite_migration`), serde JSON, ratatui, clap, insta snapshots, proptest, nextest; real-tmux e2e in `crates/moa/tests` with `stub-acp` as moa's agent.

**Spec:** `docs/superpowers/specs/2026-12-18-moa-day-plan-design.md` (sections 1, 2 and 3, without the status bar segment, the `week:` line and the `Yesterday:` line).

## Global Constraints

- **Limits** (the draft's, not the store's): at most 3 lines, 3 spares and 1 parked offer; a reason and a first step are 1 to 80 characters, trimmed. `moactl task set --today` still marks any number of tasks.
- **Only the user accepts** (`plan.accept`, `plan.none`); **only moa drafts** (`plan.draft`). After acceptance (or "no plan today"), a draft in a turn the user didn't start is refused; one in a turn they started (`Source::You`: their prompt, or `/plan`) becomes a change the user accepts, and the accepted plan stays in force.
- **The record holds what later slices read:** the draft as drafted, the lines as accepted, the offer and whether it was added. The week line will be a table of its own: nothing here reserves room for it.
- **Answers, verbatim** (`{id}` a task id, `{status}` its status word):
  - `only moa drafts the day's plan` · `only the user decides today's plan` · `only the user asks moa for today's plan`
  - `a plan has at most 3 lines` · `a plan has at most 3 spares` · `a plan has at most one parked offer`
  - `no task #{id}` · `task #{id} is {status}; a plan holds open tasks` · `task #{id} needs a reason` · `a reason is at most 80 characters` · `task #{id} is in the plan twice`
  - `today's plan is set; moa changes it only when the user asks` · `the user said no plan today; moa drafts one only when the user asks`
  - a draft saved: `today's draft is ready: {summary}`, or after acceptance `a change to today's plan is ready: {summary}`. `{summary}` is `1 line`/`{n} lines`, then `, 1 spare`/`, {k} spares` when k > 0, then `, a parked offer` when kept; then, when the offer was dropped, `; the parked offer was dropped: {why}`, `{why}` one of `it needs a first step`, `its first step is over 80 characters`, `task #{id} is a step`, `task #{id} has no project`, `task #{id} hasn't stalled`, `task #{id} was offered yesterday and not added`.
  - `that plan was for another day; look again` · `there's no plan for today yet` · `moa changed the plan while it was open; look again` · `task #{id} isn't in moa's draft` · `this plan has no parked offer`
  - accepted: `today's plan is set: 1 line`/`{n} lines`, then ` and a parked thing` when the offer's step exists; a sub-op that failed adds `; but {failures}` as a card's yes does.
  - `no plan today` · `today's plan is set; take a line off in the plan panel with o`
  - `/plan`'s prompt, as the user's own: `Please draft today's plan.` · `/plan takes nothing after it`
- **Words the user sees, verbatim** (tone in brackets; nothing is ever `Fail`, `P0` or `Late`, so nothing is red; nothing counts days or lists what wasn't done):
  - panel title: `☀ today · Fri 18 Dec` (`%a %d %b`), then ` · {done}/{n}` while a plan is accepted (`{n}` is every driven line, those behind `+{N} more` included, plus the parked line; `{done}` is the ticked ones); the big-picture face keeps `◷ big picture`.
  - panel states: `moa is drafting your day…` [Dim]; `☀ moa drafted your day` [Ok, bold] then `⏎ or p opens it` [Dim]; `no plan yet` [Text] then `⏎ asks moa for one` [Dim]; `no plan today` [Dim]; after the lines, `☀ moa has a change ready` [Ok, bold] then `⏎ or p opens it` [Dim]; an accepted plan with nothing on it: `nothing on today's plan` [Dim].
  - panel lines: `✓ ` done or dropped [Dim], `▸ ` its session needs you [glyph Warn], `◦ ` otherwise, then the title [Text]; under it, indented two, `{session} · {word}` or `{project}` [Dim]. Words: waiting `needs you`, question `asks you something`, failed `stopped`, done `finished`, working `working`, quiet `quiet`, idle `idle`. Then `+{N} more` and `parked {N}` [Dim].
  - panel answers: `no live session for {project} · n opens one`, or `no live session for this task`.
  - panel hints: day face `⏎ go · d done · o off today · p plan · n/N new · tab big picture`; big-picture face: the plan hint as it is, plus ` · tab today`; the picture's Today tab `1-6/tab · ⏎ go · d done · o off today · p plan · n/N new · q quit`.
  - popup: `moa's draft:` / `today:` / `moa's change:` [Head, bold]; ` {n} {title}` then the reason [Dim]; a closed or missing line ` ✓ {title or #id}` [Dim]; a dropped slot ` {n} —` [Dim]; `Room for one parked thing?`; `   {project}: 20 min, {step}` with chip `a add`, or `   ✓ {project}: 20 min, {step}` with chip `a take off`; `moa is drafting your day…`; `moa hasn't drafted today's plan yet.`; `You said no plan today.`; `moa redrafted the plan; your swaps were dropped` [Warn].
  - popup hint: `↵ start the day` (a draft) or `↵ apply` (accepted), then ` · 1-3 swap`, ` · a parked` when there is an offer, ` · n no plan today` when not accepted, then ` · esc later` (a draft) or ` · esc close`; with no draft or none today `↵ ask moa for one · esc close`; drafting, waiting for an answer, or no row: `esc close`.
  - toast: `moa drafted your day`, ending ` · Ctrl-a y` instead of ` · Ctrl-a i`.
- **Hard project rules:**
  - Cargo only via `nix develop --command …`. Tests write under /tmp only.
  - Never touch the live tmux servers (`-L moa`, `-L moa-work`), anything under `~/.local/*/moa*` or `~/.config/moa`. Never run the real `claude` or the real adapter (`stub-acp` stands in).
  - Never modify `spike/`. No blanket `cargo insta accept`: read each changed snapshot, then accept it.
  - Public MIT repo: no machine, employer or account specifics; made-up names only (Harbor site, Kiln data, Tidepool shop).
  - Reuse before writing: search for an existing helper first. A duplicated logic block is an Important review finding.
  - Log lines hold ids and fixed sentences only: never a title, a reason, a step or a path.
  - Additive migrations only; `SCHEMA_VERSION` rises by one, to 5; export rules follow `workspaces`.
  - Every new view state fits any width and height and never panics: the `never_panic` property tests generate `day` rows.
  - The popup never opens by itself. A key already taken is never reused: `y` is free after `Ctrl-a`; `o`, `p` and `Tab` are free in the plan and today panels.
  - Commit messages in the repo's style (`v1: …`), each ending with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

1. **The local day changes while a draft or the popup is open:** after midnight the row says the new day with no draft (the panel says `no plan yet`), an Enter carrying yesterday's day is refused with nothing changed, and yesterday's record stays as it was. Pinned in Tasks 2, 4 and 5.
2. **A task in a draft is closed, or gone, before Enter:** it is skipped (never marked for today), the rest are accepted, the record keeps the lines as accepted, and the popup and panel show it ticked. A task moved to another project is accepted as any other. Pinned in Tasks 4, 5 and 6.
3. **moa drafts again while the popup holds unsent swaps, or two terminals press Enter:** the popup drops its swaps and says so; an Enter on the old draft is refused (`moa changed the plan…`) and changes nothing; two Enters on the same draft both succeed, the last one's lines are today's and nothing else is marked. Pinned in Tasks 4 and 5.
4. **More than three tasks marked for today by hand, or a brain with no tasks:** the panel shows three lines and `+N more`, never a wall; with no tasks there is no `parked` line, `/plan` still goes, and an empty draft can be accepted. Pinned in Tasks 4 and 6.
5. **A restart or upgrade between draft and Enter, and a popup that reconnects:** the draft and its `at` survive a restart, Enter after it is accepted, and a popup whose data is replaced by the same row keeps its swaps. Pinned in Tasks 1, 4 and 5.

---

### Task 1: The record (`day_plans`)

**Files:**
- Create: `crates/moa-store/src/sql/0005_day_plans.sql`
- Modify: `crates/moa-store/src/schema.rs` (the migration, `SCHEMA_VERSION = 5`), `rows.rs` (columns, reader, `write` arm), `snapshot.rs` (`load_snapshot`, the `Snapshot` literal), `export/mod.rs` (`NOT_EXPORTED`, now 16)
- Modify: `crates/moa-core/src/model.rs`, `change.rs`, `state.rs`
- Test: `crates/moa-store/tests/open.rs`, `snapshot.rs`, `round_trip.rs`; unit tests in `model.rs`

Follow `workspaces` end to end, but key the row by its day as `nags` keys by its dates (`canonical_date`, `unusable`).

**Interfaces:**
- Produces:
  - SQL, one statement: `CREATE TABLE day_plans (day TEXT PRIMARY KEY, status TEXT NOT NULL, draft TEXT, accepted TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL) STRICT;`
  - In `model.rs`, all with `Clone, PartialEq, Eq, Debug, Serialize, Deserialize`:
    - `str_enum!(PlanStatus, …, "plan status", { Draft => "draft", Accepted => "accepted", NoneToday => "none_today" })`
    - `pub struct PlanLine { pub task: TaskId, pub reason: String }`
    - `pub struct Offer { pub task: TaskId, pub step: String }`
    - `pub struct Draft { pub lines: Vec<PlanLine>, #[serde(default)] pub spares: Vec<PlanLine>, #[serde(default)] pub offer: Option<Offer>, pub at: UtcMs }`
    - `pub struct Accepted { pub drafted: Draft, pub lines: Vec<TaskId>, pub offer_added: bool, #[serde(default)] pub step: Option<TaskId>, pub at: UtcMs }`: `drafted` is the draft as it stood when accepted; `lines` the user's, in order.
    - `pub struct DayPlan { pub day: Date, pub status: PlanStatus, pub draft: Option<Draft>, pub accepted: Option<Accepted>, pub created_at: UtcMs, pub updated_at: UtcMs }`: `draft` is the newest draft not yet accepted (with status `accepted`, a change).
  - `Change::DayPlan(DayPlan)`: topics `&[]` for now (Task 2 makes it `&[Topic::Day]`); row `("day_plans", day.to_string())`.
  - `Snapshot.day_plans: Vec<DayPlan>` (by day), `State.day_plans: BTreeMap<Date, DayPlan>` (`pub(crate)`), `pub fn day_plan(&self, day: Date) -> Option<&DayPlan>`.
  - Loading: an unknown `status` loads as `draft` (note `status isn't a known one; loaded as draft`); a `draft` or `accepted` that doesn't decode loads as `None` (notes `draft isn't a draft; loaded as none`, `accepted isn't an accepted plan; loaded as none`); a `day` that isn't a canonical date skips the row with an `unusable` note.
  - `("day_plans", "all", "day plans are not exported")` in `NOT_EXPORTED`.

- [ ] **Step 1: Write the failing tests**
  - `open.rs`: `day_plans` in `new_db_is_at_the_current_version_with_every_table`'s sorted list; every version pin (`a_v2_database_opens_as_v4_with_plain_suggestions`, `a_version_3_db_gains_workspaces`, renamed to say v5) becomes 5; new `a_version_4_db_gains_day_plans`, modelled on the v3 one.
  - `snapshot.rs`: `a_day_plan_round_trips` (a draft with lines, spares and an offer; an accepted plan with a change waiting and a step; a `none_today` one with no draft); `an_unknown_plan_status_loads_as_draft_with_a_note`; `a_draft_that_isnt_json_loads_as_none_with_a_note`; `a_day_plan_with_a_bad_day_is_skipped_with_a_note`; a day plan in `one_of_each`, so `every_change_round_trips` covers it.
  - `round_trip.rs`: `day_plans_are_not_exported`, beside `workspaces_are_not_exported`.
  - `model.rs`: `a_day_plan_survives_json` (the day as `"2026-12-18"`); `a_draft_without_spares_or_offer_decodes`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-store -p moa-core -E 'test(day_plan) | test(version) | test(every_change) | test(exported) | test(draft)'`. Expected: compile errors.
- [ ] **Step 3: Implement** the migration, model, change, state and store pieces above.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-store -p moa-core` and `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`. Expected: all pass.
- [ ] **Step 5: Commit.** `git commit -m "v1: a record for each day's plan"` (with the trailer).

### Task 2: The day's state, published (`day` topic)

**Files:**
- Create: `crates/moa-core/src/day.rs`, registered in `lib.rs`
- Modify: `crates/moa-core/src/publish.rs` (`Topic::Day`, `ALL`, `build`), `change.rs` (`Change::DayPlan` topics), `core.rs` (end of `handle`), `central/mod.rs` (`Moa::drafting`, set in `prompt`)
- Test: new `crates/moa-core/tests/day.rs`; the protocol schema snapshot (`crates/moa-proto/tests/snapshots/schema__protocol_schema.snap`, one topic)

**Interfaces:**
- Consumes: Task 1's `DayPlan`, `PlanStatus`, `Draft`, `State::day_plan`.
- Produces, in `moa_core::day`:
  - `pub const MAX_LINES: usize = 3; pub const MAX_SPARES: usize = 3; pub const MAX_TEXT: usize = 80;` and `pub const ROW_KEY: &str = "today";`
  - `#[serde(rename_all = "snake_case")] pub enum DayState { Drafting, Ready, Accepted, NoneToday, NoDraft }` (`Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize`).
  - `pub struct DayRow { pub day: Date, pub state: DayState, #[serde(default)] pub change: bool, #[serde(default)] pub plan: Option<DayPlan> }` (`Clone, PartialEq, Eq, Debug, Serialize, Deserialize`).
  - `pub fn today(state: &State) -> Date`: `time::local_day(state.now, &state.tz)`.
  - `pub fn base(plan: &DayPlan) -> Option<&Draft>`: the draft the popup shows and Enter answers: `plan.draft`, else `plan.accepted`'s `drafted`.
  - `pub fn drafting(state: &State) -> bool`: `Moa::drafting` names the prompt that is pending, or the live turn (`exited` none).
  - `pub fn row(state: &State) -> DayRow`, the first that holds of: status `accepted` → `Accepted`, `change` = a draft waits; status `draft` with a draft → `Ready`; `drafting` → `Drafting`; status `none_today` → `NoneToday`; else `NoDraft`. `plan` is today's record, if any.
- Produces elsewhere: `Topic::Day` (wire word `day`), whose `build` is the one row `ROW_KEY` → `row(self)`, keyed as every row is; `Change::DayPlan` → `&[Topic::Day]`; `pub drafting: Option<u64>` on `Moa`, documented as "the prompt that drafts today's plan: the day's opening, or `plan.ask`'s". `prompt()` sets it to `p.prompt` when `carried.opens`.
- In `handle`, beside the `terms` line: `fx.extend(state.publish_changed(Topic::Day).map(|m| Effect::Publish(Publish::Model(m))))`. The backup timer already fires at the start of each day, so midnight republishes.

- [ ] **Step 1: Write the failing tests** (`tests/day.rs`; a helper `fn day_row(fx: &[Effect]) -> Option<DayRow>` reads the newest published `day` row; records go in through the snapshot):
  - `with_no_record_the_day_is_no_draft`: the start publishes `{day: <today>, state: no_draft, change: false, plan: null}`.
  - `a_draft_is_ready_and_an_accepted_plan_says_whether_a_change_waits`.
  - `drafting_wins_over_none_today_but_not_over_a_draft`.
  - `yesterdays_record_isnt_today`: a record dated yesterday → `no_draft`, `plan` null.
  - `the_opening_turn_is_drafting_until_it_ends` (a `common::world::World::build` whose day isn't opened: the attach and `play` publish `drafting`; `end_turn` publishes `no_draft`).
  - `a_turn_that_doesnt_open_the_day_isnt_drafting` (an opened day; the user's prompt).
  - `midnight_publishes_the_new_days_row` (Review Focus 1): an accepted record today; `Input::Timer(TimerKey::Backup)` at the next day's start → `{day: tomorrow, state: no_draft}`; today's record is untouched in the state.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'test(day)'`. Expected: compile errors.
- [ ] **Step 3: Implement.** Read the schema snapshot's diff (one topic word), then accept it.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-core -p moa-proto`, clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: the core publishes where today's plan stands"`.

### Task 3: moa drafts the day (`plan.draft`, `plan.show`, the toast, the instructions)

**Files:**
- Create: `crates/moa-core/src/ops/day.rs`, registered in `ops/mod.rs` (both ops in `run`)
- Modify: `crates/moa-core/src/op.rs` (`Op::PlanDraft`, `Op::PlanShow`, the specs, `METHODS`, `writes()`, `method()`), `day.rs` (the rules below)
- Modify: `crates/moa-core/src/tmux/toast.rs` (keys per headline, the draft-ready toast)
- Modify: `crates/moa-proto/src/cli.rs` (`Verb::Plan`, `PlanOp`, `VERB_NAMES`, `name()`, `to_op`, `PLAN_USAGE`)
- Modify: `crates/moa-core/src/central/constitution.md`, `central/opening.rs` (`OPENING`)
- Test: `crates/moa-core/tests/day.rs`, `tmux_toast.rs`, `central_opening.rs` (its `OPENING` copy), `central_launch.rs`; `crates/moa-proto/tests/cli.rs`; the protocol schema snapshot

**Interfaces:**
- Consumes: Task 1's model; Task 2's `day::{today, row, MAX_*}`.
- Produces:
  - In `op.rs` (`Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize`, schema as `ChoiceSpec`): `pub struct PlanLineSpec { pub task: i64, pub reason: String }`, `pub struct OfferSpec { pub task: i64, pub step: String }`.
  - `#[serde(rename = "plan.draft")] PlanDraft { #[serde(default)] lines: Vec<PlanLineSpec>, #[serde(default)] spares: Vec<PlanLineSpec>, #[serde(default)] offer: Option<OfferSpec> }` (writes) and `#[serde(rename = "plan.show")] PlanShow(NoParams)` (reads).
  - `pub(crate) fn draft(state: &mut State, tx: &mut Tx, caller: &Caller, now: &Now, lines: Vec<PlanLineSpec>, spares: Vec<PlanLineSpec>, offer: Option<OfferSpec>) -> Result<Done, OpError>` and `pub(crate) fn show(state: &State) -> Result<Done, OpError>` in `ops/day.rs`.
  - In `day.rs`: `pub(crate) fn user_started(state: &State) -> bool` (the live turn's `source` is `Source::You`); `pub(crate) fn declined_yesterday(state: &State, today: Date) -> Option<TaskId>` (yesterday's offer when the user didn't add it: with an accepted plan, `drafted`'s offer when `offer_added` is false and none when it is true; with no accepted plan, its draft's offer); `pub(crate) fn offer_dropped(state: &State, now: &Now, today: Date, offer: &OfferSpec) -> Option<String>` (the `{why}`, in the order the Global Constraints list them; stalled is `stalled::stalled_days(task, state.last_movement(task), now).is_some()`; the task's existence and openness were checked before it).
  - In `toast.rs`: `pub const INBOX_KEY: &str = "Ctrl-a i"; pub const DAY_KEY: &str = "Ctrl-a y";` `pub fn toast_line_with(headline: &str, key: &str, width: u16) -> String`; `toast_line(h, w)` stays, as `toast_line_with(h, INBOX_KEY, w)`. `Toasts.pending` holds `(String, &'static str)`; `push` adds the inbox's key; merged toasts name a key only when all share it, else the inbox's. A new `day_told: Option<Date>`: when `row` is `Ready` and `day_told` isn't today, `moa drafted your day` is due with `DAY_KEY` and `day_told` becomes today. The first run after a start sets it without toasting, as the other marks.
  - `moactl plan draft [--line ID:REASON]… [--spare ID:REASON]… [--offer ID:STEP]` and `moactl plan show`. `ID:TEXT` splits at the first `:`; the id may start with `#`; anything else, or flags with `show`, is `PLAN_USAGE` = `moactl plan draft [--line ID:REASON]… [--spare ID:REASON]… [--offer ID:STEP] | plan show`. Two `--offer` give `a plan has at most one parked offer`.

**What `draft` does, in order; nothing is saved until the end:**
1. `Caller::Moa` only.
2. The counts, then each line, spare and the offer's task: there and open; each reason trimmed, 1 to 80 characters; no task twice across all three.
3. Today's record `accepted` or `none_today` and not `user_started` → its refusal.
4. The offer: `offer_dropped` → dropped, the rest kept.
5. `Draft { at: now.wall, … }` (texts trimmed). A record of today's: `draft` replaced, status `draft` unless it is `accepted`, `updated_at` now; none: a new `draft` record. One commit; the answer's data is `{"plan": <the record>, "dropped": <why or null>}`.

**`show`:** its text's first line is `today, {Fri 18 Dec}: {word}`, `{word}` one of `moa is drafting`, `moa's draft`, `accepted`, `accepted; a change waits`, `no plan today`, `no plan yet`; then one line per entry: `{n} #{id} {title} · {reason}`, `spare #{id} {title} · {reason}`, `parked #{id} {title}: {step}` (` (added)` once added), the accepted lines first and a waiting change after a `change:` line. Its data is the `DayRow`.

**The instructions:**
- `constitution.md`: `- Today's list: \`moactl task set ID --today\`.` becomes `- Today's plan: see "The day's plan".`; the clause `in the morning, today's 1 to 3 as one suggestion (…), by priority, due date and what blocks others;` goes; `then today's 1 to 3 as one suggestion, or today's list if it's set.` becomes `then draft the day's plan unless today's is set (see "The day's plan").`; and a new section before "How to talk":
  ```
  ## The day's plan

  When the day opens, or the user asks (`/plan`), draft today's plan in one call:
  `moactl plan draft --line ID:REASON… --spare ID:REASON… --offer ID:STEP`.

  - Up to 3 lines, from what is moving: sessions waiting on the user, tasks that moved
    yesterday, yesterday's unfinished lines, what's due today. Up to 3 spares to swap in.
  - A reason is a few words ("Harbor site is waiting on you"), never a reproach.
  - At most one parked offer: a stalled task of the user's, shrunk to a first step of about
    20 minutes ("pick the domain"). Not the one they declined yesterday.
  - Only the user accepts. Once today's is set, change it only when they ask ("swap line 2
    for Tidepool"): draft again, and they accept the change. `moactl plan show` shows it.
  - Never mark tasks `--today` for a plan: accepting does.
  ```
- `OPENING`'s second sentence ends `…(see "How to talk" in your instructions), and draft today's plan (see "The day's plan").`
- The embedded constitution's cap in `the_embedded_constitution_is_short_and_anonymous` goes from 12_288 to 13_312 (it has 73 bytes left today).

- [ ] **Step 1: Write the failing tests**
  - `tests/day.rs`, on a snapshot with projects Harbor site, Kiln data and Tidepool shop and these tasks (`fn tasks(today: Date) -> Vec<Task>`, moved today unless said): #1 Lawyers page (Harbor), #2 Check the import (Kiln, active), #3 Try the new popup (Harbor), #4 Pick the domain (Tidepool, moved 10 days ago), #5 Write the menu (Tidepool, 10 days ago), #6 Send the invoice (done), #7 Wait for the printer (waiting, 10 days ago), #8 Renew the domain (no project, 10 days ago), #9 Call the registrar (a step of #4, 10 days ago). moa's calls carry `CallerInfo { moa_session: Some("moa"), .. }`.
    - `a_draft_from_moa_is_saved_and_ready`: lines 1, 2, 3; spare 5; offer 4 → one `Change::DayPlan` (status `draft`, texts trimmed, `at` now); the answer `today's draft is ready: 3 lines, 1 spare, a parked offer`; the row `ready`.
    - `only_moa_drafts` (a plain caller and a session caller).
    - `a_draft_is_refused_whole`: 4 lines; 4 spares; task 99; task 6 (`task #6 is done; a plan holds open tasks`); an empty and an 81-character reason; task 1 as a line and a spare; task 4 as a line and the offer. Each with its sentence, and nothing committed.
    - `a_new_draft_replaces_the_days_earlier_one`.
    - `an_offer_that_isnt_parked_is_dropped_and_the_rest_kept`: offer 1 (moved today), 7 (waiting), 8 (no project), 9 (a step), 4 with an empty step → each answer ends with its `{why}`, the draft is saved without an offer.
    - `an_offer_declined_yesterday_is_dropped`: yesterday's record accepted with offer 4 not added → offer 4 dropped, offer 5 kept; yesterday's offer added → offer 4 kept; yesterday's draft never accepted, offering 4 → dropped.
    - `after_acceptance_an_automatic_turns_draft_is_refused`: an accepted record, and moa drafting in a wake-up's turn (`World::wake`) → `today's plan is set; moa changes it only when the user asks`, the record unchanged. The same in a turn the user started (`World`'s prompt from the user) → saved as a change: status still `accepted`, row `accepted` with `change: true`, answer `a change to today's plan is ready: …`.
    - `none_today_refuses_an_automatic_draft_and_takes_one_the_user_asked_for`.
    - `plan_show_says_where_the_day_stands` (no record, a draft with an offer, accepted with a change).
  - `tmux_toast.rs`: `a_ready_draft_toasts_once_naming_the_day_key` (users attached: the toast is `toast_line_with("moa drafted your day", DAY_KEY, w)`; a second draft that day doesn't toast; a draft the next day does); `a_draft_ready_at_the_start_doesnt_toast`; `a_day_toast_merged_with_another_names_the_inbox` (`2 things need you` with ` · Ctrl-a i`). The existing toast tests pass unchanged.
  - `central_launch.rs`: `the_constitution_drafts_the_day`: it holds `## The day's plan` and `moactl plan draft`, and neither `1 to 3` nor `task set 12 --today`; the cap test at 13_312.
  - `cli.rs`: `plan_draft_parses` (`--line 12:Harbor site is waiting on you --line '#7:a: b' --spare 4:due Friday --offer 9:pick the domain` → the specs, the second reason `a: b`); `plan_show_parses`; `plan_draft_refuses_bad_forms` (`--line 12`, `--line x:y`, two `--offer`, `show --line 1:x`).
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -p moa-proto -E 'test(day) | test(toast) | test(constitution) | test(plan) | test(opening)'`. Expected: compile errors.
- [ ] **Step 3: Implement.** Accept the schema snapshot's two new methods after reading its diff.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-core -p moa-proto -p moa`, clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: moa drafts the day with moactl plan draft"`.

### Task 4: The user starts the day (`plan.accept`, `plan.none`, `/plan`)

**Files:**
- Modify: `crates/moa-core/src/op.rs` (`Op::PlanAccept`, `Op::PlanNone`, `Op::PlanAsk`, `METHODS`, `writes()` true for all three, `method()`), `ops/day.rs`, `ops/mod.rs`, `core.rs` (the `PlanAsk` arm, beside `ConsolePrompt`'s), `console.rs` (`COMMANDS`, `parse`, the module doc)
- Test: `crates/moa-core/tests/day.rs`, `tests/console.rs`; the protocol schema snapshot; any console help or palette snapshot that lists the commands

**Interfaces:**
- Consumes: Tasks 1 to 3; `tasks::set` and `tasks::add` as ops run inside this transaction (as `suggestions::ran` runs a yes's actions); `central::send`, `Waiter`, `Source::You`.
- Produces:
  - `#[serde(rename = "plan.accept")] PlanAccept { day: String, seen: i64, #[serde(default)] lines: Vec<i64>, #[serde(default)] offer: bool }`: `day` is `YYYY-MM-DD` (read with `time::parse_date`), `seen` the `at` of the draft the popup showed (`day::base`).
  - `#[serde(rename = "plan.none")] PlanNone { day: String }` and `#[serde(rename = "plan.ask")] PlanAsk(NoParams)`.
  - `pub(crate) fn accept(state: &mut State, tx: &mut Tx, caller: &Caller, now: &Now, day: &str, seen: i64, lines: &[i64], offer: bool) -> Result<Done, OpError>`, `pub(crate) fn none(state: &mut State, tx: &mut Tx, caller: &Caller, now: &Now, day: &str) -> Result<Done, OpError>` and `pub(crate) fn ask(state: &mut State, now: &Now, conn: ConnId, req: ReqId, caller: &Caller) -> Vec<Effect>` in `ops/day.rs`.
  - `pub const PLAN_ASK: &str = "Please draft today's plan.";` in `day.rs`.
  - `shown("plan", "moa drafts today's plan")` right after `brief` in `COMMANDS`; `/plan` parses to `Op::PlanAsk(NoParams)`, and takes nothing after it (the `help`/`new`/`stop` arm).

**What `accept` does.** Every check first, in this order: not `Caller::Moa`; `day` is today; today's record has a `base`; `base.at.0 == seen`; at most 3 lines, none twice, each among `base`'s lines and spares; `offer` only with `base.offer`. Then, never returning `Err` once something is committed:
1. Each line whose task is there, open and not yet marked: `task set ID --today`. A closed or missing one is skipped.
2. Each task of the previous accepted lines that is no longer a line, open and marked today: `task set ID --not-today`.
3. The offer: the previous `step` when it is there, open and under the same task (marked today if it isn't); else, when the offer's task is open and in a project, `task add <its project> <step> --under ID --today`, the new id read from the answer's data. Without the offer, a previous step that is open and marked today gets `--not-today` and stays an ordinary step.
4. The record: status `accepted`, `accepted = Accepted { drafted: base, lines: as given, offer_added: offer, step, at: now.wall }`, `draft` none; one `Change::DayPlan`. The answer as the Global Constraints say; its data the new `DayRow`.

**`none`:** not moa; today; refused while `accepted`; else status `none_today` (a draft stays as it was, for tomorrow's rotation). **`ask`:** moa is refused; otherwise `central::send(state, now, Source::You, PLAN_ASK.into(), Some(Waiter { conn, req, wait: false }))`, and when that took the prompt (`state.central.prompts` moved), `state.central.drafting = Some(state.central.prompts)`.

- [ ] **Step 1: Write the failing tests** (`tests/day.rs`, on Task 3's tasks, with a draft of lines 1, 2, 3, spares 5, offer 4 loaded through the snapshot unless said; `seen` its `at`):
  - `accept_marks_the_lines_in_order_and_records_them`: lines 1, 3 → tasks 1 and 3 marked today, 2 not; record `accepted`, `lines [1, 3]`, `drafted` the draft, `draft` none; the row `accepted`; the answer `today's plan is set: 2 lines`.
  - `accept_with_the_offer_adds_a_step_marked_today`: a task under 4 titled with the step, in Tidepool shop, marked today, a `broke_down` history row on 4; `step` its id; answer ends ` and a parked thing`.
  - `a_swapped_in_spare_is_accepted`: lines 1, 5, 3.
  - `only_the_user_decides` (moa's `plan.accept` and `plan.none`), `another_day_is_refused` (Review Focus 1), `a_stale_draft_is_refused` (`seen` off by one; Review Focus 3), `a_line_moa_didnt_draft_is_refused`, `no_offer_to_add_is_refused`; each changes nothing.
  - `a_task_closed_or_gone_before_enter_is_skipped` (Review Focus 2): task 2 closed and task 3 missing from the snapshot, lines 1, 2, 3 → only 1 marked; record `lines [1, 2, 3]`; task 1 moved to Kiln data first is still accepted.
  - `reapplying_swaps_the_marks_and_reuses_the_step`: accepted with offer; a second accept with lines 1, 5 and the offer → 3 unmarked, 5 marked, no second step.
  - `taking_the_offer_off_leaves_an_ordinary_step`: the step stays open, unmarked, under 4.
  - `a_change_is_accepted_like_a_draft`: accepted, then a change in a user's turn; accept with the change's `at` → `drafted` is the change, `draft` none.
  - `two_enters_on_one_draft_the_last_wins` (Review Focus 3): connections 1 and 2, the same `seen`; both `Ok`; marks are exactly the second's lines.
  - `an_empty_plan_can_be_accepted` (Review Focus 4): no lines → `today's plan is set: 0 lines`, nothing marked.
  - `the_draft_survives_a_restart` (Review Focus 5): draft saved through `common::central::Disk`, restart, accept with the same `seen` → `Ok`.
  - `none_today_is_recorded_and_refused_once_accepted`.
  - `slash_plan_asks_moa_as_the_user_and_is_drafting`: `console.command` `/plan` → the prompt sent is `PLAN_ASK`, the turn's source `You`, the row `drafting`; the turn ends with no draft → `no_draft`; `/plan x` → `/plan takes nothing after it`; while moa answers → moa's busy answer, and the row isn't `drafting`.
  - `console.rs`: `/plan` is listed after `/brief` in `/help`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'test(day) | test(console)'`. Expected: compile errors.
- [ ] **Step 3: Implement.** Accept the schema snapshot's three methods, and any command-list snapshot, after reading each diff.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-core -p moa-proto -p moa-view`, clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: one Enter starts the day; /plan asks moa for one"`.

### Task 5: The day popup (`View::Day`)

**Files:**
- Modify: `crates/moa-core/src/panel.rs` (`View::Day`: `ALL`, `word()` `day`, `label()` `☀ today`, `is_popup()` true, `framed()` true, `popup_of`, `popup_tests`; `DAY_SIZE`, `DAY_TITLE`)
- Create: `crates/moa-view/src/views/day.rs`, `crates/moa-view/src/panel/day_keys.rs`
- Modify: `crates/moa-view/src/data.rs` (`day`, `Topic::Day` in `TOPICS`, its `replace`/`put`/`delete` arms), `views/mod.rs` (`ViewUi.day`, `build`, `not_yet`), `keys.rs` (`hint`/`picture_hint` arms: `View::Day` has none, its footer is the form's), `panel/mod.rs` (as below), `fixture.rs`
- Modify: `crates/moa-tui/src/run.rs` (`topics`), `crates/moa/src/panel.rs` (`once_view`'s test, `ONCE_VIEWS`, `--once`'s doc)
- Test: new `crates/moa-view/tests/day.rs`; `never_panic.rs`; `crates/moa-tui/tests/run.rs`; the protocol schema snapshot (one view word)

**Interfaces:**
- Consumes: Task 2's `DayRow`, `DayState`, `day::base`; Task 4's `Op::PlanAccept`, `Op::PlanNone`, `/plan`.
- Produces:
  - `pub const DAY_SIZE: &str = "-w 70% -h 60%"; pub const DAY_TITLE: &str = "☀ today";` beside `WORKTREE_SIZE`; `popup_of(View::Day)` is them with `what` `the day's plan`.
  - `(true, View::Day) => &[Topic::Day, Topic::Tasks, Topic::Projects, Topic::Sessions]` in `topics`.
  - `Data.day: Option<DayRow>` (the row keyed `today`).
  - In `moa_view::views::day`:
    - `pub fn today_row(data: &Data, today: Date) -> Option<&DayRow>`: the row when its day is `today` (another day's counts as none).
    - `pub fn state_of(data: &Data, today: Date) -> DayState`: `today_row`'s, else `NoDraft`.
    - `pub struct Form { pub from: Option<(Date, UtcMs)>, pub slots: Vec<Option<TaskId>>, pub offer: bool, pub changed: bool, pub busy: bool, pub said: Option<String> }` (`Default`), kept in `ViewUi.day`.
    - `pub fn sync(form: &mut Form, data: &Data, today: Date)`: when `today_row`'s `(day, base.at)` differs from `from`, the slots are made again: a draft's lines; an accepted plan's lines, then `None` up to its drafted lines' count; `offer` false for a draft, `offer_added` for an accepted plan. When it replaced slots of the same day that `changed`, `said` is `moa redrafted the plan; your swaps were dropped`. The same row again changes nothing (Review Focus 5).
    - `pub fn swap(form: &mut Form, data: &Data, today: Date, slot: usize)`: the candidates are `base`'s lines then spares, without repeats, then `None`; the slot takes the next candidate after its own, cyclically, skipping any shown in another slot (`None` is never skipped). A slot past the count does nothing.
    - `pub fn build(data: &Data, ctx: &Ctx, ui: &ViewUi, width: u16) -> Vec<Line>` and `pub fn hint(form: &Form, data: &Data, today: Date) -> String`, in the words of the Global Constraints. A line is ` {n} {title}` cut to fit, then two spaces and the reason, dim, cut to what's left; under 40 cells the reason goes on a wrapped line below, indented four. A done or dropped task, or one not in the data (` ✓ #{id}`), is ticked and dim. `said` goes last, after a blank line.
  - In `panel/day_keys.rs`: `pub(super) fn day_key(&mut self, k: Key, data: &Data, ctx: &Ctx) -> Vec<Out>` and `pub(super) fn day_replied(&mut self, result: Result<Done, String>) -> Option<Out>`.
  - In `panel/mod.rs`: `refresh` runs `day::sync` for `View::Day`; `key` calls `day_key` for it before the console's; the footer is `day::hint`; `waiting()` and `forget_pick()` take `ui.day.busy` as they take the worktree's; `replied` hands the busy request's reply to `day_replied` as it does the worktree's; `quits` treats `View::Day` as the picker; `act`'s popup `Activate` arm leaves `View::Day` alone.
  - Fixture helpers in `fixture.rs`: `pub fn drafted(data: &mut Data, ctx: &Ctx)`: a `ready` row on `ctx.today`, lines 1, 4, 2 (reasons `it loops on login`, `the printer needs it`, `the agent is on it`), spares 6, 3, offer 5 with step `ask for the print quote`, `at` `ctx.now`. `pub fn accepted(data: &mut Data, ctx: &Ctx)`: that draft accepted with lines 1, 2 and the offer, step task 9 `ask for the print quote` (under 5, in Kite, marked today); tasks 1 and 2 marked today; task 1 linked to session 1 (`Fix login`, waiting).

**Keys** (`day_key`): while `busy`, only Esc closes. Esc and Ctrl-g close (Ctrl-c is the interrupt's). With a draft or an accepted plan: `1`–`3` swap, `a` flips the offer when there is one (both set `changed` and clear `said`), Enter sends `Op::PlanAccept { day, seen: base.at.0, lines: the slots' tasks in order, offer }` and is `busy`, `n` (not once accepted) sends `Op::PlanNone { day }` and is `busy`. With no draft, or none today: Enter sends `Op::ConsoleCommand { line: "/plan" }` and the popup stays. Drafting, or no row: nothing. `day_replied`: `Ok` closes; a refusal goes in `said`, and `from` is cleared so the next `sync` takes the row as it now is.

- [ ] **Step 1: Write the failing tests** (`tests/day.rs`, a `T` helper as `tests/worktree.rs` has, on `fixture::lantern()`):
  - `a_draft_shows_its_lines_reasons_and_the_parked_offer` (the texts at 80, the chip `a add`, the hint with ` · a parked` and ` · n no plan today`).
  - `digits_swap_through_the_spares_then_nothing_then_back`: `2` → 6, `2` → 3, `2` → `—`, `2` → 4.
  - `a_spare_shown_elsewhere_is_skipped`: `1` → 6, then `2` → 3.
  - `a_adds_the_offer_and_takes_it_back` (chip `a take off`, then `a add`).
  - `enter_sends_one_request_with_the_lines_as_shown`: after `2`, `a`: `PlanAccept { day, seen, lines: [1, 6, 2], offer: true }`; a second Enter sends nothing; `Ok` closes.
  - `a_refusal_stays_open_says_why_and_takes_the_row_as_it_is`.
  - `n_says_no_plan_today_and_ok_closes`; `an_accepted_plan_has_no_n`.
  - `esc_closes_and_sends_nothing`.
  - `with_no_draft_or_none_today_enter_asks_moa`: `ConsoleCommand { line: "/plan" }`, still open.
  - `drafting_says_so_and_enter_does_nothing`.
  - `an_accepted_plan_shows_its_progress_and_a_change_is_headed_as_one`: `today:`, and once task 1 is done ` ✓ Fix the login loop`; with a change waiting, `moa's change:` and its lines; Enter's `seen` is the change's `at`.
  - `a_redraft_while_open_drops_the_swaps_and_says_so` (Review Focus 3); `a_redraft_with_no_swaps_says_nothing`.
  - `the_same_row_again_keeps_the_swaps` (a reconnect's snapshot replaces the topic; Review Focus 5).
  - `a_row_from_yesterday_is_no_draft` (Review Focus 1): Enter sends `/plan`.
  - `a_closed_or_missing_task_shows_ticked` (Review Focus 2).
  - `nothing_is_cut_or_red_at_narrow_widths`: at 20 and 40 cells every line fits, with a CJK title and reason; no span is `Fail`, `P0` or `Late`.
  - `never_panic.rs`: `data()` gains `option::of(day_row())`: its day `ctx`'s day four times in five, else any `date()`; any `DayState`; lines, spares and accepted lines of 0 to 5 task ids in 1..=12 (some not in the data), the offer any of them, texts from `text()`. `View::ALL` already brings the popup in; the inputs' keys include `1`, `2`, `3`, `a`, `n`, `Tab`, `d`, `o`, `p`.
  - `crates/moa-tui/tests/run.rs`: `the_day_popup_follows_the_day_tasks_projects_and_sessions`.
  - `panel.rs` `popup_tests` and `moa/src/panel.rs`'s once test: `View::Day` is a popup and takes `--once`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-view -p moa-tui -p moa-core -p moa -E 'test(day) | test(never_panic) | test(popup) | test(once)'`. Expected: compile errors.
- [ ] **Step 3: Implement.** Accept the schema snapshot's new view word after reading its diff.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-core -p moa-view -p moa-tui -p moa -p moa-proto`, clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: the day popup: start the day, swap a line, add a parked thing"`.

### Task 6: The plan panel's day face

**Files:**
- Modify: `crates/moa-view/src/views/today.rs` (rewritten: the day face), `views/mod.rs` (`Face`, `ViewUi.face`), `keys.rs` (actions, rows, hints), `line.rs` (`Item::Day`), `panel/mod.rs` (as below), `views/plan.rs` (`group_of`'s arm for `Item::Day`)
- Test: new `crates/moa-view/tests/day_face.rs`; `status_today.rs` (its today section goes), `keys.rs`, `plan.rs`, `panel.rs`, `time.rs`, `picture.rs`; `crates/moa-tui/tests/render.rs`; snapshots `crates/moa-view/tests/snapshots/status_today__today_model.snap` (deleted; `day_face__day_model.snap` new), `crates/moa-tui/tests/snapshots/render__today@*.snap`, `render__plan@*.snap`; `crates/moa/tests/cockpit_e2e.rs` (the plan panel's title)

**Interfaces:**
- Consumes: Task 5's `day::{today_row, state_of}`, `View::Day`, `Data.day`, the fixture's `drafted` and `accepted`.
- Produces:
  - `#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)] pub enum Face { #[default] Day, Big }` in `views/mod.rs`; `ViewUi.face: Face`.
  - In `views/today.rs`: `pub fn build(data: &Data, ctx: &Ctx, ui: &ViewUi, width: u16) -> Vec<Line>` (same signature as now), `pub fn title(data: &Data, ctx: &Ctx) -> String`, `pub fn session_for(data: &Data, task: &Task) -> Option<SessionId>` (the task's linked session if live, else its project's live session seen last, by `views::by_newest`; live is `views::live`), `pub fn no_session(data: &Data, task: &Task) -> String`.
  - `Item::Day` (kind `day`): the state lines that act on Enter. It joins every exhaustive match on `Item`: no folder (`here`), no project (`selected_project`), no group (`plan::group_of`).
  - `Action::Face`, `Action::OffToday`, `Action::DayPopup`. Rows: `(View::Plan | View::Today, Key::Tab) => Face`; for `View::Today`: `d` → `Done`, `o` → `OffToday`, `p` → `DayPopup`, `n` → `NewSession`, `N` → `ChooseAccount` (its `y`, `x`, `a` and suggestion keys go).
  - `actions(view, tab, key)` keeps its signature; for a view other than the picture it reads `rows(tab.unwrap_or(view), key)`. Its doc: `tab` is the view the body draws when it isn't the panel's own, the picture's tab or the plan panel's face.
  - `Panel`: `fn face(&self) -> Option<View>` (`Some(View::Today)` or `Some(View::Plan)` by `ui.face` for a `plan` or `today` panel, else `None`); `shown()` is `tab().or(face()).unwrap_or(view)`; `refresh` builds `face().unwrap_or(view)`; `key` and `quits` pass `tab().or(face())`; the footer's hint is `keys::hint(self.shown(), …)`; `title(data, ctx)` gives `today::title` on the day face and `View::Plan.label()` on the big picture.

**What the day face lists** (the panel keeps every line's `changes_at` at the next midnight):
- **Driven lines:** the accepted plan's lines in order, each when its task is there and marked today or closed; then other tasks marked today, by id, but the plan's step. The first three are drawn; the rest are `+{N} more`. With no accepted plan, the tasks marked today by hand are the lines, under the state lines.
- **The parked line:** the accepted step, when `offer_added` and it is there and marked today or closed: drawn as a line, its title the step's.
- **`parked {N}`:** open tasks with no parent that are neither a line nor the step's parent; left out at 0.
- **State lines** (`Item::Day`): as the Global Constraints say, by `state_of`; the change line after the lines.
- **Keys:** Enter on a task line focuses `session_for`'s session, else says `no_session`; on `Item::Day`: `Ready`, `Accepted` and `NoneToday` open the popup (`Out::Popup { view: View::Day, project: None }`), `NoDraft` sends `ConsoleCommand { line: "/plan" }`, `Drafting` does nothing. `d` marks done, or a done task `todo` again. `o` sends `task set ID --not-today`. `p` opens the popup. `Tab` flips the face, the list back at its top.

- [ ] **Step 1: Write the failing tests**
  - `day_face.rs`, on `fixture::lantern()`:
    - `day_model`: the snapshot of the `accepted` fixture at 80.
    - `an_accepted_day_lists_its_lines_the_parked_step_and_the_pile`: `▸ Fix the login loop` over `Fix login · needs you`; `◦ Write the README` over `Rust scaffold · working`; `◦ ask for the print quote` over `Kite`; `parked 4`; the title `☀ today · Fri 13 Nov · 0/3` (two lines and the parked one). With task 1 unlinked, its second line is `Lantern`.
    - `each_state_says_so`: drafting, ready (`☀ moa drafted your day`, bold, `Ok`), no draft, none today, a change ready.
    - `more_than_three_marked_by_hand_is_three_and_more` (Review Focus 4): six tasks marked today → three lines and `+3 more`.
    - `a_brain_with_no_tasks_says_no_plan_yet_and_no_pile` (Review Focus 4).
    - `a_closed_line_stays_ticked_and_dim` (Review Focus 2).
    - `enter_goes_to_the_tasks_session_or_its_projects_or_says_none`.
    - `enter_on_the_state_line_opens_the_popup_or_asks_moa`.
    - `d_toggles_done_o_takes_off_today_p_opens_the_popup`.
    - `tab_flips_to_the_big_picture_and_back`: the title, the big picture's lines, its hint ending ` · tab today`; in the picture, Tab still switches tabs.
    - `nothing_is_red_and_nothing_overflows` at 20, 40 and 80 cells.
  - `keys.rs`: the today view's spec keys become `d o p n N`; `Tab` is `Face` for `plan` and `today` and `NextTab` in the picture; the hints as the Global Constraints say.
  - Tests that drive the big picture through a `plan` panel (`plan.rs`'s `T`, `render.rs`'s `open(…)`, `time.rs`, `panel.rs`) set `panel.ui_mut().face = Face::Big` first; `status_today.rs` keeps its status tests only.
  - `cockpit_e2e.rs`: the plan panel shows `☀ today`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-view -p moa-tui -E 'test(day) | test(keys) | test(plan) | test(render) | test(picture)'`. Expected: FAIL.
- [ ] **Step 3: Implement,** then read and accept each changed snapshot: the today and plan renders now draw the day face; the picture's (its first tab is the big picture) must not change.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-view -p moa-tui -p moa-core`, then `nix develop --command cargo nextest run -p moa -E 'test(cockpit)'`, clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: the plan panel shows the day; Tab for the big picture"`.

### Task 7: The key, the menu, help, and the real-tmux test

**Files:**
- Modify: `crates/moa-core/src/keymap.rs` (the `y` row; tests), `crates/moa-core/src/tmux/mailbox.rs` (`KeyAction::Plan`'s label), `crates/moa-tmux/src/conf.rs` (the short menu leaves the day popup out)
- Modify: snapshots `crates/moa-tmux/tests/snapshots/conf__moa_tmux_{default,work}.snap`, `crates/moa-view/tests/snapshots/help__help_model.snap`, `help__help_screen.snap`, `crates/moa-tui/tests/snapshots/render__help@*.snap`
- Create: `crates/moa/tests/day_e2e.rs`
- Test: `crates/moa-tmux/tests/conf.rs`; keymap unit tests

**Interfaces:**
- Consumes: everything above.
- Produces:
  - In group 1 of `ctrl_a`, right after `p`: `plain("y", "Today's plan…", "today's plan in a popup: start the day with one key, swap a line, add one parked thing", Does::Popup(View::Day))`.
  - `KeyAction::Plan`'s label `Plan panel`; its help in `ctrl_a` `the plan panel: today's plan, and the big picture behind Tab`.
  - `menu_items`: `Does::Popup(View::Terms | View::Console | View::Day) if !tall => continue`.

- [ ] **Step 1: Write the failing tests**
  - keymap: `the_day_key_follows_p` (in either form, `Does::Popup(View::Day)`, its label); `the_day_toast_names_the_day_key` (`toast::DAY_KEY == format!("Ctrl-a {}", binding(form, "y").key)`); `no_key_is_in_the_table_twice` still passes.
  - `conf.rs`: `ctrl_a_y_opens_the_day_popup` (the bind is a `display-popup` with `DAY_SIZE`, the title and `panel day --once`, inside the `#{@moa_ctl}` guard); `the_tall_menu_has_the_day_entry_and_the_short_one_doesnt`; `the_menu_fits_a_small_terminal`: the tall menu from 30 rows (29 is short now), the short one still draws `Leave moa` at 24.
  - `day_e2e.rs`, each on a `TempBrain` with `stub_moa_toml()` and a 160×40 terminal (`cockpit_up_sized`), opened yesterday (`tb.opened_on`), a project `harbor` with tasks 1 `Lawyers page`, 2 `Check the import`, 3 `Try the new popup` added through `moactl` before the cockpit comes up, and the stub's script written first (as `console_e2e.rs` does):
    - `the_opening_drafts_and_ctrl_a_y_starts_the_day`: the opening turn runs `moactl plan draft --line 1:Harbor site is waiting on you --line 2:it finished overnight --spare 3:merged yesterday`; the plan panel shows `☀ moa drafted your day`; the terminal shows the toast's `Ctrl-a y`; `Ctrl-a y` opens the popup showing `moa's draft:`, both titles and reasons; `2` shows `Try the new popup` in line 2; Enter closes it; `moactl task ls` marks 1 and 3 `today` and not 2; `moactl plan show` says `accepted`; the panel shows `☀ today · … · 0/2` and both titles.
    - `with_no_draft_enter_asks_moa`: the opening ends without a draft; the panel shows `no plan yet`; the popup says `moa hasn't drafted today's plan yet.`; Enter sends `/plan`, whose turn (the next script) drafts; the popup then shows `moa's draft:`.
    - `tab_flips_the_plan_panel`: `Ctrl-a p`, then `Tab` → `◷ big picture`; `Tab` → `☀ today`.
    - `a_fresh_offer_is_dropped_and_said`: the draft offers task 3; the stub's `run.done` line says `the parked offer was dropped: task #3 hasn't stalled`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -p moa-tmux -p moa -E 'test(day) | test(the_menu) | test(keymap)'`. Expected: FAIL.
- [ ] **Step 3: Implement,** then read and accept each changed snapshot: one new bind, one new line in the three tall menus, the label of `p`, one help row.
- [ ] **Step 4: Run everything:** `scripts/verify`. Expected: every step passes (the tmux 3.4 step skips where 3.4 isn't installed). A new e2e test that fails once is hammered alone with a counter before anything changes.
- [ ] **Step 5: Commit.** `git commit -m "v1: Ctrl-a y opens the day popup"`.

---

## Where this plan differs from the design, or decides what it left open

- **The picture's tabs:** its Plan tab stays the big picture and its Today tab is the day face, so the picture shows the day once. `Tab` there still switches tabs; the face key is for the `plan` and `today` panels.
- **More than three lines:** always three and `+N more`, not "as many as fit": a view is built for its width only, and the anti-goal is the wall.
- **"No plan today"** blocks an automatic draft as an accepted plan does, and is refused once a plan is accepted; a turn the user started turns it back into a draft.
- **An offer whose task has no project or is a step is dropped:** its first step must be a step under it, and steps are one level deep and stay in their parent's project.
- **Only moa's agent drafts:** a session's agent or a shell calling `moactl plan draft` is refused.
- **Re-applying an accepted plan** takes `today` off a line swapped out, and off a parked step taken back.
- **Drafting lasts as long as the turn:** the popup never times out on its own; moa's watchdog bounds a stuck turn, which then ends as `no plan yet`.
- **The day popup is not in the short menu** (24 rows), as the terminals view and the inbox aren't; `Ctrl-a y` works everywhere.
- **The tally counts what the panel lists as today's:** every driven line and the parked line, so the title's `1/3` matches the three lines under it.
- **Cards lose their keys in the Today view** (its suggestion section goes, as the design says). Until slice 3 gives them a home in moa's window, they are answered where they are today: in the console and with `/suggestions`.
- **The constitution's size cap rises by 1 KiB:** the new section can't fit in the 73 bytes left.
