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
| Someone else changes the same title, place, notes, time or repeat while the person types, or while their change waits for Send Changes | It counts what it was when they began. So the change says that it was that before, and the person is asked, instead of writing over what they never saw. With This and Following they aren't: that makes a new series, and the other change stays in the old one |
| Someone else moves the event of the open card | The card goes along, with what was typed and not sent. When a whole series moved, that is to the one on the same date. An event that is gone takes the card with it, and the person is told |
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
  the ones by mail itself, and those stay when the person changes the others.
- From hours to whole days, each reminder of an event's own goes to 9:00 as many days before, and
  one at least (`remind::for_days`), and back to as many whole days before the start.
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

Find a Time, New Event and the colleagues beside your days ask Google two things, and
neither changes anything, so all of them work with changes off.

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
- New Event asks for three weeks at once, so another time or day needs no new question. A
  guest who is added is asked about alone.
- What was heard is kept in memory only, never on the disk.

Which times suit is worked out here (`people::suits`), in steps of a quarter of an hour.

### Rooms

Approved on 2026-12-30 and built that day. What one sees is in `UX.md`, section 6.

A room is one of the `attendees`, with `resource: true`. Google books it when the event is saved,
and there is no other request for it. So a room goes through the queue as a guest does.

**What is new**

- **Which rooms there are** is worked out from the copy, for each account: the address of every
  room in its events of the past year, how often it was there, the newest name it had, and the
  calendars whose ID ends in `@resource.calendar.google.com`. Nothing is asked or stored for it.
- **A name** is what Google makes of it: `Building-Floor-Section-Name (8) [Screen]`. The end, from
  the bracket on, is shown as “8 people, Screen”. The rest stays whole, because buildings and rooms
  can have a hyphen themselves.
- **Whether they are free** is one `freeBusy` question by the event's own account, when the list
  opens or the time changes. The second question of this section, for titles, isn't asked for a room.
- **`resource: true` goes along** with a room that Datebook adds, also with an address that was pasted. So
  our own copy knows at once that it isn't a person, and `has_guests` stays about people.
- **After a change that asks a room**, the account has another round after 5 and after 20 seconds.
  Then come the ordinary rounds of section 4.
- **A room that says no** is found by the service: it looks through the copy for events of the person's
  own that have none left, and waits three minutes. Those of an account's first read are written down
  without a word. What was shown is written down before it shows, as with reminders. Several days of one
  series are one notification, and it goes when the event has a room again or is over.
- **The place** is Google's to keep: it puts the names in and takes them out. Datebook shows it
  without them, and puts them back around what the person types.

**What a series can have.** Google refuses a room for the whole series when it is taken more than 8
times, or more than half of the times. Otherwise it says no for those days alone. It looks a year ahead.

**Left out**

- **A list of every room of the organisation**, by building or by what is in it. That is another API
  (`admin.directory.resource.calendar.readonly`), and Olo's sign-in doesn't have that permission.
- **Booking at a CalDAV server.** A room there is shown, as now.

**What a trial with a real room showed** on 2026-12-30 (`HACKING.md`)

| Question | The answer |
| --- | --- |
| Does a room answer when nobody gets mail (`sendUpdates=none`)? | Yes, within 6 seconds. It answers again when the time changes |
| Does Google write the name in the place when a program adds the room, and not its own pages? | Yes, as soon as the event is saved, behind what is there already. It takes the name out when the room goes |
| Does an account see when a room is taken that it may book? | Yes, that one did. Another organisation can have it otherwise, and then the list says “not shared” |

**Tests.** The stand-in has rooms: some that are free, one that is taken, one that takes nobody, one that
shares nothing, and one that Google replaces. They answer after a moment, by the rules above. The
trial build for a few calendars (`HACKING.md`) also has to name the one room that it may book.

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

### A whole calendar

Built on 2026-12-29, in `whole.rs` and `shape.rs`. What one sees is in `UX.md`, section 6.

With one event, somebody is looking. Here Datebook writes in a calendar that colleagues see while
nobody is. So the rule is: **it only touches blocks it made for this choice, and when in doubt it
leaves things as they are.**

