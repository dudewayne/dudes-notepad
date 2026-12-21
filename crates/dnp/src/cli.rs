//! The command line: `dnp [OPTIONS] [FILE...]`.
//!
//! Options follow Notepad++ where it has one (`-n42`, `-c5`, `-lpython`),
//! with long GNU-style spellings too (`--line 42`, `--line=42`).

use std::ffi::OsString;
use std::path::PathBuf;

/// What to open, in this window or (handed over) in a running one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenRequest {
    pub files: Vec<PathBuf>,
    /// Text read from standard input (`-`), for a new tab.
    pub stdin: Option<Vec<u8>>,
    /// 1-based line to put the cursor on.
    pub line: Option<usize>,
    /// 1-based column (character) on that line.
    pub column: Option<usize>,
    /// Language to highlight the opened files as, as given (checked).
    pub lang: Option<String>,
}

impl OpenRequest {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.stdin.is_none()
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub open: OpenRequest,
    /// `-` was given: read standard input.
    pub read_stdin: bool,
    pub new_instance: bool,
    pub no_session: bool,
    /// A window of its own that saves nothing about what is done in it.
    pub private: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Args),
    Help,
    Version,
}

/// Whether `name` is a language `--lang` accepts.
pub fn known_lang(name: &str) -> bool {
    is_plain(name) || dnp_syntax::lookup(name).is_some()
}

/// `--lang` names meaning no highlighting.
pub fn is_plain(name: &str) -> bool {
    ["plain", "text", "txt", "none"]
        .iter()
        .any(|p| p.eq_ignore_ascii_case(name.trim()))
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let mut a = Args::default();
    let mut args = args.into_iter();
    let mut options_done = false;
    while let Some(arg) = args.next() {
        let Some(s) = arg.to_str().filter(|_| !options_done) else {
            a.open.files.push(arg.into());
            continue;
        };
        // An option's value: glued (-n42, --line=42) or the next argument.
        let mut value = |name: &str, glued: Option<&str>| -> Result<String, String> {
            match glued {
                Some(v) if !v.is_empty() => Ok(v.to_owned()),
                _ => args
                    .next()
                    .and_then(|v| v.into_string().ok())
                    .ok_or_else(|| format!("{name} needs a value")),
            }
        };
        let number = |name: &str, v: String| -> Result<usize, String> {
            v.parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| format!("{name} needs a number from 1 up, not \"{v}\""))
        };
        let (key, glued) = match s.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k, Some(v)),
            _ => (s, None),
        };
        match key {
            "--" => options_done = true,
            "-" => a.read_stdin = true,
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--new-instance" | "-multiInst" => a.new_instance = true,
            "--no-session" | "-nosession" => a.no_session = true,
            "--private" => a.private = true,
            "-n" | "--line" => a.open.line = Some(number("--line", value(key, glued)?)?),
            "-c" | "--column" => a.open.column = Some(number("--column", value(key, glued)?)?),
            "-l" | "--lang" => {
                let v = value(key, glued)?;
                if !known_lang(&v) {
                    return Err(format!("unknown language \"{v}\" (see dnp --help)"));
                }
                a.open.lang = Some(v);
            }
            _ if key.starts_with("--") => return Err(format!("unknown option {key}")),
            // Notepad++ style, value glued on: -n42, -c5, -lpython.
            _ if key.len() > 2 && key.starts_with("-n") => {
                a.open.line = Some(number("-n", key[2..].to_owned())?);
            }
            _ if key.len() > 2 && key.starts_with("-c") => {
                a.open.column = Some(number("-c", key[2..].to_owned())?);
            }
            _ if key.len() > 2 && key.starts_with("-l") => {
                let v = &key[2..];
                if !known_lang(v) {
                    return Err(format!("unknown language \"{v}\" (see dnp --help)"));
                }
                a.open.lang = Some(v.to_owned());
            }
            _ if key.starts_with('-') => return Err(format!("unknown option {key}")),
            _ => a.open.files.push(arg.into()),
        }
    }
    Ok(Command::Run(a))
}

