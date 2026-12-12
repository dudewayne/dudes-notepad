//! Help → Report a Bug: an anonymous report, opened as a new GitHub issue.
//!
//! The report holds what the user writes, and facts about dnp and the
//! system: versions, desktop, graphics, settings, and the size, encoding
//! and language of the open files. It never holds file names, paths, the
//! text being edited, or user and computer names (`Scrubber` removes them
//! from anything that could carry them). The user sees all of it before
//! anything leaves the computer, and submits it on GitHub themselves.

use std::fmt::Write as _;

/// Where issues go.
pub const ISSUES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues/new");
/// Longer links can fail in browsers and on GitHub.
pub const MAX_URL: usize = 7500;

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub what: String,
    pub steps: String,
    /// (Fact, value) rows of the System table.
    pub system: Vec<(&'static str, String)>,
    /// The error of the last run that crashed.
    pub crash: Option<String>,
}

impl Report {
    /// The issue title: the first line of the description.
    pub fn title(&self) -> String {
        let first = self
            .what
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        let mut t: String = first.trim().chars().take(80).collect();
        if t.len() < first.trim().len() {
            t.push('…');
        }
        if t.is_empty() {
            "Bug report".to_owned()
        } else {
            t
        }
    }

    /// The issue text, in Markdown.
    pub fn markdown(&self) -> String {
        let blank = |s: &str| {
            if s.trim().is_empty() {
                "_(not given)_".to_owned()
            } else {
                s.trim().to_owned()
            }
        };
        let mut out = String::new();
        let _ = writeln!(out, "### What happened\n\n{}\n", blank(&self.what));
        let _ = writeln!(out, "### Steps to reproduce\n\n{}\n", blank(&self.steps));
        out.push_str("### System\n\n| | |\n|---|---|\n");
        for (k, v) in &self.system {
            let _ = writeln!(out, "| {k} | {} |", v.replace('|', "/"));
        }
        if let Some(c) = &self.crash {
            let _ = write!(out, "\n### Last crash\n\n```text\n{c}\n```\n");
        }
        out.push_str(
            "\n<sub>From dnp's Help → Report a Bug. It holds no file names, paths, \
             user or computer names.</sub>\n",
        );
        out
    }
}

/// The link that opens GitHub's new-issue form filled in.
pub fn issue_url(title: &str, body: &str) -> String {
    format!(
        "{ISSUES}?labels=bug&title={}&body={}",
        encode(title),
        encode(body)
    )
}

/// Percent-encodes everything but the unreserved characters.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Replaces the home folder, user name and computer name with
/// placeholders.
#[derive(Default)]
pub struct Scrubber {
    /// (Text, placeholder), longest text first.
    pairs: Vec<(String, &'static str)>,
}

impl Scrubber {
    pub fn from_system() -> Self {
        let env = |k: &str| std::env::var(k).ok();
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .map(|h| h.trim().to_owned());
        Self::new(env("HOME"), env("USER").or_else(|| env("LOGNAME")), host)
    }