**The choice** says from which calendar, into which, and whether only in working hours. It is kept in
`meta`, on this computer alone, as sets and templates are.

**The marks.** A block has `datebookBusy` as above and a second property, `datebookWhole`. (At a
CalDAV server both are lines of the event.) Only a block with both is ever moved or taken away by
itself. One that the person made for a single event has the first alone. An older Datebook knows the
first, so for it these are ordinary blocks.

**The work** is one function without side effects: from the two calendars as they are here, it says
which blocks there should be, and what differs. It runs after a round in which one of the two
calendars changed, once at every start, and once a day over everything. At rest it asks a server nothing.

It does nothing unless all of this is so:

- Changes are on, and the choice's own lock is free. So the window and the service never do it both.
- The last round of both accounts went well, less than ten minutes ago, and both calendars were read whole.
- The event has no change that still waits to be sent.

At most 20 changes go in a round, the nearest first, so what the person does in the meantime never
waits long. They go through the queue as any other change, with `none` for mail, and no block has guests.

| The event | Its block |
| --- | --- |
| Is new, or takes time from now on | Is made |
| Has another time or another repeat | Changes in place. A series keeps its block, with the days that differ |
| One day of a series is moved, declined or taken out | That day alone |
| Is cancelled, on the server's word. Is declined, set to free, or out of working hours | Goes, from today on |
| Moves to a calendar without this choice | Goes |
| Isn't here any more, and no server said why: an account that left, a calendar that can't be read, No Longer in Google | **Stays** |
| Is over | Stays |

**What was done is written down**, in a table `shown`: the event's number, the block, and the time and
repeat it was given. That tells three cases apart:

| Found | Then |
| --- | --- |
| The event changed since | The block follows |
| Only the block changed, by somebody else | It is left alone, and the card says so, as now |
| The person moved the event and its block in a window, and the event came back another way | The block follows. A window that takes a block along asks for another look |
| The block was deleted, not from here, while its event still needed it | “Not this one”: it isn't made again. (A second computer that took it away for a good reason isn't the person's wish) |

The table is made when it is first needed, as `near` was. When it is lost, the blocks are found by
their marks, and nothing is made twice.

**No second block.** Two computers can have the same choice.

- The block's ID is worked out from the event's (two hashes, 32 letters), so both would make the
  same one. The queue already takes “it exists” for done.
- Google says that it can't promise to notice an ID that is there already. So when two blocks with
  both marks stand for one event, the later one goes.
- A block that is there already, also one made by hand, is taken for the event's own.
- Colleagues who may read the calendar perhaps see the ID of a private event. Only who has the ID of
  the first event, as a guest of it does, could tell that the two belong together.

**A day too many.** One computer moves a day of a block while another lets the series begin after that
day. Then the block can keep a day that is no day of it any more. Each look finds such days by the
rule of the block, and takes them out. When the series begins later first, Google answers “not found”
for the day (seen on 2026-12-29). The next look at the block takes that change back and does
what is needed instead.

**No circle.** With both directions on, blocks would call for blocks without end. Ours never do. Another
program that does the same (Fantastical, Reclaim, OneCal) makes events that look like any other. An
event at the very time of one that already takes time there needs no block, and that ends such a
circle. The limit of 50 in a day is what is left when all of this fails. The start doesn't count,
because the person saw that number.

**From today.** `make` copies a series with its first day, so today's block for one event also fills the
months behind it (seen in the stand-in). Both will begin at the first day that isn't over, as This and
Following does.

**A refusal** is held with its event as any other, and isn't sent again by itself. Too many requests wait
as in section 4.

**What it can't do.** Nothing runs while the computer is off. The choice doesn't travel to another
computer. The person's phone shows both the event and its “Busy”, because no other program
knows that they are one.

**Tests.** The function by itself, with each row of the tables above. Against the stand-ins of both kinds:
two computers at once, an answer that is lost, a server that refuses, one that notices no double ID,
an account that disappears, another program that mirrors back, and a thousand random changes in
both calendars, after which the blocks are exactly those that should be there and nothing else was touched.
In the whole program: start, stop, Keep Blocks, Undo, one event left out, and the service alone.
And once for real, on 2026-12-29, from Fastmail into Google (`HACKING.md`).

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

