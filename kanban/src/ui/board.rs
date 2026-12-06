//! Kanban board of one project's tickets.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::{self, clone};
use gtk::{gdk, gio, graphene};

use super::archived_tickets::ArchivedTicketsPage;
use super::deleted_tickets::DeletedTicketsPage;
use super::dialog::{self, Target};
use super::{is_plain, pointer, projects};
use chrono::Utc;

use crate::db::Store;
use crate::model::{Project, Status, Ticket};

const COLUMN_WIDTH: i32 = 400;
/// Space between a column's edges and its cards.
const COLUMN_PADDING: i32 = 8;
/// Width of the ticket cards, which fill their column.
pub const CARD_WIDTH: i32 = COLUMN_WIDTH - 2 * COLUMN_PADDING;
/// Longer titles are cut short on the cards, with an ellipsis.
const CARD_TITLE_MAX_CHARS: usize = 90;
const SEARCH_DEBOUNCE_MS: u32 = 250;

struct Column {
    status: Status,
    root: gtk::Box,
    scroller: gtk::ScrolledWindow,
    cards_box: gtk::Box,
    count: gtk::Label,
    add_button: gtk::Button,
    /// Card widgets in display order, paired with the ticket they show.
    entries: RefCell<Vec<(gtk::Widget, Ticket)>>,
}

impl Column {
    fn new(status: Status) -> Self {
        let title = gtk::Label::builder()
            .label(status.label())
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        let count = gtk::Label::builder()
            .css_classes(["dim-label", "numeric", "caption"])
            .build();
        // Sits at the far end of the header, opposite the title. A text "+" rather than an
        // icon, so the button shows regardless of icon theme.
        let add_button = gtk::Button::builder()
            .label("+")
            .tooltip_text(format!("Add a ticket to {}", status.label()))
            .css_classes(["flat", "circular", "add-ticket"])
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        add_button.set_cursor_from_name(Some("pointer"));
        add_button.update_property(&[gtk::accessible::Property::Label(&format!(
            "Add a ticket to {}",
            status.label()
        ))]);

        let header = gtk::Box::builder()
            .spacing(8)
            .css_classes(["column-header"])
            .build();
        header.append(&title);
        header.append(&count);
        header.append(&add_button);

        let cards_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_start(COLUMN_PADDING)
            .margin_end(COLUMN_PADDING)
            .margin_top(6)
            .margin_bottom(12)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&cards_box)
            .build();

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .width_request(COLUMN_WIDTH)
            .hexpand(false)
            .css_classes(["board-column"])
            .build();
        root.append(&header);
        root.append(&scroller);

        Self {
            status,
            root,
            scroller,
            cards_box,
            count,
            add_button,
            entries: RefCell::default(),
        }
    }

    /// The cards not hidden by the search, top to bottom.
    fn visible_cards(&self) -> Vec<gtk::Widget> {
        self.entries
            .borrow()
            .iter()
            .map(|(card, _)| card)
            .filter(|card| card.is_visible())
            .cloned()
            .collect()
    }
}

