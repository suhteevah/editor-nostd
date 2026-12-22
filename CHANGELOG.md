# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `Editor::mark_saved()` — clears the modified flag after the caller has
  successfully persisted `content()`; previously the `[+]` indicator could
  never be turned off
- Ctrl+U pastes the line cut with Ctrl+X (yank-style: the cut buffer survives
  repeated pastes); shown in the help bar
- Horizontal scrolling — the cursor and line content now stay on screen for
  lines longer than the viewport
- Raw-key handling for Backspace, Tab, Return, and NumpadEnter (some terminals
  and keyboard layouts deliver these as raw key codes instead of Unicode)

### Fixed

- `load()` normalizes CRLF line endings: a stray `\r` used to be kept in the
  buffer and emitted verbatim by `render()`, which terminals interpret as
  "return cursor to column 0", corrupting every rendered line
- Line-number gutter widens for files with more than 9999 lines (it was a
  fixed 4-digit field that shifted the text and desynced the cursor)
- Status bar is measured in characters instead of bytes and clamped to the
  terminal width: multibyte filenames no longer misalign the Ln/Col block, and
  overlong filenames no longer wrap the row and corrupt the screen

## [0.1.0] - 2026-04-02

### Added

- Initial release extracted from [ClaudioOS](https://github.com/suhteevah/claudio-os)
- `Editor` struct with in-memory line buffer (`Vec<Vec<char>>`)
- `EditorAction` enum: `Continue`, `Save(String)`, `Quit`
- Character insertion, deletion (backspace + delete), line splitting (enter)
- Arrow key navigation, Home, End, Page Up, Page Down
- Ctrl+S save, Ctrl+Q quit, Ctrl+X cut line
- Tab inserts 4 spaces
- Line-number gutter with ANSI coloring
- Status bar with filename, modified indicator, cursor position
- Help bar with keyboard shortcut hints
- Vertical scrolling for files larger than the viewport
- Full ANSI escape sequence rendering via `render()`
- `load()` and `content()` for file I/O integration
- `resize()` for dynamic terminal size changes
- 12 unit tests covering all core operations
