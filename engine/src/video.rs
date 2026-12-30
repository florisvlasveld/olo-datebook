//! Finds the link that opens a video meeting: in Google's own fields
//! first, then in the place and the notes, where people paste them. There
//! it can be inside the address of a mail filter, or lack its `https://`.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;

use crate::{
    Book, Event,
    account::{Keeper, keeper},
    days::Happening,
    model::{Reply, text},
    net::escape,
    notes::percent,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Video {
    /// "Google Meet", "Zoom".
    pub name: String,
    pub url: String,
}

/// Which service an address belongs to, and whether it opens a meeting.
fn service(url: &str) -> Option<&'static str> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    // (`https://other.example?.zoom.us/j/1` goes to other.example.)
    if !host.chars().all(in_host) || host.starts_with('.') {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let on = |d: &str| host == d || host.strip_suffix(d).is_some_and(|h| h.ends_with('.'));
    let starts = |of: &[&str]| of.iter().any(|p| path.starts_with(p));
    match () {
        () if on("meet.google.com") && !path.is_empty() => Some("Google Meet"),
        () if (on("zoom.us") || on("zoomgov.com")) && starts(&["j/", "my/", "w/", "s/", "wc/"]) => Some("Zoom"),
        () if (on("teams.microsoft.com") || on("teams.live.com")) && starts(&["l/meetup-join", "meet/"]) => Some("Microsoft Teams"),
        () if on("webex.com") && (path.contains("/j.php") || starts(&["meet/", "join/"]) || path.contains("/meet/")) => Some("Webex"),
        () if on("whereby.com") && !path.is_empty() => Some("Whereby"),
        () if on("meet.jit.si") && !path.is_empty() => Some("Jitsi"),
        () if on("meet.goto.com") && !path.is_empty() || on("gotomeeting.com") && starts(&["join/"]) => Some("GoTo Meeting"),
        () if on("app.slack.com") && starts(&["huddle/"]) => Some("Slack"),
        () => None,
    }
}

/// What the service behind an address is called.
pub fn name(url: &str) -> &'static str {
    service(url).unwrap_or("Video")
}

/// Whether an address opens a meeting that we know.
pub fn is_meeting(url: &str) -> bool {
    service(url).is_some()
}

/// The address of a page at Google, opened as this account. (A browser can be
/// signed in to several, and takes the first when nothing says which.)
fn opened_as(url: &str, account: &str) -> String {
    let (rest, part) = url.split_once('#').map_or((url, None), |(r, p)| (r, Some(p)));
    let (page, asks) = rest.split_once('?').unwrap_or((rest, ""));
    // (Whose number it has already is that of another browser.)
    let mut out = format!("{page}?");
    for ask in asks.split('&').filter(|a| !a.is_empty() && a.split('=').next() != Some("authuser")) {
        out.push_str(ask);
        out.push('&');
    }
    out.push_str(&format!("authuser={}", escape(account)));
    if let Some(p) = part {
        out.push('#');
        out.push_str(p);
    }
    out
}

/// Which of the person's accounts at Google goes to a meeting: the one that was
/// invited or holds it, and otherwise the one that has it in a calendar.
fn who_goes<'a>(book: &'a Book, h: &Happening) -> Option<&'a str> {
    let ours: Vec<&str> = book.accounts.iter().map(|a| &*a.account.address).filter(|a| keeper(a) == Keeper::Google).collect();
    let has: Vec<&str> = h.copies().filter_map(|e| ours.iter().copied().find(|a| *a == &*e.calendar.account)).collect();
    // (In an account's own calendar it can be there by another address of its.
    // In one of a colleague's, "me" is that colleague.)
    let me = |e: &Event, a: &str| *e.calendar.account == *a && *e.calendar.id == *a;
    let asked = |a: &str| h.copies().any(|e| e.guests.iter().chain(&e.organiser).any(|g| g.reply != Reply::No && (g.address.eq_ignore_ascii_case(a) || g.me && me(e, a))));
    has.iter().chain(&ours).find(|a| asked(a)).or(has.first()).copied()
}

