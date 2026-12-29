//! An event as a CalDAV server has it, its iCalendar text, read into the
//! form that an event has everywhere here: the way Google writes one. The
//! text itself is kept beside it, whole.

use jiff::tz::TimeZone;
use olo_calendar::{
    event::{self, Answer, Person, Status, When, duration},
    ical::{self, Component, Line},
};
use serde_json::{Value, json};

use crate::{
    busy,
    change::{day_id, lay, reminders, span, written},
    files::{as_first, ends, name_zones, repeats, same, settled},
    video,
};

/// A guest whom the server's mail didn't reach, and its number for why.
pub(crate) const UNREACHED: &str = "scheduleStatus";

/// The line that makes an event a block, with its number.
pub(crate) const BUSY: &str = "X-DATEBOOK-BUSY";
/// That it is one of a whole calendar's.
pub(crate) const WHOLE: &str = "X-DATEBOOK-WHOLE";

/// What a server has at one address: an event, or a series with its
/// changed days.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub address: String,
    /// The server's sign for this version of it.
    pub etag: String,
    /// What the event is called in the copy.
    pub id: String,
    pub text: String,
    /// The event and its changed days. None: they can't be read, and what
    /// was known of them stays.
    pub events: Option<Vec<Value>>,
}

impl Text {
    /// `me`: the person's own addresses. `home`: their zone, for a time that
    /// has none.
    pub fn new(address: &str, etag: &str, text: String, me: &[String], home: &TimeZone) -> Text {
        let id = id_of(address);
        let events = read(&text, &id, me, home);
        if events.is_none() {
            tracing::warn!("an event of {} bytes can't be read", text.len());
        }
        Text { address: address.to_owned(), etag: etag.to_owned(), id, text, events }
    }

    /// One that the server couldn't give.
    pub fn unread(address: &str, etag: &str) -> Text {
        Text { address: address.to_owned(), etag: etag.to_owned(), id: id_of(address), text: String::new(), events: None }
    }
}

/// The ID of the event at an address: the name of its file, when that could
/// be an ID of Google's. (A day of a series has the series' ID, a stroke and
/// the day, so an ID has no stroke of its own.) Else letters worked out from
/// the name.
pub fn id_of(address: &str) -> String {
    let file = address.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let plain = |s: &&str| (5..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase());
    if let Some(name) = file.strip_suffix(".ics").filter(plain) {
        return name.to_owned();
    }
    letters(file)
}

/// 32 letters worked out from some words, always the same ones.
pub(crate) fn letters(of: &str) -> String {
    let letters = |n: u64| (0..16).map(move |i| char::from(b'a' + (n >> (60 - 4 * i) & 15) as u8));
    letters(busy::sign(of)).chain(letters(busy::sign(&format!("{of} again")))).collect()
}

fn words(c: &Component, name: &str) -> String {
    c.text(name).unwrap_or_default().trim().to_owned()
}

/// The event, and the days of it that aren't as the others.
fn read(text: &str, id: &str, me: &[String], home: &TimeZone) -> Option<Vec<Value>> {
    let mut whole: Option<(event::Event, Component)> = None;
    let mut days: Vec<(event::Event, Component)> = Vec::new();
    let mut calendars = ical::parse(text).into_iter().filter(|c| c.name == "VCALENDAR").peekable();
    calendars.peek()?;
    for mut c in calendars {
        name_zones(&mut c, home);
        for raw in c.children.into_iter().filter(|e| e.name == "VEVENT") {
            let e = event::Event::read(&raw)?;
            // (The last word on the same thing counts.)
            let later = |old: &(event::Event, Component)| e.sequence >= old.0.sequence;
            match &e.recurrence_id {
                None if whole.as_ref().is_none_or(later) => whole = Some((e, raw)),
                None => {}
                Some(day) => match days.iter_mut().find(|d| d.0.recurrence_id.as_ref() == Some(day)) {
                    Some(old) if later(old) => *old = (e, raw),
                    Some(_) => {}
                    None => days.push((e, raw)),
                },
            }
        }
    }
    let first = whole.as_ref().or(days.first()).map(|(e, _)| settled(&e.start, home, true));
    let Some(first) = first else { return Some(Vec::new()) };
    let originals: Vec<When> = days.iter().filter_map(|(e, _)| Some(as_first(e.recurrence_id.as_ref()?, &first, home))).collect();
    let mut out = Vec::new();
    if let Some((e, raw)) = &whole {
        let mut v = one(e, raw, me, home);
        v["id"] = json!(id);
        if raw.get("RRULE").is_some() || raw.get("RDATE").is_some() {
            // (Some programs take a changed day out of the series as well.)
            let changed = |l: &String| Line::parse(l).filter(|l| l.name == "EXDATE").and_then(|l| When::read(&l)).is_some_and(|x| originals.iter().any(|o| same(o, &x)));
            v["recurrence"] = repeats(e, raw, &first, home, &[]).into_iter().filter(|l| !changed(l)).collect();
        }
        out.push(v);
    }
    for ((e, raw), original) in days.iter().zip(&originals) {
        let mut v = one(e, raw, me, home);
        v["id"] = json!(day_id(id, original));
        // (Someone can be invited to a few days of a series and have nothing
        // else of it. Each stands for itself then.)
        if whole.is_some() {
            v["recurringEventId"] = json!(id);
            v["originalStartTime"] = written(original);
        }
        out.push(v);
    }
    Some(out)
}

