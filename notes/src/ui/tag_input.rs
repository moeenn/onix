//! Field for picking a note's tags: the chosen tags show as removable chips, and typing shows
//! a menu above the field of the stored tags that match. New tags are only added from the
//! sidebar of the note cards.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::gdk;
use gtk::glib::{self, clone};

use super::notes::NotesPage;
use crate::model::{Tag, is_tag_char};

/// How many matching tags the menu lists at most.
const MAX_SUGGESTIONS: usize = 8;
/// How long typing has to pause before the menu looks up matching tags, showing a loader
/// meanwhile.
const LOOKUP_DELAY_MS: u64 = 150;

pub struct TagInput {
    /// For the chips' remove buttons.
    this: Weak<TagInput>,
    notes: Weak<NotesPage>,
    root: gtk::Box,
    /// The chips, with the entry after them.
    chips: gtk::FlowBox,
    entry: gtk::Entry,
    menu: gtk::Popover,
    menu_list: gtk::ListBox,
    /// The menu's choices, in the order of its rows.
    suggestions: RefCell<Vec<Tag>>,
    /// The pending lookup of the tags matching the typed text.
    lookup: RefCell<Option<glib::SourceId>>,
    /// The chosen tags, by name.
    tags: RefCell<Vec<Tag>>,
    on_changed: RefCell<Option<Box<dyn Fn()>>>,
}

impl TagInput {
    pub fn new(notes: &Rc<NotesPage>, tags: Vec<Tag>) -> Rc<Self> {
        let entry = gtk::Entry::builder()
            .placeholder_text("Add a tag")
            .has_frame(false)
            .width_chars(25)
            .hexpand(true)
            .build();
        restrict_to_tag_chars(entry.upcast_ref());
        let chips = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(false)
            .max_children_per_line(64)
            .column_spacing(6)
            .row_spacing(6)
            .hexpand(true)
            .build();
        let root = gtk::Box::builder().css_classes(["tag-input"]).build();
        root.append(&chips);

        let menu_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .activate_on_single_click(true)
            .can_focus(false)
            .css_classes(["tag-menu"])
            .build();
        // Doesn't hide itself or take the focus, so typing carries on in the entry.
        let menu = gtk::Popover::builder()
            .position(gtk::PositionType::Top)
            .autohide(false)
            .has_arrow(false)
            .css_classes(["tag-menu-popover"])
            .can_focus(false)
            .halign(gtk::Align::Start)
            .child(&menu_list)
            .build();
        menu.set_parent(&entry);
        // A widget can't be finalized with a popover still attached.
        entry.connect_destroy(clone!(
            #[weak]
            menu,
            move |_| menu.unparent()
        ));

        let this = Rc::new_cyclic(|this| Self {
            this: this.clone(),
            notes: Rc::downgrade(notes),
            root,
            chips,
            entry,
            menu,
            menu_list,
            suggestions: RefCell::default(),
            lookup: RefCell::default(),
            tags: RefCell::new(tags),
            on_changed: RefCell::default(),
        });
        this.connect_signals();
        this.rebuild_chips();
        this
    }

    fn connect_signals(self: &Rc<Self>) {
        let this = Rc::clone(self);
        self.entry.connect_changed(clone!(
            #[weak]
            this,
            move |_| this.on_text_changed()
        ));
        self.menu_list.connect_row_activated(clone!(
            #[weak]
            this,
            move |_, row| {
                if let Ok(index) = usize::try_from(row.index()) {
                    this.choose(index);
                }
            }
        ));
        let focus = gtk::EventControllerFocus::new();
        // Showing the menu can report the focus as leaving although it stays in the entry, so
        // wait a turn and only close the menu if the focus really went elsewhere.
        focus.connect_leave(clone!(
            #[weak]
            this,
            move |_| {
                let weak = this.this.clone();
                glib::idle_add_local_once(move || {
                    if let Some(this) = weak.upgrade() {
                        if !this.has_focus() {
                            this.close_menu();
                        }
                    }
                });
            }
        ));
        self.entry.add_controller(focus);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(clone!(
            #[weak]
            this,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| this.on_key(key)
        ));
        self.entry.add_controller(keys);
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// The chosen tags, by name.
    pub fn tags(&self) -> Vec<Tag> {
        self.tags.borrow().clone()
    }

    /// Calls `f` whenever a tag is added or removed.
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        *self.on_changed.borrow_mut() = Some(Box::new(f));
    }

    /// Hides the menu. Whether it was showing.
    pub fn close_menu(&self) -> bool {
        self.cancel_lookup();
        let shown = self.menu.is_visible();
        self.menu.popdown();
        shown
    }

    /// Whether the window's focus is in the entry.
    fn has_focus(&self) -> bool {
        self.entry
            .root()
            .and_then(|root| root.focus())
            .is_some_and(|focus| focus == self.entry || focus.is_ancestor(&self.entry))
    }

