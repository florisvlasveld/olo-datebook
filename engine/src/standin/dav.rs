//! A stand-in for CalDAV servers, for tests and pictures: invented accounts
//! of two kinds on a port of this computer. The one like Fastmail names what
//! changed since a token and mails guests by itself, as Cyrus was seen to do
//! on 2026-12-28. The one like a small server of one's own does neither. Both
//! can be told to go wrong, and keep a list of what they were asked, and of
//! the mail they would have sent.
//!
//! They write what the standards leave open in another way than Datebook
//! does: other prefixes, an "@" as it is in an address, a tag with a "W/"
//! before it.

use std::{
    collections::BTreeMap,
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use olo_calendar::ical::{self, Component, Line};
use olo_sync::Mutex;
use roxmltree::{Document, Node};
use serde_json::{Value, json};

use super::{Asked, Fault, Request, Trouble, unescape};
use crate::model::{text, yes};

/// Sam's account at Fastmail.
pub const FASTMAIL: &str = "sam@example.org";
/// And at a server of friends, where a name is no address.
pub const CLOUD: &str = "sam";
pub const CLOUD_HOST: &str = "cloud.example.org";
pub const PASSWORD: &str = "standin app password";

/// What the accounts are called in Datebook's copy.
pub const FASTMAIL_KEY: &str = "fastmail:sam@example.org";
pub const CLOUD_KEY: &str = "caldav:sam@cloud.example.org";

/// Folders of calendars, as Datebook has them.
pub const PERSONAL: &str = "/dav/calendars/user/sam%40example.org/Default/";
pub const CHOIR: &str = "/dav/calendars/user/sam%40example.org/6f2c-choir/";
pub const TERMS: &str = "/dav/calendars/user/sam%40example.org/school-terms/";
pub const GARDEN: &str = "/remote.php/dav/calendars/sam/garden/";

#[derive(Clone, Default)]
pub(super) struct Item {
    pub etag: String,
    pub text: String,
    /// Left out of every list, though it is there.
    pub unlisted: bool,
}

#[derive(Default)]
pub(super) struct Cal {
    /// Its folder, as it is without `%`.
    pub path: String,
    pub name: String,
    pub colour: String,
    /// "owner", "writer" or "reader".
    pub access: &'static str,
    /// It has tasks and no events.
    pub tasks: bool,
    pub items: BTreeMap<String, Item>,
    /// What changed, in order: the change, the file, and whether it went.
    pub log: Vec<(u64, String, bool)>,
    /// Tokens from before this are too old.
    pub floor: u64,
}

#[derive(Default)]
pub(super) struct Account {
    pub password: String,
    pub principal: String,
    pub home: String,
    pub addresses: Vec<String>,
    /// The kind that names what changed, and mails guests by itself.
    pub full: bool,
    pub cals: Vec<Cal>,
    /// When others are busy, as this account may see it: from and to, in UTC.
    pub others: BTreeMap<String, Vec<(String, String)>>,
}

#[derive(Default)]
struct State {
    accounts: BTreeMap<String, Account>,
    change: u64,
    /// Changes in one answer.
    page: usize,
    troubles: Vec<Trouble>,
    asked: Vec<Asked>,
    /// To whom it would have sent mail, and what: `{"to", "about"}`, and with
    /// an answer what that is.
    mail: Vec<Value>,
}

/// The server: gone when dropped.
pub struct Dav {
    pub port: u16,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl Dav {
    /// Started with "fastmail", "cloud" or "both".
    pub fn start(accounts: &str) -> Dav {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a port of this computer");
        let port = listener.local_addr().unwrap().port();
        let mut state = State { page: usize::MAX, change: 1, ..State::default() };
        let all = super::accounts::dav();
        state.accounts = all.into_iter().filter(|(a, _)| accounts == "both" || accounts == if a == FASTMAIL { "fastmail" } else { "cloud" }).collect();
        assert!(!state.accounts.is_empty(), "no accounts are called {accounts}");
        let state = Arc::new(Mutex::new(state));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, st) = (state.clone(), stop.clone());
        std::thread::Builder::new()
            .name("dav-standin".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if st.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(stream) = stream {
                        let (s, st) = (s.clone(), st.clone());
                        let _ = std::thread::Builder::new().name("dav-standin-conn".into()).spawn(move || serve(stream, &s, &st));
                    }
                }
            })
            .expect("thread");
        Dav { port, state, stop }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    /// Writes what Olo would have with these accounts under Integrations: its
    /// two lists, and the passwords. Answers with the variables that a program
    /// needs to use them.
    pub fn sign_in(&self, folder: &Path) -> std::io::Result<Vec<(&'static str, String)>> {
        let at = |name: &str| folder.join(name);
        let (fastmail, others) = (at("fastmail-secrets"), at("calendar-secrets"));
        std::fs::create_dir_all(&fastmail)?;
        std::fs::create_dir_all(&others)?;
        let (mut ours, mut theirs) = (Vec::new(), Vec::new());
        for (who, a) in &self.state.lock().unwrap().accounts {
            if a.full {
                ours.push(json!({ "address": who, "services": ["mail"] }));
                std::fs::write(fastmail.join(who), &a.password)?;
            } else {
                theirs.push(json!({ "provider": "other", "address": who, "server": format!("https://{CLOUD_HOST}") }));
                std::fs::write(others.join(format!("caldav_{who}@{CLOUD_HOST}.json")), json!({ "password": a.password }).to_string())?;
            }
        }
        std::fs::write(at("fastmail-accounts.json"), Value::from(ours).to_string())?;
        std::fs::write(at("calendar-accounts.json"), Value::from(theirs).to_string())?;
        let said = |name: &str| at(name).to_string_lossy().into_owned();
        Ok(vec![
            ("OLO_CALENDAR_SERVER", self.url()),
            ("OLO_FASTMAIL_ACCOUNTS", said("fastmail-accounts.json")),
            ("OLO_FASTMAIL_SECRETS", said("fastmail-secrets")),
            ("OLO_CALENDAR_ACCOUNTS", said("calendar-accounts.json")),
            ("OLO_CALENDAR_SECRETS", said("calendar-secrets")),
        ])
    }

    pub fn asked(&self) -> Vec<Asked> {
        self.state.lock().unwrap().asked.clone()
    }

    pub fn forget_asked(&self) {
        self.state.lock().unwrap().asked.clear();
    }

    /// The mail that it would have sent.
    pub fn mail(&self) -> Vec<Value> {
        self.state.lock().unwrap().mail.clone()
    }

    /// The same, and it begins anew.
    pub fn take_mail(&self) -> Vec<Value> {
        std::mem::take(&mut self.state.lock().unwrap().mail)
    }

    /// An event as it has it now.
    pub fn text(&self, account: &str, calendar: &str, file: &str) -> Option<String> {
        let s = self.state.lock().unwrap();
        let path = unescape(calendar);
        s.accounts.get(account)?.cals.iter().find(|c| c.path == path)?.items.get(file).map(|i| i.text.clone())
    }

    /// The names of all that is in a calendar.
    pub fn files(&self, account: &str, calendar: &str) -> Vec<String> {
        let s = self.state.lock().unwrap();
        let path = unescape(calendar);
        s.accounts.get(account).and_then(|a| a.cals.iter().find(|c| c.path == path)).map(|c| c.items.keys().cloned().collect()).unwrap_or_default()
    }

    /// What `/standin` can be told. A test that names something that isn't
    /// there fails here.
    pub fn tell(&self, v: &Value) -> Value {
        let answer = self.state.lock().unwrap().told(v);
        assert!(answer.get("error").is_none(), "{answer} for {v}");
        answer
    }
}