/// The address that Join opens. A meeting at Google Meet opens as the account
/// that goes there, when that is known.
pub fn join(book: &Book, h: &Happening) -> Option<String> {
    let url = &h.event.video.as_ref()?.url;
    Some(match who_goes(book, h).filter(|_| service(url) == Some("Google Meet")) {
        Some(a) => opened_as(url, a),
        None => url.clone(),
    })
}

/// An event's own page at Google, for the account whose copy it is.
pub fn page(e: &Event) -> Option<String> {
    let at_google = keeper(&e.calendar.account) == Keeper::Google;
    (!e.link.is_empty()).then(|| if at_google { opened_as(&e.link, &e.calendar.account) } else { e.link.clone() })
}

fn in_host(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-')
}

/// An address in a text, from its beginning to where it ends.
fn until_its_end(from: &str) -> &str {
    let end = from.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']' | '}' | '|' | '\\' | '`' | '”' | '’')).unwrap_or(from.len());
    &from[..end]
}

/// Without what ends the sentence that an address is in.
fn without_stop(url: &str) -> &str {
    url.trim_end_matches(['.', ',', ';', ':', '!', '?'])
}

/// The web addresses in a text, HTML or not.
pub fn links(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let at = rest.find("https://")?;
        let url = until_its_end(&rest[at..]);
        rest = &rest[at + url.len()..];
        Some(without_stop(url))
    })
    .filter(|u| u.len() > "https://".len())
}

/// The addresses of meetings that lack their `https://`, as people type them.
fn bare(text: &str) -> impl Iterator<Item = String> {
    text.match_indices('/').filter_map(|(slash, _)| {
        let from = text[..slash].rfind(|c| !in_host(c)).map_or(0, |at| at + text[at..].chars().next().map_or(1, char::len_utf8));
        // (Not a part of a longer address, or of one for mail.)
        let begins = text[..from].chars().next_back().is_none_or(|c| !c.is_ascii() || c.is_whitespace() || matches!(c, '(' | '[' | '{' | '<' | '>' | '"' | '\'' | ':' | ',' | ';' | '|'));
        if !begins || !text[from..slash].contains('.') {
            return None;
        }
        Some(format!("https://{}", without_stop(until_its_end(&text[from..])))).filter(|u| is_meeting(u))
    })
}

/// How many addresses can be round one: a filter's round Google's.
const DEEP: u8 = 3;

/// The meeting that an address leads to, its own or the one inside it.
fn meeting(url: &str, deep: u8) -> Option<Video> {
    let url = url.replace("&amp;", "&");
    match service(&url) {
        Some(name) => Some(Video { name: name.to_owned(), url }),
        None if deep == 0 => None,
        None => inside(&url).iter().find_map(|u| meeting(u, deep - 1)),
    }
}

/// The addresses that a mail filter or a page of Google's put its own round:
/// Outlook's Safe Links, Proofpoint's URL Defense, and whatever else names
/// the real one among what it asks for.
fn inside(url: &str) -> Vec<String> {
    let Some((host, path)) = url.strip_prefix("https://").and_then(|r| r.split_once('/')).filter(|(_, p)| p.contains("http")) else { return Vec::new() };
    let whole = |s: String| links(&s).next().filter(|l| s.starts_with(l)).map(str::to_owned);
    if let Some(third) = path.strip_prefix("v3/__") {
        return defended(third).and_then(whole).into_iter().collect();
    }
    // (Its second version writes a `%` as `-`, and a `/` as `_`.)
    let second = host.contains("urldefense") && path.starts_with("v2/");
    let asked = path.split_once('?').map_or("", |(_, asked)| asked);
    asked.split('&').filter_map(|p| p.split_once('=')).filter_map(|(_, v)| whole(if second { percent(&v.replace('-', "%").replace('_', "/")) } else { percent(v) })).collect()
}

