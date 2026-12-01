use std::ffi::CStr;
use std::path::PathBuf;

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
    use super::LiveProcessInfo;
    use std::ffi::CStr;
    use std::path::PathBuf;

    const PROC_PIDVNODEPATHINFO: libc::c_int = 9;
    const PROC_PIDPATHINFO_MAXSIZE: usize = 4096;
    const MAXPATHLEN: usize = 1024;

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
        let mut buf = vec![0u8; PROC_PIDPATHINFO_MAXSIZE];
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
        let shell = shell_pid.map(|p| p as i32).unwrap_or(0);
        let fg = fg_pgid.filter(|&p| p > 0).unwrap_or(shell);

        let mut candidate_pids = Vec::new();
        if fg > 0 {
            candidate_pids.push(fg);
            for child in child_pids(fg) {
                candidate_pids.push(child);
                for grand in child_pids(child) {
                    candidate_pids.push(grand);
                }
            }
        }
        if shell > 0 && shell != fg {
            for child in child_pids(shell) {
                if !candidate_pids.contains(&child) {
                    candidate_pids.push(child);
                }
            }
            candidate_pids.push(shell);
        }

        let mut cmd_parts = Vec::new();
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

        LiveProcessInfo {
            command_line: cmd_parts.join(" "),
            process_name: primary_name,
            cwd,
        }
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

#[allow(dead_code)]
fn _keep_cstr(_: Option<&CStr>) {}
