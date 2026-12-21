//! Every command with a keyboard shortcut, its default keys, and the keys
//! chosen instead in Edit → Preferences → Shortcuts.
//!
//! Commands of the text itself (Undo, Delete Line, …) only work while the
//! text has the keyboard, so a text field keeps its own Ctrl+Z. The editor
//! knows them by their default keys alone: [`Shortcuts::translate`] turns
//! the chosen keys into those. Macros therefore record the default keys and
//! play the same after a shortcut was changed.

use std::collections::BTreeMap;

use eframe::egui::{Event, Key, Modifiers};
use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// A key with its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: Key,
}

const fn chord(ctrl: bool, alt: bool, shift: bool, key: Key) -> Chord {
    Chord {
        ctrl,
        alt,
        shift,
        key,
    }
}
const fn plain(key: Key) -> Chord {
    chord(false, false, false, key)
}
const fn shift(key: Key) -> Chord {
    chord(false, false, true, key)
}
const fn ctrl(key: Key) -> Chord {
    chord(true, false, false, key)
}
const fn ctrl_shift(key: Key) -> Chord {
    chord(true, false, true, key)
}
const fn alt(key: Key) -> Chord {
    chord(false, true, false, key)
}

/// Why keys cannot be a shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// They would type text or move the cursor.
    NeedsModifier,
    /// They always do the same: the clipboard, moving by words, …
    Fixed,
}

impl Chord {
    /// The keys of a key press.
    pub fn new(key: Key, m: Modifiers) -> Self {
        // These need Shift on many keyboards; it says nothing more there.
        let shifted = matches!(
            key,
            Key::Plus
                | Key::Questionmark
                | Key::Exclamationmark
                | Key::Colon
                | Key::Pipe
                | Key::OpenCurlyBracket
                | Key::CloseCurlyBracket
        );
        Self {
            ctrl: m.ctrl || m.command,
            alt: m.alt,
            shift: m.shift && !shifted,
            key,
        }
    }

    /// Alt+Z also arrives as a typed "z" on X11; with Ctrl nothing does.
    fn may_type(self) -> bool {
        self.alt && !self.ctrl
    }

    fn event(self) -> Event {
        Event::Key {
            key: self.key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                alt: self.alt,
                ctrl: self.ctrl,
                shift: self.shift,
                mac_cmd: false,
                command: self.ctrl,
            },
        }
    }

    /// "Ctrl+Shift+Up", as kept in the settings file.
    fn to_text(self) -> String {
        self.written(self.key.name())
    }

    fn written(self, key: &str) -> String {
        let mut s = String::new();
        for (on, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if on {
                s.push_str(name);
            }
        }
        s + key
    }

    fn from_text(mut s: &str) -> Option<Self> {
        let mut m = Modifiers::NONE;
        loop {
            if let Some(r) = s.strip_prefix("Ctrl+") {
                (m.ctrl, s) = (true, r);
            } else if let Some(r) = s.strip_prefix("Alt+") {
                (m.alt, s) = (true, r);
            } else if let Some(r) = s.strip_prefix("Shift+") {
                (m.shift, s) = (true, r);
            } else {
                return Key::from_name(s).map(|k| Self::new(k, m));
            }
        }
    }

    /// As the menus show it, in the interface language.
    pub fn shown(self) -> String {
        let key = match self.key {
            Key::ArrowUp => "↑",
            Key::ArrowDown => "↓",
            Key::ArrowLeft => "←",
            Key::ArrowRight => "→",
            Key::Plus => "+",
            Key::Minus => "-",
            Key::Equals => "=",
            Key::Comma => ",",
            Key::Period => ".",
            Key::Semicolon => ";",
            Key::Colon => ":",
            Key::Slash => "/",
            Key::Backslash => "\\",
            Key::Pipe => "|",
            Key::Questionmark => "?",
            Key::Exclamationmark => "!",
            Key::OpenBracket => "[",
            Key::CloseBracket => "]",
            Key::OpenCurlyBracket => "{",
            Key::CloseCurlyBracket => "}",
            Key::Backtick => "`",
            Key::Quote => "'",
            k => k.name(),
        };
        crate::i18n::keys(&self.written(key))
    }

    /// Whether a command may use these keys.
    pub fn check(self) -> Result<(), Refusal> {
        let Self {
            ctrl,
            alt,
            shift,
            key,
        } = self;
        if !ctrl && !alt {
            return if is_function(key) {
                Ok(())
            } else {
                Err(Refusal::NeedsModifier)
            };
        }
        let fixed = match key {
            Key::Escape => true,
            Key::C | Key::X | Key::V => ctrl && !alt && !shift,
            // By words and to the ends of the file; Ctrl+↑/↓ scroll.
            Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End => {
                (ctrl && !alt) || (alt && shift && !ctrl)
            }
            Key::Backspace | Key::Delete => ctrl && !alt,
            // Alt+Shift+arrows select columns.
            Key::ArrowUp | Key::ArrowDown => (ctrl && !alt && !shift) || (alt && shift && !ctrl),
            _ => false,
        };
        if fixed { Err(Refusal::Fixed) } else { Ok(()) }
    }
}

