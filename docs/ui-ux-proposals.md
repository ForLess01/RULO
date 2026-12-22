# RULO workspace redesign — design and native implementation

**Native status.** Activity opens in the sidebar and shows live sessions, so
resolved prompts disappear even when system banners are off. Focus and Return
restore the original pane and sidebar. Pane corners are square, including
the moving loading border. The Appearance tab adds Light and Dark presets
and optional native Liquid Glass on macOS 26+ with Metal. The screenshots
below show the original browser proposal. Saved views remain exploratory.

Native Metal gallery: [Workspace](screenshots/native-workspace.png) ·
[Activity](screenshots/native-activity.png) ·
[Notifications](screenshots/native-notifications.png) ·
[Appearance](screenshots/native-appearance.png).
These fixtures exercise the renderer. They do not capture live AppKit
compositing or Notification Center delivery.

**Goal:** let someone check an approval in another project and get back to
the exact command they were writing. Keep the current project groups, native
terminal, keyboard shortcuts and optional Command Dock.

**[Open the interactive comparison](workspace-preview.html)** locally in a
browser. Select **Current** for the [repository screenshot](screenshots/agents.png)
and **Proposal** for the working model. Edit the draft, open **Activity**,
choose **Migrate icons to SVG**, then **Return to workspace**. Try **Focus**,
**History** and the light theme. The model uses sample data and never sends
commands, approvals or notifications.

![Proposed split workspace with session reasons and labeled quotas](screenshots/proposed-workspace.png)

## Information layout

| Location | Always visible | Available on demand |
| --- | --- | --- |
| Top bar | Current project, active tab, focus action | Branch detail, Git totals, machine metrics, hidden tabs |
| Sidebar | Session name, agent, reason and elapsed time | Search, archive, full branch, quota periods and resets |
| Pane | Output, input target, current draft | Command history, block actions, zoom |
| Activity | Items needing a decision first | Recently finished work, return to previous pane |

The model isolates these decisions. It omits native window controls, the
full tab strip, agent launchers, settings and live PTY behavior. Its narrow
layout stacks the example panes so reviewers can see both. Native resizing
must respect the user's split orientation.

## Six design changes

### 1. Visual hierarchy — give the selected task priority

**Today.** In `split`, the branch and change totals repeat across tabs. In
`empty`, the only instructions for starting work are in the sidebar.

**Proposal.** Display shared branch and diff information once for the active
project. Keep the branch on a tab when it distinguishes two worktrees.
Reserve the strongest accent for the focused pane. When there are no sessions,
put **New terminal** and **Start an agent** in the empty workspace with the
configured shortcut. If only a filter is empty, offer **Clear filter** instead.

**Accept when:** at 820 × 560, the selected tab, new-tab action and pending
count remain reachable before any telemetry. With two worktrees of one repo,
the user can still identify the target branch before typing.

### 2. Sidebar — explain why a session needs review

**Today.** [Waiting](../crates/rulo-agents/src/types.rs) includes blocked,
failed and rate-limited agents. The existing `⇧⌘A` shortcut visits waiting
agents. `narrow` also shows two bare quota values under each launcher.

**Proposal.** Keep project grouping and rename the visible filter **Review**.
Use **Approval needed**, **Reply needed**, **Tests failed** or **Rate limited**
only when supported by the event. Fall back to **Needs input** or **Failed**
when the reason is unknown. Keep rows stable as background events arrive.
Offer a labeled quota table in the expanded view; retain launch controls and
the existing rings in the rail. Collapse the table before squeezing the list.

**Accept when:** a failed session and a blocked one produce two review
items, each with a distinct reason. Switching filters never changes the
typing target. Archived sessions stay excluded. With 200 sessions, returning
to a project restores its scroll position.

### 3. Terminal — make room for reading and preserve context

**Today.** Zoom and sidebar collapse are separate actions. In `split`, the
active session title appears in the sidebar, tab and pane heading.

**Proposal.** Add **Focus** as a reversible combination of pane zoom and
sidebar collapse. Keep a short project label and **Restore split** visible.
Use a compact heading in splits and drop the duplicate heading in a single
pane. Keep the terminal's configured font, colors and cell geometry intact.

**Accept when:** entering and leaving Focus restores the prior split ratios,
rail state, scroll anchor and input target. A background alert never steals
focus. If the original pane closes, show **Session closed** and keep the
current pane; never redirect a draft to another shell.

### 4. Command Dock — distinguish editing from execution

**Today.** `warp` repeats path and branch context. The history keyboard
handler assigns **Tab** to editing and **Enter** to running a selection.
The empty state can still advertise both actions.

**Proposal.** Show the active directory once and make **History** a labeled
control. Preserve the native key bindings. Show **Tab to edit · Enter to run**
only with a valid selection. Give risky commands a persistent warning before
execution. The prototype demonstrates selection for editing only.

