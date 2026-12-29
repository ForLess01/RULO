# RULO — Native Rust Agent-First Terminal for macOS

## 1. Vision & Motivation

**RULO** is a custom, high-performance terminal emulator written from scratch in **Rust** for **macOS (Apple Silicon / Metal)**, purpose-built for orchestrating multiple AI coding agents (`Claude Code`, `Codex`, `Antigravity / Agy`, `Gemini CLI`, `OpenCode`) alongside regular shell sessions.

RULO replaces the multi-layer stack of **Ghostty + Herdr + external Python notification daemon (`herdr-agent-notifier`) + 5 `terminal-notifier` wrapper apps** with a single, self-contained native macOS `.app` bundle where the terminal grid, PTYs, workspace/session manager, agent state machine, Metal GPU renderer, and macOS interactive notifications all live in the same process.

---

## 2. UI Specification

### 2.1 Window Chrome & Top Bar
- **Unified borderless macOS titlebar** (`NSWindowStyleMaskFullSizeContentView`, hidden titlebar text, transparent titlebar) with native macOS traffic lights (`red`, `yellow`, `green`) positioned cleanly on the top-left above the sidebar.
- **Sidebar toggle button** (`[|]`) immediately to the right of the traffic lights (`Cmd+B`).
- **Tab bar** spanning the main terminal canvas:
  - Each tab displays: agent icon (color-coded brand glyph) + session title + subtle active state highlight.
  - `+` button at the end of the tab strip to spawn a new session/tab (`Cmd+T`).
  - Right-side controls: split pane button (`Cmd+D` / `Cmd+Shift+D`) and settings/preferences icon.

### 2.2 Left Sidebar (~260px, collapsible)
- Dark elevated surface (`#111114`) with a crisp 1px hairline border (`#1e1e24`) separating it from the main terminal canvas.
- **Search Input**: hidden until `focus_search` (`⌘F`) or the menu opens it, and visible while it has text (filters sessions in real time by title, project, or agent). New sessions start from `⌘T` or the `+` of the tab strip.
- **Status Filters** (icon, label and count; only the active one is filled, and the icons move while something waits or works):
  - `All <N>`
  - `Waiting <N>` (blocked, failed or rate limited)
  - `Working <N>` (sessions actively streaming / running tools)
- **Repository-Grouped Session List**:
  - Grouped under project headers derived from the session's Git root or working directory basename. A chevron on the right folds the project. Sessions are indented on a thin guide line that hangs from the project's folder icon and turns into the last one.
  - Each session row renders:
    - Branded agent icon (`Claude` orange starburst, `Codex` spiral, `Agy` diamond/spark, `Gemini` four-point star, `OpenCode` terminal mark, `Shell` prompt glyph).
    - Session title + right-aligned relative elapsed time (`27s`, `3m`, `21m`): how long an agent has been in its current status (`StatusAge`), or how long ago a shell last printed. Typing in a finished chat does not restart it, and an agent's time includes the Mac's sleep.
    - The turn's tokens (`↓ 7.6k`), dim and right-aligned under the elapsed time while the agent works and reports them (`SessionView.turn_tokens`). The agent's own timer and token count are cut from its status text.
    - One live status in words, aligned with the title: quiet `Ready` (`Finished` while it is news), amber `Waiting for approval`, red `Failed` / `Rate limited`, or live truncated action line (`Converting screenshot to PNG`, `Working`, etc.), with a small spinner. A dot on the agent's icon tells the ones whose turn ended (green), wait (amber) or failed (red), as in the rail. No dot means that nothing was asked of the agent. A failed check takes the place of `Ready`; any other level of verification is not how the agent ended, so it is only in the hover card and in Supervisor › Checks. Background tasks are plain text on the right, before the branch (`1 sub, 1 bg`). An idle shell takes a single line.
- **Bottom Footer**:
  - Four agent quota rings (left arc 5-hour, right arc weekly) with what is left of each underneath as plain numbers. Click launches the agent, hover opens the quota details, right-click offers splits.
  - `Archived <N>` on the left, only while something is archived or the drawer is open; Remote Control and sound on the right.
