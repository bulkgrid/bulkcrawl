//! Native HTML5 parsing for HTTP responses; scripts are never executed.
mod direct;
mod simple;
mod tokens;
use super::Node;
use html5ever::{parse_document, tendril::TendrilSink};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
pub(super) use tokens::feed;

#[cfg(test)]
thread_local! { pub(crate) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub fn parse(html: &str) -> Node {
    #[cfg(test)]
    PARSES.with(|count| count.set(count.get() + 1));
    simple::parse(html)
        .or_else(|| direct::parse(html))
        .unwrap_or_else(|| parse_html5(html))
}

fn parse_html5(html: &str) -> Node {
    fn tree(handle: Handle) -> Node {
        let mut node = Node::default();
        match &handle.data {
            NodeData::Document => node.node_type = 9,
            NodeData::Doctype { name, .. } => {
                node.node_type = 10;
                node.name = (&**name).into();
            }
            NodeData::Text { contents } => {
                node.node_type = 3;
                node.value = contents.borrow().as_ref().into();
            }
            NodeData::Comment { contents } => {
                node.node_type = 8;
                node.value = contents.as_ref().into();
            }
            NodeData::Element {
                name,
                attrs,
                template_contents,
                ..
            } => {
                node.node_type = 1;
                node.name = name.local.clone().into();
                node.attrs = attrs
                    .borrow()
                    .iter()
                    .map(|a| {
                        (
                            a.name
                                .prefix
                                .as_ref()
                                .filter(|p| !p.is_empty())
                                .map(|p| format!("{p}:{}", a.name.local).into())
                                .unwrap_or_else(|| a.name.local.clone().into()),
                            a.value.as_ref().into(),
                        )
                    })
                    .collect();
                if let Some(template) = template_contents.take() {
                    node.children.push(tree(template));
                }
            }
            _ => {}
        }
        // Release parser allocations as each subtree is consumed.
        let children = handle.children.take();
        drop(handle);
        node.children.reserve_exact(children.len());
        for child in children {
            node.children.push(tree(child));
        }
        if node.name == "iframe"
            && let Some(src) = node.attr("srcdoc").filter(|s| !s.is_empty())
        {
            node.srcdoc = Some(Box::new(parse(src)));
        }
        node
    }
    let dom = parse_document(RcDom::default(), Default::default()).one(html);
    tree(dom.document)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_tokens_match_html5_tree_construction() {
        let cases = [
            "<!DOCTYPE html>\n<title>See &notin; &amp; &#x20AC;</title><p a='1>2' A=3>Rock &amp; roll",
            "<table><tr><th>One<th>Two<tr><td>Three<td>Four</table>",
            "<h1>A<!--test-->b</h1><p>First<p>Second",
            "<a href='?x=3&amp;url=4&copy=5'>a&copy \r\n&#x41; &#128640;</a>",
            "<details open><summary>Test</summary><p>hello</p></details>",
            "<svg viewBox='0 0 2 3'><text>A<tspan>B</tspan></text><path d='M1'/></svg>",
            "<math><mi>n</mi><annotation-xml encoding='text/html'><p>X</p></annotation-xml></math>",
            "<iframe srcdoc='&lt;p&gt;Sub'></iframe><pre>\n  a\tb</pre>",
            "<script>const text='<a href=x>test'; if(3<4){}</script><style>body{}</style><p>After",
            "<textarea>\n &amp; <a href=x>ignore</a></textarea><noscript><a href=q>empty</a></noscript>",
            "<!-- regular --><?ignore?><main>5 < 10, 8 > 7. A & b &notreal; &lt  &gt;</main>",
            "<title>T</title><ul><li>one<li>two</ul><div lang=en-GB><p>A<em>B</em></div>",
            "<div data-id='a' data-id='b'><img alt='🛠' src=/one><br/><input disabled></div>",
        ];
        for html in cases {
            assert_eq!(
                direct::parse(html).expect(html),
                parse_html5(html),
                "{html}"
            );
        }
    }

    #[test]
    fn fallback_matches_reparenting_raw_text_and_foreign_content() {
        for doc in [
            "<table>misplaced<tr><td>A</table>",
            "<b>one<p>two</b>three</p>",
            "<template><base href='/bad'><div>test</div></template><p>After",
            "<script><!--<script> 'a' </script> --></script><h1>After</h1>",
            "<svg><![CDATA[<fake>hello</fake>]]></svg>",
            "<p>before\0after</p>",
            "<b title='unterminated",
            "<p>escaped &#x80; and &#99</p>",
            "<plaintext>literal<a href=x>text</a>",
            "<!-->After<a href=''>link</a>",
        ] {
            assert_eq!(parse(doc), parse_html5(doc), "{doc}");
        }
    }
}
