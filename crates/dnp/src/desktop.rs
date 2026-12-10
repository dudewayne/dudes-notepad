//! Handing things to the desktop: showing a file in the file manager.

use std::path::{Path, PathBuf};

/// Opens the folder holding `path` in the file manager, with the file
/// selected where the file manager supports that (the freedesktop
/// FileManager1 D-Bus interface: Nemo, Nautilus, Dolphin, Thunar, …).
/// Otherwise opens the folder with `xdg-open`. Runs on its own thread, so
/// a slow file manager start does not hold up the editor.
pub fn show_in_folder(path: &Path) {
    let path = path.to_owned();
    std::thread::spawn(move || {
        if show_items(&path).is_err()
            && let Some(dir) = path.parent()
        {
            open_with_xdg(dir.to_owned());
        }
    });
}

fn show_items(path: &Path) -> zbus::Result<()> {
    let conn = zbus::blocking::Connection::session()?;
    conn.call_method(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        Some("org.freedesktop.FileManager1"),
        "ShowItems",
        &(vec![file_uri(path)], ""),
    )?;
    Ok(())
}

fn open_with_xdg(dir: PathBuf) {
    // Waiting reaps the child, so no zombie stays behind.
    if let Ok(mut child) = std::process::Command::new("xdg-open").arg(dir).spawn() {
        let _ = child.wait();
    }
}

/// `file://` URI of an absolute path, percent-encoding every byte outside
/// the unreserved set and `/`.
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_are_percent_encoded() {
        assert_eq!(file_uri(Path::new("/tmp/a.txt")), "file:///tmp/a.txt");
        assert_eq!(
            file_uri(Path::new("/home/me/My Notes/100% ü#1.md")),
            "file:///home/me/My%20Notes/100%25%20%C3%BC%231.md"
        );
    }
}