A browser can be signed in to several accounts at Google, and takes the first when an address doesn't
say which. So Join opens Google Meet with `authuser=ADDRESS` (`video::join`): the account that was
invited or holds the meeting and hasn't said no, and otherwise the one that has the event in a
calendar. An event elsewhere gets it only when an address at Google is among its guests. Open in
Google Calendar says it too, with the account of that copy. Nothing by Google was found about `authuser`
with an address for these pages, but MeetingBar for the Mac opens them the same way. Other services
get their address as it is, and so does everything that is copied or printed: that is often for
somebody else.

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
built from source has only the folder there in which it was built, and `git` tells which releases are
in that source (asked on 2026-12-29). It works for whoever builds Olo, from any clone. Of the
releases for that Olo, the one with the highest number is offered, if it isn't this one. When
Olo has moved on, that is another Datebook with a number of its own. A Datebook built from source
knows no release and never looks.

**When nothing tells.** The folder can be gone, or have another Olo in it by now, or there is no
`git`. Then Olo is taken to be the one Datebook itself was built for. A Datebook for a newer one is
offered too, and Install first asks whether that release is in the person's Olo, because only they
can know. `--update` can't ask, and installs no such version.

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
| `datebook --update` | The same, and installs what is offered, but never one `for_a_newer_olo`. A window that is open goes on as the new one. It is also for a Datebook that doesn't open any more after an upgrade of Olo |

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

## 14. Fastmail and other CalDAV servers

Designed and built on 2026-12-28. What the windows say is in `UX.md`, section 15.

CalDAV is the open standard for calendars on a server. Fastmail has it, and so do Nextcloud,
iCloud and many others. Fastmail is a CalDAV server with a fixed address, so both are one piece of
work.

### 14a. Where the providers part

Today `sync.rs`, `send.rs`, `net.rs` and `people.rs` ask Google directly. They get one interface
between them and the server, with two behind it: Google, as it is now, and CalDAV.

| The engine asks | Google | CalDAV |
| --- | --- | --- |
| Which calendars are there | `calendarList` | `PROPFIND` on the account's calendar home |
| What changed in one | `events` with a sync token | `sync-collection` with a sync token, then `calendar-multiget` |
| How is this event now | `GET` | `GET`, with its ETag |
| Make, change or delete it | `POST`, `PATCH`, `DELETE` | `PUT` and `DELETE`, only over the version that was read |
| Who is busy | `freeBusy` | `POST` to the scheduling outbox, where there is one |

The rounds, the lock, waiting after an error, the queue and the question about a clash stay
above the interface, and are the same for both. The first step is to put Google behind it with
nothing else changed. Every test of today has to pass then, before any CalDAV is written.

**One form inside.** The copy, the queue and the windows know an event as Google writes it. A
CalDAV event is turned into that form when it is read (`engine/src/files.rs` does most of
that for calendar files), and a change is written into the event's own iCalendar text.
A form of our own for both would mean changing the 17 files of the engine that know Google's,
and everything in people's copies, for windows that would show the same.

| iCalendar | In the copy |
| --- | --- |
| `SUMMARY`, `LOCATION`, `DESCRIPTION`, `STATUS`, `TRANSP`, `CLASS` | The field of that name |
| `DTSTART` with `DTEND` or `DURATION` | `start`, `end` |
| `RRULE`, `RDATE`, `EXDATE` | `recurrence` |
| A part with `RECURRENCE-ID` | A changed day: an event of its own, with the ID of its series |
| `ORGANIZER`, `ATTENDEE` | `organizer`, `attendees` |
| A `VALARM` so long before the start | A reminder. Others stay in the text, and Datebook doesn't ring them |
| `ATTACH` and `URL` with `https` | A file. A meeting link among them is the video link |
| `UID` | `iCalUID`, so that an invitation in a Google and a Fastmail account is drawn once |
| `X-DATEBOOK-BUSY` | The number of a “Busy” block (section 8c) |

