# Codex CLI as a second agent kind: verified facts, December 2026

Checked 2026-12-20 against **codex-cli 0.179.0** (installed; also the latest stable release, tagged 2026-12-17; 0.180.0 alphas exist).

Evidence tiers used below:
- **[help]** = the installed binary's `--help` output (most trusted).
- **[docs]** = the official docs. The old host `developers.openai.com/codex/*` now answers 308 and redirects to `learn.chatgpt.com/docs/*`.
- **[src]** = the open-source repo (`github.com/openai/codex`, shallow checkout of `main`, 2026-12-20, slightly ahead of 0.179.0; a handful of facts could differ in 0.179.0 itself, and I mark those).
- **[repo]** = the moa repo's own files.

Nothing was run that talks to a model, an account or the network (apart from reading docs and GitHub/npm metadata). The user's Codex home and other dotfolders were not touched.

---

## 0. The one thing to know first: the TUI now attaches to a shared background server by default

In 0.179.0 a plain `codex` launch **auto-starts and attaches to a per-`CODEX_HOME` local "app-server daemon"** and the thread then runs *inside that daemon*, not inside the TUI process. [help: `--no-daemon  Run without the shared background server, even if it is already running`] [src: feature `daemon_auto_start`, stage Stable, default on; `tui/src/startup_orchestration.rs`, `tui/src/daemon_startup.rs`]

Consequences for moa:
- Env vars set on the launched `codex` process (such as `MOA_SESSION`) do **not** reach hooks or model-run shell commands of a daemon-hosted thread. They come from the daemon's environment. (On Unix, hook commands inherit the environment of the process hosting the thread. [src: `hooks/src/engine/command_runner.rs`, `env_clear` is non-Unix only.])
- Per-launch settings cannot apply to a shared server. Therefore these **force an embedded (in-process) server and skip the daemon**: `--no-daemon`, any `-c`/`--enable`/`--disable` other than boolean `features.*` toggles, `-p/--profile`, `--strict-config`, `--dangerously-bypass-hook-trust`, `CODEX_EXEC_SERVER_URL` in the env. [src: `daemon_startup::exclusion`, `config_exclusion`]
- Recommendation: always launch with `--no-daemon` (explicit, and it also keeps env/hook behaviour identical to Claude). Cost: `codex queue` cannot reach those sessions (see Q5).

---

## Q1. Separate home

**Conclusion:** Yes. `CODEX_HOME=<dir>` selects the folder. There is no flag for it. Two homes can hold two different logins at once.

Evidence:
- `$CODEX_HOME` is the user config dir; default `~/.codex`. [docs: hooks page "Environment variables"; cli reference: "`--ignore-user-config` skips `$CODEX_HOME/config.toml` but authentication still uses `CODEX_HOME`"]
- Contents (confirmed in source constants and docs):
  - `auth.json` (login; `cli_auth_credentials_store` key chooses file or keyring) [src: `login/src/auth/storage.rs`]
  - `config.toml`, `hooks.json`, `<name>.config.toml` profile layers (`-p name`)
  - `rules/default.rules` (exec-policy allow list)
  - `sessions/YYYY/MM/DD/rollout-<ts>-<uuid>.jsonl` and `archived_sessions/` [src: `rollout/src/lib.rs` `SESSIONS_SUBDIR`, `ARCHIVED_SESSIONS_SUBDIR`]
  - SQLite state DB (`sqlite_home`, default `$CODEX_SQLITE_HOME` else `$CODEX_HOME`)
  - `log/` (config `log_dir`), `history.jsonl`, `AGENTS.md` / `AGENTS.override.md` (global instructions), skills, plugin cache/marketplaces
  - the daemon's control socket / state (per home; exact path not verified)
- Keyring-stored logins are keyed by a hash of the canonical `CODEX_HOME` path (`cli|<16 hex of sha256(path)>`, service "Codex Auth"), so two homes never collide. [src: `compute_store_key`]
- `allow_symlinked_codex_home` exists (macOS sandbox) so a symlinked home is a known edge case. [src: config schema]
- Not found: a documented way to run the *daemon* against a home other than the one in the launching env (it is per home by construction; do not mix homes).

---

## Q2. Lifecycle signals to an outside program

**Conclusion:** For an interactive terminal session the usable mechanisms are (a) **hooks** (command hooks: SessionStart, UserPromptSubmit, PermissionRequest, Stop, Interrupt, SessionEnd), (b) the **app-server JSON-RPC** (`thread/status/changed` with `waitingOnApproval` / `waitingOnUserInput`, `turn/started`, `turn/completed`), a hook-free source but experimental, and (c) the weak legacy `notify` (turn end only). `codex exec --json` and the SDKs are not for an interactive TUI. The MCP server mode no longer exists.

