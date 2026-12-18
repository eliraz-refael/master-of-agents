# The day's plan, and a moa window you'd use: design

Agreed in conversation on 2026-12-17 and 2026-12-18. This design adds to the main spec
(`2026-11-15-moa-rust-design.md`) and changes parts of the central agent's design
(`2026-11-22-moa-slice-6-central-agent-design.md`), the task coach
(`2026-11-30-moa-task-coach-design.md`) and moa as a contact
(`2026-12-07-moa-as-a-contact-design.md`). Where this document is silent, those hold.

The names in the sketches are made up.

## Why

**The user's words:** moa's window "looks like a log file". "Nothing about it tells me: hey,
I can do stuff that you might need or want, use me." The big picture "doesn't prompt me to
work", and "when we have many it affects me the other way around, seeing all the work that
needs to be done". "We need to figure out what will motivate one to act on his stuff and how
to present it well enough." Their own idea: "a daily work plan or something like that, with
goals".

**What a week of one brain's records showed:**

- The console held 3 prompts typed by the user, against 162 automatic prompts, 171 replies
  to them and 190 tool calls. Almost none of it is a conversation with the user.
- Every prompt the user did type was a request to do something: open a session, switch a
  session's account, find an old conversation.
- The user closes many of their own tasks, and all of one kind: a small step inside work
  that is already moving, in a session they are already in (OK a run, merge a PR, tell an
  agent what to build next).
- The tasks with no running session behind them did not move at all in a month, however the
  coach's cards worded them: 43 suggestions made, 3 accepted, 30 still open.
- The layout the user works in has no console. It has the tree, the big picture under it
  and the agent. So the day's opening, the Today view and the cards are never on screen,
  and the one moa panel that is on screen shows the whole pile: every project, its counts
  and how long its most stalled task has sat.
- moa's agent is woken about every three minutes while agents are busy and writes a reply
  each time. With no console on screen those replies raise toasts and an unread count.

**The conclusion.** Most of the machinery exists (a Today view, tasks marked for a day, an
opening when the user first shows up, cards that carry out their own action on a yes). It
is presented in a window the user doesn't open, and the panel they do look at weighs on
them. This is a presentation design first.

## Goals

- **The panel the user already looks at shows the day,** not the pile: at most three things
  they are driving, each tied to the session that carries it, plus at most one parked thing.
- **moa drafts the day** when the user first shows up. Accepting it takes one key; the user
  never has to write a plan.
- **A parked task gets one calm chance a day:** one offer, shrunk to a first step of about
  20 minutes. A no costs nothing.
- **The pile is out of sight but one key away.** Nothing is deleted.
- **moa's window leads with what it can do** and with the user's own conversation. The log
  of what moa did on its own is behind one key.
- **moa is quiet unless something needs the user.**

## Non-goals

- A plain chat window. The user said so.
- New task features: no new statuses, estimates, calendars or time tracking.
- A rule-based planner in the core (see Approaches).
- Deleting or auto-closing old tasks or cards.
- Changing how sessions, the tree or the big picture's own drawing work.
- Stopping moa's agent from keeping tasks true. It still does; it stops narrating it.

## Anti-goals (failure even if it works)

- **The day's panel grows back into a list.** More than three driven lines shown as a wall
  is the pile again.
- **Anything that reads as debt:** overdue marks, stalled-day counts, red, or a count of
  days a parked task was declined, anywhere in the day's panel or the day popup.
- **A popup that opens by itself** while the user is typing to an agent.
- **A plan the user has to write or maintain by hand** for it to be useful.
- **The day has no plan because moa's agent was stuck,** and nothing says so.

## Approaches

**Who drafts the day**

1. **moa's agent drafts it (picked).** The opening already asks the agent for "today's 1 to
   3". Its proposal becomes a real record that the panel and a popup show, accept and edit.
   It brings judgment: what is moving, and how to shrink a parked task to a first step. It
   costs a short wait, and it depends on the agent finishing turns unattended (see
   Prerequisite).
2. The core drafts by rule (sessions waiting on the user, then their tasks in projects
   active yesterday). Instant and always there, but raw task titles and no first step.
   Rejected: it is a second planner to build and keep in step with the agent's.
3. Both: rules fill the panel at once and the agent refines. Rejected for now: the most to
   build and test. The panel is never empty anyway, because it says what state the draft
   is in.

**Where the draft is shown**

1. **A popup the user opens (picked),** announced by one line in the panel and one toast.
2. A popup the daemon opens by itself. Rejected: keystrokes meant for an agent would land in
   it, and the daemon has no way to open popups today.
