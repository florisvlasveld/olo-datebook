# Working on Datebook

## The parts

| Folder | What is in it |
| --- | --- |
| `engine/` | `datebook-core`: accounts, the copy on this computer, the queue of changes, the sync, days and repeats, reading typed lines, layout, sets, notes, search, reminders, and the stand-in Google |
| `app/` | `datebook`: the window, the reminder service and the command line |
| `tools/` | Building, testing, the layout lint and the pictures |
| `docs/` | `UX.md` (the windows), `DESIGN.md` (how it works) |

In the app, `win.rs` holds the window's state and its commands, `view.rs` puts the
window together, and `week.rs`, `month.rs`, `year.rs`, `strip.rs`, `side.rs`, `card.rs`,
`welcome.rs` and `forms.rs` each draw one part. `draw.rs` draws an event, `sizes.rs`
has every measure that text size and spacing change, `motion.rs` has what moves, and
`hub.rs` runs the sync away from the window's thread.

For changes: `acts.rs` has every act on an event with its questions and undo,
`fields.rs` the lines that are typed in on the card, `drag.rs` what is done with the
pointer, `quick.rs` the New Event window and `keys.rs` the keys that work everywhere.
`plan.rs` is Find a Time, `others.rs` has the colleagues, `asks.rs` the list of
invitations and `tasks.rs` Tickbox's tasks.

In the engine, `people.rs` asks who is busy, `status.rs` has focus time and its like,
`busy.rs` the blocks in another calendar and `tasks.rs` reads Tickbox's copy. `whole.rs` says which
blocks a whole calendar needs, and `shape.rs` at what times each is. Their window is `shows.rs`.
`rooms.rs` has the meeting rooms, in the engine and in the app.
`change.rs` says what a change is, `queue.rs` keeps it, `send.rs` brings
it to Google and `net.rs` has the two guards.

## Building

    export OLO_SRC=~/Projects/olo OLO_APP_UPDATE_SRC=~/Projects/olo-app-update   # or they come from GitHub
    tools/build v2026.12.29            # a debug build
    tools/build v2026.12.29 --test --clippy

Olo 2026.12.29 is the oldest that it builds for: `olo_kit::reduce_motion` came with it.

`tools/build` makes a checkout of that Olo release under `work/`, puts the two crates in
it and builds there. It never changes the Olo it copies from. The tests of the whole
program also need some of Olo's own programs, built once in the same checkout:

    cd work/olo-v2026.12.29
    export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
    cargo build -p app_server -p olo-bus -p olo-session -p olo-notifications -p olo-deskbar -p olo-fakesound
    cargo build -p datebook-core --examples

The two variables keep the build tree small. For the next Olo release, rename the checkout to
`work/olo-TAG`, fetch the tag there (`git fetch --no-tags https://github.com/benmyles/olo
refs/tags/TAG:refs/tags/TAG`) and build: most of what is built already is used again.

## Testing

| Command | What it checks |
| --- | --- |
| `tools/build TAG --test --clippy` | The engine against the stand-ins, and the app's own rules |
| `tools/app-test [--jobs N] [NAME...]` | The whole program on headless desktops, each test on its own |
| `tools/ui-lint --review --screen 2560x1600 --scales 1,1.25,1.5,1.75,2` | The layout of 86 windows, light and dark |
| `tools/ui-lint --tiles --screen 2560x1600 --scales 2` | The same in every tiling layout |
| `tools/caldav-servers test [radicale] [cyrus]` | Reading, changing and inviting at two real CalDAV servers, in containers without a network |
| `tools/pictures [FOLDER]` | Takes the pictures in `docs/pictures` |
| `tools/desk start NAME`, `app`, `do`, `tree`, `shot`, `tell`, `stop` | A desktop to try something by hand |

`engine/tests/whole.rs` changes both calendars at random, and then the blocks have to be exactly those
that should be there. `DATEBOOK_SEEDS=100` before it gives twelve other runs, `200` twelve more. What
fails says its number and its steps, and fails the same way again.

`tools/desk start NAME --tickbox` gives the desktop a made-up copy of Tickbox with nine
tasks. No test reads the real one.

