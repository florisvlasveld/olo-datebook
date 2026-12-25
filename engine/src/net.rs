//! The only code that talks to Google Calendar. A change passes two
//! guards just before it leaves, whatever a window allowed: whether this
//! may be written at all, and that it says who gets mail.

use std::time::Duration;

use olo_google::accounts::{self, NoToken};
use serde_json::Value;

use crate::{
    change::{Change, Mail},
    model::{CalId, text},
    store::{Store, Trouble},
};

/// Who asks, as Google sees it.
const AGENT: &str = "Datebook";

/// What signs a request. It prints as "(token)", so that no message can
/// hold it.
pub struct Token(String);

impl Token {
    pub fn new(token: &str) -> Token {
        Token(token.to_owned())
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(token)")
    }
}

/// Why a request brought nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// No connection, no answer in time, or one that can't be read.
    Unreachable(String),
    /// 5xx: a fault of Google's, likely to pass.
    Server(u16),
    /// Asked too often. Seconds to wait, when Google says how many.
    Wait(Option<i64>),
    /// The stored sign-in isn't there or isn't accepted any more.
    SignIn,
    /// The Google Calendar API is off in this project of Google's Cloud
    /// Console (its number; empty when Google didn't say).
    ApiOff(String),
    /// Calendar wasn't allowed when the account signed in.
    NotAllowed,
    /// 404.
    Unknown,
    /// 410: the sync token is too old.
    Expired,
    /// 412: it was changed since it was read.
    Changed,
    /// 409: there is one with this ID.
    Exists,
    /// One of our own guards held it: nothing was sent.
    Guarded(&'static str),
    /// Any other 4xx, with Google's words.
    Refused(u16, String),
    Stopped,
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::Unreachable(e) => write!(f, "Google can't be reached: {e}"),
            Fault::Server(n) => write!(f, "Google has a fault of its own ({n})"),
            Fault::Wait(Some(s)) => write!(f, "Google asked to wait {s} seconds"),
            Fault::Wait(None) => f.write_str("Google asked to wait"),
            Fault::SignIn => f.write_str("the sign-in isn't accepted any more: sign in again under Integrations"),
            Fault::ApiOff(_) => f.write_str("the Google Calendar API is off for this account"),
            Fault::NotAllowed => f.write_str("Olo may not see this account's calendars"),
            Fault::Unknown => f.write_str("Google doesn't have it"),
            Fault::Expired => f.write_str("the sync token is too old"),
            Fault::Changed => f.write_str("it was changed elsewhere meanwhile"),
            Fault::Exists => f.write_str("Google has it already"),
            Fault::Guarded(why) => f.write_str(why),
            Fault::Refused(n, e) => write!(f, "Google refused it ({n}): {e}"),
            Fault::Stopped => f.write_str("stopped"),
        }
    }
}

/// Where an account's access tokens come from. With true, the one it gave
/// last was refused.
type Tokens = Box<dyn Fn(bool) -> Result<Token, Fault> + Send + Sync>;

/// Requests for one account.
pub struct Api {
    agent: olo_net::PerNetwork<ureq::Agent>,
    base: String,
    pub address: String,
    tokens: Tokens,
}

fn agent() -> ureq::Agent {
    // TLS by rustls with the system's certificates, as Olo's own clients.
    // A redirect isn't followed: the token goes to the address it is for.
    olo_pqc::tls::install_default();
    let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder().tls_config(tls).timeout_global(Some(Duration::from_secs(60))).http_status_as_error(false).max_redirects(0).build().into()
}

/// An access token from Olo's own sign-in.
fn ask_olo(address: &str, fresh: bool) -> Result<Token, Fault> {
    match accounts::token(address, fresh, AGENT) {
        Ok(t) if t.bytes().all(|b| b.is_ascii_graphic()) => Ok(Token(t)),
        Ok(_) => Err(Fault::Unreachable("an access token that can't be used".into())),
        Err(NoToken::NotConnected) => Err(Fault::SignIn),
        Err(NoToken::Network(e)) => Err(Fault::Unreachable(e)),
        // (A fault of Google's own comes here too, and that is no reason
        // to sign in again.)
        Err(NoToken::Refused(e)) if e.starts_with("Google said 5") => Err(Fault::Unreachable(e)),
        Err(NoToken::Refused(e)) => {
            tracing::warn!("no access token: {e}");
            Err(Fault::SignIn)
        }
    }
}

