# A Codex session is a session: design

First drafted on 2026-12-20; revised on 2026-12-21 after the experiment, and approved by
the user that day with the answers under "Decided by the user". It adds to the main spec (`2026-11-15-moa-rust-design.md`, §6.7 agents and hooks,
§6.12 asks, U8) and touches the conversations design (`2026-12-07-moa-conversations-design.md`),
the worktree popup's account line (`2026-12-16-moa-worktree-sessions-design.md`, "Choosing the
account") and moa as a contact (`2026-12-07-moa-as-a-contact-design.md`). Where this document
is silent, those hold.

What Codex can do comes from two notes, both on Codex CLI 0.179.0. The research note
(`docs/superpowers/research/7-codex.md`) read Codex's help, docs and source; this
document cites its sections as Q1 to Q9. The experiment
(`docs/superpowers/research/8-codex-spike.md`) then drove a real Codex session in a
tmux tab with logging hooks and answered 17 checks; this document cites them as S1 to S17. It
does not repeat their evidence.

The names in the examples are made up.

## Why

**The user's words:** "One thing we need to fix is the ability to work with codex, right now
it's not 'supported'." And: "I just use it like I use claude.. there's not much difference
from my POV."

**What "not supported" is, in the code today.** The `codex` kind exists and stops at the
config:

- `moa.toml` accepts `kind = "codex"` (`config.rs`, `AgentKind::Codex` in `model.rs`), and the
  spike import maps the spike's `codex` account to it (`moa-store/src/accounts.rs`).
- Every path that would run one refuses it. `launcher_of` (`ops/launch.rs`) answers "only
  Claude accounts can open sessions for now", so `open`, `resume`, importing a found
  conversation, `send new` and the worktree popup all refuse a Codex account. The popup does it
  silently: its account list is "the accounts `open` would take", so Codex accounts never show.
- `fill_launchers` (`moa-daemon/src/run.rs`) finds `claude` on `PATH` for Claude accounts only.
- `moa hook` handles `claude` only, and the daemon runs every hook line through
  `claude::normalize` (`moa-daemon/src/session.rs`).
- Tabs are recognised by `claude::pane_agent`, and about a dozen places filter on
  `kind == AgentKind::Claude` (adopt, reconcile twice, `ls`'s adoptable list, resume four
  times, the conversation index four times, the upgrade notice).
- The default store when a hook names none is `~/.claude` (`caller_store`), whatever the kind.
  A spike-imported Codex conversation has no store, so moa would look for it in Claude's.

So a Codex account can be written down and nothing more. Sessions imported from the spike
with kind `codex` are in the tree but can't be resumed.

## Goals

Wherever a Claude session can do these today, a Codex session does them too:

- **Open** from the same places: `moactl open`, the picker's new session, the worktree popup
  and `moactl worktree new`, and `send new`.
- **A true state in the tree:** working, waiting on you (a permission), asking a question,
  finished, failed, asleep or ended.
- **Told when it needs you:** the same toasts, status-bar counts and feed lines.
- **Resume** it: after it slept, after moa restarts, after the machine restarts, and with a
  first prompt (`send` to an asleep session).
- **An account of kind codex** behaves like a Claude account: its own folder, its own
  launcher, its brain and folder limits, a place in the popup's account line.
- **Messaging:** moa's agent and other agents can `moactl ask` it, and it can ask them.
- **Findable:** the Codex conversations moa has seen show in `moactl conversations` and are
  resumed from there; any other is resumed by its id.
- **Claude's path is unchanged.** Every Claude launch, hook and check works as it does today.

Where a Codex session still can't be like a Claude one, "Known limits" says so.

## Non-goals

- Codex as moa's own agent (the console's agent over ACP). The slice-6 design leaves it for
  later, and so does this one. A `moa_account` of kind codex stays refused.
- Listing Codex conversations moa never saw (started in another terminal or app). moa resumes
  one by its id (section 7); listing them is a later slice.
- A Codex-specific look in the tree. The account name is the difference.
- Usage or limits for Codex. moa tracks none for Claude tab sessions either.
- Project instructions (`AGENTS.md` against `CLAUDE.md`). That is the user's own setup.
- Codex's managed worktrees (`--worktree`, or the "Create new Git worktree" answer to the
  question `/new` and `/fork` ask). moa makes its own. A session Codex moves into one of its
  own goes on being tracked; its events' `cwd` says where it went.

## Anti-goals (failure even if it works)

- **moa edits a file the user owns** in a Codex folder: `config.toml`, `hooks.json`,
  `rules/default.rules`, `auth.json`. Codex writes those itself when the user answers its
  questions; moa never does. moa reads `config.toml` for folder trust only (section 2), and
  adds at most one file of its own, `rules/moa.rules`, if the user keeps call 21.
- **moa trusts a folder for the user.** Folder trust is a security answer only the user gives,
  even though a command-line form now exists that would do it without writing (section 2).
- **moa reads Codex's transcripts.** Their layout is being migrated (Q4); moa looks at file
  names at most.
- **A Codex tab shows "working" or "idle" while it waits on the user.** A wrong calm state is
  worse than no state.
- **A typed message lands in a Codex dialog** instead of its prompt: a trust screen, an update
  prompt, or the worktree question `/new` and `/fork` ask, which acts on what it is given and
  can create a Git worktree (S7).
- **Claude sessions change behaviour** because Codex was added.

## Approaches

**How a Codex session runs and reports**

1. **One `codex` per tab, hooks given on the command line, messages typed (picked).** moa
   launches `codex --no-daemon` in a tab, as it launches `claude`. The tracking hooks go in as
   `-c hooks.<Event>=[…]` with `--dangerously-bypass-hook-trust`. State comes from the hooks.
   Asks are pasted into the tab, as for Claude. It reuses everything moa already has for
   Claude: the env-carried slot (`MOA_SESSION`), the hook binary, the spool, typed delivery.
   The experiment ran exactly this (S1, S2). What it can't see: a trust or login screen
   (no hook fires there, S4), anything after a `/resume` typed inside the tab (S16), plan
   mode's "Implement this plan?" menu (S6); and moa can't use `codex queue`.
2. **A moa-owned Codex app server per account, tabs attached with `codex --remote`.** State
   comes from the server's `thread/status/changed`, which has `waitingOnApproval` and
   `waitingOnUserInput`, and messages go through `thread/queue/add` or `turn/steer`. It sees
   everything, but the protocol is marked experimental, moa would need a JSON-RPC client and a
   server supervisor per account, a crashed server takes every Codex tab of that account with
   it, and env no longer reaches hooks. Rejected for now; it is the natural second phase once
   it stops being experimental (Build order, later).
3. **`codex-acp`, with moa hosting the conversation.** Rejected for tab sessions: the user
   would lose the Codex screen they use "like claude". It stays the route for Codex as moa's
   own agent, later.

**Where the hooks come from**

