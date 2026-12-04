//! Read-only modal showing an archived or deleted ticket, with buttons for deleting and
//! restoring it.

use std::ops::Range;
use std::rc::Rc;

use adw::prelude::*;

use super::dialog::format_time;
use super::{markdown_view, pointer};
use crate::model::Ticket;

/// Shows `ticket` over `parent`. The dialog closes before `on_delete` or `on_restore` is
/// called, so they can open their own dialogs or remove the ticket's row.
pub fn open(
    parent: &impl IsA<gtk::Widget>,
    ticket: &Ticket,
    delete_label: &str,
    on_delete: impl Fn() + 'static,
    on_restore: impl Fn() + 'static,
) {
    let delete_button = gtk::Button::builder()
        .label(delete_label)
        .tooltip_text("Delete ticket")
        .css_classes(["destructive-action"])
        .build();
    let restore_button = gtk::Button::builder()
        .label("Restore")
        .tooltip_text("Restore ticket")
        .css_classes(["suggested-action", "success-action"])
        .build();
    for button in [&delete_button, &restore_button] {
        button.set_cursor_from_name(Some("pointer"));
    }
    // The close button would crowd the Restore button, and Escape still closes the dialog.
    let header = adw::HeaderBar::builder()
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&delete_button);
    header.pack_end(&restore_button);

    let title_label = gtk::Label::builder()
        .label(&ticket.title)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .selectable(true)
        .css_classes(["title-2"])
        .build();
    let status_pill = gtk::Label::builder()
        .label(ticket.status.label())
        .valign(gtk::Align::Center)
        .css_classes(["status-pill", "caption-heading", ticket.status.as_str()])
        .build();
    let mut dates = format!("Created {}", format_time(ticket.created_at));
    if let Some(completed_at) = ticket.completed_at {
        dates.push_str(&format!(" · Completed {}", format_time(completed_at)));
    }
    let created_label = gtk::Label::builder()
        .label(&dates)
        .hexpand(true)
        .xalign(1.0)
        .css_classes(["dim-label", "caption"])
        .build();
    let meta_row = gtk::Box::builder().spacing(12).build();
    meta_row.append(&status_pill);
    meta_row.append(&created_label);
    let details = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["ticket-preview"])
        .build();
    if ticket.details.trim().is_empty() {
        let empty = gtk::Label::builder()
            .label("No details.")
            .xalign(0.0)
            .css_classes(["dim-label"])
            .build();
        details.append(&empty);
    } else {
        let rendered = markdown_view::build(&ticket.details, Rc::new(|_: &Range<usize>, _| {}));
        // The ticket can't be changed from here, so its checkboxes only show their state.
        disable_checkboxes(rendered.upcast_ref());
        details.append(&rendered);
    }
    let preview_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(24)
        .margin_end(24)
        .margin_top(12)
        .margin_bottom(24)
        .build();
    preview_box.append(&title_label);
    preview_box.append(&meta_row);
    preview_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    preview_box.append(&details);
    let preview = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&preview_box)
        .build();

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&preview));
    let dialog = adw::Dialog::builder()
        .title(format!("#{} · {}", ticket.id, ticket.status.label()))
        .content_width(760)
        .content_height(640)
        .child(&toolbar)
        .build();

    let weak = dialog.downgrade();
    delete_button.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
        on_delete();
    });
    let weak = dialog.downgrade();
    restore_button.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
        on_restore();
    });

    dialog.present(Some(parent));
    // Otherwise the selectable title takes the focus, which selects all of its text.
    restore_button.grab_focus();
    title_label.select_region(0, 0);
    pointer::set_on_buttons(dialog.upcast_ref());
}

/// Stops the checkboxes inside `widget` from being clicked or focused, without dimming them.
fn disable_checkboxes(widget: &gtk::Widget) {
    let mut child = widget.first_child();
    while let Some(current) = child {
        if current.is::<gtk::CheckButton>() {
            current.set_can_target(false);
            current.set_focusable(false);
            current.set_cursor(None);
        } else {
            disable_checkboxes(&current);
        }
        child = current.next_sibling();
    }
}
