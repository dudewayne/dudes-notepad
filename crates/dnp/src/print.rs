//! Printing: the text is laid out as a PDF, which the desktop's print
//! dialog (the xdg print portal) sends to the printer chosen there. Without
//! the portal, the PDF goes to the default printer through CUPS `lp`.

use crate::i18n::tr;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::Write as _;
use std::os::fd::AsFd;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use dnp_core::piece_table::Snapshot;
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::zvariant::{Fd, OwnedObjectPath, OwnedValue, Value};

/// Larger documents are not printed (a 16 MiB text is thousands of pages).
pub const MAX_BYTES: usize = 16 << 20;
const TAB_WIDTH: usize = 4;
/// Text size, in points.
const FONT_SIZE: f32 = 9.0;
const LINE_HEIGHT: f32 = FONT_SIZE * 1.25;
const MM: f32 = 72.0 / 25.4;

/// The editor's monospace font, embedded in the PDF.
const FONT: &[u8] = epaint_default_fonts::HACK_REGULAR;

/// Paper size and margins, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paper {
    pub width: f32,
    pub height: f32,
    pub margin: f32,
}

impl Paper {
    pub const A4: Paper = Paper {
        width: 210.0 * MM,
        height: 297.0 * MM,
        margin: 15.0 * MM,
    };
}

// ----- PDF -------------------------------------------------------------------

/// One printed row: the line number (on a line's first row) and glyphs.
struct Row {
    number: Option<usize>,
    glyphs: Vec<u16>,
}

/// Lays out `snap` as a PDF: a header with `title` and the page number on
/// each page, line numbers, long lines wrapped. `None` if cancelled.
pub fn make_pdf(
    snap: &Snapshot,
    title: &str,
    paper: Paper,
    cancel: &AtomicBool,
) -> Option<Vec<u8>> {
    let face = ttf_parser::Face::parse(FONT, 0).expect("the built-in font parses");
    let upm = f32::from(face.units_per_em());
    let space = face.glyph_index(' ').map_or(0, |g| g.0);
    let advance = f32::from(
        face.glyph_hor_advance(ttf_parser::GlyphId(space))
            .unwrap_or(1229),
    );
    let char_w = advance / upm * FONT_SIZE;
    // Which character each glyph used shows (for copying text out).
    let mut used: BTreeMap<u16, char> = BTreeMap::new();
    let mut glyph = |c: char| -> u16 {
        let g = face.glyph_index(c).map_or(0, |g| g.0);
        used.entry(g).or_insert(c);
        g
    };

    // Rows of text, numbered by line.
    let total_lines = count_lines(snap);
    let digits = total_lines.max(1).ilog10() as usize + 1;
    let gutter = (digits.max(3) + 2) as f32 * char_w;
    let text_w = paper.width - 2.0 * paper.margin - gutter;
    let cols = ((text_w / char_w).floor() as usize).max(10);
    let mut rows: Vec<Row> = Vec::new();
    let mut n = 0;
    let mut stopped = false;
    for_each_line(snap, |line| {
        n += 1;
        if n % 4096 == 0 && cancel.load(Ordering::Relaxed) {
            stopped = true;
            return false;
        }
        let mut glyphs = Vec::new();
        let mut first = true;
        let mut col = 0;
        for (_, c) in dnp_core::text::decode(line) {
            let (c, width) = match c {
                '\t' => (' ', TAB_WIDTH - col % TAB_WIDTH),
                c if c.is_control() => ('\u{FFFD}', 1),
                c => (c, 1),
            };
            let g = glyph(c);
            for _ in 0..width {
                if col == cols {
                    rows.push(Row {
                        number: first.then_some(n),
                        glyphs: std::mem::take(&mut glyphs),
                    });
                    (first, col) = (false, 0);
                }
                glyphs.push(g);
                col += 1;
            }
        }
        rows.push(Row {
            number: first.then_some(n),
            glyphs,
        });
        true
    });
    if stopped {
        return None;
    }

    // Pages: a header, a rule under it, then the rows.
    let ascent = f32::from(face.ascender()) / upm * FONT_SIZE;
    let header_y = paper.height - paper.margin - ascent;
    let rule_y = header_y - FONT_SIZE * 0.6;
    let top_y = rule_y - LINE_HEIGHT * 1.2;
    let per_page = (((top_y - paper.margin) / LINE_HEIGHT).floor() as usize + 1).max(1);
    let pages: Vec<&[Row]> = if rows.is_empty() {
        vec![&[]]
    } else {
        rows.chunks(per_page).collect()
    };
    let count = pages.len();
    let left = paper.margin;
    let text_x = left + gutter;
    let mut streams = Vec::with_capacity(count);
    for (p, page_rows) in pages.iter().enumerate() {
        let mut s = String::new();
        let page_label: Vec<u16> = tr!("Page {n} of {count}", n = p + 1, count = count)
            .chars()
            .map(&mut glyph)
            .collect();
        let title_cols = cols + (gutter / char_w) as usize - page_label.len() - 2;
        let title: Vec<u16> = title.chars().take(title_cols).map(&mut glyph).collect();
        let right_x = paper.width - paper.margin - page_label.len() as f32 * char_w;
        let _ = write!(s, "BT\n/F1 {FONT_SIZE} Tf\n0 g\n");
        show(&mut s, left, header_y, &title);
        show(&mut s, right_x, header_y, &page_label);
        for (k, row) in page_rows.iter().enumerate() {
            let y = top_y - k as f32 * LINE_HEIGHT;
            if let Some(num) = row.number {
                let label: Vec<u16> = num.to_string().chars().map(&mut glyph).collect();
                let x = text_x - (label.len() + 2) as f32 * char_w;
                s.push_str("0.55 g\n");
                show(&mut s, x, y, &label);
                s.push_str("0 g\n");
            }
            show(&mut s, text_x, y, &row.glyphs);
        }
        let right = paper.width - paper.margin;
        let _ = write!(
            s,
            "ET\n0.6 G 0.5 w {left:.2} {rule_y:.2} m {right:.2} {rule_y:.2} l S\n"
        );
        streams.push(s);
    }
    Some(write_pdf(
        &face,
        title,
        paper,
        &streams,
        &used,
        advance / upm * 1000.0,
    ))
}

