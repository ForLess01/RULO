# RULO — Native Rust Agent-First Terminal for macOS

## 1. Vision & Motivation

**RULO** is a custom, high-performance terminal emulator written from scratch in **Rust** for **macOS (Apple Silicon / Metal)**, purpose-built for orchestrating multiple AI coding agents (`Claude Code`, `Codex`, `Antigravity / Agy`, `Gemini CLI`, `OpenCode`) alongside regular shell sessions.

RULO replaces the multi-layer stack of **Ghostty + Herdr + external Python notification daemon (`herdr-agent-notifier`) + 5 `terminal-notifier` wrapper apps** with a single, self-contained native macOS `.app` bundle where the terminal grid, PTYs, workspace/session manager, agent state machine, Metal GPU renderer, and macOS interactive notifications all live in the same process.

---

## 2. Reference UI Specification

Reference screenshot: [`docs/reference-ui.jpg`](docs/reference-ui.jpg)

### 2.1 Window Chrome & Top Bar
- **Unified borderless macOS titlebar** (`NSWindowStyleMaskFullSizeContentView`, hidden titlebar text, transparent titlebar) with native macOS traffic lights (`red`, `yellow`, `green`) positioned cleanly on the top-left above the sidebar.
- **Sidebar toggle button** (`[|]`) immediately to the right of the traffic lights (`Cmd+B`).
- **Tab bar** spanning the main terminal canvas:
  - Each tab displays: agent icon (color-coded brand glyph) + session title + subtle active state highlight.
  - `+` button at the end of the tab strip to spawn a new session/tab (`Cmd+T`).
  - Right-side controls: split pane button (`Cmd+D` / `Cmd+Shift+D`) and settings/preferences icon.

### 2.2 Left Sidebar (~260px, collapsible)
- Dark elevated surface (`#111114`) with a crisp 1px hairline border (`#1e1e24`) separating it from the main terminal canvas.
- **Primary Action Button**: `New session` with compose icon and `⌘T` shortcut badge.
- **Search Input**: `Search agents` with magnifying glass icon and `/` shortcut badge (filters sessions in real time by title, project, or agent).
- **Status Filter Pills**:
  - `All <N>` (active pill)
  - `Waiting <N>` (sessions blocked / awaiting approval or input)
  - `Working <N>` (sessions actively streaming / running tools)
- **Repository-Grouped Session List**:
  - Grouped under muted project headers derived from the session's Git root or working directory basename.
  - Each session row renders:
    - Branded agent icon (`Claude` orange starburst, `Codex` spiral, `Agy` diamond/spark, `Gemini` four-point star, `OpenCode` terminal mark, `Shell` prompt glyph).
    - Session title + right-aligned relative elapsed time (`27s`, `3m`, `21m`).
    - Live status subtitle: green `Done`, amber `Waiting for approval`, red `Failed` / `Rate limited`, or live truncated action line (`Converting screenshot to PNG`, `Working`, etc.).
- **Bottom Footer**:
  - Compact icon toolbar: quick-launch agent presets, sound/notification mute toggle, split layout toggle, theme/settings.
  - Collapsible `Archived` drawer row with count badge on the right.

### 2.3 Main Terminal Canvas & Split Panes
- Deep high-contrast dark canvas (`#0b0b0e` / `#121217` Kanagawa Wave–compatible palette with Display P3 support).
- Vertical and horizontal binary split tree with 1px dividers (`#1c1c22`) and mouse/keyboard focus switching (`Cmd+Alt+Arrows`).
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
| `shell` | Shell | `#71717a` (Zinc) | System fallback |

### 3.2 Agent Lifecycle State Machine
Evaluated in-process directly against each pane's live terminal grid and PTY process tree:
- **`Idle`**: Shell or agent prompt waiting without prior active work.
- **`Working`**: Agent actively streaming output, showing spinner/cancel hints (`esc to cancel`, `ctrl+c to interrupt`), or running child tools. Records `working_started_at` for duration calculation.
- **`Blocked` (Waiting)**: Approval menu, numbered TUI selector, `[Y/n]` prompt, or interactive question detected.
- **`Done` (Complete)**: Transition from `Working` back to an input-accepting prompt, verified after a `750ms` readiness settle delay (`1.0s` recheck if still busy) to avoid false positives mid-turn.
- **`Failed`**: Terminal error signature detected in recent non-resolved output (`error:`, `build failed`, `tests failed`, `panic:`, `cargo error`, non-zero exit status).
- **`RateLimited`**: Quota/429 signature detected (`429 too many requests`, `rate_limit_exceeded`, `resource_exhausted`, `usage limit reached`). Uses `RULO-Limit.aiff`.

### 3.3 Native macOS Interactive Notifications (`UNUserNotificationCenter`)
- **In-Process Delegate (`UNUserNotificationCenterDelegate`)**:
  - Dynamically registers `UNNotificationCategory` entries with up to 4 interactive `UNNotificationAction` buttons plus a `UNTextInputNotificationAction` (`Responder`) directly on the banner.
  - **Prompt Plan Extraction**:
    - `TuiMenu`: numbered approval/choice lists (`1. Sí`, `2. Siempre`, `3. No`, etc.) dispatched as exact arrow/number + Enter keystrokes.
    - `TuiHorizontal` / `TuiHotkey`: single-key / horizontal selectors.
    - `BinaryYn`: `[y/N]` / `[Y/n]` confirmation prompts.
    - `ChatOptions` / `OpenBlocked` / `OpenComplete`: quick-reply text input directly injected into the target pane's PTY + `\r`.
  - **Stale-Action Guard**: Before injecting keys for a `Blocked` action, RULO checks the pane's live status in memory so clicking a stale banner never sends stray keystrokes into an active session.
  - **Click-to-Focus**: Clicking the notification body activates `RULO.app` (`NSApplication.activateIgnoringOtherApps`) and switches directly to the exact tab/pane.
  - **Focus-Aware Suppression & Auto-Dismiss**:
    - Suppresses notifications when RULO is frontmost AND the target pane is currently focused.
    - Immediately dismisses (`removeDeliveredNotificationsWithIdentifiers:`) any pending notification for a pane as soon as the user focuses that pane or the agent transitions back to `Working`.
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
│   └── reference-ui.jpg            # Target UI reference screenshot
├── assets/
│   ├── Info.plist                  # macOS app bundle metadata (UNUserNotificationCenter)
│   └── sounds/                     # Bundled RULO-*.aiff per-agent sounds
├── scripts/
│   └── bundle-macos.sh             # Builds & ad-hoc signs dist/RULO.app
└── crates/
    ├── rulo-core/                   # Terminal grid (alacritty_terminal), PTY (portable-pty),
    │                               # workspace/tabs/split tree, Kanagawa Wave theme, config
    ├── rulo-agents/                 # Agent detector, state machine, smart preview extractor,
    │                               # PromptPlan builder, failure/rate-limit classifiers
    ├── rulo-notify/                 # Native macOS UNUserNotificationCenter bridge (objc2),
    │                               # interactive action/reply router, native sound player
    └── rulo-app/                    # Native macOS app entry point: winit + AppKit chrome,
                                    # CoreText glyph atlas, Metal shader renderer, full UI
```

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
- [ ] **Phase 4**: Session persistence, archived sessions restore, mouse drag text selection, custom shell integration (`zsh` prompt/CWD OSC 7 tracking), performance tuning & 120Hz frame pacing.
