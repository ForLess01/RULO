use crate::types::{
    ActionMode, AgentKind, AgentStatus, BackgroundActivity, NotificationAction,
    NotificationTransition, PendingPrompt, PromptLine, PromptOption, PromptPlan, PromptPlanKind,
};
use crate::usage_limit::{current_notice, is_limit_notice};
use regex::Regex;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::OnceLock;

fn resolved_prose_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:fixed|resolved|no\s+errors?|0\s+errors?|sin\s+errores?|all\s+tests?\s+passed|pasaron|pasó|bypasses|eliminat(?:ed|es)|cleared)\b",
        )
        .expect("valid regex")
    })
}

fn failure_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Strong signals only. A bare `error:` counts solely at the start of a line
        // (optionally after one glyph, e.g. a bullet), as tools print it; mid-sentence
        // it is an agent quoting an error in prose.
        Regex::new(
            r"(?i)(?:\b(?:build failed|tests? failed|compilation failed|fatal error|panic:\s*\S+|traceback \(most recent call last\)|exit status [1-9]\d*|yarn error|cargo error)\b|(?:^|\s)npm ERR!|^(?:[^\w\s]\s+)?error(?:\[E\d+\])?:\s*\S+)",
        )
        .expect("valid regex")
    })
}

fn rate_limit_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:429\s+(?:too\s+many\s+requests|rate[_\s\-]?limit)|rate_limit_exceeded|rate_limit_error|resource_exhausted|insufficient_quota|quota\s+exceeded|usage\s+limit\s+reached|token\s+limit\s+exceeded|you\s+have\s+reached\s+your\s+(?:current\s+)?(?:usage\s+|rate\s+)?limit|rate\s+limit\s+(?:reached|exceeded)|error:\s*rate[_\s\-]?limit)\b",
        )
        .expect("valid regex")
    })
}

fn working_hint_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            // Generic activity words ("thinking", "generating", ...) only count on a
            // status line: at line start (after an optional glyph) and followed by an
            // ellipsis. Anywhere else they are ordinary prose in the agent's answer.
            // Braille range U+2801..U+28FF covers both 6-dot (`⠋..⠏`) and 8-dot (`⣷..⣿`) CLI spinners.
            r"(?im)(?:(?:esc|ctrl\+c)\s+(?:to\s+)?(?:cancel|interrupt)|esc interrupt|running \d+ shell|^\s*(?:\S\s+)?(?:cogitating|thinking|reasoning|generating|evaluating|streaming|working|running|searching|reading|editing|writing|analyzing|planning|building|testing|compiling|exploring|checking|fetching|updating|verifying|executing|synthesizing|processing|loading|connecting|calling|invoking|churning|brewing|simmering|pondering)\s*(?:…|\.\.\.)|^\s*[✻✶✽✢✳⏺]\s+\S.*(?:…|\.\.\.)|[\u{2801}-\u{28ff}]\s+\S+)",
        )
        .expect("valid regex")
    })
}

pub(crate) fn is_working_hint(text: &str) -> bool {
    working_hint_re().is_match(text)
}

fn approval_hint_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?im)(?:\b(?:do you want to (?:proceed|allow|run|make this edit)|allow once|allow always|yes, allow|waiting for approval|approve this|approval required|permission required|press enter to confirm)\b|\[\s*[yY]\s*/\s*[nN]\s*\])",
        )
        .expect("valid regex")
    })
}

fn numbered_option_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*(?:([❯›>•→])\s*)?(\d+)[\.\)]\s+(.+)$").expect("valid regex"))
}

/// An option in a box of Gemini, whose cursor is the dot that starts a message elsewhere.
fn boxed_option_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*[│┃]\s*(?:(●)\s*)?(\d+)[\.\)]\s+(.+?)\s*[│┃]?\s*$").expect("valid regex")
    })
}

fn has_boxed_cursor(line: &str) -> bool {
    let caps = boxed_option_re().captures(line);
    caps.is_some_and(|c| c.get(1).is_some())
}

fn binary_yn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\s*([yY])\s*/\s*([nN])\s*\]").expect("valid regex"))
}

fn agent_from_name(name: &str) -> Option<AgentKind> {
    match name {
        "claude" | "claude-code" => Some(AgentKind::Claude),
        "codex" => Some(AgentKind::Codex),
        "agy" | "antigravity" | "antigravity-cli" => Some(AgentKind::Agy),
        "opencode" => Some(AgentKind::OpenCode),
        "gemini" | "gemini-cli" => Some(AgentKind::Gemini),
        _ => None,
    }
}

fn basename_lower(token: &str) -> String {
    let token = token.trim_matches(|c| c == '"' || c == '\'');
    let base = token.rsplit(['/', '\\']).next().unwrap_or(token);
    base.to_ascii_lowercase()
}

fn is_script_interpreter(base: &str) -> bool {
    matches!(
        base,
        "node" | "nodejs" | "bun" | "deno" | "npx" | "pnpx" | "tsx" | "ts-node"
    ) || base.starts_with("python")
}

fn is_shell_binary(base: &str) -> bool {
    matches!(base, "sh" | "bash" | "zsh" | "fish" | "dash")
}

/// Classifies one process by its exact argv[0] basename. For script interpreters
/// (`node .../bin/claude`) and wrapper shells (`bash .../bin/agy`) the script
/// basename (or an npm package directory such as `claude-code`) is used instead.
/// Returns `(agent, argv0_is_interpreter)`.
fn agent_from_argv(segment: &str) -> (Option<AgentKind>, bool) {
    let tokens: Vec<&str> = segment.split_whitespace().collect();
    agent_from_tokens(&tokens)
}

fn agent_from_tokens(tokens: &[&str]) -> (Option<AgentKind>, bool) {
    let Some(&argv0) = tokens.first() else {
        return (None, false);
    };
    let rest = &tokens[1..];
    let base0 = basename_lower(argv0).trim_start_matches('-').to_string();
    if base0 == "env" {
        let mut idx = 0usize;
        while idx < rest.len() {
            let tok = rest[idx];
            if tok == "--" {
                idx += 1;
                break;
            }
            if tok == "-u" || tok == "-C" {
                idx = (idx + 2).min(rest.len());
                continue;
            }
            if tok.starts_with('-') || tok.contains('=') {
                idx += 1;
                continue;
            }
            break;
        }
        return agent_from_tokens(&rest[idx..]);
    }
    if let Some(kind) = agent_from_name(&base0) {
        return (Some(kind), false);
    }
    // Native installers run a versioned binary: `.../claude/versions/2.1.345`.
    let mut parents = argv0.rsplit(['/', '\\']).skip(1);
    if parents
        .next()
        .is_some_and(|p| p.eq_ignore_ascii_case("versions"))
        && let Some(kind) = parents
            .next()
            .and_then(|p| agent_from_name(&p.to_ascii_lowercase()))
    {
        return (Some(kind), false);
    }
    if is_shell_binary(&base0) {
        // Wrapper launcher scripts: `bash /Users/u/.local/bin/agy`.
        // Keep `argv0_is_interpreter = false` so interactive shells and unrelated
        // shell scripts never allow stale screen-banner fallback.
        let mut idx = 0usize;
        while idx < rest.len() {
            let tok = rest[idx];
            if tok == "--" {
                idx += 1;
                break;
            }
            if tok == "-o" || tok == "+o" {
                idx = (idx + 2).min(rest.len());
                continue;
            }
            if tok.starts_with('-') {
                // `-c` / `-lc` runs an inline command string, not a launcher script path.
                if !tok.starts_with("--") && tok[1..].contains('c') {
                    return (None, false);
                }
                idx += 1;
                continue;
            }
            break;
        }
        if let Some(&script_tok) = rest.get(idx) {
            let script = basename_lower(script_tok);
            let stem = script.strip_suffix(".sh").unwrap_or(&script);
            if let Some(kind) = agent_from_name(stem) {
                return (Some(kind), false);
            }
        }
        return (None, false);
    }
    if !is_script_interpreter(&base0) {
        return (None, false);
    }
    for tok in rest.iter().copied().filter(|t| !t.starts_with('-')).take(1) {
        let script = basename_lower(tok);
        let stem = script
            .strip_suffix(".js")
            .or_else(|| script.strip_suffix(".mjs"))
            .or_else(|| script.strip_suffix(".cjs"))
            .or_else(|| script.strip_suffix(".py"))
            .unwrap_or(&script);
        if let Some(kind) = agent_from_name(stem) {
            return (Some(kind), true);
        }
        // npm layouts: `.../@anthropic-ai/claude-code/cli.js`, `.../gemini-cli/...`
        for comp in tok.split(['/', '\\']) {
            let comp = comp.to_ascii_lowercase();
            if let Some(kind) = agent_from_name(&comp).filter(|_| {
                matches!(
                    comp.as_str(),
                    "claude-code" | "gemini-cli" | "antigravity-cli"
                )
            }) {
                return (Some(kind), true);
            }
        }
    }
    (None, true)
}

fn cmd_has_agent_token(text: &str, token: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .any(|part| part.eq_ignore_ascii_case(token))
}

/// Detects the agent of a pane. The exact argv[0] basename of the live process
/// (`cmdline` segments are separated by ` | `) is the primary signal. Window title and
/// screen text are only a weak fallback, used when no process info is available or the
/// process is a generic script interpreter that did not resolve to an agent.
pub fn detect_agent_kind(process_cmdline: &str, title: &str, screen_text: &str) -> AgentKind {
    let mut weak_fallback_allowed = true;
    let mut any_segment = false;
    for segment in process_cmdline.split('|') {
        if segment.trim().is_empty() {
            continue;
        }
        any_segment = true;
        let (kind, interpreter) = agent_from_argv(segment);
        if let Some(kind) = kind {
            return kind;
        }
        if !interpreter {
            weak_fallback_allowed = false;
        }
    }
    if any_segment && !weak_fallback_allowed {
        return AgentKind::Shell;
    }

    // Weak fallback: terminal OSC window title
    let t = title.to_ascii_lowercase();
    if t.contains("claude") {
        return AgentKind::Claude;
    }
    if t.contains("codex") {
        return AgentKind::Codex;
    }
    if t.contains("antigravity") || cmd_has_agent_token(&t, "agy") {
        return AgentKind::Agy;
    }
    if t.contains("opencode") || t.starts_with("oc |") || t.starts_with("oc|") || t == "oc" {
        return AgentKind::OpenCode;
    }
    if t.contains("gemini") {
        return AgentKind::Gemini;
    }

    // Weak fallback: banner text in the tail of the screen
    let tail = last_n_lines(screen_text, 20).join("\n");
    let tail_lower = tail.to_ascii_lowercase();
    if tail_lower.contains("claude code") || tail_lower.contains("auto mode on") {
        return AgentKind::Claude;
    }
    if tail_lower.contains("ask codex") || tail_lower.contains("openai codex") {
        return AgentKind::Codex;
    }
    if tail_lower.contains("antigravity cli") {
        return AgentKind::Agy;
    }
    if tail_lower.contains("opencode") && tail_lower.contains("ctrl+p") {
        return AgentKind::OpenCode;
    }
    if tail_lower.contains("gemini cli") || tail_lower.contains("google gemini") {
        return AgentKind::Gemini;
    }

    AgentKind::Shell
}

pub fn last_n_lines(text: &str, n: usize) -> Vec<&str> {
    if n == 0 {
        return Vec::new();
    }
    let mut rev: Vec<&str> = Vec::with_capacity(n.min(64));
    let mut skipping = true;
    for raw in text.rsplit('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if skipping {
            if line.trim().is_empty() {
                continue;
            }
            skipping = false;
        }
        rev.push(line);
        if rev.len() >= n {
            break;
        }
    }
    rev.reverse();
    rev
}

fn is_opencode_spinner_glyph(c: char) -> bool {
    matches!(
        c,
        '■' | '□'
            | '▪'
            | '▫'
            | '⬝'
            | '⬞'
            | '◼'
            | '◻'
            | '◾'
            | '◽'
            | '⬛'
            | '⬜'
            | '▀'
            | '▄'
            | '█'
            | '▌'
            | '▐'
            | '░'
            | '▒'
            | '▓'
            | '▖'..='▟'
    )
}

/// Detects OpenCode's animated Knight-Rider square/block progress bar (`■■■□□□`, `⬝⬝▪▪▪⬝⬝⬝`,
/// `▪▪▪▪▪▪▪▪`, `⬝⬝⬝⬝⬝⬝⬝⬝`) on a line without matching ASCII banners.
fn has_opencode_spinner_bar(text: &str) -> bool {
    text.lines().any(|line| {
        let mut run = 0usize;
        for ch in line.chars() {
            if matches!(
                ch,
                '■' | '□' | '▪' | '▫' | '⬝' | '⬞' | '◼' | '◻' | '◾' | '◽'
            ) {
                run += 1;
                if run >= 3 {
                    return true;
                }
            } else {
                run = 0;
            }
        }
        false
    })
}

fn strip_box_and_block_art(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if "─━═│┃┌┐└┘├┤┬┴┼╭╮╰╯".contains(c) || is_opencode_spinner_glyph(c)
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Claude Code's model line (`Opus 5.6 with high effort · Claude Pro`) and effort chip
/// (`◉ high · /effort`).
fn claude_model_chrome_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:(?:claude )?(?:opus|sonnet|haiku|fable) [\d.]+.*(?: effort\b| · (?:claude|api) ).*|\W*\w+ · /effort)$",
        )
        .expect("valid regex")
    })
}

fn is_model_line(cleaned: &str) -> bool {
    cleaned.chars().count() <= 90 && claude_model_chrome_re().is_match(cleaned)
}