The lint takes entries by name, so it can run in parts at the same time. `--text 16
--spacing roomy` opens every window in those sizes.

`DATEBOOK_NOW` sets the clock, for example `2027-01-13T13:52:00+01:00[Europe/Amsterdam]`.
The stand-in needs the same one, because its events are in the week of its clock.

`DATEBOOK_MOTION=300` makes every movement 300 times slower, and `0` stops them. Everything
is laid out at once where it will stand, and only the picture is on its way there. So the
window's tree never shows a movement: a test of one looks at a colour in the picture
(`T.colour`). Only the card moves for real, by 8 points.

`DATEBOOK_HOLD=FOLDER` makes a window wait with reading the copy for as long as there is a file
`near` or `all` in that folder: what is near, or the rest (`DESIGN.md`, section 2). In a test
that is `T.hold`, `T.go` and `T.again`. With `all` held, nothing that is written reaches the
disk, and an upgrade in place waits for it too.

`DATEBOOK_PATIENCE=1` makes the service tell after a second that a room said no, and not after
three minutes.

`the-keys-for-a-new-event-work-everywhere` uses the desktop's real portal: this
computer's `xdg-desktop-portal` with Olo's `olo-portal`, both on the test's own bus. On
a computer without them it says that it didn't run.

## A build for real accounts

A release build may change everything it can reach. Three variables at build time hold it
back, whatever a window allows:

| Variable | What it does |
| --- | --- |
| `DATEBOOK_ONLY_CALENDAR=ID` | Changes go to the calendar with that ID alone. At another server than Google's that is the account and the path: `"fastmail:ADDRESS /dav/…/"` |
| `DATEBOOK_ONLY_BETWEEN=ID,ID` | Changes go to those calendars alone, and nobody is invited but the people they are of. An ID can be the address of a meeting room: that one may then be booked, and no other |
| `DATEBOOK_READ_ONLY=1` | Changes are off until the person turns them on |

The first try with a real account is always built with one of the first two.

## The first look at real accounts

`tools/first-look` reads the accounts of Olo's Integrations once with a release build:

    cd work/olo-v2026.12.29 && cargo build --release -p datebook-core --example first_look

It reads Google's accounts. With `--elsewhere` it reads those at Fastmail and other CalDAV servers
instead, and not Google's. `tools/first-changes` and `tools/first-guests` take Google's alone;
`tools/first-elsewhere` is for the others.

It keeps nothing, opens no window and prints counts, kinds and repeat rules without
dates. It also asks Google to work out half a year of repeats itself and compares every
day with ours. An agent runs it only while the accounts' owner allows it.

On 2026-12-25 two accounts were read, with more than 100,000 events between them. That took
under three minutes, and a round without news 1.3 seconds. For half a year, every day is the
same as Google's own. An account whose API is off answers `SERVICE_DISABLED`; its
project's number is in the output.

Google refuses the sync token of its own calendars, such as holidays, however new it is. So
those are read as a whole, a few times a day.

## How fast it is

    cargo build --release -p datebook-core --example speed
    target/release/examples/speed FOLDER     # once to fill it, and again to measure

With 120,000 events the copy is read in 0.7 seconds, and what is near in 0.1. A week is worked
out in 2 ms and six weeks in 5. A change is seen in half a millisecond. In memory an event takes
about 2 kB. All of that is with the file in memory already. The first start of a day reads it from
the disk, and then the difference is larger: the week of such a calendar stood in the window after
2.3 seconds, and since 2026-12-26 after 0.3 to 0.4.
What keeps it so: events stand in memory by when they begin (`Events::single_between`), a
series knows when it ends (`Series::span`), and Google's words are read on several threads
(`many.rs`), some thousands at a time.

## The first changes in a real calendar

`tools/first-changes` makes, changes and deletes events of its own in the one calendar its
build may change, and says where Google does something else than Datebook expects:

    cd work/olo-v2026.12.29 &&
    DATEBOOK_ONLY_CALENDAR=ID cargo build --release -p datebook-core --example first_changes

