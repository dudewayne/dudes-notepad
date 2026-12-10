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
  piece table, background line indexing, encoding/line-ending detection.
- `crates/dnp` — the egui application (`dnp` executable).

## How large files stay fast

1. Files are memory-mapped, not read; opening is O(1).
2. Edits go into a piece table; the original file is never copied.
3. Line starts are indexed on a background thread; scanned pages are released.
4. Only the visible lines are fetched and drawn.

## Keyboard

| Keys | Action |
|---|---|
| Ctrl+N / Ctrl+O / Ctrl+W | New / open / close tab |
| Ctrl+S / Ctrl+Shift+S | Save / save as |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+Z / Ctrl+Y (Ctrl+Shift+Z) | Undo / redo |
| Ctrl+X / C / V, Ctrl+A | Clipboard, select all |
| Ctrl+D | Duplicate line |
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
