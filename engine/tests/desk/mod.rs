//! A copy in a folder of its own, next to a stand-in Google.

#![allow(dead_code)]

use std::sync::Arc;

use datebook_core::{
    Book, Store,
    account::Account,
    clock,
    net::{Api, Token},
    standin::Standin,
    sync::{self, Failure, Report},
};

pub struct Desk {
    pub google: Arc<Standin>,
    pub store: Store,
    pub folder: tempfile::TempDir,
}

pub fn desk(accounts: &str) -> Desk {
    let folder = tempfile::tempdir_in("/var/tmp").unwrap();
    Desk { google: Arc::new(Standin::start(accounts)), store: Store::open(&folder.path().join("datebook")).unwrap(), folder }
}

impl Desk {
    pub fn api(&self, address: &str) -> Api {
        let (google, who) = (self.google.clone(), address.to_owned());
        let held = olo_sync::Mutex::new(google.token(&who));
        Api::at(
            &self.google.url(),
            address,
            Box::new(move |fresh| {
                let mut held = held.lock().unwrap();
                if fresh {
                    *held = google.token(&who);
                }
                Ok(Token::new(&held))
            }),
        )
    }

    pub fn at(&self, address: &str, now: i64) -> Result<Report, Failure> {
        sync::round(&self.store, &self.api(address), now, false, &|| false)
    }

    pub fn round(&self, address: &str) -> Result<Report, Failure> {
        self.at(address, clock::seconds())
    }

    pub fn book(&self) -> Book {
        let connected = self.google.addresses().into_iter().map(|address| Account { address, allowed: true, ticked: false }).collect();
        let mut b = Book::default();
        b.refresh(&self.store, connected).unwrap();
        b
    }
}
