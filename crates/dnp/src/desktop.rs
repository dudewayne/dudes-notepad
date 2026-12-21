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

/// Starts another dnp as a private window.
pub fn open_private_window() -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new(own_program(std::env::current_exe()?))
        .arg("--private")
        .stdin(std::process::Stdio::null())
        // Ctrl+C in the terminal that started this dnp leaves it running.
        .process_group(0)
        .spawn()?;
    // Waiting reaps the child, so no zombie stays behind.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Linux adds " (deleted)" to the path of a running program that an update
/// has replaced; the new version is at the path without it.
fn own_program(exe: PathBuf) -> PathBuf {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    if exe.exists() {
        return exe;
    }
    match exe.as_os_str().as_bytes().strip_suffix(b" (deleted)") {
        Some(p) => PathBuf::from(OsStr::from_bytes(p)),
        None => exe,
    }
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
    fn own_program_survives_an_update() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("dnp");
        std::fs::write(&exe, "").unwrap();
        assert_eq!(own_program(exe.clone()), exe);
        assert_eq!(own_program(dir.path().join("dnp (deleted)")), exe);
    }

    #[test]
    fn file_uris_are_percent_encoded() {
        assert_eq!(file_uri(Path::new("/tmp/a.txt")), "file:///tmp/a.txt");
        assert_eq!(
            file_uri(Path::new("/home/me/My Notes/100% ü#1.md")),
            "file:///home/me/My%20Notes/100%25%20%C3%BC%231.md"
        );
    }
}
