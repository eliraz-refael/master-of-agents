# Every conversation, findable: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** moa indexes every Claude conversation of its brain's accounts, lists them in the picker under the sessions, finds them by words (`moactl conversations`), and brings any one back as a session with `moactl resume ID` or Enter.

**Architecture:** A store scanner in `moa-agents` reads only the head and tail of each transcript and caches by size and modified time. The core arms a 30 s timer that emits `Effect::ScanConversations { stores }`. The daemon runs the scan off the core task and feeds `Input::Conversations(found)` back. The core keeps the found list in memory (no migration), filters it per brain, and publishes `Topic::Conversations`. `resume` and `SessionFocus` fall back to the index for a conversation id moa doesn't know, importing it as a session first.

**Tech Stack:** Rust workspace, serde_json, tokio (`spawn_blocking`), insta, nextest.

**Spec:** `docs/superpowers/specs/2026-12-07-moa-conversations-design.md`

## Global Constraints

- The repo is public MIT. Never commit machine, employer or account specifics: no real home paths, account names or hostnames in code, tests or snapshots.
- Tests only under /tmp roots. Never run the real `claude`, the ACP adapter, `launchctl` or `systemctl`. Never modify `spike/`.
- Run cargo only through `nix develop --command`. Test with `cargo nextest run -p <crate>`; plain `cargo test` fails 7 tests in the `moa` crate by design.
- Never run a blanket `cargo insta accept`. Review each snapshot diff, then accept by name.
- Never use bare `git stash`.
- Claude only. Codex conversations and herdr import are out of scope.
- The index lives in memory. No store migration and no `SCHEMA_VERSION` bump.
- Read a transcript only through bounded reads: at most `HEAD_BYTES = 64 * 1024` from the start and `TAIL_BYTES = 256 * 1024` from the end. Never read a whole transcript.
- The title order is the last `customTitle`, else the last `ai-title`, else the first real user prompt. It is cut to one line of at most `TITLE_CHARS = 80` chars.
- The folder comes from the transcript's `cwd` field and never from the project slot name.
- Hidden folders come from config `[conversations] hide = [...]`, by default `["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"]`. A folder under any of them (component-wise, `route::is_under`) is hidden.
- A brain lists a conversation only when its store is a configured `kind = "claude"` account's store, and `route(config, Some(&account), folder, Some(brain))` gives `Route::Brain(b)` with `b == *state.brain()`.
- The scan runs `SCAN_EVERY_MS = 30_000`, and once at startup. It runs off the core task.
- The constitution stays at or under the 12,288-byte cap in `moa-core/tests/central_launch.rs`. It is 12,120 bytes today.

## Review Focus

