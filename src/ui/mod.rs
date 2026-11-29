//! Terminal interface: a stack of screens per section, with dialogs shown over them.

mod board;
mod dialog;
mod note_editor;
mod notes;
mod projects;
mod ticket;
mod widgets;

use std::io;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::db::Store;
use dialog::MenuItem;
use widgets::{ACCENT, DESTRUCTIVE, DIM, is_ctrl, is_plain};

/// How long a message stays in the footer.
const TOAST_DURATION: Duration = Duration::from_secs(4);
/// How often the screen is redrawn without input, so messages expire and autosave runs.
const TICK: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Projects,
    Notes,
}

impl Section {
    const ALL: [Section; 2] = [Section::Projects, Section::Notes];

    fn label(self) -> &'static str {
        match self {
            Section::Projects => "Projects",
            Section::Notes => "Notes",
        }
    }

    fn root(self, ctx: &mut Ctx) -> Box<dyn View> {
        match self {
            Section::Projects => Box::new(projects::ProjectsScreen::new(ctx)),
            Section::Notes => Box::new(notes::NotesScreen::new(ctx)),
        }
    }
}

/// What screens and dialogs act on.
pub struct Ctx<'a> {
    pub store: &'a mut Store,
    /// Set by anything that changes the database, so the open screens reload.
    pub changed: bool,
    pub toast: Option<(String, Instant)>,
}

impl Ctx<'_> {
    pub fn toast(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), Instant::now()));
    }

    /// Reports the outcome of a change to the database: `done` on success, or the error.
    pub fn report<T>(
        &mut self,
        result: crate::db::Result<T>,
        done: &str,
        failed: &str,
    ) -> Option<T> {
        self.changed = true;
        match result {
            Ok(value) => {
                if !done.is_empty() {
                    self.toast(done);
                }
                Some(value)
            }
            Err(e) => {
                self.toast(format!("{failed}: {e}"));
                None
            }
        }
    }
}

/// A change confirmed in a dialog, handed to whatever is below the dialog to carry out.
#[derive(Clone, Copy)]
pub enum Command {
    DeleteProject(i64),
    PurgeProject(i64),
    DeleteTicket(i64),
    PurgeTicket(i64),
    DeleteNote(i64),
    PurgeNote(i64),
    /// Drop unsaved edits in the ticket dialog.
    Discard,
}

impl Command {
    /// Carries out the change, returning whether it succeeded.
    pub fn run(self, ctx: &mut Ctx) -> bool {
        let result = match self {
            Command::DeleteProject(id) => ctx.store.delete_project(id),
            Command::PurgeProject(id) => ctx.store.purge_project(id),
            Command::DeleteTicket(id) => ctx.store.delete_ticket(id),
            Command::PurgeTicket(id) => ctx.store.purge_ticket(id),
            Command::DeleteNote(id) => ctx.store.delete_note(id),
            Command::PurgeNote(id) => ctx.store.purge_note(id),
            Command::Discard => return true,
        };
        let (done, failed) = match self {
            Command::DeleteProject(_) => ("Project deleted", "Could not delete project"),
            Command::PurgeProject(_) => ("Project deleted permanently", "Could not delete project"),
            Command::DeleteTicket(_) => ("Ticket deleted", "Could not delete ticket"),
            Command::PurgeTicket(_) => ("Ticket deleted permanently", "Could not delete ticket"),
            Command::DeleteNote(_) => ("Note deleted", "Could not delete note"),
            Command::PurgeNote(_) => ("Note deleted permanently", "Could not delete note"),
            Command::Discard => unreachable!(),
        };
        ctx.report(result, done, failed).is_some()
    }
}

/// What a dialog hands back to what is below it as it closes.
pub enum Reply {
    Confirmed(Command),
    Menu(MenuItem),
}

/// What a screen asks of the app after a key.
pub enum Action {
    None,
    Push(Box<dyn View>),
    Pop,
    Open(Box<dyn Dialog>),
}

/// What a dialog asks of the app after a key.
pub enum DialogAction {
    Keep,
    Close,
    /// Shows another dialog on top.
    Open(Box<dyn Dialog>),
    /// Closes, handing the reply to what is below.
    Reply(Reply),
}

