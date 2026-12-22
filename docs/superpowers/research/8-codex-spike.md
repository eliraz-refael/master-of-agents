# Codex CLI 0.179.0 in a tmux tab: what the hooks really send (spike, 2026-12-21)

A throwaway spike answered the 17 checks in the design draft's "What only the user can check"
(`docs/superpowers/specs/2026-12-20-moa-codex-sessions-design.md`). Real `codex` 0.179.0 ran on the owner's Codex
account in a private tmux server (`tmux -L codex-spike`, 140x45). A logging hook recorded every
call: a millisecond timestamp, the full stdin payload, and `MOA_SESSION`, `MOA_BRAIN`, `TMUX`,
`TMUX_PANE`, `CODEX_HOME`, `CODEX_THREAD_ID`, `PWD`. Its SessionStart answer added the context
"The spike's secret word is marmalade." About 25 model turns in all, every prompt tiny, all work in
scratch git repos inside the spike folder. Raw data stays in the spike folder (`hooks.jsonl`, about
210 lines, and `caps/*.txt` screen captures); it is not in the repo.

Notation: `$SPIKE` is the spike folder; `<store>` is the Codex folder (`~/.codex` here). Ids are
the spike's own throwaway ids. Account fields: no hook payload carries an account, user or email
field (checked on every event).

## The launch command that works

```
CODEX_HOME=<store> MOA_SESSION=<id> MOA_BRAIN=<brain> \
codex --no-daemon -C <folder> \
  --dangerously-bypass-hook-trust \
  -c 'hooks.SessionStart=[{hooks=[{type="command",command="<hook> SessionStart",timeout=5}]}]' \
  -c 'hooks.SessionEnd=[{hooks=[{type="command",command="<hook> SessionEnd",timeout=3}]}]' \
  -c 'hooks.Interrupt=[{hooks=[{type="command",command="<hook> Interrupt",timeout=3}]}]' \
  -c 'hooks.UserPromptSubmit=[{hooks=[{type="command",command="<hook> UserPromptSubmit",async=true}]}]' \
  … the same async form for PreToolUse, PermissionRequest, PostToolUse, PreModelRequest,
    PostModelRequest, PreCompact, PostCompact, Stop, SubagentStart, SubagentStop …
  -c check_for_update_on_startup=false \
  [ -c 'projects={"<abs folder>"={trust_level="trusted"}}' ]   # only if moa may pass trust; see check 4
  [ '<prompt>' ]
```

- Every `hooks.<Event>=[…]` form was accepted the first time, all 14 events, `async=true` on all
  but SessionStart, SessionEnd and Interrupt. None of them caused a "-c is deprecated" warning
  (`-c approvals_reviewer=…` does: "-c/--config is deprecated for approvals_reviewer. Save defaults
  in config.toml.").
- Resume: `codex resume <id> --no-daemon -c 'tui.resume_cwd="session"'` plus the same hook flags
  works (check 16).
- The user's own trusted hooks in `<store>/hooks.json` also run for these launches (they did here;
  they ignored the spike because their own env markers were unset). That is expected: the bypass
  adds trust, it does not replace layers.

## The 17 checks

