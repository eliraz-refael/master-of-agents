# A new session in a new worktree, from one key (design)

Agreed in conversation on 2026-12-16. It builds on the main spec's worktree model
(`2026-11-15-moa-rust-design.md` §6.17, call C23) and the backlog's "Worktrees" entry
(`docs/backlog.md`). The worktree manager (one list, sizes, clean-up) is a separate design
that follows this one.

## Why

You're working in a session on a project and a second thing comes up. You want it started in
its own worktree of that project, without disturbing the session you're in. Sometimes the
second thing belongs to a different project.

Today the only way is `n`: type a folder, then a title. That is slow, a typo sends the
session to the wrong place, and it never creates a worktree. So worktrees get made by hand,
or the second thing gets done in the first session's checkout.

## Goals

- **One key, from where you are,** opens a small popup. You type one short name and press
  Enter. moa creates the worktree and opens a new session in it.
- **The project is chosen, never spelled.** It starts as the project of the session you're
  in. To use another, you search for it by a few letters.
- **The session you were in isn't touched:** not its files, not its branch, not its tab.
- **moa records every worktree it creates** (which project, which session, when, from what),
  so the manager has its facts from the first day.

## Not in this piece

- **The manager:** listing worktrees, sizes, active/idle/abandoned, removing them, the daily
  sweep, `git worktree lock`. Nothing here ever removes a worktree.
- **Worktrees moa didn't create** (yours, Claude Code's own). They aren't recorded here; the
  manager's list is where they show up.
- **Copying untracked files into the new worktree** (`.env`, installed dependencies). A new
  worktree holds only what git tracks. See "My calls".
- **A first prompt** typed in the popup. The session opens empty, as `n`'s does.
- **Choosing the starting branch in the popup.** It is always the project's main branch.

## Must never happen

- moa overwrites or reuses an existing branch or folder. A name that's taken is refused.
- moa changes anything in the session you were in, or in any other checkout: no checkout,
  no stash, no pull. Fetching only updates what git knows about the remote.
- moa creates a worktree and then can't say where it is. If a later step fails, the worktree
  stays, it is recorded, and moa says where it is and what failed.
- moa deletes anything to "tidy up" after a failure.

## What you see

```
(in an agent tab on master-of-agents)

Ctrl-a w
┌ new worktree ──────────────────────────────────────┐
│ project: master-of-agents            Tab: change    │
│ name:    toast-width▏                               │
│                                                     │
│ branch toast-width, from origin/main                │
│ ~/private/master-of-agents/.claude/worktrees/toast-width │
└─────────────────────────────────────────────────────┘
⏎ create · Tab project · Esc cancel
```

- **Same project:** key, name, Enter.
- **Another project:** key, Tab, a few letters, Enter, name, Enter. The project line becomes a
  search over a list, matched as the session picker matches.

  ```
  │ project: harb▏                                      │
  │   harbor-mobile        ~/work/harbor-mobile         │
  │   harbor-api           ~/work/harbor-api            │
  ```
- **From the tree or the projects view:** the same key on a project's row, or on a session's
  row, opens the popup with that row's project filled in.
- **Outside any project** (the console, a terminal tab somewhere else): the popup opens with
  the project line empty and the search ready.
- The two lines under the name show what will be created, and change as you type.
- While moa works the popup says so (`fetching origin…`, `creating…`). It closes when the new
  session's tab is up, and that tab comes to the screen, as after `n`.
- A refusal (a name that's taken, a folder that isn't a git repository, a fetch that failed
  in a way that matters) shows in the popup's last line and the popup stays open, so you can
  fix the name and press Enter again.

## Design

### The name

- One name does three jobs: the branch, the worktree's folder and the session's title.
- **Branch:** exactly what you typed. `/` is allowed, so `v1/toast-width` works.
- **Folder:** `<repository>/.claude/worktrees/<name>`, with each `/` in the name written `-`
  (`v1/toast-width` → `.claude/worktrees/v1-toast-width`).
- **Title:** what you typed.
- A space typed in the name is written `-`. Other characters git refuses in a branch name
  are refused as you type, with the reason in the last line.
- **Taken** means: a local branch of that name exists, or a remote branch of that name exists
  on `origin`, or the folder exists. Each is refused with which one it was.

### The project list

- First: the brain's projects that have a folder, the most recently active first.
- Then: every other git repository under the brain's folders (`moa.toml`'s `folders`) that
  isn't already one of those projects. These are found when the popup opens.
- A project whose folder isn't inside a git repository is listed greyed, and picking it says
  why it can't be used.
- **Picking a repository that isn't a project yet makes it one,** as `moactl project add`
  would, named after its folder. The new session then has a project like any other.

