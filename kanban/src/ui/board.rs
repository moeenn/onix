//! Kanban board of one project's tickets.

use std::collections::HashMap;

use chrono::Utc;
use iced::keyboard::key;
use iced::widget::operation::{self, AbsoluteOffset, RelativeOffset};
use iced::widget::{
    button, column, container, mouse_area, pin, row, scrollable, sensor, space, stack, text,
    text_input, tooltip,
};
use iced::{Element, Fill, Padding, Point, Size, Task, mouse};

use super::context_menu::{Menu, context_area};
use super::scroll;
use super::ticket_dialog::TicketDialog;
use super::{
    AlertAction, App, Dialog, Direction, KeyInput, Screen, back_button, page_header_bar, style,
};
use crate::db::Store;
use crate::model::{Project, Status, Ticket};

const COLUMN_WIDTH: f32 = 400.0;
/// Space between a column's edges and its cards.
const COLUMN_PADDING: f32 = 8.0;
/// Width of the ticket cards, which fill their column.
pub const CARD_WIDTH: f32 = COLUMN_WIDTH - 2.0 * COLUMN_PADDING;
/// Longer titles are cut short on the cards, with an ellipsis.
const CARD_TITLE_MAX_CHARS: usize = 90;
const COLUMN_SPACING: f32 = 12.0;
const BOARD_PADDING: f32 = 12.0;
/// Space above and below each card, where the drop marker shows.
const MARKER_SLOT: f32 = 4.0;
/// Space above the first card's marker slot.
const CARDS_TOP: f32 = 2.0;
/// How far the pointer moves with the button held before a card is dragged.
const DRAG_THRESHOLD: f32 = 4.0;
/// Rough height of everything above a column's cards, before the column reports its own.
const COLUMN_CHROME: f32 = 130.0;
const SEARCH_INPUT: &str = "search";
const BOARD_SCROLLER: &str = "board";

fn column_scroller(index: usize) -> String {
    format!("column-{index}")
}

#[derive(Debug, Clone)]
pub enum Message {
    New(Status),
    ShowArchived,
    ShowDeleted,
    SearchChanged(String),
    Pressed(i64),
    Hovered(Target),
    Unhovered(Target),
    ColumnEntered(usize),
    ColumnExited(usize),
    CardSized(i64, f32),
    ColumnScrolled(usize, Scroll),
    BoardScrolled(Scroll),
    /// The card was right-clicked at this point in the window.
    MenuOpened(i64, Point),
    MenuClosed,
    Open(i64),
    MoveTo(i64, Status),
    AskDelete(i64),
}

impl From<Message> for super::Message {
    fn from(message: Message) -> Self {
        super::Message::Board(message)
    }
}

/// What the pointer is over while a ticket is dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    /// The top or (`false`) bottom half of a card.
    Card(i64, bool),
    /// A column's header.
    Top(usize),
}