| # | Check | Verdict |
|---|---|---|
| 1 | `-c` hooks with the bypass flag run; SessionStart context reaches the model; banner? | **Confirmed.** Context reached the model ("marmalade"). The bypass shows only as a startup warning behind the footer's "⚠ 3 warnings · f2 to view", no banner. |
| 2 | `MOA_SESSION`, `TMUX`, `TMUX_PANE` reach hooks with `--no-daemon` | **Confirmed** on every event, subagent and auto-review events included. `CODEX_THREAD_ID` is **not** in the hook env. |
| 3 | `CODEX_HOME=~/.codex` = same login as unset | **Confirmed** as far as visible: both start straight to the prompt and run a turn, no login screen. Unset, the hook sees no `CODEX_HOME` at all. |
| 4 | Worktree of a trusted repo: no trust screen; never-trusted repo: screen + start-screen need | **Confirmed**, with a twist: no hook fires while the trust screen shows, and none fires on a trusted start either until the first prompt (check 15), so the 10-second "start-screen need" can't work. `-c 'projects={"<path>"={trust_level="trusted"}}'` skips the screen and writes nothing; the dotted form `-c 'projects."<path>".trust_level=…'` does **not** skip it. |
| 5 | A commit in a worktree under the default sandbox | **Refuted, but not worktree-specific:** `git add` fails with `index.lock: Operation not permitted` in the worktree **and in the main repo**. The default sandbox keeps `.git` read-only everywhere. |
| 6 | PreToolUse for the question tool, and its `tool_name` | **Confirmed:** `tool_name: "request_user_input_async"`, `tool_input.questions[{title, options}]`. It is **asynchronous**: PostToolUse follows at once. In default mode the turn then ends (Stop) with the question still open; in plan mode the model waits inside the turn with a `clocksleep` tool. |
| 7 | Bracketed paste of a long ask arrives whole; Enter sends it, idle and mid-turn | **Confirmed idle** (1,499 chars, byte-identical; the screen shows "[Pasted Content 1499 chars]"). **Mid-turn it steers the running turn:** UserPromptSubmit fires at once with the **same `turn_id`**, and the turn's single Stop answers only the last message. |
| 8 | `moactl` from inside Codex: socket blocked? offered outside? 9-minute wait? | **Blocked in the sandbox** (`connect`: `PermissionError(1, 'Operation not permitted')`). (Whether the model asks for escalation unprompted was not tested: the first prompt forbade it.) Asked for it, Codex shows its approval prompt (or the auto-reviewer approves) and outside the sandbox it connects. **A 9-minute wait survives**, with no timeout to set. |
| 9 | Closing the tab sends SessionEnd? `/quit` sends SessionEnd `other`? | **Killing the window sends nothing.** `/quit` and one Ctrl-C send SessionEnd `reason: "other"`, one per thread still loaded (several at once). |
| 10 | `codex resume <unknown id>` exits | **Confirmed:** exits with status 1 in about 2 s: "ERROR: No saved session found with ID …". |
| 11 | Interrupt on Esc; failed request retried? | **Interrupt confirmed** (93 ms after Esc), with no Stop and no PostToolUse; the running command keeps going as a "background terminal". Retries: **not determined** (no failure provoked); payloads carry `attempt_number`. |
| 12 | With `--approve-for-me`, PermissionRequest fires? | **Fires.** The auto-reviewer's own work then shows up as events of the same session: a separate `turn_id`, `model: "codex-auto-review"`, `permission_mode: "bypassPermissions"`. The owner's `config.toml` already sets `approvals_reviewer = "auto_review"`, so this is their default too. |
| 13 | Scrollback and copy mode in a Codex tab | **Need `--no-alt-screen`.** By default the pane is on the alternate screen (`alternate_on=1`, `history_size=0`, mouse tracking on). With `--no-alt-screen`: `alternate_on=0`, tmux history fills, mouse off. |
| 14 | A real install's process tree | **Recorded:** pane → `…/codex-0.179.0/lib/codex/bin/codex <argv>` (the profile's `bin/codex` is a bash wrapper that `exec`s it) → children: MCP servers, `codex-code-mode-host`, and commands Codex runs. |
| 15 | When SessionStart fires; always before the first UserPromptSubmit? | **At the first prompt, not when the screen comes up.** It always came first: 114 to 191 ms before UserPromptSubmit, a prompt given at launch included. The conversation id and rollout file already exist from screen-up. |
| 16 | Source word per command; does the id change | `startup` (fresh), `startup` (**`/new`**), `clear` (`/clear`), `fork` (`/fork`), `resume` (`codex resume <id>` on the command line): new id each time except resume. **In-session `/resume` sends nothing at all**: no SessionStart and no events afterwards. Every one fires at the next prompt, not at the command. |
| 17 | Subagents: ids, events, markers | Subagent events carry the **parent's `session_id`** plus `agent_id` (the subagent's own thread id) and `agent_type`, and their own `turn_id`. Seen: SubagentStart, PreModelRequest/PostModelRequest, SubagentStop (with `last_assistant_message`). No SessionStart, Stop or UserPromptSubmit for the subagent. |

## Evidence by check

### 1. Hooks run, context reaches the model, the bypass notice
Launch in a scratch repo with trust passed on the command line, no prompt; typed "What is the
spike's secret word? Reply with just the word." The answer was `marmalade`. Hook lines (trimmed):

