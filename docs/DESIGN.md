# Datebook: how it works inside

`docs/UX.md` has the windows. The shape is Tickbox's, which has proved itself: a local
copy, a queue of changes, and a stand-in server for every test.

## 1. The parts

| Part | What it is |
| --- | --- |
| `engine/` | A crate without windows: the local copy, the queue, the sync, repeats, reading typed text, reminders, the stand-in |
| `app/` | The program `datebook`: windows, service and command line |
| `tools/` | Building inside a checkout of an Olo release, testing, packing. Taken from Tickbox |

Datebook is native Rust on `olo_kit`. It uses Olo's crates for Google sign-ins
(`olo_google`) and repeat rules (`crates/calendar`), as they are in the release it is
built with. Its app ID is `io.github.florisvlasveld.Datebook`.

## 2. The local copy

One SQLite file under `datebook/` in the person's data folder. The window, the
service and the command line all read it, so everything works offline.

| Table | Holds |
| --- | --- |
| `accounts` | Address, name of your own choosing, state of the last sync |
| `calendars` | What Google says about each, and Datebook's own: set, reminders on or off |
| `events` | Google's whole answer for each event, with the fields we search and draw beside it |
| `changes` | The queue |
| `rang` | Which reminders were shown, and snoozes |
| `near` | One row: the events that matter from some weeks ago on, packed together, for the next window that opens |
| `meta` | Datebook's own lists: sets, colleagues, templates, links of booking pages, and each account's working hours |

Google's whole answer is kept because an update sends the whole event back. A field
that Datebook doesn't know then survives an edit.

Google's state and waiting changes are stored apart. What you see is Google's state
with the changes laid over it. A sync can therefore never overwrite an edit that
hasn't been sent.

**What a window reads first.** An account can have a hundred thousand events, and a week
shows a few dozen of them. They lie far apart in the file, so from a disk finding each is
almost as slow as reading all. Whoever has read everything therefore packs what
matters from 45 days ago on into one row (`near.rs`): what isn't over by then, series that go
on, their days that were moved, and the series of each such day. In Year it goes back 45 days
before the first of January. A window reads that row, then what changed since, and shows
the days. Then it reads the rest. The row is made again after 30 days or 500 changes, at a
start or at the end of a sync. With more than 2,000 changes since, as after the first sync, it
isn't used. Without it everything is read, as before, so an older Datebook can use the same file.

Until everything is there, a window knows what it doesn't know (`Main::knows`, `Main::whole`):

- Days before that date show no events at all, rather than some of them, and no
  "Nothing planned". A search shows what it has, and doesn't say "Nothing found".
- Where someone waits for longer than half a second it says "Loading…": in the middle of the
  days, beside the number of a year, or under what a search found so far. Nothing turns or
  blinks.
- A question about a series counts all its days, so it comes when they are there. Closing the
  window waits for that question too.

A window waits up to a quarter of a second for its first events before it opens. When they take
longer it opens with its header, its sidebar and empty paper. Hours aren't drawn yet
then, because the all-day row and the first hour in view depend on the events, and
the hours would jump.

## 3. The queue

Every edit is on the disk before it shows on the screen. Each change says what was
altered (“start and end of this event”) and what it was before.

| Case | What happens |
| --- | --- |
| A new event | Datebook chooses the ID, which Google allows. If an answer is lost, it first asks whether that ID exists, so there is never a second event |
| An edit | A PATCH with only the fields that changed, and `If-Match` with the ETag of our copy. Guests are read afresh first, because Google replaces the whole list |
| Changed elsewhere meanwhile (412) | Read again. Different fields: both survive. The same field: ask the person |
| A deletion | Waits 10 seconds, so undo can take it back before Google knows. Undone later, the event is set back at Google, or made anew when Google has forgotten it |
| A copy | Has no guests, so nobody hears of it |
| Refused | Stays with its event until Retry or Discard Change |
| Two edits of one field, neither sent | Joined into one |

Changes that build on each other keep their order. When the first is refused, the
rest wait.

## 4. The sync

One round, for each account by itself:

