//! The stand-in Google as a program, for pictures and for trying things
//! by hand:
//!
//!     standin ACCOUNTS PORT FOLDER
//!
//! ACCOUNTS names one of its sets of accounts (`ordinary`, `one`, `empty`,
//! `off`, `readers`, `full`, `none`). FOLDER gets the list of accounts and
//! the stand-in's own sign-ins, as Olo would have them, and FOLDER/github is
//! a stand-in GitHub's (the crate `olo-app-update` says how it works). It
//! prints the variables a program needs to use them, as JSON.

use std::path::Path;

use datebook_core::standin::Standin;
use olo_app_update::standin::Github;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [accounts, port, folder] = args.as_slice() else {
        eprintln!("usage: standin ACCOUNTS PORT FOLDER");
        std::process::exit(2);
    };
    let server = Standin::at(accounts, port.parse().unwrap_or(0));
    let set = server.sign_in(folder.as_ref()).unwrap_or_else(|e| panic!("writing {folder}: {e}"));
    let github = Github::serve(&Path::new(folder).join("github"), 0).unwrap_or_else(|e| panic!("serving {folder}/github: {e}"));
    let set = set.into_iter().chain([("DATEBOOK_UPDATES_FROM", github.url())]);
    let set: serde_json::Map<String, serde_json::Value> = set.map(|(k, v)| (k.to_owned(), v.into())).collect();
    println!("{}", serde_json::Value::Object(set));
    loop {
        std::thread::park();
    }
}
