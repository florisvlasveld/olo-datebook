# Datebook

![A week in Datebook](docs/pictures/week.png)

Datebook is a calendar for [Olo Desktop](https://olo-desktop.com), the Linux
desktop in the spirit of BeOS. It shows your calendars at Google, at Fastmail and
at other CalDAV servers, such as Nextcloud, from several accounts at once, in Olo's
own windows and menus. It keeps a copy of them on your computer, so you can go on
without a network. What you change then goes out when the network is back.

Datebook is not created by, affiliated with, or supported by Google or Fastmail. It
isn't part of Olo either, and Olo's authors don't make it.

| | |
| --- | --- |
| ![An event and its card, in dark](docs/pictures/event-dark.png) | ![Typing a new event](docs/pictures/new-event.png) |
| An event and its card, here in dark and with the sidebar hidden | A new event shows in the week while you type |
| ![Finding a time with others](docs/pictures/people.png) | ![The year](docs/pictures/year.png) |
| Finding a time that suits everyone | The year, by how much of each day is taken |
| ![Calendars of four accounts](docs/pictures/elsewhere-calendars.png) | ![An invitation at Fastmail](docs/pictures/elsewhere.png) |
| Calendars at Google, Fastmail and another server, side by side | An invitation at Fastmail, to be answered |

## Install

Each Datebook release is built for one Olo release. Install the one for the
Olo you run (Preferences ▸ About Olo shows its version).

1. Download `datebook-VERSION-x86_64.tar.zst` from the
   [releases](https://github.com/florisvlasveld/olo-datebook/releases) for
   your Olo version. The `aarch64` archive is for an Olo built from source at
   that release's tag, since Olo's own releases are x86_64 only.
2. Unpack it and run its installer, which puts the program in `~/.local/bin`
   (or in the prefix you give it):

   ```
   tar --zstd -xf datebook-2026.12.23-1-x86_64.tar.zst
   datebook/install.sh
   ```

3. Start Datebook from Deskbar's Olo menu, under Other Applications, or run
   `datebook` in Terminal.

### New versions

Once a day Datebook looks whether there is a newer one for your Olo, and says so at the
foot of its window. Install puts it in place and goes on where you were. Nothing is
installed without that click. Calendar ▸ Check for Updates… looks at once, and Check for
Updates Automatically turns the daily look off. [What’s new](NEWS.md) lists the changes.

When you upgrade Olo, you need the Datebook built for the new release: one built for an
older Olo may not work with a newer one. Datebook sees that Olo was upgraded and offers the
right one, usually within a day. If it doesn't open any more, run `datebook --update`, or
install it as above. When you built Olo from source, Datebook asks `git` which release
is in the folder you built it in. If that doesn't tell, because the folder is gone for
example, Install asks you first whether your Olo includes the release.

### Your accounts

Datebook uses the accounts under Integrations in Olo's Preferences: Google, Fastmail
and other CalDAV servers. You don't sign in again, and it adds no accounts of its own.
The first window lists them and says which are ready.

- **The API is off.** This is for Google alone, which wants its Calendar API turned
  on for each account. Turn On… opens Google's page for that account. Click Enable
  there and come back.
- **Calendar wasn't allowed.** Sign in to that account again under
  Integrations, and allow Calendar.
- **An app password without calendars.** Fastmail makes a password for each program. Make
  one that may use your calendars, and enter it under Integrations.
- **A server without `https`.** Others could read your password on its way there, so
  Datebook doesn't use such an address.
- **Reminders.** Olo's own Calendar rings for the same accounts. For Google, untick Calendar
  under Integrations, or both ring. For the others Datebook stays quiet where Olo's Calendar
  rings, and its first window says how to have Datebook do it, with Join and Snooze.

If you want to look around first, tick Read-only in the Calendar menu. Datebook
then shows your calendars and sends no change to them.

## Use

- Click an event to open its card beside it. You read and change it there. The
  week stays usable: a click on another event shows that one. Drag the card by its bar to see
  what is under it.
- New Event (N) reads what you type: `Lunch with Mona thu 12:30 at De Kas
  /private alert 30 min`. It knows dates in English, Dutch, German and Spanish.
  Calendar ▸ New Event from Anywhere gives it keys that work in every program.
- A calendar file (`.ics`) from a mail or a web page opens as a filled-in New Event, or as
  a list when it has several, such as the matches of a season. Who is named in it is
  never invited. Datebook offers to open such files from now on; Calendar ▸ Calendar
  Files has the same choice.
- Drag over empty hours for a new event. Drag an event to move it, or its edge to
  make it longer. Escape puts everything back.
- Events at the same time lie over each other as long as you can read both
  titles, and stand side by side when you couldn't.
- The next meeting stands in the header from 10 minutes before, with Join when it
  has a video link: Meet, Zoom, Teams, Webex, GoTo Meeting or a huddle in Slack.
  Google Meet opens as the account that was invited.
- Nobody gets mail by accident. With guests, Datebook asks before it sends an
  invitation, a change or a cancellation. Google can also save without mail. A CalDAV
  server mails your guests itself or never does, and Datebook offers only what the
  server can do.
- New Event shows the day of each guest under yours, as far as they share it, and says who
  is free at the time you type.
- Find a Time (F) puts your guests' days beside yours and lists the times that
  suit everyone. A guest whose times you can't see is marked as such.
- Add ▸ Room in the card of an event, and Room in New Event, book a meeting room of your
  organisation at Google. The list has the rooms you use most, and says which are free then. When
  a room says no, Datebook tells you, and Choose Another puts another in its place.
- View ▸ Colleague… shows when somebody is busy, beside your own days.
- Event ▸ Show as Busy In puts a private “Busy” in another calendar of yours, such
  as your work calendar. It goes along when you move the event.
- A right click on a calendar in the sidebar has Show as Busy In for all its events, also those
  you make on your phone. Your colleagues then see that you are taken, and not by what. You choose
  whether it is only for your working hours, and one event can be left out.
- Sets are named choices of calendars, such as Work or Private. ⌥⌘1 to ⌥⌘9 switch
  between them, and so does the name of the set in the header while the sidebar is
  hidden.
- The two arrows in the card of a repeating event, or ⇧⌘[ and ⇧⌘], go to the one
  before it and the one after it.
- A small person on a meeting of yours says whether the guests have answered, and a
  lock that an event is private. Rest the pointer on them for the words.
- View ▸ Text Size, Spacing and Hour Height change how much fits. A pinch, or
  scrolling with ⌥, changes the height of an hour too.
- With [Tickbox](https://github.com/florisvlasveld/olo-tickbox) on the same
  computer, View ▸ Tasks from Tickbox shows your Todoist tasks between your events.
- Google Calendar's single keys work: T for today, D W M Y for the views, E to
  open, / to search. Calendar ▸ Single Keys… lists them all.
- ⌘← and ⌘→ go back and forward by what shows, such as a week. ⌥← and ⌥→ go by a day.
- Edit ▸ Undo takes back your last change, also after it was sent.
- What you move or take back glides to its new time, so you see where it went. View
  ▸ Animations turns that off, and so does Reduce motion in Olo's Preferences.

A small service starts with Datebook and again at each login. It shows
reminders, with buttons to join the meeting or to be reminded again, and tells
you about new invitations. It also keeps the copy up to date while no window is
open. Calendar ▸ Reminders turns the reminders off.

When a server refuses a change, the event says so and keeps the change until you
retry or discard it. When somebody changed the same thing elsewhere, Datebook
shows both and asks which one to keep.

Datebook speaks the languages Olo speaks. Someone who knows a language better
than its translation does is welcome to correct the file in `app/words`.

## In Terminal and in scripts

```
datebook --print                    today's events, as JSON
datebook --print 2027-01-11 2027-01-17   those of a week
datebook --add "Dentist thu 14:30 at Kade 12"   adds an event; it invites nobody
datebook --free 1h mona@example.com   when you both have an hour
datebook --answer yes UID --account sam@example.com   keeps an answer you mailed; it sends none itself
datebook --new --title "Room 12/3" --at 2027-01-18 --guest mona@example.com   opens New Event with these; it invites nobody
datebook season.ics                 opens a calendar file
datebook --show 2027-01-14          opens a day or an event
datebook --sync                     talks with the servers of your accounts once
datebook --check-update             asks GitHub for a newer Datebook, as JSON
datebook --update                   the same, and installs it
```

`datebook --help` has the rest.

## What isn't there yet

- At Fastmail and other CalDAV servers there is no Google Meet, no colour for a single
  event, no note with an answer, and no focus time, out of office or working location. The
  standard has no place for them.
- A meeting with guests stays in its calendar when that is at a CalDAV server. When the
  server sends no invitations, Datebook shows such a meeting, can remind you of it and
  delete it, and changes nothing else about it.
- A calendar's name and colour that you change at a CalDAV server's account change on this
  computer alone.
- Files from Google Drive can be opened from an event, and not added to one.
- Google has no way for a program to make a booking page. You can keep the links
  of the ones you made on the web.
- The “Busy” blocks of a whole calendar follow within a few minutes, and only while your computer is
  on. The choice stays on that computer. Your phone shows both the event and its block.
- An event that Google made from an email, such as a flight, can't be moved or rewritten, because
  Google refuses that. You can change a duplicate.
- Focus time, out of office and working locations need an account of an
  organisation. Google gives them to no one else.
- The list of meeting rooms has the ones in your events of the past year, and those whose calendar
  you added in Google Calendar. Olo's sign-in can't ask for all of them, so paste the address of
  another one. At a CalDAV server a room is only shown.
- A whole-day event rings only for reminders you added to it. Google tells no
  other program about the standard ones that its own apps use.
- Datebook is new. It was tried with two real accounts, also with invitations and
  replies between them, and one meeting room. A whole calendar as busy was tried from
  Fastmail into Google.
  The other directions, a “Busy” block for a single event, and moving an event to
  another account were only tried with a stand-in server.
- CalDAV was tried with an account at Fastmail, also with invitations and replies between it and
  Google, and with two servers, Radicale and Cyrus. If something goes wrong at another one, please
  say so.

## What is kept, and who is told

- The copy of your calendars is in `~/.local/share/datebook`, and Datebook's
  settings are in `~/.config/datebook/settings.json`.
- Olo keeps your sign-ins and passwords, in the login keyring. Datebook reads them
  there, and uses each only with the server it is for.
- The times of colleagues and guests are asked when you want to see them, and never
  written to the disk. The account that the event is in is asked first, and your other
  accounts only for those it can't see.
- Show on the Map opens the place in your browser.
- To look for a new version, Datebook asks GitHub for its public list of releases. GitHub
  sees that a computer with your address on the internet asks, and nothing about you or your
  calendars. Calendar ▸ Check for Updates Automatically turns that off.
- Nothing else goes to anyone but the servers that keep your calendars.

## What it can't change

Datebook runs beside Olo's own programs and can't change them:

- **No clock or calendar in Deskbar.** What Deskbar shows comes from a fixed list
  of Olo's own apps.
- **No changing its keys in Preferences.** Olo's keyboard profiles know only
  Olo's own apps.

## Uninstall

Run the uninstaller from the folder you unpacked:

```
datebook/uninstall.sh
```

Your calendars stay where they are kept. The copy stays in `~/.local/share/datebook`,
because it may hold changes that were never sent. Delete that folder if you no
longer need it.

## Building

`tools/build v2026.12.29` builds Datebook against that Olo release, or a later one.
[docs/HACKING.md](docs/HACKING.md) has how the build works and how to test,
[docs/DESIGN.md](docs/DESIGN.md) how the app works inside, and
[docs/UX.md](docs/UX.md) what each window does.

## Licence

MIT, as Olo is. Datebook is built from Olo's crates, so each archive also
carries Olo's licence, as `LICENSE-OLO`.
