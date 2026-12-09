use parking_lot::Mutex;
use ret_agents::{AgentKind, NotificationTransition};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

/// Ordered sound presets selectable per-agent in Settings (and `~/.config/ret/config`).
pub const AVAILABLE_SOUND_PRESETS: &[&str] = &[
    "default",
    "ReT-Agy",
    "ReT-Claude",
    "ReT-Codex",
    "ReT-OpenCode",
    "ReT-Gemini",
    "ReT-Limit",
    "Glass",
    "Ping",
    "Hero",
    "Pop",
    "Purr",
    "Submarine",
    "Tink",
    "Funk",
    "Basso",
    "none",
];

static SOUND_GEN: AtomicU64 = AtomicU64::new(0);

fn active_sound_proc() -> &'static Mutex<Option<Child>> {
    static PROC: OnceLock<Mutex<Option<Child>>> = OnceLock::new();
    PROC.get_or_init(|| Mutex::new(None))
}

fn bundle_sounds_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // ReT.app/Contents/MacOS/ret -> ReT.app/Contents/Resources/Sounds
    let macos_dir = exe.parent()?;
    let contents_dir = macos_dir.parent()?;
    let sounds = contents_dir.join("Resources").join("Sounds");
    if sounds.is_dir() {
        return Some(sounds);
    }
    None
}

fn dev_sounds_dir() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    let direct = cwd.join("assets").join("sounds");
    if direct.is_dir() {
        return Some(direct);
    }
    None
}

fn user_sounds_dir() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    let dir = PathBuf::from(home).join("Library").join("Sounds");
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

fn find_sound_by_name(name: &str) -> Option<PathBuf> {
    let clean = name.trim().trim_end_matches(".aiff");
    if clean.is_empty() || clean.eq_ignore_ascii_case("none") {
        return None;
    }
    let search_dirs: Vec<PathBuf> = [
        bundle_sounds_dir(),
        dev_sounds_dir(),
        user_sounds_dir(),
        Some(PathBuf::from("/System/Library/Sounds")),
    ]
    .into_iter()
    .flatten()
    .collect();

    for dir in &search_dirs {
        let candidate = dir.join(format!("{clean}.aiff"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn resolve_sound_path(agent: AgentKind, transition: NotificationTransition) -> Option<PathBuf> {
    resolve_sound_path_with_override(agent, transition, None)
}

pub fn resolve_sound_path_with_override(
    agent: AgentKind,
    transition: NotificationTransition,
    custom_sound: Option<&str>,
) -> Option<PathBuf> {
    if let Some(custom) = custom_sound {
        let trimmed = custom.trim();
        if trimmed.eq_ignore_ascii_case("none") {
            return None;
        }
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("default") {
            if let Some(p) = find_sound_by_name(trimmed) {
                return Some(p);
            }
        }
    }

    let stems: Vec<String> = match transition {
        NotificationTransition::RateLimited => {
            vec!["ReT-Limit".to_string(), "Herdr-Limit".to_string()]
        }
        NotificationTransition::Failed => Vec::new(),
        _ => match agent.sound_stem() {
            Some(stem) => {
                let legacy = stem.replace("ReT-", "Herdr-");
                vec![stem.to_string(), legacy]
            }
            None => Vec::new(),
        },
    };

    let search_dirs: Vec<PathBuf> = [bundle_sounds_dir(), dev_sounds_dir(), user_sounds_dir()]
        .into_iter()
        .flatten()
        .collect();

    for dir in &search_dirs {
        for stem in &stems {
            let candidate = dir.join(format!("{stem}.aiff"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let sys_name = match transition {
        NotificationTransition::RateLimited | NotificationTransition::Failed => "Submarine",
        NotificationTransition::Blocked => "Ping",
        _ => "Glass",
    };
    let sys_path = PathBuf::from("/System/Library/Sounds").join(format!("{sys_name}.aiff"));
    if sys_path.is_file() {
        Some(sys_path)
    } else {
        None
    }
}

fn kill_active_sound() {
    let mut guard = active_sound_proc().lock();
    if let Some(ref mut prev) = *guard {
        if prev.try_wait().ok().flatten().is_none() {
            let _ = prev.kill();
            let _ = prev.wait();
        }
    }
    *guard = None;
}

pub fn play_sound_async(agent: AgentKind, transition: NotificationTransition, volume: f32) {
    play_sound_configured(agent, transition, volume, 1, None);
}

/// Plays a notification sound asynchronously with configurable volume (`0.0..=1.0`),
/// repeat count (`1..=5`), and optional per-agent sound preset override.
pub fn play_sound_configured(
    agent: AgentKind,
    transition: NotificationTransition,
    volume: f32,
    repeat: u8,
    custom_sound: Option<&str>,
) {
    let Some(path) = resolve_sound_path_with_override(agent, transition, custom_sound) else {
        return;
    };
    let vol = volume.clamp(0.0, 1.0);
    if vol <= 0.001 {
        return;
    }
    let count = repeat.clamp(1, 5);
    let my_gen = SOUND_GEN.fetch_add(1, Ordering::SeqCst) + 1;

    kill_active_sound();

    if count == 1 {
        match Command::new("/usr/bin/afplay")
            .arg("-v")
            .arg(format!("{vol:.2}"))
            .arg(&path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => {
                *active_sound_proc().lock() = Some(child);
            }
            Err(err) => {
                tracing::warn!("failed to play sound {:?}: {}", path, err);
            }
        }
        return;
    }

    let _ = thread::Builder::new()
        .name("ret-sound-repeat".to_string())
        .spawn(move || {
            for i in 0..count {
                if SOUND_GEN.load(Ordering::SeqCst) != my_gen {
                    break;
                }
                let child = Command::new("/usr/bin/afplay")
                    .arg("-v")
                    .arg(format!("{vol:.2}"))
                    .arg(&path)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                match child {
                    Ok(mut c) => {
                        let _ = c.wait();
                    }
                    Err(err) => {
                        tracing::warn!("failed to play sound {:?}: {}", path, err);
                        break;
                    }
                }
                if i + 1 < count {
                    thread::sleep(Duration::from_millis(260));
                }
            }
        });
}