/// Where a scrollable is scrolled to, and how much of it shows, along its scrolling axis.
#[derive(Debug, Clone, Copy, Default)]
pub struct Scroll {
    offset: f32,
    size: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Pointer {
    Idle,
    /// The button went down on a card. `origin` is where the pointer first moved from.
    Pressed {
        id: i64,
        origin: Option<Point>,
    },
    Dragging {
        id: i64,
        position: Point,
    },
}

/// What releasing the mouse button did.
pub enum Release {
    None,
    Click(i64),
    Drop {
        id: i64,
        status: Status,
        index: usize,
    },
}

pub struct Board {
    project: Project,
    /// The board's tickets, ordered by their position within each column.
    tickets: Vec<Ticket>,
    search_visible: bool,
    search: String,
    /// The card the arrow keys move from.
    selected: Option<i64>,
    pointer: Pointer,
    hover: Option<Target>,
    hover_column: Option<usize>,
    /// Heights of the cards that have been laid out, for scrolling to them.
    card_heights: HashMap<i64, f32>,
    column_scroll: [Scroll; Status::ALL.len()],
    horizontal_scroll: Scroll,
    /// The card whose menu is open, and where in the window it opened.
    menu: Option<(i64, Point)>,
}

impl Board {
    pub fn new(project: Project) -> Self {
        Self {
            project,
            tickets: Vec::new(),
            search_visible: false,
            search: String::new(),
            selected: None,
            pointer: Pointer::Idle,
            hover: None,
            hover_column: None,
            card_heights: HashMap::new(),
            column_scroll: Default::default(),
            horizontal_scroll: Scroll::default(),
            menu: None,
        }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Reloads the tickets from the database, first archiving tickets completed long enough
    /// ago. Returns what went wrong, if anything.
    pub fn refresh(&mut self, store: &mut Store) -> Vec<String> {
        let mut errors = Vec::new();
        if let Err(e) = store.archive_completed(Utc::now()) {
            errors.push(format!("Could not archive completed tickets: {e}"));
        }
        match store.list(self.project.id) {
            Ok(tickets) => self.tickets = tickets,
            Err(e) => errors.push(format!("Could not load tickets: {e}")),
        }
        self.card_heights
            .retain(|id, _| self.tickets.iter().any(|t| t.id == *id));
        if self
            .selected
            .is_some_and(|id| !self.tickets.iter().any(|t| t.id == id))
        {
            self.selected = None;
        }
        if self
            .menu
            .is_some_and(|(id, _)| !self.tickets.iter().any(|t| t.id == id))
        {
            self.menu = None;
        }
        errors
    }

    /// The search, lowercased, or `None` when there is none.
    fn query(&self) -> Option<String> {
        let query = self.search.trim().to_lowercase();
        (!query.is_empty()).then_some(query)
    }

    /// Case-insensitive substring match, like `title ILIKE '%q%' OR details ILIKE '%q%'`.
    /// `query` is already lowercased.
    fn matches(ticket: &Ticket, query: &str) -> bool {
        ticket.title.to_lowercase().contains(query) || ticket.details.to_lowercase().contains(query)
    }

    /// The tickets of the column at `column`, top to bottom.
    fn column(&self, column: usize) -> Vec<&Ticket> {
        let status = Status::ALL[column];
        self.tickets.iter().filter(|t| t.status == status).collect()
    }

    /// Which of the tickets of the column at `column` the search shows, by their index
    /// among all of them.
    fn shown(&self, column: usize) -> Vec<usize> {
        let query = self.query();
        self.column(column)
            .iter()
            .enumerate()
            .filter(|(_, t)| query.as_deref().is_none_or(|q| Self::matches(t, q)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The column of the ticket `id`, and its index among all of the column's tickets.
    fn locate(&self, id: i64) -> Option<(usize, usize)> {
        (0..Status::ALL.len()).find_map(|column| {
            let index = self.column(column).iter().position(|t| t.id == id)?;
            Some((column, index))
        })
    }

    pub fn is_pressed(&self) -> bool {
        self.pointer != Pointer::Idle
    }

    pub fn cursor_moved(&mut self, position: Point) {
        match self.pointer {
            Pointer::Idle => {}
            Pointer::Pressed { id, origin: None } => {
                self.pointer = Pointer::Pressed {
                    id,
                    origin: Some(position),
                };
            }
            Pointer::Pressed {
                id,
                origin: Some(origin),
            } => {
                if origin.distance(position) > DRAG_THRESHOLD {
                    self.pointer = Pointer::Dragging { id, position };
                    // The pointer is already over the card, so entering it isn't reported.
                    self.hover = Some(Target::Card(id, true));
                    self.hover_column = self.locate(id).map(|(column, _)| column);
                }
            }
            Pointer::Dragging { id, .. } => self.pointer = Pointer::Dragging { id, position },
        }
    }

    pub fn release(&mut self) -> Release {
        let pointer = std::mem::replace(&mut self.pointer, Pointer::Idle);
        let (hover, hover_column) = (self.hover.take(), self.hover_column.take());
        match pointer {
            Pointer::Idle => Release::None,
            Pointer::Pressed { id, .. } => Release::Click(id),
            Pointer::Dragging { id, .. } => match hover_column {
                Some(column) => Release::Drop {
                    id,
                    status: Status::ALL[column],
                    index: self.drop_index(column, id, hover),
                },
                None => Release::None,
            },
        }
    }

    fn dragged(&self) -> Option<i64> {
        match self.pointer {
            Pointer::Dragging { id, .. } => Some(id),
            _ => None,
        }
    }

    /// Where a ticket dropped on the column at `column` goes: the index among the column's
    /// tickets other than the dragged one.
    fn drop_index(&self, column: usize, dragged: i64, hover: Option<Target>) -> usize {
        let others: Vec<i64> = self
            .column(column)
            .iter()
            .map(|t| t.id)
            .filter(|&id| id != dragged)
            .collect();
        match hover {
            // Over the dragged card itself, which stays where it is.
            Some(Target::Card(id, _)) if id == dragged => self
                .locate(dragged)
                .filter(|&(c, _)| c == column)
                .map_or(others.len(), |(_, index)| index),
            Some(Target::Card(id, above)) => others
                .iter()
                .position(|&other| other == id)
                .map_or(others.len(), |i| i + usize::from(!above)),
            Some(Target::Top(c)) if c == column => 0,
            _ => others.len(),
        }
    }

    /// The card showing the drop marker in the column at `column`, and whether it's above it.
    fn marker(&self, column: usize) -> Option<(i64, bool)> {
        let dragged = self.dragged()?;
        if self.hover_column != Some(column) {
            return None;
        }
        let tickets = self.column(column);
        let mut shown = self
            .shown(column)
            .into_iter()
            .map(|i| tickets[i].id)
            .filter(|&id| id != dragged);
        match self.hover {
            Some(Target::Card(id, _)) if id == dragged => None,
            Some(Target::Card(id, above)) => Some((id, above)),
            Some(Target::Top(_)) => shown.next().map(|id| (id, true)),
            None => shown.next_back().map(|id| (id, false)),
        }
    }

    fn hide_search(&mut self) {
        self.search.clear();
        self.search_visible = false;
    }

    /// The card next to the selected one in `direction`: above or below it in its column,
    /// or at the same height in the nearest column to the side with any cards shown.
    fn next_card(&self, direction: Direction) -> Option<(usize, i64)> {
        let id = self.selected?;
        let (column, index) = self.locate(id)?;
        let shown = self.shown(column);
        let row = shown.iter().position(|&i| i == index)?;
        let ticket_at = |column: usize, index: usize| self.column(column)[index].id;
        // The card at `row`, or the last one if the column is shorter.
        let at_row = |column: usize| {
            let shown = self.shown(column);
            shown
                .get(row)
                .or(shown.last())
                .map(|&i| (column, ticket_at(column, i)))
        };
        match direction {
            Direction::Up => row
                .checked_sub(1)
                .map(|r| (column, ticket_at(column, shown[r]))),
            Direction::Down => shown.get(row + 1).map(|&i| (column, ticket_at(column, i))),
            Direction::Left => (0..column).rev().find_map(at_row),
            Direction::Right => (column + 1..Status::ALL.len()).find_map(at_row),
        }
    }

    /// The first card shown, in the leftmost column with any.
    fn first_card(&self) -> Option<(usize, i64)> {
        (0..Status::ALL.len()).find_map(|column| {
            let index = *self.shown(column).first()?;
            Some((column, self.column(column)[index].id))
        })
    }

    /// Where moving the ticket `id` one place in `direction` takes it: past the card shown
    /// above or below it, or into the next column to the side at the same height.
    fn move_target(&self, id: i64, direction: Direction) -> Option<(Status, usize)> {
        let (column, index) = self.locate(id)?;
        // Indexes among all of a column's tickets, as the search may hide some of them.
        let shown = self.shown(column);
        let row = shown.iter().position(|&i| i == index).unwrap_or(0);
        // Indexes count the column's tickets without the moved one, as `move_ticket` does.
        let (column, index) = match direction {
            Direction::Up => row.checked_sub(1).map(|r| (column, shown[r])),
            Direction::Down => shown.get(row + 1).map(|&i| (column, i)),
            Direction::Left => column.checked_sub(1).map(|c| (c, self.side_index(c, row))),
            Direction::Right => (column + 1 < Status::ALL.len())
                .then(|| (column + 1, self.side_index(column + 1, row))),
        }?;
        Some((Status::ALL[column], index))
    }

    /// Where a ticket moved sideways into the column at `column` goes, to sit at `row` among
    /// its shown cards: before the card now there, or after the last one shown.
    fn side_index(&self, column: usize, row: usize) -> usize {
        let shown = self.shown(column);
        match shown.get(row) {
            Some(&i) => i,
            None => shown.last().map_or(self.column(column).len(), |i| i + 1),
        }
    }

    /// Scrolls the board and the card's column so the card `id` shows. For the first or
    /// last column, scrolls the board to its start or end, so the board's edge shows too.
    fn scroll_to_card(
        &self,
        id: i64,
        window_height: f32,
        window_width: f32,
    ) -> Task<super::Message> {
        let Some((column, index)) = self.locate(id) else {
            return Task::none();
        };
        let mut tasks = Vec::new();

        let last = Status::ALL.len() - 1;
        if column == 0 || column == last {
            let x = if column == 0 { 0.0 } else { 1.0 };
            tasks.push(operation::snap_to(
                BOARD_SCROLLER,
                RelativeOffset {
                    x: Some(x),
                    y: None,
                },
            ));
        } else {
            #[expect(clippy::cast_precision_loss, reason = "one of the few columns")]
            let left = BOARD_PADDING + column as f32 * (COLUMN_WIDTH + COLUMN_SPACING);
            let right = left + COLUMN_WIDTH;
            let Scroll { offset, size } = self.horizontal_scroll;
            let width = size.unwrap_or(window_width);
            let x = if left - BOARD_PADDING < offset {
                Some(left - BOARD_PADDING)
            } else if right + BOARD_PADDING > offset + width {
                Some(right + BOARD_PADDING - width)
            } else {
                None
            };
            if x.is_some() {
                tasks.push(operation::scroll_to(
                    BOARD_SCROLLER,
                    AbsoluteOffset { x, y: None },
                ));
            }
        }

        // The card's place in its column, if the cards above it have been laid out.
        let tickets = self.column(column);
        let mut top = CARDS_TOP + MARKER_SLOT;
        let mut height = None;
        for i in self.shown(column) {
            let Some(&card_height) = self.card_heights.get(&tickets[i].id) else {
                break;
            };
            if i == index {
                height = Some(card_height);
                break;
            }
            top += card_height + 2.0 * MARKER_SLOT;
        }
        if let Some(height) = height {
            let Scroll { offset, size } = self.column_scroll[column];
            let visible = size.unwrap_or(window_height - COLUMN_CHROME);
            let margin = 2.0 * MARKER_SLOT;
            let y = if top - margin < offset {
                Some((top - margin).max(0.0))
            } else if top + height + margin > offset + visible {
                Some(top + height + margin - visible)
            } else {
                None
            };
            if y.is_some() {
                tasks.push(operation::scroll_to(
                    column_scroller(column),
                    AbsoluteOffset { x: None, y },
                ));
            }
        }
        Task::batch(tasks)
    }

    pub fn view(&self) -> Element<'_, super::Message> {
        let archived = button("Archived Tickets")
            .padding([6, 12])
            .style(style::flat)
            .on_press(Message::ShowArchived.into());
        let deleted = button("Deleted Tickets")
            .padding([6, 12])
            .style(style::flat_destructive)
            .on_press(Message::ShowDeleted.into());
        let header = page_header_bar(
            back_button("Back to Projects"),
            text(&self.project.name).font(style::BOLD),
            row![archived, deleted].spacing(4),
        );

        let columns = row((0..Status::ALL.len()).map(|i| self.column_view(i)))
            .spacing(COLUMN_SPACING)
            .padding(Padding {
                top: 6.0,
                right: BOARD_PADDING,
                bottom: BOARD_PADDING,
                left: BOARD_PADDING,
            })
            .height(Fill);
        // Also speeds up the columns' scrollables, which are inside it.
        let board = scroll::fast(
            scrollable(columns)
                .id(BOARD_SCROLLER)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::new(),
                ))
                .on_scroll(|viewport| {
                    Message::BoardScrolled(Scroll {
                        offset: viewport.absolute_offset().x,
                        size: Some(viewport.bounds().width),
                    })
                    .into()
                })
                .width(Fill)
                .height(Fill),
        );

        let mut page = column![header];
        if self.search_visible {
            page = page.push(
                container(
                    text_input("Search tickets", &self.search)
                        .id(SEARCH_INPUT)
                        .padding([8, 12])
                        .style(style::input)
                        .on_input(|search| Message::SearchChanged(search).into()),
                )
                .padding([6, 12]),
            );
        }
        page.push(board).into()
    }

    fn column_view(&self, index: usize) -> Element<'_, super::Message> {
        let status = Status::ALL[index];
        let tickets = self.column(index);
        let shown = self.shown(index);
        let count = if self.query().is_some() {
            format!("{}/{}", shown.len(), tickets.len())
        } else {
            tickets.len().to_string()
        };
        let tracking = self.is_pressed();

        // A text "+" rather than an icon, so the button shows regardless of icon theme.
        let add = tooltip(
            button(text("+").size(22).line_height(1.0).center())
                .width(32)
                .height(32)
                .padding(0)
                .style(style::flat)
                .on_press(Message::New(status).into()),
            container(
                text(format!("Add a ticket to {}", status.label())).size(style::CAPTION_SIZE),
            )
            .padding([4, 8])
            .style(style::toast),
            tooltip::Position::Bottom,
        );
        let header = row![
            text(status.label()).font(style::BOLD),
            text(count).size(style::CAPTION_SIZE).style(style::dim_text),
            space::horizontal(),
            add,
        ]
        .spacing(8)
        .align_y(iced::Center)
        .padding(Padding {
            top: 8.0,
            right: 8.0,
            bottom: 6.0,
            left: 14.0,
        });
        let mut header = mouse_area(header);
        if tracking {
            header = header
                .on_enter(Message::Hovered(Target::Top(index)).into())
                .on_exit(Message::Unhovered(Target::Top(index)).into());
        }

        let drop_marker = self.marker(index);
        let cards = column(shown.iter().map(|&i| {
            let ticket = tickets[i];
            let marked = drop_marker
                .filter(|&(id, _)| id == ticket.id)
                .map(|(_, above)| above);
            self.card_view(ticket, marked, tracking)
        }))
        .padding(Padding {
            top: CARDS_TOP,
            right: COLUMN_PADDING,
            bottom: 12.0,
            left: COLUMN_PADDING,
        });
        let cards = scrollable(cards)
            .id(column_scroller(index))
            .on_scroll(move |viewport| {
                Message::ColumnScrolled(
                    index,
                    Scroll {
                        offset: viewport.absolute_offset().y,
                        size: Some(viewport.bounds().height),
                    },
                )
                .into()
            })
            .height(Fill);

        let drop_target = self.dragged().is_some() && self.hover_column == Some(index);
        let column = container(column![header, cards])
            .width(COLUMN_WIDTH)
            .height(Fill)
            .style(move |theme| style::board_column(theme, drop_target));
        let mut column = mouse_area(column);
        if tracking {
            column = column
                .on_enter(Message::ColumnEntered(index).into())
                .on_exit(Message::ColumnExited(index).into());
        }
        column.into()
    }

