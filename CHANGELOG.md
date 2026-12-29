# Changelog

The release workflow publishes the section of each version as its release notes.

## Unreleased

- `⇧⌘T` (`Ctrl+Shift+Z` on Linux and Windows) reopens the pane, tab or project closed last, in its place and
  each agent in its chat. It goes back 20 times, also after closing the last tab or a restart.
- Working agent panes now offer twenty GPU animations across multiple presentation forms: border outlines
  (Aurora default, Liquid fluid waves with water caustics, Mercury molten chrome with RGB dispersion, Prism,
  Electric, Pixels, Pulse, Comet, Dither), minimal HUD corner reticles (Brackets), atmospheric edge glow
  (Horizon), corner energy presence (Orb), and full-pane backdrops drawn behind terminal text (Silk, Neuro,
  Rays, Contour, Mesh, Threads, Scanner, Ripple). Settings › Panes shows all twenty moving in a live 5×4 grid
  with live Position, Intensity, Speed, and Scale controls.
- Selected text stays selected while it scrolls, and copying takes that text. A selection can be longer than
  the screen: scroll while dragging, or drag past an edge.
- With the command bar, an agent that closes a menu or a panel no longer leaves the top of its pane empty: the
  lines that the menu pushed out come back down.
- An agent launched from the command bar no longer starts with its own command on the first line.
- Supervisor groups session tools, workspace pages and open sessions in a scrollable sidebar. Agent icons,
  status labels and quota bars make it easier to compare agents before handing off a task.
- Supervisor rows are quieter: only a status that needs action stands out in color, values line up at the
  right, and yes-or-no choices are switches. *Go to Session*, *Dismiss*, *Hide* and *End Process* name the
  same action on every page.
- Session rows, notices, command blocks and the Supervisor say their status in words, without check marks or
  crosses. A session shows one status: *Unverified* or *Checks failed* takes the place of *Done*. Lists of
  facts no longer hang from dots.
- Tabs, splits and folders come back after an update, a crash or a restart of the Mac, and Claude Code,
  Codex, OpenCode and Antigravity open the chat they had. Settings › Panes turns it off.
- Claude Code, Codex, OpenCode and Antigravity tell RULO whether they work, wait for you or finished (OSC 7501),
  so their status no longer depends on what the screen happens to show. A question or a sign-in is
  named as such instead of as an approval.
- `⇧⌘G`, or a click on the changed lines of the active tab, shows what an agent changed since the last
  commit, file by file, and can mention a file in its prompt.
- Agents stopped at a usage limit show when it resets, and can go on by themselves then (off by default,
  Settings › Panes or the session menu). The current notices of Claude Code and Codex are recognized,
  which used to pass for a finished turn.
- *New Worktree Tab*, in the menu of a project or a tab, opens a second folder of the repository on its own
  branch and runs your `worktree-setup` command in it. *Remove Worktree…* deletes it only when nothing
  uncommitted would be lost.
- An agent that says it works but shows no progress for 8 minutes says so in the sidebar and in a notice
  that can interrupt it. `stall-minutes` changes the wait, and Settings › Notifications turns it off.
- A question of Codex counts as waiting for you, although Codex reports that it works and its footer
  offers to interrupt it.
- A finished agent now says how far its work was verified: *Verified*, *Unverified*, *Checks failed*, *Outdated
  checks* or *Review needed*. The *Checks* page of the Supervisor shows which command proved what, and runs
  the checks of the project, or your own, when you ask.
- The quota rings now also tell the recent use, how long the quota lasts at that rate and the risk of running
  out before it resets. The new *Usage* page of the Supervisor keeps the history by day, week and month and
  shows the tokens by project, model and session. A quota that falls unusually fast is pointed out.
- Hand a task to another agent: the *Context* page of the Supervisor gathers the objective, your instructions,
  the decisions, the changed files and what is left, lets you leave points out or add some, and opens the other
  agent with it in its prompt, unsent. Secrets in known shapes are hidden.
