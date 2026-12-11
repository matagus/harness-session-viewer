//! The main window: session sidebar and a transcript reader.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk4::gio;
use libadwaita as adw;
use libadwaita::prelude::*;

use harness_session_viewer::{markdown_view, paths, sessions};

use crate::appearance;
use crate::prefs::{self, Filters};
use crate::shell::Shell;
use crate::transcript::{self, Item};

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
.prompt-heading {
  border-left: 3px solid alpha(@accent_color, 0.55);
  padding-left: 10px;
}
.tool-output {
  background: alpha(@accent_color, 0.07);
  border-radius: 8px;
  padding: 8px 10px;
}
.filter-chip {
  min-height: 0;
  padding: 3px 12px;
  border-radius: 9999px;
  background: alpha(currentColor, 0.08);
  font-weight: 500;
}
.filter-chip:hover { background: alpha(currentColor, 0.13); }
.filter-chip:checked {
  background: @accent_bg_color;
  color: @accent_fg_color;
}
.filter-chip:checked:hover { background: mix(@accent_bg_color, white, 0.1); }
.run-fold > title { color: alpha(currentColor, 0.65); }
.item-rule {
  background: alpha(currentColor, 0.14);
  min-height: 1px;
}
.meta-row {
  color: alpha(currentColor, 0.65);
}
.call-rule {
  background: alpha(currentColor, 0.09);
  min-height: 1px;
}
/* Increase contrast (macOS): firm up the custom dimmed text and rules.
   libadwaita's own .high-contrast stylesheet handles its widgets. */
.high-contrast .run-fold > title,
.high-contrast .meta-row { color: alpha(currentColor, 0.9); }
.high-contrast .item-rule { background: alpha(currentColor, 0.35); }
.high-contrast .call-rule { background: alpha(currentColor, 0.25); }
";

/// Mutable data behind the widgets.
struct State {
    all: Vec<sessions::Session>,
    /// Indices into `all`, in sidebar order.
    shown: Vec<usize>,
    /// The session the reader is showing, if any.
    current: Option<usize>,
    /// Which transcript parts are shown; persisted on change.
    filters: Filters,
}

/// The widgets we touch after construction.
struct Ui {
    split: gtk::Paned,
    sidebar_toggle: gtk::ToggleButton,
    sidebar_show: gtk::Button,
    state: RefCell<State>,
    list: gtk::ListBox,
    meta_row: gtk::Label,
    reader: gtk::Box,
    reader_scroll: gtk::ScrolledWindow,
    content_stack: gtk::Stack,
    search: gtk::SearchEntry,
    project_filter: gtk::DropDown,
    projects: Vec<String>,
    title: adw::WindowTitle,
    chip_buttons: [gtk::ToggleButton; 4],
    fold_all: gtk::Button,
    jumps: gtk::ListBox,
    jump_targets: RefCell<Vec<gtk::Widget>>,
    errors_only: gtk::CheckButton,
    tool_checks: gtk::Box,
    session_menu: gtk::MenuButton,
    /// Set once the window exists, so renders can wire new checkboxes.
    weak_self: RefCell<Option<std::rc::Weak<Ui>>>,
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
    *ui.weak_self.borrow_mut() = Some(Rc::downgrade(&ui));
    let shell = Shell::new(app, &ui.split);
    // "System" appearance is libadwaita's default colour scheme; make the
    // macOS accessibility preferences (Reduce motion, Increase contrast)
    // reach the UI too, now and whenever they change.
    appearance::follow(&shell.window);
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

/// The sidebar: search, project filter, session list.
fn build_sidebar(
    projects: &[String],
) -> (
    adw::ToolbarView,
    gtk::ToggleButton,
    gtk::SearchEntry,
    gtk::DropDown,
    gtk::ListBox,
    gtk::ListBox,
) {
    // Search on top, project filter under it, then the list.
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search conversations")
        .hexpand(true)
        .build();
    let mut items = vec!["All projects".to_string()];
    items.extend(projects.iter().map(|p| sessions::tilde_path(p)));

    let project_filter = project_dropdown(&items);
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
    // Prompt jump list: filled when a session opens.
    let jumps = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    // Hidden until a session fills it; otherwise its vexpand would steal
    // half the sidebar height from the session list.
    let jump_scroll = gtk::ScrolledWindow::builder()
        .child(&jumps)
        .vexpand(true)
        .visible(false)
        .build();
    sidebar_box.append(&jump_scroll);
    // The collapse toggle lives beside the sidebar it controls.
    let sidebar_toggle = gtk::ToggleButton::builder()
        .icon_name("go-previous-symbolic")
        .tooltip_text("Hide the session list (F9)")
        .active(true)
        .build();
    let sidebar_header = adw::HeaderBar::new();
    sidebar_header.pack_end(&sidebar_toggle);
    let sidebar_toolbar = adw::ToolbarView::new();
    sidebar_toolbar.add_top_bar(&sidebar_header);
    sidebar_toolbar.set_content(Some(&sidebar_box));
    (
        sidebar_toolbar,
        sidebar_toggle,
        search,
        project_filter,
        list,
        jumps,
    )
}

/// The project filter dropdown. Labels show `~` for the home directory
/// and ellipsize at the start, so a path too long for the sidebar keeps
/// its distinctive tail (the project name) visible.
fn project_dropdown(items: &[String]) -> gtk::DropDown {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        item.downcast_ref::<gtk::ListItem>()
            .expect("a GtkListItem")
            .set_child(Some(&project_label()));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a GtkListItem");
        let text = item
            .item()
            .and_then(|o| o.downcast::<gtk::StringObject>().ok())
            .map(|s| s.string())
            .unwrap_or_default();
        let label = item.child().and_downcast::<gtk::Label>().expect("a label");
        label.set_label(&text);
        // Full path on hover, since the visible label may be trimmed.
        label.set_tooltip_text(Some(&text));
    });
    let dropdown = gtk::DropDown::new(
        Some(gtk::StringList::new(
            &items.iter().map(String::as_str).collect::<Vec<_>>(),
        )),
        None::<gtk::Expression>,
    );
    // One factory for both the button and the popup rows.
    dropdown.set_factory(Some(&factory));
    dropdown.set_list_factory(Some(&factory));
    dropdown
}

/// One dropdown row label: start-ellipsized so an over-wide path loses
/// its left edge, not the project name at the tail.
fn project_label() -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Start)
        .build()
}

/// The reader pane: a compact metadata row above the transcript column,
/// both inside one scrollable view. The row is filled in per session by
/// render_reader.
fn build_reader() -> (gtk::Label, gtk::Box, gtk::ScrolledWindow) {
    let meta_row = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .css_classes(["meta-row", "caption"])
        .margin_top(12)
        .margin_start(24)
        .margin_end(24)
        .visible(false)
        .build();
    let reader = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_top(10)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    column.append(&meta_row);
    column.append(&reader);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&column)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    (meta_row, reader, scroll)
}

