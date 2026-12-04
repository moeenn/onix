//! Helpers shared by the note editor's text fields, and for showing times.

use adw::prelude::*;
use chrono::{DateTime, Local, Utc};
use gtk::glib::{self, clone};

/// Replaces the default paste in a single-line entry with one that trims the pasted text.
pub(super) fn trim_pasted_text_in_entry(text: &gtk::Text) {
    text.connect_paste_clipboard(|text| {
        text.stop_signal_emission_by_name("paste-clipboard");
        let clipboard = text.clipboard();
        glib::spawn_future_local(clone!(
            #[weak]
            text,
            async move {
                let Ok(Some(pasted)) = clipboard.read_text_future().await else {
                    return;
                };
                if !text.is_editable() {
                    return;
                }
                text.delete_selection();
                let mut position = text.position();
                text.insert_text(pasted.trim(), &mut position);
                text.set_position(position);
            }
        ));
    });
}

/// Replaces the default paste in a text view with one that trims the pasted text.
pub(super) fn trim_pasted_text_in_view(view: &gtk::TextView) {
    view.connect_paste_clipboard(|view| {
        view.stop_signal_emission_by_name("paste-clipboard");
        let clipboard = view.clipboard();
        glib::spawn_future_local(clone!(
            #[weak]
            view,
            async move {
                let Ok(Some(pasted)) = clipboard.read_text_future().await else {
                    return;
                };
                let buffer = view.buffer();
                let editable = view.is_editable();
                // One undo step for replacing the selection with the pasted text.
                buffer.begin_user_action();
                buffer.delete_selection(true, editable);
                buffer.insert_interactive_at_cursor(pasted.trim(), editable);
                buffer.end_user_action();
                view.scroll_mark_onscreen(&buffer.get_insert());
            }
        ));
    });
}

/// Width of a tab in the note editor, in characters.
pub(super) const TAB_WIDTH_CHARS: usize = 2;

pub(super) fn set_tab_width(view: &gtk::TextView, chars: usize) {
    let (width, _) = view
        .create_pango_layout(Some(&" ".repeat(chars)))
        .pixel_size();
    let mut tabs = gtk::pango::TabArray::new(1, true);
    tabs.set_tab(0, gtk::pango::TabAlign::Left, width);
    view.set_tabs(&tabs);
}

pub fn format_time(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local)
        .format("%b %-d, %Y %H:%M")
        .to_string()
}