- **Changes panel** (`review_changes`, `app/review.rs`, `ui/review.rs`): the GUI reads the repository of the session itself, on a worker thread, through `rulo_core::review` (tracked, staged and new files against the last commit, or against nothing before the first one). It never writes, takes no lock and runs no diff tool, text converter or file monitor set up by the repository; characters that hide or reorder code are spelled out. It reads again when the changed-line counts of the session change. While it is open the keys belong to it, commands that act on a terminal do nothing, and going elsewhere closes it. Mentioning a file writes `@path` in the agent's prompt without sending it, and is refused while the agent has a question open.
- **Keyboard access** (`focus_controls`, `app/control_input.rs`): one shortcut visits the answers in the sidebar balloon (bringing it back if a question is pending), the hidden-tab counts and the quota rings. The visited control shows an outline and its details; only Enter or Space activates it, and any other key goes to the terminal.
- **Alerts** (`ui/attention.rs`, `app/answers.rs`): a `Notify` event marks its session, even without a banner or sound. The row, tab, folded project, rail tile and hidden-tab count share one tint, which pulses for 4.8 s and then stays still, so waiting costs no redraws. Blocked sessions keep it; finished and failed ones lose it once opened. Coming back to the window pulses pending marks again. If macOS does not show banners, the alert also appears as a toast.
- **Answer balloon**: `SessionView.prompt` carries the question of a blocked pane (`rulo_agents::pending_prompt`). It covers only the dialog, from its top line to its choices, so output above it can change without making it a new question; `clipped` says when that top is off screen. Checkbox menus, lists over six options, side-by-side previews and free-text questions have none and stay in the chat. One balloon shows at a time, for a session other than the focused one. It ignores clicks for the first 0.6 s, and its choice goes through `SendNamedKeys` with the menu fingerprint, so the daemon rechecks the live prompt before sending keys. `answer-balloons` turns it off entirely and `answer-balloon-seconds` (4 to 60) sets its time, both independent of the notification switches.
- **Update notice** (`update.rs`, `app/updates.rs`): eight seconds after launch and every six hours, `curl` reads where `releases/latest` redirects on github.com and compares that tag with the running version. A newer one shows in `chrome.update`, as a row above the sidebar footer or a rail button, until the user updates or skips it. `check-for-updates` turns the automatic check off; `skipped-update` holds the version to stay quiet about. Checking by hand ignores both. RULO never downloads or installs anything itself.
- **Hover cards** only add what the row leaves out: a cut title, background work, CPU, memory and elapsed time.
- **Minimized Rail** (48 pt): each project's initials head its own sessions. Tiles have no box: selection is a fill, a working agent has a light running along its outline, and a dot marks sessions that finished, wait or failed. Same-agent sessions of a project carry their number. Quota rings show the lowest remaining value.
- Activity and Focus open from their shortcuts; the top bar only shows `Restore` while Focus is on. Activity lists decisions above finished sessions using live state, with a return path to the original pane.
- Native Liquid Glass is optional on macOS 26+ with Metal. `glass-style` selects Regular or Clear, `glass-tone` follows the theme or overrides the material's appearance, and `glass-level` controls the opacity of the theme colour over it.

### 2.2.1 Menus & Popovers
- Right-click menus are drawn by RULO (`context_menu.rs` entries and state, `ui/menu_view.rs` drawing, `app/menu_input.rs` input) for panes, pane headers, tabs, sessions, projects and quota rings. Items show the user's key bindings; the ones that end processes use the failure colour. Arrows, Enter and Esc work, and press-drag-release picks an item.
- Menus, tooltips, popovers, previews, palettes, toasts and Settings share `ui/surface.rs::popover_surface`.

