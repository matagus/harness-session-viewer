//! The main window: session sidebar and a reader for the model's replies.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;

use harness_session_viewer::{markdown_view, paths, sessions};

use crate::shell::Shell;

/// Accent used for reply separators and the code tint; follows light/dark.
const CSS: &str = "
.md-quote {
  border-left: 3px solid alpha(@accent_color, 0.55);
  padding-left: 12px;
}
.md-code-frame {
  background: alpha(@accent_color, 0.07);
  border-radius: 8px;
}
.md-code { padding: 10px 12px; }
.md-table .md-cell.heading { font-weight: bold; }
.reply-separator { margin: 6px 0; }
.reply-separator trough { min-height: 2px; }
";

/// Mutable data behind the widgets.
struct State {
    all: Vec<sessions::Session>,
    /// Indices into `all`, in sidebar order.
    shown: Vec<usize>,
}

/// The widgets we touch after construction.
struct Ui {
    split: adw::OverlaySplitView,
    state: RefCell<State>,
    list: gtk::ListBox,
    reader: gtk::Box,
    reader_scroll: gtk::ScrolledWindow,
    content_stack: gtk::Stack,
    search: gtk::SearchEntry,
    project_filter: gtk::DropDown,
    projects: Vec<String>,
    title: adw::WindowTitle,
}

/// Shows the app window, or brings the existing one forward.
pub fn present(app: &adw::Application) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
    install_css();

    let all = paths::sessions_dir()
        .map(|dir| sessions::scan(&dir))
        .unwrap_or_default();
    let projects = sessions::projects(&all);

    let ui = Rc::new(build_ui(all, projects));
    let _shell = Shell::new(app, &ui.split);
    connect_signals(&ui);
    ui.refresh_list();
}

fn install_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(CSS);
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().expect("a display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn build_ui(all: Vec<sessions::Session>, projects: Vec<String>) -> Ui {
    // Sidebar: search on top, project filter under it, then the list.
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search conversations")
        .hexpand(true)
        .build();
    let mut items = vec!["All projects".to_string()];
    items.extend(projects.iter().cloned());
    let project_filter = gtk::DropDown::from_strings(
        &items.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let controls = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    controls.append(&search);
    controls.append(&project_filter);

    let list = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    let sidebar_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sidebar_box.append(&controls);
    sidebar_box.append(
        &gtk::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .build(),
    );
    let sidebar_header = adw::HeaderBar::new();
    let sidebar_toolbar = adw::ToolbarView::new();
    sidebar_toolbar.add_top_bar(&sidebar_header);
    sidebar_toolbar.set_content(Some(&sidebar_box));

    // Reader: replies stacked in a scrollable column.
    let reader = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_top(18)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    let reader_scroll = gtk::ScrolledWindow::builder()
        .child(&reader)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title("No session selected")
        .description("Search your Pi sessions and pick one to read the model's replies.")
        .build();
    let content_stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    content_stack.add_named(&empty, Some("empty"));
    content_stack.add_named(&reader_scroll, Some("reader"));

    let title = adw::WindowTitle::new("Session Viewer", "");
    let content_header = adw::HeaderBar::new();
    content_header.set_title_widget(Some(&title));
    let content_toolbar = adw::ToolbarView::new();
    content_toolbar.add_top_bar(&content_header);
    content_toolbar.set_content(Some(&content_stack));

    let split = adw::OverlaySplitView::builder()
        .sidebar(&sidebar_toolbar)
        .content(&content_toolbar)
        .min_sidebar_width(260.0)
        .max_sidebar_width(380.0)
        .sidebar_width_fraction(0.3)
        .build();
    split.set_show_sidebar(true);

    Ui {
        split,
        state: RefCell::new(State {
            shown: Vec::new(),
            all,
        }),
        list,
        reader,
        reader_scroll,
        content_stack,
        search,
        project_filter,
        projects,
        title,
    }
}

impl Ui {
    /// Rebuilds the sidebar from the current query and project filter.
    fn refresh_list(&self) {
        let query = self.search.text().to_string();
        let project = match self.project_filter.selected() {
            0 => None,
            i => self.projects.get(i as usize - 1),
        };
        let mut state = self.state.borrow_mut();
        state.shown = state
            .all
            .iter()
            .enumerate()
            .filter(|(_, s)| project.is_none_or(|p| &s.cwd == p) && s.matches(&query))
            .map(|(i, _)| i)
            .collect();

        while let Some(row) = self.list.row_at_index(0) {
            self.list.remove(&row);
        }
        for &i in &state.shown {
            self.list.append(&session_row(&state.all[i]));
        }
        drop(state);
        self.content_stack.set_visible_child_name("empty");
        self.title.set_subtitle("");
    }

    /// Shows the replies of `index` (into `all`) in the reader.
    fn show_session(&self, index: usize) {
        let state = self.state.borrow();
        let session = &state.all[index];
        while let Some(child) = self.reader.first_child() {
            self.reader.remove(&child);
        }
        let replies = session.replies();
        for (n, reply) in replies.iter().enumerate() {
            if n > 0 {
                let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
                sep.add_css_class("reply-separator");
                self.reader.append(&sep);
            }
            let block = gtk::Box::new(gtk::Orientation::Vertical, 10);
            markdown_view::render_into(&block, reply);
            self.reader.append(&block);
        }
        if replies.is_empty() {
            self.reader.append(
                &gtk::Label::builder()
                    .label("This session has no model replies yet.")
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
        self.title.set_title(&session.title);
        self.title.set_subtitle(&format!(
            "{} · {}",
            session.cwd,
            session.timestamp.get(..10).unwrap_or(&session.timestamp)
        ));
        self.content_stack.set_visible_child_name("reader");
        self.reader_scroll
            .vadjustment()
            .set_value(0.0);
    }
}

/// One sidebar row: first prompt, then date and project basename.
fn session_row(session: &sessions::Session) -> gtk::ListBoxRow {
    let label = gtk::Label::builder()
        .label(&session.title)
        .xalign(0.0)
        .wrap(true)
        .lines(2)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let project = session
        .cwd
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(&session.cwd);
    let caption = gtk::Label::builder()
        .label(format!(
            "{} · {}",
            session.timestamp.get(..10).unwrap_or(&session.timestamp),
            project
        ))
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    let row_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    row_box.append(&label);
    row_box.append(&caption);
    gtk::ListBoxRow::builder().child(&row_box).build()
}

fn connect_signals(ui: &Rc<Ui>) {
    {
        let ui2 = ui.clone();
        ui.search.connect_search_changed(move |_| ui2.refresh_list());
    }
    {
        let ui2 = ui.clone();
        ui.project_filter
            .connect_selected_notify(move |_| ui2.refresh_list());
    }
    {
        let ui2 = ui.clone();
        ui.list.connect_row_selected(move |_, row| {
            if let Some(row) = row {
                let position = row.index() as usize;
                let index = ui2.state.borrow().shown.get(position).copied();
                if let Some(index) = index {
                    ui2.show_session(index);
                }
            }
        });
    }
}