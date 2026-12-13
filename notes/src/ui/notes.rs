//! Grid of note cards with a search bar and a sidebar of tags to filter them by, and the note
//! view and editor pushed on top of it.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::{self, clone};
use gtk::{gdk, gio};

use super::deleted_notes::{self, DeletedNotesPage};
use super::note_editor::NoteEditor;
use super::note_view::NoteView;
use super::pointer;
use super::tag_dialog;
use crate::db::Store;
use crate::model::{Note, Tag};

/// Tag of the notes page in the navigation view, for returning to it.
pub const PAGE_TAG: &str = "notes";

/// The narrowest a note card gets. Cards stretch to fill each row, and a second column fits
/// once the grid is twice this wide plus the spacing between cards.
const CARD_WIDTH: i32 = 226;
const SEARCH_DEBOUNCE_MS: u32 = 250;
/// How much of a note's detail its card shows.
const PREVIEW_CHARS: usize = 60;
/// How wide a note card's title grows, in characters, before wrapping to leave room for tags.
const TITLE_WIDTH_CHARS: i32 = 18;
const SIDEBAR_WIDTH: i32 = 275;

pub struct NotesPage {
    store: Rc<RefCell<Store>>,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    page: adw::NavigationPage,
    navigation: adw::NavigationView,
    empty_new_button: gtk::Button,
    /// Holds the search entry, revealed by "/" or Ctrl+F.
    search_revealer: gtk::Revealer,
    search: gtk::SearchEntry,
    /// Holds the tag sidebar beside the cards.
    split: adw::OverlaySplitView,
    new_tag_button: gtk::Button,
    tag_list: gtk::ListBox,
    /// Sidebar rows in the list's order, paired with the tag they show.
    tags: RefCell<Vec<(gtk::ListBoxRow, Tag)>>,
    /// Ids of the tags picked in the sidebar. Only notes with all of them are shown.
    selected_tags: RefCell<HashSet<i64>>,
    /// Pushed on top of this page from the search bar's menu.
    _deleted: Rc<DeletedNotesPage>,
    /// Shows the "cards" grid, the "empty" status page, or "no-results" while searching.
    content: gtk::Stack,
    grid: gtk::FlowBox,
    /// Card widgets in the grid's order, paired with the note they show.
    entries: RefCell<Vec<(gtk::FlowBoxChild, Note)>>,
    query: RefCell<String>,
    /// Id of the note last opened from the cards, whose card is focused on returning to them.
    opened: Cell<Option<i64>>,
    /// Kept while pushed, so its handlers stay alive.
    view: RefCell<Option<Rc<NoteView>>>,
    /// Kept while pushed, so its handlers stay alive.
    editor: RefCell<Option<Rc<NoteEditor>>>,
}

impl NotesPage {
    /// `window` and `toasts` belong to the main window, which the page is shown in. The page
    /// adds itself and the deleted notes page to `navigation`.
    pub fn new(
        window: &adw::ApplicationWindow,
        toasts: &adw::ToastOverlay,
        navigation: &adw::NavigationView,
        store: Rc<RefCell<Store>>,
    ) -> Rc<Self> {
        // GtkSearchEntry emits `search-changed` only after `search-delay` ms without typing.
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search notes")
            .search_delay(SEARCH_DEBOUNCE_MS)
            .build();
        // Still expands while hidden, so the buttons after it stay at the end of the row.
        let search_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .hexpand(true)
            .child(&search)
            .build();

        let menu = gio::Menu::new();
        let deleted_item = gio::MenuItem::new(Some("Deleted Notes"), None);
        deleted_item.set_action_and_target_value(
            Some("navigation.push"),
            Some(&deleted_notes::PAGE_TAG.to_variant()),
        );
        menu.append_item(&deleted_item);
        // A text label rather than an icon, so the button shows regardless of icon theme.
        let menu_button = gtk::MenuButton::builder()
            .child(&gtk::Label::new(Some("⋯")))
            .menu_model(&menu)
            .tooltip_text("More")
            .css_classes(["flat"])
            .build();
        menu_button.set_cursor_from_name(Some("pointer"));
        pointer::set_on_menu_items(menu_button.popover());
        pointer::mark_destructive_menu_items(menu_button.popover(), &["Deleted Notes"]);
        // The header bar keeps its title centered, leaving a gap beside the narrower of its
        // start and end. So the whole row, window buttons included, is the title.
        let window_buttons = gtk::WindowControls::new(gtk::PackType::End);
        window_buttons
            .bind_property("empty", &window_buttons, "visible")
            .invert_boolean()
            .sync_create()
            .build();
        let search_bar = gtk::Box::builder().spacing(6).hexpand(true).build();
        search_bar.append(&search_revealer);
        search_bar.append(&menu_button);
        search_bar.append(&window_buttons);
        let header = adw::HeaderBar::builder()
            .title_widget(&search_bar)
            .show_end_title_buttons(false)
            .build();

        let grid = card_grid();
        grid.set_activate_on_single_click(true);
        grid.set_margin_top(0);
        let grid_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&grid)
            .build();