/// Positions and draws one run of glyphs.
fn show(s: &mut String, x: f32, y: f32, glyphs: &[u16]) {
    if glyphs.is_empty() {
        return;
    }
    let _ = write!(s, "1 0 0 1 {x:.2} {y:.2} Tm <");
    for g in glyphs {
        let _ = write!(s, "{g:04X}");
    }
    s.push_str("> Tj\n");
}

/// Calls `f` with each line (without its line break) until it says stop.
fn for_each_line(snap: &Snapshot, mut f: impl FnMut(&[u8]) -> bool) {
    let mut line: Vec<u8> = Vec::new();
    let mut pos = 0;
    let len = snap.len();
    while pos < len {
        let chunk = snap.chunk_at(pos);
        if chunk.is_empty() {
            break;
        }
        pos += chunk.len();
        let mut rest = chunk;
        while let Some(i) = rest.iter().position(|&b| b == b'\n') {
            line.extend_from_slice(&rest[..i]);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if !f(&line) {
                return;
            }
            line.clear();
            rest = &rest[i + 1..];
        }
        line.extend_from_slice(rest);
    }
    // The last line, unless the text ends with a line break (or is empty).
    if !line.is_empty() {
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        f(&line);
    }
}

fn count_lines(snap: &Snapshot) -> usize {
    let mut n = 0;
    for_each_line(snap, |_| {
        n += 1;
        true
    });
    n
}

