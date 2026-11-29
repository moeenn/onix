//! Building blocks shared by the screens: colors, a single-line text input, text wrapping,
//! and the grid of cards used for projects and notes.

use std::ops::Range;

use chrono::{DateTime, Local, Utc};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::model::Status;

pub const ACCENT: Color = Color::Blue;
pub const DESTRUCTIVE: Color = Color::Red;
pub const DIM: Color = Color::DarkGray;
/// Background of search matches; the text on it is black, so it reads in any theme.
pub const MATCH: Color = Color::Yellow;

pub fn status_color(status: Status) -> Color {
    match status {
        Status::Backlog => Color::Gray,
        Status::Ready => Color::Yellow,
        Status::InProgress => Color::Blue,
        Status::Review => Color::LightGreen,
        Status::Completed => Color::Green,
    }
}

/// The status as a colored pill, like " In-Progress ".
pub fn status_pill(status: Status) -> Span<'static> {
    Span::styled(
        format!(" {} ", status.label()),
        Style::new()
            .bg(status_color(status))
            .fg(Color::Black)
            .add_modifier(Modifier::BOLD),
    )
}

/// A rounded box, highlighted while `selected`.
pub fn card(selected: bool) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if selected {
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(DIM)
        })
}

pub fn format_time(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local)
        .format("%b %-d, %Y %H:%M")
        .to_string()
}

/// `area` shrunk to at most `width` by `height`, centered in it.
pub fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// `area` at most `width` wide, centered horizontally, like a clamp.
pub fn clamp(area: Rect, width: u16) -> Rect {
    let width = width.min(area.width);
    Rect {
        x: area.x + (area.width - width) / 2,
        width,
        ..area
    }
}

/// `area` without `x` columns on either side.
pub fn inset(area: Rect, x: u16) -> Rect {
    let x = x.min(area.width / 2);
    Rect {
        x: area.x + x,
        width: area.width - 2 * x,
        ..area
    }
}

/// A heading and description centered in `area`, for empty lists.
pub fn render_status_page(frame: &mut Frame, area: Rect, title: &str, description: &str) {
    let lines = vec![
        Line::from(title.to_owned().bold()),
        Line::from(""),
        Line::from(description.to_owned().fg(DIM)),
    ];
    let area = centered(area, area.width, lines.len() as u16);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
}

/// Whether no modifier other than Shift is held, as for typed characters.
pub fn is_plain(key: &KeyEvent) -> bool {
    !key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
}

pub fn is_ctrl(key: &KeyEvent, c: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char(c)
}

/// Pasted text, trimmed and with Windows and old Mac line endings made plain newlines.
pub fn clean_paste(text: &str) -> String {
    text.trim().replace("\r\n", "\n").replace('\r', "\n")
}

/// A single line of editable text.
#[derive(Default)]
pub struct LineInput {
    text: String,
    /// Byte offset of the cursor, always on a character boundary.
    cursor: usize,
}

impl LineInput {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            cursor: text.len(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    pub fn insert(&mut self, text: &str) {
        let text: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    fn prev(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    /// Start of the word before the cursor, skipping the spaces right before it.
    fn word_start(&self) -> usize {
        let before = self.text[..self.cursor].trim_end();
        before
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8())
    }

    /// Handles an editing key, returning whether it was one.
    pub fn key(&mut self, key: &KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('u') if ctrl => {
                self.text.drain(..self.cursor);
                self.cursor = 0;
            }
            KeyCode::Char('w') if ctrl => {
                let start = self.word_start();
                self.text.drain(start..self.cursor);
                self.cursor = start;
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.text.len(),
            KeyCode::Char(c) if is_plain(key) => {
                let mut buf = [0; 4];
                self.insert(c.encode_utf8(&mut buf));
            }
            KeyCode::Backspace if ctrl || key.modifiers.contains(KeyModifiers::ALT) => {
                let start = self.word_start();
                self.text.drain(start..self.cursor);
                self.cursor = start;
            }
            KeyCode::Backspace => {
                let prev = self.prev();
                self.text.drain(prev..self.cursor);
                self.cursor = prev;
            }
            KeyCode::Delete => {
                let next = self.next();
                self.text.drain(self.cursor..next);
            }
            KeyCode::Left => self.cursor = self.prev(),
            KeyCode::Right => self.cursor = self.next(),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            _ => return false,
        }
        true
    }

    /// Draws the text in `area`, one row high, scrolled to keep the cursor in view. Shows
    /// `placeholder` while empty, and the terminal cursor while `focused`.
    pub fn render(&self, frame: &mut Frame, area: Rect, focused: bool, placeholder: &str) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let area = Rect { height: 1, ..area };
        if self.text.is_empty() {
            frame.render_widget(
                Span::styled(placeholder.to_owned(), Style::new().fg(DIM)),
                area,
            );
            if focused {
                frame.set_cursor_position((area.x, area.y));
            }
            return;
        }
        let width = area.width as usize;
        let before = self.text[..self.cursor].width();
        // Skip characters from the start until the cursor fits.
        let mut skip = 0;
        let mut skipped_width = 0;
        for c in self.text.chars() {
            if before - skipped_width < width {
                break;
            }
            skipped_width += c.width().unwrap_or(0);
            skip += c.len_utf8();
        }
        frame.render_widget(Span::raw(self.text[skip..].to_owned()), area);
        if focused {
            frame.set_cursor_position((area.x + (before - skipped_width) as u16, area.y));
        }
    }
}

/// The search bar of a list: typing filters it as you go.
#[derive(Default)]
pub struct Search {
    input: LineInput,
    /// Whether keys go to the search bar.
    pub active: bool,
}

impl Search {
    /// The search text, lowercased for case-insensitive matching.
    pub fn query(&self) -> String {
        self.input.text().trim().to_lowercase()
    }

