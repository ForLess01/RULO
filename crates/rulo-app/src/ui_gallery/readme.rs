//! The screenshots of the README: a made-up team of agents working on three projects.

use super::*;

const SIZE: (f32, f32) = (1360.0, 800.0);

/// Screen drawn from `lines`. `§` and a hexadecimal digit select an ANSI colour, `§r` goes back
/// to the default one and `§b` starts bold text.
fn screen(lines: &str) -> CompactPaneSnapshot {
    let mut snap = snapshot(&[], 160, 60);
    let lines: Vec<&str> = lines.trim_matches('\n').lines().collect();
    for (row, line) in lines.iter().enumerate() {
        let (mut fg, mut flags) = (CELL_COLOR_DEFAULT_FG, 0);
        let mut col = 0;
        let mut chars = line.chars();
        while let Some(ch) = chars.next() {
            if ch != '§' {
                snap.cells[row * snap.cols + col] =
                    CompactCell(ch, fg, CELL_COLOR_DEFAULT_BG, flags);
                col += 1;
                continue;
            }
            match chars.next() {
                Some('r') => (fg, flags) = (CELL_COLOR_DEFAULT_FG, 0),
                Some('b') => flags = 1,
                Some(code) => {
                    let colour = code.to_digit(16).expect("ANSI colour");
                    fg = pack_ansi_color(colour as u8);
                }
                None => {}
            }
        }
        (snap.cursor_row, snap.cursor_col) = (row, col);
    }
    snap
}

const CLAUDE: &str = "
§8>§r §bRefactor the session store and run the tests

§f●§r I'll start with the store module and its callers.