**The text itself is kept too.** A table `texts` has the address, the ETag and the whole
iCalendar text of each event. A change alters only its own lines in it, so what
another program wrote there survives. The table is made when it is first needed, as `near` was. An
older Datebook can then still open the copy, and passes over accounts that it doesn't know.

**A client of our own.** Olo's `crates/calendar` has the reading and writing of iCalendar,
the repeat rules and the guests, and Datebook uses those. It also has a CalDAV client, `dav.rs`,
which Datebook doesn't use:

- It sends each request itself, so the two guards couldn't look at it just before it leaves.
- A 403 for one calendar and a wrong password are the same error in it.
- It doesn't say how long a server asks to wait, nor which server mails its guests.
- It can't ask who is busy.
- It calls itself “Olo-Calendar”.

Ours is a file beside `net.rs`. The XML reader it needs, `roxmltree`, is in Olo's lock file already.

### 14b. Accounts and passwords

| Kind | The list | The password |
| --- | --- | --- |
| Fastmail | `olo_fastmail::accounts()` | `olo_fastmail::password()`, an app password |
| Other | `olo_calendar::account::own_accounts()` | `olo_calendar::account::secret()` |

Both come from Integrations and are only read. **`olo_calendar::account::accounts()` is never
called:** it can move old Fastmail entries to another list, and so writes to Olo's files and
keyring.

- A Fastmail account is used whether or not Calendar is ticked for it, as with Google. An app
  password that was made for mail alone is refused by Fastmail, and the window says so.
- In the copy, a Google account keeps its address as its key. The others are
  `fastmail:ADDRESS` and `caldav:NAME@SERVER`, with `/` written as `%2F`. The same address can be an
  account at Google and at Fastmail. Nothing that is in a copy today changes.
- Which addresses are the person's own comes from the server (`calendar-user-address-set`). When it
  names none for mail, it is the name they sign in with, if that is an address. If it isn't, guests
  aren't offered. (Radicale names the person with a path that has an @ in it, `/ada@example.org/`.
  That isn't an address for mail.)
- The password lives in memory only, and prints as `(password)`. It goes in one header, over
  `https` only. An account whose server has an `http` address isn't used, and the window says why.
  Only a stand-in on 127.0.0.1 is let through.
- A server may name another host for its calendars, as iCloud does. The password goes there too,
  because that server had it already. A request that reads follows up to four redirects. One
  that writes follows none.
- After a refused password Datebook asks nothing more of that account until the list changes, or
  someone presses Try Now. A server can lock an account after some wrong tries, and one a minute
  would get there soon.
- Datebook watches the three lists. After a change it asks a refused account again at once, and a
  server that got another address is asked there from the next round. The key of the account
  doesn't say that its address changed, so the list itself is compared.

### 14c. The sync

One request for each account gives all its calendars with their sync tokens. A calendar whose
token is still ours isn't asked for anything. A round without news is therefore one request.

| The server | What happens |
| --- | --- |
| Has sync tokens | It names what changed and what was removed. The changed events come fifty at a time |
| Has none, or forgot ours | The ETags of all events are compared, and those that differ are read |
| Stops halfway (507) | Asked again from the token it gave |
| Says 429 or 503 | Wait as long as it asks, as with Google |

A question that got no answer because the connection had ended is asked once more, on a new one.
Radicale closes its connection after every answer without saying so, and about one round in ten
failed on that. This is for reading alone: a change that got no answer goes by 14d.

The first time, the events of the six weeks around today come first (`calendar-query`), then all.

An event and its changed days are one text at the server. They are stored in one transaction, and a
changed day that is no longer in the text goes with it.

**What removes an event.** Only the server's word does, as with Google (section 4). What counts as
that here was decided on 2026-12-28:

| Answer | Result |
| --- | --- |
| The server names the event as removed, in its answer about changes | Removed |
| The event isn't in a list of everything | Asked for by itself. Nothing is removed for this alone |
| Asked for by itself: 404 or 410 | Removed |
| Asked for by itself: anything else | Kept, and asked again in the next round |
| The calendar isn't in the account's list, or answers 404 | The calendar is closed. Its events are kept, hidden |

