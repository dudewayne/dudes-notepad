//! Files dropped on the window under Wayland.
//!
//! winit 0.30 (which egui 0.38 uses) handles drag and drop only on X11.
//! This listens for drops on winit's own Wayland connection, with an event
//! queue of its own served by a background thread: while something is
//! dragged over the window, the compositor wants an answer right away,
//! and egui may be idle then.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{PipeReader, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wayland_client::backend::{Backend, ObjectId, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, event_created_child};

const URI_LIST: &str = "text/uri-list";
/// How long a drag source gets to hand over the list of files.
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(3);

/// Paths dropped on the window, collected by a background thread.
pub struct Drops {
    rx: mpsc::Receiver<Vec<PathBuf>>,
    stop: Option<std::io::PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

impl Drops {
    /// Listens on the Wayland connection `display` (a `wl_display*`);
    /// `wake` runs when files were dropped. `None` if the compositor
    /// offers no drag and drop.
    ///
    /// # Safety
    /// `display` must stay connected until [`Drops::stop`] (or drop).
    pub unsafe fn start(
        display: *mut std::ffi::c_void,
        wake: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        // SAFETY: the caller keeps the display alive while we use it.
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let manager: WlDataDeviceManager = globals.bind(&qh, 1..=3, ()).ok()?;
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).ok()?;
        let device = manager.get_data_device(&seat, &qh, ());
        let (tx, rx) = mpsc::channel();
        let (stop_rx, stop_tx) = std::io::pipe().ok()?;
        let state = State {
            tx,
            wake: Box::new(wake),
            offers: HashMap::new(),
            current: None,
        };
        let thread = std::thread::Builder::new()
            .name("dnp-dnd".into())
            .spawn(move || serve(conn, queue, state, device, stop_rx))
            .ok()?;
        Some(Self {
            rx,
            stop: Some(stop_tx),
            thread: Some(thread),
        })
    }

    /// Paths dropped since the last call.
    pub fn take(&self) -> Vec<PathBuf> {
        self.rx.try_iter().flatten().collect()
    }

