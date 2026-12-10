//! Rendering markdown as native GTK widgets: headings get `title-N` classes,
//! code blocks are framed monospace boxes, tables are grids, links open in
//! the browser. No webview, no GtkSourceView; just labels and boxes.

use gtk::{gio, glib, prelude::*};
use gtk4 as gtk;
use markdown::mdast::Node;

/// Appends the rendered form of `source` to `container`.
pub fn render_into(container: &gtk::Box, source: &str) {
    let options = markdown::Options::gfm();
    let Ok(tree) = markdown::to_mdast(source, &options.parse) else {
        container.append(&paragraph(source));
        return;
    };
    for node in tree.children().map(Vec::as_slice).unwrap_or_default() {
        if let Some(widget) = block(node) {
            container.append(&widget);
        }
    }
}

/// One block-level node as a widget, or `None` for nodes we ignore.
fn block(node: &Node) -> Option<gtk::Widget> {
    let widget: gtk::Widget = match node {
        Node::Paragraph(p) => paragraph(&inline_children(&p.children)).upcast(),
        Node::Heading(h) => {
            let label = gtk::Label::builder()
                .label(inline_children(&h.children))
                .use_markup(true)
                .wrap(true)
                .xalign(0.0)
                .selectable(true)
                .css_classes([format!("title-{}", h.depth.clamp(1, 4))])
                .build();
            connect_links(&label);
            label.upcast()
        }
        Node::Code(code) => code_block(&code.value).upcast(),
        Node::Blockquote(q) => {
            let inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
            for child in &q.children {
                if let Some(w) = block(child) {
                    inner.append(&w);
                }
            }
            inner.add_css_class("md-quote");
            inner.upcast()
        }
        Node::List(list) => {
            let inner = gtk::Box::new(gtk::Orientation::Vertical, 4);
            for (i, item) in list.children.iter().enumerate() {
                let Node::ListItem(item) = item else { continue };
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let marker = if list.ordered {
                    format!("{}.", list.start.unwrap_or(1) + i as u32)
                } else {
                    "•".to_string()
                };
                row.append(
                    &gtk::Label::builder()
                        .label(marker)
                        .valign(gtk::Align::Start)
                        .css_classes(["dim-label"])
                        .build(),
                );
                let body = gtk::Box::new(gtk::Orientation::Vertical, 4);
                for child in &item.children {
                    if let Some(w) = block(child) {
                        body.append(&w);
                    }
                }
                row.append(&body);
                inner.append(&row);
            }
            inner.add_css_class("md-list");
            inner.upcast()
        }
        Node::Table(table) => table_widget(table).upcast(),
        Node::ThematicBreak(_) => gtk::Separator::new(gtk::Orientation::Horizontal).upcast(),
        // Raw HTML and definitions have no useful visual form here.
        _ => return None,
    };
    Some(widget)
}

/// A selectable, wrapping paragraph with Pango markup.
fn paragraph(markup: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(markup)
        .use_markup(true)
        .wrap(true)
        .xalign(0.0)
        .selectable(true)
        .build();
    connect_links(&label);
    label
}

/// Opens activated links in the default browser; only http/https are
/// allowed, everything else is swallowed without launching anything.
pub fn connect_links(label: &gtk::Label) {
    label.connect_activate_link(|label, uri| {
        if uri.starts_with("http://") || uri.starts_with("https://") {
            let window = label.root().and_downcast::<gtk::Window>();
            gtk::UriLauncher::new(uri).launch(window.as_ref(), None::<&gio::Cancellable>, |_| {});
        }
        glib::Propagation::Stop
    });
}

/// Whether `url` is a plain web URL we are willing to open.
fn is_web_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// A fenced code block: monospace text on a framed, tinted background.
fn code_block(code: &str) -> gtk::ScrolledWindow {
    let label = gtk::Label::builder()
        .label(code)
        .xalign(0.0)
        .selectable(true)
        .css_classes(["monospace", "md-code"])
        .build();
    gtk::ScrolledWindow::builder()
        .child(&label)
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .css_classes(["md-code-frame"])
        .build()
}

/// A GFM table as a grid of labels with a dim header row.
fn table_widget(table: &markdown::mdast::Table) -> gtk::Grid {
    let grid = gtk::Grid::builder()
        .column_spacing(16)
        .row_spacing(4)
        .css_classes(["md-table"])
        .build();
    for (r, row) in table.children.iter().enumerate() {
        let markdown::mdast::Node::TableRow(row) = row else {
            continue;
        };
        for (c, cell) in row.children.iter().enumerate() {
            let markdown::mdast::Node::TableCell(cell) = cell else {
                continue;
            };
            let mut classes = vec!["md-cell"];
            if r == 0 {
                classes.push("heading");
            }
            let cell_label = gtk::Label::builder()
                .label(inline_children(&cell.children))
                .use_markup(true)
                .wrap(true)
                .xalign(0.0)
                .css_classes(classes)
                .build();
            connect_links(&cell_label);
            grid.attach(&cell_label, c as i32, r as i32, 1, 1);
        }
    }
    grid
}

/// Inline nodes to Pango markup. Text is escaped; styling becomes tags.
fn inline_children(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        out.push_str(&inline(node));
    }
    out
}

