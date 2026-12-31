//! Grid of project cards, with buttons for editing and deleting each project, and the modal
//! for adding and renaming projects.

use iced::keyboard::key;
use iced::widget::{
    button, column, container, hover, operation, row, scrollable, space, text, text_input,
};
use iced::{Element, Fill, Task};

use super::board::{Board, CARD_WIDTH};
use super::scroll;
use super::{
    AlertAction, App, Dialog, Direction, KeyInput, Screen, empty_page, header_bar, page_header_bar,
    style, title_text,
};
use crate::model::Project;

const GRID_SPACING: f32 = 12.0;
const GRID_PADDING: f32 = 18.0;
const MAX_COLUMNS: usize = 8;
const NAME_INPUT: &str = "project-name";

#[derive(Debug, Clone)]
pub enum Message {
    New,
    Edit(Project),
    Open(Project),
    AskDelete(Project),
    ShowDeleted,
    NameChanged(String),
    Save,
}

pub struct ProjectDialog {
    /// `None` when adding a project.
    project: Option<Project>,
    name: String,
}

impl ProjectDialog {
    fn name(&self) -> &str {
        self.name.trim()
    }

    fn can_save(&self) -> bool {
        let name = self.name();
        let unchanged = self.project.as_ref().is_some_and(|p| p.name == name);
        !name.is_empty() && !unchanged
    }

    pub fn view(&self) -> Element<'_, super::Message> {
        let save = button(if self.project.is_some() {
            "Save"
        } else {
            "Create"
        })
        .padding([6, 14])
        .style(style::suggested)
        .on_press_maybe(self.can_save().then_some(Message::Save.into()));
        let cancel = button("Cancel")
            .padding([6, 14])
            .style(style::regular)
            .on_press(super::Message::CloseDialog);
        let title = if self.project.is_some() {
            "Edit Project"
        } else {
            "New Project"
        };
        let name = text_input("Name", &self.name)
            .id(NAME_INPUT)
            .padding(12)
            .style(style::input)
            .on_input(|name| Message::NameChanged(name).into())
            .on_submit(Message::Save.into());
        container(column![
            header_bar(cancel, title_text(title), save),
            container(name).padding([18, 18]),
        ])
        .max_width(420)
        .style(style::dialog)
        .into()
    }
}

impl From<Message> for super::Message {
    fn from(message: Message) -> Self {
        super::Message::Projects(message)
    }
}

impl App {
    /// Reloads the cards from the database.
    pub(super) fn refresh_projects(&mut self) {
        match self.store.list_projects() {
            Ok(projects) => self.projects = projects,
            Err(e) => self.toast(format!("Could not load projects: {e}")),
        }
        self.selected_project = self
            .selected_project
            .filter(|_| !self.projects.is_empty())
            .map(|i| i.min(self.projects.len() - 1));
    }

    pub(super) fn update_projects(&mut self, message: Message) -> Task<super::Message> {
        match message {
            Message::New => return self.open_project_dialog(None),
            Message::Edit(project) => return self.open_project_dialog(Some(project)),
            Message::Open(project) => self.open_board(project),
            Message::AskDelete(project) => self.ask_delete_project(&project),
            Message::ShowDeleted => self.show_deleted_projects(),
            Message::NameChanged(name) => {
                if let Some(Dialog::Project(dialog)) = &mut self.dialog {
                    dialog.name = name;
                }
            }
            Message::Save => self.save_project(),
        }
        Task::none()
    }

    fn open_project_dialog(&mut self, project: Option<Project>) -> Task<super::Message> {
        let name = project.as_ref().map_or_default(|p| p.name.clone());
        self.dialog = Some(Dialog::Project(ProjectDialog { project, name }));
        Task::batch([
            operation::focus(NAME_INPUT),
            operation::move_cursor_to_end(NAME_INPUT),
        ])
    }

    fn save_project(&mut self) {
        let Some(Dialog::Project(dialog)) = &self.dialog else {
            return;
        };
        if !dialog.can_save() {
            return;
        }
        let name = dialog.name().to_owned();
        let result = match &dialog.project {
            Some(project) => self.store.update_project(project.id, &name),
            None => self.store.create_project(&name),
        };
        // Also on failure, in case the project was deleted meanwhile.
        self.refresh_projects();
        match result {
            Ok(_) => self.dialog = None,
            Err(e) => self.toast(format!("Could not save: {e}")),
        }
    }

    fn open_board(&mut self, project: Project) {
        self.selected_project = self.projects.iter().position(|p| p.id == project.id);
        let mut board = Board::new(project);
        for error in board.refresh(&mut self.store) {
            self.toast(error);
        }
        self.board = Some(board);
        self.screen = Screen::Board;
    }

    fn ask_delete_project(&mut self, project: &Project) {
        self.ask(
            "Delete project?",
            format!("“{}” and all of its tickets will be removed.", project.name),
            "Delete",
            AlertAction::DeleteProject(project.id),
        );
    }

