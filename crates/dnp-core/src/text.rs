//! Byte-level text helpers that tolerate invalid UTF-8.

/// Decodes `bytes` into `(byte offset, char)` pairs. Each invalid byte
/// becomes one U+FFFD, so every char maps back to a definite byte offset.
pub fn decode(bytes: &[u8]) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut base = 0;
    bytes.utf8_chunks().flat_map(move |chunk| {
        let start = base;
        let valid = chunk.valid();
        let invalid_start = start + valid.len();
        base = invalid_start + chunk.invalid().len();
        let valid_chars = valid.char_indices().map(move |(i, c)| (start + i, c));
        let invalid_chars = (invalid_start..base).map(|i| (i, char::REPLACEMENT_CHARACTER));
        valid_chars.chain(invalid_chars)
    })
}

/// Length of the UTF-8 sequence starting at `bytes[0]`, never more than
/// what is present and valid; invalid bytes count as length 1.
pub fn char_len_at(bytes: &[u8]) -> usize {
    let Some(&lead) = bytes.first() else { return 0 };
    let want = match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return 1,
    };
    let have = bytes
        .iter()
        .skip(1)
        .take(want - 1)
        .take_while(|&&b| b & 0xC0 == 0x80)
        .count();
    if have == want - 1 { want } else { 1 }
}

/// Length of the char ending at the end of `bytes` (up to 4 bytes back).
pub fn char_len_before(bytes: &[u8]) -> usize {
    let n = bytes.len();
    for len in (2..=4.min(n)).rev() {
        if char_len_at(&bytes[n - len..]) == len {
            return len;
        }
    }
    usize::from(n > 0)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CharClass {
    Space,
    Word,
    Punct,
}

pub fn class_of(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_with_invalid_bytes() {
        let v: Vec<_> = decode(b"a\xFFb\xC3\xA4").collect();
        assert_eq!(v, vec![(0, 'a'), (1, '\u{FFFD}'), (2, 'b'), (3, 'ä')]);
    }

    #[test]
    fn char_lengths() {
        assert_eq!(char_len_at("ä!".as_bytes()), 2);
        assert_eq!(char_len_at("€".as_bytes()), 3);
        assert_eq!(char_len_at(b"\xE2\x82"), 1); // truncated
        assert_eq!(char_len_before("a€".as_bytes()), 3);
        assert_eq!(char_len_before(b"a\x82"), 1);
        assert_eq!(char_len_before(b""), 0);
    }
}