1. **A transcript being written right now, with a half-written last line, or any malformed line.** The bad line is skipped. The file still yields what the good lines say, and nothing panics. (T1)
2. **A conversation that is already a session.** The picker doesn't list it twice. `moactl resume <its conversation id>` focuses or resumes that session and never makes a second one. (T2, T3)
3. **An id prefix matching two conversations.** It is refused, and the refusal names both. Nothing is created. (T3)
4. **A conversation whose folder no longer exists, or whose transcript is gone, picked from the index.** It is refused with a reason, and no session is left behind. (T3)
5. **A title holding newlines, tabs or terminal escape sequences.** It shows as one clean line in the picker and in `moactl conversations`. (T1 cuts; T5 draws through the view's existing `clean`)

---

### Task 1: Scan a Claude store, bounded

**Files:**
- Create: `crates/moa-agents/src/claude/index.rs`
- Modify: `crates/moa-agents/src/claude/mod.rs` (`pub mod index;`)
- Modify: `crates/moa-core/src/model.rs` (add `FoundConversation`)
- Test: `crates/moa-agents/tests/claude_index.rs`
- Modify: `crates/moa-testkit/src/lib.rs` (add a fake-transcript writer)

**Interfaces:**
- Produces, in `moa_core::model`: `#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] pub struct FoundConversation { pub store: PathBuf, pub id: String, pub folder: PathBuf, pub title: String, pub last_used: UtcMs, pub transcript: PathBuf }`
- Produces, in `moa_agents::claude::index`:
  - `pub const HEAD_BYTES: u64`, `pub const TAIL_BYTES: u64`, `pub const TITLE_CHARS: usize`.
  - `pub struct Head { pub folder: PathBuf, pub title: String }`.
  - `pub fn read_head(path: &Path) -> Option<Head>`.
  - `#[derive(Default)] pub struct Scanner` with `pub fn scan(&mut self, stores: &[PathBuf]) -> Vec<FoundConversation>`.
- Produces, in `moa_testkit`: `pub fn write_transcript(store: &Path, slot: &str, id: &str, lines: &[serde_json::Value]) -> PathBuf`, plus `pub fn user_line(cwd: &str, text: &str) -> Value`, `pub fn ai_title(t: &str) -> Value` and `pub fn custom_title(t: &str) -> Value`. They use the field names Claude writes: `{"type":"user","cwd":…,"isMeta":false,"message":{"role":"user","content":…}}`, `{"type":"ai-title","aiTitle":…}` and `{"type":"custom-title","customTitle":…}`.

- [ ] **Step 1: Write the failing tests** in `crates/moa-agents/tests/claude_index.rs`, using the testkit writer under a tempdir store:
  - `the_title_prefers_the_custom_title`: the lines are a user line, then `ai_title("Fix login")`, then `custom_title("Scraper login")`. The head's title is `"Scraper login"`.
  - `without_a_custom_title_the_last_ai_title_wins`: two ai-titles, `"A"` then `"B"`. The title is `"B"`.
  - `without_titles_the_first_real_prompt_is_the_title`: the first user line's content is `"<command-name>/clear</command-name>"`, an `isMeta: true` line is skipped, then `"make the scraper\nlog in"`. The title is `"make the scraper log in"`. Content given as `[{"type":"text","text":…}]` counts as well.
  - `a_long_title_is_cut_to_80_chars`: 200 chars in, at most 80 out, ending in `…`.
  - `the_folder_comes_from_cwd_not_the_slot`: the slot is `"-a-b"` and the cwd is `"/a/b-c"`. The folder is `/a/b-c`.
  - `a_half_written_last_line_is_skipped`: the file's last bytes are `{"type":"custom-ti` with no newline. The title comes from the earlier good lines.
  - `a_title_only_in_the_middle_is_not_read`: a custom-title sits after 300 KiB of filler user lines, followed by 300 KiB more filler. It is not found, which proves the reads are bounded.
  - `no_cwd_means_no_head`: a file with no user line carrying `cwd` gives `None`.
  - `scan_lists_every_store_and_rereads_only_changed_files`: two stores with one transcript each give 2 `FoundConversation`s with the right `store`, `id`, `last_used` (the file's mtime) and `transcript`. Rewrite one file without changing its size or mtime, using `filetime` if it is already a dev-dependency (otherwise compare a counter exposed as `pub fn reads(&self) -> usize`); a second `scan` does not reread it. Then change its size, and the next scan rereads it.
  - `non_jsonl_and_unsafe_ids_are_ignored`: `notes.txt` and `../x.jsonl`-like stems (`safe_id` false) are skipped.
- [ ] **Step 2: Run** `nix develop --command cargo nextest run -p moa-agents --test claude_index`. Expected: they FAIL to compile.
- [ ] **Step 3: Implement.**
  - `read_head` reads up to `HEAD_BYTES` from the start and up to `TAIL_BYTES` from the end (a single read when the file is smaller than both together). It drops a partial first tail line and any line without a trailing newline, then parses each line with `serde_json::from_str::<Value>` and skips failures.
    - The folder is the first `cwd` in the head.
    - The title follows the Global Constraints order. Later lines win for `customTitle` and `aiTitle`, and the tail is later than the head.
    - The first real prompt is the first `type == "user"` line with `isMeta != true` whose text, after trimming, doesn't start with `<`.
    - Whitespace runs (newlines and tabs included) become one space, and control chars are dropped.
  - `Scanner` keeps a `HashMap<PathBuf, (u64 /*len*/, SystemTime /*mtime*/, Option<FoundConversation>)>`. It walks `<store>/projects/*/*.jsonl`, rereads a file only when its len or mtime changed, and forgets paths that are gone.
- [ ] **Step 4: Run** the same command. Expected: PASS. Also run `nix develop --command cargo clippy -p moa-agents --tests -- -D warnings`.
- [ ] **Step 5: Commit** with the message `v1: read a Claude transcript's folder and title, bounded`.

### Task 2: The core's index: timer, scan effect, per-brain filter, topic

**Files:**
- Create: `crates/moa-core/src/conversations.rs` (`pub mod conversations;` in lib.rs)
- Modify: `crates/moa-core/src/effect.rs` (`TimerKey::Conversations`, `Effect::ScanConversations { stores: Vec<PathBuf> }`, `Input::Conversations(Vec<FoundConversation>)`)
- Modify: `crates/moa-core/src/core.rs` (dispatch; arm on `Input::Startup`)
- Modify: `crates/moa-core/src/state.rs` (field `found: Vec<FoundConversation>`, not persisted)
- Modify: `crates/moa-core/src/publish.rs` (`Topic::Conversations`, in `Topic::ALL`, built in `build()`)
- Modify: `crates/moa-core/src/config.rs` (`[conversations] hide`)
- Modify: `crates/moa-daemon/src/core_task/drain.rs` (the input's name, `"Conversations"`)
- Test: `crates/moa-core/tests/conversations.rs`; the protocol schema snapshot `crates/moa-proto/tests/snapshots/schema__protocol_schema.snap` if the Topic is in it

**Interfaces:**
- Consumes: `FoundConversation` (T1).
- Produces, in `moa_core::conversations`:
  - `pub const SCAN_EVERY_MS: i64 = 30_000;`
  - `#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] pub struct IndexRow { pub id: String, pub account: String, pub folder: String, pub title: String, pub last_used: UtcMs, pub transcript: String, pub store: String, pub session: Option<String> }`. `session` is the handle of the session that already holds this conversation.
  - `impl State { pub fn conversation_index(&self) -> Vec<IndexRow> }`: filtered and sorted newest first, with ties broken by greater id.
  - `pub fn search<'a>(rows: &'a [IndexRow], words: &[String]) -> Vec<&'a IndexRow>`: every word, case-insensitive, is a substring of the title or the folder.
  - `pub enum Found<'a> { One(&'a IndexRow), Many(Vec<&'a IndexRow>), None }` with `pub fn find<'a>(rows: &'a [IndexRow], q: &str) -> Found<'a>`. This is an exact id match, else a prefix of at least 8 chars.
- Produces, in config: `pub struct ConversationsConfig { pub hide: Vec<PathBuf> }` at `Config.conversations`, with the default list from Global Constraints. An entry that isn't absolute is a config error.
- The topic's rows are `IndexRow`s keyed by `id`.

- [ ] **Step 1: Write the failing tests** in `crates/moa-core/tests/conversations.rs`. Drive the core the way the neighbouring core tests do (e.g. `tests/resume.rs` and the `TempBrain` / `Brain` helpers), with a config of two Claude accounts, one of them with `only = ["/w"]`:
  - `startup_scans_at_once_then_every_30s`: after `Startup`, the effects hold `ScanConversations` with exactly the Claude accounts' stores (no Codex), and a `Conversations` timer is armed at now + 30 000.
  - `a_config_change_changes_the_stores_scanned`.
  - `only_this_brains_accounts_and_folders_are_listed`: a store not in config is out; a folder outside the account's `only` is out; a folder routed to another brain is out.
  - `hidden_folders_are_out_by_default_and_hide_can_be_emptied`: `/tmp/x` is out by default and in with `hide = []`.
  - `a_conversation_moa_has_carries_its_session_handle`.
  - `the_topic_is_published_only_when_the_index_changes`: the same `Input::Conversations` twice publishes once.
  - `search_needs_every_word` and `find_by_id_or_8_char_prefix`: `Many` for a shared prefix, `None` for 7 chars.
- [ ] **Step 2: Run** `nix develop --command cargo nextest run -p moa-core --test conversations`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - The account is `state.account_of_store(store)` and must be `AgentKind::Claude`.
  - The hidden check is `route::is_under_any(folder, &config.conversations.hide)`.
  - The brain check is `route::route(...)`, as Global Constraints says.
  - `session` comes from `state.conversation_of_agent(AgentKind::Claude, &id)`, mapped to that session's handle.
  - Re-arm the timer on every fire. On `Input::Conversations`, replace `state.found` and publish the topic when changed.
- [ ] **Step 4: Run** the moa-core and moa-proto tests. Review any schema snapshot diff and accept it by name. Expected: PASS.
- [ ] **Step 5: Commit** with the message `v1: the core keeps an index of the brain's conversations`.

### Task 3: Resume a conversation moa doesn't know yet

**Files:**
- Modify: `crates/moa-core/src/ops/launch.rs`: `resume` (:449) and `focus` (:1303); add `import_found`.
- Test: `crates/moa-core/tests/resume_found.rs`

**Interfaces:**
- Consumes: `State::conversation_index`, `conversations::find`, `IndexRow` (T2).
- Produces: `fn import_found(state: &mut State, tx: &mut Tx, row: &IndexRow) -> Result<SessionId, OpError>`. It builds a `Session` and a `Conversation` the way `launch::open` does (launch.rs:231-266), with:
  - `reason: ConversationReason::Import`;
  - `cwd` and `start_cwd` = `row.folder`;
  - `account` = `row.account`;
  - `store_dir` = `row.store`;
  - `transcript_path` = `row.transcript`, with `transcript_present` true;
  - `title` = `row.title`, under the same naming rules `open` uses.

- [ ] **Step 1: Write the failing tests:**
  - `resume_by_conversation_id_imports_then_resumes`: the core is fed an `Input::Conversations` holding one found conversation with a transcript on disk. `Op::SessionResume { q: <full id> }` creates one session titled from the index and goes on to launch, with the launch's `LaunchSpec` resuming that conversation id in that folder on that account's store and launcher.
  - `an_8_char_prefix_works_too`.
  - `focus_by_conversation_id_does_the_same`: `Op::SessionFocus { q: id }`.
  - `a_conversation_already_a_session_resumes_that_session`: no second session row.
  - `an_ambiguous_prefix_is_refused_naming_both`: the error text holds both 8-char ids and both titles, and no session is created.
  - `a_missing_folder_or_transcript_is_refused_and_leaves_nothing`: the check uses `deps.is_dir` and `deps.transcript` before anything is committed.
  - `a_known_session_name_still_wins`: when `q` resolves to a session, the index isn't consulted.
- [ ] **Step 2: Run** `nix develop --command cargo nextest run -p moa-core --test resume_found`. Expected: FAIL.
- [ ] **Step 3: Implement.** In `resume` and `focus`, call `state.resolve(q)` first. Only on its not-found error, consult `find(&state.conversation_index(), q)`:
  - `One` with a session goes on with that session;
  - `One` without one runs the folder and transcript checks, then `import_found`, then the existing path;
  - `Many` is the refusal;
  - `None` keeps the original error.
- [ ] **Step 4: Run** the moa-core tests. Expected: PASS, with the existing `resume.rs` and `adopt.rs` unchanged.
- [ ] **Step 5: Commit** with the message `v1: resume brings back a conversation moa hadn't seen`.

### Task 4: The daemon scans; `moactl conversations`; moa is told

**Files:**
- Modify: the daemon's effect executor (where `Effect::WriteFile` is run in `crates/moa-daemon/src`). Run `ScanConversations` in `tokio::task::spawn_blocking` against an `Arc<Mutex<moa_agents::claude::index::Scanner>>` held by the daemon, then `core.input(Input::Conversations(found))`. If a scan is still running when the next one is due, skip the new one.
- Modify: `crates/moa-core/src/op.rs` (`Op::Conversations { words: Vec<String> }`, in `METHODS`, `writes()` false, `method()`), `crates/moa-core/src/ops/mod.rs` (handler), `crates/moa-proto/src/cli.rs` (`Verb::Conversations { words: Vec<String> }`, `VERB_NAMES`, the name match, `to_op`), `crates/moa-core/src/config.rs` `RESERVED_BRAIN_NAMES`, `crates/moa-proto/tests/cli.rs` lists, the schema snapshot, and `crates/moa-core/src/skeleton.rs` op list if it lists every op.
- Modify: `crates/moa-core/src/central/constitution.md`, in the "Partners" section near the `moactl peers` lines.
- Test: `crates/moa-core/tests/conversations.rs` (the op), `crates/moa-proto/tests/cli.rs`, and a daemon test beside `crates/moa-daemon/src/run_tests.rs` patterns.

**Interfaces:**
- Consumes: `Scanner` (T1), `Effect::ScanConversations` and `Input::Conversations` (T2), `conversation_index` and `search` (T2).
- Produces: `Done { text, data }` for `Op::Conversations`:
  - `data` is the JSON array of matching `IndexRow`s.
  - `text` has one line per row, newest first, at most 30 lines and then `N more`: `{id[..8]}  {age}  {title} · {folder} · {account}`, plus ` · session {handle}` when it has one. Use the age format the status view already uses.
  - With no rows, `text` is `no conversation matches`.

- [ ] **Step 1: Write the failing tests:**
  - op `conversations_lists_newest_first_and_filters_by_words`;
  - `conversations_says_when_nothing_matches`;
  - `conversations_marks_one_that_is_a_session`;
  - cli `moactl conversations scraper login` parses to `Op::Conversations { words: ["scraper", "login"] }`, and bare `conversations` gives an empty `words`;
  - the daemon test: a brain whose Claude account store holds one transcript has that conversation in its core's index after startup, observed through `moactl conversations --json` or the core's published topic.
- [ ] **Step 2: Run** the three crates' tests. Expected: FAIL.
- [ ] **Step 3: Implement.** Add one constitution line, kept short so the file stays within the cap: ``- `moactl conversations [WORDS]` finds past conversations; `moactl resume ID` brings one back.``
- [ ] **Step 4: Run** `nix develop --command cargo nextest run -p moa-core -p moa-proto -p moa-daemon`, including `central_launch` (the size cap, the anonymity check, the required verbs). Expected: PASS.
- [ ] **Step 5: Commit** with the message `v1: moactl conversations, and the daemon keeps the index fresh`.

### Task 5: Older conversations in the picker

**Files:**
- Modify: `crates/moa-view/src/data.rs` (`conversations: BTreeMap<String, IndexRow>` from `Topic::Conversations`, decoded in `put`/`key_of`; in `TOPICS`)
- Modify: `crates/moa-view/src/line.rs` (`Item::Conversation(String)`), plus every exhaustive `Item` match (`line.rs:148`, `panel/mod.rs:962/984/1088`, `views/plan.rs:78`)
- Modify: `crates/moa-view/src/views/picker.rs` (`Kind::Older`, `pub const OLDER_ROWS: usize = 300`, rows, hay, `title()`, `row_line`)
- Modify: `crates/moa-view/src/panel/pick_keys.rs` (Enter or click on `Item::Conversation(id)` sends `Op::SessionFocus { q: id }`)
- Test: `crates/moa-view/tests/picker.rs`; `crates/moa/tests/picker_e2e.rs`

**Interfaces:**
- Consumes: `IndexRow` and `Topic::Conversations` (T2). Resolution of a conversation id through `SessionFocus` comes from T3.

- [ ] **Step 1: Write the failing tests** in `crates/moa-view/tests/picker.rs`:
  - `older_conversations_come_after_every_session`: under a separator heading `older conversations`, newest first, with title, folder, account and age.
  - `a_conversation_with_a_session_is_not_listed`.
  - `typing_matches_title_folder_account_and_id`.
  - `at_most_300_older_rows`.
  - `enter_on_an_older_conversation_focuses_it_by_id`: sends `Op::SessionFocus { q: <full id> }`, with the footer `opening {title}…`.
  - `a_title_with_escapes_draws_as_one_clean_line`.
  - `Matched.live` doesn't count older rows.
  - In `crates/moa/tests/picker_e2e.rs`, model `the_popup_picker_finds_and_focuses`: a `TempBrain` whose moa.toml sets `[conversations] hide = []`, with a fake transcript written by the T1 testkit helper into its account's store for a folder under the brain's tmp root and a fake-claude script there. Open the popup picker, type part of the title, and press Enter. Then `moa status` lists a new session with that title, running the fake-claude resumed on that conversation id.
- [ ] **Step 2: Run** `nix develop --command cargo nextest run -p moa-view --test picker`. Expected: FAIL.
- [ ] **Step 3: Implement.** Older rows are appended after the current old rows and ranked by the same `rank`, so typing reorders them with everything else. Review the existing `picker_model*` snapshots. They should not change unless the fixture gains conversations; if one does change, check it and accept it by name.
- [ ] **Step 4: Run** `nix develop --command cargo nextest run -p moa-view -p moa`. Expected: PASS.
- [ ] **Step 5: Commit** with the message `v1: the picker lists older conversations and brings one back`.