### 2.3 Main Terminal Canvas & Split Panes
- Deep high-contrast dark canvas (`#0b0b0e` / `#121217` Kanagawa Wave–compatible palette with Display P3 support).
- Vertical and horizontal binary split tree with 1px dividers (`#1c1c22`) and mouse/keyboard focus switching (`Cmd+Alt+Arrows`).
- A working agent's pane has a light running along its square border (static with Reduce Motion). Split headers show the icon, title and state. Focus hides sibling panes locally without changing the split tree or daemon zoom.
- True GPU-accelerated cell grid via **Metal (`CAMetalLayer`)** + **CoreText** subpixel/Retina glyph atlas (`Cascadia Code` primary with automatic macOS system fallback for CJK/symbols/emoji).
- Floating **`Jump to bottom (click) ↓`** pill overlaid at the bottom center of a pane whenever the viewport is scrolled up into scrollback history.

---

## 3. Native Agent Intelligence & Notification System

RULO natively supersedes `~/.local/bin/herdr-agent-notifier` with zero external daemons, zero UNIX-socket polling, and zero wrapper `.app` bundles.

### 3.1 Supported Agents
| Agent ID | Display Name | Brand Color | Bundled Sound |
| --- | --- | --- | --- |
| `claude` | Claude | `#d97757` (Warm Orange) | `RULO-Claude.aiff` |
| `codex` | Codex | `#d4d4d8` (Silver/White) | `RULO-Codex.aiff` |
| `agy` | Agy | `#60a5fa` (Electric Blue) | `RULO-Agy.aiff` |
| `gemini` | Gemini | `#a78bfa` (Violet) | `RULO-Gemini.aiff` |
| `opencode` | OpenCode | `#34d399` (Emerald) | `RULO-OpenCode.aiff` |
| `shell` | Shell | `#8e8e98` (Zinc) | System fallback |