A 404 counts only when the calendar itself answered in the same round, so it is asked first. A
server that is being repaired can say 404 to everything. A calendar that is closed is asked again
once an hour, and comes back with its events when it answers. A removed event with a change that still waits keeps the
change, and the person decides, as now.

### 14d. Changes

The queue is that of section 3. Sending an edit goes like this:

1. Read the event with its ETag.
2. Compare it with what it was before the edit. The same field changed elsewhere: ask.
3. Write the changed lines into the text that was just read.
4. `PUT` with `If-Match`. On 412, begin again, five times at most.
5. Read it back, because a server may write it in its own way.

- **A new event** goes to an address that Datebook chose, with `If-None-Match: *`. After a lost
  answer it looks there first, so there is never a second one.
- **An event's ID** is the name of its file when that has only small letters and digits, as in
  those Datebook makes. For others it is 32 letters worked out from the address. A day of a
  series has the ID that Google would give it. The engine counts on that form.
- **One day of a series** is a part with `RECURRENCE-ID`. A day taken out is an `EXDATE` line.
- **A series that moves or ends sooner.** Google drops its changed days by itself (section 5). A
  CalDAV server leaves them, so Datebook takes them out, in the same `PUT`. The question to the
  person and undo then mean the same in every account.
- **Repeats go by the standard.** Google's own ways, such as no more than 730 days, are only for
  Google's calendars (`as_google` in `book.rs`).
- **Another calendar**, also in the same account, is a new event there and then a deletion here.
  CalDAV has `MOVE`, but not every server lets it go between calendars. A series takes its changed
  days and those that were taken out along, also between two Google accounts. With guests it isn't
  offered, and a guest on one day of a series counts: the series and its days are one file there.
- **Undo after a deletion** puts the event's text back at its old address. The copy keeps it for that.
  A server that mails then invites the guests again, or tells the host the person's answer again, so
  undo asks first.
- **A time zone** goes along as `VTIMEZONE`, which the standard asks for. One with a name of its own
  is worked out from its rules, as in calendar files.
- **Notes** are plain text. A little HTML from a Google event becomes plain when the event moves.
- **From a calendar file** an event keeps its `UID`. Its `ORGANIZER` and `ATTENDEE` lines are left
  out, so nobody hears of it.
- **A calendar's name and colour**, when changed here, are kept on this computer. At the server they
  would change for everyone who shares it.

### 14e. Who gets mail

Google asks with each change whether to mail the guests. CalDAV doesn't. A server either sends
nothing, or mails by itself whenever an event with guests is saved. Its answer to `OPTIONS` tells
which: the second kind says `calendar-auto-schedule` (RFC 6638). Fastmail is of that kind.

| | A server that mails | One that doesn't |
| --- | --- | --- |
| Inviting, or changing a meeting | Asks first. Then the server mails | Not offered |
| Yes, Maybe, No | The server tells the host | Not offered |
| Save Without Mail | Not offered | Not needed |
| Deleting one's own meeting | Asks first. The guests get a cancellation | Deleted, and nobody hears of it |
| Removing someone else's | Asks. Tells the host, or not, with `Schedule-Reply: F` | Removed |

**Why there is no Save Without Mail.** The standard can keep a server quiet for one guest
(`SCHEDULE-AGENT=NONE`). But when that is added to a guest who was invited before, the server has
to send that guest a cancellation. So the quiet way would be the one that mails something false.

**What Cyrus does.** The stand-in does the same (`engine/src/standin/dav.rs`), and
`tools/caldav-servers` compares the mail of a real one with it.

| Saved at Cyrus 3.12.4 | Mail |
| --- | --- |
| A new meeting, or other words or another time for one | An invitation to each guest |
| One's own reminders, whether one is free, the same text again | None |
| Someone is added or taken off | To that person alone |
| A guest on one day of a series, whose series names no host | None, and no error either |
| One day of a series is taken out | To its guests |
| The meeting is deleted | A cancellation |
| A deleted one is put back | An invitation again. For someone else's: the answer again, if there was one |
| The person's answer | To the host. Also when it goes back to “not answered” |
| Someone else's event is deleted | “Declined” to the host. With `Schedule-Reply: F` none |