fn is_banner_or_chrome_line(cleaned: &str) -> bool {
    if cleaned.is_empty() {
        return true;
    }
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("esc to cancel")
        || lower.contains("esc to dismiss")
        || lower.contains("esc interrupt")
        || lower.contains("esc again to interrupt")
        || lower.contains("ctrl+c to interrupt")
        || lower.contains("? for shortcuts")
        || lower.contains("accept-edits")
        || lower.contains("auto-approved")
        || lower.contains("auto mode on")
        || lower.contains("narrator off")
        || lower.contains("shift+tab to cycle")
        || lower.contains("shift+tab agents")
        || lower.contains("tab agents")
        || lower.contains("ctrl+p commands")
        || lower.contains("ctrl+x")
        || lower.contains("ctrl+f fullscreen")
        || lower.starts_with("antigravity cli")
        || lower.starts_with("claude code")
        || lower.starts_with("opencode")
        || lower.starts_with("/update to install")
        || lower.starts_with("ask anything")
        || lower.starts_with("ask codex")
        || lower.starts_with("resume with")
        || lower.starts_with("agy --conversation=")
        || lower.starts_with("claude --resume")
    {
        return true;
    }
    // Skip email / account header lines (e.g. `user@gmail.com (Google AI Pro)`)
    if cleaned.contains('@') && !cleaned.contains(' ') {
        return true;
    }
    if lower.contains("@gmail.com")
        || lower.contains("(google ai")
        || lower.contains("(claude ")
        || lower.contains("(chatgpt ")
    {
        return true;
    }
    // Skip bare workspace path banner lines (`~/Developer`, `~/Developer/rulo`)
    if (cleaned.starts_with("~/") || cleaned.starts_with('/')) && !cleaned.contains(' ') {
        return true;
    }
    // Skip bare model spec banner lines (`Gemini 4 Neon (High)`, `GPT-5.2 ...`)
    if (lower.starts_with("gemini ")
        || lower.starts_with("gpt-")
        || lower.starts_with("claude opus")
        || lower.starts_with("claude sonnet"))
        && cleaned.len() <= 48
    {
        return true;
    }
    false
}

pub fn strip_prompt_footer_chrome(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let cleaned = strip_box_and_block_art(raw);
        if is_banner_or_chrome_line(&cleaned) {
            continue;
        }
        out.push(cleaned);
    }
    out
}

pub fn detect_terminal_failure(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let lines = strip_prompt_footer_chrome(text);
    if lines.is_empty() {
        return false;
    }
    let start = lines.len().saturating_sub(8);
    for line in &lines[start..] {
        if resolved_prose_re().is_match(line) {
            continue;
        }
        if failure_re().is_match(line) {
            return true;
        }
    }
    false
}

pub fn detect_terminal_rate_limit(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let lines = strip_prompt_footer_chrome(text);
    if lines.is_empty() {
        return false;
    }
    let start = lines.len().saturating_sub(10);
    if current_notice(&lines[start..]).is_some() {
        return true;
    }
    for line in &lines[start..] {
        if resolved_prose_re().is_match(line) {
            continue;
        }
        if rate_limit_re().is_match(line) {
            return true;
        }
    }
    false
}

fn claude_interrupt_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?im)\b(?:esc to cancel|ctrl\+c to interrupt)\b").expect("valid regex")
    })
}

fn gemini_interrupt_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?im)\b(?:esc to (?:cancel|interrupt)|ctrl\+c to interrupt)\b")
            .expect("valid regex")
    })
}

fn codex_interrupt_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?im)\besc to (?:cancel|interrupt)\b").expect("valid regex"))
}

fn opencode_interrupt_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?im)\besc\s+(?:again\s+to\s+)?interrupt\b").expect("valid regex")
    })
}

pub fn agent_is_accepting_input(agent: AgentKind, text: &str) -> bool {
    let tail_lines = last_n_lines(text, 15);
    let tail = tail_lines.join("\n");

    match agent {
        AgentKind::Agy => {
            if working_hint_re().is_match(&tail) {
                return false;
            }
            tail_lines.iter().any(|l| {
                let s = l.trim_start_matches(|c: char| c.is_whitespace() || c == '│' || c == '┃');
                s.starts_with('>') || s.starts_with('❯') || s.starts_with('›')
            })
        }
        AgentKind::Claude => {
            if claude_interrupt_re().is_match(&tail) || working_hint_re().is_match(&tail) {
                return false;
            }
            tail_lines
                .iter()
                .any(|l| l.trim_start().starts_with('❯') || l.trim_start().starts_with('>'))
        }
        AgentKind::Gemini => {
            if gemini_interrupt_re().is_match(&tail) || working_hint_re().is_match(&tail) {
                return false;
            }
            tail_lines
                .iter()
                .any(|l| l.trim_start().starts_with('>') || l.trim_start().starts_with('❯'))
        }
        AgentKind::OpenCode => {
            if opencode_interrupt_re().is_match(&tail)
                || working_hint_re().is_match(&tail)
                || has_opencode_spinner_bar(&tail)
            {
                return false;
            }
            // The idle home screen centers the prompt box, so in a tall pane its
            // `ctrl+p commands` hint sits well above the 15-line tail: scan the whole
            // visible screen for the idle chrome, while the interrupt hint above stays
            // tail-scoped because it always renders in the bottom status rows.
            text.contains("ctrl+p")
                || text.contains("OpenCode")
                || text.contains("ctrl+x")
                || text.contains("tab agents")
        }
        AgentKind::Codex => {
            if codex_interrupt_re().is_match(&tail) || working_hint_re().is_match(&tail) {
                return false;
            }
            tail.contains('›')
                || tail.contains("Ask Codex")
                || tail.to_ascii_lowercase().contains("gpt-")
        }
        AgentKind::Shell => true,
    }
}

pub fn infer_agent_status(
    agent: AgentKind,
    screen_text: &str,
    recently_output_active: bool,
    previous: AgentStatus,
) -> AgentStatus {
    if !agent.is_ai_agent() {
        return if recently_output_active {
            AgentStatus::Working
        } else {
            AgentStatus::Idle
        };
    }

    let tail = last_n_lines(screen_text, 18).join("\n");

    if shows_dialog(agent, screen_text) {
        return AgentStatus::Blocked;
    }
    if detect_terminal_rate_limit(&tail) {
        return AgentStatus::RateLimited;
    }

    let working_hint = working_hint_re().is_match(&tail)
        || (agent == AgentKind::OpenCode
            && (has_opencode_spinner_bar(&tail) || opencode_interrupt_re().is_match(&tail)));

    let approval_surface = strip_prompt_footer_chrome(&tail).join("\n");
    if !working_hint
        && (approval_hint_re().is_match(&approval_surface)
            || has_selectable_tui_menu(&approval_surface)
            // Without its box, Gemini's cursor would be the dot of a message.
            || (tail.lines().any(has_boxed_cursor) && has_selectable_tui_menu(&tail)))
    {
        return AgentStatus::Blocked;
    }

    let accepting_input = agent_is_accepting_input(agent, screen_text);

    // Do not treat transient screen edits (typing in the prompt, scrolling, resizing, or
    // TUI footer/clock refreshes) as a new Working turn when the prompt is already idle
    // and no working hint is visible. Once Working has started, keep it Working while
    // output continues streaming.
    if working_hint
        || (recently_output_active && (!accepting_input || previous == AgentStatus::Working))
    {
        return AgentStatus::Working;
    }

    if accepting_input {
        if matches!(previous, AgentStatus::Working | AgentStatus::Blocked) {
            if detect_terminal_failure(&tail) {
                return AgentStatus::Failed;
            }
            return AgentStatus::Done;
        }
        return if matches!(previous, AgentStatus::Done | AgentStatus::Failed) {
            previous
        } else {
            AgentStatus::Idle
        };
    }

    previous
}

fn bg_subagent_count_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:\b(\d+)\s+(?:local\s+|active\s+|running\s+|background\s+)?(sub-?agents?|agents?|workers?)\b|\brunning\s+(\d+)\s+(?:local\s+|background\s+)?(sub-?agents?|agents?|workers?)\b)",
        )
        .expect("valid regex")
    })
}

fn bg_task_count_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:\b(\d+)\s+(?:running\s+)?background\s+(tasks?|shells?|bashes?|terminals?|jobs?|commands?|processes?)\b|\b(\d+)\s+(?:running\s+)(tasks?|shells?|terminals?|jobs?|commands?)\b|\b(\d+)\s+(tasks?|shells?|bashes?|terminals?)\s+(?:running|in\s+(?:the\s+)?background)\b|\brunning\s+(\d+)\s+(?:background\s+)?(tasks?|shells?|terminals?|commands?)\b|\b(\d+)\s+running\s+in\s+(?:the\s+)?background\b)",
        )
        .expect("valid regex")
    })
}

fn bg_done_or_zero_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:no\s+(?:background|running|active)\s+(?:tasks?|agents?|sub-?agents?|shells?)|(?:all\s+)?(?:background\s+tasks?|sub-?agents?|agents?)\s+(?:completed|finished|done|stopped))\b",
        )
        .expect("valid regex")
    })
}

fn is_prompt_input_line(line: &str) -> bool {
    let s = line.trim_start_matches(|c: char| c.is_whitespace() || c == '│' || c == '┃');
    s.starts_with('❯') || s.starts_with('>') || s.starts_with('›')
}

/// Whether a line in the bottom tail looks like TUI status/footer chrome (rather than chat prose)
/// so mentions of "2 background tasks" in an agent's written answer never false-positive.
fn is_background_chrome_line(line: &str, at_or_below_prompt: bool) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.len() > 140 {
        return false;
    }
    if at_or_below_prompt {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("↓ to ")
        || lower.contains("ctrl+")
        || lower.contains("shift+tab")
        || lower.contains("esc to")
        || lower.contains("in background")
        || lower.contains("in the background")
    {
        return true;
    }
    let first = trimmed.chars().next().unwrap_or(' ');
    let has_status_glyph = is_braille_spinner(first)
        || matches!(
            first,
            '✻' | '✶'
                | '✽'
                | '✢'
                | '✳'
                | '●'
                | '○'
                | '◦'
                | '•'
                | '▸'
                | '▹'
                | '⚙'
                | '⚡'
                | '│'
                | '┃'
                | '─'
                | '╭'
                | '╰'
                | '└'
                | '├'
                | '⟳'
                | '⏳'
        );
    if has_status_glyph && trimmed.len() <= 110 {
        return true;
    }
    // Compact status chip line (no sentence period at end) with separator or trailing running marker
    trimmed.len() <= 84
        && !trimmed.ends_with('.')
        && (trimmed.contains('·')
            || trimmed.contains('|')
            || lower.ends_with("running")
            || lower.contains("(running)")
            || lower.contains("local agent")
            || lower.contains("background task")
            || lower.contains("background shell")
            || lower.contains("background terminal"))
}

/// Detects active background subagents, background CLI tasks/shells, and OS background child
/// processes running under a pane (even when the main chat prompt is already `Ready`).
pub fn detect_background_activity(
    agent: AgentKind,
    screen_text: &str,
    os_bg_procs: u16,
) -> BackgroundActivity {
    let mut subagents: u16 = 0;
    let mut screen_bg_tasks: u16 = 0;
    let mut bg_noun: Option<&'static str> = None;

    if agent.is_ai_agent() {
        let tail = last_n_lines(screen_text, 14);
        let last_prompt_idx = tail.iter().rposition(|l| is_prompt_input_line(l));

        for (idx, line) in tail.iter().enumerate() {
            let at_or_below_prompt = last_prompt_idx.is_some_and(|p| idx >= p);
            if !is_background_chrome_line(line, at_or_below_prompt) {
                continue;
            }
            if bg_done_or_zero_re().is_match(line) {
                continue;
            }
            let lower = line.to_ascii_lowercase();

            for cap in bg_subagent_count_re().captures_iter(line) {
                let (num_str, noun) = if let (Some(n), Some(k)) = (cap.get(1), cap.get(2)) {
                    (n.as_str(), k.as_str())
                } else if let (Some(n), Some(k)) = (cap.get(3), cap.get(4)) {
                    (n.as_str(), k.as_str())
                } else {
                    continue;
                };
                let full_match = cap.get(0).map(|m| m.as_str()).unwrap_or("");
                let full_lower = full_match.to_ascii_lowercase();
                let noun_lower = noun.to_ascii_lowercase();
                // Bare "2 agents" requires explicit running/chrome context (`local`, `running`,
                // `↓`, `·`, `ctrl+`, spinner) so generic labels never false-positive.
                let explicit_subagent = noun_lower.contains("sub")
                    || noun_lower.contains("worker")
                    || full_lower.contains("local")
                    || full_lower.contains("running")
                    || full_lower.contains("active")
                    || full_lower.contains("background")
                    || lower.contains("↓ to")
                    || lower.contains("running")
                    || lower.contains("ctrl+");
                if !explicit_subagent {
                    continue;
                }
                if let Ok(n) = num_str.parse::<u16>()
                    && n > 0
                {
                    subagents = subagents.max(n);
                }
            }
            if subagents == 0
                && (lower.contains("subagent running")
                    || lower.contains("sub-agent running")
                    || lower.contains("running subagent")
                    || lower.contains("running sub-agent"))
            {
                subagents = 1;
            }

            for cap in bg_task_count_re().captures_iter(line) {
                let (num_str, noun_opt) = if let (Some(n), Some(k)) = (cap.get(1), cap.get(2)) {
                    (n.as_str(), Some(k.as_str()))
                } else if let (Some(n), Some(k)) = (cap.get(3), cap.get(4)) {
                    (n.as_str(), Some(k.as_str()))
                } else if let (Some(n), Some(k)) = (cap.get(5), cap.get(6)) {
                    (n.as_str(), Some(k.as_str()))
                } else if let (Some(n), Some(k)) = (cap.get(7), cap.get(8)) {
                    (n.as_str(), Some(k.as_str()))
                } else if let Some(n) = cap.get(9) {
                    (n.as_str(), None)
                } else {
                    continue;
                };
                if let Ok(n) = num_str.parse::<u16>()
                    && n > 0
                {
                    screen_bg_tasks = screen_bg_tasks.max(n);
                    if bg_noun.is_none() {
                        bg_noun = Some(match noun_opt.map(|s| s.to_ascii_lowercase()).as_deref() {
                            Some(k) if k.starts_with("shell") || k.starts_with("bash") => "shell",
                            Some(k) if k.starts_with("term") => "term",
                            Some(k) if k.starts_with("proc") => "proc",
                            _ => "task",
                        });
                    }
                }
            }
            if screen_bg_tasks == 0
                && (lower.contains("running in background")
                    || lower.contains("running in the background"))
            {
                screen_bg_tasks = 1;
                if bg_noun.is_none() {
                    bg_noun = Some("task");
                }
            }
        }
    }

    // Background OS processes overlap with CLI-reported background shell/command tasks, while
    // in-process subagents are distinct: take max(screen_bg_tasks, os_bg_procs) + subagents.
    let bg_tasks = screen_bg_tasks.max(os_bg_procs);
    let total = subagents.saturating_add(bg_tasks);
    if total == 0 {
        return BackgroundActivity::default();
    }

    let detail = if subagents > 0 && bg_tasks > 0 {
        format!("{subagents} sub · {bg_tasks} bg")
    } else if subagents > 0 {
        if subagents == 1 {
            "1 subagent".to_string()
        } else {
            format!("{subagents} subagents")
        }
    } else if screen_bg_tasks > 0 {
        let noun = bg_noun.unwrap_or("task");
        if bg_tasks == 1 {
            format!("1 bg {noun}")
        } else {
            format!("{bg_tasks} bg {noun}s")
        }
    } else if bg_tasks == 1 {
        "1 bg proc".to_string()
    } else {
        format!("{bg_tasks} bg procs")
    };

    BackgroundActivity {
        count: total,
        detail,
    }
}

