//! A stand-in for Google, for tests and pictures: invented accounts, kept
//! in memory, on a port of this computer. It gives access tokens and
//! answers the parts of the Calendar API that Datebook uses, as Google's
//! documentation describes them. It can be told to go wrong, and keeps a
//! list of what it was asked.
//!
//! Where the documentation says nothing, what it does is our assumption;
//! `docs/HACKING.md` lists those.

use std::{
    collections::{BTreeMap, HashMap},
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use jiff::Timestamp;
use olo_sync::Mutex;
use serde_json::{Value, json};

use crate::model::{text, yes};

pub mod accounts;
pub mod dav;
mod people;
mod rooms;
mod write;

pub use write::Sent;

/// A request it got.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub method: String,
    pub path: String,
    /// Whose token it had. Empty: none that is known.
    pub account: String,
    /// The token stood in the header, and nowhere else.
    pub clean: bool,
    /// What it brought, for a change.
    pub body: Value,
}

impl Asked {
    fn told(&self) -> Value {
        json!({ "method": self.method, "path": self.path, "account": self.account, "clean": self.clean, "body": self.body })
    }
}

/// What goes wrong next.
#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// This status, with Google's reason for it.
    Status(u16, String),
    /// The answer stops halfway.
    Cut,
    /// The connection closes without an answer.
    Drop,
    /// No answer until the server is stopped or this is let go.
    Hang,
}

#[derive(Debug, Clone)]
struct Trouble {
    fault: Fault,
    /// Only for this account's requests.
    account: Option<String>,
    /// Only for paths with this in them.
    path: Option<String>,
    /// Only for this kind of request, such as "POST".
    method: Option<String>,
    /// It stays, and isn't used up by the first request it spoils.
    always: bool,
}

impl Trouble {
    /// As a script says it.
    fn told(f: &Value) -> Trouble {
        let fault = match text(f, "kind") {
            "cut" => Fault::Cut,
            "drop" => Fault::Drop,
            "hang" => Fault::Hang,
            _ => Fault::Status(f["status"].as_u64().unwrap_or(500) as u16, text(f, "reason").into()),
        };
        let some = |k: &str| Some(text(f, k).to_owned()).filter(|s| !s.is_empty());
        Trouble { fault, account: some("account"), path: some("path"), method: some("method"), always: yes(f, "always") }
    }
}

#[derive(Default)]
struct Cal {
    /// As Google's calendar list has it, and the change that made it so.
    item: Value,
    changed: u64,
    events: BTreeMap<String, (Value, u64)>,
    /// Days of a series that went with it: what each was, or null for one
    /// that is an ordinary day when it comes back.
    asleep: HashMap<String, Value>,
    /// Sync tokens from before this are too old.
    floor: u64,
}

#[derive(Default)]
struct Account {
    calendars: Vec<Cal>,
    floor: u64,
    settings: Value,
    /// The hours its person works, as Google writes them.
    hours: Value,
    /// The Calendar API is off in its project.
    off: bool,
}

#[derive(Default)]
struct State {
    accounts: BTreeMap<String, Account>,
    /// Others, whose time an account may see.
    people: Vec<people::Other>,
    rooms: Vec<rooms::Room>,
    /// How long a room thinks about it, and what they were asked.
    room_wait: Duration,
    waiting: Vec<rooms::Waits>,
    /// Access tokens and whose they are.
    tokens: HashMap<String, String>,
    given: u64,
    change: u64,
    /// Events in one page.
    page: usize,
    troubles: Vec<Trouble>,
    asked: Vec<Asked>,
    mail: Vec<Sent>,
}