    /// A ticket's card. `marked` puts the drop marker above (`true`) or below it.
    fn card_view(
        &self,
        ticket: &Ticket,
        marked: Option<bool>,
        tracking: bool,
    ) -> Element<'_, super::Message> {
        let id = ticket.id;
        let dragged = self.dragged() == Some(id);
        let selected = self.selected == Some(id);
        let menu_open = self.menu.is_some_and(|(menu, _)| menu == id);
        let slot = |shown: bool| {
            let slot = container(space().width(Fill).height(MARKER_SLOT - 1.0));
            if shown {
                slot.style(style::drop_marker)
            } else {
                slot
            }
        };
        let card = container(
            text(truncate(&ticket.title, CARD_TITLE_MAX_CHARS))
                .size(16)
                .width(Fill),
        )
        .padding([17, 16])
        .width(Fill)
        .style(move |theme| {
            if dragged {
                style::dragged_card(theme)
            } else {
                style::card(theme, menu_open, selected)
            }
        });
        let card = sensor(card)
            .key(id)
            .anticipate(100_000)
            .on_show(move |size| Message::CardSized(id, size.height).into())
            .on_resize(move |size| Message::CardSized(id, size.height).into());
        let visual = column![
            slot(marked == Some(true)),
            space().height(1),
            card,
            space().height(1),
            slot(marked == Some(false)),
        ];

