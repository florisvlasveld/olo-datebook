//! A CalDAV server behind [`Server`]: where an account's calendars are,
//! what changed in one, and an event's own text (RFC 4791 and RFC 6578), and
//! what a server mails by itself (RFC 6638).
//!
//! The kinds of request in [`How`] only read. Every request that changes
//! something goes through `change`, and the guards are in there. All
//! go to an `https` address, with the password in one header.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use jiff::{Timestamp, tz::TimeZone};
use olo_sync::Mutex;
use roxmltree::{Document, Node};
use serde_json::{Map, Value, json};
use ureq::http::Uri;

use crate::{
    busy,
    change::{Day, Mail},
    clock,
    ics::{self, Host},
    model::{CalId, EVENT_COLOURS, text, yes},
    net::{At, Fault, Mode, Only, Put, To, Write, guard_text},
    people::{self, Own, Person, Sees, Span},
    server::{Ask, Keep, Listed, Mails, Part, Seen, Server},
    sync::Failure,
    texts::Text,
};

/// Events asked for at a time.
const AT_ONCE: usize = 50;
/// A request that reads is followed this often to another address.
const FOLLOWED: usize = 4;
/// This many events that a server can't give are faults of theirs. More is
/// a fault of the server's.
const FAULTY: usize = 3;
/// Whether a server mails guests is asked again after this many seconds:
/// that can change while a service runs for weeks.
const MAILS_EVERY: i64 = 24 * 60 * 60;
/// Answers that end in "there is more" for one question.
const PIECES: usize = 10_000;

/// A page to sign in on, for one, or the front of a web site.
const ODD: &str = "an answer that isn't CalDAV";

const DAV: &str = "DAV:";
const CAL: &str = "urn:ietf:params:xml:ns:caldav";
const SERVER: &str = "http://calendarserver.org/ns/";
const APPLE: &str = "http://apple.com/ns/ical/";

/// Where a new event of ours says which other one in the copy it begins with.
pub(crate) const FROM: &str = "from";

/// An account's password. It prints as "(password)", so that no message can
/// hold it.
pub struct Password(String);

impl Password {
    pub fn new(password: &str) -> Password {
        Password(password.to_owned())
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(password)")
    }
}

/// How to sign in to a server.
pub struct Login {
    /// The account's key in the copy.
    pub key: String,
    /// What a person calls the server: "Fastmail", "cloud.example.org".
    pub name: String,
    /// Where the calendars are looked for from.
    pub start: String,
    pub user: String,
    /// Asked for when it is needed. None: there is none.
    pub password: Box<dyn Fn() -> Option<Password> + Send + Sync>,
    /// Changes when the person did something about the account.
    pub mark: Box<dyn Fn() -> String + Send + Sync>,
}

/// What the server says of the account.
#[derive(Debug, Clone, Default)]
struct Home {
    /// The whole addresses that its calendars are under.
    at: Vec<String>,
    principal: String,
    /// The person's own addresses, in small letters.
    me: Vec<String>,
    /// The calendar that invitations go in.
    main: Option<String>,
    /// Where it is asked when people are busy.
    outbox: Option<String>,
    /// As an invitation names the person.
    host: Host,
    mails: Mails,
    /// When that was last asked, in seconds.
    asked: i64,
}

pub struct Dav {
    agent: olo_net::PerNetwork<ureq::Agent>,
    login: Login,
    /// The header that signs a request.
    signed: Mutex<Option<String>>,
    home: Mutex<Option<Arc<Home>>>,
    /// Each calendar's own sign of what is in it, as the last list had it.
    ctags: Mutex<HashMap<String, String>>,
}

/// The kinds of request that read.
#[derive(Debug, Clone, Copy, PartialEq)]
enum How {
    /// About an address itself, or also about what is in it.
    Look { inside: bool },
    Report,
    Get,
    /// What the server can do there.
    Options,
    /// A question to the outbox. It changes nothing.
    Post,
}

/// Whether a connection ended before there was any answer.
fn closed(e: &ureq::Error) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    matches!(e, ureq::Error::Io(e) if matches!(e.kind(), BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof))
}

impl How {
    fn method(self) -> &'static str {
        match self {
            How::Look { .. } => "PROPFIND",
            How::Report => "REPORT",
            How::Get => "GET",
            How::Options => "OPTIONS",
            How::Post => "POST",
        }
    }
}

struct Answer {
    /// Where it came from in the end.
    url: String,
    etag: String,
    /// What it says that it can do, in all lines that say so.
    can: String,
    body: String,
}

// Addresses.

/// The server's part of a whole address, in one way of writing: small
/// letters, and no port that goes without saying.
fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let u: Uri = format!("{scheme}://{}/", rest.split(['/', '?', '#']).next()?).parse().ok()?;
    let (scheme, host) = (u.scheme_str()?.to_ascii_lowercase(), u.host()?.to_ascii_lowercase());
    let port = u.port_u16().filter(|p| (scheme.as_str(), *p) != ("https", 443) && (scheme.as_str(), *p) != ("http", 80));
    Some(port.map_or_else(|| format!("{scheme}://{host}"), |p| format!("{scheme}://{host}:{p}")))
}

/// A path in one way of writing, whichever the server or the list used:
/// "/cal/a@b/" and "/cal/a%40b/" are one.
fn path(p: &str) -> String {
    let plain = |s: &str| {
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
        out.iter().fold(String::new(), |all, c| if c.is_ascii_alphanumeric() || b"-_.~".contains(c) { all + &char::from(*c).to_string() } else { all + &format!("%{c:02X}") })
    };
    p.split(['?', '#']).next().unwrap_or("").split('/').map(plain).collect::<Vec<_>>().join("/")
}

/// Where a link on a page leads.
fn resolve(from: &str, link: &str) -> Option<String> {
    let link = link.trim();
    if let Some((_, rest)) = link.split_once("://") {
        return Some(origin(link)? + &path(rest.find('/').map_or("/", |i| &rest[i..])));
    }
    let base = origin(from)?;
    if let Some(rest) = link.strip_prefix("//") {
        return resolve(from, &format!("{}://{rest}", base.split_once("://")?.0));
    }
    if link.starts_with('/') {
        return Some(base + &path(link));
    }
    let rest = from.split_once("://")?.1;
    let folder = rest.find('/').map_or("/", |i| &rest[i..]);
    let folder = &folder[..=folder.rfind('/')?];
    Some(base + &path(&format!("{folder}{link}")))
}

