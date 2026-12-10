# dnp — Dude's NotePad

A fast, Notepad++-style text editor for Linux, written in Rust with egui.
Built from the ground up to open very large (multi-GB) files instantly.

## Build & run

```bash
cargo run --release -- path/to/file.txt
```

The binary ends up at `target/release/dnp`.

To install it for your user, with a menu entry and icon (`~/.local/bin`,
`~/.local/share/applications`, `~/.local/share/icons`):

```bash
scripts/install.sh
```

`scripts/install.sh --uninstall` removes those files again.

## Releases

Each release on GitHub has a `.deb` (Debian, Ubuntu, Mint), an `.rpm`
(Fedora, openSUSE) and an Arch package (`.pkg.tar.zst`), plus `SHA256SUMS`.
They need glibc 2.35 or newer (Ubuntu 22.04 and later).

To make a release:

1. Raise `version` in the root `Cargo.toml` (e.g. to `0.2.0`), run
   `cargo build` so `Cargo.lock` follows, and commit.
2. Tag the commit and push the tag:

   ```bash
   git tag -s v0.2.0 -m "dnp 0.2.0"
   git push origin v0.2.0
   ```

The workflow in `.github/workflows/release.yml` runs the tests, builds the
packages and publishes the release; it refuses a tag that does not match
the version. Running the workflow by hand (Actions → Release → Run
workflow) builds the packages as downloadable artifacts without
publishing anything.

## Layout

- `crates/dnp-core` — GUI-independent text engine: memory-mapped sources,
  piece table, background line indexing, encoding/line-ending detection,
  search (regex, windowed scanning, find in files).
- `crates/dnp-syntax` — tree-sitter syntax highlighting: language detection,
  incremental background parsing, embedded languages, highlight queries
  per visible range.
- `crates/dnp` — the egui application (`dnp` executable).

## How large files stay fast

1. Files are memory-mapped, not read; opening is O(1).
2. Edits go into a piece table; the original file is never copied.
3. Line starts are indexed on a background thread; scanned pages are released.
4. Only the visible lines are fetched and drawn.
5. Searches scan a snapshot in 8 MiB windows on a background thread and
   release pages as they go; Replace All is applied as one piece-table edit.

## Keyboard

| Keys | Action |
|---|---|
| Ctrl+N / Ctrl+O / Ctrl+W | New / open / close tab |
| Ctrl+S / Ctrl+Shift+S | Save / save as |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+Z / Ctrl+Y (Ctrl+Shift+Z) | Undo / redo |
| Ctrl+X / C / V, Ctrl+A | Clipboard, select all |
| Ctrl+D | Duplicate line |
| Ctrl+F / Ctrl+H / Ctrl+Shift+F | Find / replace / find in files |
| F3 / Shift+F3 | Find next / previous |
| Ctrl+G | Go to line |
| Alt+drag, Alt+Shift+arrows | Column (rectangular) selection |
| Ctrl+Shift+R / Ctrl+Shift+P | Record macro (start/stop) / play it back |
| Ctrl+←/→, Ctrl+Backspace/Delete | Word motion / word delete |
| Home (twice) | First non-blank, then column 0 |
| Ctrl+↑/↓ | Scroll without moving the cursor |

Files are editable once line indexing finishes (shown in the status bar).

## Behaviour

- Saving runs in the background from a snapshot: keep typing while a large
  file is written. It writes a temp file and renames it over the original.
- File dialogs run off the UI thread (desktop portal).
- Open files, cursor and scroll positions, recent files and the window
  geometry are restored on the next start. Stored in `~/.local/share/dnp/`.
- Search modes: Normal, Extended (`\n \r \t \0 \\ \xHH`) and Regular
  expression (Rust `regex` syntax, `^`/`$` per line; replace with `$1` or
  `\1`). Every search runs in the background and can be stopped; matches
  are highlighted while the Find window or results are open. A match is
  found in full up to 64 KiB long.
- Replace All is a single undo step. Find in Files skips binary files and
  hidden folders (unless asked); filters look like `*.rs *.toml !*.lock`.
