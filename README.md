# dnp — Dude's Notepad

A fast, Notepad++-style text editor for Linux, written in Rust with
[egui](https://github.com/emilk/egui). It opens very large files, many
gigabytes, instantly, and stays responsive while you edit them.

- **Huge files.** Files are memory-mapped, not read in, so opening takes
  the same time at 1 KB and 10 GB.
- **Notepad++ habits.** Tabs, unsaved changes kept across restarts, one
  window, bookmarks, smart highlighting, brace matching, column editing,
  macros.
- **Syntax highlighting** for 17 languages, including code embedded in
  other languages.
- **Linux native.** X11 and Wayland, light and dark themes that follow the
  desktop, a softer Dark Light theme, `.deb`/`.rpm`/Arch packages.

See [CHANGELOG.md](CHANGELOG.md) for what changed in each release.

## Contents

- [Install](#install)
- [Build from source](#build-from-source)
- [Using dnp](#using-dnp)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Features](#features)
- [Settings and files](#settings-and-files)
- [How large files stay fast](#how-large-files-stay-fast)
- [Limitations](#limitations)
- [Development](#development)
- [License](#license)

## Install

Each [release](https://github.com/dudewayne/dudes-notepad/releases) has
packages for x86-64. They need glibc 2.35 or newer (Ubuntu 22.04, Debian 12,
Fedora 36 and later).

| Distribution | Package | Install with |
|---|---|---|
| Debian, Ubuntu, Mint | `dnp_VERSION-1_amd64.deb` | `sudo apt install ./dnp_VERSION-1_amd64.deb` |
| Fedora, openSUSE | `dnp-VERSION-1.x86_64.rpm` | `sudo dnf install ./dnp-VERSION-1.x86_64.rpm` |
| Arch, Manjaro | `dnp-VERSION-1-x86_64.pkg.tar.zst` | `sudo pacman -U dnp-VERSION-1-x86_64.pkg.tar.zst` |

`SHA256SUMS` lists the checksum of every package. To check a download:

```bash
sha256sum --check --ignore-missing SHA256SUMS
```

Packages released after 0.7.4 also carry a signed record that GitHub built
it from this repository's release tag. With the GitHub CLI (version 2.49 or
newer; older ones, such as Ubuntu's own package, lack this command):

```bash
gh attestation verify dnp_VERSION-1_amd64.deb -R dudewayne/dudes-notepad
```

The packages add dnp to the applications menu and install its manual page,
read with `man dnp`.

## Build from source

You need Rust 1.88 or newer (edition 2024) from [rustup](https://rustup.rs),
a C compiler and `pkg-config`. On Debian or Ubuntu:

```bash
sudo apt install build-essential pkg-config
```

Then build and run:

```bash
cargo run --release -- path/to/file.txt
```

The binary is `target/release/dnp`. To install it for your user, with a
menu entry, icon and manual page in `~/.local/bin`,
`~/.local/share/applications`, `~/.local/share/icons` and
`~/.local/share/man`:

```bash
scripts/install.sh
```

`scripts/install.sh --uninstall` removes those files again.

## Using dnp

```text
dnp [OPTIONS] [FILE…]
```

`dnp FILE…` opens the files. If dnp is already running on the same display,
the files open as tabs in that window, which comes to the front.

| Option | |
|---|---|
| `-n N`, `--line N` | Put the cursor on line N (also `-nN`, as in Notepad++) |
| `-c N`, `--column N` | … and on column N of that line (also `-cN`) |
| `-l NAME`, `--lang NAME` | Highlight the files as NAME: a language or file extension (`rust`, `rs`, `py`, `c++`), or `plain` |
| `-` | Read standard input into a new tab |
| `--new-instance` | Open a separate window, not the running one |
| `--no-session` | Start without the last session and leave it as it is; unsaved changes are asked about on exit |
| `--private` | Open a private window that saves nothing about what you do in it (see [Privacy](#privacy)) |
| `-h`, `--help` | Show the options and the language names |
| `-V`, `--version` | Show the version |
| `--` | End the options, for file names that start with `-` |

`--line`, `--column`, `--lang` and `-` also work when the files go to a
running window. Text from standard input is a new unsaved tab:

```sh
dnp -n120 -c8 src/main.rs
journalctl -b | dnp -
```

Files are editable once line indexing finishes. For a very large file the
status bar shows the progress.

`man dnp` has the options, the main shortcuts, the files dnp keeps and the
environment variables it reads. In a source checkout: `man ./assets/dnp.1`.

Help → Read Me and Help → Changelog show this README and the changelog of
the running version in a read-only tab. Save As keeps an editable copy.

### Reporting bugs

Help → Report a Bug writes a bug report for GitHub. You describe what
happened and how to make it happen again; dnp adds facts that help to find
the cause:

- dnp's version, the distribution, kernel, X11 or Wayland and the desktop;
- the graphics adapter and driver;
- the interface language, theme, zoom and main settings;
- how many files are open, their size and encodings, and the active tab's
  language and line endings;
- the error that stopped dnp last time, if it crashed.

The report never holds file names, paths, the text you edit, or user and
computer names: dnp replaces your home folder, user name and computer
name wherever they would appear. The window shows the whole report.
Nothing is sent from dnp: Open on GitHub opens the new-issue form in your
browser, filled in, where you can still change it before submitting it
(this needs a GitHub account). Copy Report puts the text on the clipboard
instead.

When dnp stops because of an internal error, it notes the error message
in `~/.local/share/dnp/crash.txt`, leaving out anything the message quotes
and any file path, since those can hold your text or file names. The next
start says so once, and reports offer to include it until one is sent on
GitHub. An error in a background job, such as highlighting or a search,
does not stop dnp and is not noted.

## Keyboard shortcuts

These are the defaults. Edit → Preferences → Shortcuts changes them: click
a command's keys, then press the new ones.

- Every shortcut needs Ctrl or Alt, or is a function key.
- Keys another command already has are only taken after you confirm it.
- × removes a shortcut, ⟲ brings back the default.
- Menu commands without default keys, such as Save All or Sort Lines
  Ascending, can get some there too.
- Fixed are cut, copy and paste, the keys that move the cursor, select or
  delete, and Esc.

| Keys | Action |
|---|---|
| Ctrl+N / Ctrl+O / Ctrl+W | New / open / close tab |
| Ctrl+Shift+N | New private window |
| Ctrl+S / Ctrl+Shift+S | Save / save as |
| Ctrl+P | Print |
| Ctrl+, | Preferences |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+Z / Ctrl+Y (Ctrl+Shift+Z) | Undo / redo |
| Ctrl+X / Ctrl+C / Ctrl+V | Cut / copy / paste |
| Ctrl+A | Select all |
| Ctrl+D | Duplicate line |
| Ctrl+Shift+Up / Ctrl+Shift+Down | Move line(s) up / down |
| Ctrl+Shift+L | Delete line(s) |
| Ctrl+Q | Toggle comment |
| Ctrl+F / Ctrl+H / Ctrl+Shift+F | Find / replace / find in files |
| F3 / Shift+F3 | Find next / previous |
| Ctrl+G | Go to line |
| Ctrl+F2 | Toggle a bookmark |
| F2 / Shift+F2 | Next / previous bookmark |
| Alt+Z | Word wrap on/off |
| Alt+0 / Alt+Shift+0 | Fold all / unfold all |
| Ctrl+Alt+F / Ctrl+Alt+Shift+F | Fold / unfold the block at the cursor |
| Ctrl+Space | Show words to complete the one being typed |
| Tab or Enter / Esc | In the completion list: take the word / close the list |
| Ctrl+Plus / Ctrl+Minus / Ctrl+0, Ctrl+wheel | Zoom in / out / reset |
| Alt+drag, Alt+Shift+arrows | Column (rectangular) selection |
| Esc | Close the window or dialog you are in (Find, Preferences, Go To, About…); a question such as "Save changes?" is cancelled |
| Ctrl+Shift+R / Ctrl+Shift+P | Record a macro (start/stop) / play it back |
| Ctrl+←/→, Ctrl+Backspace/Delete | Move / delete by word |
| Home (twice) | First non-blank, then column 0 |
| Ctrl+↑/↓ | Scroll without moving the cursor |

The toolbar under the menu has buttons for New, Open, Save, Save All,
Close, Close All, Cut, Copy, Paste, Undo, Redo, Find, Replace and zoom;
hover one to see its shortcut. Buttons that would do nothing are greyed
out. View → Toolbar hides the toolbar.

Mouse:
- Right-click the text for Undo, Redo, Cut, Copy, Paste, Delete and Select
  All.
- Right-click a web address (`http://`, `https://` or `www.`) to open it in
  the browser or copy it.
- Double-click selects a word, and triple-click selects a line.
- Click a line number to select that line.
- Click the margin next to it to toggle a bookmark.
- Click ▾ in the fold margin to fold a block, ▸ to unfold it.
- Double-click empty space in the tab bar for a new tab.

## Features

### Editing

- **Unsaved changes survive closing dnp**, as in Notepad++. Exit does not
  ask to save, and the next start brings every tab back, still unsaved,
  new files included. Undo leads back to the file as it is on disk.
  - The text is backed up every 7 seconds, so a crash or power loss loses
    at most those seconds.
  - Tabs over 64 MiB are not backed up; dnp asks about them on exit
    instead.
  - Turn this off with File → Keep Unsaved Changes on Exit.
- **Word wrap** (View → Word Wrap or Alt+Z) breaks long lines at the window
  edge, after a space where possible. The arrow keys, PageUp/PageDown and
  the wheel move by screen rows. Column selection is off while wrapping.
- **Show whitespace and line endings** (View → Show Symbol), as in
  Notepad++: spaces as faint dots, tabs as arrows, and each line's ending
  as `CR` / `LF` marks, so Windows (`CR LF`) and Unix (`LF`) lines are told
  apart at a glance. Show All Characters turns both on.
- **Bookmarks** mark lines in the margin beside the line numbers. They
  move with their lines as you edit and are kept with the session. Search
  → Bookmarks has the commands, including Clear All.
- **Smart highlighting.** Selecting a whole word highlights its other
  occurrences on screen, ignoring case.
- **Brace matching.** With the cursor next to a bracket, it and its partner
  are highlighted; a bracket without a partner is marked red. Brackets
  inside strings and comments count too.
- **Column selection.** Typing, Backspace, Delete, cut, copy and paste act
  on every line of the block, as one undo step.
  - A copied block pastes back as columns; short lines are padded.
  - If your desktop uses Alt+drag to move windows, turn on Edit → Column
    Selection Mode instead.
- **Line commands** (Edit menu) work on the cursor's line or on every line
  the selection touches, each as one undo step:
  - **Move Line Up / Down** (Ctrl+Shift+Up / Down) and **Delete Line**
    (Ctrl+Shift+L). Ctrl+D duplicates the line.
  - **Toggle Comment** (Ctrl+Q) uses the file's language: `//` for C, C++,
    Go, Java, JavaScript, TypeScript and Rust; `#` for Bash, Python, TOML
    and YAML; `/* */` for CSS and `<!-- -->` for HTML, XML and Markdown,
    around each line. If every line is already commented, the markers come
    off; otherwise they go on, lined up at the smallest indent. Blank lines
    are left alone. Plain text and JSON have no comments.
  - **Sort Lines Ascending / Descending** sorts the selected lines, or the
    whole file when nothing spans lines. The order is by character code,
    so it is case-sensitive (`Zebra` before `apple`).
  - **Trim Trailing Spaces** removes spaces and tabs at the ends of the
    selected lines, or of the whole file when nothing is selected.
- **Code folding.** A ▾ in the margin marks a block that can fold:
  functions, classes, blocks, HTML elements, Markdown sections and so on,
  from the syntax tree. Text without highlighting folds by indentation.
  A folded block shows as its first line with a ⋯ box. View → Folding has
  Fold All (Alt+0), Unfold All (Alt+Shift+0), and Fold / Unfold Current
  Block (Ctrl+Alt+F / Ctrl+Alt+Shift+F). Moving the cursor into a folded
  block (Go To Line, a search) unfolds it; the arrow keys step over it.
- **Word completion.** After three letters of a word, a list shows words
  from all open files and the keywords of the file's language. Up and Down
  choose, Tab or Enter takes the word, Esc closes the list; Ctrl+Space
  shows the list for a shorter start. Turn it off in Edit →
  Preferences → Editing ("Suggest words while typing").
- **Macros** record typing, editing keys and clipboard actions, but not
  mouse clicks or searches. Macro → Run a Macro Multiple Times runs one N
  times or to the end of the file. The last macro is kept across restarts.
- **New files** are named "new 1", "new 2" and so on, as in Notepad++.
  Each takes the lowest free number, and keeps its name across restarts.
- **Save All and Close All** (File menu and toolbar). Save All saves
  every modified file and asks for a name for each new one. Close All
  closes every tab, asking about unsaved ones. Cancel stops either one.
- **Tabs** that don't fit scroll with the ◀ ▶ buttons at the right end
  of the tab bar or with the mouse wheel. Tabs can be dragged into another
  order. Right-clicking a tab offers
  Close, Close Others, Close to the Right, Move to Other View, Clone to
  Other View, Copy Path and Open Containing Folder (the file manager opens
  with the file selected, where it can).
- **Split view.** Move to Other View puts a tab in a second view beside
  the first, each with its own tabs. Clone to Other View shows the same
  file in both views, with its own cursor and scroll position in each;
  edits show in both. Click a view to work in it. Moving or closing the
  last tab of a view closes the split.
- **Printing** (File → Print…, Ctrl+P) opens the desktop's print dialog
  to choose the printer, paper and copies. The page has the file name and
  page number at the top and line numbers down the side; long lines wrap.
  Without the desktop's print service (xdg-desktop-portal), dnp sends the
  file to the default printer with `lp` (CUPS), on A4 paper.
- **Background saving.** dnp saves from a snapshot, so you can keep typing
  while a large file is written. It writes a temporary file and renames it
  over the original.

### Search

- Ctrl+F, Ctrl+H, Ctrl+M and Ctrl+Shift+F put the selected text (one
  line) into "Find what", or keep the last term, and select it, so
  typing replaces it. Enter searches and selects it again: press Enter
  for the next match, or type another term.
- Three modes:
  - **Normal**: the text as typed.
  - **Extended**: also `\n \r \t \0 \\ \xHH`.
  - **Regular expression**: Rust [`regex`](https://docs.rs/regex) syntax,
    with `^`/`$` matching per line. Replacements can use `$1` or `\1`.
- Every search runs in the background and can be stopped. Matches are
  highlighted while the Find window or the results are open. A single match
  can be up to 64 KiB long.
- Replace All is one undo step.
- Find in Files skips binary files and, unless asked, hidden folders.
  Filters look like `*.rs *.toml !*.lock`.
- **Mark** (Search → Mark…, Ctrl+M): Mark All highlights every match in its
  own colour and says how many there are. The marks stay after the window
  closes, until Search → Clear All Marks. "Bookmark line" also bookmarks
  each line with a match.
- **Quick search bar** (View → Quick Search Bar): a bar under the editor
  that finds as you type, with the match count, like Notepad++'s
  incremental search. Enter and Shift+Enter (or ◀ ▶) step through the
  matches; Highlight all shows them all. It stays on until turned off;
  Esc goes back to the text, and × hides the bar. Search → Quick Search
  (Ctrl+Alt+I) shows it and puts the cursor in it.

### Syntax highlighting

- Uses tree-sitter for Bash, C, C++, CSS, Go, HTML, Java, JavaScript, JSON,
  Markdown, Python, Rust, TOML, TypeScript/TSX, XML and YAML.
- Highlights embedded languages: scripts and styles in HTML; code blocks,
  inline markup and HTML in Markdown; macro bodies in Rust.
- Picks the language from the file name or a `#!` line. You can override it
  in the Language menu, and the choice is remembered per file.
- Files over 4 MiB are shown as plain text (over 1 MiB for Markdown, whose
  grammar is slower), because a parse tree needs about 45 bytes per byte of
  source.

### Encodings

- Detects, edits and saves back UTF-8 (with or without BOM), UTF-16 (with or
  without BOM) and the common legacy encodings (Windows-125x, ISO-8859-x,
  KOI8, Shift_JIS, GBK, Big5, EUC-KR and more).
- Encoding → Reopen with Encoding reads a file as another encoding.
  Encoding → Convert to picks what the next save writes.
- If a save hits a character the encoding cannot store, the save fails and
  the file stays as it was.
- Files that are not UTF-8 are decoded into memory when opened, so they do
  not get the huge-file treatment.

### Files changed by other programs

- dnp notices changes within 2 seconds, and a bar offers Reload or Keep
  mine.
- With "Always reload unmodified files" (on the bar, or in Preferences),
  unmodified files reload silently. If the cursor is at the end, dnp follows the end of the file
  like `tail -f`.
- Deleted files can stay open; saving writes them again.
- If another program cuts an open file short, the lost part reads as NUL
  characters instead of crashing dnp. Reload shows the file as it is now.

### Look and windows

- **Interface languages:** English, German (Deutsch), French (Français),
  Spanish (Español), Italian (Italiano) and Portuguese (Português). dnp
  follows the desktop's language (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`,
  `LANG`) and falls back to English. Edit → Preferences → General → Language
  picks another one, which applies at once. German menus write shortcuts
  as Notepad++ does there ("Strg+S"). This README keeps the English names.
- **Colours.** Edit → Preferences → Colors sets the editor's colours:
  - plain text and selected text;
  - background, selection and current line;
  - search matches, marked text and the highlighted word;
  - line numbers, cursor and bookmarks;
  - whitespace and line ending symbols.

  Each theme keeps its own choices, and each colour has a Reset
  button. Syntax-highlighted code keeps its language colours.
- **Themes.** View → Theme follows the desktop's light or dark setting by
  default and switches live when it changes. It reads the freedesktop
  settings portal, which GNOME, KDE, Cinnamon and others fill in; without
  a portal dnp stays dark. Light, Dark and **Dark Light** can also be
  chosen directly. Dark Light is a dark grey rather than near-black theme,
  with code and highlight colours tuned to stay readable on it.
- **Zoom** from 30% to 400%. Menus keep their size, and the zoom level
  shows in the status bar when it is not 100%.
- **One window** by default; Preferences can allow more.
- Runs natively on **X11 and Wayland**, including files dropped onto the
  window. On Wayland dnp listens for drops itself, since winit 0.30 does
  not report them there.

## Privacy

- **Recent files:** Edit → Preferences → Privacy can turn the list off,
  which also clears it.
- **Last session:** the same page can stop dnp from remembering and
  reopening the files you had open. Unsaved text still comes back, unless
  "Keep unsaved changes on exit" is off too.
- **Private window** (File → New Private Window, Ctrl+Shift+N, or
  `dnp --private`): writes nothing to dnp's data folder, so no recent
  files, session, backups, macros, settings or crash note. It uses your
  settings as they are; changes made in it last until it closes. It never
  shares files with your other dnp windows. As there are no backups,
  closing it asks about unsaved text, and a crash loses that text.

A private window hides nothing outside dnp: files you save are ordinary
files, and the desktop may keep its own list of files picked in its dialogs.

## Settings and files

Edit → Preferences (Ctrl+,) gathers every setting in one window, a page
at a time:

| Page | Settings |
|---|---|
| General | interface language, theme, text zoom, toolbar, quick search bar, more than one window |
| Editing | word wrap, column selection mode, smart highlighting, word completion, spaces and tabs, line endings |
| Files | keeping unsaved changes on exit, reloading files changed on disk |
| Privacy | remembering recently opened files, reopening the last session's files |
| Shortcuts | the keys of every command (see [Keyboard shortcuts](#keyboard-shortcuts)) |
| Colors | the editor's colours, for each theme |

Changes apply at once.

dnp keeps its data in `~/.local/share/dnp/`, a folder only you can open:

| Path | Holds |
|---|---|
| `app.ron` | Settings, open files with cursor, scroll and bookmarks, recent files (unless turned off), languages picked by hand for files, window size, last macro |
| `backup/` | Unsaved text of open tabs, readable only by you |
| `crash.txt` | The error that stopped dnp, until it is reported |

Files open on exit, and their cursor and scroll positions, come back on the
next start.

## How large files stay fast

1. Files are memory-mapped, not read. Opening is O(1).
2. Edits go into a piece table. The original file is never copied.
3. Line starts are indexed on a background thread. Scanned pages are
   released again.
4. Scrolling is tracked as a line number, never as a pixel offset over the
   whole file. Only the visible lines are fetched, laid out (and wrapped)
   and drawn.
5. Searches scan a snapshot in 8 MiB windows on a background thread and
   release pages as they go. Replace All is applied as one piece-table
   edit.
6. Syntax highlighting parses incrementally in the background, and only
   the visible lines are queried.

## Limitations

What dnp does not do, or does only up to a size:

**Platform**

- Linux only (X11 and Wayland). There are no Windows or macOS builds.

**Large files**

- A file is read-only until its line index is finished. For a multi-GB file
  that takes a few seconds; the status bar shows the progress.
- The line index takes 8 bytes of memory per line, so a file with 500
  million lines needs about 4 GB for it.
- Only the first 16 KiB of a line is shown, ending in " …". Very long lines
  (minified JSON, logs without line breaks) can't be seen or edited past
  that point, with or without Word Wrap.
- Files that are not UTF-8 (UTF-16, Windows-1252, Shift_JIS…) are decoded
  into memory when opened, so they don't get the huge-file treatment: a
  2 GB UTF-16 file needs several GB of memory.
- A selection over 256 MiB can't be copied or cut, and a line command
  (sort, trim, comment, move) works on at most 256 MiB of lines at a time.
  Deleting lines has no limit.
- Brace matching looks up to 4 MiB each way from the cursor.

**Syntax highlighting**

- Files over 4 MiB, and Markdown files over 1 MiB, are shown as plain text.
- At most 50 000 embedded regions (code blocks, scripts) are highlighted per
  file.
- Only the languages listed under [Syntax highlighting](#syntax-highlighting).
  Others are shown as plain text. There are no user-defined languages.

**Search**

- Regular expressions use Rust [`regex`](https://docs.rs/regex) syntax, which
  has no look-around (`(?=…)`, `(?<=…)`) and no backreferences in the
  pattern (`\1` works only in the replacement).
- A single match can be up to 64 KiB long.
- The results list keeps the first 100 000 hits. All of them are still
  counted.

**Folding, split view, completion, printing**

- Folds are not kept across restarts, and the split is not restored: the
  tabs come back in one view.
- Files over 4 MiB (no syntax tree) fold by indentation; files over 64 MiB
  don't fold.
- Word completion reads words from the first 16 MiB of each open file.
- Files over 16 MiB can't be printed. Printing is in black and white, in
  dnp's font (Hack): characters it has no glyph for, such as Chinese or
  Japanese, print as boxes.

**Unsaved changes**

- Unsaved tabs larger than 64 MiB are not kept on exit. dnp asks about them
  instead.

**Not there yet**

- No read-only mode (Notepad++'s `-ro`), spell checking or plugins.
- The tab width is fixed at 4 columns, and tabs are always inserted as tab
  characters.

## Development

The workspace has three crates:

- `crates/dnp-core` is the text engine, with no GUI code: memory-mapped
  sources, the piece table, background line indexing, encoding and
  line-ending detection, search, bookmarks.
- `crates/dnp-syntax` is tree-sitter highlighting: language detection,
  incremental background parsing, embedded languages, queries per visible
  range.
- `crates/dnp` is the egui application, the `dnp` executable.

Interface text is written in English in the code, inside `tr!("…")`
(with named values: `tr!("Saved {name}", name = n)`). The translations are
in `crates/dnp/src/i18n/<language>.tsv`, one `English<TAB>translation` per
line. A test fails when a text in the code is missing from a table, when a
table has a text the code no longer uses, or when a translation drops a
`{value}`; a new text needs a line in every table.

Before sending a change:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

### Making a release

1. Under `## [Unreleased]` in `CHANGELOG.md`, describe the changes. Then
   rename that section to the new version and date, and add a fresh empty
   `## [Unreleased]` above it.
2. Raise `version` in the root `Cargo.toml` and the two path dependencies
   in `crates/dnp/Cargo.toml`. Run `cargo build`, so `Cargo.lock` follows,
   and commit.
3. Tag the commit and push the tag:

   ```bash
   git tag -s v0.3.0 -m "dnp 0.3.0"
   git push origin v0.3.0
   ```

The workflow in `.github/workflows/release.yml` then:
- runs the tests;
- builds the packages in an Ubuntu 22.04 container;
- publishes the release, with the version's changelog section as its notes.

It refuses a tag that doesn't match the version, or a version with no
changelog section. Running the workflow by hand (Actions → Release → Run
workflow) builds the packages as downloadable artifacts without publishing
anything.

## License

MIT, see [LICENSE](LICENSE).