/// The server: gone when dropped.
pub struct Standin {
    pub port: u16,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl Standin {
    /// Started with accounts of this name: see [`accounts::fill`].
    pub fn start(accounts: &str) -> Standin {
        Standin::at(accounts, 0)
    }

    pub fn at(accounts: &str, port: u16) -> Standin {
        let listener = TcpListener::bind(("127.0.0.1", port)).expect("a port of this computer");
        let port = listener.local_addr().unwrap().port();
        let mut state = State { page: 250, room_wait: Duration::from_secs(2), ..State::default() };
        accounts::fill(&mut state, accounts);
        let state = Arc::new(Mutex::new(state));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, st) = (state.clone(), stop.clone());
        std::thread::Builder::new()
            .name("google-standin".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if st.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(stream) = stream {
                        let (s, st) = (s.clone(), st.clone());
                        let _ = std::thread::Builder::new().name("google-standin-conn".into()).spawn(move || serve(stream, &s, &st));
                    }
                }
            })
            .expect("thread");
        Standin { port, state, stop }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The addresses of its accounts.
    pub fn addresses(&self) -> Vec<String> {
        self.state.lock().unwrap().accounts.keys().cloned().collect()
    }

    /// Writes what Olo would have after signing in to its accounts: the
    /// list, and what signs each in. Answers with the variables that a
    /// program needs to use them.
    pub fn sign_in(&self, folder: &Path) -> std::io::Result<Vec<(&'static str, String)>> {
        let secrets = folder.join("secrets");
        std::fs::create_dir_all(&secrets)?;
        let list: Vec<Value> =
            self.addresses().iter().map(|a| json!({ "address": a, "services": ["mail"], "scopes": ["openid", "https://www.googleapis.com/auth/calendar", "https://mail.google.com/"] })).collect();
        let accounts = folder.join("google-accounts.json");
        std::fs::write(&accounts, serde_json::to_vec_pretty(&list)?)?;
        for a in self.addresses() {
            let secret = json!({ "client": { "id": "standin.apps.googleusercontent.com", "secret": "standin" }, "refresh_token": refresh(&a) });
            std::fs::write(secrets.join(format!("{a}.json")), secret.to_string())?;
        }
        let at = |p: &Path| p.to_string_lossy().into_owned();
        Ok(vec![("OLO_GOOGLE_API", self.url()), ("OLO_GOOGLE_ACCOUNTS", at(&accounts)), ("OLO_GOOGLE_SECRETS", at(&secrets))])
    }

    /// An access token, as the sign-in would give it.
    pub fn token(&self, address: &str) -> String {
        self.state.lock().unwrap().give(address)
    }

    /// Access tokens given so far are no longer good.
    pub fn end_tokens(&self) {
        self.state.lock().unwrap().tokens.clear();
    }

    pub fn asked(&self) -> Vec<Asked> {
        self.state.lock().unwrap().asked.clone()
    }

    pub fn forget_asked(&self) {
        self.state.lock().unwrap().asked.clear();
    }

    /// The mail Google would have sent.
    pub fn mail(&self) -> Vec<Sent> {
        self.state.lock().unwrap().mail.clone()
    }

    /// An event as the server has it.
    pub fn event(&self, account: &str, calendar: &str, id: &str) -> Option<Value> {
        let s = self.state.lock().unwrap();
        s.accounts.get(account)?.calendars.iter().find(|c| text(&c.item, "id") == calendar)?.find(id)
    }

    /// Every event of a calendar, those that were deleted too.
    pub fn events(&self, account: &str, calendar: &str) -> Vec<Value> {
        let s = self.state.lock().unwrap();
        s.accounts.get(account).into_iter().flat_map(|a| &a.calendars).filter(|c| text(&c.item, "id") == calendar).flat_map(|c| c.events.values().map(|e| e.0.clone())).collect()
    }

    /// The next request goes wrong.
    pub fn fault(&self, fault: Fault) {
        self.state.lock().unwrap().troubles.push(Trouble { fault, account: None, path: None, method: None, always: false });
    }

    /// Every request of this account whose path has `path` in it goes
    /// wrong.
    pub fn always(&self, account: &str, path: &str, fault: Fault) {
        self.state.lock().unwrap().troubles.push(Trouble { fault, account: Some(account.into()), path: Some(path.into()), method: None, always: true });
    }

    pub fn clear_faults(&self) {
        self.state.lock().unwrap().troubles.clear();
    }

    pub fn page(&self, events: usize) {
        self.state.lock().unwrap().page = events;
    }

    /// What `/standin` can be told. A test that names something that isn't
    /// there fails here.
    pub fn tell(&self, v: &Value) -> Value {
        let answer = self.state.lock().unwrap().told(v);
        assert!(answer.get("error").is_none(), "{answer} for {v}");
        answer
    }
}

