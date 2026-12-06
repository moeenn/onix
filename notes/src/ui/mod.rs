mod code_spans;
mod deleted_notes;
mod markdown_input;
mod markdown_view;
mod note_editor;
mod note_view;
mod notes;
mod pointer;
mod tag_dialog;
mod tag_input;
mod text;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk;
use gtk::glib::{self, clone};

use crate::db::Store;
use notes::NotesPage;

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

/// The main window: the note cards, with a note's view, its editor or the deleted notes
/// pushed on top of them.
struct Shell {
    window: adw::ApplicationWindow,
    navigation: adw::NavigationView,
    notes: Rc<NotesPage>,
}

impl Shell {
    fn new(app: &adw::Application, store: Store) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Onix Notes")
            .default_width(1200)
            .default_height(720)
            .width_request(600)
            .height_request(400)
            .build();
        let store = Rc::new(RefCell::new(store));
        let toasts = adw::ToastOverlay::new();

        let navigation = adw::NavigationView::new();
        let notes = NotesPage::new(&window, &toasts, &navigation, store);

        toasts.set_child(Some(&navigation));
        window.set_content(Some(&toasts));

        let shell = Rc::new(Self {
            window,
            navigation,
            notes,
        });
        shell.connect_signals();
        shell
    }

    fn connect_signals(self: &Rc<Self>) {
        let shell = Rc::clone(self);

        // On the window rather than the notes page, which only sees keys while something in it
        // has the focus, and at times nothing does, such as at startup. Bubble phase, so a "/"
        // typed into a text field still reaches that field first.
        let notes_shortcuts: [(&str, fn(&Rc<NotesPage>)); 4] = [
            ("<Control>f", |notes| notes.open_search()),
            ("slash", |notes| notes.open_search()),
            ("<Control>n", |notes| notes.new_note()),
            ("<Control>b", |notes| notes.toggle_sidebar()),
        ];
        let shortcuts = gtk::ShortcutController::new();
        for (trigger, run) in notes_shortcuts {
            shortcuts.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string(trigger),
                Some(gtk::CallbackAction::new(clone!(
                    #[weak]
                    shell,
                    #[upgrade_or]
                    glib::Propagation::Proceed,
                    move |_, _| {
                        if shell.window.visible_dialog().is_some() || !shell.notes_page_visible() {
                            return glib::Propagation::Proceed;
                        }
                        run(&shell.notes);
                        glib::Propagation::Stop
                    }
                ))),
            ));
        }
        self.window.add_controller(shortcuts);

        // Autosave only runs every few seconds; keep what was typed since.
        self.window.connect_close_request(clone!(
            #[weak]
            shell,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_| {
                shell.notes.save_open_editor();
                glib::Propagation::Proceed
            }
        ));
    }

    /// Whether the window shows the note cards.
    fn notes_page_visible(&self) -> bool {
        self.navigation.visible_page().as_ref() == Some(self.notes.page())
    }
}
