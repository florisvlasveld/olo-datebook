//! The colleagues whose time shows beside the person's own. The list is
//! Datebook's alone: nothing of it is at Google.

use serde::{Deserialize, Serialize};

use crate::book::Book;

/// Where the list is in the store.
pub const KEY: &str = "colleagues";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Colleague {
    pub address: String,
    /// Empty: only the address is known.
    pub name: String,
    pub on: bool,
}

impl Colleague {
    pub fn called(&self) -> &str {
        if self.name.is_empty() { &self.address } else { &self.name }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Colleagues(Vec<Colleague>);

impl Colleagues {
    pub fn read(book: &Book) -> Colleagues {
        book.meta.get(KEY).and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
    }

    pub fn write(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn all(&self) -> &[Colleague] {
        &self.0
    }

    /// Those that are ticked.
    pub fn shown(&self) -> impl Iterator<Item = &Colleague> {
        self.0.iter().filter(|c| c.on)
    }

    pub fn has(&self, address: &str) -> bool {
        self.0.iter().any(|c| c.address.eq_ignore_ascii_case(address))
    }

    /// Someone new, who shows at once. One that is there already shows
    /// again, with the name that is known now.
    pub fn add(&mut self, address: &str, name: &str) {
        if let Some(c) = self.0.iter_mut().find(|c| c.address.eq_ignore_ascii_case(address)) {
            c.on = true;
            if !name.is_empty() {
                c.name = name.to_owned();
            }
            return;
        }
        self.0.push(Colleague { address: address.to_lowercase(), name: name.to_owned(), on: true });
    }

    /// Ticks or unticks someone. False: nobody has this address.
    pub fn turn(&mut self, address: &str) -> bool {
        let of = self.0.iter_mut().find(|c| c.address.eq_ignore_ascii_case(address));
        of.map(|c| c.on = !c.on).is_some()
    }

    pub fn remove(&mut self, address: &str) -> bool {
        let n = self.0.len();
        self.0.retain(|c| !c.address.eq_ignore_ascii_case(address));
        self.0.len() < n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn someone_is_in_the_list_once() {
        let mut l = Colleagues::default();
        l.add("Mona@Harbour.example", "");
        assert!(l.turn("mona@harbour.example") && l.shown().next().is_none());
        l.add("mona@harbour.example", "Mona Visser");
        assert_eq!(l.all(), [Colleague { address: "mona@harbour.example".into(), name: "Mona Visser".into(), on: true }]);
        assert_eq!(serde_json::from_str::<Colleagues>(&l.write()).unwrap(), l);
        assert!(l.remove("MONA@harbour.example") && !l.remove("mona@harbour.example") && !l.turn("mona@harbour.example"));
    }
}