Its events are private, free, in 2028, without reminders and guests, and carry a mark that
only the account sees. It refuses to touch anything without that mark, and deletes them
all at the end. `tools/first-changes "moved days"` does one part. `--clean` only deletes
what an earlier run left. An agent runs it only in the calendar its owner named.

On 2026-12-25 it ran in a real calendar, with every part. What it taught is in `DESIGN.md`,
sections 5 and 8b, and the stand-in does the same since then. Two events in that one calendar
stood in for a block and its event.

Three parts ask instead of test: `rules`, `limits` and `one-day` send one change after another
and print what Google says. Run one of them, and compare it with the stand-in, when Google
seems to have changed its mind.

## The first guests

`tools/first-guests` invites one account of a person from another, answers, removes, undoes
and cancels, and looks at both sides each time:

    cd work/olo-v2026.12.29 &&
    DATEBOOK_ONLY_BETWEEN=HOST,GUEST cargo build --release -p datebook-core --example first_guests

It keeps to the same rules, and the guards of its build refuse any other guest. The two get
about ten mails. `busy` only asks when someone is busy, and `removed` asks Google what brings
an event back. An agent runs it only between accounts whose owner named them.

On 2026-12-25 it ran between two real accounts, with every part. What it taught is in
`DESIGN.md`, section 5. Google brings what one account does to the other in 2 to 12 seconds.

Not tried with a real account: moving an event to another calendar or account, and a “Busy” block that
is made for a single event. Those of a whole calendar were (see “A whole calendar as busy between two
accounts”).

## The first changes at Fastmail or another server

`tools/first-elsewhere` does both for such an account. First it finds the calendar that its owner
named, reading only, and writes what a build calls it to a file. That has the account's address,
so the file stays out of the repository:

    cd work/olo-v2026.12.29 && cargo build --release -p datebook-core --example first_elsewhere
    tools/first-elsewhere where "Datebook test" FILE

Then it is built again, for that calendar alone, and makes, changes and deletes events without
guests:

    DATEBOOK_ONLY_CALENDAR="$(cat FILE)" cargo build --release -p datebook-core --example first_elsewhere
    tools/first-elsewhere

Built with `DATEBOOK_ONLY_BETWEEN="GOOGLE,$(cat FILE)"` it invites the owner's account at Google
from there, and the other way round. An invitation that the server puts in another calendar than
the named one is only looked at. After every step it compares its copy with one that begins anew,
and at the end it deletes its events and checks that all others in the calendar are the version
they were. `--clean` only deletes what a trial that was cut off left.

On 2026-12-28 it ran at Fastmail. Every part without guests went as expected. Fastmail mailed an
invitation, another time and a cancellation, each once, and nothing about a reminder. It says
“Service unavailable” (5.1) when it is asked when the person themselves is busy. At first neither
side put the other's invitation in the calendar by itself: Google waited for an answer to the mail
(`DATEBOOK_BY_HAND=1` waits for that), and at Fastmail its owner sets whose invitations it adds, and
in which calendar. With that set, answers, other times and cancellations went both ways in 5 to 16
seconds, and nothing went wrong.

Rehearse a change of the trial against the stand-in first (`ordinary+fastmail`): no mail arrives
there, and it knows no busy times that it wasn't told, so those lines go wrong.

## A whole calendar as busy between two accounts

`tools/first-whole` tries that from a calendar at Fastmail or another server into the main calendar
of an account at Google. `where` finds the first, as above, and the build is for those two alone:

    DATEBOOK_ONLY_BETWEEN="GOOGLE,$(cat FILE)" cargo build --release -p datebook-core --example first_whole
    tools/first-whole

Every event of the first calendar would get a block. So those that are there already are taken out of
the trial's own copy before it begins: they stay at the server as they are, and get none. The program
stops when a block is about to go out for an event that it didn't make. Its events are in 2028 and
have no guests. It turns the choice on, changes, frees and deletes events from both sides, deletes a
block at Google, and stops with and without keeping the blocks. At the end it deletes all of it, and
looks whether any block of a whole calendar is left in the calendar at Google. `--clean` only does
that last part.

