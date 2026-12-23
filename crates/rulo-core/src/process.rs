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
    /// Number of distinct non-infrastructure background process groups still running under the
    /// pane's process tree (e.g. background builds/servers/tasks whose PGID differs from the
    /// foreground job and shell).
    pub background_processes: u16,
}

/// Returns `true` for long-lived helper/MCP/VCS daemons that sit quietly inside a pane's
/// process tree and must never be reported as unfinished background work.
pub(crate) fn is_background_infra_process(cmdline: &str) -> bool {
    let lower = cmdline.to_ascii_lowercase();
    [
        "fsmonitor--daemon",
        "gitstatusd",
        "watchman",
        "caffeinate",
        "crashpad_handler",
        "ssh-agent",
        "gpg-agent",
        "scdaemon",
        "dirmngr",
        "keyboxd",
        "git-credential-",
        "language-server",
        "rust-analyzer",
        "typescript-language-server",
        "pyright",
        "clangd",
        "gopls",
        "modelcontextprotocol",
        "mcp_entry",
        "sidecars/",
        " mcp ",
        "-mcp",
        "_mcp",
        "/mcp",
        "engram mcp",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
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

        fn proc_pidfdinfo(
            pid: libc::c_int,
            fd: libc::c_int,
            flavor: libc::c_int,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;

        fn proc_listchildpids(
            ppid: libc::c_int,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ProcFdInfo {
        fd: i32,
        kind: u32,
    }

    #[repr(C)]
    struct VnodeFdInfo {
        _file: [u64; 3],
        vnode: VnodeInfoPath,
    }

    /// Paths of the regular files and folders `pid` holds open.
    pub fn open_files(pid: i32) -> Vec<PathBuf> {
        const PROC_PIDLISTFDS: libc::c_int = 1;
        const PROC_PIDFDVNODEPATHINFO: libc::c_int = 2;
        const PROX_FDTYPE_VNODE: u32 = 1;
        let mut fds = vec![ProcFdInfo { fd: 0, kind: 0 }; 1024];
        let bytes = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast::<libc::c_void>(),
                std::mem::size_of_val(fds.as_slice()) as libc::c_int,
            )
        };
        fds.truncate(bytes.max(0) as usize / std::mem::size_of::<ProcFdInfo>());
        fds.iter()
            .filter(|f| f.kind == PROX_FDTYPE_VNODE)
            .filter_map(|f| {
                let mut info: VnodeFdInfo = unsafe { std::mem::zeroed() };
                let size = std::mem::size_of::<VnodeFdInfo>() as libc::c_int;
                let got = unsafe {
                    proc_pidfdinfo(
                        pid,
                        f.fd,
                        PROC_PIDFDVNODEPATHINFO,
                        (&mut info as *mut VnodeFdInfo).cast::<libc::c_void>(),
                        size,
                    )
                };
                if got < size {
                    return None;
                }
                let path = unsafe { CStr::from_ptr(info.vnode.vip_path.as_ptr()) };
                Some(PathBuf::from(path.to_string_lossy().as_ref()))
            })
            .collect()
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

    pub(super) fn child_pids(ppid: i32) -> Vec<i32> {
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
                    if let Some(base) = PathBuf::from(&path).file_name().and_then(|n| n.to_str()) {
                        primary_name = base.to_string();
                    }
                }
                cmd_parts.push(path);
            }
            if let Some(args) = pid_procargs(pid) {
                cmd_parts.push(args);
            }
        }

        // Count distinct background process groups (`pgid != fg && pgid != shell`) excluding
        // long-lived helper/MCP/fsmonitor daemons. Foreground MCP servers share `fg`'s PGID and
        // are naturally ignored without false positives.
        let mut bg_pgids: HashSet<i32> = HashSet::new();
        let mut infra_pgids: HashSet<i32> = HashSet::new();
        for &pid in &seen {
            if pid <= 0 || pid == fg || pid == shell {
                continue;
            }
            let pgid = unsafe { libc::getpgid(pid) };
            if pgid <= 0 || pgid == fg || pgid == shell {
                continue;
            }
            let mut full = pid_path(pid).unwrap_or_default();
            if let Some(args) = pid_procargs(pid) {
                if !full.is_empty() {
                    full.push(' ');
                }
                full.push_str(&args);
            }
            if super::is_background_infra_process(&full) {
                infra_pgids.insert(pgid);
            } else {
                bg_pgids.insert(pgid);
            }
        }
        bg_pgids.retain(|g| !infra_pgids.contains(g));
        let background_processes = bg_pgids.len().min(u16::MAX as usize) as u16;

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
                command_line: cmd_parts.join(" | "),
                process_name: primary_name,
                cwd,
                background_processes,
            },
            usage,
        )
    }
}

