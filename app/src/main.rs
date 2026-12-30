//! Datebook: a calendar on top of Google Calendar, for Olo. See
//! `docs/DESIGN.md`.

mod acts;
mod asks;
mod card;
mod cli;
mod drag;
mod draw;
mod fields;
mod files;
mod filled;
mod forms;
mod hub;
mod keys;
mod marks;
mod month;
mod motion;
mod opens;
mod others;
mod plan;
mod quick;
mod rooms;
mod service;
mod shows;
mod side;
mod sizes;
mod strip;
mod tasks;
mod update;
mod view;
mod week;
mod welcome;
mod win;
#[macro_use]
mod words;
mod year;

use std::{cell::RefCell, process::ExitCode, rc::Rc};

use olo_kit::{
    WindowHandle,
    instance::{self, Launch},
};

use win::{Main, Msg};

pub use datebook_core::account::APP_ID;

/// The release this is, "2026.12.23-1", or the Olo release it was built
/// for from source, "2026.12.23-dev".
pub fn version() -> String {
    let of = |tag: &str| tag.trim_start_matches('v').to_owned();
    match (update::release(), option_env!("DATEBOOK_OLO_TAG")) {
        (Some(release), _) => of(&release),
        (None, tag) => format!("{}-dev", of(tag.unwrap_or(env!("CARGO_PKG_VERSION")))),
    }
}

/// What a launch asks of the window.
fn command(args: &[String]) -> Option<String> {
    let after = |name: &str| args.iter().position(|a| a == name).and_then(|at| args.get(at + 1));
    let what = after("--show")?;
    // (From a notification: another room for this one.)
    Some(after("--another-room").map_or_else(|| format!("show:{what}"), |room| format!("room-for:{room}/{what}")))
}

/// `--new`: New Event alone, with this in it.
fn new(args: &[String]) -> Option<quick::Saved> {
    quick::Saved::asked(args)?.ok().map(|s| s.0)
}

fn main() -> ExitCode {
    olo_crash::install();
    // (A file can have any name.)
    let mut args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let service = args.first().is_some_and(|a| a == "--service");
    // (A one-job command says what went wrong itself.)
    let quiet = if service || args.is_empty() { "info" } else { "error" };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(quiet));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).try_init();
    let first = args.first().map(String::as_str);
    match first {
        Some("--help" | "-h") => {
            print!("{}", cli::HELP);
            return ExitCode::SUCCESS;
        }
        Some("--version") => {
            println!("datebook {}", version());
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    if let Err(e) = datebook_core::account::check() {
        eprintln!("datebook: {e}");
        return ExitCode::FAILURE;
    }
    if let Some(code) = olo_app_update::command(update::app(), &args, || None) {
        return code;
    }
    match first {
        Some("--print") => return cli::print(args.get(1).map(String::as_str), args.get(2).map(String::as_str)),
        Some("--add") if args.len() == 2 => return cli::add(&args[1]),
        Some("--answer") => return cli::answer(&args[1..]),
        Some("--free") if args.len() > 1 => return cli::free(&args[1], &args[2..]),
        Some("--sync") => return cli::sync(),
        Some("--service") => return service::run(),
        Some("--show") if args.len() > 1 => {}
        Some("--new") => match quick::Saved::asked(&args) {
            Some(Err(why)) => {
                eprintln!("datebook: {why}");
                return ExitCode::FAILURE;
            }
            Some(Ok((_, odd))) if !odd.is_empty() => eprintln!("datebook: not an address: {}", odd.join(", ")),
            _ => {}
        },
        None => {}
        Some(_) if files::named(&args).is_some() => {
            let all = files::named(&args).unwrap_or_default();
            if let Some(p) = all.iter().find(|p| !p.exists()) {
                eprintln!("datebook: there is no file {}", p.display());
                return ExitCode::FAILURE;
            }
            // (The program that is open has a folder of its own.)
            args = all.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        }
        Some(_) => {
            eprint!("{}", cli::HELP);
            return ExitCode::FAILURE;
        }
    }
    if instance::forward(APP_ID, &args) {
        return ExitCode::SUCCESS;
    }
    hub::hub().start(Some(win::Settings::shared().tasks));
    olo_kit::run(APP_ID, |app| {
        olo_kit::on_upgrade(|windows| {
            // (What was typed last is on its way to the disk.)
            _ = hub::hub().wait(|_| Ok(()));
            serde_json::to_string(&windows).ok()
        });
        let open = || win::main(win::Saved::default());
        let window: Rc<RefCell<Option<WindowHandle<Main>>>> = Rc::default();
        let main = |w: &Option<WindowHandle<Main>>| w.as_ref().filter(|w| w.is_open()).map(|w| w.messenger());
        hub::hub().begun();
        if let Some(state) = olo_kit::restored_state() {
            let mut was = win::restore(&state);
            let others = [quick::restore(&state, main(&was)), files::restore(&state, main(&was))];
            if !others.contains(&true) && was.is_none() {
                was = Some(open());
            }
            *window.borrow_mut() = was;
        } else if let Some(saved) = new(&args) {
            quick::window(saved, None, false);
        } else if let Some(paths) = files::named(&args) {
            files::open(paths);
        } else {
            let w = open();
            if let Some(c) = command(&args) {
                w.messenger().send(Msg::Command(c));
            }
            *window.borrow_mut() = Some(w);
        }
        // (The window may ask something first.)
        let quits = window.clone();
        olo_kit::on_quit_requested(app, move |_| match main(&quits.borrow()) {
            Some(w) => _ = w.send(Msg::Command("quit".into())),
            None => olo_kit::quit(),
        });
        instance::listen(APP_ID, olo_kit::proxy());
        olo_kit::message_handler(app, move |message, _| {
            let mut window = window.borrow_mut();
            let launch = match message.downcast::<Launch>() {
                Ok(l) => l,
                Err(other) => {
                    let Ok(files) = other.downcast::<files::Ready>() else { return };
                    // (Before the first page was seen no calendar is known.)
                    let show = |window: &mut Option<WindowHandle<Main>>| {
                        if !olo_kit::raise(window.as_ref()) {
                            *window = Some(open());
                        }
                    };
                    match files.next() {
                        _ if !win::Settings::shared().welcomed => show(&mut window),
                        files::Next::Show(key) => {
                            show(&mut window);
                            if let Some(w) = &*window {
                                w.messenger().send(Msg::Command(format!("show:{key}")));
                            }
                        }
                        files::Next::New(saved) => quick::asked(*saved, main(&window)),
                        files::Next::Choose(saved) => files::window(*saved, main(&window)),
                        files::Next::Say(why) => files::say(&why),
                    }
                    return;
                }
            };
            if let Some(paths) = files::named(&launch.args) {
                files::open(paths);
                return;
            }
            if let Some(saved) = new(&launch.args) {
                quick::asked(saved, main(&window));
                return;
            }
            if !olo_kit::raise(window.as_ref()) {
                *window = Some(open());
            }
            if let (Some(c), Some(w)) = (command(&launch.args), &*window) {
                w.messenger().send(Msg::Command(c));
            }
        });
    });
    hub::hub().finish();
    ExitCode::SUCCESS
}
