use super::{Node, trim};
use regex::Regex;
use std::sync::LazyLock;
#[cfg(test)]
thread_local! { pub(crate) static CONVERSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
fn block(tag: &str) -> bool {
    [
        "address",
        "article",
        "aside",
        "blockquote",
        "body",
        "caption",
        "center",
        "dd",
        "details",
        "dialog",
        "dir",
        "div",
        "dl",
        "dt",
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
        "hgroup",
        "hr",
        "html",
        "legend",
        "li",
        "main",
        "menu",
        "nav",
        "ol",
        "p",
        "pre",
        "section",
        "summary",
        "table",
        "tbody",
        "td",
        "tfoot",
        "th",
        "thead",
        "tr",
        "ul",
    ]
    .contains(&tag)
}
fn join(a: &mut String, b: String) {
    // When the child is the only substantial content, take its buffer.
    if a.is_empty() && !b.starts_with("\n\n\n") {
        *a = b;
        return;
    }
    let x = a.chars().rev().take_while(|c| *c == '\n').count();
    let y = b.chars().take_while(|c| *c == '\n').count();
    a.truncate(a.len() - x);
    a.push_str(&"\n\n"[..x.max(y).min(2)]);
    a.push_str(&b[y..]);
}
fn escaped(s: &str) -> String {
    let mut text = String::with_capacity(s.len());
    let mut start = 0;
    for (i, b) in s.bytes().enumerate() {
        if matches!(b, b'\\' | b'*' | b'[' | b']' | b'_' | b'\x60') {
            text.push_str(&s[start..i]);
            text.push('\\');
            start = i;
        }
    }
    text.push_str(&s[start..]);
    // The remaining rules are anchored to a line start. Keep the regex
    // path for non-ASCII digits, multiline text and potential list markers.
    if !text.contains('\n')
        && text.as_bytes().first().is_none_or(|b| {
            b.is_ascii() && !b.is_ascii_digit() && !matches!(*b, b'-' | b'+' | b'=' | b'#' | b'>')
        })
    {
        return text;
    }
    let mut s = text;
    static ESCAPES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"^-", "\\-"),
            (r"(?m)^\+ ", "\\+ "),
            (r"(?m)^(=+)", "\\$1"),
            (r"(?m)^(#{1,6}) ", "\\$1 "),
            (r"^>", "\\>"),
            (r"(?m)^(\d+)\. ", "$1\\. "),
        ]
        .into_iter()
        .map(|(p, r)| (Regex::new(p).unwrap(), r))
        .collect()
    });
    for (pattern, replacement) in ESCAPES.iter() {
        if let std::borrow::Cow::Owned(changed) = pattern.replace_all(&s, *replacement) {
            s = changed;
        }
    }
    s
}
// A byline or event label can use a block wrapper for its inline content.
// Only join a complete, explicitly separated time row. A paragraph, list
// or hard break inside either field still needs its own line.
fn time_separator<'a>(left: &Node, separator: &'a Node, right: &Node) -> Option<&'a str> {
    fn inline_only(n: &Node) -> bool {
        n.children
            .iter()
            .all(|c| !block(&c.name) && c.name != "br" && inline_only(c))
    }
    if !matches!(
        (left.name.as_str(), right.name.as_str()),
        ("div", "time") | ("time", "div")
    ) {
        return None;
    }
    let text = match separator.children.as_slice() {
        [] if separator.node_type == 3 => separator,
        [text] if separator.name == "span" && text.node_type == 3 => text,
        _ => return None,
    };
    let marker = trim(&text.value);
    (matches!(marker, "-" | "–" | "—" | "·" | "•" | "|") && inline_only(left) && inline_only(right))
        .then_some(marker)
}