        let interaction = if self.dragged().is_some() {
            mouse::Interaction::Grabbing
        } else {
            mouse::Interaction::Pointer
        };
        let half = |above: bool| {
            let target = Target::Card(id, above);
            let mut half = mouse_area(space().width(Fill).height(Fill))
                .interaction(interaction)
                .on_press(Message::Pressed(id).into());
            if tracking {
                half = half
                    .on_enter(Message::Hovered(target).into())
                    .on_exit(Message::Unhovered(target).into());
            }
            half
        };
        context_area(
            stack![visual, column![half(true), half(false)]],
            move |position| Message::MenuOpened(id, position).into(),
        )
        .into()
    }

    /// The open card menu, fitted into a window of size `window`.
    pub fn menu_view(&self, window: Size) -> Option<Element<'_, super::Message>> {
        let (id, position) = self.menu?;
        let ticket = self.tickets.iter().find(|t| t.id == id)?;
        let mut menu = Menu::new()
            .item("Open", Message::Open(id).into())
            .separator();
        for status in Status::ALL.into_iter().filter(|&s| s != ticket.status) {
            menu = menu.item(
                format!("Move to {}", status.label()),
                Message::MoveTo(id, status).into(),
            );
        }
        Some(
            menu.separator()
                .destructive("Delete…", Message::AskDelete(id).into())
                .view(position, window, Message::MenuClosed.into()),
        )
    }

    /// The card being dragged, under the pointer.
    pub fn dragged_view(&self) -> Option<Element<'_, super::Message>> {
        let Pointer::Dragging { id, position } = self.pointer else {
            return None;
        };
        let ticket = self.tickets.iter().find(|t| t.id == id)?;
        let card = container(text(truncate(&ticket.title, CARD_TITLE_MAX_CHARS)).size(16))
            .padding([17, 16])
            .width(CARD_WIDTH)
            .style(style::floating_card);
        Some(
            pin(card)
                .position(Point::new(position.x - CARD_WIDTH / 2.0, position.y - 24.0))
                .into(),
        )
    }
}