### a) Hooks (the main one)
- **Status:** shipped, on by default (`features.hooks = true`; `codex_hooks` is a deprecated alias). The docs do not label it experimental; they say schemas on `main` may be ahead of the release. [docs: learn.chatgpt.com/docs/hooks]
- **Where configured:** `/etc/codex/hooks.json` (system), `$CODEX_HOME/hooks.json` (user), `<project>/.codex/hooks.json` (only when the project is trusted), inline `[hooks]` / `[[hooks.<Event>]]` in any layer's `config.toml`, and plugin-bundled `hooks/hooks.json` or `.codex-plugin/plugin.json` `hooks`. All matching hooks from all layers run (concurrently). If one layer has both `hooks.json` and `[hooks]` Codex loads both and warns.
- **Events (14):** SessionStart (matcher = `startup|resume|clear|compact|fork`), SessionEnd (main thread only; `reason` is currently always `other`), SubagentStart, SubagentStop, PreToolUse, PermissionRequest, PostToolUse, PreModelRequest, PostModelRequest, PreCompact, PostCompact, UserPromptSubmit, Stop, Interrupt.
- **Payload (JSON on stdin):** common `session_id`, `transcript_path` (nullable), `cwd`, `hook_event_name`, `model`; `permission_mode` on most events. Event-specific:
  - SessionStart: `source`
  - UserPromptSubmit: `turn_id`, `prompt`
  - PermissionRequest: `turn_id`, `tool_name`, `tool_input` (`tool_input.description` may be null)
  - Stop: `turn_id`, `stop_hook_active`, `last_assistant_message`
  - Interrupt: `turn_id`, `permission_mode`
  - PostModelRequest: `status` (`completed|failed|cancelled`), `error`, `token_usage`
  - SessionEnd: `reason`
- **Handler types:** `command` and `mcp_tool` (MCP hooks use existing connections only, run synchronously, none for SessionEnd). `prompt` and `agent` handlers are parsed but skipped. **No http handler.**
- **Handler keys:** `command` (a string run through the shell, not exec form with argv), `commandWindows`, `timeout` (default 600 s; SessionEnd/Interrupt default 1 s, max 3 s), `statusMessage`, `async`, `additionalContextLimit`, `onFailure`, `includeWorkspaceRoots`. At most 8 async hooks run concurrently per session; unfinished async hooks are cancelled at session end; SessionEnd is always synchronous. [docs; src schema]
- **Output:** SessionStart/UserPromptSubmit can return `hookSpecificOutput.additionalContext` (or plain stdout) as developer context. Decisions: PreToolUse deny/rewrite, **PermissionRequest `hookSpecificOutput.decision.behavior: "allow"|"deny"`** (any deny wins; if no hook decides, the normal prompt appears), Stop `decision:"block"` continues the turn. `ask` and `updatedPermissions` are unsupported. [docs]
- **Trust:** every non-managed hook must be trusted before it runs, recorded as `[hooks.state."<source>:<event>:<group>:<handler>"] trusted_hash = "<hash of the hook declaration>"` (also `enabled`, `trusted_content_hash` for plugins). Reviewed with `/hooks` in the TUI. A changed hook declaration or a changed plugin script means untrusted again until re-approved. Managed hooks (system, MDM, cloud, `requirements.toml`) are trusted by policy. [docs; src `hooks/src/engine/discovery.rs`, `config_rules.rs`]
  - Hook trust state is only read from the **user** and **session-flags** config layers. A project or plugin layer cannot grant itself trust. [src `config_rules.rs`]
- **Per launch without editing user files:** yes, with caveats.
  - `-c 'hooks.SessionStart=[{hooks=[{type="command",command="..."}]}]'` is accepted. The `hooks` and `hooks.state` key paths are in the frozen `-c` vocabulary, and the CLI's own tests use `-c hooks.Stop=[...]`. [src `utils/cli/src/config_override.rs`, `legacy_fields.rs`] It becomes a `SessionFlags` layer with source `<session-flags>/config.toml`, which is **non-managed**, so it is still subject to trust.
  - Two ways to get trust: (1) `--dangerously-bypass-hook-trust`, one flag, runs all enabled hooks for that invocation, including repo-level ones from trusted projects (coarse, but documented "for automation that already vets hook sources"); or (2) also pass `-c 'hooks.state."<session-flags>/config.toml:session_start:0:0".trusted_hash="<hash>"'` (the session-flags layer is allowed to carry state), which needs moa to compute Codex's declaration hash (`hook_hash`: normalized event/matcher/group/handler to TOML to version hash; not documented, brittle). The key label format is from `hook_key()`; the exact event label casing (`session_start`) is **unsure**.
  - Not found: a `--hooks-file`/`--hooks-json` style flag, or a per-launch plugin dir.