/// One part of a text: the event or series, or a changed day.
pub(crate) fn one(e: &event::Event, c: &Component, me: &[String], home: &TimeZone) -> Value {
    let start = settled(&e.start, home, true);
    let end = ends(&start, settled(&e.end, home, true));
    let status = match e.status {
        Status::Confirmed => "confirmed",
        Status::Tentative => "tentative",
        Status::Cancelled => "cancelled",
    };
    let mut v = json!({ "status": status, "iCalUID": e.uid.trim(), "summary": e.summary.split_whitespace().collect::<Vec<_>>().join(" "), "eventType": "default", "sequence": e.sequence });
    lay(&mut v, "when", &span(&start, &end));
    for (k, said) in [("location", words(c, "LOCATION")), ("description", words(c, "DESCRIPTION"))] {
        if !said.is_empty() {
            v[k] = json!(said);
        }
    }
    if e.free {
        v["transparency"] = json!("transparent");
    }
    match words(c, "CLASS").to_ascii_uppercase().as_str() {
        "PRIVATE" => v["visibility"] = json!("private"),
        "CONFIDENTIAL" => v["visibility"] = json!("confidential"),
        _ => {}
    }
    v["reminders"] = reminders(Some(&alarms(c)));
    people(&mut v, e, c, me);
    links(&mut v, c);
    if let Some(n) = c.text(BUSY) {
        busy::write(&mut v, n.trim(), c.text(WHOLE).is_some());
    }
    v
}

