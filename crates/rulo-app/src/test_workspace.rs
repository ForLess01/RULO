//! Shared Supervisor and gallery fixtures. These must work without the Metal renderer.
use rulo_agents::{AgentKind, AgentStatus, quota::QuotaWindow};
use rulo_core::{SessionView, WorkspaceView, ipc::QuotaView};

#[allow(clippy::too_many_arguments)]
pub(crate) fn session(
    id: usize,
    title: &str,
    project: &str,
    agent: AgentKind,
    status: AgentStatus,
    detail: &str,
    elapsed: f64,
    git: (&str, u32, u32),
) -> SessionView {
    SessionView {
        pane_id: format!("p{id}"),
        tab_id: format!("t{id}"),
        title: title.into(),
        project: project.into(),
        cwd: format!("/Users/dev/{project}").into(),
        agent,
        status,
        status_detail: detail.into(),
        turn_tokens: (status == AgentStatus::Working).then(|| "↓ 7.6k".into()),
        elapsed_secs: elapsed,
        archived: false,
        git_branch: Some(git.0.into()),
        git_added: git.1,
        git_deleted: git.2,
        rss_bytes: 180 * 1024 * 1024 * id as u64,
        cpu_percent: 3.5 * id as f32,
        background_tasks: 0,
        background_detail: String::new(),
        prompt: None,
        continues_after_limit: None,
        health: None,
        work: None,
    }
}

pub(crate) fn sample_view() -> WorkspaceView {
    use AgentKind::*;
    use AgentStatus::*;
    let api = ("feat/session-store", 412, 96);
    let web = ("main", 18, 3);
    let sessions = vec![
        session(
            1,
            "Refactor session store",
            "gateway-api",
            Claude,
            Working,
            "Running cargo test",
            27.0,
            api,
        ),
        session(
            2,
            "Review retry policy",
            "gateway-api",
            Codex,
            Blocked,
            "Waiting for approval",
            190.0,
            api,
        ),
        session(3, "gateway-api", "gateway-api", Shell, Idle, "", 900.0, api),
        session(
            4,
            "Checkout total rounding bug in multi-currency carts",
            "storefront",
            OpenCode,
            Done,
            "Done",
            1260.0,
            web,
        ),
        session(
            5,
            "Migrate icons to SVG sprites",
            "storefront",
            Agy,
            Failed,
            "Tests failed",
            4000.0,
            web,
        ),
        session(6, "storefront", "storefront", Shell, Idle, "", 8000.0, web),
    ];
    let mut view = WorkspaceView {
        sessions,
        active_tab: 0,
        daemon_rss_bytes: 49 << 20,
        daemon_cpu_percent: 0.8,
        ..Default::default()
    };
    for (agent, five, week) in [(Claude, 38.0, 61.0), (Codex, 82.0, 45.0), (Agy, 12.0, 20.0)] {
        let window = |used_percent| QuotaWindow {
            used_percent,
            resets_in: Some("1h 47m".into()),
            resets_at: None,
        };
        view.quotas.insert(
            agent,
            QuotaView {
                used_percent: Some(five),
                five_hour: Some(window(five)),
                weekly: Some(window(week)),
                age_secs: Some(30),
                ..Default::default()
            },
        );
    }
    view
}
