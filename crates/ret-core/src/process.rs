use std::ffi::CStr;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default)]
pub struct ResourceUsage {
    /// Resident physical memory (RSS) in bytes.
    pub rss_bytes: u64,
    /// Cumulative CPU time (user + system) in nanoseconds.
    pub cpu_time_ns: u64,
}

#[derive(Debug, Clone, Default)]
pub struct LiveProcessInfo {
    /// Combined executable path + command arguments for the foreground process tree.
    pub command_line: String,
    /// Short executable basename of the foreground process (e.g. "agy", "claude", "zsh").
    pub process_name: String,
    /// Current working directory of the foreground/shell process, if available.
    pub cwd: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
mod macos_proc {
    use super::{LiveProcessInfo, ResourceUsage};
    use std::collections::HashSet;
    use std::ffi::CStr;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    const PROC_PIDTASKINFO: libc::c_int = 4;
    const PROC_PIDVNODEPATHINFO: libc::c_int = 9;
    const PROC_PIDPATHINFO_MAXSIZE: usize = 4096;
    const MAXPATHLEN: usize = 1024;

    #[repr(C)]
    struct MachTimebaseInfo {
        numer: u32,
        denom: u32,
    }

    unsafe extern "C" {
        fn mach_timebase_info(info: *mut MachTimebaseInfo) -> libc::c_int;
    }

    fn mach_ticks_to_ns(ticks: u64) -> u64 {
        static TIMEBASE: OnceLock<(u64, u64)> = OnceLock::new();
        let &(numer, denom) = TIMEBASE.get_or_init(|| {
            let mut info = MachTimebaseInfo { numer: 1, denom: 1 };
            unsafe {
                mach_timebase_info(&mut info);
            }
            (info.numer.max(1) as u64, info.denom.max(1) as u64)
        });
        ((ticks as u128 * numer as u128) / denom as u128) as u64
    }

