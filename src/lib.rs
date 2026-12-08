//! A minimal nano-like text editor for `no_std` environments.
//!
//! `editor-nostd` manages an in-memory text buffer and renders via ANSI escape
//! sequences. It does not perform any I/O itself -- the caller receives buffer
//! contents on save (Ctrl+S), persists them however it likes, and calls
//! [`Editor::mark_saved`] once the write succeeds.
//!
//! This crate is `#![no_std]` and depends only on `alloc` and `pc-keyboard`.
//!
//! # Features
//!
//! - Insert, delete, backspace, and enter (line splitting)
//! - Arrow key navigation, Home, End, Page Up, Page Down, Delete
//! - Ctrl+S save, Ctrl+Q quit, Ctrl+X cut line, Ctrl+U paste cut line
//! - Tab inserts 4 spaces
//! - Line-number gutter (widens automatically for large files)
//! - Status bar with filename, modified indicator, cursor position
//! - Vertical and horizontal scrolling for large files / long lines
//! - CRLF line endings normalized on load
//! - Full ANSI escape sequence rendering
//!
//! # Usage
//!
//! ```rust
//! use editor_nostd::{Editor, EditorAction};
//! use pc_keyboard::DecodedKey;
//!
//! let mut ed = Editor::new(80, 24);
//! ed.load("hello.rs", "fn main() {\n    println!(\"Hello\");\n}");
//!
//! // Process a keypress
//! let action = ed.handle_key(DecodedKey::Unicode('x'));
//! match action {
//!     EditorAction::Continue => { /* re-render */ }
//!     EditorAction::Save(filename) => {
//!         // persist ed.content(); then ed.mark_saved() on success
//!     }
//!     EditorAction::Quit => { /* exit editor */ }
//! }
//!
//! // Get ANSI-rendered output
//! let screen = ed.render();
//! ```

#![no_std]
extern crate alloc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;
use pc_keyboard::{DecodedKey, KeyCode};

// ─── Public types ────────────────────────────────────────────────────────────

/// Action returned by the editor after processing a keypress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorAction {
    /// Nothing special happened; the caller should re-render.
    Continue,
    /// The user pressed Ctrl+S. Contains the filename.
    Save(String),
    /// The user pressed Ctrl+Q.
    Quit,
}

/// A minimal text editor that operates on an in-memory buffer.
pub struct Editor {
    /// Lines of text, each a `Vec<char>` so we can handle any Unicode.
    lines: Vec<Vec<char>>,
    /// Current cursor row (0-indexed into `lines`).
    cursor_row: usize,
    /// Current cursor column (0-indexed into the current line).
    cursor_col: usize,
    /// First visible line index (vertical scroll offset).
    scroll_offset: usize,
    /// First visible column of the current line (horizontal scroll offset).
    h_scroll: usize,
    /// Name shown in the status bar.
    filename: String,
    /// Whether the buffer has been modified since last save/load.
    modified: bool,
    /// Terminal width in columns.
    width: usize,
    /// Terminal height in rows.
    height: usize,
    /// Clipboard for cut-line (Ctrl+X).
    cut_buffer: Option<Vec<char>>,
}

// ─── Line-number gutter width ────────────────────────────────────────────────
// The gutter is "NNNN │ ": a right-justified line number, a space, and the │
// separator. GUTTER_WIDTH is the *minimum* (fits 4-digit line numbers); the
// actual width grows with the file via Editor::gutter_width() so that files
// with more than 9999 lines don't shift the text and desync the cursor.
const GUTTER_WIDTH: usize = 6; // minimum: "  1 │ "

/// Number of decimal digits in `n` (at least 1).
fn decimal_digits(n: usize) -> usize {
    let mut digits = 1;
    let mut v = n;
    while v >= 10 {
        v /= 10;
        digits += 1;
    }
    digits
}

// ─── Implementation ──────────────────────────────────────────────────────────

