//! Typing aids for the Markdown details editors: Enter continues lists and indentation, Tab
//! indents with spaces, and quotes, asterisks and brackets are typed in pairs or wrapped
//! around the selection.

use adw::prelude::*;
use gtk::gdk;
use gtk::glib::{self, clone};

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

/// Adds the typing aids to a details editor.
pub(super) fn assist_typing(view: &gtk::TextView) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(clone!(
        #[weak]
        view,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, modifiers| {
            let control = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
            let other =
                modifiers.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
            if other || !view.is_editable() {
                return glib::Propagation::Proceed;
            }
            let buffer = view.buffer();
            let handled = match key {
                gdk::Key::BackSpace if control && !shift => delete_word_in_line(&buffer),
                _ if control => false,
                // Shift+Enter is left as a plain line break.
                gdk::Key::Return | gdk::Key::KP_Enter if !shift => continue_line(&buffer),
                gdk::Key::Tab if !shift => indent(&buffer),
                // Shift+Tab arrives as ISO_Left_Tab.
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
                    dedent(&buffer);
                    true
                }
                gdk::Key::BackSpace => delete_empty_pair(&buffer),
                gdk::Key::space => {
                    // Not handled: the space is still typed after this.
                    end_bullet_pair(&buffer);
                    false
                }
                _ => key.to_unicode().is_some_and(|c| type_paired(&buffer, c)),
            };
            if !handled {
                return glib::Propagation::Proceed;
            }
            view.scroll_mark_onscreen(&buffer.get_insert());
            glib::Propagation::Stop
        }
    ));
    view.add_controller(keys);
}

