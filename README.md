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