/// A full-window screen.
pub trait View {
    /// Shown in the middle of the header.
    fn title(&self) -> String;
    /// Keys to show in the footer, as (key, what it does).
    fn hints(&self) -> Vec<(&'static str, &'static str)>;
    fn render(&mut self, frame: &mut Frame, area: Rect);
    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action;
    fn paste(&mut self, _text: &str) {}
    /// Whether keys go to a text field, so that plain keys like `q` aren't shortcuts.
    fn typing(&self) -> bool {
        false
    }
    fn reply(&mut self, reply: Reply, ctx: &mut Ctx) -> Action {
        if let Reply::Confirmed(command) = reply {
            command.run(ctx);
        }
        Action::None
    }
    /// Reloads from the database, after something changed it.
    fn refresh(&mut self, _ctx: &mut Ctx) {}
    /// Called on every turn of the event loop.
    fn tick(&mut self, _ctx: &mut Ctx) {}
    /// Called as the screen is closed, or the app quits.
    fn leave(&mut self, _ctx: &mut Ctx) {}
}

/// A box shown over the screens, which takes all keys until it closes.
pub trait Dialog {
    fn render(&mut self, frame: &mut Frame, area: Rect);
    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> DialogAction;
    fn paste(&mut self, _text: &str) {}
    fn reply(&mut self, _reply: Reply, _ctx: &mut Ctx) -> DialogAction {
        DialogAction::Keep
    }
}

struct App {
    store: Store,
    toast: Option<(String, Instant)>,
    ui: Ui,
}

/// Everything shown, apart from the store it shows.
struct Ui {
    section: Section,
    /// The section's root screen, then the screens opened on top of it.
    screens: Vec<Box<dyn View>>,
    dialogs: Vec<Box<dyn Dialog>>,
    quit: bool,
}

pub fn run(store: Store) -> io::Result<()> {
    let mut terminal = ratatui::init();
    execute!(io::stdout(), EnableBracketedPaste)?;
    let result = App::new(store).run(&mut terminal);
    let _ = execute!(io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    result
}

impl App {
    fn new(store: Store) -> Self {
        let mut app = Self {
            store,
            toast: None,
            ui: Ui {
                section: Section::Projects,
                screens: Vec::new(),
                dialogs: Vec::new(),
                quit: false,
            },
        };
        app.with_ctx(|ui, ctx| ui.screens.push(Section::Projects.root(ctx)));
        app
    }

    fn run(mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        while !self.ui.quit {
            if self
                .toast
                .as_ref()
                .is_some_and(|(_, at)| at.elapsed() > TOAST_DURATION)
            {
                self.toast = None;
            }
            terminal.draw(|frame| {
                self.ui
                    .render(frame, self.toast.as_ref().map(|(m, _)| m.as_str()))
            })?;
            if event::poll(TICK)? {
                match event::read()? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        self.with_ctx(|ui, ctx| ui.key(key, ctx));
                    }
                    Event::Paste(text) => self.ui.paste(&text),
                    _ => {}
                }
            }
            self.with_ctx(|ui, ctx| {
                if let Some(top) = ui.screens.last_mut() {
                    top.tick(ctx);
                }
            });
        }
        self.with_ctx(|ui, ctx| {
            while let Some(mut screen) = ui.screens.pop() {
                screen.leave(ctx);
            }
        });
        Ok(())
    }

    /// Runs `f` with a context, then reloads every screen if it changed the database.
    fn with_ctx<T>(&mut self, f: impl FnOnce(&mut Ui, &mut Ctx) -> T) -> T {
        let mut ctx = Ctx {
            store: &mut self.store,
            changed: false,
            toast: self.toast.take(),
        };
        let value = f(&mut self.ui, &mut ctx);
        if ctx.changed {
            ctx.changed = false;
            for screen in &mut self.ui.screens {
                screen.refresh(&mut ctx);
            }
        }
        self.toast = ctx.toast;
        value
    }
}