impl Editor {
    /// Create a new empty editor sized for the given terminal dimensions.
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            lines: vec![Vec::new()],
            cursor_row: 0,
            cursor_col: 0,
            scroll_offset: 0,
            h_scroll: 0,
            filename: String::from("[untitled]"),
            modified: false,
            width,
            height,
            cut_buffer: None,
        }
    }

    /// Load file content into the editor, replacing whatever was there.
    ///
    /// CRLF line endings are normalized to LF: a trailing `\r` on each line
    /// is dropped. Otherwise `render()` would emit the stray `\r` verbatim,
    /// which terminals interpret as "return cursor to column 0" and the line
    /// would render corrupted.
    pub fn load(&mut self, filename: &str, content: &str) {
        self.filename = String::from(filename);
        self.lines.clear();
        for line in content.split('\n') {
            let mut chars: Vec<char> = line.chars().collect();
            if chars.last() == Some(&'\r') {
                chars.pop();
            }
            self.lines.push(chars);
        }
        if self.lines.is_empty() {
            self.lines.push(Vec::new());
        }
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.scroll_offset = 0;
        self.h_scroll = 0;
        self.modified = false;
    }

    /// Resize the editor viewport.
    pub fn resize(&mut self, width: usize, height: usize) {
        self.width = width;
        self.height = height;
        self.ensure_cursor_visible();
    }

    /// Process a single keypress and return the resulting action.
    pub fn handle_key(&mut self, key: DecodedKey) -> EditorAction {
        match key {
            DecodedKey::Unicode(c) => self.handle_unicode(c),
            DecodedKey::RawKey(k) => self.handle_raw_key(k),
        }
    }

    /// Render the entire editor screen as a string of ANSI escape sequences.
    ///
    /// The output clears the screen, draws line-numbered content, a status bar,
    /// and a help bar, then positions the cursor.
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(self.width * self.height * 2);

        // Hide cursor + move to top-left.
        let _ = out.write_str("\x1b[?25l\x1b[H");

        let text_rows = self.text_rows();
        let text_cols = self.text_cols();
        let gutter_digits = self.gutter_width() - 2;

        for row in 0..text_rows {
            let line_idx = self.scroll_offset + row;

            // Move to start of this row.
            let _ = write!(out, "\x1b[{};1H", row + 1);

            if line_idx < self.lines.len() {
                // Line number in gutter (1-indexed).
                let _ = write!(
                    out,
                    "\x1b[90m{:>w$} \x1b[34m\u{2502}\x1b[0m",
                    line_idx + 1,
                    w = gutter_digits
                );

                // Line content, windowed by the horizontal scroll offset.
                let line = &self.lines[line_idx];
                let start = core::cmp::min(self.h_scroll, line.len());
                let end = core::cmp::min(start + text_cols, line.len());
                for ch in &line[start..end] {
                    out.push(*ch);
                }
            } else {
                // Tilde for lines past end of file.
                let _ = write!(
                    out,
                    "\x1b[90m{:>w$} \x1b[34m\u{2502}\x1b[0m",
                    "~",
                    w = gutter_digits
                );
            }

            // Clear to end of line.
            let _ = out.write_str("\x1b[K");
        }

        // ── Status bar ───────────────────────────────────────────────────
        let _ = write!(out, "\x1b[{};1H", text_rows + 1);
        let _ = out.write_str("\x1b[7m"); // Reverse video.

        let mod_indicator = if self.modified { " [+]" } else { "" };
        let left = {
            let mut s = String::new();
            let _ = write!(s, " {}{}", self.filename, mod_indicator);
            s
        };
        let right = {
            let mut s = String::new();
            let _ = write!(
                s,
                "Ln {}, Col {} ",
                self.cursor_row + 1,
                self.cursor_col + 1
            );
            s
        };

        // Measure in characters, not bytes: byte-length misplaces the
        // right-aligned block for multibyte filenames, and a filename longer
        // than the terminal would wrap the line and corrupt the screen. Trim
        // `left` as needed and always keep `right` (Ln/Col) fully visible.
        let right_len = right.chars().count();
        let left_room = self.width.saturating_sub(right_len);
        let mut status: String = left.chars().take(left_room).collect();
        let fill = self
            .width
            .saturating_sub(status.chars().count() + right_len);
        for _ in 0..fill {
            status.push(' ');
        }
        status.push_str(&right);
        // Final clamp for degenerate widths where `right` alone doesn't fit.
        if status.chars().count() > self.width {
            status = status.chars().take(self.width).collect();
        }

        let _ = out.write_str(&status);
        let _ = out.write_str("\x1b[0m"); // Reset.

        // ── Help bar ─────────────────────────────────────────────────────
        let _ = write!(out, "\x1b[{};1H", text_rows + 2);
        let _ = out.write_str("\x1b[90m ^S Save  ^Q Quit  ^X Cut line  ^U Paste\x1b[0m\x1b[K");

        // ── Position the cursor ──────────────────────────────────────────
        let screen_row = self.cursor_row.saturating_sub(self.scroll_offset) + 1;
        let screen_col = self.cursor_col.saturating_sub(self.h_scroll) + self.gutter_width() + 1;
        let _ = write!(out, "\x1b[{};{}H", screen_row, screen_col);

        // Show cursor.
        let _ = out.write_str("\x1b[?25h");

        out
    }

    /// Return the full buffer content as a plain `String`.
    pub fn content(&self) -> String {
        let mut s = String::new();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                s.push('\n');
            }
            for ch in line {
                s.push(*ch);
            }
        }
        s
    }

    /// Mark the buffer as saved, clearing the modified flag.
    ///
    /// The editor performs no I/O itself: after it returns
    /// [`EditorAction::Save`], the caller persists [`Editor::content`]. Call
    /// this once that write succeeds so the status bar stops showing the
    /// `[+]` modified indicator. Without it the flag (and the indicator) can
    /// never be cleared, since the buffer fields are private.
    pub fn mark_saved(&mut self) {
        self.modified = false;
    }

    // ── Helpers ──────────────────────────────────────────────────────────

    /// Number of rows available for text (excludes status bar + help bar).
    fn text_rows(&self) -> usize {
        if self.height > 2 {
            self.height - 2
        } else {
            1
        }
    }

    /// Number of columns available for text (excludes the gutter).
    fn text_cols(&self) -> usize {
        let gw = self.gutter_width();
        if self.width > gw {
            self.width - gw
        } else {
            1
        }
    }

    /// Width of the line-number gutter in terminal columns.
    fn gutter_width(&self) -> usize {
        let digits = decimal_digits(self.lines.len().max(1));
        core::cmp::max(digits + 2, GUTTER_WIDTH)
    }

    /// Ensure the cursor is within the visible scroll window (both axes).
    fn ensure_cursor_visible(&mut self) {
        let rows = self.text_rows();
        if self.cursor_row < self.scroll_offset {
            self.scroll_offset = self.cursor_row;
        } else if self.cursor_row >= self.scroll_offset + rows {
            self.scroll_offset = self.cursor_row - rows + 1;
        }
        let cols = self.text_cols();
        if self.cursor_col < self.h_scroll {
            self.h_scroll = self.cursor_col;
        } else if self.cursor_col >= self.h_scroll + cols {
            self.h_scroll = self.cursor_col - cols + 1;
        }
    }

    /// Clamp cursor_col so it does not exceed the current line length.
    fn clamp_col(&mut self) {
        let len = self.lines[self.cursor_row].len();
        if self.cursor_col > len {
            self.cursor_col = len;
        }
    }

    fn handle_unicode(&mut self, c: char) -> EditorAction {
        let action = match c {
            // Ctrl+S — save.
            '\x13' => EditorAction::Save(self.filename.clone()),

            // Ctrl+Q — quit.
            '\x11' => EditorAction::Quit,

            // Ctrl+X — cut current line.
            '\x18' => {
                self.cut_buffer = Some(self.lines[self.cursor_row].clone());
                if self.lines.len() > 1 {
                    self.lines.remove(self.cursor_row);
                    if self.cursor_row >= self.lines.len() {
                        self.cursor_row = self.lines.len() - 1;
                    }
                } else {
                    self.lines[0].clear();
                }
                self.clamp_col();
                self.ensure_cursor_visible();
                self.modified = true;
                EditorAction::Continue
            }

            // Ctrl+U — paste the cut line below the current line.
            // The cut buffer is kept (yank-style) so it can be pasted again.
            '\x15' => {
                if let Some(line) = self.cut_buffer.clone() {
                    self.lines.insert(self.cursor_row + 1, line);
                    self.modified = true;
                }
                EditorAction::Continue
            }

            // Enter — split line at cursor.
            '\n' | '\r' => {
                let rest: Vec<char> = self.lines[self.cursor_row]
                    .drain(self.cursor_col..)
                    .collect();
                self.cursor_row += 1;
                self.lines.insert(self.cursor_row, rest);
                self.cursor_col = 0;
                self.ensure_cursor_visible();
                self.modified = true;
                EditorAction::Continue
            }

            // Backspace (some terminals send 0x08, some send 0x7F).
            '\x08' | '\x7f' => {
                if self.cursor_col > 0 {
                    self.cursor_col -= 1;
                    self.lines[self.cursor_row].remove(self.cursor_col);
                    self.modified = true;
                } else if self.cursor_row > 0 {
                    // Join with previous line.
                    let current = self.lines.remove(self.cursor_row);
                    self.cursor_row -= 1;
                    self.cursor_col = self.lines[self.cursor_row].len();
                    self.lines[self.cursor_row].extend(current);
                    self.ensure_cursor_visible();
                    self.modified = true;
                }
                EditorAction::Continue
            }

            // Tab — insert 4 spaces.
            '\t' => {
                for _ in 0..4 {
                    self.lines[self.cursor_row].insert(self.cursor_col, ' ');
                    self.cursor_col += 1;
                }
                self.modified = true;
                EditorAction::Continue
            }

            // Regular printable character.
            c if c >= ' ' => {
                self.lines[self.cursor_row].insert(self.cursor_col, c);
                self.cursor_col += 1;
                self.modified = true;
                EditorAction::Continue
            }

            // Ignore other control characters.
            _ => EditorAction::Continue,
        };
        // Any keypress may have moved the cursor; keep it on screen.
        self.ensure_cursor_visible();
        action
    }

    fn handle_raw_key(&mut self, key: KeyCode) -> EditorAction {
        // Depending on the terminal and keyboard layout, the same physical
        // key can arrive either as Unicode or as a raw key code; handle both.
        match key {
            KeyCode::Backspace => return self.handle_unicode('\x7f'),
            KeyCode::Tab => return self.handle_unicode('\t'),
            KeyCode::Return | KeyCode::NumpadEnter => return self.handle_unicode('\n'),
            _ => {}
        }
        match key {
            KeyCode::ArrowUp => {
                if self.cursor_row > 0 {
                    self.cursor_row -= 1;
                    self.clamp_col();
                    self.ensure_cursor_visible();
                }
            }
            KeyCode::ArrowDown => {
                if self.cursor_row + 1 < self.lines.len() {
                    self.cursor_row += 1;
                    self.clamp_col();
                    self.ensure_cursor_visible();
                }
            }
            KeyCode::ArrowLeft => {
                if self.cursor_col > 0 {
                    self.cursor_col -= 1;
                } else if self.cursor_row > 0 {
                    self.cursor_row -= 1;
                    self.cursor_col = self.lines[self.cursor_row].len();
                    self.ensure_cursor_visible();
                }
            }
            KeyCode::ArrowRight => {
                let len = self.lines[self.cursor_row].len();
                if self.cursor_col < len {
                    self.cursor_col += 1;
                } else if self.cursor_row + 1 < self.lines.len() {
                    self.cursor_row += 1;
                    self.cursor_col = 0;
                    self.ensure_cursor_visible();
                }
            }
            KeyCode::Home => {
                self.cursor_col = 0;
            }
            KeyCode::End => {
                self.cursor_col = self.lines[self.cursor_row].len();
            }
            KeyCode::PageUp => {
                let jump = self.text_rows();
                self.cursor_row = self.cursor_row.saturating_sub(jump);
                self.clamp_col();
                self.ensure_cursor_visible();
            }
            KeyCode::PageDown => {
                let jump = self.text_rows();
                self.cursor_row =
                    core::cmp::min(self.cursor_row + jump, self.lines.len().saturating_sub(1));
                self.clamp_col();
                self.ensure_cursor_visible();
            }
            KeyCode::Delete => {
                let len = self.lines[self.cursor_row].len();
                if self.cursor_col < len {
                    self.lines[self.cursor_row].remove(self.cursor_col);
                    self.modified = true;
                } else if self.cursor_row + 1 < self.lines.len() {
                    // Join next line onto current.
                    let next = self.lines.remove(self.cursor_row + 1);
                    self.lines[self.cursor_row].extend(next);
                    self.modified = true;
                }
            }
            _ => {}
        }
        // Any keypress may have moved the cursor; keep it on screen.
        self.ensure_cursor_visible();
        EditorAction::Continue
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn new_editor_has_one_empty_line() {
        let ed = Editor::new(80, 24);
        assert_eq!(ed.lines.len(), 1);
        assert!(ed.lines[0].is_empty());
        assert_eq!(ed.cursor_row, 0);
        assert_eq!(ed.cursor_col, 0);
    }

    #[test]
    fn load_splits_lines() {
        let mut ed = Editor::new(80, 24);
        ed.load("test.rs", "hello\nworld\nfoo");
        assert_eq!(ed.lines.len(), 3);
        assert_eq!(ed.content(), "hello\nworld\nfoo");
        assert!(!ed.modified);
    }

    #[test]
    fn insert_characters() {
        let mut ed = Editor::new(80, 24);
        ed.handle_key(DecodedKey::Unicode('H'));
        ed.handle_key(DecodedKey::Unicode('i'));
        assert_eq!(ed.content(), "Hi");
        assert!(ed.modified);
        assert_eq!(ed.cursor_col, 2);
    }

    #[test]
    fn enter_splits_line() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "abcd");
        ed.cursor_col = 2;
        ed.handle_key(DecodedKey::Unicode('\n'));
        assert_eq!(ed.lines.len(), 2);
        assert_eq!(ed.content(), "ab\ncd");
        assert_eq!(ed.cursor_row, 1);
        assert_eq!(ed.cursor_col, 0);
    }

    #[test]
    fn backspace_deletes_char() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "abc");
        ed.cursor_col = 3;
        ed.handle_key(DecodedKey::Unicode('\x08'));
        assert_eq!(ed.content(), "ab");
    }

    #[test]
    fn backspace_joins_lines() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "ab\ncd");
        ed.cursor_row = 1;
        ed.cursor_col = 0;
        ed.handle_key(DecodedKey::Unicode('\x08'));
        assert_eq!(ed.content(), "abcd");
        assert_eq!(ed.cursor_row, 0);
        assert_eq!(ed.cursor_col, 2);
    }

    #[test]
    fn ctrl_s_returns_save() {
        let mut ed = Editor::new(80, 24);
        ed.load("myfile.rs", "code");
        let action = ed.handle_key(DecodedKey::Unicode('\x13'));
        assert_eq!(action, EditorAction::Save(String::from("myfile.rs")));
    }

    #[test]
    fn ctrl_q_returns_quit() {
        let mut ed = Editor::new(80, 24);
        let action = ed.handle_key(DecodedKey::Unicode('\x11'));
        assert_eq!(action, EditorAction::Quit);
    }

    #[test]
    fn ctrl_x_cuts_line() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "aaa\nbbb\nccc");
        ed.cursor_row = 1;
        ed.handle_key(DecodedKey::Unicode('\x18'));
        assert_eq!(ed.content(), "aaa\nccc");
        assert_eq!(ed.cursor_row, 1);
    }

    #[test]
    fn arrow_keys_move_cursor() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "hello\nworld");
        ed.handle_key(DecodedKey::RawKey(KeyCode::ArrowDown));
        assert_eq!(ed.cursor_row, 1);
        ed.handle_key(DecodedKey::RawKey(KeyCode::ArrowRight));
        assert_eq!(ed.cursor_col, 1);
        ed.handle_key(DecodedKey::RawKey(KeyCode::ArrowUp));
        assert_eq!(ed.cursor_row, 0);
        assert_eq!(ed.cursor_col, 1);
        ed.handle_key(DecodedKey::RawKey(KeyCode::ArrowLeft));
        assert_eq!(ed.cursor_col, 0);
    }

    /// Parse the final cursor-positioning escape (`\x1b[{row};{col}H`)
    /// that `render()` emits just before showing the cursor.
    fn last_cursor_position(screen: &str) -> (usize, usize) {
        let head = screen
            .strip_suffix("\x1b[?25h")
            .expect("render ends with show-cursor");
        let idx = head.rfind("\x1b[").expect("has positioning escape");
        let spec = &head[idx + 2..];
        let spec = spec.strip_suffix('H').expect("H-terminated");
        let mut parts = spec.split(';');
        let row: usize = parts.next().unwrap().parse().unwrap();
        let col: usize = parts.next().unwrap().parse().unwrap();
        (row, col)
    }

    /// Extract the reverse-video status-bar segment from `render()` output.
    fn status_bar_segment(rendered: &str) -> String {
        let start = rendered.find("\x1b[7m").expect("reverse video") + 4;
        let rest = &rendered[start..];
        let end = rest.find("\x1b[0m").expect("reset after status bar");
        String::from(&rest[..end])
    }

    #[test]
    fn mark_saved_clears_modified_flag() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "x");
        assert!(!ed.modified);
        ed.handle_key(DecodedKey::Unicode('y')); // an edit
        assert!(ed.modified);
        // Before: no way to clear the flag — the [+] indicator was stuck on
        // forever, even after the caller had persisted the buffer.
        ed.mark_saved();
        assert!(!ed.modified);
        let bar = status_bar_segment(&ed.render());
        assert!(!bar.contains("[+]"));
    }

    #[test]
    fn status_bar_never_exceeds_terminal_width() {
        let width = 40;
        let mut ed = Editor::new(width, 24);
        ed.load(&"a".repeat(100), "x");
        let bar = status_bar_segment(&ed.render());
        assert!(
            bar.chars().count() <= width,
            "status bar {} chars overflows width {}",
            bar.chars().count(),
            width
        );
        // The Ln/Col indicator is the important part and must survive truncation.
        assert!(bar.contains("Ln 1"));
        assert!(bar.contains("Col 1"));
    }

    #[test]
    fn status_bar_multibyte_name_is_char_aligned() {
        // 'é' is 2 bytes but 1 char; measuring the fill in bytes misplaces the
        // right-aligned Ln/Col block. The bar must be exactly `width` chars wide.
        let mut ed = Editor::new(40, 24);
        ed.load("café.txt", "x");
        let bar = status_bar_segment(&ed.render());
        assert_eq!(bar.chars().count(), 40);
    }

    #[test]
    fn status_bar_fills_to_exact_width() {
        let mut ed = Editor::new(40, 24);
        ed.load("f.txt", "x");
        let bar = status_bar_segment(&ed.render());
        assert_eq!(bar.chars().count(), 40);
    }

    #[test]
    fn gutter_widens_for_large_files() {
        let mut ed = Editor::new(80, 24);
        let mut content = String::new();
        for i in 0..10_001 {
            if i > 0 {
                content.push('\n');
            }
            content.push_str("line");
        }
        ed.load("big.txt", &content);
        for _ in 0..10_000 {
            ed.handle_key(DecodedKey::RawKey(KeyCode::ArrowDown));
        }
        let rendered = ed.render();
        // The 5-digit line number must fit inside the gutter: text and cursor
        // stay aligned (gutter = 5 digits + space + bar = 7 cols, text at col 8).
        assert!(rendered.contains("\x1b[90m10001 \x1b[34m"));
        let (_row, col) = last_cursor_position(&rendered);
        assert_eq!(col, 8);
    }

    #[test]
    fn ctrl_u_pastes_cut_line() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "aaa\nbbb");
        ed.handle_key(DecodedKey::Unicode('\x18')); // Ctrl+X cuts "aaa"
        assert_eq!(ed.content(), "bbb");
        ed.handle_key(DecodedKey::Unicode('\x15')); // Ctrl+U pastes below
        assert_eq!(ed.content(), "bbb\naaa");
        assert!(ed.modified);
        // The cut buffer survives pasting (yank-style), so repeat pastes work.
        ed.handle_key(DecodedKey::Unicode('\x15'));
        assert_eq!(ed.content(), "bbb\naaa\naaa");
    }

    #[test]
    fn ctrl_u_without_cut_is_noop() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "only");
        ed.handle_key(DecodedKey::Unicode('\x15'));
        assert_eq!(ed.content(), "only");
        assert!(!ed.modified);
    }

    #[test]
    fn raw_keys_backspace_tab_return() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "ab");
        ed.cursor_col = 2;
        // Depending on terminal/layout, these keys can arrive as raw key
        // codes instead of Unicode; they must behave identically.
        ed.handle_key(DecodedKey::RawKey(KeyCode::Backspace));
        assert_eq!(ed.content(), "a");
        ed.handle_key(DecodedKey::RawKey(KeyCode::Tab));
        assert_eq!(ed.content(), "a    ");
        ed.handle_key(DecodedKey::RawKey(KeyCode::Return));
        assert_eq!(ed.lines.len(), 2);
        ed.handle_key(DecodedKey::RawKey(KeyCode::NumpadEnter));
        assert_eq!(ed.lines.len(), 3);
    }

    #[test]
    fn cursor_stays_on_screen_on_long_lines() {
        let mut ed = Editor::new(20, 10);
        ed.load("f.txt", &"x".repeat(100));
        ed.handle_key(DecodedKey::RawKey(KeyCode::End));
        assert_eq!(ed.cursor_col, 100);
        let (row, col) = last_cursor_position(&ed.render());
        assert!(col <= 20, "cursor col {col} past right edge");
        assert!((1..=10).contains(&row), "cursor row {row} off screen");
        // Scrolling back to the start brings the cursor to the first text column.
        ed.handle_key(DecodedKey::RawKey(KeyCode::Home));
        let (_row2, col2) = last_cursor_position(&ed.render());
        assert_eq!(col2, GUTTER_WIDTH + 1);
    }

    #[test]
    fn load_normalizes_crlf_line_endings() {
        let mut ed = Editor::new(80, 24);
        ed.load("f.txt", "a\r\nb\r\n");
        // A stray \r at end-of-line would be emitted verbatim by render(),
        // resetting the terminal cursor to column 0 mid-line.
        assert_eq!(ed.lines[0], vec!['a']);
        assert_eq!(ed.content(), "a\nb\n");
        assert!(!ed.render().contains('\r'));
    }

    #[test]
    fn render_produces_output() {
        let mut ed = Editor::new(80, 24);
        ed.load("test.txt", "line 1\nline 2");
        let rendered = ed.render();
        // Should contain ANSI escape sequences and the filename.
        assert!(rendered.contains("test.txt"));
        assert!(rendered.contains("Ln 1"));
    }

    #[test]
    fn scroll_on_many_lines() {
        let mut ed = Editor::new(80, 10); // 8 text rows (10 - status - help)
        let mut content = String::new();
        for i in 0..20 {
            if i > 0 {
                content.push('\n');
            }
            content.push_str("line");
        }
        ed.load("big.txt", &content);

        // Move to the bottom.
        for _ in 0..19 {
            ed.handle_key(DecodedKey::RawKey(KeyCode::ArrowDown));
        }
        assert_eq!(ed.cursor_row, 19);
        // scroll_offset should have adjusted.
        assert!(ed.scroll_offset > 0);
    }
}