1. Take the lock. If another process has it, stop.
2. Send the waiting changes.
3. Ask for calendars that changed, then for changed events in each calendar, each
   with its own sync token.
4. Store each answer and its new token in one transaction.
5. Tell the other process that rows changed.

| Moment | Who |
| --- | --- |
| One second after an edit | The window |
| A window opens or comes to the front, and every 60 seconds while it is there | The window |
| Every 3 minutes, after waking, and when the network returns | The service |

Ten calendars once a minute are about 10 requests. Google allows 600 per person per
minute. With no network or no accounts, no timer runs.

**Google's own calendars**, such as holidays, have no token that Google accepts again. They
are read as a whole, at most every 6 hours.

**An expired token.** Google then answers 410, and its guide says to wipe the local
copy and read everything again. Datebook doesn't wipe. It reads everything beside the
old copy, then asks Google about each event that is missing:

| Answer | Result |
| --- | --- |
| It exists | Stored |
| `cancelled` | Removed |
| Not found | Kept, out of the week, under No Longer in Google |

Only Google's word removes something. The first read takes the whole calendar and
not a range of dates, so search finds old events too.

**Errors.** A failure in one account never stops another. 403 and 429 for too many
requests wait as long as Google asks, and otherwise twice as long each time.

## 5. Repeating events

Google sends a series as one event with a rule, and exceptions beside it. Datebook
works out the days itself with Olo's `rrule`, so any week can be drawn offline.

| Choice | Sent |
| --- | --- |
| This Event | A change of that one day, which becomes an exception |
| All | A change of the series |
| This and Following | First a new series from that day, then an end date for the old one |

In that order, a crash halfway leaves a day double and never lost. Google's guide
warns against changing each day by itself. Days that were changed on their own after
the cut go with the old series: the new one starts without them.

Google works out some things in a way of its own, and Datebook follows it (seen in a
real account on 2026-12-25):

- It gives no more than 730 days of a series, whatever its end says. A daily one stops
  after two years.
- “Every year on the 14th” without a month is once a year, in the month it began. By
  the standard it would be every month.
- What was changed about one day stays only while its original time is still a day of
  the series. When a series moves an hour, changed days become like the others, and days
  that were taken out **come back**.
- A deleted series that is brought back has its changed days again, but also the days
  that were taken out.
- At another time every guest is asked again: what they answered becomes “not answered”.
- An answer for a series replaces the answers and notes of its days. Datebook shows that at
  once, sends the one answer, and keeps what each day had for undo.
- A guest who removes an event has said No. It comes back when they answer Yes or Maybe, and
  by nothing else. So undo first says Maybe, without mail, when the answer was another one.
- When a guest ends someone else's series sooner, Google says it went well and does nothing.
  Datebook doesn't offer it.
- It writes the lines of a rule in an order of its own, and leaves out an empty list of
  reminders. Datebook compares what they mean.

So when a series moves, or a new one starts from a day on, Datebook writes the days that
were taken out into it as `EXDATE` lines, in the same request. The question about a series
says that changed days become like the others. Each such change keeps the days Google will
drop (`lost`), so that undo makes them as they were.

## 6. Accounts and the sign-in

Datebook reads Olo's list of Google accounts and asks `olo_google::accounts::token`
for an access token, which lasts an hour. It never writes to that list or to those
keyring entries.

- It uses an account when Calendar was **allowed** at sign-in, whether or not Calendar
  is ticked. The tick is for Olo's own Calendar.
- A token lives in memory only. Its type prints as `(token)`. It goes in one header to
  Google's API host, and a redirect elsewhere is refused.
- When an account leaves Integrations, its calendars go from the window. If changes
  are waiting, Datebook says so and keeps them.
- `SERVICE_DISABLED` becomes the “API is off” line. Google's answer names the project
  by its number, and the link goes to that project, for that account.

## 7. Two guards

Both look at the finished request just before it leaves, whatever a window allowed.

**What may be written**

| Mode | What passes |
| --- | --- |
| Read-only | Reading |
| One calendar | Reading, and changes in the calendar that was named when building |
| Everything | Everything Datebook can do |

A kind of request that the guard doesn't know is refused.

