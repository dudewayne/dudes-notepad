//! Web addresses in the text, for the editor's right-click menu.

use std::ops::Range;

use crate::Document;

/// How far to look around a position. A longer address is not offered at
/// all: opening part of it could lead somewhere else.
const SCAN: usize = 8 * 1024;

impl Document {
    /// The web address (`http://`, `https://` or `www.`) at `pos`, or
    /// ending there.
    pub fn link_at(&self, pos: usize) -> Option<Range<usize>> {
        let line = self.line_content(self.line_of_offset(pos))?;
        let from = line.start.max(pos.saturating_sub(SCAN));
        let to = line.end.min(pos + SCAN);
        if pos < from || pos > to {
            return None;
        }
        let bytes = self.slice(from..to);
        let r = find(&bytes, pos - from, from > line.start, to < line.end)?;
        Some(from + r.start..from + r.end)
    }
}

/// The address in `bytes` touching `pos`. `cut_start` and `cut_end` say
/// that the line goes on before or after `bytes`.
fn find(bytes: &[u8], pos: usize, cut_start: bool, cut_end: bool) -> Option<Range<usize>> {
    // Bytes that are not UTF-8 end an address like a space does.
    let mut at = 0;
    for chunk in bytes.utf8_chunks() {
        let text = chunk.valid();
        let start = at;
        at += text.len() + chunk.invalid().len();
        if pos < start || pos > start + text.len() {
            continue;
        }
        // What the cut runs through may be the rest of an address: skip it.
        let mut i = if cut_start && start < 4 {
            text.find(ends_link)?
        } else {
            0
        };
        while let Some(r) = next_link(text, i) {
            // `at` is within a char's length of the end when a cut splits one.
            if cut_end && start + r.scan_end + 4 > bytes.len() {
                return None;
            }
            let link = start + r.link.start..start + r.link.end;
            if link.start > pos {
                return None;
            }
            if pos <= link.end {
                return Some(link);
            }
            i = r.scan_end;
        }
    }
    None
}

struct Found {
    link: Range<usize>,
    /// Where the address stopped before punctuation was taken off its end.
    scan_end: usize,
}

/// The first address in `text` that starts at `from` or later.
fn next_link(text: &str, from: usize) -> Option<Found> {
    let mut before = text[..from].chars().next_back();
    for (o, c) in text[from..].char_indices() {
        let start = from + o;
        let starts_word = !before.is_some_and(char::is_alphanumeric);
        let quoted = before == Some('\'');
        before = Some(c);
        if !starts_word {
            continue;
        }
        let rest = &text[start..];
        let Some(prefix) = ["https://", "http://", "www."].into_iter().find(|p| {
            rest.get(..p.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(p))
        }) else {
            continue;
        };
        let scan_end = start + prefix.len() + body_len(&rest[prefix.len()..], quoted);
        let link = text[start..scan_end]
            .trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*', '_', '~', '…']);
        let body = link.get(prefix.len()..).unwrap_or("");
        let host = body.split(['/', '?', '#']).next().unwrap_or("");
        let is_host = host.contains(char::is_alphanumeric)
            // "www." alone starts many things; an address has a name and an
            // ending after it.
            && (prefix != "www." || host.trim_matches('.').contains('.'));
        if is_host {
            return Some(Found {
                link: start..start + link.len(),
                scan_end,
            });
        }
    }
    None
}

/// Length of the address text at the start of `s`. A closing bracket ends
/// it unless it was opened inside: `(see http://a.b/c_(d))`.
fn body_len(s: &str, quoted: bool) -> usize {
    let (mut round, mut square) = (0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' => round += 1,
            '[' => square += 1,
            ')' if round == 0 => return i,
            ']' if square == 0 => return i,
            ')' => round -= 1,
            ']' => square -= 1,
            '\'' if quoted => return i,
            c if ends_link(c) => return i,
            _ => {}
        }
    }
    s.len()
}

/// Characters no address contains. Invisible ones and those that change
/// the writing direction are among them: they could make an address look
/// like another one.
fn ends_link(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || "<>\"`{}|\\^“”„«»".contains(c)
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fffd}')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The address found with the click on the `|` in `s`.
    fn at(s: &str) -> Option<String> {
        let pos = s.find('|').unwrap();
        let s = s.replacen('|', "", 1);
        find(s.as_bytes(), pos, false, false).map(|r| s[r].to_owned())
    }

    #[test]
    fn finds_the_address_under_the_click() {
        let url = Some("https://example.org/a?b=1&c=2#d".to_owned());
        assert_eq!(at("see |https://example.org/a?b=1&c=2#d now"), url);
        assert_eq!(at("see https://exam|ple.org/a?b=1&c=2#d now"), url);
        assert_eq!(at("see https://example.org/a?b=1&c=2#d| now"), url);
        assert_eq!(at("se|e https://example.org/ now"), None);
        assert_eq!(at("see https://example.org/ n|ow"), None);
        assert_eq!(at("http://a.b http://c|.d").as_deref(), Some("http://c.d"));
        assert_eq!(at("HTTP://A|.b").as_deref(), Some("HTTP://A.b"));
        assert_eq!(
            at("http://localhost:80|80").as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(
            at("http://[::1|]:80/x").as_deref(),
            Some("http://[::1]:80/x")
        );
        assert_eq!(
            at("über http://bü|cher.de/ß").as_deref(),
            Some("http://bücher.de/ß")
        );
        // One address inside another is part of it.
        assert_eq!(
            at("http://a.b/?u=http://c|.d").as_deref(),
            Some("http://a.b/?u=http://c.d")
        );
    }

    #[test]
    fn leaves_out_what_surrounds_it() {
        for (s, want) in [
            ("Go to http://a|.b/c.", "http://a.b/c"),
            ("(see http://a|.b/c)", "http://a.b/c"),
            ("http://a|.b/c_(d), e", "http://a.b/c_(d)"),
            ("[x](http://a|.b)[y](http://c.d)", "http://a.b"),
            ("<a href=\"http://a|.b/\">", "http://a.b/"),
            ("url = 'http://a|.b/c';", "http://a.b/c"),
            ("http://a|.b/it's", "http://a.b/it's"),
            ("**http://a|.b**", "http://a.b"),
            ("http://a|.b\u{202e}gro.elpmaxe", "http://a.b"),
        ] {
            assert_eq!(at(s).as_deref(), Some(want), "{s}");
        }
    }

    #[test]
    fn www_and_what_is_no_address() {
        assert_eq!(
            at("www.exam|ple.org/x").as_deref(),
            Some("www.example.org/x")
        );
        for s in [
            "www.|",
            "www.foo|",
            "http://|",
            "http://.|..",
            "xhttp://a|.b",
            "file:///etc|/x",
            "|",
        ] {
            assert_eq!(at(s), None, "{s}");
        }
    }

    #[test]
    fn never_part_of_a_long_address() {
        // Cut at the end.
        assert_eq!(find(b"x http://a.b/ccc", 8, false, true), None);
        assert!(find(b"x http://a.b/ccc yyyy", 8, false, true).is_some());
        // Cut at the start, inside another address.
        assert_eq!(find(b"a?u=http://a.b/ccc", 8, true, false), None);
        assert!(find(b"abc http://a.b/ccc", 8, true, false).is_some());
        // Bytes that are not text end it.
        assert_eq!(find(b"\xff http://a.b/\xffc", 8, false, false), Some(2..13));
    }
}
