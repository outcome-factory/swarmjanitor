//! The engine's API socket (`api.sock` in the settings folder, mode 0600): bind, wait without polling, accept, close.
//! Every call that makes or removes the socket file lives here, in `sys`, so the scan of `tests/no_harm.rs` sees no
//! other source file name one. The wait is one `poll` call: the loop sleeps in the kernel until a client comes or the
//! watch ends, so an idle socket costs no processor time.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[cfg(target_os = "macos")]
type NFds = std::ffi::c_uint;
#[cfg(not(target_os = "macos"))]
type NFds = std::ffi::c_ulong;

extern "C" {
    fn poll(fds: *mut PollFd, n: NFds, timeout: i32) -> i32;
}

const POLLIN: i16 = 1;

/// A listening socket this engine made.
pub struct Sock {
    listener: UnixListener,
    path: PathBuf,
    ino: u64,
}

/// Opens the socket at `path`. A file of a dead engine goes first; a file somebody still answers on stays, and the
/// call fails with `AddrInUse`, so the other engine's socket is never taken.
pub fn bind(path: &Path) -> std::io::Result<Sock> {
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(std::io::ErrorKind::AddrInUse.into());
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let ino = std::fs::metadata(path)?.ino();
    Ok(Sock {
        listener,
        path: path.to_path_buf(),
        ino,
    })
}

/// Opens the socket at `path` over whatever file is there, as the stand-in does (it is no engine and holds no lease).
pub fn bind_over(path: &Path) -> std::io::Result<Sock> {
    let _ = std::fs::remove_file(path);
    bind(path)
}

impl Sock {
    /// Whether the file at the path is still this socket (another engine may have replaced it).
    pub fn ours(&self) -> bool {
        std::fs::symlink_metadata(&self.path).is_ok_and(|m| m.ino() == self.ino)
    }

    /// Waits up to `ms` for a client; true when one waits to be accepted.
    pub fn wait(&self, ms: i32) -> bool {
        let mut fd = PollFd {
            fd: self.listener.as_raw_fd(),
            events: POLLIN,
            revents: 0,
        };
        // SAFETY: `fd` is one valid PollFd on this stack and the count says one.
        let n = unsafe { poll(&mut fd, 1, ms) };
        n > 0 && fd.revents & POLLIN != 0
    }

    /// The next waiting client, if any.
    pub fn accept(&self) -> Option<UnixStream> {
        let (s, _) = self.listener.accept().ok()?;
        s.set_nonblocking(false).ok()?;
        Some(s)
    }

    /// Closes the socket and removes its file when it is still this socket's.
    pub fn close(self) {
        if self.ours() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn a_client_is_seen_and_the_file_is_private_and_a_live_socket_is_not_taken() {
        let dir = std::env::temp_dir().join(format!("sj-sock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("api.sock");
        let sock = bind(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(!sock.wait(10));
        assert!(bind(&path).is_err());
        // The probe of that second bind is a client that came and went: it waits to be accepted and sends nothing.
        assert!(sock.wait(1000));
        drop(sock.accept().unwrap());
        let mut c = UnixStream::connect(&path).unwrap();
        c.write_all(b"hi").unwrap();
        assert!(sock.wait(1000));
        let mut s = sock.accept().unwrap();
        let mut buf = [0u8; 2];
        s.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"hi");
        assert!(sock.ours());
        sock.close();
        assert!(!path.exists());
        // A file nobody answers on is a dead engine's: it is replaced.
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        bind(&path).unwrap().close();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