3. Inline in the side panel only. Rejected: the panel is too narrow for a line and its
   reason.

**moa's window**

1. **One window with two faces (picked):** "you and moa", and "what moa did". The same view
   serves the popup (`Ctrl-a i`) and a console panel in a layout.
2. A new "ask" popup beside the console. Rejected: two places to talk to moa.

## Design

### Prerequisite: moa's agent finishes turns without the user

This design relies on the agent's opening turn ending by itself. Today it can't be relied
on: the agent's allow list is not applied when an account doesn't run in auto mode, so every
`moactl` command asks permission, and an unanswered question holds the turn, and the brain,
for days. That fix is its own short design and PR, and it ships before slice 1:

- moa's allow list really applies to moa's agent, whatever the account's own mode;
- a permission question nobody answers in an automatic turn ends as a no after a set time,
  and `moa upgrade` says a question is waiting, not "finishing a turn".

### 1. The day's plan, as data

A **day plan** is one record per local day:

- up to **three lines**, each a task and a short reason ("Website is waiting on you");
- up to **three spares**, each a task and a reason, for swapping;
- at most **one parked offer**: a task of the user's that the stalled rule counts as stalled
  (`moa_core::stalled`), with a **first step**: a sentence naming about 20 minutes of work
  ("pick the domain");
- a status: **draft**, **accepted** or **none today** (the user declined a plan for today);
- what was offered and what the user did with it: the lines as drafted, the lines as
  accepted, the parked offer and whether it was added. Tomorrow's tally and the offer's
  rotation read these.

The week line (section 6) is its own small record, keyed by its week, not part of a day's.

It is its own record, not a suggestion card: a card's yes, no and choices can't hold lines,
spares and an offer, and the panel must find "today's plan" without guessing which card it
is.

**Drafting.** moa's agent writes the draft with one new `moactl` verb (named in the style
of its neighbours; `moactl plan draft` is the working name) that takes the lines, spares,
the parked offer and the week line in one call. The core refuses a draft with more than
three lines, more than three spares, more than one offer, a task that doesn't exist or is
closed, or the same task twice. A new draft replaces an earlier draft of the same day.

**The parked offer is checked by the core, by its own rule, when the draft arrives:** the
task must be one `moa_core::stalled` counts as stalled (which already leaves out tasks
that wait on someone else), and must not be the task offered yesterday and not added. An
offer that fails is dropped, the rest of the draft is kept, and the verb's answer says so.

**After the plan is accepted, moa's agent never changes it on its own.** A draft that
arrives in a turn the user didn't start is refused. In a turn the user started (their own
prompt, or `/plan`), it becomes a new draft: the accepted plan stays in force, the panel
and the popup say moa has a change ready, and it takes the user's Enter like any draft.
So there is one path: every plan the agent writes is a draft the user accepts.

**Accepting.** Only the user accepts, as with a card's yes. Accepting marks the chosen
lines' tasks for today (the existing `today` date), in order. If the user added the parked
offer, its first step becomes a step under that task (the existing one-level steps),
marked for today, so that "done" is the 20 minutes and not the whole task. If the user
later takes that line off today, the step stays as an ordinary step of its task; nothing
is deleted.

**The limit is the draft's, not the store's.** `moactl task set --today` still marks any
task for today, and the panel copes with more (section 2).

**Asking for one.** A new console command `/plan` asks moa's agent to draft, or redraft,
today's plan. It is what the panel and the popup send when there is no draft.

**The day's state is published, not inferred.** The core says, on a topic the panel, the
popup and the status bar read, which of these holds for today: moa is drafting (the opening
or a `/plan` is in flight), a draft is ready, a plan is accepted (and whether a change is
ready), none today, or no draft. A turn that ends without a draft gives "no draft"; the
core doesn't retry by itself, and the user's key sends `/plan`.

**The opening changes.** The constitution's instructions change, in both places that say
"today's 1 to 3 as one suggestion", to "draft the day's plan":

- lines come from what is moving: sessions waiting on the user, tasks that moved yesterday,
  yesterday's unfinished lines, what is due today;
- a reason is a few words, and never a reproach;
- the parked offer rotates: a task the user declined yesterday is not offered today;
- the opening's written brief stays (about six lines), but it is read in moa's window, not
  pushed at the user.

### 2. The day's panel

