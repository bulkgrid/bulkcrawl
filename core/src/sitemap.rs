use quick_xml::{Reader, escape::resolve_xml_entity, events::Event};

#[derive(Default)]
pub(crate) struct Sitemap {
    pub urls: Vec<String>,
    pub nested: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Element {
    Url,
    Sitemap,
    Location,
    Other,
}

pub(crate) fn parse(xml: &str) -> Option<Sitemap> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut stack = Vec::new();
    let mut found_root = false;
    let mut value = String::new();
    let mut result = Sitemap::default();
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                let name = tag.local_name();
                if !found_root {
                    if !matches!(name.as_ref(), b"urlset" | b"sitemapindex") {
                        return None;
                    }
                    found_root = true;
                }
                stack.push(match name.as_ref() {
                    b"url" => Element::Url,
                    b"sitemap" => Element::Sitemap,
                    b"loc" if matches!(stack.last(), Some(Element::Url | Element::Sitemap)) => {
                        value.clear();
                        Element::Location
                    }
                    _ => Element::Other,
                });
            }
            Event::Text(text) if stack.last() == Some(&Element::Location) => {
                value.push_str(&text.decode().ok()?)
            }
            Event::CData(text) if stack.last() == Some(&Element::Location) => {
                value.push_str(&text.decode().ok()?)
            }
            Event::GeneralRef(entity) if stack.last() == Some(&Element::Location) => {
                if let Some(ch) = entity.resolve_char_ref().ok()? {
                    value.push(ch);
                } else {
                    let name = entity.decode().ok()?;
                    if let Some(decoded) = resolve_xml_entity(&name) {
                        value.push_str(decoded);
                    } else {
                        value.push('&');
                        value.push_str(&name);
                        value.push(';');
                    }
                }
            }
            Event::End(_) => {
                if stack.pop()? == Element::Location {
                    let dest = if stack.last() == Some(&Element::Url) {
                        &mut result.urls
                    } else {
                        &mut result.nested
                    };
                    dest.push(value.trim().to_owned());
                }
            }
            Event::Eof => return found_root.then_some(result),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_the_reference_namespace_and_entity_fixture() {
        let xml = r#"<s:urlset xmlns:s="urn:sitemap"><s:url><s:loc>https://example.com/a?x=1&amp;y=2</s:loc>
            <image:image><image:loc>https://example.com/photo.jpg</image:loc></image:image></s:url>
            <s:url><s:loc><![CDATA[https://example.com/b]]>&#x2f;</s:loc></s:url></s:urlset>"#;
        assert_eq!(
            parse(xml).unwrap().urls,
            ["https://example.com/a?x=1&y=2", "https://example.com/b/"]
        );
    }
}
