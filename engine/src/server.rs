//! What a round asks of whoever keeps an account's calendars, whichever
//! kind that is. The rounds, the lock, waiting after an error, the queue
//! and the question about a clash are above this, and the same for all.

use std::collections::HashMap;

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::{
    change::Day,
    model::{CalId, text},
    net::{Fault, Mode, Write},
    people::{Own, Person, Span},
    store::Store,
    sync::Failure,
};

/// What is at one address of such a server.
pub use crate::texts::Text;

/// What a round has while it asks.
pub struct Ask<'a> {
    pub store: &'a Store,
    /// In seconds.
    pub now: i64,
    /// Asked before each request.
    pub stop: &'a dyn Fn() -> bool,
}

impl Ask<'_> {
    /// Whether the round still goes on.
    pub fn goes_on(&self) -> Result<(), Fault> {
        if (self.stop)() { Err(Fault::Stopped) } else { Ok(()) }
    }
}

/// Whether a server mails the guests of an event by itself, when that is
/// saved there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mails {
    Itself,
    Never,
    /// It didn't say.
    #[default]
    Unknown,
}

/// What it is called in the copy, with the account's key behind it.
pub const MAILS: &str = "mails ";

impl Mails {
    pub fn word(self) -> &'static str {
        match self {
            Mails::Itself => "itself",
            Mails::Never => "never",
            Mails::Unknown => "",
        }
    }

    pub fn read(s: Option<&str>) -> Mails {
        [Mails::Itself, Mails::Never].into_iter().find(|m| Some(m.word()) == s).unwrap_or_default()
    }
}

/// An account's calendars, each as Google's list has them.
#[derive(Debug, Default)]
pub struct Listed {
    pub items: Vec<Value>,
    /// What the next question begins with, where one can be asked for what
    /// changed.
    pub token: Option<String>,
    /// These are all there are, and not only what changed.
    pub whole: bool,
    /// For a calendar whose server says so at once: the tokens that go with
    /// what is in it now. While ours is one of them, nothing changed there.
    pub signs: HashMap<String, Vec<String>>,
    /// What a server does by itself. None: with this one each change says it.
    pub mails: Option<Mails>,
}

/// Some of a calendar's events, which are stored together.
#[derive(Debug, Default)]
pub struct Part {
    pub events: Vec<Value>,
    /// With the last part: what the next question begins with.
    pub token: Option<String>,
    /// Events of a server that has each as a text, with its changed days.
    pub texts: Vec<Text>,
    /// The addresses of texts that are still as they were.
    pub same: Vec<String>,
    /// And of those that the server names as removed.
    pub gone: Vec<String>,
    /// Days that a change of ours took out of a text, each with what it said
    /// there. Undo puts them back.
    pub taken: Vec<(String, String)>,
}

/// An event as a server has it, read on the way to changing it.
#[derive(Debug, Clone)]
pub struct Seen {
    pub event: Value,
    /// Where it is a text, that is what will change.
    pub text: Option<Text>,
}

impl Seen {
    pub fn part(self) -> Part {
        match self.text {
            Some(t) => Part { texts: vec![t], ..Part::default() },
            None => Part { events: vec![self.event], ..Part::default() },
        }
    }
}

impl Part {
    /// The event with this ID.
    pub fn the(self, id: &str) -> Option<Value> {
        self.events.into_iter().chain(self.texts.into_iter().flat_map(|t| t.events.unwrap_or_default())).find(|e| text(e, "id") == id)
    }

    /// How many events it brings or takes away.
    pub fn news(&self) -> usize {
        self.events.len() + self.texts.len() + self.gone.len()
    }
}

/// Where the parts of an answer go.
pub type Keep<'a> = &'a mut dyn FnMut(Part) -> Result<(), Failure>;

pub trait Server: Send + Sync {
    /// The account that is signed in, by its key in the copy.
    fn account(&self) -> &str;

    /// What a person calls whoever keeps it.
    fn name(&self) -> &str;

    /// Something that changes when the person did something about the
    /// account. While it doesn't, a refused password isn't tried again. A
    /// server can lock an account after some wrong tries. Empty: trying again
    /// does no harm.
    fn mark(&self) -> String {
        String::new()
    }

    /// Its calendars: all, or what changed since `token`. `Expired`: that
    /// is too long ago.
    fn list(&self, ask: &Ask, token: Option<&str>) -> Result<Listed, Failure>;

    /// One of them by itself. `Unknown`: it isn't there.
    fn calendar(&self, ask: &Ask, id: &CalId) -> Result<Value, Failure>;

    /// The account's own settings, such as the first day of the week. None:
    /// this kind of server has none.
    fn settings(&self, ask: &Ask) -> Result<Option<Map<String, Value>>, Failure>;

    /// The events of a calendar that touch the time between.
    fn between(&self, ask: &Ask, id: &CalId, from: Timestamp, to: Timestamp) -> Result<Part, Failure>;

    /// Whether a token leads to what changed since. Without that everything
    /// is compared, and what isn't among it was left out.
    fn follows(&self, _token: &str) -> bool {
        true
    }

    /// The events of a calendar: all, or what changed since `token`.
    /// `Expired`: that is too long ago.
    fn changes(&self, ask: &Ask, id: &CalId, token: Option<&str>, keep: Keep) -> Result<(), Failure>;

    /// One event as it is now. `Unknown` or `Expired`: it isn't there.
    fn event(&self, ask: &Ask, id: &CalId, event: &str) -> Result<Part, Failure>;

    /// Its answer that it doesn't have an event means that this was removed.
    /// (Google says of a removed one that it was cancelled.)
    fn says_gone(&self) -> bool {
        false
    }

    /// One event as it is now, for a change of it. None: it isn't there.
    /// `day`: it is this day of a series, and is there for as long as the
    /// series has that. One that was left out is there as cancelled.
    fn seen(&self, ask: &Ask, id: &CalId, event: &str, day: Option<&Day>) -> Result<Option<Seen>, Failure>;

    /// Sends a change, if the guards let it, and answers with what the
    /// server has then. (Nothing: it didn't say.)
    fn write(&self, ask: &Ask, mode: &Mode, w: &Write) -> Result<Part, Failure>;

    /// When these people are busy, each by itself, with None for whom it
    /// doesn't let be seen. None for all: it can't be asked such a thing.
    fn busy(&self, who: &[&str], within: Span) -> Result<Option<Vec<Option<Vec<Span>>>>, Fault>;

    /// What someone has at those times, and the hours they work, where they
    /// share that.
    fn closer(&self, p: &mut Person, times: &[Span], within: Span, own: Option<&Own>);
}