pub struct Board {
    store: Rc<RefCell<Store>>,
    /// The project whose tickets this board shows.
    project: Project,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    page: adw::NavigationPage,
    /// The view this board's page is in, for pushing the archived and deleted tickets pages
    /// on top of it.
    navigation: adw::NavigationView,
    /// Kept while pushed, so their handlers stay alive.
    archived_tickets: RefCell<Option<Rc<ArchivedTicketsPage>>>,
    deleted_tickets: RefCell<Option<Rc<DeletedTicketsPage>>>,
    search: gtk::SearchEntry,
    search_bar: gtk::Box,
    /// Scrolls the columns sideways.
    scroller: gtk::ScrolledWindow,
    columns: Vec<Column>,
    query: RefCell<String>,
    /// Id of the ticket currently being dragged, if any.
    dragging: Cell<Option<i64>>,
    /// Card currently showing the drop marker, and the marker's CSS class.
    indicator: RefCell<Option<(gtk::Widget, &'static str)>>,
}

impl Board {
    /// `window` and `toasts` belong to the main window, which the board's page is shown in.
    pub fn new(
        window: &adw::ApplicationWindow,
        toasts: &adw::ToastOverlay,
        navigation: &adw::NavigationView,
        store: Rc<RefCell<Store>>,
        project: Project,
    ) -> Rc<Self> {
        // Stands in for the header bar's own back button, which can't pop this page.
        let projects_button = gtk::Button::builder()
            .icon_name("go-previous-symbolic")
            .tooltip_text("Back to Projects")
            .build();
        projects_button.set_cursor_from_name(Some("pointer"));
        let header = adw::HeaderBar::builder().show_back_button(false).build();
        header.pack_start(&projects_button);

        // GtkSearchEntry emits `search-changed` only after `search-delay` ms without typing.
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search tickets")
            .search_delay(SEARCH_DEBOUNCE_MS)
            .hexpand(true)
            .build();
        // Hidden until "/" is pressed.
        let search_bar = gtk::Box::builder()
            .visible(false)
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        search_bar.append(&search);

        let menu = gio::Menu::new();
        menu.append(Some("Archived Tickets"), Some("board.archived-tickets"));
        menu.append(Some("Deleted Tickets"), Some("board.deleted-tickets"));
        // A text label rather than an icon, so the button shows regardless of icon theme.
        let menu_button = gtk::MenuButton::builder()
            .child(&gtk::Label::new(Some("⋯")))
            .menu_model(&menu)
            .tooltip_text("More")
            .css_classes(["flat"])
            .build();
        menu_button.set_cursor_from_name(Some("pointer"));
        pointer::set_on_menu_items(menu_button.popover());
        pointer::mark_destructive_menu_items(menu_button.popover(), &["Deleted Tickets"]);
        header.pack_end(&menu_button);

        let columns: Vec<Column> = Status::ALL.into_iter().map(Column::new).collect();
        let board_box = gtk::Box::builder()
            .spacing(12)
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .margin_bottom(12)
            .halign(gtk::Align::Start)
            .build();
        for column in &columns {
            board_box.append(&column.root);
        }
        let board_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .vexpand(true)
            .child(&board_box)
            .build();

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&search_bar);
        toolbar.set_content(Some(&board_scroller));
        // Not poppable by swipe gestures, Escape or the mouse's back button; the back button
        // still pops it programmatically.
        let page = adw::NavigationPage::builder()
            .title(&project.name)
            .can_pop(false)
            .child(&toolbar)
            .build();

        let board = Rc::new(Self {
            store,
            project,
            window: window.clone(),
            toasts: toasts.clone(),
            page,
            navigation: navigation.clone(),
            archived_tickets: RefCell::default(),
            deleted_tickets: RefCell::default(),
            search: search.clone(),
            search_bar,
            scroller: board_scroller,
            columns,
            query: RefCell::default(),
            dragging: Cell::new(None),
            indicator: RefCell::new(None),
        });
        projects_button.connect_clicked(clone!(
            #[weak]
            board,
            move |_| {
                board.navigation.pop_to_tag(projects::PAGE_TAG);
            }
        ));
        board.connect_signals();
        board.refresh();
        board
    }

