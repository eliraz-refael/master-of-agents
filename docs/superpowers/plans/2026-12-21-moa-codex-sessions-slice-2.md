# A Codex Session Is a Session, Slice 2 ("Keep It") Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a Codex session survives everything a Claude session survives. It goes to sleep and comes back on its own conversation (`moactl resume`, a focus, a send to a sleeping session), a session that never got a conversation comes back fresh, a resume Codex can't serve says so, a Codex tab stays bound through a restart of moa's daemon, a Codex started by hand is adopted by its id and restarted under moa, and a tab closed behind moa's back goes to sleep. Claude's path does not change.

**Architecture:**
- **Recognising a Codex tab** is `moa_agents::codex::pane_agent`, beside Claude's. The daemon's `inspect_pane` asks both, so every look at a tab's process (`Deps::inspect`) can answer "Codex, on this store, started for this session, resumed on this conversation". The core's proofs (`agent_runs`, `tag_proves`, the tab scan of a resume, `ls`'s list of agents nobody tracks, `adopt`) stop asking "is it Claude" and ask "is it the session's kind".
- **Resume branches on the kind in one place,** `ops/launch.rs::check`, and what it hands on (`Checked`) says which agent to start. Claude's arm is today's code. Codex's arm needs no project slot and no transcript: the folder is the session's start folder, the conversation's file is looked for by name only, and a missing name does not refuse. A Codex session with no conversation is started fresh in the same session.
- **A failed resume is told by the tab's end,** since a resumed Codex sends nothing until its first prompt. The core remembers, in `State.codex`, that a tab was opened by a resume by id and has not been heard from. If its agent goes while that still holds, the session is marked `resume_failed` and the feed says why.
- **A bound tab that a full listing no longer shows is gone,** whatever its kind. That closes slice 1's known limit (a Codex tab killed with tmux's own commands stayed live until moa restarted).

**Tech Stack:** Rust, serde JSON, nextest, insta; real-tmux e2e in `crates/moa/tests` with `fake-codex`.

