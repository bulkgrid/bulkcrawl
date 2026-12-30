//! Pure Rust content processing over an HTML5 DOM supplied by an adapter.
mod diagram;
mod markdown;
#[cfg(test)]
pub(crate) use markdown::CONVERSIONS;
pub(crate) mod discovery;
mod metadata;
pub mod parser;
mod text;
pub use markdown::markdown;
pub use metadata::metadata;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
pub use text::text;
use url::Url;

/// Keep the parser's interned tag and attribute names. Most are static
/// HTML atoms, so repeated tags cost one word and no string allocation.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct Name(html5ever::LocalName);

impl std::ops::Deref for Name {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}
impl Name {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl PartialEq<&str> for Name {
    fn eq(&self, rhs: &&str) -> bool {
        self.as_str() == *rhs
    }
}
impl<T: Into<html5ever::LocalName>> From<T> for Name {
    fn from(value: T) -> Self {
        Self(value.into())
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Node {
    pub node_type: u16,
    pub name: Name,
    pub value: compact_str::CompactString,
    pub attrs: thin_vec::ThinVec<(Name, compact_str::CompactString)>,
    pub children: thin_vec::ThinVec<Node>,
    pub srcdoc: Option<Box<Node>>,
}
impl Node {
    fn listed_in(&self, tags: &[String]) -> bool {
        tags.iter().any(|tag| self.name == tag.as_str())
    }
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.as_str() == key)
            .map(|(_, v)| v.as_str())
    }
    pub fn text(&self) -> String {
        fn append(n: &Node, out: &mut String) {
            if n.node_type == 3 {
                out.push_str(&n.value);
            } else {
                for child in &n.children {
                    if child.node_type != 8 {
                        append(child, out);
                    }
                }
            }
        }
        let mut out = String::new();
        append(self, &mut out);
        out
    }
    pub fn elements<'a>(&'a self, out: &mut Vec<&'a Node>) {
        if self.node_type == 1 {
            out.push(self);
        }
        for n in &self.children {
            n.elements(out);
        }
    }
}
pub fn space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}
pub fn trim(s: &str) -> &str {
    s.trim_matches(space)
}
fn nonempty(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}
fn data_url(value: &str) -> bool {
    trim(value)
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}
// The first base with an href controls the whole document, including links
// that precede it. Template contents belong to a separate, inert document.
fn document_base(root: &Node, document_url: &str) -> Option<Url> {
    fn first_href(node: &Node) -> Option<&str> {
        match node.name.as_str() {
            "base" => node.attr("href"),
            "template" => None,
            _ => node.children.iter().find_map(first_href),
        }
    }

    let document = Url::parse(document_url).ok()?;
    let explicit = first_href(root)
        .and_then(|href| document.join(href).ok())
        .filter(|url| !matches!(url.scheme(), "data" | "javascript"));
    Some(explicit.unwrap_or(document))
}

#[derive(Debug, Serialize)]
pub struct Link {
    pub href: String,
    pub rel: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub domain: String,
}
pub fn absolute_links(node: &mut Node, document_url: &str) {
    if let Some(base) = document_base(node, document_url) {
        rewrite_links(node, &base, None, false);
    }
}
// Project the original anchor before changing any attributes. For an
// unpadded relative href the reading copy needs exactly the same resolved URL.
fn rewrite_links(
    node: &mut Node,
    base: &Url,
    mut links: Option<&mut Vec<Link>>,
    allow_private: bool,
) -> bool {
    let mut changed = false;
    let key = match node.name.as_str() {
        "a" | "link" => "href",
        "img" | "source" => "src",
        _ => "",
    };
    let anchor = links
        .as_ref()
        .and_then(|_| original_link(node, base, allow_private));
    let mut resolved = anchor.as_ref().map(|item| item.href.as_str());
    for (k, v) in &mut node.attrs {
        if k.as_str() != key {
            continue;
        }
        let cached = resolved.take();
        let s = trim(v);
        if s.is_empty() || s.starts_with("http://") || s.starts_with("https://") {
            continue;
        }
        if let Some(href) = cached.filter(|_| s.len() == v.len()) {
            if *v != href {
                *v = href.into();
                changed = true;
            }
        } else if let Ok(url) = base.join(s)
            && *v != url.as_str()
        {
            *v = String::from(url).into();
            changed = true;
        }
    }
    if let (Some(out), Some(item)) = (links.as_deref_mut(), anchor) {
        out.push(item);
    }
    for n in &mut node.children {
        if n.node_type == 1 || !n.children.is_empty() {
            changed |= rewrite_links(n, base, links.as_deref_mut(), allow_private);
        }
    }
    changed
}
pub fn links(root: &Node, document_url: &str) -> Vec<Link> {
    links_with_private(root, document_base(root, document_url).as_ref(), false)
}
fn relations(value: &str) -> Vec<String> {
    let mut result = Vec::new();
    if value.is_empty() {
        return result;
    }
    if !value
        .bytes()
        .any(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 12))
    {
        return vec![value.to_lowercase()];
    }
    let lower = value.to_lowercase();
    let mut seen = HashSet::new();
    for rel in lower
        .split(['\t', '\n', '\x0c', '\r', ' '])
        .filter(|s| !s.is_empty())
    {
        if seen.insert(rel) {
            result.push(rel.to_owned());
        }
    }
    result
}

fn link(
    base: &Url,
    href: &str,
    rel: &str,
    title: Option<&str>,
    allow_private: bool,
) -> Option<Link> {
    let url = base.join(nonempty(Some(href))?).ok()?;
    let host = url.host_str().unwrap_or("");
    if !allow_private
        && (["localhost", "127.0.0.1", "::1"].contains(&host) || host.ends_with(".local"))
    {
        return None;
    }
    Some(Link {
        domain: host.into(),
        href: url.into(),
        rel: relations(rel),
        text: None,
        title: nonempty(title).map(str::to_owned),
    })
}

fn label(mut value: String) -> Option<String> {
    let s = trim(&value);
    if s.is_empty() {
        return None;
    }
    if s.len() != value.len() {
        let start = value.len() - value.trim_start_matches(space).len();
        value.truncate(start + s.len());
        value.drain(..start);
    }
    Some(value)
}

fn original_link(n: &Node, base: &Url, allow_private: bool) -> Option<Link> {
    if n.node_type != 1 || n.name != "a" {
        return None;
    }
    let mut item = link(
        base,
        n.attr("href")?,
        n.attr("rel").unwrap_or(""),
        n.attr("title"),
        allow_private,
    )?;
    item.text = label(n.text());
    Some(item)
}

