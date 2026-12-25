//! Which Google accounts there are, and where Datebook keeps things. The
//! accounts are Olo's, from Preferences, Integrations. They are read
//! here and never written.

use std::path::PathBuf;

use olo_google::accounts::{self, Service};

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

/// One of Olo's Google accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// In small letters, which is how it is known everywhere here.
    pub address: String,
    /// Calendar was allowed when it signed in. (Whether it is ticked for
    /// Olo's own Calendar is of no interest here.)
    pub allowed: bool,
    /// Olo's Calendar uses it too, and reminds of its events.
    pub ticked: bool,
}

/// The accounts connected to Olo, in Olo's order.
pub fn all() -> Vec<Account> {
    accounts::accounts()
        .into_iter()
        .filter(|a| !a.address.trim().is_empty())
        .map(|a| Account { address: a.address.trim().to_lowercase(), allowed: a.allowed(Service::Calendar), ticked: a.serves(Service::Calendar) })
        .collect()
}

/// The file they are in, to be watched.
pub fn listed() -> PathBuf {
    accounts::path()
}

/// Whether this program may start. A test has its own accounts, its own
/// sign-ins and its own Google, or it has none of the three: a real token
/// never goes to a test's server, and a test never opens the real
/// keyring. A program built for trying things out meets only a stand-in.
pub fn check() -> Result<(), String> {
    let set = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let three = [set("OLO_GOOGLE_API"), set("OLO_GOOGLE_ACCOUNTS"), set("OLO_GOOGLE_SECRETS")];
    match &three {
        [Some(api), Some(_), Some(_)] if api.starts_with("http://127.0.0.1:") => Ok(()),
        [Some(_), Some(_), Some(_)] => Err("OLO_GOOGLE_API has to be a stand-in on this computer (http://127.0.0.1:…)".into()),
        [None, None, None] if cfg!(debug_assertions) => Err("this build is for tests and meets only a stand-in: set OLO_GOOGLE_API, OLO_GOOGLE_ACCOUNTS and OLO_GOOGLE_SECRETS".into()),
        [None, None, None] => Ok(()),
        _ => Err("OLO_GOOGLE_API, OLO_GOOGLE_ACCOUNTS and OLO_GOOGLE_SECRETS go together: set all three or none".into()),
    }
}

/// Where the copy is.
pub fn data() -> PathBuf {
    olo_xdg::user_data_home().unwrap_or_else(|| PathBuf::from("/nonexistent")).join("datebook")
}