    pub fn new(home: Option<String>, user: Option<String>, host: Option<String>) -> Self {
        let mut pairs: Vec<(String, &'static str)> =
            [(home, "~"), (user, "<user>"), (host, "<host>")]
                .into_iter()
                .filter_map(|(v, p)| v.map(|v| (v.trim_end_matches('/').to_owned(), p)))
                // Too short to replace without hitting ordinary words.
                .filter(|(v, _)| v.len() >= 3 && v != "root")
                .collect();
        pairs.sort_by_key(|(v, _)| std::cmp::Reverse(v.len()));
        Self { pairs }
    }

    /// Replaces the names where they stand as whole words: not where the
    /// same letters are part of another word, such as a host called
    /// "ubuntu" inside the version `0ubuntu0.24.04`.
    pub fn scrub(&self, s: &str) -> String {
        let mut s = s.to_owned();
        for (v, p) in &self.pairs {
            s = replace_words(&s, v, p);
        }
        s
    }
}

fn replace_words(s: &str, word: &str, with: &str) -> String {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(word) {
        let end = i + word.len();
        let before = rest[..i].chars().last().or_else(|| out.chars().last());
        let after = rest[end..].chars().next();
        out.push_str(&rest[..i]);
        if before.is_some_and(part) || after.is_some_and(part) {
            // Not a whole word: keep its first letter and look further on.
            let first = word.chars().next().map_or(1, char::len_utf8);
            out.push_str(&rest[i..i + first]);
            rest = &rest[i + first..];
        } else {
            out.push_str(with);
            rest = &rest[end..];
        }
    }
    out.push_str(rest);
    out
}

/// The distribution's name, as `/etc/os-release` gives it.
pub fn os_name() -> String {
    let release = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    os_release_name(&release).unwrap_or_else(|| "Linux (unknown distribution)".to_owned())
}

fn os_release_name(release: &str) -> Option<String> {
    let get = |key: &str| {
        release.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix('=')?;
            Some(v.trim().trim_matches('"').to_owned())
        })
    };
    get("PRETTY_NAME")
        .or_else(|| get("NAME"))
        .filter(|n| !n.is_empty())
}

/// The kernel release, such as "6.8.0-45-generic".
pub fn kernel() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|k| k.trim().to_owned())
        .unwrap_or_else(|_| "unknown".to_owned())
}

/// "Wayland, GNOME" or "X11, KDE".
pub fn session() -> String {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let kind = env("XDG_SESSION_TYPE").unwrap_or_else(|| {
        if env("WAYLAND_DISPLAY").is_some() {
            "wayland".to_owned()
        } else {
            "x11".to_owned()
        }
    });
    match env("XDG_CURRENT_DESKTOP") {
        Some(d) => format!("{kind}, {d}"),
        None => kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_names_are_removed() {
        let s = Scrubber::new(
            Some("/home/alex/".into()),
            Some("alex".into()),
            Some("box".into()),
        );
        assert_eq!(
            s.scrub("/home/alex/x.rs by alex on box"),
            "~/x.rs by <user> on <host>"
        );
        // Short or common names are left alone.
        let s = Scrubber::new(None, Some("me".into()), Some("root".into()));
        assert_eq!(s.scrub("me root"), "me root");
        // Only whole words: other words that hold the same letters stay.
        let s = Scrubber::new(
            Some("/home/alex".into()),
            Some("alex".into()),
            Some("ubuntu".into()),
        );
        assert_eq!(
            s.scrub("Mesa 25.2.8-0ubuntu0.24.04 on ubuntu, /home/alexandra and /home/alex"),
            "Mesa 25.2.8-0ubuntu0.24.04 on <host>, /home/alexandra and ~"
        );
        assert_eq!(s.scrub("alex_b alexalex alex"), "alex_b alexalex <user>");
    }

    #[test]
    fn report_text_and_link() {
        let r = Report {
            what: "\nTabs vanish | sometimes\nmore".into(),
            steps: String::new(),
            system: vec![("dnp", "1.0 | x".into())],
            crash: Some("boom".into()),
        };
        assert_eq!(r.title(), "Tabs vanish | sometimes");
        let md = r.markdown();
        assert!(md.contains("### Steps to reproduce\n\n_(not given)_"));
        assert!(md.contains("| dnp | 1.0 / x |"));
        assert!(md.contains("```text\nboom\n```"));
        assert_eq!(Report::default().title(), "Bug report");

        let url = issue_url("a b", "ü&#\n");
        assert!(url.starts_with(ISSUES));
        assert!(url.ends_with("?labels=bug&title=a%20b&body=%C3%BC%26%23%0A"));
    }

    #[test]
    fn distribution_name() {
        let r = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04 LTS\"\n";
        assert_eq!(os_release_name(r).as_deref(), Some("Ubuntu 24.04 LTS"));
        assert_eq!(
            os_release_name("NAME=Arch Linux").as_deref(),
            Some("Arch Linux")
        );
        assert_eq!(os_release_name(""), None);
    }
}
