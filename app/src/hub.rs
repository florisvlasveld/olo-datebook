//! What this program's windows share: the copy in memory, one thread that
//! reads and writes it, and one for each account that talks with Google.
//!
//! Every change of the copy, by this program or another, reaches the
//! windows as [`Told::Book`]. An account that fails has a thread and a
//! waiting time of its own, so it never holds up another.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use datebook_core::{
    Book, CalId, Store,
    account::{self, Account},
    change::{Act, DELETE_WAIT, No},
    clock,
    net::{Fault, Mode},
    queue::Done,
    store::Trouble,
    sync::{self, Failure},
    tasks,
    whole::{self, Turn},
};
use jiff::civil::Date;
use olo_sync::{Condvar, Mutex};

use crate::{tasks::Beside, words::w};

/// With a window in front.
const IN_FRONT: Duration = Duration::from_secs(60);
/// A window that comes forward asks Google unless it was asked just now.
const FRESH: Duration = Duration::from_secs(10);
/// Another program of ours has the sync: look again.
const BUSY: Duration = Duration::from_secs(3);
/// A change goes to Google this long after it was made, so that a few in
/// a row go together. The service leaves it to a window for a while.
const SEND: Duration = Duration::from_millis(1000);
const SEND_FOR_OTHERS: Duration = Duration::from_secs(6);

/// How long a window waits for its events before it opens without them.
const BEGIN: Duration = Duration::from_millis(250);

#[derive(Clone)]
pub enum Told {
    Book(Arc<Book>),
    /// A round began or ended, or the network changed.
    Sync,
    /// A window saved the settings.
    Settings,
    /// Tickbox's tasks.
    Tasks(Arc<Beside>),
}

type Ears = Vec<(u64, Arc<dyn Fn(Told) + Send + Sync>)>;
type Job = Box<dyn FnOnce(&mut Desk) + Send>;

/// One account's talk with its server.
#[derive(Debug, Default, Clone)]
struct Talk {
    running: bool,
    due: Option<Instant>,
    last: Option<Instant>,
    /// How often in a row it couldn't be reached, and when it is tried
    /// again.
    tries: u32,
    again: Option<Instant>,
    /// The next change that waits can go.
    send: Option<Instant>,
    /// A room was asked, and has its answer in a moment: when to look.
    rooms: Vec<Instant>,
    /// The server won't have this account before the person did something.
    stuck: bool,
    /// Someone asked for it: also calendars that were refused before.
    thorough: bool,
    /// Its account left Olo: the thread ends.
    gone: bool,
}

/// A change that goes to Google within so many seconds is waited for by a
/// program that ends. (A deletion can be taken back for ten.)
pub const SOON: i64 = 15;

/// So long after a room was asked the account is read again, in seconds. Most
/// answer within six.
const ANSWERS: [u64; 2] = [5, 20];

struct Shared {
    book: Arc<Book>,
    loaded: bool,
    /// What a window needs first was looked for.
    begun: bool,
    tasks: Arc<Beside>,
    trouble: Option<Trouble>,
    talks: HashMap<String, Talk>,
    ears: Ears,
    front: usize,
}

pub struct Hub {
    shared: Mutex<Shared>,
    bell: Condvar,
    jobs: Mutex<mpsc::Sender<Job>>,
    next_ear: AtomicU64,
    /// No thread talks with a server: a one-job command.
    quiet: AtomicBool,
    /// A window sends first.
    behind: AtomicBool,
}

/// What the store's thread has.
struct Desk {
    store: Option<Store>,
    book: Book,
    watch: Option<olo_kit::watch::Watch>,
    tasks: Tasks,
    /// The day on which the blocks of whole calendars were right, if nothing
    /// changed since.
    right: Option<Date>,
}

/// What the store's thread knows of Tickbox's copy.
#[derive(Default)]
struct Tasks {
    on: bool,
    now: Arc<Beside>,
    folder: Option<PathBuf>,
    watch: Option<olo_kit::watch::Watch>,
}

/// While it lives, its window hears what changes.
pub struct Ear(u64);

impl Drop for Ear {
    fn drop(&mut self) {
        let gone = {
            let mut s = hub().shared.lock().unwrap();
            let at = s.ears.iter().position(|e| e.0 == self.0);
            at.map(|i| s.ears.remove(i))
        };
        drop(gone);
    }
}