        let empty_new_button = gtk::Button::builder()
            .label("New Note")
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        empty_new_button.set_cursor_from_name(Some("pointer"));
        let empty = adw::StatusPage::builder()
            .title("No Notes")
            .description("Write a note to keep it here.")
            .child(&empty_new_button)
            .build();
        let no_results = adw::StatusPage::builder()
            .title("No Results")
            .description("No notes match your search and selected tags.")
            .build();

        let content = gtk::Stack::builder().hexpand(true).build();
        content.add_named(&grid_scroller, Some("cards"));
        content.add_named(&empty, Some("empty"));
        content.add_named(&no_results, Some("no-results"));

        let new_tag_button = gtk::Button::builder()
            .label("New Tag")
            .tooltip_text("Add a tag")
            .hexpand(true)
            .build();
        new_tag_button.set_cursor_from_name(Some("pointer"));
        let tag_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["navigation-sidebar"])
            .build();
        tag_list.set_placeholder(Some(
            &gtk::Label::builder()
                .label("No tags")
                .margin_top(12)
                .css_classes(["dim-label"])
                .build(),
        ));
        let tag_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&tag_list)
            .build();
        // The sidebar has a header bar of its own, so it runs the window's full height.
        let sidebar_toolbar = adw::ToolbarView::builder()
            .css_classes(["tag-sidebar"])
            .build();
        sidebar_toolbar.add_top_bar(
            &adw::HeaderBar::builder()
                .title_widget(&new_tag_button)
                .build(),
        );
        sidebar_toolbar.set_content(Some(&tag_scroller));

        let main_toolbar = adw::ToolbarView::new();
        main_toolbar.add_top_bar(&header);
        main_toolbar.set_content(Some(&content));

        let split = adw::OverlaySplitView::builder()
            .sidebar(&sidebar_toolbar)
            .content(&main_toolbar)
            .min_sidebar_width(f64::from(SIDEBAR_WIDTH))
            .max_sidebar_width(f64::from(SIDEBAR_WIDTH))
            .build();

        let page = adw::NavigationPage::builder()
            .title("Notes")
            .tag(PAGE_TAG)
            .child(&split)
            .build();

        let deleted = DeletedNotesPage::new(toasts, navigation, Rc::clone(&store));
        navigation.add(&page);
        navigation.add(deleted.page());

        let this = Rc::new(Self {
            store,
            window: window.clone(),
            toasts: toasts.clone(),
            page,
            navigation: navigation.clone(),
            empty_new_button,
            search_revealer,
            search,
            split,
            new_tag_button,
            tag_list,
            tags: RefCell::default(),
            selected_tags: RefCell::default(),
            _deleted: deleted,
            content,
            grid,
            entries: RefCell::default(),
            query: RefCell::default(),
            opened: Cell::default(),
            view: RefCell::default(),
            editor: RefCell::default(),
        });
        this.connect_signals();
        this.refresh();
        this
    }

    fn connect_signals(self: &Rc<Self>) {
        let this = Rc::clone(self);
        self.empty_new_button.connect_clicked(clone!(
            #[weak]
            this,
            move |_| this.open_editor(None)
        ));
        self.search.connect_search_changed(clone!(
            #[weak]
            this,
            move |entry| {
                let query = entry.text().trim().to_lowercase();
                let was_searching = !this.query.replace(query).is_empty();
                if was_searching == this.query.borrow().is_empty() {
                    this.order_cards();
                }
                this.apply_filter();
            }
        ));
        // Also closed by the Escape shortcut below, before the entry sees the key.
        self.search.connect_stop_search(clone!(
            #[weak]
            this,
            move |_| this.close_search()
        ));
        self.new_tag_button.connect_clicked(clone!(
            #[weak]
            this,
            move |_| tag_dialog::open(&this)
        ));
        self.tag_list.connect_row_activated(clone!(
            #[weak]
            this,
            move |_, row| this.toggle_tag(row)
        ));
        // Run by the trash button of each sidebar row, with the row's tag id.
        let delete_tag = gio::SimpleAction::new("delete-tag", Some(glib::VariantTy::INT64));
        delete_tag.connect_activate(clone!(
            #[weak]
            this,
            move |_, id| {
                if let Some(id) = id.and_then(|id| id.get::<i64>()) {
                    this.confirm_delete_tag(id);
                }
            }
        ));
        let sidebar_actions = gio::SimpleActionGroup::new();
        sidebar_actions.add_action(&delete_tag);
        self.tag_list
            .insert_action_group("sidebar", Some(&sidebar_actions));

        // Capture phase, so Escape closes an open search wherever the focus is on the page.
        let escape = gtk::ShortcutController::new();
        escape.set_propagation_phase(gtk::PropagationPhase::Capture);
        escape.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("Escape"),
            Some(gtk::CallbackAction::new(clone!(
                #[weak]
                this,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, _| {
                    if !this.search_revealer.reveals_child() {
                        return glib::Propagation::Proceed;
                    }
                    this.close_search();
                    glib::Propagation::Stop
                }
            ))),
        ));
        self.page.add_controller(escape);
        // Picks up notes restored on the deleted notes page.
        self.page.connect_showing(clone!(
            #[weak]
            this,
            move |_| this.refresh()
        ));
        // The cards were rebuilt while showing, so the focus is on none of them.
        self.page.connect_shown(clone!(
            #[weak]
            this,
            move |_| this.focus_opened_card()
        ));
        self.grid.connect_child_activated(clone!(
            #[weak]
            this,
            move |_, child| {
                let note = usize::try_from(child.index())
                    .ok()
                    .and_then(|i| this.entries.borrow().get(i).map(|(_, n)| n.id));
                if let Some(id) = note {
                    this.open_note(id);
                }
            }
        ));
        self.grid.add_controller(delete_key_controller(clone!(
            #[weak]
            this,
            move |index| this.confirm_delete_card(index)
        )));
        self.navigation.connect_popped(clone!(
            #[weak]
            this,
            move |_, page| {
                let editor_popped = this
                    .editor
                    .borrow()
                    .as_ref()
                    .is_some_and(|editor| editor.page() == page);
                if editor_popped {
                    this.editor.take();
                }
                let view_popped = this
                    .view
                    .borrow()
                    .as_ref()
                    .is_some_and(|view| view.page() == page);
                if view_popped {
                    this.view.take();
                }
            }
        ));
    }

    pub fn page(&self) -> &adw::NavigationPage {
        &self.page
    }

    pub fn navigation(&self) -> &adw::NavigationView {
        &self.navigation
    }

    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    pub fn new_note(self: &Rc<Self>) {
        self.open_editor(None);
    }

    pub fn toggle_sidebar(&self) {
        self.split.set_show_sidebar(!self.split.shows_sidebar());
    }

    pub fn open_search(&self) {
        self.search_revealer.set_reveal_child(true);
        self.search.grab_focus();
    }

    /// Hides the search and shows every note again.
    fn close_search(&self) {
        self.search.set_text("");
        self.search_revealer.set_reveal_child(false);
        // Not `grab_focus`, which would leave the grid's keyboard cursor behind; see
        // `focus_card`.
        self.grid.child_focus(gtk::DirectionType::TabForward);
    }

    pub fn toast(&self, message: &str) {
        pointer::add_toast(&self.toasts, message);
    }

    /// Saves the open editor's unsaved changes, if any, such as before the window closes.
    pub fn save_open_editor(&self) {
        let editor = self.editor.borrow().clone();
        if let Some(editor) = editor {
            editor.save_on_leave();
        }
    }

    pub fn load_note(&self, id: i64) -> Result<Note, String> {
        self.store.borrow().get_note(id).map_err(|e| e.to_string())
    }

    /// Shows `id`'s note with its details rendered.
    fn open_note(self: &Rc<Self>, id: i64) {
        match self.load_note(id) {
            Ok(note) => {
                self.navigation.pop_to_page(&self.page);
                self.opened.set(Some(id));
                let view = NoteView::new(self, note);
                self.navigation.push(view.page());
                *self.view.borrow_mut() = Some(view);
            }
            Err(e) => {
                self.toast(&e);
                self.refresh();
            }
        }
    }

    /// Shows the editor for `note`, or for a new note, on top of the note cards.
    fn open_editor(self: &Rc<Self>, note: Option<Note>) {
        self.navigation.pop_to_page(&self.page);
        self.opened.set(note.as_ref().map(|note| note.id));
        self.push_editor(note);
    }

    /// Focuses the card of the note last opened from the cards, if it is still shown.
    fn focus_opened_card(&self) {
        let Some(id) = self.opened.take() else {
            return;
        };
        let card = self
            .entries
            .borrow()
            .iter()
            .find(|(card, note)| note.id == id && card.is_visible())
            .map(|(card, _)| card.clone());
        if let Some(card) = card {
            focus_card(&card);
        }
    }

    /// Shows the editor for `note`, or for a new note, on top of the visible page.
    pub fn push_editor(self: &Rc<Self>, note: Option<Note>) {
        let editor = NoteEditor::new(self, note);
        self.navigation.push(editor.page());
        *self.editor.borrow_mut() = Some(editor);
    }

    /// Reloads the cards from the database.
    fn refresh(self: &Rc<Self>) {
        let notes = match self.store.borrow().list_notes() {
            Ok(notes) => notes,
            Err(e) => {
                self.toast(&format!("Could not load notes: {e}"));
                return;
            }
        };
        self.grid.remove_all();
        let entries: Vec<(gtk::FlowBoxChild, Note)> = notes
            .into_iter()
            .map(|note| {
                let child = gtk::FlowBoxChild::builder()
                    .child(&self.build_card(&note))
                    .build();
                child.set_cursor_from_name(Some("pointer"));
                child.update_property(&[gtk::accessible::Property::Label(&display_title(&note))]);
                self.grid.append(&child);
                (child, note)
            })
            .collect();
        *self.entries.borrow_mut() = entries;
        if !self.query.borrow().is_empty() {
            self.order_cards();
        }
        self.refresh_tags();
    }

    /// Orders the cards by title, A to Z, while searching, and otherwise most recently
    /// updated first, as the database lists them.
    fn order_cards(&self) {
        let by_title = !self.query.borrow().is_empty();
        let mut entries = self.entries.borrow_mut();
        entries.sort_by(|(_, a), (_, b)| {
            let recent = b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id));
            if by_title {
                let title = |note| display_title(note).to_lowercase();
                title(a).cmp(&title(b)).then(recent)
            } else {
                recent
            }
        });
        for (child, _) in entries.iter() {
            self.grid.remove(child);
            self.grid.append(child);
        }
    }

    /// Reloads the sidebar's tags from the database, keeping those still there selected.
    fn refresh_tags(&self) {
        let tags = match self.store.borrow().list_tags() {
            Ok(tags) => tags,
            Err(e) => {
                self.toast(&format!("Could not load tags: {e}"));
                return;
            }
        };
        self.selected_tags
            .borrow_mut()
            .retain(|id| tags.iter().any(|t| t.id == *id));
        let selected = self.selected_tags.borrow();
        self.tag_list.remove_all();
        let rows: Vec<(gtk::ListBoxRow, Tag)> = tags
            .into_iter()
            .map(|tag| {
                let row = tag_row(&tag);
                set_row_selected(&row, selected.contains(&tag.id));
                self.tag_list.append(&row);
                (row, tag)
            })
            .collect();
        drop(selected);
        *self.tags.borrow_mut() = rows;
        self.apply_filter();
    }

    /// Selects the sidebar's tag at `row`, or unselects it if it was selected.
    fn toggle_tag(&self, row: &gtk::ListBoxRow) {
        let Some(id) = usize::try_from(row.index())
            .ok()
            .and_then(|i| self.tags.borrow().get(i).map(|(_, t)| t.id))
        else {
            return;
        };
        let selected = {
            let mut tags = self.selected_tags.borrow_mut();
            tags.insert(id) || !tags.remove(&id)
        };
        set_row_selected(row, selected);
        self.apply_filter();
    }

    /// Stored tags, by name.
    pub fn list_tags(&self) -> Result<Vec<Tag>, String> {
        self.store.borrow().list_tags().map_err(|e| e.to_string())
    }

    pub fn create_tag(&self, name: &str) -> Result<Tag, String> {
        let tag = self
            .store
            .borrow_mut()
            .create_tag(name)
            .map_err(|e| e.to_string())?;
        self.refresh_tags();
        Ok(tag)
    }

    /// Asks before deleting the tag `id`, which takes it off every note that has it.
    fn confirm_delete_tag(self: &Rc<Self>, id: i64) {
        let Some(tag) = self
            .tags
            .borrow()
            .iter()
            .find(|(_, t)| t.id == id)
            .map(|(_, t)| t.clone())
        else {
            return;
        };
        let alert = adw::AlertDialog::new(
            Some("Delete tag?"),
            Some(&format!(
                "“{}” will be removed from every note that has it. This can't be undone.",
                tag.name
            )),
        );
        alert.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        alert.connect_map(|alert| pointer::set_on_buttons(alert.upcast_ref()));
        let this = Rc::clone(self);
        // As for notes, check the id so no other response can trigger the deletion.
        alert.connect_response(
            None,
            clone!(
                #[weak]
                this,
                move |_, response| {
                    if response == "delete" {
                        this.delete_tag(id);
                    }
                }
            ),
        );
        alert.present(Some(&self.window));
    }

    fn delete_tag(self: &Rc<Self>, id: i64) {
        let result = self.store.borrow_mut().delete_tag(id);
        match result {
            Ok(()) => self.toast("Tag deleted"),
            Err(e) => self.toast(&format!("Could not delete tag: {e}")),
        }
        // The cards show the notes' tags, so reload them as well as the sidebar.
        self.refresh();
    }

    /// Whether `note` has every tag in `tags`.
    fn has_tags(note: &Note, tags: &HashSet<i64>) -> bool {
        tags.iter().all(|id| note.tags.iter().any(|t| t.id == *id))
    }

    /// Case-insensitive substring match on the title or detail. `query` is already lowercased.
    fn matches(note: &Note, query: &str) -> bool {
        note.title
            .as_deref()
            .is_some_and(|title| title.to_lowercase().contains(query))
            || note.detail.to_lowercase().contains(query)
    }

    fn apply_filter(&self) {
        let query = self.query.borrow();
        let tags = self.selected_tags.borrow();
        let entries = self.entries.borrow();
        let mut shown = 0;
        for (child, note) in entries.iter() {
            let visible =
                (query.is_empty() || Self::matches(note, &query)) && Self::has_tags(note, &tags);
            child.set_visible(visible);
            shown += usize::from(visible);
        }
        self.content.set_visible_child_name(if entries.is_empty() {
            "empty"
        } else if shown == 0 {
            "no-results"
        } else {
            "cards"
        });
    }

    fn build_card(self: &Rc<Self>, note: &Note) -> gtk::Widget {
        let this = Rc::clone(self);
        let menu = gio::Menu::new();
        menu.append(Some("Delete"), Some("note.delete"));
        let delete = gio::SimpleAction::new("delete", None);
        delete.connect_activate(clone!(
            #[weak]
            this,
            #[strong]
            note,
            move |_, _| this.confirm_delete(&note, || {})
        ));
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&delete);

        let card = note_card(note, None, &menu);
        card.add_css_class("activatable");
        card.insert_action_group("note", Some(&actions));
        card.upcast()
    }

    /// Asks before deleting the note of the card at `index`, then keeps the focus on the grid.
    fn confirm_delete_card(self: &Rc<Self>, index: usize) {
        let Some(note) = self.entries.borrow().get(index).map(|(_, n)| n.clone()) else {
            return;
        };
        let weak = Rc::downgrade(self);
        self.confirm_delete(&note, move || {
            if let Some(this) = weak.upgrade() {
                let cards: Vec<_> = this
                    .entries
                    .borrow()
                    .iter()
                    .map(|(c, _)| c.clone())
                    .collect();
                focus_card_near(&cards, index);
            }
        });
    }

    /// Asks before deleting `note`, and calls `on_deleted` once it is.
    pub fn confirm_delete(self: &Rc<Self>, note: &Note, on_deleted: impl Fn() + 'static) {
        let alert = adw::AlertDialog::new(
            Some("Delete note?"),
            Some(&format!(
                "“{}” can be restored from Deleted Notes.",
                display_title(note)
            )),
        );
        alert.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        alert.connect_map(|alert| pointer::set_on_buttons(alert.upcast_ref()));
        let this = Rc::clone(self);
        let id = note.id;
        // Check the id rather than connecting to the "delete" detail only, so no other
        // response can ever trigger the deletion.
        alert.connect_response(
            None,
            clone!(
                #[weak]
                this,
                move |_, response| {
                    if response == "delete" && this.delete_note(id) {
                        on_deleted();
                    }
                }
            ),
        );
        alert.present(Some(&self.window));
    }

    /// Whether the note was deleted.
    fn delete_note(self: &Rc<Self>, id: i64) -> bool {
        let result = self.store.borrow_mut().delete_note(id);
        let deleted = match result {
            Ok(()) => {
                self.toast("Note deleted");
                true
            }
            Err(e) => {
                self.toast(&format!("Could not delete note: {e}"));
                false
            }
        };
        self.refresh();
        deleted
    }

    pub fn create_note(
        self: &Rc<Self>,
        title: Option<&str>,
        detail: &str,
        tag_ids: &[i64],
    ) -> Result<Note, String> {
        let note = self
            .store
            .borrow_mut()
            .create_note(title, detail, tag_ids)
            .map_err(|e| e.to_string())?;
        self.refresh();
        Ok(note)
    }

    pub fn update_note(
        self: &Rc<Self>,
        id: i64,
        title: Option<&str>,
        detail: &str,
        tag_ids: Option<&[i64]>,
    ) -> Result<Note, String> {
        let result = self
            .store
            .borrow_mut()
            .update_note(id, title, detail, tag_ids)
            .map_err(|e| e.to_string());
        // Also on failure, in case the note was deleted meanwhile.
        self.refresh();
        result
    }
}

