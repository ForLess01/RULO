# Using RULO from your phone (`rulo mirror`)

`rulo mirror` connects any terminal to the RULO daemon running on your computer (`rulo attach`
is also kept as a backwards-compatible alias). Over SSH from a phone (Moshi, Blink, Termius or
any other SSH or Mosh client) you get the same tabs, splits, chats and agents as the desktop
app: they are the same sessions, not copies.

RULO opens no network port of its own. The phone reaches your computer through SSH, which
already handles keys and encryption, and `rulo mirror` talks to the daemon over its local
socket.

## How it behaves

- **On a phone it starts at your sessions**: a full-screen list with the ones that need you
  first and what they ask, then the ones working, then the rest. Tap one to open it. At the
  bottom, `+ New` starts a shell or an agent and `Search` filters by project, agent or state.
  Rows do not change place while you scroll or tap, and looking at the list leaves the panes on
  your computer at their size: that changes only when you open a session.
- **Inside a session**, `‹ Sessions` is always at the bottom left and takes you back. `Next ▲N`
  shows only when another agent waits for you. `⋯` has the rest: copy text, new session, split,
  close (it asks first), help and disconnect.
- **Bar on wider screens**: it shows the project in front of you and its state. Tap it (`≡`) to
  open the interactive **Session Picker**: sessions that wait for you first, the rest grouped by
  project, with live search, `1–9` jump, close, help and detach. Tap `!N` to jump to the next
  of the other agents that wait, `+` to launch a new Shell, AI agent (`Claude`, `Agy`, `Codex`,
  `Gemini`, `OpenCode`) or split, and `⊞` / `▢` to toggle **Split View**. `◂` / `▸` switch
  tabs and `?` shows the shortcuts. A phone is a screen under 60 columns, or under 112 columns
  and 22 rows when it lies on its side.
- **Answer with a tap**: when the agent in front of you asks something with numbered answers
  (a permission, a plan, a choice), a card shows the command and one large button per answer.
  Tap one to answer, `✕ Hide` to use the agent's own menu, and `Answer` in the bar to bring the
  card back. Typing always goes to the agent. RULO checks that the question is still the same
  one before it answers. Except on a phone, terminals of 100 columns or more keep the agent's
  own menu.
- **List beside the panes**: from 112 columns (a tablet or another computer) the sessions stay
  in a list on the left, and the panes keep at least 80 columns. Click a session to open it;
  `Ctrl+B s` filters the list in place, and `Ctrl+B b` hides it or brings it back.
- **Split View**: on wide terminals (or whenever toggled with `⊞` / `Ctrl+B z`), split panes
  render side-by-side or stacked with crisp Unicode dividers. Tap any pane to focus it, or
  scroll directly inside it. On narrow portrait phone screens it defaults to the focused pane
  full screen so text stays readable.
- **Mirroring & automatic sizing**: switching tabs or typing on one device updates the other.
  Because a PTY has one size at a time, **the device you used last sets it**: when you mirror
  or type on the phone, panes resize to the phone; when you type on the Mac again (or detach),
  the Mac gets its layout back. A screen smaller than the pane shows its last lines.
- **On the Mac**: the phone icon at the bottom of the sidebar lists every connected device, since
  when, and a **Disconnect** button; its sessions keep running. While a pane has the phone's
  size, a note says **Sized for phone** and **Use this size** takes it back.
- **Title, links and copying**: the terminal's title says the project, the agent and its state.
  Links that programs embed in their text stay links when the connection and the app support
  them (`http`, `https` and `mailto` only). `Ctrl+B y` copies the pane's text to the clipboard
  of the device in your hand, and so does what a program in the pane copies while you use the
  mirror. Copying uses OSC 52, which Moshi accepts; other apps may need it turned on.
- **Persistent sessions**: detaching (`Ctrl+B` then `d`, or tapping `← Detach`) or losing the
  network never stops anything. All agents keep running in the daemon.

## Keys

Press `Ctrl+B`, then:

| Key | Action |
| --- | --- |
| `s` / `Space` | On a phone, back to the list of sessions. Elsewhere, open interactive session & project picker (filter, `1–9` jump, `Ctrl+W` close) |
| `+` / `l` | Open quick launcher (Shell, Claude, Agy, Codex, Gemini, OpenCode, Split) |
| `w` | Jump to next agent waiting for input |
| `n` / `p` | Next / previous tab |
| `1`..`9` | Jump directly to tab 1..9 |
| `o` | Next pane in the tab |
| `a` | Next agent |
| `b` | Show or hide the session list on wide terminals |
| `z` | Toggle Split View vs focused single pane |
| `%` / `"` | Split right / split down |
| `c` | New shell tab in the focused session's folder |
| `x` | Close focused pane (asks confirmation) |
| `[` / `]` | Scroll back / forward |
| `y` | Copy the pane's text to this device |
| `?` | Open shortcut & quick-action sheet |
| `d` | Detach (sessions keep running) |
| `Ctrl+B` | Send a literal `Ctrl+B` |

Every other key goes straight to the focused pane. Swiping or using the mouse wheel scrolls
the pane under your finger/cursor, including inside agents such as Claude Code and Agy.

