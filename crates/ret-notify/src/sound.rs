use parking_lot::Mutex;
use ret_agents::{AgentKind, NotificationTransition};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

/// Ordered sound presets selectable per-agent in Settings (and `~/.config/rulo/config`).
pub const AVAILABLE_SOUND_PRESETS: &[&str] = &[
    "default",
    "RULO-Agy",
    "RULO-Claude",
    "RULO-Codex",
    "RULO-OpenCode",
    "RULO-Gemini",
    "RULO-Limit",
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
    let exe_dir = exe.parent()?;
    // macOS bundle: RULO.app/Contents/MacOS/rulo -> RULO.app/Contents/Resources/Sounds
    if let Some(contents_dir) = exe_dir.parent() {
        let mac_sounds = contents_dir.join("Resources").join("Sounds");
        if mac_sounds.is_dir() {
            return Some(mac_sounds);
        }
        // Linux prefix install: /usr/bin/rulo -> /usr/share/rulo/sounds
        let unix_share = contents_dir.join("share").join("rulo").join("sounds");
        if unix_share.is_dir() {
            return Some(unix_share);
        }
    }
    // Windows / portable Linux layout: <exe_dir>/sounds or <exe_dir>/assets/sounds
    for rel in ["sounds", "assets/sounds"] {
        let candidate = exe_dir.join(rel);
        if candidate.is_dir() {
            return Some(candidate);
        }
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
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").ok()?;
        let dir = PathBuf::from(home).join("Library").join("Sounds");
        return dir.is_dir().then_some(dir);
    }
    #[cfg(target_os = "linux")]
    {
        let base = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var("HOME").ok().map(|h| PathBuf::from(h).join(".local").join("share")))?;
        let dir = base.join("rulo").join("sounds");
        return dir.is_dir().then_some(dir);
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var("LOCALAPPDATA")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)?;
        let dir = base.join("RULO").join("sounds");
        return dir.is_dir().then_some(dir);
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

fn preferred_extensions() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    {
        &["aiff", "wav"]
    }
    #[cfg(not(target_os = "macos"))]
    {
        &["wav", "ogg", "aiff"]
    }
}