**Accept when:** selecting a suggestion for editing sends zero bytes to the
shell. Escape restores the draft, including line breaks. The caret stays
visible with long queries. See the [history cases](#history-and-compact-controls).

### 5. Notifications — separate decisions from updates

**Today.** Native banners can already accept replies and approvals. The
[bell](../crates/rulo-app/src/ui/titlebar.rs) toggles notifications.
`settings-notifications` offers separate event types and sounds.

**Proposal.** Keep the bell's existing action. Add **Activity** as a separate
view with **Needs review** above **Recently finished**. Use one entry per
unresolved prompt. Show project, session, reason and age. Keep the banner
short: “Approval needed” / “Review retry policy” / “gateway-api”. Opening a
row navigates to the pane; an approval still requires an explicit action.

**Accept when:** repeating a prompt five times leaves one pending row. A new
prompt in the same pane can replace an expired one. Once resolved, a stale
action cannot send input. Disabled system banners leave the in-app list
usable. Never store terminal output or unfinished drafts in the activity log.

![Activity in the light theme, with decisions above completed work](screenshots/proposed-activity.png)

### 6. Consistency — share the same visual rules across surfaces

**Today.** In `light-compact` the identity and state of an agent appear on
hover. In `settings-small-end` the settings footer competes with a scrollable
grid for space. Compact controls need predictable labels and focus behavior.

**Proposal.** Use the existing theme and [icon set](../crates/rulo-app/src/icons.rs).
Use 4-point increments for related elements, 8 points between controls and
16 points at section boundaries. Use the UI font for labels and the terminal
font for commands. Pair every state color with text or an icon. Give
selection a persistent surface and keyboard focus a separate outline. Keep
secondary settings actions with their section, leaving **Done** in the footer.

**Accept when:** normal UI text reaches 4.5:1 contrast, focus indicators
reach 3:1, and each icon has a keyboard-accessible name. Check dark and light
themes, large fonts and reduced motion. No continuous redraw for idle states.

## New features and rollout

| Order | Scope | Validation before rollout |
| --- | --- | --- |
| 1 · Refine existing controls | Hierarchy, explicit review reasons, history hints, compact labels and shared focus states | Compare the existing gallery with the cases below. Verify keyboard access in a live window. |
| 2 · Return to workspace | Save one origin when opening the review queue. Visiting multiple alerts keeps that origin. Restore pane, filter, scroll and draft on return. | Switch projects twice during a multiline draft. Return in one action with byte-for-byte draft preservation. |
| 3 · Activity and Focus | Add the activity view and reversible focus action independently. Keep the existing waiting shortcut, zoom and bell. | Verify muted alerts, closed panes, repeated events and restoration from both sidebar modes. |
| 4 · Saved views (exploratory) | Save a named combination of project, agent and state, such as “Storefront failures”. Store filters only. | Removing a view leaves sessions intact. A deleted project produces an editable empty view. |

**Measure before adopting:** compare the current and proposed designs with
the same set of six sessions. Ask reviewers to find the failed test, open
the approval, then resume an unfinished command. Record time to the correct
pane, wrong-pane visits, lost drafts and accidental submissions. Require zero
lost drafts and zero accidental submissions. No user study has been run yet.

## History and compact controls

### P1 — Keep the current search and available actions visible

- [x] **Show recovery actions when history is empty.** The [history popover](../crates/rulo-app/src/ui/warp_dock.rs)
  checks for a selection before offering edit and run actions.
  When the history is empty, show “No commands yet” and “Esc to return”.
  When a query has no matches, show “No matching commands” and “Ctrl+U to
  clear · Esc to return”. Verify that no run hint appears with zero rows,
  clearing restores recent commands, and Escape preserves the original draft.
- [x] **Keep the caret in view for long queries.** The dock scrolls the query
  horizontally as it grows. At a dock width of 280 points, type and erase
  a query containing spaces, `東京` and `🐚`. The caret and last typed
  character must remain visible without overlapping the counter. Show
  “Top 64” only when more matches exist; test 63, 64 and 65 results.

### P2 — Clarify compact controls

- [x] **Explain hidden tabs.** In the `tab-overflow` scene at 820 × 560,
  `‹1` and `2›` are the only visible labels for controls that activate the
  nearest hidden tab. Give each [overflow control](../crates/rulo-app/src/ui/titlebar.rs)
  a focus indicator and a hover/focus label with the destination name and
  hidden count. With six tabs, verify keyboard and pointer activation on
  both sides. Keep the active tab and new-tab button visible.
- [x] **Identify remaining quota by period.** In `narrow`, the pair `62 39`
  under an agent requires opening the [quota detail](../crates/rulo-app/src/orbital.rs)
  to identify the periods. Add a compact shared legend for five-hour and
  weekly percentages where space permits. Make the existing detail available
  on keyboard focus. With one or five providers, check that a missing reading
  stays distinct from zero, and that focus alone never launches an agent.

The shared legend and the **Review** filter name were tried and removed at the
user's request: the filter reads **Waiting** again, and the periods are in each
ring's detail.

Both are reached with `⇧⌘O`: Tab or the arrows move between the hidden-tab
counts and the quota rings, Enter activates, Escape returns to the terminal.

## Review evidence

The browser prototype passed checks for draft preservation across two
project switches, returning from Activity, filtering, Focus, editing a history
entry, clearing an unmatched search and dismissing it with Escape. Layouts
were checked at 1280 × 800, 820 × 560, 720 × 480 and 390 × 844. The last
size is for reading the proposal on a phone.

The initial Metal gallery rendered 32 scenes. The visual review sampled `narrow`,
`tab-overflow`, `settings-small-end`, `split`, `warp`, `empty`,
`light-compact` and `settings-notifications`. The history findings come from
the drawing and keyboard code. The native follow-up adds `activity`, `focus`,
`history-empty` and `history-long`. Verify the interactions in a live window with light and dark
themes; static frames cannot establish keyboard or screen-reader behavior.

```sh
# macOS with Metal; writes only to a new temporary directory.
gallery=$(mktemp -d)
RULO_GALLERY_DIR="$gallery" cargo test -p rulo-app --locked render_ui_gallery -- --ignored
echo "$gallery"
```