    pub fn start(&mut self) {
        self.active = true;
    }

    /// Handles a key while the search is active: Escape clears it, and Enter or an arrow up
    /// or down keeps the filter but returns the keys to the list.
    pub fn key(&mut self, key: &KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.input.clear();
                self.active = false;
            }
            KeyCode::Enter | KeyCode::Down | KeyCode::Up | KeyCode::Tab => self.active = false,
            _ => {
                self.input.key(key);
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        self.input.insert(text);
    }

    /// Clears the search, returning whether there was one.
    pub fn clear(&mut self) -> bool {
        let had = !self.input.text().is_empty();
        self.input.clear();
        had
    }

    /// Draws the bar, three rows high, with `count` (such as "3/10") on the right.
    pub fn render(&self, frame: &mut Frame, area: Rect, placeholder: &str, count: Option<String>) {
        let mut block = card(self.active).title(Line::from(" Search ").fg(if self.active {
            ACCENT
        } else {
            DIM
        }));
        if let Some(count) = count {
            block = block.title(Line::from(format!(" {count} ").fg(DIM)).right_aligned());
        }
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.input
            .render(frame, inset(inner, 1), self.active, placeholder);
    }
}

/// Byte ranges of the rows `text` takes when wrapped to `width` columns, breaking after
/// spaces where possible. Line breaks start new rows and are left out of the ranges.
pub fn wrap(text: &str, width: usize) -> Vec<Range<usize>> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut line_start = 0;
    for line in text.split('\n') {
        let mut start = line_start;
        let mut used = 0;
        // Where the current row could break, after the last space seen on it.
        let mut break_at = None;
        for (i, c) in line.char_indices() {
            let at = line_start + i;
            let w = c.width().unwrap_or(0);
            if used + w > width && at > start {
                let end = break_at.filter(|&b| b > start).unwrap_or(at);
                rows.push(start..end);
                start = end;
                used = text[start..at].width();
                break_at = None;
            }
            used += w;
            if c == ' ' {
                break_at = Some(at + 1);
            }
        }
        rows.push(start..line_start + line.len());
        line_start += line.len() + 1;
    }
    rows
}

/// `text` wrapped to at most `max_rows` rows of `width` columns, the last ending in an
/// ellipsis if it doesn't all fit.
pub fn wrap_short(text: &str, width: usize, max_rows: usize) -> Vec<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let rows = wrap(&flat, width);
    let mut out: Vec<String> = rows
        .iter()
        .take(max_rows)
        .map(|r| flat[r.clone()].trim_end().to_owned())
        .collect();
    if rows.len() > max_rows
        && let Some(last) = out.last_mut()
    {
        *last = truncate(&format!("{last} …"), width);
        if !last.ends_with('…') {
            last.push('…');
        }
    }
    out
}