/// Starts a new line with the current line's indentation and list marker. Enter on a list
/// item with nothing in it removes the marker instead, ending the list.
fn continue_line(buffer: &gtk::TextBuffer) -> bool {
    buffer.begin_user_action();
    buffer.delete_selection(true, true);
    let cursor = buffer.iter_at_mark(&buffer.get_insert());
    let line_start = line_start(&cursor);
    let mut line_end = cursor;
    if !line_end.ends_line() {
        line_end.forward_to_line_end();
    }
    let before = buffer.text(&line_start, &cursor, false);
    let after = buffer.text(&cursor, &line_end, false);
    match continuation(&before) {
        Continuation::Prefix(prefix) if !prefix.is_empty() => {
            buffer.insert_at_cursor(&format!("\n{prefix}"));
        }
        Continuation::EndList if after.trim().is_empty() => {
            let (mut start, mut end) = (line_start, line_end);
            buffer.delete(&mut start, &mut end);
        }
        // Plain Enter, as GTK would type it.
        _ => buffer.insert_at_cursor("\n"),
    }
    buffer.end_user_action();
    true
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

/// Indents the selected lines when whole lines are selected, or the list item when the
/// cursor is just after its marker. Otherwise types spaces in place of the selection.
fn indent(buffer: &gtk::TextBuffer) -> bool {
    buffer.begin_user_action();
    if let Some(lines) = selected_lines(buffer) {
        for line in lines {
            indent_line(buffer, line);
        }
    } else if !buffer.has_selection() && is_after_empty_marker(buffer) {
        let cursor = buffer.iter_at_mark(&buffer.get_insert());
        indent_line(buffer, cursor.line());
    } else {
        buffer.delete_selection(true, true);
        buffer.insert_interactive_at_cursor(INDENT, true);
    }
    buffer.end_user_action();
    true
}

/// Removes up to one indentation step from the selected lines, or the cursor's line.
fn dedent(buffer: &gtk::TextBuffer) {
    let (start, end) = buffer.selection_bounds().unwrap_or_else(|| {
        let cursor = buffer.iter_at_mark(&buffer.get_insert());
        (cursor, cursor)
    });
    buffer.begin_user_action();
    for line in start.line()..=last_line(&start, &end) {
        let Some(mut from) = buffer.iter_at_line(line) else {
            continue;
        };
        let text = line_text(&from);
        let width = indent_for(&text).len();
        let spaces = text.len() - text.trim_start_matches(' ').len();
        let remove = if text.starts_with('\t') {
            1
        } else {
            spaces.min(width)
        };
        let mut to = from;
        to.forward_chars(remove as i32);
        buffer.delete(&mut from, &mut to);
    }
    buffer.end_user_action();
}

fn indent_line(buffer: &gtk::TextBuffer, line: i32) {
    if let Some(mut start) = buffer.iter_at_line(line) {
        let step = indent_for(&line_text(&start));
        buffer.insert(&mut start, step);
    }
}

/// The lines whose whole text is selected, when the selection starts in a line's
/// indentation and ends at a line's end.
fn selected_lines(buffer: &gtk::TextBuffer) -> Option<std::ops::RangeInclusive<i32>> {
    let (start, end) = buffer.selection_bounds()?;
    let before = buffer.text(&line_start(&start), &start, false);
    let whole = before.trim_start_matches([' ', '\t']).is_empty()
        && (end.ends_line() || end.starts_line() && end.line() > start.line());
    whole.then(|| start.line()..=last_line(&start, &end))
}

/// The last line a selection takes in, not counting one it only reaches the start of.
fn last_line(start: &gtk::TextIter, end: &gtk::TextIter) -> i32 {
    if end.starts_line() && end.line() > start.line() {
        end.line() - 1
    } else {
        end.line()
    }
}

/// Whether the cursor is just after a list marker, with nothing typed between them.
fn is_after_empty_marker(buffer: &gtk::TextBuffer) -> bool {
    let cursor = buffer.iter_at_mark(&buffer.get_insert());
    let before = buffer.text(&line_start(&cursor), &cursor, false);
    continuation(&before) == Continuation::EndList
}

fn line_start(iter: &gtk::TextIter) -> gtk::TextIter {
    let mut start = *iter;
    start.set_line_offset(0);
    start
}

/// The text of the line starting at `start`, without its line break.
fn line_text(start: &gtk::TextIter) -> String {
    let mut end = *start;
    if !end.ends_line() {
        end.forward_to_line_end();
    }
    start.buffer().text(start, &end, false).into()
}

/// Deletes back to the start of the word before the cursor, but not past the start of its
/// line. At the start of a line, only the line break before it is deleted.
fn delete_word_in_line(buffer: &gtk::TextBuffer) -> bool {
    if buffer.has_selection() {
        return false;
    }
    let mut cursor = buffer.iter_at_mark(&buffer.get_insert());
    let mut from = cursor;
    if cursor.starts_line() {
        if !from.backward_char() {
            return true;
        }
    } else {
        from.backward_word_start();
        if from.line() != cursor.line() {
            from = line_start(&cursor);
        }
    }
    buffer.begin_user_action();
    buffer.delete(&mut from, &mut cursor);
    buffer.end_user_action();
    true
}

/// Types `c` around the selection, or as a pair around the cursor, or steps over the closing
/// character if it's next. Returns whether the key was handled.
fn type_paired(buffer: &gtk::TextBuffer, c: char) -> bool {
    let cursor = buffer.iter_at_mark(&buffer.get_insert());
    let [before_prev, prev, next, after_next] = around(&cursor);
    let step_over = || {
        let mut next = cursor;
        next.forward_char();
        buffer.place_cursor(&next);
        true
    };
    let Some(&(open, close)) = PAIRS.iter().find(|(open, _)| *open == c) else {
        // A closing bracket steps over the one typed with its opening bracket.
        let closes = PAIRS.iter().any(|&(_, close)| close == c);
        return closes && !buffer.has_selection() && next == Some(c) && step_over();
    };
    if let Some((start, end)) = buffer.selection_bounds() {
        let (start, end) = (start.offset(), end.offset());
        buffer.begin_user_action();
        buffer.insert(&mut buffer.iter_at_offset(end), &close.to_string());
        buffer.insert(&mut buffer.iter_at_offset(start), &open.to_string());
        buffer.end_user_action();
        // The same text stays selected, so pressing `*` again makes it bold.
        buffer.select_range(
            &buffer.iter_at_offset(start + 1),
            &buffer.iter_at_offset(end + 1),
        );
        return true;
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
        return false;
    }
    buffer.begin_user_action();
    buffer.insert_at_cursor(&format!("{open}{close}"));
    buffer.end_user_action();
    let mut between = buffer.iter_at_mark(&buffer.get_insert());
    between.backward_char();
    buffer.place_cursor(&between);
    true
}

/// Deletes both characters of an empty pair when Backspace is pressed between them.
fn delete_empty_pair(buffer: &gtk::TextBuffer) -> bool {
    if buffer.has_selection() {
        return false;
    }
    let cursor = buffer.iter_at_mark(&buffer.get_insert());
    let [_, prev, next, _] = around(&cursor);
    if !PAIRS
        .iter()
        .any(|&(open, close)| prev == Some(open) && next == Some(close))
    {
        return false;
    }
    let mut start = cursor;
    start.backward_char();
    let mut end = cursor;
    end.forward_char();
    buffer.begin_user_action();
    buffer.delete(&mut start, &mut end);
    buffer.end_user_action();
    true
}

/// Removes the closing `*` paired with one starting a bullet, as in `*|*` at the start of a
/// line, before the space after it is typed.
fn end_bullet_pair(buffer: &gtk::TextBuffer) {
    if buffer.has_selection() {
        return;
    }
    let cursor = buffer.iter_at_mark(&buffer.get_insert());
    let [_, prev, next, _] = around(&cursor);
    if prev != Some('*') || next != Some('*') {
        return;
    }
    let before = buffer.text(&line_start(&cursor), &cursor, false);
    if before.trim_start_matches([' ', '\t']) != "*" {
        return;
    }
    let mut end = cursor;
    end.forward_char();
    buffer.delete(&mut cursor.clone(), &mut end);
}

/// The two characters before `iter` and the two after it, where there are any.
fn around(iter: &gtk::TextIter) -> [Option<char>; 4] {
    let buffer = iter.buffer();
    let at = |offset: i32| {
        let target = iter.offset() + offset;
        if target < 0 {
            return None;
        }
        // Offsets past the end are clamped to it, and the end has no character.
        let i = buffer.iter_at_offset(target);
        (i.offset() == target && !i.is_end()).then(|| i.char())
    };
    [at(-2), at(-1), at(0), at(1)]
}

#[cfg(test)]
mod tests {
    use super::{Continuation, INDENT, NUMBERED_INDENT, continuation, indent_for};

    fn prefix(s: &str) -> Continuation {
        Continuation::Prefix(s.to_owned())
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
}