Run `rulo mirror --list` (or `-l`) to open directly into the Session Picker.

## Setup (macOS)

In RULO, the phone icon at the bottom of the sidebar opens **Connect phone…**. It checks the
steps below, does or opens what it can, and gives you the command to copy. It never reads your
keys: it only looks at whether `~/.ssh/authorized_keys` has something in it. By hand:

1. **Turn on SSH.** System Settings › General › Sharing › Remote Login. Allow only your
   user.
2. **Make your Mac reachable.** On the same Wi-Fi, your Mac's local name works. To reach it
   from anywhere, install [Tailscale](https://tailscale.com) on the Mac and the phone and use
   the Mac's Tailscale name. Avoid exposing port 22 to the internet.
3. **Put `rulo` on your PATH** so the SSH shell finds it:

   ```sh
   mkdir -p ~/.local/bin
   ln -sf /Applications/RULO.app/Contents/MacOS/rulo ~/.local/bin/rulo
   ```

   Make sure `~/.local/bin` is in `PATH` in `~/.zprofile` (login shells) or `~/.zshenv`
   (all shells). You can also always call the full path
   `/Applications/RULO.app/Contents/MacOS/rulo mirror`.
4. **Use a key, not a password.** Create an SSH key in your phone app (Moshi keeps it in the
   iOS Keychain behind Face ID) and append its public key to `~/.ssh/authorized_keys` on the
   Mac.
5. **Connect and mirror.** Add a host in the phone app with your Mac's name and user, open
   it, and run:

   ```sh
   rulo mirror
   ```

   From another computer, use `ssh -t you@your-mac rulo mirror`. The `-t` is required:
   `rulo mirror` needs an interactive terminal.

### Auto-open on connect (recommended for phones)

- **Blink / Termius**: set the host's **Startup Command** / **Remote Command** to
  `~/.local/bin/rulo mirror` (or `~/.local/bin/rulo mirror --list` to open straight into the
  Session Picker, or `~/.local/bin/rulo mirror; exec $SHELL -l` to drop into a shell on detach).
- **Moshi**: Moshi does not use a per-host startup command box. Either:
  1. Prefix Moshi's dedicated public key in `~/.ssh/authorized_keys` on your Mac with
     `command="~/.local/bin/rulo mirror"` (works immediately with zero shell-file changes), or
  2. Enable `MOSHI_CLIENT` in Moshi **Settings › Advanced** and guard `~/.zshrc` with:
     ```sh
     if [[ -n "$SSH_CONNECTION" && -n "$MOSHI_CLIENT" && -t 0 && -t 1 && -z "$RULO_MIRROR" ]]; then
       RULO_MIRROR=1 ~/.local/bin/rulo mirror
     fi
     ```

### Swipe between tabs in Moshi

You never need a swipe: everything is a tap away. Moshi's swipes work by themselves only in
tmux, Zellij and Herdr, but you can make them send RULO's keys. `C-b` means `Ctrl+B`.

1. On the phone, open Moshi's **Settings › Gestures** and find **Terminal**.
2. Tap a swipe, choose **Custom shortcut** and then **Advanced binding…**, and type one of these:

   | Swipe | Type | What it does |
   | --- | --- | --- |
   | One finger | `C-b, n` | Next tab; after the last one it starts again |
   | Two fingers | `C-b, o` | Next pane of a split |
   | Two fingers, up or down | `C-b, s` | Back to your sessions |

`C-b, p` (previous tab), `C-b, w` (next waiting agent) and `C-b, y` (copy the pane) work too. In
the list of sessions, a swipe that has nothing to act on does nothing.

### Claude and Codex usage in Moshi

Moshi shows how much of your plan is left in its own **Inbox**, in the pill at the bottom, and in
its widgets. It does not depend on RULO or on tmux: its `moshi-hook` service reads it on the
computer with the accounts you are already signed in to. If nothing shows, run
`moshi-hook doctor`. See [Moshi's guide](https://getmoshi.app/docs/agents-usages).

### Notifications on the phone (optional)

RULO can tell your phone, through Moshi, that an agent waits for you, finished or failed:

```sh
rulo push setup    # paste the token from Moshi: Settings › Notifications › Webhook & Token
rulo push test     # send a test notification
rulo push off      # forget the token
```

- **It is off until you set it up**, because notifications pass through Moshi's servers. They
  carry the agent, what happened and the project's name, never the question, the command or
  anything else on the screen.
- It follows the events chosen in Settings › Notifications, and sends nothing while you are
  using the RULO window (in front, and used in the last two minutes).
- The token is stored in `~/.config/rulo/moshi-token`, readable only by you. Anyone who has it
  can send notifications to your phone; Moshi can replace it.

Optional: for connections that survive network changes and sleep, install Mosh on the Mac
(`brew install mosh`) and choose Mosh in the phone app. `rulo mirror` works the same way.

If the desktop app is not running, `rulo mirror` starts the daemon itself, so you can begin
a session from the phone and find it on the Mac later.

## Linux

The same steps apply: enable `sshd`, make the machine reachable (Tailscale works the same
way) and run `rulo mirror` from the SSH session. `rulo mirror` is not available on Windows.