    fn on_key(&self, key: gdk::Key) -> glib::Propagation {
        let open = self.menu.is_visible();
        match key {
            gdk::Key::Down | gdk::Key::KP_Down if open => self.move_selection(1),
            gdk::Key::Up | gdk::Key::KP_Up if open => self.move_selection(-1),
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::Tab if open => {
                // Still showing the loader, so look up the matches now rather than lose the key.
                if self.lookup.borrow().is_some() {
                    self.cancel_lookup();
                    self.update_menu();
                }
                let selected = self
                    .menu_list
                    .selected_row()
                    .and_then(|row| usize::try_from(row.index()).ok());
                if let Some(index) = selected {
                    self.choose(index);
                }
            }
            // Removes the last chip, like deleting the character before the cursor.
            gdk::Key::BackSpace if self.entry.text().is_empty() => {
                let last = self.tags.borrow().last().map(|t| t.id);
                match last {
                    Some(id) => self.remove(id),
                    None => return glib::Propagation::Proceed,
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn move_selection(&self, by: i32) {
        let count = self.suggestions.borrow().len() as i32;
        if count == 0 {
            return;
        }
        let current = self.menu_list.selected_row().map_or(-1, |row| row.index());
        let next = (current + by).rem_euclid(count);
        if let Some(row) = self.menu_list.row_at_index(next) {
            self.menu_list.select_row(Some(&row));
        }
    }

    /// When typing starts, opens the menu with a loader right away and fills it with the
    /// matching tags once typing pauses. While the menu shows tags, updates them in place, so
    /// the menu doesn't change size, and with that flicker, on every key.
    fn on_text_changed(&self) {
        let loading = self.lookup.borrow().is_some();
        self.cancel_lookup();
        if self.entry.text().is_empty() {
            self.suggestions.borrow_mut().clear();
            self.menu.popdown();
            return;
        }
        if self.menu.is_visible() && !loading {
            self.update_menu();
            return;
        }
        if !loading {
            self.suggestions.borrow_mut().clear();
            // Text rather than a spinner: GTK closes the menu when a spinner in it, gtk's or
            // libadwaita's, is replaced by the matches.
            let loader = gtk::Label::builder()
                .label("Searching…")
                .xalign(0.0)
                .css_classes(["dim-label"])
                .build();
            self.show_rows([loader.upcast()]);
        }
        let weak = self.this.clone();
        let id = glib::timeout_add_local_once(
            std::time::Duration::from_millis(LOOKUP_DELAY_MS),
            move || {
                if let Some(this) = weak.upgrade() {
                    // Already ran, so not to be removed.
                    this.lookup.take();
                    this.update_menu();
                }
            },
        );
        *self.lookup.borrow_mut() = Some(id);
    }

    fn cancel_lookup(&self) {
        if let Some(id) = self.lookup.take() {
            id.remove();
        }
    }

    /// Lists the stored tags matching the typed text, best match first, or says none do.
    fn update_menu(&self) {
        let query = self.entry.text().to_string();
        if query.is_empty() {
            self.menu.popdown();
            return;
        }
        let Some(notes) = self.notes.upgrade() else {
            return;
        };
        let stored = match notes.list_tags() {
            Ok(tags) => tags,
            Err(e) => {
                notes.toast(&format!("Could not load tags: {e}"));
                Vec::new()
            }
        };
        let chosen = self.tags.borrow();
        let mut matches: Vec<(i32, Tag)> = stored
            .into_iter()
            .filter(|tag| !chosen.iter().any(|c| c.id == tag.id))
            .filter_map(|tag| fuzzy_score(&query, &tag.name).map(|score| (score, tag)))
            .collect();
        drop(chosen);
        // Stable, so equal scores stay in name order.
        matches.sort_by_key(|(score, _)| -score);
        let suggestions: Vec<Tag> = matches
            .into_iter()
            .take(MAX_SUGGESTIONS)
            .map(|(_, tag)| tag)
            .collect();
        let found = !suggestions.is_empty();
        let rows: Vec<gtk::Widget> = suggestions
            .iter()
            .map(|tag| {
                gtk::Label::builder()
                    .label(&tag.name)
                    .xalign(0.0)
                    .build()
                    .upcast()
            })
            .collect();
        // Before the rows are shown, which can only be chosen when they are suggestions.
        *self.suggestions.borrow_mut() = suggestions;

        if !found {
            let label = gtk::Label::builder()
                .label("No matching tags. Add tags from the sidebar.")
                .xalign(0.0)
                .wrap(true)
                .css_classes(["dim-label"])
                .build();
            self.show_rows([label.upcast()]);
        } else {
            self.show_rows(rows);
            self.menu_list
                .select_row(self.menu_list.row_at_index(0).as_ref());
        }
    }

    /// Shows the menu with a row for each of `children`. Only rows for the suggestions can be
    /// chosen; others, such as the loader, are shown while there are none.
    fn show_rows(&self, children: impl IntoIterator<Item = gtk::Widget>) {
        let choosable = !self.suggestions.borrow().is_empty();
        self.menu_list.remove_all();
        for child in children {
            let row = gtk::ListBoxRow::builder()
                .child(&child)
                .focusable(false)
                .activatable(choosable)
                .selectable(choosable)
                .build();
            if choosable {
                row.set_cursor_from_name(Some("pointer"));
            }
            self.menu_list.append(&row);
        }
        // As wide as the entry it lists tags for.
        self.menu_list.set_size_request(self.entry.width(), -1);
        // Popping up again while shown can briefly take the focus from the entry, which
        // closes the menu.
        if !self.menu.is_visible() {
            self.menu.popup();
        }
    }

    /// Adds the menu's `index`th choice.
    fn choose(&self, index: usize) {
        let Some(tag) = self.suggestions.borrow().get(index).cloned() else {
            return;
        };
        {
            let mut tags = self.tags.borrow_mut();
            if !tags.iter().any(|t| t.id == tag.id) {
                tags.push(tag);
                tags.sort_by_key(|t| t.name.to_lowercase());
            }
        }
        // Clearing the text also hides the menu.
        self.entry.set_text("");
        self.rebuild_chips();
        self.notify_changed();
        // Moving the entry after the new chip loses its focus; typing carries on there.
        self.entry.grab_focus();
    }

    fn remove(&self, id: i64) {
        self.tags.borrow_mut().retain(|t| t.id != id);
        self.rebuild_chips();
        self.notify_changed();
        self.entry.grab_focus();
    }

    fn notify_changed(&self) {
        if let Some(f) = self.on_changed.borrow().as_ref() {
            f();
        }
    }

    /// Shows a chip for each chosen tag, followed by the entry.
    fn rebuild_chips(&self) {
        // The same entry is moved to the end, so it keeps its text and menu.
        if let Some(child) = self.entry.parent().and_downcast::<gtk::FlowBoxChild>() {
            child.set_child(None::<&gtk::Widget>);
        }
        self.chips.remove_all();
        for tag in self.tags.borrow().iter() {
            let child = gtk::FlowBoxChild::builder()
                .child(&self.chip(tag))
                .focusable(false)
                .build();
            self.chips.append(&child);
        }
        let child = gtk::FlowBoxChild::builder()
            .child(&self.entry)
            .focusable(false)
            .build();
        self.chips.append(&child);
    }

    fn chip(&self, tag: &Tag) -> gtk::Box {
        let label = gtk::Label::new(Some(&tag.name));
        let remove = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(format!("Remove “{}”", tag.name))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular", "tag-chip-remove"])
            .build();
        remove.set_cursor_from_name(Some("pointer"));
        let id = tag.id;
        let weak = self.this.clone();
        remove.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.remove(id);
            }
        });
        let chip = gtk::Box::builder()
            .spacing(6)
            .css_classes(["tag-chip"])
            .build();
        chip.append(&label);
        chip.append(&remove);
        chip
    }
}

/// Keeps characters other than those `is_tag_char` allows, such as spaces and `_`, out of
/// `editable`, whether typed or pasted.
pub fn restrict_to_tag_chars(editable: &gtk::Editable) {
    editable.connect_insert_text(|editable, text, position| {
        if text.chars().all(is_tag_char) {
            return;
        }
        editable.stop_signal_emission_by_name("insert-text");
        let allowed: String = text.chars().filter(|&c| is_tag_char(c)).collect();
        if !allowed.is_empty() {
            editable.insert_text(&allowed, position);
        }
    });
}

/// How well `name` matches `query`, ignoring case: `None` unless the query's characters all
/// appear in the name in order. Higher is better, favoring matches at the start of the name
/// or of one of its `-`-separated words, and runs of consecutive characters.
pub fn fuzzy_score(query: &str, name: &str) -> Option<i32> {
    let name: Vec<char> = name.chars().flat_map(char::to_lowercase).collect();
    let mut score = 0;
    let mut from = 0;
    let mut previous: Option<usize> = None;
    for q in query.chars().flat_map(char::to_lowercase) {
        let at = from + name[from..].iter().position(|&c| c == q)?;
        score += 1;
        if previous.is_some_and(|p| p + 1 == at) {
            score += 6;
        }
        if at == 0 {
            score += 8;
        } else if name[at - 1] == '-' {
            score += 3;
        }
        previous = Some(at);
        from = at + 1;
    }
    // Among equal matches, shorter names are closer to what was typed.
    Some(score * 100 - name.len() as i32)
}

#[cfg(test)]
mod tests {
    use super::fuzzy_score;

    #[test]
    fn fuzzy_score_matches_characters_in_order() {
        assert!(fuzzy_score("wrk", "work").is_some());
        assert!(fuzzy_score("WORK", "work").is_some(), "ignores case");
        assert!(fuzzy_score("kw", "work").is_none(), "order matters");
        assert!(fuzzy_score("works", "work").is_none());
    }

    #[test]
    fn fuzzy_score_prefers_prefixes_and_runs() {
        let score = |name| fuzzy_score("dev", name).unwrap();
        assert!(score("dev") > score("devops"), "shorter first");
        assert!(score("devops") > score("web-dev"));
        assert!(score("web-dev") > score("d-e-v"));
        assert!(score("d-e-v") > score("delivery-view"));
    }
}