- Encodings: UTF-8 (with or without BOM), UTF-16 (with or without BOM)
  and the common legacy encodings (Windows-125x, ISO-8859-x, KOI8, Shift_JIS,
  GBK, Big5, EUC-KR, …) are detected, edited as text and saved back in the
  same encoding. Encoding → Reopen with Encoding reads a file differently;
  Encoding → Convert to picks what the next save writes. A save that hits a
  character the encoding cannot store fails and leaves the file as it was.
  Files that are not UTF-8 are decoded into memory when opened.
- Syntax highlighting (tree-sitter) for Bash, C, C++, CSS, Go, HTML, Java,
  JavaScript, JSON, Markdown, Python, Rust, TOML, TypeScript/TSX, XML and
  YAML, including embedded languages: scripts and styles in HTML, code
  blocks, inline markup and HTML in Markdown, macro bodies in Rust. The
  language comes from the file name or a `#!` line; override it in the
  Language menu (the choice is remembered per file). Parsing is
  incremental and runs in the background; only the visible lines are
  queried. Files over 4 MiB (Markdown: 1 MiB, its grammar is slower) are
  shown as plain text, since a parse tree needs about 45 bytes per source
  byte.
- Zoom the editor text with Ctrl+mouse wheel, Ctrl+Plus/Minus (Ctrl+0
  for 100%) or the slider under View, from 30% to 400%. Menus keep their
  size; the level is remembered and shown in the status bar when not 100%.
- Word wrap (View → Word Wrap or Alt+Z): long lines wrap at the window
  edge, at spaces where possible. Column selection is off while wrapping.
- Right-click in the text for Undo, Redo, Cut, Copy, Paste, Delete and Select All.
- Selecting a whole word (for example with a double-click) highlights its
  other occurrences on screen, ignoring case; turn it off in Preferences.
- Bookmarks: click the margin next to a line number (or press Ctrl+F2) to
  mark a line; F2 and Shift+F2 jump to the next and previous one, and
  Search → Bookmarks clears them. Bookmarks move with their lines as you
  edit and are kept with the session.
- Double-click empty space in the tab bar for a new tab.
- One window by default, like Notepad++: `dnp FILE…` while dnp runs on
  the same display opens the files as tabs in the running window and
  brings it to the front. Allow more windows under Settings → Preferences,
  or start one with `dnp --new-instance`.
- Settings → Preferences gathers every setting in one window: theme, text
  zoom, column selection mode, one or more windows, keeping unsaved
  changes on exit and reloading changed files. Changes apply at once and are remembered.
- Light and dark themes: View → Theme follows the desktop by default
  (read from the freedesktop settings portal, which GNOME, KDE, Cinnamon
  and others fill in) and switches live when the desktop does; Light or
  Dark can also be picked by hand. Without a portal dnp stays dark.
- Column selection: typing, Backspace, Delete, cut, copy and paste act on
  every line of the block, as one undo step. A copied block pastes back as
  columns (short lines are padded). If your desktop uses Alt+drag to move
  windows, turn on Edit → Column Selection Mode instead.
- Macros record typing, editing keys and clipboard actions (not mouse
  clicks or searches). Macro → Run a Macro Multiple Times runs it N times
  or until the end of the file. The last macro is kept across restarts.
- Unsaved changes survive closing dnp, like Notepad++: Exit does not ask
  to save, and the next start brings every tab back, new files included,
  still unsaved. Undo leads back to the file as it is on disk. The text is
  backed up every 7 seconds to `~/.local/share/dnp/backup/`, so a crash or
  power loss loses at most those seconds. Tabs over 64 MiB are not backed
  up and are asked about on exit. Turn it off with File → Keep Unsaved
  Changes on Exit.
- Files changed by another program are noticed within 2 seconds: a bar
  offers Reload or Keep mine. With "Always reload unmodified files" they
  reload silently, following the end of the file like `tail -f` when the
  cursor is there. Deleted files can be kept open (saving writes them again).
- If another program cuts an open file short in place, the lost part reads
  as NUL characters instead of crashing dnp, and the bar says so: Reload
  to see the file as it is now.
- Runs natively on X11 and Wayland. Files can be dropped onto the window
  on both (on Wayland dnp listens for drops itself, since winit 0.30 does
  not report them there).
