use parking_lot::Mutex;
use ret_agents::{AgentKind, NotificationTransition};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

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

pub fn resolve_sound_path(agent: AgentKind, transition: NotificationTransition) -> Option<PathBuf> {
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

pub fn play_sound_async(agent: AgentKind, transition: NotificationTransition, volume: f32) {
    let Some(path) = resolve_sound_path(agent, transition) else {
        return;
    };
    let vol = volume.clamp(0.0, 1.0);
    if vol <= 0.001 {
        return;
    }

    let mut guard = active_sound_proc().lock();
    if let Some(ref mut prev) = *guard {
        if prev.try_wait().ok().flatten().is_none() {
            let _ = prev.kill();
            let _ = prev.wait();
        }
    }

    match Command::new("/usr/bin/afplay")
        .arg("-v")
        .arg(format!("{vol:.2}"))
        .arg(&path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => {
            *guard = Some(child);
        }
        Err(err) => {
            tracing::warn!("failed to play sound {:?}: {}", path, err);
        }
    }
}
