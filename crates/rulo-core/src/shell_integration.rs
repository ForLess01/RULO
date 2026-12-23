//! Shell integration: streaming OSC 7 (CWD), OSC 133 (prompt/command lifecycle) and OSC 7501
//! (program status) parser,
//! plus automatic `zsh` bootstrap via `ZDOTDIR` without modifying user dotfiles.

use rulo_agents::StatusReport;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::OnceLock;

/// Maximum OSC payload bytes buffered before discarding an unterminated sequence.
const MAX_OSC_BYTES: usize = 4096;

/// Prompt and command lifecycle state reported by the shell via OSC 133 (FinalTerm / Ghostty).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ShellPromptState {
    #[default]
    Unknown,
    /// `OSC 133;A` — prompt start.
    Prompt,
    /// `OSC 133;B` — end of prompt / command input begins.
    CommandInput,
    /// `OSC 133;C` — command execution started.
    Running,
    /// `OSC 133;D[;exit_code]` — command finished with optional exit status.
    CommandDone(Option<i32>),
}

/// Shell-integration events extracted from the PTY byte stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscEvent {
    /// Working directory reported via `OSC 7;file://<host><path>`.
    Cwd(PathBuf),
    /// Prompt/command lifecycle transition reported via `OSC 133;...`.
    Prompt(ShellPromptState),
    /// A program's own status, or its question about support, via `OSC 7501;...`.
    Status(StatusReport),
    /// Full terminal reset, `ESC c`.
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    Ground,
    Esc,
    OscBody,
    OscEsc,
    OscDiscard,
    OscDiscardEsc,
}

/// Stateful streaming scanner for OSC 7 and OSC 133 sequences across arbitrary PTY read chunks.
///
/// Recognizes 7-bit `ESC ] ... BEL` and `ESC ] ... ESC \` only (never C1 `0x9C`/`0x9D`, which
/// would collide with UTF-8 continuation bytes). Payload buffering is strictly bounded so a
/// malformed or unterminated sequence cannot grow memory without limit.
#[derive(Debug, Clone)]
pub struct OscScanner {
    state: ScanState,
    buf: Vec<u8>,
    local_hostname: Option<String>,
}

impl Default for OscScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl OscScanner {
    pub fn new() -> Self {
        Self::with_hostname(local_hostname())
    }

    pub fn with_hostname(local_hostname: Option<String>) -> Self {
        Self {
            state: ScanState::Ground,
            buf: Vec::new(),
            local_hostname,
        }
    }

