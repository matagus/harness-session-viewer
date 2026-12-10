//! Rendering markdown as native GTK widgets: headings get `title-N` classes,
//! code blocks are framed monospace boxes, tables are grids, links open in
//! the browser. No webview, no GtkSourceView; just labels and boxes.

use gtk4 as gtk;
use gtk::prelude::*;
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
    gtk::Label::builder()
        .label(markup)
        .use_markup(true)
        .wrap(true)
        .xalign(0.0)
        .selectable(true)
        .build()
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
            grid.attach(
                &gtk::Label::builder()
                    .label(inline_children(&cell.children))
                    .use_markup(true)
                    .wrap(true)
                    .xalign(0.0)
                    .css_classes(classes)
                    .build(),
                c as i32,
                r as i32,
                1,
                1,
            );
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
        Node::Text(t) => escape(&t.value),
        Node::InlineCode(c) => format!("<tt>{}</tt>", escape(&c.value)),
        Node::Strong(s) => format!("<b>{}</b>", inline_children(&s.children)),
        Node::Emphasis(e) => format!("<i>{}</i>", inline_children(&e.children)),
        Node::Delete(d) => format!("<s>{}</s>", inline_children(&d.children)),
        Node::Link(l) => format!(
            "<a href=\"{}\">{}</a>",
            escape(&l.url),
            inline_children(&l.children)
        ),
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
}