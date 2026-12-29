//! An event's notes. Google keeps them as plain text or as a little
//! HTML, whichever program wrote them. Here they become lines of words,
//! some bold, some with a link.

use crate::video::links;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub link: Option<String>,
}

pub type Line = Vec<Span>;

/// What `&…;` stands for.
fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "hellip" => '…',
        "rsquo" => '’',
        "lsquo" => '‘',
        "ldquo" => '“',
        "rdquo" => '”',
        "ndash" => '\u{2013}',
        "mdash" => '\u{2014}',
        "bull" => '•',
        "euro" => '€',
        "eacute" => 'é',
        "euml" => 'ë',
        "ouml" => 'ö',
        "uuml" => 'ü',
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(code).map(|c| if c == '\u{a0}' { ' ' } else { c })?
        }
    })
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match rest[1..].find(';').filter(|n| *n <= 8).and_then(|n| Some((entity(&rest[1..=n])?, n + 2))) {
            Some((c, skip)) => {
                out.push(c);
                rest = &rest[skip..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether it is HTML: one of the tags Google's editor makes is in it. A
/// "<3" isn't.
pub(crate) fn is_html(s: &str) -> bool {
    let low = s.to_ascii_lowercase();
    ["<br", "<p>", "<p ", "<a ", "<b>", "<i>", "<u>", "<ul", "<ol", "<li", "<div", "<span", "<html", "</", "&nbsp;", "&amp;", "&lt;", "&gt;", "&#", "&quot;"].iter().any(|t| low.contains(t))
}

#[derive(Default)]
struct Writer {
    lines: Vec<Line>,
    bold: usize,
    link: Option<String>,
}

impl Writer {
    fn line(&mut self) -> &mut Line {
        if self.lines.is_empty() {
            self.lines.push(Line::new());
        }
        self.lines.last_mut().unwrap()
    }

    fn put(&mut self, text: &str, link: Option<String>) {
        if text.is_empty() {
            return;
        }
        let bold = self.bold > 0;
        let line = self.line();
        match line.last_mut() {
            Some(s) if s.bold == bold && s.link == link => s.text.push_str(text),
            _ => line.push(Span { text: text.to_owned(), bold, link }),
        }
    }

    /// Words, with the bare addresses in them made links.
    fn words(&mut self, text: &str) {
        if let Some(l) = self.link.clone() {
            return self.put(text, Some(l));
        }
        let mut rest = text;
        while let Some((at, url)) = links(rest).next().map(|u| (u.as_ptr() as usize - rest.as_ptr() as usize, u.to_owned())) {
            self.put(&rest[..at], None);
            self.put(&url, Some(url.clone()));
            rest = &rest[at + url.len()..];
        }
        self.put(rest, None);
    }

    fn end(&mut self) {
        self.line();
        self.lines.push(Line::new());
    }

    /// A new line, unless this one is still empty.
    fn fresh(&mut self) {
        if self.lines.last().is_some_and(|l| !l.is_empty()) {
            self.end();
        }
    }

    fn done(mut self) -> Vec<Line> {
        let empty = |l: &Line| l.iter().all(|s| s.text.trim().is_empty());
        for l in &mut self.lines {
            if let Some(s) = l.first_mut() {
                s.text = s.text.trim_start().to_owned();
            }
            if let Some(s) = l.last_mut() {
                s.text = s.text.trim_end().to_owned();
            }
            l.retain(|s| !s.text.is_empty());
        }
        while self.lines.last().is_some_and(empty) {
            self.lines.pop();
        }
        let from = self.lines.iter().position(|l| !empty(l)).unwrap_or(self.lines.len());
        self.lines.drain(..from);
        // (One empty line between parts is enough.)
        self.lines.dedup_by(|b, a| empty(a) && empty(b));
        self.lines
    }
}

pub fn read(notes: &str) -> Vec<Line> {
    let mut w = Writer::default();
    if !is_html(notes) {
        for (i, l) in notes.lines().enumerate() {
            if i > 0 {
                w.end();
            }
            w.words(l);
        }
        return w.done();
    }
    let mut rest = notes;
    while !rest.is_empty() {
        let at = rest.find('<').unwrap_or(rest.len());
        // (In HTML a line end is a space. Google's own editor writes both
        // kinds in one text, and there it means a new line.)
        for (i, part) in rest[..at].split('\n').enumerate() {
            if i > 0 {
                w.end();
            }
            w.words(&unescape(part.trim_end_matches('\r')));
        }
        rest = &rest[at..];
        let Some(end) = rest.find('>') else {
            w.words(&unescape(rest));
            break;
        };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let closes = tag.starts_with('/');
        let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
        match (name.as_str(), closes) {
            ("br", _) => w.end(),
            ("p" | "div" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" | "tr", _) => w.fresh(),
            ("li", false) => {
                w.fresh();
                w.put("• ", None);
            }
            ("b" | "strong", false) => w.bold += 1,
            ("b" | "strong", true) => w.bold = w.bold.saturating_sub(1),
            ("a", false) => w.link = href(tag),
            ("a", true) => w.link = None,
            ("style" | "script", false) => {
                let close = format!("</{name}");
                rest = rest.to_ascii_lowercase().find(&close).map_or("", |n| &rest[n..]);
            }
            _ => {}
        }
    }
    w.done()
}

/// The address of an `<a …>`. Google sends some through a page of its
/// own; those are taken out of it.
fn href(tag: &str) -> Option<String> {
    let at = tag.to_ascii_lowercase().find("href=")? + 5;
    let v = &tag[at..];
    let url = match v.chars().next()? {
        q @ ('"' | '\'') => v[1..].split(q).next()?,
        _ => v.split_whitespace().next()?,
    };
    let url = unescape(url.trim());
    let real = url.strip_prefix("https://www.google.com/url?").and_then(|q| q.split('&').find_map(|p| p.strip_prefix("q="))).map(percent);
    let url = real.filter(|u| u.starts_with("https://")).unwrap_or(url);
    ["https://", "http://", "mailto:", "tel:"].iter().any(|s| url.starts_with(s)).then_some(url)
}

/// An address with its `%3A` and the like as what they stand for.
pub(crate) fn percent(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(c)) => {
                out.push(c);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Only the words, for search and for a script.
pub fn plain(notes: &str) -> String {
    read(notes).iter().map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_and_plain() {
        assert_eq!(plain("Costs < €5 & up\nsee you <3"), "Costs < €5 & up\nsee you <3");
        let html = "<p>Bring the <b>two</b> versions &amp; <a href=\"https://www.google.com/url?q=https://harbour.example/board%3Fa%3D1&amp;sa=D\">the board</a>.</p><ul><li>One</li><li>Two</li></ul><br><br><br>Bye";
        assert_eq!(plain(html), "Bring the two versions & the board.\n• One\n• Two\n\nBye");
        let l = &read(html)[0];
        assert_eq!(l.iter().find_map(|s| s.link.as_deref()), Some("https://harbour.example/board?a=1"));
        assert!(l.iter().any(|s| s.bold && s.text == "two"));
    }

    #[test]
    fn bare_addresses_and_broken_html() {
        let l = &read("See https://harbour.example/x, please")[0];
        assert_eq!(l.iter().map(|s| (s.text.as_str(), s.link.is_some())).collect::<Vec<_>>(), [("See ", false), ("https://harbour.example/x", true), (", please", false)]);
        assert_eq!(plain("<b>open <a href=x"), "open <a href=x");
        // Nothing runs a script, and nothing links to one.
        assert!(read("<a href=\"javascript:alert(1)\">x</a>")[0].iter().all(|s| s.link.is_none()));
        assert_eq!(plain("&;&bogus; &#x1F600; é&eacute;<br>"), "&;&bogus; 😀 éé");
    }
}
