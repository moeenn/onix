//! Typing aids for the Markdown details editor: Enter continues lists and indentation, Tab
//! indents with spaces, and quotes, asterisks and brackets are typed in pairs or wrapped
//! around the selection.
//!
//! The aids work on the editor's text and byte offsets into it, and return the change to
//! make, which `apply` makes to the editor.

use std::ops::Range;
use std::sync::Arc;

use iced::keyboard::{Key, key};
use iced::widget::text_editor::{self, Action, Binding, Content, Cursor, Edit, KeyPress, Position};

/// Characters typed in pairs, or wrapped around the selection: the opening one and the
/// closing one.
const PAIRS: [(char, char); 6] = [
    ('\'', '\''),
    ('"', '"'),
    ('`', '`'),
    ('*', '*'),
    ('[', ']'),
    ('(', ')'),
];

/// What Tab indents by.
const INDENT: &str = "  ";

/// What Tab indents a numbered list item by, so it nests under the item above, whose text
/// starts after `1. `.
const NUMBERED_INDENT: &str = "   ";

/// A key the aids may handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assist {
    Enter,
    Tab,
    ShiftTab,
    Backspace,
    /// Ctrl+Backspace.
    DeleteWord,
    Space,
    Char(char),
}

/// What a key press in the editor does: one of the aids as `on_assist`, `None` for keys the
/// window handles (Escape, Ctrl+S, Ctrl+Enter), a trimmed paste as `on_paste`, or else the
/// default.
pub fn binding<Message: Clone>(
    press: KeyPress,
    on_assist: impl Fn(Assist) -> Message,
    on_paste: Message,
) -> Option<Binding<Message>> {
    if !matches!(press.status, text_editor::Status::Focused { .. }) {
        return None;
    }
    let modifiers = press.modifiers;
    let command = modifiers.command();
    let shift = modifiers.shift();
    let named = |name| press.key == Key::Named(name);
    if named(key::Named::Escape)
        || command && (named(key::Named::Enter) || press.key.as_ref() == Key::Character("s"))
    {
        return None;
    }
    if command && !modifiers.alt() && press.key.as_ref() == Key::Character("v") {
        return Some(Binding::Custom(on_paste));
    }
    if modifiers.alt() || modifiers.logo() {
        return Binding::from_key_press(press);
    }
    let assist = match press.key.as_ref() {
        Key::Named(key::Named::Backspace) if command && !shift => Some(Assist::DeleteWord),
        _ if command => None,
        // Shift+Enter is left as a plain line break.
        Key::Named(key::Named::Enter) if !shift => Some(Assist::Enter),
        Key::Named(key::Named::Tab) if !shift => Some(Assist::Tab),
        Key::Named(key::Named::Tab) => Some(Assist::ShiftTab),
        Key::Named(key::Named::Backspace) => Some(Assist::Backspace),
        Key::Named(key::Named::Space) => Some(Assist::Space),
        _ => press
            .text
            .as_deref()
            .and_then(|text| text.chars().find(|c| !c.is_control()))
            .map(Assist::Char),
    };
    match assist {
        Some(assist) => Some(Binding::Custom(on_assist(assist))),
        None => Binding::from_key_press(press),
    }
}

/// Handles `assist` in `content`, falling back to what the key does without the aids.
pub fn assist(content: &mut Content, assist: Assist) {
    let text = content.text();
    let offsets = Offsets::new(&text);
    let cursor = content.cursor();
    let head = offsets.offset(cursor.position);
    let anchor = cursor.selection.map_or(head, |s| offsets.offset(s));
    let selection = Selection { anchor, head };

    let change = match assist {
        Assist::Enter => Some(continue_line(&text, selection)),
        Assist::Tab => Some(indent(&text, selection)),
        Assist::ShiftTab => Some(dedent(&text, selection)),
        Assist::Backspace => delete_empty_pair(&text, selection),
        Assist::DeleteWord => delete_word_in_line(&text, selection),
        Assist::Space => end_bullet_pair(&text, selection),
        Assist::Char(c) => type_paired(&text, selection, c),
    };
    match change {
        Some(change) => apply(content, &text, change),
        None => {
            let edit = match assist {
                Assist::Enter => Edit::Enter,
                Assist::Backspace => Edit::Backspace,
                Assist::DeleteWord => {
                    content.perform(Action::Select(text_editor::Motion::WordLeft));
                    Edit::Backspace
                }
                Assist::Space => Edit::Insert(' '),
                Assist::Char(c) => Edit::Insert(c),
                Assist::Tab | Assist::ShiftTab => return,
            };
            content.perform(Action::Edit(edit));
        }
    }
}