1. **On the command line, with the trust bypass (picked).** One flag, documented "for
   automation that already vets hook sources". Nothing written to the account's folder. The
   flag shows only as one line in Codex's startup warnings, behind the footer's "⚠ N warnings ·
   f2 to view"; there is no banner and nothing blocks the prompt (S1). The user's own trusted
   hooks keep running beside moa's (S1). The cost: for that launch, every enabled hook runs
   untrusted too, including a trusted project's own `.codex/hooks.json` and any user-level hook
   not yet reviewed. A project the user trusted can already run commands through its config,
   so the added risk is small, but it is real, and call 2 lets the user strike it.
2. **Installed once into the account's `hooks.json`, trusted once with `/hooks`.** No bypass
   flag. But moa writes a file the user owns, the hooks then run for every Codex session in
   that folder (moa drops the ones it doesn't know), and the user has to approve again
   whenever moa's hook text changes. One thing may favour it: a `/resume` typed inside the
   tab drops moa's command-line hooks (S16; the bypass warning leaves the list at the same
   moment), and hooks in the account's folder might survive it. Nobody has tried. The
   fallback if the user strikes call 2.
3. **On the command line, with a trust hash moa computes.** No bypass and no file. But the
   hash is undocumented, and a wrong one fails silently: no hook ever runs. Rejected.

**What to do about the folder-trust screen**

1. **Foresee it by reading the account's config, never answer it (picked).** No hook fires
   while the screen shows (S4), so moa reads, before launch, whether Codex has the folder's
   repository trusted, and when it hasn't, the tab says it needs the user and why.
2. **Pass trust on the command line.** `-c 'projects={"<abs folder>"={trust_level="trusted"}}'`
   skips the screen and writes nothing (S4). Rejected: it is moa trusting a folder for the
   user (call 6).
3. **Do nothing.** The tab reads "not started yet" and the user finds the screen when they
   look. Rejected: a tab that waits on the user would look calm.

**How a Codex agent gets to run `moactl`**

Codex's sandbox blocks moa's socket, so every `moactl` a Codex agent runs needs to leave the
sandbox (S8).

1. **moa adds its own rules file to each Codex account's folder (picked, question 2).**
   `rules/moa.rules`, a file moa owns beside the user's `default.rules`, allows `moactl`'s peer
   verbs outside the sandbox. Asks from Codex agents then go through unasked, as from Claude.
2. **Every run asks for escalation.** Nothing written. But each ask from a Codex agent stops
   for the user's approval (or the automatic reviewer's), and Codex's "don't ask again" saves
   only that exact command line (S8), which the next ask never repeats.

## Design

### 1. The seam: one per-kind branch, Claude's arm untouched

The main design promised "a trait in `moa-agents`". The code grew a different shape:
`moa-core` can't depend on `moa-agents`, so the agent's helpers reach the core as function
pointers in `Deps` (`transcript`, `newest_conversation`, `inspect`, `session_plugin`), and the
core branches on `AgentKind`. This design keeps that shape; it is the smallest honest seam.

- **`moa_agents::codex`**, beside `moa_agents::claude`, holds what is Codex's: the
  normalizer (section 3), tab recognition (section 6), the rollout name lookup (section 6),
  the hook flags (section 2), the trust read (section 2), the rules file's text (section 5)
  and the peers note's wording (section 5).
- **`AgentKind`** is the switch. Where the core builds a launch (`new_window`), it matches on
  the account's kind. The Claude arm is today's code, moved and not changed.