**Where.** The `plan` panel gets two faces: **the day** (the default) and **the big
picture** (as it is today). One key inside the panel flips between them, and the border's
title says which is showing. Every layout that names `plan`, the presets and the user's
own, gets the day without any change to `layouts.json`. `Ctrl-a p` still goes to this
panel. The existing Today view (the `today` leaf and the picture panel's second tab)
becomes this same day view, so there is one, not two; `today` stays a valid panel name in
`layouts.json`. The old view's other sections go: its lists of sessions waiting and working
repeat the tree, and its suggestions move to moa's window (section 4).

```
╭─ today · Fri 18 Dec · 1/3 ─╮
│ ▸ Lawyers page             │
│   Harbor site · needs you  │
│ ◦ Check the import         │
│   Kiln data · working      │
│ ✓ Try the new popup        │
│                            │
│ week: Harbor ready for Dana│
│ parked 54                  │
╰────────────────────────────╯
```

- **A line** is the task's title, and under it, dim, the task's linked session and that
  session's state when it is live, else the project's name. A done line stays, dim and
  ticked, until the day ends.
- **The parked line,** when the user added one, is drawn like the others and shows its
  first step as the title.
- **`week:`** shows when a week line is set.
- **`parked N`** is the number of open tasks not on today's plan, dim, counting tasks and
  not their steps. No other trace of the pile.
- **More than three driven lines** (someone marked more by hand): the panel shows as many
  as fit and a dim `+N more`.
- **Nothing here is red, and nothing counts days.**

**Keys in the panel** (the builder picks letters that don't clash with the panel's
existing ones):

- Enter on a line goes to its session: the task's linked session if it is live, else the
  project's most recently active live session, else it says there is none and how to open
  one.
- mark a line done, or not done;
- take a line off today;
- open the day popup;
- flip to the big picture.

**States with no accepted plan**

| State | The panel says |
|---|---|
| moa's agent is in its opening turn | `moa is drafting your day…` |
| a draft is ready | `☀ moa drafted your day` and the key that opens it, bright |
| no draft and none coming (agent off, failed, or its turn ended without one) | `no plan yet` and the key that asks moa for one (`/plan`) |
| the user said none today | `no plan today`, dim |

At local midnight the marks lapse (they already do) and the panel returns to the first
states.

**The status bar** gains one small segment with the day's tally (`☀ 1/3`) while a plan is
accepted. It is absent otherwise.

### 3. The day popup

It is a client view like the other popups (`moa panel … --once`), drawn from the published
day state. Opened by a `Ctrl-a` key, by the panel's key, and from the main menu. It never
opens by itself. When a draft becomes ready and the user is present, one toast says so,
once, and names the day popup's key (today every toast ends with the inbox's key).

Swapping and adding are the popup's own state until Enter: Enter sends one request with
the lines as shown, and only then does anything change in the core. "No plan today" is a
request of its own.

```
╭─ ☀ today ────────────────────────────────────────────────╮
│ Yesterday: 2 of 3 done.                                  │
│                                                          │
│ moa's draft:                                             │
│  1 Lawyers page           Harbor site is waiting on you  │
│  2 Check the import       it finished overnight          │
│  3 Try the new popup      merged yesterday               │
│                                                          │
│ Room for one parked thing?                               │
│    Tidepool shop: 20 min, pick the domain       a add    │
│                                                          │
│ ↵ start the day · 1-3 swap a line · esc later            │
╰──────────────────────────────────────────────────────────╯
```

- **`Yesterday:`** is one neutral line from yesterday's accepted plan. With no plan
  yesterday, there is no line. It never lists what wasn't done.
- **`1`–`3`** swaps that line for the next spare, cycling through the spares and then
  through "nothing" (the line is dropped).
- **`a`** adds the parked offer, or takes it back off.
- **Enter** accepts what is shown and closes the popup.
- **Esc** closes it; the draft stays, the panel keeps saying it is ready, and no second
  toast comes.
- **One more key** says "no plan today".
- **After the plan is accepted,** the same popup shows it with its progress and takes the
  same keys; Enter applies the change.
- **With no draft,** the popup says so and Enter sends `/plan`.

Anything the keys don't cover is said to moa in words ("swap line 2 for the Tidepool
shop"); moa's agent changes the plan with the same verb, as a request the user made.

### 4. moa's window

One view, two faces, flipped with Tab. It serves the popup (`Ctrl-a i`) and a console panel
in a layout alike.

**"You and moa" (the default)**

