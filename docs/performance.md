# Performance of the daemon — 2026-12-25

The RULO daemon needs 0.03 % of one core with an idle shell and 1.25 % with ten agents at work. A key
typed while a build floods another pane shows after 1.5 ms (it was 11.9 ms), and a window that nobody
sees no longer gets screens (9 KB/s instead of 953 KB/s).

These numbers are about the daemon: reading the terminals, watching the agents and telling the
clients. **The window was not measured**: drawing with Metal, the time until a frame is on the display
and battery use are outside this benchmark.

## Results

An Apple Silicon Mac with 15 cores, Rust 1.96, `--release`. Other applications were running, with load
averages between 9 and 22, so expect the same or better on a quiet computer. CPU is a share of one core.

| Load | CPU | Memory | Sent to each client |
| --- | ---: | ---: | --- |
| One idle shell | 0.03 % | 8 MB | nothing |
| 20 idle sessions, restored in 97 ms | 0.15 % | 9 MB | 2 KB/s |
| 5 agents at work | 0.79 % | 15 MB | 167 KB/s in 13.5 messages/s |
| 10 agents at work | 1.25 % | 16 MB | 209 KB/s in 13.8 messages/s |
| 5 agents, window and phone | 0.92 % | 14 MB | 175 KB/s in 14 messages/s |
| `yes` floods the pane on screen | 78 % | 22 MB | 953 KB/s in 58 messages/s |
| The same, in a window nobody sees | 69 % | 21 MB | 9 KB/s in 4 messages/s |

`yes` prints as fast as it is read, so most of that CPU is reading it.

| Time until it shows, in ms | Median | p95 | Worst |
| --- | ---: | ---: | ---: |
| A key, nothing else going on | 0.2 | 0.3 | 0.6 |
| A key, a build floods another pane, before | 11.9 | 16.0 | 20.2 |
| A key, a build floods another pane, now | 1.5 | 1.8 | 5.9 |
| A page of scroll after 100 000 lines | 0.1 | 0.1 | — |

100 000 lines are read in 220 ms and take 15 MB: a pane keeps the last 4 000.

With five agents at work for 12 minutes, memory went between 10 and 17 MB after the first one, with one
reading of 30 MB, and ended at 12 MB. It sent about 315 KB/s, more than in the table because the screen
was full by then. An eight-hour day was not tried.

## Goals

| Goal | Result |
| --- | --- |
| CPU of RULO at rest below 1 % | Met by the daemon |
| Input p95 below 16 ms under load | Met by the daemon; the frame that draws it comes on top |
| No sustained growth of memory | Met for 12 minutes |
| No redraw without visible activity | The daemon sends nothing at rest. The window was not measured |
| RULO apart from the agents | The daemon is a process of its own here, and in the *Processes* page |

## Changes

- Broadcasts are at least 16 ms apart, so a key waited behind the output of other panes. Now the first
  change of the pane where the user types goes out at once, 4 ms after the last broadcast at the earliest.
- The window tells the daemon when it is covered, minimized or on another desktop. The daemon then sends
  it what the sessions do, but no screens, and their output wakes nobody. All of it comes when it shows.

## Reproduce

```sh
cargo run --release -p rulo-core --example bench              # everything, about a minute
cargo run --release -p rulo-core --example bench -- idle keys # some: idle agents mirror hidden restore history keys
cargo run --release -p rulo-core --example bench -- soak 60   # an hour, for leaks
```

It starts a daemon of its own with an empty home folder. No agent runs and no quota is spent: a stand-in
called `claude` draws a spinner ten times a second and a line of output twice a second. The
[history search](history-performance.md) has its own measurements.
