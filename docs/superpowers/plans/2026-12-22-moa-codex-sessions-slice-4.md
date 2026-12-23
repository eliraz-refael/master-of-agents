# A Codex Session Is a Session, Slice 4 ("Find It") Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a Codex conversation can be found and brought back as a Claude one can. `moactl conversations WORDS` lists the Codex conversations moa has seen, `moactl resume` takes a Codex conversation's id (or the start of it) for one moa knows, and a full id of one moa has never seen is made a session on the right Codex account and resumed. Claude's path does not change.

**Architecture:**
- **Codex rows of the index come from moa's own records,** never from Codex's files: every Codex row of the `conversations` table becomes an `IndexRow` beside the scanned Claude ones, with its session's title and start folder. Each is held by a session, so the picker (which lists a held conversation as its session) is unchanged, and no scan or timer is added.
- **`resume` learns one more thing `Q` can name:** after a session and a row of the index, a full conversation id nobody knows. The account is found by file name (`Deps::codex_rollout`, a directory listing), by `--account`, or by being the brain's only Codex account. The session is made as the index's import makes one, then resumed by slice 2's path.
- **A restarted Codex tab says "not started yet",** as a resumed one does: a leftover from slice 2 in the code this slice touches.

**Tech Stack:** Rust, serde JSON, clap, nextest, insta; real-tmux e2e in `crates/moa/tests` with `fake-codex`.

**Spec:** `docs/superpowers/specs/2026-12-20-moa-codex-sessions-design.md`. This plan builds Build order step 4. Section 7 binds it, with call 19, the user's decision 4 (resume by id for now; listing conversations moa never saw is a later design), and "Known limits". Nothing here lists a conversation moa has not seen.

## Global Constraints

