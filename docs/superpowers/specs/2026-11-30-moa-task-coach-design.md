# moa helps you start: stalled tasks, design

Agreed in conversation on 2026-11-30, the user's first day on v1. This design adds to the main
spec (`2026-11-15-moa-rust-design.md`). It changes none of the spec's decisions. Where this
document is silent, the spec holds.

## Why

moa's brain holds a pile of tasks, and the pile has gone soft:
- some tasks no longer matter;
- some are stale;
- some say something that's no longer true, such as a project renamed since.

Seeing the pile doesn't help anyone decide anything. The user wants something with
personality that brings order to it and keeps it on track.

**The user's reason, in their words:** "sometimes you just don't have the power to start". So
the goal is **momentum**: help the user start, not only remind them.

**The data agrees.** On the first day:
- 22 open tasks across 8 projects;
- 15 of them are the user's, not an agent's: decisions, a purchase, posts to publish, reviews;
- ten of those had due dates, all passed two weeks ago. moa's due-date reminders (C20) had
  fired every day, and nothing moved.

A nag with buttons doesn't work for this user.

## Goals

- **moa notices a stalled task** and offers concrete help, at a moment the user is there.
- **That help shrinks the user's part to one small step.** An agent does the preparation (a
  draft, a summary, three priced options), and the user only reads, picks or approves.
- **moa offers two ways around a hard task**, besides doing it:
  - **go around the blocker:** keep the goal and skip the hard step for now. For example,
    deploy to a subdomain the user already owns, and buy the new domain later.
  - **take a different task** in the same project, one with less friction.
- **moa breaks a task into small steps** on request. Each step can be done, dropped or handed
  to an agent on its own.
- **moa hands a step to an agent only after the user says yes.**
- **moa proposes pruning:** drop a task, shelve a project, rename a project.
- **moa sets its own rhythm** from the user's answers, per task and per project.
- **The big picture view (`Ctrl-a p`) is collapsed by default:** one line per project with
  open tasks.

## Non-goals

- **moa acting on a task without a yes.** Reports still update tasks as facts, as the
  constitution's "Keep each project's tasks true" rule says; that is unchanged.
- **Timed turns.** U18 stands: moa never takes a turn at a set time on its own (see
  "Timing").
- **Deleting anything.** Dropped tasks and shelved projects can always come back.
- **A second agent or persona.** moa's own agent is the coach (see "Approaches").

## Anti-goals (failure even if it works)

- **Every card reads the same.** That's the nag that already failed.
- **A skipped task quietly vanishes.** "Different task" must not become endless avoidance.
- **moa nags about fresh work,** or about a task that is honestly waiting on someone else.
- **A card the user can't act on in one click.**

## Approaches

The three considered:

| | How | Trade-off |
|---|---|---|
| **A. moa's own agent is the coach** *(picked by the user)* | The daemon keeps the facts (dates, history, steps, the stalled signal) and hands due items to moa at the moments it already speaks. moa's agent writes each card. | The only one that can be charismatic, because a model reads the project and talks. It costs tokens, but on turns moa already takes. Card quality rests on moa's instructions, so they get tuned on real data. |
| B. Rules in the daemon, the model on demand | The daemon posts a fixed card (not now, break down, drop, shelve). The model runs only for "break down" or "another way". | Cheaper and predictable. Every card reads the same, which is the anti-goal. |
| C. A separate coach agent | Its own session, thread and persona, messaging the user through moa. | A clean separation, but one more agent paying tokens, two voices about the same work, and it must ask moa for everything. |

**Timing.** The user first wanted moa to choose when to act, not a fixed schedule. That
clashed with U18 (no timed turns), so two options were put to them:

| | When a "look again on" date arrives | Trade-off |
|---|---|---|
| **A. Wait for the user** *(picked: "lets start with A and see how it feels")* | moa raises it at the next moment it already speaks, so when the user is there. | Keeps U18. A nudge to motivate only works when someone sees it. |
| B. Its own alarm | moa wakes itself at the time it chose. | Costs a turn whether or not anyone is there, can interrupt focus, and reverses U18. |

## The design

### 1. What the user sees

**A coach card in moa's console.** It's a suggestion with several named choices (section 4).
An example:

```
 ◆ website · 4 of your tasks stalled 2+ weeks
   "Buy the domain" blocks DNS, HTTPS and the prod check.
   Way around: deploy to site.<a domain you own> now; swap the domain in later.
   [do that] [help me buy it] [something else in this project] [not now]
```

