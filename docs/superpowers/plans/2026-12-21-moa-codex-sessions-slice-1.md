# A Codex Session Is a Session, Slice 1 ("Open and See It") Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a Codex account (`kind = "codex"`) opens sessions from every place a Claude account does (`moactl open`, the picker's new session, the worktree popup and `moactl worktree new`, `send new`), and each Codex tab shows its true state in the tree: "not started yet", a folder Codex will ask to trust, working, waiting on you, asking a question, finished, failed, interrupted, asleep when its tab ends. Claude's path does not change.

**Architecture:**
- **One seam per kind.** `moa_agents::codex` sits beside `moa_agents::claude`: the normalizer, the launch flags and the trust read. The core reaches them as `Deps` data and function pointers (`codex_flags`, `codex_trust`), as it reaches Claude's (`session_plugin`, `transcript`). The daemon dispatches every hook line to its kind's normalizer through one function, `moa_agents::normalize`.
- **The core learns Codex's words as new `HookKind` variants** (`Prompted`, `Steered`, `TurnInterrupted`, `SubagentNeedsPermission`, `SubagentCleared`). Claude never sends them. Existing variants and `HookEnvelope` keep their fields, so no Claude test that builds an envelope changes. Codex's rules live in a new core module, `moa_core::codex`. `hooks.rs` calls it only for sessions whose `agent_kind` is Codex. Those rules are: the first event binds, any later start rotates, a SessionEnd is history only, steers, the held question, a need's thread, the interrupt and the retry.
- **What Codex needs that the session row can't hold** (the running turn's id, the thread that raised a need) is kept in memory, in `State.codex`. The held question needs no memory: for a Codex session every `NeedsAnswer` is the question tool's.
- **Launch:** `open` matches on the account's kind. The Claude arm is today's `new_window`, unchanged. The Codex arm is `codex_window`, which saves the session with no conversation, reading "not started yet". The trust read runs when the tab is bound, so the need and its toast arrive together. A 2-second timer then reads the file again while the need shows.

**Tech Stack:** Rust, serde JSON, `toml` (now also in `moa-agents` and `moa-testkit`), `shell-words`, clap, nextest, insta; real-tmux e2e in `crates/moa/tests` with a new `fake-codex` stand-in beside `fake-claude`.

**Spec:** `docs/superpowers/specs/2026-12-20-moa-codex-sessions-design.md`. This plan builds Build order step 1. Sections 1 to 4, 8 and 9 bind it, as do the calls list, "Decided by the user" and "Known limits". The experiment it cites as S1 to S17 is `.superpowers/research/codex-spike-findings-2026-12-21.md`. Slices 2 to 4 are left out: resume, reconcile, tab recognition, adopt, the upgrade notice, the peers note, the paste rules, the rules file, and the conversation index. Where slice 1 leaves a seam for them, the task says so.

## Global Constraints

- **Claude's path is unchanged.** Every existing Claude test passes untouched. Any change to shared code keeps Claude's behaviour byte for byte, including the bytes of a Claude hook line on the wire, Claude's launch line, and what a cut Claude payload keeps. A Claude test that has to be edited is a finding to report, not a snapshot to accept. The one edit this plan expects is in `crates/moa-agents/tests/normalize.rs::env_fields_fill_the_envelope`: its `HookEnv { … }` literal gains `codex_home: None`, with no assertion changed (Task 3). It is reported in the PR as finding F1. Any other one stops the task.
- **Tests whose Codex expectations change on purpose.** These say "Codex is refused", and slice 1 makes Codex open:
  - `crates/moa-core/tests/open.rs::open_refuses_a_codex_account` is deleted.
  - The `open_account = "acct-x"` row of `check_open_and_open_refuse_alike` is deleted. Its other rows stay as they are.
  - `crates/moa-core/tests/resume.rs::resume_refuses_a_codex_store` changes its expected sentence (Task 6).

  Nothing else of those files changes.
