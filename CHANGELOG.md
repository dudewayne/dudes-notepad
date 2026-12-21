# Changelog

All notable changes to dnp are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and dnp uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.10.0] - 2026-12-21

### Added

- Edit → Preferences → Shortcuts: change, remove or reset the keyboard
  shortcut of every command. Commands that had none, such as Save All,
  Close All, Exit and the sort commands, can now get one.
- Edit → Duplicate Line.

### Changed

- Shortcuts only react to their exact keys: Ctrl+Shift+O, for example, no
  longer opens a file as Ctrl+O does.

### Fixed

- Playing a macro that moves up or down with the keyboard no longer crashes
  dnp.

## [0.9.0] - 2026-12-21

### Added

- Right-clicking a web address in the text offers Open Link and Copy Link.

### Changed

- Enter in "Find what" and in the quick search bar selects the search text,
  so another term can be typed right away. Enter again still goes to the
  next match.

## [0.8.0] - 2026-12-21

### Added

- Edit → Preferences → Privacy: "Remember recently opened files" turns the
  list in File → Recent Files off, and clears it.
- "Reopen the last session's files on start", on the same page: when off,
  dnp starts empty and does not store which files were open. Unsaved text
  still comes back if dnp is set to keep it.
- Private windows (File → New Private Window, Ctrl+Shift+N, or
  `dnp --private`) write nothing to dnp's data folder: no recent files,
  session, backups, macros, settings or crash note.

## [0.7.5] - 2026-12-20

### Fixed

- Files opened with a relative path (`dnp notes.txt`) are remembered with
  their full path. Before, starting dnp from another folder could restore
  the session, and unsaved text, onto a different file of the same name.
  Such entries from older versions are no longer reopened; their unsaved
  text comes back in a new, unnamed tab.
- Opening a named pipe, socket or device no longer freezes dnp: it says it
  is not a regular file. Folders get a clear message too.
- Files that report no size, such as those in `/proc`, show their text
  instead of an empty tab.
- Saving works for a file you may change in a folder you may not (it is
  then overwritten in place), and keeps hard links and the owner of a
  file that someone else owns.
- Crash notes leave out the whole of a file path, spaces included.
- Truncation protection covers up to 4096 open files instead of 256.
- A program that connects to the running dnp and stalls no longer holds
  up `dnp FILE` calls from other terminals.

### Changed

- Release packages carry build provenance, checkable with
  `gh attestation verify`. The release workflow pins its actions to
  exact commits.

## [0.7.4] - 2026-12-12

### Fixed

- Enter in the Find window's text fields keeps the cursor there, so Enter
  can be pressed again for the next match. Enter in "Replace with" now
  finds the next match too.

## [0.7.3] - 2026-12-12

### Changed

- Opening the Find window (Ctrl+F, Ctrl+H, Ctrl+M, Ctrl+Shift+F) selects
  the search term, so typing replaces it.
- dnp's data folder (`~/.local/share/dnp`) is now readable only by you;
  it holds the paths of your open and recent files.
- Move Line Up/Down show their keys as Ctrl+Shift+↑ and ↓, the same in
  every language, instead of the English "Up" and "Down".

### Fixed

- Report a Bug writes the active tab's language in English, like the rest
  of the report, and gathers the system facts once instead of on every
  repaint.

## [0.7.2] - 2026-12-11

### Fixed

- Backups of unsaved text, and the crash note, are now readable only by
  you. Before, other users on the computer could read them if they could
  open your home folder.
- The crash note leaves out what the error message quotes and file paths,
  so a report can no longer carry part of the text you edited.
- An error in a background job, which dnp survives, no longer makes the
  next start claim that dnp stopped.
- The notice about the last crash shows once instead of at every start
  until a report is sent.
- Report a Bug replaces your user and computer names only as whole words:
  a computer called "ubuntu" no longer changes a driver version such as
  `0ubuntu0.24.04`.

## [0.7.1] - 2026-12-11

