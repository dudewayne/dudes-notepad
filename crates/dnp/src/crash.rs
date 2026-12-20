//! Remembers why dnp stopped after an internal error (a panic), so that
//! Help → Report a Bug can include it in the next run.
//!
//! The note is `crash.txt` in dnp's data folder, readable only by the
//! user. It holds dnp's version, the time, and the error message with its
//! place in dnp's source code. Quoted text and file paths in the message
//! are left out, since Rust's messages can quote the data being handled
//! (such as part of a line being edited).
//!
//! Only errors on the thread that installed the hook (the UI thread) stop
//! dnp: a background job that fails is reported as failed and dnp runs on,
//! so those are not noted.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::thread::ThreadId;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FILE: &str = "crash.txt";
/// Longest error message kept.
const MAX_MESSAGE: usize = 1000;
/// Marks a note whose startup notice was shown.
const SEEN: &str = "seen";

/// The error the last crashed run left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    pub text: String,
    pub when: SystemTime,
    /// The startup notice about it was shown already.
    pub seen: bool,
}

fn path() -> Option<PathBuf> {
    eframe::storage_dir("dnp").map(|d| d.join(FILE))
}

/// Writes the note when the calling thread panics, then reports the panic
/// as Rust always does. Panics on other threads are only reported.
pub fn install() {
    let ui_thread = std::thread::current().id();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if records(ui_thread, std::thread::current().id()) {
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
            let secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            write(&format!("{secs}\n{}", note(&message, &place)));
        }
        previous(info);
    }));
}

fn records(ui_thread: ThreadId, current: ThreadId) -> bool {
    ui_thread == current
}

/// Replaces the note, readable by the user alone.
fn write(contents: &str) {
    let Some(p) = path() else { return };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // A note left by an older dnp may be readable by others: start afresh.
    let _ = std::fs::remove_file(&p);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&p)
    {
        let _ = f.write_all(contents.as_bytes());
    }
}

/// The note's text, without the time line.
fn note(message: &str, place: &str) -> String {
    let mut message = redact(message);
    if message.len() > MAX_MESSAGE {
        let mut end = MAX_MESSAGE;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
        message.push_str(" …");
    }
    format!(
        "dnp {} panicked at {place}:\n{message}",
        env!("CARGO_PKG_VERSION")
    )
}

/// The message without what it quotes (`…`, "…", '…') and without file
/// paths: those can hold the user's text or file names.
fn redact(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut chars = message.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let starts_word = i == 0 || !message[..i].ends_with(|p: char| p.is_alphanumeric());
        if matches!(c, '`' | '"') || (c == '\'' && starts_word) {
            // Up to the closing quote; an unclosed one hides the rest.
            out.push(c);
            out.push('…');
            for (_, d) in chars.by_ref() {
                if d == c {
                    out.push(c);
                    break;
                }
            }
        } else if (c == '/' || (c == '~' && message[i..].starts_with("~/"))) && starts_word {
            // File names can hold spaces: the path runs to the end of the
            // clause (",", ";", ")", ": " or the line), not to a space.
            out.push_str("<path>");
            while chars
                .peek()
                .is_some_and(|&(j, d)| !",;)\n".contains(d) && !message[j..].starts_with(": "))
            {
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The note of the last crash, if one is waiting to be reported.
pub fn last() -> Option<Crash> {
    parse(&std::fs::read_to_string(path()?).ok()?)
}

fn parse(file: &str) -> Option<Crash> {
    let (first, text) = file.split_once('\n')?;
    let mut first = first.split_whitespace();
    let when = UNIX_EPOCH + Duration::from_secs(first.next()?.parse().ok()?);
    Some(Crash {
        text: text.trim_end().to_owned(),
        when,
        seen: first.next() == Some(SEEN),
    })
}

/// Notes that the startup notice about the crash was shown, so it is not
/// shown again; Report a Bug still offers the error.
pub fn mark_seen(crash: &Crash) {
    let secs = crash
        .when
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    write(&format!("{secs} {SEEN}\n{}", crash.text));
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
        let text = note("index out of bounds", "src/a.rs:1:2");
        assert!(
            text.ends_with("at src/a.rs:1:2:\nindex out of bounds"),
            "{text}"
        );
        let c = parse(&format!("100\n{text}\n")).unwrap();
        assert_eq!(c.text, text);
        assert_eq!(c.when, UNIX_EPOCH + Duration::from_secs(100));
        assert!(!c.seen);
        assert!(parse(&format!("100 seen\n{text}")).unwrap().seen);
        assert_eq!(parse("garbage"), None);

        let long = "é".repeat(MAX_MESSAGE);
        let text = note(&long, "x");
        assert!(text.len() < MAX_MESSAGE + 200 && text.ends_with(" …"));
    }

    #[test]
    fn quotes_and_paths_are_left_out() {
        assert_eq!(
            redact(
                "byte index 5 is not a char boundary; it is inside 'é' (bytes 4..6) of `password=x y`"
            ),
            "byte index 5 is not a char boundary; it is inside '…' (bytes 4..6) of `…`"
        );
        assert_eq!(
            redact(r#"Os { code: 2, message: "No such file" } at /tmp/my notes.txt, then ~/a/b"#),
            r#"Os { code: 2, message: "…" } at <path>, then <path>"#
        );
        // Apostrophes inside words and slashes in numbers stay.
        assert_eq!(redact("can't divide 1/2"), "can't divide 1/2");
        assert_eq!(redact("unclosed `secret text"), "unclosed `…");
        assert_eq!(
            redact("cannot read /home/u/Tax return 2026.ods: denied\nnext"),
            "cannot read <path>: denied\nnext"
        );
    }

    /// Real panics, in a child process with its own data folder: one on
    /// the thread that installed the hook leaves a note that the next run
    /// reads; one on another thread leaves none.
    #[test]
    fn a_panic_leaves_a_note() {
        let child = |mode: &str| {
            let dir = tempfile::tempdir().unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "crash::tests::panic_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env("XDG_DATA_HOME", dir.path())
                .env("DNP_PANIC_CHILD", mode)
                .output()
                .unwrap();
            (dir, out.status.success())
        };
        let (dir, ok) = child("ui");
        assert!(!ok, "the child should have panicked");
        let file = dir.path().join("dnp").join(FILE);
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let crash = parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert!(crash.text.contains("on purpose: 42 `…`"), "{}", crash.text);
        assert!(crash.text.contains("crash.rs"), "{}", crash.text);
        assert!(crash.when.elapsed().unwrap() < Duration::from_secs(300));

        let (dir, ok) = child("worker");
        assert!(ok, "the worker's panic should not stop the child");
        assert!(!dir.path().join("dnp").join(FILE).exists());
    }

    #[test]
    #[ignore = "run by a_panic_leaves_a_note in its own process"]
    fn panic_child() {
        let Some(mode) = std::env::var_os("DNP_PANIC_CHILD") else {
            return;
        };
        install();
        if mode == "worker" {
            let _ = std::thread::spawn(|| panic!("worker failed")).join();
            return;
        }
        let n = 42;
        panic!("on purpose: {n} `my secret line`");
    }
}
