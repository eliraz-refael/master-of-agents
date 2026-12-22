# A Codex Session Is a Session, Slice 3 ("Talk to It") Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a Codex session takes part in asks and sends as a Claude session does. An ask or a `send` to a Codex session is pasted into its tab once the tab sits at its prompt after a turn, and the turn's end answers it. A Codex agent is told about `moactl` at its start, can run it without an approval each time, and moa knows who is asking. Claude's path does not change.

**Architecture:**
- **When a Codex tab can take text** is one question, asked of the session's row and its binding: moa started the tab, and the last event moa applied since the tab was bound was a turn's end or an interrupt. It replaces slice 1's "a Codex session is never free". The row and the binding are saved, so the answer survives a restart of moa's daemon.
- **Asks move on the events Codex sends,** in `asks::hooked`, beside Claude's rules: a steer is read as a prompt is (its marker is a receipt, any other message into a turn that is answering an ask ends that ask), an interrupt ends the ask its turn was answering, and a question's reply changes no ask.
- **The note a Codex agent gets at its start** is its own text in `moa_agents::codex`, since there is no skill behind it. `peers_note` picks by the session's kind.
- **moa's rules file** (`<store>/rules/moa.rules`) is written through the core's existing `Effect::WriteFile`, before the launch that needs it, and only when its text differs from what is there.
- **`fake-codex` learns to answer what is pasted and to run a command,** sharing fake-claude's code for both, so the end-to-end tests run asks both ways in real tmux.

**Tech Stack:** Rust, serde JSON, nextest, insta; real-tmux e2e in `crates/moa/tests` with `fake-codex` and `fake-claude`.

**Spec:** `docs/superpowers/specs/2026-12-20-moa-codex-sessions-design.md`. This plan builds Build order step 3. Section 5 binds it, with section 3's "A steer", "The question" and "`TurnInterrupted`", calls 14, 15 and 21, the user's decision 2 (the rules file: yes), and "Known limits". The experiment it cites as S1 to S17 is `docs/superpowers/research/8-codex-spike.md`. Left to slice 4: Codex rows in the conversation index and `moactl resume <id>` for a conversation moa never saw.

## Global Constraints