impl Drop for Standin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.clear_faults();
        // (Its loop waits for a connection: here is one.)
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn refresh(address: &str) -> String {
    format!("standin-refresh-{address}")
}

fn unescape(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(c)) => {
                out.push(c);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn fields(s: &str) -> HashMap<String, String> {
    s.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (unescape(k), unescape(v))).collect()
}

/// An error as Google words it: the older list and the newer details. A
/// reason of several words is Google's sentence for something it calls
/// invalid.
fn refusal(status: u16, reason: &str) -> Value {
    let message = match reason {
        "SERVICE_DISABLED" => "Google Calendar API has not been used in project 1 before or it is disabled.",
        "notFound" => "Not Found",
        "fullSyncRequired" => "Sync token is no longer valid, a full sync is required.",
        "" => "The server is told to say this",
        r => r,
    };
    let reason = if reason.contains(' ') { "invalid" } else { reason };
    json!({ "error": { "code": status, "message": message, "errors": [{ "domain": "global", "reason": reason, "message": message }],
        "details": [{ "@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": reason, "domain": "googleapis.com" }] } })
}

/// A request that came in.
struct Request {
    method: String,
    target: String,
    /// Their names in small letters.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// Where its answer goes.
struct Answer(TcpStream);

impl Request {
    fn read(stream: TcpStream) -> Option<(Request, Answer)> {
        let write = stream.try_clone().ok()?;
        let mut read = BufReader::new(stream);
        let mut line = String::new();
        if read.read_line(&mut line).unwrap_or(0) == 0 {
            return None;
        }
        let mut parts = line.split_whitespace();
        let (method, target) = (parts.next().unwrap_or("").to_owned(), parts.next().unwrap_or("").to_owned());
        let mut r = Request { method, target, headers: Vec::new(), body: Vec::new() };
        loop {
            let mut h = String::new();
            if read.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                r.headers.push((k.to_ascii_lowercase(), v.trim().to_owned()));
            }
        }
        r.body = vec![0; r.header("content-length").parse().unwrap_or(0usize).min(64 << 20)];
        read.read_exact(&mut r.body).ok()?;
        Some((r, Answer(write)))
    }

    fn header(&self, name: &str) -> &str {
        self.headers.iter().find(|h| h.0 == name).map_or("", |h| &h.1)
    }

    fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or("")
    }
}

