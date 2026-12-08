# The tree shows which session is on screen: design

Agreed with the user on 2026-12-08. It adds to the main spec's tree view. Where this is
silent, the spec holds.

## Why

In a layout with the tree beside the agent spot (the user's own `work` layout, or `focus`),
the tree's only highlight is its cursor. Walk the cursor to look around, leave the tree, and
the highlighted session is not the one in the spot. The user can't tell which session they
are looking at.

## Approaches

| | How | Trade-off |
|---|---|---|
| **A. Mark the session on screen, and put the cursor back on leaving** *(picked)* | A bar marks the spot's session; when the tree loses focus, its cursor returns to it. | Browsing stays free, and the highlight is never stale once you leave. |
| B. The cursor drives the spot | Every cursor move swaps the spot. | Each arrow key swaps a tmux pane: slow, jumpy, and looking around changes what you see. |

The user's words: "yes on the tree".

## The design

- **The marker.** In the tree, the row of the session in the spot of the tree's own cockpit
  window gets a bar `▌` in the first column, in the accent colour. It is there whatever the
  cursor does. A session inside a collapsed group marks the group's row instead.
- **Back on leaving.** When the tree loses focus (the user moves to another pane), its
  cursor moves to the marked row. With no session in the spot, the cursor stays where it is.
- **Which spot.** The spot of the window the tree panel is in. A tree in a window with no
  spot marks nothing.
- The core already knows each pane's `@moa_view` and session; it tells each panel the
  session in its window's spot, and says it again when the spot changes.