    /// Feeds a chunk of raw PTY output and appends any decoded events to `out`.
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<OscEvent>) {
        let mut with_offsets = Vec::new();
        self.feed_with_offsets(bytes, &mut with_offsets);
        out.extend(with_offsets.into_iter().map(|(_, ev)| ev));
    }

    /// Feeds a chunk of raw PTY output and appends `(byte_end_offset, OscEvent)` pairs to `out`.
    /// Each `byte_end_offset` is the byte index immediately following the OSC terminator,
    /// allowing callers to advance the terminal grid up to the exact event boundary.
    pub fn feed_with_offsets(&mut self, bytes: &[u8], out: &mut Vec<(usize, OscEvent)>) {
        let mut pending = Vec::new();
        for (idx, &b) in bytes.iter().enumerate() {
            match self.state {
                ScanState::Ground => {
                    if b == 0x1b {
                        self.state = ScanState::Esc;
                    }
                }
                ScanState::Esc => {
                    if b == b']' {
                        self.buf.clear();
                        self.state = ScanState::OscBody;
                    } else if b == 0x1b {
                        self.state = ScanState::Esc;
                    } else {
                        if b == b'c' {
                            out.push((idx + 1, OscEvent::Reset));
                        }
                        self.state = ScanState::Ground;
                    }
                }
                ScanState::OscBody => match b {
                    0x07 => {
                        pending.clear();
                        self.finish_osc(&mut pending);
                        for ev in pending.drain(..) {
                            out.push((idx + 1, ev));
                        }
                        self.state = ScanState::Ground;
                    }
                    0x1b => {
                        self.state = ScanState::OscEsc;
                    }
                    0x18 | 0x1a => {
                        // CAN / SUB abort any escape sequence.
                        self.buf.clear();
                        self.state = ScanState::Ground;
                    }
                    _ => {
                        if self.buf.len() < MAX_OSC_BYTES {
                            self.buf.push(b);
                        } else {
                            self.buf.clear();
                            self.state = ScanState::OscDiscard;
                        }
                    }
                },
                ScanState::OscEsc => match b {
                    b'\\' => {
                        pending.clear();
                        self.finish_osc(&mut pending);
                        for ev in pending.drain(..) {
                            out.push((idx + 1, ev));
                        }
                        self.state = ScanState::Ground;
                    }
                    b']' => {
                        // New OSC started before the previous one terminated.
                        self.buf.clear();
                        self.state = ScanState::OscBody;
                    }
                    0x1b => {
                        self.buf.clear();
                        self.state = ScanState::Esc;
                    }
                    _ => {
                        self.buf.clear();
                        self.state = ScanState::Ground;
                    }
                },
                ScanState::OscDiscard => match b {
                    0x07 | 0x18 | 0x1a => self.state = ScanState::Ground,
                    0x1b => self.state = ScanState::OscDiscardEsc,
                    _ => {}
                },
                ScanState::OscDiscardEsc => match b {
                    b'\\' => self.state = ScanState::Ground,
                    b']' => {
                        self.buf.clear();
                        self.state = ScanState::OscBody;
                    }
                    0x1b => self.state = ScanState::Esc,
                    _ => self.state = ScanState::Ground,
                },
            }
        }
    }

    fn finish_osc(&mut self, out: &mut Vec<OscEvent>) {
        if let Ok(payload) = std::str::from_utf8(&self.buf) {
            if let Some(rest) = payload.strip_prefix("7;") {
                if let Some(path) = parse_osc7_uri(rest, self.local_hostname.as_deref()) {
                    out.push(OscEvent::Cwd(path));
                }
            } else if let Some(rest) = payload.strip_prefix("133;") {
                out.extend(parse_osc133(rest).map(OscEvent::Prompt));
            } else if let Some(rest) = payload.strip_prefix("7501;") {
                out.extend(StatusReport::parse(rest).map(OscEvent::Status));
            }
        }
        self.buf.clear();
    }
}

/// Parses an OSC 7 `file://<host><percent-encoded-path>` URI into a local absolute `PathBuf`.
///
/// Rejects non-local hostnames (so SSH sessions on another host never overwrite the local CWD),
/// invalid percent escapes, embedded NUL bytes, and relative paths.
pub fn parse_osc7_uri(raw: &str, local_host: Option<&str>) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.len() < 7 || !trimmed[..7].eq_ignore_ascii_case("file://") {
        return None;
    }
    let after_scheme = &trimmed[7..];
    let slash_idx = after_scheme.find('/')?;
    let host = &after_scheme[..slash_idx];
    let encoded_path = &after_scheme[slash_idx..];

    if !host_is_local(host, local_host) {
        return None;
    }

    let decoded = percent_decode(encoded_path)?;
    if decoded.is_empty() || decoded.contains(&0) {
        return None;
    }

    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let mut bytes = decoded;
        while bytes.len() > 1 && bytes.last() == Some(&b'/') {
            bytes.pop();
        }
        if bytes.first() != Some(&b'/') {
            return None;
        }
        Some(PathBuf::from(OsString::from_vec(bytes)))
    }

    #[cfg(not(unix))]
    {
        let mut s = String::from_utf8(decoded).ok()?;
        // `file:///C:/Users/...` -> `C:/Users/...`
        if s.len() >= 3
            && s.as_bytes()[0] == b'/'
            && s.as_bytes()[1].is_ascii_alphabetic()
            && s.as_bytes()[2] == b':'
        {
            s.remove(0);
        }
        while s.len() > 1 && (s.ends_with('/') || s.ends_with('\\')) {
            if s.len() == 3 && s.as_bytes()[1] == b':' {
                break;
            }
            s.pop();
        }
        let path = PathBuf::from(s);
        if path.is_absolute() { Some(path) } else { None }
    }
}