### Fixed

- A new tab no longer gets the name of an open file: with a file called
  "new 2" open, the next new tab skips "new 2" instead of showing a second
  tab with that name.

## [0.7.0] - 2026-12-11

### Added

- **Interface languages:** German, French, Spanish, Italian and
  Portuguese, besides English. dnp follows the desktop's language;
  Edit → Preferences → General → Language picks another one, applied at once.
  Menus, dialogs, the status bar, messages and printed page headers are
  translated.
- **Manual page:** `man dnp` describes the options, the main shortcuts,
  the files dnp keeps and the environment variables it reads. The deb, rpm
  and Arch packages and `scripts/install.sh` install it.
- **Help → Read Me and Help → Changelog** show the README and the
  changelog of the running version in a read-only tab.
- **Help → Report a Bug:** writes an anonymous bug report (dnp version,
  system, desktop, graphics, settings and the size and encoding of the
  open files, never file names, paths, text or user names) and opens it
  as a new GitHub issue in the browser, to check and submit there. When
  dnp stops because of an internal error, the next report can include
  the error message.

### Changed

- **Preferences moved to Edit → Preferences (Ctrl+,).** The Settings menu,
  which held only that entry, is gone.
- **The Preferences window has pages:** General, Editing, Files and Colors,
  chosen in a sidebar. It also gained the toolbar, the quick search bar and
  the whitespace and line ending symbols.

## [0.6.0] - 2026-12-11

### Added

- **Command line options:** `--line`/`-n` and `--column`/`-c` put the
  cursor on a line and column, `--lang`/`-l` sets the language, `-` reads
  standard input into a new tab, `--no-session` starts without the last
  session (and leaves it as it is), and `--help` and `--version`. The
  Notepad++ spellings `-n42`, `-c5`, `-lpython`, `-multiInst` and
  `-nosession` work too. Line, column, language and piped text also reach
  an already running dnp window.
- **Line commands** in the Edit menu: Move Line Up / Down
  (Ctrl+Shift+Up / Down), Delete Line (Ctrl+Shift+L), Toggle Comment
  (Ctrl+Q) in the file's language, Sort Lines Ascending / Descending and
  Trim Trailing Spaces. They work on every line the selection touches, each
  as one undo step.
- **Code folding.** Markers in a new margin fold and unfold blocks taken
  from the syntax tree (functions, classes, blocks, elements, Markdown
  sections), or from indentation for text without highlighting. View →
  Folding has Fold All (Alt+0), Unfold All (Alt+Shift+0) and Fold / Unfold
  Current Block (Ctrl+Alt+F / Ctrl+Alt+Shift+F).
- **Split view.** Move to Other View and Clone to Other View in a tab's
  right-click menu show two files side by side, or one file twice, each
  view with its own tabs.
- **Word completion.** After three letters, a list offers words from the
  open files and the language's keywords; Tab or Enter takes one, Esc
  closes it, Ctrl+Space shows it sooner. It can be turned off in
  Preferences.
- **Printing** (File → Print…, Ctrl+P) through the desktop's print dialog,
  with a header, page numbers, line numbers and wrapped long lines. Without
  the desktop print service, dnp prints to the default printer with `lp`.

### Changed

- **Compact tabs.** Each tab is one button with a small close cross inside
  it, and a thin line between tabs, instead of a label, a separate framed
  × and a separator. A tab takes about a third less room, so more fit.

- **Ctrl+Q no longer quits dnp.** That was a default of the GUI toolkit;
  Ctrl+Q now toggles comments, as in Notepad++. Quit with File → Exit or by
  closing the window.

- **Esc closes the Find and Preferences windows** when you are in them
  (just opened, or clicked into). After a click into the text, Esc is the
  editor's again and the window stays. The dialogs (Go To Line, About, Run
  a Macro, Save changes?) already closed on Esc.