pub fn help() -> String {
    let langs: Vec<&str> = dnp_syntax::names().collect();
    format!(
        "\
{title} {version}

Usage: dnp [OPTIONS] [FILE...]

Opens the files in the running dnp window, or starts one.

Options:
  -n, --line N        Put the cursor on line N (also -nN)
  -c, --column N      ... and on column N of that line (also -cN)
  -l, --lang NAME     Highlight the files as NAME: a language or a file
                      extension (rust, rs, py, c++), or plain (also -lNAME)
  -                   Read standard input into a new tab
      --new-instance  Open a separate window, not the running one
      --no-session    Start without the last session and leave it as it
                      is; unsaved changes are asked about on exit
      --private       Open a private window: no recent files, session,
                      backups or settings are saved
  -h, --help          Show this help
  -V, --version       Show the version
  --                  Treat everything after this as file names

Languages: {langs}

Examples:
  dnp notes.txt
  dnp -n120 -c8 src/main.rs
  journalctl -b | dnp -
",
        title = crate::APP_TITLE,
        version = env!("CARGO_PKG_VERSION"),
        langs = langs.join(", "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Args, String> {
        match parse(args.iter().map(OsString::from))? {
            Command::Run(a) => Ok(a),
            other => Err(format!("{other:?}")),
        }
    }

    #[test]
    fn files_and_line_options() {
        let a = run(&["a.txt", "-n", "42", "--column=7", "b.rs"]).unwrap();
        assert_eq!(
            a.open.files,
            [PathBuf::from("a.txt"), PathBuf::from("b.rs")]
        );
        assert_eq!((a.open.line, a.open.column), (Some(42), Some(7)));
        // Notepad++ spellings.
        let a = run(&["-n12", "-c3", "-lpython", "-multiInst", "-nosession", "x"]).unwrap();
        assert_eq!((a.open.line, a.open.column), (Some(12), Some(3)));
        assert_eq!(a.open.lang.as_deref(), Some("python"));
        assert!(a.new_instance && a.no_session);
        let a = run(&["--line", "5", "--lang", "rs", "--new-instance"]).unwrap();
        assert_eq!(a.open.line, Some(5));
        assert!(a.new_instance && !a.no_session && !a.private);
        assert!(run(&["--private", "x"]).unwrap().private);
    }

    #[test]
    fn stdin_and_end_of_options() {
        let a = run(&["-", "--", "-n", "--help"]).unwrap();
        assert!(a.read_stdin);
        assert_eq!(a.open.files, [PathBuf::from("-n"), PathBuf::from("--help")]);
        assert_eq!(a.open.line, None);
    }

    #[test]
    fn help_version_and_mistakes() {
        let cmd = |args: &[&str]| parse(args.iter().map(OsString::from));
        assert_eq!(cmd(&["--help"]), Ok(Command::Help));
        assert_eq!(cmd(&["x", "-V"]), Ok(Command::Version));
        assert!(cmd(&["-n"]).unwrap_err().contains("needs a value"));
        assert!(cmd(&["-n", "0"]).unwrap_err().contains("from 1 up"));
        assert!(cmd(&["--line=abc"]).unwrap_err().contains("from 1 up"));
        assert!(
            cmd(&["--lang", "cobol"])
                .unwrap_err()
                .contains("unknown language")
        );
        assert!(
            cmd(&["--frobnicate"])
                .unwrap_err()
                .contains("unknown option")
        );
        assert!(cmd(&["-x"]).unwrap_err().contains("unknown option"));
        assert!(known_lang("Plain") && known_lang("C++") && !known_lang("cobol"));
    }

    /// assets/dnp.1 describes every option that --help lists.
    #[test]
    fn manpage_has_every_option() {
        let man = include_str!("../../../assets/dnp.1").replace("\\-", "-");
        // Option names alone: "-nN" and "--line=42" become "-n", "--line".
        let name = |w: &str| {
            w.trim_end_matches(|c: char| c.is_ascii_uppercase() || ".)=".contains(c))
                .to_owned()
        };
        let options: Vec<String> = help()
            .lines()
            .filter(|l| l.trim_start().starts_with('-'))
            .flat_map(|l| {
                l.split([' ', ',', '('])
                    .filter(|w| w.starts_with('-'))
                    .map(name)
            })
            .collect();
        assert!(options.len() > 10, "{options:?}");
        let words: Vec<String> = man
            .split(|c: char| c.is_whitespace() || ",()".contains(c))
            .map(name)
            .collect();
        for o in options {
            assert!(words.contains(&o), "dnp.1 lacks {o}");
        }
    }
}
