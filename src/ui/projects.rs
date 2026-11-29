//! Grid of project cards, and the list of deleted projects.

use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{List, ListItem, ListState};

use super::board::Board;
use super::dialog::{Confirm, Menu, MenuItem, ProjectDialog};
use super::widgets::{
    DIM, Grid, Search, format_time, inset, is_plain, render_card, render_status_page, wrap_short,
};
use super::{Action, Command, Ctx, Reply, View};
use crate::model::Project;

/// Rows of a project card, with its border.
const CARD_HEIGHT: u16 = 4;

pub struct ProjectsScreen {
    projects: Vec<Project>,
    /// Indexes into `projects` of those the search shows.
    shown: Vec<usize>,
    grid: Grid,
    search: Search,
}

impl ProjectsScreen {
    pub fn new(ctx: &mut Ctx) -> Self {
        let mut this = Self {
            projects: Vec::new(),
            shown: Vec::new(),
            grid: Grid::default(),
            search: Search::default(),
        };
        this.refresh(ctx);
        this
    }

    /// Updates which projects the search shows, keeping `selected` selected if it's shown.
    fn apply_filter(&mut self, selected: Option<i64>) {
        let query = self.search.query();
        self.shown = (0..self.projects.len())
            .filter(|&i| query.is_empty() || self.projects[i].name.to_lowercase().contains(&query))
            .collect();
        if let Some(index) =
            selected.and_then(|id| self.shown.iter().position(|&i| self.projects[i].id == id))
        {
            self.grid.selected = index;
        }
        self.grid.clamp(self.shown.len());
    }

    fn selected(&self) -> Option<&Project> {
        self.shown
            .get(self.grid.selected)
            .map(|&i| &self.projects[i])
    }

    fn confirm_delete(&self) -> Action {
        let Some(project) = self.selected() else {
            return Action::None;
        };
        Action::Open(Confirm::new(
            "Delete project?",
            format!("“{}” and all of its tickets will be removed.", project.name),
            "Delete",
            Command::DeleteProject(project.id),
        ))
    }

    fn menu(&mut self, item: MenuItem, ctx: &mut Ctx) -> Action {
        match item {
            MenuItem::Create => Action::Open(ProjectDialog::new(None)),
            MenuItem::Find => {
                self.search.start();
                Action::None
            }
            MenuItem::Deleted | MenuItem::Archived => {
                Action::Push(Box::new(DeletedProjects::new(ctx)))
            }
        }
    }
}

impl View for ProjectsScreen {
    fn title(&self) -> String {
        "Projects".into()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.search.active {
            return vec![("⏎", "done"), ("Esc", "clear search")];
        }
        vec![
            ("⏎", "open"),
            ("c", "create"),
            ("e", "edit"),
            ("Del", "delete"),
            ("f", "find"),
            ("/", "actions"),
        ]
    }

