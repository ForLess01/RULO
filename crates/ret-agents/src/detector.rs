use crate::types::{
    ActionMode, AgentKind, AgentStatus, NotificationAction, NotificationTransition, PromptPlan,
    PromptPlanKind,
};
use regex::Regex;
use std::collections::HashSet;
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
        Regex::new(
            r"(?i)\b(?:error:\s*\S+|build failed|tests? failed|compilation failed|fatal error|panic:\s*\S+|traceback \(most recent call last\)|exit status [1-9]\d*|npm ERR!|yarn error|cargo error)\b",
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
            r"(?im)(?:esc to (?:cancel|interrupt)|ctrl\+c to interrupt|esc interrupt|cogitating|thinking|reasoning|generating|evaluating|running \d+ shell|working\.\.\.|streaming|[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏]\s+\S+)",
        )
        .expect("valid regex")
    })
}

fn approval_hint_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?im)(?:do you want to (?:proceed|allow|run|make this edit)|allow once|allow always|approve|yes, allow|press enter to confirm|\[\s*[yY]\s*/\s*[nN]\s*\])",
        )
        .expect("valid regex")
    })
}

fn numbered_option_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*(?:([❯›>•→])\s*)?(\d+)[\.\)]\s+(.+)$").expect("valid regex")
    })
}

fn binary_yn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\s*([yY])\s*/\s*([nN])\s*\]").expect("valid regex"))
}

fn cmd_has_agent_token(cmdline: &str, token: &str) -> bool {
    for part in cmdline.split(|c: char| c.is_whitespace() || c == '/' || c == ':' || c == '=' || c == '"' || c == '\'') {
        if part.eq_ignore_ascii_case(token) {
            return true;
        }
    }
    false
}

pub fn detect_agent_kind(process_cmdline: &str, title: &str, screen_text: &str) -> AgentKind {
    let p = process_cmdline.to_ascii_lowercase();
    let t = title.to_ascii_lowercase();

    // 1. Live OS foreground process / argv inspection (most accurate & instant!)
    if cmd_has_agent_token(&p, "claude") || p.contains("/claude/") || p.contains("claude-code") {
        return AgentKind::Claude;
    }
    if cmd_has_agent_token(&p, "codex") || p.contains("/codex") {
        return AgentKind::Codex;
    }
    if cmd_has_agent_token(&p, "agy")
        || cmd_has_agent_token(&p, "antigravity")
        || p.contains("antigravity-cli")
        || p.contains("/agy/")
    {
        return AgentKind::Agy;
    }
    if cmd_has_agent_token(&p, "opencode") || p.contains("/opencode") {
        return AgentKind::OpenCode;
    }
    if cmd_has_agent_token(&p, "gemini") || p.contains("gemini-cli") {
        return AgentKind::Gemini;
    }

    // 2. Terminal OSC window title
    if t.contains("claude") {
        return AgentKind::Claude;
    }
    if t.contains("codex") {
        return AgentKind::Codex;
    }
    if t.contains("antigravity") || cmd_has_agent_token(&t, "agy") {
        return AgentKind::Agy;
    }
    if t.contains("opencode") {
        return AgentKind::OpenCode;
    }
    if t.contains("gemini") {
        return AgentKind::Gemini;
    }

    // 3. Fallback: inspect tail of screen text
    let tail = last_n_lines(screen_text, 20).join("\n");
    let tail_lower = tail.to_ascii_lowercase();
    if tail_lower.contains("claude code") || tail_lower.contains("auto mode on") {
        return AgentKind::Claude;
    }
    if tail_lower.contains("ask codex") || tail_lower.contains("openai codex") {
        return AgentKind::Codex;
    }
    if tail_lower.contains("antigravity") {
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
    let mut lines: Vec<&str> = text.lines().collect();
    while lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        lines.pop();
    }
    if lines.len() <= n {
        lines
    } else {
        lines[lines.len() - n..].to_vec()
    }
}