/// For a test or a picture of what shows before the copy is read: waits
/// for as long as there is a file of this name in the folder that
/// `DATEBOOK_HOLD` names.
fn held(what: &str) {
    let Some(folder) = std::env::var_os("DATEBOOK_HOLD") else { return };
    while Path::new(&folder).join(what).exists() {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// This program's one hub, started the first time it is asked for.
pub fn hub() -> &'static Hub {
    static HUB: OnceLock<Hub> = OnceLock::new();
    HUB.get_or_init(|| {
        let (jobs, inbox) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("datebook-store".into())
            .spawn(move || {
                let mut desk = Desk { store: None, book: Book::default(), watch: None, tasks: Tasks::default(), right: None };
                while let Ok(job) = inbox.recv() {
                    job(&mut desk);
                }
            })
            .expect("a thread for the store");
        Hub {
            shared: Mutex::new(Shared { book: Arc::default(), loaded: false, begun: false, tasks: Arc::default(), trouble: None, talks: HashMap::new(), ears: Vec::new(), front: 0 }),
            bell: Condvar::new(),
            jobs: Mutex::new(jobs),
            next_ear: AtomicU64::new(1),
            quiet: AtomicBool::new(false),
            behind: AtomicBool::new(false),
        }
    })
}

impl Hub {
    /// Reads the copy and the accounts, watches both, and starts the sync.
    /// `tasks`: someone waits for a window, with or without Tickbox's
    /// tasks. What is near is read before the rest then.
    pub fn start(&'static self, tasks: Option<bool>) {
        olo_net::watch();
        olo_net::on_change(|| {
            if olo_net::online() {
                hub().ask(|t| t.again.is_some() || t.last.is_none());
            }
            hub().tell(Told::Sync);
        });
        self.open(tasks);
        // (Olo's lists of accounts, which Preferences writes. A new sign-in is
        // tried at once.)
        std::mem::forget(olo_kit::watch::watch(account::listed(), move |_| {
            hub().refresh();
            hub().ask(|t| t.stuck);
        }));
    }

    /// Without a sync of its own.
    pub fn start_quietly(&'static self) {
        self.quiet.store(true, Ordering::Relaxed);
        self.open(None);
    }

    /// For the service: a window that is open sends its own changes.
    pub fn stay_behind(&self) {
        self.behind.store(true, Ordering::Relaxed);
    }

    fn open(&'static self, tasks: Option<bool>) {
        if let Some(tasks) = tasks {
            self.job(move |desk| {
                held("near");
                let first = Store::open(&account::data()).and_then(|store| {
                    let book = Book::near(&store, account::all())?;
                    desk.store = Some(store);
                    Ok(book)
                });
                // (What is wrong is said once all of it was tried.)
                if let Ok(Some(book)) = first {
                    let book = Arc::new(book);
                    {
                        let mut s = self.shared.lock().unwrap();
                        (s.loaded, s.book) = (true, book.clone());
                    }
                    self.tell(Told::Book(book));
                }
            });
            self.tasks(tasks);
            self.job(move |_| {
                self.shared.lock().unwrap().begun = true;
                self.bell.notify_all();
            });
        }
        self.job(move |desk| {
            held("all");
            let there = desk.store.take().map_or_else(|| Store::open(&account::data()), Ok);
            let opened = there.and_then(|store| {
                desk.watch = olo_kit::watch::watch([store.marker()], move |_| hub().refresh());
                desk.book = Book::open(&store)?;
                desk.store = Some(store);
                Ok(())
            });
            {
                let mut s = self.shared.lock().unwrap();
                s.loaded = true;
                s.trouble = opened.err();
            }
            self.publish(desk);
            self.keep(desk);
        });
    }

    /// Keeps what is near together for the next window that opens, unless
    /// that was done lately.
    fn keep(&self, desk: &Desk) {
        if !self.quiet.load(Ordering::Relaxed)
            && let Some(Err(e)) = desk.store.as_ref().map(|s| s.keep_near(&desk.book, crate::win::needs()))
        {
            tracing::warn!("keeping what is near together: {e}");
        }
    }

    /// Waits until a window that opens has something to show, but not for
    /// long: it would rather be there empty than late.
    pub fn begun(&self) {
        let until = Instant::now() + BEGIN;
        let mut s = self.shared.lock().unwrap();
        while !s.begun {
            let Some(left) = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return };
            s = self.bell.wait_timeout(s, left).unwrap().0;
        }
    }

    fn job(&self, f: impl FnOnce(&mut Desk) + Send + 'static) {
        let _ = self.jobs.lock().unwrap().send(Box::new(f));
    }

    /// Does something with the store on its thread, and shows what
    /// changed.
    pub fn with<T: Send + 'static>(&'static self, f: impl FnOnce(&Store) -> Result<T, Trouble> + Send + 'static, then: impl FnOnce(Result<T, Trouble>) + Send + 'static) {
        self.job(move |desk| {
            let done = match &desk.store {
                Some(s) => f(s),
                None => Err(self.trouble().unwrap_or(Trouble::DiskFull)),
            };
            if let Err(e) = &done {
                tracing::warn!("the copy: {e}");
            }
            self.read(desk);
            then(done);
        });
    }

    /// The same, for what nobody waits for.
    pub fn write(&'static self, f: impl FnOnce(&Store) -> Result<(), Trouble> + Send + 'static) {
        self.with(f, |_| {});
    }

    /// The same, waited for: for a program without a window.
    pub fn wait<T: Send + 'static>(&'static self, f: impl FnOnce(&Store) -> Result<T, Trouble> + Send + 'static) -> Result<T, Trouble> {
        let (to, from) = mpsc::channel();
        self.with(f, move |r| _ = to.send(r));
        from.recv().unwrap_or(Err(Trouble::DiskFull))
    }

    /// The last thing a program does. What was done just before its last
    /// window closed is on the disk, and still goes out when no
    /// service is there to send it.
    pub fn finish(&'static self) {
        let soon = clock::seconds() + SOON;
        let waits = self.wait(move |s| {
            for a in account::all().iter().filter(|a| a.allowed) {
                if s.next_due(&a.address)?.is_some_and(|t| t <= soon) {
                    return Ok(true);
                }
            }
            Ok(false)
        });
        if waits.unwrap_or(false) && olo_net::online() && !crate::service::running() {
            crate::service::start(&["--sync"], None);
        }
    }

    /// Puts what a person did in the queue. `then` hears of it before any
    /// window has the copy with it: what can be undone, or nothing when
    /// nothing changed.
    pub fn act(&'static self, f: impl FnOnce(&Store) -> Result<Act, No> + Send + 'static, then: impl FnOnce(Result<Option<Done>, No>) + Send + 'static) {
        self.change(
            move |s| {
                let act = f(s)?;
                let mode = Mode::of(s)?;
                if !act.iter().all(|c| mode.allows(c)) {
                    return Err(No::Off);
                }
                Ok(if act.is_empty() { None } else { Some(s.put(&act)?) })
            },
            then,
        );
    }

    /// Takes a step back. What `then` gets does it again.
    pub fn undo(&'static self, done: Done, then: impl FnOnce(Result<Option<Done>, No>) + Send + 'static) {
        let turns = done.turn.is_some();
        self.change(
            move |s| {
                let mode = Mode::of(s)?;
                if !done.act.iter().all(|c| mode.allows(c)) {
                    return Err(No::Off);
                }
                Ok(Some(s.take_back(&done)?))
            },
            then,
        );
        if turns {
            self.job(|desk| hub().blocks(desk));
        }
    }

    /// A whole calendar shows as busy in another from now on, or no longer.
    pub fn turn(&'static self, turn: Turn, then: impl FnOnce(Result<Option<Done>, No>) + Send + 'static) {
        self.change(move |s| if Mode::of(s)?.takes(&turn.into) { Ok(Some(whole::turn(s, &turn)?)) } else { Err(No::Off) }, then);
        self.job(|desk| hub().blocks(desk));
    }

    /// The person agrees to more changes of blocks than go by themselves.
    pub fn go_on(&'static self, from: CalId, into: CalId) {
        self.write(move |s| whole::go_on(s, &from, &into));
        self.job(|desk| hub().blocks(desk));
    }

    /// Brings the blocks of whole calendars up to date, when something
    /// changed since they were.
    fn blocks(&'static self, desk: &mut Desk) {
        if self.quiet.load(Ordering::Relaxed) {
            return;
        }
        // (Each time it lets go of something it has to look again.)
        for _ in 0..8 {
            let now = clock::now();
            let Some(store) = desk.store.as_ref().filter(|_| desk.right != Some(now.date())) else { return };
            match whole::run(store, &desk.book, &w("Busy"), &now) {
                Ok(ran) => {
                    desk.right = (!ran.did && !ran.more && !ran.later).then(|| now.date());
                    if !ran.did && !ran.more {
                        return;
                    }
                    self.read(desk);
                    if !ran.more {
                        return;
                    }
                }
                Err(e) => return tracing::warn!("the blocks of whole calendars: {e}"),
            }
        }
    }

    /// Does a step again that was taken back.
    pub fn redo(&'static self, done: Done, then: impl FnOnce(Result<Option<Done>, No>) + Send + 'static) {
        if let Some(t) = done.turn {
            return self.turn(t, then);
        }
        let mut act = done.act;
        // (A deletion can be taken back for as long as the first time.)
        for c in act.iter_mut().filter(|c| c.after > 0) {
            c.after = clock::seconds() + DELETE_WAIT;
        }
        self.act(move |_| Ok(act), then);
    }

    fn change(&'static self, f: impl FnOnce(&Store) -> Result<Option<Done>, No> + Send + 'static, then: impl FnOnce(Result<Option<Done>, No>) + Send + 'static) {
        self.job(move |desk| {
            let done = match &desk.store {
                Some(s) => f(s),
                None => Err(No::Store(self.trouble().unwrap_or(Trouble::DiskFull))),
            };
            if let Err(No::Store(e)) = &done {
                tracing::warn!("a change: {e}");
            }
            then(done);
            self.read(desk);
        });
    }

    fn publish(&'static self, desk: &Desk) {
        let book = Arc::new(desk.book.clone());
        self.shared.lock().unwrap().book = book.clone();
        self.staff(&book);
        self.tell(Told::Book(book));
    }

    fn read(&'static self, desk: &mut Desk) {
        let Some(store) = &desk.store else { return };
        let (was, accounts, meta) = (desk.book.read_to(), desk.book.accounts.clone(), desk.book.meta.clone());
        match desk.book.refresh(store, account::all()) {
            Ok(()) if desk.book.read_to() == was && desk.book.accounts == accounts && desk.book.meta == meta => {}
            Ok(()) => {
                desk.right = None;
                self.publish(desk);
            }
            Err(e) => tracing::warn!("reading the copy: {e}"),
        }
    }

    /// Reads Tickbox's tasks from now on, or only whether it is here. It
    /// is watched while they are wanted.
    pub fn tasks(&'static self, on: bool) {
        self.job(move |desk| {
            desk.tasks.on = on;
            if !on {
                (desk.tasks.watch, desk.tasks.folder) = (None, None);
            }
            self.read_tasks(&mut desk.tasks);
        });
    }

    fn read_tasks(&'static self, t: &mut Tasks) {
        let data = tasks::data();
        let found = tasks::folder(&data);
        let mut new = Beside { here: found.is_some(), ..Beside::default() };
        if t.on {
            let folder = found.as_ref().map(|f| f.0.clone());
            if t.watch.is_none() || t.folder != folder {
                let files = folder.iter().map(|f| tasks::marker(f)).chain([tasks::listed(&data)]);
                t.watch = olo_kit::watch::watch(files, move |_| hub().job(move |desk| hub().read_tasks(&mut desk.tasks)));
                t.folder = folder;
            }
            if let Some((folder, me)) = found {
                match tasks::read(&folder, &me) {
                    Ok(all) => new.tasks = all,
                    Err(tasks::Trouble::Newer) => new.newer = true,
                    Err(tasks::Trouble::Other(why)) => {
                        // (What was read before stays: it is busy, or gone
                        // for a moment.)
                        tracing::warn!("Tickbox's copy: {why}");
                        new.tasks = t.now.tasks.clone();
                    }
                }
            }
        }
        if *t.now != new {
            t.now = Arc::new(new);
            self.shared.lock().unwrap().tasks = t.now.clone();
            self.tell(Told::Tasks(t.now.clone()));
        }
    }

    pub fn refresh(&'static self) {
        self.job(move |desk| self.read(desk));
    }

    /// A thread for each account that Olo has, and none for the others.
    fn staff(&'static self, book: &Book) {
        if self.quiet.load(Ordering::Relaxed) {
            return;
        }
        let mut new = Vec::new();
        {
            let mut s = self.shared.lock().unwrap();
            let has = |a: &str| book.accounts.iter().any(|x| x.account.address == a && x.account.allowed);
            for (address, t) in &mut s.talks {
                t.gone = !has(address);
            }
            for Account { address, .. } in book.accounts.iter().map(|a| &a.account).filter(|a| a.allowed) {
                if !s.talks.contains_key(address) {
                    s.talks.insert(address.clone(), Talk { due: Some(Instant::now()), ..Talk::default() });
                    new.push(address.clone());
                }
                let first = Instant::now() + if self.behind.load(Ordering::Relaxed) { SEND_FOR_OTHERS } else { SEND };
                let send = book.next_due(address).map(|t| first.max(Instant::now() + Duration::from_secs((t - clock::seconds()).clamp(0, 24 * 3600) as u64)));
                let t = s.talks.get_mut(address).expect("just put there");
                // (Another edit doesn't put the first one off.)
                t.send = send.map(|s| t.send.filter(|was| *was > Instant::now()).map_or(s, |was| was.min(s)));
            }
        }
        self.bell.notify_all();
        for address in new {
            let started = std::thread::Builder::new().name("datebook-sync".into()).spawn(move || self.syncing(&address));
            if let Err(e) = started {
                tracing::warn!("no thread for the sync: {e}");
            }
        }
    }

    /// A round now, for the accounts `which` picks.
    fn ask(&self, which: impl Fn(&Talk) -> bool) {
        {
            let mut s = self.shared.lock().unwrap();
            for t in s.talks.values_mut().filter(|t| which(t)) {
                (t.due, t.tries, t.stuck) = (Some(Instant::now()), 0, false);
            }
        }
        self.bell.notify_all();
    }

    /// The person asked for it.
    pub fn sync_now(&self) {
        for t in self.shared.lock().unwrap().talks.values_mut() {
            t.thorough = true;
        }
        self.ask(|_| true);
    }

    /// The service's regular round. An account that waits goes on waiting.
    pub fn sync_quietly(&self) {
        self.ask(|t| t.again.is_none());
    }

    /// A window came to the front, or left it.
    pub fn front(&self, on: bool) {
        {
            let mut s = self.shared.lock().unwrap();
            s.front = if on { s.front + 1 } else { s.front.saturating_sub(1) };
        }
        if on {
            self.ask(|t| t.again.is_none() && t.last.is_none_or(|l| l.elapsed() > FRESH));
        }
    }

    pub fn book(&self) -> Arc<Book> {
        self.shared.lock().unwrap().book.clone()
    }

    /// Tickbox's tasks, as far as they were asked for.
    pub fn beside(&self) -> Arc<Beside> {
        self.shared.lock().unwrap().tasks.clone()
    }

    /// Whether the copy has been looked for.
    pub fn loaded(&self) -> bool {
        self.shared.lock().unwrap().loaded
    }

    /// Why the copy can't be used.
    pub fn trouble(&self) -> Option<Trouble> {
        self.shared.lock().unwrap().trouble.clone()
    }

    /// Whether a round is running for any account.
    pub fn running(&self) -> bool {
        self.shared.lock().unwrap().talks.values().any(|t| t.running)
    }

    /// When an account that couldn't be reached is tried again.
    pub fn again(&self, address: &str) -> Option<Instant> {
        self.shared.lock().unwrap().talks.get(address)?.again
    }

    /// Calls `f` with what changes from now on, on another thread: a
    /// window sends itself a message.
    #[must_use]
    pub fn listen(&self, f: impl Fn(Told) + Send + Sync + 'static) -> Ear {
        let id = self.next_ear.fetch_add(1, Ordering::Relaxed);
        self.shared.lock().unwrap().ears.push((id, Arc::new(f)));
        Ear(id)
    }

    pub fn settings(&self) {
        self.tell(Told::Settings);
    }

    fn tell(&self, told: Told) {
        let ears: Vec<_> = self.shared.lock().unwrap().ears.iter().map(|e| e.1.clone()).collect();
        for f in ears {
            f(told.clone());
        }
    }

    /// One account's thread: sleeps until a round is due.
    fn syncing(&'static self, address: &str) {
        let mut server = account::connect(address);
        let mut mark = server.mark();
        let mut store: Option<Store> = None;
        loop {
            let thorough = {
                let mut s = self.shared.lock().unwrap();
                loop {
                    let now = Instant::now();
                    let Some(t) = s.talks.get_mut(address) else { return };
                    if t.gone {
                        s.talks.remove(address);
                        return;
                    }
                    // (A change doesn't wake an account that can't be reached:
                    // it goes with the next round.)
                    let may = |_: &Instant| t.again.is_none() && !t.stuck;
                    let (send, rooms) = (t.send.filter(may), t.rooms.first().copied().filter(may));
                    match [t.due, send, rooms].into_iter().flatten().min() {
                        Some(due) if due <= now => {
                            t.rooms.retain(|r| *r > now);
                            (t.due, t.send, t.running) = (None, None, true);
                            break std::mem::take(&mut t.thorough);
                        }
                        Some(due) => s = self.bell.wait_timeout(s, due - now).unwrap().0,
                        None => s = self.bell.wait(s).unwrap(),
                    }
                }
            };
            self.tell(Told::Sync);
            // (The person changed something in Olo's list: its address may be
            // another, though it is called the same.)
            let now = server.mark();
            if now != mark {
                (server, mark) = (account::connect(address), now);
            }
            let gone = || self.shared.lock().unwrap().talks.get(address).is_none_or(|t| t.gone);
            let done = match &store {
                Some(_) => Ok(()),
                None => Store::open(&account::data()).map(|s| store = Some(s)),
            };
            let done = match (done, &store) {
                (Ok(()), Some(store)) => sync::round(store, &*server, clock::seconds(), thorough, &gone),
                (Err(e), _) => Err(Failure::Store(e)),
                (Ok(()), None) => Err(Failure::Busy),
            };
            self.refresh();
            if done.is_ok() {
                self.job(|desk| {
                    hub().blocks(desk);
                    hub().keep(desk);
                });
            }
            {
                let mut s = self.shared.lock().unwrap();
                let next = (s.front > 0).then(|| Instant::now() + IN_FRONT);
                let Some(t) = s.talks.get_mut(address) else { return };
                (t.running, t.last) = (false, Some(Instant::now()));
                let wait = match &done {
                    Ok(_) => None,
                    Err(Failure::Busy) => Some(BUSY),
                    Err(Failure::Net(Fault::Stopped)) => None,
                    Err(Failure::Store(e)) => {
                        tracing::warn!("sync: {e}");
                        Some(Duration::from_secs(60))
                    }
                    Err(Failure::Net(f)) => {
                        tracing::info!("sync: {}", f.by(server.name()));
                        t.tries += 1;
                        match f {
                            Fault::Wait(Some(n)) => Some(Duration::from_secs((*n).clamp(1, 3600) as u64)),
                            // (These need the person: not before a window
                            // comes to the front again.)
                            Fault::SignIn | Fault::ApiOff(_) | Fault::NotAllowed | Fault::NoHttps => None,
                            _ => Some(Duration::from_secs(60 << (t.tries - 1).min(4))),
                        }
                    }
                };
                if let Ok(r) = &done {
                    t.tries = 0;
                    if r.asked {
                        t.rooms = ANSWERS.map(|s| Instant::now() + Duration::from_secs(s)).into();
                    }
                }
                t.stuck = matches!(done, Err(Failure::Net(Fault::SignIn | Fault::ApiOff(_) | Fault::NotAllowed | Fault::NoHttps)));
                let busy = matches!(done, Err(Failure::Busy));
                t.again = wait.filter(|_| !busy).map(|w| Instant::now() + w);
                let after = wait.map(|w| Instant::now() + w).or(next);
                // (Someone may have asked during the round.)
                t.due = match (t.due, after) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
            }
            self.tell(Told::Sync);
        }
    }
}
