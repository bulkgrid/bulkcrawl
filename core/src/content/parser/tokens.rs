//! Borrow spans from a complete UTF-8 response. Emit ordinary HTML5 tokens
//! into the caller's sink. Unsupported lexical states restart in html5ever.
//! The sink, not this scanner, controls raw text and HTML tree construction.
use html5ever::{
    Attribute, LocalName, QualName, data, ns,
    tendril::StrTendril,
    tokenizer::{Doctype, EndTag, StartTag, Tag, Token, TokenSink, TokenSinkResult, states},
};
use std::borrow::Cow;

fn whitespace(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 12)
}

fn atom(s: &str) -> LocalName {
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        LocalName::from(s.to_ascii_lowercase())
    } else {
        LocalName::from(s)
    }
}

fn decode(s: &str, attr: bool) -> Option<StrTendril> {
    let Some(i) = s.find('&') else {
        return Some(s.into());
    };
    let mut out = StrTendril::from(&s[..i]);
    let mut rest = &s[i + 1..];
    loop {
        if let Some(after) = rest.strip_prefix("amp;") {
            out.push_char('&');
            rest = after;
        } else if let Some(num) = rest.strip_prefix('#') {
            let (base, num) = num.strip_prefix(['x', 'X']).map_or((10, num), |v| (16, v));
            let len = num
                .bytes()
                .take_while(|b| {
                    if base == 16 {
                        b.is_ascii_hexdigit()
                    } else {
                        b.is_ascii_digit()
                    }
                })
                .count();
            let n = u32::from_str_radix(&num[..len], base).ok()?;
            if !num[len..].starts_with(';') || n == 0 || (0x80..=0x9f).contains(&n) {
                return None;
            }
            out.push_char(char::from_u32(n)?);
            rest = &num[len + 1..];
        } else {
            // The HTML5 entity table includes all prefixes. Longest match
            // wins, except for ambiguous ampersands in attributes.
            let mut found = None;
            for (i, c) in rest.char_indices() {
                let end = i + c.len_utf8();
                let Some(&(a, b)) = data::NAMED_ENTITIES.get(&rest[..end]) else {
                    break;
                };
                if a != 0 {
                    found = Some((a, b, end));
                }
            }
            if let Some((a, b, len)) = found
                && !(attr
                    && !rest[..len].ends_with(';')
                    && rest
                        .as_bytes()
                        .get(len)
                        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'='))
            {
                out.push_char(char::from_u32(a)?);
                if b != 0 {
                    out.push_char(char::from_u32(b)?);
                }
                rest = &rest[len..];
            } else {
                out.push_char('&');
            }
        }
        let Some((head, tail)) = rest.split_once('&') else {
            out.push_slice(rest);
            return Some(out);
        };
        out.push_slice(head);
        rest = tail;
    }
}

fn skip_space(s: &str) -> &str {
    let n = s.bytes().take_while(|b| whitespace(*b)).count();
    &s[n..]
}

// Read every attribute boundary, including quoted '>' characters. In
// discovery mode only link and metadata attributes require allocation.
fn tag<const LINKS: bool>(mut s: &str) -> Option<(&str, Tag)> {
    let kind = if let Some(rest) = s.strip_prefix('/') {
        s = rest;
        EndTag
    } else {
        StartTag
    };
    let n = s
        .bytes()
        .take_while(|b| !whitespace(*b) && !matches!(b, b'/' | b'>'))
        .count();
    if n == 0 {
        return None;
    }
    let name = atom(&s[..n]);
    s = &s[n..];
    let mut attrs: Vec<Attribute> = Vec::new();
    let mut duplicate = false;
    let keep = !LINKS
        || matches!(
            &*name,
            "a" | "html" | "meta" | "link" | "base" | "time" | "script"
        );
    let self_closing = loop {
        s = skip_space(s);
        if let Some(t) = s.strip_prefix('>') {
            s = t;
            break false;
        }
        if let Some(t) = s.strip_prefix("/>") {
            s = t;
            break true;
        }
        if kind == EndTag {
            return None;
        }
        let n = s
            .bytes()
            .take_while(|b| !whitespace(*b) && !matches!(b, b'/' | b'>' | b'='))
            .count();
        if n == 0 {
            return None;
        }
        let key = &s[..n];
        s = skip_space(&s[n..]);
        let mut value = "";
        if let Some(rest) = s.strip_prefix('=') {
            s = skip_space(rest);
            match s.as_bytes().first()? {
                q @ (b'"' | b'\'') => (value, s) = s[1..].split_once(*q as char)?,
                _ => {
                    let end = s
                        .bytes()
                        .take_while(|b| !whitespace(*b) && *b != b'>')
                        .count();
                    (value, s) = s.split_at(end);
                }
            }
        }
        if LINKS
            && !key.eq_ignore_ascii_case("rel")
            && (!keep
                || match &*name {
                    "a" => !(key.eq_ignore_ascii_case("href") || key.eq_ignore_ascii_case("title")),
                    "script" => !key.eq_ignore_ascii_case("type"),
                    "html" => !key.eq_ignore_ascii_case("lang"),
                    "base" => !key.eq_ignore_ascii_case("href"),
                    _ => false,
                })
        {
            continue;
        }
        let local = atom(key);
        if attrs.iter().any(|a| a.name.local == local) {
            duplicate = true;
            continue;
        }
        if attrs.len() >= 128 {
            return None;
        }
        if attrs.is_empty() {
            attrs.reserve_exact(1);
        }
        attrs.push(Attribute {
            name: QualName::new(None, ns!(), local),
            value: decode(value, true)?,
        });
    };
    Some((
        s,
        Tag {
            kind,
            name,
            attrs,
            self_closing,
            had_duplicate_attributes: duplicate,
        },
    ))
}

