//! Encodings and line endings: detecting them from a file's first bytes,
//! decoding to the UTF-8 the editor works in, and encoding back on save.

use std::io::{self, Write};

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};

/// How many bytes to sniff for detection.
const SNIFF: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextEncoding {
    pub encoding: &'static Encoding,
    pub has_bom: bool,
}

/// Encodings offered in the Encoding menu, grouped by script.
pub const CHOICES: &[(&str, &[&str])] = &[
    ("Unicode", &["UTF-8", "UTF-16LE", "UTF-16BE"]),
    (
        "Western European",
        &["windows-1252", "ISO-8859-15", "macintosh"],
    ),
    ("Central European", &["windows-1250", "ISO-8859-2"]),
    (
        "Cyrillic",
        &["windows-1251", "KOI8-R", "KOI8-U", "ISO-8859-5", "IBM866"],
    ),
    ("Greek", &["windows-1253", "ISO-8859-7"]),
    ("Turkish", &["windows-1254"]),
    ("Hebrew", &["windows-1255", "ISO-8859-8"]),
    ("Arabic", &["windows-1256", "ISO-8859-6"]),
    ("Baltic", &["windows-1257", "ISO-8859-13", "ISO-8859-4"]),
    ("Vietnamese", &["windows-1258"]),
    ("Thai", &["windows-874"]),
    ("Japanese", &["Shift_JIS", "EUC-JP"]),
    ("Chinese", &["GBK", "gb18030", "Big5"]),
    ("Korean", &["EUC-KR"]),
];

impl TextEncoding {
    pub const UTF8: Self = Self {
        encoding: UTF_8,
        has_bom: false,
    };

    /// `name` is an encoding label such as "windows-1252".
    pub fn by_name(name: &str, has_bom: bool) -> Option<Self> {
        let encoding = Encoding::for_label(name.as_bytes())?;
        Some(Self {
            encoding,
            has_bom: has_bom && bom_capable(encoding),
        })
    }

    /// Guesses the encoding from the file's first bytes: a BOM wins, then
    /// UTF-16 without one (lots of NUL bytes on one side), then UTF-8 if
    /// the bytes are valid, else the most likely legacy encoding.
    pub fn detect(bytes: &[u8]) -> Self {
        if let Some((encoding, _)) = Encoding::for_bom(bytes) {
            return Self {
                encoding,
                has_bom: true,
            };
        }
        let head = &bytes[..bytes.len().min(SNIFF)];
        if let Some(encoding) = utf16_without_bom(head) {
            return Self {
                encoding,
                has_bom: false,
            };
        }
        let valid = match std::str::from_utf8(head) {
            Ok(_) => true,
            // Cut off mid-character at the end of the sniffed part.
            Err(e) => e.error_len().is_none() && head.len() < bytes.len(),
        };
        if valid {
            return Self::UTF8;
        }
        let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
        detector.feed(head, head.len() == bytes.len());
        Self {
            encoding: detector.guess(None, chardetng::Utf8Detection::Deny),
            has_bom: false,
        }
    }

    /// Whether the text is held as the file's own bytes (UTF-8), rather
    /// than decoded into memory.
    pub fn is_utf8(&self) -> bool {
        self.encoding == UTF_8
    }

    pub fn bom(&self) -> &'static [u8] {
        match (self.has_bom, self.encoding) {
            (false, _) => b"",
            (true, e) if e == UTF_16LE => b"\xFF\xFE",
            (true, e) if e == UTF_16BE => b"\xFE\xFF",
            (true, _) => b"\xEF\xBB\xBF",
        }
    }

    /// Decodes `bytes` (BOM already removed) to UTF-8. The flag says some
    /// bytes were invalid in this encoding and became U+FFFD.
    pub fn decode(&self, bytes: &[u8]) -> (Vec<u8>, bool) {
        let (text, lossy) = self.encoding.decode_without_bom_handling(bytes);
        (text.into_owned().into_bytes(), lossy)
    }

    pub fn label(&self) -> String {
        let name = self.encoding.name();
        if self.has_bom {
            format!("{name} BOM")
        } else {
            name.to_owned()
        }
    }
}