- **`launcher_of` splits in two.** Sessions take any kind with a launcher. moa's own agent
  (`central/launch.rs`, `spec_on` and the account card's `others`) keeps a Claude-only check.
  Without the split, relaxing `launcher_of` would let moa start its agent's Claude adapter on
  a Codex account.
- **`Deps` grows Codex siblings**, or its pointers take the kind: the rollout lookup next to
  `transcript`, the hook flags next to `session_plugin`, and the trust read. There is no
  newest-rollout guess (section 6, adopt).
- **The default store is per kind:** `~/.claude` for Claude, `~/.codex` for Codex
  (`caller_store`, `State::store_of`, `moa hook`'s brain pick). moa always sets `CODEX_HOME` on
  its own launches; when it is unset, the hook sees none at all (S3), so this default matters
  only for spike-imported rows and hand-started agents.
- **`HookEnv` gains `codex_home`** (from `CODEX_HOME`). The Codex normalizer puts it in the
  envelope's `store_dir`, as Claude's puts `CLAUDE_CONFIG_DIR`.
- **The `kind == Claude` filters** become "a kind moa runs" where they mean "an agent", and
  "the same kind as the conversation" where they compare ids: adopt, reconcile's
  `agent_runs`, `ls`'s adoptable tabs, resume's running-elsewhere check and wrong-account
  search, the conversation index, the upgrade notice.
- **The daemon dispatches** each hook line to its kind's normalizer by `line.agent`.
- **The core learns four things only Codex sends:** an interrupted turn, a question that
  outlives its turn, a message into a running turn (a steer), and which thread raised a need
  (section 3). Claude sends none of them, so Claude's states are unchanged.

### 2. Launch, and the background daemon

**Open.** The new tab runs, with moa's env allow-list:

```
CODEX_HOME=<store> MOA_SESSION=<id> MOA_BRAIN=<brain>
<launcher> --no-daemon --no-alt-screen -C <folder>
  --dangerously-bypass-hook-trust
  -c 'hooks.SessionStart=[{hooks=[{type="command",command="<moa> hook codex",timeout=5}]}]'
  -c 'hooks.UserPromptSubmit=[{hooks=[{type="command",command="<moa> hook codex",async=true}]}]'
  … one -c per subscribed event (section 3) …
  -c check_for_update_on_startup=false
  [-- <prompt>]
```

The experiment launched this form, with all fourteen hook events, and Codex took every
`-c hooks.<Event>` without a deprecation warning (S1).

- **`CODEX_HOME` is always set,** even for `~/.codex`. With it set to `~/.codex` or unset,
  Codex started straight to the prompt with the same login (S3; that account kept its login in
  a file). A keyring login is keyed on the canonical path of the folder (Q1), so naming the
  default folder is the same login there too. This is unlike Claude, which keys on whether the
  variable is set (R11). Unset, the hook would see no store (S3).
- **`<moa>` is the stable profile path**, shell-quoted: Codex runs a hook as a shell string,
  not argv (Q2). SessionStart waits (its answer carries the peers note); Interrupt runs with
  Codex's short timeout; the rest are async.
- **`--no-alt-screen`** (call 16) keeps Codex off the terminal's alternate screen, so the tab
  scrolls and copies with tmux like a Claude tab. By default Codex sits on the alternate
  screen: tmux keeps no history for the tab, copy mode sees only the current screen, and the
  mouse wheel goes to Codex, whose own transcript view (⌃t, PgUp) is then the only way back.
  With the flag the tmux history fills and Codex leaves the mouse alone (S13). The cost: Codex's
  own mouse handling is off, and what a resize leaves in the tmux history was not measured.
- **No conversation id up front.** Codex can't be told one (Q4). `open` saves the session
  without a conversation.
- **For a Codex session with no conversation, the first event binds it, whichever it is**
  (call 9). In the experiment that event was always SessionStart, 114 to 191 ms before the
  first UserPromptSubmit, a prompt given at launch included (S15, 12 of 12 starts), and it
  carried `MOA_SESSION` (S2). `is_own` today drops anything but a start when the conversation
  is unknown; the first-event rule is the safety net if an async UserPromptSubmit ever
  overtakes the synchronous SessionStart. Every Codex event carries the conversation id and
  `MOA_SESSION`, so the first one is enough.
- **Why `MOA_SESSION` can be trusted for Codex.** moa's hooks exist only on the command line of
  the process moa started, and the hook's parent is that process (S2). A second `codex` the
  agent runs inside the tab inherits `MOA_SESSION` but has no moa hooks, so it sends nothing.
  An event that names a session therefore comes from that session's own process.
- **No `--name`.** Codex has no launch flag for it. moa's title and tab name are moa's own, as
  today.
- **The update check is off** for sessions moa launches, so an update prompt can never sit
  where a typed message lands (call 4).
- **A first prompt goes on the command line** (`[-- <prompt>]`), never typed: `send new` uses
  it. It also keeps away the notice card Codex can show at startup, which appeared only on
  launches without one (S1).

**Why `--no-daemon`.** By default a 0.179.0 `codex` attaches to a shared background server per
Codex folder, and the conversation runs there (research §0). Hooks then run with the
server's environment, not the tab's, so `MOA_SESSION`, `MOA_BRAIN`, `TMUX` and `TMUX_PANE`
never reach them, and moa can't tell which session an event is for. With `--no-daemon` all
four reached every hook, subagent and reviewer events included (S2). Any `-c` or the bypass
flag forces an in-process server anyway; `--no-daemon` says so out loud.

What it costs:

- **No `codex queue`.** It reaches only the shared server. moa pastes asks into the tab, as it
  does for Claude today, so nothing is lost against Claude.
- **Codex's own tools don't see the live conversation.** `codex agents`, another Codex app or
  `codex queue` on the same folder see the conversation's files, not the running tab. If the
  user also opens the same conversation elsewhere, moa can't see that (it inspects tabs only).
  Rare; question 5 asks.
- **One process per tab.** Closing the tab ends the conversation's process, which is what
  sleep wants.

**Before the first prompt.** Codex sends nothing until the user's first prompt: SessionStart
comes with it, not when the screen comes up. A new tab left idle for 70 seconds sent no hook
at all (S15). An idle new tab, a trust screen and a login screen all look the same to the
hooks: silence (S4). So:

- **No start-screen timer.** A Codex tab moa launched, new or resumed, reads "not started
  yet" until its first event (call 8). That is not a need and doesn't toast.
- **The trust screen is foreseen, not seen.** Before it launches (an open, or a resume, which
  checks trust again for the conversation's folder, S4), moa reads the account's
  `config.toml`, never writing it, for a `[projects."<root>"]` entry with `trust_level =
  "trusted"`. The root is the one Codex keys trust on: the folder's repository, the main
  repository for a worktree (S4, Q7), or the folder itself outside a repository. When there
  is no entry, the tab shows "needs you: Codex is asking whether to trust this folder" as
  soon as it is bound, with a toast (call 7). While that shows, moa reads the file again when
  it changes: once Codex has written the entry (the user trusted), the need turns into "not
  started yet". The first event or the tab's end clears it either way. A file moa can't read,
  or an entry of any other kind, gives no warning: the tab reads "not started yet".
- **The login screen is not foreseen.** Knowing whether an account is logged in means
  touching its credentials. A tab at the login screen reads "not started yet".
- **moa never trusts a folder itself** (call 6). The experiment found a form that would:
  `-c 'projects={"<abs folder>"={trust_level="trusted"}}'` skips the screen and leaves
  `config.toml` unchanged (S4); the dotted form `-c 'projects."<path>".trust_level=…'` does not
  skip it. moa doesn't pass either. Trust is the user's security answer, and a trusted folder
  loads its own `.codex/` config, rules and hooks, which under the bypass would run
  unreviewed.
- **moa types nothing into a tab before its first turn has ended** (section 5), so a start
  screen, a notice card or the startup-warnings list can never take a message.

### 3. How state reaches moa

**The source.** Hooks, as for Claude. The research lists the alternatives (Q2); this is what
each would lose:

| Source | Gives | Loses |
|---|---|---|
| **Hooks (picked)** | start (with id and source), prompt with turn id, permission, the question tool, turn end with the last message, interrupt, model request status, subagent and reviewer marks, cwd on every event | a trust or login screen; everything after an in-tab `/resume`; plan mode's "Implement this plan?"; a clean quit can't be told from a crash |
| App server `thread/status/changed` | everything, `waitingOnUserInput` included | needs approach 2 (the shared server), experimental |
| `notify` | turn end only | everything else |
| `tui.notifications` (bell, OSC 9) | approval and question as terminal bells | which event rang; moa would have to read the bell off the tab, and it changes the user's own notification setting |
| OpenTelemetry | rich events | an OTLP receiver in the daemon; not a lifecycle contract |
| Rollout tail | everything written | it is reading transcripts, mid-migration |

**The map.** The Codex normalizer turns main-thread events into the core's existing
`HookKind`s, plus what section 1 lists as new. moa subscribes to the events in this table and
no others.

| Codex event | moa meaning | State |
|---|---|---|
| SessionStart (`startup`, `resume`, `clear`, `fork`) | `SessionStarted`, source as today (`StartSource::from_word` already reads these words) | live, idle |
| UserPromptSubmit, a new `turn_id` | `TurnStarted`, carrying the turn id | working |
| UserPromptSubmit, the running `turn_id` | a steer (below) | stays working |
| PermissionRequest (`tool_name`) | `NeedsPermission` | waiting on you |
| PreToolUse `request_user_input_async` | a question that outlives its turn (below) | asking a question |
| PostToolUse, any other tool | `NeedsCleared` | back to working |
| PreModelRequest | `NeedsCleared` | back to working (also clears a denied permission, which has no event of its own) |
| PostModelRequest, `status: failed` | `TurnFailed` with its `error` | failed |
| Stop (`last_assistant_message`, can be null) | `TurnEnded` | finished, or still asking a question |
| Interrupt | new `TurnInterrupted` | idle, "interrupted"; an ask in that turn is left unanswered |

Not subscribed: SessionEnd (below), SubagentStart and SubagentStop (the marks on other events
say all moa needs), PreCompact and PostCompact (nothing to map).

- **When things fire.** Every SessionStart comes at the next prompt, never at the command that
  made the new conversation: at the first prompt after a launch, a `codex resume`, `/new`,
  `/clear` or `/fork` (S15, S16).
- **A later SessionStart rotates the session, whatever its source word** (call 9). `/new`
  sends `startup`, `/clear` sends `clear`, `/fork` sends `fork`, each with a new id, and a
  command-line resume sends `resume` with the same id (S16). Claude's rule accepts a later
  start only as `resume`, `clear`, `compact` or `fork`, to keep out a second agent run in the
  tab; for Codex that rule would drop `/new` and every event after it, and the tab would
  freeze at its last state. The guard isn't needed for Codex (section 2, why `MOA_SESSION`
  can be trusted), so any SessionStart under the session's own `MOA_SESSION` moves it to the
  new conversation. Whether Codex sends a SessionStart `compact` was not seen (no compaction
  ran); if it does, it maps as Claude's does.
- **SessionEnd isn't used** (call 10). It fires for conversations the process left behind,
  about a minute after `/new` or `/clear`, while the tab goes on, and at a quit once for every
  thread the process still had loaded (S9). Its reason is always `other` (Q2, S9). Acting only
  on a SessionEnd that names the session's current conversation is not enough: the new
  conversation's id arrives only with the next prompt, so a user who runs `/new` and waits a
  minute before typing would see the left-behind conversation's end put a running tab to
  sleep. And it adds nothing: a killed tab sends no SessionEnd at all (S9), so the tab's end
  must already be the signal, and with `--no-daemon` a quit ends the tab's process too. The
  session goes to sleep when its tab ends (`pane_gone`, as for Claude); a clean `/quit`
  therefore shows as asleep, not ended. The user closes it from moa if they're done.
- **The question.** Codex's question tool is `request_user_input_async`, with the questions in
  `tool_input.questions[{title, options}]` (S6). It is asynchronous. Its PostToolUse follows
  at once (95 ms) and the model goes on. Outside plan mode the turn then ends with the question
  still open on screen (Stop: "I sent the poll."). In plan mode the model waits inside the turn
  (a `clocksleep` tool), and the answer arrives as a UserPromptSubmit under the running turn
  id whose prompt starts `<send_user_message_question_reply>` (S6). So:
  - "asking a question" is set by the tool's PreToolUse, with the first question's title as
    what it asks;
  - its own PostToolUse, the PreModelRequests after it, and the turn's Stop don't clear it.
    The turn underneath goes on and can finish; the session shows "asking a question" over it
    and counts as needing the user;
  - the next UserPromptSubmit clears it, whatever it says (an answer, or the user moving on),
    and so do a new conversation and the tab's end;
  - a reply (its prompt starts `<send_user_message_question_reply>`) is shown as "answered its
    question", not as a prompt, and it changes no ask.
  The core holds this as a question beside the activity, which `NeedsCleared` and `TurnEnded`
  don't touch; Claude never sets it.
- **A steer.** A UserPromptSubmit under the turn id already running is a message into that
  turn, not a new turn: Codex fires it at once, the turn goes on, and its single Stop answers
  only the last message (S7). The core keeps the running turn's id for a Codex session (set by
  the UserPromptSubmit that starts a turn, cleared by its Stop or Interrupt). A steer keeps the
  session working, shows its text as what the turn is on, and starts nothing in the history or
  the feed. What a steer does to asks is in section 5.
- **Subagents and the automatic reviewer.** A subagent's events carry the parent's
  `session_id` plus `agent_id` (the subagent's own thread) and `agent_type`, and a turn id of
  their own; seen were SubagentStart, its model requests and SubagentStop, never a
  SessionStart, UserPromptSubmit or Stop (S17). The automatic reviewer's work arrives as events
  of the session with `model: "codex-auto-review"` and a turn id of its own (S12). An event
  with either mark never starts or ends the session's turn, answers an ask, or moves its
  conversation; SubagentStop is not Stop. The one exception is a need. A PermissionRequest
  from a subagent still shows "waiting on you", since someone must answer it. A need remembers
  the thread that raised it, and only that thread's events clear it: a subagent's own
  PostToolUse or model request clears its permission, never the main thread's, and a
  subagent's model request can't make a main-thread permission look answered. The reviewer
  raises no needs (it runs with `bypassPermissions`), so its events change nothing. A
  subagent asking permission, or asking a question, was not seen (the experiment's subagent
  ran no tools); the rule is ready for it.
- **A failed model request.** Shows "failed", with Codex's error, as Claude's StopFailure does.
  Whether Codex retries a failed request inside the turn is still unknown: no failure was
  provoked (S11). The payloads carry `attempt_number` and `request_id`, so a retry will be
  recognisable; until one is seen, a later PreModelRequest in the same turn moves a Codex
  session from failed back to working, and an ask the failure ended stays ended.
- **A blank last message stays blank.** Claude's normalizer reads the transcript's tail when
  Stop carries none; Codex's never reads the transcript. Plan mode's Stop carries none, and its
  "Implement this plan?" menu has no event (S6): it shows as finished with a blank message,
  which sends the user to look.
- **`TurnInterrupted` is new to the core** and Claude never sends it. Esc fires Interrupt with
  the turn id 93 ms later, and no Stop or PostToolUse follows (S11). It moves the session to
  idle with "interrupted" as its why, and the ask the turn was answering is left unanswered
  ("its turn was interrupted"), not answered with nothing. A command the turn was running
  keeps going as a Codex "background terminal" (S11); moa shows nothing for it.
- **Folder changes** come with every event's `cwd`, which `transition` already records. Codex
  has no CwdChanged event and needs none.

### 4. Permissions: what "needs you" means for Codex

Codex asks the user before a command when its approval policy says so: outside the sandbox,
for network, for an edit outside the workspace (Q6). Each ask fires PermissionRequest, with
`tool_input` holding the command and `sandbox_permissions: "require_escalated"` (S8), and moa
shows "waiting on you: permission: <tool>", with the same toast and status-bar count as
Claude's. moa's hook never decides. It returns no decision, so Codex shows its own prompt and
stays the judge (the agent-permissions design's rule: moa is not a second judge of commands).

The user's approval has no event of its own (S8). The need clears when the tool's PostToolUse
comes or the model is asked again: on a long approved command the model checks on it within
seconds, which is a PreModelRequest (S8), and a denial is followed by one too.

With `approval_policy = "never"` or the yolo flag, Codex never asks and moa never shows it.
When an account routes approvals to Codex's automatic reviewer (`approvals_reviewer =
"auto_review"` in its config, or `--approve-for-me`), PermissionRequest still fires and the
reviewer then answers (S12; the experiment's account was set that way). moa shows "waiting on
you" for the seconds the reviewer takes, since nothing in the PermissionRequest says who will
answer and moa doesn't guess (call 11). See "Known limits".

### 5. Messaging between agents

**An ask to a Codex session** works as an ask to a Claude one (§6.12): moa pastes
`[moa · message from NAME · ask #N] …` with bracketed paste and presses Enter half a second
later. The experiment pasted 1,499 characters this way into an idle session: the
UserPromptSubmit `prompt` held all of it, byte for byte, and the answer came in Stop's
`last_assistant_message` (S7). Nothing in the core changes for that path. Three rules are
stricter for Codex, from what the experiment saw:

- **Paste, never type.** Text sent as keys with Enter right after doesn't submit: Codex's
  paste-burst detection turns that Enter into a newline, and the text merges into the next
  message. A pause of one second before Enter submitted it, and a bracketed paste with Enter
  half a second later submitted every time (S7). Every text moa enters into a Codex tab goes
  as a bracketed paste with the half-second pause.
- **Only when the tab has finished a turn** (call 14). moa pastes into a Codex tab only when
  the session is free (idle, no open question, nothing in flight, as today) and, since that
  tab came up, its last event was a turn's end (Stop or Interrupt). Never into a tab that has
  sent nothing yet, and never right after a SessionStart with no turn. That keeps text out of
  the start screens, out of the notice card and out of a resumed tab that hasn't shown its
  prompt. An ask to a Codex tab that hasn't finished a turn waits in line, as an ask to a busy
  peer does. One dialog this can't keep out is `/new`'s and `/fork`'s worktree question, since
  it has no event (see "Known limits").
- **Never Esc.** moa sends no Esc to a Codex tab: Esc interrupts a turn, and twice at an idle
  prompt it opens "Edit last message" (S11).

**An ask whose marker arrives as a steer.** It should not happen, since moa pastes only into
a tab that has finished a turn; a race with the user typing at the same moment could cause it.
The turn's single Stop answers only the last message (S7), so: a marker in a steer is the
ask's receipt, as in any prompt, and the turn's Stop is its answer, unless another message
comes into the same turn after it. Then the ask fails with "NAME moved on before answering",
which is the rule today for a received ask whose turn takes a prompt without its marker. A
question's reply (section 3) is not such a message.

**How a Codex agent learns about `moactl`.** There is no plugin dir, so no skill (Q9). The
SessionStart answer carries the note instead: Codex adds a SessionStart hook's
`additionalContext` as developer context, which is how Claude gets it today, and the
experiment saw it reach the model (S1). It arrives with the first prompt and again after
every `/new`, `/clear` or `/fork`. The Codex note is the skill's text (asking, answering, when
not to ask), since there is no skill behind it, with the Claude-only parts reworded. Claude's
"run it with a Bash timeout of 600000 ms" becomes nothing at all: Codex's shell tool has no
timeout to set, long commands run as background terminals the model checks on, and a
9-minute wait came back whole (S8). What the note does need to say depends on call 21: with
moa's rules file in place, that `moactl` runs outside the sandbox without asking; without it,
that `moactl` must be run with escalated permissions because the sandbox blocks moa's socket,
and that the user may have to approve each run. The note's text moves to
`moa_agents::<kind>` so each kind has its own wording; `peers_note` picks by the session's
kind. Not `-c developer_instructions`: that would replace the user's own value.

**An ask from a Codex agent.** `moactl` inherits `MOA_SESSION` and `MOA_BRAIN` from the tab,
so moa knows who is asking. A command the model runs also sees `CODEX_THREAD_ID`, equal to
the conversation id (S8); hooks never see it (S2). `moactl` reads it as a fallback caller id,
the way it reads `CLAUDE_CODE_SESSION_ID`.

The sandbox blocks the socket: inside it, connecting fails with "Operation not permitted",
whatever folder the socket is in (S8). Run with escalation, the same command connects, and a
9-minute wait survives with nothing set (S8). So a Codex agent can use `moactl` only outside
the sandbox. Without a rule that allows it, every ask from a Codex agent stops for approval:
the user's, or the automatic reviewer's on an account set that way (the reviewer approved it
by itself in the experiment, S8). Codex's own "don't ask again" doesn't help, because it saves
a rule for that exact command line (S8), and the next ask's text differs.

So moa adds its own rules file to each Codex account's folder (call 21, question 2):
`<store>/rules/moa.rules`, a file moa owns beside the user's `default.rules`, with one
`prefix_rule` for each of `moactl`'s peer verbs (`peers`, `ask`, `asks`, `reply`, the ones
the note teaches) with `decision = "allow"`, which runs them outside the sandbox without a
prompt (Q6). moa writes it when it first launches a session on the account, rewrites it only
when its own text changes, and never touches another file there. The reason: asks exist so
agents can settle things without the user, and a Codex agent whose every ask interrupts the
user would be the one place they don't. The costs: it is a write into the Codex folder, it
applies to every Codex session on that account, moa's or not, and Codex calls rules
experimental. Whether Codex loads a second file in `rules/` beside `default.rules` is not
verified (Q6 says `rules/*.rules`); slice 3 checks it by hand. If the user strikes call 21,
moa writes nothing and every ask from a Codex agent waits on an approval.

Asks to a Codex agent are unaffected by any of this: they are pasted, not run.

### 6. Resume, sleep, and after a restart

**Resume.** The tab runs:

```
CODEX_HOME=<store> MOA_SESSION=<id> MOA_BRAIN=<brain>
<launcher> resume <conversation id> --no-daemon --no-alt-screen
  --dangerously-bypass-hook-trust  -c hooks… (as open)
  -c check_for_update_on_startup=false
  -c tui.resume_cwd="session"
  [-- <prompt>]
```

The experiment ran this form: Codex resumed the conversation in its recorded folder without
asking, and sent SessionStart `resume` with the same id at the first prompt (S16).
`tui.resume_cwd="session"` is what keeps it from asking which folder (Q4). The tab's folder is
the session's start folder, as for Claude. Codex finds a conversation by id across folders
(S16), so resume needs none of Claude's project-slot logic (`resume_folder` takes `start_cwd`,
else `cwd`, for Codex). Before it launches, moa makes the trust read of section 2 for the
session's start folder, since a resume checks trust again (S4).

**Does the conversation exist?** Claude's check looks for the transcript file and refuses
when it is missing. For Codex, moa looks only at file names: `rollout-*-<id>.jsonl` (or
`…-<id>_*.jsonl`) under `sessions/` and `archived_sessions/` of the account's folder.
Because Codex is migrating that layout (Q4), a missing name does not refuse (call 17): moa
launches the resume and lets Codex decide. An unknown id makes Codex exit with status 1 in
about two seconds, printing "No saved session found with ID …", with no picker (S10). A name
found in another Codex account's folder still refuses, as today: "its conversation is in
acct-d's folder, not acct-c's". A Codex conversation is never resumed under a Claude account,
nor the reverse: the account's kind must match the conversation's.

**When a resume failed.** Not by a missing SessionStart: a resumed tab sends nothing until its
first prompt (S16), and it can sit at the trust screen (S4). A resume failed when its tab's
process ends before any event. Then moa marks the session `resume_failed` and says "Codex
stopped before the conversation came back: it may have no such conversation in acct-c's
folder; start it fresh with moactl open". Where moa can read the tab's exit status, status 1
names the unknown id for sure; that is the builder's to find out.

**A session that never got a conversation** (its tab was closed before its first prompt, at a
start screen or idle, or the machine restarted first) can't be resumed by id: there is
none. Resuming it starts a fresh `codex` in the same session, with open's flags (call 18).
Claude's resume refuses here ("no conversation"), and for Claude that can't happen after an
`open`. For Codex it is common: every tab is in this state until its first prompt.

**Sleep** closes the tab, as for Claude. With `--no-daemon` that ends the Codex process, and
the tab's end puts the session to sleep (S9: closing the tab sends no hook).

**After moa restarts** (the daemon, the tabs still running), reconcile proves each tab's agent
again. A Codex tab is recognised by its process (below) and proven as a Claude tab is:
its `MOA_SESSION`, its `resume <id>`, else its start time and folder. One gap matters more now
than it seemed: a Codex session whose first prompt hasn't come has no conversation, and
`agent_runs` today needs one. For a Codex session with none, `MOA_SESSION` naming it is proof
enough. `agent_runs` doesn't read `MOA_SESSION` today (tab matching and `tag_proves` do), so
the change belongs in `agent_runs` or in `tag_proves`'s branch for live sessions.

**After the machine restarts,** every tab is gone, every session is asleep, and resume works
as above.

**Recognising a Codex tab** (`codex::pane_agent`): argv[0]'s last part is `codex`. The `codex`
a profile puts on `PATH` can be a shell wrapper that `exec`s the real binary; after the exec
the tab's process is the binary, its argv[0] a package path ending in `codex`, with the
arguments unchanged and no `node` in between (S14). Its children (MCP servers,
`codex-code-mode-host`, the commands Codex runs) don't match, since their last parts differ.
The conversation is the word right after `resume` (S14), never after `fork`, which makes a new
conversation with an id of its own (S16). The store is `CODEX_HOME`, else `~/.codex`.

**Adopt** (`moactl adopt %N`, an agent started by hand): the conversation comes from the
command line (`codex resume <id>`) or `--id` (call 25). moa makes no guess. Claude's guess
(the newest transcript in the folder's slot since the agent started) has no safe Codex
equivalent: a rollout file is named when the screen comes up, before any prompt (S15), so
every `/new` thread nobody used has one, and every subagent has its own (S17). "The one new
rollout name since the agent started" can be any of those. Codex prints the id when it quits
("To continue this session, run: codex resume <id>", S9). An adopted agent has no moa hooks,
as an adopted Claude has none: it is a session moa doesn't track.

**Restart** (R24, an adopted session restarted under moa) is a resume with the old tab killed
first, and needs nothing new.

### 7. Finding conversations

Claude's index reads the head and tail of every transcript for a folder and a title. Codex's
transcripts are off limits (anti-goals), so:

- **Codex rows come from moa's own records.** Every Codex conversation moa has seen (opened,
  resumed, rotated by `/new`, `/clear` or `/fork`, adopted, imported from the spike) is in the
  `conversations` table with its session. The index adds them: the session's title, its start
  folder, the conversation's account by store, and its `last_seen_at` as "last used". So
  `moactl conversations WORDS` and the picker's older conversations find them, routed and
  hidden by the same rules as Claude's.
- **A conversation moa never saw is resumed by its id** (call 19). `moactl resume <id>`,
  which today takes a session or a row of the index, also takes a full Codex conversation id
  that neither knows. moa finds its account by file name: the brain's Codex account whose
  folder holds `rollout-*-<id>.jsonl`. If none holds it (the layout may have moved), the user
  names one with `--account acct-c`, or the brain's only Codex account is taken. moa then
  makes a session for it on that account, as the index's import path does, and resumes it as
  in section 6; Codex finds it across folders (S10, S16) and says if it doesn't exist. Until
  the first event the session's folder is the one `moactl resume` ran in; the first event's
  `cwd` gives the conversation's own. moa's agent can do the same when the user gives it an
  id. The id is what Codex prints when it quits (S9).
- **Not by `/resume` inside a moa tab.** An earlier draft sent the user there. It is a trap:
  an in-tab `/resume` sends no SessionStart and no events afterwards, for that conversation or
  any turn in it, and no SessionEnd at the quit (S16). The tab goes on working while moa
  hears nothing (see "Known limits").
- **Later, if the user wants them listed:** a short-lived `codex app-server` over stdio per
  Codex account, asked for `thread/list`. It is Codex's own interface, so no file reading,
  but it is marked experimental. Its own small design when wanted (question 4).

### 8. Accounts

A **codex-kind account** is a Codex folder (`store`, what Codex calls `CODEX_HOME`) and a
launcher:

```toml
[accounts.acct-c]
kind = "codex"
store = "~/.codex-c"
# launcher = "/opt/bin/codex"   # optional; else the codex on PATH
brain = "default"
```

- **The launcher** is found on `PATH` as `codex` when unset, as `claude` is for Claude
  (`fill_launchers`). The refusal names the right program: "can't find codex for acct-c: set
  its launcher in moa.toml".
- **`brain`, `except` and `only`** route Codex sessions exactly as they route Claude ones.
- **`open --account acct-c`** opens a Codex session. **`open_account`** may name a Codex
  account; then the picker's new session and `send new` open Codex.
- **The worktree popup's account line** lists Codex accounts beside Claude ones, since its list
  is "the accounts `open` would take" and `open` now takes them. ⇧tab steps through all of
  them. Nothing in the popup changes.
- **The account-choice rule is unchanged and kind-blind** (call 24): the asking session's
  account, the project's most recent session's, `open_account`, then "the only account `open`
  would take". One side effect: a brain with one Claude account and no `open_account` that
  adds a Codex account has two, so the popup's line says "none yet: ⇧tab picks one" until the
  user sets `open_account`.
- **moa's own agent** stays on Claude accounts: `/account` doesn't offer Codex accounts, and a
  Codex `moa_account` is refused with "moa's agent runs on Claude accounts for now".
- **The upgrade notice** ("restart these sessions to get moa's new hooks") counts Codex sessions
  too when the hook flags changed, since they travel on the command line and a running tab
  keeps the old ones.

### 9. The parity table

Certain: seen in the code, Codex's `--help` or the experiment (S1 to S17). Unknown: nobody has
seen it; the row says what is missing.

| What a Claude session does in moa | Claude today | Codex session | Sure? |
|---|---|---|---|
| Opens from `open`, the picker, the popup, `send new` | `new_window`: `claude --plugin-dir … --session-id …` | same places, `codex --no-daemon --no-alt-screen -C … -c hooks…` | certain (S1) |
| Runs under an account | `CLAUDE_CONFIG_DIR`, unset for `~/.claude` | `CODEX_HOME`, always set | certain for a file login (S3); a keyring login from the source (Q1) |
| moa knows its conversation id | chosen by moa at open | from the first event, always SessionStart, via `MOA_SESSION` | certain (S2, S15) |
| Before the first prompt | SessionStart at screen-up: idle | no event: "not started yet" | certain (S15) |
| Waiting at a start screen | not shown | trust screen foreseen from `config.toml`: "needs you"; login screen not shown | certain that no hook fires there (S4) |
| Working | UserPromptSubmit | UserPromptSubmit with a new turn id | certain (S1) |
| A message into a running turn | not changed by this design | a steer: same turn id, one Stop for the last message | certain (S7) |
| Waiting on you (permission) | PermissionRequest | PermissionRequest, also under the automatic reviewer | certain (S8, S12) |
| Asking a question | PreToolUse `AskUserQuestion`/`ExitPlanMode`, elicitation | PreToolUse `request_user_input_async`, held until the next message | certain (S6); a subagent's question unknown |
| Finished | Stop with last message | Stop with `last_assistant_message` (null in plan mode) | certain (S1, S6) |
| Failed | StopFailure | PostModelRequest `failed` | unknown: no failure provoked, retries unknown (S11) |
| Interrupted | no event | Interrupt, new `TurnInterrupted`; the command runs on | certain (S11) |
| Subagents and the reviewer | not subscribed | marked by `agent_id` or `model: "codex-auto-review"`; change no turn | certain for what was seen (S12, S17); a subagent's own permission unknown |
| Asleep or ended | SessionEnd reason; pane gone | pane gone (always asleep); SessionEnd not used | certain (S9) |
| Told when it needs you | from the state | same, nothing new | certain once state arrives |
| Folder changes | CwdChanged | `cwd` on every event | certain (S2) |
| Sleeps when idle | closes the tab | same; the process ends | certain (S9) |
| Scrolls with tmux | yes | with `--no-alt-screen` | certain (S13) |
| Resume | `claude --resume <id>` after a transcript check | `codex resume <id>`, `resume_cwd=session`, name check advisory; failed when the tab ends before any event | certain (S10, S16) |
| Resume with a first prompt (`send`) | `--resume <id> -- PROMPT` | `resume <id> -- PROMPT` | certain (help; S15 for the order) |
| After a moa restart | reconcile by argv, env, start time | same, `codex` recognised by argv[0]; no-conversation case by `MOA_SESSION` | certain (S14) for the process tree |
| Adopt a hand-started agent | argv, else newest transcript in the folder | argv or `--id`; no guess | certain |
| Asks to it | typed, marker in UserPromptSubmit, answer from Stop | bracketed paste, only after a turn has ended | certain (S7) |
| Asks from it | `moactl` with `MOA_SESSION` | same, outside the sandbox: moa's rules file, or an approval each time | certain (S8); whether a second rules file loads unknown |
| Peers note | SessionStart context, plus the skill | SessionStart context with the skill's text | certain (S1) |
| Conversation search | index from transcripts | index rows from moa's records | certain (moa's own data) |
| Conversations moa never saw | listed | not listed; resumed by id | certain (S10, S16) |
| `/clear`, fork, a new conversation inside | SessionStart rotates | SessionStart rotates, at the next prompt | certain (S16) |
| `/resume` inside | SessionStart rotates | no events at all: moa stops hearing the tab | certain (S16) |
| Compaction | SessionStart `compact` | not seen | unknown |
| Commits in its folder | Claude's own permissions | need an approval under Codex's default sandbox, worktree or not | certain (S5) |
| Hook changes reach running tabs | plugin dir, restart notice | command-line flags, same notice | certain |
| moa's own agent | Claude accounts | not offered | certain |

