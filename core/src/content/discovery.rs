//! Collect original anchor records and metadata without materializing the body DOM.
//! HTML5 tokenization handles character references, quoted attributes and comments.
//! When tree correction could change a record, let the full parser decide instead.
use super::{ContentData, Link, Node, heading, label, link, metadata};
use crate::contract::CrawlOptions;
use html5ever::tokenizer::{EndTag, Tag, Token, TokenSink, TokenSinkResult, states};
use std::cell::RefCell;
use url::Url;

struct Capture {
    name: String,
    index: usize,
    value: String,
}

struct Discovery {
    base: Url,
    explicit_base: bool,
    saw_href: bool,
    private: bool,
    links: Vec<Link>,
    anchor: Option<String>,
    metadata: Node,
    captures: Vec<Capture>,
    fallback: bool,
    template: usize,
    svg: usize,
    select: usize,
}

fn attr<'a>(tag: &'a Tag, key: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|a| &*a.name.local == key)
        .map(|a| &*a.value)
}

impl Discovery {
    fn close(&mut self, name: &str) {
        match name {
            "a" => {
                if let Some(text) = self.anchor.take() {
                    self.links.last_mut().unwrap().text = label(text);
                }
            }
            "template" => self.template = self.template.saturating_sub(1),
            "svg" => self.svg = self.svg.saturating_sub(1),
            "select" => self.select = self.select.saturating_sub(1),
            _ => {}
        }
        if let Some(i) = self.captures.iter().rposition(|c| c.name == name) {
            let c = self.captures.remove(i);
            self.metadata.children[c.index].children.push(Node {
                node_type: 3,
                value: c.value.into(),
                ..Default::default()
            });
        }
    }

    fn start(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        use TokenSinkResult::{Continue, RawData};
        let name = &*tag.name;
        match name {
            "a" => {
                if self.anchor.is_some()
                    || self.select > 0
                    || self.svg > 0 && attr(tag, "href").is_none()
                {
                    self.fallback = true;
                    return Continue;
                }
                let href = attr(tag, "href");
                self.saw_href |= href.is_some();
                if let Some(href) = href
                    && let Some(a) = link(
                        &self.base,
                        href,
                        attr(tag, "rel").unwrap_or(""),
                        attr(tag, "title"),
                        self.private,
                    )
                {
                    self.links.push(a);
                    self.anchor = Some(String::new());
                }
            }
            "base" if !self.explicit_base && self.template == 0 => {
                if let Some(href) = attr(tag, "href") {
                    if self.saw_href || self.select > 0 {
                        self.fallback = true;
                        return Continue;
                    }
                    self.explicit_base = true;
                    if let Ok(url) = self.base.join(href)
                        && !matches!(url.scheme(), "data" | "javascript")
                    {
                        self.base = url;
                    }
                }
            }
            "template" => self.template += 1,
            "svg" if !tag.self_closing => self.svg += 1,
            "select" => self.select += 1,
            "frameset" | "plaintext" | "foreignobject" => self.fallback = true,
            _ => {}
        }
        let author = attr(tag, "rel") == Some("author");
        let text = heading(name)
            || name == "title"
            || author
            || name == "script" && attr(tag, "type") == Some("application/ld+json");
        if text || matches!(name, "html" | "meta" | "link" | "time") {
            // Only the metadata projection is retained. The regular extractor
            // defines field names, precedence, URL resolution and icon ranking.
            if text && !super::VOID.contains(&name) && !(self.svg > 0 && tag.self_closing) {
                if self.captures.len() >= 8
                    || heading(name) && self.captures.iter().any(|c| heading(&c.name))
                {
                    self.fallback = true;
                    return Continue;
                }
                self.captures.push(Capture {
                    name: name.into(),
                    index: self.metadata.children.len(),
                    value: String::new(),
                });
            }
            self.metadata.children.push(Node {
                node_type: 1,
                name: tag.name.clone().into(),
                attrs: tag
                    .attrs
                    .iter()
                    .map(|a| (a.name.local.clone().into(), a.value.as_ref().into()))
                    .collect(),
                ..Default::default()
            });
        }
        if self.svg > 0 && tag.self_closing && name == "a" {
            self.close(name);
        }
        match name {
            "title" if self.svg > 0 => Continue,
            "title" | "textarea" => RawData(states::Rcdata),
            "script" => RawData(states::ScriptData),
            "noscript" | "style" | "iframe" | "xmp" | "noembed" | "noframes" => {
                RawData(states::Rawtext)
            }
            _ => Continue,
        }
    }
}