pub fn strip_prompt_footer_chrome(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Skip box borders and footer status bars
        if trimmed.chars().all(|c| "─━═│┃┌┐└┘├┤┬┴┼·• ▀▄█▌▐░▒▓".contains(c)) {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("esc to cancel")
            || lower.contains("esc to dismiss")
            || lower.contains("ctrl+c to interrupt")
            || lower.contains("? for shortcuts")
            || lower.contains("accept-edits")
            || lower.contains("auto mode on")
            || lower.contains("narrator off")
            || lower.contains("shift+tab to cycle")
            || lower.contains("ctrl+f fullscreen")
            || lower.starts_with("antigravity cli")
        {
            continue;
        }
        out.push(trimmed.to_string());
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
            if Regex::new(r"(?im)\b(?:esc to cancel|ctrl\+c to interrupt)\b")
                .unwrap()
                .is_match(&tail)
            {
                return false;
            }
            tail_lines
                .iter()
                .any(|l| l.trim_start().starts_with('❯') || l.trim_start().starts_with('>'))
        }
        AgentKind::Gemini => {
            if Regex::new(r"(?im)\b(?:esc to (?:cancel|interrupt)|ctrl\+c to interrupt)\b")
                .unwrap()
                .is_match(&tail)
            {
                return false;
            }
            tail_lines
                .iter()
                .any(|l| l.trim_start().starts_with('>') || l.trim_start().starts_with('❯'))
        }
        AgentKind::OpenCode => {
            if Regex::new(r"(?im)\besc interrupt\b").unwrap().is_match(&tail) {
                return false;
            }
            tail.contains("ctrl+p")
                || tail.contains("OpenCode")
                || tail.contains("ctrl+x")
                || tail.contains("tab agents")
        }
        AgentKind::Codex => {
            if Regex::new(r"(?im)\besc to (?:cancel|interrupt)\b")
                .unwrap()
                .is_match(&tail)
            {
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

    if detect_terminal_rate_limit(&tail) {
        return AgentStatus::RateLimited;
    }

    let working_hint = working_hint_re().is_match(&tail);

    if !working_hint && (approval_hint_re().is_match(&tail) || extract_tui_numbered_menu(&tail).is_some()) {
        return AgentStatus::Blocked;
    }

    if working_hint || recently_output_active {
        return AgentStatus::Working;
    }

    if agent_is_accepting_input(agent, screen_text) {
        if matches!(previous, AgentStatus::Working | AgentStatus::Blocked) {
            if detect_terminal_failure(&tail) {
                return AgentStatus::Failed;
            }
            return AgentStatus::Done;
        }
        return if previous == AgentStatus::Done {
            AgentStatus::Done
        } else {
            AgentStatus::Idle
        };
    }

    previous
}

pub fn extract_live_status_line(agent: AgentKind, status: AgentStatus, screen_text: &str) -> String {
    match status {
        AgentStatus::Done => return "Done".to_string(),
        AgentStatus::RateLimited => return "Rate limit reached".to_string(),
        AgentStatus::Failed => return "Failed with error".to_string(),
        AgentStatus::Blocked => {
            let (preview, question) = extract_smart_preview(screen_text, NotificationTransition::Blocked, agent);
            if let Some(q) = question.or(preview) {
                return truncate_chars(&q, 42);
            }
            return "Waiting for approval".to_string();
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

    // For Working: inspect recent meaningful lines for active tool/action summary
    let lines = strip_prompt_footer_chrome(screen_text);
    for line in lines.iter().rev().take(12) {
        let cleaned = line.trim_start_matches(|c: char| "●•◦⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏✳✻✽ ".contains(c));
        if cleaned.len() >= 4
            && !cleaned.starts_with('>')
            && !cleaned.starts_with('❯')
            && !cleaned.starts_with('›')
        {
            return truncate_chars(cleaned, 44);
        }
    }
    "Working".to_string()
}

pub fn extract_smart_preview(
    screen_text: &str,
    _transition: NotificationTransition,
    _agent: AgentKind,
) -> (Option<String>, Option<String>) {
    let lines = strip_prompt_footer_chrome(screen_text);
    if lines.is_empty() {
        return (None, None);
    }

    let mut question: Option<String> = None;
    let mut paragraphs: Vec<String> = Vec::new();
    let start = lines.len().saturating_sub(14);
    for line in &lines[start..] {
        let trimmed = line
            .trim()
            .trim_start_matches(|c: char| "●•◦❯›> ".contains(c))
            .trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.ends_with('?') && trimmed.len() >= 6 {
            question = Some(truncate_chars(trimmed, 140));
        }
        paragraphs.push(trimmed.to_string());
    }

    let preview = if let Some(ref q) = question {
        Some(q.clone())
    } else {
        paragraphs
            .iter()
            .rev()
            .find(|p| p.len() >= 6)
            .map(|p| truncate_chars(p, 180))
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
        final_label = format!("{} ({})", truncate_chars(&candidate, max_len.saturating_sub(4)), suffix);
        suffix += 1;
    }
    existing.insert(final_label.clone());
    final_label
}

fn humanize_tui_option_label(num: usize, raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("yes, and don't ask again")
        || lower.starts_with("yes, always")
        || lower.starts_with("allow always")
    {
        return format!("{num}. Siempre");
    }
    if lower == "yes" || lower.starts_with("yes,") || lower.starts_with("allow once") {
        return format!("{num}. Sí");
    }
    if lower == "no" || lower.starts_with("no,") || lower.starts_with("deny") || lower.starts_with("reject") {
        return format!("{num}. No");
    }
    format!("{num}. {}", truncate_chars(raw.trim(), 24))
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

pub fn extract_tui_numbered_menu(text: &str) -> Option<PromptPlan> {
    let lines = last_n_lines(text, 24);
    let mut items: Vec<(usize, bool, String)> = Vec::new();

    for line in &lines {
        if let Some(caps) = numbered_option_re().captures(line) {
            let marker = caps.get(1).is_some();
            let num: usize = caps.get(2)?.as_str().parse().ok()?;
            let label = caps.get(3)?.as_str().trim().to_string();
            if num >= 1 && num <= 6 && !label.is_empty() {
                if let Some(last) = items.last() {
                    if num != last.0 + 1 {
                        if items.len() >= 2 {
                            break;
                        }
                        items.clear();
                    }
                } else if num != 1 {
                    continue;
                }
                items.push((num, marker, label));
            }
        }
    }

    if items.len() < 2 {
        return None;
    }

    let selected_idx = items.iter().position(|(_, m, _)| *m).unwrap_or(0);
    let mut seen = HashSet::new();
    let mut actions = Vec::new();
    for (idx, (num, _, raw)) in items.iter().take(4).enumerate() {
        let pretty = humanize_tui_option_label(*num, raw);
        let label = sanitize_action_label(&pretty, &mut seen, 30);
        actions.push(NotificationAction {
            id: format!("opt_{num}"),
            label,
            mode: ActionMode::Keys,
            keys: nav_keys(selected_idx, idx),
            text: String::new(),
        });
    }

    Some(PromptPlan {
        kind: PromptPlanKind::TuiMenu,
        actions,
        reply_placeholder: Some("Escribe tu respuesta...".to_string()),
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
                label: "Sí".to_string(),
                mode: ActionMode::TextSubmit,
                keys: Vec::new(),
                text: "y".to_string(),
            },
            NotificationAction {
                id: "no".to_string(),
                label: "No".to_string(),
                mode: ActionMode::TextSubmit,
                keys: Vec::new(),
                text: "n".to_string(),
            },
        ],
        reply_placeholder: Some("Escribe tu respuesta...".to_string()),
        reply_prefix_keys: Vec::new(),
        timeout_secs: 300,
    })
}

pub fn build_prompt_plan(
    transition: NotificationTransition,
    raw_text: &str,
    preview: Option<&str>,
    _question: Option<&str>,
    _agent: AgentKind,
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
                reply_placeholder: Some("Escribe tu respuesta...".to_string()),
                reply_prefix_keys: Vec::new(),
                timeout_secs: 300,
            }
        }
        NotificationTransition::Complete => PromptPlan {
            kind: PromptPlanKind::OpenComplete,
            actions: Vec::new(),
            reply_placeholder: Some("Escribe tu siguiente instrucción...".to_string()),
            reply_prefix_keys: Vec::new(),
            timeout_secs: 180,
        },
        _ => PromptPlan::non_interactive(),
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

pub fn format_title(
    transition: NotificationTransition,
    agent: AgentKind,
    project: Option<&str>,
    duration: Option<f64>,
) -> String {
    let duration_str = duration
        .filter(|d| *d >= 1.0)
        .map(format_duration);

    if transition == NotificationTransition::Test {
        return match project {
            Some(p) if !p.is_empty() => format!("{} · {} · Prueba", agent.display_name(), p),
            _ => format!("{} · Prueba", agent.display_name()),
        };
    }

    let mut parts = vec![agent.display_name().to_string()];
    if let Some(p) = project.filter(|p| !p.is_empty()) {
        parts.push(p.to_string());
    }
    if matches!(
        transition,
        NotificationTransition::Complete | NotificationTransition::Failed
    ) {
        if let Some(d) = duration_str {
            parts.push(d);
        }
    }
    parts.join(" · ")
}

pub fn format_subtitle(
    transition: NotificationTransition,
    question: Option<&str>,
    plan: Option<&PromptPlan>,
) -> String {
    match transition {
        NotificationTransition::RateLimited => "⏳ Límite de cuota alcanzado".to_string(),
        NotificationTransition::Failed => "❌ Error en ejecución".to_string(),
        NotificationTransition::Test => "🧪 Prueba de notificación nativa".to_string(),
        NotificationTransition::Blocked => {
            if let Some(p) = plan {
                match p.kind {
                    PromptPlanKind::TuiMenu
                    | PromptPlanKind::TuiHorizontal
                    | PromptPlanKind::TuiHotkey
                    | PromptPlanKind::BinaryYn => return "🔐 Requiere aprobación".to_string(),
                    _ => {}
                }
            }
            "✋ Requiere intervención".to_string()
        }
        NotificationTransition::Complete => {
            if question.is_some() {
                "❓ Requiere intervención".to_string()
            } else {
                "✅ Tarea terminada".to_string()
            }
        }
    }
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
        assert!(detect_terminal_failure("error: could not compile `ret-app`\ncargo error"));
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
        assert_eq!(plan.actions[0].label, "1. Sí");
        assert_eq!(plan.actions[0].keys, vec!["enter"]);
        assert_eq!(plan.actions[1].label, "2. Siempre");
        assert_eq!(plan.actions[1].keys, vec!["down", "enter"]);
        assert_eq!(plan.actions[2].label, "3. No");
        assert_eq!(plan.actions[2].keys, vec!["down", "down", "enter"]);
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
}