    pub(super) fn delete_project(&mut self, id: i64) {
        match self.store.delete_project(id) {
            Ok(()) => self.toast("Project deleted"),
            Err(e) => self.toast(format!("Could not delete project: {e}")),
        }
        self.refresh_projects();
    }

    pub(super) fn projects_key_pressed(&mut self, input: &KeyInput) -> Task<super::Message> {
        if input.is_command() && input.is_char('n') {
            return self.open_project_dialog(None);
        }
        if input.captured {
            return Task::none();
        }
        if input.is_plain()
            && let Some(direction) = input.direction()
        {
            self.move_project_selection(direction);
        } else if input.is_activate() {
            if let Some(project) = self.selected_project.and_then(|i| self.projects.get(i)) {
                self.open_board(project.clone());
            }
        } else if input.is_delete() {
            if let Some(project) = self.selected_project.and_then(|i| self.projects.get(i)) {
                self.ask_delete_project(&project.clone());
            }
        } else if input.is_named(key::Named::Escape) {
            self.selected_project = None;
        }
        Task::none()
    }

    /// How many cards fit in a row of the grid.
    fn grid_columns(&self) -> usize {
        let available = self.window_size.width - 2.0 * GRID_PADDING + GRID_SPACING;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounds down on purpose, and a negative width saturates to 0"
        )]
        let fit = (available / (CARD_WIDTH + GRID_SPACING)) as usize;
        fit.clamp(1, MAX_COLUMNS)
    }

    fn move_project_selection(&mut self, direction: Direction) {
        let count = self.projects.len();
        if count == 0 {
            return;
        }
        let Some(current) = self.selected_project else {
            self.selected_project = Some(0);
            return;
        };
        let columns = self.grid_columns();
        let next = match direction {
            Direction::Left => current.checked_sub(1),
            Direction::Right => Some(current + 1).filter(|&i| i < count),
            Direction::Up => current.checked_sub(columns),
            Direction::Down => Some(current + columns).filter(|&i| i < count),
        };
        if let Some(next) = next {
            self.selected_project = Some(next);
        }
    }

    pub(super) fn projects_view(&self) -> Element<'_, super::Message> {
        let new_button = iced::widget::tooltip(
            button("New Project")
                .padding([6, 14])
                .style(style::suggested)
                .on_press(Message::New.into()),
            container(text("Add a project (Ctrl+N)").size(style::CAPTION_SIZE))
                .padding([4, 8])
                .style(style::toast),
            iced::widget::tooltip::Position::Bottom,
        );
        let deleted_button = button("Deleted Projects")
            .padding([6, 14])
            .style(style::flat_destructive)
            .on_press(Message::ShowDeleted.into());
        let header = page_header_bar(new_button, title_text("Projects"), deleted_button);

        let content: Element<'_, super::Message> = if self.projects.is_empty() {
            let new_button = button("New Project")
                .padding([10, 28])
                .style(|theme, status| {
                    let style = style::suggested(theme, status);
                    iced::widget::button::Style {
                        border: style.border.rounded(999),
                        ..style
                    }
                })
                .on_press(Message::New.into());
            empty_page(
                "No Projects",
                "Create a project to start tracking its tickets.",
                Some(new_button.into()),
            )
        } else {
            let columns = self.grid_columns();
            let mut grid = column![].spacing(GRID_SPACING);
            for (row_index, projects) in self.projects.chunks(columns).enumerate() {
                let mut cards = row![].spacing(GRID_SPACING);
                for (i, project) in projects.iter().enumerate() {
                    let index = row_index * columns + i;
                    cards = cards.push(Self::project_card(
                        project,
                        self.selected_project == Some(index),
                    ));
                }
                for _ in projects.len()..columns {
                    cards = cards.push(space().width(Fill));
                }
                grid = grid.push(cards);
            }
            scroll::fast(scrollable(container(grid).padding(GRID_PADDING)).height(Fill)).into()
        };
        column![header, content].into()
    }

    fn project_card(project: &Project, selected: bool) -> Element<'_, super::Message> {
        let name = text(&project.name).size(17).width(Fill);
        let card = button(row![name, space().width(130)].align_y(iced::Center))
            .padding([16, 16])
            .width(Fill)
            .style(move |theme, status| style::card_button(theme, status, selected))
            .on_press(Message::Open(project.clone()).into());
        let options = row![
            button(text("Edit").size(style::CAPTION_SIZE + 1.0))
                .padding([4, 10])
                .style(style::flat)
                .on_press(Message::Edit(project.clone()).into()),
            button(text("Delete").size(style::CAPTION_SIZE + 1.0))
                .padding([4, 10])
                .style(style::flat_destructive)
                .on_press(Message::AskDelete(project.clone()).into()),
        ]
        .spacing(2);
        hover(
            card,
            container(options)
                .align_right(Fill)
                .center_y(Fill)
                .padding(iced::Padding::ZERO.right(8)),
        )
    }
}