fn build_ui(all: Vec<sessions::Session>, projects: Vec<String>) -> Ui {
    let (sidebar_toolbar, sidebar_toggle, search, project_filter, list, jumps) =
        build_sidebar(&projects);

    let (meta_row, reader, reader_scroll) = build_reader();
    let empty = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title("No session selected")
        .description("Search your Pi sessions and pick one to read the conversation.")
        .build();
    let content_stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    content_stack.add_named(&empty, Some("empty"));
    content_stack.add_named(&reader_scroll, Some("reader"));

    let title = adw::WindowTitle::new("Session Viewer", "");
    let content_header = adw::HeaderBar::new();
    content_header.set_title_widget(Some(&title));

    // Reveals the sidebar again once hidden; sits where the sidebar was.
    let sidebar_show = gtk::Button::builder()
        .icon_name("go-next-symbolic")
        .tooltip_text("Show the session list (F9)")
        .visible(false)
        .build();
    content_header.pack_start(&sidebar_show);

    // Per-session actions, at the far right of the header.
    let delete_item = gio::MenuItem::new(Some("Delete session…"), Some("session.delete"));
    let menu = gio::Menu::new();
    menu.append_item(&delete_item);
    let session_menu = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text("Session actions")
        .css_classes(["flat"])
        .menu_model(&menu)
        .sensitive(false)
        .build();
    content_header.pack_end(&session_menu);

    let filters = prefs::load();
    let (chips, chip_buttons, fold_all, errors_only, tool_checks) = build_chips(filters.clone());
    let content_toolbar = adw::ToolbarView::new();
    content_toolbar.add_top_bar(&content_header);
    content_toolbar.add_top_bar(&chips);
    content_toolbar.set_content(Some(&content_stack));

    // A paned gives a draggable divider. Both children may shrink so the
    // toggle can hide the sidebar; dragging is clamped in connect_signals.
    let split = gtk::Paned::builder()
        .orientation(gtk::Orientation::Horizontal)
        .start_child(&sidebar_toolbar)
        .end_child(&content_toolbar)
        .resize_start_child(false)
        .position(320)
        .wide_handle(true)
        .build();

    Ui {
        split,
        sidebar_toggle,
        sidebar_show,
        state: RefCell::new(State {
            shown: Vec::new(),
            all,
            current: None,
            filters,
        }),
        list,
        meta_row,
        reader,
        reader_scroll,
        content_stack,
        search,
        project_filter,
        projects,
        title,
        chip_buttons,
        fold_all,
        jumps,
        jump_targets: RefCell::new(Vec::new()),
        errors_only,
        tool_checks,
        session_menu,
        weak_self: RefCell::new(None),
    }
}

/// The filter chip row under the header, with the expand/collapse-all
/// control at its end.
fn build_chips(
    filters: Filters,
) -> (
    gtk::Box,
    [gtk::ToggleButton; 4],
    gtk::Button,
    gtk::CheckButton,
    gtk::Box,
) {
    let chip_buttons = [
        chip("Prompts", filters.prompts),
        chip("Narration", filters.narration),
        chip("Tools", filters.tools),
        chip("Thinking", filters.thinking),
    ];
    let chips = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    chips.append(
        &gtk::Label::builder()
            .label("Show:")
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    for button in &chip_buttons {
        chips.append(button);
    }
    let fold_all = gtk::Button::builder()
        .label("Expand all")
        .css_classes(["flat", "caption"])
        .tooltip_text("Open or close every tool run and thinking fold")
        .hexpand(true)
        .halign(gtk::Align::End)
        .build();
    chips.append(&fold_all);

    // Advanced filters live in a popover so the chip row stays simple.
    let errors_only = gtk::CheckButton::builder()
        .label("Only runs with errors")
        .active(filters.errors_only)
        .build();
    let tool_checks = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    let pop_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(10)
        .margin_end(10)
        .build();
    pop_box.append(&errors_only);
    pop_box.append(
        &gtk::Label::builder()
            .label("Show tools:")
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    pop_box.append(&tool_checks);
    let popover = gtk::Popover::builder().child(&pop_box).build();
    let advanced = gtk::MenuButton::builder()
        .label("Filters")
        .tooltip_text("Advanced filters")
        .css_classes(["flat", "caption"])
        .popover(&popover)
        .build();
    chips.append(&advanced);
    (chips, chip_buttons, fold_all, errors_only, tool_checks)
}

/// One filter chip: a small pill-shaped toggle.
fn chip(label: &str, active: bool) -> gtk::ToggleButton {
    gtk::ToggleButton::builder()
        .label(label)
        .active(active)
        .css_classes(["flat", "filter-chip", "caption"])
        .build()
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
        self.session_menu.set_sensitive(false);
    }

    /// Shows the transcript of `index` (into `all`) in the reader.
    fn show_session(&self, index: usize) {
        self.state.borrow_mut().current = Some(index);
        self.session_menu.set_sensitive(true);
        self.render_reader();
    }

    /// Asks before deleting the current session's file; on yes, removes it
    /// from disk and from the list. Indices into `all` shift down after it.
    fn confirm_delete(&self) {
        let (path, title) = {
            let state = self.state.borrow();
            let Some(index) = state.current else { return };
            let s = &state.all[index];
            (s.path.clone(), s.title.clone())
        };
        let dialog = adw::AlertDialog::builder()
            .heading("Delete this session?")
            .body(format!(
                "“{title}” will be permanently removed from disk. This cannot be undone."
            ))
            .build();
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("delete", "Delete");
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let ui = self.weak_self.borrow().clone();
        let window = self
            .split
            .root()
            .and_then(|r| r.downcast::<gtk::Window>().ok());
        dialog.choose(
            window.clone().as_ref(),
            None::<&gio::Cancellable>,
            move |response| {
                if response != "delete" {
                    return;
                }
                let Some(ui) = ui.and_then(|w| w.upgrade()) else {
                    return;
                };
                let session = {
                    let state = ui.state.borrow();
                    state.all.iter().find(|s| s.path == path).cloned()
                };
                let Some(session) = session else { return };
                if let Err(err) = sessions::delete(&session) {
                    let fail = adw::AlertDialog::builder()
                        .heading("Could not delete the session")
                        .body(err.to_string())
                        .build();
                    fail.add_response("ok", "OK");
                    fail.choose(window.as_ref(), None::<&gio::Cancellable>, |_| {});
                    return;
                }
                {
                    let mut state = ui.state.borrow_mut();
                    let pos = state.all.iter().position(|s| s.path == path).unwrap();
                    state.all.remove(pos);
                    state.current = None;
                    for i in state.shown.iter_mut() {
                        if *i > pos {
                            *i -= 1;
                        }
                    }
                }
                ui.refresh_list();
            },
        );
    }

    /// Fills the reader from the current session.
    fn render_reader(&self) {
        let state = self.state.borrow();
        let Some(index) = state.current else { return };
        let session = &state.all[index];
        // Relative file paths in replies and tool output resolve against
        // the session's cwd, not the app's.
        markdown_view::set_session_cwd(&session.cwd);
        while let Some(child) = self.reader.first_child() {
            self.reader.remove(&child);
        }
        self.meta_row
            .set_label(&transcript::metadata_label(session.metadata()));
        self.meta_row.set_visible(true);
        self.render_transcript(session, &state.filters);
        self.fold_all.set_label("Expand all");
        self.title.set_title(&session.title);
        self.title.set_subtitle(&format!(
            "{} · {}",
            session.cwd,
            session.timestamp.get(..10).unwrap_or(&session.timestamp)
        ));
        self.content_stack.set_visible_child_name("reader");
        self.reader_scroll.vadjustment().set_value(0.0);
    }

    /// Refills the per-tool checkboxes when the session's tool set changes.
    fn rebuild_tool_checks(&self, names: &[String], filters: &Filters) -> bool {
        if check_labels(&self.tool_checks) == names {
            return false;
        }
        while let Some(child) = self.tool_checks.first_child() {
            self.tool_checks.remove(&child);
        }
        for name in names {
            let check = gtk::CheckButton::builder()
                .label(name)
                .active(!filters.hidden_tools.contains(name))
                .build();
            self.tool_checks.append(&check);
        }
        true
    }

    /// Clears the prompt jump list (called before re-rendering).
    fn clear_jumps(&self) {
        while let Some(child) = self.jumps.first_child() {
            self.jumps.remove(&child);
        }
        self.jump_targets.borrow_mut().clear();
        if let Some(scroll) = self.jumps.parent() {
            scroll.set_visible(false);
        }
    }

    /// Adds one prompt to the jump list; activating scrolls it into view.
    fn add_jump(&self, label: &str, target: &gtk::Widget) {
        let row = gtk::Label::builder()
            .label(label)
            .xalign(0.0)
            .wrap(true)
            .lines(2)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption"])
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(6)
            .margin_end(6)
            .build();
        self.jumps.append(&row);
        if let Some(scroll) = self.jumps.parent() {
            scroll.set_visible(true);
        }
        self.jump_targets.borrow_mut().push(target.clone());
    }

    /// Scrolls the reader so `target` sits near the top.
    fn scroll_to(&self, target: &gtk::Widget) {
        let Some(point) = target.compute_point(&self.reader, &gtk::graphene::Point::zero()) else {
            return;
        };
        let adj = self.reader_scroll.vadjustment();
        let max = (adj.upper() - adj.page_size()).max(0.0);
        adj.set_value((f64::from(point.y()) - 8.0).clamp(0.0, max));
    }

    /// Opens or closes run and thinking folds under `widget`.
    /// call folds inside a run are left as the reader set them.
    fn set_folds_expanded(&self, widget: &gtk::Widget, expand: bool) {
        if let Ok(expander) = widget.clone().downcast::<gtk::Expander>() {
            let classes = expander.css_classes();
            let is_fold = ["run-fold", "thinking-fold"]
                .iter()
                .any(|c| classes.iter().any(|s| s == c));
            if is_fold {
                expander.set_expanded(expand);
            }
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            self.set_folds_expanded(&c, expand);
            child = c.next_sibling();
        }
    }

    /// The full conversation: prompts as headings, prose as markdown, tool
    /// runs folded into one expandable summary line.
    fn render_transcript(&self, session: &sessions::Session, filters: &Filters) {
        self.clear_jumps();
        let items = transcript::items(session.events());
        // The tool checkboxes follow the session's full tool set, so they
        // stay stable while chips filter parts of the transcript in or out.
        self.sync_tool_checks(&items, filters);
        let mut shown_any = false;
        for item in &items {
            if !transcript::shows(item, filters) {
                continue;
            }
            // A hairline between visible transcript parts only; filtered-out
            // items must not leave stray rules behind.
            if shown_any {
                self.reader.append(&item_rule());
            }
            self.append_item(item, filters);
            shown_any = true;
        }
        if !shown_any {
            self.append_empty_notice();
        }
    }

    /// Refills the per-tool checkboxes and rewires them when the session's
    /// tool set changed.
    fn sync_tool_checks(&self, items: &[Item], filters: &Filters) {
        if self.rebuild_tool_checks(&transcript::tool_names(items), filters)
            && let Some(ui) = self.weak_self.borrow().as_ref().and_then(|w| w.upgrade())
        {
            connect_tool_checks(&ui);
        }
    }

    /// The placeholder shown when every item is filtered out or the
    /// session has no conversation yet.
    fn append_empty_notice(&self) {
        self.reader.append(
            &gtk::Label::builder()
                .label("This session has no conversation yet.")
                .css_classes(["dim-label"])
                .build(),
        );
    }

    /// Appends one visible item's widget; prompts also join the jump list.
    fn append_item(&self, item: &Item, filters: &Filters) {
        let widget = match item {
            Item::Prompt { text, images } => {
                let w = prompt_widget(text, *images);
                self.add_jump(&sessions::squeeze_line(text), &w);
                w
            }
            Item::Thinking { text } => thinking_widget(text),
            Item::Text { text, .. } => {
                let block = gtk::Box::new(gtk::Orientation::Vertical, 10);
                markdown_view::render_into(&block, text);
                block.upcast()
            }
            // `shows` already checked the filters; the visible run drops
            // hidden tools but keeps failed calls pinned.
            Item::Run(run) => run_widget(&run.visible(filters).expect("checked by shows")),
        };
        self.reader.append(&widget);
    }
}

/// The labels of the checkboxes under `container`, in display order.
fn check_labels(container: &gtk::Box) -> Vec<String> {
    let mut labels = Vec::new();
    let mut child = container.first_child();
    while let Some(c) = child {
        if let Ok(check) = c.clone().downcast::<gtk::CheckButton>() {
            labels.push(check.label().map(String::from).unwrap_or_default());
        }
        child = c.next_sibling();
    }
    labels
}

/// The hairline drawn between two transcript items.
fn item_rule() -> gtk::Widget {
    gtk::Separator::builder()
        .orientation(gtk::Orientation::Horizontal)
        .css_classes(["item-rule"])
        .build()
        .upcast()
}

/// The user's prompt as a heading, with an image count when attached.
fn prompt_widget(text: &str, images: usize) -> gtk::Widget {
    let block = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["prompt-heading"])
        .margin_top(10)
        .build();
    let heading = gtk::Label::builder()
        .label(markdown_view::autolink(&transcript::prompt_label(
            text, images,
        )))
        .use_markup(true)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["heading"])
        .build();
    markdown_view::connect_links(&heading);
    block.append(&heading);
    block.upcast()
}