/// `text` cut to at most `width` columns, the last of them an ellipsis when it was cut.
pub fn truncate(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut cut = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        cut.push(c);
        used += w;
    }
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// Byte ranges in `text` of the non-overlapping, case-insensitive occurrences of `query`.
pub fn find_matches(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    // Lowercase character by character, remembering where each came from, as lowercasing
    // can change a character's length.
    let mut lower = String::new();
    let mut origin = Vec::new();
    for (i, c) in text.char_indices() {
        for l in c.to_lowercase() {
            lower.push(l);
            origin.extend(std::iter::repeat_n(i, l.len_utf8()));
        }
    }
    origin.push(text.len());
    let query = query.to_lowercase();
    let mut matches = Vec::new();
    let mut from = 0;
    while let Some(found) = lower[from..].find(&query) {
        let start = from + found;
        let end = start + query.len();
        // The end of the last original character the match covers.
        let end_origin = origin[end - 1];
        let end_char = text[end_origin..].chars().next().map_or(0, char::len_utf8);
        matches.push(origin[start]..end_origin + end_char);
        from = end;
    }
    matches
}

/// `text[range]` as spans, with the parts inside `matches` highlighted, and the match at
/// `current` (an index into `matches`) highlighted more strongly.
pub fn highlighted<'a>(
    text: &'a str,
    range: Range<usize>,
    matches: &[Range<usize>],
    current: Option<usize>,
    style: Style,
) -> Line<'a> {
    let mut spans = Vec::new();
    let mut at = range.start;
    for (i, m) in matches.iter().enumerate() {
        let (start, end) = (m.start.max(range.start), m.end.min(range.end));
        if start >= end {
            continue;
        }
        if at < start {
            spans.push(Span::styled(&text[at..start], style));
        }
        let mut hit = Style::new().bg(MATCH).fg(Color::Black);
        if Some(i) == current {
            hit = hit.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        }
        spans.push(Span::styled(&text[start..end], hit));
        at = end;
    }
    if at < range.end {
        spans.push(Span::styled(&text[at..range.end], style));
    }
    Line::from(spans)
}

/// Gap between cards in a grid, in columns.
const GRID_GAP: u16 = 2;
/// Cards in a grid are at least this wide, in columns.
const GRID_CARD_MIN: u16 = 32;

/// A grid of equally sized cards with one selected, filling its width with as many columns
/// as fit.
#[derive(Default)]
pub struct Grid {
    pub selected: usize,
    /// First row of cards shown.
    scroll: usize,
    /// Columns at the last render, for moving up and down.
    columns: usize,
}