### Where the new branch starts

- The remote's default branch (`origin/main` here), fetched first so it is current.
- If the fetch fails or takes longer than a few seconds, moa uses what it already has of that
  branch and says so in its notice (`from origin/main as of 3 days ago: fetch failed`).
- A repository with no `origin`: the main checkout's current branch.

### Where the worktree lives

- Under the repository's main checkout: `<repository>/.claude/worktrees/<name>`. This is
  true even when the session you were in is itself in a worktree: the new one is its sibling,
  never nested inside it.
- moa makes sure git ignores `.claude/worktrees/` there. If the repository doesn't already
  ignore it, moa adds it to the repository's local exclude file (`.git/info/exclude`), which
  is never committed. moa doesn't edit `.gitignore`.
- If the project's folder is a subfolder of its repository (a package in a monorepo), the
  session opens in the same subfolder of the worktree.

### The new session

- It belongs to the project you picked. This is set from the pick, not worked out from the
  folder.
- It opens under the account `n` would use for that project, with the same account and brain
  rules.
- **Everything that can refuse is checked before anything is created:** the name, the
  account and brain rules, that the folder is a git repository, that moa's terminal is up.

### The record

One row per worktree moa creates, in a new table:

- its folder, its repository's main checkout, its branch;
- what it started from: the branch name and the commit;
- who asked: you (from the key or a view) or an agent (through `moactl`);
- its project, and the session opened in it;
- when it was created.

The spec calls this table `workspaces`. The manager design adds what it needs to it (lock
state, the last clean check, when it ended).

### Other ways in

- **Main menu:** one `New worktree session…` entry.
- **Help:** the key is listed.
- **`moactl worktree new <project> <name>`:** the same thing without the popup, so moa's own
  agent and scripts can do it. It prints the folder and the session.

## Approaches

**Who creates the worktree**
- **moa creates it, then opens an ordinary session in it (picked).** Works for any agent
  (Claude or Codex); moa decides the branch and its starting point; moa has the record the
  manager needs. Costs the git calls and their failure cases.
- Let Claude Code create it with its own worktree option. Least code, but only Claude
  sessions get it, the branch name and starting point are Claude's, and moa learns of the
  worktree second-hand.

**Where the worktree lives**
- **Inside the repository, under `.claude/worktrees/` (picked).** moa decides a session's
  brain and account by which folder contains it, so nothing new is needed there. It's also
  where the user's worktrees already are.
- Next to the repository (`master-of-agents--toast-width`). Cleaner on disk, but the folder
  may fall outside the brain's folders or an account's allowed folders.
- One central moa folder. Easy for the manager to list; same problem, and worse for accounts
  limited to certain folders.

**The popup**
- **A small new moa view that reuses the picker's matching (picked).**
- A tmux menu plus a status-line prompt. Cheaper, but a menu can't search as you type, and
  the status line mangles `#`, `%` and `,`.

**Finding repositories**
- **Look through the brain's folders when the popup opens (picked).** Nothing to keep fresh.
- A list kept up to date in the background. Instant, but it's machinery for something used a
  few times a day.

## My calls (for the user to check)

- **A new worktree has no untracked files.** No `.env`, no installed dependencies. For
  projects that need them the new session starts with a setup step. Copying a chosen list of
  files per project is a likely follow-up; it isn't in this piece.
- **A repository you pick that isn't a project becomes one.** The alternative is a session
  with no project, which the tree shows apart from everything else.
- **The branch is exactly the name you typed,** with no prefix added. A per-project prefix
  (such as `v1/`) could be a setting later; typing it works today.
- **A remote branch of the same name counts as taken,** so a new worktree never quietly
  shadows a branch someone pushed.
- **A slow or failed fetch doesn't block you:** moa starts from what it has and says how old
  that is.
- **Repositories are looked for three folders deep** under each of the brain's folders, not
  inside hidden folders, `node_modules` or another repository.
- **`moactl worktree new` is included,** since the popup needs the same operation anyway.
- **The key** is `Ctrl-a w` if it's free, and `w` in the tree and projects views if it's
  free there. A key that's already taken is never reused; the plan picks.

## Left to the plan