- After an agent compacts its conversation, RULO offers to remind it of your instructions and decisions.
- Coming back to a session after a while shows what was done, what is pending and what needs you, also in
  `rulo mirror` (`briefing = false` turns it off).
- What you type shows at once while a build or an agent floods another pane (1.5 ms instead of 12 ms in the
  daemon), and a covered or minimized window no longer gets screens that nobody sees. The measurements and how
  to repeat them are in `docs/performance.md`.
- Tasks: write down work for later, with its agent, model, priority and what goes first, and start it with one
  click when its agent has quota. They can start by themselves if you allow it; that is off by default
  (`start-tasks`, `tasks-at-once`). A task is sent only once its text shows in the agent's prompt, so it never
  answers a question such as whether to trust the folder.
- The *Agents* page of the Supervisor: installed versions, what was seen to work with each one, what stopped
  working after an update, and a report to copy without private data.
- Agents that are not installed are no longer offered to go on with a task.
- Checkpoints: a copy of the repository before and after each turn of an agent, to compare with now, bring back
  one file or everything, or start a branch from. They are kept apart from your Git history, without files
  that hold secrets or are over 5 MB. `checkpoints = false`, or the toggle in *Settings › Panes*, turns them
  off; `checkpoint-days` and `checkpoint-megabytes` set how much is kept.
- RULO tells you above the footer of the sidebar when two agents edit the same file, when a file changes
  outside its agent, or when the branch changes under one. The *Conflicts* page of the Supervisor also lists
  taken ports, agents in the same folder, uncommitted work of another agent and overlapping worktrees.
- The Supervisor has a button at the bottom of the sidebar, with or without conflicts. It opens the *Conflicts*
  page and counts them, also the ones that are not urgent enough for a notice. It is in the *View* menu too.
- `⇧⌘S` opens the Supervisor: what each agent was asked, the files it edited, the commands that still fail,
  and how full its context is.
- The Supervisor shows an interactive visual guide with anchored balloons the first time you open it, and
  you can replay it anytime from the *? Guide* button in its header or by pressing `?`.
- Its *Processes* page shows what every session runs and what was left behind by closed ones, and can close
  it. RULO tells you when a process outlives its session.
- The time next to an agent is how long it has been in its status, and the turn's tokens have their
  own place.
- Agents keep their colors when RULO was started from a tool that sets `NO_COLOR`, such as another agent.
  Set it in your shell's dotfiles if you want panes without color.
- A Codex pane comes back with its chat after a restart. Recent versions of Codex were not recognized, and
  the pane opened the list of chats.

## 0.2.0

The first version with downloads and a Homebrew cask.

### Answer agents without leaving your chat

- A balloon next to the session shows what the agent wants to run and its choices as buttons. Its
  outline counts down the time left. Settings › Notifications sets that time or turns balloons off.
- Sessions that wait, fail or finish tint their row and their tab.
- Approve, choose an option or reply from the macOS notification.
- Activity (`⇧⌘I`) lists what needs you and what has finished. Focus (`⇧⌘Y`) leaves just the active pane.

### A clearer window

- The sidebar groups sessions by project and shows the quota left for each agent as a ring.
- 12 themes, light and dark, nine app icons and optional Liquid Glass on macOS 26.
- Hover a link or a path to preview it. Right-click panes, tabs, sessions and projects for their menus.
- An optional command bar with highlighting, completions and history.
- Settings uses the same outline icons as the rest of the app.

### From your phone

- `rulo mirror` shows your tabs, splits and agents in any SSH terminal, with touch controls.
- On a phone it starts at your sessions, the ones that need you first, with a way back that is always in the same place.
- Claude Remote Control can be turned on per project from the sidebar.

### Updates

- RULO says when a newer version is out. Turn that off in Settings › General.

### Speed and reliability

- Only the terminal rows that changed are redrawn, and hidden tabs no longer wake the window.
- Agent states and approval menus are recognised more reliably, and a choice is checked against the
  live question before any key is sent.

If you built 0.1.0 from source, stop its background process once with `pkill -f 'rulo --daemon'`.
That closes its open sessions.