### 3.2 Agent Lifecycle State Machine
Evaluated in-process directly against each pane's live terminal grid and PTY process tree:
- **`Idle`**: Shell or agent prompt waiting without prior active work.
- **`Working`**: Agent actively streaming output, showing spinner/cancel hints (`esc to cancel`, `ctrl+c to interrupt`), or running child tools. Records `working_started_at` for duration calculation.
- **`Blocked` (Waiting)**: Approval phrase, `[Y/n]` prompt, or numbered TUI selector detected. A numbered list only counts as a selector when one option carries a selection marker (`❯`, `›`, …), and the bottom-most numbered run wins, so plain lists in an agent's answer never block.
- **`Done` (Complete)**: Transition from `Working` back to an input-accepting prompt, verified after a `750ms` readiness settle delay (`1.0s` recheck if still busy) to avoid false positives mid-turn.
- **`Failed`**: Terminal error signature detected in recent non-resolved output (`error:` / `error[E…]` at line start, `build failed`, `tests failed`, `panic:`, `npm ERR!`, `cargo error`, non-zero exit status). An `error:` quoted mid-sentence is ignored. `Failed` stays until the next `Working`.
- **Reported status (OSC 7501)**: agents that speak the [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status) (Claude Code, Codex, OpenCode, Antigravity) say themselves whether they work, wait or finished, and that beats the screen (`rulo_agents::program_status`, `resolve_agent_status`). RULO answers the probe `OSC 7501 ; ?`, which Claude Code needs before it reports anything. The screen still decides usage limits, a dialog open while the agent calls itself idle or working (`shows_dialog`: Codex reports `working` during its questions), and every agent that reports nothing. `working`, `blocked` and `idle` end at the next shell prompt; `done` and `error` stay until the agent leaves.
- **Health** (`rulo_agents::health`, `SessionView.health`): while an agent works, a fingerprint of its text (without digits, spinners, status lines and retry lines), its tokens, the changed lines of the repository and the CPU of its processes tell when it last showed progress. Under 45s it is `Active`, then `Thinking`, and `Quiet` after `stall-minutes` (three times that while a command runs). Only `Quiet` and `Retrying` replace the status line, and `Quiet` sends one `Stalled` notice, taken back when anything moves. The text says "no visible progress", never "frozen": a long build looks the same from outside. *Interrupt* sends Escape (twice in OpenCode) and only while the agent still works.
- **Journal** (`rulo_core::journal`): what an agent was asked, the files it edited, the commands it ran and how they ended, its compactions and tokens, read from the transcript that Claude Code and Codex keep on this computer. Only new lines are read, by the `rulo-daemon-supervisor` thread every 2s and outside the `DaemonState` lock (`rulo_core::supervise`). A command counts as passed only when its exit code proves it (`proven_parts`: not `cargo test | tail`). `SessionView.work` carries the short form; clients ask for the rest with `ClientRequest::Supervise`, only when `WorkspaceView.supervision` is above 0, because an older daemon hangs up on requests it does not know. Agents without such a file only have Git and their screen.
- **Processes** (`rulo_core::process_table`): one `ps` every 10s notes which session started each process, by pid and start time, so one that outlives its session is still known as RULO's (`Ledger`, in memory only). `Supervise::Processes` reads the table again and adds listening ports from `lsof`. `Supervise::CloseProcess` checks pid, start time and origin again, refuses shells, agents and shared services (`is_shared_service`), sends SIGTERM to the process and its descendants, and SIGKILL after 3s to the ones that are still the same.
- **Verification** (`rulo_core::checks`): `detect` finds the checks of a project from its manifests; the user may choose others (`<state>/checks.json`, by project folder). `classify` says what a command proves and whether it looks at the whole project, `proven_parts` which parts of a line its exit code really covers. A failure stays until the same command or the whole passes. A proof is outdated when a tracked file changed after it started or an untracked one after it ended. An agent that edited a file that decides what the checks do gets *Review needed*. `Checks::run` runs only commands of the list and only on `Supervise::RunChecks`, one project at a time, in the user's interactive login shell, as a process group, for 30 minutes at most.
- **Usage** (`rulo_core::usage`): `<state>/usage.jsonl`, append only, 35 days, written every 10 minutes. It keeps provider percentages (`Entry::Quota`) and tokens counted in transcripts (`Entry::Tokens`) apart and never converts one into the other. `pace` estimates from the last hour of the shortest window, only since its last reset and only from readings under 30 minutes old. A sudden fall needs 8 points in 15 minutes, 3 times the usual, and at least 8 earlier quarters of an hour to compare with. Of a chat that began before the daemon, only what comes later is counted.
- **Context** (`rulo_core::context`): `Contexts::of` builds the points of a chat from its `Journal`, Git and, without a transcript, the last lines of the screen. `rules` finds the limits the user set by how a sentence begins, in English and Spanish, so the user reviews them; what they leave out or add is kept by chat in `<state>/context.json` (mode 0600). Every text goes through `secrets::redact`. `Supervise::HandOff` carries the text the user saw, opens the agent next to the session and leaves the text in `first_prompts`; `ready_prompts` pastes it once the agent is idle, takes bracketed paste and has no draft. The user presses Enter.
- **Briefing** (`rulo_core::briefing`): the daemon notes when the user looks at the focused pane (`notice_return`: the window in front and used in the last 2 minutes, or a mirror in use). After 15 minutes without looking, `briefing::since` tells what the journal gained, in `WorkBrief.away`, until it is dismissed or the user writes in the pane.
- **Performance**: `cargo run --release -p rulo-core --example bench` measures the daemon (`docs/performance.md`). `WakeSignal::cool_down` keeps broadcasts 16 ms apart, except for the first change of the pane the user typed in. A client that sent `Supervise::Hidden` gets states without screens, and `last_sent_gens` keeps what it has, so everything it missed comes when it shows.
- **Tasks** (`rulo_core::tasks`): `Tasks` keeps them in `<state>/tasks.json` (0600) and decides from a `World` (quota, missing agents, busy working copies, memory pressure) why one waits (`hold`) and which goes `next`. The daemon's `run_tasks` starts one only with `start-tasks = true`; otherwise only `Supervise::StartTask` does. A task is noted as running before its agent opens and is *Stopped*, never repeated, when the daemon ends meanwhile. Its text waits in `first_prompts` and is pasted only while the process in front of the pane is that agent, because a shell would run it. The Enter follows once the screen shows the text (`shows_text`), so it never answers a question that opened meanwhile; if the user types first, it is left to them. It is done after 8 quiet seconds following work; one that was interrupted, failed or lost its session is not, and what comes after it keeps waiting.
- **Compatibility** (`rulo_core::compat`): `Finder` asks the login shell for its `PATH`, finds each agent's program there (never an alias or a function) and runs `--version` only when the program changed, every 30 minutes and when the *Agents* page opens. `Compat` keeps in `<state>/agents.json` which signs were seen with the current version and with the one before; `judge` turns them into `Standing`. Nothing is assumed: an ability that was not seen is *Not seen yet*, and one that the version before had, and this one had the chance to show, is *Partly*. A session that runs another version does not count. The samples in `rulo-agents/tests/screens` are replayed by `tests/screens.rs`; *Copy Screen* writes one in that format.
- **Checkpoints** (`rulo_core::checkpoints`): one bare repository for each working copy in `<state>/checkpoints/<name>-<hash>` (mode 0700), with an index of its own and the objects of the user's repository as `alternates`, so only changed files take room. `Turns` finds the start and end of turns; `rulo-daemon-checkpoints` takes them. It lists files with the user's repository (`ls-files`, read-only) and does everything else in its own, without global or system settings and with `info/attributes` that turns off filters and line endings, so nothing the repository configures runs and files are kept byte by byte. `is_secret_file` (`secrets.rs`) and files over 5 MB are left out; the version git already has stands for them in the tree. A restore first takes a `Safety` checkpoint, checks that every object is there, skips whatever has no other copy, and is refused while an agent works in that working copy. *New Branch* is the only thing written to the user's repository.
- **Conflicts** (`rulo_core::conflicts`): the supervisor thread compares the journals of all sessions every 2s. Only a transcript attributes an edit; a file newer than the agent's last edit while nobody ran a command is `EditedOutside`. `What::is_urgent` decides whether the sidebar shows it. A conflict keeps its id while it lasts, so *Dismiss* silences it until it ends.
- **Supervisor panel** (`rulo-app`: `panel.rs` makes rows from data, `ui/panel.rs` draws them, `app/panel.rs` asks the daemon and acts): a page is a list of rows, a dangerous button needs a second click within 5s, and a list that changes disarms it.
  The sidebar scrolls independently when its groups overflow. `nav_extent` bounds both rendering and wheel input. Context shows the lowest remaining quota across known windows; a missing reading has an *Unknown* label and no bar. Usage shows the windows separately. The README gallery scenes are `readme-supervisor` and `readme-usage`.