/// The PDF file: the font (whole, as a CID font addressed by glyph id),
/// a map from glyphs back to text, and one content stream per page.
fn write_pdf(
    face: &ttf_parser::Face,
    title: &str,
    paper: Paper,
    streams: &[String],
    used: &BTreeMap<u16, char>,
    width: f32,
) -> Vec<u8> {
    let upm = f32::from(face.units_per_em());
    let scale = |v: i16| (f32::from(v) / upm * 1000.0).round() as i32;
    let bbox = face.global_bounding_box();
    let mut out: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = Vec::new();
    let mut obj = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        let _ = writeln!(out, "{} 0 obj", offsets.len());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    let stream = |dict: &str, data: &[u8]| -> Vec<u8> {
        let mut v = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        v.extend_from_slice(data);
        v.extend_from_slice(b"\nendstream");
        v
    };
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let n_pages = streams.len();
    let first_page = 9;
    let kids: String = (0..n_pages)
        .map(|i| format!("{} 0 R", first_page + 2 * i))
        .collect::<Vec<_>>()
        .join(" ");
    // 1 catalog, 2 pages, 3-7 font, 8 info, then page and content pairs.
    obj(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    obj(
        &mut out,
        format!("<< /Type /Pages /Kids [{kids}] /Count {n_pages} >>").as_bytes(),
    );
    obj(
        &mut out,
        b"<< /Type /Font /Subtype /Type0 /BaseFont /Hack-Regular /Encoding /Identity-H \
          /DescendantFonts [4 0 R] /ToUnicode 7 0 R >>",
    );
    obj(
        &mut out,
        format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Hack-Regular \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /FontDescriptor 5 0 R /DW {} /CIDToGIDMap /Identity >>",
            width.round()
        )
        .as_bytes(),
    );
    obj(
        &mut out,
        format!(
            "<< /Type /FontDescriptor /FontName /Hack-Regular /Flags 33 \
             /FontBBox [{} {} {} {}] /ItalicAngle 0 /Ascent {} /Descent {} \
             /CapHeight {} /StemV 80 /FontFile2 6 0 R >>",
            scale(bbox.x_min),
            scale(bbox.y_min),
            scale(bbox.x_max),
            scale(bbox.y_max),
            scale(face.ascender()),
            scale(face.descender()),
            scale(face.capital_height().unwrap_or(face.ascender())),
        )
        .as_bytes(),
    );
    obj(&mut out, &stream(&format!("/Length1 {}", FONT.len()), FONT));
    obj(&mut out, &stream("", to_unicode(used).as_bytes()));
    obj(
        &mut out,
        format!("<< /Title <{}> /Creator (dnp) >>", utf16_hex(title)).as_bytes(),
    );
    for (i, s) in streams.iter().enumerate() {
        obj(
            &mut out,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.2} {:.2}] \
                 /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
                paper.width,
                paper.height,
                first_page + 2 * i + 1
            )
            .as_bytes(),
        );
        obj(&mut out, &stream("", s.as_bytes()));
    }
    let xref = out.len();
    let _ = write!(out, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for o in &offsets {
        let _ = writeln!(out, "{o:010} 00000 n ");
    }
    let _ = write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R /Info 8 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len() + 1
    );
    out
}

/// A CMap from glyph ids to the characters they show.
fn to_unicode(used: &BTreeMap<u16, char>) -> String {
    let mut s = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    let pairs: Vec<_> = used.iter().filter(|(g, _)| **g != 0).collect();
    for block in pairs.chunks(100) {
        let _ = writeln!(s, "{} beginbfchar", block.len());
        for (g, c) in block {
            let _ = writeln!(s, "<{g:04X}> <{}>", utf16_hex_char(**c));
        }
        s.push_str("endbfchar\n");
    }
    s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    s
}

fn utf16_hex_char(c: char) -> String {
    let mut buf = [0u16; 2];
    c.encode_utf16(&mut buf)
        .iter()
        .map(|u| format!("{u:04X}"))
        .collect()
}

fn utf16_hex(text: &str) -> String {
    let mut s = String::from("FEFF");
    for u in text.encode_utf16() {
        let _ = write!(s, "{u:04X}");
    }
    s
}

// ----- sending it to a printer -----------------------------------------------

/// How printing ended, as said in the status bar.
pub fn print(snap: Snapshot, title: &str) -> String {
    let cancel = AtomicBool::new(false);
    match portal_print(&snap, title, &cancel) {
        Ok(msg) => msg,
        Err(PortalError::Missing(why)) => match lp_print(&snap, title, &cancel) {
            Ok(msg) => msg,
            Err(e) => tr!(
                "Cannot print: no print dialog ({why}), and {error}",
                why = why,
                error = e
            ),
        },
        Err(PortalError::Failed(e)) => tr!("Printing failed: {error}", error = e),
    }
}