    fn connect_signals(self: &Rc<Self>) {
        let search = &self.search;
        let board = Rc::clone(self);

        search.connect_search_changed(clone!(
            #[weak]
            board,
            move |entry| {
                *board.query.borrow_mut() = entry.text().trim().to_lowercase();
                board.apply_filter();
            }
        ));
        search.connect_stop_search(clone!(
            #[weak]
            board,
            move |_| board.hide_search()
        ));

        // Bubble phase, so a "/" typed into a text field still reaches that field first.
        let shortcuts = gtk::ShortcutController::new();
        shortcuts.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("slash"),
            Some(gtk::CallbackAction::new(clone!(
                #[weak]
                board,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, _| {
                    board.focus_search();
                    glib::Propagation::Stop
                }
            ))),
        ));
        // For Escape pressed outside the search entry, which handles it itself.
        shortcuts.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("Escape"),
            Some(gtk::CallbackAction::new(clone!(
                #[weak]
                board,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, _| {
                    if !board.search_bar.is_visible() {
                        return glib::Propagation::Proceed;
                    }
                    board.hide_search();
                    glib::Propagation::Stop
                }
            ))),
        ));
        // Popped directly, since the page itself can't be popped.
        shortcuts.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Alt>Left"),
            Some(gtk::CallbackAction::new(clone!(
                #[weak]
                board,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, _| {
                    board.navigation.pop_to_tag(projects::PAGE_TAG);
                    glib::Propagation::Stop
                }
            ))),
        ));
        self.page.add_controller(shortcuts);

        // Arrow keys pressed on a card move between cards in the card's own key handler;
        // pressed elsewhere on the board, they start from the first card.
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(clone!(
            #[weak]
            board,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, state| {
                if !is_plain(state) || direction(key).is_none() || !board.arrows_select_cards() {
                    return glib::Propagation::Proceed;
                }
                let first = board.columns.iter().enumerate().find_map(|(i, column)| {
                    column.visible_cards().first().map(|card| (i, card.clone()))
                });
                if let Some((column, card)) = first {
                    board.focus_card(column, &card);
                }
                glib::Propagation::Stop
            }
        ));
        self.page.add_controller(keys);

        let archived_tickets = gio::SimpleAction::new("archived-tickets", None);
        archived_tickets.connect_activate(clone!(
            #[weak]
            board,
            move |_, _| board.show_archived_tickets()
        ));
        let deleted_tickets = gio::SimpleAction::new("deleted-tickets", None);
        deleted_tickets.connect_activate(clone!(
            #[weak]
            board,
            move |_, _| board.show_deleted_tickets()
        ));
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&archived_tickets);
        actions.add_action(&deleted_tickets);
        self.page.insert_action_group("board", Some(&actions));

        for (index, column) in self.columns.iter().enumerate() {
            let status = column.status;
            column.add_button.connect_clicked(clone!(
                #[weak]
                board,
                move |_| dialog::open(&board, Target::New(status))
            ));

            let drop = gtk::DropTarget::new(i64::static_type(), gdk::DragAction::MOVE);
            drop.connect_motion(clone!(
                #[weak]
                board,
                #[upgrade_or]
                gdk::DragAction::empty(),
                move |_, x, y| {
                    board.drag_motion(index, x, y);
                    gdk::DragAction::MOVE
                }
            ));
            drop.connect_leave(clone!(
                #[weak]
                board,
                move |_| board.set_indicator(None)
            ));
            drop.connect_drop(clone!(
                #[weak]
                board,
                #[upgrade_or]
                false,
                move |_, value, x, y| board.drop_ticket(index, value, x, y)
            ));
            column.root.add_controller(drop);
        }
    }

    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    pub fn page(&self) -> &adw::NavigationPage {
        &self.page
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    fn show_archived_tickets(self: &Rc<Self>) {
        let page = ArchivedTicketsPage::new(self);
        self.navigation.push(page.page());
        *self.archived_tickets.borrow_mut() = Some(page);
    }

    fn show_deleted_tickets(self: &Rc<Self>) {
        let page = DeletedTicketsPage::new(self);
        self.navigation.push(page.page());
        *self.deleted_tickets.borrow_mut() = Some(page);
    }

    /// Shows the search bar and focuses its entry.
    pub fn focus_search(&self) {
        self.search_bar.set_visible(true);
        self.search.grab_focus();
    }

    /// Clears the search and hides the search bar, moving the focus onto the board if it was
    /// in the search entry.
    fn hide_search(&self) {
        if self.search.has_focus() || self.search.focus_child().is_some() {
            self.scroller.child_focus(gtk::DirectionType::TabForward);
        }
        self.search.set_text("");
        self.search_bar.set_visible(false);
    }

    pub fn toast(&self, message: &str) {
        pointer::add_toast(&self.toasts, message);
    }

    /// Reloads every column from the database, first archiving tickets completed long enough
    /// ago.
    fn refresh(self: &Rc<Self>) {
        if let Err(e) = self.store.borrow_mut().archive_completed(Utc::now()) {
            self.toast(&format!("Could not archive completed tickets: {e}"));
        }
        let tickets = match self.store.borrow().list(self.project.id) {
            Ok(tickets) => tickets,
            Err(e) => {
                self.toast(&format!("Could not load tickets: {e}"));
                return;
            }
        };
        self.set_indicator(None);

        for column in &self.columns {
            while let Some(child) = column.cards_box.first_child() {
                column.cards_box.remove(&child);
            }
            let entries: Vec<(gtk::Widget, Ticket)> = tickets
                .iter()
                .filter(|t| t.status == column.status)
                .map(|t| {
                    let card = self.build_card(t);
                    column.cards_box.append(&card);
                    (card, t.clone())
                })
                .collect();
            *column.entries.borrow_mut() = entries;
        }
        self.apply_filter();
    }

    fn build_card(self: &Rc<Self>, ticket: &Ticket) -> gtk::Widget {
        let board = Rc::clone(self);
        let id = ticket.id;
        let status = ticket.status;

        // A tiny max width lets the label wrap to the column instead of widening it.
        let title = gtk::Label::builder()
            .label(truncate(&ticket.title, CARD_TITLE_MAX_CHARS))
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(1)
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["ticket-title"])
            .build();
        let card = gtk::Box::builder()
            .css_classes(["card", "activatable", "ticket"])
            .focusable(true)
            .build();
        card.set_cursor_from_name(Some("pointer"));
        card.update_property(&[gtk::accessible::Property::Label(&ticket.title)]);
        card.append(&title);

        let click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_PRIMARY)
            .build();
        click.connect_released(clone!(
            #[weak]
            board,
            #[weak]
            card,
            move |gesture, n_press, _, _| {
                if n_press == 1 {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    // The dialog hands focus back to what had it when it opened; without this
                    // that may be a widget in another column, which the board scrolls to.
                    card.grab_focus();
                    board.open_ticket(id);
                }
            }
        ));
        card.add_controller(click);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(clone!(
            #[weak]
            board,
            #[weak]
            card,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, state| match key {
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                    board.open_ticket(id);
                    glib::Propagation::Stop
                }
                _ if is_plain(state.difference(gdk::ModifierType::CONTROL_MASK))
                    && state.contains(gdk::ModifierType::CONTROL_MASK)
                    && key.to_lower() == gdk::Key::n =>
                {
                    dialog::open(&board, Target::New(status));
                    glib::Propagation::Stop
                }
                // Stopped even at the board's edges, so the focus stays on the cards.
                _ if state.contains(gdk::ModifierType::CONTROL_MASK)
                    && is_plain(state.difference(gdk::ModifierType::CONTROL_MASK))
                    && let Some(direction) = direction(key) =>
                {
                    board.move_card(id, direction);
                    glib::Propagation::Stop
                }
                _ if is_plain(state)
                    && let Some(direction) = direction(key) =>
                {
                    board.focus_next_card(card.upcast_ref(), direction);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        ));
        card.add_controller(keys);

        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        let hotspot = Rc::new(Cell::new((0, 0)));
        drag.connect_prepare(clone!(
            #[strong]
            hotspot,
            move |_, x, y| {
                hotspot.set((x as i32, y as i32));
                Some(gdk::ContentProvider::for_value(&id.to_value()))
            }
        ));
        drag.connect_drag_begin(clone!(
            #[weak]
            board,
            #[weak]
            card,
            #[strong]
            hotspot,
            move |source, _| {
                // Snapshot before dimming the card, so the drag icon stays opaque.
                let icon = gtk::WidgetPaintable::new(Some(&card)).current_image();
                let (x, y) = hotspot.get();
                source.set_icon(Some(&icon), x, y);
                card.add_css_class("dragging");
                board.dragging.set(Some(id));
            }
        ));
        drag.connect_drag_end(clone!(
            #[weak]
            board,
            #[weak]
            card,
            move |_, _, _| {
                card.remove_css_class("dragging");
                board.dragging.set(None);
                board.set_indicator(None);
            }
        ));
        card.add_controller(drag);

        card.upcast()
    }

    /// Whether arrow keys should focus the first card: when the focus is neither in a text
    /// field, which uses them to move its cursor, nor in a drop-down menu.
    fn arrows_select_cards(&self) -> bool {
        let Some(focus) = gtk::prelude::RootExt::focus(&self.window) else {
            return true;
        };
        !focus.is::<gtk::Editable>() && focus.ancestor(gtk::Popover::static_type()).is_none()
    }

    /// Focuses the card next to `card` in `direction`: above or below it in its column, or at
    /// the same height in the nearest column to the side with any cards shown.
    fn focus_next_card(&self, card: &gtk::Widget, direction: gtk::DirectionType) {
        let Some((column, row)) = self.columns.iter().enumerate().find_map(|(i, column)| {
            let row = column.visible_cards().iter().position(|c| c == card)?;
            Some((i, row))
        }) else {
            return;
        };
        let cards = self.columns[column].visible_cards();
        // The card at `row`, or the last one if the column is shorter.
        let at_row = |(i, column): (usize, &Column)| {
            let cards = column.visible_cards();
            cards
                .get(row)
                .or(cards.last())
                .map(|card| (i, card.clone()))
        };
        let columns = self.columns.iter().enumerate();
        let next = match direction {
            gtk::DirectionType::Up => row
                .checked_sub(1)
                .and_then(|r| cards.get(r))
                .map(|card| (column, card.clone())),
            gtk::DirectionType::Down => cards.get(row + 1).map(|card| (column, card.clone())),
            gtk::DirectionType::Left => columns.take(column).rev().find_map(at_row),
            gtk::DirectionType::Right => columns.skip(column + 1).find_map(at_row),
            _ => None,
        };
        if let Some((column, next)) = next {
            self.focus_card(column, &next);
        }
    }

    /// Moves the ticket `id` one place in `direction`: past the card shown above or below it,
    /// or into the next column to the side at the same height. Its card keeps the focus.
    fn move_card(self: &Rc<Self>, id: i64, direction: gtk::DirectionType) {
        let Some((column, position)) = self.columns.iter().enumerate().find_map(|(i, column)| {
            let position = column
                .entries
                .borrow()
                .iter()
                .position(|(_, t)| t.id == id)?;
            Some((i, position))
        }) else {
            return;
        };
        // Positions among all of a column's tickets, as the search may hide some of them.
        let visible: Vec<usize> = {
            let entries = self.columns[column].entries.borrow();
            (0..entries.len())
                .filter(|&i| entries[i].0.is_visible())
                .collect()
        };
        let row = visible.iter().position(|&i| i == position).unwrap_or(0);
        // Indexes count the column's tickets without the moved one, as `move_ticket` does.
        let target = match direction {
            gtk::DirectionType::Up => row.checked_sub(1).map(|r| (column, visible[r])),
            gtk::DirectionType::Down => visible.get(row + 1).map(|&i| (column, i)),
            gtk::DirectionType::Left => column.checked_sub(1).map(|c| (c, self.side_index(c, row))),
            gtk::DirectionType::Right => (column + 1 < self.columns.len())
                .then(|| (column + 1, self.side_index(column + 1, row))),
            _ => None,
        };
        let Some((column, index)) = target else {
            return;
        };
        let status = self.columns[column].status;
        let result = self.store.borrow_mut().move_ticket(id, status, index);
        if let Err(e) = result {
            self.toast(&format!("Could not move ticket: {e}"));
            return;
        }
        self.refresh();
        let card = self.columns[column]
            .entries
            .borrow()
            .iter()
            .find(|(_, t)| t.id == id)
            .map(|(card, _)| card.clone());
        if let Some(card) = card {
            self.focus_card(column, &card);
        }
    }

    /// Where a ticket moved sideways into the column at `column` goes, to sit at `row` among
    /// its shown cards: before the card now there, or after the last one shown.
    fn side_index(&self, column: usize, row: usize) -> usize {
        let entries = self.columns[column].entries.borrow();
        let mut visible = (0..entries.len()).filter(|&i| entries[i].0.is_visible());
        match visible.clone().nth(row) {
            Some(i) => i,
            None => visible.next_back().map_or(entries.len(), |i| i + 1),
        }
    }

    /// Focuses `card`, in the column at `column`. For the first or last column, also scrolls
    /// the board to its start or end, so the column's margin and the board's edge show too.
    fn focus_card(&self, column: usize, card: &gtk::Widget) {
        card.grab_focus();
        let edge = if column == 0 {
            Some(false)
        } else if column + 1 == self.columns.len() {
            Some(true)
        } else {
            None
        };
        if let Some(end) = edge {
            // After the scrolled window's own scrolling to the focused card.
            let adjustment = self.scroller.hadjustment();
            glib::idle_add_local_once(move || {
                adjustment.set_value(if end {
                    adjustment.upper() - adjustment.page_size()
                } else {
                    adjustment.lower()
                });
            });
        }
    }

    fn open_ticket(self: &Rc<Self>, id: i64) {
        let ticket = self.store.borrow().get(id);
        match ticket {
            Ok(ticket) => dialog::open(self, Target::Existing(ticket)),
            Err(e) => {
                self.toast(&e.to_string());
                self.refresh();
            }
        }
    }

    /// Case-insensitive substring match, like `title ILIKE '%q%' OR details ILIKE '%q%'`.
    /// `query` is already lowercased.
    fn matches(ticket: &Ticket, query: &str) -> bool {
        ticket.title.to_lowercase().contains(query) || ticket.details.to_lowercase().contains(query)
    }

    fn apply_filter(&self) {
        let query = self.query.borrow();
        for column in &self.columns {
            let entries = column.entries.borrow();
            let mut shown = 0;
            for (card, ticket) in entries.iter() {
                let visible = query.is_empty() || Self::matches(ticket, &query);
                card.set_visible(visible);
                shown += usize::from(visible);
            }
            let count = if query.is_empty() {
                entries.len().to_string()
            } else {
                format!("{shown}/{}", entries.len())
            };
            column.count.set_label(&count);
        }
    }

    /// Where a drop at (`x`, `y`) in the column lands: the insertion index among the column's
    /// tickets (excluding the dragged one), and the visible card to mark with `true` = above.
    fn drop_position(
        &self,
        column: &Column,
        x: f64,
        y: f64,
    ) -> (usize, Option<(gtk::Widget, bool)>) {
        let dragged = self.dragging.get();
        let entries = column.entries.borrow();
        let Some(point) = column
            .root
            .compute_point(&column.cards_box, &graphene::Point::new(x as f32, y as f32))
        else {
            return (entries.len(), None);
        };

        let mut index = 0;
        let mut last_visible = None;
        for (card, ticket) in entries.iter() {
            if Some(ticket.id) == dragged {
                continue;
            }
            if card.is_visible() {
                if let Some(bounds) = card.compute_bounds(&column.cards_box)
                    && point.y() < bounds.y() + bounds.height() / 2.0
                {
                    return (index, Some((card.clone(), true)));
                }
                last_visible = Some(card.clone());
            }
            index += 1;
        }
        (index, last_visible.map(|card| (card, false)))
    }

    fn drag_motion(&self, column_index: usize, x: f64, y: f64) {
        let (_, target) = self.drop_position(&self.columns[column_index], x, y);
        self.set_indicator(
            target.map(|(card, above)| (card, if above { "drop-above" } else { "drop-below" })),
        );
    }

    fn set_indicator(&self, indicator: Option<(gtk::Widget, &'static str)>) {
        let mut current = self.indicator.borrow_mut();
        if let Some((card, class)) = current.take() {
            card.remove_css_class(class);
        }
        if let Some((card, class)) = &indicator {
            card.add_css_class(class);
        }
        *current = indicator;
    }

    fn drop_ticket(
        self: &Rc<Self>,
        column_index: usize,
        value: &glib::Value,
        x: f64,
        y: f64,
    ) -> bool {
        let Ok(id) = value.get::<i64>() else {
            return false;
        };
        let column = &self.columns[column_index];
        let (index, _) = self.drop_position(column, x, y);
        self.set_indicator(None);

        let result = self
            .store
            .borrow_mut()
            .move_ticket(id, column.status, index);
        if let Err(e) = result {
            self.toast(&format!("Could not move ticket: {e}"));
            return false;
        }
        // Rebuild after the drop completes; the dragged card is still in use until then.
        let board = Rc::clone(self);
        glib::idle_add_local_once(move || board.refresh());
        true
    }

    pub fn create_ticket(
        self: &Rc<Self>,
        status: Status,
        title: &str,
        details: &str,
    ) -> Result<Ticket, String> {
        let ticket = self
            .store
            .borrow_mut()
            .create_ticket(self.project.id, status, title, details)
            .map_err(|e| e.to_string())?;
        self.refresh();
        if let Some(column) = self.columns.iter().find(|c| c.status == status) {
            column.scroller.vadjustment().set_value(0.0);
        }
        Ok(ticket)
    }

    pub fn update_ticket(
        self: &Rc<Self>,
        id: i64,
        title: &str,
        details: &str,
    ) -> Result<Ticket, String> {
        let ticket = self
            .store
            .borrow_mut()
            .update_ticket(id, title, details)
            .map_err(|e| e.to_string())?;
        self.refresh();
        Ok(ticket)
    }

    /// Archives tickets that are due first, so the list is up to date.
    pub fn list_archived_tickets(&self) -> Result<Vec<Ticket>, String> {
        let mut store = self.store.borrow_mut();
        store
            .archive_completed(Utc::now())
            .map_err(|e| e.to_string())?;
        store
            .list_archived_tickets(self.project.id)
            .map_err(|e| e.to_string())
    }

    pub fn unarchive_ticket(self: &Rc<Self>, id: i64) -> Result<Ticket, String> {
        let result = self
            .store
            .borrow_mut()
            .unarchive_ticket(id)
            .map_err(|e| e.to_string());
        self.refresh();
        result
    }

    pub fn list_deleted_tickets(&self) -> Result<Vec<Ticket>, String> {
        self.store
            .borrow()
            .list_deleted_tickets(self.project.id)
            .map_err(|e| e.to_string())
    }

    pub fn restore_ticket(self: &Rc<Self>, id: i64) -> Result<Ticket, String> {
        let result = self
            .store
            .borrow_mut()
            .restore_ticket(id)
            .map_err(|e| e.to_string());
        self.refresh();
        result
    }

    /// Erases a deleted ticket. It isn't on the board, so there is nothing to refresh.
    pub fn purge_ticket(&self, id: i64) -> Result<(), String> {
        self.store
            .borrow_mut()
            .purge_ticket(id)
            .map_err(|e| e.to_string())
    }

    pub fn delete_ticket(self: &Rc<Self>, id: i64) -> Result<(), String> {
        let result = self
            .store
            .borrow_mut()
            .delete_ticket(id)
            .map_err(|e| e.to_string());
        self.refresh();
        result
    }
}

