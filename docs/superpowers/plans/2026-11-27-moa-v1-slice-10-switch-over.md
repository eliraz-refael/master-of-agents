# moa v1 slice 10: the switch-over kit

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Everything needed to move the user's real home from the spike to v1 without
stopping an agent, and to move back. The spike gets small forwarders (the hook, both `moactl`s, and
the launcher) that do nothing until a flag file exists. v1 gets `moa switch --dry-run`, `moa switch` (spec §9's nine
steps), `moa switch back`, and `moa hook claude --from-spike`. The real home opens to v1 once
the flag exists. A rehearsal runs the spike's real code in a sandbox, switches, switches
back, three times over. The real switch is the user's own step, at the end.

**Architecture:**
- **The flag is the switch.** `~/.local/state/moa/v1-live` holds one line: the stable path
  of the v1 `moa`. While it exists, the spike's hook, `moactl` and launcher exec v1. v1 uses the real
  home only while it exists (L8). `moa switch` writes it at step 3, and `moa switch back`
  removes it.
- **One new module, `crates/moa/src/switch/`,** owns the dry run, the nine steps and the way
  back. It reuses what exists: adopt's import, the store's export, `moa service`, the client,
  and the daemon's own adoption of a live server (reconcile verifies `spike_panes`, P18).
- **moa.toml comes from the spike's own config:** its DBs' account strings, the accounts'
  `settings.json` hooks and env, and the `<brain>.env` files. It's shown and confirmed
  before anything changes.
- **The rehearsal copies the spike into a /tmp root** and runs it there with fake agents.
  The spike's `-L moa` and the sandboxed v1 meet on one socket, because a sandbox's servers
  now have the real names under the sandbox's own folder (L9).

```
 preflight (nothing changes): spike found, accounts resolved, moa.toml confirmed, no flag
 1 backups ─► 2 quiesce check ─► 3 moa.toml + flag ─► 4 stop spike console ─► 5 import
 ─► 6 clean spike tmux, service install, daemons up (drain spool, adopt, reconcile)
 ─► 7 layout apply, end spike panels ─► 8 today's thread ─► 9 verify
 switch back: stop daemons ─► back up + set aside frozen DBs ─► export ─► remove flag
 ─► agents out of the cockpit, v1 panels gone ─► spike conf + spike layout apply
```

**Tech Stack:** Rust, the existing crates. No new crates: `toml` (already a workspace
dependency, used by `moa-core`) is added to the `moa` crate to write `moa.toml`. The
rehearsal and the forwarder tests need `bash`, `python3`, `sqlite3` and `jq`, as the spike
does. CI and the flake's check inputs get them (not Rust dependencies).