fn children<'a>(n: &'a Node, pre: bool, refs: &mut CodeReferences<'a>) -> String {
    if let [text] = n.children.as_slice()
        && text.node_type == 3
        && !pre
        && !super::heading(&n.name)
    {
        return escaped(&text.value);
    }
    if !pre
        && let [left, separator, right] = n.children.as_slice()
        && let Some(marker) = time_separator(left, separator, right)
    {
        let left = children(left, false, refs);
        let right = children(right, false, refs);
        return match (trim(&left), trim(&right)) {
            ("", text) | (text, "") => text.to_owned(),
            (left, right) => format!("{left} {marker} {right}"),
        };
    }
    let mut out = String::new();
    let mut permalink = None;
    for (i, c) in n.children.iter().enumerate() {
        let mut value = render(c, pre, &n.name, refs);
        // The link may be nested inside a wrapper. Label an empty permalink
        // with its heading, without introducing the URL into the title.
        if super::heading(&n.name)
            && permalink.is_none()
            && let Some(href) = trim(&value)
                .strip_prefix("[](")
                .and_then(|v| v.strip_suffix(')'))
            && !href.contains("](")
        {
            permalink = Some(href.to_owned());
            continue;
        }
        if c.name == "a"
            && n.children
                .get(i + 1)
                .is_some_and(|n| n.name == "a" && n.attr("href").is_some())
        {
            let end = value.trim_end_matches(super::space).len();
            value.insert(end, '\n');
        }
        // Avatars and icons often repeat their label in adjacent text.
        if c.name == "img"
            && value.starts_with("![")
            && let Some(next) = n.children.get(i + 1)
            && next.node_type == 3
            && next.value.starts_with(char::is_alphanumeric)
            && c.attr("alt")
                .is_some_and(|alt| trim(alt) == trim(&next.value))
        {
            value.push(' ');
        }
        // A separate permalink next to a title is often positioned with CSS.
        // Do not fuse its accessible label with the following identifier.
        if c.name == "a"
            && c.attr("href").is_some_and(|href| href.contains('#'))
            && c.children.iter().any(|child| child.name == "svg")
            && n.children.get(i + 1).is_some_and(|next| {
                matches!(next.name.as_str(), "span" | "code" | "strong" | "em")
                    || next.node_type == 3 && next.value.starts_with(char::is_alphanumeric)
            })
        {
            value.push(' ');
        }
        join(&mut out, value);
    }
    if let Some(href) = permalink {
        let label = trim(&out);
        if label.is_empty() {
            return out;
        }
        if label.contains("](") {
            return format!("{label} []({href})");
        }
        return format!("[{label}]({href})");
    }
    out
}
fn fenced(value: &str, language: &str) -> String {
    let value = value.strip_suffix('\n').unwrap_or(value);
    let language = if language
        .chars()
        .all(|c| c.is_alphanumeric() || "+#._-".contains(c))
    {
        language
    } else {
        ""
    };
    // A closing fence may be indented. Size it in one pass, even for long
    // runs of backticks in a Markdown example.
    let longest = value
        .lines()
        .map(|line| line.trim_start().bytes().take_while(|b| *b == b'`').count())
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(3.max(longest + 1));
    format!("\n\n{fence}{language}\n{value}\n{fence}\n\n")
}

// Keep symbol links out of literal examples and deduplicate them across
// examples so they don't interrupt the surrounding prose.
#[derive(Default)]
struct CodeReferences<'a> {
    seen: std::collections::HashSet<&'a str>,
    links: Vec<String>,
}

fn preformatted<'a>(n: &'a Node, refs: &mut CodeReferences<'a>) -> String {
    fn write<'a>(node: &'a Node, out: &mut String, refs: &mut CodeReferences<'a>) {
        match node.node_type {
            3 => {
                out.push_str(&node.value);
                return;
            }
            1 => {}
            _ => return,
        }
        if matches!(
            node.name.as_str(),
            "button" | "script" | "style" | "svg" | "template"
        ) || node.attr("hidden").is_some()
        {
            return;
        }
        if node.name == "br" {
            out.push('\n');
            return;
        }
        let offset = out.len();
        let mut previous_line = false;
        for child in &node.children {
            let line = child.name == "div"
                || child.name == "span"
                    && child.attr("class").is_some_and(|s| {
                        s.split_ascii_whitespace()
                            .any(|token| matches!(token, "line" | "block" | "code-line"))
                    });
            if line && previous_line {
                out.push('\n');
            }
            let start = out.len();
            write(child, out, refs);
            previous_line = line && !out[start..].ends_with('\n');
        }
        if node.name == "a"
            && let Some(href) = node.attr("href").map(trim)
        {
            let label = trim(&out[offset..]);
            // Ignore line number anchors and non-document links.
            if label.is_empty()
                || label.contains(['\n', '\r'])
                || label.bytes().all(|b| b.is_ascii_digit())
                || href.is_empty()
                || href.starts_with('#')
                || href.contains(['<', '>', '\n', '\r', '\\'])
                || href
                    .split(['/', '?', '#'])
                    .next()
                    .is_some_and(|s| s.contains(':'))
                    && !href.starts_with("https://")
                    && !href.starts_with("http://")
                || !refs.seen.insert(href)
            {
                return;
            }
            refs.links.push(format!("[{}](<{href}>)", escaped(label)));
        }
    }
    let code = n.children.iter().find(|c| c.name == "code");
    let language = code
        .into_iter()
        .chain([n])
        .filter_map(|el| el.attr("class"))
        .flat_map(str::split_ascii_whitespace)
        .find_map(|s| {
            s.strip_prefix("language-")
                .or_else(|| s.strip_prefix("lang-"))
        })
        .or_else(|| code.and_then(|el| el.attr("data-language")))
        .or_else(|| n.attr("data-language"))
        .unwrap_or("");
    let mut value = String::new();
    write(n, &mut value, refs);
    if value.trim().is_empty() {
        return String::new();
    }
    fenced(&value, language)
}