- **Claude's path is unchanged.** Every existing Claude test passes untouched: its peers note and where tests read it (`moa_core::peers::PEERS_NOTE`), when a Claude session is free, how its asks move, its caller id. A Claude test that has to be edited is a finding to report in the PR, not a snapshot to accept. Any such edit stops the task.
- **Codex tests this plan replaces** (slice 1's "not yet" tests, in `crates/moa-core/tests/codex.rs`):
  - `a_codex_session_takes_no_ask_or_send_yet` is replaced by Task 2's tests.
  - `a_codex_start_gets_no_peers_note_yet` is replaced by Task 1's `a_codex_start_gets_the_codex_note`.
  - Codex launch tests (`codex_open.rs`, `codex_resume.rs`, `codex_adopt.rs`) that list a launch's effects gain Task 5's `WriteFile`; nothing else in them changes.
- **When a Codex tab takes text** (call 14). All of:
  - the session is live and its binding is `tracked` (moa started the tab, so its hooks reach moa);
  - its activity is `Idle` (a failed request is not a turn's end for Codex, so `Failed` is not enough);
  - the last event applied was a turn's end (`activity_at == last_turn_end_at`, both set) or an interrupt (`activity_why == "interrupted"`);
  - that event is not older than the binding (`activity_at >= bound_at`);
  - and everything today's rule asks of any session (nothing in flight to it, nothing typed there waiting, not unheard).
- **How text goes in** is unchanged and the same for both kinds: one bracketed paste (`asks::deliver`), Enter `ASK_ENTER_MS` (500 ms) later, pressed only while the tab still takes text. moa never sends Esc to a tab, and no code in this plan adds one.
- **Sentences the user or an agent sees, verbatim** (`{label}` is the session's label):
  - `{label}'s turn was interrupted`: the reason of a `failed` ask whose turn the user stopped with Esc
  - `{label} moved on before answering`: the existing sentence, now also when another message comes into the turn that was answering
  - Kept as they are: `stayed busy`, `no receipt (a dialog or copy mode had the pane)`, `{label}'s turn failed`, every other ask sentence.
- **The Codex note** (`moa_agents::codex::PEERS_NOTE`), verbatim:
  ```
  moa: you can message the other agents in this cockpit, and moa itself, with `moactl`.
  moa's rules let `moactl peers`, `ask`, `asks` and `reply` run outside the sandbox without
  asking. If one is still blocked ("Operation not permitted"), run it again with escalated
  permissions.
  - `moactl peers` lists them: handle, label, state, folder. `moactl ask NAME "TEXT"` asks
    one and waits for the reply, up to 9 minutes. NAME is a handle, a session's title, or
    `moa`.
  - Ask only for what only that agent knows: what it's doing, what it decided, what it
    found. What you can read yourself (files, git, the web), read yourself. An ask takes the
    other agent's whole turn.
  - Keep the question short and self-contained, with full paths: the other agent hasn't seen
    your conversation. An ask is at most 8000 characters.
  - "no reply yet" means it's still open: `moactl reply ID` waits again. An error means no
    answer will come: carry on without it, or tell the user. `moactl asks` lists recent
    asks.
  - A message starting `[moa · message from NAME · ask #N]` is an ask to you: answer it in
    one reply, that turn. Your final message of the turn goes back to NAME as the answer.
    Don't ask NAME anything back while you answer.
  ```
  It says nothing of a Bash timeout: Codex's shell tool has none to set (S8).
- **The rules file** (`moa_agents::codex::MOA_RULES`), verbatim, at `<store>/rules/moa.rules`:
  ```
  # moa's own rules: they let a Codex agent in a moa tab message its peers without an
  # approval each time. moa rewrites this file when its text changes; yours is default.rules.
  prefix_rule(pattern=["moactl", "peers"], decision="allow")
  prefix_rule(pattern=["moactl", "ask"], decision="allow")
  prefix_rule(pattern=["moactl", "asks"], decision="allow")
  prefix_rule(pattern=["moactl", "reply"], decision="allow")
  ```
  One rule each, since whether a pattern takes alternatives is not verified. It is the only file moa writes in a Codex account's folder; moa never reads or writes `default.rules` or anything else there.
- **Made-up names in tests:** as slices 1 and 2 (`acct-a` Claude, `acct-c` Codex on `~/.codex-c` with launcher `/opt/codex`). Folders are the typical brain's. Ids are made up.
- **Hard project rules:**
  - Cargo only via `nix develop --command …`. Tests write under /tmp only.
  - Never touch the live tmux servers (`-L moa`, `-L moa-work`), anything under `~/.local/*/moa*` or `~/.config/moa`.
  - Never run the real `claude`, the real adapter or the real `codex`, and never read or touch `~/.codex`: `fake-claude`, `stub-acp`, `fake-codex` and temp folders only.
  - Never modify `spike/`. No blanket `cargo insta accept`: read each changed snapshot, then accept it.
  - Public MIT repo: no machine, employer or account specifics, made-up names only.
  - Reuse before writing: search for an existing helper first (test helpers too: `tests/common/asks.rs`, `tests/common/codex.rs`, `asks_e2e.rs`'s and `codex_e2e.rs`'s rigs). A duplicated logic block is an Important review finding.
  - Log lines hold ids and fixed sentences only: never a prompt, a message, a path or a question.
  - Commit messages in the repo's style (`v1: …`), each ending with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

1. **Text pasted into a tab that isn't at its prompt.** A new tab, a resumed tab that has shown nothing, a tab at the trust screen, a tab whose request failed, a Codex moa didn't start (no hooks, so no event ever), and a session whose row says "finished" from before it slept and was resumed: none takes an ask or a send. A wrong paste lands in a start screen or a dialog. Pinned in Task 2.
2. **The user types in the half second between the paste and its Enter.** Their Enter submits the pasted ask with their own words, as a new turn or as a steer. The marker is still the receipt, the Enter moa owes is held while the turn runs, and the ask is not typed twice. Pinned in Tasks 2 and 3.
3. **A second message into a turn that is answering an ask.** The turn's one Stop answers only the last message, so the ask fails with "moved on before answering" and is never answered with the other message's reply. A question's reply and a steer that carries the ask's own marker are not such a message. Pinned in Task 3.
4. **The rules folder as moa finds it.** No `rules/` folder yet, the file already there with moa's text (nothing is written), with older text (rewritten), unreadable (written, and a failed write is logged and never stops the launch), the store a symlink. `default.rules` is never touched. Pinned in Task 5.
5. **`CODEX_THREAD_ID` that points somewhere else.** `MOA_SESSION` wins when both are set. An id of a conversation moa doesn't know, or one that belongs to a Claude session, names nobody. A `moactl` run after `/new`, before the new conversation's first event, is still the tab's session by `MOA_SESSION`. Pinned in Task 4.

---

### Task 1: Each kind has its own peers note

**Files:**
- Create: `crates/moa-agents/src/codex/note.rs` (exported from `codex/mod.rs`).
- Modify: `crates/moa-agents/src/claude/mod.rs` (the Claude note's text moves here), `crates/moa-core/src/peers.rs`, `crates/moa-core/src/hooks.rs` (`run`).
- Test: `crates/moa-core/tests/codex.rs`, unit tests in `peers.rs`.

**Interfaces:**
- Produces: `pub const moa_agents::claude::PEERS_NOTE: &str` (today's text, byte for byte) and `pub const moa_agents::codex::PEERS_NOTE: &str` (Global Constraints). `moa_core::peers::PEERS_NOTE` stays, as a re-export of Claude's, so every test that reads it compiles untouched.
- `pub(crate) fn peers_note(kind: AgentKind, launched: bool) -> Option<String>`: the kind's note when moa launched the agent, else none.
- `hooks::run` answers a `SessionStarted` of either kind: the `!codex::is_codex` filter goes, and the kind is the resolved session's.
- The compile-time checks in `peers.rs` stay for Claude's note. For Codex's, a unit test: the note says `9 minutes` and `8000`, which are `ASK_WAIT_DEFAULT_MS` and `ASK_TEXT_MAX`.

- [ ] **Step 1: Write the failing tests.**
  - `a_codex_start_gets_the_codex_note` (replaces `a_codex_start_gets_no_peers_note_yet`): a Codex `SessionStarted` under the session's own `MOA_SESSION`, sent as a request, is answered `{"context": <the Codex note>}`.
  - `every_codex_start_gets_the_note`: a second start under a new conversation id (`/new`) is answered with it again.
  - `the_codex_note_names_moas_limits`: the unit test above.
  - Claude's `hooks.rs` and `open.rs` note tests pass untouched.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'binary(codex) | test(peers)'`. Paste the failing output in the report.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core -p moa-agents -p moa-daemon`, `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`, `nix develop --command cargo fmt --check` and `scripts/io-crates`.
- [ ] **Step 5: Commit.** `v1: a Codex agent is told about its peers at its start`.

### Task 2: A Codex tab takes text only at its prompt after a turn (core)

**Files:**
- Modify: `crates/moa-core/src/codex.rs` (`at_prompt`), `crates/moa-core/src/names.rs` (`is_free_once`), `crates/moa-core/src/asks.rs` (`takes_enter`).
- Modify: `docs/superpowers/specs/2026-12-20-moa-codex-sessions-design.md` ("Known limits").
- Test: `crates/moa-core/tests/codex_asks.rs` (new), reusing `tests/common/asks.rs` and `tests/common/codex.rs`.

**Interfaces:**
- Produces: `pub(crate) fn codex::at_prompt(s: &Session, b: &PaneBinding) -> bool`, the Codex half of Global Constraints' "When a Codex tab takes text" (the tracked binding, `Idle`, the last event, not older than the binding).
- Produces: `pub(crate) fn State::takes_text(&self, id: SessionId) -> bool` in `names.rs`: for a Claude session `Idle | Failed`, as today; for a Codex session `codex::at_prompt` with its binding. `is_free_once` uses it in place of its activity match and the `agent_kind != Codex` line, and `asks::takes_enter` becomes a call to it, so a paste and its Enter go by one rule.
- Nothing else in `asks.rs` changes in this task.

- [ ] **Step 1: Write the failing tests** in `codex_asks.rs`. Add to `tests/common` what is missing (a Codex session bound to a tracked pane in the asks rig), not to the test file.
  - `an_ask_is_typed_once_the_codex_tab_has_ended_a_turn`: a Codex session bound and not started; an ask to it stays `pending` and nothing is typed. Its first prompt and its turn's end arrive: the ask is `sent`, its text pasted into the tab (`asks::typed`), and its Enter goes at the next timer.
  - `a_send_is_typed_at_the_prompt_after_a_turn`: the same for `Op::Send`.
  - `an_interrupted_codex_tab_takes_text`: a turn started, then `TurnInterrupted`: free.
  - `a_codex_tab_not_at_its_prompt_takes_nothing` (Review Focus 1), each with a pending ask and a timer fired: (a) not started yet; (b) the row says a turn ended, and the binding is newer than that end (slept and resumed); (c) the trust need shows; (d) a request failed (`TurnFailed`); (e) the binding is not `tracked`; (f) a `SessionStarted` was the last event; (g) an open question (`NeedsAnswer` held over the turn's end). Nothing is typed in any.
  - `a_restart_of_moa_keeps_a_codex_tab_askable`: a Codex session whose turn ended, then `Input::Reload` with the same rows: an ask is typed.
  - `the_enter_is_held_while_a_codex_turn_runs` (Review Focus 2): the ask is pasted, a `Prompted` under a new turn id arrives before the Enter is due: no Enter goes while it works; after its `TurnEnded` one Enter goes, and the ask is not pasted again.
  - Claude's `asks.rs` and `asks_interleave.rs` pass untouched.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'binary(codex_asks)'`. Paste the failing output in the report.
- [ ] **Step 3: Implement.** In the design's "Known limits" add: "**A Codex moa didn't start takes no ask or send.** It runs without moa's hooks, so moa never sees a turn end in it. `moactl restart` brings it under moa." and "**An ask to a Codex tab waits for a turn to end there.** A tab just opened or resumed takes none until its first turn is over; an ask whose wait runs out first is dropped (`stayed busy`)."
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core` (every Claude test unchanged), clippy and fmt.
- [ ] **Step 5: Commit.** `v1: an ask or a send reaches a Codex tab at its prompt after a turn`.

### Task 3: Asks move on what Codex sends (core)

**Files:**
- Modify: `crates/moa-core/src/asks.rs` (`hooked`), `crates/moa-core/src/central/reports.rs` (`queued`).
- Test: `crates/moa-core/tests/codex_asks.rs`.

**Interfaces:**
- `asks::hooked` gains:
  - `HookKind::Steered { prompt }`: when `prompt` is `codex::ANSWERED` (a question's reply), nothing. Otherwise exactly what a `TurnStarted { prompt }` does: an ask being answered whose marker the prompt holds is left; one being answered whose marker it doesn't hold fails, `{label} moved on before answering`; with none being answered, the marker's ask is received (`receipt`). One arm for both kinds of prompt, not a copy.
  - `HookKind::TurnInterrupted`: the ask being answered fails, `{label}'s turn was interrupted`.
- `asks::heard_from` is unchanged: a text moa entered at a tab at its prompt starts a new turn, never a steer.
- `reports::queued`: a `TurnEnded` that leaves the session `NeedsAnswer` (a Codex question held over the turn's end) queues no `turn_ended` report: its `needs_you` report already says what the session waits on. No Claude turn's end leaves `NeedsAnswer`, so Claude's reports are unchanged.
- Decided here, since the design is silent: a turn that asked the user a question and ended while answering an ask answers that ask with its last message. The asker is not held until the user replies.

- [ ] **Step 1: Write the failing tests.**
  - `a_marker_in_a_steer_is_the_asks_receipt`: an ask `sent` to a Codex session; a `Prompted` under the running turn's id whose prompt holds the marker: `received`. The turn's `TurnEnded` answers it with its message.
  - `another_message_into_the_turn_ends_the_ask` (Review Focus 3): received, then a steer without the marker: `failed`, `{label} moved on before answering`; the turn's end answers nothing.
  - `a_questions_reply_changes_no_ask`: received, then a `Prompted` whose prompt starts with the reply mark: still `received`, and the turn's end answers it.
  - `a_steer_with_the_asks_own_marker_changes_nothing`: received, the same marker again in a steer: still `received`.
  - `an_interrupt_leaves_the_ask_unanswered`: received, then `TurnInterrupted`: `failed`, `{label}'s turn was interrupted`, and the waiting request hears it.
  - `an_ask_a_failed_request_ended_stays_ended`: received, `TurnFailed` (`failed`, `{label}'s turn failed`), then `NeedsCleared` and `TurnEnded`: the row is unchanged.
  - `a_turns_end_over_a_held_question_queues_no_turn_report`: a question open, the turn ends: no `turn_ended` report row is saved, and the `needs_you` one stays.
  - `a_turn_that_asked_a_question_still_answers_its_ask`: received, a question asked, the turn ends: the ask is `answered` with the turn's message.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'binary(codex_asks)'`. Paste the failing output in the report.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core`, clippy and fmt.
- [ ] **Step 5: Commit.** `v1: a steer, an interrupt and a question's reply move a Codex session's asks`.

### Task 4: moa knows which Codex agent is asking

**Files:**
- Modify: `crates/moa-core/src/state.rs` (`CallerInfo`, `State::caller`), `crates/moa/src/ctl.rs` (`Here::caller`).
- Test: `crates/moa-core/src/state/tests.rs` beside the caller tests there; `crates/moa/tests/ctl.rs` if it already checks what `moactl` sends.

**Interfaces:**
- `CallerInfo` gains `pub codex_thread: Option<String>`, `#[serde(default)]`, read by `moactl` from `CODEX_THREAD_ID` (empty is none).
- `State::caller`: `MOA_SESSION` first, then `claude_session` (both as today), then `codex_thread` through `conversation_of_agent(AgentKind::Codex, id)`.
- If the protocol's schema snapshot lists `CallerInfo`, its change is expected: read it, then accept that one snapshot.

- [ ] **Step 1: Write the failing tests** (Review Focus 5).
  - `a_codex_thread_id_names_its_session`: no `MOA_SESSION`, a `codex_thread` that is a Codex session's conversation: that session.
  - `moa_session_wins_over_a_codex_thread_id`: both set and naming different sessions: `MOA_SESSION`'s.
  - `a_codex_thread_id_nobody_has_names_nobody`: an unknown id, and an id that is a Claude session's conversation: `Unknown`, by folder.
  - A `CallerInfo` JSON without the field still parses.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'test(caller) | test(codex_thread)'`. Paste the failing output in the report.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core -p moa -E 'not binary(/_e2e$/)'`, clippy and fmt.
- [ ] **Step 5: Commit.** `v1: moactl says which Codex conversation is asking`.

### Task 5: moa's rules file in a Codex account's folder

**Files:**
- Create: `crates/moa-agents/src/codex/rules.rs` (exported from `codex/mod.rs`).
- Modify: `crates/moa-core/src/codex.rs`, `crates/moa-core/src/ops/launch.rs` (every place a Codex agent is launched: open, resume, restart; find them through `Starts::Codex`).
- Modify: `docs/superpowers/specs/2026-12-20-moa-codex-sessions-design.md` (section 5: the rules are four, one a verb).
- Test: `crates/moa-core/tests/codex_open.rs`, `crates/moa-core/tests/codex_resume.rs`; unit tests in `rules.rs`.

**Interfaces:**
- Produces: `pub const moa_agents::codex::MOA_RULES: &str` (Global Constraints) and `pub fn moa_agents::codex::rules_file(store: &Path) -> PathBuf` (`<store>/rules/moa.rules`).
- Produces: `pub(crate) fn codex::rules_write(state: &State, store: &Path) -> Option<Effect>`: reads the file with `Deps::read_text`; `None` when it holds `MOA_RULES` exactly; else `Effect::WriteFile { path, text: MOA_RULES, req: None }`. A read that fails is treated as a file that differs.
- A Codex launch puts that effect before the launch's own effects, so the file is there when Codex starts (the daemon runs a `WriteFile` before the effects after it, creates the folder, and follows a symlink). A write that fails is logged by the daemon as any `WriteFile`'s is, and the launch goes on.
- Nothing is written for a Claude launch, for an adopt (moa starts nothing), or when no Codex session is launched.

- [ ] **Step 1: Write the failing tests** (Review Focus 4). The tests swap `Deps::read_text` for one that answers from a table.
  - `a_codex_launch_writes_moas_rules_first`: no file; `open` on `acct-c`: a `WriteFile` to `~/.codex-c/rules/moa.rules` (canonical, as the store is) with the exact text, before the launch's `Effect::Tmux` in the effects.
  - `rules_already_there_are_not_written_again`: the file holds `MOA_RULES`: no `WriteFile`.
  - `older_rules_are_rewritten`: other text: written.
  - `rules_that_cant_be_read_are_written`: the read fails: written, and the launch's effects are all there.
  - `a_resume_writes_them_too`, in `codex_resume.rs`.
  - `a_claude_launch_writes_no_rules`: `open` on `acct-a` has no `WriteFile`.
  - In `rules.rs`: every line of `MOA_RULES` is a comment or one `prefix_rule(pattern=["moactl", "<verb>"], decision="allow")`, the verbs are exactly `peers`, `ask`, `asks`, `reply`, and each is a verb the Codex note names.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -p moa-agents -E 'binary(codex_open) | binary(codex_resume) | test(rules)'`. Paste the failing output in the report.
- [ ] **Step 3: Implement.** In the design's section 5, the sentence on the file's rule becomes: one `prefix_rule` for each of `moactl`'s peer verbs.
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core -p moa-agents -p moa-daemon`, clippy, fmt and `scripts/io-crates`.
- [ ] **Step 5: Commit.** `v1: moa's own rules file lets a Codex agent ask its peers without an approval`.

### Task 6: fake-codex answers what is pasted, and runs a command

**Files:**
- Modify: `crates/moa-testkit/src/fake.rs` (what both stand-ins share), `crates/moa-testkit/src/bin/fake-claude.rs` (uses the shared code; its behaviour unchanged), `crates/moa-testkit/src/bin/fake-codex.rs`, `crates/moa-testkit/src/lib.rs` (the steps' docs).
- Test: `crates/moa-testkit/tests/fake_codex.rs`; `crates/moa-testkit/tests/fake_claude.rs` passes untouched.

**Interfaces:**
- Moved to `moa_testkit::fake`, used by both binaries: putting the terminal in raw mode with bracketed paste on, reading the pane's input until a paste ends and an Enter follows, and running a command while recording `{argv, code, stdout, stderr}` to a run file. One copy of each.
- `fake-codex` `Answer { reply }`: reads the next paste and its Enter, fires `UserPromptSubmit` with the pasted text (a new turn when none runs, else a steer of the running one, as its `fire` already decides), then `Stop` with `last_assistant_message: reply`. A script with an `Answer` puts its terminal in raw mode with bracketed paste on as it starts.
- `fake-codex` `Run { argv }`: runs `argv` in its folder with its environment plus `CODEX_THREAD_ID=<its conversation id>` (S8), and records to `<cwd>/.fake-codex.run`. Exported as `moa_testkit::FAKE_CODEX_RUN`.
- `Clear` still panics in `fake-codex`.

- [ ] **Step 1: Write the failing tests** in `fake_codex.rs`, with the kill-on-drop guard `moa_testkit::Owned` and `ended_within` (no test may hang).
  - `an_answer_fires_the_pasted_prompt_and_its_stop`: in a pty, a script `[Hook UserPromptSubmit, Hook Stop, Answer]`; a bracketed paste and an Enter are written to it: the recorded events end with a `UserPromptSubmit` whose `prompt` is the pasted text and a `Stop` whose `last_assistant_message` is the reply, under one new turn id.
  - `an_answer_mid_turn_is_a_steer`: `[Hook UserPromptSubmit, Answer]`: the pasted prompt carries the running turn's id.
  - `a_run_sees_the_conversation_id`: `Run` of `/bin/sh -c 'echo $CODEX_THREAD_ID'`: the run file's stdout is the conversation id.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-testkit -E 'binary(fake_codex)'`. Paste the failing output in the report.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-testkit`, clippy and fmt.
- [ ] **Step 5: Commit.** `v1: fake-codex answers a pasted prompt and runs a command`.

### Task 7: Asks both ways, end to end

**Files:**
- Modify: `crates/moa/tests/codex_e2e.rs`; helpers both this file and `asks_e2e.rs` need move to `crates/moa/tests/common`, not copied.

**Interfaces:**
- Consumes everything above. Real tmux on a private socket under /tmp, `fake-codex` as `acct-c`'s launcher and `fake-claude` as `acct-a`'s, as the rigs there already do.

- [ ] **Step 1: Write the tests.** Each is run alone five times before the report.
  - `a_claude_session_asks_a_codex_one_and_hears_back`: a Codex session opened with a prompt, its script ending that turn and then `Answer`; a Claude session whose script runs `moactl ask <the Codex session> "…"`: the Claude run's stdout holds the reply, and `moactl asks` shows the ask answered.
  - `a_codex_session_asks_a_claude_one_and_hears_back`: the reverse, with `fake-codex`'s `Run`: its run file holds the reply, and the ask's row names the Codex session as the asker.
  - `an_ask_waits_until_the_codex_tab_ends_a_turn`: a Codex session opened with no prompt; an ask to it is `pending` and its tab shows no marker; the script's gate opens, a prompt and its end fire, and the ask is answered.
  - `a_send_reaches_a_codex_session`: after a turn ended, `moactl send` to it: its `Answer` takes the text, and `moactl ls` shows the session with it.
  - `a_codex_agent_gets_the_note_and_the_rules_file`: after the first prompt, the context `fake-codex` recorded is the Codex note, and `<store>/rules/moa.rules` in the temp store holds `MOA_RULES`.
- [ ] **Step 2: Run them.** `nix develop --command cargo nextest run -p moa -E 'binary(codex_e2e)'`, then each new test alone five times. A failure that is a product bug is reported with its evidence, not worked around in the test.
- [ ] **Step 3: Run the neighbours:** `nix develop --command cargo nextest run -p moa -E 'binary(asks_e2e) | binary(codex_e2e) | binary(hooks_e2e)'`, clippy and fmt.
- [ ] **Step 4: Commit.** `v1: asks between a Claude and a Codex session, end to end`.
