# Every conversation, findable: design

Agreed with the user on 2026-12-07. It adds to the main spec's picker (S7) and resume
(C11, R13). Where this is silent, the spec holds.

## Why

moa is the brain that manages agents and conversations. Today it only knows the
conversations it started or adopted. Every other Claude conversation on the machine, on
any of the user's accounts, is invisible to it. To get one back, the user has to remember
its id and folder, and which account it ran on. The user wants a `/resume`-like way to
find any conversation and bring it back into moa, by picking it or by asking moa in words.

## Scope

- **In:** Claude conversations, every account this brain's config lists.
- **Later:** Codex conversations (moa can't launch or resume Codex yet; that's its own
  project). Importing herdr's tabs (`moactl import-herdr`): it waits until the user's work
  brain is set up, since their work conversations still live in herdr.

## Approaches

| | How | Trade-off |
|---|---|---|
| **A. An index plus the picker** *(picked)* | moa keeps a small index of every conversation; the picker lists them under the sessions; a CLI verb searches it. | One place to look, by keys or by words. moa has to scan the stores, cheaply. |
| B. Resume by id only | `moactl resume ID` for a conversation moa never saw. | No browsing; the user still has to know the id. |
| C. Import everything as sessions | Make a sleeping session for every conversation. | Floods the tree with hundreds of rows nobody asked for. |

## The design

**Which conversations a brain sees.** Only those of the Claude accounts in its own config,
and only in folders an account may use (its `only` list). A private brain never lists work
conversations, and the other way round. Conversations in temporary folders (`/tmp`,
`/private/tmp`, `/var/folders`, `/private/var/folders`) are hidden: on this machine most of them are moa's own test
runs and scratch areas. The hidden folders are a setting, `[conversations] hide`, with
those four as its default.

**The index.** For each `<store>/projects/<slot>/<id>.jsonl`, moa keeps:
- the conversation id and the account;
- the folder, from the transcript's `cwd` (a slot name doesn't turn back into a path
  reliably);
- when it was last used (the file's modified time);
- a title: the user's `/rename` name (`customTitle`), else Claude's own (`ai-title`), else
  the first thing the user typed, cut to one line.

moa reads only the start and the end of a file (the folder and the first prompt sit at the
start, the latest titles at the end), and some transcripts are over 100 MB. A file whose size and modified time haven't changed isn't
read again. A file moa can't make sense of is left out, never a failure. The index is
refreshed when the daemon starts and every 30 seconds after: a pass over unchanged files is
only a directory listing, so the picker is never more than half a minute behind.

**In the picker (`Ctrl-a n`).**
- The list as it is today stays first: live sessions, terminals, the rest.
- Under it, an **older conversations** section, newest first: title, folder, account and
  age. Typing matches these too.
- A conversation moa already has a session for shows only as that session, never twice.
- **Enter** on an older conversation makes a session for it, named after its title, on its
  own account, and resumes it in its own folder through the existing resume path. If the
  resume is refused, the picker says why, as it does for any resume.

**In words.** `moactl conversations [WORDS]` lists the index, newest first, filtered by the
words (each must appear in the title or the folder). moa's own brain is told it can run it,
so "bring back the scraper login conversation" works: moa finds it and resumes it.

## Left to the builder

- Where the index lives (the store or the daemon's memory), and its exact refresh plumbing.
- How many older conversations the picker lists (the picker's existing row cap applies).
- The `moactl conversations` output format, as long as each line carries the id, title,
  folder, account and age.
- How the session for a picked conversation is named when two titles collide (the existing
  naming rules apply).