fn links_with_private(root: &Node, base: Option<&Url>, allow_private: bool) -> Vec<Link> {
    fn visit(n: &Node, base: &Url, allow_private: bool, out: &mut Vec<Link>) {
        if let Some(item) = original_link(n, base, allow_private) {
            out.push(item);
        }
        for child in &n.children {
            if child.node_type != 3 {
                visit(child, base, allow_private, out);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(base) = base {
        visit(root, base, allow_private, &mut out);
    }
    out
}
const REMOVE: &[&str] = &[
    "script", "noscript", "link", "style", "embed", "object", "footer", "nav",
];
const EMPTY: &[&str] = &[
    "p",
    "div",
    "span",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "aside",
    "figure",
    "figcaption",
    "strong",
    "em",
    "b",
    "i",
    "u",
    "small",
    "sup",
    "sub",
];
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
fn heading(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

// Outlines may point to sections on one page or chapters on several pages.
// Only retain cross-page navigation when it is scoped to the document.
fn outline(node: &Node, in_content: bool) -> bool {
    if node.attr("hidden").is_some() || node.attr("aria-hidden") == Some("true") {
        return false;
    }
    let mut elements = Vec::new();
    node.elements(&mut elements);
    let titled = elements.iter().any(|el| heading(&el.name));
    let labelled = node.attr("aria-labelledby").is_some();
    let named = labelled || node.attr("aria-label").is_some();
    if node.attr("role") == Some("doc-toc") {
        return true;
    }
    if in_content {
        // A tab switcher embedded in a site menu doesn't make the whole
        // menu a document outline. Keep self-contained sets of tabs.
        let menu = elements.iter().any(|el| {
            matches!(el.attr("role"), Some("menu" | "menubar"))
                || matches!(el.name.as_str(), "form" | "select" | "input")
        });
        if menu && elements.iter().filter(|el| el.name == "a").nth(2).is_some() {
            return false;
        }
        if elements.iter().any(|el| {
            el.attr("role") == Some("tablist")
                || el.name == "a"
                    && el.attr("rel").is_some_and(|s| {
                        s.split_ascii_whitespace()
                            .any(|r| matches!(r, "prev" | "next"))
                    })
        }) {
            return true;
        }
        // Pagination sometimes lacks rel attributes. A named pair of links
        // with separate direction and destination labels is another signal.
        if named {
            let mut links = elements
                .iter()
                .filter(|el| el.name == "a" && el.attr("href").is_some());
            let labelled_link = |link: &&Node| {
                link.children
                    .iter()
                    .filter(|c| c.name != "svg" && !trim(&c.text()).is_empty())
                    .take(2)
                    .count()
                    == 2
            };
            if links.next().is_some_and(labelled_link)
                && links.next().is_some_and(labelled_link)
                && links.next().is_none()
            {
                return true;
            }
        }
        // A single outline title precedes its list. A sidebar can have a
        // separate heading for each group of unrelated destinations.
        if (labelled || node.children.iter().any(|c| heading(&c.name)))
            && elements
                .iter()
                .any(|el| matches!(el.name.as_str(), "ol" | "ul"))
        {
            return true;
        }
        // Page-number links often have no accessible label on the nav.
        let mut pages = elements
            .iter()
            .filter(|el| el.name == "a" && el.attr("href").is_some())
            .filter_map(|el| trim(&el.text()).parse::<u32>().ok());
        if let (Some(a), Some(b), Some(c)) = (pages.next(), pages.next(), pages.next())
            && a.checked_add(1) == Some(b)
            && b.checked_add(1) == Some(c)
        {
            return true;
        }
    }
    if !titled && !(in_content && named) {
        return false;
    }
    let mut base = None;
    let mut links = 0;
    for href in elements
        .iter()
        .filter(|el| el.name == "a")
        .filter_map(|el| el.attr("href"))
    {
        let Some((page, fragment)) = href.split_once('#') else {
            return false;
        };
        if fragment.is_empty() || base.is_some_and(|prior| page != prior) {
            return false;
        }
        base = Some(page);
        links += 1;
    }
    links >= 2
}

// A clickable result can be the only copy of a record. Count visible text
// fields, not markup depth (an icon wrapped in several spans is still an icon).
fn button_content(button: &Node, parent: &Node) -> bool {
    if matches!(parent.name.as_str(), "form" | "pre" | "code")
        || matches!(button.attr("type"), Some("submit" | "reset"))
        || button.attr("hidden").is_some()
        || button.attr("aria-hidden") == Some("true")
    {
        return false;
    }
    // Expose the selected value of a picker, not every action that opens
    // a dialog or a menu. Tab and accordion titles describe their panels.
    if let Some(popup) = button.attr("aria-haspopup").filter(|s| *s != "false") {
        return matches!(popup, "listbox" | "true")
            && (button.attr("role") == Some("combobox")
                || button.attr("aria-selected") == Some("true")
                || button.attr("data-selected") == Some("true"));
    }
    if button.attr("role") == Some("tab")
        && (button.attr("aria-controls").is_some() || parent.attr("role") == Some("tablist"))
        || heading(&parent.name) && button.attr("aria-expanded").is_some()
    {
        return true;
    }
    if matches!(
        button.attr("role"),
        Some("switch" | "checkbox" | "radio" | "menuitem")
    ) {
        return false;
    }
    #[derive(Default)]
    struct Fields {
        count: usize,
        chars: usize,
        longest: usize,
        title: bool,
        data: bool,
        linked: bool,
        identifier: bool,
        description: bool,
    }
    fn scan(n: &Node, fields: &mut Fields) {
        if matches!(n.name.as_str(), "svg" | "script" | "style" | "template")
            || n.attr("hidden").is_some()
            || n.attr("aria-hidden") == Some("true")
        {
            return;
        }
        fields.title |= heading(&n.name)
            || n.attr("role") == Some("heading")
            || matches!(n.name.as_str(), "dt" | "article");
        fields.data |= matches!(n.name.as_str(), "time" | "data");
        if matches!(n.name.as_str(), "strong" | "code") {
            let text = n.text();
            let key = trim(&text);
            fields.identifier |= key.len() >= 2
                && key.chars().all(char::is_alphanumeric)
                && key.contains(|c: char| c.is_ascii_digit());
        }
        fields.description |= n.name == "p"
            && n.text()
                .chars()
                .filter(|c| c.is_alphabetic())
                .nth(2)
                .is_some();
        fields.linked |= n.name == "a"
            && n.attr("href")
                .is_some_and(|href| !matches!(trim(href), "" | "#"))
            && !trim(&n.text()).is_empty();
        if n.node_type == 3 {
            let value = trim(&n.value);
            if value.chars().any(char::is_alphanumeric) {
                fields.count += 1;
                let len = value.chars().count();
                fields.chars += len;
                fields.longest = fields.longest.max(len);
                fields.data |= value.contains(|c: char| c.is_ascii_digit());
            }
        }
        for child in &n.children {
            scan(child, fields);
        }
    }
    let mut fields = Fields::default();
    scan(button, &mut fields);
    // A standalone disclosure can describe a whole alternative to a
    // questionnaire. Retain its explanation, not short open/close labels.
    if parent.name == "p"
        && button.attr("aria-expanded").is_some()
        && button.attr("aria-controls").is_some()
        && fields.count >= 2
        && fields.chars >= 48
    {
        return true;
    }
    // A toggle and a count are common UI controls. Selectable records can
    // also be toggles, so keep those with a title or several fields.
    if (button.attr("aria-pressed").is_some() || button.attr("aria-expanded").is_some())
        && fields.count < 3
        && !fields.title
    {
        return false;
    }
    // Compact key/description pairs can be shorter than a typical record.
    // Require a separate paragraph so a numeric badge alone isn't enough.
    if fields.identifier && fields.description && fields.count >= 2 && fields.chars >= 8 {
        return true;
    }
    fields.count >= 2
        && fields.chars >= 16
        && (fields.title
            || fields.data
            // A compact linked record with a category and a description.
            || fields.linked && fields.count >= 3 && button.attr("aria-expanded").is_some()
            || (fields.count >= 3 || fields.longest >= 40) && fields.chars >= 48)
}

// A list of alternative answers may use buttons as its only labels. Do
// not apply this to menus, groups of actions, toggles, or single controls.
fn answer_list(list: &Node) -> bool {
    if !matches!(list.name.as_str(), "ul" | "ol")
        || !matches!(list.attr("role"), None | Some("list"))
    {
        return false;
    }
    let mut count = 0;
    for item in list.children.iter().filter(|n| n.node_type == 1) {
        if item.name != "li" || item.attr("role").is_some() {
            return false;
        }
        let mut elements = item.children.iter().filter(|n| n.node_type == 1);
        let Some(button) = elements.next() else {
            return false;
        };
        if button.name != "button"
            || elements.next().is_some()
            || button.attr("type").is_some_and(|t| t != "button")
            || [
                "role",
                "aria-haspopup",
                "aria-pressed",
                "aria-expanded",
                "aria-controls",
                "hidden",
            ]
            .iter()
            .any(|key| button.attr(key).is_some())
            || button.attr("aria-hidden") == Some("true")
            || !button.children.iter().any(|n| n.name == "span")
        {
            return false;
        }
        let label = button.text();
        if trim(&label).chars().count() < 12 || label.split_whitespace().nth(1).is_none() {
            return false;
        }
        count += 1;
    }
    count >= 2
}

// Record fields are commonly laid out with CSS grid or flex. Preserve the
// boundaries between sibling fields without changing inline prose elsewhere.
fn separate_fields(node: &mut Node) {
    if matches!(node.name.as_str(), "code" | "pre" | "a") {
        return;
    }
    let mut previous = false;
    for child in &mut node.children {
        let field = matches!(child.name.as_str(), "span" | "time" | "data" | "strong");
        if field && previous {
            child.children.insert(
                0,
                Node {
                    node_type: 3,
                    value: " ".into(),
                    ..Default::default()
                },
            );
        }
        if child.node_type == 1 {
            separate_fields(child);
        }
        previous = field;
    }
}

fn main_region(n: &Node) -> bool {
    n.name == "main" || n.attr("role") == Some("main")
}

fn has_main(n: &Node) -> bool {
    (main_region(n) && n.attr("hidden").is_none() && !n.children.is_empty())
        || n.children.iter().any(has_main)
}

// A menu has many links and little text outside them. Count text in one
// pass, without allocating strings or counting labels of nested spans twice.
#[derive(Default)]
struct UiContent {
    links: usize,
    controls: usize,
    linked: usize,
    other: usize,
    document: bool,
}
impl UiContent {
    fn scan(&mut self, node: &Node, linked: bool) {
        if node.node_type == 3 {
            let count = trim(&node.value).len();
            if linked {
                self.linked += count
            } else {
                self.other += count
            }
            return;
        }
        if matches!(node.name.as_str(), "script" | "style" | "template" | "svg") {
            return;
        }
        if main_region(node) || node.name == "article" {
            self.document = true;
            return;
        }
        let link = node.name == "a" && node.attr("href").is_some();
        self.links += usize::from(link);
        self.controls += usize::from(
            matches!(node.name.as_str(), "input" | "button" | "select")
                || node.attr("role") == Some("button"),
        );
        for child in &node.children {
            self.scan(child, linked || link);
            if self.document {
                break;
            }
        }
    }
}

// Use class and id tokens as hints only. A cookie policy article, navigation
// tutorial or sidebar note is useful content even if its name looks like UI.
fn auxiliary(node: &Node, parent: &Node, outside_main: bool) -> bool {
    let role = node.attr("role");
    if role == Some("tabpanel") {
        return false;
    }
    if matches!(role, Some("menu" | "menubar")) {
        return true;
    }
    if outside_main && role == Some("banner") && !has_main(node) {
        return true;
    }
    let dialog =
        matches!(role, Some("dialog" | "alertdialog")) || node.attr("aria-modal") == Some("true");
    if !matches!(
        node.name.as_str(),
        "aside" | "header" | "div" | "section" | "form" | "ul" | "dialog"
    ) && !dialog
    {
        return false;
    }
    let mut display_none = false;
    let mut positioned = false;
    let mut fixed = false;
    for declaration in node.attr("style").unwrap_or_default().split(';') {
        if let Some((property, value)) = declaration.split_once(':') {
            let value = value.split('!').next().unwrap_or_default().trim();
            if property.trim().eq_ignore_ascii_case("position") {
                fixed = value.eq_ignore_ascii_case("fixed");
                positioned = fixed || value.eq_ignore_ascii_case("absolute");
            } else if property.trim().eq_ignore_ascii_case("display") {
                display_none = value.eq_ignore_ascii_case("none");
            }
        }
    }
    let hidden = display_none
        || node
            .attr("hidden")
            .is_some_and(|v| !v.eq_ignore_ascii_case("until-found"));
    // aria-hidden alone is also common on carousels and behind overlays.
    let aria_hidden = node.attr("aria-hidden") == Some("true");
    if (hidden || aria_hidden)
        && (dialog || fixed && parent.name == "body" && node.attr("tabindex").is_some())
    {
        return true;
    }
    let mut navigation = outside_main
        && (matches!(node.name.as_str(), "aside" | "header") || role == Some("navigation"));
    let mut consent = false;
    let mut named_modal = false;
    for hint in [node.attr("class"), node.attr("id")].into_iter().flatten() {
        for word in hint.split(|c: char| !c.is_ascii_alphanumeric()) {
            navigation |= outside_main
                && ["nav", "menu", "navbar", "navigation", "sidebar"]
                    .iter()
                    .any(|key| word.eq_ignore_ascii_case(key));
            consent |= word.eq_ignore_ascii_case("consent")
                || word.eq_ignore_ascii_case("cookie")
                || word.eq_ignore_ascii_case("cookies");
            named_modal |= word.eq_ignore_ascii_case("modal");
        }
    }
    let modal = dialog || named_modal || role == Some("alert");
    if !(hidden || aria_hidden && positioned || navigation || consent || modal) {
        return false;
    }
    let mut ui = UiContent::default();
    ui.scan(node, false);
    !ui.document
        && (((hidden || aria_hidden && positioned) && (ui.controls >= 2 || ui.links >= 3))
            || (navigation && ui.links >= 4 && ui.linked > ui.other)
            || (consent && ui.controls >= 2)
            || (modal && ui.controls >= 2)
            // Some custom dialogs expose only an open state and a modal
            // class. A single control alone is weak evidence outside a dialog.
            || (outside_main && ui.controls > 0
                && (dialog || named_modal && node.attr("open").is_some())))
}

fn clean_children(
    root: &mut Node,
    include: &[String],
    exclude: &[String],
    in_content: bool,
    landmark: bool,
) {
    let in_content = in_content || root.name == "article" || main_region(root);
    let sibling_label = root.children.len() > 1
        && root.children.iter().any(|c| {
            c.node_type == 3 && !trim(&c.value).is_empty()
                || matches!(c.name.as_str(), "span" | "strong" | "p") && !c.children.is_empty()
        });
    // Reuse the original child allocation. Expansions (srcdoc or recovered
    // diagrams) are rare and inserted only after the in-place pass.
    let mut children = std::mem::take(&mut root.children);
    let mut kept = 0;
    let mut prompt = false;
    let mut inserts = Vec::new();
    children.retain_mut(|n| {
        if n.node_type == 3 && !exclude.iter().any(String::is_empty) {
            kept += 1;
            return true;
        }
        if n.node_type == 8
            || (!n.listed_in(include)
                && (n.listed_in(exclude)
                    || REMOVE.contains(&n.name.as_str())
                        && !(n.name == "nav" && outline(n, in_content))))
        {
            return false;
        }
        if !n.listed_in(include) {
            // Avoid hidden UI and site branding. Keep article headers,
            // inactive documentation tabs and collapsed reference material.
            if n.attr("aria-hidden") == Some("true")
                && (n.attr("role") == Some("img") || n.name == "svg")
                || n.name == "dialog" && n.attr("open").is_none()
                || n.attr("hidden")
                    .is_some_and(|v| !v.eq_ignore_ascii_case("until-found"))
                    && (matches!(n.name.as_str(), "form" | "fieldset")
                        || n.children.iter().any(|child| child.name == "form"))
            {
                return false;
            }
            if n.node_type == 1 && auxiliary(n, root, landmark && !in_content) {
                if matches!(n.name.as_str(), "div" | "section")
                    && exclude.is_empty()
                    && diagram::collapsed(n)
                {
                    let mut extra = Vec::new();
                    diagram::recover(std::mem::take(n), &mut extra);
                    if !extra.is_empty() {
                        prompt = true;
                        inserts.push((kept, extra.into()));
                    }
                }
                return false;
            }
        }
        if in_content
            && answer_list(n)
            && !include.iter().any(|s| s == "button")
            && !exclude.iter().any(|s| s == "button")
            && prompt
        {
            for button in n
                .children
                .iter_mut()
                .flat_map(|item| &mut item.children)
                .filter(|child| child.name == "button")
            {
                button.name = "span".into();
                button.attrs.clear();
            }
        }
        // A focusable label next to a type badge is two fields. Adjacent
        // spans in ordinary labels can just be fragments of the same word.
        if n.name == "label"
            && !n.listed_in(include)
            && n.children.windows(2).any(|pair| {
                pair[0].name == "span"
                    && pair[0].attr("type").is_some()
                    && pair[1].name == "span"
                    && pair[1].attr("tabindex").is_some()
            })
        {
            separate_fields(n);
        }
        if n.name == "button" && !n.listed_in(include) {
            if !button_content(n, root) {
                return false;
            }
            // Retain the content and its boundary, not the interactive control.
            n.name = if heading(&root.name) { "span" } else { "div" }.into();
            n.attrs.clear();
            clean_children(n, include, exclude, in_content, landmark);
            separate_fields(n);
            prompt = false;
            kept += 1;
            return true;
        }
        if n.name == "img" && !n.listed_in(include) && n.attr("src").is_some_and(data_url) {
            if let Some(alt) = n.attr("alt").filter(|s| !trim(s).is_empty()) {
                *n = Node {
                    node_type: 3,
                    value: alt.into(),
                    ..Default::default()
                };
                kept += 1;
                return true;
            }
            return false;
        }
        if n.name == "img"
            && !include.iter().any(|s| s == "img")
            && ["class", "id", "src"]
                .iter()
                .any(|k| n.attr(k).is_some_and(|s| s.contains("logo")))
        {
            return false;
        }
        if n.name == "iframe"
            && n.attr("srcdoc").is_some_and(|s| !s.is_empty())
            && let Some(doc) = n.srcdoc.take()
        {
            let mut nodes = Vec::new();
            doc.elements(&mut nodes);
            if let Some(body) = nodes.iter().find(|n| n.name == "body") {
                let mut replacement = Node {
                    children: body.children.clone(),
                    ..Default::default()
                };
                let nested = has_main(&replacement);
                clean_children(&mut replacement, include, exclude, false, nested);
                if let Some(last) = replacement.children.iter().rev().find(|c| c.node_type == 1) {
                    prompt = last.name == "p" || heading(&last.name);
                }
                inserts.push((kept, replacement.children));
                return false;
            }
        }
        // An empty stretched link next to visible content is a hit area,
        // not an additional label. Link discovery ran on the original DOM.
        if n.name == "a"
            && !n.listed_in(include)
            && n.children.is_empty()
            && n.attr("href").is_some_and(|v| !v.contains('#'))
            && !heading(&root.name)
            && sibling_label
        {
            return false;
        }
        if n.name == "a"
            && !include.iter().any(|s| s == "a")
            && n.attr("href")
                .is_some_and(|s| s.starts_with('#') && !s.contains('/'))
        {
            *n = Node {
                node_type: 3,
                value: n.text().into(),
                ..Default::default()
            };
            kept += 1;
            return true;
        }
        if !n.children.is_empty() {
            clean_children(n, include, exclude, in_content, landmark);
        }
        if n.node_type == 1 {
            prompt = n.name == "p" || heading(&n.name);
        }
        kept += 1;
        true
    });
    for (index, nodes) in inserts.into_iter().rev() {
        children.splice(index..index, nodes);
    }
    root.children = children;
}
fn empty_char(c: char) -> bool {
    space(c) || matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}')
}
fn remove_empty(root: &mut Node) {
    root.children.retain(|n| {
        !(EMPTY.contains(&n.name.as_str())
            && n.attrs.is_empty()
            && !n.children.iter().any(|n| n.node_type == 1)
            && n.children.iter().all(|child| {
                child.node_type == 8
                    || if child.node_type == 3 {
                        child.value.chars().all(empty_char)
                    } else {
                        child.text().chars().all(empty_char)
                    }
            }))
    });
    for n in &mut root.children {
        if !n.children.is_empty() {
            remove_empty(n);
        }
    }
}
fn remove_heads(root: &mut Node) {
    root.children.retain(|n| n.name != "head");
    for n in &mut root.children {
        if !n.children.is_empty() {
            remove_heads(n);
        }
    }
}
pub fn clean(root: &Node, include: &[String], exclude: &[String]) -> Node {
    clean_owned(root.clone(), include, exclude)
}

fn clean_owned(mut root: Node, include: &[String], exclude: &[String]) -> Node {
    let include: Vec<_> = include.iter().map(|s| s.to_lowercase()).collect();
    let exclude: Vec<_> = exclude.iter().map(|s| s.to_lowercase()).collect();
    let landmark = has_main(&root);
    clean_children(&mut root, &include, &exclude, false, landmark);
    remove_empty(&mut root);
    remove_heads(&mut root);
    root
}
fn escape(out: &mut String, s: &str, attr: bool) {
    let mut start = 0;
    for (i, c) in s.char_indices() {
        let entity = match c {
            '&' => "&amp;",
            '\u{a0}' => "&nbsp;",
            '"' if attr => "&quot;",
            '<' if !attr => "&lt;",
            '>' if !attr => "&gt;",
            _ => continue,
        };
        out.push_str(&s[start..i]);
        out.push_str(entity);
        start = i + c.len_utf8();
    }
    out.push_str(&s[start..]);
}
pub fn html(root: &Node) -> String {
    let mut out = String::new();
    serialize(&mut out, root, false);
    out
}
fn serialize(out: &mut String, n: &Node, raw: bool) {
    match n.node_type {
        3 if raw => out.push_str(&n.value),
        3 => escape(out, &n.value, false),
        8 => {
            out.push_str("<!--");
            out.push_str(&n.value);
            out.push_str("-->");
        }
        10 => {
            out.push_str("<!DOCTYPE ");
            out.push_str(&n.name);
            out.push('>');
        }
        1 => {
            out.push('<');
            out.push_str(&n.name);
            for (k, v) in &n.attrs {
                out.push(' ');
                out.push_str(k);
                out.push_str("=\"");
                escape(out, v, true);
                out.push('"');
            }
            out.push('>');
            if VOID.contains(&n.name.as_str()) {
                return;
            }
            let raw = matches!(
                n.name.as_str(),
                "script"
                    | "style"
                    | "xmp"
                    | "iframe"
                    | "noembed"
                    | "noframes"
                    | "plaintext"
                    | "noscript"
            );
            for c in &n.children {
                serialize(out, c, raw);
            }
            out.push_str("</");
            out.push_str(&n.name);
            out.push('>');
        }
        _ => {
            for c in &n.children {
                serialize(out, c, false);
            }
        }
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssl_certificate: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_requests: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub console_messages: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extracted_content: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extract_started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extract_completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extract_time_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chunking: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chunks: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mhtml_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<crate::contract::Screenshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clean_html: Option<crate::contract::FormatContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub markdown: Option<crate::contract::FormatContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_html: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_markdown: Option<crate::contract::FormatContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<crate::contract::FormatContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<Link>>,
}

/// Prepared from the original HTML for routing, before URL rewriting/filtering.
/// Its fields stay private so callers cannot mix a DOM with unrelated content.
pub struct PreparedHtml(Box<PreparedDocument>);

// Keep the routing decision small even when it carries both DOMs.
struct PreparedDocument {
    root: Node,
    cleaned: Node,
    markdown: String,
    include: Vec<String>,
    exclude: Vec<String>,
}
impl PreparedHtml {
    pub(crate) fn prepare(html: &str, options: &crate::contract::CrawlOptions) -> Option<Self> {
        let root = parser::parse(html);
        let cleaned = clean(&root, &options.include_tags, &options.exclude_tags);
        let markdown = markdown(&cleaned);
        if markdown.split(space).all(str::is_empty) {
            return None;
        }
        Some(Self(Box::new(PreparedDocument {
            root,
            cleaned,
            markdown,
            include: options.include_tags.clone(),
            exclude: options.exclude_tags.clone(),
        })))
    }
}

// An HTTP-only parse can reuse the downloaded bytes for the reading copy.
// A browser-routing probe may instead have a cached tree and Markdown.
pub(crate) enum Reuse {
    Buffer(String),
    Prepared(Node, String),
}

pub fn process(
    root: Node,
    requested: &str,
    redirected: &str,
    options: &crate::contract::CrawlOptions,
    status: i64,
    response_ms: u64,
) -> ContentData {
    process_cached(
        root,
        requested,
        redirected,
        options,
        status,
        response_ms,
        Reuse::Buffer(String::new()),
    )
}

pub(crate) fn process_prepared(
    prepared: PreparedHtml,
    requested: &str,
    redirected: &str,
    options: &crate::contract::CrawlOptions,
    status: i64,
    response_ms: u64,
) -> ContentData {
    let prepared = *prepared.0;
    let reuse =
        if prepared.include == options.include_tags && prepared.exclude == options.exclude_tags {
            Reuse::Prepared(prepared.cleaned, prepared.markdown)
        } else {
            Reuse::Buffer(String::new())
        };
    process_cached(
        prepared.root,
        requested,
        redirected,
        options,
        status,
        response_ms,
        reuse,
    )
}

pub(crate) fn process_cached(
    mut root: Node,
    requested: &str,
    redirected: &str,
    options: &crate::contract::CrawlOptions,
    status: i64,
    response_ms: u64,
    reuse: Reuse,
) -> ContentData {
    let (cached, buffer) = match reuse {
        Reuse::Buffer(buffer) => (None, buffer),
        Reuse::Prepared(tree, md) => (Some((tree, md)), String::new()),
    };
    use crate::contract::Format;
    // rel=canonical identifies the preferred page for indexing. Relative
    // references use the captured document's URL after redirects.
    let base = document_base(&root, redirected).or_else(|| document_base(&root, requested));
    let mut meta = metadata::with_base(&root, requested, base.as_ref());
    meta["statusCode"] = status.into();
    meta["responseTime"] = response_ms.into();
    // The reference selects raw HTML before link rewriting and cleaning.
    let raw_markdown = (options.formats.contains(&Format::Markdown)
        && options
            .markdown
            .as_ref()
            .and_then(|v| v.pointer("/strategy/source"))
            .and_then(serde_json::Value::as_str)
            == Some("rawHtml"))
    .then(|| markdown(&root));
    let wants_links = options.formats.contains(&Format::Links);
    let wants_clean = options.formats.contains(&Format::CleanHtml)
        || options.formats.contains(&Format::Markdown)
        || options.formats.contains(&Format::Text);
    // Discover links on the original DOM, including navigation that will
    // be omitted from reading output. A links-only request needs no rewrite.
    let allow_private = options.network_policy == Some(crate::network::Policy::Local);
    let mut links = wants_links.then(Vec::new);
    let rewritten = if wants_clean {
        base.as_ref()
            .is_some_and(|url| rewrite_links(&mut root, url, links.as_mut(), allow_private))
    } else {
        if wants_links {
            links = Some(links_with_private(&root, base.as_ref(), allow_private));
        }
        false
    };
    let mut result = ContentData {
        metadata: Some(meta),
        links,
        ..Default::default()
    };
    if wants_clean {
        // Routing checks original links; final output uses absolute links. If
        // rewriting changes the input, reapply cleaning to preserve anchor and
        // image rules. The original HTML is still parsed only once.
        let (cleaned, mut cached_markdown) = cached
            .filter(|_| !rewritten)
            .map(|(cleaned, markdown)| (cleaned, Some(markdown)))
            .unwrap_or_else(|| {
                (
                    clean_owned(root, &options.include_tags, &options.exclude_tags),
                    None,
                )
            });
        let mut serialized = buffer;
        serialized.clear();
        serialize(&mut serialized, &cleaned, false);
        // Avoid retaining a large script-heavy response for a small article.
        if serialized.capacity() > 65536 && serialized.len() < serialized.capacity() / 2 {
            serialized.shrink_to_fit();
        }
        let original = trim(&serialized);
        let strategy = options.filter.as_ref().and_then(|f| f["strategy"].as_str());
        let (filtered, changed) = match strategy {
            Some(strategy) if strategy != "none" => {
                let filtered = crate::filter::run(original, strategy, &options.user_query);
                let changed = filtered != original;
                (filtered, changed)
            }
            _ => {
                let start = serialized.len() - serialized.trim_start_matches(space).len();
                serialized.truncate(start + original.len());
                serialized.drain(..start);
                (serialized, false)
            }
        };
        let cleaned = if changed {
            cached_markdown = None;
            parser::parse(&filtered)
        } else {
            cleaned
        };
        // Text needs the original whitespace. Afterward Markdown can
        // normalize the owned DOM in place instead of cloning every node.
        if options.formats.contains(&Format::Text) {
            result.text = Some(text(&cleaned).into());
        }
        let markdown = (options.formats.contains(&Format::Markdown)
            && (raw_markdown.is_none() || (changed && !filtered.is_empty())))
        .then(|| cached_markdown.unwrap_or_else(|| markdown::markdown_owned(cleaned)));
        if changed && !filtered.is_empty() {
            result.compact_html = Some(filtered.clone());
            if options.formats.contains(&Format::Markdown) {
                result.compact_markdown = markdown.clone().map(Into::into);
            }
        }
        result.clean_html = Some(filtered.into());
        if options.formats.contains(&Format::Markdown) {
            result.markdown = Some(raw_markdown.or(markdown).unwrap().into());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{CrawlOptions, Format};
    use serde_json::{Value, json};

    #[test]
    fn canonical_metadata_does_not_retarget_links_after_a_redirect() {
        let requested = "https://short.example/item";
        let final_url = "https://docs.example/guide/page?lang=en#old";
        let expected = [
            "https://docs.example/guide/page?lang=en#overview",
            "https://docs.example/guide/page?lang=en#details",
            "https://docs.example/tools/editor",
            "https://docs.example/guide/next",
            "https://docs.example/guide/page?lang=fr",
            "https://assets.example/help",
            "http://other.example/keep",
        ];
        for canonical in [
            "https://docs.example/preferred/",
            "https://archive.example/legacy/",
            "../alternate",
        ] {
            let root = parser::parse(&format!(
                r##"
                <link rel="canonical" href="{canonical}"><link rel="icon" href="icon.png">
                <main><a href="#overview">Overview</a><a href="#details">Details</a>
                <a href="/tools/editor">Editor</a><a href="next">Next</a>
                <a href="?lang=fr">French</a><a href="//assets.example/help">Help</a>
                <a href="http://other.example/keep">External</a><img src="diagram.png"></main>"##
            ));
            let options: CrawlOptions =
                serde_json::from_str(r#"{"formats":["links","markdown","cleanHtml"]}"#).unwrap();
            let result = process(root, requested, final_url, &options, 200, 1);
            let meta = result.metadata.unwrap();
            assert_eq!(meta["url"], requested);
            assert_eq!(meta["canonical"], canonical);
            assert_eq!(meta["icon"], "https://docs.example/guide/icon.png");
            let actual = result.links.unwrap();
            assert_eq!(
                actual.iter().map(|l| l.href.as_str()).collect::<Vec<_>>(),
                expected
            );
            for output in [
                result.clean_html.unwrap().content,
                result.markdown.unwrap().content,
            ] {
                for href in expected {
                    assert!(output.contains(href), "{href} in {output}");
                }
                assert!(output.contains("https://docs.example/guide/diagram.png"));
            }
        }
    }

    #[test]
    fn first_document_base_applies_consistently_before_cleaning() {
        let final_url = "https://site.example/manual/chapter/page";
        let options: CrawlOptions = serde_json::from_str(r#"{"formats":["links"]}"#).unwrap();
        for (base, expected) in [
            ("../assets/", "https://site.example/manual/assets/next"),
            ("//cdn.example/help/", "https://cdn.example/help/next"),
            ("", "https://site.example/manual/chapter/next"),
            ("http://[", "https://site.example/manual/chapter/next"),
            (
                "data:text/plain,unused",
                "https://site.example/manual/chapter/next",
            ),
            (
                "javascript:void(0)",
                "https://site.example/manual/chapter/next",
            ),
        ] {
            let mut root = parser::parse(&format!(
                r#"
                <template><base href="/inert/"></template><base target="_blank">
                <link rel="canonical" href="https://archive.example/">
                <nav><a href="next">Next</a></nav>
                <base href="{base}"><base href="https://later.example/">
                <main><img src="next"></main>"#
            ));
            let result = process(
                root.clone(),
                "https://short.example/",
                final_url,
                &options,
                200,
                1,
            );
            assert_eq!(result.links.unwrap()[0].href, expected);
            assert_eq!(links(&root, final_url)[0].href, expected);
            absolute_links(&mut root, final_url);
            assert!(markdown(&clean(&root, &[], &[])).contains(expected));
        }
    }

    #[test]
    fn removes_interactive_overlays_and_link_menus_without_losing_document_panels() {
        let root = parser::parse(
            r#"
          <div class="page-nav"><a href="/a"><span>Alpha</span></a><a href="/b">Beta</a>
              <a href="/c">Gamma</a><a href="/d">Delta</a></div>
          <div id="consent-settings"><div role="tabpanel">Advertising choices</div>
              <input><button>Apply</button></div>
          <div role="dialog">Set preferences<button>Agree</button></div>
          <div aria-hidden="true" style="position:absolute">Closed menu
              <a href="/1">A</a><a href="/2">B</a><a href="/3">C</a></div>
          <div><div role="main">
            <nav><div role="tablist">Site settings</div><input>
              <a href="/1">First</a><a href="/2">Second</a><a href="/3">Third</a></nav>
            <article id="cookie"><header>Cookie recipe</header><input><input></article>
            <div role="tabpanel" hidden>Reference data<input><input></div>
            <div aria-hidden="true">Slide details<input><input></div>
          </div></div>
          <aside>Useful explanation of the sources in the appendix.
            <a href="/a">A</a><a href="/b">B</a><a href="/c">C</a><a href="/d">D</a></aside>"#,
        );
        let cleaned = clean(&root, &[], &[]);
        for output in [markdown(&cleaned), text(&cleaned)] {
            for s in [
                "Alpha",
                "Advertising choices",
                "Set preferences",
                "Closed menu",
                "Site settings",
            ] {
                assert!(!output.contains(s), "{output}");
            }
            for s in ["Cookie recipe", "Useful explanation"] {
                assert!(output.contains(s), "{output}");
            }
        }
        // Plain text omits aria-hidden and hidden content by design.
        for s in ["Reference data", "Slide details"] {
            assert!(markdown(&cleaned).contains(s));
            assert!(!text(&cleaned).contains(s));
        }
        let included = clean(&root, &["div".into(), "nav".into()], &[]);
        assert!(markdown(&included).contains("Advertising choices"));
        assert!(markdown(&included).contains("Site settings"));
    }

    #[test]
    fn skips_open_single_action_modals_only_outside_the_document() {
        let popup = r#"<div open class="widget__Modal-panel">
            <p>Subscribe for updates</p><button>Continue</button></div>"#;
        let root = parser::parse(&format!(
            r#"<main><p>Story</p><div class="modal" open>Inline example<button>Try</button></div></main>
            {popup}
            <div class="modal">Example code<button>Copy</button></div>
            <div class="modal" open><article>Related story</article><button>Save</button></div>
            <div role="alert" open>Service update<button>Details</button></div>"#
        ));
        let cleaned = clean(&root, &[], &[]);
        for output in [markdown(&cleaned), text(&cleaned)] {
            assert!(!output.contains("Subscribe for updates"), "{output}");
            for s in [
                "Story",
                "Inline example",
                "Example code",
                "Related story",
                "Service update",
            ] {
                assert!(output.contains(s), "{output}");
            }
        }
        let standalone = clean(&parser::parse(popup), &[], &[]);
        assert!(markdown(&standalone).contains("Subscribe for updates"));
    }

    #[test]
    fn inline_media_and_empty_hit_areas_do_not_supply_reading_text() {
        let root = parser::parse(
            r##"
            <p><img src=" DaTa:image/svg+xml,%3Csvg%3E" alt="Flow diagram"></p>
            <a href="data:text/plain,inline">Download</a>
            <div><a href="/details" aria-label="Auto label"></a><span>Details</span></div>
            <p><a href="/manual" aria-label="Manual"></a></p>
            <p><a href="/empty"></a></p>
            <a href="https://example.org/">https://example.org/</a>
            <h2><a href="/guide#intro"></a>Intro</h2>"##,
        );
        let cleaned = clean(&root, &[], &[]);
        let md = markdown(&cleaned);
        for needle in [
            "Flow diagram",
            "Download",
            "Details",
            "[Manual](/manual)",
            "[https://example.org/](https://example.org/)",
            "[Intro](/guide#intro)",
        ] {
            assert!(md.contains(needle), "{md}");
        }
        for needle in ["%3Csvg", "data:text", "Auto label", "/empty"] {
            assert!(!md.contains(needle), "{md}");
        }
        assert!(text(&cleaned).contains("Flow diagram"));
        assert!(!markdown(&root).contains("%3Csvg"));
        assert!(html(&root).contains("%3Csvg"));
        assert!(html(&clean(&root, &["img".into()], &[])).contains("%3Csvg"));
        assert!(
            links(&root, "https://example.org/")
                .iter()
                .any(|l| l.href == "https://example.org/details")
        );
    }

    #[test]
    fn keeps_prompted_choices_and_suppresses_closed_ui() {
        let root = parser::parse(
            r#"
          <header role="banner">Global navigation</header>
          <main><article><header>Route planner</header>
          <p>Where will you board?</p>
          <ul><li><button onclick="go()"><span>At the departure terminal</span></button></li>
              <li><button><span>At an intermediate stop</span></button></li></ul>
          <p><button aria-controls="help" aria-expanded="false">See the complete instructions
              <strong>without choosing a departure point</strong></button></p>
          <div id="help">Travel details</div>
          <dialog>Closed prompt</dialog><dialog open>Open prompt</dialog>
          <form hidden>Unused feedback form</form>
          <ul role="menu"><li><button><span>Update your details</span></button></li>
              <li><button><span>Manage your account</span></button></li></ul>
          </article></main>"#,
        );
        let cleaned = clean(&root, &[], &[]);
        for output in [markdown(&cleaned), text(&cleaned)] {
            for s in [
                "Route planner",
                "departure terminal",
                "intermediate stop",
                "without choosing",
                "Travel details",
                "Open prompt",
            ] {
                assert!(output.contains(s), "{s} in {output}");
            }
            for s in [
                "Global navigation",
                "Closed prompt",
                "Unused feedback",
                "your account",
            ] {
                assert!(!output.contains(s), "{s} in {output}");
            }
        }
        assert!(!html(&cleaned).contains("onclick"));
        assert!(!markdown(&clean(&root, &[], &["button".into()])).contains("intermediate stop"));
        assert!(html(&clean(&root, &["button".into()], &[])).contains("onclick"));
        assert!(markdown(&clean(&root, &["dialog".into()], &[])).contains("Closed prompt"));
    }

    #[test]
    fn hidden_overlays_are_distinct_from_collapsed_content() {
        let root = parser::parse(
            r#"
          <div tabindex="0" style="DISPLAY: None !important; position: fixed">Shortcuts</div>
          <div tabindex="0" style="display:none;display:block;position:fixed">Shown</div>
          <main><section role="dialog" aria-hidden="true">Preferences</section>
          <section aria-modal="true" hidden>Survey</section>
          <section role="dialog">Announcement</section>
          <div tabindex="-1" style="display:none">More details</div>
          <section role="tabpanel" hidden>Reference</section></main>"#,
        );
        let output = markdown(&clean(&root, &[], &[]));
        for visible in ["Shown", "Announcement", "More details", "Reference"] {
            assert!(output.contains(visible), "{output}");
        }
        for hidden in ["Preferences", "Survey", "Shortcuts"] {
            assert!(!output.contains(hidden), "{output}");
        }
        assert!(text(&clean(&root, &["div".into()], &[])).contains("Shortcuts"));
    }

    #[test]
    fn separates_badges_and_preserves_compact_linked_disclosures() {
        let root = parser::parse(
            r##"
          <main><button aria-expanded="false"><span>Rail</span>
          <div><span><a href="#route"><span>North</span><span>bound</span></a></span>
          <div>Via the lake</div></div></button>
          <button aria-expanded="false"><span>Open</span><a href="#more">Control panel</a></button>
          <button aria-expanded="false" aria-haspopup="menu"><span>Edit</span><a href="#menu">Orders</a><span>Options</span></button>
          <button><strong>B42</strong><div><p>Delayed</p></div></button>
          <button><strong>12</strong><span>Unread</span></button>
          <label><span type="rail">Train</span><span tabindex="0">Express</span></label>
          <label><span>Inter</span><span>national</span></label></main>"##,
        );
        let cleaned = clean(&root, &[], &[]);
        for output in [markdown(&cleaned), text(&cleaned)] {
            for label in [
                "Northbound",
                "Via the lake",
                "Train Express",
                "B42",
                "Delayed",
                "International",
            ] {
                assert!(output.contains(label), "{output}");
            }
            assert!(
                !output.contains("Control panel")
                    && !output.contains("Orders")
                    && !output.contains("Unread")
            );
        }
        assert!(!markdown(&clean(&root, &[], &["button".into()])).contains("Northbound"));
    }

    #[test]
    fn keeps_records_without_reintroducing_interactive_controls() {
        let root = parser::parse(
            r#"
          <button onclick="doSomething()"><span>Harbor concert</span><time>19:30</time></button>
          <button><article><h3>Oak desk</h3><span>Natural finish</span><data>€329</data></article></button>
          <button aria-pressed="false"><div><span>West junction</span><span>Platform 8</span><time>07:35</time></div></button>
          <button><span>Search</span></button>
          <button aria-haspopup="dialog"><span>Manage preferences</span><span>12 options</span></button>
          <button type="submit"><span>Confirm booking</span><span>2 tickets</span></button>
          <button aria-pressed="false"><span>Save to favorites</span><span>23</span></button>
          <button hidden><span>Archived concert</span><time>12:34</time></button>
          <button><svg><title>Icon 12</title></svg><span>Open your account</span></button>
        "#,
        );
        let cleaned = clean(&root, &[], &[]);
        for output in [markdown(&cleaned), text(&cleaned)] {
            for expected in [
                "Harbor concert 19:30",
                "Oak desk",
                "Natural finish €329",
                "West junction Platform 8",
            ] {
                assert!(output.contains(expected), "{expected} in {output}");
            }
            for control in [
                "Search",
                "preferences",
                "booking",
                "Archived",
                "account",
                "favorites",
            ] {
                assert!(!output.contains(control), "{output}");
            }
        }
        assert!(!html(&cleaned).contains("<button"));
        assert!(!html(&cleaned).contains("onclick"));
        let tags = ["BUTTON".to_string()];
        assert!(html(&clean(&root, &tags, &[])).contains("<button><span>Search"));
        assert!(markdown(&clean(&root, &[], &tags)).is_empty());
    }

    #[test]
    fn keeps_section_labels_and_selected_values() {
        let root = parser::parse(
            r#"
          <h2><button aria-expanded="false">Delivery</button></h2>
          <button role="tab" aria-controls="specs">Dimensions</button>
          <button role="combobox" aria-haspopup="listbox">Forest green</button>
          <button aria-haspopup="menu">Actions</button>
        "#,
        );
        assert_eq!(
            markdown(&clean(&root, &[], &[])),
            "## Delivery\n\nDimensions\n\nForest green"
        );
    }

    #[test]
    fn keeps_descriptive_cards_and_related_tab_labels() {
        let root = parser::parse(
            r#"<main>
          <button><span>Rainforests</span><span>Explore the biodiversity of tropical forest ecosystems.</span></button>
          <button><span>Manage</span><span>preferences</span></button>
          <nav><div role="tablist"><button role="tab">Habitat</button><button role="tab">Climate</button></div></nav>
          <button role="tab">Unrelated</button>
        </main>"#,
        );
        let output = markdown(&clean(&root, &[], &[]));
        assert!(
            output.contains("Rainforests Explore the biodiversity"),
            "{output}"
        );
        assert!(output.contains("Habitat") && output.contains("Climate"));
        assert!(!output.contains("preferences") && !output.contains("Unrelated"));
    }

    #[test]
    fn scopes_chapters_and_pagination_to_the_document() {
        let root = parser::parse(
            r#"
          <header><nav aria-labelledby="topics"><ul><li><a href="/news">News</a></li></ul></nav></header>
          <main>
            <nav><h2>Chapters</h2><ol><li><a href="/a">Introduction</a></li><li><a href="/b">Analysis</a></li></ol></nav>
            <nav><a href="/b" rel="next">Next chapter</a></nav>
            <nav aria-label="Browse"><a href="/c"><span>Previous</span> <span>Survey</span></a><a href="/d"><span>Next</span> <span>Findings</span></a></nav>
            <nav><a href="?p=1">1</a><a href="?p=2">2</a><a href="?p=3">3</a></nav>
            <nav aria-label="Menu"><ul><li><h3>Store</h3><a href="/sale">Sale</a></li></ul></nav>
            <nav hidden><a href="/x" rel="next">Hidden</a></nav>
          </main>"#,
        );
        let output = markdown(&clean(&root, &[], &[]));
        for expected in [
            "Introduction",
            "Analysis",
            "Next chapter",
            "Survey",
            "Findings",
            "?p=3",
        ] {
            assert!(output.contains(expected), "{expected} in {output}");
        }
        for noise in ["News", "Store", "Hidden"] {
            assert!(!output.contains(noise), "{output}");
        }
        assert!(markdown(&clean(&root, &[], &["nav".into()])).is_empty());
    }

    #[test]
    fn separates_options_from_each_other_and_their_label() {
        let root = parser::parse(
            "<label>Season<select><optgroup><option>Spring</option><option>Summer</option></optgroup></select></label>",
        );
        for output in [markdown(&root), text(&root)] {
            assert_eq!(
                output.split_whitespace().collect::<Vec<_>>(),
                ["Season", "Spring", "Summer"]
            );
        }
    }

    #[test]
    fn keeps_a_document_outline_and_skips_cross_page_menus() {
        let root = parser::parse(
            r##"
          <nav><h2>Sections</h2><a href="#a">Arrival</a> <a href="#b">Departure</a></nav>
          <nav><h2>Services</h2><a href="/news#top">News</a><a href="/shop#top">Shop</a></nav>
        "##,
        );
        let output = markdown(&clean(&root, &[], &[]));
        assert!(
            output.contains("## Sections") && output.contains("Arrival Departure"),
            "{output}"
        );
        assert!(!output.contains("Services"));
        assert!(markdown(&clean(&root, &[], &["nav".into()])).is_empty());
    }

    #[test]
    fn matches_focused_reference_content_contracts() {
        let fixtures: Vec<Value> =
            serde_json::from_str(include_str!("../../../tests/content-contract.json")).unwrap();
        for fixture in fixtures {
            let mut options = fixture["options"].clone();
            options["formats"] = json!(["markdown", "cleanHtml", "links", "text"]);
            let options = serde_json::from_value(options).unwrap();
            let root = serde_json::from_value(fixture["dom"].clone()).unwrap();
            let result = process(
                root,
                fixture["url"].as_str().unwrap(),
                fixture["url"].as_str().unwrap(),
                &options,
                200,
                7,
            );
            assert_eq!(
                serde_json::to_value(result).unwrap(),
                fixture["expected"]["data"],
                "{}",
                fixture["name"]
            );
        }
    }

    #[test]
    fn default_and_explicit_format_selection_preserve_result_shapes() {
        let fixture: Vec<Value> =
            serde_json::from_str(include_str!("../../../tests/content-contract.json")).unwrap();
        let fixture = &fixture[0];
        let defaults: CrawlOptions = serde_json::from_str("{}").unwrap();
        assert!(defaults.formats == vec![Format::Markdown, Format::CleanHtml]);
        for (options, keys) in [
            (json!({}), vec!["metadata", "cleanHtml", "markdown"]),
            (json!({"formats":[]}), vec!["metadata"]),
            (json!({"formats":["rawHtml"]}), vec!["metadata"]),
            (
                json!({"formats":["cleanHtml"]}),
                vec!["metadata", "cleanHtml"],
            ),
            (
                json!({"formats":["markdown"]}),
                vec!["metadata", "cleanHtml", "markdown"],
            ),
            (json!({"formats":["links"]}), vec!["metadata", "links"]),
            (
                json!({"formats":["text"]}),
                vec!["metadata", "cleanHtml", "text"],
            ),
        ] {
            let root = serde_json::from_value(fixture["dom"].clone()).unwrap();
            let options = serde_json::from_value(options).unwrap();
            let result = serde_json::to_value(process(
                root,
                "https://example.com/",
                "https://example.com/",
                &options,
                200,
                7,
            ))
            .unwrap();
            assert_eq!(result.as_object().unwrap().len(), keys.len());
            for key in keys {
                assert!(result.get(key).is_some(), "{key}");
            }
        }
    }
}