struct Sink(RefCell<Discovery>);

impl TokenSink for Sink {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut d = self.0.borrow_mut();
        if d.fallback {
            return TokenSinkResult::Continue;
        }
        match token {
            Token::TagToken(tag) if tag.kind == EndTag => d.close(&tag.name),
            Token::TagToken(tag) => return d.start(&tag),
            Token::CharacterTokens(text) => {
                if let Some(s) = &mut d.anchor {
                    s.push_str(&text);
                }
                for c in &mut d.captures {
                    c.value.push_str(&text);
                }
            }
            Token::NullCharacterToken => d.fallback = true,
            _ => {}
        }
        TokenSinkResult::Continue
    }
    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.0.borrow().svg > 0
    }
}

pub(crate) fn scan(
    html: &str,
    requested: &str,
    redirected: &str,
    options: &CrawlOptions,
    status: i64,
    elapsed: u64,
) -> Option<ContentData> {
    let d = Discovery {
        base: Url::parse(redirected)
            .or_else(|_| Url::parse(requested))
            .ok()?,
        explicit_base: false,
        saw_href: false,
        private: options.network_policy == Some(crate::network::Policy::Local),
        links: Vec::new(),
        anchor: None,
        metadata: Node::default(),
        captures: Vec::new(),
        fallback: false,
        template: 0,
        svg: 0,
        select: 0,
    };
    let sink = Sink(RefCell::new(d));
    super::parser::feed::<true>(
        html,
        &sink,
        || {
            let d = sink.0.borrow();
            d.anchor.is_some() || !d.captures.is_empty()
        },
        || sink.0.borrow().fallback,
    )?;
    let d = sink.0.into_inner();
    if d.fallback || d.anchor.is_some() || !d.captures.is_empty() {
        return None;
    }
    let mut meta = metadata::with_base(&d.metadata, requested, Some(&d.base));
    meta["statusCode"] = status.into();
    meta["responseTime"] = elapsed.into();
    Some(ContentData {
        metadata: Some(meta),
        links: Some(d.links),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{parser, process};
    use serde_json::json;

    #[test]
    fn discovery_matches_original_document_with_metadata_and_repeated_links() {
        let start = "https://a.example/old";
        let end = "https://a.example/dir/current";
        for policy in ["public", "local"] {
            let opts = serde_json::from_value(json!({"networkPolicy":policy,"formats":["links"]}))
                .unwrap();
            for doc in [
                r#"<html lang="fr"><head><title>Caf&eacute; &amp; News</title><meta name="author" content="Lee"><link rel="canonical" href="https://b.example/"><link rel="icon" href="/logo.svg"><base href="../folder/"></head><body><nav><a href="x" rel="next NEXT" title="1 &gt; 0">One <b>two</b></a></nav><h2><a href="x">Again</a> &amp; again</h2></body></html>"#,
                r#"<template><base href="https://b.example/"><a href="a">inert</a></template><script type="application/ld+json">{"k":"<a>"}</script><style>/*<a href='x'>*/</style><a href="q?id=1&amp;foo=2">日&#x672c;</a>"#,
                r##"<h1>Links</h1><a rel="author" href="/about"> A <i>Writer</i> </a><time datetime="2026-01-01"></time><a href="http://localhost:3000/admin">local</a><a href="#section"></a>"##,
                r#"<svg><title>Diagram</title><a href="x"><text>Item</text></a></svg><a HREF="/one" href="/two">a<!-- no -->b</a>"#,
                "<script>one</script/><a href='/seen'>go</a><script>two</script>",
                "<title>Safe</title><textarea><a href='x'>a</a></textarea><p><a href=/b>go</a></p>",
            ] {
                let got = scan(doc, start, end, &opts, 200, 7).expect(doc);
                let full = process(parser::parse(doc), start, end, &opts, 200, 7);
                assert_eq!(json!(got), json!(full), "{doc}");
            }
        }
    }

    #[test]
    fn ambiguous_documents_use_complete_parse() {
        let opts = serde_json::from_str(r#"{"formats":["links"]}"#).unwrap();
        for doc in [
            "<a href=x>link</a><base href='/b/'>",
            "<a href=a>One<a href=b>Two</a>",
            "<a href=x>unclosed",
            "<svg><a xlink:href='/path'>X</a></svg>",
            "<a href='http://localhost/'>x</a><base href='/new/'>",
            "<plaintext>hello",
            "<select><a href=x>test</a></select>",
        ] {
            assert!(scan(doc, "https://a.example", "https://a.example", &opts, 200, 7).is_none());
        }
    }
}