impl Answer {
    /// `cut`: it stops halfway.
    fn send(&mut self, status: u16, headers: &[(&str, &str)], body: &[u8], cut: bool) {
        let more: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
        let head = format!("HTTP/1.1 {status} X\r\n{more}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let _ = self.0.write_all(head.as_bytes());
        let _ = self.0.write_all(if cut { &body[..body.len() / 2] } else { body });
        let _ = self.0.flush();
    }
}

fn serve(stream: TcpStream, state: &Mutex<State>, stop: &AtomicBool) {
    let Some((r, mut answer)) = Request::read(stream) else { return };
    let auth = r.header("authorization").to_owned();
    let etag = Some(r.header("if-match").to_owned()).filter(|e| !e.is_empty());
    let Request { method, target, body, .. } = r;
    let mut say = |status: u16, body: &Value, cut: bool| {
        let body = if body.is_null() { Vec::new() } else { body.to_string().into_bytes() };
        answer.send(status, &[("Content-Type", "application/json")], &body, cut);
    };
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let mut s = state.lock().unwrap();
    s.rooms_answer(false);
    if path == "/standin" {
        let answer = s.told(&serde_json::from_slice(&body).unwrap_or_default());
        drop(s);
        return say(200, &answer, false);
    }
    if path == "/token" {
        let form = fields(&String::from_utf8_lossy(&body));
        let whose = form.get("refresh_token").and_then(|r| s.accounts.keys().find(|a| refresh(a) == *r).cloned());
        let answer = whose.map(|a| (200, json!({ "access_token": s.give(&a), "expires_in": 3599, "token_type": "Bearer" })));
        drop(s);
        let (status, answer) = answer.unwrap_or((400, json!({ "error": "invalid_grant", "error_description": "Token has been expired or revoked." })));
        return say(status, &answer, false);
    }
    let token = auth.strip_prefix("Bearer ").unwrap_or("");
    let whose = s.tokens.get(token).cloned().unwrap_or_default();
    let clean = !token.is_empty() && !target.contains(token) && !String::from_utf8_lossy(&body).contains(token);
    let said: Value = serde_json::from_slice(&body).unwrap_or_default();
    s.asked.push(Asked { method: method.clone(), path: target.clone(), account: whose.clone(), clean, body: said.clone() });
    if whose.is_empty() {
        drop(s);
        return say(401, &refusal(401, "authError"), false);
    }
    let hit = s.troubles.iter().position(|t| t.account.as_ref().is_none_or(|a| *a == whose) && t.path.as_ref().is_none_or(|p| path.contains(p.as_str())) && t.method.as_ref().is_none_or(|m| *m == method));
    let fault = hit.map(|i| if s.troubles[i].always || s.troubles[i].fault == Fault::Hang { s.troubles[i].fault.clone() } else { s.troubles.remove(i).fault });
    match &fault {
        Some(Fault::Status(n, reason)) => {
            drop(s);
            return say(*n, &refusal(*n, reason), false);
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
    let at = path.trim_start_matches("/calendar/v3/");
    let (status, answer) = if (method.as_str(), at) == ("POST", "freeBusy") {
        s.free_busy(&whose, &said)
    } else if method == "GET" {
        s.answer(&whose, at, &fields(query))
    } else {
        s.change(&whose, &method, at, &fields(query), &said, etag.as_deref())
    };
    drop(s);
    say(status, &answer, fault == Some(Fault::Cut));
}

/// When something starts or ends, in seconds, for a range of time.
fn moment(v: &Value) -> Option<i64> {
    let zone = jiff::tz::TimeZone::UTC;
    match (v.get("dateTime").and_then(Value::as_str), v.get("date").and_then(Value::as_str)) {
        (Some(t), _) => t.parse::<Timestamp>().ok().map(|t| t.as_second()),
        (_, Some(d)) => d.parse::<jiff::civil::Date>().ok()?.to_zoned(zone).ok().map(|z| z.timestamp().as_second()),
        _ => None,
    }
}

impl State {
    fn give(&mut self, address: &str) -> String {
        self.given += 1;
        let token = format!("standin-access-{}-{}", self.given, address.replace('@', "-at-"));
        self.tokens.insert(token.clone(), address.to_owned());
        token
    }

    fn cal(&mut self, v: &Value) -> Option<&mut Cal> {
        let of = self.accounts.get_mut(text(v, "account"))?;
        of.calendars.iter_mut().find(|c| text(&c.item, "id") == text(v, "calendar"))
    }

    /// What a script tells the server. `account` and `calendar` say where.
    ///
    /// - `{"fault": {"status": 500, "reason": "", "account", "path", "method", "always"}}`
    ///   or `{"fault": {"kind": "cut"|"drop"|"hang", …}}`, and
    ///   `{"clear": true}`.
    /// - `{"put": {"account", "calendar", "event": {…}}}`: made or changed
    ///   elsewhere. `{"cancel": {…, "id"}}`: deleted elsewhere.
    ///   `{"vanish": {…, "id"}}`: gone without a word.
    /// - `{"forget": {"account", "calendar"}}`: its sync tokens are too
    ///   old, and without a calendar those of the list.
    /// - `{"calendar": {"account", "item": {…}}}`: added or changed.
    /// - `{"invite": {"account", "from", "name", "event": {…}}}`: someone
    ///   invites this account.
    /// - `{"other": {"account", "address", "shares": "details"|"busy"|
    ///   "nothing", "event": {…}}}`: someone whose time that account may
    ///   see, and something they have.
    /// - `{"rooms": {"wait": 2}}`: after how many seconds a room answers.
    ///   `{"rooms": {"now": true}}`: those that were asked, at once.
    ///   `{"rooms": {"take": ADDRESS, "event": {…}}}`: someone else has it.
    /// - `{"mail": true}`: what Google would have mailed. `{"event":
    ///   {"account", "calendar", "id"}}`: how one is now.
    /// - `{"api": {"account", "on"}}`, `{"end-tokens": true}`,
    ///   `{"page": 10}`, `{"asked": true}`.
    fn told(&mut self, v: &Value) -> Value {
        self.change += 1;
        let change = self.change;
        if let Some(f) = v.get("fault") {
            self.troubles.push(Trouble::told(f));
        }
        if yes(v, "clear") {
            self.troubles.clear();
        }
        if yes(v, "end-tokens") {
            self.tokens.clear();
        }
        if let Some(n) = v["page"].as_u64() {
            self.page = n as usize;
        }
        if let Some(a) = v.get("api")
            && let Some(of) = self.accounts.get_mut(text(a, "account"))
        {
            of.off = !yes(a, "on");
        }
        if let Some(p) = v.get("put") {
            let event = p["event"].clone();
            let id = text(&event, "id").to_owned();
            let Some(c) = self.cal(p) else { return json!({ "error": "no such calendar" }) };
            let mut whole = c.events.get(&id).map(|e| e.0.clone()).unwrap_or_else(|| json!({ "kind": "calendar#event", "status": "confirmed", "iCalUID": format!("{id}@google.com") }));
            for (k, v) in event.as_object().into_iter().flatten() {
                whole[k] = v.clone();
            }
            whole["etag"] = json!(format!("\"{change}\""));
            c.events.insert(id, (whole, change));
        }
        if let Some(p) = v.get("cancel") {
            let id = text(p, "id").to_owned();
            let Some(e) = self.cal(p).and_then(|c| c.events.get_mut(&id)) else { return json!({ "error": "no such event" }) };
            e.0["status"] = json!("cancelled");
            e.1 = change;
        }
        if let Some(p) = v.get("vanish") {
            let id = text(p, "id").to_owned();
            if let Some(c) = self.cal(p) {
                c.events.remove(&id);
            }
        }
        if let Some(p) = v.get("forget") {
            match (self.cal(p).map(|c| c.floor = change), text(p, "calendar")) {
                (None, "") => _ = self.accounts.get_mut(text(p, "account")).map(|a| a.floor = change),
                (None, _) => return json!({ "error": "no such calendar" }),
                _ => {}
            }
        }
        if let Some(p) = v.get("calendar") {
            let Some(of) = self.accounts.get_mut(text(p, "account")) else { return json!({ "error": "no such account" }) };
            let id = text(&p["item"], "id");
            let at = of.calendars.iter().position(|c| text(&c.item, "id") == id).unwrap_or_else(|| {
                of.calendars.push(Cal { item: json!({ "accessRole": "owner", "selected": true }), ..Cal::default() });
                of.calendars.len() - 1
            });
            for (k, v) in p["item"].as_object().into_iter().flatten() {
                of.calendars[at].item[k] = v.clone();
            }
            of.calendars[at].changed = change;
        }
        if let Some(p) = v.get("invite") {
            self.invited(p);
        }
        if let Some(p) = v.get("other") {
            self.other(p);
        }
        if let Some(p) = v.get("rooms")
            && self.told_rooms(p).is_none()
        {
            return json!({ "error": "no such room" });
        }
        if yes(v, "mail") {
            return self.mail.iter().map(|m| json!({ "to": m.to, "kind": m.kind, "title": m.title, "unasked": m.unasked })).collect();
        }
        if let Some(p) = v.get("event") {
            let id = text(p, "id").to_owned();
            return self.cal(p).and_then(|c| c.find(&id)).unwrap_or(Value::Null);
        }
        if let Some(p) = v.get("events") {
            return self.cal(p).map(|c| c.events.values().map(|e| e.0.clone()).collect()).unwrap_or_default();
        }
        if yes(v, "asked") {
            return self.asked.iter().map(Asked::told).collect();
        }
        json!({ "ok": true })
    }

    fn answer(&mut self, whose: &str, path: &str, q: &HashMap<String, String>) -> (u16, Value) {
        let (change, page) = (self.change, self.page);
        let Some(of) = self.accounts.get(whose) else { return (404, refusal(404, "notFound")) };
        if of.off {
            return (403, refusal(403, "SERVICE_DISABLED"));
        }
        let parts: Vec<String> = path.split('/').map(unescape).collect();
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        // A token is the change it was given at.
        let since = q.get("syncToken").map(|t| t.trim_start_matches("sync-").parse::<u64>().unwrap_or(0));
        let from = q.get("pageToken").and_then(|p| p.trim_start_matches("page-").parse::<usize>().ok()).unwrap_or(0);
        let sliced = |items: Vec<Value>, most: usize| {
            let end = (from + most).min(items.len());
            let mut v = json!({ "items": items.get(from..end).unwrap_or_default() });
            match end < items.len() {
                true => v["nextPageToken"] = json!(format!("page-{end}")),
                false => v["nextSyncToken"] = json!(format!("sync-{change}")),
            }
            (200, v)
        };
        match parts.as_slice() {
            ["users", "me", "settings"] => {
                let items: Vec<Value> = of.settings.as_object().into_iter().flatten().map(|(k, v)| json!({ "kind": "calendar#setting", "id": k, "value": v })).collect();
                sliced(items, 250)
            }
            ["users", "me", "calendarList"] => {
                if since.is_some_and(|s| s < of.floor) {
                    return (410, refusal(410, "fullSyncRequired"));
                }
                sliced(of.calendars.iter().filter(|c| since.map_or(!yes(&c.item, "deleted"), |s| c.changed > s)).map(|c| c.item.clone()).collect(), 100)
            }
            ["users", "me", "calendarList", id] => match of.calendars.iter().find(|c| text(&c.item, "id") == *id && !yes(&c.item, "deleted")) {
                Some(c) => (200, c.item.clone()),
                None => (404, refusal(404, "notFound")),
            },
            ["calendars", id, rest @ ..] => {
                let Some(c) = of.calendars.iter().find(|c| text(&c.item, "id") == *id) else { return self.of_another(whose, id, rest, q) };
                match rest {
                    [] => (200, json!({ "kind": "calendar#calendar", "id": id, "timeZone": c.item["timeZone"], "workingHours": if yes(&c.item, "primary") { of.hours.clone() } else { Value::Null } })),
                    ["events"] => {
                        // (Of its own calendars Google never says what changed.)
                        if since.is_some_and(|s| s < c.floor || id.ends_with("@group.v.calendar.google.com")) {
                            return (410, refusal(410, "fullSyncRequired"));
                        }
                        if since.is_some() && (q.contains_key("timeMin") || q.contains_key("timeMax")) {
                            return (400, refusal(400, "invalid"));
                        }
                        let at = |k: &str| q.get(k).and_then(|t| t.parse::<Timestamp>().ok()).map(|t| t.as_second());
                        let (min, max) = (at("timeMin").unwrap_or(i64::MIN), at("timeMax").unwrap_or(i64::MAX));
                        let wanted = |v: &Value, n: u64| match since {
                            // (What was cancelled is told to those who
                            // knew it.)
                            Some(s) => n > s,
                            None => {
                                let gone = text(v, "status") == "cancelled" && v.get("recurringEventId").is_none();
                                let near = v.get("recurrence").is_some() || (moment(&v["start"]).is_none_or(|t| t < max) && moment(&v["end"]).is_none_or(|t| t > min));
                                !gone && near
                            }
                        };
                        let most = q.get("maxResults").and_then(|m| m.parse().ok()).unwrap_or(250).min(page);
                        let mark = |v: &Value, asked: &str, whose: &str| q.get(asked).and_then(|p| p.split_once('=')).is_none_or(|(k, x)| text(&v["extendedProperties"][whose], k) == x);
                        let marked = |v: &Value| mark(v, "privateExtendedProperty", "private") && mark(v, "sharedExtendedProperty", "shared");
                        let items: Vec<Value> = match q.get("singleEvents").map(String::as_str) {
                            Some("true") => c.each_day(min, max),
                            _ => c.events.values().filter(|(v, n)| wanted(v, *n)).map(|(v, _)| v.clone()).collect(),
                        };
                        sliced(items.into_iter().filter(marked).collect(), most)
                    }
                    ["events", series, "instances"] => Self::instances(c, series, q),
                    ["events", event] => match c.find(event) {
                        Some(v) => (200, v),
                        None => (404, refusal(404, "notFound")),
                    },
                    _ => (404, refusal(404, "notFound")),
                }
            }
            _ => (404, refusal(404, "notFound")),
        }
    }
}