```
11:08:59.337 SessionStart     sid=01a297db… MOA_SESSION=spike-1 TMUX_PANE=%3 source=startup
11:08:59.515 UserPromptSubmit turn=01a297dc-7b7c… prompt="What is the spike's secret word? …"
11:08:59.625 PreModelRequest  kind=sampling attempt_number=1
11:09:02.018 PostModelRequest status=completed error=null token_usage{…}
11:09:02.026 Stop             last_assistant_message="marmalade"
```

F2 lists the startup warnings: "`--dangerously-bypass-hook-trust` is enabled. Enabled hooks may run
without review for this invocation." The others were the owner's MCP servers failing to start.
Nothing blocks the prompt.

Also on screen at startup, sometimes: a **"Your 2026 Codex Recap" card** (Watch now / Don't ask
again for 2026; "esc dismiss · type to continue"). Typed text goes to the composer under it, and
Enter submitted the prompt and closed the card. Esc stops dismissing it once text is typed.
It appeared on launches without a launch prompt; not on launches with one.

### 2. The tab's env reaches hooks
Every line, all events: `MOA_SESSION=spike-1`, `MOA_BRAIN=spike`,
`TMUX=/tmp/tmux-UID/codex-spike,…`, `TMUX_PANE=%3`, `CODEX_HOME=<store>` (when set),
`PWD` = the session folder. `CODEX_THREAD_ID` was null in every hook: it is for model-run
commands, not hooks. The hook process's parent is the `codex` process itself.

### 3. `CODEX_HOME` set against unset
Same repo, prompt at launch, once with `CODEX_HOME=<store>`, once with it removed from the env
(`env -u CODEX_HOME`). Both: no login screen, turn answered, same status line. Credentials were not
read; the home here stores its login in a file (`auth.json` exists), so the keyring-key question
did not arise. With it unset the hook's `CODEX_HOME` is null, so the normalizer can't read the
store from the hook env unless moa sets it, which supports call 3.

### 4. Folder trust
- A never-seen scratch repo, no trust passed: the "Folder access" screen ("Trust this folder? …
  Your trust decision will be saved." · 1. Trust and continue · 2. Back to Agent Command Center ·
  "enter continue · esc back · ⌃c quit"). **No hook fired** in 12 s on it. Ctrl-C quits with exit 0.
- Trust passed as `-c 'projects."<path>".trust_level="trusted"'`: **screen still shown**.
- Trust passed as `-c 'projects={"<path>"={trust_level="trusted"}}'`: **no screen**, session works,
  `config.toml` checksum unchanged (checked after every launch).
- `git worktree add` of that repo inside the spike folder, only the main repo trusted (inline form):
  **no screen** in the worktree. Without any trust: the screen, with "Note: You're in a subdirectory
  of a Git project. Trusting will apply to the repository root: <main repo>".
- `codex resume <id>` re-checks trust for the conversation's folder (the screen appeared on a resume
  until trust was passed).

### 5. Commits under the default sandbox
In the worktree: "Create note.txt … commit it … do not request escalated permissions." Result:
`fatal: Unable to create '<main>/.git/worktrees/repo-a-wt/index.lock': Operation not permitted`.
The same prompt in the main repo: `fatal: Unable to create '<main>/.git/index.lock': Operation not
permitted`. The spike folder is under `/private/tmp`, which the sandbox lets Codex write, so the
cause is `.git` being read-only in the sandbox, not the worktree's outside `.git`. A commit asks
for escalation (approval) in any repo; `--add-dir <main .git>` is unlikely to help and was not tried.

### 6. The question tool
- Default mode, "Use your tool for asking the user a multiple-choice question …": PreToolUse
  `tool_name: "request_user_input_async"`, `tool_input: {"questions":[{"title":"Do you prefer red or
  blue?","options":["Red","Blue"]}]}`; PostToolUse 95 ms later with `tool_response:
  "{\"accepted\":true}"`; then Stop, `last_assistant_message: "I sent the poll."`. The question
  stays on screen after the turn ended.
