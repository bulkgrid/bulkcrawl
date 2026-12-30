//! Plain-text rendering matching the reference HTML text converter.
use super::{Node, space, trim};

const PARAGRAPHS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "main",
    "nav",
    "ol",
    "p",
    "section",
    "ul",
];
fn hidden(n: &Node) -> bool {
    ["head", "script", "style", "noscript", "template"].contains(&n.name.as_str())
        || n.attr("hidden").is_some()
        || n.attr("aria-hidden") == Some("true")
}
fn collapse(s: &str) -> String {
    let mut out = String::new();
    let mut previous = false;
    for c in s.chars() {
        if space(c) {
            if !previous {
                out.push(' ');
            }
            previous = true;
        } else {
            out.push(c);
            previous = false;
        }
    }
    out
}
fn visible_text(n: &Node) -> String {
    if hidden(n) || n.node_type == 8 {
        return String::new();
    }
    if n.node_type == 3 {
        return n.value.to_string();
    }
    n.children.iter().map(visible_text).collect()
}
fn boundary(s: &str) -> &str {
    s.trim_matches([' ', '\n'])
}
pub(super) fn colspan(n: &Node) -> usize {
    // JavaScript parseInt accepts a sign and a decimal prefix, then clamps 1..100.
    let raw = n.attr("colspan").unwrap_or("1").trim_start_matches(space);
    if raw.starts_with('-') {
        return 1;
    }
    let digits = raw
        .strip_prefix('+')
        .unwrap_or(raw)
        .chars()
        .take_while(char::is_ascii_digit);
    let mut value = 0usize;
    for c in digits {
        value = (value * 10 + c.to_digit(10).unwrap() as usize).min(100);
    }
    value.clamp(1, 100)
}
fn render(n: &Node) -> String {
    if hidden(n) || n.node_type == 8 {
        return String::new();
    }
    if n.node_type == 3 {
        return collapse(&n.value);
    }
    if n.name == "svg"
        && let Some(labels) = super::diagram::labels(n)
    {
        return collapse(&labels);
    }
    match n.name.as_str() {
        "br" => return "\n".into(),
        "hr" => return "\n\n".into(),
        "pre" => {
            return format!(
                "\n\n{}\n\n",
                visible_text(n).replace("\r\n", "\n").replace('\r', "\n")
            );
        }
        "tr" => {
            let cells: String = n
                .children
                .iter()
                .filter(|c| ["td", "th"].contains(&c.name.as_str()))
                .map(render)
                .collect();
            return format!("{}\n", cells.strip_suffix('\t').unwrap_or(&cells));
        }
        _ => {}
    }
    let omit_space =
        ["ul", "ol", "dl", "table", "thead", "tbody", "tfoot"].contains(&n.name.as_str());
    let content: String = n
        .children
        .iter()
        .filter(|c| !omit_space || c.node_type != 3 || !trim(&c.value).is_empty())
        .map(render)
        .collect();
    match n.name.as_str() {
        "td" | "th" => format!("{}{}", trim(&collapse(&content)), "\t".repeat(colspan(n))),
        "table" => format!("\n\n{}\n\n", boundary(&content)),
        "select" => format!("\n{}\n", boundary(&content)),
        "li" | "option" | "dt" | "dd" => format!("{}\n", trim(&content)),
        tag if PARAGRAPHS.contains(&tag) => format!("\n\n{}\n\n", boundary(&content)),
        _ => content,
    }
}
pub fn text(root: &Node) -> String {
    let raw = render(root);
    // Match the reference's ordered replacements: strip spaces before LF first,
    // then collapse runs of newlines (including runs separated by those spaces).
    let without_trailing_spaces = raw
        .split('\n')
        .map(|line| line.trim_end_matches(' '))
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = String::new();
    let mut newlines = 0;
    for c in without_trailing_spaces.chars() {
        if c == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(c);
            }
        } else {
            newlines = 0;
            out.push(c);
        }
    }
    boundary(&out).to_owned()
}
