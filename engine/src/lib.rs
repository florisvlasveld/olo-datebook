//! Datebook's engine. No window and none of Olo's kit in here: what
//! Google's objects are, the copy of them on this computer, how that is
//! kept in step, and what happens on which day. `docs/DESIGN.md` says why
//! each part is as it is.

pub mod account;
pub mod book;
pub mod busy;
pub mod change;
pub mod clock;
pub mod colleagues;
pub mod dav;
pub mod days;
pub mod files;
pub mod find;
mod google;
mod ics;
pub mod invited;
pub mod layout;
mod many;
pub mod model;
mod near;
pub mod net;
pub mod notes;
pub mod people;
pub mod queue;
pub mod remind;
pub mod rooms;
mod send;
pub mod server;
pub mod sets;
mod shape;
pub mod standin;
pub mod status;
pub mod store;
pub mod sync;
pub mod tasks;
pub mod templates;
mod texts;
pub mod typed;
pub mod video;
pub mod when;
pub mod whole;
mod zones;

pub use book::Book;
pub use model::{CalId, Calendar, Event, Id};
pub use store::Store;