- **Quick search bar** is now an option in the View menu (View → Quick
  Search Bar) and stays on, across restarts too, until turned off. Esc
  goes back to the text without hiding it; × hides it. The Search menu
  entry is renamed from Incremental Search to Quick Search (still
  Ctrl+Alt+I).

### Fixed

- **Files saved under a new name were readable only by you** (permissions
  600). They now get the usual permissions for new files (644 with the
  common umask), like files other programs create. Saving over an existing
  file still keeps its permissions.

## [0.5.0] - 2026-12-11

### Added

- **Mark.** The Find window has a Mark tab (Search → Mark…, Ctrl+M), as in
  Notepad++: Mark All highlights every match in its own colour and reports
  the count; the marks stay until Search → Clear All Marks. "Bookmark line"
  also bookmarks the matching lines.
- **Incremental search** (Search → Incremental Search, Ctrl+Alt+I): a quick
  search bar under the editor that finds as you type and shows the match
  count, with next/previous, Match case and Highlight all.
- **Show whitespace and line endings.** View → Show Symbol has Show
  Whitespace and Tab (spaces as dots, tabs as arrows), Show End of Line
  (`CR` / `LF` marks after each line) and Show All Characters, as in
  Notepad++. The symbols' colour is in Preferences → Colors.
- **Dark Light theme** (View → Theme and Preferences): dark grey instead of
  near-black, with lighter panels and widgets. Its code colours and its
  highlights (search matches, highlighted word, brackets, bookmarks) are
  tuned for the grey background, and Preferences → Colors keeps separate
  choices for it.

### Changed

- **Tab bar scrolling.** When the tabs don't fit, the tab bar no longer
  shows a scroll bar on hover. Arrow buttons at its right end scroll the
  tabs instead, and so does the mouse wheel over the tabs. Switching to a
  tab out of view scrolls it into view.

### Fixed

- The editor keeps the keyboard when a panel around it opens or closes
  (such as the new quick search bar).

## [0.4.0] - 2026-12-11

### Added

- **Editor colours.** Settings → Preferences → Colors sets the colour of
  plain text and selected text, and of the background, selection, current
  line, search matches, highlighted word, line numbers, cursor and
  bookmarks. Each colour has its own Reset. Dark and light themes keep
  separate choices. Syntax-highlighted code keeps its language colours.
- **Toolbar** under the menu with New, Open, Save, Save All, Close, Close
  All, Cut, Copy, Paste, Undo, Redo, Find, Replace, Zoom In and Zoom Out.
  Buttons grey out when they would do nothing. View → Toolbar hides it.
- **File → Save All** saves every modified file, asking for a name for each
  new one. **File → Close All** closes every tab, asking about unsaved ones.
- **Drag tabs** to put them in another order.
- **Brace matching.** With the cursor next to a bracket — `( ) [ ] { }` —
  that bracket and its partner are highlighted; a bracket without a partner
  is marked red. Both colours can be changed in Preferences → Colors.
- **Tab menu.** Right-clicking a tab offers Close, Close Others, Close to
  the Right, Copy Path and Open Containing Folder. The folder opens in the
  file manager with the file selected, where the file manager supports it.

### Changed

- New files are named "new 1", "new 2", "new 3" and so on, as in
  Notepad++. A new file takes the lowest number no open new file uses, and
  keeps its name across restarts.

### Fixed

- The applications menu entry and the package description now read
  "Dude's Notepad", matching the title bar and the About dialog.

## [0.3.0] - 2026-12-10

### Added

- **Word wrap.** View → Word Wrap, Alt+Z or Preferences → Editing (off by
  default). Long lines break at the window edge, after a space where
  possible. The arrow keys, PageUp/PageDown and the mouse wheel move by
  screen rows. Large files stay fast, because only the visible lines are
  wrapped.
- **Bookmarks.** Click the new margin next to the line numbers, or press
  Ctrl+F2, to mark a line. F2 and Shift+F2 jump to the next and previous
  bookmark, and Search → Bookmarks can clear them all. Bookmarks move with
  their lines as you edit and are kept with the session.