    fn typing(&self) -> bool {
        self.search.active
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let searching = self.search.active || !self.search.query().is_empty();
        let [search, content] = Layout::vertical([
            Constraint::Length(if searching { 3 } else { 0 }),
            Constraint::Fill(1),
        ])
        .areas(area);
        if searching {
            let count = format!("{}/{}", self.shown.len(), self.projects.len());
            self.search
                .render(frame, inset(search, 1), "Search projects", Some(count));
        }
        let content = Rect {
            y: content.y + 1,
            height: content.height.saturating_sub(1),
            ..content
        };
        if self.projects.is_empty() {
            render_status_page(
                frame,
                content,
                "No Projects",
                "Create a project to start tracking its tickets. Press c to create one.",
            );
            return;
        }
        if self.shown.is_empty() {
            render_status_page(
                frame,
                content,
                "No Results",
                "No projects match your search.",
            );
            return;
        }
        let (projects, shown) = (&self.projects, &self.shown);
        self.grid.render(
            frame.buffer_mut(),
            content,
            shown.len(),
            CARD_HEIGHT,
            |index, selected, area, buf| {
                let project = &projects[shown[index]];
                let mut style = Style::new().add_modifier(Modifier::BOLD);
                if selected {
                    style = style.fg(super::widgets::ACCENT);
                }
                let lines = wrap_short(&project.name, area.width.saturating_sub(4) as usize, 2)
                    .into_iter()
                    .map(|row| Line::styled(row, style))
                    .collect();
                render_card(buf, area, selected, lines);
            },
        );
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action {
        if self.search.active {
            let selected = self.selected().map(|p| p.id);
            self.search.key(&key);
            self.apply_filter(selected);
            return Action::None;
        }
        if self.grid.key(&key, self.shown.len()) || !is_plain(&key) {
            return Action::None;
        }
        match key.code {
            KeyCode::Enter => match self.selected() {
                Some(project) => Action::Push(Box::new(Board::new(project.clone(), ctx))),
                None => Action::None,
            },
            KeyCode::Char('c') => self.menu(MenuItem::Create, ctx),
            KeyCode::Char('f') => self.menu(MenuItem::Find, ctx),
            KeyCode::Char('e') => match self.selected() {
                Some(project) => Action::Open(ProjectDialog::new(Some(project.clone()))),
                None => Action::None,
            },
            KeyCode::Delete => self.confirm_delete(),
            KeyCode::Char('/') => Action::Open(Menu::new(&[
                (MenuItem::Create, "Create project"),
                (MenuItem::Find, "Find projects"),
                (MenuItem::Deleted, "Deleted projects"),
            ])),
            KeyCode::Esc => {
                let selected = self.selected().map(|p| p.id);
                if self.search.clear() {
                    self.apply_filter(selected);
                }
                Action::None
            }
            _ => Action::None,
        }
    }

    fn paste(&mut self, text: &str) {
        if self.search.active {
            let selected = self.selected().map(|p| p.id);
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

    fn refresh(&mut self, ctx: &mut Ctx) {
        let selected = self.selected().map(|p| p.id);
        match ctx.store.list_projects() {
            Ok(projects) => {
                self.projects = projects;
                // The old indexes don't fit the new list.
                self.shown.clear();
            }
            Err(e) => ctx.toast(format!("Could not load projects: {e}")),
        }
        self.apply_filter(selected);
    }
}

/// Deleted projects, most recently deleted first, which can be restored or erased.
pub struct DeletedProjects {
    projects: Vec<(Project, DateTime<Utc>)>,
    list: ListState,
}

impl DeletedProjects {
    pub fn new(ctx: &mut Ctx) -> Self {
        let mut this = Self {
            projects: Vec::new(),
            list: ListState::default().with_selected(Some(0)),
        };
        this.refresh(ctx);
        this
    }

    fn selected(&self) -> Option<&Project> {
        self.list
            .selected()
            .and_then(|i| self.projects.get(i))
            .map(|(p, _)| p)
    }
}

impl View for DeletedProjects {
    fn title(&self) -> String {
        "Deleted Projects".into()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("r", "restore"),
            ("Del", "delete permanently"),
            ("Esc", "back"),
        ]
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
        if self.projects.is_empty() {
            render_status_page(
                frame,
                area,
                "No Deleted Projects",
                "Deleted projects show up here.",
            );
            return;
        }
        let items: Vec<ListItem> = self
            .projects
            .iter()
            .map(|(project, deleted_at)| {
                ListItem::new(vec![
                    Line::from(project.name.clone().bold()),
                    Line::from(format!("Deleted {}", format_time(*deleted_at)).fg(DIM)),
                    Line::from(""),
                ])
            })
            .collect();
        let list = List::new(items)
            .highlight_symbol("▌ ")
            .highlight_style(Style::new().fg(super::widgets::ACCENT));
        frame.render_stateful_widget(list, area, &mut self.list);
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action {
        if !is_plain(&key) {
            return Action::None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => Action::Pop,
            KeyCode::Up | KeyCode::Char('k') => {
                self.list.select_previous();
                Action::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.list.select_next();
                Action::None
            }
            KeyCode::Char('r') => {
                if let Some(project) = self.selected() {
                    let result = ctx.store.restore_project(project.id);
                    ctx.report(result, "Project restored", "Could not restore project");
                }
                Action::None
            }
            KeyCode::Delete => match self.selected() {
                Some(project) => Action::Open(Confirm::new(
                    "Delete permanently?",
                    format!(
                        "“{}” and all of its tickets will be erased. This can't be undone.",
                        project.name
                    ),
                    "Delete Permanently",
                    Command::PurgeProject(project.id),
                )),
                None => Action::None,
            },
            _ => Action::None,
        }
    }

    fn refresh(&mut self, ctx: &mut Ctx) {
        match ctx.store.list_deleted_projects() {
            Ok(projects) => self.projects = projects,
            Err(e) => ctx.toast(format!("Could not load projects: {e}")),
        }
        let len = self.projects.len();
        let selected = self.list.selected().unwrap_or(0).min(len.saturating_sub(1));
        self.list.select((len > 0).then_some(selected));
    }
}
