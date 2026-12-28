//! A copy in a folder of its own, next to a stand-in Google or CalDAV
//! server.

#![allow(dead_code)]

use std::{path::Path, sync::Arc};

use datebook_core::{
    Book, Store,
    account::Account,
    clock,
    dav::{Dav, Login, Password},
    net::{Api, Token},
    standin::{self, Standin},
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

/// A copy next to a stand-in for CalDAV servers.
pub struct Away {
    pub server: standin::dav::Dav,
    pub store: Store,
    pub folder: tempfile::TempDir,
    /// What Olo has as each account's password, and how often it wrote that.
    pub password: Arc<olo_sync::Mutex<(String, u32)>>,
}

pub fn away(accounts: &str) -> Away {
    let folder = tempfile::tempdir_in("/var/tmp").unwrap();
    let password = Arc::new(olo_sync::Mutex::new((standin::dav::PASSWORD.to_owned(), 1)));
    Away { server: standin::dav::Dav::start(accounts), store: Store::open(&folder.path().join("datebook")).unwrap(), folder, password }
}

impl Away {
    pub fn dav(&self, key: &str) -> Dav {
        self.dav_at(key, &self.server.url())
    }

    pub fn dav_at(&self, key: &str, start: &str) -> Dav {
        let (said, mark) = (self.password.clone(), self.password.clone());
        Dav::new(Login {
            key: key.to_owned(),
            name: datebook_core::account::keeper_name(key).to_owned(),
            start: start.to_owned(),
            user: datebook_core::account::login(key).to_owned(),
            password: Box::new(move || Some(Password::new(&said.lock().unwrap().0))),
            mark: Box::new(move || mark.lock().unwrap().1.to_string()),
        })
    }

    pub fn with(&self, server: &Dav, thorough: bool) -> Result<Report, Failure> {
        sync::round(&self.store, server, clock::seconds(), thorough, &|| false)
    }

    pub fn round(&self, key: &str) -> Result<Report, Failure> {
        self.with(&self.dav(key), false)
    }

    pub fn book(&self) -> Book {
        let connected = [standin::dav::FASTMAIL_KEY, standin::dav::CLOUD_KEY].map(|k| Account { address: k.into(), allowed: true, ticked: true }).into();
        let mut b = Book::default();
        b.refresh(&self.store, connected).unwrap();
        b
    }
}

/// Every byte of what Datebook keeps on the disk.
pub fn all_of(folder: &Path) -> Vec<u8> {
    let mut all = Vec::new();
    for f in std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()) {
        all.extend(if f.is_dir() { all_of(&f) } else { std::fs::read(&f).unwrap() });
    }
    all
}