/// What stands in the third version of a URL Defense address, from behind its
/// `__`: `https://a.example/*b__;Iw!!…$`. A star is the next of the letters
/// that come after it, in Base64, and two stars with a letter are a few.
fn defended(text: &str) -> Option<String> {
    let (url, rest) = text.split_once("__;")?;
    let letters = String::from_utf8(URL_SAFE_NO_PAD.decode(rest.split_once('!')?.0.trim_end_matches('=')).ok()?).ok()?;
    let (mut left, mut out, mut from) = (letters.chars(), String::with_capacity(url.len()), url.chars());
    while let Some(c) = from.next() {
        if c != '*' {
            out.push(c);
            continue;
        }
        let mut n = 1;
        if from.as_str().starts_with('*') {
            from.next();
            n = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_".find(from.next()?)? + 2;
        }
        out.extend(left.by_ref().take(n));
    }
    // (Some mail programs make one slash of two.)
    let twice = out.strip_prefix("https:/").filter(|r| !r.starts_with('/')).map(|r| format!("https://{r}"));
    Some(percent(&twice.unwrap_or(out)))
}

pub fn of(event: &Value, place: &str, notes: &str) -> Option<Video> {
    let made = |name: &str, url: &str| url.starts_with("https://").then(|| Video { name: service(url).unwrap_or(name).to_owned(), url: url.to_owned() });
    let conference = event.get("conferenceData").and_then(|c| {
        let point = c.get("entryPoints")?.as_array()?.iter().find(|p| text(p, "entryPointType") == "video")?;
        let name = c.pointer("/conferenceSolution/name").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or("Video");
        made(name, text(point, "uri"))
    });
    conference
        .or_else(|| made("Google Meet", text(event, "hangoutLink")))
        .or_else(|| [place, notes].into_iter().find_map(|t| links(t).find_map(|u| meeting(u, DEEP)).or_else(|| bare(t).find_map(|u| meeting(&u, 0)))))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn where_a_link_hides() {
        let found = |place: &str, notes: &str| of(&json!({}), place, notes).map(|v| (v.name, v.url));
        let zoom = "https://harbour.zoom.us/j/9812345678?pwd=ab.c1";
        assert_eq!(found(zoom, ""), Some(("Zoom".into(), zoom.into())));
        assert_eq!(found("Room 2", &format!("Join here: <a href=\"{zoom}&amp;uname=x\">Zoom</a>.")), Some(("Zoom".into(), format!("{zoom}&uname=x"))));
        assert_eq!(found("", "(https://teams.microsoft.com/l/meetup-join/19%3ameeting_x/0?context=y)").unwrap().0, "Microsoft Teams");
        assert_eq!(found("", "https://harbour.webex.com/meet/mona.").unwrap().1, "https://harbour.webex.com/meet/mona");
        // A page about Zoom is no meeting, and neither is a look-alike.
        assert_eq!(found("", "https://zoom.us/download https://evilzoom.us/j/1 http://zoom.us/j/1"), None);
        // Nor does the name of another host make one.
        assert_eq!(found("", "https://harbour.example?.zoom.us/j/1 https://harbour.example#.zoom.us/j/1"), None);
        assert_eq!(found("https://meet.goto.com/123456789", "").unwrap().0, "GoTo Meeting");
        assert_eq!(found("", "https://global.gotomeeting.com/join/123456789").unwrap().0, "GoTo Meeting");
        assert_eq!(found("https://app.slack.com/huddle/T0123ABCD/C0123ABCD", "").unwrap().0, "Slack");
        let google = json!({ "hangoutLink": "https://meet.google.com/aaa-bbbb-ccc", "conferenceData": { "conferenceSolution": { "name": "Harbour Video" }, "entryPoints": [{ "entryPointType": "phone", "uri": "tel:+31" }, { "entryPointType": "video", "uri": "https://video.harbour.example/room" }] } });
        assert_eq!(of(&google, zoom, "").unwrap(), Video { name: "Harbour Video".into(), url: "https://video.harbour.example/room".into() });
    }

    #[test]
    fn a_page_opens_as_one_account() {
        let meet = "https://meet.google.com/abc-defg-hij";
        assert_eq!(opened_as(meet, "sam@example.com"), format!("{meet}?authuser=sam%40example.com"));
        // What it asks already stays, but for another's number.
        assert_eq!(opened_as(&format!("{meet}?authuser=1&hs=122#x"), "sam+a@example.com"), format!("{meet}?hs=122&authuser=sam%2Ba%40example.com#x"));
        assert_eq!(opened_as("https://www.google.com/calendar/event?eid=abc", "sam@example.com"), "https://www.google.com/calendar/event?eid=abc&authuser=sam%40example.com");
    }

    #[test]
    fn a_link_inside_that_of_a_mail_filter() {
        let found = |notes: &str| of(&json!({}), "", notes).map(|v| (v.name, v.url));
        let zoom = |url: &str| Some(("Zoom".to_owned(), url.to_owned()));
        let plain = "https://harbour.zoom.us/j/9812345678?pwd=ab.c1";
        let outlook = "https://eur03.safelinks.protection.outlook.com/?url=https%3A%2F%2Fharbour.zoom.us%2Fj%2F9812345678%3Fpwd%3Dab.c1&data=05%7C02%7Cmona%40harbour.example&reserved=0";
        assert_eq!(found(&format!("Join: {outlook}")), zoom(plain));
        assert_eq!(found(&format!("<a href=\"{}\">Join</a>", outlook.replace('&', "&amp;"))), zoom(plain));
        // Proofpoint's three.
        assert_eq!(found("https://urldefense.proofpoint.com/v1/url?u=https%3A//harbour.zoom.us/j/9812345678%3Fpwd%3Dab.c1&k=x"), zoom(plain));
        assert_eq!(found("https://urldefense.proofpoint.com/v2/url?u=https-3A__harbour.zoom.us_j_9812345678-3Fpwd-3Dab.c1&d=DwMF&c=x"), zoom(plain));
        assert_eq!(found("https://urldefense.com/v3/__https://harbour.zoom.us/j/9812345678?pwd=ab.c1__;!!Kx!Mv$"), zoom(plain));
        assert_eq!(found("<https://urldefense.com/v3/__https:/harbour.zoom.us/j/9812345678?pwd=ab.c1__;!!Kx!Mv$>."), zoom(plain));
        // (One star is the `#`, and two with a B are the `~!~`.)
        assert_eq!(found("https://urldefense.com/v3/__https://harbour.zoom.us/j/1?a=**Bb*success__;fiF-Iw!!Kx!Mv$"), zoom("https://harbour.zoom.us/j/1?a=~!~b#success"));
        // Google's own, and one round another.
        assert_eq!(found("https://www.google.com/url?q=https://harbour.zoom.us/j/9812345678?pwd%3Dab.c1&sa=D"), zoom(plain));
        let twice = format!("https://www.google.com/url?q={}&sa=D", outlook.replace('%', "%25").replace('&', "%26").replace('?', "%3F"));
        assert_eq!(found(&twice), zoom(plain));
        // What is inside has to be a meeting, and a whole address.
        assert_eq!(found("https://eur03.safelinks.protection.outlook.com/?url=https%3A%2F%2Fzoom.us%2Fdownload&data=x"), None);
        assert_eq!(found("https://harbour.example/?note=see%20https%3A%2F%2Fzoom.us%2Fj%2F1"), None);
        assert_eq!(found("https://urldefense.com/v3/__https://zoom.us/j/1*x__;%%%!!Kx!Mv$ https://urldefense.com/v3/__https://zoom.us/j/1"), None);
    }

    #[test]
    fn a_link_without_its_beginning() {
        let found = |place: &str, notes: &str| of(&json!({}), place, notes).map(|v| v.url);
        assert_eq!(found("meet.google.com/abc-defg-hij", "").unwrap(), "https://meet.google.com/abc-defg-hij");
        assert_eq!(found("", "Zoom (harbour.zoom.us/j/9812345678?pwd=ab.c1).").unwrap(), "https://harbour.zoom.us/j/9812345678?pwd=ab.c1");
        assert_eq!(found("", "Réunion :“zoom.us/j/1&amp;uname=x”").unwrap(), "https://zoom.us/j/1&uname=x");
        // The place comes first, whichever way it is written.
        assert_eq!(found("zoom.us/j/1", "https://zoom.us/j/2").unwrap(), "https://zoom.us/j/1");
        for no in ["evilzoom.us/j/1", "mona@zoom.us/j/1", "https://harbour.example/zoom.us/j/1", "http://zoom.us/j/1", "harbour.example?.zoom.us/j/1", "u=zoom.us/j/1", "zoom.us/download", "Room 1/2, 3.5/4", "/j/1", "é/j/1"] {
            assert_eq!(found(no, ""), None, "{no}");
        }
    }
}