fn render<'a>(n: &'a Node, pre: bool, parent: &str, refs: &mut CodeReferences<'a>) -> String {
    if n.node_type == 3 {
        return if pre {
            n.value.to_string()
        } else {
            escaped(&n.value)
        };
    }
    if n.node_type != 1 {
        return children(n, pre, refs);
    }
    let tag = n.name.as_str();
    // Preserve intentionally formatted prose in PRE. Plain, highlighted and
    // CODE-wrapped examples are literal, including prompts and indentation.
    if tag == "pre"
        && !n
            .children
            .iter()
            .any(|c| matches!(c.name.as_str(), "b" | "i" | "em" | "strong" | "u"))
    {
        return preformatted(n, refs);
    }
    let mut content = if matches!(tag, "ul" | "ol" | "table") {
        String::new()
    } else {
        children(n, pre || tag == "code", refs)
    };
    let text = trim(&content);
    if tag == "template" {
        return String::new();
    }
    match tag {
        "br" => "\n\n".into(),
        "hr" => "\n\n* * *\n\n".into(),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let text = content
                .lines()
                .map(trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if text.is_empty() {
                String::new()
            } else {
                format!(
                    "\n{} {text}\n\n",
                    "#".repeat(tag.as_bytes()[1] as usize - b'0' as usize)
                )
            }
        }
        "strong" | "b" => inline(&content, "**"),
        "em" | "i" => inline(&content, "*"),
        "del" | "s" => inline(&content, "~"),
        "a" => {
            let Some(href) = n.attr("href").filter(|s| !s.is_empty()) else {
                return content;
            };
            let href = trim(href);
            if href.is_empty() || super::data_url(href) {
                return content;
            }
            if text.is_empty() {
                if super::heading(parent) || href.contains('#') {
                    return format!("[]({href})");
                }
                // Image maps and stretched card links often have no visible
                // label. Never manufacture prose from their destination.
                return [n.attr("aria-label"), n.attr("title")]
                    .into_iter()
                    .flatten()
                    .map(trim)
                    .find(|label| !label.is_empty() && *label != href)
                    .map(|label| format!("[{}]({href})", escaped(label)))
                    .unwrap_or_default();
            }
            if content.contains('\n') {
                let parts: Vec<_> = content
                    .lines()
                    .map(trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                if !parts.iter().any(|part| part.starts_with('#'))
                    && parts.join(" ").encode_utf16().count() <= 80
                {
                    format!("[{}]({href})", parts.join(" - "))
                } else {
                    // A long linked card already has a label. Keep its title
                    // linked without injecting the URL into the reading text.
                    let label = parts
                        .iter()
                        .position(|line| !line.starts_with("!["))
                        .unwrap_or(0);
                    let mut card = String::new();
                    for (i, line) in parts.iter().enumerate() {
                        if i > 0 {
                            card.push_str("\n\n");
                        }
                        if i == label {
                            let title = line.trim_start_matches('#').trim_start();
                            card.push_str(&line[..line.len() - title.len()]);
                            card.push_str(&format!("[{title}]({href})"));
                        } else {
                            card.push_str(line);
                        }
                    }
                    format!("\n\n{card}\n\n")
                }
            } else {
                format!(
                    "{}[{}]({href}){}",
                    if content.starts_with(' ') { " " } else { "" },
                    text,
                    if content.ends_with(' ') { " " } else { "" }
                )
            }
        }
        "img" => {
            let src = n.attr("src").unwrap_or("");
            if super::data_url(src) {
                escaped(n.attr("alt").unwrap_or_default())
            } else if src.is_empty() {
                String::new()
            } else {
                let title = n
                    .attr("title")
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(" \"{}\"", s.replace('"', "\\\"")))
                    .unwrap_or_default();
                format!("![{}]({src}{title})", n.attr("alt").unwrap_or(""))
            }
        }
        "code" if parent != "pre" => {
            if text.is_empty() {
                return String::new();
            }
            let lead = &content[..content.len() - content.trim_start_matches(super::space).len()];
            let tail = &content[content.trim_end_matches(super::space).len()..];
            if n.attr("title").is_some() || content.contains('\n') {
                let title = n.attr("title").unwrap_or("").to_lowercase();
                let language = match title.as_str() {
                    "gql" => "graphql",
                    "curl" | "shell" | "sh" => "bash",
                    "remix" | "node.js" | "nodejs" | "js" => "javascript",
                    "ts" => "typescript",
                    "py" => "python",
                    "yml" => "yaml",
                    _ => &title,
                };
                format!("{lead}{}{tail}", fenced(text, language))
            } else if content.contains('`') {
                let fence = "`".repeat((content.matches('`').count() + 1).max(2));
                format!("{fence} {content} {fence}")
            } else {
                format!("{lead}`{text}`{tail}")
            }
        }
        "blockquote" => format!(
            "\n\n{}\n\n",
            text.lines()
                .map(|s| format!("> {s}"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
        "ul" | "ol" => {
            let start = n
                .attr("start")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(1);
            let mut out = String::new();
            let mut count = 0;
            for (idx, child) in n.children.iter().enumerate() {
                if child.name == "li" {
                    let value = children(child, false, refs);
                    let paragraph = value.ends_with('\n');
                    let mut value = value.trim_matches('\n').to_owned();
                    if paragraph {
                        value.push('\n');
                    }
                    let prefix = if tag == "ol" {
                        format!("{}.  ", start + count)
                    } else {
                        "-   ".into()
                    };
                    let value = value.replace('\n', &format!("\n{}", " ".repeat(prefix.len())));
                    join(
                        &mut out,
                        format!(
                            "{prefix}{value}{}",
                            if idx + 1 < n.children.len() { "\n" } else { "" }
                        ),
                    );
                    count += 1;
                } else {
                    let mut value = render(child, false, tag, refs);
                    if child.name == "a"
                        && n.children
                            .get(idx + 1)
                            .is_some_and(|n| n.name == "a" && n.attr("href").is_some())
                    {
                        let end = value.trim_end_matches(super::space).len();
                        value.insert(end, '\n');
                    }
                    join(&mut out, value);
                }
            }
            if parent == "li" {
                format!("\n{out}")
            } else {
                format!("\n\n{out}\n\n")
            }
        }
        "input" if parent == "li" && n.attr("type") == Some("checkbox") => {
            if n.attr("checked").is_some() {
                "[x] ".into()
            } else {
                "[ ] ".into()
            }
        }
        "table" => table(n, refs),
        "option" if !text.is_empty() => format!("\n{text}\n"),
        _ if block(tag) => {
            if text.is_empty() {
                "\n\n".into()
            } else {
                content.reserve(4);
                content.insert_str(0, "\n\n");
                content.push_str("\n\n");
                content
            }
        }
        _ => content,
    }
}
fn inline(content: &str, delimiter: &str) -> String {
    let text = trim(content);
    if text.is_empty() {
        return String::new();
    }
    format!(
        "{}{}{}{}{}",
        if content.starts_with(' ') { " " } else { "" },
        delimiter,
        text,
        delimiter,
        if content.ends_with(' ') { " " } else { "" }
    )
}
// A full-width description followed by labelled fields is a common way to
// lay out a record. Require the entire table to fit before rendering any
// cells, so a group heading or a total in a data grid cannot split the grid.
fn record_layout(table: &Node, rows: &[&Node]) -> bool {
    if matches!(table.attr("role"), Some("table" | "grid" | "treegrid"))
        || table.children.iter().any(|child| {
            matches!(
                child.name.as_str(),
                "caption" | "colgroup" | "thead" | "tfoot"
            )
        })
    {
        return false;
    }
    let mut description = false;
    let mut fields = false;
    for row in rows {
        if row
            .children
            .iter()
            .any(|c| c.name != "td" || c.attr("rowspan").is_some())
        {
            return false;
        }
        match row.children.as_slice() {
            [] => continue,
            [cell] if super::text::colspan(cell) == 2 => {
                description |= cell.children.iter().any(|c| {
                    c.node_type == 1 && c.name != "br"
                        || c.node_type == 3 && !trim(&c.value).is_empty()
                });
            }
            [label, value]
                if description
                    && super::text::colspan(label) == 1
                    && super::text::colspan(value) == 1
                    && trim(&label.text()).ends_with([':', '：']) =>
            {
                fields = true;
            }
            _ => return false,
        }
    }
    fields
}

fn display_inline(node: &Node) -> bool {
    node.attr("style")
        .unwrap_or_default()
        .rsplit(';')
        .filter_map(|s| s.split_once(':'))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case("display"))
        .is_some_and(|(_, value)| {
            value
                .split('!')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("inline")
        })
}

fn render_record<'a>(rows: &[&'a Node], refs: &mut CodeReferences<'a>) -> String {
    let mut out = String::new();
    let mut in_list = false;
    for row in rows {
        match row.children.as_slice() {
            [cell] => {
                let content = children(cell, false, refs);
                let text = trim(&content);
                if text.is_empty() {
                    continue;
                }
                out.push_str("\n\n");
                // Keep explicitly inline additions on the heading line.
                if let [title, _, ..] = cell.children.as_slice()
                    && super::heading(&title.name)
                    && cell.children.iter().all(display_inline)
                {
                    out.push_str(&text.replace("\n\n", " "));
                } else {
                    out.push_str(text);
                }
                in_list = false;
            }
            [_, _] => {
                out.push_str(if in_list { "\n-" } else { "\n\n-" });
                for cell in &row.children {
                    let content = children(cell, false, refs);
                    for (i, line) in trim(&content).lines().enumerate() {
                        out.push_str(if i == 0 {
                            " "
                        } else if line.is_empty() {
                            "\n"
                        } else {
                            "\n  "
                        });
                        out.push_str(line);
                    }
                }
                in_list = true;
            }
            _ => {}
        }
    }
    out.push_str("\n\n");
    out
}

