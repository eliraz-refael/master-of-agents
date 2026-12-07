# moa as a contact: toasts, an unread badge, and a quick chat: design

Agreed with the user on 2026-12-07. It changes how the main spec's console (V11, B-series)
reaches the user; where this is silent, the main spec holds.

## Why

The console is a stream the user is meant to watch, and nobody watches it all the time.
Some of what it says is noise: "this session needs your attention" about the session the
user is typing in. In the user's words: "eventually no one will read what it 'thinks' all
the time … seeing that it tells me that this session I'm on needs my attention worth
nothing to me."

The user's picture is WhatsApp: moa is a contact that sends you messages. A short toast
tells you when something is worth an interruption, a badge counts what you haven't read,
and you open the chat when you choose. You can also pop the chat open, write moa
something, and go back to work: "pop it up, write something to moa and forget about it for
the moment."

This goes with the layouts the user now works in: `focus` (`Ctrl-a 2`), or their own
`work` layout, which has no console at all. moa has to reach them without one.

## Goals

- moa's messages reach the user wherever they are, without a console on screen.
- Interruptions only for what needs the user now and isn't in front of them.
- Talking to moa takes one key and Esc, from any tab.
- Nothing about the session the user is looking at, in toasts or in moa's briefs.

## Non-goals

- A settings screen. The toast's length is a config value for now, and a settings screen
  comes later.
- Phone or desktop notifications outside the terminal.
- Removing or changing the console panel. The quick chat is the console view, opened
  another way.
- Changing what moa decides on a wake-up, beyond skipping the session the user is looking
  at.

## Anti-goals

- A toast for every reply. If toasts become a stream, they're the console's problem again.
- A toast that takes the keyboard. The user is typing into an agent when it arrives.

## Approaches

**The toast's surface:**

| | How | Trade-off |
|---|---|---|
| **tmux's message line** *(picked)* | `display-message` on the bottom bar, centred, for a set time. | Doesn't take keys; seen from every tab. One line only, and it covers the window list while shown. |
| A small popup in a corner | `display-popup`. | tmux popups are modal: it would take the keys the user is typing. Ruled out. |
| Drawn inside moa's panels | A line in the tree or console. | Not seen from an agent's own tab. Ruled out. |

The user saw the message line live and asked for it centred and long: 10 seconds by
default, configurable.

**The quick chat's shape:**

| | How | Trade-off |
|---|---|---|
| **Centred popup** *(picked)* | `display-popup` in the middle, like the session finder (`Ctrl-a /`). | Familiar from the finder. Covers the middle of the session while open. |
| Drawer | `display-popup` docked right, full height. | Keeps the session visible beside it. The user saw both and picked centred. |

## The design

### Messages, read and unread

- **A message is one of moa's replies:** all of a turn's `moa` text, as `/copy` defines a
  reply (PR #126). Tool lines and reports aren't messages.
- **Read:** a reply is read once the user has had moa's chat in front of them after it
  ended. That means the quick chat was open, or a console panel was on a window a user
  was looking at, in the way `tmux/focus.rs` decides what a user can see.
- moa keeps one "read up to" time per brain. Unread is the count of replies that ended
  after it.

### The badge

- **In the tree:** the tree view gets a first row for moa, `moa` with the unread count
  (`moa · 3`), drawn like a session's state. Enter or a click opens the quick chat.
- **In the status line:** `@moa_status` gains a moa count beside the per-state counts,
  shown only when it's above 0.
- The existing `⚠ moa needs you` segment stays. It means moa's agent is waiting for an
  answer (a permission request) that no console shows, which is a toast too (below).

### Toasts

- **What the user sees:** one centred line on the bottom bar of every client attached to
  this brain's moa server.
  - Its text: `⚠ moa · HEADLINE · Ctrl-a i`.
  - It shows for `ui.toast_seconds` seconds, then the bar comes back.
  - It never takes a key.
  - The user's demo:
    ```
    #[align=centre]#[fg=#ebcb8b,bold]⚠ moa#[nobold,fg=#eceff4] · Kite is waiting on you: pick the launch price · #[fg=#88c0d0]Ctrl-a i
    ```
- **What toasts, and only this:**
  1. A session starts waiting on the user (`Waiting`) or asks a question (`Question`).
  2. moa makes a decision card (`moactl suggest`, with or without choices).
  3. *(Folded into 2.)* When an agent's ask needs the user to decide, moa makes a card,
     and the card toasts. The constitution's "Partners" section says so. No code reads
     moa's free text for it. *(My call: a card is the one signal code can see.)*
  4. moa's agent waits for a permission answer that no console shows (today's
     `⚠ moa needs you`).
  5. moa finishes a reply to something the user sent from the quick chat while the chat
     is closed. They asked and moved on, so the answer deserves a nudge. *(My call; the
     user agreed to the list without this one being singled out.)*