- **Claude's path is unchanged.** Every existing Claude test passes with its assertions untouched: the scan, the index's Claude rows and their order, `moactl conversations`, the picker's older conversations, importing a found conversation, every resume check and sentence. The one edit this plan expects in Claude tests: where a test builds `Op::SessionResume { q, bg }`, it gains `account: None` (Task 2). Any other edit to a Claude test stops the task.
- **moa reads no Codex transcript.** The only look into a Codex account's folder is `Deps::codex_rollout` (file names in directory listings), and only for an id that is a full conversation id.
- **A full conversation id** is a UUID as Codex prints it: 36 characters, lowercase or uppercase hex in groups of 8-4-4-4-12 with `-` between. Nothing shorter is ever looked up in a Codex folder or made a session.
- **A Codex row of the index:** `id` the conversation's; `account` the listed Codex account whose store is the row's `store_dir` (a conversation whose store is no listed Codex account's is not listed); `folder` its session's `start_cwd`, else `cwd` (a session with neither is not listed); `title` the session's title, else the folder's last part; `last_used` the conversation's `last_seen_at`; `transcript` empty; `store` its `store_dir`; `session` its session's handle. The hide rule (`[conversations] hide`) and moa's own agents' folders apply as for Claude's. A session's every Codex conversation is listed (one rotated away by `/new` too). An id is listed once, as today: if a scanned Claude conversation and a Codex one ever shared an id, the newest is the row.
- **Which account an id nobody knows belongs to,** in this order:
  1. `--account NAME` given: that account. It must be listed and a Codex account.
  2. Else the brain's Codex accounts whose folder holds the conversation by name (`codex_rollout`): exactly one, that one; more than one, refused.
  3. Else, when the brain has exactly one Codex account: that one (Codex's layout may have moved; Codex itself says if the conversation doesn't exist, and slice 2 marks that resume failed).
  4. Else refused.
  Rules 3 and 4 hold only when no listed Claude account's folder holds a transcript by that id: then it is not Codex's, and the answer is what naming no session says. So whenever no Codex account's folder holds it and no `--account` was given, a Claude account's transcript by that id makes the answer `no session matches '{q}'`.
  "The brain's Codex accounts" are the listed `kind = "codex"` accounts that may run a session in the folder for this brain (`route`, as the index's import checks it).
- **The session made for it:** Codex, on that account, asleep, `cwd` and `start_cwd` the folder `moactl resume` ran in (the caller's `cwd`), titled by that folder's last part (not locked), with one conversation row (`reason: Import`, `store_dir` the account's store, no transcript). It is saved in the same commit rules as the index's import, with the same feed line (`imported {title} from {account}'s conversations`), and then resumed by slice 2's path unchanged. Every refusal comes before anything is saved.
- **Sentences the user sees, verbatim** (`{name}` an account, `{names}` accounts joined with ` and `):
  - `no Codex account's folder holds that conversation; name one with --account`: several Codex accounts, none holds it
  - `{names} each hold that conversation; name one with --account`: more than one holds it
  - `moa already knows that one; resume it without --account`: `--account` given, and `Q` names a session or a row of the index
  - `run moactl resume from the conversation's folder; moa can't tell where it belongs`: the caller's folder is moa's own agent's folder. A caller that gives no folder at all is not asking for this: it hears `no session matches '{q}'`, as before this slice
  - `{name} isn't a Codex account, so it can't resume a Codex conversation`: the existing sentence, for `--account` naming a Claude account
  - Kept as they are: what an unknown account name says today (`open`'s sentence), `that folder belongs to the {b} brain; resume it there`, `{name} can't run sessions in that folder`, `no session matches '{q}'` (an id that isn't full, or a brain with no Codex account), `resumed {title} in {cwd}`, slice 2's failed-resume line.
- **Made-up names in tests:** as slices 1 to 3 (`acct-a` Claude, `acct-c` Codex on `~/.codex-c`, `acct-d` Codex on `~/.codex-d`). Folders are the typical brain's. Ids are made up (`01b0c000-0000-7000-8000-…`).
- **Hard project rules:**
  - Cargo only via `nix develop --command …`. Tests write under /tmp only.
  - Never touch the live tmux servers (`-L moa`, `-L moa-work`), anything under `~/.local/*/moa*` or `~/.config/moa`.
  - Never run the real `claude`, the real adapter or the real `codex`, and never read or touch `~/.codex`: `fake-claude`, `stub-acp`, `fake-codex` and temp folders only.
  - Never modify `spike/`. No blanket `cargo insta accept`: read each changed snapshot, then accept it.
  - Public MIT repo: no machine, employer or account specifics, made-up names only.
  - Reuse before writing: search for an existing helper first (test helpers too: `tests/common/codex.rs`, `tests/resume_found.rs`'s helpers, `codex_e2e.rs`'s rig, `tests/common` of `crates/moa`). A duplicated logic block is an Important review finding.
  - Log lines hold ids and fixed sentences only: never a prompt, a message, a path or a title.
  - A pty a test starts gets `PATH` in its environment (a hook's `cat` is found through it; the Linux nix sandbox has no `/bin/cat`).
  - Commit messages in the repo's style (`v1: …`), each ending with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

1. **An id typed wrong.** A full id nobody has: with one Codex account the session is made and Codex is started on it, Codex says no, and slice 2 marks the resume failed with its line in the feed; nothing loops, and resuming it again is refused or fails the same way without a second session being made. With two Codex accounts and no `--account`, nothing is made at all. Pinned in Tasks 2 and 4.
2. **Something that looks like an id but isn't one moa should look up.** A start of an id, an id with `/` or `..` in it, an id with a trailing space or newline, 36 characters that aren't hex: none reaches a directory listing, a command line or a session row. Pinned in Task 2.
3. **The same id asked for twice.** The first `moactl resume <id>` makes the session; a second, while the first is still opening or after it slept, finds that session by its conversation and makes no other. Pinned in Task 2.
4. **`moactl resume` run from a folder that isn't the user's to run sessions in:** moa's own agent's folder, a folder another brain owns, a folder the account can't run in. A client that sends no folder never makes a session: it hears what naming no session says. Each is refused with its sentence and nothing is saved. Pinned in Task 2.
5. **A Codex conversation whose account is gone, or whose session has no folder.** It is not listed, and listing never panics or lists it under another account. A row always resolves to a session of its own account's kind, never to one of the other kind that happens to share the id. Pinned in Task 1.

---

### Task 1: The index lists the Codex conversations moa has seen (core)

**Files:**
- Modify: `crates/moa-core/src/conversations.rs` (`conversation_index`, the module doc), `crates/moa-core/src/ops/launch.rs` (`target`).
- Test: `crates/moa-core/tests/codex_index.rs` (new), reusing `tests/common/codex.rs` and what `tests/conversations.rs` already has for building an index.

**Interfaces:**
- `State::conversation_index` returns the Claude rows as today plus one row per Codex conversation in the `conversations` table, built as Global Constraints says, all in the one newest-first order (a tie to the greater id). `IndexRow` gains no field.
- `target` (what `resume` or `focus` was asked to bring back): a row of the index found by its id, or the start of it, resolves to the session holding that conversation of either kind. The kind looked up is the row's account's, so a Codex row is never handed to `importable` or `import_found` (it always has its session) and never resolves to a Claude session.
- `moactl conversations WORDS` needs no change: it lists what the index holds.

- [ ] **Step 1: Write the failing tests.**
  - `a_codex_conversation_moa_saw_is_listed`: a Codex session on `acct-c` titled `Lamp`, started in the Lantern folder, with one conversation last seen at T: `conversation_index` has a row with that id, account `acct-c`, that folder, title `Lamp`, `last_used` T, an empty transcript, the store, and the session's handle. `Op::Conversations { words: ["lamp"] }` writes its line ending `· acct-c · session <handle>`.
  - `it_sorts_among_claudes_rows`: a scanned Claude conversation older and one newer than it: the three come newest first.
  - `every_conversation_of_a_codex_session_is_listed`: a session with two conversations (one rotated away): two rows, the same session.
  - `what_cant_be_placed_isnt_listed` (Review Focus 5): a Codex conversation whose `store_dir` is no listed account's; one whose store is a Claude account's; one whose session has no `cwd` and no `start_cwd`; one in a hidden folder: none is a row, and the others still are.
  - `resume_takes_a_codex_conversations_id`: `Op::SessionResume` with the conversation's full id, and with its first 8 characters, each resumes that session (the launch is slice 2's `codex resume <id>` line); nothing is imported.
  - `a_row_resolves_to_its_own_kinds_session` (Review Focus 5): a Codex conversation and a Claude session's conversation recorded under the same id, the Codex one the newest: the index has the one row, on `acct-c`, and resuming by that id resumes the Codex session.
  - A brain with no Claude account still arms no scan timer (the existing test of that stays as it is; add the Codex-only case if none covers it).
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'binary(codex_index)'`. Paste the failing output in the report.
- [ ] **Step 3: Implement.** The module doc's first lines say the index now holds both kinds and where Codex's rows come from.
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core -p moa-view -p moa-tui` (every Claude test unchanged), `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`, `nix develop --command cargo fmt --check`.
- [ ] **Step 5: Commit.** `v1: the conversation index lists the Codex conversations moa has seen`.

### Task 2: Resume a Codex conversation moa has never seen (core and CLI)

**Files:**
- Modify: `crates/moa-core/src/op.rs` (`Op::SessionResume`), `crates/moa-core/src/core.rs` (its dispatch), `crates/moa-core/src/ops/launch.rs` (`start_resume`, `resume`, `target`, the import), `crates/moa-core/src/codex.rs` (`full_id`), `crates/moa-proto/src/cli.rs` (`resume --account`), every place that builds `Op::SessionResume` (they gain `account: None`).
- Test: `crates/moa-core/tests/codex_resume_id.rs` (new); `crates/moa-proto/tests/cli.rs`; unit tests of `full_id` in `codex.rs`.

**Interfaces:**
- `Op::SessionResume { q: String, bg: bool, account: Option<String> }`, the new field `#[serde(default)]`. `moactl resume ID [--bg] [--account NAME]`. The protocol schema snapshot gains the one optional field.
- Produces: `pub fn codex::full_id(q: &str) -> bool` (Global Constraints, "A full conversation id").
- The dispatch hands `start_resume` the caller's folder (`CallerInfo.cwd`) and the account. `focus` and `send` pass neither: only `moactl resume` (and a client's `session.resume`) can make a session for an unseen id.
- `resume`/`target`, after a session and after a row of the index: when `q` (as given, not trimmed) is a `full_id` and the brain lists a Codex account, the account is picked as Global Constraints says, the folder is checked as the index's import checks one (a folder that is there, this brain's, one the account may run in), and the session is saved and resumed. Otherwise the refusal is what naming no session says today.
- `--account` with a `q` that names a session or a row of the index is refused (`moa already knows that one; resume it without --account`). `--account` naming a Claude account, or no account, is refused before anything else is looked at.
- The session and conversation rows are built by one function shared with `import_found` (the kind, the account, the folder, the title, the conversation's store and transcript are its inputs): no second copy of the session literal.

- [ ] **Step 1: Write the failing tests** in `codex_resume_id.rs`. `Deps::codex_rollout` and `Deps::is_dir` answer from tables in `tests/common/codex.rs` (add them there if missing).
  - `an_id_nobody_knows_is_resumed_on_the_account_that_holds_it`: `acct-c` and `acct-d`, the rollout named in `acct-d`'s folder; `moactl resume <id>` run in the Lantern folder: a Codex session on `acct-d`, asleep then live, `cwd` and `start_cwd` Lantern, titled `Lantern`, one conversation row (`Import`, `acct-d`'s store, no transcript), the feed line `imported Lantern from acct-d's conversations`, and the launch `… resume <id> …` with `CODEX_HOME` `acct-d`'s store.
  - `the_only_codex_account_takes_an_id_nobody_holds`: one Codex account, no rollout anywhere: the same on `acct-c`.
  - `two_accounts_and_no_file_is_refused`, `two_accounts_that_both_hold_it_is_refused` (naming both), each with nothing saved; and `account_names_the_one` for each (`--account acct-c`).
  - `account_must_be_a_listed_codex_account`: `--account acct-a` (Claude) and `--account nope`: their sentences, nothing saved, and no directory was listed (the rollout table was not asked).
  - `account_with_something_moa_knows_is_refused`: `--account` with a session's handle, and with an index row's id.
  - `what_isnt_a_full_id_is_never_looked_up` (Review Focus 2): 8 characters of an id; 36 characters that aren't hex; a full id with a trailing space; with `/` and with `..` in it; uppercase hex is taken. Each refused one says `no session matches '…'`, and the rollout table was not asked.
  - `the_same_id_twice_makes_one_session` (Review Focus 3): a second `moactl resume <id>` while the first is opening joins it; after it slept, it resumes that session.
  - `a_folder_that_isnt_yours_to_run_in_is_refused` (Review Focus 4): no folder from the caller (`no session matches '…'`, and the rollout table was not asked); moa's own agent's folder; a folder another brain owns; a folder the account can't run in; a folder that is gone: each its sentence, nothing saved.
  - `a_brain_with_no_codex_account_says_no_session`: a full id, only `acct-a`: `no session matches '<id>'`.
  - `focus_and_send_never_make_a_session`: `Op::SessionFocus` and `Op::Send` with a full unknown id are refused as today.
  - In `crates/moa-proto/tests/cli.rs`: `resume ID --account acct-c` parses to the op with the account; without it, `account: None`.
  - Unit: `full_id` on the cases above.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -p moa-proto -E 'binary(codex_resume_id) | test(full_id) | test(resume)'`. Paste the failing output in the report.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core -p moa-proto -p moa-view -p moa-tui -p moa-daemon`, clippy, fmt and `scripts/io-crates`. Read the schema snapshot's diff (one optional field) before accepting it.
- [ ] **Step 5: Commit.** `v1: moactl resume takes the id of a Codex conversation moa has never seen`.

### Task 3: A restarted Codex tab says "not started yet" (core)

**Files:**
- Modify: `crates/moa-core/src/ops/launch.rs` (`resumed`, the R24 branch).
- Test: `crates/moa-core/tests/codex_resume.rs` beside its restart tests (or `codex_adopt.rs`, wherever a Codex restart is already driven).

**Interfaces:**
- When `moactl restart` relaunches a Codex session (the branch that deletes the old binding first), the session it saves is idle with `activity_why = codex::NOT_STARTED`, `activity_at` and `last_seen_at` now, as a resumed Codex session's is. A Claude restart saves what it saves today, field for field.
- With that, `codex::on_bind` shows the trust need for a restarted tab in a folder Codex has no entry for, as it does for a resumed one: no new code, one test.

- [ ] **Step 1: Write the failing tests.**
  - `a_restarted_codex_session_says_not_started_yet`: a Codex session whose row says a turn ended (`Idle`, its last message as the why); `moactl restart`: the saved session is idle, `not started yet`.
  - `a_restarted_codex_tab_in_an_untrusted_folder_shows_the_need`: the same with `Deps::codex_trust` answering `NoEntry`: once the new tab is bound, the session shows `codex::TRUST_NEED`.
  - `a_restarted_codex_tab_takes_no_ask_until_a_turn_ends`: after the restart and its bind, an ask to it stays `pending`.
  - Claude's `restart.rs` passes untouched.
- [ ] **Step 2: Run them and see them fail.** `nix develop --command cargo nextest run -p moa-core -E 'binary(codex_resume) | binary(codex_adopt)'`. Paste the failing output in the report.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and see them pass,** then `nix develop --command cargo nextest run -p moa-core`, clippy and fmt.
- [ ] **Step 5: Commit.** `v1: a restarted Codex tab says not started yet until its first event`.

### Task 4: Finding and resuming a Codex conversation, end to end

**Files:**
- Modify: `crates/moa/tests/codex_e2e.rs`; helpers it shares with other e2e files live in `crates/moa/tests/common`, not copied.

**Interfaces:**
- Consumes Tasks 1 to 3. Real tmux on a private socket under /tmp, `fake-codex` as the Codex accounts' launcher. A rollout file for the name check is an empty file a test creates in its temp store (`<store>/sessions/2026/12/22/rollout-2026-12-22T10-00-00-<id>.jsonl`): moa reads its name only. `fake-codex resume <id>` already plays a known conversation, and an id listed in `<cwd>/.fake-codex-unknown` exits 1 as Codex does.

- [ ] **Step 1: Write the tests.** Each is run alone five times before the report.
  - `conversations_lists_a_codex_conversation`: a Codex session opened with a prompt (its first event binds its conversation): `moactl conversations` shows a line with its title, folder and `acct-c`, and `moactl resume <first 8 of the conversation id>` after `moactl sleep` brings that session back.
  - `resume_brings_back_a_conversation_moa_never_saw`: two Codex accounts, a rollout named in the second one's temp store; `moactl resume <id>` run in a project folder: `moactl ls` shows one new session on that account, the stand-in's launch record is `resume <id> …`, and after its first prompt and turn the session shows done.
  - `resume_with_an_account_when_no_folder_holds_it`: two Codex accounts and no rollout: `moactl resume <id>` is refused with the sentence and `moactl ls` is unchanged; with `--account acct-c` it comes back on `acct-c`.
  - `an_id_codex_doesnt_have_is_marked_failed` (Review Focus 1): one Codex account, the id listed in `.fake-codex-unknown`: `moactl resume <id>` makes the session, its tab ends, the session is asleep and marked, and the feed holds slice 2's line (`Codex stopped before the conversation came back: …`). A second `moactl resume <id>` makes no second session.
- [ ] **Step 2: Run them.** `nix develop --command cargo nextest run -p moa -E 'binary(codex_e2e)'`, then each new test alone five times. A failure that is a product bug is reported with its evidence, not worked around in the test.
- [ ] **Step 3: Run the neighbours:** `nix develop --command cargo nextest run -p moa -E 'binary(codex_e2e) | binary(picker_e2e) | binary(sleep_e2e)'`, clippy and fmt.
- [ ] **Step 4: Commit.** `v1: finding and resuming a Codex conversation, end to end`.
