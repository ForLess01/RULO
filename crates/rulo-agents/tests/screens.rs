//! Screens of agents, with what RULO must read from each. When an update of an agent changes what
//! it draws, a new sample goes here: Supervisor › Agents › Copy Screen writes one, without names
//! and folders. Read it, correct `shown` when RULO was wrong, and save it as
//! `screens/<agent>-<what>.txt`.
//!
//! `told` is what the agent reported over OSC 7501, `before` the status it came from (working when
//! left out), `retrying` that it lost its connection, and `answers` how many answers RULO can offer.

use rulo_agents::health::{HealthState, Progress, Signs};
use rulo_agents::{
    AgentKind, AgentStatus, StatusRecords, StatusReport, detect_agent_kind, infer_agent_status,
    pending_prompt, resolve_agent_status, shows_dialog,
};
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

fn status(name: &str) -> AgentStatus {
    match name {
        "idle" => AgentStatus::Idle,
        "working" => AgentStatus::Working,
        "blocked" => AgentStatus::Blocked,
        "ratelimited" => AgentStatus::RateLimited,
        "failed" => AgentStatus::Failed,
        "done" => AgentStatus::Done,
        other => panic!("no status is called {other}"),
    }
}

/// What is wrong with how this screen is read.
fn misread(sample: &str) -> Option<String> {
    let normalized = sample.replace("\r\n", "\n");
    let (head, screen) = normalized
        .split_once("\n---\n")
        .expect("a head and a screen");
    let head: HashMap<&str, &str> = head.lines().filter_map(|l| l.split_once(": ")).collect();
    let agent = detect_agent_kind(head["agent"], "", "");
    assert!(agent != AgentKind::Shell, "{} is no agent", head["agent"]);
    let mut records = StatusRecords::default();
    if let Some(told) = head.get("told") {
        records.apply(StatusReport::parse(told).expect("a report"));
    }
    let before = status(head.get("before").unwrap_or(&"working"));
    let on_screen = infer_agent_status(agent, screen, false, before);
    let read = resolve_agent_status(records.summary(), on_screen, shows_dialog(agent, screen));
    let shown = status(head["shown"]);
    if read != shown {
        return Some(format!("it is {shown:?} and was read as {read:?}"));
    }
    let signs = Signs {
        screen,
        tokens: None,
        cpu_percent: 0.0,
        command: false,
        changes: (0, 0),
        recorded: None,
    };
    let health = Progress::default().assess(&signs, None, Instant::now());
    let retries = health.state == HealthState::Retrying;
    if shown == AgentStatus::Working && retries != head.contains_key("retrying") {
        return Some(format!("its connection was read as {:?}", health.state));
    }
    let answers = pending_prompt(screen).map_or(0, |p| p.options.len());
    let wanted = head.get("answers").map(|n| n.parse().expect("a number"));
    (wanted.is_some_and(|w: usize| w != answers)).then(|| {
        format!(
            "it offers {} answers and {answers} were read",
            head["answers"]
        )
    })
}

#[test]
fn every_screen_is_read_as_it_is() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/screens");
    let files = std::fs::read_dir(dir).unwrap().flatten();
    let samples = files.filter(|f| f.path().extension().is_some_and(|e| e == "txt"));
    let (mut wrong, mut agents) = (Vec::new(), Vec::new());
    for file in samples {
        let name = file.file_name().to_string_lossy().into_owned();
        let sample = std::fs::read_to_string(file.path()).unwrap();
        if let Some(why) = misread(&sample) {
            wrong.push(format!("{name}: {why}"));
        }
        agents.push(name.split('-').next().unwrap_or_default().to_owned());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for agent in ["claude", "codex", "agy", "gemini", "opencode"] {
        assert!(agents.iter().any(|a| a == agent), "no screen of {agent}");
    }
}

#[test]
fn a_screen_that_is_misread_is_told() {
    let sample = "agent: codex\nshown: working\n---\n› \n";
    assert!(misread(sample).is_some_and(|why| why.contains("Working")));
}
