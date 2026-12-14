# Layouts menu: reach every layout from a key (short design)

## Why

`Ctrl-a 1` to `4` are wired to the four presets (cockpit, focus, classic, triage). A layout
you save yourself (say `work`) is reachable only by typing `moactl layout apply work` in a
shell. Your own layouts should be one key away, like the presets.

## Goals

- One key opens a menu listing every layout: the presets, then your own, in
  `layouts.json`'s order, with the current one marked. Picking one applies it.
- Direct keys for your own layouts: `Ctrl-a 5` to `9` apply your first five, in file order.
- The main menu reaches it too.

Non-goals: editing, renaming or deleting layouts from the menu (`moactl layout` does that);
reordering; a picker popup with search (overkill for a list this short).

## Approaches

1. **A tmux menu built on the fly (picked).** `Ctrl-a L` asks the daemon, which runs
   `display-menu` on your client with the current list. The list changes at run time
   (`layouts.json` reloads live), so it can't be baked into the generated tmux config like
   the main menu.
2. A picker-style popup panel with search: more code and a new view for a list of five to
   ten names. Rejected.
3. **Number keys for your own layouts (picked, alongside 1).** `Ctrl-a 5` to `9`: no menu,
   but only the first five, and you have to know the order.

Picked: 1 and 3 together.

## Design

- **Keys.**
  - `Ctrl-a L` opens the layouts menu.
  - `Ctrl-a 5` to `9` apply your own layouts by position. Your own layouts are the
    `layouts.json` entries whose names aren't a preset's.
  - `Ctrl-a 1` to `4` don't change.
  - With no layout at that position, a toast says so: `no layout on 7: your own layouts take 5 to 9, in layouts.json's order`.
- **The menu.**
  - Title: ` layouts `.
  - Entries: the four presets, a separator, then your own (the separator is left out when
    you have none). Each entry is labelled with its name.
  - Shortcuts: `1` to `4` and `5` to `9`, the same keys as the direct `Ctrl-a` bindings.
    Entries past the ninth have no shortcut.
  - The current layout is marked with `●` before its name; the others get two spaces, so
    the names line up.
  - Picking an entry applies that layout, the same as `moactl layout apply <name>` (same
    toast).
- **Main menu.** One `Layouts…` entry, shortcut `L`, opens the layouts menu. It replaces the
  four `Layout: …` entries, which frees three rows in a menu that's capped at 24.
- **Help sheet.** Lists `L` and `5`–`9`.
- **Safety.**
  - A layout's name is one word, but it can contain characters that mean something to tmux
    (`'`, `"`, `#`, `;`, `{`, `}`). Labels and commands must quote them, so any name
    `layout.set` accepts shows and applies correctly.
  - The entry's command carries the name, not a position, so a `layouts.json` edit made
    while the menu is open can't apply a different layout than the one you clicked.
  - A name that has vanished by then gets the usual "no such layout" toast.
- **Per brain.** Definitions are shared by all brains. The current marker uses this brain's
  current layout (`layout.current`), so each brain's menu marks its own.

## Left to the builder

- How the menu's entry reaches the core: a new mailbox line carrying the name, or reusing
  the key path.
- Where the menu command is built (core effect versus a tmux helper).
- What the menu does when it's taller than the terminal. tmux won't open such a menu, and
  ten or so entries fit anything over about 14 rows.
