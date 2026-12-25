//! Which calendars are shown. A set is a choice of them with a name. There
//! is always one for all accounts and one for each account, and a person
//! can add their own. Ticking a calendar changes the set in use.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    book::Book,
    model::{CalId, Calendar},
};

/// Where the sets are in the store.
pub const KEY: &str = "sets";

pub const ALL: &str = "all";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sets {
    /// The one in use: "all", "account:ADDRESS" or "set:NAME".
    pub now: String,
    /// The person's own, by name.
    pub own: Vec<String>,
    /// What was ticked or unticked in each.
    ticks: BTreeMap<String, BTreeMap<String, bool>>,
}

impl Default for Sets {
    fn default() -> Sets {
        Sets { now: ALL.into(), own: Vec::new(), ticks: BTreeMap::new() }
    }
}

impl Sets {
    pub fn read(book: &Book) -> Sets {
        let mut s: Sets = book.meta.get(KEY).and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        if !s.all(book).contains(&s.now) {
            s.now = ALL.into();
        }
        s
    }

    pub fn write(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Every set, in the menu's order. With one account, a set for it
    /// would be the same as the first.
    pub fn all(&self, book: &Book) -> Vec<String> {
        let accounts = book.accounts.iter().filter(|_| book.accounts.len() > 1).map(|a| format!("account:{}", a.account.address));
        std::iter::once(ALL.to_owned()).chain(accounts).chain(self.own.iter().map(|n| format!("set:{n}"))).collect()
    }

    pub fn shows(&self, c: &Calendar) -> bool {
        self.in_set(&self.now, c)
    }

    fn in_set(&self, set: &str, c: &Calendar) -> bool {
        self.ticks.get(set).and_then(|t| t.get(&c.id.key())).copied().unwrap_or_else(|| match set.split_once(':') {
            // (A set of one's own has what was put in it.)
            Some(("set", _)) => false,
            Some((_, address)) => c.ticked && &*c.id.account == address,
            None => c.ticked,
        })
    }

    pub fn tick(&mut self, id: &CalId, on: bool) {
        self.ticks.entry(self.now.clone()).or_default().insert(id.key(), on);
    }

    /// Only these are shown, in the set in use.
    pub fn only(&mut self, book: &Book, ids: &[CalId]) {
        let ticks = book.calendars().map(|c| (c.id.key(), ids.contains(&c.id))).collect();
        self.ticks.insert(self.now.clone(), ticks);
    }

    /// A new set with what is shown now, and it is used at once. False: the
    /// name is empty or taken.
    pub fn add(&mut self, book: &Book, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || self.own.iter().any(|n| n.to_lowercase() == name.to_lowercase()) {
            return false;
        }
        let ticks = book.calendars().filter(|c| self.shows(c)).map(|c| (c.id.key(), true)).collect();
        self.own.push(name.to_owned());
        self.now = format!("set:{name}");
        self.ticks.insert(self.now.clone(), ticks);
        true
    }

    /// Removes the set in use, when it is one of the person's own.
    pub fn remove(&mut self) -> bool {
        let Some(name) = self.now.strip_prefix("set:").map(str::to_owned) else { return false };
        self.own.retain(|n| *n != name);
        self.ticks.remove(&self.now);
        self.now = ALL.into();
        true
    }
}
