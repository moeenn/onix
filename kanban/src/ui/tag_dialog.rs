//! Modal for adding note tags.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib::{self, clone};

use super::notes::NotesPage;
use super::pointer;
use super::tag_input::restrict_to_tag_chars;

struct TagDialog {
    notes: Weak<NotesPage>,
    dialog: adw::Dialog,
    toasts: adw::ToastOverlay,
    cancel_button: gtk::Button,
    save_button: gtk::Button,
    name_row: adw::EntryRow,
}

pub fn open(notes: &Rc<NotesPage>) {
    let this = Rc::new(TagDialog::new(notes));
    this.connect_signals();
    this.dialog.present(Some(notes.window()));
    // Focus only takes once the dialog is in the window.
    this.name_row.grab_focus();
}

impl TagDialog {
    fn new(notes: &Rc<NotesPage>) -> Self {
        let cancel_button = gtk::Button::with_label("Cancel");
        let save_button = gtk::Button::builder()
            .label("Create")
            .css_classes(["suggested-action"])
            .sensitive(false)
            .build();
        for button in [&cancel_button, &save_button] {
            button.set_cursor_from_name(Some("pointer"));
        }
        // Cancel replaces the close button.
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header.pack_start(&cancel_button);
        header.pack_end(&save_button);

        let name_row = adw::EntryRow::builder().title("Name").build();
        if let Some(text) = name_row.delegate() {
            restrict_to_tag_chars(text.upcast_ref());
        }
        let hint = gtk::Label::builder()
            .label("Letters, digits and dashes")
            .xalign(0.0)
            .margin_start(12)
            .css_classes(["dim-label", "caption"])
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        list.append(&name_row);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(18)
            .margin_end(18)
            .margin_top(12)
            .margin_bottom(18)
            .build();
        content.append(&list);
        content.append(&hint);

        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&content));
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&toasts));

        let dialog = adw::Dialog::builder()
            .title("New Tag")
            .content_width(420)
            .child(&toolbar)
            .build();

        Self {
            notes: Rc::downgrade(notes),
            dialog,
            toasts,
            cancel_button,
            save_button,
            name_row,
        }
    }

    fn connect_signals(self: &Rc<Self>) {
        let this = Rc::clone(self);

        self.cancel_button.connect_clicked(clone!(
            #[weak]
            this,
            move |_| {
                this.dialog.close();
            }
        ));
        self.save_button.connect_clicked(clone!(
            #[weak]
            this,
            move |_| this.save()
        ));
        self.name_row.connect_changed(clone!(
            #[weak]
            this,
            move |_| this.save_button.set_sensitive(!this.name().is_empty())
        ));
        self.name_row.connect_entry_activated(clone!(
            #[weak]
            this,
            move |_| this.save()
        ));
        // Covers buttons libadwaita builds inside the dialog as well as our own.
        self.dialog
            .connect_map(|dialog| pointer::set_on_buttons(dialog.upcast_ref()));

        // Every other handler holds a weak reference; this one keeps the dialog state alive
        // until the dialog closes.
        let keep_alive = RefCell::new(Some(this));
        self.dialog.connect_closed(move |_| {
            keep_alive.take();
        });
    }

    fn name(&self) -> String {
        self.name_row.text().trim().to_owned()
    }

    fn save(&self) {
        if !self.save_button.is_sensitive() {
            return;
        }
        let Some(notes) = self.notes.upgrade() else {
            return;
        };
        match notes.create_tag(&self.name()) {
            Ok(_) => {
                self.dialog.close();
            }
            Err(e) => pointer::add_toast(&self.toasts, &format!("Could not save: {e}")),
        }
    }
}