fn table<'a>(n: &'a Node, refs: &mut CodeReferences<'a>) -> String {
    let mut nodes = Vec::new();
    n.elements(&mut nodes);
    if nodes.iter().filter(|n| n.name == "table").nth(1).is_some() {
        return trim(&children(n, false, refs)).into();
    }
    let rows: Vec<_> = nodes.into_iter().filter(|n| n.name == "tr").collect();
    if rows.len() == 1 && rows[0].children.len() <= 1 {
        return trim(&children(n, false, refs)).into();
    }
    if record_layout(n, &rows) {
        return render_record(&rows, refs);
    }
    let columns = rows.iter().map(|r| r.children.len()).max().unwrap_or(0);
    let mut out = String::with_capacity(rows.len() * 64);
    out.push_str("\n\n");
    for (i, row) in rows.iter().enumerate() {
        let line = &mut out;
        for (j, cell) in row.children.iter().enumerate() {
            if !["td", "th"].contains(&cell.name.as_str()) {
                continue;
            }
            let value = children(cell, false, refs);
            let value = trim(&value);
            line.push_str(if j == 0 { "| " } else { " " });
            let start = line.len();
            if value.contains(['\n', '|']) {
                line.push_str(&value.replace('\n', " ").replace('|', "\\|"));
            } else {
                line.push_str(value);
            }
            for _ in line[start..].encode_utf16().take(3).count()..3 {
                line.push(' ');
            }
            let span = cell
                .attr("colspan")
                .and_then(|s| {
                    s.trim_start_matches(super::space)
                        .strip_prefix('+')
                        .unwrap_or(s.trim_start_matches(super::space))
                        .chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>()
                        .parse::<usize>()
                        .ok()
                })
                .unwrap_or(1);
            for _ in 1..span {
                line.push_str(" |    ");
            }
            line.push_str(" |");
        }
        out.push('\n');
        if i == 0 && row.children.iter().all(|c| c.name == "th") {
            out.push('|');
            for _ in 0..columns {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out.push_str("\n\n");
    out
}
pub fn markdown(root: &Node) -> String {
    markdown_owned(root.clone())
}

pub(super) fn markdown_owned(mut root: Node) -> String {
    #[cfg(test)]
    CONVERSIONS.with(|count| count.set(count.get() + 1));
    // The reference reparses cleaned HTML before Markdown conversion. Removing
    // comments/tags can leave adjacent text nodes (React-rendered headings in
    // particular); serialization joins them before Turndown applies escaping.
    merge_text(&mut root, false);
    collapse(&mut root);
    let mut refs = CodeReferences::default();
    let mut output = render(&root, false, "", &mut refs);
    output.truncate(output.trim_end_matches(super::space).len());
    let skip = output.len() - output.trim_start_matches(['\t', '\r', '\n']).len();
    output.drain(..skip);
    if !refs.links.is_empty() {
        output.push_str("\n\n**Code references**\n\n");
        output.push_str(&refs.links.join(" · "));
    }
    output
}

// HTML can omit whitespace between visually separated inline items. Preserve
// explicit horizontal margins as word boundaries, not as pixel-sized gaps.
// This only recognizes inline declarations and unprefixed spacing utilities;
// external stylesheets and responsive variants need a computed layout.
fn inline_margins(n: &Node) -> (bool, bool) {
    fn positive(value: &str) -> bool {
        static LENGTH: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^\+?(\d*\.?\d+)(?:px|em|rem|ch|ex|lh|rlh|vw|vh|vmin|vmax|%)?$").unwrap()
        });
        LENGTH
            .captures(value)
            .and_then(|c| c[1].parse::<f64>().ok())
            .is_some_and(|value| value > 0.0 && value.is_finite())
    }
    let (mut before, mut after) = (false, false);
    for class in n.attr("class").unwrap_or("").split_ascii_whitespace() {
        let Some((axis, value)) = class.split_once('-') else {
            continue;
        };
        if !matches!(axis, "ml" | "mr" | "ms" | "me" | "mx" | "m") {
            continue;
        }
        let value = value
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(value);
        let gap = value == "px" || positive(value);
        before |= gap && matches!(axis, "ml" | "ms" | "mx" | "m");
        after |= gap && matches!(axis, "mr" | "me" | "mx" | "m");
    }
    for declaration in n.attr("style").unwrap_or("").split(';') {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim().to_ascii_lowercase();
        let value = value.strip_suffix("!important").unwrap_or(&value).trim();
        let values: Vec<_> = value.split_ascii_whitespace().collect();
        match property.trim().to_ascii_lowercase().as_str() {
            "margin-left" | "margin-inline-start" => before = positive(value),
            "margin-right" | "margin-inline-end" => after = positive(value),
            "margin" if (1..=4).contains(&values.len()) => {
                before = positive(
                    values[if values.len() == 4 {
                        3
                    } else {
                        (values.len() - 1).min(1)
                    }],
                );
                after = positive(values[(values.len() - 1).min(1)]);
            }
            "margin-inline" if (1..=2).contains(&values.len()) => {
                before = positive(values[0]);
                after = positive(values[values.len() - 1]);
            }
            _ => {}
        }
    }
    (before, after)
}