/// Shown for a blocked agent whose question cannot be read from the screen.
pub const GENERIC_BLOCKED_DETAIL: &str = "Waiting for approval";

pub fn extract_live_status_line(
    agent: AgentKind,
    status: AgentStatus,
    screen_text: &str,
) -> String {
    match status {
        AgentStatus::Done => return "Ready".to_string(),
        AgentStatus::RateLimited => return "Rate limited".to_string(),
        AgentStatus::Failed => return "Failed".to_string(),
        AgentStatus::Blocked => {
            let (preview, question) =
                extract_smart_preview(screen_text, NotificationTransition::Blocked, agent);
            let first_line = preview.and_then(|p| p.lines().next().map(str::to_string));
            if let Some(q) = question.or(first_line) {
                let clean = strip_box_and_block_art(&q);
                if !clean.is_empty() && !is_banner_or_chrome_line(&clean) {
                    return truncate_chars(&clean, 36);
                }
            }
            return GENERIC_BLOCKED_DETAIL.to_string();
        }
        AgentStatus::Idle => {
            return if agent.is_ai_agent() {
                "Ready".to_string()
            } else {
                "zsh".to_string()
            };
        }
        AgentStatus::Working => {}
    }

    // 1. Prefer the exact live status line rendered by this specific AI CLI
    //    (e.g. Agy's `⣷ Running command...`, Claude's `✻ Churning…`, Codex's `• Working`).
    if let Some(native) = extract_native_agent_status(agent, screen_text) {
        return native;
    }

    // 2. Fallback: classify the most recent semantic activity across visible output.
    if let Some(label) = classify_working_activity(screen_text) {
        return label;
    }
    "Working".to_string()
}

fn is_braille_spinner(c: char) -> bool {
    ('\u{2801}'..='\u{28ff}').contains(&c)
}

/// Start of the turn meter some agents append to their status line: `(2m 4s · ↓ 7.6k tokens)`.
fn turn_meter_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\(\s*(?:(?:\d+[dhms]\s*)+(?:[·•,)…]|$)|[↑↓]\s*\d)").expect("valid regex")
    })
}

/// The line where an agent animates what it is doing: a spinner, a clock and its shortcuts.
pub(crate) fn is_status_line(line: &str) -> bool {
    let line = line.trim();
    let first = line.chars().next().unwrap_or(' ');
    let animated = is_braille_spinner(first)
        || is_opencode_spinner_glyph(first)
        || matches!(first, '✻' | '✶' | '✽' | '✢' | '✳' | '✦');
    let lower = line.to_ascii_lowercase();
    (animated && (line.contains('…') || line.contains("...") || line.contains('(')))
        || ["esc to interrupt", "esc interrupt", "esc to cancel"]
            .iter()
            .any(|hint| lower.contains(hint))
        || turn_meter_re().is_match(line)
}

fn turn_tokens(line: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"([↑↓])\s*(\d[\d.,]*\s?[kKmM]?)\s*tokens?\b").expect("valid regex")
    });
    let cap = re.captures(line)?;
    Some(format!("{} {}", &cap[1], cap[2].trim()))
}

/// Cleans a CLI's native spinner status line into a crisp header label: strips the turn meter,
/// shortcut hints like `(esc to interrupt · 12s)`, trailing ellipses, and extra padding. RULO
/// shows the time and the tokens on their own.
fn clean_native_status_label(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if let Some(meter) = turn_meter_re().find(s) {
        s = s[..meter.start()].trim();
    }
    // Strip trailing shortcut/timer parentheticals like `(esc to cancel)` or `(12s • esc to interrupt)`
    if let Some(idx) = s.find('(') {
        let paren_lower = s[idx..].to_ascii_lowercase();
        if paren_lower.contains("esc")
            || paren_lower.contains("ctrl+c")
            || paren_lower.contains("interrupt")
            || paren_lower.contains("cancel")
        {
            s = s[..idx].trim();
        }
    }
    // Strip inline `esc interrupt` / `esc again to interrupt` / `esc to cancel` suffix without parens
    for marker in [
        "esc again to interrupt",
        "esc to interrupt",
        "esc to cancel",
        "ctrl+c to interrupt",
        "esc interrupt",
    ] {
        if let Some(idx) = s.to_ascii_lowercase().find(marker) {
            s = s[..idx].trim();
        }
    }
    let s = s
        .trim_matches(|c: char| {
            matches!(c, '.' | '…' | '·' | '•' | '-' | ' ' | '│' | '┃')
                || is_opencode_spinner_glyph(c)
                || is_braille_spinner(c)
        })
        .trim();
    // Never accept pure symbol / spinner-bar strings (e.g. `⬝⬝⬝⬝⬝⬝⬝⬝` or `▪▪▪▪▪▪▪▪`).
    if s.chars().filter(|c| c.is_alphanumeric()).count() < 2 || is_banner_or_chrome_line(s) {
        return None;
    }
    Some(truncate_chars(s, 28))
}

/// Reads the live spinner / status line directly from the active AI CLI's own TUI chrome
/// so the header reflects each agent's exact state (`Working`, `Running command`, `Churning`,
/// `Thinking`, etc.) instead of guessing from older scrollback lines.
pub fn extract_native_agent_status(agent: AgentKind, screen_text: &str) -> Option<String> {
    native_status(agent, screen_text).map(|(label, _)| label)
}

/// Tokens of the turn in progress as the agent's status line reports them, such as `↓ 7.6k`.
pub fn extract_turn_tokens(agent: AgentKind, screen_text: &str) -> Option<String> {
    native_status(agent, screen_text)?.1
}

/// The label of the live status line and the tokens it reports.
fn native_status(agent: AgentKind, screen_text: &str) -> Option<(String, Option<String>)> {
    let read = |line: &str| clean_native_status_label(line).map(|label| (label, turn_tokens(line)));
    let tail = last_n_lines(screen_text, 10);
    for raw in tail.iter().rev() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut chars = trimmed.chars();
        let Some(first) = chars.next() else {
            continue;
        };
        let rest = chars.as_str().trim_start();

        match agent {
            AgentKind::Agy => {
                if is_braille_spinner(first) && !rest.is_empty() {
                    if let Some(found) = read(rest) {
                        return Some(found);
                    }
                }
            }
            AgentKind::Claude => {
                let is_claude_spinner =
                    is_braille_spinner(first) || matches!(first, '✻' | '✶' | '✽' | '✢' | '✳' | '·');
                if is_claude_spinner && !rest.is_empty() {
                    let lower = rest.to_ascii_lowercase();
                    if rest.contains('…')
                        || rest.contains("...")
                        || lower.contains("esc to")
                        || lower.contains("ctrl+c")
                    {
                        if let Some(found) = read(rest) {
                            return Some(found);
                        }
                    }
                }
            }
            AgentKind::Codex => {
                let lower = trimmed.to_ascii_lowercase();
                if is_braille_spinner(first)
                    || ((first == '•' || first == '◦')
                        && (lower.contains("esc to") || rest.contains("...") || rest.contains('…')))
                {
                    if let Some(found) = read(rest) {
                        return Some(found);
                    }
                }
            }
            AgentKind::OpenCode => {
                if has_opencode_spinner_bar(trimmed) || opencode_interrupt_re().is_match(trimmed) {
                    let without_blocks: String = trimmed
                        .chars()
                        .filter(|&c| !is_opencode_spinner_glyph(c) && !is_braille_spinner(c))
                        .collect();
                    if let Some(found) = read(&without_blocks) {
                        return Some(found);
                    }
                    // No explicit label next to the spinner bar: let `classify_working_activity`
                    // inspect recent tool lines (Edit, Read, Bash, Thinking, ...) before falling
                    // back to `"Working"`.
                    return None;
                }
            }
            AgentKind::Gemini => {
                if (is_braille_spinner(first) || first == '✦') && !rest.is_empty() {
                    if let Some(found) = read(rest) {
                        return Some(found);
                    }
                }
            }
            AgentKind::Shell => return None,
        }
    }
    None
}

/// Inspects recent visible lines to identify the live AI action (`Running command`, `Reading`,
/// `Editing`, `Searching`, `Calling tool`, `Building`, `Running tests`, `Thinking`, `Responding`).
pub fn classify_working_activity(screen_text: &str) -> Option<String> {
    let lines = strip_prompt_footer_chrome(screen_text);
    for raw in lines.iter().rev().take(16) {
        let cleaned = raw
            .trim_start_matches(|c: char| "●•◦○▸▹▶→←✱⚙⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏✳✻✽✶· ".contains(c))
            .trim();
        if cleaned.chars().filter(|c| c.is_alphanumeric()).count() < 2
            || cleaned.starts_with('>')
            || cleaned.starts_with('❯')
            || cleaned.starts_with('›')
        {
            continue;
        }
        let lower = cleaned.to_ascii_lowercase();

        // 1. Testing & Building (high-signal command categories)
        if lower.contains("cargo test")
            || lower.contains("running tests")
            || lower.contains("unit test")
            || lower.contains("pytest")
            || lower.contains("vitest")
            || lower.contains("jest")
        {
            return Some("Running tests".to_string());
        }
        if lower.contains("cargo build")
            || lower.contains("cargo check")
            || lower.contains("compiling ")
            || lower.contains("building ")
            || lower.contains("bundling ")
            || lower.contains("pdflatex")
            || lower.contains("latexmk")
            || lower.contains("xelatex")
            || lower.contains("lualatex")
            || lower.contains("tectonic")
        {
            return Some("Building".to_string());
        }

        // 2. Running shell / terminal commands
        if lower.contains("run_command")
            || lower.contains("running command")
            || lower.contains("running shell")
            || lower.contains("running 1 shell")
            || lower.starts_with("bash(")
            || lower.starts_with("bash ")
            || lower.starts_with("shell(")
            || lower.starts_with("exec(")
            || lower.starts_with("ran ")
            || lower.starts_with("executing ")
            || lower.starts_with("running ")
            || lower.starts_with("$ ")
        {
            return Some("Running command".to_string());
        }

        // 3. Editing / Writing files
        if lower.contains("edit_file")
            || lower.contains("write_file")
            || lower.contains("replace_file")
            || lower.contains("apply_patch")
            || lower.starts_with("edit(")
            || lower.starts_with("edit ")
            || lower.starts_with("write(")
            || lower.starts_with("write ")
            || lower.starts_with("patch ")
            || lower.starts_with("editing ")
            || lower.starts_with("edited ")
            || lower.starts_with("writing ")
            || lower.starts_with("wrote ")
            || lower.starts_with("updating ")
            || lower.starts_with("modifying ")
            || lower.starts_with("patching ")
            || lower.starts_with("creating ")
        {
            if let Some(file) = extract_short_filename(cleaned) {
                return Some(truncate_chars(&format!("Editing {file}"), 28));
            }
            return Some("Editing".to_string());
        }

        // 4. Reading / Exploring files
        if lower.contains("read_file")
            || lower.contains("view_file")
            || lower.starts_with("read(")
            || lower.starts_with("reading ")
            || lower.starts_with("read ")
            || lower.starts_with("list ")
            || lower.starts_with("explored ")
            || lower.starts_with("exploring ")
            || lower.starts_with("viewing ")
            || lower.starts_with("inspecting ")
        {
            if let Some(file) = extract_short_filename(cleaned) {
                return Some(truncate_chars(&format!("Reading {file}"), 28));
            }
            return Some("Reading".to_string());
        }

        // 5. Searching codebase or web
        if lower.contains("search_web")
            || lower.contains("web search")
            || lower.contains("webfetch")
            || lower.contains("fetching ")
            || lower.contains("browsing ")
        {
            return Some("Searching web".to_string());
        }
        if lower.contains("grep")
            || lower.contains("ripgrep")
            || lower.contains("glob(")
            || lower.starts_with("glob ")
            || lower.contains("find_by_name")
            || lower.starts_with("searching ")
            || lower.starts_with("search(")
            || lower.starts_with("finding ")
        {
            return Some("Searching".to_string());
        }

        // 6. MCP / Tool calls
        if lower.contains("mcp tool")
            || lower.contains("mcp/")
            || lower.starts_with("called ")
            || lower.starts_with("calling ")
            || lower.starts_with("using tool")
            || lower.contains("call_mcp_tool")
        {
            return Some("Calling tool".to_string());
        }

        // 7. Thinking / Planning / Reasoning
        if lower.starts_with("thought for")
            || lower.contains("thinking")
            || lower.contains("reasoning")
            || lower.contains("planning")
            || lower.contains("cogitating")
            || lower.contains("analyzing")
            || lower.contains("evaluating")
        {
            return Some("Thinking".to_string());
        }
    }

    // Fallback: if there's active streaming prose (not banner/chrome), label as Responding
    if lines.iter().rev().take(6).any(|l| {
        let s = l.trim();
        s.len() >= 12 && !s.starts_with('>') && !s.starts_with('❯')
    }) {
        return Some("Responding".to_string());
    }
    None
}

fn extract_short_filename(line: &str) -> Option<String> {
    for tok in line.split(|c: char| {
        c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '"' | '\'' | '`' | ',')
    }) {
        let t = tok.trim_end_matches(':');
        if t.len() < 3 || t.starts_with("http") || t.contains('@') {
            continue;
        }
        let base = t.rsplit('/').next().unwrap_or(t);
        if let Some(dot) = base.rfind('.') {
            let ext = &base[dot + 1..];
            if !ext.is_empty()
                && ext.len() <= 6
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
                && base[..dot].chars().any(|c| c.is_ascii_alphanumeric())
            {
                return Some(base.to_string());
            }
        }
    }
    None
}

fn cooking_elapsed_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^[✻✽✶✳✢✦✧·•*\-–—\s]*(?:[a-z]+(?:ed|ing)|thought)\s+for\s+\d+(?:h|m|s|ms)\b",
        )
        .expect("valid regex")
    })
}

