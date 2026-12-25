//! Finds the link that opens a video meeting: in Google's own fields
//! first, then in the place and the notes, where people paste them.

use serde_json::Value;

use crate::model::text;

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

/// The web addresses in a text, HTML or not.
pub fn links(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let at = rest.find("https://")?;
        let from = &rest[at..];
        let end = from.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']' | '}' | '|' | '\\' | '`' | '”' | '’')).unwrap_or(from.len());
        rest = &from[end..];
        Some(from[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']))
    })
    .filter(|u| u.len() > "https://".len())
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
        .or_else(|| links(place).chain(links(notes)).find_map(|u| Some(Video { name: service(u)?.to_owned(), url: u.replace("&amp;", "&") })))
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
        let google = json!({ "hangoutLink": "https://meet.google.com/aaa-bbbb-ccc", "conferenceData": { "conferenceSolution": { "name": "Harbour Video" }, "entryPoints": [{ "entryPointType": "phone", "uri": "tel:+31" }, { "entryPointType": "video", "uri": "https://video.harbour.example/room" }] } });
        assert_eq!(of(&google, zoom, "").unwrap(), Video { name: "Harbour Video".into(), url: "https://video.harbour.example/room".into() });
    }
}
