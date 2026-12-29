//! A new version of Datebook itself: what the foot, the menu and an alert
//! say about it. The crate `olo-app-update` looks for it and puts it in,
//! for this app and four others.

use std::{sync::LazyLock, time::Duration};

use datebook_core::clock::seconds;
use olo_app_update::{Answer, App, Fault, Offer, Release, Step, Stop, Updates};
use olo_kit::{
    Cx, LocalWindow, SharedString,
    widgets::{Alert, open_alert},
};

use crate::{
    APP_ID, say, service,
    view::Foot,
    win::{self, Main, Msg},
    words::w,
};

/// What this was built as. With a stand-in for Google it is a test, and says
/// so itself in a file beside the program: nothing then asks the real GitHub.
pub fn release() -> Option<String> {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if set("OLO_GOOGLE_API") {
        let said = std::fs::read_to_string(service::program()?.parent()?.parent()?.join("share/datebook/TRIAL-RELEASE")).ok()?;
        return set(STANDIN).then(|| said.trim().to_owned());
    }
    option_env!("DATEBOOK_RELEASE").filter(|r| !r.is_empty()).map(str::to_owned)
}

const STANDIN: &str = "DATEBOOK_UPDATES_FROM";

pub fn app() -> App {
    let state = olo_xdg::state_dir();
    App {
        name: "Datebook",
        repo: "florisvlasveld/olo-datebook",
        program: "datebook",
        id: APP_ID,
        release: release(),
        state: state.with_file_name("datebook"),
        // (An archive is some 14 MB, and what is in it some 60.)
        largest: 64 << 20,
        unpacked: 512 << 20,
        standin: STANDIN,
        clock: seconds,
    }
}

/// None for a build that never looks, and whose menu has none of this.
pub fn updates() -> Option<&'static Updates> {
    static MINE: LazyLock<Option<Updates>> = LazyLock::new(|| Updates::of(app()));
    MINE.as_ref()
}

/// What the foot has to say.
#[derive(Default)]
enum State {
    #[default]
    Quiet,
    /// With true it can be installed from here.
    Offer(Offer, bool),
    Asking,
    /// So many percent of it.
    Getting(Release, u8),
    Installing(Release),
    /// It is there, and this window couldn't become it.
    Done(Release),
    Failed(Release, Fault),
}

impl State {
    /// Nothing else is begun meanwhile.
    fn works(&self) -> bool {
        matches!(self, State::Asking | State::Getting(..) | State::Installing(_) | State::Done(_))
    }
}

#[derive(Default)]
pub struct Update {
    state: State,
    /// A thread looks whether it is time to.
    looks: bool,
    /// Counts what the person chose. What began before that knows nothing of
    /// it, and isn't listened to.
    turn: u32,
    /// What was begun last.
    work: Option<Stop>,
    /// What the alert is about, for its What’s New.
    about: Option<Release>,
    /// The question of `sure`, which can be closed by now.
    asks: Option<LocalWindow<Alert>>,
}

/// It ends with the window.
impl Drop for Update {
    fn drop(&mut self) {
        self.work.take().inspect(Stop::stop);
    }
}

/// From a thread, and at which turn it began.
pub struct Heard(u32, News);

enum News {
    /// What a look by itself left to say.
    Woke(Option<Told>),
    Asked(Result<Answer, Fault>, Option<Told>),
    Went(Step),
    Placed,
    /// It is still this program after a while.
    Stayed(Release),
    Failed(Release, Fault),
}

/// An offer, and whether it can be installed from here.
type Told = (Offer, bool);

fn with(offer: Option<Offer>) -> Option<Told> {
    Some((offer?, updates()?.prefix().is_some()))
}

/// The next turn. What was begun in the last one stops.
fn turn(v: &mut Main, work: Option<Stop>) -> u32 {
    std::mem::replace(&mut v.update.work, work).inspect(Stop::stop);
    v.update.looks = false;
    v.update.turn += 1;
    v.update.turn
}