- **Agent detection**: by the exact argv[0] basename of the pane's foreground processes (script basename for `node`/`python`/`bun` launchers, versioned native installs such as `~/.local/share/claude/versions/<ver>`); window title and screen text are only a weak fallback.
- **`RateLimited`**: Quota/429 signature detected (`429 too many requests`, `rate_limit_exceeded`, `resource_exhausted`, `usage limit reached`). Uses `RULO-Limit.aiff`.

### 3.3 Native macOS Interactive Notifications (`UNUserNotificationCenter`)
- **In-Process Delegate (`UNUserNotificationCenterDelegate`)**:
  - Dynamically registers `UNNotificationCategory` entries with up to 4 interactive `UNNotificationAction` buttons plus a `UNTextInputNotificationAction` (`Responder`) directly on the banner.
  - **Prompt Plan Extraction**:
    - `TuiMenu`: numbered choices such as `Yes`, `Yes + auto mode`, `No`. Before sending arrows and Enter the daemon checks the menu fingerprint and recalculates navigation from the live selection. There is no free-text reply on a fixed-choice menu.
    - `BinaryYn`: `[y/N]` / `[Y/n]` confirmation prompts.
    - `OpenBlocked` / `OpenComplete`: quick-reply text input directly injected into the target pane's PTY + `\r`.
  - Each banner keeps its own plan (keyed by notification request id) and categories are deduplicated by action signature, so clicking an older banner never runs a newer banner's keys.
  - **Stale-Action Guard**: Before injecting keys for a `Blocked` action, RULO checks the pane's live status in memory so clicking a stale banner never sends stray keystrokes into an active session.
  - **Click-to-Focus**: Clicking the notification body activates `RULO.app` (`NSApplication.activateIgnoringOtherApps`) and switches directly to the exact tab/pane.
  - **Focus-Aware Suppression & Auto-Dismiss**:
    - Focused panes normally use sound only. `notify-focused-approvals` also shows a banner for selectable menus (default: true). The global notification switch and `notify-on-blocked` still apply.
    - A changed decision or resumed work dismisses the previous approval. Ordinary alerts dismiss on focus.
  - **Native Audio & Dock Attention**:
    - Plays the bundled per-agent `.aiff` sound at configurable volume (`0.55` default, mute toggle in sidebar footer).
    - Sets macOS Dock badge count to the number of waiting/blocked sessions and requests gentle Dock attention on `Blocked` / `RateLimited` / `Failed`.