On 2026-12-29 it ran from Fastmail into Google, and nothing went wrong. The blocks were there two rounds
after the choice, which took 7 seconds, and a change at Fastmail reached its block in as many. An event
and its block that change in one step, as in a window, took 5. Stopping took 6. What Google does:

- A day that the series doesn't have is “not found”, to read and to change. The stand-in made such a day
  until then, and now says the same.
- It notices when a block with the same ID is made twice, and says that it is there already.
- A block that is deleted at Google keeps its ID, and can be brought back by it.

Not seen there: two computers with the same choice, and a day that was changed before its series began
later.

Rehearse it first against the stand-in (`ordinary+fastmail`), with a debug build for its two calendars.

## The first room

`tools/first-room` tries what a meeting room does, with a room that its owner names. The build is for
the account's main calendar and that one room:

    DATEBOOK_ONLY_BETWEEN=ACCOUNT,ROOM cargo build --release -p datebook-core --example first_room
    tools/first-room

It makes one private event without guests, early on a Saturday some weeks ahead on which the room is
free. It books the room, moves the event, writes a place beside the room, takes the room off and books
it again. At the end it deletes the event, which frees the room, and looks whether anything is left.
`--clean` only does that last part.

On 2026-12-30 it ran once. What the room and Google did is in `DESIGN.md`, section 8a, and the stand-in
does the same. One line of the trial was wrong, because it expected Google to write the name of the room
before the place, and it stands behind it. Not seen there: a room that says no, one that Google replaces,
one that somebody has to approve, and a series with a room.

Rehearse it first against the stand-in (`rooms`), with a debug build for its calendar and a room of its.

## The stand-in Google

`engine/examples/standin.rs` serves invented accounts on 127.0.0.1. Three variables
point a program at it: `OLO_GOOGLE_ACCOUNTS`, `OLO_GOOGLE_SECRETS` and `OLO_GOOGLE_API`.
They go together: with one or two of them Datebook refuses to start. A debug build also
refuses to start without them, so it can't reach a real account.

A test tells it what goes wrong with a POST to `<api>/standin`:

| JSON | What happens |
| --- | --- |
| `{"fault": {"kind": "cut" or "drop" or "hang" or "status", "status": 503, "account": …, "path": …, "always": true}}` | Answers fail in that way |
| `{"clear": true}` | They stop failing |
| `{"end-tokens": true}` | Every token expires |
| `{"put": {"account": …, "calendar": …, "event": {"id": …, …}}}` | Somebody makes or changes an event on the web |
| `{"cancel": {"account": …, "calendar": …, "id": …}}` | Somebody deletes one |
| `{"vanish": …}`, `{"forget": …}` | An event is missing without word, a sync token is refused |
| `{"api": {"account": …, "on": true}}` | The Google Calendar API is turned on |
| `{"rooms": {"wait": 2}}`, `{"rooms": {"now": true}}` | After how many seconds a room answers, and that those that were asked do so at once |
| `{"rooms": {"take": ADDRESS, "event": {…}}}` | Somebody else has a room at that time |
| `{"releases": […], "files": {NAME: PATH}}` | It is GitHub as well: these are the releases of Datebook |
| `{"asked": true}` | Answers with every request so far |

`tools/desk start NAME --accounts rooms` has six meeting rooms at the studio beside the ordinary
accounts (`engine/src/standin/rooms.rs`). `c_quay@resource.calendar.google.com` is free, `c_studio1@` is
taken on Thursday until half past two, `c_box@` says no to everyone, `c_canteen@` doesn't say when it is
taken, and Google puts another in the place of `c_pier@` on Thursday.

### The one for Fastmail and CalDAV

The same program is a CalDAV server too (`engine/src/standin/dav.rs`), with an account at Fastmail
and one at cloud.example.org. `tools/desk start NAME --accounts ordinary+both` has them beside
Google's, and `none+fastmail` has only that one. Five variables point a program at it:
`OLO_FASTMAIL_ACCOUNTS`, `OLO_FASTMAIL_SECRETS`, `OLO_CALENDAR_ACCOUNTS`, `OLO_CALENDAR_SECRETS` and
`OLO_CALENDAR_SERVER`. They go together, and the server has to be on 127.0.0.1. With Google's three
alone there are no other accounts.