**Spec:** `docs/superpowers/specs/2026-11-15-moa-rust-design.md` §9 (C25, C5), §11.8 (the
rehearsal), §6.5 (C27 locations), §6.6 (servers), §6.7 (the hook binary), §6.9 (brain
config), §6.1 (launches). Roadmap: "Slice 10: switch-over kit" (line 900), slice 8's items 9
and 10 (line 849), Review Focus 6, P8, P9, P17, P18, P19. Builds on slices 0–7 and 9 (#33–#104).

## Builds on (names to use)

- **Offline tools:** `adopt::{adopt, export, refuse_running, brain_db_of, make_brain_dir,
  claim, remove_brain, zone, accounts}` (`crates/moa/src/adopt.rs`); `import_spike`,
  `ImportEnv`, `IdSource::Derived`, `ImportReport{tables, notes, accounts, setup_skipped}`,
  `recorded_zone`, `export_spike`, `ExportEnv`, `ExportError::Exists` (it already refuses a
  leftover `-wal`/`-shm`), `ASK_SWITCHED_REPLY`, `vacuum_into`, `sidecars`,
  `file_name_of` (`moa-store`); `AccountMap::{new, with, resolve, store_for, parse_flag,
  from_config}`.
- **Paths:** `Paths::{from_env, from_vars, with_root, check_v1_allowed, real_home_ok,
  is_sandboxed, socket, short_socket, tmux_socket, state_dir, run_dir, log_dir, db,
  brain_dir, config_dir, config_file}`, `PathsError::NotSwitchedOver`, `TmuxSocket::{Name,
  Path}`, `ensure_private_dir`, `which` (`crates/moa-platform/src/paths.rs`).
- **Service:** `service::{install, uninstall, stable_exe, launchd_plist, systemd_unit,
  systemd_quote, install_steps, install_plan, uninstall_steps, run_steps}`
  (`crates/moa-platform/src/service.rs`), `crates/moa/src/service.rs`.
- **Client and daemon:** `ClientOptions`, `Client::{connect, call, status, shutdown}`,
  `wait_for_exit`, `daemon_env`, `own_exe` (`moa-client`); `Op::{TmuxEnsure, LayoutApply,
  SessionLs}`; `panel_launch`, `tmux_link`, `write_session_plugin`, `load_config`
  (`moa-daemon/src/run.rs`); the T21 gate at `run.rs:~352`.
- **Hook:** `hook::{run, hook_claude, pick_brain, send}`, `HookEnv`, `spool::append`
  (`crates/moa/src/hook.rs`); the daemon's `hooks::resolve` drops an event whose
  `env.brain` isn't its own, and maps one with no `MOA_SESSION` by conversation id.
- **Front door:** `front::{open, paths, pick_brain, elsewhere, kill_server, create,
  front_env, nesting}`, `NOT_SWITCHED_OVER`; `conf::tmux_conf` (`moa-tmux/src/conf.rs`).
- **Core:** `ops::projects::{add, project_for}`, `Deps.canonical`, `Input::Startup`,
  `reconcile` (P18's `spike_panes`, `on_this_server`), `Scene`/`Role::Other` (a spike panel
  in the cockpit is `Other` and goes home).
- **Tests:** `TempBrain::{new, env, paths, tmux}`, `Sandbox`, `Terminal`, `wait_for`,
  `SpikeFixture::{write, brain}`, `Scenario::Typical`, `SpikeBrain::tokens`, `fake-claude`
  (`FakeStep`, `write_script`, `fake_claude_named_claude`), `stub_acp`; e2e helpers in
  `crates/moa/tests/common/mod.rs` (`install_copy`, `run_exe`, `ls_row`, `status_json`);
  the round-trip comparison in `crates/moa-store/tests/common/mod.rs`
  (`assert_round_trip_with`, `TimeMode`).

## Calls for you to check

The most important come first. Each is a decision the spec and roadmap left open.

1. **v1 opens the real home only while the flag exists (L8),** not unconditionally. Before
   the switch and after a switch back, a stray `cargo run -p moa` still can't start a v1
   daemon on the live spike server. The test tripwire (call 22) goes with it. *Confirmed by
   the user.*
2. **The flag holds the v1 `moa`'s path (L2).** Forwarders exec that path, plus its sibling
   `moactl` link, never `moa`/`moactl` by name. Before v1 is on PATH those names are the
   spike's own scripts, so `moactl` would exec itself.
3. **track.sh forwards after the spike's own brain routing (L1)** and passes `MOA_DB=$db`.
   The spike's tested account routing picks the brain, as before. Its `sqlite3` reads stay,
   but only for accounts with limits.
4. **The plugin's `bin/moactl` isn't edited (L1).** It ends by exec'ing
   `moa-proto/moactl`, which forwards. A test pins the whole path.
5. **Flag set but v1 missing (L1):** the hook exits 0 and the event is lost. `moactl` and
   the launcher print one line and exit 1. None of them falls back to writing the frozen
   spike DB. *Confirmed by the user.*
6. **The spike's launcher `moa-proto/moa` forwards too (L1),** a fourth block in p1. The spec
   names three files. Without it, a `moa` run after a reboot would build the spike's
   cockpit again on the frozen DBs. With the flag, it execs the flag's v1 `moa` with the
   same arguments. With the flag but no v1, it says call 5's line and exits 1. *Confirmed by
   the user.*
7. **`--from-spike` replaces the spike's `MOA_BRAIN` (L3)** with the brain whose `spike_db`
   matches `MOA_DB`. The spike's `MOA_BRAIN` names the brain that started the session, not
   the one that tracks it. With no match, the hook routes as usual, ignoring `MOA_BRAIN`.
8. **moa.toml is written at step 3, with the flag (L6),** not at step 5. That way a hook
   forwarded between steps 3 and 6 spools to the right brain.
9. **Accounts (L4):**
   - They come from the spike DBs' `sessions.account` strings, plus every `~/.claude*`
     store with a `# moa-spike` hook.
   - Stores are found by `AccountMap::resolve`. Limits come from `settings.json`'s
     `env.MOA_ACCOUNT_BRAIN/EXCEPT_UNDER/ONLY_UNDER`.
   - `launcher` is the absolute `which(<name>)` when that exists.
   - `--account NAME=STORE` overrides. An unresolved account refuses the switch.
10. **Confirmation (L4):**
   - On a terminal, `moa switch` prints the moa.toml it will write and asks `[y/N]`. It
     shows names, since the switch only runs in your own terminal.
   - Without a terminal, it needs `--yes`.
   - The dry run prints accounts as `account #n` unless you pass `--names`.
11. **Brain folders (L4):** the default brain's are the union of the accounts' `except`
    folders, the spike's private roots. The others have none. `--folders B=DIR[:DIR]`
    overrides.
12. **A `<brain>.env` without `MOA_ACCOUNT` refuses that brain (L4)**, with a
    `--moa-account B=NAME` hint. The spike's hard-coded fallback account isn't copied.
13. **Step 2 checks once and refuses; it never waits or writes (L6).**
    - **The checks:** any ask in flight (pending, sent or received) in a spike DB, or a
      console pane showing `moa is thinking`.
    - **What it says:** `try again when it's done`, and nothing has changed.
    - **Why it doesn't fail the asks:** the spec says to fail them, but that would write
      the spike DB, and a waiting spike `moactl ask` would go on writing the frozen DB.
      The import still closes any leftover as failed (P19).
14. **Undo (L6):** steps 1–5 undo themselves. Steps 6, 7 and 9 stop and say `moa switch
    back`. Step 8 falls back to a new thread and goes on.
15. **Step 6 cleans the spike's tmux setup (L6)** before the daemons start:
    - its three `@moa_wake` hooks;
    - the whole `moa` key table;
    - root and prefix keys whose command names the spike folder.
16. **Step 7 (L6)** asks the daemon for `layout apply`, then ends the spike panel panes it
    recorded at step 1. It matches them by pane id, still tagged `@moa_panel`, and bound to
    no session.
17. **Step 8 starts no adapter (L6).** It says whether today's imported thread resumes at
    moa's next turn, from the `moa_threads` row and `moa_account`.
18. **Step 9 (L6):**
    - **Checked automatically:** pane ids and pids against the step-1 snapshot, the
      sessions in `ls` against the import report, and `tmux.ensure`'s ping through the
      mailbox, which stands in for a test key.
    - **Left to you:** "the next agent turn updates its state" is printed for you to
      watch. The rehearsal checks it.
19. **The default brain's scope file is copied, not moved (L6),** to
    `~/.config/moa/default.md`, so the spike keeps its copy for the way back.
20. **A second switch after a switch back (L6)** moves the old v1 DB to
    `backups/pre-switch-<stamp>.db`, and moa.toml to `moa.toml.bak-<stamp>`. Ids are
    derived (P17), so sessions keep theirs.
21. **Switch back (L7)** runs these steps in order, each skipped if already done, so a
    second run picks up where the first stopped:
    1. shut down and uninstall the daemons;
    2. `VACUUM INTO` each frozen DB, then rename it and its sidecars to
       `<db>.frozen-<stamp>`;
    3. export v1 back to the spike's paths;
    4. remove the flag;
    5. break agents out of the cockpit, then kill v1 panels and `_moa`;
    6. source the spike's tmux.conf, and run the spike's `moactl layout apply` for each
       brain. The spike's launcher doesn't rebuild an existing session.
22. **A tripwire for tests (L8):** under nextest (`NEXTEST=1`), `Paths::from_env` refuses a
    home that isn't under `/tmp`. Once the gate is a flag, this is what keeps a test that
    forgot `MOA_ROOT` off the real home.
23. **Sandbox servers get the real names (L9),** at
    `<root>/.local/state/moa/run/tmux-<uid>/{moa,moa-<b>}`, under the sandbox's own folder.
    That lets the rehearsal's spike (`-L moa`) and v1 meet, and lets `on_this_server` match
    spike panes by their socket's last part. **Restart needed** for an old `moa --sandbox`
    server.
24. **The service file carries the installing shell's `PATH` (L10).** Under launchd's
    default PATH the daemon finds no tmux and no claude. `MOA_REAL_HOME` leaves the file.
25. **The socket fallback is `/tmp/moa-<uid>/` (L11).** `Paths` drops `tmpdir`, and
    `daemon_env` stops setting `TMPDIR` (*amended, Task 2's review:* it passes the parent's
    through as it is, for moa's agent's temp files).
26. **Front door (L13):**
    - **New wording:** the nested line becomes `this terminal is inside another terminal
      server; open a new terminal tab and run: <cmd>`.
    - **`switch-client`** keeps `TMUX`/`TMUX_PANE`, so tmux picks a client of the caller's
      own session.
    - **Homebrew config:** found by `/Cellar/` in the tmux binary's real path.
    - **`kill-server`:** only when no user's terminal is attached.
27. **Project paths are made canonical once, in memory, at `Startup` (L14).** The store
    keeps the spike's spelling, so the export still round-trips.
28. **The rehearsal runs in CI (L15).**
    - **Tools:** it needs `python3`, `sqlite3` and `jq`. CI installs them, and they join
      the flake's check inputs along with `./spike`.
    - **The copy:** the spike is copied into the /tmp root and never run in place. Its
      default brain DB lives inside its own folder, so in your real checkout an in-place
      run would be your private brain.
    - **Tripwires:** a `tmux` wrapper and `launchctl`/`systemctl` tripwires lead its `PATH`.
29. **fake-claude runs the account's `settings.json` hooks** (shell form, through
    `/bin/sh -c`), as Claude Code does for the spike's hooks. It takes its conversation id
    from `.fake-claude.id` in its folder. The spike's `open` can't pass `--session-id`.
30. **Where the switch keeps things:**
    - **Log:** `~/.local/state/moa/logs/switch.log`.
    - **Step-1 backups:** `~/.local/share/moa/switch/<stamp>/`.
    - **`--spike DIR`:** defaults to the `moa` on `PATH` resolved, when it is
      `<dir>/moa-proto/moa`.

## PRs (roadmap P4)

Each PR branches from `main` after the previous one has merged. Each gets:
- per-task reviews (implementers on Opus);
- one `/code-review medium --fix` over its branch;
- the full `scripts/verify`;
- green CI.

**The user merges every PR.** p1 comes first, on its own, and the user reviews it
themselves: it changes the spike, which they use every day.

| PR | Branch | Tasks | Title | Note |
|---|---|---|---|---|
| p1 | `v1/slice-10-1` | 1 | `v1 slice 10 (1): spike forwarders` | Spike-only, first, separate; the user's own review |
| p2 | `v1/slice-10-2` | 2–4 | `v1 slice 10 (2): the real home opens with the flag` | Carries this plan |
| p3 | `v1/slice-10-3` | 5–6 | `v1 slice 10 (3): the front door and project paths` | |
| p4 | `v1/slice-10-4` | 7–10 | `v1 slice 10 (4): moa switch --dry-run` | |
| p5 | `v1/slice-10-5` | 11–12 | `v1 slice 10 (5): moa switch and moa switch back` | |
| p6 | `v1/slice-10-6` | 13–14 | `v1 slice 10 (6): the switch rehearsal` | |

The branch `v1/slice-10-plan` holds the plan until p2 starts. p1 doesn't depend on any
other PR: its forwarders run only once the flag exists, and nothing writes the flag before
p5.

## Calls this plan makes