enum PortalError {
    /// No print portal: fall back to `lp`.
    Missing(String),
    Failed(String),
}

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";
const PRINT: &str = "org.freedesktop.portal.Print";

/// The desktop's print dialog, then printing there.
fn portal_print(snap: &Snapshot, title: &str, cancel: &AtomicBool) -> Result<String, PortalError> {
    let missing = |e: zbus::Error| PortalError::Missing(e.to_string());
    let failed = |e: zbus::Error| PortalError::Failed(e.to_string());
    let conn = Connection::session().map_err(missing)?;
    let proxy = Proxy::new(&conn, DESKTOP, DESKTOP_PATH, PRINT).map_err(missing)?;

    // The dialog: printer, copies, paper...
    let token = new_token();
    let options = HashMap::from([
        ("handle_token", Value::from(token.as_str())),
        ("modal", Value::from(true)),
    ]);
    let empty: HashMap<&str, Value> = HashMap::new();
    let responses = listen(&conn, &token).map_err(missing)?;
    let reply: Result<OwnedObjectPath, _> = proxy.call(
        "PreparePrint",
        &("", title, empty.clone(), empty.clone(), options),
    );
    reply.map_err(missing)?;
    let (code, results) = response(responses).map_err(failed)?;
    if code != 0 {
        return Ok(tr!("Printing cancelled").to_owned());
    }
    let Some(print_token) = results.get("token").and_then(|v| u32::try_from(v).ok()) else {
        return Err(PortalError::Failed(
            "the print dialog gave no token".to_owned(),
        ));
    };
    let paper = results
        .get("page-setup")
        .and_then(|v| HashMap::<String, OwnedValue>::try_from(v.try_clone().ok()?).ok())
        .map_or(Paper::A4, |setup| paper_of(&setup));

    let Some(pdf) = make_pdf(snap, title, paper, cancel) else {
        return Ok(tr!("Printing cancelled").to_owned());
    };
    let mut file = tempfile::tempfile().map_err(|e| PortalError::Failed(e.to_string()))?;
    file.write_all(&pdf)
        .map_err(|e| PortalError::Failed(e.to_string()))?;
    use std::io::Seek;
    file.rewind()
        .map_err(|e| PortalError::Failed(e.to_string()))?;

    let token = new_token();
    let options = HashMap::from([
        ("handle_token", Value::from(token.as_str())),
        ("token", Value::from(print_token)),
        ("modal", Value::from(true)),
    ]);
    let responses = listen(&conn, &token).map_err(failed)?;
    let reply: Result<OwnedObjectPath, _> =
        proxy.call("Print", &("", title, Fd::from(file.as_fd()), options));
    reply.map_err(failed)?;
    let (code, _) = response(responses).map_err(failed)?;
    Ok(match code {
        0 => tr!("Sent to the printer").to_owned(),
        1 => tr!("Printing cancelled").to_owned(),
        _ => tr!("Printing failed").to_owned(),
    })
}

/// Paper size and margins from the dialog's page setup (millimetres).
fn paper_of(setup: &HashMap<String, OwnedValue>) -> Paper {
    let mm = |k: &str| {
        setup
            .get(k)
            .and_then(|v| f64::try_from(v).ok())
            .map(|v| v as f32)
    };
    let (Some(w), Some(h)) = (mm("Width"), mm("Height")) else {
        return Paper::A4;
    };
    let landscape = setup
        .get("Orientation")
        .and_then(|v| <&str>::try_from(v).ok())
        .is_some_and(|o| o.contains("landscape"));
    let (w, h) = if landscape { (h, w) } else { (w, h) };
    let margin = ["MarginTop", "MarginBottom", "MarginLeft", "MarginRight"]
        .iter()
        .filter_map(|k| mm(k))
        .fold(10.0f32, f32::max)
        .min(30.0);
    if w < 50.0 || h < 50.0 {
        return Paper::A4;
    }
    Paper {
        width: w * MM,
        height: h * MM,
        margin: margin * MM,
    }
}

fn new_token() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("dnp{}_{}", std::process::id(), t.as_nanos())
}