fn is_function(key: Key) -> bool {
    let n = key.name();
    n.strip_prefix('F')
        .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

/// Keys that type a character.
fn is_printing(key: Key) -> bool {
    key == Key::Space || key.name().len() == 1 || symbol_key(key)
}

fn symbol_key(key: Key) -> bool {
    matches!(
        key,
        Key::Colon
            | Key::Comma
            | Key::Minus
            | Key::Period
            | Key::Plus
            | Key::Equals
            | Key::Semicolon
            | Key::Backslash
            | Key::Slash
            | Key::Pipe
            | Key::Questionmark
            | Key::Exclamationmark
            | Key::OpenBracket
            | Key::CloseBracket
            | Key::OpenCurlyBracket
            | Key::CloseCurlyBracket
            | Key::Backtick
            | Key::Quote
    )
}

/// Digits and symbols, which some keyboards only type with Shift.
fn may_need_shift(key: Key) -> bool {
    symbol_key(key) || key.name().bytes().all(|b| b.is_ascii_digit())
}

macro_rules! commands {
    ($($name:ident $id:literal $keys:expr;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Command {
            $($name,)+
        }

        impl Command {
            pub const ALL: &[Command] = &[$(Command::$name,)+];

            /// Its name in the settings file.
            fn id(self) -> &'static str {
                match self {
                    $(Command::$name => $id,)+
                }
            }

            pub fn defaults(self) -> &'static [Chord] {
                match self {
                    $(Command::$name => const { &$keys },)+
                }
            }
        }
    };
}