**Who gets mail.** Every change carries `all` or `none` for `sendUpdates`, never
Google's default. A change to an event with guests that has no answer from the person
isn't sent. Google warns that with `none`, guests on other systems may miss the
change, and the button's tip says so.

## 8. The service

`datebook --service` starts at login and does the reminders and the background sync. It
sleeps on one alarm for whichever comes first. A shown reminder is written down before
it is shown, so a restart doesn't repeat it.

- Reminders are those of the event, or else the calendar's standard ones. Google sends
  the ones by mail itself.
- An event in two calendars rings once.
- After sleep, missed reminders for events that haven't ended come as one.
- If the service has stopped, the window starts it again.

The keys that open New Event everywhere go through the desktop's GlobalShortcuts
portal, which Arc's companion already uses in Olo. The service holds them, so they work
with no window open, and it starts `datebook --new`. They are off until the person
chooses one of five in the menu Calendar. The desktop then asks, and a no is kept: it
isn't asked again until they choose keys again.

The service also tells of new invitations, with Yes, No and Show.

## 8a. Other people's time

Find a Time and the colleagues beside your days ask Google two things, and neither
changes anything, so both work with changes off.

1. `POST freeBusy` with up to 50 addresses at once. It gives times and nothing else. The
   event's own account asks first, and each next account only for those the ones before
   it can't see.
2. For everyone it knows, `GET calendars/ADDRESS` for the working hours and the events
   of those days. That answers only when the person shares details. Their titles are then
   laid over the busy times. The times count: an event outside them takes no time.

- An event that moves takes nobody's time from itself. Those who were invited before have
  it among their times, and it is taken out there.
- An account that can't be reached is passed over, unless nobody is left who can answer.
  Then the window says so and offers nothing.
- What was heard is kept in memory only, never on the disk.

Which times suit is worked out here (`people::suits`), in steps of a quarter of an hour.

## 8b. Focus time, absence and working location

They are ordinary events with an `eventType` of their own, and only an organisation's main
calendar takes them. They decline nothing unless the person chooses that (`declineNone`),
because declining sends mail to others.

Google's pages say little about what each of them may have. `status.rs` has what it said to
real requests on 2026-12-25, and the stand-in answers with the same sentences:

| | Focus time | Out of office | Working location |
| --- | --- | --- | --- |
| Guests, Meet | no | no | no |
| Notes, a place | yes | no | no |
| Private | yes | yes | no, always public |
| Shown as free | yes | no | always |
| A colour, reminders, another title | yes | yes | yes |
| Whole days | in hours, midnight to midnight | in hours, midnight to midnight | yes, one day |

- Focus time of more than 24 hours has to leave Google Chat alone (`chatStatus: available`).
- A working location for whole days is one day long, and all days of its series are on one
  weekday. `status::apart` makes more events of a longer one.
- One whole day of such a series can't be changed in any way, and not cancelled either. An
  `EXDATE` line in the series leaves it out, and can be taken away again. So a change of one
  day is a new event and such a line. In hours a day changes as in any series.
- It doesn't go from whole days to hours or back. That is a new event too.

## 8c. Busy in another calendar

Google has nothing for this. Datebook makes an event of its own, “Busy” and private, with
one private property: `datebookBusy`, a hash of the first event's ID. The hash says nothing
about that event. It ties the two together on every computer with Datebook, without a
list of our own. A change of the first event queues one for the block in the same step,
and undo takes both back. When another program moved the event, nothing is put right
behind the person's back: the card says so and has a button.

## 8d. Tasks from Tickbox

Datebook reads the copy that Tickbox keeps on this computer (`copy.db`, in a folder for each account), read-only.
It asks Todoist nothing and has no token for it.

- It knows the first format of that file (`user_version` 1). From a newer one it reads
  nothing, and says so under Calendars.
- What still waits to go to Todoist is laid over the tasks, so both windows say the same.
- It reads when Tickbox says that something changed, and only while the tasks are ticked.
- A task is opened in Tickbox by its ID, with Tickbox's own desktop entry.

Tickbox has a command that prints its tasks. Datebook doesn't run it, because Olo's rule is
that a program doesn't start another to read what it says.