impl App {
    fn board_mut(&mut self) -> Option<&mut Board> {
        self.board.as_mut()
    }

    /// Reloads the open board's tickets.
    pub(super) fn refresh_board(&mut self) {
        let Some(board) = &mut self.board else {
            return;
        };
        for error in board.refresh(&mut self.store) {
            self.toast(error);
        }
    }

    pub(super) fn board_view(&self) -> Element<'_, super::Message> {
        match &self.board {
            Some(board) => board.view(),
            None => space().into(),
        }
    }

    pub(super) fn update_board(&mut self, message: Message) -> Task<super::Message> {
        let Some(board) = self.board_mut() else {
            return Task::none();
        };
        match message {
            Message::New(status) => return self.new_ticket(status),
            Message::ShowArchived => self.show_archived_tickets(),
            Message::ShowDeleted => self.show_deleted_tickets(),
            Message::SearchChanged(search) => board.search = search,
            Message::Pressed(id) => {
                board.pointer = Pointer::Pressed { id, origin: None };
                board.selected = Some(id);
            }
            Message::Hovered(target) => board.hover = Some(target),
            Message::Unhovered(target) => {
                if board.hover == Some(target) {
                    board.hover = None;
                }
            }
            Message::ColumnEntered(column) => board.hover_column = Some(column),
            Message::ColumnExited(column) => {
                if board.hover_column == Some(column) {
                    board.hover_column = None;
                }
            }
            Message::CardSized(id, height) => {
                board.card_heights.insert(id, height);
            }
            Message::ColumnScrolled(column, scroll) => board.column_scroll[column] = scroll,
            Message::BoardScrolled(scroll) => board.horizontal_scroll = scroll,
            Message::MenuOpened(id, position) => {
                // Not in the middle of dragging a card.
                if !board.is_pressed() {
                    board.menu = Some((id, position));
                    board.selected = Some(id);
                }
            }
            Message::MenuClosed => board.menu = None,
            Message::Open(id) => {
                board.menu = None;
                return self.open_ticket(id);
            }
            Message::MoveTo(id, status) => {
                board.menu = None;
                return self.move_ticket_to(id, status);
            }
            Message::AskDelete(id) => {
                board.menu = None;
                self.ask_delete_ticket_on_board(id);
            }
        }
        Task::none()
    }

    pub(super) fn board_key_pressed(&mut self, input: &KeyInput) -> Task<super::Message> {
        let size = self.window_size;
        let Some(board) = self.board_mut() else {
            return Task::none();
        };
        // An open menu takes every key, and Escape closes it.
        if board.menu.is_some() {
            if input.is_named(key::Named::Escape) {
                board.menu = None;
            }
            return Task::none();
        }
        if input.is_command() && input.is_char('f') || !input.captured && input.types("/") {
            board.search_visible = true;
            return operation::focus(SEARCH_INPUT);
        }
        // Also when the search field took it, as Escape there ends the search.
        if input.is_named(key::Named::Escape) {
            if board.search_visible {
                board.hide_search();
            }
            return Task::none();
        }
        if input.captured {
            return Task::none();
        }
        let selected = board.selected;
        if input.is_activate() {
            if let Some(id) = selected {
                return self.open_ticket(id);
            }
        } else if input.is_command() && input.is_char('n') {
            let column = selected.and_then(|id| board.locate(id));
            if let Some((column, _)) = column {
                return self.new_ticket(Status::ALL[column]);
            }
        } else if let Some(direction) = input.direction() {
            if input.is_command() {
                // Stopped even at the board's edges, so the selection stays on the card.
                if let Some(id) = selected {
                    return self.move_ticket_by_key(id, direction);
                }
            } else if input.is_plain() {
                let next = if selected.is_some() {
                    board.next_card(direction)
                } else {
                    board.first_card()
                };
                if let Some((_, id)) = next {
                    board.selected = Some(id);
                    return board.scroll_to_card(id, size.height, size.width);
                }
            }
        }
        Task::none()
    }

    fn move_ticket_by_key(&mut self, id: i64, direction: Direction) -> Task<super::Message> {
        let Some((status, index)) = self
            .board
            .as_ref()
            .and_then(|b| b.move_target(id, direction))
        else {
            return Task::none();
        };
        self.move_ticket(id, status, index);
        let size = self.window_size;
        match &self.board {
            Some(board) => board.scroll_to_card(id, size.height, size.width),
            None => Task::none(),
        }
    }

    /// Moves the ticket `id` to the top of the `status` column, from its menu.
    fn move_ticket_to(&mut self, id: i64, status: Status) -> Task<super::Message> {
        self.move_ticket(id, status, 0);
        let size = self.window_size;
        match &self.board {
            Some(board) => board.scroll_to_card(id, size.height, size.width),
            None => Task::none(),
        }
    }

    pub(super) fn move_ticket(&mut self, id: i64, status: Status, index: usize) {
        if let Err(e) = self.store.move_ticket(id, status, index) {
            self.toast(format!("Could not move ticket: {e}"));
        }
        self.refresh_board();
    }

    pub(super) fn open_ticket(&mut self, id: i64) -> Task<super::Message> {
        match self.store.get(id) {
            Ok(ticket) => {
                if let Some(board) = self.board_mut() {
                    board.selected = Some(id);
                }
                self.dialog = Some(Dialog::Ticket(TicketDialog::existing(ticket)));
            }
            Err(e) => {
                self.toast(e.to_string());
                self.refresh_board();
            }
        }
        Task::none()
    }

    fn new_ticket(&mut self, status: Status) -> Task<super::Message> {
        let (dialog, task) = TicketDialog::new_ticket(status);
        self.dialog = Some(Dialog::Ticket(dialog));
        task
    }

    /// Creates a ticket at the top of the `status` column, and scrolls the column there.
    pub(super) fn create_ticket(
        &mut self,
        status: Status,
        title: &str,
        details: &str,
    ) -> Result<(Ticket, Task<super::Message>), String> {
        let project = self
            .board
            .as_ref()
            .map(|b| b.project.id)
            .ok_or("No board is open")?;
        let ticket = self
            .store
            .create_ticket(project, status, title, details)
            .map_err(|e| e.to_string())?;
        self.refresh_board();
        let column = Status::ALL.iter().position(|&s| s == status).unwrap_or(0);
        let scroll = operation::snap_to(
            column_scroller(column),
            RelativeOffset {
                x: None,
                y: Some(0.0),
            },
        );
        Ok((ticket, scroll))
    }

    pub(super) fn update_ticket(
        &mut self,
        id: i64,
        title: &str,
        details: &str,
    ) -> Result<Ticket, String> {
        let result = self
            .store
            .update_ticket(id, title, details)
            .map_err(|e| e.to_string());
        self.refresh_board();
        result
    }

    pub(super) fn delete_ticket(&mut self, id: i64) -> Result<(), String> {
        let result = self.store.delete_ticket(id).map_err(|e| e.to_string());
        self.refresh_board();
        result
    }

    fn ask_delete_ticket_on_board(&mut self, id: i64) {
        let Some(ticket) = self
            .board
            .as_ref()
            .and_then(|b| b.tickets.iter().find(|t| t.id == id))
        else {
            return;
        };
        self.ask(
            "Delete ticket?",
            format!("“{}” will be removed from the board.", ticket.title),
            "Delete",
            AlertAction::DeleteTicket(id),
        );
    }

    fn show_archived_tickets(&mut self) {
        self.screen = Screen::ArchivedTickets;
        self.reload_trash();
    }

    fn show_deleted_tickets(&mut self) {
        self.screen = Screen::DeletedTickets;
        self.reload_trash();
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
    use super::{Board, Direction, Status, Target, truncate};
    use crate::model::{Project, Ticket};

    fn ticket(id: i64, status: Status, title: &str) -> Ticket {
        let now = chrono::Utc::now();
        Ticket {
            id,
            title: title.into(),
            details: String::new(),
            status,
            created_at: now,
            updated_at: now,
            completed_at: None,
            archived_at: None,
        }
    }

    /// A board with tickets 1–3 in Backlog and 4 in Ready.
    fn board() -> Board {
        let mut board = Board::new(Project {
            id: 1,
            name: "P".into(),
        });
        board.tickets = vec![
            ticket(1, Status::Backlog, "one"),
            ticket(2, Status::Backlog, "two"),
            ticket(3, Status::Backlog, "three"),
            ticket(4, Status::Ready, "four"),
        ];
        board
    }

    #[test]
    fn search_is_case_insensitive_substring_of_title_or_details() {
        let mut ticket = ticket(1, Status::Backlog, "Set up CI Pipeline");
        ticket.details = "Run `clippy` on every push".into();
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

    #[test]
    fn arrows_move_between_shown_cards() {
        let mut board = board();
        board.selected = Some(3);
        assert_eq!(board.next_card(Direction::Up), Some((0, 2)));
        assert_eq!(board.next_card(Direction::Down), None);
        assert_eq!(
            board.next_card(Direction::Right),
            Some((1, 4)),
            "the last card is closest"
        );
        board.search = "o".into();
        board.selected = Some(2);
        assert_eq!(board.next_card(Direction::Down), None, "three is hidden");
        assert_eq!(board.next_card(Direction::Right), Some((1, 4)));
    }

    #[test]
    fn keys_move_tickets_past_shown_cards() {
        let mut board = board();
        assert_eq!(
            board.move_target(1, Direction::Down),
            Some((Status::Backlog, 1))
        );
        assert_eq!(board.move_target(1, Direction::Up), None);
        assert_eq!(
            board.move_target(2, Direction::Right),
            Some((Status::Ready, 1))
        );
        board.search = "t".into();
        assert_eq!(
            board.move_target(2, Direction::Down),
            Some((Status::Backlog, 2))
        );
    }

    #[test]
    fn drops_land_by_the_card_under_the_pointer() {
        let board = board();
        assert_eq!(board.drop_index(0, 1, Some(Target::Card(3, true))), 1);
        assert_eq!(board.drop_index(0, 1, Some(Target::Card(3, false))), 2);
        assert_eq!(
            board.drop_index(0, 2, Some(Target::Card(2, true))),
            1,
            "stays put"
        );
        assert_eq!(board.drop_index(1, 1, Some(Target::Top(1))), 0);
        assert_eq!(
            board.drop_index(1, 1, None),
            1,
            "empty space below the cards"
        );
    }
}