// In the order of the menus, which is also that of the Shortcuts page.
commands! {
    New "new" [ctrl(Key::N)];
    NewPrivate "new-private" [ctrl_shift(Key::N)];
    Open "open" [ctrl(Key::O)];
    Save "save" [ctrl(Key::S)];
    SaveAs "save-as" [ctrl_shift(Key::S)];
    SaveAll "save-all" [];
    Print "print" [ctrl(Key::P)];
    Close "close" [ctrl(Key::W)];
    CloseAll "close-all" [];
    NextTab "next-tab" [ctrl(Key::Tab)];
    PreviousTab "previous-tab" [ctrl_shift(Key::Tab)];
    Exit "exit" [];
    Undo "undo" [ctrl(Key::Z)];
    Redo "redo" [ctrl(Key::Y), ctrl_shift(Key::Z)];
    SelectAll "select-all" [ctrl(Key::A)];
    ColumnMode "column-mode" [];
    MoveLineUp "move-line-up" [ctrl_shift(Key::ArrowUp)];
    MoveLineDown "move-line-down" [ctrl_shift(Key::ArrowDown)];
    DuplicateLine "duplicate-line" [ctrl(Key::D)];
    DeleteLine "delete-line" [ctrl_shift(Key::L)];
    ToggleComment "toggle-comment" [ctrl(Key::Q)];
    SortAscending "sort-ascending" [];
    SortDescending "sort-descending" [];
    TrimTrailing "trim-trailing" [];
    Complete "complete" [ctrl(Key::Space)];
    Preferences "preferences" [ctrl(Key::Comma)];
    Find "find" [ctrl(Key::F)];
    FindNext "find-next" [plain(Key::F3)];
    FindPrevious "find-previous" [shift(Key::F3)];
    Replace "replace" [ctrl(Key::H)];
    FindInFiles "find-in-files" [ctrl_shift(Key::F)];
    QuickSearch "quick-search" [chord(true, true, false, Key::I)];
    Mark "mark" [ctrl(Key::M)];
    ClearMarks "clear-marks" [];
    GoTo "go-to" [ctrl(Key::G)];
    ToggleBookmark "toggle-bookmark" [ctrl(Key::F2)];
    NextBookmark "next-bookmark" [plain(Key::F2)];
    PreviousBookmark "previous-bookmark" [shift(Key::F2)];
    ClearBookmarks "clear-bookmarks" [];
    WordWrap "word-wrap" [alt(Key::Z)];
    FoldAll "fold-all" [alt(Key::Num0)];
    UnfoldAll "unfold-all" [chord(false, true, true, Key::Num0)];
    Fold "fold" [chord(true, true, false, Key::F)];
    Unfold "unfold" [chord(true, true, true, Key::F)];
    ZoomIn "zoom-in" [ctrl(Key::Plus), ctrl(Key::Equals)];
    ZoomOut "zoom-out" [ctrl(Key::Minus)];
    ZoomReset "zoom-reset" [ctrl(Key::Num0)];
    RecordMacro "record-macro" [ctrl_shift(Key::R)];
    PlayMacro "play-macro" [ctrl_shift(Key::P)];
    RunMacro "run-macro" [];
}