- **No toast, only the badge:** everything else moa says. That includes wake-up briefs,
  the day's opening, and notes on what it recorded.
- **Never:**
  - Anything about the session the user is looking at: the session in a pane a user can
    see, by `focus.rs`'s rule.
  - moa's own messages (items 2, 4 and 5) while a console a user can see is on screen,
    either the quick chat or the cockpit's console. That's the same visibility rule as
    "read". Item 4's "no console shows" becomes "no console a user can see", for the
    toast and for the `⚠ moa needs you` segment alike. *(My call.)*
  - A visible tree does **not** hold back session toasts (item 1). The user now works with
    the tree always on screen, and the tree is in the corner of their eye; it doesn't
    interrupt them. *(My call.)*
- **Headline:** short enough for one line at the client's width.
  - Item 1: the session's title and its state's words (`Kite is waiting on you`).
  - Items 2 and 3: the card's or answer's first line.
  - Item 4: `moa needs your answer`.
  - Item 5: `moa answered: FIRST LINE`.
  - Cut to fit with `…`.
- **Several at once:** a new toast replaces the one showing. Toasts that are due within a
  second of each other are merged into one, `3 things need you`, so a burst shows once.
- **Config:** `[ui] toast_seconds = 10` in `moa.toml`. `0` turns toasts off. The badge
  stays either way.

### The quick chat

- **`Ctrl-a i`** ("inbox") opens the console view in a centred popup over the tab you're
  on, about 70% by 70%. It uses the same popup path as `Ctrl-a /` (`moa panel console
  --once`). It's listed in help and the full menu. (`Ctrl-a m` was the first idea, but it's
  taken by "Back to moa".)
- **A "needs you" strip at its top** (the user's pick, over a per-toast jump key or a chat
  line per state change):
  - It lists the sessions waiting on the user or asking a question, most urgent first, by
    `DisplayState` order.
  - Each one is a button that jumps to the session, as the tree's Enter does.
  - It holds at most 5, plus `N more` when there are others.
  - With none, the strip isn't drawn.
  - It's shown only in the popup. The cockpit's console has the tree beside it.
  - So a session toast's `Ctrl-a i` leads straight to the session.
- Below the strip: the same thread and feed as the cockpit's console. Typing and Enter
  send as there.
- **Esc closes it, always, even while moa is thinking.** In the cockpit's console, Esc
  while moa thinks cancels its turn. In the popup that would cancel the message the user
  just sent with "type, Enter, Esc". So in the popup:
  - with a draft, the first Esc clears it;
  - otherwise, Esc closes the popup;
  - an open permission request or a focused card button doesn't change this: they wait
    in the feed.
- **`/stop`** is a new console command that cancels moa's turn, in the popup and the
  console alike. It's the popup's way to cancel. *(My call.)*
- Opening it marks everything read.
- **Write and forget:** type, Enter, Esc. The answer comes back as item 5's toast and a
  badge.
- The tree's moa row and a toast's key both open this popup.

### Less noise in moa's own words

- moa's wake-up prompt names the session or sessions the user is looking at.
- The constitution says to leave those out of the reply.
- Their reports are consumed as usual: the user watched that session.
- **A wake-up whose reports are all about visible sessions still runs**, so moa keeps
  tasks true. Its reply doesn't count toward unread, and the constitution asks for no
  reply text then. *(My call.)*
- The day's opening is unchanged.

## Constraints

- Public MIT repo: no machine or account specifics.
- tmux 3.4 or later is the floor (`display-message -d`, `#[align=centre]`, `display-popup`).
- Toasts go to this brain's server only, never another brain's.
- Tests never run a real tmux against the user's server. They check the tmux commands moa
  emits, as today's status and keymap tests do.

## Left to the builder

- How "a console a user can see" is computed from `focus.rs`'s visible panes, and where
  "read up to" is stored (a `meta` key fits).
- Where toasts are decided: one place, from state changes, the way `tmux/status.rs`
  decides the status line.
- The tree's moa row: its exact look, as long as it shows the count and opens the chat.
- How the headline is cut to the client's width.
- Centring: the user ran the demo with `#[align=centre]`, but whether tmux honours it on
  the message line is unconfirmed. If it doesn't, pad the text to the client's width.