/// Whether the password may go there. `start` is on this computer only in a
/// test.
fn may_go(url: &str, start: &str) -> bool {
    let of = |u: &str| u.parse::<Uri>().ok().filter(|u| u.authority().is_some_and(|a| !a.as_str().contains('@')));
    let here = |u: &Uri| u.scheme_str() == Some("http") && u.host() == Some("127.0.0.1");
    of(url).is_some_and(|u| u.scheme_str() == Some("https") || here(&u) && of(start).is_some_and(|s| here(&s)))
}

// What a server says.

fn is(n: &Node, ns: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(ns)
}

fn child<'a, 'i>(n: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(c, ns, name))
}

fn said(n: Node) -> String {
    n.descendants().filter(Node::is_text).filter_map(|t| t.text()).collect::<String>().trim().to_owned()
}

/// The number in "HTTP/1.1 404 Not Found".
fn status(n: Node) -> Option<u16> {
    said(child(n, DAV, "status")?).split_whitespace().nth(1)?.parse().ok()
}

/// What an answer has about one address.
struct Reply<'a, 'i> {
    address: String,
    status: Option<u16>,
    props: Vec<Node<'a, 'i>>,
}

impl<'a, 'i> Reply<'a, 'i> {
    fn get(&self, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
        self.props.iter().copied().find(|n| is(n, ns, name))
    }

    fn text(&self, ns: &str, name: &str) -> Option<String> {
        self.get(ns, name).map(said).filter(|t| !t.is_empty())
    }

    /// The addresses in a property that has some.
    fn links(&self, ns: &str, name: &str) -> Vec<String> {
        self.get(ns, name).into_iter().flat_map(|n| n.descendants().filter(|d| is(d, DAV, "href")).map(said)).collect()
    }

    fn gone(&self) -> bool {
        matches!(self.status, Some(404 | 410))
    }
}

fn replies<'a, 'i>(doc: &'a Document<'i>) -> Vec<Reply<'a, 'i>> {
    let good = |n: &Node| status(*n).is_none_or(|s| s == 200);
    doc.root_element()
        .children()
        .filter(|n| is(n, DAV, "response"))
        .map(|r| Reply {
            address: child(r, DAV, "href").map(said).unwrap_or_default(),
            status: status(r),
            props: r.children().filter(|n| is(n, DAV, "propstat") && good(n)).filter_map(|p| child(p, DAV, "prop")).flat_map(|p| p.children().filter(Node::is_element)).collect(),
        })
        .collect()
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A question, with the names of what it is about.
fn question(kind: &str, inside: &str) -> String {
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<{kind} xmlns:d=\"{DAV}\" xmlns:c=\"{CAL}\" xmlns:s=\"{SERVER}\" xmlns:a=\"{APPLE}\">{inside}</{kind}>")
}

