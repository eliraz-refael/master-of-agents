# Keeping the machine awake while agents work: design

Agreed with the user on 2026-12-08. Where this is silent, the main spec holds.

## Why

The user walks away while agents work, and the Mac goes to sleep mid-task. They used to keep
a `caffeinate` tab open in herdr for this. moa knows when agents are working, so it can
offer to keep the machine awake and let go when the work is done.

The user's words: "I would suggest the user and not turn it on automatically. lets make it
configurable: auto, ask, off"; "caffinate is global, so once you turn it on, it's on for
every session"; and, on when it goes off: "A" (by itself once every agent is idle).

## Approaches

| | How | Trade-off |
|---|---|---|
| **A. One machine-wide switch, offered when work starts, released when all work ends** *(picked)* | A switch shared by every brain; moa asks (or, in `auto`, turns it on) when agents start working and turns it off once every agent in every brain has been idle a while. | Never forgotten on overnight; asks at most once per stretch of work. Brains must share the switch. |
| B. A plain toggle | On until the user turns it off. | Simple, but a forgotten switch keeps the Mac awake all weekend. The user picked A over it. |
| C. Per-session keep-awake | Each session holds the machine awake. | Wrong model: being awake is machine-wide, as the user said. |

## The design

**One switch for the machine.** Every brain on the machine shares it: switch it on from the
private brain and the work brain shows it on too. While it is on, the machine doesn't sleep
from idleness; the display may still sleep. It is shown as `☕` in the status line of every
brain, beside `moa N`.

**The setting**, in `moa.toml` (one file, so one setting for every brain):

```toml
[caffeinate]
mode = "ask"        # "ask" (default), "auto" or "off"
idle_minutes = 10   # how long every agent must be idle before it turns off
```

**When work starts** (a session starts working, in any brain, while the switch is off):
- `ask`: moa asks once. A toast "agents are working: keep the Mac awake?" and an item in
  the inbox's "needs you" strip with two buttons, **keep awake** and **not now**. Either
  answer is shared by every brain, and moa doesn't ask again until all work has ended. No
  answer is a "not now" for this stretch once the work ends.
- `auto`: the switch turns on, and a toast says so.
- `off`: nothing.

**When work ends.** Once no agent in any brain has been working for `idle_minutes`, the
switch turns off by itself, and a toast says so. The next stretch of work asks again
(`ask`) or turns it on again (`auto`).

**By hand, in every mode:** `/caffeinate` in moa's console and `moactl caffeinate [on|off]`
(no argument: toggle; it prints the new state). Switching it on by hand while nothing works
keeps it on until the next stretch of work has ended. Switching it off by hand during work
is a "not now" for this stretch.

**Working** means a session moa shows as working (including quiet: mid-turn but silent), or
moa's own console turn running. A session waiting on the user is not working: the machine
may sleep while everyone waits for them.

**Platforms.** macOS: `caffeinate -i -w <daemon pid>`, so it ends with the daemon. Linux:
`systemd-inhibit --what=idle --mode=block … sleep infinity`, ended with the daemon. Where
neither exists, the switch says it can't keep this machine awake, and `ask` never asks.

**As built: the shared folder.** `<state dir>/caffeinate/` holds `on` (it holds `hand` when
switched on by hand while nothing worked, until work starts, so every brain waits for that
stretch to end), `declined` ("not now" for this stretch), `asked` (a brain has toasted the
question this stretch: the others show it in the inbox without a toast) and `busy/<brain>`
(holding that brain's daemon pid). `declined` and `asked` go at the stretch's end.

## Left to the builder

- How brains share the switch and each brain's "working" state (a small shared state folder
  under moa's state dir is the expected shape; a brain whose daemon died must not hold the
  machine awake or block the switch from turning off).
- Which daemon runs the keep-awake process (every brain running its own while the switch is
  on is fine: they are harmless together).
- The exact toast and button wording, within the lines above.
- A key for the toggle: none in this PR (the keys are being reviewed in slice 8).
