//! Kanban board of one project's tickets, and the tables of its archived and deleted tickets.

use chrono::Utc;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Paragraph, Row, Table, TableState, Widget,
};

use super::dialog::{Menu, MenuItem};
use super::ticket::{TicketDialog, TicketMode};
use super::widgets::{
    ACCENT, CARD_WIDTH, DIM, Search, format_time, inset, is_plain, render_status_page,
    status_color, truncate, wrap_short,
};
use super::{Action, Ctx, Reply, View};
use crate::model::{Project, Status, Ticket};

/// Rows of a ticket card, with its border: up to two lines of title.
const CARD_HEIGHT: u16 = 4;

/// Draws a ticket card, its outline highlighted while `selected`.
fn render_ticket_card(buf: &mut Buffer, area: Rect, selected: bool, lines: Vec<Line>) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if selected { ACCENT } else { DIM }));
    let inner = block.inner(area);
    block.render(area, buf);
    Paragraph::new(lines).render(inset(inner, 1), buf);
}

struct Column {
    status: Status,
    tickets: Vec<Ticket>,
    /// Indexes into `tickets` of those the search shows.
    shown: Vec<usize>,
    /// First card shown.
    scroll: usize,
}

#[derive(Clone, Copy)]
enum Direction {
    Up,
    Down,
    Left,
    Right,
}

fn direction(code: KeyCode) -> Option<Direction> {
    match code {
        KeyCode::Up | KeyCode::Char('k' | 'K') => Some(Direction::Up),
        KeyCode::Down | KeyCode::Char('j' | 'J') => Some(Direction::Down),
        KeyCode::Left | KeyCode::Char('h' | 'H') => Some(Direction::Left),
        KeyCode::Right | KeyCode::Char('l' | 'L') => Some(Direction::Right),
        _ => None,
    }
}

pub struct Board {
    project: Project,
    columns: Vec<Column>,
    search: Search,
    /// The selected column, and row among its shown cards.
    column: usize,
    row: usize,
    /// First column shown, when they don't all fit.
    first_column: usize,
}

impl Board {
    pub fn new(project: Project, ctx: &mut Ctx) -> Self {
        let mut board = Self {
            project,
            columns: Status::ALL
                .into_iter()
                .map(|status| Column {
                    status,
                    tickets: Vec::new(),
                    shown: Vec::new(),
                    scroll: 0,
                })
                .collect(),
            search: Search::default(),
            column: 0,
            row: 0,
            first_column: 0,
        };
        board.refresh(ctx);
        board
    }

    fn selected(&self) -> Option<&Ticket> {
        let column = &self.columns[self.column];
        column.shown.get(self.row).map(|&i| &column.tickets[i])
    }

    /// Case-insensitive substring match, like `title ILIKE '%q%' OR details ILIKE '%q%'`.
    /// `query` is already lowercased.
    fn matches(ticket: &Ticket, query: &str) -> bool {
        ticket.title.to_lowercase().contains(query) || ticket.details.to_lowercase().contains(query)
    }

    /// Updates which tickets the search shows, keeping `selected` selected if it's shown.
    fn apply_filter(&mut self, selected: Option<i64>) {
        let query = self.search.query();
        for column in &mut self.columns {
            column.shown = (0..column.tickets.len())
                .filter(|&i| query.is_empty() || Self::matches(&column.tickets[i], &query))
                .collect();
        }
        match selected {
            Some(id) => self.select(id),
            None => self.clamp_row(),
        }
    }

    fn clamp_row(&mut self) {
        let len = self.columns[self.column].shown.len();
        self.row = self.row.min(len.saturating_sub(1));
    }

    /// Selects the ticket `id` if it's shown, or else keeps the selection's place.
    fn select(&mut self, id: i64) {
        let found = self.columns.iter().enumerate().find_map(|(c, column)| {
            let row = column
                .shown
                .iter()
                .position(|&i| column.tickets[i].id == id)?;
            Some((c, row))
        });
        if let Some((column, row)) = found {
            self.column = column;
            self.row = row;
        }
        self.clamp_row();
    }

    /// Moves the selection to the next card in `direction`: above or below in its column, or
    /// at the same height (or the last card, if shorter) in the column to the side.
    fn move_selection(&mut self, direction: Direction) {
        let len = self.columns[self.column].shown.len();
        match direction {
            Direction::Up => self.row = self.row.saturating_sub(1),
            Direction::Down => self.row = (self.row + 1).min(len.saturating_sub(1)),
            Direction::Left => self.column = self.column.saturating_sub(1),
            Direction::Right => self.column = (self.column + 1).min(self.columns.len() - 1),
        }
        self.clamp_row();
    }