/// Pastes `pasted` with surrounding whitespace trimmed, replacing the selection.
pub fn paste_trimmed(content: &mut Content, pasted: &str) {
    content.perform(Action::Edit(Edit::Paste(Arc::new(
        pasted.trim().to_owned(),
    ))));
}

/// Converts between byte offsets into the editor's text and its line and column positions.
struct Offsets {
    line_starts: Vec<usize>,
}

impl Offsets {
    fn new(text: &str) -> Self {
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self { line_starts }
    }

    fn offset(&self, position: Position) -> usize {
        self.line_starts.get(position.line).copied().unwrap_or(0) + position.column
    }

    fn position(&self, offset: usize) -> Position {
        let line = self.line_starts.partition_point(|&start| start <= offset) - 1;
        Position {
            line,
            column: offset - self.line_starts[line],
        }
    }
}

fn apply(content: &mut Content, text: &str, change: Change) {
    let offsets = Offsets::new(text);
    content.move_to(Cursor {
        position: offsets.position(change.replace.end),
        selection: Some(offsets.position(change.replace.start)),
    });
    content.perform(Action::Edit(Edit::Paste(Arc::new(change.with.clone()))));

    let mut updated = text.to_owned();
    updated.replace_range(change.replace, &change.with);
    let offsets = Offsets::new(&updated);
    let Selection { anchor, head } = change.select;
    content.move_to(Cursor {
        position: offsets.position(head),
        selection: (anchor != head).then(|| offsets.position(anchor)),
    });
}

/// The cursor, at `head`, and the other end of the selection, at `anchor`, as byte offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Selection {
    anchor: usize,
    head: usize,
}

impl Selection {
    fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    fn start(self) -> usize {
        self.anchor.min(self.head)
    }

    fn end(self) -> usize {
        self.anchor.max(self.head)
    }
}

/// Replaces `replace` with `with`, then selects `select`, whose offsets are into the text
/// after the change.
#[derive(Debug, PartialEq)]
struct Change {
    replace: Range<usize>,
    with: String,
    select: Selection,
}

impl Change {
    /// Replaces `replace` with `with` and puts the cursor after it.
    fn insert(replace: Range<usize>, with: String) -> Self {
        let at = replace.start + with.len();
        Self {
            replace,
            with,
            select: Selection::caret(at),
        }
    }
}

fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |i| i + 1)
}

fn line_end(text: &str, offset: usize) -> usize {
    text[offset..].find('\n').map_or(text.len(), |i| offset + i)
}

/// Starts a new line with the current line's indentation and list marker. Enter on a list
/// item with nothing in it removes the marker instead, ending the list.
fn continue_line(text: &str, selection: Selection) -> Change {
    let (start, end) = (selection.start(), selection.end());
    let line_start = line_start(text, start);
    let line_end = line_end(text, end);
    let before = &text[line_start..start];
    let after = &text[end..line_end];
    match continuation(before) {
        Continuation::Prefix(prefix) if !prefix.is_empty() => {
            Change::insert(start..end, format!("\n{prefix}"))
        }
        Continuation::EndList if after.trim().is_empty() => {
            Change::insert(line_start..line_end, String::new())
        }
        _ => Change::insert(start..end, "\n".to_owned()),
    }
}

#[derive(Debug, PartialEq)]
enum Continuation {
    /// What the next line starts with: indentation, and a list marker if any.
    Prefix(String),
    /// The line is a list marker with nothing after it.
    EndList,
}