/// Letters and digits stay; everything else as %XX.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// What Google's answer means. The reason is in one of two places: the
/// older list of errors, or the newer details.
fn fault(status: u16, retry_after: Option<i64>, said: &Value) -> Fault {
    let reasons: Vec<&str> = ["/error/errors", "/error/details"]
        .iter()
        .filter_map(|p| said.pointer(p)?.as_array())
        .flatten()
        .filter_map(|e| e.get("reason")?.as_str())
        .collect();
    let any = |of: &[&str]| reasons.iter().any(|r| of.contains(r));
    let words = said.pointer("/error/message").and_then(Value::as_str).unwrap_or("").to_owned();
    match status {
        401 => Fault::SignIn,
        403 if any(&["SERVICE_DISABLED", "accessNotConfigured"]) => Fault::ApiOff(project(said)),
        403 if any(&["ACCESS_TOKEN_SCOPE_INSUFFICIENT", "insufficientPermissions"]) => Fault::NotAllowed,
        403 if any(&["rateLimitExceeded", "userRateLimitExceeded", "quotaExceeded", "RATE_LIMIT_EXCEEDED"]) => Fault::Wait(retry_after),
        429 => Fault::Wait(retry_after),
        404 => Fault::Unknown,
        410 => Fault::Expired,
        409 => Fault::Exists,
        412 => Fault::Changed,
        500.. => Fault::Server(status),
        n => Fault::Refused(n, words),
    }
}

/// The number of the project that an error is about.
fn project(said: &Value) -> String {
    let consumer = said.pointer("/error/details").and_then(Value::as_array).into_iter().flatten().find_map(|d| d.pointer("/metadata/consumer")?.as_str()?.strip_prefix("projects/"));
    let named = || said.pointer("/error/message")?.as_str()?.split_once("project ")?.1.split_whitespace().next();
    consumer.or_else(named).filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).unwrap_or_default().to_owned()
}

/// What may be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    ReadOnly,
    /// Changes in this calendar alone, and none that mails anyone. A
    /// build for a first try with a real account is made with
    /// `DATEBOOK_ONLY_CALENDAR`.
    Only(String),
    /// Changes in these calendars alone, and nobody invited but the people
    /// they are of. The build that tries invitations between two accounts
    /// of one person is made with `DATEBOOK_ONLY_BETWEEN`.
    Between(Vec<String>),
    Everything,
}

impl Mode {
    /// As this build and the person have it.
    pub fn of(store: &Store) -> Result<Mode, Trouble> {
        Ok(Mode::read(store.meta(READ_ONLY)?.as_deref()))
    }

    /// From the setting alone, for a window.
    pub fn read(setting: Option<&str>) -> Mode {
        match (read_only(setting), option_env!("DATEBOOK_ONLY_CALENDAR")) {
            (true, _) => Mode::ReadOnly,
            (false, Some(id)) if !id.is_empty() => Mode::Only(id.to_owned()),
            _ => match option_env!("DATEBOOK_ONLY_BETWEEN") {
                Some(ids) if !ids.is_empty() => Mode::Between(ids.split(',').map(str::to_owned).collect()),
                _ => Mode::Everything,
            },
        }
    }

    /// Whether a change may be put in the queue at all. The guards look at
    /// each request again.
    pub fn allows(&self, c: &Change) -> bool {
        self.takes(&c.calendar)
    }

    /// Whether anything may change in a calendar.
    pub fn takes(&self, calendar: &CalId) -> bool {
        match self {
            Mode::Everything => true,
            Mode::ReadOnly => false,
            Mode::Only(id) => *calendar.id == **id,
            Mode::Between(ids) => ids.iter().any(|id| *calendar.id == **id),
        }
    }
}

/// The setting that turns every change off. It is in the copy, where each
/// program of ours sees it at once.
pub const READ_ONLY: &str = "read-only";