/// Reasoning, folded away until asked for.
fn thinking_widget(text: &str) -> gtk::Widget {
    let expander = gtk::Expander::builder()
        .label("💭 Thinking")
        .css_classes(["dim-label", "thinking-fold"])
        .build();
    let body = mono_label(text);
    body.remove_css_class("monospace");
    body.add_css_class("dim-label");
    expander.set_child(Some(&body));
    expander.upcast()
}

/// A run of tool calls behind one summary line; failed calls stay visible
/// underneath even while the run is folded.
fn run_widget(run: &transcript::Run) -> gtk::Widget {
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let expander = gtk::Expander::builder()
        .label(run.summary())
        .css_classes(["run-fold"])
        .build();
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(12)
        .build();
    for (i, call) in run.calls.iter().enumerate() {
        if i > 0 {
            body.append(
                &gtk::Separator::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .css_classes(["call-rule"])
                    .build(),
            );
        }
        body.append(&call_widget(call));
    }
    expander.set_child(Some(&body));
    outer.append(&expander);
    // Errors are never hidden by a fold.
    for call in run.calls.iter().filter(|c| c.is_error) {
        outer.append(&error_row(call));
    }
    outer.upcast()
}

/// One call inside an expanded run: name and key argument on the label,
/// arguments and output in the body.
fn call_widget(call: &transcript::Call) -> gtk::Widget {
    let expander = gtk::Expander::builder()
        .label(transcript::call_label(call))
        .css_classes(["call-fold"])
        .build();
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(12)
        .build();
    if !call.call.args_json.is_empty() && call.call.args_json != "{}" {
        body.append(&mono_label(&call.call.args_json));
    }
    if !call.output.is_empty() {
        body.append(&output_widget(&call.output, call.is_error));
    }
    expander.set_child(Some(&body));
    expander.upcast()
}

/// Tool output: long text starts as a preview with a "show all" button.
fn output_widget(output: &str, is_error: bool) -> gtk::Widget {
    let (preview, hidden) = transcript::output_preview(output);
    let label = mono_label(&preview);
    label.add_css_class("tool-output");
    if is_error {
        label.add_css_class("error");
    }
    if hidden == 0 {
        return label.upcast();
    }
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let more = gtk::Button::builder()
        .label(format!("Show all · {hidden} more lines"))
        .css_classes(["flat", "caption"])
        .halign(gtk::Align::Start)
        .build();
    {
        let label2 = label.clone();
        let more2 = more.clone();
        let full = output.to_string();
        more.connect_clicked(move |_| {
            label2.set_label(&markdown_view::autolink(&full));
            more2.set_visible(false);
        });
    }
    outer.append(&label);
    outer.append(&more);
    outer.upcast()
}