- Plan mode (⇧tab): the same tool, then `PreToolUse tool_name: "clocksleep"` (the model waits in the
  turn). The footer shows "Queued follow-up inputs · ? 1 question · ⇧← to answer". Answering fired
  PostToolUse `clocksleep`, then **UserPromptSubmit with the same `turn_id`** and
  `prompt: "<send_user_message_question_reply>\n[{\"answer\":\"hello\",\"question\":…}]"`, then
  Stop with `last_assistant_message: null` and the plan's "Implement this plan?" menu after it
  (no event for that menu).
- No PermissionRequest is involved. No other ask tool was seen.

### 7. Bracketed paste
- Idle: `load-buffer` + `paste-buffer -p` of a 1,501-byte line starting
  `[moa · message from tester · ask #1] `, Enter 0.5 s later. UserPromptSubmit `prompt` was the
  whole text (1,499 characters, equal to the file). Answer `ok` in Stop.
- Mid-turn (during `sleep 20`): the paste plus Enter fired UserPromptSubmit at once
  (`turn_id` = the running turn's), then a PreModelRequest while the sleep still ran. The turn's
  one Stop carried `ok3`, the answer to the pasted ask only.
- **Typing is not pasting.** `send-keys -l '<text>'` followed at once by `send-keys Enter` did not
  submit: Codex's paste-burst detection turned that Enter into a newline, and the text merged into
  the next message. With a 1 s pause before Enter it submits.
- **Typed text lands in dialogs.** `/new` opens "Where should the new conversation run? 1. Use
  current Git worktree 2. Create new Git worktree". A prompt typed while it was open picked
  option 2: Codex **created a managed worktree in `<store>/worktrees/588c/repo-a`** and moved the
  session there. Another time the startup-warnings overlay (F2) swallowed the first 40 characters
  of a typed prompt.

### 8. `moactl` stand-in: sandbox, approval, long waits
Stand-in: `$SPIKE/fake-moactl N` connects to a unix socket in `$SPIKE/sock`, sends a line, waits
N seconds, prints the result.
- Sandboxed: `CONNECT FAILED: PermissionError(1, 'Operation not permitted')`, though the socket
  file is in a sandbox-writable folder. So moa's socket is blocked whatever its path.
- Asked to run it with escalation, the user-review path (`-c approvals_reviewer="user"`) showed
  "Would you like to run the following command? … 1. Yes, proceed (y) 2. Yes, and don't ask again
  for commands that start with `<the full command line>` (p) 3. No, and tell Codex what to do
  differently (esc)". PermissionRequest carried `tool_input: {command, description,
  sandbox_permissions: "require_escalated"}`. Option 2 would save a prefix rule for that exact
  command line, so a rule for "moactl" needs the user to keep the command short.
- With the owner's default (`auto_review`) the reviewer approved by itself (reading the script with
  `sed` and `file` first), and the command ran outside the sandbox.
- **No event fires when the user approves.** The tool keeps running; PreModelRequest events (the
  model checking on the command) and finally PostToolUse follow.
- 90 s run (escalated): finished, output returned, PostToolUse after 90 s, Stop.
- Long runs run as Codex "background terminals" with the model checking on them. Tool input had
  only `command` (no timeout field). After approval the model checked at +26 s, +32 s, then went
  quiet for minutes.
- **9 minutes passed** (one full run, under `--approve-for-me`): approved and connected at
  11:27:17, the model's last check at 11:27:47, then 8.5 minutes with no event at all, PostToolUse
  at 11:36:18 (the socket closed after 540.0 s), Stop at 11:36:21 with the full output. No timeout
  message, no time limit to set. A first try had been cut at 3.5 minutes by a stray Esc (the
  spike's mistake, not Codex's).
- A model-run (sandboxed) command sees `MOA_SESSION`, `MOA_BRAIN`, `TMUX_PANE`, `CODEX_HOME` and
  `CODEX_THREAD_ID` (= the hook's `session_id`), so `moactl` can tell who calls it.
- Esc during such a run interrupts the turn, but the command keeps running to its end in the
  background (the interrupted 540 s run still closed its socket after 540.0 s).

### 9. Closing the tab, `/quit`
- `tmux kill-window`: the `codex` process ended, **no hook fired**.
- `/quit`: SessionEnd `reason: "other"` for **every thread the process still had loaded**, e.g. the
  current and the previous conversation, 1 to 10 ms apart. It also fired for a `/new` thread that
  never had a prompt and so never sent SessionStart. Then the screen printed "To continue this
  session, run: codex resume <id>" and exited 0.
- One Ctrl-C at an idle prompt quits the same way (SessionEnd `other`, exit 0).
- SessionEnd also fires **without any quit**: a conversation left by `/new` or `/clear` ends
  about 60 s later (e.g. `/new` at 11:15:5x, the old conversation's SessionEnd at 11:16:52; `/clear`
  at 11:16:08, SessionEnd at 11:17:08), while the tab goes on with the new conversation.
  The research note's daemon unload delay (60 s) applies in `--no-daemon` too.

### 10. Resume of an unknown id
`codex resume 01a29999-0000-7000-8000-000000000000 --no-daemon -c tui.resume_cwd="session"`:
`ERROR: No saved session found with ID 01a29999-…. Run codex resume without an ID to choose from
existing sessions.` Exit status 1, about 2 s. No picker.

### 11. Esc
"Run `sleep 15` …", Esc 2 s into the command: Interrupt 93 ms later with `turn_id`. No Stop, no
PostToolUse then or later. Screen: "■ Conversation interrupted - use /feedback if something went
wrong · 1 background terminal running · /ps to view · /stop to close". Note the shortcut list:
"esc esc  Edit last message" when idle, so moa must never send Esc to a Codex tab.
A failed model request was not provoked; `PreModelRequest`/`PostModelRequest` carry
`attempt_number` and `request_id`, which would mark a retry.

### 12. `--approve-for-me`
Launched with `--approve-for-me` and `-c approvals_reviewer="user"`; asked for an escalated run.
PermissionRequest fired, then reviewer events: `PreModelRequest turn_id=<new> model=codex-auto-review
thread_id=<not the session's>`, `PreToolUse Bash "file …"` and `PostToolUse` with
`permission_mode: "bypassPermissions"`, then the main turn's PostToolUse and Stop. The flag beat
the `-c` setting. (The fourth startup warning in that run was the `-c approvals_reviewer` deprecation.)