/// What the setting means. A build for someone's first look begins with
/// `DATEBOOK_READ_ONLY`.
pub fn read_only(setting: Option<&str>) -> bool {
    match setting {
        Some(s) => s == "yes",
        None => option_env!("DATEBOOK_READ_ONLY").is_some_and(|v| !v.is_empty()),
    }
}

/// What a change does at Google.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum To<'a> {
    Make { calendar: &'a str },
    Patch { calendar: &'a str, event: &'a str },
    Delete { calendar: &'a str, event: &'a str },
    Move { calendar: &'a str, event: &'a str, to: &'a str },
    /// A calendar's entry in this account's own list.
    List { calendar: &'a str },
    MakeCalendar,
}

/// A change, ready to go.
#[derive(Debug, Clone, PartialEq)]
pub struct Write<'a> {
    pub to: To<'a>,
    pub mail: Mail,
    /// Only if the event is still this version.
    pub etag: Option<String>,
    pub body: Option<Value>,
}

impl Write<'_> {
    fn method(&self) -> &'static str {
        match self.to {
            To::Make { .. } | To::Move { .. } | To::MakeCalendar => "POST",
            To::Patch { .. } | To::List { .. } => "PATCH",
            To::Delete { .. } => "DELETE",
        }
    }

    fn path(&self) -> String {
        let mail = match self.mail {
            Mail::All => "all",
            Mail::Nobody => "none",
        };
        let events = |c: &str| format!("calendars/{}/events", escape(c));
        match self.to {
            To::Make { calendar } => format!("{}?sendUpdates={mail}&conferenceDataVersion=1", events(calendar)),
            To::Patch { calendar, event } => format!("{}/{}?sendUpdates={mail}&conferenceDataVersion=1", events(calendar), escape(event)),
            To::Delete { calendar, event } => format!("{}/{}?sendUpdates={mail}", events(calendar), escape(event)),
            To::Move { calendar, event, to } => format!("{}/{}/move?destination={}&sendUpdates={mail}", events(calendar), escape(event), escape(to)),
            To::List { calendar } => format!("users/me/calendarList/{}?colorRgbFormat=true", escape(calendar)),
            To::MakeCalendar => "calendars".into(),
        }
    }
}

/// The two guards. They read the finished request, not what made it, and
/// refuse any kind they don't know.
fn guard(mode: &Mode, method: &str, path: &str, body: Option<&Value>) -> Result<(), Fault> {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let parts: Vec<&str> = path.split('/').collect();
    let about = match (method, parts.as_slice()) {
        ("POST", ["calendars", c, "events"]) | ("PATCH" | "DELETE", ["calendars", c, "events", _]) | ("POST", ["calendars", c, "events", _, "move"]) => Some(*c),
        ("PATCH", ["users", "me", "calendarList", _]) | ("POST", ["calendars"]) => None,
        _ => return Err(Fault::Guarded("a kind of change Datebook doesn't know")),
    };
    let field = |k: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == k).map(|p| p.1);
    let mail = field("sendUpdates");
    if about.is_some() && !matches!(mail, Some("all" | "none")) {
        return Err(Fault::Guarded("a change that doesn't say who gets mail"));
    }
    match mode {
        Mode::Everything => Ok(()),
        Mode::ReadOnly => Err(Fault::Guarded("changes are off")),
        Mode::Only(id) => {
            let only = escape(id);
            let invites = body.and_then(|b| b.get("attendees")).and_then(Value::as_array).is_some_and(|a| !a.is_empty());
            let elsewhere = field("destination").is_some_and(|d| d != only);
            if about != Some(&*only) || elsewhere || mail != Some("none") || invites {
                return Err(Fault::Guarded("this build changes one calendar only, and invites nobody"));
            }
            Ok(())
        }
        Mode::Between(ids) => {
            let one_of = |c: &str| ids.iter().any(|id| escape(id) == c);
            let guests = || body.and_then(|b| b.get("attendees")).and_then(Value::as_array).into_iter().flatten();
            let known = |g: &Value| ids.iter().any(|id| id.eq_ignore_ascii_case(text(g, "email")));
            if !about.is_some_and(one_of) || field("destination").is_some_and(|d| !one_of(d)) || !guests().all(known) {
                return Err(Fault::Guarded("this build changes a few calendars only, and invites nobody else"));
            }
            Ok(())
        }
    }
}