## 9. The same event twice

Two events are the same when they share `iCalUID` and start, in different calendars.
They are drawn once. The card names both calendars, and an edit goes to the one where
the person may change it. A reply goes from the account that was invited.

## 9a. Calendar files

`engine/src/files.rs` reads iCalendar files, and `app/src/files.rs` has their windows. Reading
and looking for what is there happen on a thread, and the window comes when both are done.

- Google's own import isn't used: it keeps the host and the guests of the file, and the
  event would be somebody else's. Datebook makes a new event of the person's own, without
  guests, through the queue like every other change.
- The event keeps the `UID` of the file in a private property, `datebookUid`. With that, or
  with Google's `iCalUID`, the same event is found again. The same start means it is there;
  another start means that one of the two moved.
- A series goes in with its rule, its days off and its days that are otherwise. Times keep
  the time zone of the file. One that Olo doesn't know is worked out from the file's own
  rules.
- A file is at most 16 MB and 500 events. An answer (`METHOD:REPLY`) and a cancelled event
  add nothing and change nothing.
- Which app opens them is Olo's choice (`olo_xdg::open`, in `olo/default-apps.list`), as
  Open With in Tracker makes it. `app/src/opens.rs` looks on a thread, when a window opens
  and when it comes to the front while the offer shows. The service never looks.

## 9b. New versions of Datebook