/// The direction an arrow key moves the focus between cards.
fn direction(key: gdk::Key) -> Option<gtk::DirectionType> {
    match key {
        gdk::Key::Up | gdk::Key::KP_Up => Some(gtk::DirectionType::Up),
        gdk::Key::Down | gdk::Key::KP_Down => Some(gtk::DirectionType::Down),
        gdk::Key::Left | gdk::Key::KP_Left => Some(gtk::DirectionType::Left),
        gdk::Key::Right | gdk::Key::KP_Right => Some(gtk::DirectionType::Right),
        _ => None,
    }
}

/// `text` cut to at most `max` characters, the last of them an ellipsis when it was cut.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(max - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::{Board, truncate};
    use crate::model::{Status, Ticket};

    #[test]
    fn search_is_case_insensitive_substring_of_title_or_details() {
        let now = chrono::Utc::now();
        let ticket = Ticket {
            id: 1,
            title: "Set up CI Pipeline".into(),
            details: "Run `clippy` on every push".into(),
            status: Status::Backlog,
            created_at: now,
            updated_at: now,
            completed_at: None,
            archived_at: None,
        };
        assert!(Board::matches(&ticket, "ci pipe"));
        assert!(Board::matches(&ticket, "clippy"));
        assert!(
            !Board::matches(&ticket, "sup ci"),
            "no fuzzy subsequence matches"
        );
        assert!(!Board::matches(&ticket, "deploy"));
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
}