impl Api {
    /// Requests signed by `address`, one of Olo's Google accounts.
    pub fn new(address: &str) -> Api {
        let who = address.to_owned();
        Api::at(&accounts::endpoints().api, address, Box::new(move |fresh| ask_olo(&who, fresh)))
    }

    pub fn at(base: &str, address: &str, tokens: Tokens) -> Api {
        Api { agent: olo_net::PerNetwork::new(agent), base: base.trim_end_matches('/').to_owned(), address: address.to_owned(), tokens }
    }

    /// Reads `path`, which begins after `/calendar/v3/`. A token Google
    /// refuses is asked for anew, once.
    pub fn get(&self, path: &str) -> Result<Value, Fault> {
        self.signed("GET", path, None, None)
    }

    /// Asks when people are busy between two moments. Google wants this
    /// question sent like a change. It changes nothing.
    pub fn free(&self, from: i64, to: i64, who: &[&str]) -> Result<Value, Fault> {
        self.signed("POST", "freeBusy", Some(&crate::people::question((from, to), who)), None)
    }

    /// Sends a change, if both guards let it.
    pub fn write(&self, mode: &Mode, w: &Write) -> Result<Value, Fault> {
        let (method, path) = (w.method(), w.path());
        guard(mode, method, &path, w.body.as_ref())?;
        self.signed(method, &path, w.body.as_ref(), w.etag.as_deref())
    }

    fn signed(&self, method: &str, path: &str, body: Option<&Value>, etag: Option<&str>) -> Result<Value, Fault> {
        match self.ask(method, path, body, etag, &(self.tokens)(false)?) {
            Err(Fault::SignIn) => self.ask(method, path, body, etag, &(self.tokens)(true)?),
            other => other,
        }
    }