fn is_preview_noise_line(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return true;
    }
    let alnum_count = trimmed.chars().filter(|c| c.is_alphanumeric()).count();
    if alnum_count < 3 {
        return true;
    }
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("type a message")
        || lower.starts_with("send a message")
        || lower.starts_with("ask a follow-up")
        || lower.starts_with("write a message")
        || lower.starts_with("enter to send")
        || lower.starts_with("press enter")
        || lower.starts_with("bypass permissions")
        || lower.starts_with("auto-accept")
        || lower.starts_with("plan mode")
        || lower.starts_with("default mode")
        || lower.starts_with("edits on")
        || lower.contains("ctrl+t")
        || lower.contains("ctrl+o")
        || lower.contains("ctrl+r")
        || lower.contains("ctrl+b")
        || lower.contains("shift+tab")
        || lower.contains("? for ")
        || lower.contains("↓ to view")
        || lower.contains("↓ to manage")
        || lower.contains("tab to ")
        || lower.contains("tokens")
            && (lower.contains("ctx") || lower.contains("context") || lower.contains('$'))
        || (lower.contains("% left") || lower.contains("% context")) && trimmed.len() <= 80
        || (lower.contains("background task") || lower.contains("local agent"))
            && lower.contains('·')
            && trimmed.len() <= 72
    {
        return true;
    }
    // Skip short elapsed-time status lines such as `✽ Baked for 1m 23s` or `Thought for 8s`
    if trimmed.len() <= 56 && cooking_elapsed_re().is_match(trimmed) {
        return true;
    }
    false
}

fn clean_preview_line(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(|c: char| "●•◦❯›>✻✽✶✳✢✦✧ ".contains(c))
        .trim()
        .to_string()
}

fn join_preview_lines(lines: &[String], max_chars: usize) -> Option<String> {
    let mut out = String::new();
    for line in lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if !out.is_empty() {
            if out.chars().count() + 1 + t.chars().count() > max_chars {
                let remaining = max_chars.saturating_sub(out.chars().count() + 1);
                if remaining >= 18 {
                    out.push('\n');
                    out.push_str(&truncate_chars(t, remaining));
                }
                break;
            }
            out.push('\n');
        }
        if out.is_empty() && t.chars().count() > max_chars {
            out.push_str(&truncate_chars(t, max_chars));
            break;
        }
        out.push_str(t);
    }
    if out.is_empty() { None } else { Some(out) }
}

/// A horizontal rule, such as the one drawn above an input box.
fn is_rule_line(line: &str) -> bool {
    !line.trim_start().starts_with(['╰', '└'])
        && line.chars().filter(|c| "─━═▔".contains(*c)).count() >= 10
}

/// The words of a screen line, or `None` when it is blank or part of the agent's interface.
fn answer_text(raw: &str) -> Option<String> {
    let cleaned = strip_box_and_block_art(raw);
    if is_model_line(&cleaned) || is_banner_or_chrome_line(&cleaned) {
        return None;
    }
    let text = clean_preview_line(cleaned.trim_start_matches('⏺'));
    (!is_preview_noise_line(&text)).then_some(text)
}

/// Screen lines of the agent's last answer: without the input box and what sits under it, and
/// without anything up to the user's last message.
fn last_answer_lines(screen_text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = screen_text.lines().collect();
    let has_words = |ls: &[&str]| ls.iter().any(|l| answer_text(l).is_some());

    if let Some(i) = lines.iter().rposition(|l| is_prompt_input_line(l)) {
        let boxed = lines[..i]
            .iter()
            .rfind(|l| !l.trim().is_empty())
            .is_some_and(|l| is_rule_line(l));
        if boxed || !has_words(&lines[i + 1..]) {
            lines.truncate(i);
        }
    }
    if let Some(i) = lines.iter().rposition(|l| is_prompt_input_line(l)) {
        // `>` may also be a quote that closes the answer.
        let maybe_quote = lines[i].trim_start().starts_with('>');
        if !maybe_quote || has_words(&lines[i + 1..]) {
            lines.drain(..=i);
        }
    }
    lines
}

/// Whether Claude Code shows its header and no message under it: a new session, or one whose
/// only prompt was cancelled, which puts it back in the input box.
pub(crate) fn has_no_messages(agent: AgentKind, screen_text: &str) -> bool {
    if agent != AgentKind::Claude {
        return false;
    }
    let lines: Vec<&str> = screen_text.lines().collect();
    let Some(input) = lines.iter().rposition(|l| is_prompt_input_line(l)) else {
        return false;
    };
    let above = &lines[..input];
    let boxed = above
        .iter()
        .rfind(|l| !l.trim().is_empty())
        .is_some_and(|l| is_rule_line(l));
    boxed
        && !above.iter().any(|l| is_prompt_input_line(l))
        && above
            .iter()
            .any(|l| is_model_line(&strip_box_and_block_art(l)))
}

/// Leaves out the stock question of an approval prompt when something more useful is above it.
pub(crate) fn drop_stock_question(body: String) -> String {
    match body.rsplit_once('\n') {
        Some((what, "Do you want to proceed?" | "Do you want to continue?" | "Proceed?")) => {
            what.to_string()
        }
        _ => body,
    }
}

/// The end of the agent's last answer, with the lines the terminal wrapped joined back.
fn complete_preview(screen_text: &str) -> Option<String> {
    const MAX_CHARS: usize = 240;
    const MAX_LINES: usize = 3;
    /// Agents wrap a few columns before the edge.
    const WRAP_SLACK: usize = 4;

    let len = |s: &str| s.chars().count();
    let width = screen_text
        .lines()
        .map(|l| len(l.trim_end()))
        .max()
        .unwrap_or(0);
    let mut lines: Vec<String> = Vec::new();
    // Length of the screen line above, 0 when the next one starts a new paragraph.
    let mut above = 0;
    for raw in last_answer_lines(screen_text) {
        let Some(text) = answer_text(raw) else {
            above = 0;
            continue;
        };
        let starts_item = raw.trim_start().starts_with(['●', '⏺', '•', '-', '*'])
            || numbered_option_re().is_match(raw);
        let first_word = text.split(' ').next().map_or(0, len);
        match lines.last_mut() {
            Some(last) if *last == text => {}
            Some(last)
                if above > 0 && !starts_item && above + 1 + first_word + WRAP_SLACK > width =>
            {
                last.push(' ');
                last.push_str(&text);
            }
            _ => lines.push(text),
        }
        above = len(raw.trim_end());
    }

    let mut picked: Vec<String> = Vec::new();
    let mut room = MAX_CHARS;
    for line in lines.iter().rev().take(MAX_LINES) {
        // A clipped line only helps when enough of it fits.
        if len(line) > room && room < 60 {
            break;
        }
        let line = truncate_chars(line, room);
        room = room.saturating_sub(len(&line) + 1);
        picked.insert(0, line);
    }
    (!picked.is_empty()).then(|| picked.join("\n"))
}

pub fn extract_smart_preview(
    screen_text: &str,
    transition: NotificationTransition,
    _agent: AgentKind,
) -> (Option<String>, Option<String>) {
    let raw_lines = strip_prompt_footer_chrome(screen_text);
    if raw_lines.is_empty() {
        return (None, None);
    }

    let start = raw_lines.len().saturating_sub(28);
    let mut question: Option<String> = None;
    let mut question_idx: Option<usize> = None;
    let mut entries: Vec<String> = Vec::new();

    for raw in &raw_lines[start..] {
        // On Blocked screens, skip numbered menu options (`1. Yes`, `2. No`, ...) because
        // those are already rendered as interactive buttons; keep the tool/command + question.
        if transition == NotificationTransition::Blocked && numbered_option_re().is_match(raw) {
            continue;
        }
        let trimmed = clean_preview_line(raw);
        if is_preview_noise_line(&trimmed) {
            continue;
        }
        // Avoid repeating consecutive identical lines from TUI redraw frames
        if entries.last().is_some_and(|prev| prev == &trimmed) {
            continue;
        }
        if trimmed.ends_with('?') && trimmed.chars().count() >= 6 {
            question = Some(truncate_chars(&trimmed, 140));
            question_idx = Some(entries.len());
        }
        entries.push(trimmed);
    }

    if entries.is_empty() {
        return (None, question);
    }

    let preview = match transition {
        NotificationTransition::Blocked => {
            if let Some(q_idx) = question_idx {
                let mut picked = Vec::new();
                if q_idx > 0 {
                    // Include up to 2 preceding context lines (e.g. tool name / command)
                    let ctx_start = q_idx.saturating_sub(2);
                    for line in &entries[ctx_start..q_idx] {
                        if line.chars().count() >= 4 {
                            picked.push(truncate_chars(line, 110));
                        }
                    }
                }
                picked.push(truncate_chars(&entries[q_idx], 130));
                join_preview_lines(&picked, 240)
            } else {
                let tail_start = entries.len().saturating_sub(3);
                join_preview_lines(&entries[tail_start..], 240)
            }
        }
        NotificationTransition::Failed => {
            if let Some(err_idx) = entries
                .iter()
                .rposition(|l| !resolved_prose_re().is_match(l) && failure_re().is_match(l))
            {
                let mut picked = Vec::new();
                if err_idx > 0 && entries[err_idx - 1].chars().count() >= 6 {
                    picked.push(truncate_chars(&entries[err_idx - 1], 100));
                }
                picked.push(truncate_chars(&entries[err_idx], 150));
                if err_idx + 1 < entries.len() && entries[err_idx + 1].chars().count() >= 6 {
                    picked.push(truncate_chars(&entries[err_idx + 1], 90));
                }
                join_preview_lines(&picked, 240)
            } else {
                let tail_start = entries.len().saturating_sub(3);
                join_preview_lines(&entries[tail_start..], 240)
            }
        }
        NotificationTransition::RateLimited => {
            if let Some(rl_idx) = entries.iter().rposition(|l| {
                is_limit_notice(l)
                    || !resolved_prose_re().is_match(l) && rate_limit_re().is_match(l)
            }) {
                let mut picked = vec![truncate_chars(&entries[rl_idx], 150)];
                if rl_idx + 1 < entries.len() && entries[rl_idx + 1].chars().count() >= 6 {
                    picked.push(truncate_chars(&entries[rl_idx + 1], 90));
                }
                join_preview_lines(&picked, 240)
            } else {
                let tail_start = entries.len().saturating_sub(2);
                join_preview_lines(&entries[tail_start..], 240)
            }
        }
        NotificationTransition::Complete
        | NotificationTransition::Stalled
        | NotificationTransition::Test => {
            let preview = complete_preview(screen_text);
            question = preview
                .as_deref()
                .and_then(|p| p.lines().last())
                .filter(|l| l.ends_with('?'))
                .map(str::to_string);
            preview
        }
    };

    (preview, question)
}

fn sanitize_action_label(raw: &str, existing: &mut HashSet<String>, max_len: usize) -> String {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut candidate = truncate_chars(&collapsed, max_len);
    if candidate.is_empty() {
        candidate = "Option".to_string();
    }
    let mut final_label = candidate.clone();
    let mut suffix = 2;
    while existing.contains(&final_label) {
        final_label = format!(
            "{} ({})",
            truncate_chars(&candidate, max_len.saturating_sub(4)),
            suffix
        );
        suffix += 1;
    }
    existing.insert(final_label.clone());
    final_label
}

fn humanize_tui_option_label(raw: &str) -> String {
    let raw = raw.trim();
    let lower = raw.to_ascii_lowercase().replace('’', "'");
    if lower.starts_with("yes, and switch to auto mode") {
        return "Yes + auto mode".to_string();
    }
    if lower.starts_with("yes, and don't ask again")
        || lower.starts_with("yes, always")
        || lower.starts_with("allow always")
        || lower.starts_with("always allow")
    {
        return "Always allow".to_string();
    }
    if lower == "yes" || lower.starts_with("allow once") {
        return "Yes".to_string();
    }
    if lower == "no"
        || lower.starts_with("no,")
        || lower.starts_with("deny")
        || lower.starts_with("reject")
    {
        return "No".to_string();
    }
    truncate_chars(raw, 28)
}

fn nav_keys(selected_idx: usize, target_idx: usize) -> Vec<String> {
    let mut keys = Vec::new();
    if target_idx > selected_idx {
        for _ in 0..(target_idx - selected_idx) {
            keys.push("down".to_string());
        }
    } else if selected_idx > target_idx {
        for _ in 0..(selected_idx - target_idx) {
            keys.push("up".to_string());
        }
    }
    keys.push("enter".to_string());
    keys
}

/// One option of a numbered menu on screen.
struct MenuOption {
    num: usize,
    /// The selection cursor is on it.
    marked: bool,
    label: String,
    /// Its line, counted from the first line of the text.
    line: usize,
}

/// Lines from the bottom of the screen that can hold a menu.
const MENU_LINES: usize = 24;

/// Collects the bottom-most run of consecutively numbered options (`1.`, `2.`, ...)
/// in the last [`MENU_LINES`] lines. A new `1.` starts a new run, so a prose list printed above
/// the real menu never wins over it.
fn collect_numbered_menu(text: &str) -> Vec<MenuOption> {
    let all = last_n_lines(text, usize::MAX);
    let first = all.len().saturating_sub(MENU_LINES);
    let mut best: Vec<MenuOption> = Vec::new();
    let mut items: Vec<MenuOption> = Vec::new();

    let boxed = all[first..].iter().any(|l| has_boxed_cursor(l));

    for (line, raw) in all.iter().enumerate().skip(first) {
        let caps = numbered_option_re().captures(raw);
        let caps = caps.or_else(|| boxed_option_re().captures(raw).filter(|_| boxed));
        let Some(caps) = caps else {
            continue;
        };
        let marked = caps.get(1).is_some();
        let Some(num) = caps.get(2).and_then(|m| m.as_str().parse::<usize>().ok()) else {
            continue;
        };
        let label = caps.get(3).map(|m| m.as_str().trim()).unwrap_or("");
        if !(1..=6).contains(&num) || label.is_empty() {
            continue;
        }
        let continues_run = items.last().is_some_and(|last| num == last.num + 1);
        if !continues_run {
            if items.len() >= 2 {
                best = std::mem::take(&mut items);
            }
            items.clear();
            if num != 1 {
                continue;
            }
        }
        items.push(MenuOption {
            num,
            marked,
            label: label.to_string(),
            line,
        });
    }

    if items.len() >= 2 { items } else { best }
}

/// The dashed line Claude draws above and below the command or file it asks about.
fn is_dashed_rule(line: &str) -> bool {
    let line = line.trim();
    line.chars().count() >= 10 && line.chars().all(|c| "╌╍┄┅┈┉".contains(c))
}

/// The full line that starts a dialog. It begins at the first column, unlike anything inside.
fn is_dialog_top(line: &str) -> bool {
    line.starts_with('╭')
        || (line.starts_with(['─', '▔'])
            && line.trim_end().chars().all(|c| "─▔".contains(c))
            && line.trim_end().chars().count() >= 10)
}