---

## 4. Technical Architecture (Rust Workspace)

```text
RULO/
├── Cargo.toml                      # Workspace manifest
├── CONTEXT.md                      # This architecture & product context doc
├── docs/
│   └── app-icons.png               # App icon variants (README)
├── assets/
│   ├── Info.plist                  # macOS app bundle metadata (UNUserNotificationCenter)
│   └── sounds/                     # Bundled RULO-*.aiff per-agent sounds
├── scripts/
│   └── bundle-macos.sh             # Builds & ad-hoc signs dist/RULO.app
└── crates/
    ├── rulo-core/                   # Terminal grid (alacritty_terminal), PTY (portable-pty),
    │                               # workspace/tabs/split tree, theme, config, persistent
    │                               # session daemon + IPC (daemon, client, ipc, transport)
    ├── rulo-agents/                 # Agent detector, state machine, smart preview extractor,
    │                               # PromptPlan builder, failure/rate-limit classifiers
    ├── rulo-notify/                 # Native macOS UNUserNotificationCenter bridge (objc2),
    │                               # interactive action/reply router, native sound player
    └── rulo-app/                    # Native macOS app entry point: winit + AppKit chrome,
                                    # CoreText glyph atlas, Metal shader renderer, full UI
```

### Session Daemon & IPC
- PTYs and the workspace live in a detached `rulo --daemon` process (`setsid`), so quitting the GUI keeps every session alive; reopening RULO re-attaches.
- Transport: Unix socket on macOS/Linux, authenticated loopback TCP on Windows. Frames are length-prefixed JSON (`ClientRequest` / `DaemonMessage`); state is sent as per-pane deltas with RLE-compressed cells. `IPC_PROTOCOL_VERSION` is checked on attach: a mismatched client is refused with an actionable message.
- Robustness: client-supplied dimensions and snapshot sizes are bounded; socket writes never happen under the state lock and stale state frames are dropped per client; a client whose writes time out is disconnected and the GUI re-attaches automatically (never spawning a second daemon).
- Lifecycle: closing a pane hangs up its shell and foreground job; a pane whose shell exits is reaped; when the last pane closes the daemon announces `ShutdownEmpty` and exits.

