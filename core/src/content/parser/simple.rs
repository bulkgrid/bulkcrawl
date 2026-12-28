//! Direct DOM construction for explicitly balanced HTML. Only accept syntax
//! that needs no character decoding, implied tags or tree corrections.
//! On any ambiguity, discard the partial tree and parse the original input
//! with html5ever. This path never extracts content or selects links itself.
use super::Node;

#[derive(Clone, Copy, PartialEq)]
enum Context {
    Head,
    Flow,
    Inline,
    Title,
    List,
}

fn whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0c')
}

fn start_tag(input: &mut &str) -> Option<Node> {
    let (tag, rest) = input.strip_prefix('<')?.split_once('>')?;
    let end = tag.find(whitespace).unwrap_or(tag.len());
    let name = &tag[..end];
    let mut node = Node {
        node_type: 1,
        name: name.into(),
        ..Default::default()
    };
    let mut attrs = &tag[end..];
    while !attrs.is_empty() {
        let next = attrs.trim_start_matches(whitespace);
        if next.is_empty() {
            break;
        }
        if next.len() == attrs.len() || node.attrs.len() >= 32 {
            return None;
        }
        let (key, value) = next.split_once('=')?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
            || node.attr(key).is_some()
        {
            return None;
        }
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, tail) = value[1..].split_once(quote)?;
        node.attrs.push((key.into(), value.into()));
        attrs = tail;
    }
    *input = rest;
    Some(node)
}

fn children(
    input: &mut &str,
    parent: &mut Node,
    context: Context,
    in_link: bool,
    depth: u8,
) -> Option<()> {
    if depth > 48 {
        return None;
    }
    loop {
        if let Some(close) = input.strip_prefix("</") {
            *input = close
                .strip_prefix(parent.name.as_str())?
                .strip_prefix('>')?;
            return Some(());
        }
        if !input.starts_with('<') {
            let at = input.find('<')?;
            let text = &input[..at];
            if matches!(context, Context::Head | Context::List) && !text.chars().all(whitespace) {
                return None;
            }
            let text = Node {
                node_type: 3,
                value: text.into(),
                ..Default::default()
            };
            *input = &input[at..];
            if parent.children.is_empty() && input.starts_with("</") {
                parent.children = thin_vec::thin_vec![text];
            } else {
                parent.children.push(text);
            }
            continue;
        }
        let mut node = start_tag(input)?;
        let name = node.name.as_str();
        let kind = match context {
            Context::Title => return None,
            Context::Head => match name {
                "meta" | "link" | "base" => None,
                "title" => Some(Context::Title),
                _ => return None,
            },
            Context::List if name == "li" => Some(Context::Flow),
            Context::List => return None,
            Context::Flow | Context::Inline => match name {
                "br" | "img" | "wbr" => None,
                "a" if !in_link => Some(Context::Inline),
                "strong" | "em" | "code" | "span" | "time" | "small" | "b" | "i" | "s" | "u"
                | "mark" | "sub" | "sup" | "abbr" | "cite" | "label" => Some(Context::Inline),
                _ if context != Context::Flow => return None,
                "ol" | "ul" => Some(Context::List),
                "hr" => None,
                "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Some(Context::Inline),
                "header" | "main" | "section" | "div" | "figure" | "figcaption" | "aside"
                | "nav" | "article" | "blockquote" | "address" | "footer" => Some(Context::Flow),
                _ => return None,
            },
        };
        if let Some(kind) = kind {
            let inside = in_link || name == "a";
            children(input, &mut node, kind, inside, depth + 1)?;
        }
        parent.children.push(node);
    }
}

pub(super) fn parse(mut input: &str) -> Option<Node> {
    if input.len() > 256 * 1024
        || !input.ends_with("</body></html>")
        || input.contains('&')
        || input.contains('\r')
        || input.contains('\0')
    {
        return None;
    }
    let mut doc = Node {
        node_type: 9,
        ..Default::default()
    };
    input = input.trim_start_matches(whitespace);
    if let Some(rest) = input
        .strip_prefix("<!doctype html>")
        .or_else(|| input.strip_prefix("<!DOCTYPE html>"))
    {
        doc.children.push(Node {
            node_type: 10,
            name: "html".into(),
            ..Default::default()
        });
        input = rest.trim_start_matches(whitespace);
    }
    let mut html = start_tag(&mut input)?;
    if html.name != "html" {
        return None;
    }
    input = input.trim_start_matches(whitespace);
    let mut head = start_tag(&mut input)?;
    if head.name != "head" {
        return None;
    }
    children(&mut input, &mut head, Context::Head, false, 0)?;
    html.children.push(head);
    let before_body = input.trim_start_matches(whitespace);
    if input.len() != before_body.len() {
        html.children.push(Node {
            node_type: 3,
            value: input[..input.len() - before_body.len()].into(),
            ..Default::default()
        });
        input = before_body;
    }
    let mut body = start_tag(&mut input)?;
    if body.name != "body" {
        return None;
    }
    children(&mut input, &mut body, Context::Flow, false, 0)?;
    if input != "</html>" {
        return None;
    }
    html.children.push(body);
    doc.children.push(html);
    Some(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_tree_matches_html5ever() {
        let heads = [
            "<title>旅行</title>",
            "<base href='/guide/'><meta name=\"author\" content=\"Smith\">",
            "",
        ];
        let parts = [
            "<p>  A plain paragraph. </p>",
            "<div><h3>Heading</h3><span>one</span> two</div>",
            "<ul><li>1<ol><li>two</li></ol></li><li>three</li></ul>",
            "<a href='../a' rel='nofollow'><b>Next</b></a>",
            "<img src='ä.png' alt='hello'>",
            "<p><strong>A <em>nested</em> phrase.</strong><br>Another</p>",
            " hello ",
            "<aside><nav><a href='?lang=en'>language</a></nav></aside>",
        ];
        for head in heads {
            for a in parts {
                for b in parts {
                    let html = format!(
                        "<!doctype html>\n<html lang='de'>\n<head>{head}</head>\n<body><main>{a}{b}</main></body></html>"
                    );
                    let actual = parse(&html).unwrap();
                    assert_eq!(actual, super::super::parse_html5(&html), "{html}");
                }
            }
        }
    }

    #[test]
    fn ambiguous_documents_use_html5ever() {
        for body in [
            "<p>unclosed",
            "a &amp; b",
            "<p>one<p>two</p></p>",
            "<a><a></a></a>",
            "<p><div></div></p>",
            "<script>document.write('hello')</script>",
            "<div id='a' id='b'></div>",
            "<textarea>hello</textarea>",
            "<template>hi</template>",
            "<svg></svg>",
            "<ul><li>hello</ul>",
            "<p>a\rb</p>",
            "<a href='x>y'>link</a>",
        ] {
            let html = format!("<html><head></head><body>{body}</body></html>");
            assert!(parse(&html).is_none(), "{html}");
        }
    }
}