/// The server's own words in a refusal, if it has any.
fn why(body: &str) -> String {
    let Ok(doc) = Document::parse(body) else { return String::new() };
    let words = doc.descendants().find(|n| n.is_element() && matches!(n.tag_name().name(), "message" | "responsedescription")).map(said).unwrap_or_default();
    words.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

/// Seconds, or a date.
fn wait(header: &str) -> Option<i64> {
    let header = header.trim();
    header.parse().ok().or_else(|| Some(jiff::fmt::rfc2822::parse(header).ok()?.timestamp().as_second() - Timestamp::now().as_second())).map(|s: i64| s.max(1))
}

fn fault(status: u16, retry: Option<i64>, body: &str) -> Fault {
    match status {
        401 => Fault::SignIn,
        404 | 410 => Fault::Unknown,
        412 => Fault::Changed,
        429 => Fault::Wait(retry),
        503 if retry.is_some() => Fault::Wait(retry),
        500.. => Fault::Server(status),
        // (The calendar has an event with this UID, at another address.)
        403 | 409 if body.contains("no-uid-conflict") => Fault::Exists,
        // (The one way to say that a sync token is too old.)
        403 | 409 if body.contains("valid-sync-token") => Fault::Expired,
        n => Fault::Refused(n, why(body)),
    }
}

/// What a server doesn't understand, rather than refuses.
fn cant(f: &Fault) -> bool {
    matches!(f, Fault::Refused(400 | 405 | 406 | 409 | 415 | 422, _) | Fault::Server(501 | 507))
}

/// Two signs for the same version: the header and the answers may write it
/// in two ways.
fn same_etag(a: &str, b: &str) -> bool {
    let bare = |s: &str| s.trim().trim_start_matches("W/").trim_matches('"').to_owned();
    !bare(a).is_empty() && bare(a) == bare(b)
}

/// An event's address with the sign of its version, where that was said.
type Named = (String, Option<String>);

/// What changed since a token.
#[derive(Default)]
struct Since {
    changed: Vec<Named>,
    gone: Vec<String>,
    token: String,
}

/// A calendar's token here says how the server is asked: "sync:" with its
/// own, or "etags:" with its sign for all that is in there. With the second
/// everything is compared.
const SYNC: &str = "sync:";
const ETAGS: &str = "etags:";

const ABOUT: &str = "<d:prop><d:resourcetype/><d:displayname/><a:calendar-color/><s:getctag/><d:sync-token/><c:supported-calendar-component-set/><d:current-user-privilege-set/><d:owner/></d:prop>";
const WHO: &str = "<d:prop><d:current-user-principal/><c:calendar-home-set/><c:calendar-user-address-set/><c:schedule-inbox-URL/><c:schedule-outbox-URL/><d:displayname/></d:prop>";
const EVENT: &str = "<d:prop><d:getetag/><c:calendar-data/></d:prop>";

impl Dav {
    pub fn new(login: Login) -> Dav {
        Dav { agent: olo_net::PerNetwork::new(|| crate::net::agent(true)), login, signed: Mutex::default(), home: Mutex::default(), ctags: Mutex::default() }
    }

    fn header(&self) -> Result<String, Fault> {
        use base64::Engine as _;
        let mut signed = self.signed.lock().unwrap();
        if signed.is_none() {
            let password = (self.login.password)().ok_or(Fault::SignIn)?;
            *signed = Some(format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", self.login.user, password.0))));
        }
        Ok(signed.clone().unwrap_or_default())
    }

    /// One request, and those it leads to.
    fn send(&self, how: How, url: &str, body: &str) -> Result<Answer, Fault> {
        use std::io::Read as _;
        let lost = |e: &dyn std::fmt::Display| Fault::Unreachable(e.to_string());
        let mut url = url.to_owned();
        for _ in 0..=FOLLOWED {
            if !may_go(&url, &self.login.start) {
                return Err(Fault::NoHttps);
            }
            let mut request =
                ureq::http::Request::builder().method(how.method()).uri(&url).header("Authorization", self.header()?).header("User-Agent", concat!("Datebook/", env!("CARGO_PKG_VERSION")));
            match how {
                How::Get | How::Options => {}
                How::Post => request = request.header("Content-Type", "text/calendar; charset=utf-8"),
                How::Look { .. } | How::Report => {
                    let depth = if how == (How::Look { inside: false }) { "0" } else { "1" };
                    request = request.header("Depth", depth).header("Content-Type", "application/xml; charset=utf-8");
                }
            }
            let request = request.body(body.to_owned()).map_err(|e| lost(&e))?;
            // (Some servers close the connection after each answer and don't
            // say so. The next question then goes into a closed one. It is
            // asked once more, on a new one, because it only reads.)
            let mut answer = match self.agent.get().run(request.clone()) {
                Err(e) if closed(&e) => crate::net::agent(true).run(request),
                other => other,
            }
            .map_err(|e| lost(&e))?;
            let head = |k: &str| answer.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
            let (code, etag, retry, to) = (answer.status().as_u16(), head("etag"), head("retry-after"), head("location"));
            let can = answer.headers().get_all("dav").iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(",");
            let mut read = Vec::new();
            answer.body_mut().as_reader().take(256 << 20).read_to_end(&mut read).map_err(|e| lost(&e))?;
            let body = String::from_utf8(read).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            match code {
                200..=299 => return Ok(Answer { url, etag, can, body }),
                301 | 302 | 303 | 307 | 308 if !to.is_empty() => url = resolve(&url, &to).ok_or_else(|| lost(&"it leads to no address"))?,
                n => {
                    let f = fault(n, wait(&retry), &body);
                    if f == Fault::SignIn {
                        // (The next time it is another one, or none.)
                        *self.signed.lock().unwrap() = None;
                    }
                    return Err(f);
                }
            }
        }
        Err(lost(&"it leads from one address to another"))
    }

    /// The one way to change something: a single request about a single event,
    /// if the guards let it. It follows no redirect, and it isn't sent a
    /// second time when its answer gets lost. Answers with the address that
    /// the event got, if the server says another.
    fn change(&self, ask: &Ask, mode: &Mode, r: &Put) -> Result<Option<String>, Failure> {
        use std::io::Read as _;
        let lost = |e: &dyn std::fmt::Display| Fault::Unreachable(e.to_string());
        let calendars: Vec<CalId> = ask.store.calendars(&self.login.key)?.into_iter().map(|c| c.id).collect();
        let home = self.home()?;
        let mut at = At { account: &self.login.key, calendars: &calendars, me: &home.me, mails: home.mails };
        guard_text(mode, &at, r)?;
        // (Whoever keeps the server can have turned its mail on since.)
        if home.mails == Mails::Never && [r.old, r.new].into_iter().flatten().any(|t| ics::has_others(t, &home.me)) {
            at.mails = self.mails_now(&home)?;
            guard_text(mode, &at, r)?;
        }
        let url = self.whole(r.address)?;
        if !may_go(&url, &self.login.start) {
            return Err(Fault::NoHttps.into());
        }
        let mut request = ureq::http::Request::builder().method(r.method).uri(&url).header("Authorization", self.header()?).header("User-Agent", concat!("Datebook/", env!("CARGO_PKG_VERSION")));
        request = match r.only {
            // (A server in front of the calendar's own can call a sign weak,
            // and a weak one never fits.)
            Only::If(etag) => request.header("If-Match", etag.trim().trim_start_matches("W/")),
            Only::Nothing => request.header("If-None-Match", "*"),
        };
        if r.new.is_some() {
            request = request.header("Content-Type", "text/calendar; charset=utf-8");
        }
        if r.hushed {
            request = request.header("Schedule-Reply", "F");
        }
        let request = request.body(r.new.unwrap_or("").to_owned()).map_err(|e| lost(&e))?;
        // (On a connection of its own. One from before can be closed already,
        // and then nobody knows whether this arrived.)
        let mut answer = crate::net::agent(true).run(request).map_err(|e| lost(&e))?;
        let head = |k: &str| answer.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
        let (code, retry, to) = (answer.status().as_u16(), head("retry-after"), head("location"));
        let mut read = Vec::new();
        answer.body_mut().as_reader().take(1 << 20).read_to_end(&mut read).map_err(|e| lost(&e))?;
        match code {
            200..=299 => {
                let at = resolve(&url, &to).filter(|_| !to.is_empty()).map(|to| self.name_of(&home.at[0], &to, false));
                Ok(at.filter(|a| calendars.iter().any(|c| a.strip_prefix(&*c.id).is_some_and(|f| !f.is_empty() && !f.contains('/')))))
            }
            300..=399 => Err(Fault::Refused(code, "it leads to another address".into()).into()),
            n => {
                let f = fault(n, wait(&retry), &String::from_utf8_lossy(&read));
                if f == Fault::SignIn {
                    *self.signed.lock().unwrap() = None;
                }
                Err(f.into())
            }
        }
    }

    /// What is at an address after a change of ours: a server can write it
    /// in its own way. Nothing: it was saved, and is somewhere else. The next
    /// round finds it.
    fn after(&self, ask: &Ask, address: &str) -> Result<Part, Failure> {
        match self.one(ask, address, &self.home()?.me) {
            Ok(t) => Ok(Part { texts: vec![t], ..Part::default() }),
            Err(Fault::Unknown | Fault::Refused(..)) => Ok(Part::default()),
            Err(f) => Err(f.into()),
        }
    }

    /// Puts a new event in a calendar, at an address that its ID gives.
    fn make(&self, ask: &Ask, mode: &Mode, calendar: &str, event: &Value, mail: Mail) -> Result<Part, Failure> {
        let id = text(event, "id");
        let address = format!("{calendar}{id}.ics");
        let home = clock::now().time_zone().clone();
        let from = event.get(FROM).map(|f| (CalId::new(text(f, "account"), text(f, "calendar")), text(f, "id").to_owned(), yes(f, "days")));
        let base = match &from {
            Some((c, id, _)) => ask.store.text(c, id)?,
            None => None,
        };
        let base = base.as_ref().zip(from.as_ref()).map(|(text, (_, event, days))| ics::From { text, event, days: *days });
        let put = |event: &Value| -> Result<Option<String>, Failure> {
            let new = ics::new(event, base.as_ref(), &self.home()?.host, &home, clock::now().timestamp())?;
            match self.change(ask, mode, &Put { method: "PUT", address: &address, only: Only::Nothing, old: None, new: Some(&new), mail, hushed: false }) {
                Err(Failure::Net(Fault::Changed)) => Err(Failure::Net(Fault::Exists)),
                other => other,
            }
        };
        let at = match put(event) {
            // (Of a calendar file: that event is in this calendar already,
            // and the person wants it once more. Or it is at our address,
            // and then this one is refused too.)
            Err(Failure::Net(Fault::Exists)) if text(event, "iCalUID") != id => {
                let mut own = event.clone();
                own["iCalUID"] = json!(id);
                put(&own)?
            }
            other => other?,
        };
        self.after(ask, at.as_deref().unwrap_or(&address))
    }

    /// A question, and what `read` makes of the answer. It gets the address
    /// that answered too.
    fn ask<T>(&self, how: How, url: &str, body: &str, read: impl FnOnce(&str, &Document) -> Result<T, Fault>) -> Result<T, Fault> {
        let a = self.send(how, url, body)?;
        let doc = Document::parse(&a.body).map_err(|e| {
            tracing::info!("no XML in an answer: {e}");
            Fault::Unreachable(ODD.into())
        })?;
        if !is(&doc.root_element(), DAV, "multistatus") {
            return Err(Fault::Unreachable(ODD.into()));
        }
        read(&a.url, &doc)
    }

    // Finding the calendars.

    /// Who is signed in, as an address says, and that address.
    fn who(&self, url: &str) -> Result<(String, Home), Fault> {
        self.ask(How::Look { inside: false }, url, &question("d:propfind", WHO), |at, doc| {
            let all = replies(doc);
            let Some(r) = all.first() else { return Err(Fault::Unknown) };
            let to = |l: String| resolve(at, &l);
            let me = r.links(CAL, "calendar-user-address-set").into_iter().map(|a| a.trim().to_lowercase()).map(|a| a.strip_prefix("mailto:").map(str::to_owned).unwrap_or(a)).filter(|a| !a.is_empty()).collect();
            let home = Home {
                at: r.links(CAL, "calendar-home-set").into_iter().filter_map(to).collect(),
                principal: r.links(DAV, "current-user-principal").into_iter().find_map(to).unwrap_or_default(),
                me,
                main: r.links(CAL, "schedule-inbox-URL").into_iter().find_map(to),
                outbox: r.links(CAL, "schedule-outbox-URL").into_iter().find_map(to),
                // (Many a server has the address there.)
                host: Host { name: r.text(DAV, "displayname").filter(|n| !n.contains('@')).unwrap_or_default(), address: String::new() },
                mails: Mails::Unknown,
                asked: clock::seconds(),
            };
            Ok((at.to_owned(), home))
        })
    }

    /// Where the account's calendars are, asked once.
    fn home(&self) -> Result<Arc<Home>, Fault> {
        if let Some(h) = self.home.lock().unwrap().clone() {
            return Ok(h);
        }
        let start = &self.login.start;
        let nothing = |f: Fault| match f {
            Fault::Refused(403, _) => Fault::NotAllowed,
            Fault::Unknown | Fault::Refused(..) => Fault::NoCalendars,
            f => f,
        };
        let elsewhere = |f: &Fault| matches!(f, Fault::Unknown | Fault::Server(501)) || matches!(f, Fault::Refused(n, _) if *n != 403) || matches!(f, Fault::Unreachable(e) if e == ODD);
        let first = match self.who(start) {
            // (The address of the whole server: it may say elsewhere where
            // its calendars are.)
            Err(f) if elsewhere(&f) => {
                let known = origin(start).ok_or(Fault::NoCalendars)? + "/.well-known/caldav";
                self.who(&known).map_err(|e| if elsewhere(&e) { f } else { e })
            }
            other => other,
        };
        let (mut at, mut home) = first.map_err(nothing)?;
        if home.at.is_empty() && !home.principal.is_empty() && home.principal != at {
            let principal = home.principal.clone();
            (at, home) = self.who(&principal).map_err(nothing)?;
            home.principal = principal;
        }
        if home.at.is_empty() {
            home.at.push(at);
        }
        for h in home.at.iter_mut().filter(|h| !h.ends_with('/')) {
            h.push('/');
        }
        // (Some name the person with a path alone, which can have an @ too.)
        if !home.me.iter().any(|m| m.contains('@') && !m.contains('/')) && self.login.user.contains('@') {
            home.me.push(self.login.user.to_lowercase());
        }
        let mail = |a: &&String| a.contains('@') && !a.contains(['/', ':']);
        home.host.address = home.me.iter().filter(mail).find(|a| a.eq_ignore_ascii_case(&self.login.user)).or_else(|| home.me.iter().find(mail)).cloned().unwrap_or_default();
        home.mails = self.mails(&home)?;
        if let Some(inbox) = home.main.take() {
            let asks = question("d:propfind", "<d:prop><c:schedule-default-calendar-URL/></d:prop>");
            let main = self.ask(How::Look { inside: false }, &inbox, &asks, |at, doc| Ok(replies(doc).first().and_then(|r| resolve(at, r.links(CAL, "schedule-default-calendar-URL").first()?))));
            home.main = main.ok().flatten().map(|m| self.name_of(&home.at[0], &m, true));
        }
        let home = Arc::new(home);
        *self.home.lock().unwrap() = Some(home.clone());
        Ok(home)
    }

    /// The same, asked anew.
    fn mails_now(&self, home: &Home) -> Result<Mails, Fault> {
        let mails = self.mails(home)?;
        *self.home.lock().unwrap() = Some(Arc::new(Home { mails, asked: clock::seconds(), ..home.clone() }));
        Ok(mails)
    }

    /// Whether the server mails guests by itself. It says so of the folder
    /// that the calendars are in.
    fn mails(&self, home: &Home) -> Result<Mails, Fault> {
        match self.send(How::Options, &home.at[0], "") {
            Ok(a) => {
                let can: Vec<&str> = a.can.split(',').map(str::trim).collect();
                let says = |k: &str| can.iter().any(|c| c.eq_ignore_ascii_case(k));
                Ok(match () {
                    () if says("calendar-auto-schedule") => Mails::Itself,
                    () if says("calendar-access") => Mails::Never,
                    () => Mails::Unknown,
                })
            }
            // (Reading goes on without knowing.)
            Err(Fault::Unknown | Fault::Refused(..) | Fault::Server(_)) => Ok(Mails::Unknown),
            Err(f) => Err(f),
        }
    }

    /// What an address is called in the copy: its path, and with its server
    /// when that is another than the one of `home`.
    fn name_of(&self, home: &str, url: &str, folder: bool) -> String {
        let name = match origin(home).and_then(|o| url.strip_prefix(&o)) {
            Some(p) if p.starts_with('/') => p.to_owned(),
            _ => url.to_owned(),
        };
        if folder && !name.ends_with('/') { name + "/" } else { name }
    }

    /// The whole address of what the copy calls `name`.
    fn whole(&self, name: &str) -> Result<String, Fault> {
        if name.contains("://") {
            return Ok(name.to_owned());
        }
        Ok(origin(&self.home()?.at[0]).ok_or(Fault::NoCalendars)? + name)
    }

    /// A calendar as Google's list would have it, and its signs. None: it is
    /// something else, or has no events.
    fn calendar_of(&self, home: &Home, at: &str, r: &Reply) -> Option<(Value, Vec<String>)> {
        r.get(DAV, "resourcetype")?.children().find(|t| is(t, CAL, "calendar"))?;
        let holds = |n: Node| n.children().filter(|c| is(c, CAL, "comp")).any(|c| c.attribute("name").is_some_and(|n| n.eq_ignore_ascii_case("VEVENT")));
        if r.get(CAL, "supported-calendar-component-set").is_some_and(|n| !holds(n)) {
            return None;
        }
        let id = self.name_of(&home.at[0], &resolve(at, &r.address)?, true);
        let last = id.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_owned();
        let may: Option<HashSet<&str>> = r.get(DAV, "current-user-privilege-set").map(|p| p.descendants().filter(Node::is_element).map(|n| n.tag_name().name()).collect());
        let can = |of: &[&str]| may.as_ref().is_none_or(|m| of.iter().any(|p| m.contains(p)));
        let theirs = r.links(DAV, "owner").into_iter().find_map(|o| resolve(at, &o)).is_some_and(|o| !home.principal.is_empty() && o.trim_end_matches('/') != home.principal.trim_end_matches('/'));
        let access = match () {
            () if !can(&["all", "read"]) => "freeBusyReader",
            () if !can(&["all", "write", "write-content"]) => "reader",
            () if theirs => "writer",
            () => "owner",
        };
        let colour = r.text(APPLE, "calendar-color").filter(|c| c.len() >= 7 && crate::model::colour(&c[..7.min(c.len())]).is_some()).map(|c| c[..7].to_ascii_lowercase()).unwrap_or_else(|| {
            let [r, g, b] = EVENT_COLOURS[(busy::sign(&last) % EVENT_COLOURS.len() as u64) as usize];
            format!("#{r:02x}{g:02x}{b:02x}")
        });
        let ctag = r.text(SERVER, "getctag");
        let signs = [r.text(DAV, "sync-token").map(|t| format!("{SYNC}{t}")), ctag.map(|t| format!("{ETAGS}{t}"))].into_iter().flatten().collect();
        let item = json!({ "id": id, "summary": r.text(DAV, "displayname").unwrap_or(last), "backgroundColor": colour, "accessRole": access, "selected": true });
        Some((item, signs))
    }

    // What is in one.

    /// What changed since a token, or everything. A long answer comes in
    /// pieces.
    fn since(&self, ask: &Ask, calendar: &CalId, token: &str) -> Result<Since, Fault> {
        let url = self.whole(&calendar.id)?;
        let mut all = Since { token: token.to_owned(), ..Since::default() };
        for _ in 0..PIECES {
            ask.goes_on()?;
            let body = question("d:sync-collection", &format!("<d:sync-token>{}</d:sync-token><d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop>", xml(&all.token)));
            let (more, token) = self.ask(How::Report, &url, &body, |at, doc| {
                let mut more = false;
                for r in replies(doc) {
                    let Some(name) = self.event_at(at, &r.address, calendar) else {
                        more |= r.status == Some(507);
                        continue;
                    };
                    if r.gone() {
                        all.changed.retain(|c| c.0 != name);
                        all.gone.push(name);
                    } else {
                        all.gone.retain(|g| *g != name);
                        all.changed.push((name, r.text(DAV, "getetag")));
                    }
                }
                Ok((more, child(doc.root_element(), DAV, "sync-token").map(said).filter(|t| !t.is_empty())))
            })?;
            // (Without a token for the next time this is no answer to go by.)
            let token = token.ok_or(Fault::Refused(422, "no sync token".into()))?;
            let stuck = token == all.token;
            all.token = token;
            if !more {
                return Ok(all);
            }
            if stuck {
                break;
            }
        }
        Err(Fault::Unreachable("an answer without its end".into()))
    }

    /// What the copy calls an event of a calendar. None: it is the calendar
    /// itself, or a folder in it.
    fn event_at(&self, at: &str, link: &str, calendar: &CalId) -> Option<String> {
        let home = self.home.lock().unwrap().clone()?;
        let name = self.name_of(&home.at[0], &resolve(at, link)?, false);
        (!name.ends_with('/') && name != calendar.id.trim_end_matches('/')).then_some(name)
    }

    /// Everything in a calendar with its etags.
    fn etags(&self, ask: &Ask, calendar: &CalId) -> Result<Vec<Named>, Fault> {
        ask.goes_on()?;
        let body = question("d:propfind", "<d:prop><d:getetag/><d:resourcetype/></d:prop>");
        self.ask(How::Look { inside: true }, &self.whole(&calendar.id)?, &body, |at, doc| {
            let folder = |r: &Reply| r.get(DAV, "resourcetype").is_some_and(|t| t.children().any(|c| c.is_element()));
            Ok(replies(doc).iter().filter(|r| !folder(r) && !r.gone()).filter_map(|r| Some((self.event_at(at, &r.address, calendar)?, r.text(DAV, "getetag")))).collect())
        })
    }

    /// The events in an answer that has their texts.
    fn texts(&self, how: &str, calendar: &CalId, me: &[String], inside: &str) -> Result<Vec<Text>, Fault> {
        let zone = clock::now().time_zone().clone();
        self.ask(How::Report, &self.whole(&calendar.id)?, &question(how, inside), |at, doc| {
            let text = |r: &Reply| Some(Text::new(&self.event_at(at, &r.address, calendar)?, &r.text(DAV, "getetag")?, r.text(CAL, "calendar-data")?, me, &zone));
            Ok(replies(doc).iter().filter_map(text).collect())
        })
    }

    fn one(&self, ask: &Ask, address: &str, me: &[String]) -> Result<Text, Fault> {
        ask.goes_on()?;
        let a = self.send(How::Get, &self.whole(address)?, "")?;
        Ok(Text::new(address, &a.etag, a.body, me, clock::now().time_zone()))
    }

    /// The texts of these, some at a time.
    fn fetch(&self, ask: &Ask, calendar: &CalId, wanted: &[Named], keep: Keep) -> Result<(), Failure> {
        let me = self.home()?.me.clone();
        let mut faulty = 0;
        for some in wanted.chunks(AT_ONCE) {
            ask.goes_on()?;
            let links: String = some.iter().map(|(a, _)| format!("<d:href>{}</d:href>", xml(a))).collect();
            let found = match self.texts("c:calendar-multiget", calendar, &me, &format!("{EVENT}{links}")) {
                Ok(t) => t,
                // (One event that it can't give may be why: each is asked for
                // by itself.)
                Err(f @ (Fault::Server(_) | Fault::Refused(..))) => {
                    tracing::info!("some events at a time: {f}");
                    Vec::new()
                }
                Err(f) => return Err(f.into()),
            };
            let mut found: HashMap<String, Text> = found.into_iter().map(|t| (t.address.clone(), t)).collect();
            let mut texts = Vec::new();
            for (address, etag) in some {
                if let Some(t) = found.remove(address) {
                    texts.push(t);
                    continue;
                }
                match self.one(ask, address, &me) {
                    Ok(t) => texts.push(t),
                    // (Gone since. The next answer about changes says so.)
                    Err(Fault::Unknown) => {}
                    Err(f @ (Fault::Server(_) | Fault::Refused(..))) => {
                        faulty += 1;
                        tracing::warn!("an event that the server can't give: {f}");
                        if faulty > FAULTY {
                            return Err(f.into());
                        }
                        texts.push(Text::unread(address, etag.as_deref().unwrap_or("")));
                    }
                    Err(f) => return Err(f.into()),
                }
            }
            keep(Part { texts, ..Part::default() })?;
        }
        Ok(())
    }
}

impl Server for Dav {
    fn account(&self) -> &str {
        &self.login.key
    }

    fn name(&self) -> &str {
        &self.login.name
    }

    fn mark(&self) -> String {
        (self.login.mark)()
    }

    fn list(&self, ask: &Ask, _: Option<&str>) -> Result<Listed, Failure> {
        let known = self.home.lock().unwrap().is_some();
        ask.goes_on()?;
        let read = |home: &Home| -> Result<Vec<(Value, Vec<String>)>, Fault> {
            let mut found = Vec::new();
            for h in &home.at {
                ask.goes_on()?;
                found.extend(self.ask(How::Look { inside: true }, h, &question("d:propfind", ABOUT), |at, doc| Ok(replies(doc).iter().filter_map(|r| self.calendar_of(home, at, r)).collect::<Vec<_>>()))?);
            }
            Ok(found)
        };
        let mut home = self.home()?;
        let found = match read(&home) {
            // (They may have moved.)
            Err(Fault::Unknown) if known => {
                *self.home.lock().unwrap() = None;
                home = self.home()?;
                read(&home)
            }
            other => other,
        };
        let found = found.map_err(|f| match f {
            Fault::Refused(403, _) => Fault::NotAllowed,
            Fault::Unknown => Fault::NoCalendars,
            f => f,
        })?;
        // (A server that lost them all, or is being repaired, says the same.
        // Nothing here goes by that.)
        if found.is_empty() {
            return Err(Fault::NoCalendars.into());
        }
        let mails = if (0..MAILS_EVERY).contains(&(clock::seconds() - home.asked)) { home.mails } else { self.mails_now(&home)? };
        let mut all = Listed { whole: true, mails: Some(mails), ..Listed::default() };
        let owned = |v: &Value| v["accessRole"] == "owner";
        let main = found.iter().position(|(v, _)| home.main.as_deref() == v["id"].as_str()).or_else(|| found.iter().position(|(v, _)| owned(v)));
        let mut ctags = HashMap::new();
        for (n, (mut v, signs)) in found.into_iter().enumerate() {
            let id = v["id"].as_str().unwrap_or("").to_owned();
            if all.items.iter().any(|x| x["id"] == v["id"]) {
                continue;
            }
            if main == Some(n) {
                v["primary"] = json!(true);
            }
            ctags.extend(signs.iter().find_map(|s| s.strip_prefix(ETAGS)).map(|t| (id.clone(), t.to_owned())));
            all.signs.insert(id, signs);
            all.items.push(v);
        }
        *self.ctags.lock().unwrap() = ctags;
        Ok(all)
    }

    fn calendar(&self, ask: &Ask, id: &CalId) -> Result<Value, Failure> {
        ask.goes_on()?;
        let home = self.home()?;
        let found = self.ask(How::Look { inside: false }, &self.whole(&id.id)?, &question("d:propfind", ABOUT), |at, doc| Ok(replies(doc).first().and_then(|r| self.calendar_of(&home, at, r))))?;
        Ok(found.map(|f| f.0).ok_or(Fault::Unknown)?)
    }

    fn settings(&self, _: &Ask) -> Result<Option<Map<String, Value>>, Failure> {
        Ok(None)
    }

    fn between(&self, ask: &Ask, id: &CalId, from: Timestamp, to: Timestamp) -> Result<Part, Failure> {
        ask.goes_on()?;
        let at = |t: Timestamp| t.strftime("%Y%m%dT%H%M%SZ").to_string();
        let filter = format!("<c:filter><c:comp-filter name=\"VCALENDAR\"><c:comp-filter name=\"VEVENT\"><c:time-range start=\"{}\" end=\"{}\"/></c:comp-filter></c:comp-filter></c:filter>", at(from), at(to));
        let me = self.home()?.me.clone();
        match self.texts("c:calendar-query", id, &me, &format!("{EVENT}{filter}")) {
            Ok(texts) => Ok(Part { texts, ..Part::default() }),
            // (It is only to have these sooner.)
            Err(f) if cant(&f) || matches!(f, Fault::Server(_)) => Ok(Part::default()),
            Err(f) => Err(f.into()),
        }
    }

    fn follows(&self, token: &str) -> bool {
        token.starts_with(SYNC)
    }

    fn changes(&self, ask: &Ask, id: &CalId, token: Option<&str>, keep: Keep) -> Result<(), Failure> {
        self.home()?;
        let known = ask.store.etags(id)?;
        let is_here = |(a, e): &Named| known.get(a).zip(e.as_ref()).is_some_and(|(old, new)| same_etag(old, new));
        let since = match token.and_then(|t| t.strip_prefix(SYNC)) {
            Some(t) => match self.since(ask, id, t) {
                // (Some say it in another way. Whether it is something else
                // shows when everything is asked for.)
                Err(f) if cant(&f) || matches!(f, Fault::Refused(403, _)) => return Err(Fault::Expired.into()),
                other => Some(other?),
            },
            None if token.is_some() => None,
            None => match self.since(ask, id, "") {
                Err(f) if cant(&f) || matches!(f, Fault::Expired | Fault::Refused(403, _)) => None,
                other => Some(other?),
            },
        };
        let (named, gone, next) = match since {
            Some(s) => (s.changed, s.gone, format!("{SYNC}{}", s.token)),
            None => {
                // (The sign from before the reading: what changes meanwhile is
                // read once more.)
                let ctag = self.ctags.lock().unwrap().get(&*id.id).cloned().unwrap_or_default();
                (self.etags(ask, id)?, Vec::new(), format!("{ETAGS}{ctag}"))
            }
        };
        let (same, wanted): (Vec<Named>, Vec<Named>) = named.into_iter().partition(is_here);
        let same = same.into_iter().map(|n| n.0).collect();
        keep(Part { same, ..Part::default() })?;
        self.fetch(ask, id, &wanted, keep)?;
        keep(Part { gone, token: Some(next), ..Part::default() })
    }

    fn event(&self, ask: &Ask, id: &CalId, event: &str) -> Result<Part, Failure> {
        let home = self.home()?;
        // (Not in the copy: this server never had it, as far as is known here.)
        let Some(address) = ask.store.address(id, event)? else { return Err(Fault::Refused(0, "its address isn't known".into()).into()) };
        Ok(Part { texts: vec![self.one(ask, &address, &home.me)?], ..Part::default() })
    }

    fn seen(&self, ask: &Ask, id: &CalId, event: &str, _: Option<&Day>) -> Result<Option<Seen>, Failure> {
        let home = self.home()?;
        let address = match ask.store.address(id, event)? {
            Some(a) => a,
            // (One of ours whose answer got lost.)
            None if ask.store.said(id, event)?.is_none() => format!("{}{}.ics", id.id, event.split('_').next().unwrap_or(event)),
            None => return Err(Fault::Refused(0, "its address isn't known".into()).into()),
        };
        let text = match self.one(ask, &address, &home.me) {
            Err(Fault::Unknown) => return Ok(None),
            other => other?,
        };
        if text.events.is_none() {
            return Err(ics::odd().into());
        }
        let kept = ask.store.taken(id, event)?;
        Ok(ics::seen(&text, event, kept.as_deref(), clock::now().time_zone()).map(|event| Seen { event, text: Some(text) }))
    }

    fn says_gone(&self) -> bool {
        true
    }

    fn write(&self, ask: &Ask, mode: &Mode, w: &Write) -> Result<Part, Failure> {
        let (home, now) = (clock::now().time_zone().clone(), clock::now().timestamp());
        let put = |method, address, only, old, new| Put { method, address, only, old, new, mail: w.mail, hushed: false };
        let on = || w.on.ok_or(Fault::Guarded("a change that doesn't say of which version"));
        match w.to {
            To::Make { calendar } => self.make(ask, mode, calendar, w.body.as_ref().unwrap_or(&Value::Null), w.mail),
            To::Patch { calendar, event } => {
                let on = on()?;
                let kept = ask.store.taken(&CalId::new(&self.login.key, calendar), event)?;
                let c = ics::changed(on, event, w.body.as_ref().unwrap_or(&Value::Null), kept.as_deref(), &self.home()?.host, &home, now)?;
                self.change(ask, mode, &put("PUT", &on.address, Only::If(&on.etag), Some(&on.text), Some(&c.text)))?;
                Ok(Part { taken: c.taken, ..self.after(ask, &on.address)? })
            }
            To::Delete { event, .. } => {
                let on = on()?;
                let left = ics::without(on, event, &home)?;
                let method = if left.is_some() { "PUT" } else { "DELETE" };
                // (Then the host doesn't hear that the person isn't coming.)
                let hushed = left.is_none() && w.mail == Mail::Nobody && ics::is_theirs(&on.text, &self.home()?.me);
                self.change(ask, mode, &Put { hushed, ..put(method, &on.address, Only::If(&on.etag), Some(&on.text), left.as_deref()) })?;
                if left.is_some() { self.after(ask, &on.address) } else { Ok(Part { gone: vec![on.address.clone()], ..Part::default() }) }
            }
            To::Back { .. } => {
                let on = on()?;
                match self.change(ask, mode, &put("PUT", &on.address, Only::Nothing, None, Some(&ics::whole(&on.text)))) {
                    Err(Failure::Net(Fault::Changed)) => Err(Fault::Exists.into()),
                    other => {
                        other?;
                        self.after(ask, &on.address)
                    }
                }
            }
            To::Move { .. } | To::List { .. } | To::MakeCalendar => Err(Fault::Guarded("a kind of change this server doesn't have").into()),
        }
    }

    fn busy(&self, who: &[&str], within: Span) -> Result<Option<Vec<Option<Vec<Span>>>>, Fault> {
        let home = self.home()?;
        let Some(outbox) = home.outbox.as_ref().filter(|_| !home.host.address.is_empty()) else { return Ok(None) };
        let asked = ics::who_is_busy(&home.host.address, who, within, clock::now().timestamp());
        let answer = match self.send(How::Post, outbox, &asked) {
            Err(f) if cant(&f) || matches!(f, Fault::Unknown | Fault::Refused(..)) => return Ok(None),
            other => other?,
        };
        let doc = Document::parse(&answer.body).map_err(|_| Fault::Unreachable(ODD.into()))?;
        let all: Vec<(String, Option<Vec<Span>>)> = doc.root_element().children().filter(|n| is(n, CAL, "response")).filter_map(|r| {
            let of = |name: &str| child(r, CAL, name).map(said);
            let who = of("recipient")?.to_lowercase();
            let well = of("request-status").is_some_and(|s| s.starts_with('2'));
            Some((who.trim_start_matches("mailto:").to_owned(), of("calendar-data").filter(|_| well).and_then(|t| ics::busy_times(&t))))
        }).collect();
        Ok(Some(who.iter().map(|w| all.iter().find(|(a, _)| a.eq_ignore_ascii_case(w)).and_then(|(_, t)| t.clone())).collect()))
    }

    /// (Only times: such a server tells no more.)
    fn closer(&self, p: &mut Person, times: &[Span], _: Span, own: Option<&Own>) {
        p.sees = Sees::Busy;
        let own = own.filter(|o| o.with.iter().any(|a| a.eq_ignore_ascii_case(&p.address)));
        p.busy = people::lay_over(times, &[], &TimeZone::UTC, own);
    }
}

/// A key for an account at another server than Google's: who signs in where,
/// with nothing in it that ends an account's part of a calendar's key.
pub(crate) fn key(kind: &str, who: &str) -> String {
    format!("{kind}:{}", who.replace('%', "%25").replace('/', "%2F"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_way_to_write_an_address() {
        let from = "https://dav.example.org/dav/principals/user/ada@example.org/";
        for (link, to) in [
            ("/dav/calendars/ada@example.org/", "https://dav.example.org/dav/calendars/ada%40example.org/"),
            ("/dav/calendars/ada%40example.org/", "https://dav.example.org/dav/calendars/ada%40example.org/"),
            ("https://P42-dav.example.org:443/1/", "https://p42-dav.example.org/1/"),
            ("https://other.example.org:8443/a b", "https://other.example.org:8443/a%20b"),
            ("https://other.example.org", "https://other.example.org/"),
            ("one%2ftwo.ics", "https://dav.example.org/dav/principals/user/ada%40example.org/one%2Ftwo.ics"),
            ("//else.example.org/x", "https://else.example.org/x"),
            ("/caf%C3%A9/?a=1", "https://dav.example.org/caf%C3%A9/"),
        ] {
            assert_eq!(resolve(from, link).as_deref(), Some(to), "{link}");
        }
        assert_eq!(resolve("not an address", "/a"), None);
    }

    #[test]
    fn where_a_password_may_go() {
        let real = "https://dav.example.org/";
        assert!(may_go(real, real) && may_go("https://p42.example.org/", real));
        for wrong in ["http://dav.example.org/", "http://127.0.0.1:80/", "https://a@dav.example.org/", "ftp://dav.example.org/", "dav.example.org", ""] {
            assert!(!may_go(wrong, real), "{wrong}");
        }
        // A test's server is on this computer, and only that one is.
        let here = "http://127.0.0.1:4711/";
        assert!(may_go(here, here) && may_go("https://dav.example.org/", here));
        assert!(!may_go("http://127.0.0.1:80@dav.example.org/", here) && !may_go("http://dav.example.org/", here) && !may_go("http://127.0.0.1.example.org/", here));
    }

    #[test]
    fn what_an_answer_means() {
        let old = "<d:error xmlns:d=\"DAV:\"><d:valid-sync-token/></d:error>";
        assert_eq!(fault(403, None, old), Fault::Expired);
        assert_eq!(fault(403, None, "<d:error xmlns:d=\"DAV:\" xmlns:s=\"http://sabredav.org/ns\"><s:message>Not\n yours</s:message></d:error>"), Fault::Refused(403, "Not yours".into()));
        assert_eq!((fault(503, None, ""), fault(503, Some(9), ""), fault(429, None, "")), (Fault::Server(503), Fault::Wait(Some(9)), Fault::Wait(None)));
        assert_eq!((fault(404, None, ""), fault(410, None, ""), fault(401, None, "")), (Fault::Unknown, Fault::Unknown, Fault::SignIn));
        assert_eq!((wait("120"), wait(""), wait("soon")), (Some(120), None, None));
        let later = (Timestamp::now() + std::time::Duration::from_secs(90)).to_zoned(jiff::tz::TimeZone::UTC);
        assert!(wait(&later.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string()).is_some_and(|s| (80..=90).contains(&s)));
        assert!(same_etag("\"a-1\"", "W/\"a-1\"") && same_etag("a-1", "\"a-1\"") && !same_etag("\"a-1\"", "\"a-2\"") && !same_etag("", ""));
    }

    #[test]
    fn a_password_never_prints() {
        assert_eq!(format!("{:?}", Password("abcd efgh".into())), "(password)");
    }
}