/// A sidebar row with the tag's name, and a button to delete it that shows on hover.
fn tag_row(tag: &Tag) -> gtk::ListBoxRow {
    let check = gtk::Label::builder()
        .label("✓")
        .css_classes(["tag-check"])
        .build();
    let name = gtk::Label::builder()
        .label(&tag.name)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let delete = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(format!("Delete “{}”", tag.name))
        .valign(gtk::Align::Center)
        .action_name("sidebar.delete-tag")
        .action_target(&tag.id.to_variant())
        .css_classes(["flat", "circular", "tag-delete"])
        .build();
    delete.set_cursor_from_name(Some("pointer"));
    let content = gtk::Box::builder().spacing(6).build();
    content.append(&check);
    content.append(&name);
    content.append(&delete);
    let row = gtk::ListBoxRow::builder()
        .child(&content)
        .tooltip_text(format!("Show notes tagged “{}”", tag.name))
        .build();
    row.set_cursor_from_name(Some("pointer"));
    row
}

/// Highlights the row of a selected tag and shows its check mark.
fn set_row_selected(row: &gtk::ListBoxRow, selected: bool) {
    if selected {
        row.add_css_class("selected-tag");
    } else {
        row.remove_css_class("selected-tag");
    }
    row.update_state(&[gtk::accessible::State::Checked(if selected {
        gtk::AccessibleTristate::True
    } else {
        gtk::AccessibleTristate::False
    })]);
}