fn show(v: &mut Main, offer: Option<Told>) {
    v.update.state = offer.map_or(State::Quiet, |(o, may)| State::Offer(o, may));
}

/// When a window opens or comes to the front.
pub fn consider(v: &mut Main, cx: &mut Cx<Main>) {
    let Some(updates) = updates() else { return };
    if v.update.state.works() || matches!(v.update.state, State::Failed(..)) || std::mem::replace(&mut v.update.looks, true) {
        return;
    }
    let (to, turn, automatic) = (cx.messenger(), v.update.turn, v.settings.updates && !v.welcomes());
    std::thread::spawn(move || to.send(Msg::Update(Heard(turn, News::Woke(with(updates.wake(automatic)))))));
}

/// The person said something about what stands there. It goes, and what is
/// left to say comes back.
fn keep(v: &mut Main, what: impl FnOnce(&Updates) + Send + 'static, cx: &mut Cx<Main>) -> bool {
    let Some(updates) = updates() else { return false };
    let (to, turn) = (cx.messenger(), turn(v, None));
    (v.update.state, v.update.looks) = (State::Quiet, true);
    std::thread::spawn(move || {
        what(updates);
        to.send(Msg::Update(Heard(turn, News::Woke(with(updates.offer())))));
    });
    true
}

/// Check for Updates….
fn ask(v: &mut Main, cx: &mut Cx<Main>) -> bool {
    let Some(updates) = updates().filter(|_| !v.update.state.works()) else { return false };
    let stop = Stop::default();
    v.update.state = State::Asking;
    let (to, turn, automatic) = (cx.messenger(), turn(v, Some(stop.clone())), v.settings.updates);
    std::thread::spawn(move || {
        let answer = updates.ask(&stop);
        let offer = match answer {
            // (Also when an older Datebook told of it once and for all.)
            Ok(Answer::Beyond(r)) => Some(Offer::NewerOlo(r)),
            Err(_) if !automatic => None, // With the daily look off, nothing older is brought up.
            _ => updates.offer(),
        };
        to.send(Msg::Update(Heard(turn, News::Asked(answer, with(offer)))));
    });
    true
}

/// Install, at the foot and in the alert of Check for Updates….
fn install(v: &mut Main, cx: &mut Cx<Main>) -> bool {
    match v.update.state {
        State::Offer(Offer::NewerOlo(r), true) => sure(v, r, cx),
        State::Offer(Offer::New(r), true) | State::Failed(r, _) => begin(v, r, cx),
        _ => false,
    }
}

/// Nothing tells whether the Olo here is the one that `r` was made for: only
/// the person knows. With another one it may not work, so what isn't an
/// answer is Cancel.
fn sure(v: &mut Main, r: Release, cx: &mut Cx<Main>) -> bool {
    // (A second click on Install, as in a double click, gives it its keys back.)
    if v.update.about == Some(r) && v.update.asks.as_ref().is_some_and(|a| a.with(cx, |cx| cx.activate_window()).is_some()) {
        return true;
    }
    v.update.about = Some(r);
    let why = say!("Datebook {} is made for it. Datebook can’t tell, because your Olo was built from source. Without that release, Datebook may not work properly.", r);
    // (Olo knows by the English that Escape is Cancel.)
    v.update.asks = alert(&format!("{}\n\n{why}", say!("Does your Olo include release {}?", r.olo)), &[("update-sure", "Install".into()), ("", "Cancel".into())], cx);
    true
}