    pub fn sample_pid(pid: i32) -> ResourceUsage {
        if pid <= 0 {
            return ResourceUsage::default();
        }
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let sz = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let ret = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDTASKINFO,
                0,
                (&mut info as *mut libc::proc_taskinfo).cast::<libc::c_void>(),
                sz,
            )
        };
        if ret <= 0 {
            return ResourceUsage::default();
        }
        let ticks = info.pti_total_user.saturating_add(info.pti_total_system);
        ResourceUsage {
            rss_bytes: info.pti_resident_size,
            cpu_time_ns: mach_ticks_to_ns(ticks),
        }
    }

    pub fn sample_tree(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> ResourceUsage {
        let mut seen: HashSet<i32> = HashSet::with_capacity(12);
        let mut queue: Vec<(i32, u8)> = Vec::with_capacity(12);
        if let Some(sh) = shell_pid.filter(|&p| p > 0) {
            let p = sh as i32;
            if seen.insert(p) {
                queue.push((p, 0));
            }
        }
        if let Some(fg) = fg_pgid.filter(|&p| p > 0) {
            if seen.insert(fg) {
                queue.push((fg, 0));
            }
        }
        let mut idx = 0;
        while idx < queue.len() && seen.len() < 48 {
            let (pid, depth) = queue[idx];
            idx += 1;
            if depth < 3 {
                for ch in child_pids(pid) {
                    if seen.insert(ch) {
                        queue.push((ch, depth + 1));
                    }
                }
            }
        }
        let mut total = ResourceUsage::default();
        for pid in seen {
            let u = sample_pid(pid);
            total.rss_bytes = total.rss_bytes.saturating_add(u.rss_bytes);
            total.cpu_time_ns = total.cpu_time_ns.saturating_add(u.cpu_time_ns);
        }
        total
    }

    #[repr(C)]
    struct VinfoStat {
        _opaque: [u8; 136],
    }

    #[repr(C)]
    struct Fsid {
        val: [i32; 2],
    }

    #[repr(C)]
    struct VnodeInfo {
        vi_stat: VinfoStat,
        vi_type: libc::c_int,
        vi_pad: libc::c_int,
        vi_fsid: Fsid,
    }

    #[repr(C)]
    struct VnodeInfoPath {
        vip_vi: VnodeInfo,
        vip_path: [libc::c_char; MAXPATHLEN],
    }

    #[repr(C)]
    struct ProcVnodePathInfo {
        pvi_cdir: VnodeInfoPath,
        pvi_rdir: VnodeInfoPath,
    }

    unsafe extern "C" {
        fn proc_pidpath(
            pid: libc::c_int,
            buffer: *mut libc::c_void,
            buffersize: u32,
        ) -> libc::c_int;

        fn proc_pidinfo(
            pid: libc::c_int,
            flavor: libc::c_int,
            arg: u64,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;

        fn proc_listchildpids(
            ppid: libc::c_int,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;
    }

    fn pid_path(pid: i32) -> Option<String> {
        if pid <= 0 {
            return None;
        }
        let mut buf = [0u8; PROC_PIDPATHINFO_MAXSIZE];
        let ret = unsafe {
            proc_pidpath(
                pid,
                buf.as_mut_ptr().cast::<libc::c_void>(),
                buf.len() as u32,
            )
        };
        if ret <= 0 {
            return None;
        }
        let slice = &buf[..ret as usize];
        Some(String::from_utf8_lossy(slice).into_owned())
    }

    fn pid_cwd(pid: i32) -> Option<PathBuf> {
        if pid <= 0 {
            return None;
        }
        let mut info: ProcVnodePathInfo = unsafe { std::mem::zeroed() };
        let sz = std::mem::size_of::<ProcVnodePathInfo>() as libc::c_int;
        let ret = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDVNODEPATHINFO,
                0,
                (&mut info as *mut ProcVnodePathInfo).cast::<libc::c_void>(),
                sz,
            )
        };
        if ret <= 0 {
            return None;
        }
        let cstr = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr()) };
        let s = cstr.to_string_lossy();
        if s.is_empty() {
            None
        } else {
            Some(PathBuf::from(s.as_ref()))
        }
    }

    fn pid_procargs(pid: i32) -> Option<String> {
        if pid <= 0 {
            return None;
        }
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut size: usize = 0;
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as u32,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || size < 4 || size > 1024 * 1024 {
            return None;
        }
        let mut buf = vec![0u8; size];
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as u32,
                buf.as_mut_ptr().cast::<libc::c_void>(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || size < 4 {
            return None;
        }
        let argc = i32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]).clamp(0, 16) as usize;
        let mut pos = 4usize;
        // Skip exec_path + trailing NULs
        while pos < size && buf[pos] != 0 {
            pos += 1;
        }
        while pos < size && buf[pos] == 0 {
            pos += 1;
        }
        let mut parts = Vec::new();
        for _ in 0..argc {
            if pos >= size {
                break;
            }
            let start = pos;
            while pos < size && buf[pos] != 0 {
                pos += 1;
            }
            if pos > start {
                parts.push(String::from_utf8_lossy(&buf[start..pos]).into_owned());
            }
            pos += 1;
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" "))
        }
    }

    fn child_pids(ppid: i32) -> Vec<i32> {
        if ppid <= 0 {
            return Vec::new();
        }
        let mut pids = [0i32; 32];
        let bytes = unsafe {
            proc_listchildpids(
                ppid,
                pids.as_mut_ptr().cast::<libc::c_void>(),
                std::mem::size_of_val(&pids) as libc::c_int,
            )
        };
        if bytes <= 0 {
            return Vec::new();
        }
        let count = (bytes as usize / std::mem::size_of::<i32>()).min(pids.len());
        pids[..count].iter().copied().filter(|&p| p > 0).collect()
    }

    pub fn inspect(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> LiveProcessInfo {
        inspect_and_sample(fg_pgid, shell_pid, false).0
    }

    /// Walks the PTY process tree ONCE to collect both foreground process info and optional
    /// aggregated CPU/RSS telemetry (avoids duplicate `proc_listchildpids` syscalls).
    pub fn inspect_and_sample(
        fg_pgid: Option<i32>,
        shell_pid: Option<u32>,
        sample_resources: bool,
    ) -> (LiveProcessInfo, Option<ResourceUsage>) {
        let shell = shell_pid.map(|p| p as i32).unwrap_or(0);
        let fg = fg_pgid.filter(|&p| p > 0).unwrap_or(shell);

        let mut seen: HashSet<i32> = HashSet::with_capacity(12);
        let mut candidate_pids: Vec<i32> = Vec::with_capacity(12);
        let mut queue: Vec<(i32, u8)> = Vec::with_capacity(12);

        if fg > 0 && seen.insert(fg) {
            candidate_pids.push(fg);
            queue.push((fg, 0));
        }
        if shell > 0 && shell != fg && seen.insert(shell) {
            queue.push((shell, 0));
        }

        let mut idx = 0;
        while idx < queue.len() && seen.len() < 48 {
            let (pid, depth) = queue[idx];
            idx += 1;
            if depth < 3 {
                for ch in child_pids(pid) {
                    if seen.insert(ch) {
                        if depth < 2 {
                            candidate_pids.push(ch);
                        }
                        queue.push((ch, depth + 1));
                    }
                }
            }
        }
        if shell > 0 && shell != fg {
            candidate_pids.push(shell);
        }

        let mut cmd_parts = Vec::with_capacity(candidate_pids.len() * 2);
        let mut primary_name = String::new();
        for &pid in &candidate_pids {
            if let Some(path) = pid_path(pid) {
                if primary_name.is_empty() {
                    if let Some(base) = PathBuf::from(&path)
                        .file_name()
                        .and_then(|n| n.to_str())
                    {
                        primary_name = base.to_string();
                    }
                }
                cmd_parts.push(path);
            }
            if let Some(args) = pid_procargs(pid) {
                cmd_parts.push(args);
            }
        }

        let cwd = pid_cwd(fg).or_else(|| pid_cwd(shell));

        let usage = if sample_resources {
            let mut total = ResourceUsage::default();
            for pid in seen {
                let u = sample_pid(pid);
                total.rss_bytes = total.rss_bytes.saturating_add(u.rss_bytes);
                total.cpu_time_ns = total.cpu_time_ns.saturating_add(u.cpu_time_ns);
            }
            Some(total)
        } else {
            None
        };

        (
            LiveProcessInfo {
                command_line: cmd_parts.join(" "),
                process_name: primary_name,
                cwd,
            },
            usage,
        )
    }
}