### 13. Scrollback
Default: `#{alternate_on}=1`, `#{history_size}=0`, `#{mouse_any_flag}=1`: tmux copy mode only sees
the current screen; Codex's own transcript view (⌃t, PgUp) is the scrollback. With
`--no-alt-screen` and a prompt printing 60 lines: `alternate_on=0`, `history_size=51`,
`mouse_any_flag=0`, and `capture-pane -S -200` holds all 60 lines.

### 14. Process tree
```
zsh -c "env MOA_SESSION=… launch.sh …"        # the spike's pane command; moa's would be codex itself
└─ <nix store>/codex-0.179.0/lib/codex/bin/codex --no-daemon --approve-for-me -C <folder> --dangerously-bypass-hook-trust -c hooks.… -c check_for_update_on_startup=false
   ├─ uv tool uvx <an MCP server> └─ python …        # the user's MCP servers
   ├─ <nix store>/codex-0.179.0/lib/codex/bin/codex-code-mode-host --listen grpc+stdio://
   └─ python3 $SPIKE/fake-moactl 540                 # an escalated command, a direct child
```
`<profile>/bin/codex` is a bash script (`export CODEX_EXECUTABLE_PATH=…; exec <store path>/codex "$@"`),
so after the exec argv[0] is the store path, last part `codex`, argv unchanged. No `node`. The
resume form's argv has `resume <id>` right after argv[0].

### 15. When SessionStart fires
- Launch, no prompt, screen up and idle 70 s: **no hook at all**. Typing a prompt: SessionStart
  at +488 ms after Enter, UserPromptSubmit 178 ms later.
- Launch with the prompt on the command line: SessionStart 2.8 s after launch, UserPromptSubmit
  191 ms after it.
- After `/new`, `/clear`, `/fork`: nothing until the next prompt, then SessionStart 114 to 131 ms
  before UserPromptSubmit. After `codex resume <id>`: SessionStart 2 s after Enter, then
  UserPromptSubmit 128 ms later.
- SessionStart is synchronous (`timeout=5`), so it finishes before UserPromptSubmit is sent; it
  always came first (12 of 12 starts).
- The rollout file exists from screen-up: `rollout-2026-12-21T11-07-45-<id>.jsonl` was named at
  launch (11:07:45) though SessionStart came at 11:08:59.

### 16. Source words and ids

