# dnp — Dude's NotePad

A fast, Notepad++-style text editor for Linux, written in Rust with egui.
Built from the ground up to open very large (multi-GB) files instantly.

## Build & run

```bash
cargo run --release -- path/to/file.txt
```

The binary ends up at `target/release/dnp`.

## Layout

- `crates/dnp-core` — GUI-independent text engine: memory-mapped sources,
  piece table, background line indexing, encoding/line-ending detection,
  search (regex, windowed scanning, find in files).
- `crates/dnp-syntax` — tree-sitter syntax highlighting: language detection,
  incremental background parsing, highlight queries per visible range.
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
- Syntax highlighting (tree-sitter) for Bash, C, C++, CSS, Go, HTML, Java,
  JavaScript, JSON, Python, Rust, TOML, TypeScript/TSX, XML and YAML. The
  language comes from the file name or a `#!` line; override it in the
  Language menu. Parsing is incremental and runs in the background; only
  the visible lines are queried. Files over 4 MiB (or not UTF-8) are shown
  as plain text, since a parse tree needs about 45 bytes per source byte.