fn begin(v: &mut Main, r: Release, cx: &mut Cx<Main>) -> bool {
    let Some(updates) = updates().filter(|_| !v.update.state.works()) else { return false };
    let stop = Stop::default();
    v.update.state = State::Getting(r, 0);
    let (to, turn) = (cx.messenger(), turn(v, Some(stop.clone())));
    std::thread::spawn(move || {
        let send = |news| to.send(Msg::Update(Heard(turn, news)));
        match updates.prepare(r, &stop, &mut |s| _ = send(News::Went(s))).and_then(|ready| ready.place()) {
            Ok(()) => {
                send(News::Placed);
                if olo_app_update::restarts() {
                    // (This program ends here, unless the kit couldn't.)
                    std::thread::sleep(Duration::from_secs(10));
                }
                send(News::Stayed(r));
            }
            Err(e) => _ = send(News::Failed(r, e)),
        }
    });
    true
}

pub fn heard(v: &mut Main, Heard(turn, news): Heard, cx: &mut Cx<Main>) {
    if turn != v.update.turn {
        return;
    }
    match news {
        News::Woke(offer) => {
            v.update.looks = false;
            // (With the daily look off, what the person asked for stays.)
            if v.settings.updates && !v.update.state.works() && !matches!(v.update.state, State::Failed(..)) {
                show(v, offer);
            }
        }
        News::Asked(answer, offer) => {
            show(v, offer);
            tell(v, answer, cx);
        }
        News::Went(step) => match (&mut v.update.state, step) {
            (State::Getting(_, percent), Step::Getting(n)) => *percent = n,
            (State::Getting(r, ..), Step::Installing) => v.update.state = State::Installing(*r),
            _ => {}
        },
        // As olo-session does after an upgrade: the kit sees that the file is
        // another, keeps what is open and becomes it.
        News::Placed => olo_app_update::restart(),
        News::Stayed(r) => v.update.state = State::Done(r),
        News::Failed(r, e) => v.update.state = State::Failed(r, e),
    }
}

