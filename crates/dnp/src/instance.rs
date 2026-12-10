//! One dnp window per display: a second `dnp FILE…` hands its files to the
//! running dnp, which opens them as tabs and comes to the front.
//!
//! The running dnp listens on a Unix socket in `$XDG_RUNTIME_DIR` (private to
//! the user) named after the display, so a dnp on another screen or desktop
//! session is not used. A request is `dnp1\0` followed by absolute paths,
//! each ending in `\0`; the answer `ok` means the files were taken.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use eframe::egui;

const MAGIC: &[u8] = b"dnp1\0";
const ACK: &[u8] = b"ok";
/// How long a new dnp waits for the running one before opening its own
/// window (a hung dnp must not swallow the files).
const TIMEOUT: Duration = Duration::from_secs(3);
/// Upper bound on a request, against garbage on the socket.
const MAX_REQUEST: u64 = 1 << 20;

/// The socket for this user and display, or `None` without a display.
pub fn socket_path() -> Option<PathBuf> {
    let display = std::env::var("WAYLAND_DISPLAY")
        .map(|d| format!("wayland-{d}"))
        .or_else(|_| std::env::var("DISPLAY").map(|d| format!("x11-{d}")))
        .ok()?;
    let name: String = display
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(runtime_dir()?.join(format!("dnp-{name}.sock")))
}

fn runtime_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
        && d.is_absolute()
    {
        return Some(d);
    }
    // No runtime dir: a folder only this user can use.
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let dir = std::env::temp_dir().join(format!("dnp-{uid}"));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
    let m = std::fs::symlink_metadata(&dir).ok()?;
    (m.is_dir() && m.uid() == uid && m.permissions().mode() & 0o077 == 0).then_some(dir)
}

/// Gives `files` to a running dnp. Returns true if it took them (this
/// process should then exit), false if none runs or it did not answer.
pub fn hand_over(socket: &Path, files: &[PathBuf]) -> bool {
    let Ok(mut s) = UnixStream::connect(socket) else {
        return false;
    };
    let mut msg = MAGIC.to_vec();
    for f in files {
        let f = std::path::absolute(f).unwrap_or_else(|_| f.clone());
        msg.extend_from_slice(f.as_os_str().as_bytes());
        msg.push(0);
    }
    let _ = s.set_write_timeout(Some(TIMEOUT));
    let _ = s.set_read_timeout(Some(TIMEOUT));
    if s.write_all(&msg).is_err() || s.shutdown(std::net::Shutdown::Write).is_err() {
        return false;
    }
    let mut ack = [0; 2];
    s.read_exact(&mut ack).is_ok() && ack == ACK
}

/// Receives files from dnp processes started later.
pub struct Listener {
    requests: mpsc::Receiver<Vec<PathBuf>>,
    socket: PathBuf,
    /// Off: requests are declined, so each dnp opens its own window.
    accept: Arc<AtomicBool>,
}

impl Listener {
    /// Listens on `socket` unless another dnp already does. `ctx` is
    /// repainted when files arrive.
    pub fn start(socket: PathBuf, ctx: egui::Context) -> Option<Self> {
        if socket.exists() {
            if UnixStream::connect(&socket).is_ok() {
                return None; // another dnp answers there
            }
            let _ = std::fs::remove_file(&socket); // left by a crash
        }
        let listener = UnixListener::bind(&socket).ok()?;
        let (tx, requests) = mpsc::channel();
        let accept = Arc::new(AtomicBool::new(true));
        let accepting = accept.clone();
        std::thread::Builder::new()
            .name("dnp-instance".into())
            .spawn(move || {
                for conn in listener.incoming().flatten() {
                    if let Some(files) = serve(conn, accepting.load(Ordering::Relaxed)) {
                        if tx.send(files).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                }
            })
            .ok()?;
        Some(Self {
            requests,
            socket,
            accept,
        })
    }

    /// Whether to take files from new dnp processes (one window) or let
    /// them open their own.
    pub fn set_accepting(&self, on: bool) {
        self.accept.store(on, Ordering::Relaxed);
    }

    /// Requests received since the last call; an empty one only asks to
    /// bring the window to the front.
    pub fn take(&self) -> Vec<Vec<PathBuf>> {
        self.requests.try_iter().collect()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn serve(mut conn: UnixStream, accept: bool) -> Option<Vec<PathBuf>> {
    let _ = conn.set_read_timeout(Some(TIMEOUT));
    let _ = conn.set_write_timeout(Some(TIMEOUT));
    let mut buf = Vec::new();
    (&mut conn).take(MAX_REQUEST).read_to_end(&mut buf).ok()?;
    let files = parse(&buf)?;
    if !accept {
        return None; // closing without "ok" declines
    }
    conn.write_all(ACK).ok()?;
    Some(files)
}

fn parse(buf: &[u8]) -> Option<Vec<PathBuf>> {
    let rest = buf.strip_prefix(MAGIC)?;
    if !rest.is_empty() && !rest.ends_with(&[0]) {
        return None; // cut short
    }
    Some(
        rest.split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| PathBuf::from(OsString::from_vec(p.to_vec())))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_parse() {
        assert_eq!(parse(b"dnp1\0"), Some(vec![]));
        assert_eq!(
            parse(b"dnp1\0/a b\0/c\nd\0"),
            Some(vec![PathBuf::from("/a b"), PathBuf::from("/c\nd")])
        );
        assert_eq!(parse(b"dnp1\0/cut"), None);
        assert_eq!(parse(b"hello"), None);
    }

    #[test]
    fn files_reach_the_running_dnp() {
        let dir = std::env::temp_dir().join(format!("dnp-instance-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("test.sock");
        // Nobody listens yet.
        assert!(!hand_over(&socket, &[PathBuf::from("/x")]));
        let ctx = egui::Context::default();
        let first = Listener::start(socket.clone(), ctx.clone()).unwrap();
        // A second listener on the same socket stands back.
        assert!(Listener::start(socket.clone(), ctx).is_none());
        assert!(hand_over(
            &socket,
            &[PathBuf::from("/tmp/one"), PathBuf::from("rel")]
        ));
        assert!(hand_over(&socket, &[]));
        std::thread::sleep(Duration::from_millis(100));
        let got = first.take();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0][0], PathBuf::from("/tmp/one"));
        assert!(got[0][1].is_absolute() && got[0][1].ends_with("rel"));
        assert!(got[1].is_empty());
        // With more windows allowed, the new dnp is told to open its own.
        first.set_accepting(false);
        assert!(!hand_over(&socket, &[PathBuf::from("/tmp/two")]));
        std::thread::sleep(Duration::from_millis(100));
        assert!(first.take().is_empty());
        drop(first);
        assert!(!socket.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