§2●§r §bRead§r(src/session/store.rs)
§8  ⎿  Read 214 lines§r
§2●§r §bSearch§r(pattern: \"SessionStore::\")
§8  ⎿  Found 11 uses in 6 files§r

§f●§r Expired sessions are swept inside the read path, so every
  lookup takes the write lock. I'll move that to its own task.

§2●§r §bUpdate§r(src/session/store.rs)
§8  ⎿  Updated with 18 additions and 9 removals§r
§8      41  §r pub fn get(&self, id: &SessionId) -> Option<Session> {
§1      42 -    let mut map = self.inner.write();
§1      43 -    map.retain(|_, s| !s.expired());
§2      42 +    let map = self.inner.read();
§2      43 +    map.get(id).filter(|s| !s.expired()).cloned()
§8      44  §r }

§2●§r §bUpdate§r(src/session/sweeper.rs)
§8  ⎿  Updated with 31 additions§r

§2●§r §bBash§r(cargo test -p session)
§8  ⎿  running 42 tests
     test store::reads_do_not_block ... §2ok§8
     test sweeper::drops_expired ... §2ok§8
     test result: §2ok§8. 42 passed; 0 failed§r

§f●§r All green. Now the callers in the HTTP layer.

§bTodos§r
§8  ⎿  §2✔§8 Move expiry out of the read path§r
     §2✔§8 Sweep expired sessions in a task§r
     §3◼§r §bUpdate the HTTP handlers§r
     §8◻ Measure lock contention§r

§3✻ Refactoring… §8(1m 12s · esc to interrupt)§r

> ";

const CODEX: &str = "
§8›§r §bAdd an index for session lookups by user§r

§8•§r §bExplored§r
§8  └ Read 0007_sessions.sql, schema.rs§r

§8•§r Lookups by user scan the whole table. A partial
  index on active sessions keeps writes cheap.

§2•§r §bAdded§r migrations/0008_session_index.sql §2+6§r
§8    1§2 + CREATE INDEX CONCURRENTLY sessions_by_user
§8    2§2 +   ON sessions (user_id, expires_at)
§8    3§2 +   WHERE revoked_at IS NULL;§r

§2•§r §bRan§r sqlx migrate run --dry-run
§8  └ Applied 8/session index (3.1ms)§r

§6•§r §bWorking§r §8(48s · esc to interrupt)§r

§8›§r ";

const SHELL: &str = "
§4~/dev/gateway-api §5feat/session-store§r
§2❯§r git status --short
 §1M§r src/session/store.rs
 §1M§r src/session/sweeper.rs
§1??§r migrations/0008_session_index.sql

§4~/dev/gateway-api §5feat/session-store§r
§2❯§r cargo bench --bench lookup
§8   Finished `bench` profile in 9.42s§r
lookup/hot    §2time: [81.4 ns 82.0 ns 82.7 ns]§r
              §2change: -63.2%§r (improved)
lookup/cold   §2time: [412 ns 415 ns 419 ns]§r
              §2change: -21.8%§r (improved)

§4~/dev/gateway-api §5feat/session-store§r
§2❯§r ";

const COMMANDS: &str = "
§4~/dev/gateway-api §5feat/session-store§r
§2❯§r git log --oneline -4
§3a41f9c2§r refactor(session): sweep expired sessions in a task
§37be03d1§r perf(session): index lookups by user
§3c9d2e70§r test(session): cover concurrent reads
§315f8ab4§r feat(retry): back off after a rate limit

§4~/dev/gateway-api §5feat/session-store§r
§2❯§r cargo test -p session
§2   Compiling§r session v0.4.0 (~/dev/gateway-api/session)
§2    Finished§r `test` profile in 3.18s
§2     Running§r unittests src/lib.rs

running 42 tests
test store::reads_do_not_block ... §2ok§r
test store::returns_none_when_expired ... §2ok§r
test sweeper::drops_expired ... §2ok§r

test result: §2ok§r. 42 passed; 0 failed; finished in 0.61s

§4~/dev/gateway-api §5feat/session-store§r
§2❯§r git diff --stat main
 migrations/0008_session_index.sql |  6 §2++++++§r
 src/http/handlers.rs              | 24 §2++++++++++++§1------------§r
 src/session/store.rs              | 27 §2++++++++++++++++++§1---------§r
 src/session/sweeper.rs            | 31 §2+++++++++++++++++++++++++++++++§r
 4 files changed, 67 insertions(+), 21 deletions(-)

§4~/dev/gateway-api §5feat/session-store§r
§2❯§r ";

/// What the waiting agent asks.
fn question() -> rulo_agents::PendingPrompt {
    let mut prompt = command_prompt();
    prompt.lines.truncate(2);
    prompt.lines[1].text = "Run the retry policy tests against staging".into();
    for (text, code) in [
        ("GATEWAY_ENV=staging cargo test --test retry_policy", true),
        ("Do you want to proceed?", false),
    ] {
        prompt.lines.push(rulo_agents::PromptLine {
            text: text.into(),
            code,
        });
    }
    prompt.options[1].label = "Yes, and don't ask again for cargo test".into();
    prompt.options[1].detail.clear();
    prompt
}

/// Claude, Codex and a shell side by side, with five more sessions in other tabs.
fn team() -> Scene {
    use AgentKind::*;
    use AgentStatus::*;
    let api = ("feat/session-store", 412, 96);
    let web = ("fix/cart-rounding", 58, 12);
    let app = ("main", 9, 2);
    let mut s = scene(false);
    let sessions = [
        (
            Claude,
            "Refactor session store",
            "gateway-api",
            Working,
            "Updating handlers",
            72.0,
            api,
        ),
        (
            Claude,
            "Review retry policy",
            "gateway-api",
            Blocked,
            "Waiting for approval",
            34.0,
            api,
        ),
        (Shell, "gateway-api", "gateway-api", Idle, "", 310.0, api),
        (
            OpenCode,
            "Fix cart rounding",
            "storefront",
            Done,
            "Done",
            260.0,
            web,
        ),
        (
            Agy,
            "Migrate icons to sprites",
            "storefront",
            Working,
            "Editing Icon.tsx",
            145.0,
            web,
        ),
        (
            Gemini,
            "Translate onboarding",
            "mobile-app",
            Working,
            "Reading strings.xml",
            51.0,
            app,
        ),
        (
            Codex,
            "Upgrade to Gradle 9",
            "mobile-app",
            Failed,
            "Build failed",
            1900.0,
            app,
        ),
        (
            Codex,
            "Index sessions by user",
            "gateway-api",
            Working,
            "Running migrations",
            48.0,
            api,
        ),
    ];
    s.view.sessions = sessions
        .into_iter()
        .enumerate()
        .map(|(i, (agent, title, project, status, detail, secs, git))| {
            session(i + 1, title, project, agent, status, detail, secs, git)
        })
        .collect();
    s.view.sessions[1].prompt = Some(question());
    let pane = |id: &str| Box::new(SplitNode::Leaf(id.into()));
    s.view.tabs = [1, 2, 4, 5, 6, 7]
        .into_iter()
        .map(|id: usize| {
            let session = &s.view.sessions[id - 1];
            TabView {
                id: session.tab_id.clone(),
                space_id: session.project.clone(),
                root: *pane(&session.pane_id),
                focused_pane: session.pane_id.clone(),
                zoomed: false,
            }
        })
        .collect();
    s.view.tabs[0].root = SplitNode::Split {
        direction: SplitDirection::Vertical,
        ratio: 0.56,
        first: pane("p1"),
        second: Box::new(SplitNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.52,
            first: pane("p8"),
            second: pane("p3"),
        }),
    };
    for (id, text) in [("p1", CLAUDE), ("p8", CODEX), ("p3", SHELL)] {
        s.view.visible_panes.insert(id.into(), screen(text));
    }
    for i in [2, 7] {
        s.view.sessions[i].tab_id = "t1".into();
    }
    s.config.theme = "midnight".into();
    s.chrome.sidebar_width = 268.0;
    s.size = SIZE;
    s
}