fn merge_text(root: &mut Node, literal: bool) {
    fn space() -> Node {
        Node {
            node_type: 3,
            value: " ".into(),
            ..Default::default()
        }
    }
    if root.name == "svg"
        && !literal
        && let Some(labels) = super::diagram::labels(root)
    {
        root.children = thin_vec::thin_vec![Node {
            node_type: 3,
            value: labels.into(),
            ..Default::default()
        }];
        return;
    }
    let literal = literal || matches!(root.name.as_str(), "pre" | "code");
    if root.children.is_empty() || matches!(root.children.as_slice(), [text] if text.node_type == 3)
    {
        return;
    }
    let mut additions = Vec::new();
    for (index, child) in root.children.iter_mut().enumerate() {
        if child.node_type != 1 && child.children.is_empty() {
            continue;
        }
        merge_text(child, literal);
        if !literal
            && child.node_type == 1
            && !child.attrs.is_empty()
            && !block(&child.name)
            && !matches!(child.name.as_str(), "code" | "template")
        {
            let (before, after) = inline_margins(child);
            if (before || after) && !trim(&child.text()).is_empty() {
                if before {
                    additions.push(index);
                }
                if after {
                    additions.push(index + 1);
                }
            }
        }
    }
    if !additions.is_empty() {
        let mut expanded = thin_vec::ThinVec::with_capacity(root.children.len() + additions.len());
        let mut positions = additions.into_iter().peekable();
        for (i, c) in std::mem::take(&mut root.children).into_iter().enumerate() {
            while positions.peek() == Some(&i) {
                positions.next();
                expanded.push(space());
            }
            expanded.push(c);
        }
        expanded.extend(positions.map(|_| space()));
        root.children = expanded;
    }
    root.children.dedup_by(|next, prev| {
        if next.node_type == 3 && prev.node_type == 3 {
            prev.value.push_str(&next.value);
            true
        } else {
            false
        }
    });
}