| Action | SessionStart `source` | Id | When |
|---|---|---|---|
| fresh launch | `startup` | new | at the first prompt |
| `/new` (after picking "Use current Git worktree") | `startup` | new | at the next prompt |
| `/clear` | `clear` | new | at the next prompt |
| `/fork` (after the same worktree question) | `fork` | new | at the next prompt |
| `codex resume <id> --no-daemon -c tui.resume_cwd="session"` | `resume` | the same | at the first prompt |
| `/resume` in the session, picking an older conversation | **none** | (old id) | never: no hook fired for that conversation's turn |

- `/resume` in-session: the picker (filters Cwd / Repo / All) resumed the conversation and the model
  knew its history (it answered `marmalade` again), but no SessionStart, UserPromptSubmit, Stop or
  any other event came for it, and at `/quit` there was no SessionEnd for it. The startup warning
  about the bypass also disappeared from the list. moa's hooks don't follow an in-session
  `/resume`.
- The command-line resume from another folder (the spike folder) ran in the conversation's folder
  with no question, but showed the trust screen until trust was passed.
- `/new` and `/fork` both ask "Where should the … conversation run?" (current worktree / new Git
  worktree) before acting.

### 17. Subagents
"Spawn exactly one subagent whose only job is to reply with the single word pong …":

```
PreToolUse   tool_name=collaborationspawn_agent  (main turn)
PostToolUse  tool_name=collaborationspawn_agent
SubagentStart  session_id=<parent> agent_id=01a297e0-c9ab… agent_type=default turn_id=<its own>
PreModelRequest  session_id=<parent> thread_id=<agent_id> agent_id=… agent_type=…
PreToolUse   tool_name=collaborationwait_agent   (main turn)
PostModelRequest  (subagent, carries agent_id)
SubagentStop  session_id=<parent> agent_id=… last_assistant_message="pong" agent_transcript_path=…
PostToolUse  tool_name=collaborationwait_agent
Stop  (main turn) last_assistant_message="pong"
```

The subagent has its own rollout file, `rollout-<ts>-<agent_id>.jsonl`. SubagentStart's
`transcript_path` points at the subagent's file, SubagentStop's at the parent's (with
`agent_transcript_path` for the subagent's). Its tool calls and permission asks were not
observed (the subagent ran none). The rule that works on what was seen: **an event with
`agent_id` is a subagent's**; without it, a main-thread event; and `model: "codex-auto-review"`
marks the approval reviewer.

### Payload keys (one example of each event)

| Event | Keys |
|---|---|
| SessionStart | session_id, transcript_path, cwd, hook_event_name, model, permission_mode, source |
| UserPromptSubmit | + turn_id, prompt |
| PreToolUse | + turn_id, tool_name, tool_input, tool_use_id |
| PermissionRequest | + turn_id, tool_name, tool_input (`command`, `description`, `sandbox_permissions`) |
| PostToolUse | + turn_id, tool_name, tool_input, tool_response, tool_use_id |
| PreModelRequest | session_id, thread_id, turn_id, kind (`sampling`), request_id, attempt_number, model, cwd, transcript_path, hook_event_name (no permission_mode) |
| PostModelRequest | the same + status, error, token_usage, response_id |
| Stop | + turn_id, stop_hook_active, last_assistant_message (can be null) |
| Interrupt | + turn_id |
| SessionEnd | session_id, transcript_path, cwd, hook_event_name, reason (no model, no permission_mode) |
| SubagentStart | + turn_id, agent_id, agent_type |
| SubagentStop | + turn_id, agent_id, agent_type, agent_transcript_path, stop_hook_active, last_assistant_message |
| PreCompact, PostCompact | not seen (no compaction was run) |

`transcript_path` is `<store>/sessions/YYYY/MM/DD/rollout-YYYY-MM-DDTHH-MM-SS-<uuid>.jsonl`
(the legacy layout; local time of thread creation). Content was not read.

## Surprises (against the research note or the design draft)

1. **SessionStart is lazy:** it fires at the first prompt, not when the screen comes up. An idle
   new tab sends nothing at all (design §2 already names this branch).
2. **In-session `/resume` loses moa's hooks entirely.** Design §7 sends the user there to reach
   conversations moa never saw; the tab would then go silent.
