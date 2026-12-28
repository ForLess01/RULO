<div align="center">

<img src="assets/AppIcon.png" width="128" alt="RULO logo">

# RULO

**A native, GPU-accelerated terminal built for running AI coding agents side by side.**

Written from scratch in Rust. Metal on macOS, wgpu elsewhere.

[![CI](https://github.com/ForLess01/RULO/actions/workflows/ci.yml/badge.svg)](https://github.com/ForLess01/RULO/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/ForLess01/RULO)](https://github.com/ForLess01/RULO/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey)
![Rust](https://img.shields.io/badge/rust-2024%20edition-orange)

<img src="docs/screenshots/agents.png" alt="Claude Code, Codex and a shell side by side, while a balloon in the sidebar asks to approve a command for another session" width="900">

</div>

---

Running Claude Code, Codex, Gemini CLI, OpenCode and Antigravity in parallel usually means a
terminal, a multiplexer, a notifier daemon and a handful of wrapper scripts. RULO puts all of
it in one native app: the terminal grid, the PTYs, the session manager, agent state detection
and interactive notifications live together, so you always know which agent is working, which
one is waiting for you, and which one just finished.

## Features

- **Agent-aware sessions.** RULO recognises each agent from the pane's foreground process and
  tracks its state live: `Working`, `Waiting` (approval or input needed), `Done`, `Failed`
  and `Rate limited`.
- **Sidebar built for agents.** Sessions are grouped by repository, with filter pills
  (`All`, `Waiting`, `Working`), live status lines, elapsed time and search (`⌘F`).
- **Status from the agent itself.** Claude Code, Codex, OpenCode and Antigravity report their status
  (OSC 7501) and RULO takes them at their word. The others are read from the screen.
- **Notices when nothing moves.** An agent that says it works, but shows no sign of it for 8 minutes, reads
  *No visible progress* and sends a notice with *Keep Waiting* and *Interrupt*. RULO looks at its text,
  tokens, files, CPU and running commands, not at the spinner, gives a running command three times as
  long, and counts how often it had to reconnect. It never calls an agent frozen, because a long build
  looks the same. `stall-minutes` changes the wait.
- **Supervisor.** `⇧⌘S`, *View › Supervisor*, the warning sign at the bottom of the sidebar, or *Supervise* in the
  menu of a session, tells what each agent was asked, the files it edited, the commands that still fail and how full its context is. It is read from the transcript that
  Claude Code and Codex keep on your computer; nothing leaves it and no tokens are spent. The first time you open it, an interactive visual guide walks through each area with anchored balloons (replayable anytime via *? Guide* or `?`).
- **Done is not verified.** Next to a finished agent RULO says *Verified*, *Unverified*, *Checks failed*, *Outdated
  checks* or *Review needed*. It goes by the commands that really passed, whole and over the files as they are
  now, not by what the agent says: `cargo test | tail` proves nothing. The *Checks* page of the Supervisor
  lists what was verified and by whom, and runs the tests, linter and formatter of the project, or commands of
  your own, when you ask. It knows Rust, Node, Python, Go, Flutter, Dart and Swift projects.
- **How long the quota lasts.** The rings stay as they are; pointing at one also tells the recent use in
  points an hour, how long the rest lasts, the risk of running out before it resets and how many agents work.
  The *Usage* page has the last day, week and month, the tokens by project, model and session, and which
  other agent has room. Every number says whether the provider told it, a transcript counts it or RULO
  estimates it, and a quota that falls several times faster than usual is pointed out in the sidebar.
- **Go on in another agent.** When an agent reaches its limit, the *Context* page of the Supervisor has the
  objective, your instructions, the decisions, the changed files, the checks and what is left, and opens Codex,
  Gemini, Antigravity, OpenCode or Claude Code with it in the prompt. You read it first, leave out what should
  not travel, add what is missing, and nothing is sent until you press Enter. Files that hold secrets are not
  listed, and texts that look like passwords or keys are hidden. *Copy as Markdown* takes it anywhere else.
- **It compacted, and forgot.** After an agent compacts its conversation RULO tells how many of your
  instructions and decisions are at risk, and *Remind agent* puts them back in the prompt. An instruction stays
  until you take it out.
- **While you were away.** Back in a session after 15 minutes or more, a card tells the objective, what was
  done, what is pending and what needs you, without spending a token. It also shows in `rulo mirror`. Turn it
  off in Settings › Panes or with `briefing = false`.
- **Tasks that wait their turn.** Write down what is pending in the *Tasks* page, or add a session's context to
  it when its agent reached the limit. Each task has an agent (or any with quota), a model, a priority and the
  tasks that go first, and says what it waits for. *Start* opens the agent in its own tab, without taking you
  there, and sends the task. RULO starts none by itself unless you press *Let Them Start* (`start-tasks`), and
  then at most two at once (`tasks-at-once`), one per folder, with quota left and enough free memory.
- **What works with each agent.** Agents change without notice. The *Agents* page has the installed version of
  each, the one before it, and what was seen to work with it: its status, its questions, its quota, what it did
  and reopening its conversation. When an update breaks one of them it says so and what RULO uses instead.
  *Copy Diagnostics* and *Copy Screen* write a report without your name, your folders or known kinds of
  secrets. Nothing is sent anywhere.
- **Checkpoints.** RULO keeps a copy of the repository before and after each turn of an agent, uncommitted work
  included. The *Checkpoints* page of the Supervisor compares any of them with now, brings back one file or
  everything, or makes a branch from it. They live in RULO's own folder, never in your Git history, skip files
  that hold secrets or are over 5 MB, and go away after 7 days or 500 MB for each repository.
- **Agents out of each other's way.** RULO tells you when two agents edit the same file, when something else
  changes a file an agent is working on, when the branch changes under one, and when they want the same port.
  The *Conflicts* page of the Supervisor says who is involved and offers *Compare Changes*, *Create Worktree*
  and *Continue*. The warning sign at the bottom of the sidebar opens it at any time and counts what is there,
  also what is not urgent enough for a notice. An edit is only attributed to an agent whose transcript records it.
- **Processes under control.** The *Processes* page of the Supervisor shows what every session runs, with memory,
  CPU and ports, the MCP servers that run more than once, and the ones left behind when a session closed.
  *Close* asks for a second click and never touches shared services such as tmux, Docker or a database.
- **Chats that come back.** After an update, a crash or a restart, RULO opens your tabs and splits
  again, with each agent in the chat it had. The flags an agent was started with do not come back, so
  one that skipped permission checks asks again. `restore-sessions = false` turns this off.
- **Goes on when the limit resets.** An agent stopped at its usage limit shows when it resets. Turn on
  Settings › Panes › *Continue When a Limit Resets*, or right-click the session, and RULO sends it
  `continue` a minute later. It is off by default because it spends your quota while you are away, and it
  never sends text you left in the prompt. Claude Code has its own option, and RULO stays out of its way.
- **Review before you trust.** `⇧⌘G`, or a click on the `+412 -96` of the active tab, shows what changed since the
  last commit, new files included, and follows the agent while it works. It only reads, and
  *Mention in Prompt* hands the file to the agent without sending anything.
- **Worktrees when you want them.** Right-click a project or a tab › *New Worktree Tab* opens a second
  folder of the repository, on its own branch, so two agents do not write over each other. RULO never
  makes one by itself. `worktree-setup` runs your own command in it, for the files and ports that Git does
  not carry ([details](#worktrees)). *Remove Worktree…* refuses while there is uncommitted work.
- **Activity and Focus.** Activity (`⇧⌘I`) lists pending decisions and finished sessions, and
  Return to workspace restores the original pane and its draft. Focus (`⇧⌘Y`) temporarily shows
  just the active pane and a narrow sidebar. Restore brings back the previous layout.
- **Answers from the sidebar.** When an agent in another tab asks something with numbered
  choices, a balloon next to its session shows the command and the choices as buttons. Its
  outline counts down 12 seconds and pauses under the pointer; when it runs out nothing is
  answered. Hover the session, or press `⇧⌘O`, to bring it back. Settings › Notifications
  changes that time or turns balloons off.
- **Alerts you can see.** A session that waits, fails or finishes tints its row and its tab,
  moving for a few seconds at first. The tint of a finished one goes when you open it.
- **Interactive notifications.** On macOS, approve a prompt, pick a menu option or type a
  quick reply straight from the notification banner. Numbered menus show their choices
  even in the focused pane by default. Turn this off in Settings › Notifications.
  Other focused alerts use sound only. Each agent has its own sound.
- **Update notices.** RULO asks GitHub a few times a day whether a newer version is out and shows
  it above the sidebar footer. It sends nothing about you. Turn it off in Settings › General.
- **Appearance.** Choose Light or Dark, or select a custom palette. On macOS 26+ with
  Metal, Settings › Appearance also offers native Liquid Glass for the toolbar, sidebar
  and floating panels. It starts off and may increase GPU and battery use.
- **Quota rings.** The sidebar footer shows what is left of each agent's usage windows
  (5-hour, weekly) as rings with their numbers. Click a ring to launch the agent. Choose which
  agents appear in Settings › General. OpenCode is off at first: its quota needs a browser cookie.
- **Minimized sidebar.** `⌘B` shrinks it to a slim rail that keeps the sessions under their
  project, each with its live status.
- **Optional command bar.** Switch the input mode in Settings to write commands in a bar at the
  bottom, with syntax highlighting, history search and completions, and to group each command
  with its output so you can copy, edit or run it again.
- **Hover previews.** Point at a link or a file path in the terminal to preview it, with
  highlighted code and images.
- **Sessions that survive restarts.** PTYs live in a background `rulo --daemon`. Quit the
  window and every session keeps running; reopen RULO and it re-attaches.
- **Fast rendering.** A Metal renderer with a CoreText glyph atlas on macOS and a wgpu backend
  on other platforms. Output is coalesced into frames and only changed panes are sent to the
  UI.
- **Splits and tabs.** Binary split tree, zoom, pane focus and resizing, all keyboard driven.
- **Themes.** 12 built-in themes (`rulo-dark`, `midnight`, `arctic`, `solar-dark`, `ember`,
  `vampire`, `neon-city`, `mocha`, `graphite`, `rosewood`, `daylight`, `paper`), plus accent
  colour and background tint, all live in Settings › Appearance.
- **App icon variants.** Nine icons to choose from. On macOS the choice applies to the Dock
  and to the app bundle, so Finder and Spotlight show it too.
- **Right-click menus.** Panes, tabs, sessions, projects and agent rings each have their own
  menu, with your real shortcuts and arrow-key control. The right-click action on a pane is
  configurable.
- **Ghostty-style config** with fully remappable keybindings.

<div align="center">
<img src="docs/app-icons.png" alt="App icon variants: classic, ocean, sunset, forest, rose, flat, line, paper and neon" width="760">
</div>

## Screenshots

Open **Supervisor** with `⇧⌘S`. In **Context**, compare the remaining quota of each agent and choose which
points to share. *Unknown* means the agent has not reported a quota. You can scroll the list of open
sessions without losing your place on the page.

<img src="docs/screenshots/supervisor.png" alt="Supervisor showing a compacted conversation, four handoff options with quota indicators and the instructions selected for sharing" width="900">

**Usage** shows each quota window, when it resets and which estimates come from recent activity:

<img src="docs/screenshots/usage.png" alt="Supervisor in the daylight theme comparing five-hour and weekly quotas for Claude Code and Codex, with a warning about unusually fast usage" width="900">

Activity gathers what needs you and what has finished:

<img src="docs/screenshots/activity.png" alt="The Activity sidebar lists two sessions that need review and one that has finished" width="900">

A new version shows above the sidebar footer:

<img src="docs/screenshots/update.png" alt="The update notice in the sidebar with its menu: what is new, copy the Homebrew command, skip this version" width="900">

Notification settings, with the answer balloons:

<img src="docs/screenshots/settings.png" alt="The Notifications tab of Settings with switches for alerts, answer balloons and sounds" width="900">

Command bar, with each command grouped with its output:

<img src="docs/screenshots/command-bar.png" alt="Three commands with their output above the command bar, where a git push is being typed" width="900">

Right-click menu on a pane:

<img src="docs/screenshots/menu.png" alt="Right-click menu with copy, paste, split and close actions and their shortcuts" width="900">

Light theme with the sidebar minimized:

<img src="docs/screenshots/light-rail.png" alt="RULO in the daylight theme with the slim sidebar rail" width="900">

The screenshots use sample data.

## Supported agents

| Agent | Detected as |
| --- | --- |
| Claude Code | `claude` |
| Codex | `codex` |
| Gemini CLI | `gemini` |
| OpenCode | `opencode` |
| Antigravity | `agy` |
| Any other program | a regular shell session |

## Platform support

| Platform | Status |
| --- | --- |
| macOS 14+ (Apple Silicon) | Primary target: Metal renderer, native notifications, Dock badge and icon |
| Linux (x86_64) | Builds and runs with the wgpu backend; desktop notifications; experimental |
| Windows (x86_64) | Builds and runs with the wgpu backend; experimental |

CI builds and tests all three on every push.

## Installation

### Homebrew (macOS, Apple Silicon)

```sh
brew install --cask forless01/tap/rulo
```

To update, run `brew update && brew upgrade --cask rulo`, then close the RULO window and open it again. Your
sessions keep running in the background process. If a new version cannot talk to that process,
RULO says so and asks you to restart it, which closes the open sessions.

RULO is not notarized by Apple, so the cask clears the download quarantine that would block its
first launch.

### Downloads

[GitHub Releases](https://github.com/ForLess01/RULO/releases) has archives for macOS (Apple
Silicon), Linux (x86_64) and Windows (x86_64), with their checksums in `SHA256SUMS`. On macOS,
allow the first launch of a downloaded copy with:

```sh
xattr -dr com.apple.quarantine /Applications/RULO.app
```

To build from source you need a recent stable [Rust toolchain](https://rustup.rs).

### macOS from source

```sh
git clone https://github.com/ForLess01/RULO.git
cd RULO
scripts/bundle-macos.sh release     # builds and ad-hoc signs dist/RULO.app
open dist/RULO.app
```

Move `dist/RULO.app` to `/Applications` if you like.

### Linux from source

Install the desktop development packages (Debian/Ubuntu names shown), then bundle:

```sh
sudo apt-get install pkg-config libx11-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libfontconfig1-dev
scripts/bundle-linux.sh release     # outputs dist/rulo-linux
dist/rulo-linux/bin/rulo
```

### Windows from source

```powershell
./scripts/bundle-windows.ps1 release   # outputs dist/rulo-windows
```

### Running from source

```sh
cargo run -p rulo-app --release
```

## Usage

Open RULO and start agents the way you normally would: run `claude`, `codex`, `gemini`, etc.
in any pane. RULO picks them up automatically.

### Default shortcuts (macOS)

| Action | Shortcut |
| --- | --- |
| New tab / session | `⌘T` |
| New project | `⌘N` |
| Split vertically / horizontally | `⌘D` / `⇧⌘D` |
| Close pane / tab | `⌘W` / `⇧⌘W` |
| Focus pane | `⌥⌘` + arrows |
| Zoom pane | `⇧⌘↩` |
| Focus / restore workspace | `⇧⌘Y` |
| Activity / return to workspace | `⇧⌘I` |
| Review the changes of a session | `⇧⌘G`, then `↑` `↓`, `space`, `↩` to mention the file, `esc` |
| Answers, hidden tabs and quotas from the keyboard | `⇧⌘O`, then `⇥` or arrows, `↩`, `esc` |
| Equalize splits | `⌃⌘=` |
| Select tab 1–9 | `⌘1` … `⌘9` |
| Previous / next tab | `⇧⌘[` / `⇧⌘]` |
| Toggle sidebar | `⌘B` |
| Search sessions | `⌘F` |
| Jump to the next waiting agent | `⇧⌘A` |
| Previous / next agent | `⌥⌘K` / `⌥⌘J` |
| Font size | `⌘=` / `⌘-` |

On Linux and Windows most shortcuts use `Ctrl+Shift` instead of `⌘` (for example `Ctrl+Shift+T`
for a new tab), `Alt+1…9` selects tabs, and `Ctrl+=` / `Ctrl+-` change the font size. The full
tables are in [`crates/rulo-core/src/config.rs`](crates/rulo-core/src/config.rs).

### From your phone

`rulo mirror` connects any terminal to the running RULO, so an SSH client on your phone
(Moshi, Blink, Termius...) gets the same tabs, splits, chats and agents as the desktop app,
with a tappable bottom bar, a searchable session/project picker, a quick agent launcher, and
optional Split View. On a phone it starts at a list of your sessions, the ones that need you
first; tap one to open it and answer the agent with a button. The pane size follows whichever device you typed on last (`rulo attach`
remains as an alias). `rulo push setup` adds optional notifications on the phone through
Moshi. Setup and keys are in [`docs/remote-access.md`](docs/remote-access.md).

## Configuration

RULO reads `~/.config/rulo/config`, using Ghostty-style `key = value` syntax. The file is
created on first run, and most options can also be changed in Settings.

```ini
theme = midnight
liquid-glass = false
glass-style = regular              # regular | clear
glass-tone = theme                 # theme | light | dark
glass-level = 2                    # 1 low, 2 medium, 3 high
notify-focused-approvals = true
notify-on-stalled = true
stall-minutes = 8                  # 0 never says it
answer-balloons = true
answer-balloon-seconds = 12        # 4 to 60
check-for-updates = true
restore-sessions = true
continue-after-limit = false
briefing = true                    # what happened in a session while you were away
start-tasks = false                # open the agents of waiting tasks without asking
tasks-at-once = 2                  # 1 to 10
checkpoints = true                 # copies before and after each turn of an agent
checkpoint-days = 7
checkpoint-megabytes = 500         # for each repository
accent-color = "#7aa2f7"
terminal-bg-tint = 0.05
app-icon = ocean
right-click-action = menu          # menu | paste | select
macos-option-as-alt = left         # false | left | right | true

# keybind = trigger=action ("unbind" removes a default, "text:" sends raw input)
keybind = super+d=split_vertical
keybind = super+k=text:\x0c
```

See [`CONTEXT.md`](CONTEXT.md) for the full list of options and the design notes behind
them.

### Worktrees

*New Worktree Tab* creates `my-app.worktrees/my-app-1` beside `my-app`, on a new branch `worktree-1` that starts
at the current commit. Files that Git ignores are not in it, so tell RULO once how to prepare one:

```ini
worktree-setup = ~/bin/prepare-worktree.sh
```

The command runs in the new tab, where you see its output, and a shell stays open after it, even if it
fails or you stop it with `ctrl+c`. It is read only from your own config, never from a repository.
It gets these variables:

| Variable | Value |
| --- | --- |
| `RULO_WORKTREE_SOURCE` | Folder of the original repository |
| `RULO_WORKTREE_PATH` | Folder of the new worktree |
| `RULO_WORKTREE_BRANCH` | Its branch |
| `RULO_WORKTREE_NUMBER` | Its number, useful to give each one its own port or database |

```sh
#!/bin/sh
cp "$RULO_WORKTREE_SOURCE/.env" .
echo "PORT=$((3000 + RULO_WORKTREE_NUMBER))" >> .env
createdb "my_app_$RULO_WORKTREE_NUMBER"
npm install
```

*Remove Worktree…* asks first, closes its tabs and deletes the folder, including ignored files such as that
`.env`. It is offered for the worktrees RULO created, and refuses while there are uncommitted changes, commits
on no branch, another worktree inside, submodules in use, a lock, or an agent working in it. The branch stays, and so does anything your script made elsewhere, such as a database.

## Architecture

RULO is a Cargo workspace with five crates:

| Crate | Responsibility |
| --- | --- |
| [`rulo-core`](crates/rulo-core) | Terminal emulation ([`alacritty_terminal`](https://github.com/alacritty/alacritty)), PTYs ([`portable-pty`](https://github.com/wez/wezterm/tree/main/pty)), workspace and split tree, themes, config, and the session daemon with its IPC protocol |
| [`rulo-agents`](crates/rulo-agents) | Agent detection, the agent state machine, prompt extraction for notification actions, and failure and rate-limit classifiers |
| [`rulo-notify`](crates/rulo-notify) | Native notifications (`UNUserNotificationCenter` on macOS, `notify-rust` elsewhere), action routing and sounds |
| [`rulo-mirror`](crates/rulo-mirror) | `rulo mirror`: interactive terminal mirror of the daemon for SSH and phone sessions (phone home and tappable bar, session picker, agent launcher, split view) |
| [`rulo-app`](crates/rulo-app) | The application: winit + AppKit chrome, Metal/wgpu renderers, glyph atlas and UI |

The GUI is a thin client. A detached `rulo --daemon` owns every PTY and streams per-pane state
deltas to the window over a local socket (Unix socket, or authenticated loopback TCP on
Windows), so the window can close and reopen without losing anything.

## Development

```sh
cargo test --workspace      # unit and integration tests
cargo run --release -p rulo-core --example bench   # load on the daemon, see docs/performance.md
cargo clippy --workspace --all-targets
cargo fmt --all
```

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first.

## Credits

- Terminal emulation by [alacritty_terminal](https://github.com/alacritty/alacritty), PTYs by
  [portable-pty](https://github.com/wez/wezterm), windowing by
  [winit](https://github.com/rust-windowing/winit), SVG rendering by
  [resvg](https://github.com/linebender/resvg).
- Icon glyphs from [Symbols Nerd Font](https://www.nerdfonts.com) (MIT; the bundled icon sets
  keep their own licenses).
- Claude, Codex, Gemini, OpenCode and Antigravity are trademarks of their respective owners.
  RULO is an independent project, not affiliated with or endorsed by any of them.

## License

[MIT](LICENSE) © Rendo