**What makes a card good**, which moa's instructions (section 6) must produce:
- it names **what the task blocks**, so the user knows why this one matters now;
- it gives **one concrete next step**, made small by preparation;
- it offers **a way around** or **another task** when the task looks hard;
- its words come from the project's own work, never a template.

**The big picture, collapsed** (section 7):

```
╭─ ◷ big picture ──────────────────────────────────────╮
│ ▸ website          4 on you · 2 agents · 17d stalled │
│ ▸ book             5 on you · 2 agents · 14d stalled │
│ ▸ store            1 on you · 1 agent                │
│ ▸ old-name         1 agent         moa: rename?      │
│ ⏎ open · → expand · d done · x drop · s shelve       │
╰──────────────────────────────────────────────────────╯
```

### 2. Data

All of this is added by migration. The spike's export (`export-spike`) ignores it: the spike
has no such columns, and switch back loses nothing it had.

**`tasks.parent_id`** (nullable, references `tasks`):
- A step is a task with a parent. Steps are one level deep: a step can't have steps.
- A parent becomes done when all of its steps are closed (done or dropped) and at least one of
  them is done. The core does this in the same commit as the last step's change.
- **Closing a parent closes its open steps** (dropped), in the same commit *(designer's
  call)*.
- A step's project is its parent's project.

**`task_blocks`** (task_id, blocks_id): "this task blocks that one". It holds what a card
leads with.
- Only moa sets it, when it looks over a project: `task set ID --blocks ID,ID`, and
  `--blocks ""` clears it. The user never types it.
- `blocked_on` stays as it is: free text, usually a person.