**Spec:** `docs/superpowers/specs/2026-12-20-moa-codex-sessions-design.md`. This plan builds Build order step 2. Sections 6 and 8 bind it, with calls 5, 7, 8, 10, 17, 18 and 25, and "Known limits". The experiment it cites as S1 to S17 is `docs/superpowers/research/8-codex-spike.md`. Left to slices 3 and 4: the peers note, the paste rules (`is_free_once` stays as it is), `rules/moa.rules`, Codex rows in the conversation index and `moactl resume <id>` for a conversation moa never saw (`conversation_index`, `importable` and `import_found` stay Claude's).

## Global Constraints

- **Claude's path is unchanged.** Every existing Claude test passes untouched: Claude's launch line, its resume checks and their sentences, its reconcile and adopt. A Claude test that has to be edited is a finding to report in the PR, not a snapshot to accept. The edits this plan expects:
  - `crates/moa-core/tests/resume.rs::resume_refuses_a_codex_store` keeps its setup (a Claude conversation recorded in a Codex account's store) and expects the kinds sentence, `acct-x isn't a Claude account, so it can't resume a Claude conversation` (Task 3).
  - The test in `crates/moa-core/tests/codex_open.rs` that expects `moa can't resume a Codex session yet; start a new one with moactl open` is deleted: Task 3's `a_sleeping_codex_session_resumes_on_its_conversation` takes its place.
  - `crates/moa-core/tests/codex.rs::moa_never_sleeps_a_codex_session_yet` is replaced by Task 3's `moa_sleeps_an_idle_codex_session`.

  Any other one stops the task.
- **The resume launch** (Codex arm), in this order:
  ```
  new-window -d -P -F 'P #{pane_id} #{pane_pid}' -n <tab> -c <folder> -t =moa:
    -e CODEX_HOME=<store> -e MOA_SESSION=<id> -e MOA_BRAIN=<brain>
    <launcher> resume <conversation id> <codex_flags…> -c tui.resume_cwd="session" [-- <prompt>]
  ```
  `resume <conversation id>` comes right after the launcher (S14). There is no `-C`. `<codex_flags>` is `Deps::codex_flags`, unchanged from slice 1. `-c` and `tui.resume_cwd="session"` are two argv words; the second is `moa_core::codex::RESUME_CWD`. `<folder>` is the session's `start_cwd`, else its `cwd`. No trust flag is ever passed.
- **A Codex session with no conversation is resumed fresh:** slice 1's open line exactly (`<launcher> -C <folder> <codex_flags…> [-- <prompt>]`), in the same session.
- **Sentences the user sees, verbatim** (`{name}` and `{other}` are account names):
  - `Codex stopped before the conversation came back: it may have no such conversation in {name}'s folder; start it fresh with moactl open`: a failed resume, as an activity row from moa
  - `its conversation is in {other}'s folder, not {name}'s; moa won't resume it under the wrong account`: the existing sentence, now also for a Codex conversation's file name found in another Codex account's folder
  - `{name} isn't a Codex account, so it can't resume a Codex conversation` and `{name} isn't a Claude account, so it can't resume a Claude conversation`: the kinds don't match
  - `moa can't tell which conversation that Codex runs; pass its id with --id`: adopting a Codex whose command line names none
  - `not started yet`: a resumed Codex tab, until its first event (as an opened one)
  - Gone: `moa can't resume a Codex session yet; start a new one with moactl open`.
  - Kept as they are: `resumed {title} in {cwd}`, `restarted {title} under moa`, `it's already running in tab {pane}; adopt it with moactl adopt {pane}`, every Claude sentence.
- **What a Codex process looks like** (S14): argv[0]'s last path part is `codex` (a profile's wrapper script `exec`s the binary, argv unchanged, no `node`). Its children (`codex-code-mode-host`, MCP servers, the commands it runs) are not Codex. The conversation is the word right after a `resume` that is argv[1], never the word after `fork`. The store is `CODEX_HOME`, else `<home>/.codex`.
- **Made-up names in tests:** as slice 1 (`acct-a` Claude, `acct-c` Codex on `~/.codex-c` with launcher `/opt/codex`, `acct-h` Codex on `~/.codex`); a second Codex account is `acct-d` on `~/.codex-d`. Folders are the typical brain's. Ids are made up (`01b00000-0000-7000-8000-…`).
- **Hard project rules:**
  - Cargo only via `nix develop --command …`. Tests write under /tmp only.
  - Never touch the live tmux servers (`-L moa`, `-L moa-work`), anything under `~/.local/*/moa*` or `~/.config/moa`.
  - Never run the real `claude`, the real adapter or the real `codex`, and never read or touch `~/.codex`: `fake-claude`, `stub-acp`, `fake-codex` and temp folders only.
  - moa reads no Codex transcript: the name check lists directories and compares file names, nothing more. moa writes nothing into a Codex folder.
  - Never modify `spike/`. No blanket `cargo insta accept`: read each changed snapshot, then accept it.
  - Public MIT repo: no machine, employer or account specifics, made-up names only.
  - Reuse before writing: search for an existing helper first (test helpers too: `tests/common/codex.rs`, `codex_e2e.rs`'s rig, `reconcile_e2e.rs`, `sleep_e2e.rs`). A duplicated logic block is an Important review finding.
  - Log lines hold ids and fixed sentences only: never a prompt, a message, a path or a question.
  - Commit messages in the repo's style (`v1: …`), each ending with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

1. **A resumed tab that says nothing for a long time, then ends.** A resumed Codex sends no event until its first prompt and can sit at the trust screen. Closing it by hand, a `moactl sleep` or `close`, or moa's own sleep is not a failed resume: only its agent going by itself while nothing was heard marks `resume_failed`. And an event one millisecond before the end clears the mark for good. Pinned in Task 4.
2. **A listing that failed, or came before the first one.** "A bound tab the listing doesn't show is gone" must never fire on a listing that didn't parse, on a link that just connected and has not been reconciled, for a binding of another server, or for a session whose launch is still waiting. A wrong hit puts a running session to sleep. Pinned in Task 2.
3. **Two Codex accounts, and a conversation's file in the other one's folder.** With one Codex account nothing is listed at all. With two, the session's own folder is looked at first, and only a name found in the other and not in its own refuses. A name found nowhere (Codex is moving its layout) launches. An id that isn't `safe_id` never reaches a directory listing or the command line. Pinned in Task 3.
4. **A hand-started Codex in a shell moa opened, quit, and another typed in the same shell.** The adopted binding is proven at each later look: by `resume <id>` on its command line, else by its start time. The second Codex is not the session's. Pinned in Task 5.
5. **Something named `codex` that isn't the agent.** `codex-code-mode-host`, a script `codex.sh`, `node …/codex`, `codex fork <id>` (a new conversation, so it names none), `codex resume` with no id (the picker), `codex exec resume <id>`: none gives a wrong conversation. Pinned in Task 1.

---

### Task 1: Recognise a Codex tab

**Files:**
- Create: `crates/moa-agents/src/codex/agent.rs` (exported from `codex/mod.rs`).
- Modify: `crates/moa-agents/src/claude/agent.rs` only to share what both kinds need (the leading `K=V` and `env` words, `last_component`): move them to a place both use, Claude's behaviour unchanged. `crates/moa-platform/src/proc.rs` (the kept environment names gain `CODEX_HOME`). `crates/moa-daemon/src/inspect.rs` (both kinds).
- Test: unit tests in `codex/agent.rs`; `crates/moa-daemon/src/inspect.rs`'s tests; the proc reader's own test beside its `CLAUDE_CONFIG_DIR` one.

**Interfaces:**
- Produces: `pub fn moa_agents::codex::pane_agent(argv: &[String], env: &[(String, String)]) -> Option<PaneAgent>`: `kind: AgentKind::Codex`, `store_dir` from `CODEX_HOME`, `conversation` as in Global Constraints, `moa_session`, `moa_brain`, `title` (`MOA_TITLE`) and `group` (`MOA_GROUP`) as Claude's, `started_at: None`. Leading `K=V` words and `env` (with `-i`, `-u NAME`) are read as Claude's reads them.
- `inspect_pane`: the start command and each process are read as Claude first, then as Codex. `merge` works for either kind (the two views of one tab are always the same kind in practice; when they differ the process's wins whole, with nothing taken from the start command).
- Consumed by Tasks 2, 3 and 5 through `Deps::inspect`.

- [ ] **Step 1: Write the failing tests.**
  - `a_codex_argv_is_a_codex_agent`: `["/nix/store/x/bin/codex", "--no-daemon", "-C", "/tmp/lantern"]` with env `CODEX_HOME=/tmp/codex-c`, `MOA_SESSION=S`, `MOA_BRAIN=default` gives kind Codex, that store, session and brain, no conversation.
  - `resume_names_the_conversation`: `["codex", "resume", "01b0…01", "--no-daemon"]` names `01b0…01`.
  - `what_isnt_the_agent_or_names_no_conversation` (Review Focus 5): `codex-code-mode-host --listen …`, `codex.sh`, `node /x/codex` and `bash codex` are `None`; `codex fork 01b0…01`, `codex resume` alone, `codex resume --last`, `codex exec resume 01b0…01` and `codex --no-daemon resume` (not argv[1]) are Codex with no conversation.
  - `leading_assignments_and_env_are_read`: `["env", "-u", "CODEX_HOME", "CODEX_HOME=/s", "codex"]` gives store `/s`; an empty `CODEX_HOME` is none.
  - Daemon: `inspect_pane` on a start command `codex resume X` with no such process is an agent of kind Codex naming `X`; Claude's existing inspect tests pass untouched.
  - Proc reader: `CODEX_HOME` is kept, as `CLAUDE_CONFIG_DIR` is.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-agents -p moa-daemon -p moa-platform -E 'test(codex) | test(inspect) | test(proc)'`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-agents -p moa-daemon -p moa-platform` and `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`, and `scripts/io-crates`.
- [ ] **Step 5: Commit.** `v1: a tab running Codex is recognised by its process`.

### Task 2: A Codex tab is proven, kept through a restart, and missed when it goes (core)

**Files:**
- Modify: `crates/moa-core/src/reconcile.rs` (`agent_runs`, `tag_proves`), `crates/moa-core/src/ops/sessions.rs` (`untracked`, `account_label`), `crates/moa-core/src/core.rs` and `crates/moa-core/src/tmux/link.rs` (the listing rule), `crates/moa-core/src/hooks.rs` (`rotated_in_its_tab`), `crates/moa-core/src/codex.rs` (`remember`).
- Modify: `docs/superpowers/specs/2026-12-20-moa-codex-sessions-design.md` ("Known limits").
- Test: `crates/moa-core/tests/codex_reconcile.rs` (new), `crates/moa-core/tests/codex.rs`.

**Interfaces:**
- `agent_runs(state, id, agent, cwd, started_by)` takes an agent of the session's own kind (`agent.kind == session.agent_kind`), never another's. For Claude it is today's code. For Codex:
  - an agent naming a conversation is the session's when the session has that conversation;
  - else an agent whose `MOA_SESSION` names the session is the session's (design §6: a session whose first prompt hasn't come has no conversation, and `MOA_SESSION` is proof enough);
  - else, as Claude's rule, by start time (`started_by`), the store (`state.store_of_kind(Codex, …)` against the session's account's store when it has no conversation, else its current conversation's) and the folder.
- `tag_proves`: its last arm takes an agent of the session's kind instead of Claude only.
- `untracked` (the agents `ls` lists for `adopt`) takes Codex agents too; `account_label` takes the agent's kind so a Codex with no `CODEX_HOME` is labelled by `<home>/.codex`.
- **The listing rule.** When the refresh lists come back on the link's own connection and rebuild the topology (the three lists parsed; `rebuild` returned `Some`), and the tabs are reconciled, every pane binding of this server's generation whose pane the new topology doesn't have, and whose session has no launch waiting, is treated as `hooks::pane_gone` treats an exit: the binding goes and a live session goes to sleep, in one commit for all of them. It applies to every kind and to untracked bindings too. One log line per input: `{n} tabs were gone from the listing; their sessions were put to sleep`. A refused write is logged as the pane exit's is.
- `rotated_in_its_tab` gives a session only when its kind is the event's agent's (`codex::is_codex(state, id) == (env.agent == AgentKind::Codex)`).
- `codex::remember`: a `SessionStarted` whose source is `Compact` keeps `mem.question` and `mem.turn` (the activity is kept across it, so what it rests on is too).

- [ ] **Step 1: Write the failing tests.** `codex_reconcile.rs` reuses `tests/common/codex.rs` (add what is missing there, not in the test file: a Codex session bound to a pane, and an `inspect` that answers a Codex `PaneAgent` for a pid).
  - `a_codex_tab_is_kept_through_a_reconnect`: a tracked binding of a live Codex session with no conversation, its pane listed, a new connection's reconcile: kept, still live, `not started yet`, nothing inspected.
  - `an_unbound_codex_tab_is_bound_by_its_moa_session`: no binding, an untagged tab whose agent is Codex with `MOA_SESSION` naming a sleeping Codex session with no conversation: bound, tracked, live, tagged.
  - `a_codex_agent_never_proves_a_claude_session`, and the reverse: the tab is not bound.
  - `an_adopted_codex_is_proven_by_its_conversation_then_its_start_time`: an untracked binding is kept while its agent names one of the session's conversations; one naming none is kept only if it started by the binding's time, on the session's store, in its folder; a Claude in that tab lets it go.
  - `ls_lists_a_codex_nobody_tracks`: an untagged tab running Codex in this brain's folder is listed with its account (`acct-c` by `CODEX_HOME`, `acct-h` with none).
  - `a_bound_tab_gone_from_the_listing_goes_to_sleep`: a Codex session and a Claude session, each bound and listed; a refresh without the Codex one's pane: its binding is gone and it is asleep, the Claude one untouched; the log line says 1.
  - `a_listing_that_cant_be_trusted_sleeps_nobody` (Review Focus 2): the same with (a) a refresh whose pane list failed, (b) a link connected but not reconciled, (c) a binding of another generation, (d) the missing pane's session still launching: nothing changes.
  - In `codex.rs`: `a_claude_start_in_a_codex_tab_never_rotates_it` (a Claude `SessionStarted { Clear }` with no slot, from the pane a Codex session is bound to, is not that session's), `a_compaction_keeps_the_open_question` (question open, a permission asked, a `Compact` start, the permission cleared: asking the question again), `a_reply_clears_the_open_question` (question open, a prompt starting with the reply mark, then the turn ends: finished, not asking).
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'binary(codex_reconcile) | binary(codex)'`.
- [ ] **Step 3: Implement.** In the design's "Known limits", remove the bullet "A tab killed with tmux's own commands stays live until moa restarts" and add: "**After moa's daemon restarts, a message typed into a running turn reads as a new turn.** The running turn's id is kept in memory only."
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core -p moa-daemon` (every Claude test unchanged) and clippy.
- [ ] **Step 5: Commit.** `v1: a Codex tab is proven by its process, and a tab gone from the listing goes to sleep`.

### Task 3: Resume a Codex session (core)

**Files:**
- Create: `crates/moa-agents/src/codex/rollout.rs`.
- Modify: `crates/moa-core/src/state.rs` (`Deps`), `crates/moa-core/src/codex.rs`, `crates/moa-core/src/ops/launch.rs` (`Checked`, `check`, `resumed`, `codex_window`, `NO_CODEX_RESUME` removed), `crates/moa-core/src/sleep.rs` (the two Codex lines removed), `crates/moa-daemon/src/run.rs` and every other place that builds `Deps` (`crates/moa/src/adopt.rs`, `switch/dry.rs`, `switch/steps.rs`, `crates/moa-testkit/src/brain.rs`).
- Test: `crates/moa-core/tests/codex_resume.rs` (new), `crates/moa-core/tests/codex.rs`, `crates/moa-core/tests/resume.rs` and `crates/moa-core/tests/codex_open.rs` (the expected edits of Global Constraints, nothing else in them), unit tests in `rollout.rs`.

**Interfaces:**
- Produces:
  - `pub fn moa_agents::codex::has_rollout(store: &Path, conversation_id: &str) -> bool`: whether a file named `rollout-*-<id>.jsonl` or `rollout-*-<id>_*.jsonl` is anywhere under `<store>/sessions` or `<store>/archived_sessions`, at most 5 folders deep. Directory listings only; no file is opened. `false` for an id that isn't `safe_id`, a store that is missing, or a listing that fails.
  - `Deps::codex_rollout: fn(&Path, &str) -> bool`; `Deps::default`'s says `false`.
  - `moa_core::codex::RESUME_CWD: &str = "tui.resume_cwd=\"session\""`.
  - `Checked` says which agent it starts: Claude on a conversation, or Codex on an optional one (no sentinel string). Its `PartialEq` still tells "unchanged since the first look".
- `check`, after the conversation and account are known, by the kinds:
  - The session's kind is Codex and it has no current conversation: the account is the session's own (`s.account`, listed and Codex, else the existing `NOT_LISTED` sentence), the folder its `start_cwd` else `cwd` (the existing folder, brain and route checks), and it is started fresh.
  - The conversation's kind and its account's kind differ: refused with the kinds sentence.
  - Both Claude: today's code, untouched.
  - Both Codex: the folder is `start_cwd` else `cwd`, with the same folder, brain and route checks (no project slot). The id must be `safe_id` (`UNSAFE_ID`). Then the name check, only when the brain lists another Codex account: if the account's own folder has the name, go; else if another Codex account's has it, refuse with the folder sentence and commit `resume_failed` as Claude's arm does; else go.
- `resumed`: the scan for a tab that already runs the conversation compares the agent's kind and conversation with `checked`'s (skipped for a fresh start). The resume commit (R13a) of a Codex session sets `activity_why` to `not started yet`. The window is `codex_window`, which now takes what to run: fresh (slice 1's line) or `resume <id>` with `-c` `RESUME_CWD` after the flags. `launch::bind` already gives the trust need (`codex::on_bind`), so a resume in a folder Codex hasn't trusted shows it.
- A restart (R24) of a Codex session is this resume with the old tab killed first: nothing of its own.
- `sleep.rs`: `why_not`'s Codex reason and `deadline`'s Codex filter go. A Codex tab not heard from since its bind is still kept by the existing "never heard from" rule.

- [ ] **Step 1: Write the failing tests.** `codex_resume.rs` reuses `tests/common/codex.rs` and the helpers of `tests/resume.rs` (move what both need into `tests/common`, never copy).
  - `a_sleeping_codex_session_resumes_on_its_conversation`: the window's argv is the resume launch of Global Constraints word for word (launcher, `resume`, the id, the flags, `-c`, `RESUME_CWD`), `-c <folder>` is its `start_cwd`, no `-C`; the session is live, idle, `not started yet`; the reply is `resumed {title} in {cwd}`.
  - `a_resume_with_text_ends_with_the_prompt`: an `Op::Send` to the sleeping session launches the same with `--` and the text last.
  - `a_codex_session_with_no_conversation_resumes_fresh`: argv is slice 1's open line; same session id; no conversation row is made.
  - `a_resume_shows_the_trust_need`: `codex_trust` answers `NoEntry`: once bound, waiting with `Codex is asking whether to trust this folder`.
  - `the_first_event_after_a_resume_is_the_same_conversation`: a `SessionStarted { Resume }` for the same id leaves one conversation and the session idle.
  - `a_name_in_another_codex_accounts_folder_refuses` (Review Focus 3): `acct-c` and `acct-d`; `codex_rollout` true only for `acct-d`'s store: the folder sentence, `resume_failed` saved, nothing launched. True for both: launched. True for neither: launched. With `acct-c` alone: launched and `codex_rollout` never called.
  - `an_unsafe_id_is_never_looked_for`: `UNSAFE_ID`, `codex_rollout` never called.
  - `the_kinds_must_match`: a Codex conversation whose store is a Claude account's: `acct-a isn't a Codex account, so it can't resume a Codex conversation`. The reverse is `resume.rs::resume_refuses_a_codex_store` with its new sentence.
  - `a_codex_already_running_its_conversation_refuses`: an unbound tab whose agent is Codex on `resume <id>`: `it's already running in tab %N; adopt it with moactl adopt %N`. A Claude tab naming the same id does not refuse.
  - `a_restart_resumes_codex_under_moa`: an adopted (untracked) Codex session: its old tab is killed, then the resume launch.
  - In `codex.rs`: `moa_sleeps_an_idle_codex_session` (replaces `moa_never_sleeps_a_codex_session_yet`: live, idle, heard from after its bind, off screen, past the threshold: slept at the timer, and `deadline` counts it) and `a_codex_tab_not_started_yet_is_never_slept`.
  - `rollout.rs`: a name in `sessions/2026/12/21/`, one in `archived_sessions/`, one with the `_suffix` form, an id that is a prefix of another's (not a match), 6 folders deep (not found), a missing store, an unsafe id; and no file is read (a rollout file with mode 000 is still found by name).
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core -p moa-agents -p moa-daemon -p moa` and clippy, and `scripts/io-crates`.
- [ ] **Step 5: Commit.** `v1: a Codex session is resumed on its conversation, or fresh when it has none`.

### Task 4: A resume Codex couldn't serve

**Files:**
- Modify: `crates/moa-core/src/codex.rs` (`CodexMem`, `remember`), `crates/moa-core/src/ops/launch.rs` (`resumed`, `bind`'s early-exit arm), `crates/moa-core/src/hooks.rs` (`lost_agent`).
- Test: `crates/moa-core/tests/codex_resume.rs`.

**Interfaces:**
- `CodexMem` gains `resuming: bool`: a resume by id opened the session's tab and nothing has been heard since. Set when `resumed` sends a Codex resume by id (not a fresh start); cleared by `remember` (any applied event), and by every way moa itself takes the tab down (`moactl sleep`, `close`, moa's own sleep, a restart's kill) before the tab's end is seen.
- `lost_agent` (the one place an agent going by itself is handled: a pane exit, an exit before the launch was answered, Task 2's listing rule): for a session whose memory says `resuming`, the session's change is asleep with `resume_failed: true`, with an activity row from moa (`ActivityWho::Brain`, the session's row) holding the failed-resume sentence with the session's account name, in the same commit; one log line `the resumed Codex tab of session {id} ended before any event`.
- The mark is in memory: a daemon restart inside those seconds loses it, and the session is only asleep.

- [ ] **Step 1: Write the failing tests** (Review Focus 1).
  - `a_resumed_tab_that_ends_before_any_event_is_a_failed_resume`: resume, bind, pane exit: asleep, `resume_failed`, the activity row's text word for word, the log line.
  - `an_exit_before_the_launch_is_answered_is_a_failed_resume_too`: the exit comes before tmux's answer to the new window.
  - `one_event_before_the_end_is_no_failure`: any applied event, then the exit: asleep, not failed, no row.
  - `closing_or_sleeping_a_resumed_tab_is_no_failure`: `Op` sleep and close right after the bind: no failure, no row.
  - `a_fresh_start_that_ends_is_no_failure`: the no-conversation resume, and an `open`.
  - `the_next_start_clears_the_mark`: a later resume that is heard from leaves `resume_failed` false (existing rule; pinned for Codex).
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core` and clippy.
- [ ] **Step 5: Commit.** `v1: a Codex resume that ends before any event is marked failed, and says why`.

### Task 5: Adopt a Codex started by hand

**Files:**
- Modify: `crates/moa-core/src/ops/adopt.rs` (`adopt`, `bind_own`), `crates/moa-core/src/reconcile.rs` (the binding `match_tab` makes for a session's own tab).
- Test: `crates/moa-core/tests/codex_adopt.rs` (new; reuses `tests/adopt.rs`'s helpers through `tests/common`).

**Interfaces:**
- `adopt` takes an agent of either kind; everything it records (`Conversation.agent_kind`, `Session.agent_kind`, `conversation_of_agent`, the store through `state.store_of_kind`) is the agent's kind. Claude's path is today's.
- For Codex the conversation is `--id`, else the one its command line names (`codex resume <id>`). There is no guess (`newest_conversation` is never called for Codex): with neither, the Codex sentence. `--id` with an agent whose start time can't be read keeps the existing `NO_START` refusal.
- The session is untracked (an adopted agent has no moa hooks), `Idle`, with no `not started yet` (that is for tabs moa launched).
- **The trust need for a session's own tab bound late** (slice 1's carry): where a tracked Codex tab is bound outside `launch::bind` (adopt's `bind_own`, reconcile's `match_tab` binding by `MOA_SESSION`), `codex::on_bind` is asked too, so a session still `not started yet` gets the need.

- [ ] **Step 1: Write the failing tests** (Review Focus 4).
  - `a_hand_started_codex_is_adopted_by_its_resume_id`: a tab running `codex resume X` on `CODEX_HOME=~/.codex-c`: a Codex session on `acct-c`, conversation `X` of kind Codex with reason adopt, untracked binding, the reply names `X` and `acct-c`.
  - `a_codex_naming_no_conversation_needs_the_id`: the Codex sentence; with `--id X`: adopted, and `newest_conversation` never called.
  - `adopting_a_known_codex_conversation_wakes_its_session`: `X` is a sleeping Codex session's: that session is live, here, bound to the tab.
  - `a_codex_in_an_unlisted_store_is_refused`: the existing `NO_ACCOUNT` sentence (`CODEX_HOME` unset and no account on `~/.codex`).
  - `a_later_codex_in_the_same_shell_isnt_the_session`: after the adopt, the tab's agent is a Codex naming no conversation that started after the binding: the next reconcile lets the binding go and the session sleeps; one that names `X` keeps it.
  - `a_moa_started_codex_bound_late_gets_the_trust_need`: a session `not started yet` whose bind was never saved, `codex_trust` `NoEntry`: after `adopt` of its tab, and after a reconcile that binds it by `MOA_SESSION`, it waits on the trust need.
  - Claude's `tests/adopt.rs` passes untouched.
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core` and clippy.
- [ ] **Step 5: Commit.** `v1: a Codex started by hand is adopted by its id`.

### Task 6: The upgrade notice counts Codex sessions

**Files:**
- Modify: `crates/moa-core/src/upgrade.rs`.
- Test: `crates/moa-core/tests/upgrade.rs`.

**Interfaces:**
- `pub const CODEX_FLAGS_KEY: &str = "codex.flags"`: a `meta` row holding `Deps::codex_flags` joined with `\n`, saved in the commit that saves the build (`notice`).
- `text`: the sessions that "use the old hooks" are the live Claude sessions when `facts.plugin_changed`, plus the live Codex sessions when the saved flags differ from this start's (a brain with no saved flags has no Codex session older than slice 2's first start, so none counts). `notice_hooks(n)` and its place in the order are unchanged.

- [ ] **Step 1: Write the failing tests:** `changed_codex_flags_count_the_codex_sessions` (two live Codex, one live Claude, plugin unchanged, flags changed: `notice_hooks(2)`), `both_changed_counts_both` (3), `unchanged_flags_count_none`, `the_flags_are_saved_with_the_build`, `a_first_start_with_no_saved_flags_counts_none`.
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-core -E 'binary(upgrade)'`, then the crate and clippy.
- [ ] **Step 5: Commit.** `v1: the upgrade notice counts Codex sessions when their hook flags changed`.

### Task 7: `fake-codex` resumes

**Files:**
- Modify: `crates/moa-testkit/src/bin/fake-codex.rs`, `crates/moa-testkit/src/lib.rs` (constants), `crates/moa-testkit/tests/fake_codex.rs`.

**Interfaces:**
- `fake-codex resume <id> …`: the conversation is `<id>`, and its `SessionStart`, fired before the first prompt as today, carries `source: "resume"` and that id. `-c tui.resume_cwd=…` is taken as any other `-c`. The launch record (`FAKE_CODEX_LAUNCH`) holds the argv as today, so a test reads `resume` and the id from it.
- An id a test marked unknown: a file `<cwd>/.fake-codex-unknown` holding ids, one a line. `resume` of one prints `ERROR: No saved session found with ID <id>.` to stderr and exits 1, after writing the launch record, firing nothing (S10).
- `fork`, `exec` and any other subcommand: exit 2 (`fake-codex: unknown subcommand`).

- [ ] **Step 1: Write the failing tests:** `a_resume_starts_on_the_given_id_with_source_resume`, `an_unknown_id_exits_1_and_fires_nothing`, `resume_with_a_prompt_runs_the_prompt_in_that_conversation`, `another_subcommand_is_refused`.
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass:** `nix develop --command cargo nextest run -p moa-testkit`, and clippy.
- [ ] **Step 5: Commit.** `v1: fake-codex resumes a conversation by id`.

### Task 8: End to end, in real tmux

**Files:**
- Modify: `crates/moa/tests/codex_e2e.rs` (its rig and helpers are reused and extended; restart and sleep helpers come from `reconcile_e2e.rs` and `sleep_e2e.rs` through `tests/common`, moved there if they are local today).

Each test below runs on the sandbox rig with `fake-codex` as the Codex account's launcher. The rig's launcher becomes a link named `codex` in the test's root that points at `fake-codex`, so the tab's process reads as Codex (argv[0]'s last part), as the real one does; slice 1's four tests pass unchanged on it. A product bug a test finds is fixed in the code it belongs to, with a core test beside the fix, and reported.

- [ ] **Step 1: Write the tests.**
  - `a_codex_session_sleeps_and_comes_back_on_its_conversation`: open, one turn (conversation `C1`), `moactl sleep`, `moactl resume`: the launch record's argv has `resume`, `C1` and `tui.resume_cwd="session"`; the row reads `not started yet`; the script's next prompt makes it working; `moactl ls` shows one conversation for the session.
  - `a_send_to_a_sleeping_codex_session_resumes_it_with_the_text`: the argv ends with `--` and the text, and the turn runs.
  - `a_codex_session_that_never_started_resumes_fresh`: open, sleep before any prompt, resume: no `resume` in the argv, the same session.
  - `a_resume_codex_cant_serve_says_so`: the id marked unknown: the session ends asleep and the feed holds the failed-resume sentence.
  - `a_codex_tab_stays_bound_when_moas_daemon_restarts`: open, one turn, stop and start the daemon with the tab running: still live and bound, and the next scripted turn shows.
  - `a_codex_not_started_yet_stays_bound_when_moas_daemon_restarts`: the same before any prompt.
  - `a_codex_started_by_hand_is_adopted_and_restarted_under_moa`: `fake-codex resume X` typed into a tab of the sandbox server with no `MOA_SESSION`: `moactl ls` lists it, `moactl adopt %N` adopts it on `X`; started with no id, `adopt` refuses with the Codex sentence and takes `--id X`; `moactl restart` kills that tab and the new one's argv has `resume X` and a `MOA_SESSION`.
  - `a_codex_tab_killed_with_tmux_goes_to_sleep`: `tmux kill-window` on the sandbox server: asleep within the test's wait. The same for a Claude tab in the same test.
- [ ] **Step 2: Run them:** `nix develop --command cargo nextest run -p moa -E 'binary(codex_e2e)'`. Each new test also 5 times alone.
- [ ] **Step 3: Fix what they find,** each fix with its core test.
- [ ] **Step 4: Run** `nix develop --command cargo nextest run -p moa -E 'binary(codex_e2e) | binary(reconcile_e2e) | binary(sleep_e2e) | binary(adopt)'` and clippy.
- [ ] **Step 5: Commit.** `v1: Codex sessions end to end: sleep and resume, a failed resume, a daemon restart, adopt and restart`.
