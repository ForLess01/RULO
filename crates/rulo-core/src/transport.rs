//! Cross-platform local IPC stream and listener abstraction.
//!
//! - On Unix (macOS, Linux): backed by `UnixListener` / `UnixStream` + `libc::poll`.
//! - On Windows: backed by loopback `TcpListener` / `TcpStream` (`127.0.0.1:0`) with an
//!   endpoint descriptor file storing `<port>\n<auth_token>` so existing socket-path APIs
//!   and tests work uniformly across all platforms.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};

    pub struct IpcStream(UnixStream);

    impl IpcStream {
        pub fn connect(path: &Path) -> io::Result<Self> {
            UnixStream::connect(path).map(Self)
        }

        pub fn try_clone(&self) -> io::Result<Self> {
            self.0.try_clone().map(Self)
        }

        pub fn set_write_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
            self.0.set_write_timeout(dur)
        }

        pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
            self.0.set_nonblocking(nonblocking)
        }

        /// Closes both directions for every clone of this socket, so a peer blocked
        /// in `read` sees EOF immediately.
        pub fn shutdown(&self) -> io::Result<()> {
            self.0.shutdown(std::net::Shutdown::Both)
        }
    }

    impl From<UnixStream> for IpcStream {
        fn from(stream: UnixStream) -> Self {
            Self(stream)
        }
    }

    impl Read for IpcStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for IpcStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    pub struct IpcListener {
        inner: UnixListener,
    }

    impl IpcListener {
        pub fn bind(path: &Path) -> io::Result<Self> {
            let inner = UnixListener::bind(path)?;
            inner.set_nonblocking(true)?;
            Ok(Self { inner })
        }

        /// Waits until an incoming connection is ready or `timeout_ms` elapses.
        pub fn wait_readable(&self, timeout_ms: i32) -> bool {
            let mut pfd = libc::pollfd {
                fd: self.inner.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&mut pfd, 1, timeout_ms) > 0 }
        }

        pub fn accept(&self) -> io::Result<IpcStream> {
            let (stream, _) = self.inner.accept()?;
            let _ = stream.set_nonblocking(false);
            Ok(IpcStream(stream))
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::collections::hash_map::DefaultHasher;
    use std::fs;
    use std::hash::{Hash, Hasher};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::thread;
    use std::time::SystemTime;

    pub struct IpcStream(TcpStream);

    impl IpcStream {
        pub fn connect(path: &Path) -> io::Result<Self> {
            let raw = fs::read_to_string(path)?;
            let mut lines = raw.lines();
            let port: u16 = lines
                .next()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing IPC port"))?
                .trim()
                .parse()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid IPC port"))?;
            let token_hex = lines
                .next()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing IPC token"))?
                .trim();
            let token_val = u64::from_str_radix(token_hex, 16)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid IPC token"))?;

            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
            let _ = stream.set_nodelay(true);
            stream.write_all(&token_val.to_le_bytes())?;
            stream.flush()?;
            Ok(Self(stream))
        }

        pub fn try_clone(&self) -> io::Result<Self> {
            self.0.try_clone().map(Self)
        }

        pub fn set_write_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
            self.0.set_write_timeout(dur)
        }

        pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
            self.0.set_nonblocking(nonblocking)
        }

        /// Closes both directions for every clone of this socket, so a peer blocked
        /// in `read` sees EOF immediately.
        pub fn shutdown(&self) -> io::Result<()> {
            self.0.shutdown(std::net::Shutdown::Both)
        }
    }

    impl Read for IpcStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for IpcStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    pub struct IpcListener {
        inner: TcpListener,
        token: [u8; 8],
    }

    impl IpcListener {
        pub fn bind(path: &Path) -> io::Result<Self> {
            let inner = TcpListener::bind("127.0.0.1:0")?;
            let port = inner.local_addr()?.port();
            inner.set_nonblocking(true)?;

            let token_val = generate_session_token(port);
            let descriptor = format!("{port}\n{token_val:016x}\n");
            fs::write(path, descriptor)?;

            Ok(Self {
                inner,
                token: token_val.to_le_bytes(),
            })
        }

        pub fn wait_readable(&self, timeout_ms: i32) -> bool {
            // Bounded brief sleep so shutdown flag is observed quickly without busy-spinning.
            let slice = timeout_ms.clamp(1, 50) as u64;
            thread::sleep(Duration::from_millis(slice));
            true
        }

        pub fn accept(&self) -> io::Result<IpcStream> {
            let (mut stream, _) = self.inner.accept()?;
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_nodelay(true);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));

            let mut candidate = [0u8; 8];
            stream.read_exact(&mut candidate)?;
            let mut diff = 0u8;
            for (a, b) in candidate.iter().zip(self.token.iter()) {
                diff |= a ^ b;
            }
            if diff != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "IPC authentication token mismatch",
                ));
            }
            let _ = stream.set_read_timeout(None);
            Ok(IpcStream(stream))
        }
    }

    fn generate_session_token(port: u16) -> u64 {
        let mut h = DefaultHasher::new();
        SystemTime::now().hash(&mut h);
        std::process::id().hash(&mut h);
        port.hash(&mut h);
        let a = h.finish();
        let mut h2 = DefaultHasher::new();
        a.hash(&mut h2);
        std::thread::current().id().hash(&mut h2);
        a ^ h2.finish().rotate_left(17)
    }
}

pub use imp::{IpcListener, IpcStream};