## Calls made for the user (strike any of these)

1. Codex sessions run with `--no-daemon`: the tab's environment reaches the hooks, asks are
   pasted, and `codex queue` isn't used.
2. Hooks travel on the command line with `--dangerously-bypass-hook-trust`; it shows only as a
   startup warning. (Struck: moa installs its hooks into each Codex account's `hooks.json`
   once, and the user trusts them once with `/hooks`.)
3. moa always sets `CODEX_HOME`, even for `~/.codex`.
4. Sessions moa launches skip Codex's update check at start, so a prompt can't catch a typed
   message. The user updates Codex themselves.
5. Resume passes `tui.resume_cwd="session"`, so Codex never asks which folder.
6. moa never trusts a folder for Codex, though `-c 'projects={"<folder>"={trust_level="trusted"}}'`
   would do it for one launch without writing. (Struck: moa passes it on the launches it makes
   in folders the user picked in moa.)
7. moa reads, never writes, each Codex account's `config.toml` before a launch, and a tab
   whose folder Codex hasn't trusted shows "needs you: Codex is asking whether to trust this
   folder".
8. A new or resumed Codex tab reads "not started yet" until its first event. No start-screen
   timer.
9. A Codex session's first event binds its conversation, and any later SessionStart under its
   own `MOA_SESSION` rotates it, whatever its word. Claude's stricter rules stay Claude's.