// Whitespace normalization follows Turndown/collapse-whitespace traversal;
// attribution and license are in licenses/turndown.txt.
fn collapse(root: &mut Node) {
    // Keep a borrow of the previous text node while visiting disjoint
    // children. This avoids allocating a path and rewalking it for every event.
    fn end_block(prev: &mut Option<&mut compact_str::CompactString>, keep: &mut bool) {
        if let Some(text) = prev.take()
            && text.ends_with(' ')
        {
            text.pop();
        }
        *keep = false;
    }
    fn visit<'a>(
        n: &'a mut Node,
        prev: &mut Option<&'a mut compact_str::CompactString>,
        keep: &mut bool,
    ) {
        if n.node_type == 3 {
            let text = &mut n.value;
            if text
                .as_bytes()
                .iter()
                .any(|b| matches!(*b, b'\n' | b'\r' | b'\t'))
                || text.contains("  ")
            {
                let mut space = false;
                text.retain(|c| {
                    let prev = space;
                    space = matches!(c, ' ' | '\r' | '\n' | '\t');
                    !space || !prev
                });
                if text.bytes().any(|c| matches!(c, b'\n' | b'\r' | b'\t')) {
                    *text = text.replace(['\r', '\n', '\t'], " ").into();
                }
            }
            if !*keep && text.starts_with(' ') && prev.as_ref().is_none_or(|p| p.ends_with(' ')) {
                text.remove(0);
            }
            if !text.is_empty() {
                *prev = Some(text);
            }
            return;
        }
        let boundary = block(&n.name) || n.name == "br";
        let void = !boundary && super::VOID.contains(&n.name.as_str());
        let mark = |prev: &mut Option<&mut compact_str::CompactString>, keep: &mut bool| {
            if boundary {
                end_block(prev, keep);
            } else if void {
                *prev = None;
                *keep = true;
            } else if prev.is_some() {
                *keep = false;
            }
        };
        mark(prev, keep);
        if n.name != "pre" && !n.children.is_empty() {
            for c in &mut n.children {
                visit(c, prev, keep);
            }
            mark(prev, keep);
        }
    }
    let mut prev = None;
    let mut keep = false;
    for c in &mut root.children {
        visit(c, &mut prev, &mut keep);
    }
    end_block(&mut prev, &mut keep);
    fn prune(n: &mut Node) {
        n.children
            .retain(|n| n.node_type != 3 || !n.value.is_empty());
        for n in &mut n.children {
            if !n.children.is_empty() {
                prune(n);
            }
        }
    }
    prune(root);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(html: &str) -> String {
        markdown(&super::super::parser::parse(html))
    }

    #[test]
    fn keeps_separated_time_and_inline_metadata_on_one_line() {
        assert_eq!(
            convert(
                r#"<article><h2>News</h2><div>
                <div><img src="/photo" alt="Lee">Lee</div> - <time datetime="2024-06-05">5 June</time>
                </div><p>Story</p></article>"#
            ),
            "## News\n\n![Lee](/photo) Lee - 5 June\n\nStory"
        );
        assert_eq!(
            convert(
                r#"<div><time>09:15</time><span> · </span><div><a href="/team">Équipe</a></div></div>"#
            ),
            "09:15 · [Équipe](/team)"
        );
    }

    #[test]
    fn keeps_paragraphs_line_breaks_and_list_markers_outside_time_rows() {
        for html in [
            "<div><p>Paragraph</p> - <time>Tomorrow</time></div>",
            "<div><div><p>Paragraph</p></div> - <time>Tomorrow</time></div>",
            "<div><div>Paragraph</div><br> - <time>Tomorrow</time></div>",
            "<div><div>Paragraph</div> - Tomorrow</div>",
        ] {
            assert_eq!(convert(html), "Paragraph\n\n\\- Tomorrow", "{html}");
        }
        assert_eq!(
            convert("<ul><li><time>Tomorrow</time></li></ul>"),
            "-   Tomorrow"
        );
    }

    #[test]
    fn renders_record_layouts_as_prose_and_fields_in_source_order() {
        let output = convert(
            r#"<p>Before</p><table>
              <tr><td colspan="2"><h3 style="display:inline"><a href="/f">Ferry</a></h3>
                <p style="DISPLAY: inline;">(A7)</p></td></tr>
              <tr></tr><tr><td colspan="2">Harbour | East pier</td></tr>
              <tr><td colspan="2"><p>Bring a ticket.</p><p>Board <em>early</em>.</p></td></tr>
              <tr><td>Time:</td><td colspan="1">09:30</td></tr>
              <tr><td><strong>Fare:</strong></td><td><a href="/fare">€9</a></td></tr>
              <tr><td colspan="2">&nbsp;</td></tr>
              <tr><td colspan="2"><h4>Return</h4><p>Evening</p></td></tr>
              <tr><td>時刻：</td><td>?</td></tr>
            </table><p>After</p>"#,
        );
        assert_eq!(
            output,
            "Before\n\n### [Ferry](/f) (A7)\n\nHarbour | East pier\n\nBring a ticket.\n\nBoard *early*.\n\n- Time: 09:30\n- **Fare:** [€9](/fare)\n\n#### Return\n\nEvening\n\n- 時刻： ?\n\nAfter"
        );
    }

    #[test]
    fn preserves_data_tables_even_with_spanning_rows_or_label_like_values() {
        let section = "<tr><td colspan='2'>Section</td></tr>";
        let field = "<tr><td>Time:</td><td>10:00</td></tr>";
        for html in [
            format!("<table><tr><th>Key</th><th>Value</th></tr>{section}{field}</table>"),
            format!("<table>{section}{field}<tr><td>North</td><td>42</td></tr></table>"),
            format!("<table>{section}{field}<tr><td rowspan='2'>A:</td><td>1</td></tr></table>"),
            format!("<table>{field}{field}</table>"),
            format!("<table role='grid'>{section}{field}</table>"),
        ] {
            let output = convert(&html);
            assert!(output.contains("| Time: | 10:00 |"), "{output}");
        }
    }

    #[test]
    fn separates_an_image_from_its_repeated_label_without_changing_punctuation() {
        assert_eq!(
            convert(r#"<div><img src="/a" alt="Lee">Lee</div><p><img src="/b" alt="Logo">.</p>"#),
            "![Lee](/a) Lee\n\n![Logo](/b)."
        );
    }

    #[test]
    fn groups_code_destinations_once_without_changing_examples() {
        let output = convert(
            r##"<pre><code>  <a href="/api"><span>read_data</span></a>(x)</code></pre>
           <p>Details</p><pre><a href="/api">read_data</a>(<a href="https://example.org/a(b)">x</a>)</pre>
           <p>Conclusion</p>"##,
        );
        assert!(output.starts_with("```\n  read_data(x)\n```"), "{output}");
        assert_eq!(output.matches("read_data(x)").count(), 2);
        assert_eq!(output.matches("/api").count(), 1);
        assert!(output.ends_with("Conclusion\n\n**Code references**\n\n[read\\_data](</api>) · [x](<https://example.org/a(b)>)"), "{output}");
        let excluded = convert(
            r##"<pre><a href="#line">1</a><a href="/line/2">2</a><a href="javascript:alert(1)">bad</a><a hidden href="/skip">skip</a></pre>"##,
        );
        assert_eq!(excluded, "```\n12bad\n```");
    }

    #[test]
    fn preserves_literal_examples_across_highlighter_layouts() {
        assert_eq!(
            convert("<pre><span>&gt;&gt;&gt; </span>x_y = 3 * 2\n    6\n</pre>"),
            "```\n>>> x_y = 3 * 2\n    6\n```"
        );
        assert_eq!(
            convert(
                r#"<pre><code class="language-rust"><span class="line">fn f() {</span><span class="line"></span><span class="line">  g();</span><span class="line">}</span></code></pre>"#
            ),
            "```rust\nfn f() {\n\n  g();\n}\n```"
        );
        assert_eq!(
            convert(
                r#"<pre data-language="text">first<br>  <bdi>second</bdi><button>Copy</button></pre>"#
            ),
            "```text\nfirst\n  second\n```"
        );
        assert_eq!(
            convert("<pre><div>a</div><div>b</div></pre>"),
            "```\na\nb\n```"
        );
        assert_eq!(convert("<pre>    </pre>"), "");
    }

    #[test]
    fn encloses_nested_fences_and_discards_invalid_info_strings() {
        assert_eq!(
            convert("<pre data-language='x`y'>  ```js\nx()\n  ```\n</pre>"),
            "````\n  ```js\nx()\n  ```\n````"
        );
    }

    #[test]
    fn labels_linked_headings_and_keeps_card_body_outside_the_link() {
        assert_eq!(
            convert(r#"<h3>Network<a href="/guide#network"><svg></svg></a></h3>"#),
            "### [Network](/guide#network)"
        );
        assert_eq!(
            convert(r#"<h2>Hardware<span><a href="/guide#hardware"></a></span></h2>"#),
            "## [Hardware](/guide#hardware)"
        );
        assert_eq!(
            convert(r#"<p><a href="/guide#key"><svg></svg>Field</a><span>key</span></p>"#),
            "[Field](/guide#key) key"
        );
        let body =
            "The ferry runs every weekday between the harbor and the north end of the island.";
        let card = convert(&format!(
            r#"<a href="/trip"><h2>Ferry schedule</h2><p>{body}</p></a>"#
        ));
        assert_eq!(card, format!("## [Ferry schedule](/trip)\n\n{body}"));
    }

    #[test]
    fn preserves_announcement_margins_without_splitting_ordinary_spans() {
        assert_eq!(
            convert(
                r#"<a href="/monitors"><span><span class="mr-2 inline-block sm:mr-0">New</span><span>Introducing Monitors.</span><span class="ml-2 inline-flex sm:ml-0">Explore Monitors</span></span></a>"#
            ),
            "[New Introducing Monitors. Explore Monitors](/monitors)"
        );
        assert_eq!(
            convert("<p>Intro<span>duc</span><span>ing</span> <strong>Mon</strong>itors.</p>"),
            "Introducing **Mon**itors."
        );
        assert_eq!(
            convert(
                r#"<p><span class="mr-2">New </span> <span class="ml-2">Introducing</span></p>"#
            ),
            "New Introducing"
        );
        assert_eq!(
            convert(r#"<p><strong class="mr-2">New</strong><em>Introducing</em></p>"#),
            "**New** *Introducing*"
        );
    }

    #[test]
    fn only_positive_horizontal_spacing_creates_boundaries() {
        for spacing in ["mr-2", "mr-0.5", "mr-px", "mr-[0.5rem]", "mx-3", "me-2"] {
            assert_eq!(
                convert(&format!(
                    r#"<p><span class="{spacing}">New</span>Introducing</p>"#
                )),
                "New Introducing",
                "{spacing}"
            );
        }
        for spacing in [
            "mr-0",
            "-mr-2",
            "mr-auto",
            "mt-2",
            "sm:mr-2",
            "hover:mr-2",
            "mr-[0px]",
        ] {
            assert_eq!(
                convert(&format!(
                    r#"<p><span class="{spacing}">intro</span>ducing</p>"#
                )),
                "introducing",
                "{spacing}"
            );
        }
        for style in [
            "margin-right: 8px",
            "margin-inline-end: .5rem",
            "margin: 0 999px",
            "margin-inline: 0 1em",
            "MARGIN-RIGHT: 8PX !important",
        ] {
            assert_eq!(
                convert(&format!(
                    r#"<p><span style="{style}">New</span>Introducing</p>"#
                )),
                "New Introducing",
                "{style}"
            );
        }
        assert_eq!(
            convert(r#"<p><span class="mr-2" style="margin-right:0">intro</span>ducing</p>"#),
            "introducing"
        );
        assert_eq!(
            convert(
                r#"<p><span style="margin-top:999px;margin-right:-8px">intro</span>ducing</p>"#
            ),
            "introducing"
        );
    }

    #[test]
    fn preserves_blocks_and_literal_code() {
        assert_eq!(
            convert(
                r#"<section class="mr-96"><h1>Heading</h1><p>First</p></section><section style="margin-left:999px"><p>Second</p></section>"#
            ),
            "# Heading\n\nFirst\n\nSecond"
        );
        assert_eq!(
            convert(r#"<pre><code><span class="mr-2">a</span>b</code></pre>"#),
            "```\nab\n```"
        );
        assert_eq!(
            convert(r#"<p><code><span style="margin-right:8px">a</span>b</code></p>"#),
            "`ab`"
        );
        assert_eq!(convert(r#"<p>A<span class="mr-2"></span>B</p>"#), "AB");
    }
}