/// Parses an OSC 133 payload (`A`, `B`, `C`, `D`, `D;0`, `D;1;aid=...`).
pub fn parse_osc133(payload: &str) -> Option<ShellPromptState> {
    let mut parts = payload.split(';');
    let code = parts.next()?;
    match code {
        "A" => Some(ShellPromptState::Prompt),
        "B" => Some(ShellPromptState::CommandInput),
        "C" => Some(ShellPromptState::Running),
        "D" => {
            let exit_code = parts.next().and_then(|s| {
                if s.is_empty() {
                    None
                } else {
                    s.parse::<i32>().ok()
                }
            });
            Some(ShellPromptState::CommandDone(exit_code))
        }
        _ => None,
    }
}

fn host_is_local(host: &str, local_host: Option<&str>) -> bool {
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" {
        return true;
    }
    let Some(local) = local_host else {
        return false;
    };
    if host.eq_ignore_ascii_case(local) {
        return true;
    }
    // On macOS `gethostname()` / `$HOST` often alternates between `MacBook` and `MacBook.local`.
    fn strip_local_suffix(s: &str) -> &str {
        if s.len() >= 6 && s[s.len() - 6..].eq_ignore_ascii_case(".local") {
            &s[..s.len() - 6]
        } else {
            s
        }
    }
    let a = strip_local_suffix(host);
    let b = strip_local_suffix(local);
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

fn percent_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Returns the machine's local hostname (cached on Unix).
pub fn local_hostname() -> Option<String> {
    #[cfg(unix)]
    {
        static HOSTNAME: OnceLock<Option<String>> = OnceLock::new();
        HOSTNAME
            .get_or_init(|| {
                let mut buf = [0u8; 256];
                // SAFETY: `buf` is valid writable storage of length `buf.len()`.
                let rc =
                    unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
                if rc != 0 {
                    return std::env::var("HOSTNAME").ok().filter(|s| !s.is_empty());
                }
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                let s = String::from_utf8_lossy(&buf[..end]).trim().to_string();
                if s.is_empty() { None } else { Some(s) }
            })
            .clone()
    }
    #[cfg(not(unix))]
    {
        std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .ok()
            .filter(|s| !s.is_empty())
    }
}