impl Ui {
    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) {
        if is_ctrl(&key, 'c') || is_ctrl(&key, 'q') {
            self.quit = true;
            return;
        }
        if let Some(dialog) = self.dialogs.last_mut() {
            let action = dialog.key(key, ctx);
            self.dialog_action(action, ctx);
            return;
        }
        let typing = self.screens.last().is_some_and(|s| s.typing());
        if !typing && is_plain(&key) {
            match key.code {
                KeyCode::Char('q') => {
                    self.quit = true;
                    return;
                }
                KeyCode::Tab => {
                    let next = match self.section {
                        Section::Projects => Section::Notes,
                        Section::Notes => Section::Projects,
                    };
                    self.switch_section(next, ctx);
                    return;
                }
                _ => {}
            }
        }
        let action = self.screens.last_mut().unwrap().key(key, ctx);
        self.action(action, ctx);
    }

    fn paste(&mut self, text: &str) {
        let text = widgets::clean_paste(text);
        match self.dialogs.last_mut() {
            Some(dialog) => dialog.paste(&text),
            None => {
                if let Some(screen) = self.screens.last_mut() {
                    screen.paste(&text);
                }
            }
        }
    }

    fn action(&mut self, action: Action, ctx: &mut Ctx) {
        match action {
            Action::None => {}
            Action::Push(screen) => self.screens.push(screen),
            Action::Pop => {
                if self.screens.len() > 1
                    && let Some(mut screen) = self.screens.pop()
                {
                    screen.leave(ctx);
                    // What it changed isn't always flagged, such as an autosaved note.
                    ctx.changed = true;
                }
            }
            Action::Open(dialog) => self.dialogs.push(dialog),
        }
    }

    fn dialog_action(&mut self, action: DialogAction, ctx: &mut Ctx) {
        match action {
            DialogAction::Keep => {}
            DialogAction::Close => {
                self.dialogs.pop();
            }
            DialogAction::Open(dialog) => self.dialogs.push(dialog),
            DialogAction::Reply(reply) => {
                self.dialogs.pop();
                match self.dialogs.last_mut() {
                    Some(dialog) => {
                        let action = dialog.reply(reply, ctx);
                        self.dialog_action(action, ctx);
                    }
                    None => {
                        let action = self.screens.last_mut().unwrap().reply(reply, ctx);
                        self.action(action, ctx);
                    }
                }
            }
        }
    }

    /// Shows the root screen of `section`, closing the screens open in the current one.
    fn switch_section(&mut self, section: Section, ctx: &mut Ctx) {
        while let Some(mut screen) = self.screens.pop() {
            screen.leave(ctx);
        }
        self.section = section;
        self.screens.push(section.root(ctx));
    }

    fn render(&mut self, frame: &mut Frame, toast: Option<&str>) {
        let [header, content, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let screen = self.screens.last_mut().unwrap();
        let title = screen.title();
        let hints = screen.hints();
        screen.render(frame, content);
        for dialog in &mut self.dialogs {
            dialog.render(frame, content);
        }
        self.render_header(frame, header, &title);
        render_footer(frame, footer, toast, &hints);
    }

    /// The section tabs on the left, like the section menu, and the screen's title.
    fn render_header(&self, frame: &mut Frame, area: Rect, title: &str) {
        frame.render_widget(Clear, area);
        let mut tabs = Vec::new();
        for section in Section::ALL {
            let style = if section == self.section {
                Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::new().fg(DIM)
            };
            tabs.push(Span::styled(format!(" {} ", section.label()), style));
        }
        let tabs = Line::from(tabs);
        let tabs_width = tabs.width() as u16;
        frame.render_widget(Paragraph::new(tabs), area);
        let title = widgets::truncate(
            title,
            area.width.saturating_sub(2 * tabs_width + 2) as usize,
        );
        frame.render_widget(Line::from(title.bold()).centered(), area);
        frame.render_widget(
            Line::from(vec!["Tab".fg(ACCENT), " section ".fg(DIM)]).right_aligned(),
            area,
        );
    }
}

fn render_footer(frame: &mut Frame, area: Rect, toast: Option<&str>, hints: &[(&str, &str)]) {
    if let Some(message) = toast {
        let error = message.starts_with("Could not") || message.contains("needs");
        let style = if error {
            Style::new().fg(Color::White).bg(DESTRUCTIVE)
        } else {
            Style::new().fg(Color::Black).bg(Color::Gray)
        };
        frame.render_widget(Span::styled(format!(" {message} "), style), area);
        return;
    }
    let mut spans = Vec::new();
    for (key, what) in hints.iter().chain(&[("q", "quit")]) {
        if !spans.is_empty() {
            spans.push(Span::styled(" · ", Style::new().fg(DIM)));
        }
        spans.push(Span::styled(*key, Style::new().fg(ACCENT)));
        spans.push(Span::styled(format!(" {what}"), Style::new().fg(DIM)));
    }
    frame.render_widget(Line::from(spans), widgets::inset(area, 1));
}