/// A grid of equally sized note cards.
pub fn card_grid() -> gtk::FlowBox {
    gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(8)
        .column_spacing(12)
        .row_spacing(12)
        .margin_start(18)
        .margin_end(18)
        .margin_top(18)
        .margin_bottom(18)
        .valign(gtk::Align::Start)
        .css_classes(["note-grid"])
        .build()
}

/// Calls `on_delete` with the index of the grid's focused card when Delete is pressed, with
/// the focus on the card or on a button inside it.
pub fn delete_key_controller(on_delete: impl Fn(usize) + 'static) -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |keys, key, _, state| {
        if !is_plain(state) || !matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete) {
            return glib::Propagation::Proceed;
        }
        let grid = keys.widget();
        let index = grid
            .as_ref()
            .and_then(|grid| grid.root())
            .and_then(|root| root.focus())
            .and_then(|focus| focus.ancestor(gtk::FlowBoxChild::static_type()))
            .filter(|child| child.parent() == grid)
            .and_downcast::<gtk::FlowBoxChild>()
            .and_then(|child| usize::try_from(child.index()).ok());
        match index {
            Some(index) => {
                on_delete(index);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    });
    keys
}

/// The grid's cards, in order.
pub fn grid_cards(grid: &gtk::FlowBox) -> Vec<gtk::FlowBoxChild> {
    let mut cards = Vec::new();
    let mut child = grid.first_child();
    while let Some(current) = child {
        child = current.next_sibling();
        if let Ok(card) = current.downcast::<gtk::FlowBoxChild>() {
            cards.push(card);
        }
    }
    cards
}

