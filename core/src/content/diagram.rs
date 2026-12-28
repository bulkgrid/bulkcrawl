//! Read visible SVG labels in document order without interpreting geometry.
use super::{Node, trim};

pub(super) fn collapsed(node: &Node) -> bool {
    node.attr("style").is_some_and(|style| {
        style
            .split(';')
            .rev()
            .filter_map(|s| s.split_once(':'))
            .find(|(key, _)| key.trim().eq_ignore_ascii_case("display"))
            .is_some_and(|(_, value)| {
                value
                    .split('!')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("none")
            })
    })
}

fn invisible(node: &Node) -> bool {
    node.attr("hidden").is_some()
        || node.attr("aria-hidden") == Some("true")
        || node.attr("style").is_some_and(|style| {
            style.split(';').any(|declaration| {
                let Some((key, value)) = declaration.split_once(':') else {
                    return false;
                };
                let value = value.split('!').next().unwrap_or("").trim();
                key.trim().eq_ignore_ascii_case("display") && value.eq_ignore_ascii_case("none")
                    || key.trim().eq_ignore_ascii_case("visibility")
                        && value.eq_ignore_ascii_case("hidden")
            })
        })
}

fn skip(node: &Node) -> bool {
    matches!(
        node.name.as_str(),
        "defs"
            | "symbol"
            | "mask"
            | "clipPath"
            | "pattern"
            | "marker"
            | "metadata"
            | "script"
            | "style"
    ) || invisible(node)
}

fn count(node: &Node, remaining: &mut usize) {
    if *remaining == 0 || skip(node) {
        return;
    }
    if node.name == "text" && !trim(&node.text()).is_empty() {
        *remaining -= 1;
        return;
    }
    for child in &node.children {
        count(child, remaining);
    }
}

fn diagram(node: &Node) -> bool {
    let mut remaining = 2;
    count(node, &mut remaining);
    remaining == 0
}

// Hidden disclosure panels can contain diagrams as well as many controls.
// Only rescue figures from an otherwise discarded panel, never its controls.
pub(super) fn recover(node: Node, out: &mut Vec<Node>) {
    if matches!(
        node.name.as_str(),
        "nav" | "header" | "footer" | "form" | "button" | "template" | "dialog" | "aside"
    ) || matches!(
        node.attr("role"),
        Some("navigation" | "menu" | "dialog" | "alertdialog" | "menubar")
    ) || node.attr("aria-modal") == Some("true")
        || node.attr("aria-hidden") == Some("true")
        || node.attr("hidden").is_some()
    {
        return;
    }
    if node.name == "svg" {
        if diagram(&node)
            && let Some(text) = labels(&node)
            && !text.is_empty()
        {
            out.push(Node {
                node_type: 1,
                name: "p".into(),
                children: thin_vec::thin_vec![Node {
                    node_type: 3,
                    value: text.into(),
                    ..Default::default()
                }],
                ..Default::default()
            });
        }
    } else {
        for child in node.children {
            if child.node_type == 1 {
                recover(child, out);
            }
        }
    }
}

pub(super) fn labels(node: &Node) -> Option<String> {
    fn collect(n: &Node, within: bool, labels: &mut Vec<String>) -> Option<()> {
        if skip(n) {
            return Some(());
        }
        if matches!(n.name.as_str(), "foreignObject" | "a") {
            return None;
        }
        if n.node_type == 3 {
            if within {
                labels.last_mut()?.push_str(&n.value);
            } else if !trim(&n.value).is_empty() {
                return None;
            }
        }
        let start = matches!(n.name.as_str(), "text" | "title" | "desc");
        if start {
            labels.push(String::new());
        }
        for c in &n.children {
            collect(c, within || start, labels)?;
        }
        Some(())
    }
    if invisible(node) {
        return Some(String::new());
    }
    let mut values = Vec::new();
    collect(node, false, &mut values)?;
    let labels: Vec<_> = values
        .iter()
        .map(|s| trim(s))
        .filter(|s| !s.is_empty())
        .collect();
    Some(labels.join(" "))
}

#[cfg(test)]
mod tests {
    use crate::content::{clean, links, markdown, parser, text};
    #[test]
    fn visible_labels_and_collapsed_figures_survive_without_controls() {
        let doc = parser::parse(
            r#"<main>
        <svg><title>Breakdown</title><defs><text>Symbol</text></defs><text>Q<tspan>1</tspan></text><text>12%</text><text aria-hidden="true">Hidden</text></svg>
        <svg><defs><text>Symbol</text></defs></svg>
        <svg><g aria-hidden="true"><text>Hidden</text></g></svg>
        <div style="display: none"><button>Close</button><button>Toggle</button>
          <a href="/detail">Link</a><svg><text>Start</text><text>End</text></svg>
          <svg aria-hidden="true"><text>Icon</text><text>Menu</text></svg>
        </div></main>"#,
        );
        assert_eq!(links(&doc, "https://a.example/").len(), 1);
        let cleaned = clean(&doc, &[], &[]);
        for output in [text(&cleaned), markdown(&cleaned)] {
            assert!(
                output.contains("Breakdown Q1 12%") && output.contains("Start End"),
                "{output}"
            );
            for word in ["Symbol", "Hidden", "Close", "Toggle", "Icon", "Menu"] {
                assert!(!output.contains(word), "{output}");
            }
        }
        let excluded = clean(&doc, &[], &["svg".into()]);
        assert!(!markdown(&excluded).contains("Start"));
    }
}