- **Interactive?** Yes; this is the primary design target.
- **Not covered:** there is no StopFailure-style event; a failed turn is visible only through PostModelRequest `status: "failed"` and the app-server `turn/completed` status. "Waiting for user input" (the model's question/plan-mode prompts) has no named hook event; PermissionRequest covers approvals only. The app-server flag `waitingOnUserInput` covers it. Whether PreToolUse fires for the question tool is **unsure**.

### b) `notify`
- `notify = ["prog", "arg"...]` in config; Codex appends **one JSON argument**. Fired for **one event only**: `agent-turn-complete` with `thread-id`, `turn-id`, `cwd`, `input-messages`, `last-assistant-message`, and optional `client`. [src `hooks/src/legacy_notify.rs`; docs config reference: "Project-local `.codex/config.toml` cannot set it."]
- Can be set per launch (`-c 'notify=["prog"]'`), no trust step. Works in the TUI. Stable but legacy; hooks cover everything it does.

### c) `[tui]` notifications
- `tui.notifications` (bool or list of event types), `tui.notification_method` (`auto|osc9|osc777|bel`), `tui.notification_condition` (`unfocused` default | `always`). Event types: `agent-turn-complete`, `approval-requested`, `plan-mode-prompt`, `async-question`. [src: schema, `tui/src/chatwidget/notifications.rs`]
- Delivery is a terminal escape sequence (OSC 9 / OSC 777 / BEL), not a callback. Inside tmux that would need passthrough, and moa would have to parse the pane output. Not recommended, but note `approval-requested` and `async-question` exist only here and in the app-server.

### d) OpenTelemetry
- `[otel]` with `exporter` (`none|otlp-http|otlp-grpc`), `trace_exporter`, `metrics_exporter`, `log_user_prompt`, etc.; events include `codex.user_prompt`, `codex.tool_decision`, `codex.sandbox_outcome`, `codex.api_request`, `codex.sse_event`, `codex.conversation_starts`-style startup events. [docs config reference; src `otel/`]
- Works in the TUI, per-launch via `-c otel...`. It needs an OTLP receiver in the daemon. Rich but heavy, and the event set is not a stable lifecycle contract. Not recommended as primary.

### e) `codex exec --json`
- JSONL events: `thread.started`, `turn.started`, `turn.completed`, `turn.failed`, `item.started|updated|completed`, `error`. [src `exec/src/exec_events.rs`]. Non-interactive only; not for a TUI session.

### f) App server (`codex app-server`)
- **Status: `[experimental]`** in `--help`; WebSocket transport "experimental and unsupported" in the docs; some methods need `capabilities.experimentalApi`. JSON schema/TS bindings can be generated from the binary: `codex app-server generate-json-schema --out DIR`, `generate-ts`. [help; docs]
- **Transports:** `stdio://` (default), `unix://[PATH]`, `ws://IP:PORT`, `off`. `ws` auth: `--ws-auth capability-token|signed-bearer-token`.
- **Daemon management:** `codex app-server daemon {bootstrap,start,restart,update,stop,version,enable-remote-control,disable-remote-control}`; `codex app-server proxy --sock PATH` bridges stdio to the daemon's control socket. [help]
- **TUI attach:** `codex --remote ws://…|wss://…|unix://[PATH]` (also on `resume`, `fork`, `queue`, `archive`, `delete`, `unarchive`; `--remote-auth-token-env VAR` for bearer tokens).
- **Lifecycle signals:**
  - `thread/started`
  - `turn/started`, `turn/completed` (status incl. `interrupted`)
  - `thread/status/changed` with `status` = `notLoaded | idle | systemError | active{activeFlags:[waitingOnApproval|waitingOnUserInput]}` [src `app-server-protocol/.../thread.rs`]
  - server-to-client approval requests (e.g. `item/permissions/requestApproval`, `mcpServer/elicitation/request`)
  - `thread/closed` after the last subscriber leaves plus a grace period (`thread_unload_delay_secs`, default 60 s)
- A second connection (moa) can read status and list threads: `thread/loaded/list`, `thread/read`, `thread/resume`. In source `thread/status/changed` is published through the global outgoing sender, so it is probably broadcast to all initialized connections, not only subscribers; **unsure**, not tested.
- Works with an interactive TUI only if the TUI is attached to that server (embedded `--no-daemon` TUIs have a private in-process server with no external socket).

### g) MCP server mode
- **Removed.** `codex mcp-server` is not in `--help` and the SDK docs say "The `codex mcp-server` command was removed. Existing integrations should use the app-server." `codex mcp` now only manages *external* MCP servers Codex consumes. [help; docs codex-sdk]

### h) SDKs
- TypeScript `@openai/codex-sdk` (Node 18+); Python `openai-codex` (3.10+, "controls the local Codex app-server over JSON-RPC", stable). Both create/resume threads programmatically; they are not for attaching to an existing interactive TUI. [docs codex-sdk]

### i) Not a lifecycle signal
- `codex doctor --json` is diagnostics. The rollout JSONL tail is a polling fallback, not a contract.

---

## Q3. Per-launch configuration without touching the user's files

**Conclusion:** Yes for almost everything, via `-c key=value`, `--enable/--disable`, `-p`, and the dedicated flags. But `-c` is now labelled **deprecated** with a **frozen key list**, and any `-c` forces the in-process server.

- `-c, --config <key=value>`: "Deprecated. Override a legacy configuration key. Prefer a dedicated flag or set the key in `config.toml`. Use dotted paths for nested keys. Values are parsed as TOML or, if parsing fails, as literal strings." [help] It is **still functional** for all keys that existed when frozen (hooks, notify, otel, tui.*, approval_policy, sandbox_mode, default_permissions, permissions, projects, skills, features, developer_instructions, model_instructions_file, project_doc_*, history, log_dir, sqlite_home, mcp_servers, plugins, …). **Keys added to Codex in the future are rejected** by `-c` ("unknown configuration field … for -c/--config. Use a dedicated flag or set the key in config.toml."). [src `utils/cli/src/legacy_fields.rs`: "Frozen field names … Do not regenerate with new config fields."] Risk for the long term; fine today.
- `-p, --profile <NAME>`: layers `$CODEX_HOME/<NAME>.config.toml` on top of the user config (new "profile v2"; the older `[profiles.x]` table and the `profile` key still exist). This is a file *in the home*, so it is not "no files touched", but moa could own a profile file. It also forces the embedded server.
- Dedicated per-launch flags (no config write): `-m`, `-s/--sandbox`, `-a/--ask-for-approval`, `--dangerously-bypass-approvals-and-sandbox` (`--yolo`), `--approve-for-me`, `-C/--cd`, `--add-dir`, `--search`, `--no-alt-screen`, `--no-daemon`, `--strict-config`, `--worktree`, `--dangerously-bypass-hook-trust`, `-i`, `--oss`/`--local-provider`, `--remote`, `--enable/--disable` (translated to `-c features.<name>=…`).
- `--ignore-user-config` and `--ignore-rules` exist only on `exec`, not on the interactive TUI (help, 0.179.0). `--trust` exists only on `exec`/`review`.
- Env vars: `CODEX_HOME`, `CODEX_SQLITE_HOME`, `CODEX_EXEC_SERVER_URL` (forces embedded), `CODEX_API_KEY`/`OPENAI_API_KEY`. The docs' environment variable page was not fully read.
- Project-local `.codex/config.toml` cannot set `notify`, `profile`, `profiles` and similar keys. [docs]

---

## Q4. Identity and resume

**Conclusion:** The launcher **cannot choose the thread id** up front; moa must learn it. Learn it from the **SessionStart hook `session_id`** (also equals app-server `threadId`, hook/notify `thread-id`, and the id in the rollout file name). Resume with `codex resume <UUID|name> [PROMPT]`.

- **Assignment:** Codex generates a `ThreadId` (UUIDv7-shaped in observed rollouts). No `--session-id`/`--thread-id` flag on `codex`, `codex resume` or `codex fork`. [help; src `ThreadStartParams` has no id field]
- **Ways to learn it:**
  1. SessionStart hook payload `session_id` (correlate to the launch by env, e.g. `MOA_SESSION`, which works with `--no-daemon`).
  2. Model-run shell commands see `CODEX_THREAD_ID` in their environment. [src `core/src/exec_env.rs`] So `moactl` called by the agent can report its own id.
  3. Poll new files under `$CODEX_HOME/sessions/…`.
  4. App-server `thread/started`.
- **Resume commands** [help]:
  - `codex resume [SESSION_ID] [PROMPT]`: "Session id (UUID) or session name. UUIDs take precedence if it parses." Without an id, a picker (filtered to the current cwd) or `--last` (cwd-filtered; `--all` removes the filter; `--include-non-interactive` too).
  - `codex fork [SESSION_ID] [PROMPT]` and `--last`.
  - `codex exec resume …` for non-interactive.
  - Same overrides as the main command (`-m`, `-s`, `-a`, `-C`, `--add-dir`, `--no-daemon`, `-c`, `--dangerously-bypass-hook-trust`, …); `--worktree` is not accepted on resume. [docs cli reference]
- **Across working directories:** resume by id works from any directory. If the session's saved cwd differs from the current dir the TUI **prompts** unless `tui.resume_cwd` is set (`"current"` = launch dir, `"session"` = saved dir). [src schema `ResumeCwdMode`; docs cli reference] An unattended resume must set `-c tui.resume_cwd="session"` (or pass `-C` and the setting), otherwise it can stall on a prompt. Resume of the daemon-hosted thread also re-checks folder trust.
- **Names:** sessions can have names; `codex resume`, `queue`, `archive`, `delete` accept "id or exact session name".
- **Does it exist / last activity:**
  - Legacy layout: `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-<local timestamp>-<thread uuid>.jsonl` (archived to `$CODEX_HOME/archived_sessions/`); first line is a session-meta header; one JSON object per line. [src `rollout/src/recorder.rs`: example file name `rollout-2025-05-07T17-24-21-5973b6c0-94b8-487b-a530-2aeb6098ae0e.jsonl`; `thread_id_from_rollout_filename`]. File mtime = last activity. A revert can produce `rollout-<ts>-<id>_<rollout_id>.jsonl`.
  - **Storage is in flux:** 0.179.0 has `codex migrate-rollouts [--apply] [--thread ID] [--json]` ("Inspect or migrate legacy local sessions to paginated thread history") and a startup migration `legacy_to_paginated_v1` tracked in the SQLite state DB. The protocol default `ThreadHistoryMode` is still `Legacy`, and which layout new TUI threads use in 0.179.0 is **unsure**. Do not parse rollouts. For "does it exist" prefer: file-name glob by uuid, falling back to asking the app server (`thread/read`) or `codex resume <id>` failing; for "last activity" use mtime with the app-server `thread/list` as the authoritative fallback.
- Transcript path is also given to hooks as `transcript_path` (nullable).

---

## Q5. Starting with a prompt; sending input later

**Conclusion:** Initial prompt: yes, positional. Delivering later: **yes, supported, but only through an app server** (`codex queue`, or app-server `turn/steer` / `thread/queue/add`). Typing into the pane still works as the fallback.

- **Start:** `codex [OPTIONS] [PROMPT]` ("Optional user prompt to start the session"); also `codex resume <id> [PROMPT]` and `codex fork <id> [PROMPT]`. Use `--` before a prompt that starts with a dash. [help]
- **`codex queue --thread <UUID|exact name> --message <TEXT> [--resume] [--remote ADDR]`** (new since the TUI went daemon-first). [help; src `tui/src/session_queue_commands.rs`]
  - It calls the app-server method `thread/queue/add` (marked experimental in the protocol client: "experimental_required_message").
  - Messages are stored in a SQLite queue (`QueueStore`, ordered, per thread) and delivered by the server hosting the thread when the thread is able to take input.
  - `--resume` loads an unloaded thread on the daemon.
  - **Requires the shared daemon or `--remote`**: `--no-daemon cannot be used with codex queue.` With config overrides while a daemon runs it refuses: "cannot queue through an embedded app server while a local app-server daemon is running". So an embedded (`--no-daemon`) TUI cannot be queued to (a TUI running its own in-process server would not be reached; whether it would poll the shared SQLite queue is **unsure**, probably not by design).
- Other external paths: app-server `turn/start`, `turn/steer` (adds input to the in-flight turn, returns `turnId`), requires being connected to the server that hosts the thread.
- `codex exec resume <id> "prompt"` starts a *separate* non-interactive process on the same thread; do not run it against a live TUI thread.
- No stdin pipe, FIFO or socket exists for a standalone TUI process.

---

## Q6. Approvals and sandbox

**Conclusion:** Two knobs, `approval_policy` and `sandbox_mode`, plus named permission profiles. The allow list for commands is the **rules** system (`prefix_rule`), which is **not suppliable per launch**; but a per-launch PermissionRequest hook can allow commands.

- **Approval policy** (`-a/--ask-for-approval`, config `approval_policy`): in 0.179.0 only `on-request` and `never` are listed by `--help`; the schema also has `{ granular = { sandbox_approval, rules, skill_approval, request_permissions, mcp_elicitations } }`. `untrusted` is unsupported; `on-failure` is deprecated. [help; docs config reference; src schema]
  - `approvals_reviewer = user | auto_review`; `--approve-for-me` routes approvals through automatic review using workspace-write (`--not-so-yolo` is its alias in docs).
- **Sandbox** (`-s/--sandbox`, config `sandbox_mode`): `read-only | workspace-write | danger-full-access`. `[sandbox_workspace_write]` has `network_access`, `exclude_slash_tmp`, `exclude_tmpdir_env_var`. `--dangerously-bypass-approvals-and-sandbox` (`--yolo`) disables both. [help]
- **Permission profiles:** `default_permissions = "<name>"` (names starting `:` are built in) with `[permissions.<name>]` tables (`filesystem`, `workspace_roots`, `network.{enabled,mode,domains,unix_sockets,proxy_url,socks_url}`); do not combine with `sandbox_mode`. `codex sandbox -P NAME` tests a profile; `--allow-unix-socket PATH` exists on `codex sandbox`. The network `unix_sockets` entry is the way to let sandboxed commands (e.g. `moactl`) reach moa's Unix socket. [src schema; help]
- **Command allow list (rules):**
  - `prefix_rule(pattern=["gh","pr","view"], decision="allow"|"prompt"|"forbidden", justification=…, match=[…], not_match=[…])` in `<layer>/rules/*.rules`, e.g. `$CODEX_HOME/rules/default.rules`; project `.codex/rules/` only when the project layer is trusted. Most restrictive decision wins. `decision = "allow"` runs the command **outside the sandbox without prompting**. Approving "always allow" in the TUI appends to `$CODEX_HOME/rules/default.rules`. Docs call rules experimental. [docs: learn.chatgpt.com/docs/agent-configuration/rules]
  - `codex execpolicy check --rules FILE -- cmd…` is documented but **no `execpolicy` subcommand appears in 0.179.0 `--help`**; treat as unavailable/moved. The rules code lives in the `execpolicy`/`execpolicy-rules` crates.
  - **Per launch:** no flag or `-c` key for rules (docs say so; `--ignore-rules` is `exec`-only). Options: (1) write moa's own rules file into the account's `rules/` dir once (modifies the home, but moa owns the file; with a project-agnostic pattern like `["moactl"]`); (2) a session-flags PermissionRequest hook returning `decision.behavior:"allow"` for `moactl …` commands (needs the hook trust step); (3) run with `-a never -s workspace-write`, which never asks but fails the command instead of escalating (not equivalent).

---

## Q7. Working directory and project trust

**Conclusion:** cwd = launch directory unless `-C/--cd <DIR>`. Trust is recorded per project in the *user* `config.toml`; an untrusted new folder shows a trust screen in the TUI. Git worktrees map to the **main repo's** trust entry.

- **cwd:** `-C, --cd <DIR>` "Tell the agent to use the specified directory as its working root"; otherwise the process cwd. For `resume`/`fork` see `tui.resume_cwd` (Q4). `--add-dir` adds writable dirs. Project root = nearest ancestor with a marker (`project_root_markers`, default `[".git"]`); AGENTS.md and `.codex/` layers are discovered between root and cwd.
- **Trust prompt:** `TrustDirectoryWidget` ("folder consent") in `tui/src/onboarding/directory_trust.rs`: choices Trust / don't trust. Result stored as `[projects."<abs path>"] trust_level = "trusted" | "untrusted"` in `$CODEX_HOME/config.toml`. Untrusted projects skip project-scoped `.codex/` layers (config, hooks, rules) but user/system hooks still run. [docs; src]
- **Worktrees:** `resolve_root_git_project_for_trust` resolves a worktree to the **main repository root** "via filesystem inspection without invoking git". [src `git-utils/src/trust.rs`] So if the main repo is already trusted, a new worktree of it should not prompt. For a repo never trusted, the first launch in a fresh worktree blocks on the trust prompt.
- **Unattended first launch blockers (interactive TUI):**
  1. login screen if the home is not authenticated;
  2. folder trust screen (pre-seed with a `projects` entry in that home's `config.toml`; whether `-c 'projects."<path>".trust_level="trusted"'` is honoured by the consent check is **unsure**; the `--trust` flag exists only for `exec`/`review`);
  3. `tui.resume_cwd` prompt on cross-dir resume;
  4. update prompt (`check_for_update_on_startup = false` suppresses);
  5. one-off notices/NUX/migration prompts tracked under `[notice]` and `tui.model_availability_nux` (e.g. an "external config migration" prompt; `hide_full_access_warning` for yolo);
  6. a "full access" confirmation when using the bypass flag may appear unless acknowledged (**unsure**).
- **Sandbox vs worktrees (unsure):** in a git worktree `.git` is a file pointing into the main repo's `.git/worktrees/…`, which is outside the workspace-write root; commits may be blocked in the sandbox. Mitigate with `--add-dir <main repo .git dir>` (not tested).
- Codex has its own managed worktree flag `--worktree` ("Run the session in a new managed Git worktree"; not accepted on resume); moa already manages worktrees itself.

---

## Q8. ACP

**Conclusion:** Yes. `agentclientprotocol/codex-acp` (npm `@agentclientprotocol/codex-acp`), **v2.16.1**, active (last push 2026-12-18), TypeScript, Apache-2.0, 646 stars. The older Rust `zed-industries/codex-acp` is archived (last push 2026-07-22). [GitHub API; repo README]

- It is a stdio ACP agent that **starts `codex app-server` and translates**. So it needs a Codex binary: `CODEX_PATH` selects one, otherwise a bundled one.
- Supports: `session/load` with replay, `session/fork`, `session/rewind`, read-only history `_session/read`, permission requests, approval/sandbox modes (`read-only`, `workspace-write`, `agent`, `agent-full-access`, `permission-profile:<id>`), MCP servers from the client (stdio/HTTP/ACP), slash commands (`/status /mcp /skills /goal /review /review-branch /review-commit /compact /logout`), subagent sessions, background terminal tasks, mid-turn steering (some as "AIR extensions"). [README]
- Env: `CODEX_PATH`, `CODEX_API_KEY` (wins) / `OPENAI_API_KEY`, `CODEX_CONFIG` (JSON merged into session config), `MODEL_PROVIDER`, `DEFAULT_AUTH_REQUEST`, `INITIAL_AGENT_MODE`, `NO_BROWSER`, `APP_SERVER_LOGS`. **`CODEX_HOME` is not mentioned in the README**; since it spawns the Codex binary the env would normally be inherited (**unsure**, not confirmed).
- Maturity: 748 commits, 99 open issues, release-please releases, preview channel. Earlier research said 2.5.0; it is now 2.16.1.
- Not checked: whether it implements `session/resume` without replay or the ACP `systemPrompt` field (the November note asked for feature detection of these; keep that).

---

## Q9. Instructions

**Conclusion:** `AGENTS.md` (global in `$CODEX_HOME`, then project chain) plus config keys. No per-launch plugin dir; per-launch extra instructions only via `-c developer_instructions=…` or hook `additionalContext`.

- **AGENTS.md:** global: `$CODEX_HOME/AGENTS.override.md` if present else `AGENTS.md` (first non-empty only). Project: from the project root down to cwd, in each dir the first of `AGENTS.override.md`, `AGENTS.md`, then `project_doc_fallback_filenames`; concatenated root to cwd; total cap `project_doc_max_bytes` (default 32 KiB). [docs agents-md]
- **Config keys:** `developer_instructions` (string, extra developer-role instructions), `model_instructions_file` (path; **replaces** the built-in instructions), `instructions` (legacy), `include_*_instructions`, `compact_prompt`. Per launch: `-c developer_instructions="..."`.
- **Hooks as instruction injectors:** SessionStart/UserPromptSubmit/SubagentStart `additionalContext` is added as developer context (this is exactly how moa's "peers note" works for Claude), but only with a trusted hook.
- **Skills/plugins:** Codex has plugins (`codex plugin add|list|remove|marketplace …`, `.codex-plugin/plugin.json`, bundled `hooks/hooks.json`, skills, MCP servers) installed into the home from marketplaces; `plugins.<name@marketplace>.enabled`, `marketplaces.*` in config. Skills are discovered in the repo/user skill dirs; `skills.config = [{path|name, enabled}]` toggles only. [src schema; help] **No `--plugin-dir`-style flag was found** in any `--help`. So the Claude trick (inject a plugin for one launch) has no direct equivalent; options are (1) install a moa plugin/marketplace into each account home once (modifies the home; plugin hook trust has a content-hash step), or (2) inject hooks via `-c hooks…` and ship the "ask peers" instructions through `developer_instructions` and a `moactl` that is on PATH, or (3) put a `moa` skill in the user skill dir. Whether a per-launch local marketplace via `-c marketplaces…` loads **is unsure**.

---

## Q10. What changed since the November research file (codex-cli 0.167.2 to 0.179.0)

Claims in `3-agents.md` section 5 and elsewhere about Codex, checked one by one:

1. **"codex-cli 0.167.2"**: now 0.179.0 (12 minor versions). Docs moved from `developers.openai.com/codex/*` to `learn.chatgpt.com/docs/*` (308 redirects, 2026-12-20). The sources list in the file will 308 now.
2. **"`codex --remote unix://…` / `codex app-server --listen unix://PATH|ws://…`"**: still true, but now incomplete and misleading by omission: the plain TUI **auto-uses a shared per-home daemon by default** (`daemon_auto_start`, stable) and the app-server has `daemon`, `proxy`, ws auth flags and `remote-control`. The file's phase-1/phase-2 split ("hooks now, app-server later") should be revisited because the daemon changes which env reaches hooks.
3. **"`codex queue --thread <id> --message …` … no tmux typing"**: the command exists, but it **only works against the shared daemon or `--remote`**, not an embedded `--no-daemon` TUI, and calls the experimental `thread/queue/add`.
4. **"Codex hooks need one-time trust per hash"**: still true; new detail: state lives in `[hooks.state."<key>"]`, session-flags layers can carry hooks and their own trust state, and `--dangerously-bypass-hook-trust` now **also forces the embedded server**. The file's remark that it "bypasses *all* hooks, repo ones included" is consistent with the flag text.
5. **"Handlers: `command` and `mcp_tool` only … no http … `async` supported … default timeout 600 s, 1 s for SessionEnd/Interrupt"**: still correct. Added keys: `onFailure`, `includeWorkspaceRoots`, `additionalContextLimit`; `command` is a shell string (no exec-form `args`; the moa design's `{"command": ..., "args": ["hook","claude"]}` form from section 6.7 is a Claude-only shape).
6. **"SessionEnd … also fires after 30 min idle and not open"**: not found in docs or source. In the source SessionEnd runs when the thread is shut down; under the daemon an idle thread unloads `thread_unload_delay_secs` (default **60 s**) after its last subscriber leaves. Treat the "30 min" figure as unverified/outdated.
7. **Hook events list**: matches (SessionStart, SessionEnd, SubagentStart/Stop, PreToolUse, PermissionRequest, PostToolUse, Pre/PostModelRequest, Pre/PostCompact, UserPromptSubmit, Stop, Interrupt). New fields: `PostModelRequest.status/error/token_usage`.
8. **"`notify` … Hooks supersede it, so skip it"**: payload now also has an optional `client`; still only `agent-turn-complete`. The recommendation stands. New: `tui.notification_*` settings and event types `approval-requested`, `plan-mode-prompt`, `async-question` (terminal escapes only).
9. **"No `--session-id` at launch"**: still true. New helpers: `CODEX_THREAD_ID` is exported to model-run commands; session names are accepted by `resume`/`queue`.
10. **"Transcripts: `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-<ISO-ts>-<uuid>.jsonl` … not a stable interface"**: still the legacy layout, but 0.179.0 ships a **legacy-to-paginated migration** (`codex migrate-rollouts`, startup migration, SQLite-tracked) so the layout is actively changing.
11. **"`thread/status/changed` with `{type:"active", activeFlags:["waitingOnApproval"]}`"**: confirmed, plus `waitingOnUserInput` and `idle|notLoaded|systemError`.
12. **"`@agentclientprotocol/codex-acp` 2.5.0"**: now **2.16.1**; `zed-industries/codex-acp` is archived (still true).
13. **"Works for Codex: yes (Codex MCP)" (the moactl/MCP row)**: `codex mcp-server` was **removed**; Codex remains an MCP *client* (`codex mcp add|list|get|remove|login|logout`). An MCP-server route to message Codex no longer exists; use `codex queue`/app-server.
14. **Approval policies**: if the file or the cockpit design assumed `untrusted` or `on-failure`, those are no longer valid choices (`on-request`, `never`, `granular` only).
15. **`-c`**: not covered in the file; it is now labelled "Deprecated" with a frozen vocabulary and it silently disables the shared daemon.
16. **New commands the file does not mention**: `codex agents` (agent command center), `archive/unarchive/delete`, `doctor`, `fork`, `migrate-rollouts`, `plugin`, `--worktree`, `--approve-for-me`, `--no-daemon`.
17. **`execpolicy`**: docs still show `codex execpolicy check`, but the 0.179.0 binary does not list it.

---

## What this means for a Codex agent kind

Legend for confidence: High / Medium / Low.

| Cockpit duty (Claude today) | Codex mechanism | Sure? | Biggest risk |
|---|---|---|---|
| **Launch with env and argv** | `CODEX_HOME=<store> MOA_SESSION=… MOA_BRAIN=… codex --no-daemon -C <dir> [-c …] [prompt]`; prompt is positional; add `--no-alt-screen` only if tmux scrolling needs it. The account launcher stays an absolute path. | High | Without `--no-daemon` the thread runs in the shared daemon and the env (and any `-c`) does not reach hooks. Also first-run screens (login, folder trust, update/NUX) can stall an unattended launch. |
| **Know the conversation id (no `--session-id`)** | Learn it: SessionStart hook `session_id`, matched to the launch by `MOA_SESSION` in the hook's env (inherited on Unix with `--no-daemon`). Fallbacks: `CODEX_THREAD_ID` seen by `moactl` run inside the agent; rollout file name. | High | Id rotates on `/clear` and `source=resume|fork|clear` (same as Claude; needs the env-carried slot). Until SessionStart fires moa has no id. |
| **Learn working / waiting / finished** | Hooks: UserPromptSubmit = working; PermissionRequest = needs approval; Stop (`last_assistant_message`) = turn finished; Interrupt = interrupted; SessionEnd = ended. Hook binary: `command` string via shell (slower than Claude's exec form; `async: true`, except SessionStart which returns `additionalContext`). Phase 2 or cross-check: app-server `thread/status/changed` (`waitingOnApproval`, `waitingOnUserInput`) via a moa-owned `codex app-server` plus `codex --remote unix://…` (but then env no longer reaches hooks; map by thread id instead). | Medium-High (hooks), Medium (app-server) | Hook trust: per-launch hooks via `-c hooks…` are still untrusted until `--dangerously-bypass-hook-trust` (global bypass) or a computed `hooks.state…trusted_hash` (undocumented hash). No hook for the model's question prompts (use `waitingOnUserInput` or accept "working" until Stop). No failure event except PostModelRequest. |
| **Resume** | `CODEX_HOME=<store> … codex resume <uuid> --no-daemon -C <dir> -c tui.resume_cwd="session"`; refuse when the recorded store differs (same rule as Claude). | High | A cross-cwd prompt or folder-trust prompt if not pre-answered. Resume UX relies on the id learned earlier; ids from a rotated conversation. |
| **Sleep (end to free memory, resume later)** | Close the pane (SIGHUP/`kill-window`) after the last Stop; resume by id. With `--no-daemon` the process is the thread, so closing frees memory. SessionEnd hook has a 1 s (max 3 s) budget; it only needs to enqueue. | Medium-High | A hard kill produces no SessionEnd; moa must infer from pane death. Check the rollout is flushed before sleeping (the thread is idle, so Stop already fired). |
| **Check a conversation exists / last activity** | `$CODEX_HOME/sessions/**/rollout-*-<uuid>.jsonl` glob + mtime; fall back to app-server `thread/read`/`thread/list` if the file is not found. | Medium | Rollout layout migration to paginated history (`migrate-rollouts`); do not parse the format. |
| **Deliver a message into a running session ("ask")** | Preferred long-term: `codex queue --thread <uuid> --message …` against the shared daemon, which requires *not* using `--no-daemon` for that session (then hook env/`-c` are lost). Practical today: keep `--no-daemon` and type into the pane (tmux `send-keys`/paste) exactly as for Claude. Or host sessions on a moa-owned app-server (`--remote`) and use `turn/steer` / `thread/queue/add`. | Medium (typing: High; queue: Medium) | Real design fork: per-launch env/hook injection (`--no-daemon`) versus native message delivery (daemon/`--remote`). Both together require identifying hooks by thread id instead of env, and trusting hooks from the *user* layer. `thread/queue/add` is experimental. |
| **Inject its plugin (tracking hooks + "peers" skill)** | No `--plugin-dir`. Hooks: `-c hooks.<Event>=[…]` (session-flags layer) plus trust bypass; or a one-time install into each account's `hooks.json`/plugin with one-time `/hooks` trust and a byte-stable command string (stable symlink path). Peers note: SessionStart `additionalContext`, or `-c developer_instructions=…`. Skill: `moa` skill in the account's skills dir or a plugin. | Medium-Low | The biggest gap versus Claude. Per-launch trust-free injection is not available; persistent install modifies the user's home and needs a one-time manual trust. `-c` is deprecated and frozen. |
| **Pre-allow its own commands (`moactl`)** | Rules file `rules/default.rules` in the account home: `prefix_rule(pattern=["moactl"], decision="allow")` (not per launch); or a PermissionRequest hook returning allow; plus sandbox socket access (`permissions.<name>.network.unix_sockets` or `--add-dir`) so `moactl` can reach moa's Unix socket from inside the sandbox. | Medium | No per-launch rules flag. `allow` rules run the command outside the sandbox. Unix-socket access under `workspace-write` is **unverified**; test it before relying on it. |
| **Central agent over ACP (Codex as a worker or as moa)** | `@agentclientprotocol/codex-acp` 2.16.1 (spawns `codex app-server`), `CODEX_PATH`, `CODEX_CONFIG`. | Medium | Whether it honours `CODEX_HOME` per account (README silent), and ACP/adapter churn (11 minors since November). |

### Recommended shape (my read, not a decision)
1. **Phase 1:** `codex --no-daemon` per tab, hooks for state, typed delivery, id from SessionStart, hooks supplied per launch with `-c` and `--dangerously-bypass-hook-trust` (or a one-time user-layer install and trust, which avoids the bypass). That gives parity with Claude except (a) no "waiting on a question" signal and (b) no trust-free plugin injection.
2. **Phase 2:** evaluate a moa-owned app-server plus `codex --remote unix://…` per account home: native state, `queue`/`turn/steer` delivery, no hooks needed. Verify first that the TUI works well attached to a custom socket, how env/cwd are set per thread (thread-start params `cwd`, `config`), and that `thread/status/changed` reaches a second observer connection.

### Could not verify
- That `thread/status/changed` is delivered to a non-subscribed second connection; the exact hook-state key label casing and the hash algorithm for a computed `trusted_hash`; whether `-c projects."<path>".trust_level` skips the folder prompt.
- Which rollout layout 0.179.0 writes for new TUI threads; whether a `--no-daemon` TUI polls the shared SQLite queue.
- Behaviour of `waitingOnUserInput` versus hooks for plan/question prompts; whether the question tool triggers PreToolUse.
- `CODEX_HOME` handling inside `codex-acp`; unix-socket access from the sandbox; commits inside a git worktree under `workspace-write`.
- Full list of env vars (the environment variables doc page was not read). The source checked is `main` of 2026-12-20, a few commits past 0.179.0.