impl Drop for Dav {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.state.lock().unwrap().troubles.clear();
        // (Its loop waits for a connection: here is one.)
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The account whose name and password are in a header.
fn signed(s: &State, header: &str) -> Option<String> {
    use base64::Engine as _;
    let said = base64::engine::general_purpose::STANDARD.decode(header.strip_prefix("Basic ")?).ok()?;
    let said = String::from_utf8(said).ok()?;
    let (who, password) = said.split_once(':')?;
    s.accounts.get(who).filter(|a| a.password == password).map(|_| who.to_owned())
}

fn serve(stream: TcpStream, state: &Mutex<State>, stop: &AtomicBool) {
    let Some((r, mut say)) = Request::read(stream) else { return };
    let mut s = state.lock().unwrap();
    if r.path() == "/standin" {
        let answer = s.told(&serde_json::from_slice(&r.body).unwrap_or_default());
        drop(s);
        return say.send(200, &[("Content-Type", "application/json")], answer.to_string().as_bytes(), false);
    }
    let auth = r.header("authorization");
    let whose = signed(&s, auth).unwrap_or_default();
    let body = String::from_utf8_lossy(&r.body).into_owned();
    let secret = auth.strip_prefix("Basic ").unwrap_or("");
    let clean = !secret.is_empty() && !r.target.contains(secret) && !body.contains(secret) && !body.contains(PASSWORD);
    s.asked.push(Asked { method: r.method.clone(), path: r.target.clone(), account: whose.clone(), clean, body: Value::from(body.clone()) });
    if whose.is_empty() {
        drop(s);
        return say.send(401, &[("WWW-Authenticate", "Basic realm=\"standin\"")], b"", false);
    }
    let path = unescape(&r.path().replace('+', "%2B"));
    let hit = s.troubles.iter().position(|t| t.account.as_ref().is_none_or(|a| *a == whose) && t.path.as_ref().is_none_or(|p| path.contains(p.as_str()) || r.method == *p));
    let fault = hit.map(|i| if s.troubles[i].always || s.troubles[i].fault == Fault::Hang { s.troubles[i].fault.clone() } else { s.troubles.remove(i).fault });
    match &fault {
        Some(Fault::Status(n, reason)) => {
            drop(s);
            // (Where to, for a redirect, and how long, for a wait.)
            let more = match *n {
                300..=399 => vec![("Location", reason.as_str())],
                429 | 503 if !reason.is_empty() => vec![("Retry-After", reason.as_str())],
                _ => Vec::new(),
            };
            return say.send(*n, &more, b"", false);
        }
        Some(Fault::Drop) => return,
        Some(Fault::Hang) => {
            drop(s);
            while !stop.load(Ordering::Relaxed) && state.lock().unwrap().troubles.iter().any(|t| t.fault == Fault::Hang) {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            return;
        }
        _ => {}
    }
    let writes = matches!(r.method.as_str(), "PUT" | "DELETE");
    let (status, headers, answer) = if writes { s.write(&whose, &r, &path, &body) } else { s.answer(&whose, &r, &path, &body) };
    drop(s);
    if writes && fault == Some(Fault::Cut) {
        // (Done, and nobody hears of it.)
        return;
    }
    let headers: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    say.send(status, &headers, answer.as_bytes(), fault == Some(Fault::Cut));
}

type Said = (u16, Vec<(&'static str, String)>, String);

fn many(inside: &str) -> Said {
    // (Our own questions use other letters for these.)
    let body = format!("<?xml version=\"1.0\"?><multistatus xmlns=\"DAV:\" xmlns:CAL=\"urn:ietf:params:xml:ns:caldav\" xmlns:CS=\"http://calendarserver.org/ns/\" xmlns:IC=\"http://apple.com/ns/ical/\">{inside}</multistatus>");
    (207, vec![("Content-Type", "application/xml".into())], body)
}

/// One address with what it has of what was asked, and what it hasn't.
fn reply(path: &str, props: &[(&str, String)]) -> String {
    let (has, lacks): (Vec<_>, Vec<_>) = props.iter().partition(|p| !p.1.is_empty());
    let lacks: String = lacks.iter().map(|p| format!("<{}/>", p.0)).collect();
    let stat = |inside: &str, status: &str| if inside.is_empty() { String::new() } else { format!("<propstat><prop>{inside}</prop><status>HTTP/1.1 {status}</status></propstat>") };
    let has: String = has.iter().map(|p| p.1.as_str()).collect();
    format!("<response><href>{}</href>{}{}</response>", xml(path), stat(&has, "200 OK"), stat(&lacks, "404 Not Found"))
}

fn went(path: &str, status: &str) -> String {
    format!("<response><href>{}</href><status>HTTP/1.1 {status}</status></response>", xml(path))
}

fn element(name: &str, inside: &str) -> String {
    format!("<{name}>{inside}</{name}>")
}

fn link(name: &str, to: &[String]) -> String {
    element(name, &to.iter().map(|t| element("href", &xml(t))).collect::<String>())
}

impl Cal {
    fn token(&self, change: u64) -> String {
        format!("data:,{}-{change}", self.path.len())
    }

    /// The sign of all that is in it.
    fn last(&self) -> u64 {
        self.log.last().map_or(1, |l| l.0).max(self.floor)
    }

    fn put(&mut self, change: u64, file: &str, text: &str) {
        self.items.insert(file.into(), Item { etag: format!("\"{change}-{}\"", text.len()), text: text.into(), unlisted: false });
        self.log.push((change, file.into(), false));
    }

    fn about(&self, full: bool, principal: &str) -> String {
        let may = match self.access {
            "reader" => "<privilege><read/></privilege>",
            _ => "<privilege><read/></privilege><privilege><write-content/></privilege><privilege><bind/></privilege>",
        };
        let holds = if self.tasks { "VTODO" } else { "VEVENT" };
        let mut props = vec![
            ("resourcetype", "<resourcetype><collection/><CAL:calendar/></resourcetype>".to_owned()),
            ("displayname", element("displayname", &xml(&self.name))),
            ("IC:calendar-color", if self.colour.is_empty() { String::new() } else { element("IC:calendar-color", &self.colour) }),
            ("CAL:supported-calendar-component-set", format!("<CAL:supported-calendar-component-set><CAL:comp name=\"{holds}\"/></CAL:supported-calendar-component-set>")),
            ("current-user-privilege-set", element("current-user-privilege-set", may)),
            ("owner", link("owner", &[if self.access == "owner" { principal.to_owned() } else { "/dav/principals/user/eva@example.org/".into() }])),
            ("CS:getctag", element("CS:getctag", &format!("ctag-{}", self.last()))),
        ];
        props.push(("sync-token", if full { element("sync-token", &self.token(self.last())) } else { String::new() }));
        reply(&self.path, &props)
    }
}

/// What of an event is asked for.
fn event(path: &str, i: &Item, whole: bool) -> String {
    let mut props = vec![("getetag", element("getetag", &i.etag))];
    if whole {
        props.push(("CAL:calendar-data", element("CAL:calendar-data", &xml(&i.text))));
    }
    reply(path, &props)
}

fn read(text: &str) -> Option<Component> {
    ical::parse(text).into_iter().next()
}

/// Whom a line names, by address.
fn who(l: &Line) -> String {
    l.value.trim().to_lowercase().trim_start_matches("mailto:").to_owned()
}

/// The parts of an event's text, each with the day it is for.
fn events(text: &str) -> Vec<(String, Component)> {
    let day = |e: &Component| e.get("RECURRENCE-ID").map_or(String::new(), |l| l.value.clone());
    read(text).into_iter().flat_map(|c| c.children).filter(|e| e.name == "VEVENT").map(|e| (day(&e), e)).collect()
}

/// Mail can't go there.
const NOWHERE: &str = "@nowhere.example";

/// What the server mails about a change, and the text with what became of it.
/// None: a guest may not change this, or a part of it has no host. (Cyrus
/// takes both, and in the second case nobody is invited.)
fn schedules(was: &str, new: &str, own: &dyn Fn(&String) -> bool, hushed: bool) -> Option<(Vec<Value>, String)> {
    let (old, now) = (events(was), events(new));
    let hosts: Vec<Option<String>> = now.iter().map(|(_, e)| e.get("ORGANIZER").map(who)).collect();
    if hosts.windows(2).any(|w| w[0] != w[1]) {
        return None;
    }
    let Some(host) = old.iter().chain(&now).find_map(|(_, e)| e.get("ORGANIZER").map(who)) else { return Some((Vec::new(), new.to_owned())) };
    // What others get to see of a part: all but its reminders and when it was
    // last written.
    let shown = |e: &Component, also: &[&str]| -> Vec<String> {
        let mut all: Vec<String> = e.lines.iter().filter(|l| !["DTSTAMP", "LAST-MODIFIED", "CREATED", "SEQUENCE", "TRANSP", "X-KEPT-BY", "RECURRENCE-ID"].contains(&&*l.name) && !also.contains(&&*l.name)).map(|l| Line { params: l.params.iter().filter(|p| p.0 != "SCHEDULE-STATUS").cloned().collect(), ..l.clone() }.write()).collect();
        all.sort();
        all
    };
    let when = ["DTSTART", "DTEND", "DURATION", "RRULE", "RDATE", "EXDATE"];
    // (A day that had no part of its own was as its series.)
    let before = |day: &String| old.iter().find(|(d, _)| d == day).map(|(_, e)| (e, false)).or_else(|| old.iter().find(|(d, _)| d.is_empty()).map(|(_, e)| (e, true)));
    let begins = |e: &Component| e.text("DTSTART");
    let changed = |day: &String, e: &Component| match before(day) {
        None => true,
        Some((o, false)) => shown(o, &["ATTENDEE"]) != shown(e, &["ATTENDEE"]),
        Some((o, true)) => shown(o, &[&when[..], &["ATTENDEE"]].concat()) != shown(e, &[&when[..], &["ATTENDEE"]].concat()) || begins(e) != e.text("RECURRENCE-ID"),
    };
    let guests = |e: &Component| e.all("ATTENDEE").map(who).filter(|a| !own(a) && *a != host).collect::<Vec<_>>();
    let mut mail: Vec<Value> = Vec::new();
    let mut text = new.to_owned();
    if own(&host) {
        let there: Vec<String> = now.iter().flat_map(|(_, e)| guests(e)).collect();
        let mut about: BTreeMap<String, &str> = BTreeMap::new();
        for (day, e) in &now {
            // (Who stays hears nothing of someone who comes or goes.)
            let was_there = before(day).map(|(o, _)| guests(o)).unwrap_or_default();
            let all = changed(day, e);
            about.extend(guests(e).into_iter().filter(|g| all || !was_there.contains(g)).map(|g| (g, "REQUEST")));
            about.extend(was_there.into_iter().filter(|g| !guests(e).contains(g)).map(|g| (g, "CANCEL")));
        }
        for (_, e) in old.iter().filter(|(d, _)| !now.iter().any(|n| n.0 == *d)) {
            about.extend(guests(e).into_iter().map(|g| { let left = there.contains(&g); (g, if left { "REQUEST" } else { "CANCEL" }) }));
        }
        for (to, what) in about {
            let well = !to.ends_with(NOWHERE);
            // (The server writes that beside each, where the mail went out.)
            let marked: Vec<String> = ical::unfold(&text).into_iter().map(|l| match Line::parse(&l).filter(|l| l.name == "ATTENDEE" && who(l) == to) {
                Some(mut l) => {
                    l.params.retain(|p| p.0 != "SCHEDULE-STATUS");
                    ical::fold(&l.with("SCHEDULE-STATUS", if well { "1.1" } else { "5.1" }).write())
                }
                None => ical::fold(&l),
            }).collect();
            text = marked.into_iter().map(|l| if l.ends_with("\r\n") { l } else { l + "\r\n" }).collect();
            if well {
                mail.push(json!({ "to": to, "about": what }));
            }
        }
        return Some((mail, if new.is_empty() { String::new() } else { text }));
    }
    // Someone else's: what the person says to its host.
    let says = |e: &Component| e.all("ATTENDEE").find(|l| own(&who(l))).map(|l| l.param("PARTSTAT").unwrap_or("NEEDS-ACTION").to_owned());
    let bare = |e: &Component, also: &[&str]| {
        let mut e = e.clone();
        for l in e.lines.iter_mut().filter(|l| l.name == "ATTENDEE" && own(&who(l))) {
            l.params.retain(|p| p.0 != "PARTSTAT");
        }
        shown(&e, also)
    };
    let mut answers: Vec<String> = Vec::new();
    for (day, e) in &now {
        let Some((o, series)) = before(day) else {
            answers.extend(says(e).filter(|a| a != "NEEDS-ACTION"));
            continue;
        };
        let also: &[&str] = if series { &when } else { &["EXDATE"] };
        if bare(o, also) != bare(e, also) || series && begins(e) != e.text("RECURRENCE-ID") {
            return None;
        }
        answers.extend(says(e).filter(|a| Some(a) != says(o).as_ref()));
        if !series && o.all("EXDATE").count() < e.all("EXDATE").count() {
            answers.push("DECLINED".into());
        }
    }
    if now.is_empty() && old.iter().any(|(_, e)| says(e).is_some()) && !hushed {
        answers.push("DECLINED".into());
    }
    mail.extend(answers.into_iter().map(|a| json!({ "to": host, "about": "REPLY", "says": a })));
    Some((mail, new.to_owned()))
}

/// Whether a server would take this text: one event with its days, of which
/// each line is as the standard wants it. `old`: what was there. What another
/// program left out isn't asked of us.
fn is_good(text: &str, old: &str) -> Result<String, &'static str> {
    if text.replace("\r\n", "").contains(['\n', '\r']) || !text.ends_with("\r\n") {
        return Err("a line without its end");
    }
    let had: Vec<&str> = old.lines().collect();
    if text.lines().any(|l| l.len() > 75 && !had.contains(&l)) {
        return Err("a line that is too long");
    }
    let Some(all) = read(text) else { return Err("no calendar") };
    if all.name != "VCALENDAR" || all.text("VERSION").as_deref() != Some("2.0") || all.get("PRODID").is_none() && old.is_empty() || all.get("METHOD").is_some() {
        return Err("no calendar as one is kept");
    }
    let events: Vec<&Component> = all.children_named("VEVENT").collect();
    let one = |n: &str| events.iter().all(|e| e.all(n).count() == 1);
    if events.is_empty() || !one("UID") || !one("DTSTART") || !one("DTSTAMP") && old.is_empty() {
        return Err("no event");
    }
    if events.iter().any(|e| ["SUMMARY", "DTEND", "LOCATION", "DESCRIPTION", "RRULE", "TRANSP", "CLASS", "STATUS", "SEQUENCE", "URL", "RECURRENCE-ID", "LAST-MODIFIED", "CREATED"].iter().any(|n| e.all(n).count() > 1)) {
        return Err("a line that is there twice");
    }
    let uid = events[0].text("UID").unwrap_or_default();
    if uid.is_empty() || events.iter().any(|e| e.text("UID").as_deref() != Some(&uid)) {
        return Err("two events in one");
    }
    let mut days: Vec<String> = events.iter().map(|e| e.get("RECURRENCE-ID").map_or(String::new(), |l| l.value.clone())).collect();
    days.sort();
    if days.windows(2).any(|w| w[0] == w[1]) {
        return Err("a day that is there twice");
    }
    let zones = |c: &Component| c.children_named("VTIMEZONE").filter_map(|z| z.text("TZID")).collect::<Vec<_>>();
    let before = read(old);
    let bare: Vec<String> = before.iter().flat_map(|b| b.children_named("VEVENT")).flat_map(|e| &e.lines).filter_map(|l| l.param("TZID").map(str::to_owned)).filter(|z| !before.as_ref().is_some_and(|b| zones(b).contains(z))).collect();
    let known = zones(&all);
    if events.iter().flat_map(|e| &e.lines).filter_map(|l| l.param("TZID")).any(|z| !known.iter().any(|k| k == z) && !bare.iter().any(|b| b == z)) {
        return Err("a time zone that isn't there");
    }
    Ok(uid)
}

impl State {
    /// An event is put or removed. Two things are stricter than at most
    /// servers: a change has to say of which version it is, and each line
    /// has to be as the standard wants it.
    fn write(&mut self, whose: &str, r: &Request, path: &str, body: &str) -> Said {
        let none = |status: u16| (status, Vec::new(), String::new());
        let error = |what: &str, words: &str| {
            let body = format!("<?xml version=\"1.0\"?><error xmlns=\"DAV:\" xmlns:CAL=\"urn:ietf:params:xml:ns:caldav\"><{what}/><responsedescription>{words}</responsedescription></error>");
            (403, vec![("Content-Type", "application/xml".to_owned())], body)
        };
        self.change += 1;
        let change = self.change;
        let a = self.accounts.get_mut(whose).expect("signed in");
        let Some(n) = a.cals.iter().position(|c| path.strip_prefix(&c.path).is_some_and(|f| !f.is_empty() && !f.contains('/'))) else { return none(403) };
        let file = path[a.cals[n].path.len()..].to_owned();
        if a.cals[n].access == "reader" {
            return error("need-privileges", "");
        }
        let old = a.cals[n].items.get(&file).cloned();
        match (r.header("if-match"), r.header("if-none-match"), &old) {
            ("", "", _) => return none(428),
            ("", "*", None) => {}
            // (A weak sign fits nothing.)
            (e, "", Some(i)) if e == i.etag => {}
            (_, "", None) if r.method == "DELETE" => return none(404),
            _ => return none(412),
        }
        let was = old.map(|i| i.text).unwrap_or_default();
        if r.method == "PUT" {
            let uid = match is_good(body, &was) {
                Ok(uid) => uid,
                Err(why) => return error("CAL:valid-calendar-data", why),
            };
            let is = |t: &str| read(t).iter().flat_map(|c| c.children_named("VEVENT")).any(|e| e.text("UID").as_deref() == Some(&uid));
            // (The one like Fastmail has an event once in all calendars.)
            let twice = a.cals.iter().enumerate().filter(|(i, _)| a.full || *i == n).any(|(i, c)| c.items.iter().any(|(f, x)| !(i == n && *f == file) && is(&x.text)));
            if twice {
                return error("CAL:no-uid-conflict", "");
            }
        }
        let mut body = body.to_owned();
        // (Nothing goes out for a calendar of someone else.)
        if a.full && a.cals[n].access == "owner" {
            let own = |who: &String| a.addresses.contains(who) || *who == a.principal;
            let new = if r.method == "PUT" { &*body } else { "" };
            let Some((mail, text)) = schedules(&was, new, &own, r.header("schedule-reply") == "F") else { return error("CAL:allowed-attendee-scheduling-object-change", "Only its host can change this") };
            self.mail.extend(mail);
            body = text;
        }
        let c = &mut a.cals[n];
        if r.method == "DELETE" {
            c.items.remove(&file);
            c.log.push((change, file, true));
            return none(204);
        }
        // (The one like Fastmail writes an event in its own way, and then the
        // standard has it say no version.)
        let kept = if a.full && !body.contains("X-KEPT-BY:") { body.replacen("BEGIN:VEVENT\r\n", "X-KEPT-BY:standin\r\nBEGIN:VEVENT\r\n", 1) } else { body };
        c.put(change, &file, &kept);
        let headers = if a.full { Vec::new() } else { vec![("ETag", c.items[&file].etag.clone())] };
        (if was.is_empty() { 201 } else { 204 }, headers, String::new())
    }

    fn answer(&mut self, whose: &str, r: &Request, path: &str, body: &str) -> Said {
        let page = self.page;
        let none = |status: u16| (status, Vec::new(), String::new());
        let a = &self.accounts[whose];
        let inside = r.header("depth") == "1";
        let (inbox, outbox) = (format!("{}Inbox/", a.home), format!("{}Outbox/", a.home));
        let folder = if path.ends_with('/') { path.to_owned() } else { format!("{path}/") };
        let cal = a.cals.iter().find(|c| folder.starts_with(&c.path));
        match (r.method.as_str(), cal) {
            // (In more than one line, as Cyrus has it.)
            ("OPTIONS", _) if a.full => (200, vec![("DAV", "1, 2, 3, access-control".into()), ("DAV", "calendar-access, calendar-auto-schedule".into())], String::new()),
            ("OPTIONS", _) => (200, vec![("DAV", "1, 3, calendar-access".into())], String::new()),
            ("POST", _) if folder == outbox && a.full => a.free_busy(body),
            ("PROPFIND", _) if path == "/" && a.full => many(&reply("/", &[("current-user-principal", link("current-user-principal", std::slice::from_ref(&a.principal))), ("CAL:calendar-home-set", String::new())])),
            // (The front of a web site, which knows nothing of calendars.)
            ("PROPFIND", _) if path == "/" => none(405),
            (_, _) if path == "/.well-known/caldav" => (301, vec![("Location", "/remote.php/dav/".into())], String::new()),
            ("PROPFIND", _) if path == "/remote.php/dav/" => many(&reply(path, &[("current-user-principal", link("current-user-principal", std::slice::from_ref(&a.principal)))])),
            ("PROPFIND", _) if folder == a.principal => {
                let addresses: Vec<String> = a.addresses.iter().map(|m| format!("mailto:{m}")).chain([a.principal.clone()]).collect();
                let inbox = if a.full { link("CAL:schedule-inbox-URL", &[inbox]) } else { String::new() };
                let outbox = if a.full { link("CAL:schedule-outbox-URL", &[outbox]) } else { String::new() };
                many(&reply(path, &[
                    ("CAL:calendar-home-set", link("CAL:calendar-home-set", std::slice::from_ref(&a.home))),
                    ("CAL:calendar-user-address-set", link("CAL:calendar-user-address-set", &addresses)),
                    ("CAL:schedule-inbox-URL", inbox),
                    ("CAL:schedule-outbox-URL", outbox),
                    ("displayname", element("displayname", "Sam Vos")),
                ]))
            }
            ("PROPFIND", _) if folder == inbox && a.full => many(&reply(path, &[("CAL:schedule-default-calendar-URL", link("CAL:schedule-default-calendar-URL", &[a.cals[0].path.clone()]))])),
            ("PROPFIND", _) if folder == a.home => {
                let mut all = reply(&a.home, &[("resourcetype", "<resourcetype><collection/></resourcetype>".into())]);
                if inside {
                    if a.full {
                        all += &reply(&inbox, &[("resourcetype", "<resourcetype><collection/><CAL:schedule-inbox/></resourcetype>".into())]);
                    }
                    all.extend(a.cals.iter().map(|c| c.about(a.full, &a.principal)));
                }
                many(&all)
            }
            ("PROPFIND", Some(c)) if folder == c.path => {
                let mut all = c.about(a.full, &a.principal);
                if inside {
                    all.extend(c.items.iter().filter(|i| !i.1.unlisted).map(|(f, i)| event(&format!("{}{f}", c.path), i, false)));
                }
                many(&all)
            }
            ("REPORT", Some(c)) if folder == c.path => {
                let Ok(doc) = Document::parse(body) else { return none(400) };
                c.report(a.full, page, doc.root_element())
            }
            ("GET", Some(c)) => match c.items.get(&path[c.path.len()..]) {
                Some(i) => (200, vec![("Content-Type", "text/calendar; charset=utf-8".into()), ("ETag", i.etag.clone())], i.text.clone()),
                None => none(404),
            },
            ("PROPFIND" | "REPORT", _) => none(404),
            _ => none(403),
        }
    }

    /// What a script tells the server. `account` and `calendar` say where, the
    /// second as Datebook has it.
    ///
    /// - `{"put": {"account", "calendar", "file", "text"}}`: made or changed
    ///   elsewhere. `{"remove": {…, "file"}}`: removed elsewhere.
    /// - `{"vanish": {…, "file"}}`: gone without a word. `{"unlist": {…}}`:
    ///   there, and left out of every list.
    /// - `{"forget": {"account", "calendar"}}`: its tokens are too old.
    /// - `{"calendar": {"account", "calendar", "name", "colour", "access"}}`:
    ///   added or changed. `{"away": {"account", "calendar"}}`: gone.
    /// - `{"password": {"account", "password"}}`: another one from now on.
    /// - `{"unnamed": ACCOUNT}`: the server knows no mail address of theirs,
    ///   as Radicale.
    /// - `{"busy": {"account", "address", "times": [[FROM, TO]…]}}`: when
    ///   someone else is, in UTC ("20270113T090000Z"). `{"mails": ACCOUNT}`:
    ///   the server mails guests by itself from now on.
    /// - `{"fault": …}` and `{"clear": true}` as Google's stand-in has them.
    ///   Its `path` can be a method too.
    /// - `{"page": 10}`, `{"asked": true}`, `{"mail": true}`, and `{"text":
    ///   {…, "file"}}`: how one is now. `{"files": {…}}`: what there is.
    fn told(&mut self, v: &Value) -> Value {
        self.change += 1;
        let change = self.change;
        let wrong = |what: &str| json!({ "error": format!("no such {what}") });
        if let Some(f) = v.get("fault") {
            self.troubles.push(Trouble::told(f));
        }
        if yes(v, "clear") {
            self.troubles.clear();
        }
        if let Some(n) = v["page"].as_u64() {
            self.page = n as usize;
        }
        if yes(v, "asked") {
            return self.asked.iter().map(Asked::told).collect();
        }
        if yes(v, "mail") {
            return self.mail.iter().cloned().collect();
        }
        if let Some(p) = v.get("password") {
            let Some(a) = self.accounts.get_mut(text(p, "account")) else { return wrong("account") };
            a.password = text(p, "password").to_owned();
        }
        if v.get("unnamed").is_some() {
            let Some(a) = self.accounts.get_mut(text(v, "unnamed")) else { return wrong("account") };
            a.addresses.clear();
        }
        if v.get("mails").is_some() {
            let Some(a) = self.accounts.get_mut(text(v, "mails")) else { return wrong("account") };
            a.full = true;
        }
        if let Some(p) = v.get("busy") {
            let Some(a) = self.accounts.get_mut(text(p, "account")) else { return wrong("account") };
            let at = |t: &Value, n: usize| t[n].as_str().unwrap_or("").to_owned();
            a.others.insert(text(p, "address").into(), p["times"].as_array().into_iter().flatten().map(|t| (at(t, 0), at(t, 1))).collect());
        }
        let Some((what, p)) = ["put", "remove", "vanish", "unlist", "forget", "calendar", "away", "text", "files"].iter().find_map(|k| Some((*k, v.get(k)?))) else { return json!({ "ok": true }) };
        let Some(a) = self.accounts.get_mut(text(p, "account")) else { return wrong("account") };
        let path = unescape(text(p, "calendar"));
        if what == "calendar" && !a.cals.iter().any(|c| c.path == path) {
            a.cals.push(Cal { path: path.clone(), access: "owner", ..Cal::default() });
        }
        if what == "away" {
            a.cals.retain(|c| c.path != path);
            return json!({ "ok": true });
        }
        let Some(c) = a.cals.iter_mut().find(|c| c.path == path) else { return wrong("calendar") };
        let file = text(p, "file").to_owned();
        if matches!(what, "remove" | "vanish" | "unlist" | "text") && !c.items.contains_key(&file) {
            return wrong("event");
        }
        match what {
            "put" => c.put(change, &file, text(p, "text")),
            "remove" => {
                c.items.remove(&file);
                c.log.push((change, file, true));
            }
            "vanish" => _ = c.items.remove(&file),
            "unlist" => c.items.get_mut(&file).expect("just looked").unlisted = true,
            "text" => return json!(c.items[&file].text),
            "files" => return json!(c.items.keys().collect::<Vec<_>>()),
            "calendar" => {
                for (k, to) in [("name", &mut c.name), ("colour", &mut c.colour)] {
                    if p.get(k).is_some() {
                        *to = text(p, k).to_owned();
                    }
                }
                c.access = ["owner", "writer", "reader"].into_iter().find(|x| *x == text(p, "access")).unwrap_or(c.access);
            }
            _ => c.floor = change,
        }
        json!({ "ok": true })
    }
}

impl Account {
    /// The answer to a question at the outbox. The server writes some
    /// addresses without what mail puts before them.
    fn free_busy(&self, body: &str) -> Said {
        let Some(q) = read(body).filter(|c| c.text("METHOD").as_deref() == Some("REQUEST")) else { return (400, Vec::new(), String::new()) };
        let Some(q) = q.children_named("VFREEBUSY").next() else { return (400, Vec::new(), String::new()) };
        if !q.get("ORGANIZER").is_some_and(|l| self.addresses.contains(&who(l))) {
            return (403, Vec::new(), String::new());
        }
        let (from, to) = (q.text("DTSTART").unwrap_or_default(), q.text("DTEND").unwrap_or_default());
        let about = |a: String| match self.others.get(&a) {
            None => format!("<CAL:response><CAL:recipient><href>mailto:{}</href></CAL:recipient><CAL:request-status>5.1;Service unavailable</CAL:request-status></CAL:response>", xml(&a)),
            Some(times) => {
                let lines: String = times.iter().filter(|t| t.0 < to && from < t.1).map(|(a, b)| format!("FREEBUSY:{a}/{b}\r\n")).collect();
                format!("<CAL:response><CAL:recipient><href>{}</href></CAL:recipient><CAL:request-status>2.0;Success</CAL:request-status><CAL:calendar-data><![CDATA[BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REPLY\r\nBEGIN:VFREEBUSY\r\nDTSTART:{from}\r\nDTEND:{to}\r\n{lines}END:VFREEBUSY\r\nEND:VCALENDAR\r\n]]></CAL:calendar-data></CAL:response>", xml(&a))
            }
        };
        let all: String = q.all("ATTENDEE").map(who).map(about).collect();
        (200, vec![("Content-Type", "application/xml".into())], format!("<?xml version=\"1.0\"?><CAL:schedule-response xmlns=\"DAV:\" xmlns:CAL=\"urn:ietf:params:xml:ns:caldav\">{all}</CAL:schedule-response>"))
    }
}

impl Cal {
    fn report(&self, full: bool, page: usize, q: Node) -> Said {
        let asks = |name: &str| q.descendants().find(|n| n.tag_name().name() == name);
        let at = |f: &str| format!("{}{f}", self.path);
        match q.tag_name().name() {
            "sync-collection" if full => {
                let since = asks("sync-token").and_then(|n| n.text()).unwrap_or("").to_owned();
                let from = match since.rsplit_once('-') {
                    None => 0,
                    Some((_, n)) => n.parse::<u64>().unwrap_or(0),
                };
                if !since.is_empty() && from < self.floor {
                    return (403, vec![("Content-Type", "application/xml".into())], "<error xmlns=\"DAV:\"><valid-sync-token/></error>".into());
                }
                // (Each file once, with its last change.)
                let mut last: BTreeMap<&str, (u64, bool)> = if since.is_empty() { self.items.keys().map(|f| (f.as_str(), (0, false))).collect() } else { BTreeMap::new() };
                for (n, f, gone) in self.log.iter().filter(|l| l.0 > from) {
                    last.insert(f, (*n, *gone));
                }
                if since.is_empty() {
                    last.retain(|f, _| self.items.get(*f).is_some_and(|i| !i.unlisted));
                }
                let mut all: Vec<(u64, &str, bool)> = last.into_iter().map(|(f, (n, gone))| (n, f, gone)).collect();
                all.sort_unstable();
                // (A whole answer can't be cut where all have one number.)
                let cut = all.len() > page && all[page - 1].0 > 0;
                let token = if cut { all[page - 1].0 } else { self.last() };
                let mut said: String = all.iter().take(if cut { page } else { all.len() }).filter_map(|(_, f, gone)| Some(if *gone { went(&at(f), "404 Not Found") } else { event(&at(f), self.items.get(*f)?, false) })).collect();
                if cut {
                    said += &went(&self.path, "507 Insufficient Storage");
                }
                many(&(said + &element("sync-token", &self.token(token))))
            }
            "calendar-multiget" => many(
                &q.children()
                    .filter(|n| n.tag_name().name() == "href")
                    .filter_map(|n| {
                        let path = unescape(n.text()?);
                        // (Weak here, and not in the list: the same version.)
                        let i = path.strip_prefix(&self.path).and_then(|f| self.items.get(f)).map(|i| Item { etag: format!("W/{}", i.etag), ..i.clone() });
                        Some(i.map_or_else(|| went(&path, "404 Not Found"), |i| event(&path, &i, true)))
                    })
                    .collect::<String>(),
            ),
            "calendar-query" => {
                let range = asks("time-range").and_then(|n| Some((n.attribute("start")?, n.attribute("end")?)));
                let Some((from, to)) = range else { return (400, Vec::new(), String::new()) };
                // (By its first day, and every series: a server may send more
                // than was asked.)
                let day = |i: &Item| i.text.lines().filter_map(|l| l.strip_prefix("DTSTART")?.rsplit_once(':')).map(|l| l.1.trim().to_owned()).next().unwrap_or_default();
                let near = |i: &Item| i.text.contains("RRULE:") || (day(i).as_str() >= &from[..8] && day(i).as_str() < to);
                many(&self.items.iter().filter(|i| near(i.1)).map(|(f, i)| event(&at(f), i, true)).collect::<String>())
            }
            _ => (if full { 400 } else { 415 }, Vec::new(), String::new()),
        }
    }
}