10. A Codex session goes to sleep when its tab ends; SessionEnd isn't used. A quit therefore
    shows as asleep, not ended.
11. Subagent and reviewer events never change the turn, an ask or the conversation; a
    subagent's permission still shows "waiting on you", and under the automatic reviewer a
    permission shows "waiting on you" until the reviewer answers.
12. "Asking a question" outlives the turn that asked it and clears only with the next message.
13. A message into a running turn starts nothing new; an ask whose marker arrives that way is
    answered by the turn's Stop unless another message follows it in that turn.
14. moa pastes into a Codex tab only after a turn has ended in it, always as a bracketed
    paste with Enter half a second later, and never sends Esc.
15. Esc in a Codex turn shows as idle ("interrupted"), not failed, and leaves an ask in that
    turn unanswered.
16. Codex tabs run with `--no-alt-screen`, so they scroll and copy with tmux like Claude tabs.
    (Struck: Codex keeps its own screen; scrolling back is Codex's ⌃t view, and tmux copy mode
    sees only what is on screen.)
17. A Codex resume isn't refused because moa can't see the conversation's file; Codex decides,
    and a tab that ends before any event marks the resume failed.
18. Resuming a Codex session that never got a conversation starts it fresh, in the same
    session.
19. `moactl resume <id>` resumes a Codex conversation moa never saw, on the account whose
    folder holds it or the one named with `--account`.