/// How the line after one starting with `line` continues.
fn continuation(line: &str) -> Continuation {
    let rest = line.trim_start_matches([' ', '\t']);
    let indent = &line[..line.len() - rest.len()];
    let Some((marker, content)) = list_marker(rest) else {
        return Continuation::Prefix(indent.to_owned());
    };
    if content.trim().is_empty() {
        Continuation::EndList
    } else {
        Continuation::Prefix(format!("{indent}{marker}"))
    }
}

/// The marker that continues the list item starting `line`, and the item's text after its
/// marker. Checked items continue unchecked, and numbered ones with the same number, which
/// Markdown renumbers when rendering.
fn list_marker(line: &str) -> Option<(String, &str)> {
    for bullet in ["- ", "* "] {
        let Some(item) = line.strip_prefix(bullet) else {
            continue;
        };
        for box_ in ["[ ] ", "[x] ", "[X] "] {
            if let Some(content) = item.strip_prefix(box_) {
                return Some((format!("{bullet}[ ] "), content));
            }
        }
        return Some((bullet.to_owned(), item));
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    // CommonMark allows up to nine digits.
    if !(1..=9).contains(&digits) {
        return None;
    }
    let content = line[digits..].strip_prefix(". ")?;
    Some((format!("{}. ", &line[..digits]), content))
}

/// How much Tab indents `line` by, and Shift+Tab dedents it by.
fn indent_for(line: &str) -> &'static str {
    let rest = line.trim_start_matches([' ', '\t']);
    if rest.starts_with(|c: char| c.is_ascii_digit()) && list_marker(rest).is_some() {
        NUMBERED_INDENT
    } else {
        INDENT
    }
}

/// The start offsets of the lines from the one holding `start` to the last one the range
/// up to `end` takes in, not counting one it only reaches the start of.
fn lines_between(text: &str, start: usize, end: usize) -> Vec<usize> {
    let first = line_start(text, start);
    let mut last = line_start(text, end);
    if end == last && last > first {
        last = line_start(text, last - 1);
    }
    std::iter::once(first)
        .chain(
            text[first..last]
                .match_indices('\n')
                .map(|(i, _)| first + i + 1),
        )
        .collect()
}

