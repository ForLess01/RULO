# Using RULO from your phone

`rulo attach` connects any terminal to the RULO daemon running on your computer. Over SSH
from a phone (Moshi, Blink, Termius or any other SSH or Mosh client) you get the same tabs,
chats and agents as the desktop app: they are the same sessions, not copies.

RULO opens no network port of its own. The phone reaches your computer through SSH, which
already handles keys and encryption, and `rulo attach` talks to the daemon over its local
socket.

## How it behaves

- The focused pane fills the phone screen. The bottom line shows the tab (`2/5`), the
  agent and its state, and how many agents are waiting for you.
- The desktop app and the phone mirror each other: switching tabs on one switches them on
  the other.
- A terminal has one size at a time, so **the device you used last sets it**. When you
  attach or type on the phone, the panes resize to the phone. When you type on the Mac
  again, they go back to the Mac's layout. Disconnecting the phone also gives the Mac its
  layout back.
- Detaching (`Ctrl+B` then `d`) or losing the connection never stops anything. The agents
  keep running in the daemon.

## Keys

Press `Ctrl+B`, then:

| Key | Action |
| --- | --- |
| `d` | Detach (sessions keep running) |
| `n` / `p` | Next / previous tab |
| `o` | Next pane in the tab |
| `a` | Next agent |
| `w` | Next agent waiting for input |
| `c` | New tab in the focused session's folder |
| `[` / `]` | Scroll back / forward |
| `?` | Show these keys in the status line |
| `Ctrl+B` | Send a literal `Ctrl+B` |

Every other key goes straight to the focused pane. Swiping or using the mouse wheel scrolls
the pane, including inside agents such as Claude Code.

## Setup (macOS)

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
   `/Applications/RULO.app/Contents/MacOS/rulo attach`.
4. **Use a key, not a password.** Create an SSH key in your phone app (Moshi keeps it in the
   iOS Keychain behind Face ID) and append its public key to `~/.ssh/authorized_keys` on the
   Mac.
5. **Connect and attach.** Add a host in the phone app with your Mac's name and user, open
   it, and run:

   ```sh
   rulo attach
   ```

   From another computer, use `ssh -t you@your-mac rulo attach`. The `-t` is required:
   `rulo attach` needs an interactive terminal.

Optional: for connections that survive network changes and sleep, install Mosh on the Mac
(`brew install mosh`) and choose Mosh in the phone app. `rulo attach` works the same way.

If the desktop app is not running, `rulo attach` starts the daemon itself, so you can begin
a session from the phone and find it on the Mac later.

## Linux

The same steps apply: enable `sshd`, make the machine reachable (Tailscale works the same
way) and run `rulo attach` from the SSH session. `rulo attach` is not available on Windows.
