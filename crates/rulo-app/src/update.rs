//! Asks GitHub for the latest release. It reads where `releases/latest` redirects to, so nothing
//! is downloaded and nothing about the user is sent. `curl` ships with every supported system.

use std::process::{Command, Stdio};
use std::time::Duration;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Homebrew refreshes its taps once a day on its own, which can be too late for a new release.
pub const BREW_COMMAND: &str = "brew update && brew upgrade --cask rulo";
/// Wait before the first check, so it never competes with startup.
pub const FIRST_CHECK: Duration = Duration::from_secs(8);
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

const LATEST_URL: &str = "https://github.com/ForLess01/RULO/releases/latest";
const TAG_URL: &str = "https://github.com/ForLess01/RULO/releases/tag/v";

type Version = (u32, u32, u32);

fn parse(version: &str) -> Option<Version> {
    let mut parts = version.split('.').map(|part| {
        let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| part.parse().ok()).flatten()
    });
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// The release `redirect` points at, when it is newer than `current`. `None` when the answer is
/// not a release of RULO.
fn newer_release(redirect: &str, current: &str) -> Option<Option<String>> {
    let (major, minor, patch) = parse(redirect.trim().strip_prefix(TAG_URL)?)?;
    let newer = (major, minor, patch) > parse(current)?;
    Some(newer.then(|| format!("{major}.{minor}.{patch}")))
}

/// The version to update to, `Ok(None)` when this one is the latest. Blocks on the network.
pub fn check() -> Result<Option<String>, String> {
    check_against(CURRENT)
}

fn check_against(current: &str) -> Result<Option<String>, String> {
    let mut curl = Command::new(if cfg!(target_os = "macos") {
        "/usr/bin/curl"
    } else {
        "curl"
    });
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        curl.creation_flags(CREATE_NO_WINDOW);
    }
    let sink = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = curl
        // `-q` comes first: it keeps the user's curlrc out of this request.
        .args(["-q", "-sSI", "--proto", "=https", "--max-time", "15"])
        .args(["-o", sink, "-w", "%{redirect_url}", LATEST_URL])
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("could not run curl: {err}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let redirect = String::from_utf8_lossy(&out.stdout);
    newer_release(&redirect, current).ok_or_else(|| format!("unexpected answer: {redirect:?}"))
}

pub fn release_url(version: &str) -> String {
    format!("{TAG_URL}{version}")
}

/// Whether Homebrew manages this installation.
pub fn installed_with_homebrew() -> bool {
    cfg!(target_os = "macos")
        && ["/opt/homebrew", "/usr/local"]
            .iter()
            .any(|prefix| std::path::Path::new(prefix).join("Caskroom/rulo").is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_newer_release_is_an_update() {
        let ask = |tag: &str| newer_release(&format!("{TAG_URL}{tag}"), "0.9.3");
        assert_eq!(ask("0.10.0"), Some(Some("0.10.0".to_string())));
        assert_eq!(ask("1.0.0\n"), Some(Some("1.0.0".to_string())));
        assert_eq!(ask("0.9.3"), Some(None));
        assert_eq!(ask("0.9.2"), Some(None));
    }

    #[test]
    fn an_answer_that_is_not_a_release_is_an_error() {
        for redirect in [
            "",
            "https://github.com/ForLess01/RULO/releases",
            "https://github.com/ForLess01/RULO/releases/tag/v1.0",
            "https://github.com/ForLess01/RULO/releases/tag/v1.0.0-rc.1",
            "https://github.com/ForLess01/RULO/releases/tag/v1.0.0.1",
            "https://github.com/ForLess01/RULO/releases/tag/v+1.0.0",
            "https://github.com/ForLess01/RULO/releases/tag/v1.0.0;rm",
            "https://example.com/ForLess01/RULO/releases/tag/v9.0.0",
        ] {
            assert_eq!(newer_release(redirect, "0.1.0"), None, "{redirect}");
        }
    }

    #[test]
    fn this_version_can_be_compared() {
        assert!(parse(CURRENT).is_some());
        assert_eq!(parse("99999999999.0.0"), None);
    }

    #[test]
    #[ignore = "asks github.com"]
    fn github_reports_a_newer_release_to_an_old_version() {
        assert!(check_against("0.0.1").expect("answer").is_some());
        assert_eq!(check_against("9999.0.0"), Ok(None));
    }
}