| # | Call | Why |
|---|---|---|
| L1 | **Forwarders.** These edits are purely additive, between `# v1-forward begin` and `# v1-forward end` lines. **`track.sh`:** the block goes right before `[ -f "$db" ] \|\| exit 0` (*amended, p1's code review:* a brain made after the switch has no spike DB, and v1 still takes its events). It reads the flag's first line into `v1`. If `v1` isn't executable it does `exit 0`; otherwise `MOA_DB="$db" exec "$v1" hook claude --from-spike <<<"$in"`. **`moa-proto/moactl`:** the block goes before its `exec python3`. With the flag, `ctl=<dirname of v1>/moactl`. If that isn't executable it prints `moa v1 isn't where the switch left it; run moa switch back` and exits 1; otherwise `exec "$ctl" "$@"`. **`moa-proto/moa` (the launcher):** the block goes right after `set -euo pipefail`, before any argument parsing. With the flag, if `v1` isn't executable it prints the same line and exits 1; otherwise `exec "$v1" "$@"`. It never builds the spike's cockpit on the frozen DBs. *Amended (p1's task review):* a flag naming the spike's own launcher (the launcher's `$0`, moactl's `$0`, track.sh's `../../moa-proto/moa`) counts as no v1. **Without the flag, none of the three blocks runs a command.** **The plugin's `bin/moactl` is unchanged:** it ends in `exec moa-proto/moactl`. | §9 "Before the switch" 2 (C25); roadmap 10.1. |
| L2 | **The flag.** `Paths::live_flag() = state_dir()/v1-live`. Its text is `<stable exe>\n`. `<stable exe>` = `service::stable_exe(--exe, home)`, and it must have a `moactl` beside it naming the same file, else the preflight says `put a moactl link beside <exe> first`. It's written atomically at step 3 and removed by step 3's undo and by switch back. | §9 C25; spec ~484 (the stable path). |
| L3 | **`moa hook claude --from-spike`.** `hook::run` reads `args[3] == "--from-spike"`. `spike_brain(&Config, moa_db: &Path) -> Option<BrainName>` finds the brain whose `spike_db` is the same file (canonical). With `from_spike`, `HookEnv.moa_brain` = that brain, else `None`, and the spike's `MOA_BRAIN` is never used. The rest is today's hook: send, else spool to that brain. | §9 C25; roadmap 10.3. |
| L4 | **moa.toml from the spike.** `SpikeHome::find(--spike, home, PATH)` finds the spike. The default brain is `<spike>/master-chat/brain.db` + `~/.config/moa/default.env` + `<spike>/master-chat/private-scope.md`. Every `~/.local/share/moa/<b>/brain.db` is brain `b`, with `~/.config/moa/<b>.env` and `<b>.md`. **`env` files** are read as the spike's `printf %q` wrote them: plain, `\` escapes, `'…'`, `$'…'`. A bad line refuses, naming its line number. **Values:** `MOA_ACCOUNT` gives `moa_account` and `MOA_OPEN_ACCOUNT` gives `open_account`, each through `AccountMap::resolve` (a path maps to its store's account). **Accounts:** see call 9. **`setup.skipped`:** the union of the imports' `setup_skipped`. **`spike_db`:** each brain's DB path. **The written text** is serialized with `toml`, and must pass `Config::parse` before it's written. | §9 "What carries over"; §6.9 (C15); roadmap 10.2. |
| L5 | **The dry run.** `moa switch --dry-run [--names] [--json]`: preflight (no confirmation); then, for each brain: `import_spike` into a temp dir (`IdSource::Derived`, `AccountMap::from_config(proposal)`), the report, `export_spike` to a temp file, and `moa_store::compare::compare_spike` against the source. Last, the moa.toml proposal, and any "the switch would refuse: …" lines. It writes nothing outside a temp dir and exits 0 unless it couldn't run. | §9 "Before the switch" 3; roadmap 10.4. |
| L6 | **`moa switch`.** It runs a preflight, the nine steps, and a log. **Preflight** (anything wrong → one line, nothing changed): the spike is found; no flag; no v1 daemon holds a brain's lock; the exe is stable, with `moactl` beside it; every account is resolved; the moa.toml is confirmed. **The steps,** each logged to stdout as `step N/9: …` and to `switch.log`: (1) `VACUUM INTO` each spike DB, and copy `layouts.json`, the `.env` and scope files and each store's `settings.json`, all to `~/.local/share/moa/switch/<stamp>/`; snapshot `list-panes -a -F` (pane id, pid, `@moa_panel`, session, window) of each spike server. (2) The once-only check of call 13. (3) Write moa.toml (backing up an old one), then the flag. (4) `respawn-pane -k` the `@moa_panel console` pane with `sleep 2147483647`; the undo respawns it with the spike's console command. (5) Set aside an old v1 DB (call 20); import each brain while holding its lock (`import_into`, Task 2); copy the default scope file. (6) Clean the spike's tmux setup (call 15); `service::install` each brain; connect with autostart and call `tmux.ensure{tmux: which tmux}` (the daemon drains, adopts, reconciles). (7) `layout apply`, then end the recorded spike panels (call 16). (8) Call 17. (9) Call 18. **The first failure** prints `step N/9 failed: <line>`, then the undo for steps 1–5 or `moa switch back undoes it` for steps 6, 7 and 9, and exits 1. | §9 "The switch" table; roadmap 10.5. |
| L7 | **`moa switch back`** follows call 21. **No agent is killed:** before anything else in the servers, each pane in `moa:moa` that is bound to a session, or tagged `@moa_view agent`, is broken out with `break-pane -d -n <title>`. Only panes tagged with a v1 panel view are killed, then `_moa`. **It ends** with `the spike is back: run moa (and moa <b>) in a new terminal tab`. | §9 "Fallback"; roadmap 10.6; Review Focus 6. |
| L8 | **The real home opens with the flag.** `check_v1_allowed` becomes `Paths::check_live()`: `Ok` when sandboxed or `live_flag()` exists, else `NotSwitchedOver` (`moa isn't switched over on this machine yet; moa switch does it, or try moa --sandbox`). `MOA_REAL_HOME`, `real_home_ok`, the plist/unit environment entry, `daemon_env`'s pass-through, `panel_launch`'s `MOA_REAL_HOME` and the T21 link gate all go, and `front.rs`'s `NOT_SWITCHED_OVER` uses the one text. **The tripwire:** `from_env` returns `PathsError::UnderTest` (`moa won't use a home outside /tmp under the test runner; give the test a /tmp root`) when `NEXTEST` is set and the chosen home (`MOA_ROOT`, else `HOME`) isn't under `/tmp/` or `/private/tmp/`. | Roadmap 10.7; brief: tests still can't reach the real home. |
| L9 | **Sandbox servers by their real names.** In a sandbox, `tmux_socket(b) = Path(<run>/tmux-<uid>/<moa\|moa-b>)`; when that is over 103 bytes, today's hashed fallback. `Paths::tmux_tmpdir() -> Option<PathBuf>` is `Some(run_dir())` in a sandbox, so a test can start a `-L moa` server with `TMUX_TMPDIR` set there. Real brains are unchanged. | §6.6 "keep the spike's socket names"; §11.8. |
| L10 | **Service.** `install` creates `log_dir()` with `ensure_private_dir` before writing the file. The plist (`EnvironmentVariables`) and unit (`Environment=`) carry `PATH` (the installer's, escaped). `systemd_quote` doubles `$`. `uninstall_steps` (systemd) adds `daemon-reload` after `disable --now`, run once the file is removed. `install_plan(same, existed, …)`, when an existing file changed, runs `daemon-reload`, `enable <unit>` (no `--now`) and `restart <unit>`: one start. The commands stay bare names, found on `PATH`. | Roadmap 10.9. |
| L11 | **Socket fallback.** `short_socket` falls back to `/tmp/moa-<uid>/<hash8>-<file>`, whatever `TMPDIR` says. `Paths.tmpdir`/`tmpdir()` go: `from_vars(moa_root, home, uid, real_home_ok)` after Task 2, and `from_vars(moa_root, home, uid)` after Task 3. | Roadmap 10.9: launchd, client and hook agree. |
| L12 | **The offline tools hold the brain's lock.** `adopt::hold_brain(db: &Path) -> Result<Option<File>, String>` locks `paths.lock(b)` (`try_lock`; busy → today's "is running" line). The `File` lives for the whole `adopt`/`export`/`import_into`. `None` when `db` isn't a brain's. | Roadmap 10.9 (adopt.rs ~289). |
| L13 | **Front door.** `How::{Real, Flag, Root(PathBuf)}` says how the paths were chosen. `elsewhere(&BrainName, &How)` gives call 26's line, with `<cmd>` = `moa [b]`, `moa --sandbox [b]` or `MOA_ROOT=<root> moa [b]`. `pick_brain(paths, name, &How)` says `moa opens a brain; …` or `moa --sandbox opens a brain; …`, as typed. `switch_env(parent, paths)` is `front_env` plus `TMUX` and `TMUX_PANE`, for the `switch-client` exec only. `conf::tmux_conf(moa_tmux, brew: Option<&Path>)` sources `brew` (`-q`) after `/etc/tmux.conf`. `conf::homebrew_conf(tmux: &Path) -> Option<PathBuf>` is `<prefix>/etc/tmux.conf` when the canonical tmux has `/Cellar/` in it. `tmux_link` passes `which("tmux", PATH)`. `unused(list_clients_out: &str) -> bool` (no line `0 …` from `#{client_control_mode} #{client_name}`) guards `kill_server`. | Roadmap slice 8 item 10. |
| L14 | **Project folders made canonical once.** `State::project_dir(ProjectId) -> Option<&Path>` is filled at `Input::Startup` by `deps.canonical`, once per project, and kept on each project change the core applies. `project_for` and `projects::add` compare against it and the stored text, and never call `canonical` per stored project. | Roadmap slice 8 item 9 (projects.rs ~155). |
| L15 | **Rehearsal isolation.** `MOA_ROOT = HOME = /tmp/moa…`. The spike is copied to `<root>/private/master-of-agents/spike` (no `brain.db*`, `*.err`, `__pycache__`). `TMUX_TMPDIR = <root>/.local/state/moa/run`. **`PATH` starts with a guard dir:** a `tmux` wrapper that runs the real tmux only when `TMUX_TMPDIR` or a `-S` path is under the root, else appends to `<root>/escape.log` and exits 1; and `launchctl`/`systemctl` stubs that append to `escape.log` and exit 1. Then the fake dir (`claude` = fake-claude), then the system `PATH`. **The test ends by asserting** that `escape.log` doesn't exist and that the repo's `spike/master-chat` gained no file. | Brief; §11.8. |

## Global Constraints

The roadmap's constraints apply, as do every earlier slice plan's. Also:

- **Public MIT repo.**
  - No machine, employer or account specifics in code, fixtures, tests, logs or this plan.
  - The account pairs are read locally from the spike and confirmed by the user at switch
    time, never committed.
  - Fixtures use `acct-a`, `acct-b`, "Lantern", `~/private` and `/tmp` roots. Test stores
    are `<root>/.claude-acct-a` and `<root>/.claude-acct-b`.
- **Building and verifying:**
  - cargo only through `nix develop --command cargo …`, with `cargo nextest run`;
  - `scripts/verify quick` before every commit, and the full `scripts/verify` once per PR;
  - never run cargo while an e2e test runs;
  - test counts are quoted from `target/verify/nextest.log`, never from memory.
- **Tests only under `/tmp` roots, with their own tmux sockets.**
  - **Never, in tests or by agents:** the tmux servers `moa`/`moa-work` (the user's, under
    the default `TMUX_TMPDIR`); `launchctl` or `systemctl` (service tests run with `PATH`
    set to an empty dir); the real `claude` or ACP adapter; the user's real home, spike
    state, `~/.local/state/moa*`, real brain DBs, or Keychain.
  - Every wait goes through `wait_for` with a 10 s limit.
- **The spike is never run in place.** Tests copy `spike/` into their root first. Its
  default brain DB lives inside its own folder, so in the user's checkout an in-place run
  would write their private brain.
- **The real switch is never run by an agent or a test.** This slice builds the kit and the
  rehearsal. The user runs the real one (last section).
- **The work brain is touched only from the work account:** its dry run is the user's, in
  their own terminal.
- **The spike's data is never changed by v1.**
  - Spike DBs are opened read-only and snapshotted with `VACUUM INTO`.
  - Switch back renames the frozen files only after its own `VACUUM INTO` backup.
  - Step 2 never writes asks.
- **Reports are contents-free (P8):** records by table and `#id` or an 8-character prefix;
  accounts as `account #n` unless `--names`.
- **v1 is never put on PATH before the switch** (roadmap). The flag names its path instead.
- **`unsafe` only in `moa-platform`.** `moa-core`, `moa-proto` and `moa-view` stay free of
  IO crates (`scripts/io-crates`).
- **No new dependencies.** `toml` (workspace) joins the `moa` crate. CI and the flake's
  checks gain `python3`, `sqlite3` and `jq`.
- **No polling (U5).** The switch checks once and refuses. Only tests wait.
- **Launches:** `moa switch` is a user-run tool. Its launches, all through
  `moa_platform::Spawner`, are:
  - tmux commands against the brain's server;
  - the spike's `moactl layout apply` in switch back;
  - registration through `moa_platform::service`.
- **Reuse before writing:**
  - one import (adopt's, with the lock);
  - one export;
  - one comparison (`moa_store::compare`, shared with the round-trip tests);
  - one service code;
  - one stable-exe rule (`stable_exe`).

  A near-copy is an **Important** finding.
- **Plain words** in what the user sees: "switch", "the spike", "terminal server",
  "flag". Never "fd", "socket" or "tmux" in a user's line.

## Review Focus

1. **A hook fired between the flag and the daemon (steps 3–6):**
   - **Expected:** it spools to the right brain, is drained once, and updates its session.
   - **Pinned by:** `a_hook_between_the_flag_and_the_daemon_lands_once` (Task 11).
2. **Switch back while a v1-launched agent is in the cockpit's spot:**
   - **Expected:** it's broken out to its own tab, with the same pane and pid. Only v1
     panels die.
   - **Pinned by:** `switch_back_never_kills_the_spot_agent` (Task 14).
3. **`moa switch` run again, or after a stop part-way (flag there, a v1 DB there):**
   - **Expected:** one line (`moa is already switched over; moa switch back first`), and
     nothing imported over anything.
   - **Pinned by:** `a_second_switch_says_switch_back_first` (Task 11) and
     `switch_back_twice_is_fine` (Task 12).
4. **An account string in the spike's tables with no store:**
   - **Expected:** the dry run names it `account #n`, and the switch refuses in its
     preflight, with nothing changed.
   - **Pinned by:** `an_unknown_account_stops_the_switch_before_step_1` (Task 11).
5. **A `/clear` in a spike-launched session while v1 runs, then switch back:**
   - **Expected:** the spike gets the new conversation id on the same pane, so it never
     resumes a second process.
   - **Pinned by:** `a_clear_under_v1_exports_the_new_conversation` (Task 14).

---

## Task 1: the spike forwarders (p1)

**Files:**
- **Modify:** `spike/master-chat/hooks/track.sh`, `spike/moa-proto/moactl`,
  `spike/moa-proto/moa` (L1's blocks only); `flake.nix` (`./spike` in the source set; `jq`, `sqlite` and `python3` in the
  `nextest` check's `nativeBuildInputs`, and `jq` and `sqlite` in the dev shell);
  `.github/workflows/ci.yml` (`apt-get install -y tmux jq sqlite3` on `linux`; `jq
  --version && sqlite3 --version` on `macos`, whose image has both).
- **Create:** `crates/moa/tests/spike_forwarders.rs`.

**Interfaces:**
- Produces: the flag's contract (L2): `$HOME/.local/state/moa/v1-live`, first line the v1
  `moa`, with `moactl` beside it.

- [ ] **Step 1: Failing tests** (`spike_forwarders.rs`):
  - **The setup:** each test copies `spike/` into its own `/tmp` HOME and writes
    `SpikeFixture::Typical` at `MOA_DB`. A stand-in v1 dir holds `moa` and `moactl`
    scripts, which write their argv, stdin, `MOA_DB` and `MOA_BRAIN` to `called.<n>`.
  - **The tests:**
    - `track_without_the_flag_is_the_script_without_the_block`:
      - **Inputs:** the same payloads (start, prompt, stop with an ask reply), with
        `MOA_TRACK=1`.
      - **Run through:** the copied `track.sh`, and a second copy with the
        `# v1-forward begin`…`end` lines removed.
      - **Expected:** equal stdout, equal table dumps, and no `called.*` file.
    - `track_with_the_flag_forwards_the_payload`: argv is `hook claude --from-spike`,
      stdin is the payload, and `MOA_DB` is the routed DB. With `MOA_ACCOUNT_BRAIN=work`
      and a cwd outside `MOA_EXCEPT_UNDER`, it's the work DB. The spike DB's dumps are
      unchanged.
    - `track_with_the_flag_and_no_v1_writes_nothing`: the flag names a missing path; exit
      0, empty output, dumps unchanged.
    - `an_untracked_session_never_forwards`: `MOA_TRACK` unset, flag set, no `called.*`.
    - `moactl_without_the_flag_runs_the_spike`: `moactl task ls --json` prints the same
      bytes and exit code as `python3 moactl.py task ls --json`.
    - `moactl_with_the_flag_forwards_every_argument`: `ask "a b" 'c"d'` reaches the
      stand-in `moactl` word for word, and its exit code 3 comes back.
    - `the_plugins_moactl_forwards_through_the_spikes`: the plugin's `bin/moactl` with
      `MOA_ACCOUNT_BRAIN=work` reaches the stand-in with `MOA_BRAIN=work`.
    - `moactl_with_the_flag_and_no_v1_says_so`: exit 1 and L1's line.
    - `the_launcher_without_the_flag_is_the_script_without_the_block`: the copied
      launcher, and a copy with the block removed, run `moa --help` and `moa -x` in a temp
      HOME. Each pair has equal stdout, stderr and exit code, and no `called.*` file
      appears. (A run that would start a server isn't needed: the block sits before
      everything else.)
    - `the_launcher_with_the_flag_forwards_every_argument`: `moa work --account acct-a`
      reaches the stand-in `moa` word for word. No tmux server starts (the test's
      `TMUX_TMPDIR` folder stays empty), and no spike DB or `.env` file is created.
    - `the_launcher_with_the_flag_and_no_v1_says_so`: exit 1 with L1's line, and the same
      nothing-created checks.
  - A missing `bash`, `python3`, `sqlite3` or `jq` fails the test loudly, as a missing tmux
    does.
- [ ] **Step 2: Run them.** The flag tests fail; the no-flag tests pass.
- [ ] **Step 3: Implement** L1's three blocks, exactly. Nothing else in `spike/` changes.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass. CI's "Spike parses"
  step passes too.
- [ ] **Step 5: Commit.** `spike: forward to v1 once the switch flag exists`.

## Task 2: the carried service and offline-tool fixes (p2)

**Files:**
- **Modify:**
  - `crates/moa/src/adopt.rs` (L12);
  - `crates/moa-platform/src/{paths.rs, service.rs}` (L10, L11);
  - `crates/moa-client/src/lib.rs` (`daemon_env` passes the parent's `TMPDIR` as it is).
- **Tests:**
  - `crates/moa/tests/adopt.rs`;
  - `crates/moa-platform/tests/{paths.rs, service.rs}` and the service snapshots;
  - `crates/moa-client` unit tests.

**Interfaces:**
- Produces:
  - `adopt::hold_brain(&Path) -> Result<Option<File>, String>`;
  - `adopt::import_into(from: &Path, into: &Path, env: ImportEnv) -> Result<ImportReport,
    String>` (adopt's write path, lock held, for Task 11);
  - `Paths::from_vars(moa_root, home, uid, real_home_ok)` (Task 3 drops the last).

- [ ] **Step 1: Failing tests:**
  - **The lock:**
    - `adopt_holds_the_lock_for_the_whole_run`: while an `adopt --into <brain db>` runs (a
      fixture big enough, or a held-open read), a `moa daemon` for that brain says it's
      running and exits.
    - `export_holds_the_lock_too`: the same check for `export`.
  - **The socket fallback:**
    - `the_fallback_socket_ignores_tmpdir`: `/tmp/moa-501/<8 hex>-default.sock`, the same
      for any `TMPDIR`;
    - `daemon_env` passes the parent's `TMPDIR` through, and the socket doesn't depend on it.
  - **`service_install_makes_the_log_folder`:** a sandbox install leaves `log_dir()`, mode
    0700.
  - **systemd:**
    - `a_dollar_is_doubled_for_systemd` (snapshot: `ExecStart="/h/$$x/moa" daemon --brain
      b`);
    - `the_registration_command_lines` gains uninstall's `daemon-reload` and a changed
      file's `restart`, and the commands are bare names.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L10 (but `PATH`, which is Task 3's), L11 and L12.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass.
- [ ] **Step 5: Commit.** `v1: the offline tools hold the lock; service and socket fixes`.

## Task 3: the real home opens with the flag (p2)

**Files:**
- **Modify:**
  - `crates/moa-platform/src/{paths.rs, service.rs}`;
  - `crates/moa/src/{daemon.rs, ctl.rs, service.rs, front.rs, adopt.rs}`;
  - `crates/moa-client/src/lib.rs`;
  - `crates/moa-daemon/src/run.rs` (`panel_launch`, the T21 gate);
  - `crates/moa-core/src/cockpit/spawn.rs` (doc).
- **Tests:**
  - `crates/moa/tests/{cli.rs, client.rs, service.rs, isolation.rs}`;
  - `crates/moa-daemon/src/run_tests.rs`;
  - `crates/moa-platform/tests/{paths.rs, service.rs}` and the `*_unsandboxed.snap` files.

**Interfaces:**
- Consumes: Task 2's `from_vars`.
- Produces:
  - `Paths::check_live() -> Result<(), PathsError>`;
  - `Paths::live_flag() -> PathBuf`;
  - `PathsError::UnderTest`;
  - `Paths::from_vars(moa_root, home, uid)`;
  - `launchd_plist`/`systemd_unit(exe, brain, paths, path_env: &OsStr)`.

- [ ] **Step 1: Failing tests:**
  - **The tripwire** (Review Focus 5's guard), `the_real_home_is_out_of_reach_under_test`:
    - **Setup:** in-process, under nextest.
    - **Expected:** `Paths::from_env()` is `Err(UnderTest)` unless `MOA_ROOT` (or `HOME`)
      is under `/tmp`;
    - a `/tmp/x` home is fine, and `/private/tmp/x` is too.
  - **`cli.rs`:**
    - `moa_without_the_sandbox_refuses` becomes `the_real_home_waits_for_the_flag`. Run
      with `HOME=<tmp root>` and no `MOA_ROOT`:
      - without the flag, plain `moa` and `moa status` exit 1 with L8's text, and nothing
        exists under `.local/state` but the root's own folders;
      - with the flag, `moa status` says the brain's moa isn't running.
    - `moa_real_home_1_means_nothing_now`: `MOA_REAL_HOME=1` without the flag still
      refuses.
  - **`service.rs`, the CLI D20 test:** `service_install_without_moa_root_reaches_no_manager`:
    - **Setup:** `HOME=<tmp root>`, the flag set, `PATH=<empty dir>`.
    - **Expected:**
      - `moa service install` exits 1 with a line starting `launchctl bootstrap` (macOS)
        or `systemctl --user daemon-reload` (Linux);
      - the plist/unit is removed again;
      - `log_dir()` exists.
  - **Snapshots:** `plist_unsandboxed`/`unit_unsandboxed` lose `MOA_REAL_HOME` and gain
    `PATH` (the test passes `/usr/bin:/bin`).
  - **The daemon and its panels:**
    - `daemon_env` for a real home holds no `MOA_REAL_HOME`;
    - `run_tests.rs`'s real-home panel env is empty;
    - the T21 branch is gone: `bring_up` always calls `tmux_link`. No in-process daemon
      test links an unsandboxed (named) server, since that would follow the test
      process's own `TMUX_TMPDIR` to the user's servers. Task 14 covers a linked daemon,
      in a sandbox.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L8 and L10's `PATH`. Every `check_v1_allowed` call site moves
  to `check_live`, and `make_brain_dir` too.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass. Grep: no
  `MOA_REAL_HOME`, `real_home_ok` or `check_v1_allowed` left.
- [ ] **Step 5: Commit.** `v1: the real home opens once the switch flag exists`.

## Task 4: sandbox servers by their real names (p2)

**Files:**
- **Modify:** `crates/moa-platform/src/paths.rs`, `crates/moa/src/front.rs` (the socket's
  folder is made private, as today).
- **Tests:** `crates/moa-platform/tests/paths.rs`, `crates/moa/tests/front.rs`.

**Interfaces:**
- Produces: L9's `tmux_socket` and `Paths::tmux_tmpdir() -> Option<PathBuf>`.

- [ ] **Step 1: Failing tests:**
  - `a_sandbox_names_its_servers_as_the_real_ones`:
    `/r/.local/state/moa/run/tmux-501/moa`, `…/moa-work`; a too-long root gets the hashed
    fallback.
  - `a_named_server_in_the_sandbox_folder_is_the_sandboxes`:
    - `moa --sandbox` (sandbox home) starts the server;
    - `tmux -L moa has-session` with `TMUX_TMPDIR=tmux_tmpdir()` finds it;
    - `on_this_server(<that socket path>, <spike's TMUX socket>)` is true.
  - Every existing sandbox e2e passes unchanged (they go through `tmux_socket`).
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L9.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass.
- [ ] **Step 5: Commit.** `v1: a sandbox's terminal servers use the real names`.

## Task 5: the front door's fixes (p3)

**Files:**
- **Modify:**
  - `crates/moa/src/front.rs`;
  - `crates/moa-tmux/src/conf.rs`;
  - `crates/moa-daemon/src/run.rs` (`tmux_link` passes `homebrew_conf`).
- **Tests:** `front.rs` unit tests, `crates/moa/tests/front.rs`, `crates/moa-tmux/tests/conf.rs`.

**Interfaces:**
- Produces: L13's `How`, `elsewhere`, `pick_brain`, `switch_env`, `tmux_conf`,
  `homebrew_conf` and `unused`.

- [ ] **Step 1: Failing tests:**
  - **The nested line:**
    - `the_line_elsewhere_names_the_command_that_opens_this_brain` gets call 26's text for
      `Real`, `Flag` and `Root("/tmp/r")`. `MOA_ROOT=/tmp/r moa work` is one of them.
  - **The reserved-word line:**
    - `a_command_word_as_the_brain_points_to_the_command` is checked with `--sandbox` and
      without it.
  - **The client to move:**
    - `the_switch_keeps_the_callers_tmux_variables`: `switch_env` keeps `TMUX` and
      `TMUX_PANE`, and `front_env` still drops them.
    - e2e `moa_inside_its_server_moves_the_terminal_that_ran_it`: two terminals are
      attached to the sandbox's `moa` session in different windows. `moa` run in the
      second's pane switches the second, and the first keeps its window.
  - **Homebrew's config:**
    - `homebrew_conf("/opt/hb/Cellar/tmux/3.5a/bin/tmux")` is `/opt/hb/etc/tmux.conf`;
    - a Nix or `/usr/bin` tmux gives `None`;
    - `tmux_conf` sources it `-q` right after `/etc/tmux.conf`.
  - **The kill:**
    - `unused("1 ctl\n")` is true, and `unused("1 ctl\n0 /dev/ttys001\n")` is false;
    - e2e `a_second_moa_never_kills_a_server_in_use`: a server with an attached
      `Terminal` survives `kill_server_if_unused`.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L13.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass.
- [ ] **Step 5: Commit.** `v1: the front door's wording, client, config search and kill`.

## Task 6: project folders made canonical once (p3)

**Files:**
- **Modify:** `crates/moa-core/src/{state.rs, core.rs, ops/projects.rs}`.
- **Tests:** `crates/moa-core/tests/projects.rs` (or the ops' test module).

**Interfaces:**
- Produces: `State::project_dir(ProjectId) -> Option<&Path>`.

- [ ] **Step 1: Failing tests:**
  - `canonical_runs_once_per_project_at_start`: a counting `canonical`, through a static
    counter, since `Deps.canonical` is a `fn`. N projects mean N calls at `Startup`, and
    one more per `project add` (its typed path), never one per stored project.
  - `the_third_spelling_links_its_session` (roadmap: the third spelling):
    - an imported project at `<root>/link/lantern`, where `link` → `real`;
    - a session in `<root>/real/lantern/src`;
    - `project_for` finds the project, and a duplicate `project add <root>/./link//lantern`
      is refused.
  - `the_store_keeps_the_spikes_spelling`: the row's `path` is unchanged after `Startup`.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L14.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass.
- [ ] **Step 5: Commit.** `v1: project folders are made canonical once, at start`.

## Task 7: one spike comparison (p4)

**Files:**
- **Create:** `crates/moa-store/src/compare.rs` (moved from
  `crates/moa-store/tests/common/mod.rs`).
- **Modify:**
  - `crates/moa-store/src/lib.rs`;
  - `crates/moa-store/tests/{common/mod.rs, round_trip.rs, local_brain.rs}`.

**Interfaces:**
- Produces:
  - `compare_spike(spike: &Path, out: &Path, notes: &[RecordNote], mode: &TimeMode,
    accounts: Option<&AccountMap>) -> CompareReport`;
  - `CompareReport { excluded: usize, differences: Vec<Difference> }` and
    `CompareReport::render_text() -> String`;
  - `Difference { table: &'static str, key: String, what: DiffWhat }`, with
    `DiffWhat::{Missing, Extra, Column(String), ColumnNames}`;
  - `TimeMode`.

- [ ] **Step 1: Failing tests:**
  - `compare_names_records_not_contents`: an export whose project #3 has a changed name
    gives `Difference{table: "projects", key: "#3", what: Column("name")}`. `render_text`
    holds none of `SpikeBrain::tokens()`.
  - `compare_skips_what_the_import_warned_about`: `excluded` counts them.
  - `round_trip.rs`/`local_brain.rs` use `compare_spike` through a thin
    `assert_round_trip_with` that fails on any difference.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement:** move the rules (`TABLES`, `expected`, the time and date
  modes, `key`) as they are. The test module keeps nothing but the wrapper.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass, with the same
  round-trip counts.
- [ ] **Step 5: Commit.** `v1: one spike comparison for the tests and the dry run`.

## Task 8: moa.toml from the spike's config (p4)

**Files:**
- **Create:**
  - `crates/moa/src/switch/{mod.rs, spike.rs, toml.rs}` (`mod.rs` holds only the module
    and the args for now);
  - `crates/moa/tests/switch_config.rs`.
- **Modify:** `crates/moa/Cargo.toml` (`toml.workspace = true`).

**Interfaces:**
- Produces:
  - `SpikeHome { spike: PathBuf, home: PathBuf }`, `SpikeHome::find(Option<&Path>, &Path,
    Option<&OsStr>) -> Result<SpikeHome, String>`, `SpikeHome::brains() ->
    Vec<SpikeBrainAt>`;
  - `SpikeBrainAt { name: BrainName, db: PathBuf, env_file: PathBuf, scope: PathBuf }`;
  - `read_env_file(&str) -> Result<BTreeMap<String, String>, usize>`;
  - `Overrides { accounts: Vec<(String, PathBuf)>, folders: BTreeMap<BrainName,
    Vec<PathBuf>>, moa_account: BTreeMap<BrainName, String> }`;
  - `Proposal::build(&SpikeHome, &[SpikeBrainAt], &Overrides, path_env) ->
    Result<Proposal, Vec<String>>` (the refusals);
  - `Proposal { brains: Vec<ProposedBrain>, accounts: Vec<ProposedAccount>, skipped:
    Vec<String> }`, with `Proposal::to_toml() -> String` and `Proposal::render(names: bool)
    -> String`.

- [ ] **Step 1: Failing tests:**
  - `env_files_read_the_way_the_spike_wrote_them`: `printf %q` of a plain name, an expanded
    path, `a b` (written `a\ b`), and a value with a newline (`$'a\nb'`).
  - `a_bad_env_line_names_its_line`: `MOA_ACCOUNT="x` refuses with "line 2".
  - `accounts_come_from_the_tables_and_the_hooked_stores`:
    - **Fixture:** sessions on `acct-a` and on `<root>/.claude-acct-b`. `.claude-acct-a`
      has a `# moa-spike` hook and env `MOA_ACCOUNT_BRAIN=work`,
      `MOA_EXCEPT_UNDER=<root>/private`. `.claude-acct-b` has `MOA_ONLY_UNDER=<root>/private`.
    - **Expected:** two accounts with those stores and limits, and a `launcher` only when
      the name is on the test's `PATH`.
  - `an_account_with_no_store_is_unresolved`: in a refusal it's named `account #1`, and
    with `--names` by its name.
  - `the_written_moa_toml_parses_and_routes_as_the_spike_did`. `Config::parse` accepts it,
    and:
    - `route(acct-a, ~/work/x)` is work;
    - `route(acct-a, ~/private/x, opener default)` is default;
    - `route(acct-b, ~/work/x)` is `NotAvailable`.
  - `the_default_brains_folders_are_the_except_folders`, and `--folders` replaces them.
  - `a_brain_without_moa_account_is_refused` (call 12's hint), and `--moa-account` fills it.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L4.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass.
- [ ] **Step 5: Commit.** `v1: moa.toml from the spike's own config`.

## Task 9: `moa hook claude --from-spike` (p4)

**Files:**
- **Modify:** `crates/moa/src/hook.rs`.
- **Tests:** `crates/moa/tests/hook.rs`, `crates/moa-daemon/tests/hooks.rs`.

**Interfaces:**
- Produces: `spike_brain(&Config, &Path) -> Option<BrainName>` (L3).

- [ ] **Step 1: Failing tests:**
  - `from_spike_picks_the_brain_whose_spike_db_matches`: `MOA_DB` = the work `spike_db`
    through a symlinked folder, and `MOA_BRAIN=""`. The line reaches work's socket with
    `env.moa_brain = "work"`.
  - `from_spike_ignores_the_spikes_moa_brain`: with `MOA_BRAIN=work` but `MOA_DB` = the
    default brain's, it goes to default.
  - `from_spike_without_a_match_routes_as_usual`.
  - `from_spike_spools_when_the_daemon_is_down`: the matched brain's spool gets it.
  - Daemon: `a_spike_session_event_maps_by_conversation`. An imported session with no
    `MOA_SESSION` and a spike pane takes a `Stop` from `--from-spike` and goes idle. A
    `/clear` from the same pane adds a `clear` conversation to the same session.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L3. The hook stays std-only and always exits 0.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass, and the hook budget
  test is unchanged.
- [ ] **Step 5: Commit.** `v1: the spike's forwarded hooks find their brain`.

## Task 10: `moa switch --dry-run` (p4)

**Files:**
- **Create:** `crates/moa/src/switch/dry.rs`, `crates/moa/tests/switch_dry.rs`.
- **Modify:**
  - `crates/moa/src/{main.rs, switch/mod.rs, adopt.rs}`;
  - `crates/moa-core/src/config.rs` (`"switch"` in `RESERVED_BRAIN_NAMES`).

**Interfaces:**
- Consumes: Tasks 7–8; `adopt::{zone, import_into}`.
- Produces:
  - `Command::Switch(switch::SwitchArgs)`;
  - `SwitchArgs { back: Option<BackCmd>, dry_run, yes, names, json, spike: Option<PathBuf>,
    exe: Option<PathBuf>, account: Vec<String>, folders: Vec<String>, moa_account:
    Vec<String>, tz: Option<String> }`;
  - `switch::preflight(&SwitchArgs, &Paths) -> Result<Plan, Vec<String>>`, where `Plan {
    home: SpikeHome, brains: Vec<SpikeBrainAt>, proposal: Proposal, exe: PathBuf, tz }`.

- [ ] **Step 1: Failing tests** (TempBrain root as `HOME` and `MOA_ROOT`, the spike copied
  in, Typical fixtures for default and work):
  - `a_dry_run_reports_and_changes_nothing`:
    - **The report:** per-table counts for both brains, then `the export matches the spike
      (N records the import warned about are left out)`, then the moa.toml with
      `account #n`;
    - **Contents:** stdout and stderr hold no fixture token;
    - **Nothing changed:** the root's file tree is the same before and after, outside
      `/tmp` temp dirs, and the spike DBs' dumps are unchanged.
  - `a_dry_run_with_names_shows_the_accounts`.
  - `a_dry_run_says_what_the_switch_would_refuse` (an unknown account, a missing `.env`
    account), and exits 0.
  - `every_verb_and_subcommand_is_reserved` covers `switch`.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L5, and the preflight minus the confirmation.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass.
- [ ] **Step 5: Commit.** `v1: moa switch --dry-run`.

## Task 11: `moa switch` (p5)

**Files:**
- **Create:**
  - `crates/moa/src/switch/{steps.rs, spike_tmux.rs, log.rs}`;
  - `crates/moa/tests/switch.rs`.
- **Modify:** `crates/moa/src/switch/mod.rs`.

**Interfaces:**
- Consumes: Tasks 2, 3, 8, 10; `service::install`, `Client`, `Op::{TmuxEnsure,
  LayoutApply, SessionLs}`.
- Produces:
  - `Step::{Backups, Quiesce, Flag, StopConsole, Import, Daemons, Layout, Thread, Verify}`,
    with `n() -> u8` and `undo(&self, &SwitchCtx) -> Undo`, where `Undo::{Done(String),
    SwitchBack}`;
  - `SwitchCtx { paths, plan: Plan, tmux: PathBuf, stamp: String, log: SwitchLog,
    snapshots: Vec<PanesSnapshot> }`;
  - `PanesSnapshot { brain: BrainName, panes: Vec<PaneRow> }`, where `PaneRow { pane:
    String, pid: u32, panel: String, session: String }`;
  - `spike_tmux::{snapshot, busy_console(&str) -> bool, cleanup_cmds(spike: &Path) ->
    Vec<Vec<String>>, spike_panels(&PanesSnapshot) -> Vec<String>}`;
  - `in_flight_asks(&Path) -> rusqlite::Result<usize>` (read-only, on step 1's backup).

- [ ] **Step 1: Failing tests** (TempBrain roots; servers are sandbox servers made to look
  like the spike's: panes tagged `@moa_panel`, the spike's `tmux.conf` sourced from the
  copy, fake agents; the full spike is Task 14's):
  - `the_preflight_refuses_before_anything_changes`: the flag already set, a v1 daemon
    running, an exe under `/nix/store`, no `moactl` beside the exe. Each gives its one
    line, with the tree unchanged.
  - `an_unknown_account_stops_the_switch_before_step_1` (Review Focus 4).
  - `a_thinking_console_stops_at_step_2`: a `@moa_panel console` pane printing `moa is
    thinking…` gives exit 1 and `step 2/9: moa is in the middle of a turn; try again when
    it's done`. No flag, no moa.toml.
  - `an_ask_in_flight_stops_at_step_2`: `N asks between agents are still waiting; try
    again when they're answered`.
  - `a_failed_import_undoes_steps_3_to_5`:
    - **Setup:** the default brain's v1 folder (`<root>/.local/share/moa/default`, which
      holds no spike file) is made mode 0500. Steps 1–4 pass, and step 5's import can't
      create `moa.db`. No test-only switch in the product.
    - **Expected:** the flag and moa.toml are gone, the console pane runs the spike's
      console command again (`#{pane_start_command}`), and no v1 DB remains.
  - `a_hook_between_the_flag_and_the_daemon_lands_once` (Review Focus 1):
    - **Setup:** `Step::Flag` runs alone, then a forwarded `moa hook claude --from-spike`
      Stop for an imported work conversation, then `Step::Import` and `Step::Daemons`.
    - **Expected:** the work spool held one line before the daemon, and the session went
      idle once (one event row).
  - `step_6_cleans_the_spikes_tmux_setup`: after it, `show-hooks -g` has no `@moa_wake`,
    and `list-keys -T moa` has only v1's bindings.
  - `a_second_switch_says_switch_back_first` (Review Focus 3).
  - `the_steps_are_logged`: nine `step N/9` lines on stdout and in `switch.log`, with no
    fixture tokens.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L6, with the confirmation (call 10) and the log.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass.
- [ ] **Step 5: Commit.** `v1: moa switch`.

## Task 12: `moa switch back` (p5)

**Files:**
- **Create:** `crates/moa/src/switch/back.rs`, `crates/moa/tests/switch_back.rs`.
- **Modify:** `crates/moa/src/switch/mod.rs`.

**Interfaces:**
- Consumes: Task 11's `SwitchCtx`, `spike_tmux`; `export_spike`, `vacuum_into`,
  `service::uninstall`, `Client::shutdown`, `wait_for_exit`.
- Produces: `back::run(&SwitchArgs, &Paths) -> Result<(), String>`.

- [ ] **Step 1: Failing tests** (a switched state made by Task 11's `moa switch` on the
  spike-like rig):
  - `switch_back_restores_the_spike_files`:
    - **The spike's files:** each spike path is now an export; the frozen DB and sidecars
      are at `<db>.frozen-<stamp>`; `switch/<stamp>/<b>.frozen.db` exists.
    - **The flag and daemons:** the flag is gone, and so are the daemons (no socket) and
      their services (sandbox file removed).
    - **The cockpit:** every agent pane has the same id and pid, and no pane carries a v1
      panel view.
    - **The spike's commands:** the spike's `moactl layout apply` ran for each brain
      (`@moa_panel console` exists).
  - `switch_back_twice_is_fine` (Review Focus 3): the second run says `the spike is
    already back` and changes nothing.
  - `switch_back_stops_on_a_leftover_file`: a stray `brain.db-shm` at a spike path. The
    export refuses (`brain.db-shm is in the way; nothing was written`), the flag stays, and
    a second run after removing it completes.
  - `the_frozen_db_is_backed_up_before_it_moves`: the backup's dump equals the frozen
    DB's.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** L7, in call 21's order, each step skipped when it's already
  done.
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass.
- [ ] **Step 5: Commit.** `v1: moa switch back`.

## Task 13: the rehearsal rig (p6)

**Files:**
- **Modify:** `crates/moa-testkit/src/bin/fake-claude.rs`.
- **Create:** `crates/moa/tests/common/spike.rs`.
- **Tests:** `crates/moa-testkit/tests/fake_claude.rs`, `crates/moa/tests/spike_rig.rs`.

**Interfaces:**
- Produces:
  - `SpikeRig::new() -> SpikeRig` (L15's root, copy, guard `PATH`, fixtures, `.env` files,
    the stores' `settings.json` with the spike's `# moa-spike` hooks, and an install copy
    with a `moactl` link);
  - `start_spike(&self, brain: Option<&str>) -> Terminal` (the copied launcher in a pty,
    with `MOA_ACP=<stub-acp>`);
  - `open_agent(&self, brain: Option<&str>, folder: &str, account: &str, id: &str, steps:
    &[FakeStep]) -> String` (pane), which goes through the copied `moactl open --bg`;
  - `switch(&self, extra: &[&str]) -> Output`, `switch_back(&self) -> Output`;
  - `agent_panes(&self) -> BTreeMap<String, u32>`, `spike_dump(&self, brain) -> Dump`,
    `gate(&self, folder)` (opens a `Wait`), `assert_contained(&self)`.

- [ ] **Step 1: Failing tests:**
  - `fake_claude_runs_the_accounts_settings_hooks`: a store whose `settings.json` holds a
    shell-form hook. A `SessionStart` runs it through `/bin/sh -c`, payload on stdin, and
    it runs before the plugin's.
  - `fake_claude_takes_its_id_from_its_folder`.
  - `the_rig_never_runs_the_spike_in_place`: the copy is under the root. Afterwards the
    repo's `spike/master-chat` has the same entries, sizes and mtimes as before.
  - `the_rigs_tmux_refuses_other_servers`: `tmux -L moa ls` with `TMUX_TMPDIR` unset, run
    through the guard, exits 1 and writes `escape.log`. The test then removes the log.
  - `the_spike_tracks_a_fake_agent`: `start_spike(None)` and `open_agent`. The copied
    spike DB gets the session with its pane, through the copied `track.sh`.
- [ ] **Step 2: Run them.** They fail.
- [ ] **Step 3: Implement** the rig and fake-claude's two additions (call 29).
- [ ] **Step 4: Run them, then `scripts/verify quick`.** They pass.
- [ ] **Step 5: Commit.** `v1: a rig that runs the spike in a sandbox`.

## Task 14: the switch rehearsal (p6)

**Files:** `crates/moa/tests/switch_rehearsal.rs`.

- [ ] **Step 1: Failing tests** (the real spike code, copied; fake agents; the real clock):
  - **`the_switch_rehearsal_passes_three_times`** (roadmap 10.8):
    1. **The spike runs:** both brains' spikes start. Agents open: two on default (one in
       the cockpit spot), one on work through `acct-a`'s routing. Each fires a turn.
       `meta.console_thread` is set to today.
    2. **The dry run:** `moa switch --dry-run` says the export matches.
    3. **The switch:** `moa switch --yes` exits 0, after nine step lines, then:
       - every agent pane from before is alive with the same pid;
       - each conversation is bound to a session in its brain (`ls --json`);
       - no spike panel pane is left, and v1's panels are up;
       - the flag names the install copy;
       - step 8 says today's thread resumes.
    4. **A turn under v1:** a gated turn per agent updates v1's session (`last_turn_end_at`
       moves on). The spike DBs' dumps are unchanged since step 1.
    5. **Switch back:** `moa switch back --yes` exits 0, then:
       - the same panes are alive;
       - the spike cockpit is rebuilt;
       - a gated turn per agent updates the spike DB's `sessions` row again.
    6. **Repeat** 3–5 twice more.
    7. **Contained:** `assert_contained()` holds.
  - **`switch_back_never_kills_the_spot_agent`** (Review Focus 2): a v1-launched session is
    in the spot at switch back. Afterwards it's in its own tab, with the same pane and pid.
  - **`a_clear_under_v1_exports_the_new_conversation`** (Review Focus 5): a spike agent
    `/clear`s while v1 runs. After switch back, the spike's row for that pane has the new
    conversation id, and the spike's `moactl ls` shows it alive, not untracked.
- [ ] **Step 2: Run them.** They fail where the wiring is missing.
- [ ] **Step 3: Fix what fails** in Tasks 11–13's code, not in the spike. Each assertion
  waits on something visible. Make each fail once on purpose.
- [ ] **Step 4: Run them again,** 10 times under load. They pass every time.
- [ ] **Step 5: Commit.** `v1: the switch rehearsal`.

## Try it (each PR's body)

- **p1:** Nothing changes for you: no flag exists, and the forwarders run only behind it.
  Check that the diff adds three blocks (hook, `moactl`, launcher) between `# v1-forward`
  markers, and nothing else.
  **Restart needed:** nothing. Running sessions pick up the script on their next event, and
  it does what it did.
- **p2:** `moa --sandbox` works as before, on a new server path (`tmux -S
  ~/.local/state/moa-sandbox/.local/state/moa/run/tmux-$(id -u)/moa ls`). Plain
  `nix run . --` still refuses: `moa isn't switched over on this machine yet`.
  **Restart needed:** stop the old sandbox server once: `tmux -S
  ~/.local/state/moa-sandbox/.local/state/moa/run/tmux-default kill-server`. The spike is
  untouched.
- **p3:** In the sandbox:
  1. Run `MOA_ROOT=/tmp/x nix run .` from inside another tmux. It names `MOA_ROOT=/tmp/x
     moa`.
  2. Attach two terminals and run `moa --sandbox` in one. Only that one moves.

  **Restart needed:** nothing.
- **p4:** In your own terminal, on the private account:
  - **Private brain:** `nix run . -- switch --dry-run --spike
    ~/private/master-of-agents/spike` prints counts, "the export matches", and the moa.toml
    with `account #n`. Add `--names` to see the names.
  - **Work brain:** run its dry run from the work account's terminal.

  **Restart needed:** nothing; nothing is written.
- **p5 and p6:** Run `cargo nextest run -p moa --test switch_rehearsal` and watch it pass.
  Don't run `moa switch` against your real home: that's the last section's step, with you
  present. **Restart needed:** nothing.

## The real switch (your step, not an agent's)

Done when the rehearsal passes repeatedly (roadmap). Then, with you at the keyboard:

1. **Install v1 at a stable path off your `PATH`:** `nix profile install --profile
   ~/.local/share/moa/profile .`. That path updates in place, and live update follows its
   link (slice 9).
2. **Dry-run each brain, from its own account's terminal:**
   `~/.local/share/moa/profile/bin/moa switch --dry-run --names`. Fix every "the switch
   would refuse" line with `--account`, `--folders` or `--moa-account`.
3. **Switch:** `~/.local/share/moa/profile/bin/moa switch`. Read the moa.toml it shows, and
   answer `y`. Watch the nine steps.
4. **Check:** send any agent a prompt; its row changes in the tree. If anything looks
   wrong, `~/.local/share/moa/profile/bin/moa switch back`.
5. **Put v1 first on your `PATH`** when you like. It's a convenience only: until then your
   `moa` and `moactl` are the spike's scripts, and they forward to v1 while the flag
   exists.