A test tells it something with a POST to `<server>standin`, and `tools/desk dav NAME JSON` does the
same by hand. A calendar is named by its path, an event by its file.

| JSON | What happens |
| --- | --- |
| `{"put": {"account": …, "calendar": …, "file": …, "text": …}}` | Somebody makes or changes an event |
| `{"remove": …}`, `{"vanish": …}`, `{"unlist": …}` | One is deleted, is gone without a word, or is left out of every list |
| `{"forget": {"account": …, "calendar": …}}` | Its sync tokens are too old |
| `{"calendar": …}`, `{"away": …}` | A calendar is made or changed, or is gone |
| `{"password": {"account": …, "password": …}}` | The app password is another one from now on |
| `{"unnamed": ACCOUNT}` | The server knows no mail address of the person, as Radicale |
| `{"fault": …}`, `{"clear": true}` | As with Google. `path` can be a method too, such as `REPORT` |
| `{"asked": true}`, `{"page": 10}` | Every request so far, and how many changes come at once |
| `{"files": {"account": …, "calendar": …}}`, `{"text": {…, "file": …}}` | Answers with the names of a calendar's events, and with one as it is now |
| `{"mail": true}` | Answers with the mail that it would have sent, as Cyrus does it (`DESIGN.md`, section 14e). None can go to `@nowhere.example` |
| `{"busy": {"account": …, "address": …, "times": [[FROM, TO]…]}}` | When someone else is busy, in UTC (`20270113T090000Z`) |
| `{"mails": ACCOUNT}` | This server mails guests by itself from now on |

`tools/caldav-servers run radicale` (or `cyrus`) keeps a real one running and says where it is. Its
image is made once from Fedora's packages (`localhost/datebook-dav`), and the container and its
files are gone when it stops. The mail that Cyrus would send is in a file, whose name it says too.

### What it assumes about Google

To check when the first real account is read:

- An all-day event has only the reminders of its own. Google keeps the standard ones
  for such events out of its API, so Datebook can't ring them.
- When a series gets an earlier end, its changed days after that end are cancelled.
- A series that is deleted takes its changed days with it, and the answers don't name
  them one by one.
- The ID of a day is that of its series, an underscore and the time in UTC
  (`20270115T083000Z`), or the date for a whole day.
- An event that was deleted can be set back with `status: confirmed`.
- Every page of a list has the same sync token rules as the documentation says: a
  cancelled event comes with `status: cancelled` and little else.
- The IDs of its events leave out the letters after v, as Google's do.
- The calendar of a colleague who shares only busy times answers 404, also when asked for
  its working hours. The documentation doesn't say.
- `freeBusy` has an event among the times of everyone who was invited and didn't decline.
- A status event in another calendar than a main one, or with guests, is refused with 400.
  Which words Google uses for it isn't known.
- A room says no to a whole series when it is taken on more than 8 of its days in the coming year, or
  on more than half of them, and otherwise for those days alone. That is what the documentation says.
- An event from an email (`fromGmail`) takes only its reminders, colour, visibility, status and
  extended properties, isn't moved and can't be made: so say Google's pages. What it answers to
  anything else wasn't tried, and the stand-in says 400 `invalid`.

## What to know

- An account that is removed from Integrations keeps its copy, hidden, until it comes
  back. Nothing is deleted because it is missing.
- A repeat rule that Datebook doesn't know shows the event once, on its first day.
- What stands beside the days can be at their left (the sidebar, Find a Time) or at their
  right (a list while the sidebar is hidden). Where the days begin is `Main::origin`, which
  counts only the left; how wide they are is `main_width`, which counts both.
- Why something can't be done shows as a hint, and a hint isn't in the tree that `tools/app-test`
  reads. There, `do` answers `"ok": false`, which `t.do(…, ok=False)` lets through. What it says takes a
  picture.
- With Read-only on, nothing is written: `with-changes-off-nothing-is-written` runs
  every command of every menu to check it.
- An event that a test invents with `T.put` needs its `organizer` with `self`, or the stand-in
  refuses every change to it, as Google does. `mine` in `tools/app-test` writes one.