```
╭─ moa ────────────────────────────────────────────────────╮
│ Ask me to…                                               │
│   open a session        "new session on Harbor site"     │
│   find a conversation   "the pricing chat from November" │
│   move things           "move Kiln data to another account"│
│   change today          "swap line 2 for Tidepool shop"  │
│                                                          │
│ › ▏                                                      │
│                                                          │
│ Waiting for your yes:                                    │
│   Kiln data: run the import on production       y · n    │
│                                                          │
│ ↵ send · tab what moa did · esc close                    │
╰──────────────────────────────────────────────────────────╯
```

- **The lead block** ("Ask me to…") shows while the face has no turn of the user's from
  today. Once they send something, their conversation takes its place: their prompts and
  moa's answers to them, and nothing moa did on its own.
- **"Waiting for your yes"** lists the three newest open cards and any permission request
  of moa's agent, with their keys, and a dim count of older open cards with the command
  that lists them. The popup's existing "needs you" strip of sessions stays.
- **The input line and the slash commands** are as they are.

**"What moa did"** is the feed exactly as it is drawn today: automatic turns, tool calls,
thoughts, cards. Nothing is removed from it.

### 5. Quiet

- **A wake-up's reply.** The constitution changes: on a wake-up moa's agent still reads the
  reports and keeps tasks and hints true, and then replies with nothing. Something the user
  should decide becomes a card.
- **The core doesn't rely on that.** Whatever the agent writes in a turn the user didn't
  start, it never counts as unread and never toasts.
- **Unread.** Only a reply to the user's own prompt counts as unread. The status bar's
  `moa N` becomes the number of things waiting for the user: open cards, permission
  requests of moa's agent, and unread replies to their own prompts.
- **Toasts** are kept for: a session that needs the user and is off screen; a permission
  request of moa's agent; a reply to a prompt the user sent from a popup that has closed;
  the day's draft being ready (new, once a day); the keep-awake messages. A new card no
  longer toasts.
- **The gap between wake-ups** goes from 180 s to 600 s by default (the setting stays, and
  the tests that pin the default change with it). With nobody reading the replies, tasks
  that are true within ten minutes are enough, and it is a third of the agent turns.

### 6. The week line

One line per week, such as `week: Harbor ready for Dana`. On the first opening of a week
moa's agent proposes one with the draft, from last week's and from what is moving; it is
accepted with the plan; accepting a later day's plan leaves it as it is. One key in the day
popup edits it as a line of text. It lapses when the week ends. moa's agent reads it when it
picks the day's lines. The day a week starts on is a setting (`[ui] week_start`), Monday
unless set. Slice 1's record doesn't hold it, so slice 4 adds it without changing slice 1's.

## Calls made for the user (strike any of these)

1. The morning popup includes the "room for one parked thing?" offer.
2. The popup never opens by itself: one toast and one bright line in the panel.
3. The `plan` panel shows the day in every layout, the user's own included.
4. Wake-ups reply with nothing, and the default gap between them goes to 600 s.
5. A new card no longer toasts; cards are found in moa's window.
6. The prerequisite fix ships first.
7. A parked offer the user adds becomes a step marked for today, not the whole task.
8. Done lines stay on the panel, ticked, until the day ends.
9. The old Today view's lists of waiting and working sessions go; the tree shows them.
10. moa's agent never changes an accepted plan on its own; a change it writes at the user's
    request is a draft the user accepts.
11. A parked offer that isn't stalled, or was declined yesterday, is dropped by the core,
    not left to the agent's instructions.

## Build order

0. The prerequisite (its own design and PR).
1. The day's plan end to end: the record and its verb, `/plan`, the opening's new
   instructions, the popup (accept, swap, the parked offer), the panel's day face.
2. Quiet.
3. moa's window.
4. The week line, yesterday's tally and the status bar segment.

Each is useful on its own and can be a plan of its own.

## What only the user can check

The end-to-end rig runs a stand-in agent, so it can prove the record, the popup and the
panel, but not that the real agent drafts a sensible day from the new instructions. After
slice 1 the user tries one real morning; the instructions are tuned from what the draft
looked like.

## Left to the builder

- The record's storage and its topic, following the `workspaces` table's precedent
  (additive migration, export rules).
- The verb's exact name and flags, the `Ctrl-a` key for the day popup, the letters of the
  panel's keys, and the key that flips the panel's face.
- Glyphs, exact sentences and hint strings, in the style of the existing panels and popups.
- How a too-narrow or too-short panel and popup degrade (every line still fits; the
  never-panic property tests cover the new views).
- How long the popup keeps "moa is drafting…" before it offers `/plan`.
- Whether the lead block's examples use the brain's own project names where that is cheap.
- How the plan's lines react when a task in a draft is closed before the draft is accepted
  (it is skipped on accept and shown as done).
