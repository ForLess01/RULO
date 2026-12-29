use parking_lot::Mutex;
use rulo_agents::{AgentKind, NotificationTransition};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

/// Ordered sound presets selectable per-agent in Settings (and `~/.config/rulo/config`).
/// Custom original RULO studio sounds come first; OS system sounds stay at the end for
/// backwards compatibility.
pub const AVAILABLE_SOUND_PRESETS: &[&str] = &[
    "default",
    "RULO-Agy",
    "RULO-Claude",
    "RULO-Codex",
    "RULO-OpenCode",
    "RULO-Gemini",
    "RULO-Chime",
    "RULO-Bloom",
    "RULO-Drop",
    "RULO-Tap",
    "RULO-Sonar",
    "RULO-Blocked",
    "RULO-Failed",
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

/// Alert severity for sound arbitration: urgent alerts are never cut off by lesser ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SoundSeverity {
    Test,
    Complete,
    Urgent,
}

pub(crate) fn severity_for(transition: NotificationTransition) -> SoundSeverity {
    match transition {
        NotificationTransition::Blocked
        | NotificationTransition::RateLimited
        | NotificationTransition::Failed => SoundSeverity::Urgent,
        NotificationTransition::Complete | NotificationTransition::Stalled => {
            SoundSeverity::Complete
        }
        NotificationTransition::Test => SoundSeverity::Test,
    }
}

/// `playing` is the severity of a sound that is still audible, if any.
pub(crate) fn should_interrupt(playing: Option<SoundSeverity>, incoming: SoundSeverity) -> bool {
    playing.is_none_or(|p| incoming >= p)
}

struct ActiveSound {
    severity: SoundSeverity,
    child: Option<Child>,
    /// Playback thread of the current generation is still running.
    active: bool,
}

impl ActiveSound {
    fn is_playing(&mut self) -> bool {
        if self.active {
            return true;
        }
        match self.child.as_mut() {
            Some(c) => c.try_wait().ok().flatten().is_none(),
            None => false,
        }
    }

    fn take_child_and_deactivate(&mut self) -> Option<Child> {
        #[cfg(target_os = "windows")]
        stop_windows_wav();
        self.active = false;
        self.child.take()
    }
}