    /// Ends the thread and lets go of the connection.
    pub fn stop(&mut self) {
        if let Some(mut stop) = self.stop.take() {
            let _ = stop.write_all(b"x");
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Drops {
    fn drop(&mut self) {
        self.stop();
    }
}

fn poll_in(fds: &[BorrowedFd], timeout: Option<Duration>) -> Option<Vec<bool>> {
    let mut pfds: Vec<libc::pollfd> = fds
        .iter()
        .map(|fd| libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    let ms = timeout.map_or(-1, |t| t.as_millis().min(i32::MAX as u128) as i32);
    // SAFETY: `pfds` is a valid array of `pfds.len()` entries.
    let n = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, ms) };
    if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
        return None;
    }
    Some(pfds.iter().map(|p| p.revents != 0).collect())
}

/// Dispatches our queue until told to stop. Reading is coordinated with
/// winit's own reads by libwayland (`prepare_read`).
fn serve(
    conn: Connection,
    mut queue: EventQueue<State>,
    mut state: State,
    device: WlDataDevice,
    stop: PipeReader,
) {
    loop {
        if queue.dispatch_pending(&mut state).is_err() {
            break;
        }
        let _ = conn.flush();
        let Some(guard) = queue.prepare_read() else {
            continue; // more events queued already
        };
        let Some(ready) = poll_in(&[guard.connection_fd(), stop.as_fd()], None) else {
            break;
        };
        if ready[1] {
            break; // dropping the guard cancels the read
        }
        if ready[0] {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }
    }
    if device.version() >= 2 {
        device.release();
    }
    let _ = conn.flush();
}

struct State {
    tx: mpsc::Sender<Vec<PathBuf>>,
    wake: Box<dyn Fn() + Send>,
    /// MIME types announced for each offer.
    offers: HashMap<ObjectId, Vec<String>>,
    /// The offer being dragged over the window, and whether it has files.
    current: Option<(WlDataOffer, bool)>,
}

impl State {
    fn forget(&mut self, offer: &WlDataOffer) {
        self.offers.remove(&offer.id());
        offer.destroy();
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlDataDeviceManager,
        _: wayland_client::protocol::wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(
        state: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            state.offers.entry(offer.id()).or_default().push(mime_type);
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                state.offers.insert(id.id(), Vec::new());
            }
            wl_data_device::Event::Enter {
                serial,
                id: Some(offer),
                ..
            } => {
                let files = state
                    .offers
                    .get(&offer.id())
                    .is_some_and(|m| m.iter().any(|m| m == URI_LIST));
                if files {
                    offer.accept(serial, Some(URI_LIST.into()));
                    if offer.version() >= 3 {
                        offer.set_actions(DndAction::Copy, DndAction::Copy);
                    }
                } else {
                    offer.accept(serial, None);
                }
                state.current = Some((offer, files));
            }
            wl_data_device::Event::Leave => {
                if let Some((offer, _)) = state.current.take() {
                    state.forget(&offer);
                }
            }
            wl_data_device::Event::Drop => {
                if let Some((offer, files)) = state.current.take() {
                    let paths = if files {
                        receive(&offer, conn)
                    } else {
                        Vec::new()
                    };
                    if files && offer.version() >= 3 {
                        offer.finish();
                    }
                    state.forget(&offer);
                    if !paths.is_empty() && state.tx.send(paths).is_ok() {
                        (state.wake)();
                    }
                }
            }
            // Clipboard offers: the clipboard has its own data device.
            wl_data_device::Event::Selection { id: Some(offer) } => state.forget(&offer),
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

/// Asks the drag source for its file list and waits (briefly) for it.
fn receive(offer: &WlDataOffer, conn: &Connection) -> Vec<PathBuf> {
    let Ok((mut reader, writer)) = std::io::pipe() else {
        return Vec::new();
    };
    offer.receive(URI_LIST.into(), writer.as_fd());
    let _ = conn.flush();
    drop(writer); // the source holds its own copy; EOF when it is done
    let deadline = Instant::now() + RECEIVE_TIMEOUT;
    let mut data = Vec::new();
    let mut buf = [0; 4096];
    while data.len() < 1 << 20 {
        let left = deadline.saturating_duration_since(Instant::now());
        match poll_in(&[reader.as_fd()], Some(left)) {
            Some(r) if r[0] => {}
            _ => break, // timed out
        }
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => data.extend_from_slice(&buf[..n]),
        }
    }
    parse_uri_list(&data, &hostname())
}

fn hostname() -> Vec<u8> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is writable for its whole length.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    if ok { buf[..len].to_vec() } else { Vec::new() }
}

/// Local file paths from a `text/uri-list` (RFC 2483).
fn parse_uri_list(data: &[u8], host: &[u8]) -> Vec<PathBuf> {
    data.split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .filter(|l| !l.is_empty() && !l.starts_with(b"#"))
        .filter_map(|l| {
            let rest = l.strip_prefix(b"file://")?;
            let slash = rest.iter().position(|&b| b == b'/')?;
            let h = &rest[..slash];
            if !(h.is_empty() || h == b"localhost" || h == host) {
                return None; // a file on another machine
            }
            Some(PathBuf::from(OsString::from_vec(percent_decode(
                &rest[slash..],
            ))))
        })
        .collect()
}

fn percent_decode(s: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%'
            && let (Some(a), Some(b)) = (
                s.get(i + 1).and_then(|&c| hex(c)),
                s.get(i + 2).and_then(|&c| hex(c)),
            )
        {
            out.push(a << 4 | b);
            i += 3;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_lists() {
        let list = b"# from a file manager\r\nfile:///home/u/a%20b.txt\r\nfile://localhost/etc/hosts\r\nfile://box/x\r\nhttps://example.org/\r\nfile:///gr%C3%BC%C3%9Fe\n";
        let paths = parse_uri_list(list, b"box");
        assert_eq!(
            paths,
            [
                PathBuf::from("/home/u/a b.txt"),
                PathBuf::from("/etc/hosts"),
                PathBuf::from("/x"),
                PathBuf::from("/grüße"),
            ]
        );
        assert!(parse_uri_list(b"file://elsewhere/x\n", b"box").is_empty());
        assert_eq!(percent_decode(b"100%"), b"100%");
    }
}