    fn ask(&self, method: &str, path: &str, body: Option<&Value>, etag: Option<&str>, token: &Token) -> Result<Value, Fault> {
        use std::io::Read as _;
        let lost = |e: &dyn std::fmt::Display| Fault::Unreachable(e.to_string());
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}/calendar/v3/{path}", self.base))
            .header("Authorization", format!("Bearer {}", token.0))
            .header("User-Agent", concat!("Datebook/", env!("CARGO_PKG_VERSION")));
        if let Some(etag) = etag {
            request = request.header("If-Match", etag);
        }
        if body.is_some() {
            request = request.header("Content-Type", "application/json");
        }
        let request = request.body(body.map(Value::to_string).unwrap_or_default()).map_err(|e| lost(&e))?;
        let mut answer = self.agent.get().run(request).map_err(|e| lost(&e))?;
        let retry_after = answer.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok());
        let mut read = Vec::new();
        // (A page has 2500 events at most.)
        answer.body_mut().as_reader().take(256 << 20).read_to_end(&mut read).map_err(|e| lost(&e))?;
        let said: Result<Value, _> = serde_json::from_slice(&read);
        match answer.status().as_u16() {
            // (A deletion's answer has nothing in it.)
            200..=299 if read.is_empty() => Ok(Value::Null),
            200..=299 => said.map_err(|e| Fault::Unreachable(format!("an answer that can't be read ({e})"))),
            n => Err(fault(n, retry_after, &said.unwrap_or_default())),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Google's own answers, as its documentation and the two real
    /// accounts gave them.
    #[test]
    fn what_an_error_means() {
        let old = |reason: &str| json!({ "error": { "code": 403, "message": "m", "errors": [{ "domain": "usageLimits", "reason": reason }] } });
        let new = json!({ "error": { "code": 403, "status": "PERMISSION_DENIED", "details": [{ "@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "SERVICE_DISABLED", "metadata": { "consumer": "projects/1234567" } }] } });
        assert_eq!(fault(403, None, &new), Fault::ApiOff("1234567".into()));
        assert_eq!(fault(403, None, &old("accessNotConfigured")), Fault::ApiOff(String::new()));
        let said = json!({ "error": { "message": "Google Calendar API has not been used in project 98 before or it is disabled.", "errors": [{ "reason": "accessNotConfigured" }] } });
        assert_eq!(fault(403, None, &said), Fault::ApiOff("98".into()));
        assert_eq!(fault(403, Some(7), &old("rateLimitExceeded")), Fault::Wait(Some(7)));
        assert_eq!(fault(403, None, &old("insufficientPermissions")), Fault::NotAllowed);
        assert_eq!(fault(403, None, &old("forbidden")), Fault::Refused(403, "m".into()));
        assert_eq!(fault(410, None, &old("fullSyncRequired")), Fault::Expired);
    }

    #[test]
    fn what_the_guards_let_through() {
        let write = |to, mail, body| Write { to, mail, etag: None, body };
        let try_it = |mode: &Mode, w: &Write| guard(mode, w.method(), &w.path(), w.body.as_ref()).is_ok();
        let only = Mode::Only("try@group.calendar.google.com".into());
        let (here, there) = ("try@group.calendar.google.com", "sam@example.com");
        let every = |c| [write(To::Make { calendar: c }, Mail::Nobody, None), write(To::Patch { calendar: c, event: "a" }, Mail::Nobody, None), write(To::Delete { calendar: c, event: "a" }, Mail::Nobody, None)];
        for w in every(here).iter().chain(&every(there)) {
            assert!(try_it(&Mode::Everything, w) && !try_it(&Mode::ReadOnly, w), "{w:?}");
        }
        assert!(every(here).iter().all(|w| try_it(&only, w)) && !every(there).iter().any(|w| try_it(&only, w)));
        // Not out of the one calendar, not into another, no mail and no
        // guests.
        assert!(!try_it(&only, &write(To::Move { calendar: here, event: "a", to: there }, Mail::Nobody, None)));
        assert!(!try_it(&only, &write(To::Move { calendar: there, event: "a", to: here }, Mail::Nobody, None)));
        assert!(!try_it(&only, &write(To::Patch { calendar: here, event: "a" }, Mail::All, None)));
        assert!(!try_it(&only, &write(To::Make { calendar: here }, Mail::Nobody, Some(json!({ "attendees": [{ "email": "a@example.com" }] })))));
        assert!(!try_it(&only, &write(To::List { calendar: here }, Mail::Nobody, None)) && !try_it(&only, &write(To::MakeCalendar, Mail::Nobody, None)));
        // Between two calendars of one person: mail too, to nobody else.
        let between = Mode::Between(vec![here.into(), there.into()]);
        let asks = |c, who: &[&str]| write(To::Make { calendar: c }, Mail::All, Some(json!({ "attendees": who.iter().map(|a| json!({ "email": a })).collect::<Vec<_>>() })));
        assert!(every(here).iter().chain(&every(there)).all(|w| try_it(&between, w)) && try_it(&between, &asks(here, &[here, there])) && try_it(&between, &asks(there, &[])));
        assert!(!try_it(&between, &asks("a@example.com", &[here])) && !try_it(&between, &asks(here, &[there, "a@example.com"])) && !try_it(&between, &asks(here, &[""])));
        assert!(!try_it(&between, &write(To::Move { calendar: here, event: "a", to: "a@example.com" }, Mail::Nobody, None)) && !try_it(&between, &write(To::MakeCalendar, Mail::Nobody, None)));
        // A kind it doesn't know, and one that leaves the mail to Google.
        assert!(guard(&Mode::Everything, "DELETE", "calendars/a", None).is_err());
        assert!(guard(&Mode::Everything, "POST", "calendars/a/events/quickAdd?sendUpdates=none", None).is_err());
        assert!(guard(&Mode::Everything, "PATCH", "calendars/a/events/b?conferenceDataVersion=1", None).is_err());
    }

    #[test]
    fn a_token_never_prints() {
        assert_eq!(format!("{:?}", Token("ya29.secret".into())), "(token)");
    }
}
