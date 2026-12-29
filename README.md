<div align="center">

<img src="assets/AppIcon.png" width="120" alt="RULO logo">

# RULO

**Native, GPU-accelerated terminal built for running AI coding agents side by side.**

Written in Rust · Metal on macOS, wgpu on Linux & Windows · Detached session daemon

[![CI](https://github.com/ForLess01/RULO/actions/workflows/ci.yml/badge.svg)](https://github.com/ForLess01/RULO/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/ForLess01/RULO)](https://github.com/ForLess01/RULO/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey)
![Rust](https://img.shields.io/badge/rust-2024%20edition-orange)

<p>
  <a href="#supervisor">Supervisor</a> ·
  <a href="#visual-tour">Screenshots</a> ·
  <a href="#daemon-performance">Performance</a> ·
  <a href="#installation">Install</a> ·
  <a href="#shortcuts">Shortcuts</a> ·
  <a href="#configuration">Config</a> ·
  <a href="#architecture">Architecture</a>
</p>

<img src="docs/screenshots/agents.png" alt="Claude Code, Codex and a shell side by side, while an answer balloon in the sidebar asks to approve a command for another session" width="920">

</div>

---

Running Claude Code, Codex, Gemini CLI, OpenCode, and Antigravity in parallel usually requires a
terminal, a multiplexer, a notifier daemon, and wrapper scripts. **RULO** combines the terminal
grid, PTYs, detached session manager, agent state detection, supervision tools, and interactive
notifications in one native binary.

| Pillar | What it replaces | How RULO handles it |
| --- | --- | --- |
| **Live Agent State** | Tab-switching and polling | Reads OSC 7501 directly from supported agents (screen fallback otherwise) |
| **Zero-Switch Replies** | Jumping tabs for approvals | Sidebar answer balloons + interactive macOS banners with action buttons |
| **Built-in Supervisor** | Manual diffing, logs, and scripts | 9-page sheet (`⇧⌘S`) for transcripts, checks, checkpoints, conflicts, quota, and tasks |
| **Detached Daemon** | `tmux` + fragile wrappers | `rulo --daemon` owns PTYs across window restarts and mirrors them to your phone |

---

## Agent Awareness & Notifications

| Capability | Behavior | Trigger / Default |
| --- | --- | --- |
| **Session sidebar** | Groups sessions by repository with live status lines, elapsed time, token count, filters (`All`, `Waiting`, `Working`), and search. | `⌘F` search · `⌘B` compact rail |
| **Direct status protocol** | Claude Code, Codex, OpenCode, and Antigravity report `Working`, `Waiting`, `Done`, `Failed`, and `Rate limited` via OSC 7501; others are parsed from screen output. | Automatic |
| **Working pane animations** | Twenty GPU shader styles for active agent panes — border outlines (*Aurora*, *Liquid*, *Mercury*, *Prism*, *Electric*, *Pixels*, *Pulse*, *Comet*, *Dither*), minimal HUD corners (*Brackets*), atmospheric edge glow (*Horizon*), corner presence (*Orb*), and full-pane backdrops behind text (*Silk*, *Neuro*, *Rays*, *Contour*, *Mesh*, *Threads*, *Scanner*, *Ripple*) — with live **Position**, **Intensity**, **Speed**, and **Scale** controls in *Settings › Panes* (respects Reduced Motion). | `working-animation-style = aurora` |
| **Stall detection** | Watches transcript tokens, file writes, CPU, running commands (3× grace window), and reconnections—never the spinner—before surfacing *No visible progress* with *Keep Waiting* / *Interrupt*. | `stall-minutes = 8` (`0` disables) |
| **Sidebar answer balloons** | When a background agent asks a numbered prompt, a countdown balloon appears next to its row with clickable options. Expires without answering; pauses on hover. | `answer-balloon-seconds = 12` · `⇧⌘O` recall |
| **Interactive banners** | Approve prompts, select numbered options, or type quick replies from macOS Notification Center. Per-agent custom sounds. | Enabled by default |
| **Activity & Focus modes** | *Activity* collects pending decisions and finished sessions; *Focus* isolates the active pane with a slim rail and restores your layout afterward. | `⇧⌘I` Activity · `⇧⌘Y` Focus |
| **Away briefing** | Returning to a session after 15+ minutes shows objective, completed work, pending items, and blockers locally (zero tokens spent). Also works in `rulo mirror`. | `briefing = true` |
| **Continue after limit** | Sends `continue` one minute after a rate-limit window resets (never sends unfinished drafts; defers to Claude Code's built-in resume). | Off by default (`continue-after-limit`) |

---

## Supervisor

Open with **`⇧⌘S`**, ***View › Supervisor***, the **sidebar footer button** (shows total conflict
count), or ***Supervise*** in a session's context menu. Reads local Claude Code and Codex
transcripts directly—nothing leaves your machine and no model tokens are spent.

First-time users get an **interactive 6-step visual guide** with spotlight overlays and anchored
balloons (replay anytime via **`? Guide`** in the header or **`?`**).

```mermaid
flowchart LR
    S["Supervisor (⇧⌘S)"] --> ST["Per-Session Tools"]
    S --> WS["Workspace Tools"]

    ST --> P1["Session — objective, edits, failing cmds"]
    ST --> P2["Context — compaction reminder & handoff"]
    ST --> P3["Checks — real test/lint verification"]
    ST --> P4["Checkpoints — pre/post-turn snapshots"]

    WS --> W1["Conflicts — files, branches, ports, worktrees"]
    WS --> W2["Processes — CPU, RAM, ports, orphan MCPs"]
    WS --> W3["Usage — 5h/weekly quota & burn pace"]
    WS --> W4["Tasks — queued runs with dependencies"]
    WS --> W5["Agents — versions & feature matrix"]
```

### Per-Session Pages

| Page | Purpose | Key Actions |
| --- | --- | --- |
| **Session** | Live status, objective, failing commands, edited files, and context usage from the transcript. | *Go to Session*, *Review Changes* |
| **Context** | Curated instructions, decisions, and pending work when an agent compacts or hits a limit. Filters secret-like strings automatically. | *Remind agent*, *Continue* (hand off to another agent), *Add to Tasks*, *Copy as Markdown* |
| **Checks** | Marks finished work *Verified*, *Unverified*, *Checks failed*, *Outdated*, or *Review needed* based on full commands over current files (Rust, Node, Python, Go, Flutter, Dart, Swift). | *Run All*, *Run*, custom check commands |
| **Checkpoints** | Pre- and post-turn repository snapshots (uncommitted edits included), stored outside Git history, skipping secrets and files > 5 MB. | *Compare*, *Restore File*, *Restore All*, *New Branch* |

### Workspace Pages

| Page | Purpose | Key Actions |
| --- | --- | --- |
| **Conflicts** | Detects two agents editing one file, external file edits, branch switches, port collisions, same-folder work, and overlapping worktrees. | *Compare Changes*, *Create Worktree*, *Dismiss* |
| **Processes** | Lists child processes per session (CPU, RAM, ports), duplicate MCP servers, and orphans left by closed sessions. Protects shared services (`tmux`, Docker, DBs). | Two-click *End Process* |
| **Usage** | 5-hour and weekly quota windows, hourly burn pace, anomaly alerts, and token breakdown by session, project, and model. | Identifies agents with spare quota |
| **Tasks** | Queue work with target agent, model, priority, and dependencies. Never auto-starts unless explicitly enabled (`start-tasks`, max `tasks-at-once`, 1 per folder). | *Start*, *Let Them Start*, edit dependencies |
| **Agents** | Installed CLI versions, version changes, and verified feature compatibility per agent. | *Copy Diagnostics*, *Copy Screen* (redacted) |

**Inline review & isolation:** Press **`⇧⌘G`** (or click `+412 -96` on the active tab) for a live
read-only diff panel with *Mention in Prompt*. Right-click any project or tab › ***New Worktree
Tab*** to isolate an agent on its own branch and folder ([worktree hooks](#worktrees)).

---

## Visual Tour

### Supervisor: Visual Guide & Context Handoff

<table>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/supervisor-guide.png" alt="Supervisor interactive visual guide spotlighting Session tools with an anchored tutorial balloon">
      <p align="center"><sub><b>Visual Guide (<code>? Guide</code>)</b> — 6-step spotlight tour with anchored balloons on first open.</sub></p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/supervisor.png" alt="Supervisor Context page showing compaction reminder, handoff targets with remaining quota bars, and curated instructions">
      <p align="center"><sub><b>Context &amp; Handoff</b> — Remind compacted agents or continue in another agent with quota bars.</sub></p>
    </td>
  </tr>
</table>

### Quota Pace & Activity Triage

<table>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/usage.png" alt="Supervisor Usage page in daylight theme comparing 5-hour and weekly quotas for Claude Code and Codex">
      <p align="center"><sub><b>Usage (Daylight)</b> — Provider quotas, hourly burn rate, and sudden-spike warnings.</sub></p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/activity.png" alt="Activity sidebar listing sessions waiting for review and completed sessions">
      <p align="center"><sub><b>Activity Mode (<code>⇧⌘I</code>)</b> — Triage pending approvals and finished sessions in one list.</sub></p>
    </td>
  </tr>
</table>

### Terminal Experience & Chrome

<table>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/command-bar.png" alt="Optional Warp-style command bar grouping commands and output">
      <p align="center"><sub><b>Command Bar</b> — Optional input bar with syntax highlighting, history search, and grouped blocks.</sub></p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/light-rail.png" alt="Daylight theme with minimized sidebar rail">
      <p align="center"><sub><b>Compact Rail (<code>⌘B</code>)</b> — Slim project rail with live status, quota rings, and Supervisor access.</sub></p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/settings-panes.png" alt="Panes settings tab showing the Animate Working Agents live 5x4 picker with 20 GPU shader styles">
      <p align="center"><sub><b>Working-Agent Animations</b> — Live 5×4 gallery of 20 border, corner, horizon, orb, and full-pane GPU shaders in <i>Settings › Panes</i>.</sub></p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/settings.png" alt="Notifications settings tab with answer balloons and per-agent sound selectors">
      <p align="center"><sub><b>Notifications &amp; Sounds</b> — Live toggles for macOS banners, answer balloons, and per-agent sounds.</sub></p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/menu.png" alt="Native-style right-click context menu on a terminal pane">
      <p align="center"><sub><b>Context Menus</b> — Real keybinds in pane, tab, session, project, and quota-ring menus.</sub></p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/update.png" alt="Update notice in the sidebar with release notes and Homebrew upgrade action">
      <p align="center"><sub><b>In-App Updates</b> — Sidebar update notice with release notes and one-click Homebrew upgrade.</sub></p>
    </td>
  </tr>
</table>

<details>
<summary>More visuals: 9 Dock/app icon variants</summary>
<br>
<p align="center">
  <img src="docs/app-icons.png" alt="Nine app icon variants: classic, ocean, sunset, forest, rose, flat, line, paper, and neon" width="760">
</p>
</details>

<sub>All screenshots are rendered directly from the Metal pipeline using sample workspace data.</sub>

---

## Terminal & Remote Capabilities

- **Detached daemon, session restore & undo close:** PTYs live in `rulo --daemon`. Close and reopen
  the window without losing running processes. After a full restart, tabs, splits, and agent chats
  (including Claude Code, Codex, OpenCode, and Antigravity) restore automatically
  (`restore-sessions = true`). Press **`⇧⌘T`** (`Ctrl+Shift+Z` on Linux/Windows) to reopen the last
  closed pane, tab, or project—up to 20 steps back, persisted across restarts.
- **Scroll-anchored text selection:** Terminal selections stay anchored to logical lines while output
  scrolls, extend past viewport edges when dragging or scrolling, and copy the exact selected range.
- **Clean agent environment:** Strips inherited `NO_COLOR` and stale proxy variables when RULO is
  launched from another tool so agent TUIs keep full color.
- **GPU rendering, shaders & themes:** CoreText glyph atlas + Metal on macOS (optional native Liquid
  Glass on macOS 26+), wgpu elsewhere. Twenty live working-agent GPU shaders across borders, HUD
  corners, horizon glow, corner orb, and full-pane backdrops behind text, 12 built-in themes, custom
  accent/tint, 9 macOS Dock/bundle icons, binary split trees with zoom, and hover file/image
  previews.
- **Phone & SSH mirror (`rulo mirror`):** Connects any terminal or mobile SSH client (Moshi, Blink,
  Termius) to the live daemon with a phone home screen, tappable action bar, session picker, quick
  agent launcher, Split View, and optional Moshi push alerts (`rulo push setup`). See
  [`docs/remote-access.md`](docs/remote-access.md).

---

## Daemon Performance

Measured on Apple Silicon (15 cores, Rust 1.96 `--release`, daemon process; full report in
[`docs/performance.md`](docs/performance.md)):

| Scenario | Daemon CPU (1 core) | RSS Memory | IPC to Client |
| --- | ---: | ---: | --- |
| 1 idle shell | **0.03 %** | 8 MB | 0 B/s |
| 20 idle sessions (restored in 97 ms) | **0.15 %** | 9 MB | 2 KB/s |
| 5 agents actively working | **0.79 %** | 15 MB | 167 KB/s (13.5 msg/s) |
| 10 agents actively working | **1.25 %** | 16 MB | 209 KB/s (13.8 msg/s) |
| 5 agents + desktop window + phone mirror | **0.92 %** | 14 MB | 175 KB/s (14 msg/s) |
| `yes` flood (visible vs. occluded window) | 78 % / 69 % | 22 MB / 21 MB | **953 KB/s → 9 KB/s** |

```mermaid
xychart-beta
    title "Key-to-Display Latency Under Load (ms, lower is better)"
    x-axis ["Idle (median)", "Idle (p95)", "Build Flood Before (median)", "Build Flood Now (median)", "Build Flood Now (p95)"]
    y-axis "Milliseconds" 0 --> 18
    bar [0.2, 0.3, 11.9, 1.5, 1.8]
```

- 100,000 lines parsed in **220 ms** (15 MB RAM; each pane keeps 4,000 lines of scrollback, 0.1 ms page scroll).
- 12-minute soak test with 5 active agents stabilized at **12 MB** RSS.

---

## Supported Agents & Platforms

<table>
  <tr>
    <td valign="top" width="45%">

| Agent | Process | Status Protocol |
| --- | --- | --- |
| Claude Code | `claude` | OSC 7501 + transcript |
| Codex | `codex` | OSC 7501 + transcript |
| OpenCode | `opencode` | OSC 7501 |
| Antigravity | `agy` | OSC 7501 |
| Gemini CLI | `gemini` | Screen parser |
| Anything else | shell | Regular terminal |

  </td>
  <td valign="top" width="55%">

| Platform | Status |
| --- | --- |
| **macOS 14+ (Apple Silicon)** | Primary target: Metal, native notifications, Dock badge & icon, Liquid Glass (macOS 26+) |
| **Linux (x86_64)** | wgpu renderer, desktop notifications (experimental) |
| **Windows (x86_64)** | wgpu renderer, loopback IPC (experimental) |

  </td>
  </tr>
</table>

---

## Installation

### macOS — Homebrew Cask (recommended)

```sh
brew install --cask forless01/tap/rulo
```

Upgrade with `brew update && brew upgrade --cask rulo`, then reopen the window (running sessions
stay alive in the daemon).

### Prebuilt Releases

Download archives and `SHA256SUMS` from [GitHub Releases](https://github.com/ForLess01/RULO/releases).
On macOS, clear the download quarantine before first launch:

```sh
xattr -dr com.apple.quarantine /Applications/RULO.app
```

<details>
<summary>Build from source (macOS, Linux, Windows)</summary>

Requires a recent stable [Rust toolchain](https://rustup.rs).

**macOS:**
```sh
git clone https://github.com/ForLess01/RULO.git
cd RULO
scripts/bundle-macos.sh release     # builds and signs dist/RULO.app
open dist/RULO.app
```

**Linux (Debian/Ubuntu dependencies shown):**
```sh
sudo apt-get install pkg-config libx11-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libfontconfig1-dev
scripts/bundle-linux.sh release     # outputs dist/rulo-linux
dist/rulo-linux/bin/rulo
```

**Windows:**
```powershell
./scripts/bundle-windows.ps1 release   # outputs dist/rulo-windows
```

**Direct dev run:**
```sh
cargo run -p rulo-app --release
```

</details>

---

## Shortcuts

Default macOS bindings (on Linux/Windows most use `Ctrl+Shift` instead of `⌘`, `Alt+1…9` for tabs,
and `Ctrl+=`/`Ctrl+-` for font size; full table in [`crates/rulo-core/src/config.rs`](crates/rulo-core/src/config.rs)):

| Group | Action | Shortcut |
| --- | --- | --- |
| **Supervision** | Open / close Supervisor | `⇧⌘S` (`?` replays visual guide) |
| | Review uncommitted changes | `⇧⌘G` (`↑` `↓`, `Space`, `↩` mention, `Esc`) |
| | Activity mode / return | `⇧⌘I` |
| | Focus mode / restore | `⇧⌘Y` |
| | Jump to next waiting agent | `⇧⌘A` |
| | Keyboard answers, hidden tabs & quotas | `⇧⌘O` (`⇥` / arrows, `↩`, `Esc`) |
| **Tabs & Splits** | New tab / New project | `⌘T` / `⌘N` |
| | Split vertically / horizontally | `⌘D` / `⇧⌘D` |
| | Close pane / tab | `⌘W` / `⇧⌘W` |
| | Reopen what was closed last | `⇧⌘T` |
| | Focus pane / Zoom pane / Equalize | `⌥⌘` + arrows · `⇧⌘↩` · `⌃⌘=` |
| | Switch tab 1–9 / Prev / Next | `⌘1`…`⌘9` · `⇧⌘[` / `⇧⌘]` |
| **Navigation** | Toggle sidebar / Search sessions | `⌘B` / `⌘F` |
| | Previous / next agent | `⌥⌘K` / `⌥⌘J` |
| | Font size | `⌘=` / `⌘-` |

---

## Configuration

RULO reads `~/.config/rulo/config` (Ghostty-style `key = value`, created on first launch; most
options are editable live in Settings):

```ini
theme = midnight
accent-color = "#7aa2f7"
terminal-bg-tint = 0.05
app-icon = ocean
liquid-glass = false               # macOS 26+ (glass-style: regular|clear, glass-tone: theme|light|dark, glass-level: 1..3)

notify-focused-approvals = true
notify-on-stalled = true
stall-minutes = 8                  # 0 disables stall notices
answer-balloons = true
answer-balloon-seconds = 12        # 4..60

restore-sessions = true
briefing = true                    # away summary after 15+ min
continue-after-limit = false       # auto-continue after quota reset
start-tasks = false                # auto-start queued Supervisor tasks
tasks-at-once = 2                  # 1..10
checkpoints = true                 # pre/post-turn repo snapshots
checkpoint-days = 7
checkpoint-megabytes = 500
check-for-updates = true

working-animation = true           # GPU animation for panes whose agent is working
working-animation-style = aurora   # aurora | liquid | pixels | pulse | comet | mercury | silk | neuro | rays | contour | prism | electric | brackets | horizon | dither | orb | mesh | threads | scanner | ripple
working-animation-position = bottom # bottom | top | left | right | center
working-animation-intensity = 1.00 # 0.30..1.60
working-animation-speed = 1.00     # 0.40..2.40
working-animation-scale = 1.00     # 0.50..1.60
right-click-action = menu          # menu | paste | select
macos-option-as-alt = left         # false | left | right | true

# Remap or unbind any shortcut ("text:" sends raw terminal bytes)
keybind = super+d=split_vertical
keybind = super+k=text:\x0c
```

Full option reference and design notes live in [`CONTEXT.md`](CONTEXT.md).

<details id="worktrees">
<summary><b>Worktrees</b> — automatic setup hook (<code>worktree-setup</code>) &amp; safety rules</summary>

*New Worktree Tab* creates `my-app.worktrees/my-app-1` beside `my-app` on a new branch
`worktree-1`. Configure one local hook (read only from your config, never from a repo) to copy
ignored files or assign ports:

```ini
worktree-setup = ~/bin/prepare-worktree.sh
```

| Environment Variable | Value |
| --- | --- |
| `RULO_WORKTREE_SOURCE` | Original repository path |
| `RULO_WORKTREE_PATH` | New worktree path |
| `RULO_WORKTREE_BRANCH` | Created branch name |
| `RULO_WORKTREE_NUMBER` | Numeric index (useful for ports/DBs) |

```sh
#!/bin/sh
cp "$RULO_WORKTREE_SOURCE/.env" .
echo "PORT=$((3000 + RULO_WORKTREE_NUMBER))" >> .env
createdb "my_app_$RULO_WORKTREE_NUMBER"
npm install
```

*Remove Worktree…* asks before deleting, closes its tabs, and refuses while there are uncommitted
changes, detached commits, nested worktrees, active submodules, Git locks, or a working agent.

</details>

---

## Architecture

The GUI is a thin client. A detached `rulo --daemon` owns every PTY, agent detector, and
supervision engine, streaming per-pane deltas over a local socket (Unix socket on macOS/Linux,
authenticated loopback TCP on Windows).

```mermaid
flowchart LR
    subgraph Daemon["rulo --daemon (detached)"]
        PTY["PTYs & alacritty_terminal (rulo-core)"]
        AGT["Agent State & Prompt Parser (rulo-agents)"]
        SUP["Supervisor Engine (transcripts, checks, checkpoints, conflicts)"]
        PTY <--> AGT
        PTY <--> SUP
    end

    IPC(("Local IPC delta stream"))
    Daemon <--> IPC

    IPC <--> GUI["Native GPU Window — Metal / wgpu (rulo-app)"]
    IPC <--> MIR["Phone & SSH Mirror — rulo mirror (rulo-mirror)"]
    GUI --> NOT["OS Notifications & Sounds (rulo-notify)"]
```

| Crate | Responsibility |
| --- | --- |
| [`rulo-core`](crates/rulo-core) | Terminal grid (`alacritty_terminal`), PTYs (`portable-pty`), split tree, themes, config, supervision data, and session daemon IPC |
| [`rulo-agents`](crates/rulo-agents) | Agent detection, OSC 7501 & screen state machine, numbered prompt extraction, failure and rate-limit classifiers |
| [`rulo-notify`](crates/rulo-notify) | Native notifications (`UNUserNotificationCenter` on macOS, `notify-rust` elsewhere), action routing, and per-agent sounds |
| [`rulo-mirror`](crates/rulo-mirror) | `rulo mirror`: interactive terminal client for phone/SSH with phone home, tappable bar, session picker, and Split View |
| [`rulo-app`](crates/rulo-app) | Native windowing (`winit` + AppKit), Metal/wgpu renderers, CoreText glyph atlas, Supervisor UI, and offscreen Metal UI gallery |

---

## Development

```sh
TMPDIR=/tmp cargo test --workspace                  # unit & integration tests (short TMPDIR for macOS Unix sockets)
cargo run --release -p rulo-core --example bench    # daemon load & latency benchmark
cargo clippy --workspace --all-targets
cargo fmt --all
```

Contributions are welcome—please read [`CONTRIBUTING.md`](CONTRIBUTING.md) first.

## Credits & License

- Built on [alacritty_terminal](https://github.com/alacritty/alacritty),
  [portable-pty](https://github.com/wez/wezterm/tree/main/pty),
  [winit](https://github.com/rust-windowing/winit),
  [resvg](https://github.com/linebender/resvg), and
  [Symbols Nerd Font](https://www.nerdfonts.com) (MIT).
- Claude, Codex, Gemini, OpenCode, and Antigravity are trademarks of their respective owners.
  RULO is an independent project.
- Licensed under [MIT](LICENSE) © Rendo.
