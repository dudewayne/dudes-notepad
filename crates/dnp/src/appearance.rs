//! Follows the desktop's light/dark preference.
//!
//! winit reports no system theme on Linux (X11 never, Wayland only for its
//! own window frame), so dnp asks the freedesktop settings portal for
//! `org.freedesktop.appearance color-scheme` and listens for changes. GNOME,
//! KDE, Cinnamon and others publish it there.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedValue, Value};

const UNKNOWN: u8 = 0;
const DARK: u8 = 1;
const LIGHT: u8 = 2;

/// The desktop's preference, updated by a background thread.
#[derive(Clone)]
pub struct SystemTheme(Arc<AtomicU8>);

impl SystemTheme {
    /// Starts watching; `ctx` is repainted when the preference changes.
    pub fn watch(ctx: egui::Context) -> Self {
        let state = Arc::new(AtomicU8::new(UNKNOWN));
        let shared = state.clone();
        let (first, answered) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("dnp-appearance".into())
            .spawn(move || {
                if let Err(e) = serve(&shared, &ctx, &first) {
                    eprintln!("dnp: cannot follow the desktop's light/dark setting: {e}");
                }
            });
        // A short wait for the first answer avoids starting in the wrong
        // theme; a slow or missing portal only delays the switch.
        let _ = answered.recv_timeout(std::time::Duration::from_millis(300));
        Self(state)
    }

    /// `None` until the portal answered, or if there is none.
    pub fn get(&self) -> Option<egui::Theme> {
        match self.0.load(Ordering::Relaxed) {
            DARK => Some(egui::Theme::Dark),
            LIGHT => Some(egui::Theme::Light),
            _ => None,
        }
    }
}

fn serve(
    state: &AtomicU8,
    ctx: &egui::Context,
    first: &std::sync::mpsc::Sender<()>,
) -> zbus::Result<()> {
    let conn = Connection::session()?;
    let proxy = Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )?;
    // Subscribe first, so a change right after the read is not missed.
    let changes = proxy.receive_signal("SettingChanged")?;
    let set = |scheme: Option<u32>| {
        state.store(from_scheme(scheme), Ordering::Relaxed);
        ctx.request_repaint();
    };
    set(read(&proxy));
    let _ = first.send(());
    for msg in changes {
        let Ok((ns, key, value)) = msg.body().deserialize::<(String, String, OwnedValue)>() else {
            continue;
        };
        if ns == "org.freedesktop.appearance" && key == "color-scheme" {
            set(as_u32(&value));
        }
    }
    Ok(())
}

fn read(proxy: &Proxy) -> Option<u32> {
    let args = ("org.freedesktop.appearance", "color-scheme");
    // ReadOne is newer (portal version 2); Read wraps the value once more.
    if let Ok(v) = proxy.call::<_, _, OwnedValue>("ReadOne", &args) {
        return as_u32(&v);
    }
    let v: OwnedValue = proxy.call("Read", &args).ok()?;
    as_u32(&v)
}

/// The value, unwrapping nested variants.
fn as_u32(v: &Value) -> Option<u32> {
    match v {
        Value::U32(n) => Some(*n),
        Value::Value(inner) => as_u32(inner),
        _ => None,
    }
}

/// The portal's values: 1 prefers dark, 2 prefers light, 0 has no
/// preference, which desktops such as GNOME use for their light default.
fn from_scheme(scheme: Option<u32>) -> u8 {
    match scheme {
        Some(1) => DARK,
        Some(0 | 2) => LIGHT,
        _ => UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemes() {
        assert_eq!(from_scheme(Some(1)), DARK);
        assert_eq!(from_scheme(Some(2)), LIGHT);
        assert_eq!(from_scheme(Some(0)), LIGHT);
        assert_eq!(from_scheme(Some(7)), UNKNOWN);
        assert_eq!(from_scheme(None), UNKNOWN);
        let nested = Value::Value(Box::new(Value::Value(Box::new(Value::U32(1)))));
        assert_eq!(as_u32(&nested), Some(1));
        assert_eq!(as_u32(&Value::from("x")), None);
    }
}
