//! The main window: session sidebar and a transcript reader.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk4::gio;
use libadwaita as adw;
use libadwaita::prelude::*;

use harness_session_viewer::{markdown_view, paths, sessions};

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
.call-rule {
  background: alpha(currentColor, 0.09);
  min-height: 1px;
}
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

fn build_ui(all: Vec<sessions::Session>, projects: Vec<String>) -> Ui {
    let (sidebar_toolbar, sidebar_toggle, search, project_filter, list, jumps) =
        build_sidebar(&projects);

    // Reader: transcript items stacked in a scrollable column.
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
        let mut current: Vec<String> = Vec::new();
        let mut child = self.tool_checks.first_child();
        while let Some(c) = child {
            if let Ok(check) = c.clone().downcast::<gtk::CheckButton>() {
                current.push(check.label().map(String::from).unwrap_or_default());
            }
            child = c.next_sibling();
        }
        if current == names {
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
        if self.rebuild_tool_checks(&transcript::tool_names(&items), filters)
            && let Some(ui) = self.weak_self.borrow().as_ref().and_then(|w| w.upgrade())
        {
            connect_tool_checks(&ui);
        }
        let mut shown_any = false;
        for item in &items {
            let mut jump_target: Option<(String, gtk::Widget)> = None;
            let widget = match item {
                Item::Prompt { text, images } if filters.prompts => {
                    let w = prompt_widget(text, *images);
                    jump_target = Some((sessions::squeeze_line(text), w.clone()));
                    w
                }
                Item::Thinking { text } if filters.thinking => thinking_widget(text),
                // Final answers always show; the Narration chip controls
                // only the progress prose between tool calls.
                Item::Text { text, final_answer } if *final_answer || filters.narration => {
                    let block = gtk::Box::new(gtk::Orientation::Vertical, 10);
                    markdown_view::render_into(&block, text);
                    block.upcast()
                }
                // With Tools off the whole run disappears; otherwise hidden
                // tools still leave their fold, and errors stay pinned.
                Item::Run(run) if filters.tools => {
                    let shown = transcript::Run {
                        calls: run
                            .calls
                            .iter()
                            .filter(|c| !filters.hidden_tools.contains(&c.call.name))
                            .cloned()
                            .collect(),
                    };
                    if shown.calls.is_empty() || (filters.errors_only && shown.failures() == 0) {
                        continue;
                    }
                    run_widget(&shown)
                }
                _ => continue,
            };
            // A hairline between visible transcript parts only; filtered-out
            // items must not leave stray rules behind.
            if shown_any {
                self.reader.append(&item_rule());
            }
            self.reader.append(&widget);
            if let Some((label, target)) = jump_target {
                self.add_jump(&label, &target);
            }
            shown_any = true;
        }
        if !shown_any {
            self.reader.append(
                &gtk::Label::builder()
                    .label("This session has no conversation yet.")
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
    }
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
    let mut label = format!("You · {}", sessions::squeeze_line(text));
    if images > 0 {
        label.push_str(&format!(
            " · {images} image{}",
            if images == 1 { "" } else { "s" }
        ));
    }
    let heading = gtk::Label::builder()
        .label(markdown_view::autolink(&label))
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
    let mut label = format!("⚙ {}", call.call.name);
    if !call.call.key_arg.is_empty() {
        label.push_str(&format!(" · {}", call.call.key_arg));
    }
    if let Some(ms) = call.duration_ms {
        label.push_str(&format!(" · {}", transcript::human_ms(ms)));
    }
    let expander = gtk::Expander::builder()
        .label(label)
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
    use crate::test_util::{EnvVar, env_guard};

    /// True when this thread may initialise GTK: anywhere but macOS,
    /// which only allows it on the process main thread — and `cargo test`
    /// runs every test on a spawned thread.
    fn gtk_init_allowed_here() -> bool {
        #[cfg(target_os = "macos")]
        {
            #[link(name = "System")]
            unsafe extern "C" {
                fn pthread_main_np() -> std::ffi::c_int;
            }
            unsafe { pthread_main_np() == 1 }
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    #[test]
    fn project_dropdown_shows_tilde_paths_and_trims_the_left() {
        if !gtk_init_allowed_here() {
            eprintln!("skipped: GTK init needs the main thread on macOS");
            return;
        }
        if gtk::init().is_err() {
            eprintln!("skipped: no display available (headless runner)");
            return;
        }
        // Arrange
        let _guard = env_guard();
        let _home = EnvVar::set("HOME", "/Users/me");
        let items: Vec<String> = ["All projects", "/Users/me/Projects/app"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let display_items: Vec<String> = items.iter().map(|p| sessions::tilde_path(p)).collect();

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
    }
}