/// Rewrites each line starting at one of `starts` with `edit`, which returns how many bytes
/// to remove from the line's start and what to insert there. The selection's ends move with
/// the text around them.
fn edit_lines(
    text: &str,
    starts: &[usize],
    selection: Selection,
    edit: impl Fn(&str) -> (usize, &'static str),
) -> Change {
    let first = starts[0];
    let last_end = line_end(text, *starts.last().unwrap_or(&first));
    let mut with = String::new();
    // Each line's start, the bytes removed there, and how far the text after them moves.
    let mut shifts: Vec<(usize, usize, isize)> = Vec::new();
    for (i, &start) in starts.iter().enumerate() {
        let end = line_end(text, start);
        let line = &text[start..end];
        let (remove, insert) = edit(line);
        with.push_str(insert);
        with.push_str(&line[remove..]);
        if i + 1 < starts.len() {
            with.push_str(&text[end..starts[i + 1]]);
        }
        shifts.push((start, remove, insert.len() as isize - remove as isize));
    }
    let moved = |offset: usize| {
        let mut moved = offset as isize;
        for &(start, remove, shift) in &shifts {
            if offset >= start + remove {
                moved += shift;
            } else if offset >= start {
                // Inside the removed indentation: to where the line's text now starts.
                moved += start as isize - offset as isize;
            }
        }
        moved.max(0) as usize
    };
    Change {
        replace: first..last_end,
        with,
        select: Selection {
            anchor: moved(selection.anchor),
            head: moved(selection.head),
        },
    }
}

/// Indents the selected lines when whole lines are selected, or the list item when the
/// cursor is just after its marker. Otherwise types spaces in place of the selection.
fn indent(text: &str, selection: Selection) -> Change {
    let indents_lines = if selection.is_empty() {
        is_after_empty_marker(text, selection.head)
    } else {
        selects_whole_lines(text, selection)
    };
    if !indents_lines {
        return Change::insert(selection.start()..selection.end(), INDENT.to_owned());
    }
    let starts = lines_between(text, selection.start(), selection.end());
    edit_lines(text, &starts, selection, |line| (0, indent_for(line)))
}

/// Removes up to one indentation step from the selected lines, or the cursor's line.
fn dedent(text: &str, selection: Selection) -> Change {
    let starts = lines_between(text, selection.start(), selection.end());
    edit_lines(text, &starts, selection, |line| {
        let width = indent_for(line).len();
        let spaces = line.len() - line.trim_start_matches(' ').len();
        let remove = if line.starts_with('\t') {
            1
        } else {
            spaces.min(width)
        };
        (remove, "")
    })
}

/// Whether the selection starts in a line's indentation and ends at a line's end.
fn selects_whole_lines(text: &str, selection: Selection) -> bool {
    let (start, end) = (selection.start(), selection.end());
    let before = &text[line_start(text, start)..start];
    let ends_line = end == text.len() || text[end..].starts_with('\n');
    let starts_later_line = line_start(text, end) == end && line_start(text, start) < end;
    before.trim_start_matches([' ', '\t']).is_empty() && (ends_line || starts_later_line)
}

/// Whether `offset` is just after a list marker, with nothing typed between them.
fn is_after_empty_marker(text: &str, offset: usize) -> bool {
    continuation(&text[line_start(text, offset)..offset]) == Continuation::EndList
}

/// Deletes back to the start of the word before the cursor, but not past the start of its
/// line. At the start of a line, only the line break before it is deleted.
fn delete_word_in_line(text: &str, selection: Selection) -> Option<Change> {
    if !selection.is_empty() {
        return None;
    }
    let cursor = selection.head;
    let start = line_start(text, cursor);
    if cursor == start {
        let from = text[..cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        return Some(Change::insert(from..cursor, String::new()));
    }
    let before = &text[start..cursor];
    let word_end = before
        .trim_end_matches(|c: char| !c.is_alphanumeric())
        .len();
    let word_start = before[..word_end]
        .trim_end_matches(char::is_alphanumeric)
        .len();
    Some(Change::insert(start + word_start..cursor, String::new()))
}

/// The two characters before `offset` and the two after it, where there are any.
fn around(text: &str, offset: usize) -> [Option<char>; 4] {
    let mut before = text[..offset].chars().rev();
    let mut after = text[offset..].chars();
    let prev = before.next();
    let before_prev = before.next();
    let next = after.next();
    let after_next = after.next();
    [before_prev, prev, next, after_next]
}

/// Types `c` around the selection, or as a pair around the cursor, or steps over the closing
/// character if it's next. `None` types `c` as usual.
fn type_paired(text: &str, selection: Selection, c: char) -> Option<Change> {
    let cursor = selection.head;
    let [before_prev, prev, next, after_next] = around(text, cursor);
    let step_over = || {
        let past = cursor + next.map_or(0, char::len_utf8);
        Some(Change {
            replace: cursor..cursor,
            with: String::new(),
            select: Selection::caret(past),
        })
    };
    let Some(&(open, close)) = PAIRS.iter().find(|(open, _)| *open == c) else {
        // A closing bracket steps over the one typed with its opening bracket.
        let closes = PAIRS.iter().any(|&(_, close)| close == c);
        return if closes && selection.is_empty() && next == Some(c) {
            step_over()
        } else {
            None
        };
    };
    if !selection.is_empty() {
        let (start, end) = (selection.start(), selection.end());
        let with = format!("{open}{}{close}", &text[start..end]);
        // The same text stays selected, so pressing `*` again makes it bold.
        let shift = open.len_utf8();
        return Some(Change {
            replace: start..end,
            with,
            select: Selection {
                anchor: selection.anchor + shift,
                head: selection.head + shift,
            },
        });
    }
    let symmetric = open == close;
    if symmetric && next == Some(c) {
        // `*|*` becomes `**|**` for bold, rather than stepping over the second `*`.
        let opens_bold = c == '*'
            && prev == Some('*')
            && after_next != Some('*')
            && !before_prev.is_some_and(|b| b == '*' || b.is_alphanumeric());
        if !opens_bold {
            return step_over();
        }
    } else if next.is_some_and(char::is_alphanumeric)
        || symmetric && prev.is_some_and(char::is_alphanumeric)
    {
        // Typed singly next to a word, as in "don't" or before a word to be bracketed.
        return None;
    }
    Some(Change {
        replace: cursor..cursor,
        with: format!("{open}{close}"),
        select: Selection::caret(cursor + open.len_utf8()),
    })
}

/// Deletes both characters of an empty pair when Backspace is pressed between them.
fn delete_empty_pair(text: &str, selection: Selection) -> Option<Change> {
    if !selection.is_empty() {
        return None;
    }
    let cursor = selection.head;
    let [_, prev, next, _] = around(text, cursor);
    let (prev, next) = (prev?, next?);
    if !PAIRS
        .iter()
        .any(|&(open, close)| prev == open && next == close)
    {
        return None;
    }
    Some(Change::insert(
        cursor - prev.len_utf8()..cursor + next.len_utf8(),
        String::new(),
    ))
}

/// Removes the closing `*` paired with one starting a bullet, as in `*|*` at the start of a
/// line, as the space after it is typed. `None` types the space as usual.
fn end_bullet_pair(text: &str, selection: Selection) -> Option<Change> {
    if !selection.is_empty() {
        return None;
    }
    let cursor = selection.head;
    let [_, prev, next, _] = around(text, cursor);
    if prev != Some('*') || next != Some('*') {
        return None;
    }
    let before = &text[line_start(text, cursor)..cursor];
    if before.trim_start_matches([' ', '\t']) != "*" {
        return None;
    }
    Some(Change::insert(cursor..cursor + 1, " ".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::{
        Change, Continuation, INDENT, NUMBERED_INDENT, Selection, continuation, continue_line,
        dedent, delete_empty_pair, delete_word_in_line, end_bullet_pair, indent, indent_for,
        type_paired,
    };

    fn prefix(s: &str) -> Continuation {
        Continuation::Prefix(s.to_owned())
    }

    /// `text` with the change made, and `|` at the cursor (or `[`…`]` around a selection).
    fn after(text: &str, change: Change) -> String {
        let mut updated = text.to_owned();
        updated.replace_range(change.replace, &change.with);
        let Selection { anchor, head } = change.select;
        if anchor == head {
            updated.insert(head, '|');
        } else {
            let (start, end) = (anchor.min(head), anchor.max(head));
            updated.insert(end, ']');
            updated.insert(start, '[');
        }
        updated
    }

    /// Splits `|` (the cursor) or `[`…`]` (a selection ending at the cursor) out of `marked`.
    fn split(marked: &str) -> (String, Selection) {
        if let Some(at) = marked.find('|') {
            return (marked.replacen('|', "", 1), Selection::caret(at));
        }
        let start = marked.find('[').expect("cursor or selection");
        let end = marked.find(']').expect("selection end") - 1;
        let text = marked.replacen('[', "", 1).replacen(']', "", 1);
        (
            text,
            Selection {
                anchor: start,
                head: end,
            },
        )
    }

    fn run(marked: &str, aid: impl Fn(&str, Selection) -> Option<Change>) -> Option<String> {
        let (text, selection) = split(marked);
        aid(&text, selection).map(|change| after(&text, change))
    }

    #[test]
    fn continues_indentation() {
        assert_eq!(continuation("plain"), prefix(""));
        assert_eq!(continuation("    code"), prefix("    "));
        assert_eq!(continuation("\tcode"), prefix("\t"));
    }

    #[test]
    fn continues_bullets_and_tasks() {
        assert_eq!(continuation("- item"), prefix("- "));
        assert_eq!(continuation("  * item"), prefix("  * "));
        assert_eq!(continuation("- [ ] task"), prefix("- [ ] "));
        assert_eq!(continuation("  - [x] done"), prefix("  - [ ] "));
        assert_eq!(continuation("-no space"), prefix(""));
    }

    #[test]
    fn continues_numbered_items() {
        assert_eq!(continuation("1. first"), prefix("1. "));
        assert_eq!(continuation("  9. ninth"), prefix("  9. "));
        assert_eq!(continuation("1.5 is a number"), prefix(""));
    }

    #[test]
    fn empty_items_end_the_list() {
        assert_eq!(continuation("- "), Continuation::EndList);
        assert_eq!(continuation("  - [ ] "), Continuation::EndList);
        assert_eq!(continuation("3. "), Continuation::EndList);
    }

    #[test]
    fn numbered_items_indent_past_their_marker() {
        assert_eq!(indent_for("1. "), NUMBERED_INDENT);
        assert_eq!(indent_for("   12. item"), NUMBERED_INDENT);
        assert_eq!(indent_for("- item"), INDENT);
        assert_eq!(indent_for("2024 was a year"), INDENT);
    }

    #[test]
    fn enter_continues_and_ends_lists() {
        let enter = |t: &str, s| Some(continue_line(t, s));
        assert_eq!(run("- one|", enter).unwrap(), "- one\n- |");
        assert_eq!(run("a\n- |", enter).unwrap(), "a\n|");
        assert_eq!(run("  text| more", enter).unwrap(), "  text\n  | more");
        assert_eq!(run("pl[ai]n", enter).unwrap(), "pl\n|n");
    }

    #[test]
    fn tab_indents_lines_or_types_spaces() {
        let tab = |t: &str, s| Some(indent(t, s));
        assert_eq!(run("ab|c", tab).unwrap(), "ab  |c");
        assert_eq!(run("- |", tab).unwrap(), "  - |");
        assert_eq!(run("1. |", tab).unwrap(), "   1. |");
        assert_eq!(run("[a\nb]\nc", tab).unwrap(), "  [a\n  b]\nc");
    }

    #[test]
    fn shift_tab_dedents_lines() {
        let shift_tab = |t: &str, s| Some(dedent(t, s));
        assert_eq!(run("    a|b", shift_tab).unwrap(), "  a|b");
        assert_eq!(run(" |a", shift_tab).unwrap(), "|a");
        assert_eq!(run("[  a\n\tb]", shift_tab).unwrap(), "[a\nb]");
    }

    #[test]
    fn types_pairs_and_wraps_selections() {
        let typed = |c| move |t: &str, s| type_paired(t, s, c);
        assert_eq!(run("a |", typed('(')).unwrap(), "a (|)");
        assert_eq!(run("(|)", typed(')')).unwrap(), "()|");
        assert_eq!(run("don|", typed('\'')), None);
        assert_eq!(run("[word]", typed('*')).unwrap(), "*[word]*");
        assert_eq!(run("*|*", typed('*')).unwrap(), "**|**");
        assert_eq!(run("a*|*", typed('*')).unwrap(), "a**|");
        assert_eq!(run("é|", typed('[')).unwrap(), "é[|]");
    }

    #[test]
    fn backspace_deletes_empty_pairs() {
        assert_eq!(run("(|)", delete_empty_pair).unwrap(), "|");
        assert_eq!(run("(|x)", delete_empty_pair), None);
    }

    #[test]
    fn space_ends_bullet_pairs() {
        assert_eq!(run("  *|*", end_bullet_pair).unwrap(), "  * |");
        assert_eq!(run("a *|*", end_bullet_pair), None);
    }

    #[test]
    fn ctrl_backspace_stays_in_line() {
        assert_eq!(run("one two|", delete_word_in_line).unwrap(), "one |");
        assert_eq!(run("one two  |", delete_word_in_line).unwrap(), "one |");
        assert_eq!(run("a\n  |", delete_word_in_line).unwrap(), "a\n|");
        assert_eq!(run("a\n|b", delete_word_in_line).unwrap(), "a|b");
    }
}
