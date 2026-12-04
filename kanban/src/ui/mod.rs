mod archived_tickets;
mod board;
mod code_spans;
mod deleted_projects;
mod deleted_tickets;
mod dialog;
mod markdown_input;
mod markdown_view;
mod pointer;
mod project_dialog;
mod projects;
mod ticket_preview;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk;
use gtk::glib::{self, clone};

use crate::db::Store;
use crate::model::Project;
use board::Board;
use projects::ProjectsPage;

pub fn build(app: &adw::Application, store: Store) {
    load_css();
    let shell = Shell::new(app, store);
    shell.window.present();
    // Don't start with a button focused, where a stray Enter would open a modal.
    gtk::prelude::GtkWindowExt::set_focus(&shell.window, None::<&gtk::Widget>);

    // Signal handlers only hold weak references, so the window owns the shell until it is
    // destroyed; otherwise the shell would be dropped here and every handler would no-op.
    let keep_alive = RefCell::new(Some(Rc::clone(&shell)));
    shell.window.connect_destroy(move |_| {
        keep_alive.take();
    });
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        // Dialogs open and close instantly. libadwaita has no per-dialog switch, only this
        // app-wide setting, so it also turns off toast and view-switch transitions.
        gtk::Settings::for_display(&display).set_gtk_enable_animations(false);
    }
}

/// The main window: the project cards, with a project's board pushed on top of them while one
/// is open.
struct Shell {
    window: adw::ApplicationWindow,
    store: Rc<RefCell<Store>>,
    toasts: adw::ToastOverlay,
    navigation: adw::NavigationView,
    projects: Rc<ProjectsPage>,
    board: RefCell<Option<Rc<Board>>>,
}

impl Shell {
    fn new(app: &adw::Application, store: Store) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Onix Kanban")
            .default_width(1500)
            .default_height(900)
            .width_request(600)
            .height_request(400)
            .build();
        let store = Rc::new(RefCell::new(store));
        let toasts = adw::ToastOverlay::new();

        let navigation = adw::NavigationView::new();
        toasts.set_child(Some(&navigation));
        window.set_content(Some(&toasts));

        let shell = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let weak = weak.clone();
            let projects = ProjectsPage::new(
                &window,
                &toasts,
                &navigation,
                Rc::clone(&store),
                move |project| {
                    if let Some(shell) = weak.upgrade() {
                        shell.open_board(project);
                    }
                },
            );
            Self {
                window,
                store,
                toasts,
                navigation,
                projects,
                board: RefCell::default(),
            }
        });
        shell.connect_signals();
        shell
    }

    fn connect_signals(self: &Rc<Self>) {
        let shell = Rc::clone(self);

        self.navigation.connect_popped(clone!(
            #[weak]
            shell,
            move |_, page| {
                let popped = shell
                    .board
                    .borrow()
                    .as_ref()
                    .is_some_and(|board| board.page() == page);
                if popped {
                    shell.board.take();
                }
            }
        ));

        let focus_search = gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>f"),
            Some(gtk::CallbackAction::new(clone!(
                #[weak]
                shell,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, _| {
                    if shell.window.visible_dialog().is_some() {
                        return glib::Propagation::Proceed;
                    }
                    if let Some(board) = shell.visible_board() {
                        board.focus_search();
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                }
            ))),
        );
        let shortcuts = gtk::ShortcutController::new();
        shortcuts.add_shortcut(focus_search);
        self.window.add_controller(shortcuts);
    }

    /// Shows the board of `project` on top of the project cards.
    fn open_board(&self, project: Project) {
        self.navigation.pop_to_page(self.projects.page());
        let board = Board::new(
            &self.window,
            &self.toasts,
            &self.navigation,
            Rc::clone(&self.store),
            project,
        );
        self.navigation.push(board.page());
        *self.board.borrow_mut() = Some(board);
    }

    /// The open board, if it is what the window currently shows.
    fn visible_board(&self) -> Option<Rc<Board>> {
        let board = self.board.borrow().clone()?;
        let shown = self.navigation.visible_page().as_ref() == Some(board.page());
        shown.then_some(board)
    }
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
