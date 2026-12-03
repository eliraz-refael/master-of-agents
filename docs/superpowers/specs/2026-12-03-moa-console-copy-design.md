# Copying text from moa's console: design

Agreed with the user on 2026-12-03. It adds to the main spec's console (V11, B-series). Where
this is silent, the spec holds.

## Why

The user can't copy what moa writes. The console asks for every mouse event, drags
included, so it can take clicks, hover and the wheel. So neither the terminal nor tmux ever
sees a drag. The spec's "hold Shift to select text" works in some terminals, but it selects
the whole screen, pane borders and wrap breaks included.

## Approaches

| | How | Trade-off |
|---|---|---|
| **A. Drag to select in the console** *(picked)* | The console draws its own selection and copies on release. | Feels like any app; clicks, hover and the wheel keep working. The panel needs drag and release events it doesn't get today. |
| **B. `/copy`** *(picked, alongside A)* | Copies moa's last reply, or the Nth from last. | Works from the keyboard and copies the reply's exact text. Can't copy part of a reply. |
| C. Give drags back to tmux | Ask for clicks only, so tmux's own copy mode selects. | The console loses the wheel and hover, and switching modes is fragile. Ruled out. |

The user's words: "A plus B is nice".

## The design

**Drag to select (A):**
- A left press on a console body row that isn't a button starts a selection there. Dragging
  extends it, row by row, to the row under the pointer, within the rows on screen.
- The selected rows are drawn marked, the same way a selected list row is.
- **On release,** the selection's text is copied, and the footer says `copied N lines`. The
  marking stays until the next click, key or scroll.
- A press and release on the same row, with no drag, copies nothing. That is a plain click,
  as today.
- **The text copied** is the rows as drawn:
  - the pane frame is left out, since only the body is selectable;
  - a row made only of buttons is left out;
  - a wrapped row (`more`) joins the row above it with one space;
  - other rows join with a newline;
  - trailing spaces are trimmed.
- A press on a button still presses it, as today.

**`/copy` (B):**
- `/copy` copies moa's last reply, `/copy N` the Nth from last, as its raw text (the
  Markdown as moa wrote it).
- The footer says `copied moa's reply (N lines)`.
- With no reply, or no Nth one, it copies nothing and says `no reply to copy`.
- It runs in the panel, and never reaches the daemon. It's listed in `/help` and the palette.
  A `/copy` that reaches the daemon anyway, for example from a button, gets the answer
  `/copy runs in the console`.

**Where the text goes (both):**
- `tmux load-buffer -w -`, run from the panel. It inherits `$TMUX`, so it reaches the panel's
  own server. The text lands in tmux's paste buffer, and tmux sends it on to the system
  clipboard (OSC 52).
- On macOS, `pbcopy` as well, so `Cmd-V` works even in a terminal that ignores OSC 52.
- **If both fail,** the footer says `couldn't copy: REASON`. The copy never blocks the panel.

**Mouse events:**
- `mouse_of` gains `Mouse::Drag { x, y }` (a left drag) and `Mouse::Release { x, y }` (a
  left release). Plain motion stays `Move`.
- Views other than the console treat `Drag` as `Move` and ignore `Release`, so nothing
  changes there.

## Non-goals

- Selecting part of a row: rows are the unit.
- Scrolling while dragging past the edge.
- Copying in the other panels.
- A key binding for copy.

## Left to the builder

- How the selection is held in `ConsoleUi`.
- How the clipboard runner is split out so it can be tested without spawning tmux.