/// A line of the conversation around a dialog: a message, a tool call or a progress line.
fn is_transcript_line(line: &str) -> bool {
    line.starts_with(['⏺', '●', '•', '❯', '›', '✻', '✶', '✽', '✢', '✳'])
}

/// A question with numbered choices that is live on screen.
struct MenuSheet {
    /// What is asked, from the top of the dialog down to the question.
    lines: Vec<PromptLine>,
    /// The top of the dialog is not on screen.
    cut: bool,
    options: Vec<(MenuOption, String)>,
}

/// Finds the live menu and everything that belongs to it, and nothing else: output above the
/// dialog can keep changing while the question stays the same.
fn menu_sheet(text: &str) -> Option<MenuSheet> {
    let items = collect_numbered_menu(text);
    if items.len() < 2 || items.iter().filter(|o| o.marked).count() != 1 {
        return None;
    }
    let all = last_n_lines(text, usize::MAX);
    let last = items.last()?.line;
    // A numbered message of the user looks like a menu, but the conversation goes on under it.
    if all[last + 1..].iter().any(|l| is_transcript_line(l)) {
        return None;
    }
    let bar = |c: char| matches!(c, '│' | '┃');
    let clean = |i: usize| all[i].trim_matches(|c: char| c.is_whitespace() || bar(c));

    let mut lines = Vec::new();
    let mut code = false;
    let mut cut = true;
    for i in (0..items[0].line).rev() {
        let raw = all[i];
        if is_dashed_rule(raw) {
            code = !code;
            continue;
        }
        if !code && (is_dialog_top(raw) || is_transcript_line(raw)) {
            cut = false;
            break;
        }
        if clean(i).is_empty() {
            continue;
        }
        let text = if code {
            let inner = raw.trim_end();
            let inner = inner.trim_start().strip_prefix(bar).unwrap_or(inner);
            inner.strip_prefix(' ').unwrap_or(inner)
        } else {
            clean(i)
        };
        lines.push(PromptLine {
            text: text.to_string(),
            code,
        });
    }
    lines.reverse();
    // Without its question it is a draft in the input box, or scrolled too far to tell.
    if lines.last().is_none_or(|l| l.code) {
        return None;
    }

    let ends: Vec<usize> = items[1..]
        .iter()
        .map(|o| o.line)
        .chain([all.len()])
        .collect();
    let options = items
        .into_iter()
        .zip(ends)
        .map(|(o, end)| {
            let detail: Vec<&str> = (o.line + 1..end)
                .map(clean)
                .take_while(|l| {
                    !l.is_empty()
                        && !is_rule_line(l)
                        && !is_banner_or_chrome_line(l)
                        && !l.starts_with(['╰', '↑'])
                })
                .collect();
            let detail = detail.join(" ");
            (o, detail)
        })
        .collect();
    Some(MenuSheet {
        lines,
        cut,
        options,
    })
}

impl MenuSheet {
    /// Tells this question from any other. Moving the selection should change the navigation
    /// keys, not the question.
    fn fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.lines.hash(&mut h);
        for (option, detail) in &self.options {
            (option.num, &option.label, detail).hash(&mut h);
        }
        h.finish()
    }
}

/// The question an agent is waiting on, when it is a menu with one answer. Whatever cannot be
/// shown and answered faithfully (checkboxes, longer lists, previews) is left to the chat.
pub fn pending_prompt(text: &str) -> Option<PendingPrompt> {
    const MAX_LINES: usize = 60;
    let sheet = menu_sheet(text)?;
    let last = sheet.options.last()?.0.line;
    let goes_on = last_n_lines(text, usize::MAX)[last + 1..]
        .iter()
        .any(|l| numbered_option_re().is_match(l));
    let odd = |(o, detail): &(MenuOption, String)| {
        let label = &o.label;
        label.starts_with(['☐', '☑', '☒', '◻', '◼'])
            || (label.starts_with('[') && label.chars().nth(2) == Some(']'))
            || [label, detail]
                .iter()
                .any(|t| t.contains(['│', '┃', '┌', '└', '╭', '╰']))
    };
    if goes_on || sheet.options.iter().any(odd) {
        return None;
    }

    let menu = sheet.fingerprint();
    // These open a text field, so they only make sense in the chat.
    let needs_typing = |label: &str| {
        let label = label.to_ascii_lowercase();
        label.starts_with("type something") || label.starts_with("chat about this")
    };
    let options = sheet
        .options
        .into_iter()
        .filter(|(o, _)| !needs_typing(&o.label))
        .map(|(o, detail)| {
            // Claude explains some choices on the same line.
            let (label, detail) = match o.label.split_once(" · ") {
                Some((label, note)) => (label, format!("{note} {detail}").trim().to_string()),
                None => (o.label.as_str(), detail),
            };
            PromptOption {
                id: menu_option_id(o.num),
                label: label.to_string(),
                detail,
            }
        })
        .collect::<Vec<_>>();
    if options.is_empty() {
        return None;
    }
    let mut lines = sheet.lines;
    let extra = lines.len().saturating_sub(MAX_LINES);
    lines.drain(..extra);
    Some(PendingPrompt {
        menu,
        lines,
        clipped: sheet.cut || extra > 0,
        options,
    })
}

fn menu_option_id(num: usize) -> String {
    format!("opt_{num}")
}

/// An interactive approval menu shows a selection cursor (`❯`, `›`, ...) on one of
/// its options; a plain numbered list in the agent's answer does not.
fn has_selectable_tui_menu(text: &str) -> bool {
    let items = collect_numbered_menu(text);
    items.len() >= 2 && items.iter().any(|o| o.marked)
}

fn last_line_lowercase(text: &str) -> String {
    let line = text.trim_end().lines().next_back().unwrap_or("");
    line.to_ascii_lowercase()
}

/// A dialog with choices, such as a question from Claude or an approval in Codex. Its footer also
/// says "esc to cancel", which otherwise reads as work in progress.
pub(crate) fn dialog_menu(screen: &str) -> bool {
    let footer = last_line_lowercase(screen);
    (footer.contains("enter to select") || footer.contains("enter to confirm"))
        && footer.contains("esc to cancel")
        && has_selectable_tui_menu(screen)
}

pub(crate) fn claude_permission_menu(tail: &str) -> bool {
    if !last_line_lowercase(tail).contains("esc to cancel") {
        return false;
    }
    let Some((_, menu)) = tail.rsplit_once("Do you want to ") else {
        return false;
    };
    let Some((question, choices)) = menu.split_once('\n') else {
        return false;
    };
    question.trim_end().ends_with('?') && has_selectable_tui_menu(choices)
}

/// Whether the agent has a dialog open that only the user can close, whatever it reports.
pub fn shows_dialog(agent: AgentKind, screen: &str) -> bool {
    let tail = last_n_lines(screen, 18).join("\n");
    // Claude's permission sheet ends in "esc to cancel", also used during generation. Only a
    // live, selected menu may override that working hint.
    (agent == AgentKind::Claude && claude_permission_menu(&tail))
        || dialog_menu(screen)
        || (agent == AgentKind::Codex && codex_question(screen))
}

/// A question of Codex, with or without choices: `Question 1/2 (2 unanswered)` over its footer,
/// which wraps in a narrow pane and also says "esc to interrupt".
fn codex_question(screen: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let heading =
        RE.get_or_init(|| Regex::new(r"(?m)^\W*Question \d+/\d+\b").expect("valid regex"));
    let last = last_n_lines(screen, 4);
    let footer = last
        .iter()
        .rposition(|l| l.contains("to submit answer") || l.contains("to submit all"));
    footer.is_some_and(|at| !last[at..].iter().any(|l| is_transcript_line(l)))
        && heading.is_match(screen)
}

/// Identity of the live menu on screen, if there is one.
pub(crate) fn menu_fingerprint(text: &str) -> Option<u64> {
    menu_sheet(text).map(|sheet| sheet.fingerprint())
}

/// Never deliver stale relative arrows to another prompt or a shell.
pub fn live_menu_keys(
    agent: AgentKind,
    text: &str,
    choice: &str,
    expected: u64,
) -> Option<Vec<String>> {
    if infer_agent_status(agent, text, false, AgentStatus::Blocked) != AgentStatus::Blocked
        || menu_fingerprint(text) != Some(expected)
    {
        return None;
    }
    let items = collect_numbered_menu(text);
    if items.iter().filter(|o| o.marked).count() != 1 {
        return None;
    }
    let selected = items.iter().position(|o| o.marked)?;
    let target = items.iter().position(|o| menu_option_id(o.num) == choice)?;
    Some(nav_keys(selected, target))
}

pub fn extract_tui_numbered_menu(text: &str) -> Option<PromptPlan> {
    let items = collect_numbered_menu(text);

    if items.len() < 2 {
        return None;
    }

    let selected_idx = items.iter().position(|o| o.marked).unwrap_or(0);
    let menu = menu_fingerprint(text);
    let mut seen = HashSet::new();
    let mut actions = Vec::new();
    for (idx, option) in items.iter().take(4).enumerate() {
        let pretty = humanize_tui_option_label(&option.label);
        let label = sanitize_action_label(&pretty, &mut seen, 30);
        actions.push(NotificationAction {
            id: menu_option_id(option.num),
            menu,
            label,
            mode: ActionMode::Keys,
            keys: nav_keys(selected_idx, idx),
            text: String::new(),
        });
    }

    Some(PromptPlan {
        kind: PromptPlanKind::TuiMenu,
        actions,
        reply_placeholder: None,
        reply_prefix_keys: Vec::new(),
        timeout_secs: 300,
    })
}

pub fn extract_binary_yn_prompt(text: &str) -> Option<PromptPlan> {
    let tail = last_n_lines(text, 8).join("\n");
    if !binary_yn_re().is_match(&tail) {
        return None;
    }
    Some(PromptPlan {
        kind: PromptPlanKind::BinaryYn,
        actions: vec![
            NotificationAction {
                id: "yes".to_string(),
                menu: None,
                label: "Yes".to_string(),
                mode: ActionMode::TextSubmit,
                keys: Vec::new(),
                text: "y".to_string(),
            },
            NotificationAction {
                id: "no".to_string(),
                menu: None,
                label: "No".to_string(),
                mode: ActionMode::TextSubmit,
                keys: Vec::new(),
                text: "n".to_string(),
            },
        ],
        reply_placeholder: Some("Type your reply...".to_string()),
        reply_prefix_keys: Vec::new(),
        timeout_secs: 300,
    })
}

pub fn build_prompt_plan(
    transition: NotificationTransition,
    raw_text: &str,
    preview: Option<&str>,
    _question: Option<&str>,
    agent: AgentKind,
) -> PromptPlan {
    let source = if !raw_text.is_empty() {
        raw_text
    } else {
        preview.unwrap_or("")
    };

    match transition {
        NotificationTransition::Blocked => {
            if let Some(plan) = extract_tui_numbered_menu(source) {
                return plan;
            }
            if let Some(plan) = extract_binary_yn_prompt(source) {
                return plan;
            }
            PromptPlan {
                kind: PromptPlanKind::OpenBlocked,
                actions: Vec::new(),
                reply_placeholder: Some("Type your reply...".to_string()),
                reply_prefix_keys: Vec::new(),
                timeout_secs: 300,
            }
        }
        NotificationTransition::Complete => PromptPlan {
            kind: PromptPlanKind::OpenComplete,
            actions: Vec::new(),
            reply_placeholder: Some("Type your next instruction...".to_string()),
            reply_prefix_keys: Vec::new(),
            timeout_secs: 180,
        },
        NotificationTransition::Stalled => PromptPlan {
            actions: vec![
                stalled_action("wait", "Keep Waiting", &[]),
                stalled_action(INTERRUPT_ACTION, "Interrupt", interrupt_keys(agent)),
            ],
            ..PromptPlan::non_interactive()
        },
        _ => PromptPlan::non_interactive(),
    }
}

/// Id of the button that stops an agent. It only makes sense while the agent still works.
pub const INTERRUPT_ACTION: &str = "interrupt";

/// What stops the turn of an agent. OpenCode asks for it twice; a second Escape would open
/// something else in the others.
pub fn interrupt_keys(agent: AgentKind) -> &'static [&'static str] {
    match agent {
        AgentKind::OpenCode => &["esc", "esc"],
        AgentKind::Shell => &["ctrl+c"],
        _ => &["esc"],
    }
}

fn stalled_action(id: &str, label: &str, keys: &[&str]) -> NotificationAction {
    NotificationAction {
        id: id.into(),
        menu: None,
        label: label.into(),
        mode: ActionMode::Keys,
        keys: keys.iter().map(|k| k.to_string()).collect(),
        text: String::new(),
    }
}

pub fn format_duration(seconds: f64) -> String {
    let secs = seconds.round().max(0.0) as u64;
    if secs < 60 {
        return format!("{secs}s");
    }
    let mins = secs / 60;
    let rem_secs = secs % 60;
    if mins < 60 {
        return if rem_secs > 0 {
            format!("{mins}m {rem_secs:02}s")
        } else {
            format!("{mins}m")
        };
    }
    let hours = mins / 60;
    let rem_mins = mins % 60;
    format!("{hours}h {rem_mins}m")
}

/// What a banner is about. Blank fields are left out.
#[derive(Debug, Clone, Copy)]
pub struct BannerContext<'a> {
    pub transition: NotificationTransition,
    pub agent: AgentKind,
    pub project: &'a str,
    pub chat: &'a str,
    /// Background work goes on after the main chat finished.
    pub still_working: bool,
    /// The agent shows a menu or a yes/no prompt, not a free question.
    pub needs_approval: bool,
    pub body: &'a str,
}