/// One `readme-*.png` for each file in `docs/screenshots` the README shows.
pub(super) fn scenes() -> Vec<(&'static str, Scene)> {
    let mut agents = team();
    let attention = &mut agents.chrome.attention;
    attention.sync(&agents.view, true, Some(12.0), 0.0);
    attention.alert("p2", 0.4, false);
    attention.alert("p4", 0.4, false);
    for i in 1..=6 {
        attention.tick(i as f32 * 0.6, false);
    }

    let mut activity = team();
    activity.chrome.toggle_activity(&activity.view);

    let mut settings = team();
    settings.settings = Some(SettingsTab::Notifications);

    let mut settings_panes = team();
    settings_panes.config.working_animation_style = WorkingAnimation::Liquid;
    settings_panes.settings = Some(SettingsTab::Panes);

    let mut update = team();
    update.chrome.update = Some("0.3.0".into());
    update.menu = Some(open_menu(
        context_menu::update_menu_entries("0.3.0", true),
        (14.0, 560.0),
        1,
    ));

    let mut menu = team();
    menu.menu = Some(open_menu(
        context_menu::pane_menu_entries(None, true),
        (560.0, 250.0),
        5,
    ));

    let mut command_bar = team();
    command_bar.config.input_mode = TerminalInputMode::Warp;
    command_bar.view.tabs[0].root = SplitNode::Leaf("p3".into());
    command_bar.view.tabs[0].focused_pane = "p3".into();
    command_bar.view.visible_panes.clear();
    let commands = screen(COMMANDS);
    command_bar.view.visible_panes.insert("p3".into(), commands);
    command_bar.typed = "git push -u origin feat/session-store";

    let mut light = team();
    light.config.theme = "daylight".into();
    light.chrome.sidebar_expanded = false;

    let mut context = supervising(Page::Context);
    context.size = (1060.0, 780.0);
    let mut usage = supervising(Page::Usage);
    usage.size = context.size;
    usage.config.theme = "daylight".into();
    let mut guide = supervising(Page::Session);
    guide.size = context.size;
    if let Some(panel) = guide.chrome.panel.as_mut() {
        panel.start_tour();
        panel.rebuild(&guide.view, 5000);
    }

    vec![
        ("readme-supervisor", context),
        ("readme-supervisor-guide", guide),
        ("readme-usage", usage),
        ("readme-agents", agents),
        ("readme-activity", activity),
        ("readme-settings", settings),
        ("readme-settings-panes", settings_panes),
        ("readme-update", update),
        ("readme-menu", menu),
        ("readme-command-bar", command_bar),
        ("readme-light-rail", light),
    ]
}