/// UTF-8 and UTF-16 can start with a byte order mark.
pub fn bom_capable(encoding: &Encoding) -> bool {
    encoding == UTF_8 || encoding == UTF_16LE || encoding == UTF_16BE
}

/// UTF-16 text in a Latin script has a NUL in every other byte.
fn utf16_without_bom(head: &[u8]) -> Option<&'static Encoding> {
    let pairs = head.len() / 2;
    if pairs < 8 {
        return None;
    }
    let (mut even, mut odd) = (0, 0);
    for p in head.as_chunks::<2>().0 {
        even += usize::from(p[0] == 0);
        odd += usize::from(p[1] == 0);
    }
    let many = pairs * 2 / 5; // 40%
    let few = pairs / 20; // 5%
    if odd >= many && even <= few {
        Some(UTF_16LE)
    } else if even >= many && odd <= few {
        Some(UTF_16BE)
    } else {
        None
    }
}

/// Encodes the UTF-8 written to it into `target` and passes it on. Text in
/// UTF-8 goes through untouched (invalid bytes included). Fails, rather
/// than writing a substitute, on a character the encoding cannot store.
pub struct EncodingWriter<W: Write> {
    inner: W,
    target: TextEncoding,
    encoder: Option<encoding_rs::Encoder>,
    /// The start of a character cut off at the end of the last write.
    carry: Vec<u8>,
    out: Vec<u8>,
}

impl<W: Write> EncodingWriter<W> {
    pub fn new(mut inner: W, target: TextEncoding) -> io::Result<Self> {
        inner.write_all(target.bom())?;
        let encoding = target.encoding;
        let utf16 = encoding == UTF_16LE || encoding == UTF_16BE;
        Ok(Self {
            inner,
            target,
            encoder: (!target.is_utf8() && !utf16).then(|| encoding.new_encoder()),
            carry: Vec::new(),
            out: Vec::new(),
        })
    }

    fn encode(&mut self, text: &str, last: bool) -> io::Result<()> {
        self.out.clear();
        let encoding = self.target.encoding;
        if encoding == UTF_16LE {
            self.out
                .extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        } else if encoding == UTF_16BE {
            self.out
                .extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        } else if let Some(enc) = &mut self.encoder {
            let mut src = text;
            loop {
                let need = enc
                    .max_buffer_length_from_utf8_without_replacement(src.len())
                    .unwrap_or(src.len() * 4 + 16);
                let at = self.out.len();
                self.out.resize(at + need, 0);
                let (result, read, written) =
                    enc.encode_from_utf8_without_replacement(src, &mut self.out[at..], last);
                self.out.truncate(at + written);
                src = &src[read..];
                match result {
                    encoding_rs::EncoderResult::InputEmpty => break,
                    encoding_rs::EncoderResult::OutputFull => continue,
                    encoding_rs::EncoderResult::Unmappable(c) => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "{} cannot store \"{c}\" (U+{:04X}); \
                                 pick another encoding under Encoding → Convert to",
                                encoding.name(),
                                c as u32,
                            ),
                        ));
                    }
                }
            }
        }
        self.inner.write_all(&self.out)
    }

    /// Writes what is left and returns the inner writer.
    pub fn finish(mut self) -> io::Result<W> {
        if !self.carry.is_empty() && !self.target.is_utf8() {
            return Err(invalid_utf8());
        }
        if self.target.is_utf8() {
            self.inner.write_all(&self.carry)?;
        } else if self.encoder.is_some() {
            self.encode("", true)?;
        }
        Ok(self.inner)
    }
}

fn invalid_utf8() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "the text contains bytes that are not valid UTF-8 and cannot be converted",
    )
}