fn inline(node: &Node) -> String {
    match node {
        Node::Text(t) => autolink(&t.value),
        Node::InlineCode(c) => format!("<tt>{}</tt>", escape(&c.value)),
        Node::Strong(s) => format!("<b>{}</b>", inline_children(&s.children)),
        Node::Emphasis(e) => format!("<i>{}</i>", inline_children(&e.children)),
        Node::Delete(d) => format!("<s>{}</s>", inline_children(&d.children)),
        Node::Link(l) if is_web_url(&l.url) => format!(
            "<a href=\"{}\">{}</a>",
            escape(&l.url),
            link_children(&l.children)
        ),
        // Non-web schemes (file:, javascript:, …) render as plain text.
        Node::Link(l) => link_children(&l.children),
        Node::Break(_) => "\n".to_string(),
        Node::Image(i) => format!("<i>[image: {}]</i>", escape(&i.alt)),
        // Footnotes, HTML and the rest fall back to their children or text.
        other => match other.children() {
            Some(children) => inline_children(children),
            None => String::new(),
        },
    }
}

fn escape(text: &str) -> String {
    gtk::glib::markup_escape_text(text).to_string()
}

/// Link labels: styled like other inlines but never autolinked again,
/// since GFM already turns bare URLs inside them into nested links.
fn link_children(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        out.push_str(&match node {
            Node::Text(t) => escape(&t.value),
            other => inline(other),
        });
    }
    out
}

/// Turns bare http/https URLs in plain text into Pango links. Only ever
/// called on `Text` nodes, so code spans and code blocks stay untouched.
pub fn autolink(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(pos) = find_url_start(rest) {
        // Skip matches glued to a word, e.g. "xhttps://".
        let boundary = rest[..pos]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let end = url_end(&rest[pos..]);
        if boundary && end > 0 {
            out.push_str(&escape(&rest[..pos]));
            let url = &rest[pos..pos + end];
            out.push_str(&format!("<a href=\"{0}\">{0}</a>", escape(url)));
            rest = &rest[pos + end..];
        } else {
            let skip = pos + 4;
            out.push_str(&escape(&rest[..skip]));
            rest = &rest[skip..];
        }
    }
    out.push_str(&escape(rest));
    out
}

/// Next byte offset where an http(s):// URL begins, if any.
fn find_url_start(text: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(p) = text[from..].find("http") {
        let pos = from + p;
        if text[pos..].starts_with("http://") || text[pos..].starts_with("https://") {
            return Some(pos);
        }
        from = pos + 4;
    }
    None
}

/// Length of the URL at the start of `text`: stops at whitespace and
/// trims trailing punctuation that likely belongs to the sentence.
fn url_end(text: &str) -> usize {
    let raw = text.find(char::is_whitespace).unwrap_or(text.len());
    let mut url = &text[..raw];
    while let Some(stripped) = url.strip_suffix(['.', ',', ';', ':', '!', '?']) {
        url = stripped;
    }
    // Drop unmatched closing brackets/quotes: "(see https://x.y)" etc.
    for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
        while url.ends_with(close) && url.matches(close).count() > url.matches(open).count() {
            url = &url[..url.len() - 1];
        }
    }
    url.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_markup_escapes_and_styles() {
        let tree = markdown::to_mdast(
            "a < b **bold** `code` [link](https://x.y)",
            &markdown::Options::gfm().parse,
        )
        .unwrap();
        let Node::Root(root) = tree else { panic!() };
        let Node::Paragraph(p) = &root.children[0] else {
            panic!()
        };
        let markup = inline_children(&p.children);
        assert_eq!(
            markup,
            "a &lt; b <b>bold</b> <tt>code</tt> <a href=\"https://x.y\">link</a>"
        );
    }

    #[test]
    fn autolink_wraps_bare_urls_and_escapes() {
        assert_eq!(
            autolink("see https://x.y/a?b=1&c=2 now"),
            "see <a href=\"https://x.y/a?b=1&amp;c=2\">https://x.y/a?b=1&amp;c=2</a> now"
        );
        assert_eq!(
            autolink("http://a.b and https://c.d"),
            "<a href=\"http://a.b\">http://a.b</a> and <a href=\"https://c.d\">https://c.d</a>"
        );
    }

    #[test]
    fn autolink_trims_sentence_punctuation() {
        assert_eq!(
            autolink("go to https://x.y."),
            "go to <a href=\"https://x.y\">https://x.y</a>."
        );
        assert_eq!(
            autolink("(see https://x.y)"),
            "(see <a href=\"https://x.y\">https://x.y</a>)"
        );
        // Balanced parens stay part of the URL.
        assert_eq!(
            autolink("https://x.y/a_(b)"),
            "<a href=\"https://x.y/a_(b)\">https://x.y/a_(b)</a>"
        );
    }

    #[test]
    fn autolink_ignores_non_web_and_glued_text() {
        assert_eq!(autolink("ftp://x.y file:///tmp"), "ftp://x.y file:///tmp");
        assert_eq!(autolink("xhttps://x.y"), "xhttps://x.y");
        assert_eq!(autolink("no urls here"), "no urls here");
    }

    #[test]
    fn code_spans_are_not_linkified() {
        let tree = markdown::to_mdast(
            "`https://x.y` and https://x.y",
            &markdown::Options::gfm().parse,
        )
        .unwrap();
        let Node::Root(root) = tree else { panic!() };
        let Node::Paragraph(p) = &root.children[0] else {
            panic!()
        };
        let markup = inline_children(&p.children);
        assert_eq!(
            markup,
            "<tt>https://x.y</tt> and <a href=\"https://x.y\">https://x.y</a>"
        );
    }

    #[test]
    fn non_web_links_render_as_plain_text() {
        let tree = markdown::to_mdast(
            "[click](javascript:alert(1)) [ok](https://x.y)",
            &markdown::Options::gfm().parse,
        )
        .unwrap();
        let Node::Root(root) = tree else { panic!() };
        let Node::Paragraph(p) = &root.children[0] else {
            panic!()
        };
        assert_eq!(
            inline_children(&p.children),
            "click <a href=\"https://x.y\">ok</a>"
        );
    }
}
