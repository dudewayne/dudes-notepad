//! One dnp window per display: a second `dnp FILE…` hands its files to the
//! running dnp, which opens them as tabs and comes to the front.
//!
//! The running dnp listens on a Unix socket in `$XDG_RUNTIME_DIR` (private to
//! the user) named after the display, so a dnp on another screen or desktop
//! session is not used. A request is `dnp2\0` followed by fields, each a
//! tag byte, a little-endian `u32` length and the bytes: `f` a file's
//! absolute path, `s` text from standard input, `n` / `c` the line and
//! column, `l` the language. (`dnp1\0` and `\0`-terminated paths, from
//! older versions, is understood too.) The answer `ok` means it was taken.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use eframe::egui;

use crate::cli::OpenRequest;

const MAGIC: &[u8] = b"dnp2\0";
const MAGIC_V1: &[u8] = b"dnp1\0";
const ACK: &[u8] = b"ok";
/// How long a new dnp waits for the running one before opening its own
/// window (a hung dnp must not swallow the files).
const TIMEOUT: Duration = Duration::from_secs(3);
/// Upper bound on a request (text from standard input included), against
/// garbage on the socket. Larger requests open their own window.
pub const MAX_REQUEST: u64 = 64 << 20;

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

/// Gives `req` to a running dnp. Returns true if it took it (this process
/// should then exit), false if none runs, it declined or did not answer.
pub fn hand_over(socket: &Path, req: &OpenRequest) -> bool {
    let msg = encode(req);
    if msg.len() as u64 > MAX_REQUEST {
        return false;
    }
    let Ok(mut s) = UnixStream::connect(socket) else {
        return false;
    };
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
    requests: mpsc::Receiver<OpenRequest>,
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
    pub fn take(&self) -> Vec<OpenRequest> {
        self.requests.try_iter().collect()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn serve(mut conn: UnixStream, accept: bool) -> Option<OpenRequest> {
    let _ = conn.set_write_timeout(Some(TIMEOUT));
    let buf = read_all(&mut conn, std::time::Instant::now() + TIMEOUT)?;
    let req = parse(&buf)?;
    if !accept {
        return None; // closing without "ok" declines
    }
    conn.write_all(ACK).ok()?;
    Some(req)
}

/// The whole request, if it arrives by `deadline`: one connection that
/// trickles bytes must not keep later ones waiting.
fn read_all(conn: &mut UnixStream, deadline: std::time::Instant) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let mut chunk = [0; 64 * 1024];
    loop {
        let left = deadline.checked_duration_since(std::time::Instant::now())?;
        conn.set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        match conn.read(&mut chunk) {
            Ok(0) => return Some(buf),
            Ok(n) if (buf.len() + n) as u64 <= MAX_REQUEST => buf.extend_from_slice(&chunk[..n]),
            Ok(_) => return None, // too large
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None, // timed out or broken
        }
    }
}

fn encode(req: &OpenRequest) -> Vec<u8> {
    let mut msg = MAGIC.to_vec();
    let mut field = |tag: u8, bytes: &[u8]| {
        msg.push(tag);
        msg.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        msg.extend_from_slice(bytes);
    };
    for f in &req.files {
        let f = std::path::absolute(f).unwrap_or_else(|_| f.clone());
        field(b'f', f.as_os_str().as_bytes());
    }
    if let Some(text) = &req.stdin {
        field(b's', text);
    }
    if let Some(n) = req.line {
        field(b'n', n.to_string().as_bytes());
    }
    if let Some(c) = req.column {
        field(b'c', c.to_string().as_bytes());
    }
    if let Some(l) = &req.lang {
        field(b'l', l.as_bytes());
    }
    msg
}

fn parse(buf: &[u8]) -> Option<OpenRequest> {
    if let Some(rest) = buf.strip_prefix(MAGIC_V1) {
        return parse_v1(rest);
    }
    let mut rest = buf.strip_prefix(MAGIC)?;
    let mut req = OpenRequest::default();
    let number = |b: &[u8]| {
        std::str::from_utf8(b)
            .ok()?
            .parse::<usize>()
            .ok()
            .filter(|&n| n > 0)
    };
    while let [tag, a, b, c, d, tail @ ..] = rest {
        let len = u32::from_le_bytes([*a, *b, *c, *d]) as usize;
        let (bytes, tail) = (tail.get(..len)?, &tail[len..]);
        match tag {
            b'f' if !bytes.is_empty() => req.files.push(OsString::from_vec(bytes.to_vec()).into()),
            b's' => req.stdin = Some(bytes.to_vec()),
            b'n' => req.line = Some(number(bytes)?),
            b'c' => req.column = Some(number(bytes)?),
            b'l' => req.lang = Some(String::from_utf8(bytes.to_vec()).ok()?),
            _ => {} // from a newer dnp: skip what this one does not know
        }
        rest = tail;
    }
    rest.is_empty().then_some(req) // anything left over: cut short
}

/// Requests of dnp 0.5 and older: `\0`-terminated paths.
fn parse_v1(rest: &[u8]) -> Option<OpenRequest> {
    if !rest.is_empty() && !rest.ends_with(&[0]) {
        return None; // cut short
    }
    let files = rest
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| PathBuf::from(OsString::from_vec(p.to_vec())))
        .collect();
    Some(OpenRequest {
        files,
        ..OpenRequest::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> OpenRequest {
        OpenRequest {
            files: paths.iter().map(PathBuf::from).collect(),
            ..OpenRequest::default()
        }
    }

    #[test]
    fn requests_parse() {
        // Version 1, from older dnp versions.
        assert_eq!(parse(b"dnp1\0"), Some(files(&[])));
        assert_eq!(
            parse(b"dnp1\0/a b\0/c\nd\0"),
            Some(files(&["/a b", "/c\nd"]))
        );
        assert_eq!(parse(b"dnp1\0/cut"), None);
        assert_eq!(parse(b"hello"), None);
        // Version 2 round trip, with every field.
        let req = OpenRequest {
            files: vec![PathBuf::from("/a b"), PathBuf::from("/c\nd")],
            stdin: Some(b"piped\0text\n".to_vec()),
            line: Some(42),
            column: Some(7),
            lang: Some("rust".into()),
        };
        assert_eq!(parse(&encode(&req)), Some(req.clone()));
        let msg = encode(&req);
        assert_eq!(parse(&msg[..msg.len() - 1]), None, "cut short");
        // Unknown fields (a newer dnp) are skipped.
        let mut msg = encode(&files(&["/x"]));
        msg.extend_from_slice(&[b'z', 1, 0, 0, 0, b'?']);
        assert_eq!(parse(&msg), Some(files(&["/x"])));
    }

    #[test]
    fn a_trickling_client_is_cut_off() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        client.write_all(b"dnp2\0").unwrap(); // and then nothing more
        let start = std::time::Instant::now();
        let deadline = start + Duration::from_millis(300);
        assert_eq!(read_all(&mut server, deadline), None);
        assert!(start.elapsed() < Duration::from_secs(2));
        // A complete request arrives whole.
        let (mut client, mut server) = UnixStream::pair().unwrap();
        client.write_all(b"dnp1\0/a\0").unwrap();
        drop(client);
        let deadline = std::time::Instant::now() + TIMEOUT;
        assert_eq!(read_all(&mut server, deadline).unwrap(), b"dnp1\0/a\0");
    }

    #[test]
    fn files_reach_the_running_dnp() {
        let dir = std::env::temp_dir().join(format!("dnp-instance-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("test.sock");
        // Nobody listens yet.
        assert!(!hand_over(&socket, &files(&["/x"])));
        let ctx = egui::Context::default();
        let first = Listener::start(socket.clone(), ctx.clone()).unwrap();
        // A second listener on the same socket stands back.
        assert!(Listener::start(socket.clone(), ctx).is_none());
        let mut one = files(&["/tmp/one", "rel"]);
        one.line = Some(3);
        assert!(hand_over(&socket, &one));
        assert!(hand_over(&socket, &files(&[])));
        std::thread::sleep(Duration::from_millis(100));
        let got = first.take();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].files[0], PathBuf::from("/tmp/one"));
        assert!(got[0].files[1].is_absolute() && got[0].files[1].ends_with("rel"));
        assert_eq!(got[0].line, Some(3));
        assert!(got[1].is_empty());
        // With more windows allowed, the new dnp is told to open its own.
        first.set_accepting(false);
        assert!(!hand_over(&socket, &files(&["/tmp/two"])));
        std::thread::sleep(Duration::from_millis(100));
        assert!(first.take().is_empty());
        drop(first);
        assert!(!socket.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