So a host goes on every part of a file as soon as someone is invited to one of its days. The kind
of server is in the `DAV:` header of `OPTIONS`, which can come in several lines, and is read from
the calendars' own folder: the server's front page doesn't say it.

**When the kind is asked.** With the first list of calendars, then once a day, and for a server that
never mails also right before each change of an event with guests. It is kept with the account
(`mails ACCOUNT` in the table `meta`), because the windows have to know what to offer.

**The guard.** Every change still says `all` or `none`. With `none`, a request to a server that
mails passes only in these cases, and the guard finds that out from the request and the text it
replaces:

- Neither text has guests.
- Nothing differs but the person's own reminders or, in someone else's event, whether they are
  shown as free. By the standard a server sends nothing for those. The trial with Cyrus checks it.
- It removes someone else's event with `Schedule-Reply: F`.

Everything else is refused. A server whose kind isn't known yet counts as one that mails. The kinds
of request that write are `PUT` and `DELETE` for a single event in a calendar the account has. A
question about busy times is a `POST` to the outbox and changes nothing. The guard knows no other.
With `all` nothing goes to a server that never mails: the guests would think that they were told.
The builds for one calendar and between two accounts (`HACKING.md`) hold for CalDAV as well.

**Other things about guests**

- When a meeting gets another time, Datebook sets its guests to “not answered”, as Google does.
- After a save, the server's `SCHEDULE-STATUS` tells for each guest whether the mail could go. A
  number that begins with 3, 4 or 5 means that it couldn't, and the card says so.
- A series and its days are one file, and the server looks at all of it. So a change of a day without
  guests asks first too when another day has some (`told` in `book.rs`).
- Removing someone else's event quietly is only for one that goes as a whole. A day that is taken
  out of a series is a change of its text, and `Schedule-Reply` isn't for that.
- A server is asked who is busy when it mails by itself, because both go through its outbox. Not
  while its password is refused: each try could be the one that locks the account.
- Guests are offered only in calendars that are the person's own. Fastmail sends nothing for a
  calendar of someone else.
- Whether an invitation from a mail gets into the calendar is up to the server. At Fastmail the
  person sets from whom (anyone, or only their contacts) and in which calendar. Google can be set to
  wait for an answer to the mail. Datebook shows what is there.
- `datebook --answer` is for a mail program that already mailed the answer. Here the server would
  mail it a second time. So for such an account it changes nothing and ends with 4, until a trial
  shows a way that doesn't.

### 14f. Reminders

- **Once, by themselves.** Olo's Calendar also reminds of these accounts. Fastmail has a tick to stop
  that, and other CalDAV accounts have none. Olo writes down which event it reminds of and when
  (`olo_protocol::calendar::Coming`, there since 2026.12.23 at least), with the event's address.
  Before Datebook rings for one of these accounts, it reads that file. If Olo rings for the same
  event at the same minute, Datebook doesn't.
- When the file isn't from today, Olo's service isn't running, and Datebook rings.
- It is read when a reminder is due, and at no other time.
- **The standard reminder.** CalDAV has none that every program knows. Each such calendar gets one
  in Datebook, 10 minutes before to begin with. It is written into each new event, so a phone
  rings too. An event that is there already rings only for its own.

### 14g. What is tested against

| | What for |
| --- | --- |
| A stand-in CalDAV server, in `engine/src/standin` | Every test and picture. Invented accounts, one kind that mails and one that doesn't, the faults of section 12, and a list of the mail it would have sent |
| Radicale, in a container | A real server that somebody else wrote |
| Cyrus, in a container | The same, with scheduling. As far as is known it is what Fastmail runs |
| An account at Fastmail | Since 2026-12-28, with `tools/first-elsewhere`: reading first, then changes in a calendar its owner names, then invitations between their own accounts |

Fedora has both as packages, also for Arm. Their containers get no way out to the network, so no
mail can leave.

Both were tried on 2026-12-28, by `tools/caldav-servers` (`engine/tests/servers.rs`):

- **Reading**: 125 events, a series with a day that moved and one taken out, a new, a changed and a
  deleted event, a token the server doesn't know, and a refused password. What is there is put there
  by requests of the test itself, not by Datebook.
