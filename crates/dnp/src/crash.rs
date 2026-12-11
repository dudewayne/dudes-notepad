//! Remembers why dnp stopped after an internal error (a panic), so that
//! Help → Report a Bug can include it in the next run.
//!
//! The note is `crash.txt` in dnp's data folder. It holds dnp's version,
//! the time, and the error message with its place in dnp's source code;
//! never the text being edited.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FILE: &str = "crash.txt";
/// Longest error message kept (a message can quote a lot of data).
const MAX_MESSAGE: usize = 2000;

/// The error the last crashed run left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    pub text: String,
    pub when: SystemTime,
}

fn path() -> Option<PathBuf> {
    eframe::storage_dir("dnp").map(|d| d.join(FILE))
}

/// Writes the note on any panic, then reports it as Rust always does.
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(p) = path() {
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "(no message)".to_owned());
            let place = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_default();
            let thread = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_owned();
            let secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let text = note(&message, &place, &thread);
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&p, format!("{secs}\n{text}"));
        }
        previous(info);
    }));
}

/// The note's text, without the time line.
fn note(message: &str, place: &str, thread: &str) -> String {
    let mut message = message.to_owned();
    if message.len() > MAX_MESSAGE {
        let mut end = MAX_MESSAGE;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
        message.push_str(" …");
    }
    format!(
        "dnp {} panicked in thread '{thread}' at {place}:\n{message}",
        env!("CARGO_PKG_VERSION")
    )
}

/// The note of the last crash, if one is waiting to be reported.
pub fn last() -> Option<Crash> {
    parse(&std::fs::read_to_string(path()?).ok()?)
}

fn parse(file: &str) -> Option<Crash> {
    let (secs, text) = file.split_once('\n')?;
    let when = UNIX_EPOCH + Duration::from_secs(secs.trim().parse().ok()?);
    Some(Crash {
        text: text.trim_end().to_owned(),
        when,
    })
}

/// Drops the note (it was reported).
pub fn forget() {
    if let Some(p) = path() {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_round_trip_and_long_messages() {
        let text = note("index out of bounds", "src/a.rs:1:2", "main");
        assert!(
            text.ends_with("at src/a.rs:1:2:\nindex out of bounds"),
            "{text}"
        );
        let c = parse(&format!("100\n{text}\n")).unwrap();
        assert_eq!(c.text, text);
        assert_eq!(c.when, UNIX_EPOCH + Duration::from_secs(100));
        assert_eq!(parse("garbage"), None);

        let long = "é".repeat(MAX_MESSAGE);
        let text = note(&long, "x", "y");
        assert!(text.len() < MAX_MESSAGE + 200 && text.ends_with(" …"));
    }

    /// A real panic, in a child process with its own data folder, leaves
    /// a note that the next run reads.
    #[test]
    fn a_panic_leaves_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "crash::tests::panic_child",
                "--ignored",
                "--nocapture",
            ])
            .env("XDG_DATA_HOME", dir.path())
            .env("DNP_PANIC_CHILD", "1")
            .output()
            .unwrap();
        assert!(!out.status.success(), "the child should have panicked");
        let note = std::fs::read_to_string(dir.path().join("dnp").join(FILE)).unwrap();
        let crash = parse(&note).unwrap();
        assert!(crash.text.contains("on purpose: 42"), "{}", crash.text);
        assert!(crash.text.contains("crash.rs"), "{}", crash.text);
        assert!(crash.when.elapsed().unwrap() < Duration::from_secs(300));
    }

    #[test]
    #[ignore = "run by a_panic_leaves_a_note in its own process"]
    fn panic_child() {
        if std::env::var_os("DNP_PANIC_CHILD").is_none() {
            return;
        }
        install();
        let n = 42;
        panic!("on purpose: {n}");
    }
}