/// Whether no modifier such as Ctrl or Shift is held. Caps Lock and Num Lock don't count.
pub fn is_plain(state: gdk::ModifierType) -> bool {
    !state.intersects(
        gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK,
    )
}

/// Focuses the first visible card from `index` on, or else the last visible one before it,
/// such as after the card at `index` was removed. Waits a turn, so a dialog closing meanwhile
/// doesn't hand the focus back elsewhere.
pub fn focus_card_near(cards: &[gtk::FlowBoxChild], index: usize) {
    let after = cards.iter().skip(index).find(|c| c.is_visible());
    let card = after.or_else(|| cards.iter().take(index).rev().find(|c| c.is_visible()));
    if let Some(card) = card.cloned() {
        glib::idle_add_local_once(move || {
            focus_card(&card);
        });
    }
}

/// Focuses `card` and moves the grid's keyboard cursor to it. `grab_focus` alone leaves the
/// cursor on the card it was on, which may since have been removed: GTK doesn't clear it, and
/// the arrow keys then read the freed card and crash.
pub fn focus_card(card: &gtk::FlowBoxChild) {
    card.child_focus(gtk::DirectionType::TabForward);
}

/// A card with the note's title, a `meta` caption (if given), and a menu of `menu`'s
/// options. Notes saved before titles were required show the start of their detail instead.
pub fn note_card(note: &Note, meta: Option<&str>, menu: &gio::Menu) -> gtk::Box {
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    // A tiny max width lets the label wrap to the card instead of widening it. With tags, it
    // only grows as wide as its text, so the tags follow right after it.
    let title = gtk::Label::builder()
        .label(display_title(note))
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(if note.tags.is_empty() {
            1
        } else {
            TITLE_WIDTH_CHARS
        })
        .xalign(0.0)
        .css_classes(["title-4"])
        .build();
    let title_row = gtk::Box::builder().spacing(8).build();
    title_row.append(&title);
    text.append(&title_row);
    if let Some(meta) = meta {
        let meta = gtk::Label::builder()
            .label(meta)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build();
        text.append(&meta);
    }
    // Right after the title. Wraps onto more rows when the tags don't fit on one. Not a target
    // for clicks, so clicking a chip opens the note like the rest of the card.
    if !note.tags.is_empty() {
        let chips = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(64)
            .column_spacing(6)
            .row_spacing(6)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .can_target(false)
            .css_classes(["note-card-tags"])
            .build();
        for tag in &note.tags {
            let chip = gtk::Label::builder()
                .label(&tag.name)
                .css_classes(["tag-badge", "caption"])
                .build();
            chips.append(&chip);
        }
        title_row.append(&chips);
    }

    // A text label rather than an icon, so the button shows regardless of icon theme.
    let menu_button = gtk::MenuButton::builder()
        .child(&gtk::Label::new(Some("⋯")))
        .menu_model(menu)
        .tooltip_text("Note options")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    menu_button.set_cursor_from_name(Some("pointer"));
    pointer::set_on_menu_items(menu_button.popover());
    pointer::mark_destructive_menu_items(menu_button.popover(), &["Delete", "Delete Permanently"]);

    let card = gtk::Box::builder()
        .spacing(8)
        .width_request(CARD_WIDTH)
        .css_classes(["card", "note-card"])
        .build();
    card.append(&text);
    card.append(&menu_button);
    card
}