    /// Moves the selected ticket one place in `direction`: past the card shown above or below
    /// it, or into the next column to the side at the same height.
    fn move_ticket(&mut self, direction: Direction, ctx: &mut Ctx) {
        let Some(id) = self.selected().map(|t| t.id) else {
            return;
        };
        let (column, row) = (self.column, self.row);
        // Positions among all of a column's tickets, as the search may hide some of them.
        let shown = &self.columns[column].shown;
        // Indexes count the column's tickets without the moved one, as `move_ticket` does.
        let target = match direction {
            Direction::Up => row.checked_sub(1).map(|r| (column, shown[r])),
            Direction::Down => shown.get(row + 1).map(|&i| (column, i)),
            Direction::Left => column.checked_sub(1).map(|c| (c, self.side_index(c, row))),
            Direction::Right => (column + 1 < self.columns.len())
                .then(|| (column + 1, self.side_index(column + 1, row))),
        };
        let Some((column, index)) = target else {
            return;
        };
        let status = self.columns[column].status;
        let result = ctx.store.move_ticket(id, status, index);
        if ctx.report(result, "", "Could not move ticket").is_some() {
            // The refresh that follows keeps the moved ticket selected.
            self.column = column;
            self.refresh(ctx);
            self.select(id);
        }
    }

    /// Where a ticket moved sideways into the column at `column` goes, to sit at `row` among
    /// its shown cards: before the card now there, or after the last one shown.
    fn side_index(&self, column: usize, row: usize) -> usize {
        let column = &self.columns[column];
        match column.shown.get(row) {
            Some(&i) => i,
            None => column.shown.last().map_or(column.tickets.len(), |&i| i + 1),
        }
    }

    fn open(&self, editing: bool) -> Action {
        match self.selected() {
            Some(ticket) => Action::Open(TicketDialog::existing(
                ticket.clone(),
                TicketMode::Board,
                editing,
            )),
            None => Action::None,
        }
    }

    fn menu(&mut self, item: MenuItem, ctx: &mut Ctx) -> Action {
        match item {
            MenuItem::Create => Action::Open(TicketDialog::create(
                self.project.id,
                self.columns[self.column].status,
            )),
            MenuItem::Find => {
                self.search.start();
                Action::None
            }
            MenuItem::Archived => Action::Push(Box::new(TicketList::new(
                self.project.clone(),
                TicketMode::Archived,
                ctx,
            ))),
            MenuItem::Deleted => Action::Push(Box::new(TicketList::new(
                self.project.clone(),
                TicketMode::Deleted,
                ctx,
            ))),
        }
    }

    fn render_column(&mut self, index: usize, area: Rect, buf: &mut Buffer) {
        let selected_column = index == self.column;
        let filtering = !self.search.query().is_empty();
        let column = &mut self.columns[index];
        let count = if filtering {
            format!(" {}/{} ", column.shown.len(), column.tickets.len())
        } else {
            format!(" {} ", column.tickets.len())
        };
        // A header with the status and count, over a rule marking the selected column.
        let block = Block::new()
            .borders(Borders::BOTTOM)
            .border_style(Style::new().fg(if selected_column { ACCENT } else { DIM }))
            .title(
                Line::from(format!(" {} ", column.status.label())).style(
                    Style::new()
                        .fg(status_color(column.status))
                        .add_modifier(Modifier::BOLD),
                ),
            )
            .title(Line::from(count.fg(DIM)).right_aligned());
        let header = Rect { height: 2, ..area };
        block.render(header, buf);
        let inner = Rect {
            y: area.y + 3,
            height: area.height.saturating_sub(4),
            ..area
        };

        let visible = (inner.height / CARD_HEIGHT).max(1) as usize;
        if selected_column {
            if self.row < column.scroll {
                column.scroll = self.row;
            } else if self.row >= column.scroll + visible {
                column.scroll = self.row + 1 - visible;
            }
        }
        column.scroll = column
            .scroll
            .min(column.shown.len().saturating_sub(visible));
        for (n, &i) in column
            .shown
            .iter()
            .enumerate()
            .skip(column.scroll)
            .take(visible)
        {
            let ticket = &column.tickets[i];
            let selected = selected_column && n == self.row;
            let card = Rect {
                y: inner.y + (n - column.scroll) as u16 * CARD_HEIGHT,
                height: CARD_HEIGHT,
                ..inner
            };
            let mut style = Style::new();
            if selected {
                style = style.add_modifier(Modifier::BOLD);
            }
            let lines = wrap_short(&ticket.title, card.width.saturating_sub(4) as usize, 2)
                .into_iter()
                .map(|row| Line::styled(row, style))
                .collect();
            render_ticket_card(buf, card, selected, lines);
        }
        if column.scroll > 0 {
            Line::from("▲".fg(DIM)).centered().render(
                Rect {
                    y: area.y + 2,
                    height: 1,
                    ..area
                },
                buf,
            );
        }
        if column.scroll + visible < column.shown.len() {
            Line::from("▼".fg(DIM)).centered().render(
                Rect {
                    y: area.bottom() - 1,
                    height: 1,
                    ..area
                },
                buf,
            );
        }
    }
}