impl Command {
    /// The menu entry's text.
    pub fn label(self) -> &'static str {
        match self {
            Command::New => tr!("New"),
            Command::NewPrivate => tr!("New Private Window"),
            Command::Open => tr!("Open…"),
            Command::Save => tr!("Save"),
            Command::SaveAs => tr!("Save As…"),
            Command::SaveAll => tr!("Save All"),
            Command::Print => tr!("Print…"),
            Command::Close => tr!("Close"),
            Command::CloseAll => tr!("Close All"),
            Command::NextTab => tr!("Next Tab"),
            Command::PreviousTab => tr!("Previous Tab"),
            Command::Exit => tr!("Exit"),
            Command::Undo => tr!("Undo"),
            Command::Redo => tr!("Redo"),
            Command::SelectAll => tr!("Select All"),
            Command::ColumnMode => tr!("Column Selection Mode"),
            Command::MoveLineUp => tr!("Move Line Up"),
            Command::MoveLineDown => tr!("Move Line Down"),
            Command::DuplicateLine => tr!("Duplicate Line"),
            Command::DeleteLine => tr!("Delete Line"),
            Command::ToggleComment => tr!("Toggle Comment"),
            Command::SortAscending => tr!("Sort Lines Ascending"),
            Command::SortDescending => tr!("Sort Lines Descending"),
            Command::TrimTrailing => tr!("Trim Trailing Spaces"),
            Command::Complete => tr!("Complete Word"),
            Command::Preferences => tr!("Preferences…"),
            Command::Find => tr!("Find…"),
            Command::FindNext => tr!("Find Next"),
            Command::FindPrevious => tr!("Find Previous"),
            Command::Replace => tr!("Replace…"),
            Command::FindInFiles => tr!("Find in Files…"),
            Command::QuickSearch => tr!("Quick Search"),
            Command::Mark => tr!("Mark…"),
            Command::ClearMarks => tr!("Clear All Marks"),
            Command::GoTo => tr!("Go To…"),
            Command::ToggleBookmark => tr!("Toggle Bookmark"),
            Command::NextBookmark => tr!("Next Bookmark"),
            Command::PreviousBookmark => tr!("Previous Bookmark"),
            Command::ClearBookmarks => tr!("Clear All Bookmarks"),
            Command::WordWrap => tr!("Word Wrap"),
            Command::FoldAll => tr!("Fold All"),
            Command::UnfoldAll => tr!("Unfold All"),
            Command::Fold => tr!("Fold Current Block"),
            Command::Unfold => tr!("Unfold Current Block"),
            Command::ZoomIn => tr!("Zoom In"),
            Command::ZoomOut => tr!("Zoom Out"),
            Command::ZoomReset => tr!("Restore Default Zoom"),
            Command::RecordMacro => tr!("Start or Stop Recording"),
            Command::PlayMacro => tr!("Playback"),
            Command::RunMacro => tr!("Run a Macro Multiple Times…"),
        }
    }

    /// The menu it is in.
    pub fn menu(self) -> &'static str {
        let i = self as usize;
        if i <= Command::Exit as usize {
            tr!("File")
        } else if i <= Command::Preferences as usize {
            tr!("Edit")
        } else if i <= Command::ClearBookmarks as usize {
            tr!("Search")
        } else if i <= Command::ZoomReset as usize {
            tr!("View")
        } else {
            tr!("Macro")
        }
    }

    /// Handled by the editor, while the text has the keyboard.
    fn is_of_text(self) -> bool {
        matches!(
            self,
            Command::Undo
                | Command::Redo
                | Command::SelectAll
                | Command::MoveLineUp
                | Command::MoveLineDown
                | Command::DuplicateLine
                | Command::DeleteLine
                | Command::ToggleComment
                | Command::Complete
                | Command::FoldAll
                | Command::UnfoldAll
                | Command::Fold
                | Command::Unfold
        )
    }

    /// The key press the editor knows a command of the text by.
    pub fn text_event(self) -> Option<Event> {
        let of_text = self.is_of_text();
        of_text.then(|| self.defaults()[0].event())
    }
}

/// The shortcuts that differ from the defaults, by command id. No keys:
/// the command has none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "BTreeMap<String, Vec<String>>")]
#[serde(into = "BTreeMap<String, Vec<String>>")]
pub struct Shortcuts {
    custom: BTreeMap<String, Vec<Chord>>,
}

impl From<BTreeMap<String, Vec<String>>> for Shortcuts {
    /// Keys that cannot be read or used are left out, so that a mistake in
    /// the file costs one shortcut and not all settings.
    fn from(saved: BTreeMap<String, Vec<String>>) -> Self {
        let mut custom = BTreeMap::new();
        for (id, keys) in saved {
            let chords: Vec<Chord> = keys
                .iter()
                .filter_map(|k| Chord::from_text(k))
                .filter(|c| c.check().is_ok())
                .collect();
            if keys.is_empty() || !chords.is_empty() {
                custom.insert(id, chords);
            }
        }
        Self { custom }
    }
}

impl From<Shortcuts> for BTreeMap<String, Vec<String>> {
    fn from(s: Shortcuts) -> Self {
        let text = |v: Vec<Chord>| v.into_iter().map(Chord::to_text).collect();
        s.custom.into_iter().map(|(k, v)| (k, text(v))).collect()
    }
}

impl Shortcuts {
    /// The keys that run `cmd`. A default chosen for another command is
    /// not among them.
    pub fn chords(&self, cmd: Command) -> Vec<Chord> {
        match self.custom.get(cmd.id()) {
            Some(c) => c.clone(),
            None => cmd
                .defaults()
                .iter()
                .copied()
                .filter(|c| !self.is_chosen(*c))
                .collect(),
        }
    }

    fn is_chosen(&self, c: Chord) -> bool {
        Command::ALL
            .iter()
            .filter_map(|o| self.custom.get(o.id()))
            .any(|v| v.contains(&c))
    }