/// Returns true when the resolved shell executable is `zsh`.
pub fn is_zsh_shell(shell_path: &str) -> bool {
    let name = Path::new(shell_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(shell_path);
    name.trim_start_matches('-').eq_ignore_ascii_case("zsh")
}

#[cfg(unix)]
const ZSH_ENV_SCRIPT: &str = r#"# RULO automatic zsh shell integration bootstrap (.zshenv)
if [[ -n "${RULO_ORIG_ZDOTDIR+x}" ]]; then
    _rulo_user_zdotdir="$RULO_ORIG_ZDOTDIR"
else
    _rulo_user_zdotdir="$HOME"
fi
if [[ ! -o interactive ]]; then
    if [[ -n "${RULO_ORIG_ZDOTDIR+x}" ]]; then
        export ZDOTDIR="$RULO_ORIG_ZDOTDIR"
    else
        unset ZDOTDIR
    fi
    unset RULO_ORIG_ZDOTDIR
fi
if [[ -r "${_rulo_user_zdotdir}/.zshenv" ]]; then
    builtin source "${_rulo_user_zdotdir}/.zshenv"
fi
unset _rulo_user_zdotdir
"#;

#[cfg(unix)]
const ZSH_PROFILE_SCRIPT: &str = r#"# RULO automatic zsh shell integration bootstrap (.zprofile)
if [[ -n "${RULO_ORIG_ZDOTDIR+x}" ]]; then
    _rulo_user_zdotdir="$RULO_ORIG_ZDOTDIR"
else
    _rulo_user_zdotdir="$HOME"
fi
if [[ -r "${_rulo_user_zdotdir}/.zprofile" ]]; then
    builtin source "${_rulo_user_zdotdir}/.zprofile"
fi
unset _rulo_user_zdotdir
"#;

#[cfg(unix)]
const ZSH_RC_SCRIPT: &str = r#"# RULO automatic zsh shell integration bootstrap (.zshrc)
_rulo_integration_dir="$ZDOTDIR"
if [[ -n "${RULO_ORIG_ZDOTDIR+x}" ]]; then
    _rulo_user_zdotdir="$RULO_ORIG_ZDOTDIR"
    export ZDOTDIR="$RULO_ORIG_ZDOTDIR"
else
    _rulo_user_zdotdir="$HOME"
    unset ZDOTDIR
fi
unset RULO_ORIG_ZDOTDIR
if [[ -r "${_rulo_user_zdotdir}/.zshrc" ]]; then
    builtin source "${_rulo_user_zdotdir}/.zshrc"
fi
if [[ -r "${_rulo_integration_dir}/rulo-zsh-integration.zsh" ]]; then
    builtin source "${_rulo_integration_dir}/rulo-zsh-integration.zsh"
fi
unset _rulo_user_zdotdir _rulo_integration_dir
"#;

#[cfg(unix)]
const ZSH_INTEGRATION_SCRIPT: &str = r#"# RULO zsh shell integration: OSC 7 (CWD) + OSC 133 (prompt/command lifecycle)
[[ -o interactive ]] || return 0
[[ -z "${RULO_ZSH_INTEGRATION_LOADED:-}" ]] || return 0
typeset -g RULO_ZSH_INTEGRATION_LOADED=1
typeset -g _rulo_cmd_running=0

_rulo_osc7_report() {
    emulate -L zsh
    local LC_ALL=C
    local p="$PWD"
    local out="" ch hex
    local -i i len=${#p} code
    for (( i = 1; i <= len; i++ )); do
        ch="${p[i]}"
        case "$ch" in
            [A-Za-z0-9._~/-]) out+="$ch" ;;
            *)
                code=$(( #ch ))
                builtin printf -v hex '%%%02X' "$code"
                out+="$hex"
                ;;
        esac
    done
    builtin printf '\e]7;file://%s%s\a' "${HOST:-localhost}" "$out"
}

_rulo_precmd() {
    local exit_code=$?
    if (( _rulo_cmd_running )); then
        builtin printf '\e]133;D;%d\a' "$exit_code"
        _rulo_cmd_running=0
    fi
    _rulo_osc7_report
    builtin printf '\e]133;A\a'
}

_rulo_preexec() {
    _rulo_cmd_running=1
    builtin printf '\e]133;C\a'
}

if autoload -Uz add-zsh-hook 2>/dev/null; then
    add-zsh-hook chpwd _rulo_osc7_report
    add-zsh-hook precmd _rulo_precmd
    add-zsh-hook preexec _rulo_preexec
fi
"#;

/// Materializes the RULO zsh `ZDOTDIR` bootstrap files under `<state_dir>/shell-integration/zsh`.
///
/// Writes files only when their contents differ so spawning panes does not churn disk writes.
#[cfg(unix)]
pub fn prepare_zsh_integration_dir(state_dir: &Path) -> Result<PathBuf, String> {
    let dir = state_dir.join("shell-integration").join("zsh");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("failed to create zsh integration dir {:?}: {e}", dir))?;

    for (name, content) in [
        (".zshenv", ZSH_ENV_SCRIPT),
        (".zprofile", ZSH_PROFILE_SCRIPT),
        (".zshrc", ZSH_RC_SCRIPT),
        ("rulo-zsh-integration.zsh", ZSH_INTEGRATION_SCRIPT),
    ] {
        let path = dir.join(name);
        let up_to_date = std::fs::read_to_string(&path)
            .map(|existing| existing == content)
            .unwrap_or(false);
        if !up_to_date {
            std::fs::write(&path, content)
                .map_err(|e| format!("failed to write {:?}: {e}", path))?;
        }
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs_uri_path(rel: &str) -> String {
        #[cfg(windows)]
        {
            format!("/C:/{rel}")
        }
        #[cfg(not(windows))]
        {
            format!("/{rel}")
        }
    }

    fn abs_expected_path(rel: &str) -> PathBuf {
        #[cfg(windows)]
        {
            PathBuf::from(format!("C:/{rel}"))
        }
        #[cfg(not(windows))]
        {
            PathBuf::from(format!("/{rel}"))
        }
    }

    #[test]
    fn osc7_parses_local_bel_and_st_and_percent_encoding() {
        let mut scanner = OscScanner::with_hostname(Some("MacBook.local".into()));
        let mut events = Vec::new();

        let seq1 = format!(
            "hello\x1b]7;file://MacBook.local{}/\x07world",
            abs_uri_path("Users/dev/My%20Project/caf%C3%A9")
        );
        let seq2 = format!("\x1b]7;file://{}\x1b\\", abs_uri_path("tmp/work"));
        let seq3 = format!("\x1b]7;file://localhost{}\x07", abs_uri_path("var/log"));
        // Short hostname matches MacBook.local on macOS.
        let seq4 = format!("\x1b]7;file://macbook{}\x07", abs_uri_path("Users/dev"));

        scanner.feed(seq1.as_bytes(), &mut events);
        scanner.feed(seq2.as_bytes(), &mut events);
        scanner.feed(seq3.as_bytes(), &mut events);
        scanner.feed(seq4.as_bytes(), &mut events);

        assert_eq!(
            events,
            vec![
                OscEvent::Cwd(abs_expected_path("Users/dev/My Project/café")),
                OscEvent::Cwd(abs_expected_path("tmp/work")),
                OscEvent::Cwd(abs_expected_path("var/log")),
                OscEvent::Cwd(abs_expected_path("Users/dev")),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn osc7_windows_preserves_drive_root_and_rejects_driveless_paths() {
        assert_eq!(
            parse_osc7_uri("file:///C:/", Some("WORKSTATION")),
            Some(PathBuf::from("C:/"))
        );
        assert_eq!(
            parse_osc7_uri("file:///tmp/work", Some("WORKSTATION")),
            None
        );
    }

    #[test]
    fn osc7_rejects_remote_hosts_relative_paths_and_nul_bytes() {
        assert_eq!(
            parse_osc7_uri("file://prod-box.example.com/srv/app", Some("MacBook.local")),
            None
        );
        assert_eq!(
            parse_osc7_uri("file:///Users/dev/bad%00path", Some("MacBook.local")),
            None
        );
        assert_eq!(
            parse_osc7_uri("file:///Users/dev/bad%2", Some("MacBook.local")),
            None
        );
        assert_eq!(
            parse_osc7_uri("http://localhost/tmp", Some("MacBook.local")),
            None
        );
    }

    #[test]
    fn scanner_handles_sequences_split_across_reads_and_utf8_bytes() {
        let mut scanner = OscScanner::with_hostname(Some("host".into()));
        let mut events = Vec::new();

        let split_prefix = format!("host{}", abs_uri_path("tmp/sp"));
        // UTF-8 bytes containing 0x9C/0x9D continuation bytes must not confuse the scanner.
        scanner.feed("● español ✳ \x1b".as_bytes(), &mut events);
        scanner.feed(b"]7;file://", &mut events);
        scanner.feed(split_prefix.as_bytes(), &mut events);
        scanner.feed(b"lit\x1b", &mut events);
        scanner.feed(
            b"\\\x1b]133;A\x07\x1b]133;C\x07\x1b]133;D;42\x07",
            &mut events,
        );

        assert_eq!(
            events,
            vec![
                OscEvent::Cwd(abs_expected_path("tmp/split")),
                OscEvent::Prompt(ShellPromptState::Prompt),
                OscEvent::Prompt(ShellPromptState::Running),
                OscEvent::Prompt(ShellPromptState::CommandDone(Some(42))),
            ]
        );
    }

    #[test]
    fn scanner_discards_oversized_osc_and_recovers_for_next_sequence() {
        let mut scanner = OscScanner::with_hostname(Some("host".into()));
        let mut events = Vec::new();

        let recovered = format!("\x07\x1b]7;file://host{}\x07", abs_uri_path("recovered"));
        scanner.feed(b"\x1b]7;file://host/", &mut events);
        scanner.feed(&vec![b'a'; MAX_OSC_BYTES + 128], &mut events);
        scanner.feed(recovered.as_bytes(), &mut events);

        assert_eq!(events, vec![OscEvent::Cwd(abs_expected_path("recovered"))]);
    }

    #[test]
    fn osc133_parses_all_lifecycle_markers() {
        assert_eq!(parse_osc133("A"), Some(ShellPromptState::Prompt));
        assert_eq!(parse_osc133("B"), Some(ShellPromptState::CommandInput));
        assert_eq!(parse_osc133("C"), Some(ShellPromptState::Running));
        assert_eq!(parse_osc133("D"), Some(ShellPromptState::CommandDone(None)));
        assert_eq!(
            parse_osc133("D;0"),
            Some(ShellPromptState::CommandDone(Some(0)))
        );
        assert_eq!(
            parse_osc133("D;127;aid=123"),
            Some(ShellPromptState::CommandDone(Some(127)))
        );
        assert_eq!(parse_osc133("Z"), None);
    }

    #[test]
    fn detects_zsh_executable_names() {
        assert!(is_zsh_shell("/bin/zsh"));
        assert!(is_zsh_shell("/opt/homebrew/bin/zsh"));
        assert!(is_zsh_shell("-zsh"));
        assert!(!is_zsh_shell("/bin/bash"));
        assert!(!is_zsh_shell("/usr/bin/fish"));
    }

    #[cfg(unix)]
    #[test]
    fn zsh_integration_script_emits_valid_osc7_for_spaces_and_utf8() {
        if !Path::new("/bin/zsh").is_file() {
            return;
        }
        let tmp = std::env::temp_dir().join(format!("rulo-zsh-integ-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let state_dir = tmp.join("state");
        let target_dir = tmp.join("my dir café");
        std::fs::create_dir_all(&target_dir).expect("create target dir");

        let zsh_dir = prepare_zsh_integration_dir(&state_dir).expect("prepare zsh dir");
        // Verify idempotent second call succeeds without error.
        let zsh_dir2 = prepare_zsh_integration_dir(&state_dir).expect("prepare zsh dir 2");
        assert_eq!(zsh_dir, zsh_dir2);

        let script = zsh_dir.join("rulo-zsh-integration.zsh");
        let output = std::process::Command::new("/bin/zsh")
            .arg("-f")
            .arg("-i")
            .arg("-c")
            .arg(format!(
                "source '{}' && cd '{}' && _rulo_osc7_report",
                script.display(),
                target_dir.display()
            ))
            .output()
            .expect("run zsh");
        assert!(
            output.status.success(),
            "zsh failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let mut scanner = OscScanner::new();
        let mut events = Vec::new();
        scanner.feed(&output.stdout, &mut events);
        let expected = std::fs::canonicalize(&target_dir).unwrap_or(target_dir);
        let got = events
            .iter()
            .rev()
            .find_map(|e| match e {
                OscEvent::Cwd(p) => Some(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())),
                _ => None,
            })
            .expect("expected OSC 7 CWD event from zsh");
        assert_eq!(got, expected);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn osc7501_reports_probe_and_reset_survive_any_chunking() {
        let stream = b"a\x1b]7501;?\x1b\\b\x1b]7501;state=working\x07\x1bc\x1b[c";
        for size in 1..=stream.len() {
            let mut scanner = OscScanner::with_hostname(None);
            let mut events = Vec::new();
            for chunk in stream.chunks(size) {
                scanner.feed(chunk, &mut events);
            }
            assert_eq!(events.len(), 3, "chunks of {size}: {events:?}");
            assert_eq!(events[0], OscEvent::Status(StatusReport::Probe));
            assert!(matches!(
                events[1],
                OscEvent::Status(StatusReport::Set { .. })
            ));
            assert_eq!(events[2], OscEvent::Reset);
        }
    }
}