impl<W: Write> Write for EncodingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.target.is_utf8() {
            return self.inner.write(buf);
        }
        let mut bytes = std::mem::take(&mut self.carry);
        bytes.extend_from_slice(buf);
        let valid = match std::str::from_utf8(&bytes) {
            Ok(_) => bytes.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => return Err(invalid_utf8()),
        };
        // SAFETY-free: just checked to be valid UTF-8 up to `valid`.
        let text = std::str::from_utf8(&bytes[..valid]).expect("checked");
        self.encode(text, false)?;
        self.carry = bytes[valid..].to_vec();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub fn detect(bytes: &[u8]) -> Self {
        let head = &bytes[..bytes.len().min(SNIFF)];
        match memchr::memchr2(b'\n', b'\r', head) {
            Some(i) if head[i] == b'\r' => {
                if head.get(i + 1) == Some(&b'\n') {
                    LineEnding::CrLf
                } else {
                    LineEnding::Cr
                }
            }
            _ => LineEnding::Lf,
        }
    }

    /// The bytes inserted for a new line.
    pub fn as_str(&self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            LineEnding::Lf => "Unix (LF)",
            LineEnding::CrLf => "Windows (CR LF)",
            LineEnding::Cr => "Macintosh (CR)",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_endings() {
        assert_eq!(LineEnding::detect(b"a\nb"), LineEnding::Lf);
        assert_eq!(LineEnding::detect(b"a\r\nb"), LineEnding::CrLf);
        assert_eq!(LineEnding::detect(b"a\rb"), LineEnding::Cr);
        assert_eq!(LineEnding::detect(b"none"), LineEnding::Lf);
    }

    #[test]
    fn bom() {
        assert_eq!(TextEncoding::detect(b"\xEF\xBB\xBFhi").label(), "UTF-8 BOM");
        assert_eq!(TextEncoding::detect(b"\xFF\xFEh\0").label(), "UTF-16LE BOM");
        assert_eq!(TextEncoding::detect(b"plain").label(), "UTF-8");
    }

    #[test]
    fn detects_without_bom() {
        let le: Vec<u8> = "hello world, UTF-16"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let be: Vec<u8> = "hello world, UTF-16"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        assert_eq!(TextEncoding::detect(&le).label(), "UTF-16LE");
        assert_eq!(TextEncoding::detect(&be).label(), "UTF-16BE");
        assert_eq!(TextEncoding::detect("grüße".as_bytes()).label(), "UTF-8");
        let latin1 = b"Gr\xFC\xDFe aus K\xF6ln, sch\xF6ne Gr\xFC\xDFe und \xE4hnliches";
        assert_eq!(TextEncoding::detect(latin1).label(), "windows-1252");
        let cyrillic = encoding_rs::WINDOWS_1251
            .encode("Привет, как дела? Всё хорошо.")
            .0;
        assert_eq!(TextEncoding::detect(&cyrillic).label(), "windows-1251");
    }

    fn encode(text: &str, target: TextEncoding, split: usize) -> io::Result<Vec<u8>> {
        let mut w = EncodingWriter::new(Vec::new(), target)?;
        // Split mid-character to test the carry.
        let (a, b) = text.as_bytes().split_at(split);
        w.write_all(a)?;
        w.write_all(b)?;
        w.finish()
    }

    #[test]
    fn encodes_on_write() {
        let cp1252 = TextEncoding::by_name("windows-1252", false).unwrap();
        assert_eq!(encode("Grüße", cp1252, 3).unwrap(), b"Gr\xFC\xDFe");
        let u16 = TextEncoding::by_name("UTF-16LE", true).unwrap();
        assert_eq!(encode("é", u16, 1).unwrap(), b"\xFF\xFE\xE9\0");
        let u8bom = TextEncoding {
            has_bom: true,
            ..TextEncoding::UTF8
        };
        assert_eq!(encode("é", u8bom, 1).unwrap(), b"\xEF\xBB\xBF\xC3\xA9");
        let err = encode("a € and 日本", cp1252, 1).unwrap_err();
        assert!(err.to_string().contains("U+65E5"), "{err}");
        let sjis = TextEncoding::by_name("Shift_JIS", false).unwrap();
        let bytes = encode("日本語", sjis, 4).unwrap();
        assert_eq!(encoding_rs::SHIFT_JIS.decode(&bytes).0, "日本語");
    }
}