    /// The command with exactly these keys.
    pub fn user_of(&self, c: Chord) -> Option<Command> {
        Command::ALL
            .iter()
            .copied()
            .find(|&cmd| self.chords(cmd).contains(&c))
    }

    /// The command a key press runs.
    fn find(&self, c: Chord) -> Option<Command> {
        self.user_of(c).or_else(|| {
            // Ctrl+0 where the digits need Shift. But not where Shift makes
            // it the default of another command, now without these keys.
            let is_default = || Command::ALL.iter().any(|o| o.defaults().contains(&c));
            (c.shift && may_need_shift(c.key) && !is_default())
                .then(|| self.user_of(Chord { shift: false, ..c }))
                .flatten()
        })
    }

    /// Gives `cmd` these keys, and only these, taking them from any other.
    pub fn set(&mut self, cmd: Command, c: Chord) {
        for v in self.custom.values_mut() {
            v.retain(|o| *o != c);
        }
        self.custom.insert(cmd.id().to_owned(), vec![c]);
        self.tidy();
    }

    pub fn remove(&mut self, cmd: Command) {
        self.custom.insert(cmd.id().to_owned(), Vec::new());
        self.tidy();
    }

    pub fn reset(&mut self, cmd: Command) {
        self.custom.remove(cmd.id());
    }

    pub fn reset_all(&mut self) {
        self.custom.clear();
    }

    /// Forgets choices that are the defaults.
    fn tidy(&mut self) {
        for cmd in Command::ALL {
            if self
                .custom
                .get(cmd.id())
                .is_some_and(|v| v == cmd.defaults())
            {
                self.custom.remove(cmd.id());
            }
        }
    }

    pub fn is_changed(&self, cmd: Command) -> bool {
        self.custom.contains_key(cmd.id())
    }

    /// How many commands have other keys than by default.
    pub fn changed(&self) -> usize {
        self.custom.len()
    }

    /// The keys of `cmd` as menus show them; empty if it has none.
    pub fn shown(&self, cmd: Command) -> String {
        self.chords(cmd)
            .first()
            .map(|c| c.shown())
            .unwrap_or_default()
    }

    /// `text` with the keys of `cmd` after it: "Save (Ctrl+S)".
    pub fn hint(&self, text: &str, cmd: Command) -> String {
        match self.shown(cmd) {
            k if k.is_empty() => text.to_owned(),
            k => format!("{text} ({k})"),
        }
    }

    /// Takes the key presses of commands that work everywhere out of
    /// `events`, with any character they would type, and returns the
    /// commands in the order they were pressed.
    pub fn take(&self, events: &mut Vec<Event>) -> Vec<Command> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < events.len() {
            match pressed(&events[i]).and_then(|c| self.find(c)) {
                Some(cmd) if !cmd.is_of_text() => {
                    out.push(cmd);
                    let types = pressed(&events.remove(i)).is_some_and(Chord::may_type);
                    if types && matches!(events.get(i), Some(Event::Text(_))) {
                        events.remove(i);
                    }
                }
                _ => i += 1,
            }
        }
        out
    }

    /// The events as the editor knows them: the chosen keys of its commands
    /// become the default ones, and default keys no longer in use are gone.
    pub fn translate(&self, events: Vec<Event>) -> Vec<Event> {
        let mut out = Vec::with_capacity(events.len());
        let mut events = events.into_iter().peekable();
        while let Some(ev) = events.next() {
            let Some(c) = pressed(&ev) else {
                out.push(ev);
                continue;
            };
            if let Some(known) = self.find(c).and_then(Command::text_event) {
                out.push(known);
                events.next_if(|e| c.may_type() && matches!(e, Event::Text(_)));
                continue;
            }
            let is_command = (c.ctrl || c.alt) && is_printing(c.key)
                || Command::ALL
                    .iter()
                    .any(|o| o.is_of_text() && o.defaults().contains(&c));
            if !is_command {
                out.push(ev);
            }
        }
        out
    }
}