/// Title (which project and what happened) and subtitle (the chat's own name, or empty).
/// The banner's icon already names the agent; branch and timings stay in the window.
pub fn compose_banner(ctx: &BannerContext) -> (String, String) {
    let agent = ctx.agent.display_name();
    let project = ctx.project.trim();
    let who = if matches!(project, "" | "~") {
        agent
    } else {
        project
    };
    let title = match ctx.transition {
        NotificationTransition::Complete
            if ctx.body.lines().last().is_some_and(|l| l.ends_with('?')) =>
        {
            format!("{who} has a question")
        }
        NotificationTransition::Complete => format!("{who} finished"),
        NotificationTransition::Blocked if ctx.needs_approval => {
            format!("{who} needs your approval")
        }
        NotificationTransition::Blocked => format!("{who} is waiting for you"),
        NotificationTransition::Failed => format!("{who} failed"),
        NotificationTransition::RateLimited => format!("{who} hit its rate limit"),
        NotificationTransition::Stalled => format!("{who} shows no progress"),
        NotificationTransition::Test => "Test notification".to_string(),
    };

    let chat = ctx.chat.trim();
    let repeats = [who, agent, ctx.agent.id()]
        .iter()
        .any(|known| chat.eq_ignore_ascii_case(known));
    let subtitle = if ctx.still_working && ctx.transition == NotificationTransition::Complete {
        "Background work is still running"
    } else if repeats {
        ""
    } else {
        chat
    };
    (title, subtitle.to_string())
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    if max_chars <= 3 {
        return s.chars().take(max_chars).collect();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_rate_limit_and_ignores_resolved_prose() {
        assert!(detect_terminal_rate_limit(
            "API Error: 429 Too Many Requests - rate_limit_exceeded"
        ));
        assert!(!detect_terminal_rate_limit(
            "Fixed the 429 Too Many Requests handling in retry middleware."
        ));
    }

    #[test]
    fn detects_terminal_failure_and_ignores_resolved_prose() {
        assert!(detect_terminal_failure(
            "error: could not compile `rulo-app`\ncargo error"
        ));
        assert!(!detect_terminal_failure("All tests passed with 0 errors."));
    }

    #[test]
    fn extracts_claude_tui_approval_menu() {
        let text = "\
Do you want to run `cargo test`?
❯ 1. Yes
  2. Yes, and don't ask again for cargo test
  3. No
";
        let plan = build_prompt_plan(
            NotificationTransition::Blocked,
            text,
            None,
            None,
            AgentKind::Claude,
        );
        assert_eq!(plan.kind, PromptPlanKind::TuiMenu);
        assert_eq!(plan.actions.len(), 3);
        assert_eq!(plan.actions[0].label, "Yes");
        assert_eq!(plan.actions[0].keys, vec!["enter"]);
        assert_eq!(plan.actions[1].label, "Always allow");
        assert_eq!(plan.actions[1].keys, vec!["down", "enter"]);
        assert_eq!(plan.actions[2].label, "No");
        assert_eq!(plan.actions[2].keys, vec!["down", "down", "enter"]);
    }

    #[test]
    fn prose_numbered_list_without_selection_marker_is_not_blocked() {
        let screen = "\
Here is the plan:
1. Refactor the parser
2. Add regression tests
3. Update the docs

❯ 
";
        let status = infer_agent_status(AgentKind::Claude, screen, false, AgentStatus::Working);
        assert_eq!(status, AgentStatus::Done);
    }

    #[test]
    fn geminis_question_about_a_folder_is_a_question() {
        let screen = "\
╭────────────────────────────────────────────────────────────────────────────╮
│                                                                            │
│ Do you trust the files in this folder?                                     │
│                                                                            │
│ Trusting a folder allows Gemini CLI to load its local configurations,      │
│ including custom commands, hooks, MCP servers, agent skills, and settings. │
│                                                                            │
│ ● 1. Trust folder (p)                                                      │
│   2. Trust parent folder (x)                                               │
│   3. Don't trust                                                           │
│                                                                            │
╰────────────────────────────────────────────────────────────────────────────╯
";
        for active in [true, false] {
            let seen = infer_agent_status(AgentKind::Gemini, screen, active, AgentStatus::Idle);
            assert_eq!(seen, AgentStatus::Blocked, "{seen:?}");
        }
        // The same dot starts what Claude says.
        let said = "● 1. Read the file\n  2. Change it\n\n────────────\n❯ \n────────────\n";
        let seen = infer_agent_status(AgentKind::Claude, said, false, AgentStatus::Idle);
        assert_eq!(seen, AgentStatus::Idle, "{seen:?}");
    }

    #[test]
    fn menu_after_prose_list_uses_the_real_menu() {
        let text = "\
Summary:
1. Edited parser.rs
2. Edited lexer.rs
Do you want to make this edit?
❯ 1. Yes
  2. No
";
        let plan = extract_tui_numbered_menu(text).expect("menu");
        assert_eq!(plan.actions.len(), 2);
        assert_eq!(plan.actions[0].label, "Yes");
        assert_eq!(plan.actions[1].label, "No");
        assert_eq!(
            infer_agent_status(AgentKind::Claude, text, false, AgentStatus::Working),
            AgentStatus::Blocked
        );
    }

    #[test]
    fn generic_working_words_in_prose_do_not_keep_agent_working() {
        let screen = "\
I was thinking about the bug: the generating step streams too early.
Done, the fix is in place.

❯ 
";
        let status = infer_agent_status(AgentKind::Claude, screen, false, AgentStatus::Working);
        assert_eq!(status, AgentStatus::Done);
    }

    #[test]
    fn spinner_status_lines_still_count_as_working() {
        for screen in [
            "✻ Thinking… (esc to interrupt)\n❯ \n",
            "Thinking...\n❯ \n",
            "⠋ Generating response\n❯ \n",
        ] {
            assert_eq!(
                infer_agent_status(AgentKind::Claude, screen, false, AgentStatus::Idle),
                AgentStatus::Working,
                "{screen:?}"
            );
        }
    }

    #[test]
    fn extracts_binary_yn_prompt() {
        let plan = build_prompt_plan(
            NotificationTransition::Blocked,
            "Proceed with migration? [y/N]",
            None,
            None,
            AgentKind::Codex,
        );
        assert_eq!(plan.kind, PromptPlanKind::BinaryYn);
        assert_eq!(plan.actions.len(), 2);
        assert_eq!(plan.actions[0].text, "y");
        assert_eq!(plan.actions[1].text, "n");
    }

    #[test]
    fn formats_duration_cleanly() {
        assert_eq!(format_duration(27.0), "27s");
        assert_eq!(format_duration(180.0), "3m");
        assert_eq!(format_duration(1265.0), "21m 05s");
    }

    #[test]
    fn agy_welcome_screen_with_auto_approved_is_idle_not_blocked_and_strips_logo() {
        let screen = "\
    ▄▄██▄▄    Antigravity CLI 1.5.25
   ████████   user@example.com (Google AI Pro)
  ███    ███  Gemini 4 Neon (High)
  ▀▀      ▀▀  ~/Developer
────────────────────────────────────────────────────────
> Accept-edits mode: file edits auto-approved (shift+tab to cycle)
────────────────────────────────────────────────────────
? for shortcuts                         accept-edits · Gemini 4 Neon · high
";
        let status = infer_agent_status(AgentKind::Agy, screen, false, AgentStatus::Idle);
        assert_eq!(status, AgentStatus::Idle);
        let detail = extract_live_status_line(AgentKind::Agy, status, screen);
        assert_eq!(detail, "Ready");
    }

    #[test]
    fn classifies_live_ai_working_activities_cleanly() {
        assert_eq!(
            extract_live_status_line(
                AgentKind::Agy,
                AgentStatus::Working,
                "● Explored 1 file (crates/rulo-app/src/main.rs)\nesc to cancel"
            ),
            "Reading main.rs"
        );
        assert_eq!(
            extract_live_status_line(
                AgentKind::Claude,
                AgentStatus::Working,
                "● Bash(git status)\nRunning command..."
            ),
            "Running command"
        );
        assert_eq!(
            extract_live_status_line(
                AgentKind::OpenCode,
                AgentStatus::Working,
                "● Editing crates/rulo-app/src/ui.rs"
            ),
            "Editing ui.rs"
        );
        assert_eq!(
            extract_live_status_line(
                AgentKind::Agy,
                AgentStatus::Working,
                "◦ Thought for 6.7s (analyzing workspace...)"
            ),
            "Thinking"
        );
        assert_eq!(
            extract_live_status_line(
                AgentKind::Agy,
                AgentStatus::Working,
                "● Called 1 MCP tool (engram/mem_current_project)"
            ),
            "Calling tool"
        );
        assert_eq!(
            extract_live_status_line(
                AgentKind::Claude,
                AgentStatus::Working,
                "● Running cargo test --workspace"
            ),
            "Running tests"
        );
    }

    #[test]
    fn failed_status_is_sticky_until_next_working() {
        let screen = "error: could not compile `rulo-app`\n❯ ";
        let failed = infer_agent_status(AgentKind::Claude, screen, false, AgentStatus::Working);
        assert_eq!(failed, AgentStatus::Failed);
        assert_eq!(
            infer_agent_status(AgentKind::Claude, screen, false, AgentStatus::Failed),
            AgentStatus::Failed
        );
        assert_eq!(
            infer_agent_status(
                AgentKind::Claude,
                "esc to cancel\n❯ ",
                false,
                AgentStatus::Failed
            ),
            AgentStatus::Working
        );
        // Done stays sticky as before.
        assert_eq!(
            infer_agent_status(AgentKind::Claude, "all good\n❯ ", false, AgentStatus::Done),
            AgentStatus::Done
        );
        assert_eq!(
            infer_agent_status(AgentKind::Claude, "all good\n❯ ", false, AgentStatus::Idle),
            AgentStatus::Idle
        );
    }

    #[test]
    fn npm_err_bang_is_a_failure() {
        assert!(detect_terminal_failure(
            "npm ERR! code ELIFECYCLE\nnpm ERR! errno 1"
        ));
    }

    #[test]
    fn quoted_error_in_prose_is_not_a_failure() {
        assert!(!detect_terminal_failure(
            "The compiler prints \"error: expected one of `;`\" when the semicolon is missing."
        ));
        assert!(!detect_terminal_failure(
            "I saw an error: expected ; in your snippet."
        ));
        // tool output at line start, and rustc codes, still count
        assert!(detect_terminal_failure("error[E0308]: mismatched types"));
        assert!(detect_terminal_failure("● error: could not compile `x`"));
        assert!(detect_terminal_failure(
            "thread 'main' panicked\npanic: boom"
        ));
        assert!(detect_terminal_failure("exit status 2"));
    }

    #[test]
    fn agent_kind_uses_argv0_basename() {
        assert_eq!(
            detect_agent_kind("/usr/local/bin/claude --resume", "", ""),
            AgentKind::Claude
        );
        assert_eq!(detect_agent_kind("claude", "", ""), AgentKind::Claude);
        assert_eq!(
            detect_agent_kind(
                "node /usr/lib/node_modules/@anthropic-ai/claude-code/cli.js",
                "",
                ""
            ),
            AgentKind::Claude
        );
        assert_eq!(
            detect_agent_kind("node /home/u/.npm/bin/claude", "", ""),
            AgentKind::Claude
        );
        assert_eq!(
            detect_agent_kind("/opt/homebrew/bin/codex", "", ""),
            AgentKind::Codex
        );
        assert_eq!(
            detect_agent_kind("node /x/bin/gemini --yolo", "", ""),
            AgentKind::Gemini
        );
        assert_eq!(
            detect_agent_kind("/usr/bin/opencode", "", ""),
            AgentKind::OpenCode
        );
        assert_eq!(
            detect_agent_kind("agy --conversation=1", "", ""),
            AgentKind::Agy
        );
        assert_eq!(detect_agent_kind("zsh | claude", "", ""), AgentKind::Claude);
        // Native installer: ~/.local/bin/claude -> ~/.local/share/claude/versions/<ver>
        assert_eq!(
            detect_agent_kind(
                "/Users/u/.local/share/claude/versions/2.1.345 --resume",
                "",
                ""
            ),
            AgentKind::Claude
        );
        assert_eq!(
            detect_agent_kind("/opt/x/versions/2.1.345", "", ""),
            AgentKind::Shell
        );
        // Pipe-delimited macOS process trees with shell wrapper launchers:
        assert_eq!(
            detect_agent_kind(
                "/bin/bash | bash /Users/u/.local/bin/agy | /Users/u/.local/libexec/agy/agy | /bin/zsh | -zsh",
                "",
                ""
            ),
            AgentKind::Agy
        );
        assert_eq!(
            detect_agent_kind("bash /Users/u/.local/bin/agy", "", ""),
            AgentKind::Agy
        );
        assert_eq!(
            detect_agent_kind("/usr/bin/env bash /Users/u/.local/bin/agy", "", ""),
            AgentKind::Agy
        );
        assert_eq!(
            detect_agent_kind("/usr/bin/env FOO=1 claude --resume", "", ""),
            AgentKind::Claude
        );
        assert_eq!(
            detect_agent_kind("sh /opt/bin/codex.sh", "", ""),
            AgentKind::Codex
        );
    }

    #[test]
    fn plain_tools_are_not_agents_even_with_agent_words_around() {
        assert_eq!(
            detect_agent_kind("vim claude-notes.md", "vim claude-notes.md", ""),
            AgentKind::Shell
        );
        assert_eq!(
            detect_agent_kind("cat /home/u/codex/readme.md", "", ""),
            AgentKind::Shell
        );
        assert_eq!(
            detect_agent_kind("ls /home/u/claude/projects", "", ""),
            AgentKind::Shell
        );
        assert_eq!(
            detect_agent_kind(
                "git log",
                "git",
                "commit 1\n  add antigravity support\n  claude code docs"
            ),
            AgentKind::Shell
        );
        // Interactive shells and unrelated shell invocations must stay Shell even with stale banners.
        assert_eq!(
            detect_agent_kind(
                "/bin/zsh | -zsh",
                "Antigravity CLI",
                "Antigravity CLI 1.5.30"
            ),
            AgentKind::Shell
        );
        assert_eq!(
            detect_agent_kind(
                "bash -c echo agy",
                "Antigravity CLI",
                "Antigravity CLI 1.5.30"
            ),
            AgentKind::Shell
        );
        assert_eq!(
            detect_agent_kind(
                "bash /tmp/claude-notes.sh",
                "Claude Code",
                "Welcome to Claude Code"
            ),
            AgentKind::Shell
        );
    }

    #[test]
    fn title_and_screen_are_weak_fallback_without_process_info() {
        assert_eq!(detect_agent_kind("", "Claude Code", ""), AgentKind::Claude);
        assert_eq!(
            detect_agent_kind("", "", "Welcome to Claude Code"),
            AgentKind::Claude
        );
        assert_eq!(
            detect_agent_kind("", "", "Antigravity CLI v1"),
            AgentKind::Agy
        );
        assert_eq!(
            detect_agent_kind("node app.js", "gemini", ""),
            AgentKind::Gemini
        );
    }

    #[test]
    fn accepting_input_still_works_for_every_agent() {
        assert!(agent_is_accepting_input(AgentKind::Claude, "❯ "));
        assert!(!agent_is_accepting_input(
            AgentKind::Claude,
            "esc to cancel\n❯ "
        ));
        assert!(agent_is_accepting_input(AgentKind::Gemini, "> "));
        assert!(!agent_is_accepting_input(
            AgentKind::Gemini,
            "esc to interrupt\n> "
        ));
        assert!(agent_is_accepting_input(AgentKind::Codex, "› "));
        assert!(!agent_is_accepting_input(
            AgentKind::Codex,
            "esc to interrupt\n› "
        ));
        assert!(agent_is_accepting_input(
            AgentKind::OpenCode,
            "ctrl+p commands"
        ));
        assert!(!agent_is_accepting_input(
            AgentKind::OpenCode,
            "esc interrupt\nctrl+p commands"
        ));
    }

    /// OpenCode's home screen centers its prompt box, so in a tall pane the
    /// `ctrl+p commands` hint sits far above the bottom status rows.
    fn opencode_tall_home_screen() -> String {
        let mut lines = vec![
            "                 █▀▀█ █▀▀█ █▀▀█ █▀▀▄ █▀▀▀ █▀▀█ █▀▀█ █▀▀█".to_string(),
            "       ┃  Ask anything… \"What is the tech stack of this project?\"".to_string(),
            "       ┃  Build · GPT-5 OpenAI · high".to_string(),
            "       ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀".to_string(),
            "       ~/project    shift+tab agents  ctrl+p commands".to_string(),
        ];
        lines.extend(std::iter::repeat_n(String::new(), 20));
        lines.push("  ⊙ 1 MCP failed /mcps                                2.5.1".to_string());
        lines.push(String::new());
        lines.push(" GPT-5 · 400k ctx · effort: high".to_string());
        lines.join("\n")
    }

    #[test]
    fn opencode_idle_home_screen_in_tall_pane_is_accepting_input() {
        let screen = opencode_tall_home_screen();
        assert!(agent_is_accepting_input(AgentKind::OpenCode, &screen));
        assert_ne!(
            infer_agent_status(AgentKind::OpenCode, &screen, false, AgentStatus::Working),
            AgentStatus::Working
        );
    }

    #[test]
    fn opencode_interrupt_hint_still_means_working_in_tall_pane() {
        let screen = format!("{}\n  ■■■□□□  esc interrupt", opencode_tall_home_screen());
        assert!(!agent_is_accepting_input(AgentKind::OpenCode, &screen));
    }

    #[test]
    fn typing_or_redraw_at_idle_prompt_does_not_enter_working() {
        let idle_claude = "Finished earlier.\n❯ fix the layout";
        assert_eq!(
            infer_agent_status(AgentKind::Claude, idle_claude, true, AgentStatus::Done),
            AgentStatus::Done
        );
        assert_eq!(
            infer_agent_status(AgentKind::Claude, idle_claude, true, AgentStatus::Idle),
            AgentStatus::Idle
        );
        // Once genuinely Working, streaming output keeps it Working even if prompt is visible.
        assert_eq!(
            infer_agent_status(AgentKind::Claude, idle_claude, true, AgentStatus::Working),
            AgentStatus::Working
        );
    }

    #[test]
    fn narrow_pane_spinner_blocks_accepting_input_even_without_esc_hint() {
        let claude_working = "✻ Churning…\n❯ ";
        assert!(!agent_is_accepting_input(AgentKind::Claude, claude_working));
        assert_eq!(
            infer_agent_status(AgentKind::Claude, claude_working, false, AgentStatus::Idle),
            AgentStatus::Working
        );

        let opencode_progress = format!("{}\n  ■■■□□□", opencode_tall_home_screen());
        assert!(!agent_is_accepting_input(
            AgentKind::OpenCode,
            &opencode_progress
        ));
        assert_eq!(
            infer_agent_status(
                AgentKind::OpenCode,
                &opencode_progress,
                false,
                AgentStatus::Idle
            ),
            AgentStatus::Working
        );
    }

    #[test]
    fn the_turn_meter_stays_out_of_the_status_label() {
        let label = |line: &str| {
            let screen = format!("⏺ Reading files\n\n{line}\n\n❯ \n");
            extract_live_status_line(AgentKind::Claude, AgentStatus::Working, &screen)
        };
        for line in [
            "✻ Enchanting… (2m 4s · ↓ 7.6k tokens)",
            "✻ Enchanting… (1h 2m 4s · ↑ 812 tokens · thinking)",
            "✻ Enchanting… (↓ 7.6k tokens)",
            "✻ Enchanting… (4s)",
            "✻ Enchanting… (2m 4s · ↓ 7.6…",
            "✻ Enchanting… (esc to interrupt · 2m 4s · ↓ 7.6k tokens)",
        ] {
            assert_eq!(label(line), "Enchanting", "{line}");
        }
        // The verb changes all the time, so nothing may depend on it.
        for verb in ["Frosting", "Baking", "Flibbertigibbeting", "Reading docs"] {
            for dots in ["…", "..."] {
                let line = format!("✽ {verb}{dots} (1m 43s · ↓ 9.4k tokens)");
                assert_eq!(label(&line), verb, "{line}");
                assert_eq!(
                    extract_turn_tokens(AgentKind::Claude, &line).as_deref(),
                    Some("↓ 9.4k")
                );
            }
        }
        // Parentheses that belong to the task stay.
        assert_eq!(label("✻ Fixing ui (3 files)… (9s)"), "Fixing ui (3 files)");
        assert_eq!(label("✻ Porting (3d view)…"), "Porting (3d view)");
    }

    #[test]
    fn turn_tokens_come_only_from_the_live_status_line() {
        let tokens = |line: &str| {
            let screen = format!("⏺ It used ↓ 99k tokens before\n\n{line}\n\n❯ \n");
            extract_turn_tokens(AgentKind::Claude, &screen)
        };
        assert_eq!(
            tokens("✻ Enchanting… (2m 4s · ↓ 7.6k tokens)").as_deref(),
            Some("↓ 7.6k")
        );
        assert_eq!(
            tokens("✻ Enchanting… (esc to interrupt · 4s · ↑ 812 tokens · thinking)").as_deref(),
            Some("↑ 812")
        );
        assert_eq!(tokens("✻ Enchanting… (4s)"), None);
        // A number cut by a narrow pane would be wrong.
        assert_eq!(tokens("✻ Enchanting… (2m 4s · ↓ 7."), None);
        assert_eq!(tokens(""), None);
    }

    #[test]
    fn extracts_native_per_agent_live_status_and_uses_ready_when_idle() {
        // Antigravity 8-dot Braille spinner lines (from real screenshots)
        let agy_working = "> Eso de Done\n⣷  Working...\n└ Tip: Press ctrl+o to expand";
        assert_eq!(
            infer_agent_status(AgentKind::Agy, agy_working, false, AgentStatus::Idle),
            AgentStatus::Working
        );
        assert_eq!(
            extract_live_status_line(AgentKind::Agy, AgentStatus::Working, agy_working),
            "Working"
        );

        let agy_cmd = "○ Thought for 11.4s\n● Ran (grep -rn Done)\n⣷  Running command...";
        assert_eq!(
            extract_live_status_line(AgentKind::Agy, AgentStatus::Working, agy_cmd),
            "Running command"
        );

        // Claude Code spinner status line with shortcut hint
        let claude = "✻ Churning… (esc to interrupt · 12s)\n❯ ";
        assert_eq!(
            extract_live_status_line(AgentKind::Claude, AgentStatus::Working, claude),
            "Churning"
        );

        // Codex live status line
        let codex = "• Working (12s • esc to interrupt)\n› ";
        assert_eq!(
            extract_live_status_line(AgentKind::Codex, AgentStatus::Working, codex),
            "Working"
        );

        // OpenCode block progress bar + label
        let opencode = "  ■■■□□□  Thinking  esc interrupt";
        assert_eq!(
            extract_live_status_line(AgentKind::OpenCode, AgentStatus::Working, opencode),
            "Thinking"
        );

        // Gemini CLI spinner
        let gemini = "⠋ Analyzing codebase... (esc to cancel)\n> ";
        assert_eq!(
            extract_live_status_line(AgentKind::Gemini, AgentStatus::Working, gemini),
            "Analyzing codebase"
        );

        // Idle/finished turn reports honest "Ready", never presumptive "Done"
        assert_eq!(
            extract_live_status_line(AgentKind::Agy, AgentStatus::Done, "> "),
            "Ready"
        );
        assert_eq!(AgentStatus::Done.label(), "Ready");
    }

    #[test]
    fn detects_background_subagents_tasks_and_os_procs_without_prose_false_positives() {
        // Claude Code footer: background tasks while main chat is Ready
        let claude_tasks = "All edits applied.\n❯ \n2 background tasks · ↓ to view";
        let bg = detect_background_activity(AgentKind::Claude, claude_tasks, 0);
        assert_eq!(bg.count, 2);
        assert_eq!(bg.detail, "2 bg tasks");

        // Claude Code local subagents in footer
        let claude_agents = "Done with main step.\n❯ \n2 local agents · ↓ to manage";
        let bg = detect_background_activity(AgentKind::Claude, claude_agents, 0);
        assert_eq!(bg.count, 2);
        assert_eq!(bg.detail, "2 subagents");

        // Avoid double-counting when both CLI footer and OS report the same background task
        let claude_overlap = "Started build.\n❯ \n1 background task · ↓ to view";
        let bg = detect_background_activity(AgentKind::Claude, claude_overlap, 1);
        assert_eq!(bg.count, 1);
        assert_eq!(bg.detail, "1 bg task");

        // Subagents + OS background process combine cleanly
        let agy_both = "Main reply ready.\n> \n1 subagent running · shift+tab";
        let bg = detect_background_activity(AgentKind::Agy, agy_both, 1);
        assert_eq!(bg.count, 2);
        assert_eq!(bg.detail, "1 sub · 1 bg");

        // Codex background terminal
        let codex_bg = "Server started.\n› \n1 background terminal";
        let bg = detect_background_activity(AgentKind::Codex, codex_bg, 0);
        assert_eq!(bg.count, 1);
        assert_eq!(bg.detail, "1 bg term");

        // Pure OS background processes (even with clean idle prompt or shell)
        let bg = detect_background_activity(AgentKind::Claude, "❯ ", 2);
        assert_eq!(bg.count, 2);
        assert_eq!(bg.detail, "2 bg procs");
        let bg_shell = detect_background_activity(AgentKind::Shell, "% ", 1);
        assert_eq!(bg_shell.count, 1);
        assert_eq!(bg_shell.detail, "1 bg proc");

        // Prose mentioning background tasks or subagents above the prompt must NEVER trigger
        let prose = "We spawned 2 background tasks and 3 subagents earlier in the discussion.\n❯ \n? for shortcuts";
        assert_eq!(
            detect_background_activity(AgentKind::Claude, prose, 0).count,
            0
        );

        // OpenCode static shortcut bar ("tab agents") must NEVER trigger
        let opencode_idle = "Ready.\n> \ntab agents · ctrl+p commands";
        assert_eq!(
            detect_background_activity(AgentKind::OpenCode, opencode_idle, 0).count,
            0
        );

        // Zero / completed summaries must NEVER trigger
        let completed = "❯ \n0 background tasks · all background tasks completed";
        assert_eq!(
            detect_background_activity(AgentKind::Claude, completed, 0).count,
            0
        );
    }

    #[test]
    fn smart_preview_skips_tui_noise_and_builds_rich_multiline_context() {
        // Complete: ignores Claude's "Baked for ..." elapsed line and captures multi-line answer
        let claude_done = "Updated the auth middleware to refresh expired JWTs.\nAdded 4 integration tests covering token rotation.\n✽ Baked for 1m 23s\n❯ \n? for shortcuts · 14.2k tokens · ctx 38%";
        let (preview, question) = extract_smart_preview(
            claude_done,
            NotificationTransition::Complete,
            AgentKind::Claude,
        );
        assert!(question.is_none());
        let body = preview.expect("expected preview");
        assert!(body.contains("Updated the auth middleware"), "body={body}");
        assert!(body.contains("Added 4 integration tests"), "body={body}");
        assert!(
            !body.contains("Baked for"),
            "should strip elapsed line: {body}"
        );
        assert!(
            !body.contains("14.2k tokens"),
            "should strip token bar: {body}"
        );

        // Blocked: skips `1. Yes / 2. No` options and keeps the command + question
        let blocked = "Bash(cargo test --workspace)\nDo you want to proceed?\n❯ 1. Yes\n  2. Yes, and don't ask again\n  3. No";
        let (preview, question) =
            extract_smart_preview(blocked, NotificationTransition::Blocked, AgentKind::Claude);
        assert_eq!(question.as_deref(), Some("Do you want to proceed?"));
        let body = preview.expect("expected blocked preview");
        assert!(body.contains("Bash(cargo test --workspace)"), "body={body}");
        assert!(body.contains("Do you want to proceed?"), "body={body}");
        assert!(
            !body.contains("1. Yes"),
            "should strip menu choices: {body}"
        );

        // Failed: prioritizes the actual error line
        let failed = "Compiling rulo-app v0.1.0\nerror[E0425]: cannot find value `foo` in this scope\nFinished check with 1 error";
        let (preview, _) =
            extract_smart_preview(failed, NotificationTransition::Failed, AgentKind::Codex);
        let body = preview.expect("expected failed preview");
        assert!(body.contains("cannot find value `foo`"), "body={body}");
    }

    fn complete_body(screen: &str) -> Option<String> {
        extract_smart_preview(screen, NotificationTransition::Complete, AgentKind::Claude).0
    }

    #[test]
    fn complete_preview_never_shows_the_header_the_effort_chip_or_the_draft() {
        let rule = "─".repeat(80);
        let header =
            "Claude Code v2.1.0\nOpus 5.6 with high effort · Claude Pro\n~/Developer/nuvi\n";
        let input = format!(
            "{:>78}\n{rule}\n❯ Te parece\n{rule}\n  my status line",
            "◉ high · /effort"
        );
        assert_eq!(complete_body(&format!("{header}\n{input}")), None);

        let answered = format!(
            "{header}\n❯ Is the login fixed?\n\n⏺ The login works again.\n\n✻ Baked for 11s\n\n{input}"
        );
        assert_eq!(
            complete_body(&answered).as_deref(),
            Some("The login works again.")
        );
    }

    #[test]
    fn complete_preview_joins_wrapped_lines_and_keeps_list_items_apart() {
        let screen = "❯ go\n\n⏺ The session store now refreshes expired\n  tokens before each request.\n\n  - Added four tests\n  - Updated the docs\n\n❯ \n";
        assert_eq!(
            complete_body(screen).as_deref(),
            Some(
                "The session store now refreshes expired tokens before each request.\n- Added four tests\n- Updated the docs"
            )
        );
    }

    #[test]
    fn complete_preview_keeps_the_start_of_a_long_paragraph() {
        let long = "word ".repeat(90);
        let body = complete_body(&format!("❯ go\n\n⏺ First {long}\n\n❯ ")).expect("body");
        assert!(body.starts_with("First word"), "body={body}");
        assert!(body.ends_with('…') && body.chars().count() <= 240);
    }

    #[test]
    fn complete_preview_works_without_an_input_marker() {
        assert_eq!(
            complete_body("> hello there\n\nHello, how are you?\n").as_deref(),
            Some("Hello, how are you?")
        );
    }

    fn banner(transition: NotificationTransition) -> BannerContext<'static> {
        BannerContext {
            transition,
            agent: AgentKind::Claude,
            project: "Nuvi",
            chat: "",
            still_working: false,
            needs_approval: false,
            body: "The login works again.",
        }
    }

    #[test]
    fn banner_title_says_one_thing_in_full_words() {
        use NotificationTransition::*;
        let title = |c: BannerContext| compose_banner(&c).0;
        assert_eq!(title(banner(Complete)), "Nuvi finished");
        assert_eq!(
            title(BannerContext {
                body: "Two options.\nWhich one do you prefer?",
                ..banner(Complete)
            }),
            "Nuvi has a question"
        );
        assert_eq!(
            title(BannerContext {
                needs_approval: true,
                ..banner(Blocked)
            }),
            "Nuvi needs your approval"
        );
        assert_eq!(title(banner(Blocked)), "Nuvi is waiting for you");
        assert_eq!(title(banner(Failed)), "Nuvi failed");
        assert_eq!(title(banner(RateLimited)), "Nuvi hit its rate limit");
        assert_eq!(title(banner(Test)), "Test notification");
        for project in ["", "~"] {
            assert_eq!(
                title(BannerContext {
                    project,
                    ..banner(Complete)
                }),
                "Claude Code finished"
            );
        }
    }

    #[test]
    fn banner_subtitle_is_empty_unless_it_adds_something() {
        let subtitle = |chat, still_working| {
            compose_banner(&BannerContext {
                chat,
                still_working,
                ..banner(NotificationTransition::Complete)
            })
            .1
        };
        assert_eq!(subtitle("", false), "");
        assert_eq!(subtitle("nuvi", false), "");
        assert_eq!(subtitle("Claude Code", false), "");
        assert_eq!(subtitle("Fix login", false), "Fix login");
        assert_eq!(
            subtitle("Fix login", true),
            "Background work is still running"
        );
    }

    const APPROVAL: &str = "⏺ Bash(cargo clean)\n\n────────────\n Bash command\n\n   cargo clean --release\n   Remove the release build\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and don't ask again for\n      cargo clean commands\n   3. No, and tell Claude what to do differently (esc)\n\n Esc to cancel · Tab to amend";

    fn texts(prompt: &PendingPrompt) -> Vec<&str> {
        prompt.lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn a_framed_command_is_waiting_and_told_apart_from_its_explanation() {
        let (rule, dashes) = ("─".repeat(80), "╌".repeat(80));
        let screen = format!(
            "● Running cd ~/dev/app…\n  ⎿  $ cd ~/dev/app; S=/tmp/scratch\n     grep -A6 'recorded' $S/build.log\n\n{rule}\n Bash command\n Run shell command\n\n{dashes}\n │ cd ~/dev/app; S=/tmp/scratch\n │ grep -A6 'recorded' $S/build.log\n{dashes}\n\n A variable in this command can't be checked before it runs\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and switch to auto mode · auto mode handles these prompts for you\n   3. No\n\n tab to amend · ctrl+x r to report unwanted prompt · esc to cancel"
        );
        assert_eq!(
            infer_agent_status(AgentKind::Claude, &screen, true, AgentStatus::Working),
            AgentStatus::Blocked
        );
        let prompt = pending_prompt(&screen).expect("prompt");
        let lines: Vec<_> = prompt
            .lines
            .iter()
            .map(|l| (l.text.as_str(), l.code))
            .collect();
        assert_eq!(
            lines,
            [
                ("Bash command", false),
                ("Run shell command", false),
                ("cd ~/dev/app; S=/tmp/scratch", true),
                ("grep -A6 'recorded' $S/build.log", true),
                (
                    "A variable in this command can't be checked before it runs",
                    false
                ),
                ("Do you want to proceed?", false),
            ]
        );
        assert!(!prompt.clipped);
        assert_eq!(prompt.options[1].label, "Yes, and switch to auto mode");
        assert_eq!(
            prompt.options[1].detail,
            "auto mode handles these prompts for you"
        );
    }

    #[test]
    fn a_pending_prompt_keeps_the_whole_question_and_every_option() {
        let prompt = pending_prompt(APPROVAL).expect("prompt");
        assert_eq!(
            texts(&prompt),
            [
                "Bash command",
                "cargo clean --release",
                "Remove the release build",
                "Do you want to proceed?"
            ]
        );
        assert!(!prompt.clipped, "{prompt:?}");
        let options: Vec<_> = prompt
            .options
            .iter()
            .map(|o| (o.id.as_str(), o.label.as_str(), o.detail.as_str()))
            .collect();
        assert_eq!(
            options,
            [
                ("opt_1", "Yes", ""),
                (
                    "opt_2",
                    "Yes, and don't ask again for",
                    "cargo clean commands"
                ),
                (
                    "opt_3",
                    "No, and tell Claude what to do differently (esc)",
                    ""
                ),
            ]
        );
    }

    #[test]
    fn a_question_from_claude_is_waiting_and_offers_its_answers() {
        let screen = "⏺ Two ways to do this.\n\n────────────\n ☐ Storage\n\nWhere should drafts live?\n\n❯ 1. On disk\n     Survives a restart\n  2. In memory\n     Faster\n  3. Type something.\n────────────\n  4. Chat about this\n\nEnter to select · ↑/↓ to navigate · Esc to cancel";
        for previous in [AgentStatus::Working, AgentStatus::Blocked] {
            assert_eq!(
                infer_agent_status(AgentKind::Claude, screen, true, previous),
                AgentStatus::Blocked
            );
        }
        let resumed = format!("{screen}\n✻ Working… (esc to interrupt)");
        assert_eq!(
            infer_agent_status(AgentKind::Claude, &resumed, true, AgentStatus::Blocked),
            AgentStatus::Working
        );
        let prompt = pending_prompt(screen).expect("prompt");
        assert_eq!(texts(&prompt), ["☐ Storage", "Where should drafts live?"]);
        let options: Vec<_> = prompt
            .options
            .iter()
            .map(|o| (o.label.as_str(), o.detail.as_str()))
            .collect();
        assert_eq!(
            options,
            [("On disk", "Survives a restart"), ("In memory", "Faster")]
        );
    }

    #[test]
    fn a_long_prompt_says_that_it_was_cut() {
        let command: String = (0..30).map(|i| format!("  step {i}\n")).collect();
        let prompt = pending_prompt(&format!(
            "{command}Do you want to proceed?\n❯ 1. Yes\n  2. No"
        ))
        .expect("prompt");
        assert!(prompt.clipped);
        assert_eq!(texts(&prompt).last(), Some(&"Do you want to proceed?"));
    }

    /// A Claude permission sheet about `code`, under `above`.
    fn sheet(above: &str, code: &[&str]) -> String {
        let (rule, dashes) = ("─".repeat(60), "╌".repeat(60));
        let code: String = code.iter().map(|l| format!(" │ {l}\n")).collect();
        format!(
            "{above}\n{rule}\n Bash command\n\n{dashes}\n{code}{dashes}\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n esc to cancel"
        )
    }

    #[test]
    fn no_line_of_a_framed_command_is_lost() {
        let heavy = format!("echo \"{0} BUILD {0}\"", "═".repeat(10));
        let rule = "─".repeat(20);
        let code = [
            "rm -rf ~/important",
            heavy.as_str(),
            rule.as_str(),
            "❯ not a prompt",
            "● not a message",
            "if true; then",
            "    cargo  build",
        ];
        let prompt = pending_prompt(&sheet("⏺ Bash(…)", &code)).expect("prompt");
        let shown: Vec<_> = prompt
            .lines
            .iter()
            .filter(|l| l.code)
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(shown, code);
        assert!(!prompt.clipped);
    }

    #[test]
    fn a_dialog_without_its_top_on_screen_says_so() {
        let whole = sheet("⏺ Bash(…)", &["step 1", "step 2", "step 3"]);
        let from = |line: &str| whole[whole.find(line).unwrap()..].to_string();
        let prompt = pending_prompt(&from(" │ step 2")).expect("prompt");
        assert!(prompt.clipped);
        assert_eq!(pending_prompt(&from(" ❯ 1. Yes")), None, "no question left");
    }

    #[test]
    fn a_question_is_the_same_while_only_the_output_above_it_changes() {
        let menu = |above: &str, code: &str| {
            let prompt = pending_prompt(&sheet(above, &[code])).expect("prompt");
            prompt.menu
        };
        let first = menu("  ⎿  Running… (3s)", "~/bin/deploy-staging.sh");
        let later = menu("  ⎿  Running… (4s)", "~/bin/deploy-staging.sh");
        assert_eq!(first, later);
        let other = menu("  ⎿  Running… (3s)", "~/bin/deploy-production.sh");
        assert_ne!(first, other, "paths look like interface text but matter");
    }

    #[test]
    fn a_numbered_message_of_the_user_is_not_a_question() {
        let rule = "─".repeat(40);
        let message = "❯ 1. fix the login\n  2. delete the old table";
        for screen in [
            format!("⏺ Hi.\n  Anything else?\n\n{message}\n\n⏺ Both are done.\n"),
            format!("⏺ Hi.\n\n{rule}\n{message}\n{rule}\n  ? for shortcuts"),
        ] {
            assert_eq!(pending_prompt(&screen), None, "{screen}");
            assert_eq!(menu_fingerprint(&screen), None, "{screen}");
        }
    }

    #[test]
    fn a_codex_approval_is_waiting() {
        let screen = "• Ran git status\n\n  Would you like to run the following command?\n\n  $ git push origin main\n\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to do differently (esc)\n\n  Press enter to confirm or esc to cancel";
        assert_eq!(
            infer_agent_status(AgentKind::Codex, screen, false, AgentStatus::Working),
            AgentStatus::Blocked
        );
        let prompt = pending_prompt(screen).expect("prompt");
        assert_eq!(texts(&prompt).last(), Some(&"$ git push origin main"));
        assert_eq!(prompt.options.len(), 2);
    }

    #[test]
    fn prompts_that_cannot_be_answered_faithfully_stay_in_the_chat() {
        for screen in [
            "Pick some\n❯ 1. [ ] Red\n  2. [x] Blue",
            "Pick one\n  1. Red\n  2. Blue",
            "Pick one\n❯ 1. A\n  2. B\n  3. C\n  4. D\n  5. E\n  6. F\n  7. G",
            "Overwrite the file? [y/N]",
            "What should I do next?",
        ] {
            assert_eq!(pending_prompt(screen), None, "{screen}");
        }
    }

    #[test]
    fn every_offered_option_can_be_chosen_only_on_its_own_prompt() {
        let screen = "Which one?\n  1. A\n❯ 2. B\n  3. C\n  4. D\n  5. E\n\nEnter to select · ↑/↓ to navigate · Esc to cancel";
        let menu = pending_prompt(screen).expect("prompt").menu;
        let keys = |text: &str, id: &str| live_menu_keys(AgentKind::Claude, text, id, menu);
        assert_eq!(keys(screen, "opt_1").unwrap(), ["up", "enter"]);
        assert_eq!(
            keys(screen, "opt_5").unwrap(),
            ["down", "down", "down", "enter"]
        );
        assert_eq!(keys(screen, "opt_6"), None);
        assert_eq!(keys(&screen.replace("Which", "What"), "opt_1"), None);
    }

    #[test]
    fn menu_buttons_say_what_they_do_without_numbers() {
        let labels = |screen: &str| -> Vec<String> {
            let plan = extract_tui_numbered_menu(screen).expect("menu");
            plan.actions.into_iter().map(|a| a.label).collect()
        };
        assert_eq!(
            labels(
                "❯ 1. Yes\n  2. Yes, and don't ask again for cargo test\n  3. No, and tell Claude what to do differently (esc)"
            ),
            ["Yes", "Always allow", "No"]
        );
        assert_eq!(
            labels("❯ 1. Yes\n  2. Yes, allow all edits during this session (shift+tab)\n  3. No"),
            ["Yes", "Yes, allow all edits during…", "No"]
        );
    }

    #[test]
    fn opencode_square_spinner_never_leaks_and_classifies_live_tools() {
        // OpenCode's 8-square Knight-Rider spinner (`⬝`/`▪`) must never leak into status_detail.
        let bare_spinner = "  ⬝⬝⬝⬝⬝⬝⬝⬝  esc interrupt";
        assert!(!agent_is_accepting_input(AgentKind::OpenCode, bare_spinner));
        assert_eq!(
            infer_agent_status(AgentKind::OpenCode, bare_spinner, false, AgentStatus::Idle),
            AgentStatus::Working
        );
        assert_eq!(
            extract_live_status_line(AgentKind::OpenCode, AgentStatus::Working, bare_spinner),
            "Working"
        );

        let small_squares = "  ▪▪▪▪▪▪▪▪  esc again to interrupt";
        assert_eq!(
            extract_live_status_line(AgentKind::OpenCode, AgentStatus::Working, small_squares),
            "Working"
        );

        // When a real OpenCode tool line sits above the bare spinner, surface that activity!
        let editing_latex = "← Edit informe.tex\n  ⬝⬝▪▪▪⬝⬝⬝  esc interrupt";
        assert_eq!(
            extract_live_status_line(AgentKind::OpenCode, AgentStatus::Working, editing_latex),
            "Editing informe.tex"
        );

        let building_pdf =
            "$ pdflatex -interaction=nonstopmode informe.tex\n  ⬝⬝▪▪▪⬝⬝⬝  esc interrupt";
        assert_eq!(
            extract_live_status_line(AgentKind::OpenCode, AgentStatus::Working, building_pdf),
            "Building"
        );

        // Permission required prompt transitions to Blocked.
        let perm = "Permission required\nAllow once   Allow always   Reject";
        assert_eq!(
            infer_agent_status(AgentKind::OpenCode, perm, false, AgentStatus::Working),
            AgentStatus::Blocked
        );

        // `OC | ...` OSC title fallback identifies OpenCode.
        assert_eq!(
            detect_agent_kind("", "OC | Proyecto PDF 1 en LaTeX", ""),
            AgentKind::OpenCode
        );
    }
}
