//! Raw mode, terminal size, event-driven `poll` wakeup pipe, and `SIGWINCH` handling (Unix only).

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

/// Global non-blocking write-end fd notified by signal handlers (or `-1` when inactive).
static WINCH_PIPE_FD: AtomicI32 = AtomicI32::new(-1);
/// Set when `SIGTERM` or `SIGHUP` arrives so the mirror loop restores raw mode and exits cleanly.
static TERMINATE_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_sigwinch(_sig: libc::c_int) {
    let fd = WINCH_PIPE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let b: u8 = b'W';
        unsafe {
            let _ = libc::write(fd, (&b as *const u8).cast(), 1);
        }
    }
}

extern "C" fn handle_terminate(_sig: libc::c_int) {
    TERMINATE_REQUESTED.store(true, Ordering::Release);
    let fd = WINCH_PIPE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let b: u8 = b'T';
        unsafe {
            let _ = libc::write(fd, (&b as *const u8).cast(), 1);
        }
    }
}

pub fn terminate_requested() -> bool {
    TERMINATE_REQUESTED.load(Ordering::Acquire)
}

pub const CTRL_C: u8 = 3;

/// Changes how stdin reads; the original settings come back on drop.
pub struct RawMode {
    original: libc::termios,
}

impl RawMode {
    pub fn enable() -> io::Result<Self> {
        // SAFETY: `cfmakeraw` only edits the struct it receives.
        Self::with(|t| unsafe { libc::cfmakeraw(t) })
    }

    /// Reads lines as usual, without showing what is typed. `Ctrl+C` ends the line, as its last
    /// byte, instead of killing the process: the terminal would be left without echo.
    pub fn hidden_input() -> io::Result<Self> {
        Self::with(|t| {
            t.c_lflag &= !(libc::ECHO | libc::ISIG);
            t.c_cc[libc::VEOL] = CTRL_C;
        })
    }

    fn with(change: impl FnOnce(&mut libc::termios)) -> io::Result<Self> {
        // SAFETY: `termios` is plain data; tcgetattr fully initializes it on success.
        let mut original: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut original) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw = original;
        change(&mut raw);
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { original })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.original) };
    }
}

/// Self-pipe used to wake `poll()` immediately when a daemon frame arrives or `SIGWINCH` fires.
pub struct WakePipe {
    read_fd: libc::c_int,
    write_fd: libc::c_int,
}

impl WakePipe {
    pub fn new() -> io::Result<Arc<Self>> {
        let mut fds = [-1i32; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in fds {
            set_nonblocking_cloexec(fd);
        }
        Ok(Arc::new(Self {
            read_fd: fds[0],
            write_fd: fds[1],
        }))
    }

    /// Wakes `poll()` immediately (non-blocking, safe to call from any thread).
    pub fn notify(&self) {
        let b: u8 = 1;
        unsafe {
            let _ = libc::write(self.write_fd, (&b as *const u8).cast(), 1);
        }
    }

    /// Drains any queued wakeup bytes from the pipe.
    pub fn drain(&self) {
        let mut scratch = [0u8; 64];
        loop {
            let n = unsafe { libc::read(self.read_fd, scratch.as_mut_ptr().cast(), scratch.len()) };
            if n <= 0 {
                break;
            }
        }
    }

    pub fn read_fd(&self) -> libc::c_int {
        self.read_fd
    }

    /// Installs `SIGWINCH` (resize) plus `SIGTERM`/`SIGHUP` (clean teardown) -> `self.write_fd`
    /// so resizes and disconnects wake `poll()` immediately and restore the outer terminal.
    pub fn install_signals(&self) -> SignalGuard {
        TERMINATE_REQUESTED.store(false, Ordering::Release);
        WINCH_PIPE_FD.store(self.write_fd, Ordering::Release);
        let install = |sig: libc::c_int, handler: extern "C" fn(libc::c_int), restart: bool| {
            let mut sa: libc::sigaction = unsafe { std::mem::zeroed() };
            sa.sa_sigaction = handler as *const () as usize;
            sa.sa_flags = if restart { libc::SA_RESTART } else { 0 };
            unsafe {
                libc::sigemptyset(&mut sa.sa_mask);
                libc::sigaction(sig, &sa, std::ptr::null_mut());
            }
        };
        install(libc::SIGWINCH, handle_sigwinch, true);
        // Do not set SA_RESTART on SIGTERM/SIGHUP so a blocked stdout write on a stalled SSH
        // session returns EINTR instead of hanging forever until SIGKILL.
        install(libc::SIGTERM, handle_terminate, false);
        install(libc::SIGHUP, handle_terminate, false);
        SignalGuard
    }
}

impl Drop for WakePipe {
    fn drop(&mut self) {
        let _ =
            WINCH_PIPE_FD.compare_exchange(self.write_fd, -1, Ordering::AcqRel, Ordering::Relaxed);
        unsafe {
            libc::close(self.read_fd);
            libc::close(self.write_fd);
        }
    }
}

pub struct SignalGuard;

impl Drop for SignalGuard {
    fn drop(&mut self) {
        WINCH_PIPE_FD.store(-1, Ordering::Release);
        unsafe {
            libc::signal(libc::SIGWINCH, libc::SIG_DFL);
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
        }
    }
}

fn set_nonblocking_cloexec(fd: libc::c_int) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        let fd_flags = libc::fcntl(fd, libc::F_GETFD);
        if fd_flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC);
        }
    }
}

pub fn is_terminal() -> bool {
    unsafe { libc::isatty(libc::STDIN_FILENO) == 1 && libc::isatty(libc::STDOUT_FILENO) == 1 }
}

/// Columns and rows of the terminal on stdout.
pub fn size() -> Option<(usize, usize)> {
    // SAFETY: TIOCGWINSZ only writes into the provided `winsize`.
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0;
    (ok && ws.ws_col > 0 && ws.ws_row > 0).then_some((ws.ws_col as usize, ws.ws_row as usize))
}

/// Waits until stdin is readable, the wakeup pipe is signaled (daemon state or SIGWINCH), or
/// `timeout_ms` elapses (`-1` blocks indefinitely). Returns `true` when stdin is ready to read.
pub fn poll_events(wake: &WakePipe, timeout_ms: i32) -> io::Result<bool> {
    let mut fds = [
        libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake.read_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
    if n < 0 {
        let err = io::Error::last_os_error();
        return if err.kind() == io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(err)
        };
    }
    let stdin = (fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0;
    let wake_hit = (fds[1].revents & libc::POLLIN) != 0;
    if wake_hit {
        wake.drain();
    }
    Ok(stdin)
}

/// Reads what is available on stdin; `Ok(0)` means the terminal went away.
pub fn read_stdin(buf: &mut [u8]) -> io::Result<usize> {
    loop {
        let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len()) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let err = io::Error::last_os_error();
        match err.kind() {
            io::ErrorKind::Interrupted => {
                if terminate_requested() {
                    return Ok(0);
                }
                continue;
            }
            io::ErrorKind::WouldBlock => return Ok(0),
            // Linux PTYs often report EIO after the peer hangs up.
            _ if err.raw_os_error() == Some(libc::EIO) => return Ok(0),
            _ => return Err(err),
        }
    }
}