*(Builder check; the designer's call. It matches what the user was told: "moa would work
out those links itself".)*

**`tasks.look_at`** and **`projects.look_at`** (a local date, nullable): "look again on". moa
sets them, and the user never has to.

**`projects.hint`** (short text, nullable): moa's one-line note for the project's row in the
big picture, such as "rename?". moa clears it when it no longer applies.

**`task_history`**: one row per thing that happened to a task's coaching.
- Columns: task_id, at, kind, detail.
- Kinds: shown, carded, not_now, ignored, chose (detail: the choice's label), skipped,
  broke_down, handed (detail: the session), pruned.
- The core writes the rows, from card answers (section 4) and from the verbs in section 5.
  moa never writes them by hand.
- moa reads them through `moactl task show ID`.

**Project status:** a shelved project uses the existing `paused` status. Its tasks stay as
they are and drop out of the big picture and the coach until the project is active again.

### 3. When a task counts as stalled, and when moa hears of it

**Last movement** of a task is the latest of:
- **`tasks.moved_at`, a new column.** It is set when the task is added, and when its status,
  title or `who` changes, or a step is added under it.
- **its linked session's last activity, only when the task is an agent's** (`who` = agent).
  An agent working on a task moves it, but agents busy elsewhere in the project don't move the
  user's own task.
- **its steps' last movement.**

Two things deliberately don't count:
- **`updated_at`.** moa's routine bookkeeping (priority, today, due, note, look) changes it,
  and must not restart the clock.
- **The project's `last_activity_on`.** Every hook event in the project sets it. It would
  hide exactly the user's tasks that hold agents up.

*(Builder check; the designer's call.)*

**Stalled** means the last movement is at least **7 days** old (the floor) and the task is
open. A `waiting` or `blocked` task isn't stalled, because it's on someone else. moa can still
ask about one in its own words.

**Which tasks can be look items** *(designer's call)*:
- open tasks with status todo or active (not idea, waiting or blocked);
- with or without a project;
- **never a step.** A step is coached through its parent, and the parent's item carries its
  open steps.

**What moa hears:** a **look block** in the prompts that already go to moa, just like the due
block (`central/due.rs`):
- the opening brief;
- wake-ups;
- the user's own prompts, which carry it the same way they carry reports.

**What's in the look block:**
- every open task and active project whose `look_at` is today or earlier;
- with no `look_at`, every stalled task;
- **at most 3 items per prompt, and at most 3 new items per local day in all**, the most
  stuck first. Most stuck means the longest stalled, then tasks on the user before an
  agent's, then higher priority. Without the daily cap, the first day's 22 stalled tasks
  would all come up within one busy day. *(Builder check; the designer's call.)*
- each item at most once a day. That is recorded the way `nags` records due dates, so a
  restart doesn't repeat it.
- **a task in the look block leaves that prompt's due block,** so it isn't raised twice. The
  due block (C20) is otherwise unchanged.

Each item carries the facts moa needs:
- the task and its project;
- how long it has stalled;
- what it blocks (`task_blocks`, section 2), if moa has recorded it;
- its open steps;
- its last 5 history rows.

**moa decides what to do with each item:** a card, a quiet new `look_at`, or a pruning
suggestion. Whatever it decides, it sets the next `look_at`.
- **Delivering an item to moa writes a `shown` row.**
- **Making a card for it writes a `carded` row.** So history can tell "moa looked and waited"
  from "the user saw a card".

### 4. Cards with several choices

**What exists:** a suggestion has one list of actions, and yes, later and no.

**What's added:** **choices**. Each choice has a label and its own list of actions:

```
moactl suggest TEXT --task ID \
  --choice "do that" --do "VERB ARGS" --do "VERB ARGS" \
  --choice "something else in this project" --do "…"
```

- **"not now" is always there,** added by moa, never given. It behaves like today's "later".
- **A suggestion with no `--choice`** is today's suggestion with yes, later and no.
  Nothing existing changes.
- **`--task ID` ties the card to a task.** Answering it writes that task's history:
  `chose` with the label, or `not_now`.
- **Keys:** the console shows each choice as a button. The keys are 1–9 in order and `n` for
  not now; clicking works too. `moactl suggestion answer ID CHOICE` answers one from the
  command line, taking the label or its number.
- **Actions are validated as they are today,** when the suggestion is made. An invalid action
  makes the whole suggestion invalid, kept as text and flagged, as today.
- **A choice with no `--do`** works like today's plain yes. The answer, with the choice's
  label, is carried to moa and starts a turn, so moa does the work, as with "help me buy it".
  The core writes only `chose`; any `skipped` row comes from moa's own `--do "task skip ID"`.
- **One open coach card per task** *(designer's call)*:
  - when moa makes a new card for a task that still has one open, the old card closes and
    writes `ignored`;
  - "not now" on a coach card closes it (writing `not_now`), rather than leaving a
    later card waiting;
  - a coach card still open at its task's next look is closed as `ignored`, which the rhythm
    treats as a mild "not now".

### 5. New verbs for moa's hands

| Verb | Does |
|---|---|
| `task add PROJECT TITLE --under ID` | adds a step under task ID |
| `task set ID --look DATE` | sets `look_at`. DATE takes the due-date grammar ("in 3 days", "mon"); `--look ""` clears it. |
| `task set ID --blocks ID,ID` | records what the task blocks (`task_blocks`); `""` clears it |
| `task skip ID` | records that the user stepped around the task (`skipped`), for example when they chose another task |
| `task show ID` | the task, its steps and its history |
| `project set NAME --status paused\|active\|done` | shelve or bring back |
| `project set NAME --look DATE` | sets the project's `look_at` |
| `project set NAME --hint TEXT` | sets or clears (`""`) the project's hint |
| `project rename OLD NEW [--path PATH]` | renames the project, and moves its folder link with `--path` |
| `send SESSION TEXT --task ID` | hands work to an agent (below) |

**`send SESSION TEXT --task ID`:**
- delivers TEXT to the session as its next prompt;
- resumes the session if it's asleep or ended, or starts a new one in the task's project
  folder when SESSION is `new`;
- writes a `handed` row.

Unlike `ask`, it doesn't wait for a reply. The session's reports come back to moa as
reports always do. When the agent needs the user, that reaches moa as a needs-you report, and
moa turns it into a card that says what answering would unblock.

**Each verb above is only a hand for moa.** The user reaches them through card choices and
the big picture's keys, never by typing.

**"Only after a yes" is moa's instruction, not a rule the core enforces** (the user's call,
option A over a hard rule):
- `send`, like `open --prompt` today, runs whenever moa calls it, so a "yes, send it" typed
  in chat works.
- **Every `send` shows as a line in moa's console feed:** "sent 'TITLE' to SESSION", with the
  task's title. The user sees everything moa handed off, whether or not it came from a card.
- The rejected option was to refuse `send` unless it comes from a clicked card. That gives a
  guarantee, but a typed yes would stop working, and it would be stricter than how moa
  already starts agents.

### 6. moa's instructions

A new section of `central/constitution.md`, "Help the user start". The content is settled
here; the wording is the builder's, tuned on real data. The section says:

- **The look block is the trigger.** For each item, decide: a card, a pruning suggestion, or a
  quiet new date. Always set the next `look_at`.
- **Making a card:**
  - lead with what the task blocks;
  - give one concrete next step, made small by preparation an agent can do first (drafts,
    summaries, priced options);
  - when the task looks hard, offer a way around the blocker, or another task in the same
    project;
  - offer a breakdown into steps (at most 5) when the task is big. On yes, add them with
    `--under`.
  - Each choice's actions do the whole thing in one click: add steps, send to a session, set
    a date.
- **Rhythm, from history:**
  - "not now" moves the next date further out each time it's said in a row (roughly 2, 4, 8
    days);
  - a choice that moves the task brings the next look closer (1–2 days) to follow up;
  - no answer at all (the card was shown and ignored) is treated as a mild "not now".
- **The skip guard:** after the same task is skipped or put off 3 times, say so once, plainly,
  and offer exactly three choices: do it, drop it, or shelve the project. Then go by the
  answer.
- **Pruning:**
  - propose dropping a task that no longer applies;
  - propose shelving a project with nothing moving and nothing the user still wants;
  - propose renaming a project when its work names something else.

  Set the project's hint while the proposal is open.
- **Voice:** warm and brief, from the project's own work; never the same sentence twice in a
  week. moa's existing "How to talk" rules apply.

### 7. The big picture, collapsed

The existing `plan` view (`moa-view/src/views/plan.rs`) gains a collapsed form. It is the
default.

**A project row:**
- the project's name;
- a needs-you mark when one of its sessions waits on the user, as today's plan marks it;
- counts: on you, agents, waiting;
- "Nd stalled" for the most stalled open task, when it's 7 days or more;
- the spinner when an agent is working;
- moa's hint, right-aligned and dim.

**Order:**
1. projects with a session waiting on the user, as today, because right now beats stale;
2. then the most stuck (section 3's ordering, applied to each project's most stuck task);
3. then the rest as today.

*(Builder check; the designer's call.)*

**Keys:**
- **`→` or `l`** expands a project to its tasks, with steps indented under their parent;
  **`←` or `h`** collapses it.
- **Enter** on a project row expands it. On a task, it does what it does today.
- **`s`** shelves the project under the cursor, after a y/N confirm.
- **`d`, `x`, `a`, `n` and `N`** keep their meanings.
- The hint line shows the new keys.

**Behaviour:**
- **Expanded projects stay expanded** while the panel runs. Whether that survives a restart is
  the builder's call.
- **Paused projects are hidden,** as projects with nothing open already are.

## What's settled, and by whom

- **The user decided:**
  - approach A;
  - timing A;
  - the collapsed big picture, as sketched;
  - both ways around a hard task, and a button for "something else";
  - the coach should help the user start and keep momentum.
- **Proposed in conversation, and accepted by the user ("sounds good"):**
  - the 7-day floor;
  - steps as child tasks;
  - handing work to the linked session, or a new one, only after a yes;
  - the three pruning moves, with nothing deleted;
  - history driving the rhythm and the skip guard at 3.
- **Settled in this document** (the builder may refine them; marked here so the user can check
  them):
  - at most 3 look items per prompt;
  - steps one level deep;
  - a parent closes when its steps close with at least one done;
  - choice keys 1–9 and `n`;
  - the rhythm's 2, 4, 8 days;
  - at most 5 steps in a breakdown;
  - the verbs' names.
- **Settled after the builder check** (the designer's calls, each marked where it appears):
  - last movement uses a new `moved_at` and the linked session for agents' tasks only, not
    the project's activity or `updated_at`;
  - `task_blocks`, set only by moa;
  - a daily cap of 3 new look items;
  - a look item leaves that prompt's due block;
  - which tasks can be look items;
  - closing a parent drops its open steps;
  - one open coach card per task, with old ones closed as `ignored`;
  - a choice with no actions is carried to moa;
  - needs-you first in the collapsed view.

## Left to the builder

- **How the work splits into PRs.** The obvious order is:
  1. data and verbs;
  2. cards with choices;
  3. the look block and moa's instructions;
  4. the collapsed view.

  Each of these is usable on its own.
- **Whether `send` reuses the ask delivery path or the resume path,** inside the daemon.
- **The constitution's exact wording,** tuned against the user's real brain in the sandbox
  first.
- **How the look block reads,** within the facts listed in section 3.
- **Where it goes in the roadmap** relative to slice 8. That's decided with the user once the
  "first days on v1" fixes PR is done.