3. **SessionEnd fires for old conversations while the tab lives on**, about 60 s after `/new` or
   `/clear`, and for every loaded thread at `/quit`. Design §3 maps SessionEnd to "asleep".
4. **`/new` sends `startup`, not a rotation word,** as the design feared.
5. **The question tool is asynchronous** (`request_user_input_async`), not a blocking prompt. In
   default mode the turn ends with the question open; in plan mode the model waits in a
   `clocksleep` tool. PostToolUse follows the question at once, so it would clear a "question" need.
6. **Mid-turn messages steer the running turn** (same `turn_id`), and one Stop answers them all.
7. **`/new` and `/fork` open a worktree question**, and a typed message can pick "Create new Git
   worktree", which writes a worktree under `<store>/worktrees/`.
8. **The auto-reviewer's work appears as hook events of the session** (`model:
   "codex-auto-review"`, own `turn_id`), and `approvals_reviewer = "auto_review"` is already this
   owner's default, so `--approve-for-me` is not needed to see it.
9. **The default sandbox blocks every commit** (`.git` read-only), not only in worktrees.
10. **`-c 'projects."<path>".trust_level=…'` does not skip the trust screen**; the inline-table form
    does (research Q7 left it open).
11. **The bypass shows no banner**, only a startup warning in the F2 list.
12. **Hooks never see `CODEX_THREAD_ID`**; the id comes only from the payload.
13. **Codex's paste-burst detection** turns a fast typed Enter into a newline.
14. A "Your 2026 Codex Recap" card can show at startup; typing goes past it.
15. Rollout files exist from screen-up, even for a thread that never gets a prompt.

## What this changes in the design

**§2 Launch**
- Drop the 10-second "waiting at its start screen" timer: SessionStart comes only at the first
  prompt, so every idle new tab would show a false need. Take the draft's own fallback: a new Codex
  tab reads "not started yet" until its first event.
- moa still can't see a trust or login screen through hooks. Options for the user: moa reads (not
  writes) the folder's trust in `<store>/config.toml` and its git root before launch and warns "Codex
  will ask to trust this folder"; or moa passes `-c 'projects={"<folder>"={trust_level="trusted"}}'`
  for its own launches (works, writes nothing, but it is moa trusting for the user, against call 6).
- A new tab sends no event until something is typed, so typed delivery can't wait for one: a
  `send new` or ask to a fresh tab is typed blind, and a start screen (trust, the recap card)
  would take it. That is the main reason to pre-check trust before launch, and a reason to prefer
  giving the first prompt on the command line (`[-- <prompt>]`), which skips the recap card too.
- The first-event binding (call 17) stays right and is enough: SessionStart came first in all
  12 starts, so in practice it binds the conversation.
- Add `--no-alt-screen` to the launch if tmux scrollback matters (check 13).
- The process-tree rule in §6 holds: argv[0] ends in `codex`; there is no `node` with this install.

**§3 State**
- **SessionEnd counts only when its `session_id` is the session's current conversation.**
  Otherwise ignore it (old conversations end 60 s after `/new` or `/clear`; `/quit` ends several
  at once). A killed tab sends nothing, so pane death stays the main signal.
- Keep "any later SessionStart under the session's own `MOA_SESSION` rotates it, whatever the
  word" (call 17): it is needed (`/new` sends `startup`) and safe (`MOA_SESSION` is the tab's).
- **Events with `agent_id` are a subagent's:** never TurnEnded/TurnStarted from them;
  SubagentStop is not Stop. **Events with `model: "codex-auto-review"`** (or a `turn_id` other than
  the turn in progress) are the reviewer's: they must not end or start anything. Slice 1 can
  subscribe to SubagentStart/Stop safely now.
- **The question:** map PreToolUse `request_user_input_async` to `NeedsAnswer`, and do **not** let
  its own immediate PostToolUse clear it. Clear it on the reply (a UserPromptSubmit whose prompt
  starts `<send_user_message_question_reply>`) or on the next UserPromptSubmit. In default mode
  the need outlives the Stop that follows ("finished, asking a question").
- **UserPromptSubmit with the turn already in progress** (same `turn_id`) is a steer or a
  question's reply, not a new turn.
- Plan mode's "Implement this plan?" has no event and Stop's message is null then: it shows as
  finished with a blank message, as the draft expects.
- Interrupt: as designed (`TurnInterrupted`), no Stop or PostToolUse follows. A command may keep
  running in the background after it.
- PermissionRequest under auto review: moa shows "waiting on you" though the reviewer will
  answer. Tell them apart by the reviewer's events (`model: "codex-auto-review"`) right after, or
  by reading the account's `approvals_reviewer` setting; otherwise accept a short false need.

**§4 Permissions**
- The need clears on PreModelRequest (the model checks on approved long commands within seconds)
  or PostToolUse; approval itself has no event. Fine as designed.

**§5 Messaging**
- Bracketed paste plus Enter 0.5 s later works and arrives whole. Never type with `send-keys -l`
  plus an immediate Enter, and never send Esc.
- Paste only when idle and with no dialog open: a dialog (`/new`'s worktree question, the plan
  menu, the F2 warning list, an approval prompt) takes the keys. A mid-turn paste steers the
  running turn and one Stop answers both; moa's "idle only" rule must hold strictly.
- `moactl` from Codex: the sandbox blocks the socket; every `moactl` needs escalation (a user
  prompt, or the auto-reviewer). The Codex peers note must tell the agent to request escalated
  permissions for `moactl`. A 9-minute wait works with nothing set: Codex's shell tool has no
  timeout field (long commands run as background terminals the model checks on). Replace
  Claude's "Bash timeout of 600000 ms" line with "request escalated permissions; let it run to
  the end".
- A model-run command sees `MOA_SESSION`, `MOA_BRAIN` and `CODEX_THREAD_ID` (= the conversation
  id): §5's caller-id plan holds.

**§6 Resume**
- `codex resume <id> --no-daemon -c tui.resume_cwd="session"` + hooks works and sends `resume`
  with the same id, at the first prompt. It shows the trust screen if the conversation's folder
  isn't trusted, so "tab ended before a SessionStart" is not proof of a failed resume: an unknown
  id exits 1 within about 2 s (check 10), while a trust screen waits. Use "the tab ended" (with
  exit status), not "no SessionStart".
- Rollout names exist from screen-up, including for threads with no prompt, and subagents have
  their own rollout files: an adopt guess by "exactly one new rollout name" can see a subagent's
  file or an unused `/new` thread.

**§7 Finding conversations**
- "Type `/resume` in a moa Codex tab" loses moa's hooks (check 16). Either the console resumes
  by id itself (moa runs `codex resume <id>` in a new tab after the user picks), or the later
  `thread/list` slice is needed sooner. As written, §7's fallback leaves a silent tab.

**Worktrees and commits (§2, worktree popup)**
- Under the default sandbox a Codex agent can't commit anywhere without an approval. That is
  Codex's rule, not a worktree problem; nothing for moa to fix, but the parity table should say it.

## The owner's Codex folder: before and after

Baseline taken before the first launch; compared after every launch and at the end, with every
spike `codex` process gone.

- `config.toml`: **unchanged** (same SHA-1 before, during and after). No trust entry, no hook
  state, no notice entry was written: trust was passed only on the command line, every trust
  screen was left with Ctrl-C, the recap card and warnings were dismissed, approvals were
  "proceed once".
- `hooks.json`: **unchanged**. `rules/default.rules`: unchanged (last modified months ago).
- Codex's own files, as expected: 15 new rollout files under `sessions/2026/12/21/` (main threads,
  `/new`/`/clear`/`/fork` threads, one subagent); appends to `history.jsonl` and
  `session_index.jsonl`; its SQLite databases, logs, `models_cache.json`,
  `cloud-config-bundle-cache.json`, `slash_command_usage.json`, `shell_snapshots/`,
  `thread-writer-locks/`, `tui-thread-reference-capabilities/`. SQLite `-shm`/`-wal` side files came
  and went.
- **One unexpected addition: `worktrees/588c/repo-a`**, a Codex-managed git worktree of a scratch
  repo, created when a typed prompt answered `/new`'s worktree question (check 7). Codex made it,
  not the spike; per the rules the spike did not delete it. Its git metadata lives in the scratch
  repo inside the spike folder. The owner can remove it with
  `git -C $SPIKE/repo-a worktree remove --force <store>/worktrees/588c/repo-a`, or delete the
  `worktrees/588c` folder (and the then-empty `worktrees/`).