- **How the popup learns where the key was pressed.** A popup opened straight from tmux's
  config knows nothing about the pane it was opened over. Known routes: the key goes through
  the daemon, which works out the session's project as `Ctrl-a $` does and opens the popup
  (this needs `display-popup` on the command allow-list, with a shape check as strict as
  `display-menu`'s); or the popup starts in the pane's current folder (`display-popup -d`
  expands formats) and reports it.
- **How git is run.** The core does no I/O of its own, and nothing in moa calls git today. It
  needs a new effect whose result comes back as an input, as the conversations scan does.
  Whether that runs the `git` program or uses `gix` (which the main spec names) is the
  plan's to settle; the `git` program is the default unless `gix` covers worktree creation.
- **Where the repository search runs** (the daemon or the popup's own process), and how the
  brain's folders reach it.
- **The schema migration** (a new additive file) and the table's exact columns.
- **The popup's size and its layout at narrow widths.**
- **What `moactl worktree new` prints,** and how a project is named on its command line.
- **Tests:** a temporary real git repository for the git effect (no test makes one today), a
  core test for the whole operation with git faked, and a real-tmux test that opens the
  popup, types a name and sees the session's tab, on tmux 3.4 and 3.8.

## As built (2026-12-17)

What changed between this design and the code, and why. The plan
(`docs/superpowers/plans/2026-12-16-moa-worktree-sessions.md`) lists its own differences;
these came up while building.

- **The key** is `Ctrl-a w`; `w` in the tree and projects views; "New worktree session…" in
  the main menu; `moactl worktree new <project|folder> <name> [--bg] [--json]`.
- **The preview says `from the main branch`,** not `from origin/main`: the popup runs no
  git. The answer after creation names the real start.
- **A name can be at most 250 bytes.** Git creates the branch before the folder, so a name
  too long for a folder would leave a branch behind.
- **After `git worktree add` fails or times out, moa looks at what exists.** A failing or
  slow post-checkout hook still gives the worktree and its session, and the answer adds
  `· but git said: …` or `· but git took too long and was stopped`. A branch git left
  behind is named in the answer. Nothing is deleted.
- **The popup stays open when the answer has something to tell** (the fetch failed, or git
  complained) until Enter. With nothing to tell, it closes when the tab is up.
- **Asking from inside a worktree keeps the project,** also for a project that is a
  subfolder of its repository and for worktrees moa didn't create: a folder under
  `<repository>/.claude/worktrees/<name>/` is read as the same folder in the main checkout.
- **The checks before git look at the folder the session will open in,** not only the
  folder asked from.
- **moa won't ask git while it can't save,** and if saving stops while git runs, the answer
  says the worktree is there and isn't recorded.
- **An upgrade waits for a git job that is running.** A crash during those seconds can
  still leave a worktree with no record; the manager will show it as found.
- **The account is chosen before git runs,** the first that `open` would take for the new
  worktree's folder: the asking session's, the account of the project's most recent
  session whose account can open there, the brain's `open_account`, then, when the brain
  sets no `open_account`, the only account `open` would take there (with two or more moa
  doesn't guess and refuses as `open` does; an `open_account` `open` refuses is refused the
  same). A candidate `open` would refuse is passed over. The session opens under that
  account after git, whatever the config says by then.
- **A name used again** (after its worktree and branch were removed with git) replaces the
  old record.

Known limits:

- Two failed fetches in a row answer `never fetched`: a failed fetch clears git's record of
  the last good one.
- A submodule, or a repository made with `--separate-git-dir`, is refused as a bare
  repository.
- A worktree outside `.claude/worktrees` that sits inside another repository's folder gets
  its checks against the enclosing repository.

### Choosing the account (2026-12-17)

You asked to be able to choose the account you work with when the popup opens a worktree.

- **An `account` line** sits between `project` and `name` and shows the account moa would
  pick by the rule above, so the default costs no keypress. The hint gains `⇧tab account`
  between `tab project` and `esc cancel`.
- **Shift-Tab steps through** the accounts `open` would take in that folder, wrapping
  around. The line and the hint show only when there are two or more. With none or one,
  there is no line, Shift-Tab does nothing and Enter behaves as before.
- **The order** is the rule's pick first, then the others in the config's order. When the
  rule picks none (two accounts, no `open_account`, no session to go by) the line says
  `none yet: ⇧tab picks one`, Enter sends no account (the refusal is `open`'s, as before)
  until you step to one.
- **Changing the project resets the choice** to the new folder's pick; a pick made for
  another folder is never carried over. Until moa has answered for the folder shown, the
  popup shows no line and sends no account.
- **A chosen account is used as chosen.** If `open` can't use it in that folder, moa says
  so before git runs, in `open`'s own words, and nothing is made.
- **`moactl worktree new <project|folder> <name> [--account NAME] [--bg]`** does the same
  from a command line, e.g. `moactl worktree new harbor-api fix-login --account acct-b`.
- The popup learns the pick and the list from moa (`worktree.accounts`, a read-only
  request for a folder), so the rule and `open`'s checks stay in one place.