- A default button also takes Return from a text field in its window. A field that
  should keep Return for itself has to catch it with `capture_key_down`, or an
  invitation goes out too early.
- `no_controls` on a field of several lines takes its line breaks away too: Return does
  nothing, and pasted lines run together. (The notes had it until 2026-12-26.)
- In `tools/app-test`, keys and clicks go through the compositor, and `do` and a signal
  straight to the program: on a busy computer the second overtakes the first. `type` waits
  for the words in the field. After `key`, wait for what the key does (`closed`, for one)
  before the next `do`. And a test never returns early because something isn't there: it
  passes that way without testing anything.
- `tip::show_now` with the key of a tip that shows does nothing, also when the text is
  another one. `tip::retext` changes it. A tip never moves.
- The lint passes over words that end in “…”: it takes that for meant. Whether a text fits in
  another language takes a picture. (The Russian line about an app password didn't, and wraps now.)
- The kit takes ⌃⌘N for ⌘N while a window of the app is in front.
- Not every key reaches an app. Olo keeps ⌃1 to ⌃9 for its workspaces. ⌘ with an arrow comes
  as Home or End, ⌥ with one as Control with it, and ⌘[ and ⌘] as Alt with an arrow, but for apps
  whose ID begins with `olo.` (`translate` and `press` in Olo's `app_server/src/keymap.rs`).
  `Main::key` takes them as they arrive, so the real Home and End go back and forward too, and so
  does ⌃ with an arrow by a day, where somebody has taken that from Olo's workspaces. A menu can't
  show ⌘←: its keys are those that arrive. The command key comes
  as Control, so a key of our own with Control takes the menu's away. Up to `-4`, ⌘1 to ⌘3
  changed the set. `the-keys-in-the-menus-arrive` and `the-arrows-go-back-and-forward` press them
  through Olo: `desk do` invokes a command and proves nothing about its keys.
- `tools/desk`, `tools/app-test` and `tools/ui-lint` turn the offer to open calendar files
  off (`ask_files`), or it would stand at the foot of every picture. Olo offers only an app
  whose desktop entry it finds, so a build that isn't installed never offers itself.
- Datebook looks for a newer one only when it was built as a release. With a stand-in for Google
  there is one for GitHub too, that of `olo-app-update`: its folder is `google/github` in the
  desktop's, with a folder for each release (`published` in `tools/desk`). The program then takes
  itself for the release named in `share/datebook/TRIAL-RELEASE`, beside its own `bin`
  (`installed`, `unpacked`). Without that file it never looks, whatever it was built as. Which Olo it
  finds is in `olo/share/olo/release.json` in the desktop's folder (`olo`). With `source=` that is an
  Olo built from source, in a clone of its own with that release in it, and without either one that
  tells nothing, so that Install asks.
- Olo looks up the buttons of an alert as if they were English. So Cancel goes there in English and
  not from `w`: Olo translates it, and knows by it which button is Escape's. A Cancel of ours in another
  language isn't found, and Escape is then the first one. Install goes there in English too: French
  for it is “Installer”, and that is Olo's English for a program, so up to `v2026.12.29-2` the alert of
  Check for Updates… said “Programme d’installation”.
- `olo-app-update` is built at the commit that `tools/build` names. To change it, work in its own
  repository, run its `tools/test TREE`, commit, and name the new commit here.
- With `DATEBOOK_NOW`, each program that starts begins at that same minute. For what an earlier one
  wrote down, the clock was then set back a little.
- The files that the tests open are in `tools/ics`. Everything in them is made up.
- GitHub's computers have their clock on UTC. A test that takes the hour of this computer for
  that of an event passes in one country only. `TZ=Etc/UTC tools/build TAG --test` finds it.
  They also have four of Olo's programs and no other: a test that needs one brings its own.
  `PATH=/usr/bin:/bin tools/app-test` comes near to that.
- SQLite doesn't wait for other programs when it switches a new file to WAL.
  `copy.lock` lets one at a time open the copy.
- `tools/desk` and `tools/app-test` turn the reminder service off, except in the tests
  about reminders.
- A field that opens has the keyboard only once the window is laid out with it. On a busy
  computer the first letters came before that and went to the days, where k goes back a day.
  Whatever opens a field says so with `Main::opens`, and `Main::key` gives it those letters.
- A window answers before it has its place on the screen. A script that clicks at once
  clicks beside it. `T.drawn` in `tools/app-test` waits for the place and the picture.
- Smaller words beside larger ones go on one baseline (`marks::beside`), not on one middle.
  The lint finds them when they are a pixel apart.
- A label beside a paragraph (`StringView` with `wrap`) needs `line`, or it stands 4 points
  lower. The lint can't find this: it doesn't see paragraphs. So a test measures the letters
  (`a-key-stands-on-the-line-of-what-it-does`).
- What stands under something else has to be rounded in the same way as that. The day
  names take their left edge from the bars under them.
- The kit draws a stretch above and below what shows of a scroll view, and the window's tree
  has that too. A test that asks what is in view has to look at the place.
- An event of whole days is free unless it says otherwise, as Google's own window makes it.
- Google's role `writerWithoutPrivateAccess` counts as one that may write. The private
  events in such a calendar come as busy times.
- Olo's Night Light is a colour matrix in the server, so a picture never has it. To
  judge a colour, multiply red, green and blue by 1, 0.769 and 0.585.
- Olo counts a double click from when the two reach the program. On a busy computer without
  a graphics card the compositor passes the second on late: 0.54 s after the first when they
  were sent 0.25 s apart. A test that needs one looks at `WAYLAND_DEBUG` for when they came.
- Where a window is on the screen is read with `t.place`, which waits until it is there.

## The blue button

`app/src/filled.rs` is the button that ⌘Return presses. Olo's kit has none. The same file is in
each of the apps that go with Datebook, and Mailroom's is the first: a change is made there and
copied. Which button it is, and what it does now, is `last` in `app/src/card.rs`.

## Words

Each word a person reads is an English literal in `w("…")`, `say!("…")` or
`count(n, "…", "…")`, or in a list whose items go through `w`. To add one, write its
translation in each of the twelve files in `app/words`. `app/src/words.rs` has the format. The
app's tests name every word that a language lacks, and every translation that lost a `{}`.
They also find a capitalised word in a list. `every-menu-is-in-every-language` looks up what the
menus show.

`DATEBOOK_WORDS=marks` in a debug build puts ⟦⟧ around every word that comes from a catalog.
What a window then shows without them, and isn't a name or a date, can't be translated.

Look at a new window in German, Russian and Japanese before it is done. German and Russian have
the longest words. Japanese puts the month before the day, so a date or a range is never put
together from pieces in the window. A column that holds a word takes its width from it.

A word that Olo's catalog has with another meaning needs a line of its own, and a place in
`OUR_MEANING` in the tests. Olo's “Home” is a folder, for example.

A count of one has words of its own when the English has no figure in it (“Every week”), because
many languages have no singular and would say “every 1 week”.

The line in New Event is read in English, Dutch, German and Spanish. In the other languages the
examples in empty fields keep their English words for days and times. A test types each example as
it stands there.

## Packing

`tools/build v2026.12.29 --release`, then
`tools/package BIN TREE RELEASE ARCH OUT` makes the archive of a release: the program, its
desktop entry and icon, the installer and the licences. `.github/workflows/build.yml` does the same
for each Olo release, on both kinds of computer, after every test of the windows passed on Olo's
own published programs. The top part of `NEWS.md` goes into the notes of the release, where
What’s New leads: write there what changed before a release with changes of our own. That is
the first `##` and all under it, so one release has one, with a `###` for each of its parts.

A finished archive can be tried on another Olo than the one it was built for. Make a folder
with links to everything in `work/olo-TAG`, but with a copy of its `tools` and a
`target/release` of its own. In that go the archive's `datebook`, the stand-in in `examples` (built anew: an old one lacks what the tests ask for),
and that Olo's `olo-app-server`, `olo-bus`, `olo-session`, `olo-notifications` and
`olo-deskbar`. Then run `OLO_TREE=FOLDER TSESSION_PROFILE=release tools/app-test`.