impl Grid {
    /// Moves the selection with an arrow (or vi) key among `len` cards, returning whether
    /// `key` was one.
    pub fn key(&mut self, key: &KeyEvent, len: usize) -> bool {
        if len == 0 || !is_plain(key) {
            return false;
        }
        let columns = self.columns.max(1);
        let last = len - 1;
        let s = self.selected.min(last);
        self.selected = match key.code {
            KeyCode::Left | KeyCode::Char('h') => s.saturating_sub(1),
            KeyCode::Right | KeyCode::Char('l') => (s + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => s.checked_sub(columns).unwrap_or(s),
            KeyCode::Down | KeyCode::Char('j') if s + columns <= last => s + columns,
            // To the last card from a row above it that is longer than the last row.
            KeyCode::Down | KeyCode::Char('j') if s / columns < last / columns => last,
            KeyCode::Down | KeyCode::Char('j') => s,
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return false,
        };
        true
    }

    /// Keeps the selection within `len` cards, such as after some were removed.
    pub fn clamp(&mut self, len: usize) {
        self.selected = self.selected.min(len.saturating_sub(1));
    }

    /// Draws `len` cards of `height` rows into `area`, each with `draw(index, selected, area,
    /// buffer)`.
    pub fn render(
        &mut self,
        buf: &mut Buffer,
        area: Rect,
        len: usize,
        height: u16,
        mut draw: impl FnMut(usize, bool, Rect, &mut Buffer),
    ) {
        let area = inset(area, 1);
        let columns = ((area.width + GRID_GAP) / (GRID_CARD_MIN + GRID_GAP)).max(1);
        self.columns = columns as usize;
        let width = (area.width.saturating_sub(GRID_GAP * (columns - 1))) / columns;
        let row_height = height + 1;
        let visible_rows = (area.height / row_height).max(1) as usize;
        let row = self.selected / self.columns;
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + visible_rows {
            self.scroll = row + 1 - visible_rows;
        }
        for index in self.scroll * self.columns..len {
            let r = index / self.columns - self.scroll;
            let c = (index % self.columns) as u16;
            let y = area.y + r as u16 * row_height;
            if y + height > area.y + area.height {
                break;
            }
            let card = Rect {
                x: area.x + c * (width + GRID_GAP),
                y,
                width,
                height,
            };
            draw(index, index == self.selected, card, buf);
        }
    }
}

/// Draws a card with `lines` inside, in `area`.
pub fn render_card(buf: &mut Buffer, area: Rect, selected: bool, lines: Vec<Line>) {
    let block = card(selected);
    let inner = block.inner(area);
    block.render(area, buf);
    Paragraph::new(lines).render(inset(inner, 1), buf);
}

/// Encodes `data` as standard base64, for the terminal's clipboard escape.
fn base64(data: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(CHARS[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Puts `text` on the clipboard with the OSC 52 escape, which most terminals support, also
/// over SSH.
pub fn copy_to_clipboard(text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout();
    write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_at_spaces_and_line_breaks() {
        let text = "hello world foo\nbar";
        let rows: Vec<&str> = wrap(text, 11).into_iter().map(|r| &text[r]).collect();
        assert_eq!(rows, ["hello ", "world foo", "bar"]);
        let long = "abcdefghij";
        let rows: Vec<&str> = wrap(long, 4).into_iter().map(|r| &long[r]).collect();
        assert_eq!(rows, ["abcd", "efgh", "ij"], "long words are split");
        assert_eq!(wrap("", 5).len(), 1, "an empty row");
        assert_eq!(wrap("a\n\nb", 5).len(), 3, "empty lines are kept");
    }

    #[test]
    fn wrap_short_caps_rows_with_ellipsis() {
        assert_eq!(wrap_short("one two", 10, 2), ["one two"]);
        let rows = wrap_short("one two three four five", 9, 2);
        assert_eq!(rows.len(), 2);
        assert!(rows[1].ends_with('…'), "{rows:?}");
        assert!(rows.iter().all(|r| r.width() <= 9));
    }

    #[test]
    fn truncate_caps_length_with_ellipsis() {
        assert_eq!(truncate("short", 90), "short");
        let exact = "a".repeat(90);
        assert_eq!(truncate(&exact, 90), exact);
        let cut = truncate(&"é".repeat(100), 90);
        assert_eq!(cut.chars().count(), 90);
        assert!(cut.ends_with('…'));
        assert_eq!(truncate("abc def", 5), "abc…");
    }

    #[test]
    fn find_matches_ignores_case() {
        assert_eq!(find_matches("Note note NOTE", "note"), [0..4, 5..9, 10..14]);
        assert!(find_matches("note", "").is_empty());
        assert_eq!(find_matches("aaaa", "aa"), [0..2, 2..4], "no overlaps");
    }

    #[test]
    fn find_matches_returns_ranges_in_the_original_text() {
        // "İ" lowercases to two characters, "i̇".
        let text = "İx note";
        let found = find_matches(text, "note");
        assert_eq!(&text[found[0].clone()], "note");
        assert_eq!(&text[find_matches(text, "x")[0].clone()], "x");
    }

    #[test]
    fn line_input_edits_at_the_cursor() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut input = LineInput::new("héllo");
        input.key(&key(KeyCode::Left));
        input.key(&key(KeyCode::Backspace));
        assert_eq!(input.text(), "hélo");
        input.key(&key(KeyCode::Home));
        input.key(&key(KeyCode::Char('>')));
        assert_eq!(input.text(), ">hélo");
        input.insert("a\nb");
        assert_eq!(input.text(), ">a bhélo", "no line breaks");
        input.key(&KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(
            input.text(),
            ">a hélo",
            "deletes the word before the cursor"
        );
    }

    #[test]
    fn grid_moves_by_rows() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut grid = Grid {
            columns: 3,
            ..Grid::default()
        };
        grid.key(&key(KeyCode::Down), 5);
        assert_eq!(grid.selected, 3);
        grid.key(&key(KeyCode::Right), 5);
        grid.key(&key(KeyCode::Right), 5);
        assert_eq!(grid.selected, 4, "stops at the last card");
        grid.key(&key(KeyCode::Up), 5);
        assert_eq!(grid.selected, 1);
        grid.selected = 2;
        grid.key(&key(KeyCode::Down), 5);
        assert_eq!(grid.selected, 4, "to the last card below");
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(b""), "");
    }
}
