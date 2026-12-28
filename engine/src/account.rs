//! Which accounts there are, and where Datebook keeps things. The accounts
//! are Olo's, from Preferences, Integrations. They are read here and never
//! written. (Olo's own `olo_calendar::account::accounts` can write to its
//! lists, so that is never called.)

use std::{path::PathBuf, time::UNIX_EPOCH};

use olo_calendar::account as others;
use olo_google::accounts::{self, Service};

use crate::{
    dav::{self, Dav, Login, Password},
    net::{Api, GOOGLE},
    server::Server,
};

pub const APP_ID: &str = "io.github.florisvlasveld.Datebook";

/// The page that turns the Google Calendar API on.
pub const ENABLE_PAGE: &str = "https://console.cloud.google.com/flows/enableapi?apiid=calendar-json.googleapis.com";

/// The page that turns the API on for this account: that of its own
/// project, as Google's refusal has it, when it named one. Every account
/// that signed in to Olo can have a project of its own, often with the
/// same name.
pub fn enable_page(address: &str, project: &str) -> String {
    let who = crate::net::escape(address);
    match project {
        "" => format!("{ENABLE_PAGE}&authuser={who}"),
        n => format!("https://console.developers.google.com/apis/api/calendar-json.googleapis.com/overview?project={}&authuser={who}", crate::net::escape(n)),
    }
}

/// One of Olo's accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// What it is called in the copy. A Google account has its address, in
    /// small letters. Any other has the kind before it, because one address
    /// can be an account at two of them: see [`keeper`].
    pub address: String,
    /// Calendar was allowed when it signed in. (Whether it is ticked for
    /// Olo's own Calendar is of no interest here.)
    pub allowed: bool,
    /// Olo's Calendar uses it too, and reminds of its events.
    pub ticked: bool,
}

/// Who keeps an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeper {
    Google,
    Fastmail,
    /// Another CalDAV server.
    Other,
}

const FASTMAIL: &str = "fastmail";
const CALDAV: &str = "caldav";

/// The kind of an account, by what it is called in the copy, and the rest of
/// that.
fn parts(key: &str) -> (Keeper, &str) {
    match key.split_once(':') {
        Some((FASTMAIL, who)) => (Keeper::Fastmail, who),
        Some((CALDAV, who)) => (Keeper::Other, who),
        _ => (Keeper::Google, key),
    }
}

pub fn keeper(key: &str) -> Keeper {
    parts(key).0
}

/// Who signs in and at which server, of "NAME@SERVER", which has its strokes
/// written as `%2F`. (A name can be an address, and so can a folder.)
fn at(who: &str) -> (&str, &str) {
    let host = who.split("%2F").next().unwrap_or(who);
    host.rsplit_once('@').unwrap_or((host, ""))
}

/// The address or the name that someone signs in with, which is what the
/// account is called while it has no name of its own.
pub fn login(key: &str) -> &str {
    match parts(key) {
        (Keeper::Other, who) => at(who).0,
        (_, who) => who,
    }
}

/// What a person calls whoever keeps an account: "Google", "Fastmail", or
/// the server's name.
pub fn keeper_name(key: &str) -> &str {
    match parts(key) {
        (Keeper::Google, _) => GOOGLE,
        (Keeper::Fastmail, _) => "Fastmail",
        (Keeper::Other, who) => at(who).1,
    }
}

/// An account in a line: a Google account by its address, and any other with
/// whoever keeps it.
pub fn title(key: &str) -> String {
    match keeper(key) {
        Keeper::Google => key.to_owned(),
        _ => format!("{}, {}", login(key), keeper_name(key)),
    }
}