fn raw_end(s: &str, name: &str) -> Option<usize> {
    s.match_indices("</").find_map(|(i, _)| {
        let rest = &s[i + 2..];
        (rest.get(..name.len())?.eq_ignore_ascii_case(name)
            && rest
                .as_bytes()
                .get(name.len())
                .is_some_and(|b| matches!(*b, b'>' | b'/') || whitespace(*b)))
        .then_some(i)
    })
}

pub(in crate::content) fn feed<const LINKS: bool>(
    html: &str,
    sink: &impl TokenSink,
    wants_text: impl Fn() -> bool,
    failed: impl Fn() -> bool,
) -> Option<()> {
    if html.as_bytes().contains(&0) {
        return None;
    }
    let normalized = if html.contains('\r') {
        Cow::Owned(html.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(html)
    };
    let mut s = normalized.strip_prefix('\u{feff}').unwrap_or(&normalized);
    while !s.is_empty() {
        if failed() {
            return None;
        }
        if !s.starts_with('<') {
            let i = s.find('<').unwrap_or(s.len());
            if !LINKS || wants_text() {
                let _ = sink.process_token(Token::CharacterTokens(decode(&s[..i], false)?), 1);
            }
            s = &s[i..];
            continue;
        }
        s = &s[1..];
        if let Some(rest) = s.strip_prefix("!--") {
            let (comment, tail) = rest.split_once("-->")?;
            if comment.starts_with('>') || comment.starts_with("->") || comment.contains("--!>") {
                return None;
            }
            if !LINKS {
                let _ = sink.process_token(Token::CommentToken(comment.into()), 1);
            }
            s = tail;
            continue;
        }
        if s.starts_with('?') {
            let (comment, tail) = s.split_once('>')?;
            if !LINKS {
                let _ = sink.process_token(Token::CommentToken(comment.into()), 1);
            }
            s = tail;
            continue;
        }
        if s.starts_with('!') {
            let (kind, tail) = s.split_once('>')?;
            if !kind.eq_ignore_ascii_case("!doctype html") {
                return None;
            }
            let _ = sink.process_token(
                Token::DoctypeToken(Doctype {
                    name: Some("html".into()),
                    ..Default::default()
                }),
                1,
            );
            s = tail;
            continue;
        }
        let first = s.strip_prefix('/').unwrap_or(s).as_bytes().first()?;
        if !first.is_ascii_alphabetic() {
            if s.starts_with('/') {
                return None;
            }
            if !LINKS || wants_text() {
                let _ = sink.process_token(Token::CharacterTokens("<".into()), 1);
            }
            continue;
        }
        let (tail, t) = tag::<LINKS>(s)?;
        s = tail;
        let name = t.name.clone();
        match sink.process_token(Token::TagToken(t), 1) {
            TokenSinkResult::RawData(mode) => {
                let (raw, tail) = s.split_at(raw_end(s, &name)?);
                if mode == states::ScriptData
                    && raw.contains("<!--")
                    && raw
                        .as_bytes()
                        .windows(7)
                        .any(|s| s.eq_ignore_ascii_case(b"<script"))
                {
                    return None;
                }
                if !raw.is_empty() && (!LINKS || wants_text()) {
                    let text = if mode == states::Rcdata {
                        decode(raw, false)?
                    } else {
                        raw.into()
                    };
                    let _ = sink.process_token(Token::CharacterTokens(text), 1);
                }
                s = tail;
            }
            TokenSinkResult::Plaintext => return None,
            _ => {}
        }
    }
    let _ = sink.process_token(Token::EOFToken, 1);
    sink.end();
    Some(())
}