#[cfg(target_os = "linux")]
mod linux_proc {
    use super::{LiveProcessInfo, ResourceUsage};
    use std::collections::HashSet;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    fn clk_tck() -> u64 {
        static TCK: OnceLock<u64> = OnceLock::new();
        *TCK.get_or_init(|| {
            let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
            if v > 0 { v as u64 } else { 100 }
        })
    }

    fn page_size() -> u64 {
        static PS: OnceLock<u64> = OnceLock::new();
        *PS.get_or_init(|| {
            let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            if v > 0 { v as u64 } else { 4096 }
        })
    }

    pub fn open_files(pid: i32) -> Vec<PathBuf> {
        fs::read_dir(format!("/proc/{pid}/fd"))
            .map(|fds| {
                fds.flatten()
                    .filter_map(|fd| fs::read_link(fd.path()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn sample_pid(pid: i32) -> ResourceUsage {
        if pid <= 0 {
            return ResourceUsage::default();
        }
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return ResourceUsage::default();
        };
        // Field 2 is `(comm)` which may contain spaces or parentheses; parse after last `)`.
        let Some(rparen) = stat.rfind(')') else {
            return ResourceUsage::default();
        };
        let fields: Vec<&str> = stat[rparen + 1..].split_whitespace().collect();
        // After `)`, index 0 is state (field 3), so utime (field 14) = 11, stime (field 15) = 12, rss (field 24) = 21.
        let utime: u64 = fields.get(11).and_then(|s| s.parse().ok()).unwrap_or(0);
        let stime: u64 = fields.get(12).and_then(|s| s.parse().ok()).unwrap_or(0);
        let rss_pages: u64 = fields.get(21).and_then(|s| s.parse().ok()).unwrap_or(0);
        let ticks = utime.saturating_add(stime);
        let cpu_time_ns = ((ticks as u128) * 1_000_000_000u128 / (clk_tck() as u128)) as u64;
        ResourceUsage {
            rss_bytes: rss_pages.saturating_mul(page_size()),
            cpu_time_ns,
        }
    }

    pub(super) fn child_pids(pid: i32) -> Vec<i32> {
        let mut out = Vec::new();
        let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
            return out;
        };
        for entry in tasks.flatten() {
            let children_path = entry.path().join("children");
            if let Ok(raw) = fs::read_to_string(children_path) {
                for tok in raw.split_whitespace() {
                    if let Ok(cpid) = tok.parse::<i32>() {
                        if cpid > 0 && !out.contains(&cpid) {
                            out.push(cpid);
                        }
                    }
                }
            }
        }
        out
    }

    fn pid_cmdline(pid: i32) -> Option<String> {
        let raw = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let parts: Vec<String> = raw
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        if parts.is_empty() {
            fs::read_to_string(format!("/proc/{pid}/comm"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            Some(parts.join(" "))
        }
    }

    fn pid_name(pid: i32) -> Option<String> {
        fs::read_to_string(format!("/proc/{pid}/comm"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn pid_cwd(pid: i32) -> Option<PathBuf> {
        fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }

    fn collect_tree(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> Vec<i32> {
        let mut seen: HashSet<i32> = HashSet::with_capacity(12);
        let mut queue: Vec<(i32, u8)> = Vec::with_capacity(12);
        if let Some(fg) = fg_pgid.filter(|&p| p > 0) {
            if seen.insert(fg) {
                queue.push((fg, 0));
            }
        }
        if let Some(sh) = shell_pid.filter(|&p| p > 0) {
            let p = sh as i32;
            if seen.insert(p) {
                queue.push((p, 0));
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
        queue.into_iter().map(|(p, _)| p).collect()
    }

    pub fn sample_tree(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> ResourceUsage {
        let mut total = ResourceUsage::default();
        for pid in collect_tree(fg_pgid, shell_pid) {
            let u = sample_pid(pid);
            total.rss_bytes = total.rss_bytes.saturating_add(u.rss_bytes);
            total.cpu_time_ns = total.cpu_time_ns.saturating_add(u.cpu_time_ns);
        }
        total
    }

    pub fn inspect_and_sample(
        fg_pgid: Option<i32>,
        shell_pid: Option<u32>,
        sample_resources: bool,
    ) -> (LiveProcessInfo, Option<ResourceUsage>) {
        let shell = shell_pid.map(|p| p as i32).unwrap_or(0);
        let fg = fg_pgid.filter(|&p| p > 0).unwrap_or(shell);
        let pids = collect_tree(fg_pgid, shell_pid);
        let mut cmdlines = Vec::new();
        let mut primary_name = String::new();
        let mut cwd = None;
        let mut total = ResourceUsage::default();
        let mut bg_pgids: HashSet<i32> = HashSet::new();
        let mut infra_pgids: HashSet<i32> = HashSet::new();

        for (i, &pid) in pids.iter().enumerate() {
            if sample_resources {
                let u = sample_pid(pid);
                total.rss_bytes = total.rss_bytes.saturating_add(u.rss_bytes);
                total.cpu_time_ns = total.cpu_time_ns.saturating_add(u.cpu_time_ns);
            }
            if i == 0 || primary_name.is_empty() {
                if let Some(n) = pid_name(pid) {
                    primary_name = n;
                }
            }
            if cwd.is_none() {
                cwd = pid_cwd(pid);
            }
            let cl_opt = pid_cmdline(pid);
            if pid > 0 && pid != fg && pid != shell {
                let pgid = unsafe { libc::getpgid(pid) };
                if pgid > 0 && pgid != fg && pgid != shell {
                    let text = cl_opt.as_deref().unwrap_or("");
                    if super::is_background_infra_process(text) {
                        infra_pgids.insert(pgid);
                    } else {
                        bg_pgids.insert(pgid);
                    }
                }
            }
            if let Some(cl) = cl_opt {
                cmdlines.push(cl);
            }
        }
        bg_pgids.retain(|g| !infra_pgids.contains(g));

        (
            LiveProcessInfo {
                command_line: cmdlines.join(" | "),
                process_name: primary_name,
                cwd,
                background_processes: bg_pgids.len().min(u16::MAX as usize) as u16,
            },
            if sample_resources { Some(total) } else { None },
        )
    }

    pub fn inspect(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> LiveProcessInfo {
        inspect_and_sample(fg_pgid, shell_pid, false).0
    }

    pub fn sample_temp_c() -> Option<f32> {
        let entries = fs::read_dir("/sys/class/thermal").ok()?;
        let mut preferred_sum = 0.0f64;
        let mut preferred_cnt = 0u32;
        let mut fallback_sum = 0.0f64;
        let mut fallback_cnt = 0u32;

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("thermal_zone") {
                continue;
            }
            let dir = entry.path();
            let Ok(temp_raw) = fs::read_to_string(dir.join("temp")) else {
                continue;
            };
            let Ok(milli_c) = temp_raw.trim().parse::<f64>() else {
                continue;
            };
            let temp_c = if milli_c > 1000.0 {
                milli_c / 1000.0
            } else {
                milli_c
            };
            if !(10.0..=120.0).contains(&temp_c) {
                continue;
            }
            let zone_type = fs::read_to_string(dir.join("type"))
                .unwrap_or_default()
                .to_ascii_lowercase();
            if zone_type.contains("x86_pkg")
                || zone_type.contains("cpu")
                || zone_type.contains("coretemp")
                || zone_type.contains("k10temp")
                || zone_type.contains("soc")
            {
                preferred_sum += temp_c;
                preferred_cnt += 1;
            } else {
                fallback_sum += temp_c;
                fallback_cnt += 1;
            }
        }

        if preferred_cnt > 0 {
            Some((preferred_sum / preferred_cnt as f64) as f32)
        } else if fallback_cnt > 0 {
            Some((fallback_sum / fallback_cnt as f64) as f32)
        } else {
            None
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_proc {
    use super::{LiveProcessInfo, ResourceUsage};
    use std::collections::{HashMap, HashSet};
    use std::mem;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    fn filetime_to_ns(ft: FILETIME) -> u64 {
        let intervals = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
        intervals.saturating_mul(100)
    }

    pub fn sample_pid(pid: i32) -> ResourceUsage {
        if pid <= 0 {
            return ResourceUsage::default();
        }
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return ResourceUsage::default();
            }
            let mut mem_counters: PROCESS_MEMORY_COUNTERS = mem::zeroed();
            mem_counters.cb = mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let rss_bytes =
                if K32GetProcessMemoryInfo(handle, &mut mem_counters, mem_counters.cb) != 0 {
                    mem_counters.WorkingSetSize as u64
                } else {
                    0
                };

            let mut create_t: FILETIME = mem::zeroed();
            let mut exit_t: FILETIME = mem::zeroed();
            let mut kernel_t: FILETIME = mem::zeroed();
            let mut user_t: FILETIME = mem::zeroed();
            let cpu_time_ns = if GetProcessTimes(
                handle,
                &mut create_t,
                &mut exit_t,
                &mut kernel_t,
                &mut user_t,
            ) != 0
            {
                filetime_to_ns(kernel_t).saturating_add(filetime_to_ns(user_t))
            } else {
                0
            };

            CloseHandle(handle);
            ResourceUsage {
                rss_bytes,
                cpu_time_ns,
            }
        }
    }

    fn pid_image_path(pid: u32) -> Option<String> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0;
            CloseHandle(handle);
            if ok && len > 0 {
                Some(String::from_utf16_lossy(&buf[..len as usize]))
            } else {
                None
            }
        }
    }

    fn snapshot_process_tree(root_pid: u32) -> Vec<(u32, String)> {
        let mut children_by_parent: HashMap<u32, Vec<(u32, String)>> = HashMap::new();
        let mut root_name = String::new();

        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap == INVALID_HANDLE_VALUE {
                return vec![(root_pid, String::new())];
            }
            let mut entry: PROCESSENTRY32W = mem::zeroed();
            entry.dwSize = mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let nul = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe = String::from_utf16_lossy(&entry.szExeFile[..nul]);
                    if entry.th32ProcessID == root_pid {
                        root_name = exe.clone();
                    }
                    children_by_parent
                        .entry(entry.th32ParentProcessID)
                        .or_default()
                        .push((entry.th32ProcessID, exe));
                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }

        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = Vec::new();
        seen.insert(root_pid);
        queue.push((root_pid, root_name, 0u8));

        let mut idx = 0;
        while idx < queue.len() && out.len() < 48 {
            let (pid, name, depth) = queue[idx].clone();
            idx += 1;
            out.push((pid, name));
            if depth < 3 {
                if let Some(kids) = children_by_parent.get(&pid) {
                    for (kpid, kname) in kids {
                        if seen.insert(*kpid) {
                            queue.push((*kpid, kname.clone(), depth + 1));
                        }
                    }
                }
            }
        }
        out
    }

    pub fn sample_tree(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> ResourceUsage {
        let root = shell_pid
            .or_else(|| fg_pgid.filter(|&p| p > 0).map(|p| p as u32))
            .unwrap_or(0);
        if root == 0 {
            return ResourceUsage::default();
        }
        let mut total = ResourceUsage::default();
        for (pid, _) in snapshot_process_tree(root) {
            let u = sample_pid(pid as i32);
            total.rss_bytes = total.rss_bytes.saturating_add(u.rss_bytes);
            total.cpu_time_ns = total.cpu_time_ns.saturating_add(u.cpu_time_ns);
        }
        total
    }

    pub fn inspect_and_sample(
        fg_pgid: Option<i32>,
        shell_pid: Option<u32>,
        sample_resources: bool,
    ) -> (LiveProcessInfo, Option<ResourceUsage>) {
        let root = shell_pid
            .or_else(|| fg_pgid.filter(|&p| p > 0).map(|p| p as u32))
            .unwrap_or(0);
        if root == 0 {
            return (
                LiveProcessInfo::default(),
                if sample_resources {
                    Some(ResourceUsage::default())
                } else {
                    None
                },
            );
        }
        let procs = snapshot_process_tree(root);
        let mut total = ResourceUsage::default();
        let mut names = Vec::new();
        let mut fg_name = String::new();

        for (pid, exe_name) in &procs {
            if sample_resources {
                let u = sample_pid(*pid as i32);
                total.rss_bytes = total.rss_bytes.saturating_add(u.rss_bytes);
                total.cpu_time_ns = total.cpu_time_ns.saturating_add(u.cpu_time_ns);
            }
            let clean = exe_name
                .strip_suffix(".exe")
                .or_else(|| exe_name.strip_suffix(".EXE"))
                .unwrap_or(exe_name)
                .to_string();
            if !clean.is_empty() {
                fg_name = clean.clone();
            }
            if let Some(full) = pid_image_path(*pid) {
                names.push(full);
            } else if !exe_name.is_empty() {
                names.push(exe_name.clone());
            }
        }

        (
            LiveProcessInfo {
                command_line: names.join(" | "),
                process_name: fg_name,
                cwd: None,
                background_processes: 0,
            },
            if sample_resources { Some(total) } else { None },
        )
    }

    pub fn inspect(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> LiveProcessInfo {
        inspect_and_sample(fg_pgid, shell_pid, false).0
    }
}

/// Files `pid` holds open; empty where the system cannot tell.
pub fn open_files(pid: i32) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    return macos_proc::open_files(pid);
    #[cfg(target_os = "linux")]
    return linux_proc::open_files(pid);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        Vec::new()
    }
}

/// Returns descendant PIDs running inside a pane (excluding the pane's shell itself),
/// ordered children-first for clean termination.
pub fn collect_descendant_pids(fg_pgid: Option<i32>, shell_pid: Option<u32>) -> Vec<i32> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::collections::HashSet;

        #[cfg(target_os = "macos")]
        let list_children = macos_proc::child_pids;
        #[cfg(target_os = "linux")]
        let list_children = linux_proc::child_pids;

        let shell = shell_pid.map(|p| p as i32).unwrap_or(0);
        let self_pid = std::process::id() as i32;
        let mut seen: HashSet<i32> = HashSet::with_capacity(16);
        let mut queue: Vec<(i32, u8)> = Vec::with_capacity(16);
        let mut out: Vec<i32> = Vec::new();

        if shell > 1 && shell != self_pid && seen.insert(shell) {
            queue.push((shell, 0));
        }
        if let Some(fg) = fg_pgid.filter(|&p| p > 1 && p != self_pid && p != shell)
            && seen.insert(fg)
        {
            queue.push((fg, 1));
            out.push(fg);
        }

        let mut idx = 0;
        while idx < queue.len() && seen.len() < 256 {
            let (pid, depth) = queue[idx];
            idx += 1;
            if depth < 8 {
                for ch in list_children(pid) {
                    if ch > 1 && ch != self_pid && ch != shell && seen.insert(ch) {
                        queue.push((ch, depth + 1));
                        out.push(ch);
                    }
                }
            }
        }
        // Children before parents so terminating leaves prevents parents from respawning them.
        out.reverse();
        out
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (fg_pgid, shell_pid);
        Vec::new()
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
    #[cfg(target_os = "linux")]
    {
        linux_proc::inspect_and_sample(fg_pgid, shell_pid, sample_resources)
    }
    #[cfg(target_os = "windows")]
    {
        windows_proc::inspect_and_sample(fg_pgid, shell_pid, sample_resources)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (
            fg_pgid,
            shell_pid,
            sample_resources,
            CStr::from_bytes_with_nul,
        );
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
    #[cfg(target_os = "linux")]
    {
        linux_proc::inspect(fg_pgid, shell_pid)
    }
    #[cfg(target_os = "windows")]
    {
        windows_proc::inspect(fg_pgid, shell_pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (fg_pgid, shell_pid, CStr::from_bytes_with_nul);
        LiveProcessInfo::default()
    }
}

/// Samples resident memory (RSS) and cumulative CPU time for a single OS PID.
pub fn sample_pid_usage(pid: i32) -> ResourceUsage {
    #[cfg(target_os = "macos")]
    {
        macos_proc::sample_pid(pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux_proc::sample_pid(pid)
    }
    #[cfg(target_os = "windows")]
    {
        windows_proc::sample_pid(pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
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
    #[cfg(target_os = "linux")]
    {
        linux_proc::sample_tree(fg_pgid, shell_pid)
    }
    #[cfg(target_os = "windows")]
    {
        windows_proc::sample_tree(fg_pgid, shell_pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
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

#[cfg(target_os = "macos")]
mod macos_thermal {
    use std::ffi::{c_char, c_int, c_void};
    use std::ptr;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: isize = 3;
    const K_IOHID_EVENT_TYPE_TEMPERATURE: i64 = 15;
    const K_IOHID_EVENT_FIELD_TEMPERATURE_LEVEL: u32 = (15u32) << 16;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFNumberCreate(
            allocator: *const c_void,
            the_type: isize,
            value_ptr: *const c_void,
        ) -> *const c_void;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFArrayGetCount(the_array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOHIDEventSystemClientCreate(allocator: *const c_void) -> *mut c_void;
        fn IOHIDEventSystemClientSetMatching(client: *mut c_void, matching: *const c_void);
        fn IOHIDEventSystemClientCopyServices(client: *mut c_void) -> *const c_void;
        fn IOHIDServiceClientCopyEvent(
            service: *const c_void,
            event_type: i64,
            options: u32,
            timestamp: i64,
        ) -> *const c_void;
        fn IOHIDEventGetFloatValue(event: *const c_void, field: u32) -> f64;
    }

    /// Reads the average Apple Silicon / macOS HID thermal sensor temperature in Celsius without root.
    pub fn sample_temp_c() -> Option<f32> {
        unsafe {
            let k1 = CFStringCreateWithCString(
                ptr::null(),
                c"PrimaryUsagePage".as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            let k2 = CFStringCreateWithCString(
                ptr::null(),
                c"PrimaryUsage".as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            let page_val: c_int = 0xFF00;
            let usage_val: c_int = 5;
            let v1 = CFNumberCreate(
                ptr::null(),
                K_CF_NUMBER_SINT32_TYPE,
                (&page_val as *const c_int).cast(),
            );
            let v2 = CFNumberCreate(
                ptr::null(),
                K_CF_NUMBER_SINT32_TYPE,
                (&usage_val as *const c_int).cast(),
            );
            if k1.is_null() || k2.is_null() || v1.is_null() || v2.is_null() {
                for cf in [k1, k2, v1, v2] {
                    if !cf.is_null() {
                        CFRelease(cf);
                    }
                }
                return None;
            }
            let keys = [k1, k2];
            let vals = [v1, v2];
            let matching = CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                2,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            );
            for cf in [k1, k2, v1, v2] {
                CFRelease(cf);
            }
            if matching.is_null() {
                return None;
            }

            let client = IOHIDEventSystemClientCreate(ptr::null());
            if client.is_null() {
                CFRelease(matching);
                return None;
            }
            IOHIDEventSystemClientSetMatching(client, matching);
            CFRelease(matching);

            let services = IOHIDEventSystemClientCopyServices(client);
            let mut sum = 0.0f64;
            let mut count = 0u32;
            if !services.is_null() {
                let n = CFArrayGetCount(services);
                for i in 0..n {
                    let svc = CFArrayGetValueAtIndex(services, i);
                    if svc.is_null() {
                        continue;
                    }
                    let ev = IOHIDServiceClientCopyEvent(svc, K_IOHID_EVENT_TYPE_TEMPERATURE, 0, 0);
                    if !ev.is_null() {
                        let temp =
                            IOHIDEventGetFloatValue(ev, K_IOHID_EVENT_FIELD_TEMPERATURE_LEVEL);
                        CFRelease(ev);
                        if temp > 10.0 && temp < 120.0 {
                            sum += temp;
                            count += 1;
                        }
                    }
                }
                CFRelease(services);
            }
            CFRelease(client.cast());

            if count > 0 {
                Some((sum / count as f64) as f32)
            } else {
                None
            }
        }
    }
}

/// Samples the host SoC / system temperature in degrees Celsius.
pub fn sample_soc_temperature_c() -> Option<f32> {
    #[cfg(target_os = "macos")]
    {
        macos_thermal::sample_temp_c()
    }
    #[cfg(target_os = "linux")]
    {
        linux_proc::sample_temp_c()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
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

    #[test]
    fn samples_macos_soc_temperature_without_crashing() {
        if let Some(temp) = sample_soc_temperature_c() {
            assert!(
                (10.0..=120.0).contains(&temp),
                "unexpected SoC temperature reading: {temp}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_inspect_delimit_process_segments_with_pipes() {
        let info = inspect_pty_process(None, Some(std::process::id()));
        assert!(
            info.command_line.contains(" | "),
            "expected pipe-delimited process segments, got: {:?}",
            info.command_line
        );
    }

    #[test]
    fn background_infra_filter_excludes_mcp_and_fsmonitor_but_keeps_real_jobs() {
        assert!(is_background_infra_process(
            "/bin/sh -c git fsmonitor--daemon run"
        ));
        assert!(is_background_infra_process(
            "/opt/homebrew/bin/engram mcp --tools=agent"
        ));
        assert!(is_background_infra_process(
            "node sidecars/citations_viewer/dist/mcp_entry.cjs"
        ));
        assert!(is_background_infra_process("npm exec context7-mcp"));
        assert!(is_background_infra_process("caffeinate -i -t 300"));
        assert!(is_background_infra_process("rust-analyzer"));

        assert!(!is_background_infra_process(
            "/bin/zsh -c uv run pytest -p no:warnings"
        ));
        assert!(!is_background_infra_process("cargo test --workspace"));
        assert!(!is_background_infra_process("npm run dev"));
        assert!(!is_background_infra_process("python3 server.py"));
    }
}
