# moa's agent finishes its turns without you (short design)

The prerequisite named in `2026-12-18-moa-day-plan-design.md`. Its behaviour was approved
there; this note records how.

## Why

A brain's moa asked permission for every `moactl` command, including plain `moactl task
ls`. An automatic turn asked while nobody was there, and the turn waited for the answer for
days. While it waited the brain refused prompts and wake-ups, and `moa upgrade` said "moa is
finishing a turn" the whole time.

**The cause.** moa writes its agent's allow list (`ALLOWED` and the brain's folders, in
`central/launch.rs`) to the agent folder's `.claude/settings.json`. Claude Code applies a
project's allow rules only once the folder's trust question has been accepted, and a session
a program starts is never asked that question. So the list was not in force. A brain whose
account runs in auto mode never noticed, because that mode doesn't ask.

## Goals

- moa's own allow list is in force for moa's agent, whatever the account's mode and whether
  or not the agent folder is trusted.
- A permission question nobody answers in a turn the user didn't start can't hold a brain.
- When an upgrade waits behind a question, moa says that.

Non-goals: changing what is on the allow list; deciding permission requests in moa's core
(Claude's own rule matching stays the judge of what a command is); permission handling for
the sessions in tabs.

## Approaches

1. **Send the allow list with the session (picked).** The adapter moa packages
   (`claude-agent-acp`) passes `_meta.claudeCode.options` of `session/new` and
   `session/load` on to Claude, and `allowedTools` there adds allow rules that don't depend
   on trust or on any settings file.
2. Write the list to `.claude/settings.local.json`, which applies without trust. Rejected:
   Claude writes the user's "always" answers to that file, so moa would have to merge into a
   file it doesn't own.
3. Mark the agent folder trusted in the account's `.claude.json`. Rejected: that file is the
   account's, and Claude rewrites it while it runs.
4. Answer the request in moa's core when the command matches the list. Rejected: it would be
   a second, weaker judge of shell commands.

## Design

- **The allow list travels with the session.** Every `session/new` and `session/load` moa
  sends for its own agent carries the same list `settings()` builds, as
  `_meta.claudeCode.options.allowedTools`. The settings file is still written as it is
  today; the two come from one function.
- **A question in a turn the user didn't start gives up.** If a permission request of moa's
  agent, in a turn started by an automatic prompt, has no answer after a limit (10 minutes
  by default, a setting), moa answers it no. Its card says moa took the silence as a no. The
  turn goes on with that answer and ends as the agent decides. A turn the user started keeps
  waiting for them, as today.
- **An upgrade says what it waits for.** While the upgrade waits and moa's agent holds an
  unanswered permission request, `moa upgrade` and `moa status` say a question is waiting,
  since when, and where to answer it. Otherwise they say what they say today.

## What only the user can check

The end-to-end rig uses a recorded adapter, so it proves the request carries the list and
that the timeout answers. That the real Claude then stops asking is seen on a brain whose
account doesn't run in auto mode: after the upgrade, moa's agent runs `moactl task ls`
without a permission card.

## Left to the builder

- The setting's name and where the timer lives (beside the turn's watchdog, which pauses
  while a request waits).
- The exact sentences, in the style of the ones beside them.
- Whether the adapter's recording needs re-recording for the new request field, and how the
  wire tests pin it.