pub fn inspect_and_sample_pty(
    fg_pgid: Option<i32>,
    shell_pid: Option<u32>,
    sample_resources: bool,
) -> (LiveProcessInfo, Option<ResourceUsage>) {
    #[cfg(target_os = "macos")]
    {
        macos_proc::inspect_and_sample(fg_pgid, shell_pid, sample_resources)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (fg_pgid, shell_pid, sample_resources, CStr::from_bytes_with_nul);
        (
            LiveProcessInfo::default(),
            if sample_resources {
                Some(ResourceUsage::default())
            } else {
                None
            },
        )
    }
}

pub fn inspect_pty_process(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> LiveProcessInfo {
    #[cfg(target_os = "macos")]
    {
        macos_proc::inspect(fg_pgid, shell_pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (fg_pgid, shell_pid, CStr::from_bytes_with_nul);
        LiveProcessInfo::default()
    }
}

/// Samples resident memory (RSS) and cumulative CPU time for a single OS PID (~2us via libproc).
pub fn sample_pid_usage(pid: i32) -> ResourceUsage {
    #[cfg(target_os = "macos")]
    {
        macos_proc::sample_pid(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        ResourceUsage::default()
    }
}

/// Samples aggregated RSS and cumulative CPU time across a PTY's shell + foreground process tree.
pub fn sample_pty_tree_usage(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> ResourceUsage {
    #[cfg(target_os = "macos")]
    {
        macos_proc::sample_tree(fg_pgid, shell_pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (fg_pgid, shell_pid);
        ResourceUsage::default()
    }
}

/// Computes percentage CPU utilization between two cumulative nanosecond CPU samples.
pub fn compute_cpu_percent(prev_cpu_ns: u64, cur_cpu_ns: u64, elapsed_secs: f64) -> f32 {
    if elapsed_secs <= 0.05 || cur_cpu_ns < prev_cpu_ns {
        return 0.0;
    }
    let delta_ns = (cur_cpu_ns - prev_cpu_ns) as f64;
    let pct = (delta_ns / (elapsed_secs * 1_000_000_000.0)) * 100.0;
    (pct as f32).clamp(0.0, 1600.0)
}

#[allow(dead_code)]
fn _keep_cstr(_: Option<&CStr>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_current_process_memory_and_computes_cpu_pct() {
        let usage = sample_pid_usage(std::process::id() as i32);
        #[cfg(target_os = "macos")]
        assert!(usage.rss_bytes > 0);
        let pct = compute_cpu_percent(1_000_000_000, 1_500_000_000, 2.0);
        assert!((pct - 25.0).abs() < 0.01);
    }
}