/// How a note is named in messages: its title, or the start of its detail.
pub fn display_title(note: &Note) -> String {
    match &note.title {
        Some(title) => title.clone(),
        None => match preview(&note.detail) {
            excerpt if excerpt.is_empty() => "Untitled note".to_owned(),
            excerpt => excerpt,
        },
    }
}

/// The first `PREVIEW_CHARS` characters of `detail`, with runs of whitespace (including line
/// breaks) shown as single spaces.
fn preview(detail: &str) -> String {
    let text = detail.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(PREVIEW_CHARS) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{NotesPage, PREVIEW_CHARS, preview};
    use crate::model::{Note, Tag};

    #[test]
    fn preview_takes_the_first_characters_on_one_line() {
        assert_eq!(
            preview("  # Title\n\n- one\n- two  "),
            "# Title - one - two"
        );
        assert_eq!(preview(""), "");
        let long = "é".repeat(PREVIEW_CHARS + 5);
        let shown = preview(&long);
        assert_eq!(
            shown.chars().count(),
            PREVIEW_CHARS + 1,
            "counts characters"
        );
        assert!(shown.ends_with('…'));
        assert_eq!(
            preview(&"a".repeat(PREVIEW_CHARS)),
            "a".repeat(PREVIEW_CHARS)
        );
    }

    #[test]
    fn search_matches_title_or_detail() {
        let note = Note {
            id: 1,
            title: Some("Meeting Notes".into()),
            detail: "Discuss the Q3 roadmap".into(),
            updated_at: chrono::Utc::now(),
            tags: Vec::new(),
        };
        assert!(NotesPage::matches(&note, "meeting"));
        assert!(NotesPage::matches(&note, "q3 road"));
        assert!(!NotesPage::matches(&note, "budget"));
        let untitled = Note {
            title: None,
            ..note
        };
        assert!(!NotesPage::matches(&untitled, "meeting"));
    }

    #[test]
    fn tag_filter_needs_every_selected_tag() {
        let tag = |id, name: &str| Tag {
            id,
            name: name.into(),
        };
        let note = Note {
            id: 1,
            title: None,
            detail: String::new(),
            updated_at: chrono::Utc::now(),
            tags: vec![tag(1, "a"), tag(2, "b")],
        };
        assert!(NotesPage::has_tags(&note, &HashSet::new()));
        assert!(NotesPage::has_tags(&note, &HashSet::from([1])));
        assert!(NotesPage::has_tags(&note, &HashSet::from([1, 2])));
        assert!(!NotesPage::has_tags(&note, &HashSet::from([1, 3])));
    }
}