fn pressed(ev: &Event) -> Option<Chord> {
    match ev {
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => Some(Chord::new(*key, *modifiers)),
        _ => None,
    }
}

/// Keys that are only held to change others.
fn is_modifier(key: Key) -> bool {
    matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
            | Key::CapsLock
            | Key::NumLock
            | Key::ScrollLock
            | Key::Fn
    )
}

/// The first keys pressed in `events`, for choosing a shortcut. Takes all
/// keyboard events out, so that they do nothing else.
pub fn capture(events: &mut Vec<Event>) -> Option<Chord> {
    let mut found = None;
    events.retain(|ev| {
        // Ctrl+C, X and V never arrive as keys.
        let c = match ev {
            Event::Copy => Some(ctrl(Key::C)),
            Event::Cut => Some(ctrl(Key::X)),
            Event::Paste(_) | Event::PasteImage(_) => Some(ctrl(Key::V)),
            Event::Text(_) => None,
            Event::Key { .. } => pressed(ev).filter(|c| !is_modifier(c.key)),
            _ => return true,
        };
        found = found.or(c);
        false
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Chord {
        Chord::from_text(s).unwrap()
    }

    fn press(s: &str) -> Event {
        c(s).event()
    }

    #[test]
    fn defaults_are_usable_and_unique() {
        let mut seen = Vec::new();
        for cmd in Command::ALL {
            for d in cmd.defaults() {
                assert_eq!(d.check(), Ok(()), "{cmd:?}");
                assert!(!seen.contains(d), "{cmd:?}");
                assert_eq!(Chord::from_text(&d.to_text()), Some(*d));
                seen.push(*d);
            }
            assert!(!cmd.is_of_text() || !cmd.defaults().is_empty());
        }
        let mut ids: Vec<_> = Command::ALL.iter().map(|c| c.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), Command::ALL.len());
    }

    #[test]
    fn which_keys_can_be_chosen() {
        for ok in [
            "F5",
            "Shift+F5",
            "Ctrl+K",
            "Alt+Up",
            "Ctrl+PageUp",
            "Ctrl+Shift+C",
        ] {
            assert_eq!(c(ok).check(), Ok(()), "{ok}");
        }
        for text in ["K", "Shift+K", "Up", "Enter", "Escape", "Shift+Tab"] {
            assert_eq!(c(text).check(), Err(Refusal::NeedsModifier), "{text}");
        }
        for fixed in [
            "Ctrl+C",
            "Ctrl+Left",
            "Alt+Shift+Down",
            "Ctrl+Escape",
            "Ctrl+Delete",
        ] {
            assert_eq!(c(fixed).check(), Err(Refusal::Fixed), "{fixed}");
        }
    }

    #[test]
    fn choosing_taking_over_and_resetting() {
        let mut s = Shortcuts::default();
        assert_eq!(s.user_of(c("Ctrl+G")), Some(Command::GoTo));
        // Taken from its default owner, which gets it back on reset.
        s.set(Command::SaveAll, c("Ctrl+G"));
        assert_eq!(s.user_of(c("Ctrl+G")), Some(Command::SaveAll));
        assert_eq!(s.shown(Command::GoTo), "");
        s.reset(Command::SaveAll);
        assert_eq!(s.user_of(c("Ctrl+G")), Some(Command::GoTo));
        // Taken from a command it was chosen for.
        s.set(Command::SaveAll, c("Ctrl+K"));
        s.set(Command::CloseAll, c("Ctrl+K"));
        assert_eq!(s.user_of(c("Ctrl+K")), Some(Command::CloseAll));
        assert_eq!(s.chords(Command::SaveAll), []);
        // An empty choice is the default there: nothing is left changed.
        assert!(!s.is_changed(Command::SaveAll));
        // Another command keeps its second default.
        s.set(Command::Exit, c("Ctrl+Y"));
        assert_eq!(s.chords(Command::Redo), [c("Ctrl+Shift+Z")]);
        s.remove(Command::Save);
        assert_eq!(s.user_of(c("Ctrl+S")), None);
        s.set(Command::Save, c("Ctrl+S"));
        assert!(!s.is_changed(Command::Save));
        s.reset_all();
        assert_eq!(s, Shortcuts::default());
    }

    #[test]
    fn settings_file() {
        let mut s = Shortcuts::default();
        s.set(Command::Save, c("Ctrl+Shift+Up"));
        s.remove(Command::Print);
        let text = ron::to_string(&s).unwrap();
        assert_eq!(text, r#"{"print":[],"save":["Ctrl+Shift+Up"]}"#);
        assert_eq!(ron::from_str::<Shortcuts>(&text).unwrap(), s);
        // Mistakes leave the default in place.
        let s: Shortcuts =
            ron::from_str(r#"{"save":["Ctrl+Nonsense"],"open":["K"],"find":["F5","x"]}"#).unwrap();
        assert_eq!(s.shown(Command::Save), "Ctrl+S");
        assert_eq!(s.shown(Command::Open), "Ctrl+O");
        assert_eq!(s.chords(Command::Find), [c("F5")]);
    }

    #[test]
    fn taking_commands_out_of_the_events() {
        let mut s = Shortcuts::default();
        let mut ev = vec![
            press("Ctrl+Z"),
            press("Alt+Z"),
            Event::Text("z".into()),
            Event::Text("a".into()),
            press("Ctrl+Shift+O"),
        ];
        assert_eq!(s.take(&mut ev), [Command::WordWrap]);
        assert_eq!(ev.len(), 3, "{ev:?}");
        // Where a digit or symbol needs Shift.
        assert_eq!(
            s.take(&mut vec![press("Ctrl+Shift+0")]),
            [Command::ZoomReset]
        );
        let plus = Chord::new(Key::Plus, Modifiers::COMMAND | Modifiers::SHIFT).event();
        assert_eq!(s.take(&mut vec![plus]), [Command::ZoomIn]);
        s.set(Command::Save, c("F5"));
        assert_eq!(
            s.take(&mut vec![press("Ctrl+S"), press("F5")]),
            [Command::Save]
        );
    }

    #[test]
    fn the_editor_sees_the_default_keys() {
        let mut s = Shortcuts::default();
        s.set(Command::Undo, c("Alt+U"));
        s.set(Command::FoldAll, c("Ctrl+F9"));
        s.set(Command::DeleteLine, c("Ctrl+Z"));
        let out = s.translate(vec![
            press("Alt+U"),
            Event::Text("u".into()),
            press("Ctrl+F9"),
            Event::Text("x".into()),
            press("Ctrl+Z"),
            // No longer in use.
            press("Ctrl+Shift+L"),
            press("Alt+0"),
            // Never a shortcut.
            press("Ctrl+Left"),
            press("Enter"),
        ]);
        let want = vec![
            press("Ctrl+Z"),
            press("Alt+0"),
            Event::Text("x".into()),
            press("Ctrl+Shift+L"),
            press("Ctrl+Left"),
            press("Enter"),
        ];
        assert_eq!(out, want);
        // Unfold All without keys does not become Fold All.
        let mut s = Shortcuts::default();
        s.remove(Command::UnfoldAll);
        assert_eq!(s.translate(vec![press("Alt+Shift+0")]), []);
    }

    #[test]
    fn capturing_keys() {
        let mut ev = vec![
            plain(Key::ControlLeft).event(),
            press("Ctrl+K"),
            Event::Text("k".into()),
            Event::PointerGone,
        ];
        assert_eq!(capture(&mut ev), Some(c("Ctrl+K")));
        assert_eq!(ev, [Event::PointerGone]);
        assert_eq!(capture(&mut vec![Event::Copy]), Some(c("Ctrl+C")));
        assert_eq!(capture(&mut vec![plain(Key::AltLeft).event()]), None);
    }
}
