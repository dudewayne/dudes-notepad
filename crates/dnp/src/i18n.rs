//! Interface languages. The English text in the code is the key: `tr!`
//! looks it up in the current language's table (`i18n/<code>.tsv`), and
//! falls back to the English text where a translation is missing.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// The interface languages, English first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiLang {
    En,
    De,
    Fr,
    Es,
    It,
    Pt,
}

impl UiLang {
    pub const ALL: [UiLang; 6] = [Self::En, Self::De, Self::Fr, Self::Es, Self::It, Self::Pt];

    /// The code stored in the settings ("de").
    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::It => "it",
            Self::Pt => "pt",
        }
    }

    /// The language's name in itself.
    pub fn name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::De => "Deutsch",
            Self::Fr => "Français",
            Self::Es => "Español",
            Self::It => "Italiano",
            Self::Pt => "Português",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.code() == code)
    }

    /// The desktop's language (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`,
    /// as gettext reads them), if dnp has it; else English.
    pub fn of_system() -> Self {
        static SYSTEM: OnceLock<UiLang> = OnceLock::new();
        *SYSTEM.get_or_init(Self::read_system)
    }

    fn read_system() -> Self {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let wanted = get("LANGUAGE")
            .or_else(|| get("LC_ALL"))
            .or_else(|| get("LC_MESSAGES"))
            .or_else(|| get("LANG"))
            .unwrap_or_default();
        Self::from_locale(&wanted)
    }

    /// The first language dnp has in a locale string or a `LANGUAGE` list
    /// ("de_AT.UTF-8", "pt_BR:pt:en").
    pub fn from_locale(s: &str) -> Self {
        s.split(':')
            .filter_map(|l| {
                let code = l.split(['_', '.', '@', '-']).next()?;
                Self::from_code(&code.to_ascii_lowercase())
            })
            .next()
            .unwrap_or(Self::En)
    }

    fn table(self) -> &'static str {
        match self {
            Self::En => "",
            Self::De => include_str!("i18n/de.tsv"),
            Self::Fr => include_str!("i18n/fr.tsv"),
            Self::Es => include_str!("i18n/es.tsv"),
            Self::It => include_str!("i18n/it.tsv"),
            Self::Pt => include_str!("i18n/pt.tsv"),
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Sets the interface language (applies from the next frame on).
pub fn set(lang: UiLang) {
    let i = UiLang::ALL.iter().position(|&l| l == lang).unwrap_or(0);
    CURRENT.store(i as u8, Ordering::Relaxed);
}

pub fn current() -> UiLang {
    UiLang::ALL[usize::from(CURRENT.load(Ordering::Relaxed)).min(UiLang::ALL.len() - 1)]
}

/// Lines "English<TAB>Translation"; `#` starts a comment line; `\n` and
/// `\t` are a line break and a tab.
fn parse(table: &'static str) -> HashMap<&'static str, String> {
    let unescape = |s: &str| s.replace("\\n", "\n").replace("\\t", "\t");
    table
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t'))
        .map(|(k, v)| (k, unescape(v)))
        .collect()
}

fn tables() -> &'static [HashMap<&'static str, String>] {
    static TABLES: OnceLock<Vec<HashMap<&'static str, String>>> = OnceLock::new();
    TABLES.get_or_init(|| UiLang::ALL.iter().map(|l| parse(l.table())).collect())
}

/// `english` in the current language. Keys in the tables are written with
/// `\n` for line breaks, as in the code.
pub fn t(english: &'static str) -> &'static str {
    let lang = current();
    if lang == UiLang::En {
        return english;
    }
    let i = lang as usize;
    let key = if english.contains('\n') {
        std::borrow::Cow::Owned(english.replace('\n', "\\n"))
    } else {
        std::borrow::Cow::Borrowed(english)
    };
    match tables()[i].get(&*key) {
        Some(v) => v.as_str(),
        None => english,
    }
}

/// A shortcut as the current language writes it ("Strg+S" in German).
pub fn keys(english: &str) -> String {
    match current() {
        UiLang::De => english
            .replace("Ctrl", "Strg")
            .replace("Shift", "Umschalt")
            .replace("Space", "Leertaste")
            .replace("Wheel Up", "Mausrad hoch")
            .replace("Wheel Down", "Mausrad runter"),
        UiLang::Fr => english
            .replace("Shift", "Maj")
            .replace("Space", "Espace")
            .replace("Wheel Up", "molette haut")
            .replace("Wheel Down", "molette bas"),
        UiLang::Es => english
            .replace("Shift", "Mayús")
            .replace("Space", "Espacio")
            .replace("Wheel Up", "rueda arriba")
            .replace("Wheel Down", "rueda abajo"),
        UiLang::It => english
            .replace("Shift", "Maiusc")
            .replace("Space", "Spazio")
            .replace("Wheel Up", "rotellina su")
            .replace("Wheel Down", "rotellina giù"),
        UiLang::Pt => english
            .replace("Space", "Espaço")
            .replace("Wheel Up", "roda para cima")
            .replace("Wheel Down", "roda para baixo"),
        UiLang::En => english.to_owned(),
    }
}

/// `tr!("Save")` is "Save" in the interface language; with values,
/// `tr!("Saved {name}", name = n)` fills them in (a `String` then).
macro_rules! tr {
    ($s:literal) => {
        $crate::i18n::t($s)
    };
    ($s:literal, $($k:ident = $v:expr),+ $(,)?) => {{
        let mut out = $crate::i18n::t($s).to_owned();
        $(
            out = out.replace(concat!("{", stringify!($k), "}"), &$v.to_string());
        )+
        out
    }};
}
pub(crate) use tr;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `tr!("…")` text in the source, as the tables write it.
    fn keys_in_source() -> Vec<String> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let mut files = Vec::new();
        let mut dirs = vec![std::path::PathBuf::from(dir)];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("i18n.rs") {
                    files.push(p);
                }
            }
        }
        let mut keys = Vec::new();
        for f in files {
            let src = std::fs::read_to_string(&f).unwrap();
            let mut rest = src.as_str();
            while let Some(i) = rest.find("tr!(") {
                // A whole word: not the end of include_str!( and the like.
                let word = !rest[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                rest = &rest[i + 4..];
                if !word {
                    continue;
                }
                let body = rest.trim_start();
                // `tr!(` in this file's docs and macro, not a call.
                let Some(lit) = body.strip_prefix('"') else {
                    continue;
                };
                keys.push(rust_string(lit));
            }
        }
        keys.sort();
        keys.dedup();
        keys
    }

    /// The value of a Rust string literal starting after its opening quote,
    /// with line breaks written `\n` as in the tables.
    fn rust_string(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => out.push_str("\\n"),
                    Some('t') => out.push_str("\\t"),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    // A line continuation: the break and the indent go.
                    Some('\n') => {
                        while chars.peek().is_some_and(|c| c.is_whitespace()) {
                            chars.next();
                        }
                    }
                    Some(o) => out.push(o),
                    None => break,
                },
                c => out.push(c),
            }
        }
        out
    }

    #[test]
    fn every_text_is_translated() {
        let keys = keys_in_source();
        assert!(keys.len() > 200, "{} keys found", keys.len());
        for lang in &UiLang::ALL[1..] {
            let table = parse(lang.table());
            let missing: Vec<_> = keys
                .iter()
                .filter(|k| !table.contains_key(k.as_str()))
                .collect();
            assert!(missing.is_empty(), "{}: missing {missing:#?}", lang.code());
            let unused: Vec<_> = table
                .keys()
                .filter(|k| !keys.iter().any(|x| x == *k))
                .collect();
            assert!(
                unused.is_empty(),
                "{}: not in the code {unused:#?}",
                lang.code()
            );
            // A value to fill in must survive the translation.
            for k in &keys {
                for name in k
                    .split('{')
                    .skip(1)
                    .filter_map(|s| s.split_once('}'))
                    .map(|p| p.0)
                {
                    let slot = format!("{{{name}}}");
                    assert!(
                        table[k.as_str()].contains(&slot),
                        "{}: {k:?} lost {slot}",
                        lang.code()
                    );
                }
            }
        }
    }

    #[test]
    fn languages_come_from_the_locale() {
        assert_eq!(UiLang::from_locale("de_AT.UTF-8"), UiLang::De);
        assert_eq!(UiLang::from_locale("pt_BR:pt:en"), UiLang::Pt);
        assert_eq!(UiLang::from_locale("nl_NL:fr"), UiLang::Fr);
        assert_eq!(UiLang::from_locale("C.UTF-8"), UiLang::En);
        assert_eq!(UiLang::from_locale(""), UiLang::En);
    }
}