20. moa lists the Codex conversations it has seen and reads no Codex transcript.
21. moa adds its own `rules/moa.rules` to each Codex account's folder, allowing `moactl`'s peer
    verbs outside the sandbox. (Struck: moa writes nothing, and every ask from a Codex agent
    waits on an approval.)
22. Codex gets no skill file. The SessionStart note carries the skill's text.
23. moa's own agent stays on Claude accounts.
24. The popup's account choice stays kind-blind; adding a Codex account can mean the user
    sets `open_account` to keep the automatic pick.
25. Adopting a hand-started Codex needs its id on the command line or `--id`; moa doesn't
    guess.
26. The tree shows no mark for the kind; the account name tells them apart.

## Build order

0. **The experiment** ran on 2026-12-21 against Codex 0.179.0; its findings and recorded
   payloads are in `docs/superpowers/research/8-codex-spike.md`.
1. **Open and see it.** Codex accounts (launcher from `PATH`, the per-kind store default),
   the launch arm with its flags, `moa hook codex`, the normalizer (the subagent and reviewer
   marks, the held question, steers, `TurnInterrupted`, a need's thread), the daemon's
   dispatch, the first-event binding and rotation, sleep on the tab's end, "not started yet",
   the trust read and its need, and the `launcher_of` split. `send new` comes with it, since
   its text rides on the command line. Useful alone: the user opens Codex from every place
   they open Claude and sees its true state and needs. The normalizer's tests use the
   experiment's payloads.
2. **Keep it.** Resume (the advisory name check, `resume_cwd`, the trust read, failure by the
   tab's end), resume with a prompt, a fresh start for a session with no conversation, tab
   recognition, reconcile after a moa restart, the upgrade notice, adopt by id.
3. **Talk to it.** The per-kind peers note, the paste rules for Codex tabs, asks that arrive
   as steers, `CODEX_THREAD_ID` as a caller id, moa's rules file (call 21), and an end-to-end
   test of asks both ways with a recorded Codex.
4. **Find it.** Codex rows in the conversation index from moa's records, and `moactl resume
   <id>` for a Codex conversation moa never saw. It needs slice 2's resume.
5. **Later, own designs:** the app-server phase (approach 2), listing conversations moa never
   saw, Codex as moa's agent.

Each of 1 to 4 is useful alone once the ones before it are in, and can be a plan of its own.

## Still unknown, and what to try by hand

**Still unknown after the experiment:**

1. Whether Codex retries a failed model request inside a turn (no failure was provoked).
2. Whether compaction sends SessionStart `compact`, and what PreCompact and PostCompact carry.
3. What a subagent's own tool calls, permission requests and questions look like.
4. Whether a Codex agent asks for escalation for `moactl` without being told to (the note
   tells it to, so this matters only if it ignores the note).
5. Whether Codex loads moa's `rules/moa.rules` beside `default.rules` (only if call 21 stays).
6. How the answer to a question arrives outside plan mode (by the rule above it clears the
   question either way).

**For the user to try by hand once slice 1 is in:** open a Codex session from the picker, the
popup and `send new`; open one in a folder Codex has never trusted and check the need, then
trust it and type; ask it a multiple-choice question in plan mode and out of it; run `/new`,
pick the current worktree, type, and check the tab follows; scroll back and copy in a Codex
tab, and resize it; quit with `/quit` and see it asleep.

## Decided by the user (2026-12-21)

1. **Hook trust:** the bypass flag stays (call 2). moa writes no hooks file.
2. **The rules file:** yes. moa adds its own `rules/moa.rules` to each Codex account's folder
   (call 21), so a Codex agent's `moactl` asks don't stop for an approval each time.
3. **Scrolling:** try `--no-alt-screen` (call 16). It is a try: if the look or the behaviour
   is worse in daily use, it comes off, so it is one flag in one place.
4. **Conversations moa never saw:** resume by id for now. Not decided beyond that. The user
   pointed out that Codex now has its own view of every conversation, so moa listing them
   would repeat what the host already does. What moa's take on that is, here and for hosts
   that grow their own session managers, is an open question for the product, not for this
   design. Nothing in slices 1 to 4 depends on it.
5. **Codex's shared background server:** the user doesn't use it on purpose. `--no-daemon`
   stays. One consequence to know: a conversation running in a moa tab shows in Codex's own
   views as a saved conversation, not as a live one.

## Known limits

Where a Codex session is still not like a Claude one, after this design:

- **A Codex moa didn't start takes no ask or send.** It runs without moa's hooks, so moa
  never sees a turn end in it. `moactl restart` brings it under moa.
- **An ask to a Codex tab waits for a turn to end there.** A tab just opened or resumed
  takes none until its first turn is over; an ask whose wait runs out first is dropped
  (`stayed busy`).
- **A Codex tab moa had to bind again takes no ask until its next turn ends.** If moa lost a
  tab's binding and found the tab again, it can't tell that the turn it last heard of ended
  in this tab.
- **An in-tab `/resume` makes the tab go silent.** Codex sends no event for the resumed
  conversation, nor for any turn in it, nor at the quit (S16). moa can't notice it: the
  session keeps the last state moa heard, usually finished. The only hint comes if an ask is
  pasted there: it gets no receipt and fails with "no receipt", and moa holds further asks
  back until it hears from the tab again. The fix is to close the tab and resume the session
  in moa, which brings back the conversation moa knew; the one the user switched to can be
  brought back with `moactl resume <id>`.
- **Quitting a resumed Codex before typing reads as a failed resume.** A resumed tab sends
  nothing until its first prompt, so Codex exiting by itself at the trust screen or the idle
  prompt looks the same as Codex not finding the conversation. The session is marked and the
  feed says so; resuming it again works.
- **A quit looks like sleep.** Codex can't say whether it quit or crashed, so a `/quit`
  leaves the session asleep, not ended.
- **After moa's daemon restarts, a message typed into a running turn reads as a new turn.**
  The running turn's id is kept in memory only.
- **An interrupt after an unseen turn end reads "done", with the why "interrupted".** Esc
  leaves the last turn's end time alone, so a tab the user hasn't looked at since that end
  still shows it. A user who presses Esc is in the tab, which marks it seen, so this needs a
  second terminal to reach.
- **The question state has edges.** A question the user dismisses without answering shows
  until their next message. Plan mode's "Implement this plan?" has no event and shows as
  finished with a blank message. A subagent's question is unseen.
- **The automatic reviewer causes short false needs.** Under it, a permission shows "waiting
  on you", with a toast, for the seconds the reviewer takes.
- **A dialog left open can take a pasted ask.** `/new` and `/fork` ask "current or new Git
  worktree?" and send no event, so moa can't see the question is open. An ask pasted then can
  pick an answer, and Codex can create a worktree under `<store>/worktrees/` (S7). The 20 s
  receipt check fails the ask, but the dialog has already acted. moa's paste rule makes this
  rare (the user would have to leave the question open after a turn ended), not impossible.
- **Commits fail under Codex's default sandbox**, in a moa worktree or the main checkout:
  the sandbox keeps `.git` read-only, so a commit needs the user's approval (S5). That is
  Codex's behaviour and the user's approval setup; moa does nothing about it.
- **Conversations moa never saw aren't listed**; one comes back only by its id.
- **A login screen reads "not started yet"**, not "needs you".
- **An interrupted command runs on.** After Esc, a command the turn started keeps running in
  the background, unshown (S11). A `moactl ask` a Codex agent was waiting on keeps waiting,
  and its answer goes where no one reads it.

## Left to the builder

- Whether `Deps` gets a Codex struct or its pointers take the kind; the names of
  `moa_agents::codex`'s functions.
- The exact `-c` TOML for each event, the Interrupt timeout (Codex allows 3 s at most),
  whether PreToolUse takes a matcher for the question tool alone, and which payload fields
  the cut-down path keeps for Codex (`turn_id`, `agent_id`, `model`, `status`, `error`).
- How the core holds the held question, the running turn's id and a need's thread, and how
  they show in history and the feed, in the style of the kinds beside them; the same for
  `TurnInterrupted`.
- Where the trust read lives, how it follows changes to `config.toml` while the trust need
  shows, and how it finds a worktree's main repository (moa's worktree code already knows).
- Whether moa can read a tab's exit status, to sharpen a failed resume's sentence.
- The Codex peers note's exact wording, and the rules file's exact text (one rule with the
  four verbs as alternatives, if Codex's rule syntax takes them, else one rule each).
- That `codex resume` accepts `--no-alt-screen` (`codex resume --help`).
- How the recorded Codex for the end-to-end rig is captured, following the
  `claude-agent-acp.jsonl` recording's precedent and the experiment's payloads.
- Exact sentences, in the style of the ones beside them.