/// The minutes before the start at which it reminds on a screen.
fn alarms(c: &Component) -> Vec<i64> {
    let mut all: Vec<i64> = c.children_named("VALARM").filter_map(alarm).collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// The same for one of its alarms. One that mails is the server's, and one
/// at a time of its own, or after the start, stays in the text.
pub(crate) fn alarm(a: &Component) -> Option<i64> {
    let action = words(a, "ACTION").to_ascii_uppercase();
    let t = a.get("TRIGGER")?;
    let other = |k: &str, v: &str| t.param(k).is_some_and(|x| x.eq_ignore_ascii_case(v));
    if matches!(action.as_str(), "EMAIL" | "NONE") || other("RELATED", "END") || other("VALUE", "DATE-TIME") {
        return None;
    }
    Some(-duration(&t.value)?).filter(|s| *s >= 0).map(|s| s / 60)
}

/// The address in a line about someone, in small letters. (The server's own
/// address for them may stand there, with the one for mail beside it.)
pub(crate) fn address(l: &Line) -> String {
    let v = l.value.trim();
    let v = v.get(..7).filter(|p| p.eq_ignore_ascii_case("mailto:")).map_or(v, |_| v[7..].trim());
    if v.contains('@') { v } else { l.param("EMAIL").unwrap_or(v).trim() }.to_lowercase()
}

/// Who holds it and who is invited.
fn people(v: &mut Value, e: &event::Event, c: &Component, me: &[String]) {
    let own = |p: &Person, a: &str| me.iter().any(|m| m == a || *m == p.address.trim().to_lowercase());
    let who = |p: &Person, l: &Line| {
        let a = address(l);
        let mut o = json!({ "email": a });
        if !p.name.trim().is_empty() {
            o["displayName"] = json!(p.name.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        if own(p, &a) {
            o["self"] = json!(true);
        }
        // (What the server says of its mail to them: from 3 on it didn't go.)
        if let Some(s) = l.param("SCHEDULE-STATUS").map(str::trim).filter(|s| s.starts_with(['3', '4', '5'])) {
            o[UNREACHED] = json!(s);
        }
        o
    };
    let holds = e.organizer.as_ref().zip(c.get("ORGANIZER")).map(|(p, l)| who(p, l)).filter(|o| o["email"] != "");
    let guests: Vec<Value> = e
        .attendees
        .iter()
        .zip(c.all("ATTENDEE"))
        .map(|(p, l)| {
            let mut g = who(p, l);
            g["responseStatus"] = json!(match p.answer {
                Answer::NotYet => "needsAction",
                Answer::Yes => "accepted",
                Answer::No => "declined",
                Answer::Maybe => "tentative",
            });
            if p.optional {
                g["optional"] = json!(true);
            }
            if l.param("CUTYPE").is_some_and(|k| k.eq_ignore_ascii_case("ROOM") || k.eq_ignore_ascii_case("RESOURCE")) {
                g["resource"] = json!(true);
            }
            if let Some(o) = holds.as_ref().filter(|o| o["email"] == g["email"]) {
                g["organizer"] = json!(true);
                // (Whether an answer arrived is said where the host is named.)
                if let Some(s) = o.get(UNREACHED) {
                    g[UNREACHED] = s.clone();
                }
            }
            g
        })
        .collect();
    if let Some(o) = holds {
        v["organizer"] = o;
    }
    if !guests.is_empty() {
        v["attendees"] = json!(guests);
    }
}

/// The meeting that a link opens, and the other links and files.
fn links(v: &mut Value, c: &Component) {
    let secure = |s: String| Some(s.trim().to_owned()).filter(|s| s.starts_with("https://"));
    let named = ["X-GOOGLE-CONFERENCE", "X-MICROSOFT-SKYPETEAMSMEETINGURL"].iter().find_map(|n| secure(c.text(n)?));
    let calls = c.all("CONFERENCE").filter(|l| l.param("FEATURE").is_none_or(|f| f.eq_ignore_ascii_case("VIDEO"))).find_map(|l| secure(l.value.clone()));
    let url = c.get("URL").and_then(|l| secure(l.value.clone()));
    let mut files: Vec<(String, String)> = c.all("ATTACH").filter(|l| l.param("ENCODING").is_none()).filter_map(|l| Some((l.param("FILENAME").unwrap_or_default().trim().to_owned(), secure(l.value.clone())?))).collect();
    files.extend(url.map(|u| (String::new(), u)));
    let meets = named.or(calls).or_else(|| files.iter().find(|f| video::is_meeting(&f.1)).map(|f| f.1.clone()));
    if let Some(link) = &meets {
        v["conferenceData"] = json!({ "entryPoints": [{ "entryPointType": "video", "uri": link }] });
        files.retain(|f| f.1 != *link);
    }
    if !files.is_empty() {
        // (Without a name it is called by its address.)
        let title = |(name, url): &(String, String)| if name.is_empty() { url.trim_start_matches("https://").trim_end_matches('/').to_owned() } else { name.clone() };
        v["attachments"] = files.iter().map(|f| json!({ "title": title(f), "fileUrl": f.1 })).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CalId, Event, Reply, text};

    fn home() -> TimeZone {
        TimeZone::get("Europe/Amsterdam").unwrap()
    }

    fn all(inside: &str) -> Vec<Value> {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{}\r\nEND:VCALENDAR\r\n", inside.trim().replace('\n', "\r\n"));
        read(&text, "abcde", &["sam@example.org".into(), "/principals/sam/".into()], &home()).unwrap()
    }

    fn one(lines: &str) -> Value {
        all(&format!("BEGIN:VEVENT\nUID:u1\n{}\nEND:VEVENT", lines.trim())).remove(0)
    }

    const TIME: &str = "DTSTART;TZID=Europe/Amsterdam:20270113T140000\nDTEND;TZID=Europe/Amsterdam:20270113T150000\n";

    #[test]
    fn an_event_has_an_id_that_a_day_can_be_added_to() {
        assert_eq!(id_of("/cal/abc12xyz.ics"), "abc12xyz");
        for odd in ["/cal/3F25-E0.ics", "/cal/a_b_c_d.ics", "/cal/abc.ics", "/cal/abcdef", "/cal/caf%C3%A9.ics"] {
            let id = id_of(odd);
            assert!(id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b)), "{odd}: {id}");
        }
        assert_ne!(id_of("/cal/3F25-E0.ics"), id_of("/cal/3F25-E1.ics"));
        // The same in every version: people's copies have it.
        assert_eq!(id_of("/cal/3F25-E0.ics"), id_of("/other/3F25-E0.ics"));
    }

    #[test]
    fn what_a_text_says() {
        let v = one(&format!(
            "{TIME}SUMMARY:Walk\\, then\n  lunch\nLOCATION:Kade 40\\nBack door\nDESCRIPTION:Bring:\\n- shoes\\n- a coat\nCLASS:CONFIDENTIAL\nTRANSP:TRANSPARENT\nSTATUS:TENTATIVE\nSEQUENCE:3\nX-DATEBOOK-BUSY:00000000000000ff"
        ));
        assert_eq!((text(&v, "summary"), text(&v, "location"), text(&v, "description")), ("Walk, then lunch", "Kade 40\nBack door", "Bring:\n- shoes\n- a coat"));
        assert_eq!((text(&v, "visibility"), text(&v, "transparency"), text(&v, "status"), text(&v, "iCalUID"), text(&v, "id")), ("confidential", "transparent", "tentative", "u1", "abcde"));
        assert_eq!(v["start"], json!({ "dateTime": "2027-01-13T14:00:00+01:00", "timeZone": "Europe/Amsterdam" }));
        let e = Event::read(&CalId::new("fastmail:sam@example.org", "/c/"), &v, None).unwrap();
        assert_eq!((e.block, e.private, e.free, e.reminders), (Some(255), true, true, Some(vec![])));
        // Nothing said: busy, also on a whole day, as the standard has it.
        let v = one("DTSTART;VALUE=DATE:20270113\nSUMMARY:Fair");
        assert_eq!((&v["start"], &v["end"], v.get("transparency")), (&json!({ "date": "2027-01-13" }), &json!({ "date": "2027-01-14" }), None));
    }

    #[test]
    fn when_it_is() {
        let at = |lines: &str| {
            let v = one(lines);
            (text(&v["start"], "dateTime").to_owned(), text(&v["start"], "timeZone").to_owned(), text(&v["end"], "dateTime").to_owned())
        };
        // In UTC it stays there. A time without a zone is the person's.
        assert_eq!(at("DTSTART:20270113T140000Z\nDURATION:PT90M"), ("2027-01-13T14:00:00+00:00".into(), "UTC".into(), "2027-01-13T15:30:00+00:00".into()));
        assert_eq!(at("DTSTART:20270113T140000\nDTEND:20270113T150000"), ("2027-01-13T14:00:00+01:00".into(), "Europe/Amsterdam".into(), "2027-01-13T15:00:00+01:00".into()));
        // A zone with a name of its own goes by its rules.
        let zone = "BEGIN:VTIMEZONE\nTZID:Our time\nBEGIN:STANDARD\nDTSTART:19701101T020000\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:19700308T020000\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\nEND:DAYLIGHT\nEND:VTIMEZONE";
        let v = all(&format!("{zone}\nBEGIN:VEVENT\nUID:u\nDTSTART;TZID=Our time:20270713T090000\nDTEND;TZID=Our time:20270713T100000\nEND:VEVENT")).remove(0);
        assert_eq!(text(&v["start"], "dateTime"), "2027-07-13T09:00:00-04:00");
    }

    #[test]
    fn a_series_with_its_changed_days() {
        let v = all(&format!(
            "BEGIN:VEVENT\nUID:u\n{TIME}SUMMARY:Choir\nRRULE:FREQ=WEEKLY;UNTIL=20270401T000000Z\nEXDATE;TZID=Europe/Amsterdam:20270120T140000,20270127T140000\nEND:VEVENT\nBEGIN:VEVENT\nUID:u\nRECURRENCE-ID:20270127T130000Z\nDTSTART;TZID=Europe/Amsterdam:20270128T160000\nDTEND;TZID=Europe/Amsterdam:20270128T170000\nSUMMARY:Choir, a day later\nEND:VEVENT\nBEGIN:VEVENT\nUID:u\nRECURRENCE-ID;TZID=Europe/Amsterdam:20270203T140000\n{TIME}STATUS:CANCELLED\nEND:VEVENT"
        ));
        // (The day that was moved is no day that was taken out.)
        assert_eq!(v[0]["recurrence"], json!(["RRULE:FREQ=WEEKLY;UNTIL=20270401T000000Z", "EXDATE;TZID=Europe/Amsterdam:20270120T140000"]));
        assert_eq!((text(&v[1], "id"), text(&v[1], "recurringEventId"), text(&v[1]["originalStartTime"], "dateTime")), ("abcde_20270127T130000Z", "abcde", "2027-01-27T14:00:00+01:00"));
        assert_eq!((text(&v[2], "id"), text(&v[2], "status")), ("abcde_20270203T130000Z", "cancelled"));
        // Only one day of it.
        let v = all("BEGIN:VEVENT\nUID:u\nRECURRENCE-ID;VALUE=DATE:20270127\nDTSTART;VALUE=DATE:20270127\nSUMMARY:Fair\nEND:VEVENT");
        assert_eq!((v.len(), text(&v[0], "id"), v[0].get("recurringEventId")), (1, "abcde_20270127", None));
        // Something else than an event, and one that can't be read.
        assert_eq!(all("BEGIN:VTODO\nUID:u\nEND:VTODO"), Vec::<Value>::new());
        for wrong in ["", "<html>Sign in</html>", "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"] {
            assert_eq!(read(wrong, "abcde", &[], &home()), None, "{wrong}");
        }
    }

    #[test]
    fn who_comes() {
        let v = one(&format!(
            "{TIME}ORGANIZER;CN=\"Smit, Lena\":mailto:Lena@example.net\nATTENDEE;PARTSTAT=ACCEPTED:mailto:lena@example.net\nATTENDEE;CN=Sam;PARTSTAT=NEEDS-ACTION;EMAIL=sam@example.net:/principals/sam/\nATTENDEE;CN=Tom;ROLE=OPT-PARTICIPANT;PARTSTAT=DECLINED:MAILTO:tom@example.net\nATTENDEE;CN=Hall;CUTYPE=ROOM;PARTSTAT=TENTATIVE:mailto:hall@example.net"
        ));
        let e = Event::read(&CalId::new("fastmail:sam@example.org", "/c/"), &v, None).unwrap();
        assert_eq!((e.organiser.as_ref().map(|o| (o.name.as_str(), o.me)), e.reply), (Some(("Smit, Lena", false)), Some(Reply::Waiting)));
        let seen: Vec<_> = e.guests.iter().map(|g| (g.address.as_str(), g.reply.word(), g.me, g.organiser, g.optional, g.room)).collect();
        assert_eq!(seen, [
            ("lena@example.net", "yes", false, true, false, false),
            ("sam@example.net", "waiting", true, false, false, false),
            ("tom@example.net", "no", false, false, true, false),
            ("hall@example.net", "maybe", false, false, false, true),
        ]);
        assert!(e.kept_by().is_some());
        // The person's own meeting is theirs to change.
        let e = Event::read(&CalId::new("a", "b"), &one(&format!("{TIME}ORGANIZER:mailto:SAM@example.org\nATTENDEE:mailto:tom@example.net")), None).unwrap();
        assert!(e.kept_by().is_none() && e.reply.is_none());
    }

    #[test]
    fn what_it_reminds_of() {
        let of = |alarms: &[&str]| one(&format!("{TIME}{}", alarms.iter().map(|a| format!("BEGIN:VALARM\n{a}\nEND:VALARM\n")).collect::<String>()))["reminders"].clone();
        let at = |minutes: &[i64]| reminders(Some(minutes));
        assert_eq!(of(&["ACTION:DISPLAY\nTRIGGER:-PT15M", "ACTION:AUDIO\nTRIGGER:-P1D", "TRIGGER;RELATED=START:PT0S", "ACTION:DISPLAY\nTRIGGER:-PT15M"]), at(&[0, 15, 1440]));
        // The server mails itself. The others stay in the text.
        assert_eq!(of(&["ACTION:EMAIL\nTRIGGER:-PT15M", "ACTION:DISPLAY\nTRIGGER:PT5M", "ACTION:DISPLAY\nTRIGGER;RELATED=END:-PT5M", "ACTION:DISPLAY\nTRIGGER;VALUE=DATE-TIME:20270113T120000Z", "ACTION:NONE\nTRIGGER:-PT5M", "ACTION:DISPLAY"]), at(&[]));
    }

    #[test]
    fn where_its_links_go() {
        let of = |lines: &str| {
            let e = Event::read(&CalId::new("a", "b"), &one(&format!("{TIME}{lines}")), None).unwrap();
            (e.video.map(|v| (v.name, v.url)), e.files.into_iter().map(|f| (f.name, f.url)).collect::<Vec<_>>())
        };
        let zoom = "https://harbour.zoom.us/j/98";
        assert_eq!(of(&format!("URL:{zoom}")), (Some(("Zoom".into(), zoom.into())), vec![]));
        assert_eq!(of("CONFERENCE;VALUE=URI;FEATURE=PHONE:tel:+31\nCONFERENCE;VALUE=URI;FEATURE=VIDEO:https://video.example.net/r").0.unwrap().1, "https://video.example.net/r");
        assert_eq!(
            of("URL:https://example.net/fair/\nATTACH;FILENAME=Plan.pdf:https://example.net/f/1\nATTACH:http://example.net/2\nATTACH;ENCODING=BASE64;VALUE=BINARY:https"),
            (None, vec![("Plan.pdf".into(), "https://example.net/f/1".into()), ("example.net/fair".into(), "https://example.net/fair/".into())])
        );
    }
}
