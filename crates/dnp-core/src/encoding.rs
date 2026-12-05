//! Encoding and line-ending detection from the first bytes of a file.

use encoding_rs::Encoding;

/// How many bytes to sniff for detection.
const SNIFF: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextEncoding {
    pub encoding: &'static Encoding,
    pub has_bom: bool,
}

impl TextEncoding {
    /// BOM detection only for now; no BOM means UTF-8.
    /// TODO: heuristics for UTF-16 without BOM and legacy 8-bit encodings.
    pub fn detect(bytes: &[u8]) -> Self {
        match Encoding::for_bom(bytes) {
            Some((encoding, _)) => Self {
                encoding,
                has_bom: true,
            },
            None => Self {
                encoding: encoding_rs::UTF_8,
                has_bom: false,
            },
        }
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
}
