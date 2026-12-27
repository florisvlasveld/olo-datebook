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
pub mod days;
pub mod files;
pub mod find;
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
mod send;
pub mod sets;
pub mod standin;
pub mod status;
pub mod store;
pub mod sync;
pub mod tasks;
pub mod templates;
pub mod typed;
pub mod video;
pub mod when;

pub use book::Book;
pub use model::{CalId, Calendar, Event, Id};
pub use store::Store;