### Configuration (`~/.config/rulo/config`, Ghostty syntax)
- Only a missing file triggers first-run creation; an unreadable file is never overwritten.
- `macos-option-as-alt = false | left | right | true` (default `false`, so international layouts keep typing `@ [ { #` with Option).
- `theme = rulo-dark | midnight | arctic | solar-dark | ember | vampire | neon-city | mocha | graphite | rosewood | daylight | paper` (default `rulo-dark`, the original palette; unknown names fall back to it). Picked live in Settings > Appearance.
- `accent-color = "#RRGGBB"` overrides the theme accent (empty = use the theme's accent); `background`, `cursor-color` and `cursor-text` override those colours. On non-default themes a value equal to the stock default is ignored so the theme is not undone.
- `terminal-bg-tint = 0.00..0.20` blends the terminal background toward the accent colour (default `0`).
- `app-icon = classic | ocean | sunset | forest | rose | flat | line | paper | neon` (default `classic`, the original artwork). On macOS it changes the running Dock icon and is also written as the app bundle's custom icon, so Finder, Spotlight and the Dock keep it while RULO is closed; `classic` removes the custom icon. The bundle is only rewritten when it does not already match (also re-applied after a reinstall). Adding a custom icon puts an `Icon\r` file in the bundle root, so `codesign --verify` reports unsealed contents; launching is unaffected.
- `right-click-action = menu | paste | select` (default `menu`): context menu, paste the clipboard, or select the word under the cursor and copy it. Panes whose app has mouse reporting enabled still receive right-clicks unless Shift is held.
- `shell-integration = true | false` (also accepts `detect`, `zsh`, `none`; default `true`): automatic `zsh` integration via a `ZDOTDIR` bootstrap (preserving user dotfiles) that emits OSC 7 CWD updates and OSC 133 prompt/command lifecycle markers.
- `working-animation = true | false` (default `true`), `working-animation-style = aurora | liquid | pixels | pulse | comet | mercury | silk | neuro | rays | contour | prism | electric | brackets | horizon | dither | orb | mesh | threads | scanner | ripple` (default `aurora`), `working-animation-position = bottom | top | left | right | center` (default `bottom`), `working-animation-intensity = 0.30..1.60` (default `1.0`), `working-animation-speed = 0.40..2.40` (default `1.0`), and `working-animation-scale = 0.50..1.60` (default `1.0`): GPU animation and live tuning for panes whose agent works (border/corner styles draw on top of the outline; full-pane/spatial styles draw behind terminal text). Off draws nothing; reduced motion draws a plain still outline.
- `restore-sessions = true | false` (default `true`): the daemon saves tabs, splits, folders and open chats beside its socket (`<socket>.sessions.json`, mode 0600, written once the workspace has been still for 3s; titles do not count for that, and a change of titles alone is written every 30s at most) and opens them again when it starts (`saved_workspace.rs`). Each agent resumes by chat id (`resume.rs`): Claude Code from `~/.claude/sessions/<pid>.json`, Codex from the newest rollout of its folder, Antigravity from the conversation it holds open, OpenCode from the id in its OSC 7501 reports. Ids are checked against their exact shape before they reach a command, start flags are not kept, and Codex shows its own list when the chat is not certain. Closing every tab deletes the file.
- `continue-after-limit = true | false` (default `false`): when the usage limit that stopped an agent resets, the daemon writes `continue` in its prompt, once (`limit_wait.rs`, `Workspace::continue_after_limits`). The notice and its time come from the screen (`rulo_agents::usage_limit`: Claude Code `You've hit your … limit · resets 3:30pm`, Codex `You’ve hit your usage limit. … try again at 3:45 PM`), read in the time zone of the computer. It only happens a minute after the reset, within 24h, when RULO saw the turn running, the agent does not offer to continue by itself, no question is open, the session is not archived and nothing was typed without sending it. Hitting the limit again within 10 minutes stops it. A notice with more agent output or a working line under it belongs to a finished turn and does not count (`current_notice`). `SessionMeta::draft` tracks unsent text: arrows up and down count as text, Escape, the mouse and sideways moves do not, and the row says when it is what stops it. The session menu overrides the setting for one limit (`ContinueAfterLimit`), and the wait is lost if the daemon restarts. Once the reset passes the session is idle again although the notice is still on screen.
- `checkpoints = true | false` (default `true`), `checkpoint-days = <1..365>` (default `7`) and `checkpoint-megabytes = <10..>` (default `500`, for each repository): copies around each turn of an agent, and how much of them is kept.
- `stall-minutes = <number>` (default `8`, `0` never) and `notify-on-stalled = true | false` (default `true`): the silence after which an agent at work is said to show no progress, and whether that sends a notice.
- `worktree-setup = <shell command>` (default empty): runs in the tab of a new worktree, through the login shell; a small `sh` script around it opens the shell afterwards, also after an error or `ctrl+c`. It comes only from the user's config, never from the repository. `rulo_core::worktree` creates `<repository>.worktrees/<name>-N` from the current commit on branch `worktree-N`, skipping numbers whose folder or branch exists, only when *New Worktree Tab* is chosen (project and tab menus). The command gets `RULO_WORKTREE_SOURCE`, `_PATH`, `_BRANCH` and `_NUMBER` (`TabSetup`, `SpawnTab.setup`; an older daemon ignores it). *Remove Worktree…* asks first and is only offered for worktrees with the mark RULO leaves in their private Git folder (`created-by-rulo`); `check_removable` refuses, before any tab is closed, with uncommitted or untracked files, changes hidden by `skip-worktree` or `assume-unchanged`, commits on no branch, another worktree inside, submodules in use or a lock, and the app with an agent working or waiting in it. It then closes its tabs (opening one in the repository if there is no other) and runs `git worktree remove` without `--force`. Ignored files go with the folder; the branch stays.
- `keybind = trigger=action`; menu accelerators are generated from the keybind table. Defaults include `super+equal` / `super+shift+equal` font size increase and `super+ctrl+equal` equalize splits (older saved defaults are migrated).

### Key Dependencies & Principles
- **Rendering**: `winit` + `objc2` / `objc2-metal` / `objc2-quartz-core` / `objc2-app-kit` + `core-text` / `core-graphics` with custom MSL shaders compiled at startup (zero external shader compiler step required).
- **Terminal Emulation**: `alacritty_terminal` (full xterm/VT100/256-color/TrueColor/alternate-screen/mouse/scrollback) + `portable-pty` (real POSIX PTY with resize and process inspection).
- **Zero Unsafe Leak**: FFI / Objective-C calls strictly isolated in platform adapter modules (`rulo-notify::macos`, `rulo-app::platform`, `rulo-app::renderer`).
- **Config & Keybindings**: Mirrors Ghostty/Herdr workflow ergonomics (`Cmd+T` new session, `Cmd+W` close pane, `Cmd+D` / `Cmd+Shift+D` splits, `Cmd+B` toggle sidebar, `Cmd+1..9` tabs, `Cmd+Alt+Arrows` pane focus, `Cmd+K` clear, `Cmd+F` search agents).

---

## 5. Development Roadmap

- [x] **Phase 0**: Project bootstrap, Git initialization, bundled sounds, architecture specification (`CONTEXT.md`).
- [x] **Phase 1**: Workspace crates (`rulo-core`, `rulo-agents`, `rulo-notify`, `rulo-app`), real PTY + `alacritty_terminal` integration, unit-tested agent state machine & prompt-plan extractor.
- [x] **Phase 2**: Native macOS Metal GPU renderer + CoreText Retina glyph atlas + full reference UI (unified titlebar, collapsible repo-grouped sidebar, filter pills, search, tabs, splits, `Jump to bottom` pill).
- [x] **Phase 3**: Native `UNUserNotificationCenter` interactive notifications (actions, quick-reply, click-to-focus, focus suppression, auto-dismiss, bundled `.aiff` sounds) + `scripts/bundle-macos.sh` producing a signed `dist/RULO.app`.
- [x] **Phase 4a**: Session persistence via the background daemon (sessions survive GUI restarts).
- [x] **Phase 4b**: Archived sessions restore, mouse drag text selection, custom shell integration (`zsh` prompt/CWD OSC 7 & OSC 133 tracking), performance tuning & display-paced 120Hz ProMotion frame pacing.