- **Smart highlighting.** Selecting a whole word, for example with a
  double-click, highlights its other occurrences on screen, ignoring case.
  It can be turned off in Preferences.
- **Right-click menu** in the text area with Undo, Redo, Cut, Copy, Paste,
  Delete and Select All.
- Double-clicking empty space in the tab bar opens a new tab.

### Fixed

- Release packages no longer pick up packages left over from earlier
  builds. The v0.2.0 release briefly carried a stray 0.1.0 `.rpm`.

## [0.2.0] - 2026-12-10

### Added

- **Unsaved changes survive closing dnp**, as in Notepad++. Exit no longer
  asks to save. The next start brings back every tab, new files included,
  still unsaved. The text is backed up every 7 seconds, so a crash loses at
  most a few seconds of work. File → Keep Unsaved Changes on Exit turns
  this off.
- **Zoom** the editor text with Ctrl+mouse wheel, Ctrl+Plus/Minus (Ctrl+0
  for 100%) or the slider under View, from 30% to 400%.
- **Light and dark themes.** By default dnp follows the desktop's setting
  through the freedesktop portal and switches live when it changes. You can
  also pick Light or Dark by hand under View → Theme.
- **Settings → Preferences**, one window with every setting.
- **About dialog** under Help, with the version, license and project link.
- **One window per display** by default. `dnp FILE…` opens the files as
  tabs in the running window and brings it to the front. More windows can
  be allowed in Preferences, or started with `dnp --new-instance`.

### Changed

- The title bar reads "dnp - Dude's Notepad".

## [0.1.0] - 2026-12-10

First release.

### Added

- **Opens very large files** (many GB) instantly. Files are memory-mapped,
  edits go into a piece table, lines are indexed in the background, and only
  the visible lines are drawn.
- Tabs, undo/redo, background saving, recent files, and session restore
  with cursor and scroll positions.
- **Find and replace** in Normal, Extended and Regular expression modes;
  find in files; go to line. Every search runs in the background and can
  be stopped.
- **Syntax highlighting** (tree-sitter) for Bash, C, C++, CSS, Go, HTML,
  Java, JavaScript, JSON, Markdown, Python, Rust, TOML, TypeScript/TSX,
  XML and YAML, including languages embedded in another (for example
  scripts in HTML, code blocks in Markdown).
- **Column (rectangular) selection** and editing, macros, and reloading of
  files changed on disk.
- **Encodings:** UTF-8, UTF-16 and the common legacy encodings are
  detected, edited and saved back as they were. Files can also be reopened
  in, or converted to, another encoding.
- Runs natively on X11 and Wayland, including files dropped onto the window.
- `.deb`, `.rpm` and Arch packages for each release.

[Unreleased]: https://github.com/dudewayne/dudes-notepad/compare/v0.10.0...HEAD
[0.10.0]: https://github.com/dudewayne/dudes-notepad/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/dudewayne/dudes-notepad/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/dudewayne/dudes-notepad/compare/v0.7.5...v0.8.0
[0.7.5]: https://github.com/dudewayne/dudes-notepad/compare/v0.7.4...v0.7.5
[0.7.4]: https://github.com/dudewayne/dudes-notepad/compare/v0.7.3...v0.7.4
[0.7.3]: https://github.com/dudewayne/dudes-notepad/compare/v0.7.2...v0.7.3
[0.7.2]: https://github.com/dudewayne/dudes-notepad/compare/v0.7.1...v0.7.2
[0.7.1]: https://github.com/dudewayne/dudes-notepad/compare/v0.7.0...v0.7.1
[0.7.0]: https://github.com/dudewayne/dudes-notepad/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/dudewayne/dudes-notepad/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/dudewayne/dudes-notepad/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/dudewayne/dudes-notepad/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/dudewayne/dudes-notepad/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/dudewayne/dudes-notepad/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/dudewayne/dudes-notepad/releases/tag/v0.1.0