/// An alert whose buttons are commands. The last one is Return's as well.
/// Escape and closing it are the one that does nothing, or else the first.
///
/// Olo looks up what a button says as if it were English. Ours pass through
/// as they are, but for “Installer”: that is French for Install, and also
/// Olo's English for a program. So Olo gets Install, and translates it.
fn alert(said: &str, buttons: &[(&'static str, SharedString)], cx: &mut Cx<Main>) -> Option<LocalWindow<Alert>> {
    let (to, names) = (cx.messenger(), buttons.iter().map(|b| b.1.as_ref()).collect::<Vec<&str>>());
    let does: Vec<&'static str> = buttons.iter().map(|b| b.0).collect();
    open_alert(cx, &w("Check for Updates"), APP_ID, said, &names, move |n: &Option<usize>, _| {
        let n = n.or_else(|| does.iter().position(|c| c.is_empty())).unwrap_or(0);
        if let Some(c) = does.get(n).filter(|c| !c.is_empty()) {
            to.send(Msg::Command((*c).to_owned()));
        }
    })
}

fn tell(v: &mut Main, answer: Result<Answer, Fault>, cx: &mut Cx<Main>) {
    let Some(own) = updates().map(Updates::own) else { return };
    let ok = ("", w("OK"));
    v.update.about = if let Ok(Answer::New(r) | Answer::Beyond(r)) = answer { Some(r) } else { None };
    match answer {
        Ok(Answer::New(r) | Answer::Beyond(r)) => {
            let mut all = vec![("update-later", w("Later")), ("update-page", w("What’s New"))];
            all.extend(matches!(v.update.state, State::Offer(_, true)).then(|| ("update-install", "Install".into())));
            _ = alert(&say!("Datebook {} is available.", r), &all, cx);
        }
        Ok(Answer::Newest) => _ = alert(&say!("You have the newest Datebook for your Olo ({}).", own), &[ok], cx),
        Ok(Answer::NotYet(olo)) => _ = alert(&say!("There is no Datebook for Olo {} yet. The one you have was made for Olo {}.", olo, own.olo), &[ok], cx),
        Err(Fault::Stopped) => {}
        Err(e) => _ = alert(&say!("Datebook couldn’t look for a new version: {}.", reason(&e)), &[ok], cx),
    }
}

/// Why not, in the person's language. (The detail is in the log.)
fn reason(e: &Fault) -> String {
    match e {
        Fault::Network(_) => w("GitHub couldn’t be reached"),
        Fault::Damaged(_) => w("the download was damaged"),
        Fault::Contents(_) => w("the archive doesn’t hold what it should"),
        Fault::WontStart(_) => w("the new version didn’t start on this computer"),
        Fault::DiskFull(_) => w("the disk is full"),
        Fault::CantWrite(folder, _) => return say!("it couldn’t write to {}", folder),
        Fault::Stopped => return String::new(),
    }
    .to_string()
}

pub fn act(v: &mut Main, name: &str, cx: &mut Cx<Main>) -> Option<bool> {
    Some(match name {
        "check-updates" => ask(v, cx),
        "update-install" => install(v, cx),
        "update-sure" => v.update.about.is_some_and(|r| begin(v, r, cx)),
        // (At once. What was on its way ends when its connection says
        // something again.)
        "update-stop" => matches!(v.update.state, State::Asking | State::Getting(..)) && keep(v, |_| {}, cx),
        "update-page" => {
            let r = match &v.update.state {
                State::Offer(Offer::New(r) | Offer::NewerOlo(r), _) => Some(*r),
                _ => v.update.about,
            };
            let Some(r) = r else { return Some(false) };
            win::follow(updates().map(|u| u.page(r)).as_deref())
        }
        "update-later" => matches!(v.update.state, State::Offer(..) | State::Failed(..)) && keep(v, Updates::later, cx),
        "updates" => {
            v.settings.updates = !v.settings.updates;
            v.save();
            if v.settings.updates {
                consider(v, cx);
            } else if matches!(v.update.state, State::Offer(..)) {
                v.update.state = State::Quiet;
            }
            true
        }
        _ => return None,
    })
}

/// What the foot says while something is on its way that the person asked
/// for. It goes before everything else.
pub fn busy(v: &Main) -> Option<Foot> {
    let stop = || vec![(w("Stop"), "update-stop")];
    match &v.update.state {
        State::Asking => Some((w("Asking GitHub…").into(), stop())),
        State::Getting(r, n) => Some((say!("Getting Datebook {}… {}%", r, n), stop())),
        State::Installing(r) => Some((say!("Installing Datebook {}…", r), Vec::new())),
        _ => None,
    }
}

/// And what it says when nothing is wrong. `offers`: there is room for
/// buttons. They stand as in an alert: what goes on is the last one.
pub fn foot(v: &Main, offers: bool) -> Option<Foot> {
    let page = || (w("What’s New"), "update-page");
    match &v.update.state {
        State::Offer(Offer::New(r) | Offer::NewerOlo(r), may) if offers => {
            let mut all = vec![(w("Later"), "update-later"), page()];
            all.extend(may.then(|| (w("Install"), "update-install")));
            Some((say!("Datebook {} is available.", r), all))
        }
        State::Done(r) => Some((say!("Datebook {} is installed. Quit Datebook and start it again.", r), Vec::new())),
        State::Failed(r, e) => Some((say!("Datebook {} couldn’t be installed: {}. Nothing was changed.", r, reason(e)), vec![(w("Later"), "update-later"), (w("Try Again"), "update-install")])),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words are the crate's, which all five apps have.
    #[test]
    fn a_reason_says_what_the_others_say() {
        let of = |f: fn(String) -> Fault| f(String::new());
        let all = [of(Fault::Network), of(Fault::Damaged), of(Fault::Contents), of(Fault::WontStart), of(Fault::DiskFull), Fault::CantWrite("/usr/bin".into(), String::new())];
        for (fault, english) in all.iter().zip(olo_app_update::WORDS) {
            assert_eq!(reason(fault), english.replace("{}", "/usr/bin"));
        }
    }
}