- **Sentences the user sees, verbatim** (`{name}` an account name):
  - `not started yet`: a Codex tab moa launched, until its first event (stored as the session's `activity_why`, `Activity::Idle`)
  - `Codex is asking whether to trust this folder`: the trust need (`Activity::NeedsPermission`, shown as waiting with this why)
  - `interrupted`: an Esc'd turn (`Activity::Idle`)
  - `answered its question`: a question's reply, shown instead of its text
  - `can't find codex for {name}: set its launcher in moa.toml` (Claude's stays `can't find claude for {name}: set its launcher in moa.toml`)
  - `moa's agent runs on Claude accounts for now`: a Codex account as moa's own agent
  - `moa can't resume a Codex session yet; start a new one with moactl open`: replaces `only Claude accounts can open sessions for now`, which goes
  - Kept as they are: `permission: {tool}`, `{title} is waiting on you`, `{title} asks you something`, `a hook event from another agent in a session's tab was dropped`.
- **The launch** (Codex arm), in this order:
  ```
  new-window -d -P -F 'P #{pane_id} #{pane_pid}' -n <tab> -c <folder> -t =moa:
    -e CODEX_HOME=<store> -e MOA_SESSION=<id> -e MOA_BRAIN=<brain>
    <launcher> -C <folder> <codex_flags…> [-- <prompt>]
  ```
  `CODEX_HOME` is always set, even for `~/.codex`, with no `env -u` prefix. There is no `--name`, no `--session-id` and no trust flag: no `-c projects…` is ever passed. `<codex_flags>` is `moa_agents::codex::launch_flags(<moa exe>)`, exactly:
  ```
  --no-daemon
  --no-alt-screen
  --dangerously-bypass-hook-trust
  -c hooks.SessionStart=[{hooks=[{type="command",command=<cmd>,timeout=5}]}]
  -c hooks.UserPromptSubmit=[{hooks=[{type="command",command=<cmd>,async=true}]}]
  -c hooks.PermissionRequest=[{hooks=[{type="command",command=<cmd>,async=true}]}]
  -c hooks.PreToolUse=[{hooks=[{type="command",command=<cmd>,async=true}]}]
  -c hooks.PostToolUse=[{hooks=[{type="command",command=<cmd>,async=true}]}]
  -c hooks.PreModelRequest=[{hooks=[{type="command",command=<cmd>,async=true}]}]
  -c hooks.PostModelRequest=[{hooks=[{type="command",command=<cmd>,async=true}]}]
  -c hooks.Stop=[{hooks=[{type="command",command=<cmd>,async=true}]}]
  -c hooks.Interrupt=[{hooks=[{type="command",command=<cmd>,timeout=3}]}]
  -c check_for_update_on_startup=false
  ```
  Each `-c` is two argv words. `<cmd>` is the TOML basic string (written with the `toml` crate's string encoding) of `<shell_words::quote(exe)> hook codex`. For `/opt/moa/bin/moa` that is `"/opt/moa/bin/moa hook codex"`. PreToolUse has no matcher: the experiment never tried one, and the normalizer filters by `tool_name`. `--no-alt-screen` appears in this one place only (call 16 is a trial).
- **Events, by their Codex names.** Subscribed: `SessionStart`, `UserPromptSubmit`, `PermissionRequest`, `PreToolUse`, `PostToolUse`, `PreModelRequest`, `PostModelRequest`, `Stop`, `Interrupt`. Not subscribed: `SessionEnd`, `SubagentStart`, `SubagentStop`, `PreCompact`, `PostCompact`. Payload fields read: `hook_event_name`, `session_id`, `turn_id`, `agent_id`, `model`, `source`, `prompt`, `tool_name`, `tool_input.questions[0].title`, `last_assistant_message`, `status`, `error`, `cwd`, `transcript_path`. The marks:
  - `agent_id` a non-empty string means a subagent's event.
  - `model == "codex-auto-review"` means the reviewer's.
  - The question tool is `request_user_input_async`.
  - A reply's prompt starts `<send_user_message_question_reply>`.
- **The hook env:** `moa hook codex` reads `MOA_SESSION`, `MOA_BRAIN`, `CODEX_HOME`, `TMUX` and `TMUX_PANE`. The Codex normalizer puts `CODEX_HOME` in the envelope's `store_dir`. With no `CODEX_HOME`, a Codex store is `<home>/.codex`. A Claude one stays `<home>/.claude`.
- **Made-up names in tests:**
  - New test files use `acct-a` for Claude (store `~/.claude-a`, launcher `/opt/claude`) and `acct-c` for Codex (store `~/.codex-c`, launcher `/opt/codex`).
  - `acct-n` is Codex with no launcher, and `acct-h` is Codex on `~/.codex`.
  - Inside `open.rs` its own Codex account stays `acct-x`.
  - Folders are the typical brain's (`private/lantern`, Lantern, Kiln data, Tidepool shop).
  - Fixture ids are made up (`01b00000-0000-7000-8000-…`), and folders are `/tmp/lantern` and `/tmp/codex-c`.
- **Hard project rules:**
  - Cargo only via `nix develop --command …`. Tests write under /tmp only.
  - Never touch the live tmux servers (`-L moa`, `-L moa-work`), anything under `~/.local/*/moa*` or `~/.config/moa`.
  - Never run the real `claude`, the real adapter or the real `codex`, and never read or touch `~/.codex`: `fake-claude`, `stub-acp`, `fake-codex` and temp folders only. A test's Codex store is always inside the test's root.
  - Never modify `spike/`. No blanket `cargo insta accept`: read each changed snapshot, then accept it.
  - Public MIT repo: no machine, employer or account specifics, made-up names only. Every recorded Codex payload is made anonymous before it becomes a fixture (Task 3).
  - Reuse before writing: search for an existing helper first. A duplicated logic block is an Important review finding.
  - Log lines hold ids and fixed sentences only: never a prompt, a message, a path or a question.
  - moa writes nothing into a Codex folder in this slice: `config.toml` is read, never written (anti-goal).
  - Commit messages in the repo's style (`v1: …`), each ending with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

1. **A `UserPromptSubmit` that overtakes the first `SessionStart`.** The first is async and the second sync, so it is rare but possible. The prompt binds the conversation and the session shows working. The `SessionStart` that lands after it, stamped earlier, is history only: it neither rotates nor sets the session idle, and there is still exactly one conversation. Pinned in Task 2.
2. **A `SessionEnd` for the conversation moa still thinks is current, a minute after `/new` and before the user types.** The session stays live and bound. The event is history only. Nothing toasts and nothing sleeps. The normalizer never produces it, and the core ignores it if it comes anyway. Pinned in Tasks 1 and 3.
3. **A subagent's events mid-turn.** A `SubagentStop` (not subscribed), a `Stop`/`UserPromptSubmit`/`SessionStart` carrying `agent_id`, and a subagent's model requests: none of them ends, starts or steers the main turn, or moves the conversation. A subagent's model request never makes a main-thread permission look answered, and a main-thread event never clears a subagent's permission. Pinned in Tasks 2 and 3.
4. **A Codex account at the edges of the account rules:**
   - With no launcher and no `codex` on `PATH`, every place that opens a session refuses with `can't find codex for acct-n: set its launcher in moa.toml`, and the worktree popup doesn't list it.
   - As the brain's `open_account`, it opens Codex from the picker and `send new`.
   - It never reaches moa's own agent: with `moa_account` Claude, moa's agent still launches on the Claude account. As `moa_account`, it is refused with `moa's agent runs on Claude accounts for now`. `/account` never offers it.

   Pinned in Task 6.
5. **A `config.toml` that is missing, unreadable or in a shape moa doesn't expect.** Missing means no entry, and the need shows. Unreadable, not TOML, `projects` not a table, or an entry whose `trust_level` isn't `"trusted"` gives no warning: the tab reads "not started yet". moa never writes the file (bytes and mtime unchanged). The root is the main checkout for a moa worktree, else the folder. Pinned in Task 7.

---

### Task 1: Codex sessions bind, rotate and sleep (core)

**Files:**
- Create: `crates/moa-core/src/codex.rs`, registered in `lib.rs` (module doc: "Codex's rules in the core: called only for sessions whose `agent_kind` is Codex").
- Modify: `crates/moa-core/src/hooks.rs`:
  - `is_own`: a Codex branch first.
  - `applied_changes`: the first-event binding.
  - `after_of`: a Codex `SessionEnded` is history only.
  - `run`: the peers note only for Claude sessions.
  - `rotated`: the per-kind store.
- Modify: `crates/moa-core/src/config.rs` (`default_store`, `agent_store`; `caller_store` delegates), `state.rs` (`store_of_kind`; `store_of` delegates), `ops/launch.rs` (`account_of` uses `store_of_kind`), `names.rs` (`is_free_once`), `sleep.rs` (the keep-awake reasons and `deadline`).
- Test: new `crates/moa-core/tests/codex.rs`; `crates/moa-core/tests/config.rs` (one new test).

**Interfaces:**
- Produces:
  - In `config.rs`:
    - `pub fn default_store(kind: AgentKind, home: &Path) -> PathBuf`: `<home>/.claude` or `<home>/.codex`.
    - `pub fn agent_store(kind: AgentKind, dir: Option<&OsStr>, home: &Path) -> PathBuf`: `dir` when non-empty, else `default_store`.
    - `caller_store(d, h)` becomes `agent_store(AgentKind::Claude, d, h)`.
  - `State::store_of_kind(&self, kind: AgentKind, dir: Option<&str>) -> PathBuf` (canonical, as `store_of`). `store_of(d)` becomes `store_of_kind(AgentKind::Claude, d)`.
  - In `moa_core::codex`:
    - `pub const NOT_STARTED: &str = "not started yet";`
    - `pub(crate) fn is_codex(state: &State, id: SessionId) -> bool`
    - `pub(crate) fn binds(state: &State, id: SessionId, env: &HookEnvelope) -> bool`: the session is Codex, `env.agent` is Codex, the kind isn't `SessionStarted` (that path rotates already), and `env.conversation_id` isn't one of the session's conversations.
- The rules, in `hooks.rs`:
  - `is_own` begins `if env.agent == AgentKind::Codex { return codex::is_codex(state, id) }`. A Codex event under a Claude session's slot is dropped with the existing sentence. A Claude event goes by today's code, untouched.
  - In `applied_changes`, when `codex::binds`, push `Change::Conversation(rotated(state, id, env, StartSource::Startup))`. So the first event of any kind binds the conversation, and a later non-start event under an id the session hasn't got binds it too: `MOA_SESSION` is trusted for Codex (design §2).
  - Any later `SessionStarted` already rotates through the existing path once `is_own` lets it in.
  - `after_of`: a new first arm `HookKind::SessionEnded { .. } if before.agent_kind == AgentKind::Codex => None`.
  - `run`: the reply's `context` is `peers_note(…)` only when the resolved session is Claude's, else `null`. Seam: slice 3 writes Codex's own note.
  - `rotated`: the store is `state.store_of_kind(env.agent, env.store_dir.as_deref())`.
- **moa never puts a Codex session to sleep in this slice.** Sleep closes the tab, and a Codex session can't be resumed until slice 2, so an idle Codex tab would be lost to moa. In `sleep.rs`, the function that gives a session's keep-awake reason gains, right after its "not idle" check, `if s.agent_kind == AgentKind::Codex { return Some("can't be resumed yet") }`, and `deadline`'s filter leaves Codex sessions out, so no sleep timer is armed for one. Closing the tab by hand, or `moactl sleep`/`close` if they act on the session directly, still work as for Claude (check what each does with that reason and keep an explicit request working). Seam: slice 2 removes both lines with Codex's resume.
- `is_free_once` adds `&& s.agent_kind != AgentKind::Codex`. A Codex session is never free, so asks and sends to it wait in line and drop as to a busy peer. Seam: slice 3's paste rule ("only after a turn has ended") replaces this.

- [ ] **Step 1: Write the failing tests.** In `tests/codex.rs`, the TOML has `acct-a` and `acct-c`. A helper `codex_brain() -> (TypicalBrain, State, SessionId)` loads the typical snapshot plus one Codex session: account `acct-c`, `Live`, `Idle`, `activity_why` `not started yet`, `last_seen_at == created_at`, no conversation, bound tracked to `%9` of `common::generation()`. A helper `codex_hook(b, id, conv, seq, plus_ms, kind) -> Input` builds an envelope with `agent: AgentKind::Codex`, `store_dir` `<home>/.codex-c` and pid 300. Tests:
  - `the_first_event_binds_its_conversation_whatever_it_is`:
    - A `TurnEnded` for `C1` makes `C1` the session's conversation: reason `start`, store the canonical `<home>/.codex-c`, `current_conversation` `C1`.
    - On a fresh brain, a `SessionStarted { Startup }` binds the same way, and the session is `Idle` with `activity_why` none.
  - `any_later_start_rotates_whatever_its_word`: from `C1`, a `Startup` start for `C2` (the `/new` case) makes `C2` current with reason `start`. Then a `Clear` start for `C3` (reason `clear`), then a `Fork` start for `C4` (`fork`), then a `Resume` start for `C1` (current again, `last_seen_at` moved, no new row). Each start leaves the session `Idle`.
  - `a_start_without_codex_home_is_on_codexs_default_store`: `store_dir: None` binds with store the canonical `<home>/.codex`.
  - `a_session_end_a_minute_after_new_never_sleeps_the_tab` (Review Focus 2):
    - `C1`, then a start for `C2`, then at +60 s a `SessionEnded { reason: "other" }` for `C1`: the session stays `Live` and bound, with no `asleep_at`. A `session.ended` events row is written, and there is no `○ ended` activity row.
    - The same for a `SessionEnded` naming `C2`.
  - `the_tabs_end_puts_a_codex_session_to_sleep`: `Notification` pane exit for `%9` leaves `lifecycle` `Ended` with `asleep_at` set.
  - `a_codex_event_under_a_claude_slot_is_dropped`: a Codex `SessionStarted` under an opened Claude session's slot changes nothing and logs `a hook event from another agent in a session's tab was dropped`.
  - `a_codex_session_takes_no_ask_or_send_yet`:
    - An `Op::Ask` to the Codex session leaves the ask `pending`, with nothing typed (`common::asks::typed` empty).
    - An `Op::Send` to it types nothing.
    - `State::is_free` is false.
  - `moa_never_sleeps_a_codex_session_yet`: a Codex session that is live, idle, heard from after its bind, off screen and long past the brain's sleep threshold is not slept when `TimerKey::Sleep` fires (no `kill-window`, still `Live`), and `sleep::deadline` is `None` when it is the only candidate; a Claude session in the same state beside it is slept as today.
  - `a_codex_start_gets_no_peers_note_yet`: a `SessionStarted` with a reply gets `{"context": null}`.
  - `config.rs`: `the_default_store_is_per_kind`. `agent_store(Codex, None, /h)` is `/h/.codex`; with `""` it is `/h/.codex`; with `/x` it is `/x`; and `caller_store` gives what `agent_store(Claude, …)` gives.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'test(codex) | test(default_store)'`. Expected: compile errors.
- [ ] **Step 3: Implement** the pieces above.
- [ ] **Step 4: Run them and see them pass.** `nix develop --command cargo nextest run -p moa-core` (every Claude test unchanged) and `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`. Expected: all pass.
- [ ] **Step 5: Commit.** `git commit -m "v1: a Codex session's first event binds it and any start rotates it"` (with the trailer).

### Task 2: Codex turns in the core (steers, the held question, a need's thread, the interrupt)

**Files:**
- Modify: `crates/moa-core/src/hook.rs` (five variants, `event_kind`, a new unit test), `codex.rs` (the mapping, the adjusted transition, the memory, `tells_nothing`), `hooks.rs` (`apply` and `apply_held` call the mapping; `after_of` calls `codex::transition` for Codex sessions; the new variants' arms in `history_row`, `transition` and `activity_text`; `event_of` asks `codex::tells_nothing`), `state.rs` (`State.codex`)
- Test: `crates/moa-core/tests/codex.rs`

**Interfaces:**
- Consumes: Task 1's helpers and rules.
- Produces:
  - In `HookKind` (docs say "Codex only; Claude never sends it"):
    - `Prompted { turn: String, prompt: String }`: UserPromptSubmit, with its `turn_id`.
    - `Steered { prompt: String }`: made by the core, never by a normalizer.
    - `TurnInterrupted`
    - `SubagentNeedsPermission { thread: String, tool: String }`
    - `SubagentCleared { thread: String }`
  - `event_kind`: `Prompted` and `Steered` are `TURN_STARTED`, `TurnInterrupted` is `TURN_INTERRUPTED` (it exists already), `SubagentNeedsPermission` is `NEEDS_PERMISSION`, and `SubagentCleared` is `NEEDS_CLEARED`.
  - In `moa_core::codex`:
    - `pub const INTERRUPTED: &str = "interrupted"; pub const ANSWERED: &str = "answered its question"; pub const REPLY_MARK: &str = "<send_user_message_question_reply>";`
    - `#[derive(Clone, Default, PartialEq, Eq, Debug)] pub(crate) struct CodexMem { pub turn: Option<String>, pub need_thread: Option<String> }`, kept in `State.codex: BTreeMap<SessionId, CodexMem>` (`pub(crate)`, in memory only, empty at start).
    - `pub(crate) fn mapped(state: &State, id: SessionId, before: &Session, env: &HookEnvelope) -> Option<HookKind>`. The kind the shared path applies, or `None` for "changes nothing":
      1. `Prompted` whose prompt starts with `REPLY_MARK` is `Steered { prompt: ANSWERED }`.
      2. `Prompted` whose `turn` equals `CodexMem.turn` is `Steered { prompt }`.
      3. Any other `Prompted` is `TurnStarted { prompt }`.
      4. `SubagentNeedsPermission { tool, .. }` is `NeedsPermission { tool }`.
      5. `SubagentCleared { thread }` is `NeedsCleared` when `before.activity` is `NeedsPermission` and `need_thread == Some(thread)`, else `None`.
      6. `NeedsCleared` is `None` when `before.activity` is `NeedsPermission` and `need_thread` is some.
      7. Anything else is itself.
    - `pub(crate) fn transition(before: &Session, env: &HookEnvelope) -> Session`: `hooks::transition` (made `pub(crate)`), then:
      - `TurnEnded` over `NeedsAnswer` keeps `NeedsAnswer` and its why (`last_turn_end_at` still moves).
      - `NeedsCleared` over `NeedsAnswer` keeps both.
      - `NeedsCleared` over `Failed` becomes `Working` with why `last_prompt`: a retry. An ask the failure ended stays ended.
    - `pub(crate) fn remember(state: &mut State, id: SessionId, original: &HookKind, applied: &HookKind, after: &Session)`. Run only when the event is `Applied::Applied`:
      - `turn`: a `TurnStarted` from `Prompted` sets it to that `turn`. A reply steer sets it to its `turn` when none is set. `TurnEnded`, `TurnInterrupted` and `SessionStarted` clear it.
      - `need_thread`: `NeedsPermission` from the main thread sets it to none, from a subagent to `Some(thread)`. It clears whenever `after.activity` isn't `NeedsPermission`.
    - `pub(crate) fn tells_nothing(before: &Session, after: &Session) -> bool`: `after` is Codex, `Idle` and has why `INTERRUPTED`. Task 7 adds the trust clauses.
- Shared code, new arms only (unreachable for Claude):
  - `transition`: `Steered { prompt }` sets `Working`, with `last_prompt` and `activity_why` set to `cut_middle(prompt)`. `TurnInterrupted` sets `Idle` with why `INTERRUPTED`, and `last_turn_end_at` unchanged, since the user stopped it in front of them.
  - `history_row`: `Steered` and `SubagentCleared` write none. `TurnInterrupted` writes text `interrupted` with no detail. `Prompted` and `SubagentNeedsPermission` write rows as `TurnStarted` and `NeedsPermission` would, never reached after the mapping.
  - `activity_text`: none for all five.
  - `event_of`: one new first arm in the live branch, `Some(b) if codex::tells_nothing(b, after) => None`, so an interrupt isn't announced as finished.
  - `asks.rs` and `reports.rs` already end in `_ =>` arms: no change. Seam: slice 3 adds an interrupt's `its turn was interrupted` and a steer's ask rules there.
- In `apply`: compute `before` first. For a Codex session, `mapped(…)`:
  - `None` commits nothing and returns `Applied::HistoryOnly`, the key remembered.
  - Otherwise the shared path runs on `HookEnvelope { kind: mapped, ..env.clone() }`, including `heard_from`, `history_row`, `after_of` and `applied_changes`.
  - `after_of`'s `transition(before, env)` calls go through `fn step(before, env) = if Codex { codex::transition } else { transition }`.
  - `apply_held` does the same mapping.

- [ ] **Step 1: Write the failing tests** (in `tests/codex.rs`, on `codex_brain()` with `C1` bound by a start):
  - `a_prompt_that_overtakes_the_first_start_binds_and_the_start_is_history` (Review Focus 1). On a fresh `codex_brain()`, `Prompted { turn: T1, prompt: "tidy the notes" }` comes at +200 ms, then `SessionStarted { Startup }` for `C1` at +50 ms:
    - The session is `Working` with why `tidy the notes`.
    - There is exactly one conversation (`C1`, reason `start`).
    - The start wrote its `session.started` row, and the session stayed `Working`.
  - `a_steer_keeps_the_turn_and_starts_nothing`:
    - `Prompted T1` then `Prompted T1 "also check the docs"`: `Working`, why `also check the docs`, exactly one `turn.started` events row, one `›` activity row.
    - Then `TurnEnded "All tidy."`: `Idle`, why `All tidy.`, display `Done`.
  - `a_new_turn_after_the_last_ended_is_a_turn`: after `TurnEnded`, `Prompted T2` writes a second `turn.started` row.
  - `a_question_outlives_its_turn`:
    - `Prompted T1`, then `NeedsAnswer { what: "Red or blue?" }`: display `(Question, "Red or blue?")` and a `NeedsYou` session event.
    - Then `NeedsCleared` (its PostToolUse) and `TurnEnded "I sent the poll."`: still `(Question, "Red or blue?")`, with `last_turn_end_at` set and no `Finished` event.
    - Then `Prompted T2`: `Working`.
  - `a_reply_is_shown_as_answered_and_starts_nothing`: `Prompted T1`, `NeedsAnswer`, then `Prompted T1` with prompt `"<send_user_message_question_reply>\n[…]"` gives `Working`, why `answered its question`, and no second `turn.started` row. Then `TurnEnded` gives `Idle`.
  - `an_interrupt_is_idle_interrupted_not_failed`: `Prompted T1`, then `TurnInterrupted`, gives `Idle`, why `interrupted`, a `turn.interrupted` events row, and no `Finished` session event. Then `Prompted T2` is a new turn (a second `turn.started` row).
  - `a_subagents_permission_is_cleared_only_by_its_own_thread` (Review Focus 3):
    - `Prompted T1`, then `SubagentNeedsPermission { A1, "Bash" }`: `(Waiting, "permission: Bash")` and a `NeedsYou` event.
    - Then `NeedsCleared` from the main thread and `SubagentCleared { A2 }`: still waiting.
    - Then `SubagentCleared { A1 }`: `Working`, why `tidy the notes`.
  - `a_subagents_model_request_never_answers_a_main_permission` (Review Focus 3): `NeedsPermission { "Bash" }`, then `SubagentCleared { A1 }` stays waiting. Then main `NeedsCleared` gives `Working`.
  - `a_subagents_events_mid_turn_change_nothing` (Review Focus 3): during `Prompted T1`, `SubagentCleared { A1 }` with no need commits nothing (`changes(&fx)` empty): still `Working`, `activity_at` unchanged, conversation unchanged.
  - `a_failed_request_fails_and_a_later_request_recovers`: `Prompted T1`, then `TurnFailed { error: "the model was unreachable" }`, gives `(Failed, …)`. Then `NeedsCleared` gives `Working`, why `tidy the notes`.
  - `a_new_conversation_clears_the_question`: `NeedsAnswer`, then a `Startup` start for `C2`, gives `Idle`.
  - `hook.rs` unit test `codex_kinds_name_their_event`: the five new variants and their `EventKind`s. The existing `kinds_name_their_event` is untouched.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'test(codex)'`. Expected: compile errors.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-core`, then clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: Codex turns: steers, a question that outlives its turn, a need's thread, Esc"`.

### Task 3: The Codex normalizer and its fixture (`moa_agents::codex`)

**Files:**
- Modify: `crates/moa-core/src/hook.rs`: `HookEnv` gains `#[serde(default, skip_serializing_if = "Option::is_none")] pub codex_home: Option<String>`. Its doc says "`CODEX_HOME`: only `moa hook codex` sets it", so a Claude line serializes exactly as today.
- Create: `crates/moa-agents/src/envelope.rs` (the fields every normalizer fills), `crates/moa-agents/src/codex/mod.rs`, `crates/moa-agents/src/codex/normalize.rs`.
- Modify: `crates/moa-agents/src/claude/normalize.rs` (builds its envelope with `envelope.rs`; its behaviour identical), `crates/moa-agents/src/lib.rs` (`pub mod codex; mod envelope;`, `pub fn normalize`, the module doc: "the trust read reads one file" added to "Std only…").
- Create: `crates/moa-agents/tests/fixtures/codex/*.json` (list below), `crates/moa-agents/tests/codex_normalize.rs`.
- Test: `crates/moa-agents/tests/normalize.rs`: the one literal edit of finding F1, nothing else.

**Interfaces:**
- Consumes: Task 2's `HookKind` variants.
- Produces:
  - `pub(crate) fn envelope(line: &HookLine, conversation_id: String, kind: HookKind, store_dir: Option<String>) -> HookEnvelope` in `envelope.rs`. It fills `agent`, `slot`, `pane`, `tmux_socket`, `brain`, `at`, `at_ns`, `pid`, `seq`, `cwd` and `transcript_path` exactly as `claude::normalize` does today.
  - `pub fn normalize(line: &HookLine) -> Option<HookEnvelope>` in `moa_agents::codex`, plus `pub const REVIEWER_MODEL: &str = "codex-auto-review"; pub const QUESTION_TOOL: &str = "request_user_input_async";`.
  - `pub fn normalize(line: &HookLine) -> Option<HookEnvelope>` at the crate root: `AgentKind::Claude` gives `claude::normalize(line, &claude::last_assistant_text)`, and `AgentKind::Codex` gives `codex::normalize(line)`.
- What `codex::normalize` does:
  - Another `v`, or no non-empty `session_id`, gives `None`. There is no env fallback: hooks never see `CODEX_THREAD_ID` (S2).
  - `model == REVIEWER_MODEL` gives `None`: the reviewer changes nothing (call 11).
  - With `agent_id` (a subagent):
    - `PermissionRequest` gives `SubagentNeedsPermission { thread: agent_id, tool }`.
    - `PostToolUse` and `PreModelRequest` give `SubagentCleared { thread }`.
    - `PreToolUse` with `QUESTION_TOOL` gives `NeedsAnswer { what }`.
    - Anything else gives `None`, `Stop`, `UserPromptSubmit`, `SessionStart` and a failed `PostModelRequest` among them.
  - From the main thread:
    - `SessionStart` gives `SessionStarted { source: StartSource::from_word(source) }`.
    - `UserPromptSubmit` gives `Prompted { turn: turn_id or "", prompt: prompt or "" }`.
    - `PermissionRequest` gives `NeedsPermission { tool: tool_name or "a tool" }`.
    - `PreToolUse` with `QUESTION_TOOL` gives `NeedsAnswer { what: tool_input.questions[0].title or "a question" }`. Any other tool gives `None`.
    - `PostToolUse` (every tool) and `PreModelRequest` give `NeedsCleared`.
    - `PostModelRequest` with `status == "failed"` gives `TurnFailed { error }`, where `error` is the `error` string, else `error.message`, else `the model request failed`. Any other status gives `None`.
    - `Stop` gives `TurnEnded { last_message: last_assistant_message or "" }`. Null is blank, and the transcript is never read.
    - `Interrupt` gives `TurnInterrupted`.
    - `SessionEnd`, `SubagentStart`, `SubagentStop`, `PreCompact`, `PostCompact` and anything else give `None`.
  - `store_dir` is `line.env.codex_home`.
- **The fixture.** Each payload comes from the experiment's recording (`.superpowers/research/codex-spike-hooks.jsonl`, local only and git-ignored; the 0-based line given) or, where marked *built*, is made from a recorded neighbour. Before it is saved, each is made anonymous:
  - **Ids:** conversation `01b00000-0000-7000-8000-000000000001`, with `…0002`, `…0003` and `…0004` for `/new`, `/clear` and `/fork`. Turns `…0000000000a1`, `…a2` and so on. Subagent `…0000000000b1`, its turn `…b2`. The reviewer's turn `…f1`, and its `thread_id` `…f2`. Request, tool-use and response ids are `req-1`, `call-1`, `resp-1` and so on.
  - **Paths:** `cwd` is `/tmp/lantern`, and `transcript_path` is `/tmp/codex-c/sessions/2026/01/01/rollout-2026-01-01T09-00-00-<conversation>.jsonl`.
  - **Model:** `gpt-test`, except the reviewer's `codex-auto-review`.
  - **Text:** prompts, messages, commands, descriptions and tool responses become short made-up text: `tidy the notes`, `also check the docs`, `All tidy.`, `I sent the poll.`, `ls`, `moactl peers`, `run outside the sandbox`. The question is `{"title":"Red or blue?","options":["Red","Blue"]}`.
  - **Dropped:** the encrypted `message` of the spawn tool, every `token_usage` number (replaced by 1), and every env.

  The files, one payload each:
  - `session_start` (0, `startup`); `session_start_new` (66, `startup` under `…0002`); `session_start_clear` (76); `session_start_fork` (81); `session_start_resume` (90, `resume` under `…0001`).
  - `user_prompt_submit` (1, turn `a1`); `user_prompt_submit_steer` (13, the running turn's id `a2`, after a turn `a2` prompt); `user_prompt_submit_reply` (44, `<send_user_message_question_reply>\n[{"answer":"red","question":"Red or blue?"}]`).
  - `pre_tool_use_bash` (12); `pre_tool_use_question` (28); `post_tool_use_question` (29, `tool_response` `{"accepted":true}`); `pre_tool_use_clocksleep` (41); `post_tool_use_bash` (16).
  - `permission_request` (112, `tool_input` `{command, description, sandbox_permissions: "require_escalated"}`).
  - `pre_model_request` (2); `post_model_request` (3, `completed`); `post_model_request_failed` (*built* from 3: `status: "failed"`, `error: "the model was unreachable"`; no failure was recorded, S11).
  - `stop` (4); `stop_null_message` (47, `last_assistant_message: null`); `interrupt` (24).
  - `session_end_left_behind` (86: a SessionEnd `reason: "other"` for `…0002` while `…0003` is current).
  - `subagent_start` (54); `subagent_pre_model_request` (55); `subagent_post_model_request` (58); `subagent_stop` (59); `subagent_permission_request` (*built* from 112 with `agent_id` `b1` and `agent_type` `default`; never seen, S17).
  - `reviewer_pre_model_request` (113); `reviewer_pre_tool_use` (114, `permission_mode: "bypassPermissions"`); `reviewer_post_tool_use` (116).
- The test file's doc says the fixtures are the experiment's payloads made anonymous by these rules, and names the two built ones.

- [ ] **Step 1: Write the failing tests** (`codex_normalize.rs`; `fixture(name)` reads `tests/fixtures/codex/<name>.json`; `line(payload)` makes a v1 Codex line with `HookEnv::default()`):
  - `each_main_thread_event_normalizes`, a table:
    - `session_start` gives `SessionStarted{Startup}`, `session_start_new` `Startup`, `_clear` `Clear`, `_fork` `Fork`, `_resume` `Resume`.
    - `user_prompt_submit` gives `Prompted{turn: a1, prompt: "tidy the notes"}`, `_steer` `Prompted{turn: a2, prompt: "also check the docs"}`, and `_reply` `Prompted{turn, prompt starting REPLY_MARK}`.
    - `permission_request` gives `NeedsPermission{"Bash"}`, and `pre_tool_use_question` `NeedsAnswer{"Red or blue?"}`.
    - `post_tool_use_question`, `post_tool_use_bash` and `pre_model_request` give `NeedsCleared`.
    - `post_model_request` gives `None`, and `_failed` `TurnFailed{"the model was unreachable"}`.
    - `stop` gives `TurnEnded{"All tidy."}`, and `stop_null_message` `TurnEnded{""}`.
    - `interrupt` gives `TurnInterrupted`.
    - `pre_tool_use_bash` and `pre_tool_use_clocksleep` give `None`.
  - `what_moa_doesnt_subscribe_is_dropped`: `session_end_left_behind`, `subagent_start` and `subagent_stop` give `None` (Review Focus 2).
  - `a_subagents_events_are_marked_and_never_move_the_turn` (Review Focus 3):
    - `subagent_pre_model_request` gives `SubagentCleared{b1}`, `subagent_post_model_request` `None`, and `subagent_permission_request` `SubagentNeedsPermission{b1, "Bash"}`.
    - `stop`, `user_prompt_submit` and `session_start`, each with `agent_id: b1` added in the test, give `None`.
  - `the_reviewers_events_change_nothing`: the three `reviewer_*` give `None`.
  - `env_fields_fill_the_envelope`: `HookEnv { moa_session: "slot-1", moa_brain: "work", codex_home: "/tmp/codex-c", tmux: "/tmp/tmux-501/moa,4100,0", tmux_pane: "%5", .. }` with `stop` gives the whole `HookEnvelope`:
    - agent `Codex`, `store_dir` `/tmp/codex-c`, socket `/tmp/tmux-501/moa`
    - conversation `…0001`, cwd `/tmp/lantern`, the transcript path
    - `at` = `at_ns / 1_000_000`
  - `a_line_with_no_conversation_or_another_version_is_dropped`.
  - `a_failed_request_without_error_text_says_so` (error `null`, error `{"message": "x"}` gives `x`, error `{}`).
  - `a_cut_prompt_keeps_its_turn`: `{hook_event_name: "UserPromptSubmit", session_id, turn_id: a1, moa_cut: true}` gives `Prompted{turn: a1, prompt: ""}`.
  - `the_dispatch_picks_the_normalizer_by_agent`: a Claude line through `moa_agents::normalize` equals `claude::normalize(line, &last_assistant_text)`. The same payload marked Codex goes by Codex's rules: an `Interrupt` gives `TurnInterrupted` under Codex and `None` under Claude.
  - `a_claude_line_has_no_codex_home_on_the_wire`: `serde_json::to_string(&HookLine{agent: Claude, env: HookEnv::default(), …})` holds no `codex_home`, and a line without the key decodes with `codex_home: None`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-agents`. Expected: compile errors.
- [ ] **Step 3: Implement**, then make finding F1's one edit.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-agents -p moa-core`, then clippy as in Task 1. Every test of `tests/normalize.rs` passes with no assertion changed.
- [ ] **Step 5: Commit.** `git commit -m "v1: the Codex normalizer, tested on the experiment's payloads made anonymous"`.

### Task 4: `moa hook codex` and the daemon's dispatch by kind

**Files:**
- Modify: `crates/moa/src/hook.rs` (`run`, `hook_claude` becomes `hook_agent`, `CODEX_KEPT`, `parse_payload` takes its kept list, `pick_brain` takes the kind, the module doc)
- Modify: `crates/moa-daemon/src/session.rs` (`on_hook`), `crates/moa-daemon/src/core_task/mod.rs` (`drain_once`): both call `moa_agents::normalize(&line)`.
- Test: `crates/moa/tests/hook.rs` (new tests only); `crates/moa/src/hook.rs` unit tests (new ones only)

**Interfaces:**
- Consumes: Task 3's `moa_agents::normalize`, `HookEnv.codex_home`; Task 1's `config::agent_store`.
- Produces:
  - `run` dispatches `args[2]`: `claude` gives `hook_agent(AgentKind::Claude, at_ns, args[3] == "--from-spike")`, `codex` gives `hook_agent(AgentKind::Codex, at_ns, false)`, and any other word does nothing. It still exits 0 silently.
  - The env:
    - For Claude, exactly today's fields, with `codex_home: None`.
    - For Codex: `moa_session`, `moa_brain`, `codex_home` (`CODEX_HOME`), `tmux` and `tmux_pane`, with `claude_config_dir` and `claude_session_id` none.
  - `const CODEX_KEPT: [&str; 11] = ["hook_event_name", "session_id", "cwd", "transcript_path", "tool_name", "source", "turn_id", "agent_id", "model", "status", "error"];`. `KEPT` stays as it is, for Claude.
  - `fn parse_payload(input: &[u8], kept: &[&str]) -> Option<Value>`.
  - `fn pick_brain(paths, agent: AgentKind, env, payload, config)`: the store is `canonical(agent_store(agent, <codex_home or claude_config_dir>, home))`.
  - `HookLine.agent` is the kind.
  - SessionStart still waits up to a second and prints the context when there is one. For Codex there is none in this slice (Task 1).
- No `claude::normalize(` call is left in `crates/moa-daemon`: the spool's drain and the live socket share `moa_agents::normalize`.

- [ ] **Step 1: Write the failing tests** (`crates/moa/tests/hook.rs`, its `listen` / `hook_command` helpers, with `hook codex` as the arguments):
  - `a_codex_hook_line_names_its_agent_and_store`: `CODEX_HOME=<root>/.codex-c`, `MOA_SESSION=s-1`, `MOA_BRAIN=default`. The line's `params.agent` is `codex`, `env.codex_home` is the store, and `env` has no `claude_config_dir` even with `CLAUDE_CONFIG_DIR` set.
  - `a_claude_hook_line_has_no_codex_home`: `hook claude` with `CODEX_HOME` set gives `params.env` with no `codex_home` key.
  - `without_moa_brain_a_codex_hook_routes_by_codex_home`: moa.toml with two brains, `acct-c` (store `<root>/.codex-c`) sending everything to `work`. Unset `MOA_BRAIN` with `CODEX_HOME` set reaches `work`'s socket. Unset `CODEX_HOME` with an account on `<home>/.codex` reaches that account's brain.
  - `a_huge_codex_payload_keeps_its_turn_and_marks`: a cut `PostToolUse` keeps `turn_id`, `agent_id`, `model` and `moa_cut`.
  - `an_unknown_agent_word_sends_nothing`: `hook gemini` gets no line and exits 0, with nothing printed.
  - Unit: `a_claude_cut_keeps_only_its_old_fields`: a cut Claude `StopFailure` with an `error` keeps no `error`, as today.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa -E 'test(hook)'`. Expected: FAIL.
- [ ] **Step 3: Implement.** Check `grep -rn "claude::normalize(" crates/moa-daemon`: no hit.
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa -p moa-daemon -E 'test(hook) | test(spool) | test(drain)'`, then clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: moa hook codex, and the daemon normalizes each line by its kind"`.

### Task 5: The Codex launch flags

**Files:**
- Create: `crates/moa-agents/src/codex/launch.rs`, exported from `codex/mod.rs`; `toml.workspace = true` and `shell-words.workspace = true` in `crates/moa-agents/Cargo.toml`.
- Modify: `crates/moa-core/src/state.rs` (`Deps.codex_flags`), `crates/moa-daemon/src/run.rs` (fills it from the same `exe` the session plugin is written with)
- Test: new `crates/moa-agents/tests/codex_launch.rs`

**Interfaces:**
- Produces:
  - `pub const EVENTS: [&str; 9]`, the subscribed events in the Global Constraints' order.
  - `pub fn launch_flags(exe: &Path) -> Vec<String>`: the list in the Global Constraints, exactly.
  - In `Deps`: `pub codex_flags: Vec<String>`, documented "The flags every Codex session is started with (`moa_agents::codex::launch_flags`): the tracking hooks on the command line". Default: empty.

- [ ] **Step 1: Write the failing tests:**
  - `the_flags_are_exactly_these`: `launch_flags("/opt/moa/bin/moa")` equals the Global Constraints' list word for word.
  - `every_hook_flag_is_toml_codex_reads`: for each `-c hooks.<E>=<v>`, `toml::from_str::<toml::Table>(&format!("v = {v}"))` parses. `v[0].hooks[0]` has `type = "command"` and `command = "/opt/moa/bin/moa hook codex"`. `SessionStart` has `timeout = 5`, `Interrupt` `timeout = 3`, and the other seven `async = true`. `<E>` runs through `EVENTS`.
  - `a_moa_path_with_spaces_and_quotes_survives_toml_and_the_shell`: exe `/tmp/my moa/"q"/moa`. The parsed `command`, read with `shell_words::split`, gives `["/tmp/my moa/\"q\"/moa", "hook", "codex"]`.
  - `no_flag_trusts_a_folder_or_names_a_session`: no word contains `projects`, `--session-id` or `--name`.
  - `unsubscribed_events_have_no_hook`: no word names `SessionEnd`, `SubagentStart`, `SubagentStop`, `PreCompact` or `PostCompact`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-agents -E 'test(flag) | test(hook) | test(trusts)'`. Expected: compile errors.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-agents -p moa-core -p moa-daemon`, then clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: the flags a Codex session starts with"`.

### Task 6: A Codex account opens sessions (open, the picker, `send new`, the worktree popup)

**Files:**
- Modify: `crates/moa-core/src/ops/launch.rs`:
  - `launcher_of`.
  - `open`: the session row by kind, a conversation only for Claude, the window by kind.
  - `tab_window`, factored out of `new_window`.
  - `CodexSpec` and `codex_window`.
  - The resume refusal's sentence in `check`.
  - `ONLY_CLAUDE` goes.
- Modify: `crates/moa-core/src/central/launch.rs` (`spec_on`, `MOA_ON_CLAUDE`), `crates/moa-daemon/src/run.rs` (`fill_launchers`)
- Test: new `crates/moa-core/tests/codex_open.rs`; new tests appended to `crates/moa-core/tests/central_account.rs` and `crates/moa-daemon/src/run_tests.rs`; the intended edits to `open.rs` and `resume.rs` named in the Global Constraints

**Interfaces:**
- Consumes: Task 1's `NOT_STARTED`; Task 5's `Deps.codex_flags`.
- Produces:
  - `launcher_of(name, acct)`: no kind check. It refuses with `format!("can't find {} for {name}: set its launcher in moa.toml", acct.kind)`. Every caller keeps calling it, so `open`, `check_open`, the worktree popup's `takes`/`eligible`/`account_for`, `send new` and the picker all take a Codex account with a launcher.
  - `pub const MOA_ON_CLAUDE: &str = "moa's agent runs on Claude accounts for now";`. `spec_on` refuses `acct.kind != AgentKind::Claude` with it before `launcher_of`. So `spec`, `others` and `/account` never take a Codex account.
  - `const NO_CODEX_RESUME: &str = "moa can't resume a Codex session yet; start a new one with moactl open";`. `check` refuses with it where it refused `ONLY_CLAUDE`. Seam: slice 2 replaces this with Codex's resume.
  - `fn tab_window(title: &str, folder: &str) -> Cmd`: `new-window -d -P -F OPENED_FORMAT -n <literal tab name> -c <literal folder> -t =moa:`. Both arms start from it, and Claude's line stays byte for byte.
  - `pub(crate) struct CodexSpec<'a> { pub id: SessionId, pub title: &'a str, pub folder: &'a str, pub store: &'a Path, pub launcher: &'a Path, pub prompt: Option<&'a str> }`.
  - `pub(crate) fn codex_window(state: &State, conn: u64, spec: &CodexSpec) -> Effect`: the Global Constraints' line, tokened `TmuxToken::Open(spec.id)`, with the prompt after `--` only when non-empty.
  - `open` for a Codex account saves:
    - `Session { agent_kind: AgentKind::Codex, activity: Idle, activity_why: Some(NOT_STARTED), … }`, the rest as for Claude: `last_seen_at == created_at`, so sleep's "never heard from" keeps an idle new tab awake.
    - No `Change::Conversation`.
    - The same `opened {title} with {name}` row.
  - `fill_launchers(config, path)`: each account with no launcher takes `which(kind.as_str(), path)`, looked up once per kind.
- `send new`, the picker and `worktree.new` need no code of their own: they go through `open` and `check_open`.

- [ ] **Step 1: Write the failing tests** (`codex_open.rs`, TOML: `acct-a`, `acct-c`, `acct-n` (Codex, no launcher), `acct-h` (Codex, store `~/.codex`), `open_account = "acct-a"`; `Deps.codex_flags = moa_agents::codex::launch_flags(Path::new("/opt/moa/bin/moa"))`):
  - `a_codex_open_sends_codex_with_its_flags`: `open --account acct-c` on Lantern gives one `new-window` whose `line()` is `… -t =moa: -e CODEX_HOME=<home>/.codex-c -e MOA_SESSION=<id> -e MOA_BRAIN=default /opt/codex -C <home>/private/lantern --no-daemon --no-alt-screen --dangerously-bypass-hook-trust -c 'hooks.SessionStart=…' … -c check_for_update_on_startup=false`, written out in full in the test. It has no `--name`, `--session-id` or `--plugin-dir`, and `check()` is `Ok`.
  - `a_codex_session_has_no_conversation_and_isnt_started_yet`: the commit holds the session (`agent_kind` Codex) and the `ui` row, and no conversation. `display_state` is `(Idle, "not started yet")`, with no `NeedsYou` session event.
  - `codex_home_is_set_even_for_codexs_default_store`: `acct-h` gives `-e CODEX_HOME=<home>/.codex`, with no `/usr/bin/env -u`.
  - `a_first_prompt_rides_after_dashdash`: `prompt: "tidy the notes"` makes the line end `-- 'tidy the notes'`. An empty prompt adds nothing.
  - `a_codex_account_without_a_launcher_names_codex` (Review Focus 4): `open --account acct-n` gives `can't find codex for acct-n: set its launcher in moa.toml`. `worktree.accounts` for Lantern doesn't list `acct-n`. With `open_account = "acct-n"`, `send new … --task <Lantern task>` gives the same sentence.
  - `a_codex_open_account_opens_codex_from_the_picker_and_send_new` (Review Focus 4): with `open_account = "acct-c"`, `Op::SessionOpen { account: None, .. }` gives a Codex line. `Op::Send { session: "new", text: "check the import", task: Some(<Kiln task>) }` gives a Codex line ending `-- 'check the import'`.
  - `the_worktree_popup_lists_codex_accounts`: `worktree.accounts` for Lantern's folder gives `pick` `acct-a`, and `accounts` holds `acct-c` and `acct-h` after it, in the config's order.
  - `resuming_a_codex_session_says_not_yet`: a snapshot Codex session asleep with conversation `C1` on `~/.codex-c` gets `moa can't resume a Codex session yet; start a new one with moactl open`.
  - `central_account.rs` (Review Focus 4):
    - `a_codex_moa_account_is_refused_and_never_offered`: `moa_account = "acct-c"` makes `spec` refuse with `moa's agent runs on Claude accounts for now`, and `others(state, acct-a)` holds no `acct-c`.
    - `a_codex_open_account_leaves_moas_agent_on_claude`: `moa_account = "acct-a"` with `open_account = "acct-c"` makes `spec` `Ok`, its `CLAUDE_CODE_EXECUTABLE` `/opt/claude`.
  - `run_tests.rs`: `a_codex_account_finds_codex_on_the_path`: a bin folder with `claude` and `codex` gives `acct-x` the bin's `codex` and the Claude accounts the bin's `claude`. The existing `fill_launchers` test is unchanged and passes.
  - The intended edits: delete `open_refuses_a_codex_account` and the `acct-x` row of `check_open_and_open_refuse_alike`; set `resume_refuses_a_codex_store`'s sentence to `NO_CODEX_RESUME`'s.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -p moa-daemon -E 'test(codex) | test(launcher) | test(account)'`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-core -p moa-daemon -p moa-agents`, then clippy as in Task 1. `open_sends_one_new_window_with_the_env` and every other Claude open test pass unchanged.
- [ ] **Step 5: Commit.** `git commit -m "v1: a Codex account opens sessions from every place a Claude one does"`.

### Task 7: The trust read and its need

**Files:**
- Create: `crates/moa-agents/src/codex/trust.rs`, exported from `codex/mod.rs`
- Modify: `crates/moa-core/src/model.rs` (`Trust`), `state.rs` (`Deps.codex_trust`, `State.trust_at`), `effect.rs` (`TimerKey::Trust`, and the `Input::Timer` arm in `core.rs` beside `Sleep`'s), `core.rs` (`codex::run` at the end of `handle`, after `sleep::run`), `codex.rs` (below), `ops/launch.rs` (`bind` commits `codex::on_bind`'s change with the binding), `hooks.rs` (nothing new: `event_of` already asks `tells_nothing`), `crates/moa-daemon/src/run.rs` (`fn codex_trust(store: &Path, root: &Path) -> Trust`, which calls `moa_agents::codex::trust(store, root, moa_platform::canonical)`, given to `Deps`); any exhaustive match on `TimerKey` in the daemon
- Test: new `crates/moa-agents/tests/codex_trust.rs`; new `crates/moa-core/tests/codex_trust.rs`

**Interfaces:**
- Consumes: Task 1's `NOT_STARTED`; Task 2's `tells_nothing`; Task 6's Codex `open`; `crate::worktree::main_checkout`.
- Produces:
  - `#[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum Trust { Trusted, NoEntry, Unknown }` in `model.rs`.
  - `pub fn trust(store: &Path, root: &Path, canonical: fn(&Path) -> PathBuf) -> Trust` in `moa_agents::codex`. It reads `<store>/config.toml` and never writes it:
    - No file is `NoEntry`: Codex will ask.
    - Unreadable, not UTF-8, not TOML, or `projects` that isn't a table is `Unknown`.
    - Under `[projects]`, the key whose `canonical(Path::new(key)) == canonical(root)` decides: `trust_level = "trusted"` is `Trusted`, and any other value or shape is `Unknown`. No such key is `NoEntry`.
  - In `Deps`: `pub codex_trust: fn(&Path, &Path) -> Trust`, documented "Whether Codex has folder `root` trusted in store `store`'s `config.toml`; read only". Default `|_, _| Trust::Unknown`.
  - In `moa_core::codex`:
    - `pub const TRUST_NEED: &str = "Codex is asking whether to trust this folder";`
    - `pub const TRUST_POLL_MS: i64 = 2_000;`
    - `pub(crate) fn trust_root(state: &State, folder: &Path) -> PathBuf`: `canonical(main_checkout(folder, is_dir).unwrap_or(folder))`.
    - `pub(crate) fn on_bind(state: &State, s: &Session) -> Option<Change>`. For a Codex session that is `Live`, `Idle`, has why `NOT_STARTED` and whose account is listed: `(deps.codex_trust)(&acct.store, &trust_root(start_cwd))`. On `NoEntry` it gives `Change::Session` with `activity: NeedsPermission`, `activity_why: TRUST_NEED`, and no time moved. Committed with the binding, its `event_of` is `NeedsYou`, so it toasts.
    - `pub(crate) fn run(state: &mut State, now: &Now, fired: bool, fx: &mut Vec<Effect>)`. When `fired`, it reads again for each live Codex session showing the trust need (`NeedsPermission` with why `TRUST_NEED`). `Trusted` or `Unknown` brings it back to `Idle` with why `NOT_STARTED`, in one commit. Then it rearms `TimerKey::Trust` at `now + TRUST_POLL_MS` while any session still shows it, else cancels (`effect::rearm` with `State.trust_at`). It reads nothing when not fired.
    - `tells_nothing` gains: `before` is the trust need and `after` doesn't need you; or `after` is Codex `Idle` with why `NOT_STARTED`. So trusting, or the first prompt, never says "finished".
  - The first event clears the need through the ordinary transition, and the tab's end makes the session asleep: neither needs code of its own.

- [ ] **Step 1: Write the failing tests:**
  - `moa-agents/tests/codex_trust.rs` (tempdir store; `canonical` is `std::fs::canonicalize` falling back to the path) (Review Focus 5):
    - `a_trusted_entry_is_trusted`; `no_file_is_no_entry`; `no_projects_or_another_folder_is_no_entry`.
    - `an_entry_spelled_through_a_link_is_the_folder`: key `<tmp>/link`, a symlink to the root.
    - `an_entry_of_another_kind_gives_no_warning`: `trust_level = "untrusted"`, `trust_level = 1`, `"<root>" = "x"`.
    - `a_file_moa_cant_read_gives_no_warning`: invalid UTF-8, `projects = [`, `projects = "x"`, `config.toml` a directory.
    - `the_file_is_never_written`: its bytes and mtime are the same after ten reads.
  - `moa-core/tests/codex_trust.rs` (on Task 6's TOML; `codex_trust` set per test from a `thread_local` `Cell<Trust>` that also records the last `root`):
    - `an_untrusted_folder_needs_you_once_bound_with_a_toast` (`NoEntry`):
      - After `open`, the session is `(Idle, "not started yet")`.
      - After the pane answer binds it: `(Waiting, "Codex is asking whether to trust this folder")`, one `NeedsYou` session event, still no conversation, and a `SetTimer` for `TimerKey::Trust` at now + 2000.
    - `a_trusted_folder_or_an_unreadable_config_reads_not_started_yet` (`Trusted`, then `Unknown` on a second brain): stays `(Idle, "not started yet")`, with no timer.
    - `the_root_is_the_main_checkout_for_a_worktree`: open in `<home>/private/lantern/.claude/worktrees/x` with `is_dir` true for `<home>/private/lantern/.git`. The recorded root is the canonical `<home>/private/lantern`. Outside any repository it is the folder itself.
    - `once_codex_writes_the_entry_the_need_turns_into_not_started_yet`: with the need shown, the cell becomes `Trusted` and `Input::Timer(TimerKey::Trust)` fires. The session is back to `(Idle, "not started yet")`, with no `Finished` session event and the timer cancelled.
    - `while_the_entry_is_missing_the_timer_reads_again`: a fire with `NoEntry` keeps the need and rearms.
    - `the_first_event_clears_the_need_quietly`: `SessionStarted` gives `Idle` and no `Finished` event. On another brain, `Prompted` gives `Working`.
    - `the_tabs_end_leaves_it_asleep`.
    - `nothing_is_read_for_claude`: `codex_trust` panics if called, and a Claude open and bind pass.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-agents -p moa-core -E 'test(trust)'`. Expected: compile errors.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-agents -p moa-core -p moa-daemon`, then clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: a folder Codex hasn't trusted shows as needing you; moa only reads config.toml"`.

### Task 8: The `fake-codex` stand-in

**Files:**
- Create: `crates/moa-testkit/src/fake.rs` (the stand-ins' shared parts, moved out of `fake-claude.rs`: `in_temp`, the hook runner with its timeout and group kill, the script loader), `crates/moa-testkit/src/bin/fake-codex.rs`
- Modify: `crates/moa-testkit/src/bin/fake-claude.rs` (uses `fake.rs`; behaviour identical), `crates/moa-testkit/src/lib.rs` (`pub mod fake;`, `fake_codex`, `write_codex_script`, the constants), `crates/moa-testkit/Cargo.toml` (`[[bin]] name = "fake-codex"`, `toml.workspace = true`)
- Test: new `crates/moa-testkit/tests/fake_codex.rs`

**Interfaces:**
- Produces:
  - `pub fn in_temp(path: &Path) -> bool`
  - `pub fn run_hook(command: Command, stdin: &str, env: &[(String, String)], timeout: Option<Duration>) -> Vec<u8>`: what it printed, empty when it was killed at its timeout.
  - `pub fn load_script(var: &str, default_file: &str) -> Option<Vec<FakeStep>>`: `None` when there is no file. fake-claude keeps its `[SessionStart]` default.
  - In `lib.rs`:
    - `pub fn fake_codex() -> PathBuf`
    - `pub fn write_codex_script(dir: &Path, steps: &[FakeStep])`: writes `.fake-codex.jsonl`.
    - `pub const FAKE_CODEX_LAUNCH: &str = ".fake-codex.launch";`
    - `pub const FAKE_CODEX_FIRST_ID: &str = "01b00000-0000-7000-8000-000000000001";`
- What `fake-codex` does, as Codex 0.179.0 did in the experiment:
  - **Arguments.** It takes `--no-daemon`, `--no-alt-screen`, `--dangerously-bypass-hook-trust`, `-C <dir>` (it changes to it), `-c <key>=<value>` (repeatable), and `-- <prompt>` or one positional prompt.
    - An unknown flag exits 2 with `fake-codex: unknown flag`.
    - A `-c hooks.<Event>=<v>` whose `v = <v>` isn't TOML with `[{hooks=[{type="command",command=<string>,…}]}]` exits 3 with `fake-codex: bad -c hooks.<Event>`.
    - Other `-c` keys are kept and ignored.
  - **The launch record.** First it writes `<cwd>/.fake-codex.launch`, one JSON line `{"argv": […], "codex_home", "moa_session", "moa_brain"}`, only inside the temp dir.
  - **Ids.** The conversation is `.fake-codex.id` in the folder, else `FAKE_CODEX_FIRST_ID`. Turn ids are `01b00000-0000-7000-8000-0000000000a<n>`, counting from 1.
  - **Payloads.** Each holds `session_id`, `turn_id` (every event but `SessionStart`), `cwd`, `hook_event_name`, `model: "gpt-test"`, `permission_mode: "default"`, and `transcript_path` `<CODEX_HOME or $HOME/.codex>/sessions/2026/01/01/rollout-2026-01-01T09-00-00-<id>.jsonl`, never written. A step's own fields go over these, so a step can set `agent_id`, `model` or `turn_id`.
  - **Hooks.** It fires only events that have a `-c hooks.<Event>`. It runs each hook as Codex does: `/bin/sh -c <command>`, the payload on stdin, the process's env, killed at its `timeout`. It waits for each hook, `async` or not, before the next step, so a test's order holds. `SessionStart`'s stdout is appended to `.fake-codex.context`.
  - **Laziness.** Nothing fires before the first prompt. A `UserPromptSubmit` step, or a launch prompt, in a conversation that has had no `SessionStart` fires `SessionStart { source: "startup" }` first.
  - **Turns.** A `UserPromptSubmit` with no `turn_id` field starts a new turn when none runs, else carries the running one: a steer. `Stop` and `Interrupt` end the turn. Any other event carries the running turn, or a fresh one when none runs.
  - **The script.** `<cwd>/.fake-codex.jsonl` (`FAKE_CODEX_SCRIPT` overrides it) holds `FakeStep`s:
    - `Hook`, `Sleep`, `Wait`, `Hang`, `Die` (exit 1) and `Exit` (exit 0 with no hook: moa subscribes no SessionEnd).
    - `Answer`, `Run` and `Clear` panic with `fake-codex doesn't do <step>` (slices 2 and 3 add what they need).
    - With no script, it fires nothing and hangs, as a Codex tab idles before its first prompt.
  - A launch prompt fires `SessionStart` then `UserPromptSubmit { prompt }` before the script.

- [ ] **Step 1: Write the failing tests** (`fake_codex.rs`; runs the binary directly, no tmux, in a temp folder; the hook command is `/bin/sh` text that appends its stdin and a newline to `<dir>/seen.jsonl`):
  - `it_records_its_launch_and_fires_a_lazy_start`: argv `-C <dir> --no-daemon -c hooks.SessionStart=… -c hooks.UserPromptSubmit=… -c hooks.Stop=…`, script `UserPromptSubmit {prompt: "tidy the notes"}`, `Stop {last_assistant_message: "All tidy."}`, `Exit`:
    - `.fake-codex.launch` holds the argv and `CODEX_HOME`.
    - `seen.jsonl` holds `SessionStart` (`source` `startup`, no `turn_id`), `UserPromptSubmit` (turn `…a1`) and `Stop` (turn `…a1`), all under `FAKE_CODEX_FIRST_ID` with the payload keys above.
  - `a_second_prompt_mid_turn_is_a_steer`: two `UserPromptSubmit` steps then `Stop` share turn `…a1`. A third prompt gets `…a2`.
  - `only_events_with_a_hook_fire`: with no `-c hooks.Stop`, a `Stop` step writes nothing.
  - `a_launch_prompt_fires_start_then_prompt`: `-- check the import`.
  - `bad_flags_and_bad_hooks_exit_non_zero`: `--frobnicate` exits 2, and `-c 'hooks.Stop=[{'` exits 3.
  - `with_no_script_it_sends_nothing`: still running after 300 ms with `seen.jsonl` absent, then killed by the test.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run --workspace -E 'binary(fake_codex)'` (`--workspace` builds the stand-in binaries). Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** together with fake-claude's users: `nix develop --command cargo nextest run --workspace -E 'binary(fake_codex) | binary(hooks_e2e) | binary(asks_e2e)'`, then clippy as in Task 1.
- [ ] **Step 5: Commit.** `git commit -m "v1: fake-codex, a stand-in that hooks like Codex"`.

### Task 9: Codex end to end on real tmux

**Files:**
- Create: `crates/moa/tests/codex_e2e.rs`
- Modify: `crates/moa/tests/worktree_e2e.rs` (one new test; no existing one changes)

**Interfaces:**
- Consumes: everything above. From `common`: `TempBrain`, `open`, `came_up`, `moactl_ok`, `ls_row`, `ls_display`, `events`, `session_pane`, `wait_for`. From `moa_testkit`: `fake_codex`, `write_codex_script`, `FAKE_CODEX_LAUNCH`.
- `codex_e2e.rs`'s rig writes moa.toml:
  - Brain `default`, folders `<root>/work`, `open_account = "acct-c"`.
  - `acct-a`: Claude, store `<root>/.claude-a`, launcher fake-claude.
  - `acct-c`: Codex, store `<root>/.codex-c`, launcher fake-codex.

  `trust(dir)` writes `<root>/.codex-c/config.toml` with `[projects."<canonical dir>"]` and `trust_level = "trusted"`, as Codex writes it. Every wait is for what moa shows, never a fixed time.

- [ ] **Step 1: Write the failing tests:**
  - `a_codex_session_opens_and_shows_its_true_state`: `work/lantern` is trusted, and its script is gate 1, `UserPromptSubmit {prompt: "tidy the notes"}`, gate 2, `PermissionRequest {tool_name: "Bash"}`, gate 3, `PostToolUse {tool_name: "Bash"}`, `Stop {last_assistant_message: "All tidy."}`, `Hang`.
    - `moactl --json open --bg <dir> --account acct-c`. `ls`: `display` `idle`, `why` `not started yet`, `conversation` null, `account` `acct-c`.
    - `.fake-codex.launch`: its argv holds `-C <dir>`, `--no-daemon`, `--no-alt-screen`, `--dangerously-bypass-hook-trust`, nine `hooks.` words and `check_for_update_on_startup=false`. Its `codex_home` is `<root>/.codex-c`, and its `moa_session` is the id.
    - Gate 1: `working` with why `tidy the notes`, and the conversation is `FAKE_CODEX_FIRST_ID`.
    - Gate 2: `waiting` with why `permission: Bash`.
    - Gate 3: `done` with why `All tidy.`.
    - `tmux kill-window` on its tab: `asleep`.
  - `a_folder_codex_hasnt_trusted_needs_you_until_it_does`: `work/kiln`, no entry, no script. It shows `waiting`, why `Codex is asking whether to trust this folder`. The test then writes the entry, and it shows `idle`, why `not started yet`.
  - `send_new_starts_codex_with_the_text`: the project `lantern` on `work/lantern` (trusted), a task in it. `moactl send new "check the import" --task <id>` opens a session under `acct-c`. Its argv ends `--`, `check the import`, and it shows `working`, why `check the import`.
  - `a_question_outlives_its_turn_and_esc_is_idle`. The script:
    - `UserPromptSubmit`, `PreToolUse {tool_name: "request_user_input_async", tool_input: {questions: [{title: "Red or blue?", options: ["Red", "Blue"]}]}}`, the same `PostToolUse`, `Stop {last_assistant_message: "I sent the poll."}`;
    - gate 1, `UserPromptSubmit {prompt: "red"}`, `PreToolUse {tool_name: "Bash"}`, `Interrupt`, `Hang`.

    It shows `question` with why `Red or blue?`. After gate 1 it shows `idle` with why `interrupted`, and `events(…, "turn.interrupted")` is 1.
  - `worktree_e2e.rs`: `the_popup_lists_a_codex_account_and_opens_codex_in_the_worktree`. `rig_with(TERM_SIZE, <acct-c table, launcher fake-codex, store <root>/.codex-c>)`, and `config.toml` trusts the main checkout of `lantern(&r)`. After Lantern's first session under `acct-a`:
    - `w` opens the popup with `account › acct-a`, and `SHIFT_TAB` shows `account › acct-c`.
    - Name `codex try`, then Enter.
    - The session titled `codex-try` has `account` `acct-c`, `display` `idle` and `why` `not started yet`: trust is keyed on the main checkout. Its folder holds `.fake-codex.launch`.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run --workspace -E 'binary(codex_e2e) | test(codex_account)'`. Expected: FAIL.
- [ ] **Step 3: Fix what they find.** A failure that comes once is hammered alone with a counter before anything changes.
- [ ] **Step 4: Run everything:** `scripts/verify`. Expected: every step passes (the tmux 3.4 step skips where 3.4 isn't installed).
- [ ] **Step 5: Commit.** `git commit -m "v1: Codex sessions end to end: open, not started yet, trust, turns, the popup"`.

---

## Where this plan differs from the design, or decides what it left open

- **Codex's words are new `HookKind` variants, not fields on existing ones.**
  - The design's map has `TurnStarted` "carrying the turn id". But adding a field to `TurnStarted`, or a `turn`/`thread` to `HookEnvelope`, would change dozens of Claude test literals (about 70 variant literals and 23 envelope literals).
  - So the normalizer emits `Prompted { turn, prompt }`, `SubagentNeedsPermission`, `SubagentCleared` and `TurnInterrupted`, and the core turns them into the shared kinds (`TurnStarted`, a core-made `Steered`, `NeedsPermission`, `NeedsCleared`) before the shared path runs.
  - The question tool is a plain `NeedsAnswer`. Its outliving rule is "for a Codex session, `NeedsCleared` and `TurnEnded` don't clear `NeedsAnswer`", which needs no memory and survives a restart.
- **The running turn and a need's thread are kept in memory** (`State.codex`), not in the session row: a field there would change every `Session` literal in the tests. After a daemon restart or a core reload, a steer is taken for a new turn, and a subagent's permission can be cleared by any thread's event. Both are rare, and both are shown no worse than Claude's states.
- **The reviewer's events are dropped in the normalizer** ("changes nothing", call 11), so its model requests can't clear the permission it is reviewing. A subagent's model request with no need of its own commits nothing.
- **A question's reply is never a new turn**: it is applied as a steer showing `answered its question`, and changes no ask. When no turn runs, its turn becomes the running one.
- **An interrupt doesn't set `last_turn_end_at` and isn't announced as finished.** The user pressed Esc in front of it. Leaving the trust need, and coming back to "not started yet", are quiet too (`codex::tells_nothing`). These are Codex-only guards in `event_of`; Claude can't reach them.
- **The trust read happens when the tab is bound, not before the launch.** Nothing about the launch depends on it. Read at the bind, the need is a change to a session that exists, so `event_of` gives `NeedsYou` and the toast comes with it. Read at `open`, a new row gives `Started` and no toast.
- **"Reads the file again when it changes" is a 2-second poll** (`TimerKey::Trust`), armed only while a trust need shows. The core can't watch files, and a watcher in the daemon would mean an input per account and a watch set that follows the sessions.
- **A missing `config.toml` counts as "no entry"** (the need shows): a fresh Codex folder has trusted nothing, and Codex asks. Only a file that exists and can't be read, or an entry of another kind, gives no warning.
- **The trust root is `main_checkout(folder)`, else the folder.** That is right for moa's worktrees (inside `<main>/.claude/worktrees`) and for plain folders. A worktree of another tool, outside its repository, may show a false need that clears at its first event. It errs towards "needs you", never towards a calm look.
- **`CODEX_KEPT` is a list of its own.** Adding `error` or `model` to Claude's `KEPT` would change what a cut Claude payload keeps.
- **PreToolUse is subscribed without a matcher.** The experiment never tried one under `-c`, and a wrong matcher fails silently. The normalizer filters by `tool_name`, at the cost of one async hook per tool call.
- **Slice 1's seams for slices 2 and 3:**
  - A Codex session is never "free", so asks and `send` to it wait in line and drop as for a busy peer: nothing is ever typed into a Codex tab in this slice.
  - Its SessionStart gets no peers note.
  - moa never puts it to sleep on its own (`can't be resumed yet`): sleep closes the tab, and resume is slice 2's. This is the controller's addition to the plan: without it an idle Codex tab would be closed with no way back in moa.
  - Its resume is refused with `moa can't resume a Codex session yet; start a new one with moactl open`.
  - `fake-codex` refuses `Answer`, `Run` and `Clear`.
  - The upgrade notice, tab recognition (`pane_agent`), `agent_runs`, adopt and `ls`'s untracked list stay Claude-only.

## Where the design is wrong about the code

- **The design asks to change `caller_store` and `State::store_of` for the per-kind store.** Both are called with no kind, by Claude tests among others (`config.rs`, `panes.rs`). So kind-aware siblings are added (`agent_store`, `store_of_kind`), the old ones delegate to them, and only the Codex-reachable callers move: `rotated`, `account_of`, `moa hook`.
- **"HookEnv gains `codex_home`" forces one edit to a Claude test literal** (finding F1). With `skip_serializing_if`, the Claude wire line stays byte for byte.
- **Sleep on the tab's end is already kind-blind** (`hooks::pane_gone`), and needs no code.
- **Reconcile already keeps a tracked binding whose tab and tag are still there without inspecting the agent.** So a running Codex session survives a daemon restart in slice 1. Only a lost binding, or a late event for an asleep session (`wake::look`, which uses `claude::pane_agent`), needs slice 2's tab recognition. Until then such a session stays asleep while its tab runs on.
- **Asks to agents are already a bracketed paste with Enter half a second later** (`asks::deliver`). What Codex adds is only the "after a turn has ended" rule, which is slice 3's. The design's "nothing in the core changes for that path" holds only once that rule exists. That is why slice 1 makes Codex sessions never free.
- **`send new`, the picker and the worktree popup need no Codex code.** They go through `open` and `check_open`, so the `launcher_of` split and `open`'s kind arm are enough.