fn system_sounds_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Some(PathBuf::from("/System/Library/Sounds"))
    }
    #[cfg(target_os = "linux")]
    {
        let p = PathBuf::from("/usr/share/sounds/freedesktop/stereo");
        p.is_dir().then_some(p)
    }
    #[cfg(target_os = "windows")]
    {
        let p = PathBuf::from(r"C:\Windows\Media");
        p.is_dir().then_some(p)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

fn find_sound_by_name(name: &str) -> Option<PathBuf> {
    let trimmed = name
        .trim()
        .trim_end_matches(".aiff")
        .trim_end_matches(".wav")
        .trim_end_matches(".ogg");
    // Pre-rebrand preset names (`ReT-Claude`) resolve to the RULO assets.
    let migrated = trimmed
        .strip_prefix("ReT-")
        .map(|rest| format!("RULO-{rest}"));
    let clean = migrated.as_deref().unwrap_or(trimmed);
    if clean.is_empty() || clean.eq_ignore_ascii_case("none") {
        return None;
    }
    let search_dirs: Vec<PathBuf> = [
        bundle_sounds_dir(),
        dev_sounds_dir(),
        user_sounds_dir(),
        system_sounds_dir(),
    ]
    .into_iter()
    .flatten()
    .collect();

    for dir in &search_dirs {
        for ext in preferred_extensions() {
            let candidate = dir.join(format!("{clean}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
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
            vec![
                "RULO-Limit".to_string(),
                "ReT-Limit".to_string(),
                "Herdr-Limit".to_string(),
            ]
        }
        NotificationTransition::Failed => Vec::new(),
        _ => match agent.sound_stem() {
            Some(stem) => {
                let ret = stem.replace("RULO-", "ReT-");
                let legacy = stem.replace("RULO-", "Herdr-");
                vec![stem.to_string(), ret, legacy]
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
            for ext in preferred_extensions() {
                let candidate = dir.join(format!("{stem}.{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let sys_name = match transition {
            NotificationTransition::RateLimited | NotificationTransition::Failed => "Submarine",
            NotificationTransition::Blocked => "Ping",
            _ => "Glass",
        };
        let sys_path = PathBuf::from("/System/Library/Sounds").join(format!("{sys_name}.aiff"));
        return sys_path.is_file().then_some(sys_path);
    }
    #[cfg(target_os = "linux")]
    {
        let sys_name = match transition {
            NotificationTransition::RateLimited | NotificationTransition::Failed => "dialog-error",
            NotificationTransition::Blocked => "dialog-warning",
            _ => "complete",
        };
        for ext in ["oga", "ogg", "wav"] {
            let p = PathBuf::from("/usr/share/sounds/freedesktop/stereo")
                .join(format!("{sys_name}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
        return None;
    }
    #[cfg(target_os = "windows")]
    {
        let sys_name = match transition {
            NotificationTransition::RateLimited | NotificationTransition::Failed => {
                "Windows Critical Stop.wav"
            }
            NotificationTransition::Blocked => "Windows Notify System Generic.wav",
            _ => "Windows Notify.wav",
        };
        let p = PathBuf::from(r"C:\Windows\Media").join(sys_name);
        return p.is_file().then_some(p);
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

fn spawn_sound_player(path: &std::path::Path, vol: f32) -> Option<Child> {
    #[cfg(target_os = "macos")]
    {
        return Command::new("/usr/bin/afplay")
            .arg("-v")
            .arg(format!("{vol:.2}"))
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(child) = Command::new("pw-play")
            .arg("--volume")
            .arg(format!("{vol:.2}"))
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            return Some(child);
        }
        let pa_vol = (vol * 65536.0).round() as u32;
        if let Ok(child) = Command::new("paplay")
            .arg(format!("--volume={pa_vol}"))
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            return Some(child);
        }
        if let Ok(child) = Command::new("aplay")
            .arg("-q")
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            return Some(child);
        }
        return Command::new("ffplay")
            .args(["-nodisp", "-autoexit", "-loglevel", "quiet"])
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (path, vol);
        None
    }
}

#[cfg(target_os = "windows")]
fn play_windows_wav(path: &std::path::Path, sync_play: bool) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Media::Audio::{
        PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT, SND_SYNC,
    };

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let flags = SND_FILENAME | SND_NODEFAULT | if sync_play { SND_SYNC } else { SND_ASYNC };
    unsafe { PlaySoundW(wide.as_ptr(), std::ptr::null_mut(), flags) != 0 }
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

    #[cfg(target_os = "windows")]
    {
        if count == 1 {
            let _ = play_windows_wav(&path, false);
            return;
        }
        let _ = thread::Builder::new()
            .name("rulo-sound-repeat".to_string())
            .spawn(move || {
                for i in 0..count {
                    if SOUND_GEN.load(Ordering::SeqCst) != my_gen {
                        break;
                    }
                    if !play_windows_wav(&path, true) {
                        break;
                    }
                    if i + 1 < count {
                        thread::sleep(Duration::from_millis(260));
                    }
                }
            });
        return;
    }

    #[cfg(not(target_os = "windows"))]
    {
        if count == 1 {
            if let Some(child) = spawn_sound_player(&path, vol) {
                *active_sound_proc().lock() = Some(child);
            } else {
                tracing::warn!("failed to play sound {:?}", path);
            }
            return;
        }

        let _ = thread::Builder::new()
            .name("rulo-sound-repeat".to_string())
            .spawn(move || {
                for i in 0..count {
                    if SOUND_GEN.load(Ordering::SeqCst) != my_gen {
                        break;
                    }
                    match spawn_sound_player(&path, vol) {
                        Some(mut c) => {
                            let _ = c.wait();
                        }
                        None => {
                            tracing::warn!("failed to play sound {:?}", path);
                            break;
                        }
                    }
                    if i + 1 < count {
                        thread::sleep(Duration::from_millis(260));
                    }
                }
            });
    }
}