Each release is built for one release of Olo, and may not work with the next. So Datebook
looks for its own successor. The crate
[`olo-app-update`](https://github.com/florisvlasveld/olo-app-update) asks, chooses, checks and
installs, for this app and four others, and its `SPEC.md` says what all five have in common.
`tools/build` pins the commit. `app/src/update.rs` is what the window does with it.

**Which one.** The release that Olo was installed from is in its `release.json`. An Olo that was
built from source has none, and then it is the one Datebook itself was built for. Of the
releases for that Olo, the one with the highest number is offered, if it isn't this one. When
Olo has moved on, that is another Datebook with a number of its own. Beside an Olo built from
source the window also tells once of a Datebook for a newer Olo, without an Install. A Datebook
built from source knows no release and never looks.

**When.** Once a day, and at once when Olo has become another release. While there is no
Datebook for that Olo, or when the last look had no answer, every hour. The service looks at
its rounds, and a window when it opens or comes to the front. `updates.json` in
`~/.local/state/datebook` holds what was found and until when Later counts, so all of them
together ask once. The service says nothing about it: that is for the window.

**What is asked.** GitHub's public list of Datebook's releases, with no more than the word
“Datebook” as the asker. An archive comes through Olo's own download, which says “Olo”. None of
it ever has a token: Datebook's client for Google isn't used here.

**Installing** takes a click, every time. Nothing is installed by itself: this program can
change somebody's calendars.

1. The archive comes from the release's address, which is put together here and not read from
   the answer. It is 64 MB at most, and has the SHA-256 that the release says.
2. It is unpacked beside the program. Files and folders only, no links, nothing outside it, and
   it has to be for this Olo (`BUILT-FOR`).
3. The new program has to start on this computer and name the release that was asked for,
   within 10 seconds.
4. Its files are laid beside the old ones and renamed over them, the program last. If one can't
   be, those before it go back. The same files end up in the same places as with `install.sh`,
   and `a-new-version-is-installed` compares them.
5. The service sees that and starts itself again. The window tells itself what Olo tells it
   after an upgrade, and goes on as the new program with its days, card and unsaved words.

Before step 4 nothing has changed. Stop answers at once; a download whose connection says
nothing ends by itself later.

It installs only over a program that `install.sh` put there and in folders that the person may
write to. Elsewhere it shows the page of the release.

**What this doesn't protect against.** The SHA-256 finds a damaged file and not a false one:
who can publish as `olo-datebook` on GitHub can write both. That is as safe as fetching the
archive by hand, and as Olo's own updates. Signing with a key that GitHub doesn't have would
be safer, and then GitHub couldn't publish by itself for a new Olo.

## 10. Reading what people type

It runs as you type, on the window's own thread, because it looks at one line and
names already in memory. Dates come from Tickbox's `when.rs`, which reads English,
Dutch, German and Spanish. New here are a range (“9-10:30”), an end (“until 16:00”),
places, and guests by name from earlier events. A word it doesn't know stays in the
title.

## 11. For agents and scripts

| Command | Result |
| --- | --- |
| `datebook --print [today, week, DATE, SET]` | Events as JSON |
| `datebook --add "Lunch with Mona thu 12:30 /private"` | Adds an event without inviting anyone. Without a time it does nothing |
| `datebook FILE…` | Opens calendar files, as a path or a `file:` address (section 9a). A file that isn't there ends it with 1 |
| `datebook --new [TEXT]` | Opens New Event alone |
| `datebook --new --title TITLE [--at START] [--account ADDRESS] [--guest PERSON]…` | The same for another program, such as a mail program that knows the subject, the day and the people. Nothing in the title is read, so “Room 12/3” isn't a date; what the person types behind it is. ADDRESS is the account that got the mail: the event goes in the calendar used last in that account, or its main one, so that guests aren't asked from another address (asked on 2026-12-26). An account that Datebook doesn't have is passed over. PERSON is `Eva Bos <eva@example.com>` or an address, is only offered (“Invite Eva Bos and Mona Visser”), and is never one of the person's own addresses. When New Event is open already and nothing was done in it, it turns to the new one; otherwise it stays as it is and comes to the front |
| `datebook --answer yes UID [--account ADDRESS] [--note TEXT] [--at START]` | For a mail program that mailed the answer to an invitation: the person's own calendar says it too, and Google mails nobody. It looks in the copy first and asks Google once when the event isn't there. It ends with 3 when it isn't there either, so that the other program can try again later |
| `datebook --free 1h [ADDRESS…]` | Times in two weeks when you and those people are free, and whose times can't be seen |
| `datebook --show ID` or `DATE` | Opens the window there |
| `datebook --sync` | One round, and what happened |
| `datebook --check-update` | Asks GitHub, and prints as JSON the version, Olo's, the release that is `offered`, or `null`, with its page, and one `for_a_newer_olo`. A Datebook built from source says so and ends with 1 |
| `datebook --update` | The same, and installs what is offered. A window that is open goes on as the new one. It is also for a Datebook that doesn't open any more after an upgrade of Olo |

Only Datebook tells of an invitation, and a mail program that is there too stays quiet about
it (decided on 2026-12-26). It can't know beforehand whether Datebook will: that takes the
service, the setting, and Google having put the event in the calendar. So Datebook writes
down that it did. In its copy, table `rang`, the key is `invite UID START` (START in seconds,
that of the first day for a series) and `shown` is when it told of it, or 0 when it didn't: the
setting was off, or the invitation was there before Datebook. The mail program opens the copy
for reading only, and tells of an invitation itself when no such row came within some minutes.

### In an open window

Every event drawn is in the window's tree with its title, time, calendar and state. Each menu
command also works over the window's socket, and so do some that are in no menu. On an Agent
Screen that is `olo-screen tree NAME` and `olo-screen invoke NAME COMMAND`:

| Command | Result |
| --- | --- |
| `goto:2027-01-14` | Goes to that day |
| `view:day`, `week`, `month`, `year` | Another view |
| `find:WORDS`, `stop-finding` | A search, and its end |
| `select:KEY` | Chooses an event. KEY is the `key` that `datebook --print` gives |
| `event:KEY`, `close-card` | Opens its card, and closes it |
| `new-at:2027-01-14T12:30+60` | A new event then, for 60 minutes, with the keyboard in its title. `add-event` keeps it |
| `new-event:Lunch thu 12:30` | New Event with this line. Return in it adds the event |
| `nudge:1+0`, `nudge:0+-15` | Moves the chosen event by days and minutes: a day later, a quarter of an hour earlier |
| `reply:yes`, `maybe`, `no` | Answers the invitation that is chosen. **Google tells the host** |
| `send:quiet`, `send:mail` | A change to a meeting waits for one of these. **The second mails its guests** |
| `finish` | What the blue button in the card or in Find a Time says, as ⌘Return does: it can be `add-event`, or `send:mail`, which **mails the guests** |
| `delete` | Deletes the chosen event. With guests it asks first |
| `undo`, `redo` | As in the Edit menu |
| `check-updates`, `update-install`, `update-stop`, `update-later` | Check for Updates…, and the buttons of the line at the foot |

The hours of the week without an event aren't in the tree: `new-at` and `nudge` do by name what
a drag does by place. A command that can't be done, such as moving somebody else's meeting, is
refused. The words in the tree are those of the person's language, and commands are the same in
every language. Nothing knows an agent from the person: what it does is done in their calendars.
Read-only in the Calendar menu keeps all of this from changing anything.

## 12. The stand-in Google

A server on this computer that answers like the parts of Google's API that Datebook
uses, with invented accounts: an empty one, an ordinary one, a pair that share
meetings, a very full one, one with the API off, and one with read-only calendars. It also
knows three colleagues: one who shares details and two who share busy times. For any other
address it answers as Google does for someone it doesn't know.

It can lose an answer after carrying out a change, refuse, ask to wait, forget a sync
token, change an event behind our back, and stop halfway. It keeps a list of what it
was asked and of the mail Google would have sent.

`OLO_GOOGLE_ACCOUNTS`, `OLO_GOOGLE_SECRETS` and `OLO_GOOGLE_API` already point Olo's
sign-in at other files and another server. Datebook refuses to start with one or two of
them, and a debug build refuses to start without all three. So a test can't reach the
real keyring and a real token can't reach a test. `HACKING.md` says how to use it.

## 13. Tests

| What would hurt | The test |
| --- | --- |
| An edit is lost in a crash | Kill the program after the edit shows. After a restart the server gets it |
| An event is made twice | The answer is lost after the server made it |
| A sync undoes an edit | The same event changes elsewhere while an edit waits |
| An event disappears | The token expires and the new list leaves it out |
| Someone gets mail by accident | Every way to change an event with guests, then read the list of mail |
| Read-only writes | Every command in every menu, and the server got no change |
| A token leaks | Search the database, logs, process list and requests |
| A reminder is missed or comes twice | Move the clock, sleep, restart |
| An event an hour off | Summer time, other time zones, a series across the change |
| An invitation is declined without being asked | Make focus time and an absence, then read what Google was told |
| A file invites somebody, or comes twice | Add a file with guests, read the list of mail, and open it again |
| A new version breaks the old one | A damaged archive, one with another release in it, one that can't start: the program is the one it was |
| A private event shows at work | Make a block, then read everything the other calendar got |
| One account stops another | One of two always fails |

Pictures come from the stand-in, in light and dark, at 1×, 1.25×, 1.5×, 1.75× and 2×.

## 14. Other providers later

The engine talks to a provider through one interface: list calendars, list what
changed, send a change, ask who is free. Google is the only one for now. Olo's CalDAV
code can be the second. Nothing else is prepared, because guesses about others would
only cost time.

## 15. The order of building

| Bundle | What | Meets the real accounts |
| --- | --- | --- |
| A | Accounts, sync, week, day, month, agenda, calendars and sets, the card for reading, Join, search, reminders | Reading only, after their owner agrees |
| B | New Event, dragging, editing, repeats, guests and replies, Meet, undo, the key that works everywhere | Changes in one calendar that its owner names |
| C | Finding a time, colleagues, focus time, invitations, year, the rest of section 6 in `UX.md` | The same |

Each ends with a report and pictures. A and B together are the first version to
publish.

## 16. What could go wrong

- **The stand-in shares our misreadings.** A first read of a real account, and a first
  change in a named calendar, compare the two.
- **An Olo release changes its kit or `olo_google`.** Each Datebook is built and tested
  against one Olo release.
- **The accounts are company accounts.** An administrator can limit apps or the API.
  The first window says what is wrong with an account, and the others go on without it.
- **Very full calendars.** The first read may take a while. It shows progress, and the
  week in view comes first.
- **The name.** A journal app for Mac is also called DateBook. For Olo that is probably
  no problem, but no trademark search was done.