/// Starts listening for the Response of the request made with `token`
/// (before the call, so it cannot be missed).
fn listen(conn: &Connection, token: &str) -> zbus::Result<MessageIterator> {
    let sender = conn
        .unique_name()
        .map(|n| n.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    let path = format!("{DESKTOP_PATH}/request/{sender}/{token}");
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Request")?
        .member("Response")?
        .path(path)?
        .build();
    MessageIterator::for_match_rule(rule, conn, Some(4))
}

fn response(mut it: MessageIterator) -> zbus::Result<(u32, HashMap<String, OwnedValue>)> {
    let msg = it
        .next()
        .ok_or_else(|| zbus::Error::Failure("the portal closed".to_owned()))??;
    msg.body().deserialize()
}

/// The default printer, through CUPS.
fn lp_print(snap: &Snapshot, title: &str, cancel: &AtomicBool) -> Result<String, String> {
    let pdf = make_pdf(snap, title, Paper::A4, cancel).ok_or(tr!("printing was cancelled"))?;
    let mut file = tempfile::Builder::new()
        .prefix("dnp-print-")
        .suffix(".pdf")
        .tempfile()
        .map_err(|e| e.to_string())?;
    file.write_all(&pdf).map_err(|e| e.to_string())?;
    let out = Command::new("lp")
        .arg("-t")
        .arg(title)
        .arg(file.path())
        .output()
        .map_err(|e| tr!("lp could not run ({error})", error = e))?;
    if out.status.success() {
        Ok(tr!("Sent to the default printer (lp)").to_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(tr!("lp failed: {error}", error = err.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dnp_core::PieceTable;

    fn pdf_of(text: &str) -> String {
        let snap = PieceTable::from_bytes(text.as_bytes()).snapshot();
        let pdf = make_pdf(&snap, "t.txt", Paper::A4, &AtomicBool::new(false)).unwrap();
        String::from_utf8_lossy(&pdf).into_owned()
    }

    #[test]
    fn pages_follow_the_text() {
        let one = pdf_of("hello\tworld\n");
        assert!(one.starts_with("%PDF-1.4") && one.ends_with("%%EOF\n"));
        assert!(one.contains("/Count 1 "));
        // About 66 rows fit on A4 at 9 points.
        let many = "line\n".repeat(200);
        let pdf = pdf_of(&many);
        let pages: usize = pdf
            .split("/Count ")
            .nth(1)
            .and_then(|s| s.split(' ').next())
            .and_then(|n| n.parse().ok())
            .unwrap();
        assert!((3..=4).contains(&pages), "{pages}");
        // Empty text still makes one page.
        assert!(pdf_of("").contains("/Count 1 "));
    }

    #[test]
    fn xref_offsets_point_at_objects() {
        let snap = PieceTable::from_bytes(b"a\nb\n").snapshot();
        let pdf = make_pdf(&snap, "t", Paper::A4, &AtomicBool::new(false)).unwrap();
        let find = |pat: &[u8]| pdf.windows(pat.len()).rposition(|w| w == pat).unwrap();
        let xref = find(b"xref\n0 ");
        let tail = String::from_utf8(pdf[xref..].to_vec()).unwrap();
        let start: usize = tail
            .split("startxref\n")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(start, xref);
        let entries: Vec<&str> = tail
            .lines()
            .skip(3)
            .take_while(|l| l.ends_with(" n "))
            .collect();
        assert!(entries.len() >= 10);
        for (k, line) in entries.iter().enumerate() {
            let off: usize = line[..10].parse().unwrap();
            assert!(
                pdf[off..].starts_with(format!("{} 0 obj", k + 1).as_bytes()),
                "object {}",
                k + 1
            );
        }
    }

    #[test]
    fn long_lines_wrap_under_one_number() {
        let rows = |text: &str| {
            let snap = PieceTable::from_bytes(text.as_bytes()).snapshot();
            let mut n = 0;
            for_each_line(&snap, |_| {
                n += 1;
                true
            });
            n
        };
        assert_eq!(rows("a\r\nb"), 2);
        assert_eq!(rows("a\n\n"), 2);
        let pdf = pdf_of(&format!("{}\nend\n", "x".repeat(300)));
        // Line 1 takes three rows, but only "1" and "2" are numbered.
        assert_eq!(pdf.matches("0.55 g").count(), 2);
    }
}