impl View for Board {
    fn title(&self) -> String {
        self.project.name.clone()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.search.active {
            return vec![("⏎", "done"), ("Esc", "clear search")];
        }
        vec![
            ("⏎", "open"),
            ("⇧←↑↓→", "move ticket"),
            ("c", "create"),
            ("e", "edit"),
            ("Del", "delete"),
            ("f", "find"),
            ("/", "actions"),
            ("Esc", "back"),
        ]
    }

    fn typing(&self) -> bool {
        self.search.active
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let searching = self.search.active || !self.search.query().is_empty();
        let [search, board] = Layout::vertical([
            Constraint::Length(if searching { 3 } else { 1 }),
            Constraint::Fill(1),
        ])
        .areas(area);
        if searching {
            self.search
                .render(frame, inset(search, 1), "Search tickets", None);
        }

        let board = inset(board, 1);
        let fit =
            ((board.width + 1) / (CARD_WIDTH + 1)).clamp(1, self.columns.len() as u16) as usize;
        if self.column < self.first_column {
            self.first_column = self.column;
        } else if self.column >= self.first_column + fit {
            self.first_column = self.column + 1 - fit;
        }
        self.first_column = self.first_column.min(self.columns.len() - fit);
        let areas = Layout::horizontal(vec![Constraint::Length(CARD_WIDTH); fit])
            .spacing(1)
            .flex(Flex::Start)
            .split(board);
        for (n, area) in areas.iter().enumerate() {
            self.render_column(self.first_column + n, *area, frame.buffer_mut());
        }
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action {
        if self.search.active {
            let selected = self.selected().map(|t| t.id);
            self.search.key(&key);
            self.apply_filter(selected);
            return Action::None;
        }
        // Ctrl as well as Shift, as in the window version, for terminals that pass it on.
        let moving = key
            .modifiers
            .intersects(KeyModifiers::SHIFT | KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        if let Some(direction) = direction(key.code) {
            if moving {
                self.move_ticket(direction, ctx);
            } else if is_plain(&key) {
                self.move_selection(direction);
            }
            return Action::None;
        }
        if !is_plain(&key) {
            return Action::None;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.open(false),
            KeyCode::Char('e') => self.open(true),
            KeyCode::Char('c') => self.menu(MenuItem::Create, ctx),
            KeyCode::Char('f') => self.menu(MenuItem::Find, ctx),
            KeyCode::Delete => match self.selected() {
                Some(ticket) => Action::Open(super::ticket::confirm_delete(ticket)),
                None => Action::None,
            },
            KeyCode::Char('/') => Action::Open(Menu::new(&[
                (MenuItem::Create, "Create ticket"),
                (MenuItem::Find, "Find tickets"),
                (MenuItem::Archived, "Archived tickets"),
                (MenuItem::Deleted, "Deleted tickets"),
            ])),
            KeyCode::Home => {
                self.row = 0;
                Action::None
            }
            KeyCode::End => {
                self.row = self.columns[self.column].shown.len().saturating_sub(1);
                Action::None
            }
            KeyCode::Esc => {
                let selected = self.selected().map(|t| t.id);
                if self.search.clear() {
                    self.apply_filter(selected);
                    Action::None
                } else {
                    Action::Pop
                }
            }
            _ => Action::None,
        }
    }

    fn paste(&mut self, text: &str) {
        if self.search.active {
            let selected = self.selected().map(|t| t.id);
            self.search.paste(text);
            self.apply_filter(selected);
        }
    }

    fn reply(&mut self, reply: Reply, ctx: &mut Ctx) -> Action {
        match reply {
            Reply::Confirmed(command) => {
                command.run(ctx);
                Action::None
            }
            Reply::Menu(item) => self.menu(item, ctx),
        }
    }

    /// Reloads every column, first archiving tickets completed long enough ago.
    fn refresh(&mut self, ctx: &mut Ctx) {
        let selected = self.selected().map(|t| t.id);
        if let Err(e) = ctx.store.archive_completed(Utc::now()) {
            ctx.toast(format!("Could not archive completed tickets: {e}"));
        }
        let tickets = match ctx.store.list(self.project.id) {
            Ok(tickets) => tickets,
            Err(e) => {
                ctx.toast(format!("Could not load tickets: {e}"));
                return;
            }
        };
        for column in &mut self.columns {
            column.tickets = tickets
                .iter()
                .filter(|t| t.status == column.status)
                .cloned()
                .collect();
            // The old indexes don't fit the new list.
            column.shown.clear();
        }
        // The selection keeps its place when its ticket is gone.
        self.apply_filter(selected);
    }
}

/// Table of a project's archived or deleted tickets.
pub struct TicketList {
    project: Project,
    mode: TicketMode,
    tickets: Vec<Ticket>,
    table: TableState,
}

impl TicketList {
    pub fn new(project: Project, mode: TicketMode, ctx: &mut Ctx) -> Self {
        let mut this = Self {
            project,
            mode,
            tickets: Vec::new(),
            table: TableState::default().with_selected(Some(0)),
        };
        this.refresh(ctx);
        this
    }

    fn selected(&self) -> Option<&Ticket> {
        self.table.selected().and_then(|i| self.tickets.get(i))
    }
}

impl View for TicketList {
    fn title(&self) -> String {
        match self.mode {
            TicketMode::Archived => format!("{} · Archived Tickets", self.project.name),
            _ => format!("{} · Deleted Tickets", self.project.name),
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match self.mode {
            TicketMode::Archived => vec![
                ("⏎", "open"),
                ("r", "restore to board"),
                ("Del", "delete"),
                ("Esc", "back"),
            ],
            _ => vec![
                ("⏎", "open"),
                ("r", "restore"),
                ("Del", "delete permanently"),
                ("Esc", "back"),
            ],
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let area = inset(
            Rect {
                y: area.y + 1,
                height: area.height.saturating_sub(1),
                ..area
            },
            2,
        );
        if self.tickets.is_empty() {
            let (title, description) = match self.mode {
                TicketMode::Archived => (
                    "No Archived Tickets",
                    "Tickets are archived a week after they are completed.",
                ),
                _ => ("No Deleted Tickets", "Deleted tickets show up here."),
            };
            render_status_page(frame, area, title, description);
            return;
        }
        let last = match self.mode {
            TicketMode::Archived => "Completed",
            _ => "Status",
        };
        let title_width = area.width.saturating_sub(8 + 20 + 4) as usize;
        let rows = self.tickets.iter().map(|ticket| {
            let last = match self.mode {
                TicketMode::Archived => {
                    Cell::from(ticket.completed_at.map(format_time).unwrap_or_default())
                }
                _ => Cell::from(Line::from(ticket.status.label()).fg(status_color(ticket.status))),
            };
            Row::new(vec![
                Cell::from(format!("#{}", ticket.id).fg(DIM)),
                Cell::from(truncate(&ticket.title, title_width)),
                last,
            ])
        });
        let table = Table::new(
            rows,
            [
                Constraint::Length(8),
                Constraint::Fill(1),
                Constraint::Length(20),
            ],
        )
        .header(Row::new(["ID", "Title", last]).bold().bottom_margin(1))
        .column_spacing(2)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        frame.render_stateful_widget(table, area, &mut self.table);
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action {
        if !is_plain(&key) {
            return Action::None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => Action::Pop,
            KeyCode::Up | KeyCode::Char('k') => {
                self.table.select_previous();
                Action::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.table.select_next();
                Action::None
            }
            KeyCode::Enter => match self.selected() {
                Some(ticket) => {
                    Action::Open(TicketDialog::existing(ticket.clone(), self.mode, false))
                }
                None => Action::None,
            },
            KeyCode::Char('r') => {
                if let Some(ticket) = self.selected() {
                    super::ticket::restore(ticket.id, self.mode, ctx);
                }
                Action::None
            }
            KeyCode::Delete => match self.selected() {
                Some(ticket) => super::ticket::remove(ticket, self.mode, ctx),
                None => Action::None,
            },
            _ => Action::None,
        }
    }

    fn refresh(&mut self, ctx: &mut Ctx) {
        let result = match self.mode {
            // Archives tickets that are due first, so the list is up to date.
            TicketMode::Archived => ctx
                .store
                .archive_completed(Utc::now())
                .and_then(|_| ctx.store.list_archived_tickets(self.project.id)),
            _ => ctx.store.list_deleted_tickets(self.project.id),
        };
        match result {
            Ok(tickets) => self.tickets = tickets,
            Err(e) => ctx.toast(format!("Could not load tickets: {e}")),
        }
        let len = self.tickets.len();
        let selected = self
            .table
            .selected()
            .unwrap_or(0)
            .min(len.saturating_sub(1));
        self.table.select((len > 0).then_some(selected));
    }
}

#[cfg(test)]
mod tests {
    use super::Board;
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
}