- **Changing**: a new event with odd characters, another time, a text with lines of another program,
  one day of a series changed and one taken out, all of it undone, another calendar, a deletion and
  its undo, and the same field changed in two places. After each, a second copy that begins empty
  reads the same from the server.

Cyrus gives an account a calendar of its own, and Radicale begins with none. Cyrus writes the words
of `CATEGORIES:A,B` as two lines, so a text is compared by what it means there.

- **Guests**: at Cyrus every row of the table in 14e, by the mail that it would send, which a small
  program in the container writes down. Between two steps that mail stand those that shouldn't, so a
  mail too many shows in the next one. Also when people are busy. At Radicale that nobody can be
  invited, and that a meeting rings and goes.

Olo has names for other lists and another server here too: `OLO_FASTMAIL_ACCOUNTS`,
`OLO_FASTMAIL_SECRETS`, `OLO_CALENDAR_ACCOUNTS`, `OLO_CALENDAR_SECRETS` and
`OLO_CALENDAR_SERVER`. They go together, like Google's three, and the server has to be on 127.0.0.1.
A test that sets only Google's three has no other accounts: the real lists are never read then.

New tests, beside those of section 13, which run for both providers where they can:

| What would hurt | The test |
| --- | --- |
| Someone gets mail by accident | Every way to change an event with guests at a server that mails, then its list of mail |
| What another program wrote gets lost | Change each field of a text with unknown lines, and compare the rest letter by letter |
| An event disappears | A list leaves it out. A server says 404 to everything |
| A wrong password locks the account | Count the requests after a 401 |
| The password goes elsewhere | A redirect of a write, an `http` address, a search through logs and the copy |
| A reminder comes twice, or not at all | Olo's file with the event, without it, and from yesterday |
| Google's accounts change | All tests of today, unchanged |

## 15. The order of building

| Bundle | What | Meets the real accounts |
| --- | --- | --- |
| A | Accounts, sync, week, day, month, agenda, calendars and sets, the card for reading, Join, search, reminders | Reading only, after their owner agrees |
| B | New Event, dragging, editing, repeats, guests and replies, Meet, undo, the key that works everywhere | Changes in one calendar that its owner names |
| C | Finding a time, colleagues, focus time, invitations, year, the rest of section 6 in `UX.md` | The same |
| D | The interface with Google behind it, then Fastmail and CalDAV for reading: accounts, sync, days, search, reminders, the first page, the texts | An account at Fastmail, when there is one: reading only, after its owner agrees |
| E | Changes there without guests: New Event, dragging, editing, repeats, moving between accounts, blocks, calendar files, undo | The same, in one calendar that its owner names |
| F | Guests, replies, busy times and Find a Time there. The README, the pictures and `NEWS.md` | Between accounts of that one person |
| G | A whole calendar as busy (section 8c) | From a calendar with only a trial's own events into one that its owner names |
| H | Meeting rooms (section 8a) | One room that its owner names, for an event of a trial's own, freed at the end |

Each ends with a report and pictures. A and B together are the first version to
publish. D, E and F were built on 2026-12-28, and that day an account at Fastmail was read too.

## 16. What could go wrong

- **The stand-in shares our misreadings.** A first read of a real account, and a first
  change in a named calendar, compare the two.
- **An Olo release changes its kit or `olo_google`.** Each Datebook is built and tested
  against one Olo release.
- **The accounts are company accounts.** An administrator can limit apps or the API.
  The first window says what is wrong with an account, and the others go on without it.
- **Very full calendars.** The first read may take a while. It shows progress, and the
  week in view comes first.
- **CalDAV servers differ.** The standard leaves much to them, and each has faults of its own. Two
  real ones in containers show some of it. iCloud and Nextcloud stay untried until
  someone has an account there, and the README says which were tried. (Fastmail was, on 2026-12-28.)
- **A server mails where it shouldn't.** The guard goes by the standard. `tools/caldav-servers`
  runs against Cyrus with its mail caught, and compares each message with what was expected. Another
  server can do it differently, Fastmail too, though it builds on Cyrus.
- **The name.** A journal app for Mac is also called DateBook. For Olo that is probably
  no problem, but no trademark search was done.
