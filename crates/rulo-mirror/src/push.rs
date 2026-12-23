//! `rulo push`: turns the pushes to the user's phone on and off.

use rulo_agents::{AgentKind, NotificationTransition};
use rulo_core::push::{self, MOSHI_WEBHOOK, PushNote};
#[cfg(unix)]
use std::io::IsTerminal;
use std::io::{self, Write};

pub const USAGE: &str = "\
Usage: rulo push <setup | test | status | off>

Sends a notification to your phone through Moshi when an agent waits for you, finishes or
fails, following the events chosen in Settings > Notifications. Off until you set it up.

  setup    Store the API token (Moshi: Settings > Notifications > Webhook & Token)
  test     Send a test notification
  status   Say whether pushes are on
  off      Forget the token

What leaves this computer, through Moshi's servers: the agent, what happened and the name of
the project. Nothing is sent while you are using the RULO window.
";

pub fn run(args: &[String]) -> Result<(), String> {
    if let [_, extra, ..] = args {
        return Err(format!("unexpected argument {extra:?}\n\n{USAGE}"));
    }
    let path = push::token_path().ok_or("cannot find the configuration folder")?;
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help") => print!("{USAGE}"),
        Some("setup") => {
            println!(
                "RULO will send the agent, what happened and the project's name to\n\
                 {MOSHI_WEBHOOK} when an agent needs you.\n\n\
                 In Moshi, copy the token from Settings > Notifications > Webhook & Token."
            );
            print!("Token (hidden): ");
            let _ = io::stdout().flush();
            let token = read_hidden_line().map_err(|e| format!("cannot read the token: {e}"))?;
            println!();
            push::save_token(&path, &token)?;
            println!("Pushes are on. Try them with: rulo push test");
        }
        Some("test") => {
            let token = push::load_token(&path).ok_or("pushes are off; run: rulo push setup")?;
            let note = PushNote {
                agent: AgentKind::Shell,
                transition: NotificationTransition::Test,
                project: "Test notification".into(),
            };
            push::send(MOSHI_WEBHOOK, &token, &note)?;
            println!("Sent. It should reach your phone in a few seconds.");
        }
        Some("status") => println!(
            "Pushes are {}.",
            if push::load_token(&path).is_some() {
                "on"
            } else {
                "off"
            }
        ),
        Some("off") => {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(format!("cannot remove the token: {e}"));
                }
                _ => {}
            }
            println!("Pushes are off.");
        }
        Some(other) => return Err(format!("unknown command {other:?}\n\n{USAGE}")),
    }
    Ok(())
}

/// Reads a line without showing it while it is typed or pasted.
fn read_hidden_line() -> io::Result<String> {
    #[cfg(unix)]
    if io::stdin().is_terminal() {
        let _hidden = crate::tty::RawMode::hidden_input()?;
        let mut buf = [0; 4096];
        let n = crate::tty::read_stdin(&mut buf)?;
        if buf[..n].ends_with(&[crate::tty::CTRL_C]) {
            return Err(io::Error::other("cancelled"));
        }
        return Ok(String::from_utf8_lossy(&buf[..n]).into_owned());
    }
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line)
}

#[cfg(test)]
mod tests {
    #[test]
    fn extra_arguments_stop_the_command_before_it_does_anything() {
        for command in ["setup", "test", "status", "off", "--help"] {
            let err = super::run(&[command.into(), "--dry-run".into()]).unwrap_err();
            assert!(
                err.starts_with(r#"unexpected argument "--dry-run""#),
                "{err}"
            );
        }
    }
}