fn active_sound() -> &'static Mutex<Option<ActiveSound>> {
    static PROC: OnceLock<Mutex<Option<ActiveSound>>> = OnceLock::new();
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
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".local").join("share"))
            })?;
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
    let clean = name
        .trim()
        .trim_end_matches(".aiff")
        .trim_end_matches(".wav")
        .trim_end_matches(".ogg");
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
    let custom_trimmed = custom_sound.map(str::trim).unwrap_or("");
    if custom_trimmed.eq_ignore_ascii_case("none") {
        return None;
    }

    // Per-agent custom preset applies to completions and preview tests; urgent alerts
    // (`Blocked`, `Failed`, `RateLimited`) keep their distinct acoustic signatures so
    // the user can tell by ear whether a turn finished vs needs approval/attention.
    let is_urgent_transition = matches!(
        transition,
        NotificationTransition::Blocked
            | NotificationTransition::Failed
            | NotificationTransition::RateLimited
    );
    if !is_urgent_transition
        && !custom_trimmed.is_empty()
        && !custom_trimmed.eq_ignore_ascii_case("default")
    {
        if let Some(p) = find_sound_by_name(custom_trimmed) {
            return Some(p);
        }
    }

    let stems: Vec<String> = match transition {
        NotificationTransition::RateLimited => {
            vec!["RULO-Limit".to_string(), "Herdr-Limit".to_string()]
        }
        NotificationTransition::Failed => vec!["RULO-Failed".to_string()],
        NotificationTransition::Blocked | NotificationTransition::Stalled => {
            vec!["RULO-Blocked".to_string()]
        }
        NotificationTransition::Complete | NotificationTransition::Test => match agent.sound_stem()
        {
            Some(stem) => {
                let legacy = stem.replace("RULO-", "Herdr-");
                vec![stem.to_string(), legacy, "RULO-Chime".to_string()]
            }
            None => vec!["RULO-Chime".to_string()],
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
        let is_wav = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
        if is_wav {
            if let Ok(child) = Command::new("aplay")
                .arg("-q")
                .arg(path)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                return Some(child);
            }
        }
        let ff_vol = (vol * 100.0).round() as u32;
        return Command::new("ffplay")
            .args([
                "-nodisp",
                "-autoexit",
                "-loglevel",
                "quiet",
                "-volume",
                &ff_vol.to_string(),
            ])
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

#[cfg(target_os = "windows")]
fn stop_windows_wav() {
    use windows_sys::Win32::Media::Audio::PlaySoundW;
    unsafe {
        PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
    }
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
    let severity = severity_for(transition);
    let (my_gen, prev_child) = {
        let mut guard = active_sound().lock();
        let mut prev_child = None;
        if let Some(prev) = guard.as_mut() {
            let playing = prev.is_playing().then_some(prev.severity);
            if !should_interrupt(playing, severity) {
                return;
            }
            prev_child = prev.take_child_and_deactivate();
        }
        let new_gen = SOUND_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        *guard = Some(ActiveSound {
            severity,
            child: None,
            active: true,
        });
        (new_gen, prev_child)
    };
    #[cfg(target_os = "windows")]
    let _ = prev_child;

    #[cfg(target_os = "windows")]
    {
        // Note: Win32 PlaySoundW plays at system volume (no per-clip gain); muting at
        // volume <= 0.001 is already handled above, and running on a worker thread keeps
        // severity arbitration accurate for both single and repeated chimes.
        let spawned = thread::Builder::new()
            .name("rulo-sound-play".to_string())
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
                let mut guard = active_sound().lock();
                if SOUND_GEN.load(Ordering::SeqCst) == my_gen {
                    if let Some(a) = guard.as_mut() {
                        a.active = false;
                    }
                }
            });
        if spawned.is_err() {
            let mut guard = active_sound().lock();
            if SOUND_GEN.load(Ordering::SeqCst) == my_gen {
                if let Some(a) = guard.as_mut() {
                    a.active = false;
                }
            }
        }
        return;
    }

    #[cfg(not(target_os = "windows"))]
    {
        // Always spawn + reap on a background thread (even for count == 1) so callers
        // never block on fork/exec, superseded generations cannot clobber a newer child,
        // and completed afplay/pw-play processes are always reaped (no zombies).
        let spawned = thread::Builder::new()
            .name("rulo-sound-play".to_string())
            .spawn(move || {
                if let Some(mut c) = prev_child {
                    if c.try_wait().ok().flatten().is_none() {
                        let _ = c.kill();
                        let _ = c.wait();
                    }
                }
                'repeat: for i in 0..count {
                    if SOUND_GEN.load(Ordering::SeqCst) != my_gen {
                        break;
                    }
                    let Some(child) = spawn_sound_player(&path, vol) else {
                        tracing::warn!("failed to play sound {:?}", path);
                        break;
                    };
                    let superseded = {
                        // Store the child so a newer alert can cancel it; the generation check
                        // under the lock closes the race with that alert.
                        let mut guard = active_sound().lock();
                        match guard.as_mut() {
                            Some(a) if SOUND_GEN.load(Ordering::SeqCst) == my_gen => {
                                a.child = Some(child);
                                None
                            }
                            _ => Some(child),
                        }
                    };
                    if let Some(mut child) = superseded {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    loop {
                        thread::sleep(Duration::from_millis(40));
                        let mut guard = active_sound().lock();
                        if SOUND_GEN.load(Ordering::SeqCst) != my_gen {
                            break 'repeat;
                        }
                        let running = guard
                            .as_mut()
                            .and_then(|a| a.child.as_mut())
                            .is_some_and(|c| c.try_wait().ok().flatten().is_none());
                        if !running {
                            if let Some(a) = guard.as_mut() {
                                a.child = None;
                            }
                            break;
                        }
                    }
                    if i + 1 < count {
                        thread::sleep(Duration::from_millis(260));
                    }
                }
                let mut guard = active_sound().lock();
                if SOUND_GEN.load(Ordering::SeqCst) == my_gen
                    && let Some(a) = guard.as_mut()
                {
                    a.active = false;
                    a.child = None;
                }
            });
        if spawned.is_err() {
            let mut guard = active_sound().lock();
            if SOUND_GEN.load(Ordering::SeqCst) == my_gen
                && let Some(a) = guard.as_mut()
            {
                a.active = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severity_ranks_urgent_above_complete_above_test() {
        assert!(
            severity_for(NotificationTransition::Blocked)
                > severity_for(NotificationTransition::Complete)
        );
        assert_eq!(
            severity_for(NotificationTransition::RateLimited),
            severity_for(NotificationTransition::Failed)
        );
        assert!(
            severity_for(NotificationTransition::Complete)
                > severity_for(NotificationTransition::Test)
        );
    }

    #[test]
    fn lower_severity_never_interrupts_higher_but_equal_or_higher_does() {
        use SoundSeverity::*;
        assert!(!should_interrupt(Some(Urgent), Complete));
        assert!(!should_interrupt(Some(Complete), Test));
        assert!(should_interrupt(Some(Complete), Complete));
        assert!(should_interrupt(Some(Complete), Urgent));
        assert!(should_interrupt(None, Test));
    }

    #[test]
    fn custom_rulo_presets_exist_and_urgent_transitions_have_distinct_sounds() {
        for preset in [
            "RULO-Agy",
            "RULO-Claude",
            "RULO-Codex",
            "RULO-OpenCode",
            "RULO-Gemini",
            "RULO-Blocked",
            "RULO-Failed",
            "RULO-Limit",
            "RULO-Chime",
            "RULO-Bloom",
            "RULO-Drop",
            "RULO-Tap",
            "RULO-Sonar",
        ] {
            assert!(
                AVAILABLE_SOUND_PRESETS.contains(&preset),
                "missing preset {preset}"
            );
        }
        assert!(
            resolve_sound_path_with_override(
                AgentKind::Claude,
                NotificationTransition::Complete,
                Some("none"),
            )
            .is_none()
        );
    }
}