fn set(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

const GOOGLES: [&str; 3] = ["OLO_GOOGLE_API", "OLO_GOOGLE_ACCOUNTS", "OLO_GOOGLE_SECRETS"];
const OTHERS: [&str; 5] = ["OLO_CALENDAR_SERVER", "OLO_FASTMAIL_ACCOUNTS", "OLO_FASTMAIL_SECRETS", "OLO_CALENDAR_ACCOUNTS", "OLO_CALENDAR_SECRETS"];

/// Whether Olo's lists of accounts at other servers are looked at. Someone
/// who tries Datebook with a stand-in for Google alone has none.
fn has_others() -> bool {
    set(GOOGLES[0]).is_none() || set(OTHERS[0]).is_some()
}

/// The accounts at other servers than Google's, each with its key and how
/// Olo has it.
fn elsewhere() -> Vec<(Account, others::Account)> {
    if !has_others() {
        return Vec::new();
    }
    let named = |address: &str| Some(address.trim().to_owned()).filter(|a| !a.is_empty());
    let fastmail = olo_fastmail::accounts().into_iter().filter_map(|a| {
        let address = named(&a.address)?.to_lowercase();
        let account = Account { address: dav::key(FASTMAIL, &address), allowed: true, ticked: a.ticked(olo_fastmail::Service::Calendar) };
        Some((account, others::Account { provider: others::Provider::Fastmail, address, server: String::new() }))
    });
    // (Olo moves an older Fastmail account from this list to the other.)
    let caldav = others::own_accounts().into_iter().filter(|a| a.provider == others::Provider::Other).filter_map(|a| {
        named(&a.address)?;
        let server = a.server.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
        Some((Account { address: dav::key(CALDAV, &format!("{}@{server}", a.address.trim())), allowed: true, ticked: true }, a))
    });
    let mut all: Vec<(Account, others::Account)> = Vec::new();
    for a in fastmail.chain(caldav) {
        if !all.iter().any(|b| b.0.address == a.0.address) {
            all.push(a);
        }
    }
    all
}

/// The accounts connected to Olo: Google's in Olo's order, then Fastmail's,
/// then the others.
pub fn all() -> Vec<Account> {
    accounts::accounts()
        .into_iter()
        .filter(|a| !a.address.trim().is_empty())
        .map(|a| Account { address: a.address.trim().to_lowercase(), allowed: a.allowed(Service::Calendar), ticked: a.serves(Service::Calendar) })
        .chain(elsewhere().into_iter().map(|a| a.0))
        .collect()
}

/// The files they are in, to be watched.
pub fn listed() -> Vec<PathBuf> {
    let mut all = vec![accounts::path()];
    if has_others() {
        all.extend([olo_fastmail::path(), others::accounts_path()]);
    }
    all
}

/// Whoever keeps this account's calendars, ready to be asked. Nothing is
/// asked yet, also not for the password.
pub fn connect(key: &str) -> Box<dyn Server> {
    if keeper(key) == Keeper::Google {
        return Box::new(Api::new(key));
    }
    let of = elsewhere().into_iter().find(|a| a.0.address == key).map(|a| a.1);
    // (Also in a test an address without `https` in Olo's list is one.)
    let start = of.as_ref().map(|a| if a.server.trim().starts_with("http://") { a.server.trim().to_owned() } else { a.start() }).unwrap_or_default();
    let list = if keeper(key) == Keeper::Fastmail { olo_fastmail::path() } else { others::accounts_path() };
    // (Olo writes the list again when someone enters the password again.)
    let mark = move || std::fs::metadata(&list).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or("none".into(), |t| t.as_nanos().to_string());
    let user = of.as_ref().map(|a| a.address.trim().to_owned()).unwrap_or_default();
    let password = move || {
        let of = of.as_ref()?;
        let said = match of.provider {
            others::Provider::Fastmail => olo_fastmail::password(&of.address),
            _ => others::secret(of).and_then(|s| if let others::Secret::Password(p) = s { Some(p) } else { None }),
        };
        said.filter(|p| !p.is_empty()).map(|p| Password::new(&p))
    };
    Box::new(Dav::new(Login { key: key.to_owned(), name: keeper_name(key).to_owned(), start, user, password: Box::new(password), mark: Box::new(mark) }))
}

/// Whether this program may start. A test has its own accounts, its own
/// sign-ins and its own servers, or it has none of them: a real token or
/// password never goes to a test's server, and a test never opens the real
/// keyring. A program built for trying things out meets only a stand-in.
pub fn check() -> Result<(), String> {
    let of = |names: &[&str]| names.iter().filter(|n| set(n).is_some()).count();
    let (google, others) = (of(&GOOGLES), of(&OTHERS));
    let together = |names: &[&str]| Err(format!("{} go together: set all of them or none", names.join(", ")));
    let here = |k: &str| match set(k) {
        Some(v) if !v.starts_with("http://127.0.0.1:") => Err(format!("{k} has to be a stand-in on this computer (http://127.0.0.1:…)")),
        _ => Ok(()),
    };
    match () {
        () if !matches!(google, 0 | 3) => return together(&GOOGLES),
        () if !matches!(others, 0 | 5) => return together(&OTHERS),
        () if others > 0 && google == 0 => return Err(format!("{} needs a stand-in for Google too: set {}", OTHERS[0], GOOGLES.join(", "))),
        () if google == 0 && cfg!(debug_assertions) => return Err(format!("this build is for tests and meets only a stand-in: set {}", GOOGLES.join(", "))),
        () => {}
    }
    here(GOOGLES[0]).and_then(|()| here(OTHERS[0]))
}

/// Where the copy is.
pub fn data() -> PathBuf {
    olo_xdg::user_data_home().unwrap_or_else(|| PathBuf::from("/nonexistent")).join("datebook")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_account_is_called() {
        let fastmail = dav::key(FASTMAIL, "ada@example.org");
        assert_eq!((keeper(&fastmail), login(&fastmail), keeper_name(&fastmail)), (Keeper::Fastmail, "ada@example.org", "Fastmail"));
        assert_eq!((keeper("ada@example.org"), login("ada@example.org"), keeper_name("ada@example.org")), (Keeper::Google, "ada@example.org", "Google"));
        for (who, name, host) in [
            ("ada@cloud.example.org/remote.php/dav", "ada", "cloud.example.org"),
            ("ada@example.org@cloud.example.org:8443", "ada@example.org", "cloud.example.org:8443"),
            ("ada@dav.example.org/cal/ada@example.org", "ada", "dav.example.org"),
        ] {
            let key = dav::key(CALDAV, who);
            assert!(!key.contains('/'), "{key}");
            assert_eq!((keeper(&key), login(&key), keeper_name(&key)), (Keeper::Other, name, host));
        }
    }
}