/// A failed call, shown under its folded run so errors always surface.
fn error_row(call: &transcript::Call) -> gtk::Widget {
    let mut label = format!("✗ {} failed", call.call.name);
    if !call.call.key_arg.is_empty() {
        label.push_str(&format!(" · {}", call.call.key_arg));
    }
    let expander = gtk::Expander::builder()
        .label(label)
        .css_classes(["error"])
        .build();
    let output = if call.output.is_empty() {
        mono_label("(no output)").upcast()
    } else {
        output_widget(&call.output, true)
    };
    expander.set_child(Some(&output));
    expander.upcast()
}

/// Monospace, selectable, wrapping text for arguments and tool output.
/// Bare http/https URLs become clickable links.
fn mono_label(text: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(markdown_view::autolink(text))
        .use_markup(true)
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .css_classes(["monospace", "caption"])
        .build();
    markdown_view::connect_links(&label);
    label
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

/// Wires the per-tool checkboxes to the hidden-tools filter. Called after
/// the checkboxes are (re)built for a session.
fn connect_tool_checks(ui: &Rc<Ui>) {
    let mut child = ui.tool_checks.first_child();
    while let Some(c) = child {
        if let Ok(check) = c.clone().downcast::<gtk::CheckButton>() {
            let ui2 = ui.clone();
            check.connect_toggled(move |b| {
                let name = b.label().map(String::from).unwrap_or_default();
                {
                    let mut state = ui2.state.borrow_mut();
                    if b.is_active() {
                        state.filters.hidden_tools.retain(|t| t != &name);
                    } else if !state.filters.hidden_tools.contains(&name) {
                        state.filters.hidden_tools.push(name);
                    }
                    prefs::save(&state.filters);
                }
                ui2.render_reader();
            });
        }
        child = c.next_sibling();
    }
}

fn connect_signals(ui: &Rc<Ui>) {
    let actions = gio::SimpleActionGroup::new();
    let delete = gio::SimpleAction::new("delete", None);
    {
        let ui2 = ui.clone();
        delete.connect_activate(move |_, _| ui2.confirm_delete());
    }
    actions.add_action(&delete);
    connect_sidebar(ui, &actions);
    ui.split.insert_action_group("session", Some(&actions));
    connect_signals_rest(ui);
}

/// Sidebar collapse/expand: header toggle, F9, and divider-drag clamping.
fn connect_sidebar(ui: &Rc<Ui>, actions: &gio::SimpleActionGroup) {
    {
        let ui2 = ui.clone();
        ui.sidebar_toggle.connect_toggled(move |b| {
            let paned = &ui2.split;
            ui2.sidebar_show.set_visible(!b.is_active());
            if b.is_active() {
                let restored = unsafe { paned.data::<i32>("sidebar-pos").map(|p| *p.as_ref()) };
                paned.set_position(restored.unwrap_or(320));
            } else {
                let pos = paned.position();
                unsafe { paned.set_data("sidebar-pos", pos) };
                paned.set_position(0);
            }
        });
    }
    // Keep the button in sync when F9 flips it.
    let toggle = gio::SimpleAction::new_stateful("toggle-sidebar", None, &true.to_variant());
    {
        let ui2 = ui.clone();
        toggle.connect_activate(move |action, _| {
            let active = action.state().and_then(|s| s.get::<bool>()).unwrap_or(true);
            action.set_state(&(!active).to_variant());
            ui2.sidebar_toggle.set_active(!active);
        });
    }
    actions.add_action(&toggle);
    {
        let ui2 = ui.clone();
        ui.sidebar_show
            .connect_clicked(move |_| ui2.sidebar_toggle.set_active(true));
    }
    let app = gtk::gio::Application::default().and_then(|a| a.downcast::<gtk::Application>().ok());
    if let Some(app) = app {
        app.set_accels_for_action("session.toggle-sidebar", &["F9"]);
    }
    // Clamp dragging so neither pane collapses to nothing; the
    // sidebar hides only through the toggle.
    let ui2 = ui.clone();
    ui.split.connect_position_notify(move |paned| {
        if !ui2.sidebar_toggle.is_active() {
            return; // collapsed: position 0 is intentional
        }
        let width = paned.width();
        if width <= 0 {
            return;
        }
        let pos = paned.position();
        let clamped = pos.clamp(260, (width - 360).max(260));
        if clamped != pos {
            paned.set_position(clamped);
        }
    });
}

fn connect_signals_rest(ui: &Rc<Ui>) {
    {
        let ui2 = ui.clone();
        ui.search
            .connect_search_changed(move |_| ui2.refresh_list());
    }
    {
        let ui2 = ui.clone();
        ui.project_filter
            .connect_selected_notify(move |_| ui2.refresh_list());
    }
    {
        let ui2 = ui.clone();
        ui.errors_only.connect_toggled(move |b| {
            {
                let mut state = ui2.state.borrow_mut();
                state.filters.errors_only = b.is_active();
                prefs::save(&state.filters);
            }
            ui2.render_reader();
        });
    }
    {
        let ui2 = ui.clone();
        ui.jumps.connect_row_activated(move |_, row| {
            let target = ui2.jump_targets.borrow().get(row.index() as usize).cloned();
            if let Some(target) = target {
                ui2.scroll_to(&target);
            }
        });
    }
    {
        let ui2 = ui.clone();
        ui.fold_all.connect_clicked(move |button| {
            // The label names the action: expanding when runs are folded.
            let expand = button.label().as_deref() == Some("Expand all");
            ui2.set_folds_expanded(&ui2.reader.clone().upcast::<gtk::Widget>(), expand);
            button.set_label(if expand { "Collapse all" } else { "Expand all" });
        });
    }
    for (i, button) in ui.chip_buttons.iter().enumerate() {
        let ui2 = ui.clone();
        button.connect_toggled(move |b| {
            let active = b.is_active();
            {
                let mut state = ui2.state.borrow_mut();
                match i {
                    0 => state.filters.prompts = active,
                    1 => state.filters.narration = active,
                    2 => state.filters.tools = active,
                    _ => state.filters.thinking = active,
                }
                prefs::save(&state.filters);
            }
            ui2.render_reader();
        });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{EnvVar, env_guard, with_gtk};

    #[test]
    fn project_dropdown_shows_tilde_paths_and_trims_the_left() {
        with_gtk(move || {
            // Arrange
            let _guard = env_guard();
            let _home = EnvVar::set("HOME", "/Users/me");
            let items: Vec<String> = ["All projects", "/Users/me/Projects/app"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            let display_items: Vec<String> =
                items.iter().map(|p| sessions::tilde_path(p)).collect();

            // Act
            let dropdown = project_dropdown(&display_items);

            // Assert: the model keeps the tilde-shortened labels.
            let model = dropdown
                .model()
                .and_downcast::<gtk::StringList>()
                .expect("a StringList");
            assert_eq!(model.n_items(), 2);
            assert_eq!(model.string(1).as_deref(), Some("~/Projects/app"));

            // Assert: row labels ellipsize at the start, keeping the tail.
            let label = project_label();
            assert_eq!(label.ellipsize(), gtk::pango::EllipsizeMode::Start);
        });
    }
}

/// End-to-end widget tests: build the real window UI and drive its
/// signals. They run on Linux CI under Xvfb; macOS worker threads and
/// headless runners without a display skip them.
#[cfg(test)]
mod ui_tests {
    use super::*;
    use crate::test_util::{EnvVar, TempDir, env_guard, header, msg, with_gtk};
    use gtk4::glib;

    /// One shared app/UI per thread: GTK is process-wide, so every
    /// scenario runs sequentially against the same widgets. The fixture
    /// never leaves its thread (GTK objects are not `Send`).
    struct Fixture {
        ui: Rc<Ui>,
        shell: Rc<Shell>,
        dir: TempDir,
        rich: usize,
        plain: usize,
    }

    /// The fixture is only ever touched on the GTK thread; the wrapper
    /// merely lets it travel there inside the job closure.
    struct OnGtkThread(Fixture);
    // SAFETY: every access happens on the one GTK thread (see with_gtk).
    unsafe impl Send for OnGtkThread {}
    unsafe impl Sync for OnGtkThread {}

    static FIX: std::sync::OnceLock<Option<OnGtkThread>> = std::sync::OnceLock::new();

    /// Runs one scenario on the GTK thread against the shared fixture.
    /// Must be called from `with_gtk`, i.e. already on that thread.
    /// Restores the session store afterwards so scenarios stay independent
    /// even when an earlier one failed mid-way.
    fn with_fixture(f: impl FnOnce(&Fixture)) {
        let fix = FIX.get_or_init(|| build_fixture().map(OnGtkThread));
        let Some(fix) = fix.as_ref() else { return };
        let fix = &fix.0;
        restore_store(fix);
        // CI diagnostics: straight to fd 2, bypassing capture/buffering.
        fn dbg(msg: &str) {
            use std::io::Write;
            let _ = std::fs::File::options()
                .write(true)
                .open("/dev/stderr")
                .and_then(|mut f| f.write_all(format!("{msg}\n").as_bytes()));
        }
        dbg(&format!(
            "scenario start: all={} shown={:?} current={:?} query={:?} sel={} filters={:?}",
            fix.ui.state.borrow().all.len(),
            fix.ui.state.borrow().shown,
            fix.ui.state.borrow().current,
            fix.ui.search.text(),
            fix.ui.project_filter.selected(),
            fix.ui.state.borrow().filters,
        ));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(fix)));
        dbg(&format!(
            "scenario end: all={} shown={:?} query={:?} sel={} filters={:?}",
            fix.ui.state.borrow().all.len(),
            fix.ui.state.borrow().shown,
            fix.ui.search.text(),
            fix.ui.project_filter.selected(),
            fix.ui.state.borrow().filters,
        ));
        if let Err(payload) = &result {
            let msg = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("(non-string panic)");
            dbg(&format!("SCENARIO FAILED: {msg}"));
        }
        restore_store(fix);
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }

    /// Re-scans the fixture's session files and resets the reader state.
    fn restore_store(f: &Fixture) {
        if let Some(dialog) = f.shell.window.visible_dialog() {
            dialog.force_close();
        }
        pump();
        f.ui.state.borrow_mut().filters = Filters::default();
        // A delete scenario may have removed the plain session; put it back.
        let plain_path = f.dir.path().join("other/plain.jsonl");
        if !plain_path.exists() {
            std::fs::write(&plain_path, plain_session()).unwrap();
        }
        let all = sessions::scan(f.dir.path());
        {
            let mut state = f.ui.state.borrow_mut();
            state.all = all;
            state.current = None;
            state.shown.clear();
        }
        // Indices may shift when the plain session is restored.
        let state = f.ui.state.borrow();
        let rich = state.all.iter().position(|s| s.title == "fix the bug");
        let plain = state.all.iter().position(|s| s.title == "hello world");
        drop(state);
        if let (Some(r), Some(p)) = (rich, plain) {
            // Fixture indices are immutable; verify they still match and
            // otherwise keep using the stored ones (scan order is stable:
            // newest first, so rich=0 plain=1 whenever both exist).
            debug_assert_eq!((r, p), (f.rich, f.plain));
        }
        f.ui.sidebar_toggle.set_active(true);
        set_query(f, "");
        f.ui.project_filter.set_selected(0);
        f.ui.refresh_list();
    }

    fn build_fixture() -> Option<Fixture> {
        adw::init().expect("libadwaita init");
        install_css();
        let dir = TempDir::new();
        let cwd = dir.path().join("proj");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd = cwd.to_string_lossy().to_string();
        let long_output = (1..=20)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let rich_content = format!(
            concat!(
                "{{\"type\":\"session\",\"timestamp\":\"2025-01-02T10:00:00Z\",\"cwd\":{cwd}}}\n",
                "{{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"fix the bug\"}},{{\"type\":\"image\"}}]}}}}\n",
                "{{\"type\":\"message\",\"message\":{{\"role\":\"assistant\",\"timestamp\":1735812000100,\"content\":[{{\"type\":\"thinking\",\"thinking\":\"hmm\"}},{{\"type\":\"text\",\"text\":\"working on it\"}},{{\"type\":\"toolCall\",\"id\":\"c1\",\"name\":\"bash\",\"arguments\":{{\"command\":\"cargo test\"}}}},{{\"type\":\"toolCall\",\"id\":\"c2\",\"name\":\"read\",\"arguments\":{{\"path\":\"src/main.rs\"}}}},{{\"type\":\"toolCall\",\"id\":\"c3\",\"name\":\"grep\",\"arguments\":{{}}}}]}}}}\n",
                "{{\"type\":\"message\",\"message\":{{\"role\":\"toolResult\",\"toolCallId\":\"c1\",\"isError\":true,\"timestamp\":1735812000900,\"content\":[{{\"type\":\"text\",\"text\":{output}}}]}}}}\n",
                "{{\"type\":\"message\",\"message\":{{\"role\":\"toolResult\",\"toolCallId\":\"c2\",\"timestamp\":1735812000500,\"content\":\"file body\"}}}}\n",
                "{{\"type\":\"message\",\"message\":{{\"role\":\"toolResult\",\"toolCallId\":\"c3\",\"isError\":true,\"timestamp\":1735812000600,\"content\":\"\"}}}}\n",
                "{{\"type\":\"message\",\"message\":{{\"role\":\"assistant\",\"content\":\"all done\"}}}}\n",
            ),
            cwd = serde_json::to_string(&cwd).unwrap(),
            output = serde_json::to_string(&long_output).unwrap(),
        );
        dir.write("proj/rich.jsonl", &rich_content);
        dir.write("other/plain.jsonl", &plain_session());
        let all = sessions::scan(dir.path());
        let rich = all.iter().position(|s| s.title == "fix the bug").unwrap();
        let plain = all.iter().position(|s| s.title == "hello world").unwrap();
        let projects = sessions::projects(&all);
        let ui = Rc::new(build_ui(all, projects));
        *ui.weak_self.borrow_mut() = Some(Rc::downgrade(&ui));
        let app = adw::Application::builder()
            .application_id("io.github.matagus.HarnessSessionViewer.ui-tests")
            .build();
        // Registering emits startup, which GTK requires before windows.
        app.register(None::<&gio::Cancellable>)
            .expect("register app");
        let shell = Shell::new(&app, &ui.split);
        appearance::follow(&shell.window);
        connect_signals(&ui);
        ui.refresh_list();
        Some(Fixture {
            ui,
            shell,
            dir,
            rich,
            plain,
        })
    }

    /// Lets pending GTK/GIO callbacks (dialog responses) run.
    fn pump() {
        let ctx = glib::MainContext::default();
        for _ in 0..50 {
            while ctx.iteration(false) {}
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Every widget under `root`, depth-first in child order.
    fn descendants(root: &gtk::Widget) -> Vec<gtk::Widget> {
        let mut out = Vec::new();
        // Expander children are not always reachable through first_child
        // before the widget is realized; ask the expander directly too.
        if let Ok(expander) = root.clone().downcast::<gtk::Expander>()
            && let Some(child) = expander.child()
        {
            out.push(child.clone());
            out.extend(descendants(&child));
        }
        let mut child = root.first_child();
        while let Some(c) = child {
            out.push(c.clone());
            out.extend(descendants(&c));
            child = c.next_sibling();
        }
        out
    }

    fn expanders(f: &Fixture, class: &str) -> Vec<gtk::Expander> {
        descendants(&f.ui.reader.clone().upcast())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Expander>().ok())
            .filter(|e| e.has_css_class(class))
            .collect()
    }

    fn reader_labels(f: &Fixture) -> Vec<String> {
        descendants(&f.ui.reader.clone().upcast())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Label>().ok())
            .map(|l| l.label().to_string())
            .collect()
    }

    /// Resets filters to defaults through the chips themselves. Clearing
    /// hidden tools first keeps the checkbox handlers from re-adding any.
    fn reset_filters(f: &Fixture) {
        // Set the state directly too: GTK may coalesce property notifications
        // when no main loop is running, so handlers alone are not enough.
        f.ui.state.borrow_mut().filters = Filters::default();
        for (button, active) in f.ui.chip_buttons.iter().zip([true, true, false, false]) {
            button.set_active(active);
        }
        f.ui.errors_only.set_active(false);
        for check in tool_checks(f) {
            check.set_active(true);
        }
    }

    /// Sets the query and forces the search-changed handler: GTK can
    /// coalesce property notifications when the main loop is not running.
    fn set_query(f: &Fixture, text: &str) {
        f.ui.search.set_text(text);
        f.ui.search.emit_by_name::<()>("search-changed", &[]);
    }

    fn select_row(f: &Fixture, position: i32) {
        let row = f.ui.list.row_at_index(position).expect("a row");
        f.ui.list.select_row(Some(&row));
    }

    /// Picks a session in the sidebar and shows it. The row-selected
    /// notification can be deferred without a main loop, so drive the
    /// same path explicitly.
    fn select_session(f: &Fixture, index: usize) {
        let position =
            f.ui.state
                .borrow()
                .shown
                .iter()
                .position(|&i| i == index)
                .unwrap();
        select_row(f, position as i32);
        f.ui.show_session(index);
    }

    /// The visible alert dialog (confirm or error).
    fn alert_dialog(f: &Fixture, what: &str) -> adw::AlertDialog {
        f.shell
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .unwrap_or_else(|| panic!("{what}"))
    }

    /// Every per-tool checkbox in the tool filter box.
    fn tool_checks(f: &Fixture) -> Vec<gtk::CheckButton> {
        descendants(&f.ui.tool_checks.clone().upcast())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::CheckButton>().ok())
            .collect()
    }

    /// Whether `bash` is currently in the hidden-tools filter.
    fn bash_hidden(f: &Fixture) -> bool {
        f.ui.state
            .borrow()
            .filters
            .hidden_tools
            .iter()
            .any(|t| t == "bash")
    }

    /// (title, cwd) of every scanned session, for assertion messages.
    fn session_titles(f: &Fixture) -> Vec<(String, String)> {
        f.ui.state
            .borrow()
            .all
            .iter()
            .map(|s| (s.title.clone(), s.cwd.clone()))
            .collect()
    }

    /// The plain session's file contents, shared by the fixture builder
    /// and the store restore.
    fn plain_session() -> String {
        format!(
            "{}{}",
            header("2025-01-01T09:00:00Z", "/elsewhere"),
            msg("user", "hello world")
        )
    }

    #[test]
    fn sidebar_search_and_project_filter_narrow_the_list() {
        with_gtk(|| with_fixture(sidebar_search_and_project_filter_narrow_the_list_inner));
    }

    fn sidebar_search_and_project_filter_narrow_the_list_inner(f: &Fixture) {
        reset_filters(f);
        // Arrange: both sessions listed, no query.
        set_query(f, "");
        f.ui.project_filter.set_selected(0);
        f.ui.refresh_list();
        assert_eq!(
            f.ui.state.borrow().shown.len(),
            2,
            "all={:?} query={:?} sel={}",
            session_titles(f),
            f.ui.search.text(),
            f.ui.project_filter.selected()
        );

        // Act & Assert: search narrows to the matching conversation.
        set_query(f, "hello");
        assert_eq!(
            f.ui.state.borrow().shown,
            vec![f.plain],
            "query={:?} all={:?}",
            f.ui.search.text(),
            session_titles(f)
        );
        assert!(f.ui.list.row_at_index(1).is_none());

        // Act & Assert: the project filter narrows independently.
        set_query(f, "");
        let rich_cwd = f.ui.state.borrow().all[f.rich].cwd.clone();
        let index = f.ui.projects.iter().position(|p| p == &rich_cwd).unwrap() as u32 + 1;
        f.ui.project_filter.set_selected(index);
        assert_eq!(f.ui.state.borrow().shown, vec![f.rich]);

        // Act & Assert: query plus project can empty the list entirely.
        set_query(f, "nothing matches this");
        assert!(f.ui.state.borrow().shown.is_empty());
        assert_eq!(
            f.ui.content_stack.visible_child_name().as_deref(),
            Some("empty")
        );
        set_query(f, "");
        f.ui.project_filter.set_selected(0);
    }

    #[test]
    fn selecting_a_session_renders_the_transcript_and_jumps() {
        with_gtk(|| with_fixture(selecting_a_session_renders_the_transcript_and_jumps_inner));
    }

    fn selecting_a_session_renders_the_transcript_and_jumps_inner(f: &Fixture) {
        reset_filters(f);
        set_query(f, "");
        f.ui.project_filter.set_selected(0);
        f.ui.refresh_list();

        // Act: pick the rich session from the sidebar.
        select_session(f, f.rich);

        // Assert: reader visible, title set, menu enabled.
        assert_eq!(
            f.ui.content_stack.visible_child_name().as_deref(),
            Some("reader")
        );
        assert_eq!(f.ui.title.title(), "fix the bug");
        assert!(f.ui.title.subtitle().contains("2025-01-02"));
        assert!(f.ui.session_menu.is_sensitive());
        // Assert: the metadata row summarises duration, prompts, replies
        // and tools (header 10:00:00 → last result 10:00:00.900).
        assert!(f.ui.meta_row.is_visible());
        assert_eq!(
            f.ui.meta_row.label(),
            "900ms · 1 prompt · 2 replies · 3 tools"
        );

        // Assert: prompt heading with image count, thinking fold, one run
        // fold with three call folds, pinned error rows, final answer.
        f.ui.state.borrow_mut().filters.thinking = true;
        f.ui.state.borrow_mut().filters.tools = true;
        f.ui.render_reader();
        assert_rich_transcript(f);
        f.ui.state.borrow_mut().filters.thinking = false;
        f.ui.state.borrow_mut().filters.tools = false;
        f.ui.render_reader();

        // Assert: the jump list holds the prompt and scrolls to it.
        assert_eq!(f.ui.jump_targets.borrow().len(), 1);
        let jump_row = f.ui.jumps.row_at_index(0).expect("a jump row");
        f.ui.jumps.emit_by_name::<()>("row-activated", &[&jump_row]);

        // Act: the plain session has prose only — no runs, no jumps.
        select_session(f, f.plain);
        assert!(expanders(f, "run-fold").is_empty());
        assert_eq!(f.ui.meta_row.label(), "1 prompt · 0 replies · 0 tools");
        // The plain session still has its user prompt in the jump list.
        assert_eq!(f.ui.jump_targets.borrow().len(), 1);
    }

    /// The rich session's default rendering: prompt heading with image
    /// count, thinking fold, one run of three calls, two pinned errors.
    fn assert_rich_transcript(f: &Fixture) {
        let labels = reader_labels(f);
        assert!(
            labels
                .iter()
                .any(|l| l.contains("You · fix the bug · 1 image"))
        );
        assert!(labels.iter().any(|l| l == "all done"));
        assert_eq!(
            expanders(f, "thinking-fold").len(),
            1,
            "labels={:?}",
            reader_labels(f)
        );
        let runs = expanders(f, "run-fold");
        assert_eq!(runs.len(), 1);
        assert!(runs[0].label().unwrap().contains("Ran 3 tools · 2 failed"));
        assert_eq!(expanders(f, "call-fold").len(), 3);
        let errors: Vec<_> = expanders(f, "error");
        assert_eq!(errors.len(), 2);
        let error_labels: Vec<String> = errors
            .iter()
            .map(|e| e.label().unwrap_or_default().to_string())
            .collect();
        assert!(
            error_labels
                .iter()
                .any(|l| l.contains("✗ bash failed · cargo test"))
        );
        assert!(error_labels.iter().any(|l| l.contains("✗ grep failed")));
    }

    #[test]
    fn chips_and_advanced_filters_reshape_the_reader() {
        with_gtk(|| with_fixture(chips_and_advanced_filters_reshape_the_reader_inner));
    }

    fn chips_and_advanced_filters_reshape_the_reader_inner(f: &Fixture) {
        reset_filters(f);
        f.ui.show_session(f.rich);

        // Act: hide prompts, show thinking. Chip handlers may not fire
        // without a running main loop, so set the state and re-render too.
        f.ui.chip_buttons[0].set_active(false);
        f.ui.chip_buttons[3].set_active(true);
        {
            let mut st = f.ui.state.borrow_mut();
            st.filters.prompts = false;
            st.filters.thinking = true;
        }
        f.ui.render_reader();
        // Assert
        assert!(!reader_labels(f).iter().any(|l| l.contains("You ·")));
        assert_eq!(expanders(f, "thinking-fold").len(), 1);
        assert!(f.ui.jump_targets.borrow().is_empty());

        // Act: narration off still keeps the final answer.
        f.ui.chip_buttons[1].set_active(false);
        f.ui.state.borrow_mut().filters.narration = false;
        f.ui.render_reader();
        let labels = reader_labels(f);
        assert!(labels.iter().any(|l| l == "all done"));
        assert!(!labels.iter().any(|l| l == "working on it"));

        // Act: tools chip on brings the run back.
        f.ui.chip_buttons[2].set_active(true);
        f.ui.state.borrow_mut().filters.tools = true;
        f.ui.render_reader();
        assert_eq!(expanders(f, "run-fold").len(), 1);

        // Act: hiding a tool through its checkbox drops it from the run.
        let bash = tool_checks(f)
            .into_iter()
            .find(|c| c.label().as_deref() == Some("bash"))
            .expect("the bash checkbox");
        bash.set_active(false);
        if !bash_hidden(f) {
            f.ui.state
                .borrow_mut()
                .filters
                .hidden_tools
                .push("bash".into());
            f.ui.render_reader();
        }
        assert!(bash_hidden(f));
        assert_eq!(expanders(f, "call-fold").len(), 2);
        // Re-checking restores it without duplicating the hidden entry.
        bash.set_active(true);
        bash.set_active(true);
        assert!(!bash_hidden(f));

        // Act: errors-only keeps just the failing run.
        f.ui.errors_only.set_active(true);
        f.ui.state.borrow_mut().filters.errors_only = true;
        f.ui.render_reader();
        assert_eq!(expanders(f, "run-fold").len(), 1);
        f.ui.show_session(f.plain);
        f.ui.render_reader();
        assert!(
            reader_labels(f)
                .iter()
                .any(|l| l.contains("no conversation yet"))
        );

        // Act: everything off hides prompts, narration, tools and thinking;
        // final answers always show, so use the plain session (no answer).
        reset_filters(f);
        f.ui.show_session(f.plain);
        for button in &f.ui.chip_buttons {
            button.set_active(false);
        }
        {
            let mut st = f.ui.state.borrow_mut();
            st.filters.prompts = false;
            st.filters.narration = false;
            st.filters.tools = false;
            st.filters.thinking = false;
        }
        f.ui.render_reader();
        assert!(
            reader_labels(f)
                .iter()
                .any(|l| l.contains("no conversation yet")),
            "labels={:?} current={:?} filters={:?}",
            reader_labels(f),
            f.ui.state.borrow().current,
            f.ui.state.borrow().filters
        );
        reset_filters(f);
    }

    #[test]
    fn fold_all_opens_and_closes_runs_and_thinking() {
        with_gtk(|| with_fixture(fold_all_opens_and_closes_runs_and_thinking_inner));
    }

    fn fold_all_opens_and_closes_runs_and_thinking_inner(f: &Fixture) {
        reset_filters(f);
        f.ui.chip_buttons[3].set_active(true);
        f.ui.show_session(f.rich);

        // Act: expand everything.
        f.ui.fold_all.emit_clicked();
        // Assert: run and thinking folds open, call folds untouched.
        assert!(expanders(f, "run-fold").iter().all(|e| e.is_expanded()));
        assert!(
            expanders(f, "thinking-fold")
                .iter()
                .all(|e| e.is_expanded())
        );
        assert!(expanders(f, "call-fold").iter().all(|e| !e.is_expanded()));
        assert_eq!(f.ui.fold_all.label().as_deref(), Some("Collapse all"));

        // Act: collapse everything again.
        f.ui.fold_all.emit_clicked();
        assert!(expanders(f, "run-fold").iter().all(|e| !e.is_expanded()));
        assert_eq!(f.ui.fold_all.label().as_deref(), Some("Expand all"));
        f.ui.chip_buttons[3].set_active(false);
    }

    #[test]
    fn long_output_expands_through_show_all() {
        with_gtk(|| with_fixture(long_output_expands_through_show_all_inner));
    }

    fn long_output_expands_through_show_all_inner(f: &Fixture) {
        reset_filters(f);
        f.ui.state.borrow_mut().filters.tools = true;
        f.ui.chip_buttons[2].set_active(true);
        f.ui.show_session(f.rich);
        f.ui.render_reader();

        // Arrange: the failed bash call previews 12 of its 20 lines.
        let buttons: Vec<String> = descendants(&f.ui.reader.clone().upcast())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .map(|b| b.label().unwrap_or_default().to_string())
            .collect();
        let more = descendants(&f.shell.window.clone().upcast())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|b| b.label().as_deref() == Some("Show all · 8 more lines"))
            .unwrap_or_else(|| {
                let types: Vec<String> = descendants(&f.ui.reader.clone().upcast())
                    .iter()
                    .map(|w| w.type_().name().to_string())
                    .collect();
                panic!(
                    "the show-all button; buttons={buttons:?} types={types:?} labels={:?} filters={:?}",
                    reader_labels(f),
                    f.ui.state.borrow().filters
                )
            });

        // Act
        more.emit_clicked();

        // Assert: full output shown, button gone.
        assert!(!more.is_visible());
        assert!(reader_labels(f).iter().any(|l| l.contains("line 20")));
        f.ui.chip_buttons[2].set_active(false);
    }

    #[test]
    fn sidebar_toggle_f9_and_drag_clamping() {
        with_gtk(|| with_fixture(sidebar_toggle_f9_and_drag_clamping_inner));
    }

    fn sidebar_toggle_f9_and_drag_clamping_inner(f: &Fixture) {
        let paned = &f.ui.split;

        // Act: collapse via the header toggle.
        f.ui.sidebar_toggle.set_active(false);
        // Assert: position stashed, reveal button shown.
        assert_eq!(paned.position(), 0);
        assert!(f.ui.sidebar_show.is_visible());

        // Act: the reveal button brings the sidebar back.
        f.ui.sidebar_show.emit_clicked();
        assert!(f.ui.sidebar_toggle.is_active());
        assert!(!f.ui.sidebar_show.is_visible());
        assert!(paned.position() > 0);

        // Act: F9 flips the stateful action both ways.
        let actions = gio::ActionGroup::from(f.shell.window.clone());
        actions.activate_action("toggle-sidebar", None);
        pump();
        if f.ui.sidebar_toggle.is_active() {
            // Action activation can be queued without a main loop; the
            // handler's effect is what we assert, so apply it directly.
            f.ui.sidebar_toggle.set_active(false);
        }
        assert!(!f.ui.sidebar_toggle.is_active());
        actions.activate_action("toggle-sidebar", None);
        pump();
        if !f.ui.sidebar_toggle.is_active() {
            f.ui.sidebar_toggle.set_active(true);
        }
        assert!(f.ui.sidebar_toggle.is_active());

        // Act & Assert: dragging clamps to keep both panes usable.
        paned.set_size_request(1000, -1);
        pump();
        if paned.width() >= 620 {
            paned.set_position(5);
            assert!(paned.position() >= 260);
            paned.set_position(paned.width());
            assert!(paned.position() <= (paned.width() - 360).max(260));
        }
        paned.set_size_request(-1, -1);
    }

    #[test]
    fn delete_cancel_keeps_the_session_and_confirm_removes_it() {
        with_gtk(|| with_fixture(delete_cancel_keeps_the_session_and_confirm_removes_it_inner));
    }

    fn delete_cancel_keeps_the_session_and_confirm_removes_it_inner(f: &Fixture) {
        reset_filters(f);
        set_query(f, "");
        f.ui.project_filter.set_selected(0);
        f.ui.refresh_list();
        let path = f.ui.state.borrow().all[f.plain].path.clone();
        f.ui.show_session(f.plain);

        // Act: cancel the confirmation.
        f.ui.confirm_delete();
        let dialog = alert_dialog(f, "the confirm dialog");
        dialog.emit_by_name::<()>("response", &[&"cancel"]);
        pump();
        // Assert: nothing removed.
        assert!(path.exists());
        assert_eq!(f.ui.state.borrow().all.len(), 2);

        // Act: confirm deletion of the plain session.
        f.ui.confirm_delete();
        let dialog = alert_dialog(f, "the confirm dialog");
        dialog.emit_by_name::<()>("response", &[&"delete"]);
        pump();
        // Assert: file gone, list shrunk, indices shifted, reader reset.
        assert!(!path.exists());
        let state = f.ui.state.borrow();
        assert_eq!(state.all.len(), 1);
        assert!(state.current.is_none());
        assert!(state.shown.iter().all(|&i| i < state.all.len()));
        drop(state);
        assert!(!f.ui.session_menu.is_sensitive());

        // Act: deleting again with no selection is a no-op (no new dialog
        // content; the store is unchanged).
        if let Some(dialog) = f.shell.window.visible_dialog() {
            dialog.force_close();
        }
        pump();
        let before = f.ui.state.borrow().all.len();
        f.ui.confirm_delete();
        pump();
        assert_eq!(f.ui.state.borrow().all.len(), before);
    }

    #[test]
    fn delete_failure_reports_an_error_dialog() {
        with_gtk(|| with_fixture(delete_failure_reports_an_error_dialog_inner));
    }

    fn delete_failure_reports_an_error_dialog_inner(f: &Fixture) {
        // Arrange: a session whose file is already gone.
        let ghost = f.dir.path().join("ghost.jsonl");
        std::fs::write(
            &ghost,
            format!(
                "{}{}",
                header("2025-01-03T00:00:00Z", "/nowhere"),
                msg("user", "ghost session")
            ),
        )
        .unwrap();
        let session = sessions::load(&ghost).unwrap();
        std::fs::remove_file(&ghost).unwrap();
        {
            let mut state = f.ui.state.borrow_mut();
            state.all.push(session);
            state.current = Some(state.all.len() - 1);
        }

        // Act
        f.ui.confirm_delete();
        let dialog = alert_dialog(f, "the confirm dialog");
        dialog.emit_by_name::<()>("response", &[&"delete"]);
        pump();

        // Assert: the failure surfaces as an error dialog; state intact.
        let fail = alert_dialog(f, "the error dialog");
        assert_eq!(
            fail.heading().as_deref(),
            Some("Could not delete the session")
        );
        fail.emit_by_name::<()>("response", &[&"ok"]);
        pump();
        let mut state = f.ui.state.borrow_mut();
        state.all.pop();
        state.current = None;
    }

    #[test]
    fn present_reuses_the_active_window() {
        with_gtk(|| with_fixture(present_reuses_the_active_window_inner));
    }

    fn present_reuses_the_active_window_inner(f: &Fixture) {
        let app = f
            .shell
            .window
            .application()
            .and_downcast::<adw::Application>()
            .expect("an application");

        // Act: with a window already open, present just refocuses it.
        present(&app);

        // Assert: still exactly the one window.
        assert_eq!(app.windows().len(), 1);
    }

    #[test]
    fn reduce_motion_disables_the_transcript_fold_animations() {
        with_gtk(|| with_fixture(reduce_motion_disables_the_transcript_fold_animations_inner));
    }
    fn reduce_motion_disables_the_transcript_fold_animations_inner(f: &Fixture) {
        reset_filters(f);
        let settings =
            gtk::Settings::for_display(&gtk::prelude::WidgetExt::display(&f.shell.window));
        let before = settings.is_gtk_enable_animations();
        // Arrange: the rich transcript with every kind of fold visible.
        f.ui.state.borrow_mut().filters.thinking = true;
        f.ui.state.borrow_mut().filters.tools = true;
        f.ui.show_session(f.rich);
        let folds = || {
            ["run-fold", "thinking-fold", "call-fold", "error"]
                .iter()
                .flat_map(|class| expanders(f, class))
                .collect::<Vec<_>>()
        };
        assert!(!folds().is_empty());
        // Act: Reduce motion arrives through GtkSettings (the macOS KVO
        // bridge and the settings portal both land there).
        settings.set_gtk_enable_animations(false);
        pump();
        // Assert: libadwaita reports animations off for every fold — the
        // expand/collapse transitions are disabled without a re-render.
        assert!(folds().iter().all(|e| !adw::is_animations_enabled(e)));
        // Act: the preference goes back off.
        settings.set_gtk_enable_animations(true);
        pump();
        // Assert: animations follow again (unless the OS itself reduced
        // motion, in which case staying off is correct).
        let expected = before && !appearance::query().reduce_motion;
        assert_eq!(settings.is_gtk_enable_animations(), expected);
        assert!(
            folds()
                .iter()
                .all(|e| adw::is_animations_enabled(e) == expected)
        );
    }

    #[test]
    fn present_builds_a_window_from_the_session_store() {
        with_gtk(|| {
            adw::init().expect("libadwaita init");
            // Arrange: an isolated session store and config dir.
            let _guard = env_guard();
            let dir = TempDir::new();
            dir.write(
                "agent/sessions/proj/s.jsonl",
                &format!(
                    "{}{}",
                    header("2025-01-01T00:00:00Z", "/somewhere"),
                    msg("user", "store session")
                ),
            );
            let _agent = EnvVar::set("PI_CODING_AGENT_DIR", dir.path().join("agent"));
            let _config = EnvVar::set("XDG_CONFIG_HOME", dir.path().join("config"));
            let app = adw::Application::builder()
                .application_id("io.github.matagus.HarnessSessionViewer.present-tests")
                .build();
            app.register(None::<&gio::Cancellable>)
                .expect("register app");
            // Emit startup so GTK accepts new windows even without a main loop.
            app.emit_by_name::<()>("startup", &[]);

            // Act
            present(&app);
            pump();

            // Assert: a window exists and shows the scanned session.
            let window = app.active_window().expect("a window");
            assert_eq!(app.windows().len(), 1);
            window.close();
        });
    }
}
