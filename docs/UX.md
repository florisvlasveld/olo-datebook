# Datebook: the windows

The pictures are of the program itself, in Olo's Classic look. Every name and event is
invented. Sizes are in points.

## 1. The choices

1. **The week fills the window.** No box, no tab strip, no empty preview pane.
2. **Pale events with a strong edge.** The edge has the calendar's colour. A
   reply that is still missing, a maybe and a past event each look different, also
   without colour.
3. **The sidebar has a small month and one list under it**: Agenda, or Calendars.
4. **A click opens a card beside the event.** You read and edit in the same card.
   There is no second, larger form.
5. **New events are typed.** The event appears in the week while you type.
6. **The next meeting stands in the header with Join**, from 10 minutes before.
7. **Nobody gets mail by accident.** Datebook asks before it sends an invitation,
   a change or a cancellation.
8. **Finding a time with others is part of it**, and came last (section 6).

## 2. The main window

![The week](pictures/week.png)

It opens at 1180 × 780. The header is 46 high, the sidebar 208 wide and an hour
48 high.

### Header

All words of the header stand on the line of the words on its buttons, whatever their size.

The month and week number, then the next meeting, ‹ Today ›, Day Week Month Year,
search and New Event. Search is a button while the sidebar shows, and a field while it is
hidden (section 10). The next meeting shows from 10 minutes before its start until 5
minutes after. Join is there when it has a video link. When two start together, the
one you accepted comes first.

While the agenda doesn't show, a count beside the search tells how many invitations wait
for an answer. A click opens their list, and another closes it. Without invitations there is
no count, and in a narrow window Join comes before it.

While the sidebar is hidden, the set of calendars in use stands behind the week's number,
as long as there is more than one to choose from. A click opens the menu with all of them.
When the room gets short, “Everything” goes first and any other set last: that one explains
why something doesn't show.

### Sidebar

The small month has up to three dots under a day, in the colours of that day's
calendars. A click goes to a day, and dragging over days shows exactly those. The
band is what the main view shows. The numbers of the weeks are at the left, and a click on
one shows that week. In a sidebar too narrow for both, the days have all of the room.

**Agenda** lists what is left of today, then the days after it. A click selects the
event in the week and opens its card. Events of whole days are labels under the name of the
day, beside each other where they fit, so four of them don't take four rows. A task keeps
its row, with the box to tick.

**Calendars** groups them by account. An account has a name of your own choosing,
such as “Private”. A click on the square shows or hides a calendar. A right click
has Show Only This, Colour, Rename, Reminders and New Events Go Here.

The menu above the list holds **sets**: named choices of calendars, such as Work,
Private or Everything. ⌥⌘1 to ⌥⌘9 switch between them.

### The week

- It opens just before the first event of the days that show, or an hour before now when
  that is earlier. The present time is always in view.
- Hours outside working hours and the weekend are slightly darker.
- View ▸ Days shows 1 to 14 days, View ▸ Start on Today keeps today at the left,
  and View ▸ Hide Weekends leaves out Saturday and Sunday. That is for the week alone: the
  other views always have them, and the menu greys it out there. Days picked in the small month
  show as they were picked, with their weekend.
- A second time zone can stand beside the hours.
- All-day events are above the hours, up to four rows, then “3 more”.
- Scrolling sideways or a swipe moves by a day. With hidden weekends Monday comes after Friday.

### How an event looks

| Event | Look |
| --- | --- |
| Accepted, or your own | Pale fill, solid edge |
| Not answered | No fill, dashed outline |
| Maybe | Striped fill |
| Declined | Hidden. With View ▸ Declined Events: struck through, no fill |
| Past | Paler, quiet text |
| Selected | Solid colour |
| The same event in two calendars | One event, its edge in both colours |
| Shorter than 20 minutes | One small line |

Text is the title, then the start time and place if there is room. A long place goes on in
the lines under it, four at most. An address on the web stays on one line.

Small signs stand at the bottom right, or at the end of an event of one line. They give way
to the title and the time.

| Sign | Means |
| --- | --- |
| A camera, headphones or another kind | The meeting has a video link, or it is focus time, an absence and so on |
| A person with ? | Your own meeting, and not every guest has said yes or no |
| A person with ✓ | Your own meeting, and every guest has answered |
| A person with ✕ | Nobody else comes, also when somebody else holds it |
| A lock | Private: who may see your calendar doesn't see this |

In a meeting that somebody else holds, the replies of the others are not yours to chase, so
it has no sign for them. A meeting that is over has none
either, nor one whose guests haven’t been asked yet.

**Two events at the same time**, after Fantastical:

| The later one starts | What happens |
| --- | --- |
| Low enough to leave the earlier title readable | It lies over the earlier one, 8 points further right, and keeps the rest of the width |
| Too soon for that | They stand side by side, and each title gets two lines |

The limit is the height of one line of text, so it moves with the height of an hour.
At 48 points an hour, that is 24 minutes. The event on top has a solid ground and a
gap of 1 point around it. The one underneath writes only in the part that shows.

### By hand

| Do this | Result |
| --- | --- |
| Drag over empty hours | A new event there, with its card open and the title ready to type |
| Drag over days in the all-day row | An all-day event |
| Drag an event | Moves it in steps of 15 minutes, and it says “15:45 to 16:45” as it goes. ⌥ makes a copy |
| Drag its top or bottom edge | Changes start or end |
| Drag it to a day in the small month | Moves it there at the same hour |
| Double-click | Opens the card with the title ready to edit |
| Right click | Reply, Colour, Duplicate, Move to Calendar, Copy Link, Delete |
| Escape during a drag | Everything is as it was |

An event you can't change doesn't move. A tip says why: “Only Mona can move this.”

### Month

![The month](pictures/month.png)

Weeks scroll without end. Longer events are bars, the others a line with a dot and
the start time. “2 more” opens that day's list over the cell. Dragging moves an
event to another day at the same hour. A double-click on a day opens it in Day.

### Year

![The year](pictures/year.png)

Twelve small months with the numbers of the weeks. A day is shaded by the hours that are
taken: from one hour, from three, and from five and a half. Under an hour it stays as it
is, or a short meeting every morning would shade the whole year. A line under the days is
something of whole days, so a trip is one stretch. What comes back every week or
month has no line, only what is there once or once a year.

The tip of a day says how much is taken and names the events. A click opens that week,
and a click on a month's name that month. The arrows go from day to day, Return opens the
week. In a small window the months scroll, and it opens at the month you were in.

### Day

One day, with its list at the right when the sidebar is hidden or shows the calendars.
(Beside the agenda, the list would say the same twice.) An event that is open has that
panel, after Fantastical, so its card covers nothing. Closing it brings the list back, or
gives the hours their width again. With View ▸ Side by Side each calendar set or
account has a column of its own, so work stands beside private.

## 3. The event card

![The card beside its event](pictures/event.png)

The card is 336 wide and stands beside its event, at the side with more room. One as wide
as the week has it over its end, and in Day it stands in the panel at the right. The
week stays bright and usable: clicking another event shows that one in the card.
Escape, the cross or a click on an empty place closes it.

You move the card by its bar at the top, to see what is under it. It stays within the window, and
stays where you put it for as long as it is open, also when you go to the next of its series. The
card of another event stands beside that one again. Escape while you move it, or a double-click on
the bar, puts it back. (Asked on 2026-12-28.)

Only lines with something in them show. A plus at the foot of the list adds Place,
Guests, Video, Reminder, Repeat or Notes. A click on a line edits it there. Files can
be seen and opened, not added: that takes access to Google Drive.

| Line | What it does |
| --- | --- |
| Calendar | Moves the event to another calendar, also in another account |
| Time | The date field from New Event: type “fri 9-10:30”, or use the small month |
| Overlap | Appears when another shown event is at the same time, in any account |
| Video | Join, and a button that copies the link. Finds Meet, Zoom, Teams, Webex, GoTo Meeting and huddles in Slack, also in the place or notes, inside the link of a mail filter, and without `https://`. Google Meet opens as the account that was invited, and otherwise as the one whose calendar has the event. The copied link says nothing of an account |
| Place | A click edits it. The button beside it opens the browser's map |
| Guests | Name, reply and the note they sent. Type a name to add one |
| Reminder | As many as Google allows. “10 minutes before”, “1 day before at 9:00”. When an event becomes a whole day, each comes at 9:00 as many days before, and one at least |
| Repeat | Every Day, Weekday, Week, Month, Year, or Custom…. For a month that is the same day or weekday, or the last. It offers no day 31 and no fifth Friday, because not every month has them. Its two arrows go to the one before and the one after |
| Notes | Links work. A click edits, and Return makes a new line |

**All day.** An event that becomes a whole day here and gets hours again has the old ones, with its
old reminders. One that never had hours begins at the next half hour and keeps its days.

**From an email.** What Google made from an email in Gmail, such as a flight, can't be moved or
rewritten: Google refuses that. Its colour, reminders and Private can change, it can be deleted, and
a duplicate is an event as any other.

**Replying.** Yes, Maybe and No are at the foot, only for an event you are invited
to. Add a note sends a few words with the reply. A reply goes from the account that
was invited.

**When it is saved.** Each line is saved when it is done: with Return, or by going to
another one. (In the notes Return makes a new line.) Escape leaves it as it was. A title and
a place are one line: a pasted address of several gets commas. A new event waits for
Add Event. With guests, the foot has Send Changes, Save Without Mail and Revert, and Return does
nothing by itself. The tip on Save Without Mail says: “Guests who don’t use Google may not see
the change.”

**The blue button.** What is left to do is the filled button at the foot: Add Event, Invite 3
People or Send Changes, and in Find a Time also Save. ⌘Return does it, and it is in the Event
menu with those words. When it is pressed from a field with a name that isn't a guest yet, or a
time that can't be read, that comes first, as with Return, so nobody misses the mail. There is one
such button in a window at most. The ring of Olo's own buttons says that Return presses one, as in
New Event, and dialogs keep that. New Event at the top is neither: it only opens something. The
apps that go with Datebook have it the same way.

**A repeating event** asks once: This Event, This and Following, or All. In someone else's
series This and Following isn't offered, because only they can end or split it.

**Moving to another account** makes a new event there and deletes the old one. With
guests it isn't offered, because they would get a cancellation.

## 4. New Event

![Typing a new event](pictures/new-event.png)

N, ⌘N, or keys you choose that work in every program (Calendar ▸ New Event from
Anywhere). The desktop places the window, over the middle of the main one. The event
also shows in the week while you type.

- Words it understood turn blue. A click on a blue word makes it ordinary text.
- The fields below fill along. A click on one changes it.
- The strip shows that day, also when the main window is closed.
- Behind the time it says “You’re free” or “Overlaps Dentist”.
- With guests the strip has your day at the top and each guest's day under it, with the new
  event through all of them. Behind each name stands “free”, “busy” or “not shared” for that
  time. Rest the pointer on it for what they have, when they share that.
- “With Mona” offers to invite Mona Visser. It never does so by itself.

![New Event with guests](pictures/new-event-guests.png)

A guest's day comes from the same question as in Find a Time. Only guests are asked about, not
somebody whom the line offers to invite. Where a day isn't known, that part says why and isn't
white, so that it never looks free: “doesn’t share busy times”, “Google can’t be reached.”, or
“Asking Google…” when it takes more than half a second. There is room for eight guests.
With more, those who share nothing have no part in it, and at its foot stands how many more there are.
Working hours don't count here. Find a Time does look at those.

| Typed | Read as |
| --- | --- |
| thu 12:30, tomorrow 9-10, 14 jan, next week | When. English, Dutch, German and Spanish |
| thu to fri, 14-16 jan | Several whole days |
| for 2 hours, until 16:00 | How long. Without it, your standard length in Google |
| every monday, every 2 weeks until june | Repeat |
| at De Kas, bij De Kas | Place |
| /private | Calendar, by its name or its account's |
| mona@harbour.example | Guest |
| alert 30 min | Reminder |
| https://… | Video when it is a meeting link, otherwise notes |

An event of whole days leaves you free unless you say otherwise, as in Google's own
calendar. In the card of an event in a later week, “fri” is the Friday of that week, and
“22” the 22nd of that month.

Return adds the event. ⌘Return adds it and opens its card. In one of the fields below,
Return only closes that field. With guests the button says Invite 2 People, and Save
Without Mail stands beside it. The calendar is the one you used last for that account's set,
and the row shows it before you add.

### From a calendar file

A file (`.ics`) from a mail or a web page opens in Datebook, by a double click or with
`datebook FILE`.

- **One event** opens as New Event, filled in, with the calendar to choose. Nothing is
  anywhere before Add Event. What is typed behind its title, such as another time, counts
  as always.
- **Who the file names** stands behind Guests with “not invited”. Nobody gets mail. For an
  invitation it says that adding it doesn’t answer it.
- **An event that is there already** opens itself, with its card. When it is there at
  another time, New Event says so, with a link to it.
- **Several events**, such as the matches of a season, stand in a list with a tick each and
  one calendar for all. Those that are there already are grey, without a tick. Up, down and
  Space work, and ⌘A ticks all or none. They go in as one step, so one Undo takes them back.
- **A file with nothing to add** says why: it can’t be read, it is empty, it is an answer to
  an invitation, or its event is cancelled. Over 500 events Datebook sends you to Google’s
  own import.
- With Read-only on, both windows show what is in the file and add nothing.

## 5. The first start

![Your Google accounts](pictures/welcome.png)

| Account | What it says |
| --- | --- |
| Ready | “5 calendars, 412 events” and a tick |
| The API is off | “The Google Calendar API is off for this account.” with Turn On… |
| Calendar wasn't allowed at sign-in | “Olo may not see this account’s calendars.” with Open Integrations |
| None | “Olo has no Google accounts yet.” with Open Integrations |

Colours, names, the first day of the week, the standard length and what is shown
come from Google. After that they are Datebook's own, except a calendar's name and
colour, which stay the same as in Google.

Each account can have a project of its own at Google, and those often have the same
name, “Olo Desktop”. So Turn On… opens the page of that account's own project.

Read-only starts unticked, except in a build that asks for it (`docs/HACKING.md`). The page
only mentions it while it is on.

## 6. With other people, and the rest of the second version

### Finding a time

![Finding a time](pictures/people.png)

Find a Time in the card, Event ▸ Find a Time… or F opens this in the place of the sidebar
and the days. It works on the open card, also of an event that isn't made yet.

- Each guest has a column. Your own has all your accounts. Grey is busy.
  A title shows only if that person shares it with you.
- The list at the left has the times in two weeks when everyone is free, then those that
  suit all but one, with the reason: “Mona is busy”. Next Free Time goes through them.
  Look Further goes on after the two weeks.
- A time is within everyone's working hours. Google tells the hours of a colleague who
  shares details with you. For the others Datebook uses yours.
- A guest whose times can't be seen has “not shared” beside the name, and doesn't count.
- A click in the hours puts the event there. Back to the Event, with This Time keeps it.
  Escape puts everything back. Nobody hears of anything before you send it.

### Meeting rooms

Approved on 2026-12-30 and built that day.

At Google a room is a guest with an address of its own. It answers by itself, within seconds: yes
when it is free and you may book it, and otherwise no. Here a room has a line of its own, with a door.

**Choosing.** Add ▸ Room in the card, and the row Room in New Event, open a field with a list
under it. First come the rooms you use most that are free then, each with how many people fit and
what it has, then the others: “taken until 14:30”, or “not shared” when Google doesn't say. Typing
looks through all the names, and Return takes the marked one. A room that is taken can be chosen too,
because its answer is Google's to give. For a series it says “taken 2 of 8 times”.

**Which rooms.** Those in your events of the past year, and the room calendars that you added in
Google (Other calendars ▸ Browse resources). The address of any other room can be pasted, here or
under Guests. Each account has its own rooms. Room is only offered for an organisation's account,
because Google has rooms for no one else. When no room is known, the field says how to add one.

**On the card**

| The room | Its line |
| --- | --- |
| Said yes | Its name, with a tick |
| Hasn't answered yet | Its name, with the sign of a guest who hasn't |
| Said no, and there is no other | “HAR-1-Quay Room said no” in amber, with Choose Another |
| Said no, and another said yes | Its name, quiet, with a cross |
| Is taken at a new time that wasn't sent yet | “HAR-1-Quay Room is taken until 15:30” in amber, with Choose Another |

- The cross under the pointer takes a room off, and a right click has Remove Room and Copy Address.
- Choose Another puts one room in the place of the other. That is one step for Undo.
- Google writes the rooms that said yes in the event's place too. The line Place then only shows what
  else is there, such as an address, and typing there leaves the rooms alone.

**Who gets mail.** For a room alone nobody is asked anything, as for an event without guests. With
guests, a room is a change as any other: Send Changes or Save Without Mail.

**When a room says no** to an event of your own that is still to come, a notification says so:
“HAR-1-Quay Room said no”, “Cover meeting, tomorrow at 14:00. It has no room now.”, with Show and
Choose Another. It waits three minutes, because Google may find another room by itself.

**In New Event** “at Quay Room” is a place, as always. When you have a room with that name,
the row Room offers to book it, and says whether it is free. It never does so by itself. A
room has its day in the strip, as a guest has.

**In Find a Time** a room has a column, with a door in the place of a letter. A time when
everyone is free is one when the room is free as well. Working hours don't count for a room.

**A room's own calendar**, when you show it, isn't your time. What is in it no longer counts
for “Overlaps”, “You’re free” and Find a Time, unless you are in it yourself.

### Colleagues beside your own days

View ▸ Colleague… or Add a Colleague under Calendars asks for a name or address. In the
week each has a narrow lane at the right of every day, and in Day a column. The list is
Datebook's alone, on this computer. A click on a name shows or hides it, and a right click
offers New Event with Mona…

### Invitations

“1 invitation to answer” stands at the top of the agenda while there is one. It opens a
list with everything you haven't answered, with Yes, Maybe and No at each and a word on
what it crosses. Go ▸ Unanswered Invitations, I and the count in the header open it too.

### Focus time, out of office and working location

Calendar ▸ New Status, or the kind at the top of New Event, and the words “focus”, “out of
office” and “working from home”. Only an organisation's main calendar has them, so the menu is
only there with such an account. Focus time and an absence decline nothing unless you
choose it, because declining sends mail to others. The field for their message says so:
“People get this when their invitation is declined.”

What Google doesn't take isn't offered. An absence and a working location have no notes and
no place, and focus time of more than a day can't make Google Chat quiet.

Over the strip of the day a whole day is a line, so that what is already in the day stays to be
seen.

“Office mon to wed” and “home every monday and friday” are one line to type. At Google they are
an event for each day, or a series for each day of the week, because a working location for
whole days stays on one weekday there. So a change is for one of them. A whole day in a
series can be moved, changed or deleted by itself. “Home every month” isn't possible, and New
Event says why.

### Shown as busy at work

Event ▸ Show as Busy In puts a private “Busy” in another calendar of yours. It has no
title, place or guests of the event. It goes along when you move, change or delete the
event here, and a series has one block for the whole series. In your own window the two
are one event. When another program moved only one of them, the card says so and has a
button that puts the block right.

### A whole calendar shown as busy

![A calendar's menu](pictures/shows-busy-menu.png)
![The question before it starts](pictures/shows-busy.png)

A right click on a calendar in the sidebar has Show as Busy In too, with the same calendars: the main
ones of your other accounts. A tick there is for all its events, also those you make on your phone
next week. Datebook asks first:

> Colleagues see a private “Busy” in sam@harbour.example at the times of “Main calendar”, and
> nothing else of its events.
> ☑ Only in my working hours (Monday to Friday, 09:00 to 18:00)
> 2 events from today on, and each new one. Nobody gets mail.
> Cancel, **Show as Busy**

The number follows the box: without it, that is 5 events here. The hours are those Google has for you, as in Find a Time.

| Gets a block | Gets none |
| --- | --- |
| What takes your time | What shows as free, as most whole days do |
| Your own events, and invitations you answered with Yes or Maybe | Invitations you answered with No, or not yet |
| From today on, however far ahead. A series has one block, that begins at its first day to come | What is over |
| With the box ticked: what is in your working hours for a part at least. Of a series by the month or the year all days count as soon as one does | Evenings and weekends |
| | An event that the other calendar has itself, or that is at the very time of one that already takes your time there, for a year ahead |
| | Focus time, absences, working locations, and blocks |

The block goes along with its event, wherever that changes: moved, made shorter, repeated otherwise,
declined, set to free, deleted. It does so within a few minutes, as long as this computer is on.
**While it is off nothing happens**, and Datebook catches up later. In your own window an event and
its block are one, as they are now.

**Not this one.** Untick Show as Busy In for one event, or delete its block in the other calendar. It
stays away, also when the event changes later. The tick brings it back. So does an event that needed
no block for a while, because it was free or out of your working hours, and needs one again.

**Stopping.** Untick the calendar. Datebook asks whether the blocks from today on go too, with
Cancel, Keep Blocks and **Stop**. Those of the past stay.

**Undo** takes back the start, with all its blocks, and the stop. What follows by itself later is no
step of Undo: ⌘Z only takes back what you did.

**When something is wrong.** The line at the foot of the window says it once, not once for each event:

| State | Line |
| --- | --- |
| The other calendar refuses blocks | “Google refused 3 “Busy” blocks in sam@harbour.example.” with Show, which says why and has Discard and Retry. None is tried again before its event changes or you choose Retry |
| More than 50 blocks in a day would come, move or go by themselves | ““Main calendar” would change 63 “Busy” blocks in sam@harbour.example.” with Stop… and Continue. Until then nothing happens |
| One of the two accounts can't be reached, or has left Integrations | No line of its own. The blocks stay as they are |

Both directions can be on at once, one for each calendar. A block never gets a block.

### Templates and the booking page

- Event ▸ Save as Template… keeps an event without its day. Calendar ▸ New From
  Template ▸ opens it as a new event on the day in view. The list is Datebook's alone.
- Calendar ▸ Copy Booking Link keeps the links of booking pages you made on the web.
  Google has no way to ask for them, so each is pasted once.

### Tasks from Tickbox

![Tasks beside events](pictures/tasks.png)

Only when Tickbox is on this computer, and off until you tick it: View ▸ Tasks from
Tickbox, or Tasks under Calendars.

- A task with a time stands in the hours, as long as it is, or half an hour. It has a box
  in the colour of its priority and no ground.
- The other tasks of a day are one line, “3 tasks”. A click lists them, the most urgent
  first.
- Opening one opens it in Tickbox. Datebook changes no tasks, and they take no time in
  Find a Time, the year or a warning about an overlap.
- Someone else's tasks and finished ones don't show.

## 7. Reminders

A reminder is an Olo notification. It comes with the window closed too.

| Kind | Text | Buttons |
| --- | --- | --- |
| With a video link | “Design review” “14:00, in 10 minutes. Room 2” | Join, Snooze |
| Without | “Dentist” “14:30, in 10 minutes. Kade 12” | Show, Snooze |
| Several missed | “3 reminders while you were away” | Show |
| New invitation | “Joost invites you to Plan the spring fair” | Yes, No, Show |

Snooze offers 5 minutes, 1 minute before the start, and at the start. An event in
two calendars reminds once. Declined events don't remind.

## 8. When something is wrong

One line at the foot of the window, 30 high, only while it applies.

| State | Line |
| --- | --- |
| Offline, nothing waiting | “Offline. Last synced at 14:05.” |
| Offline, changes waiting | “Offline. 2 changes go out when you’re back.” |
| One account fails | “Harbour Studio: Google can’t be reached. Trying again in 1 minute.” with Try Now |
| Sign-in no longer accepted | “Harbour Studio: sign in again.” with Open Integrations |
| Changed elsewhere meanwhile, also while you typed | “Design review” was changed elsewhere too. With Show |
| Refused | “Google refused 1 change.” with Show |
| Read-only | “Read-only. Changes are off.” with Turn Off… |
| A new Datebook | “Datebook 2026.12.25-6 is available.” with Later, What’s New and Install. Comes before Read-only, which can stand there for good |
| A new Datebook, and nothing tells whether this Olo is the one it was made for | The same line. Install asks first, see below |
| Check for Updates… is asking | “Asking GitHub…” with Stop |
| The new Datebook comes | “Getting Datebook 2026.12.25-6… 40%” with Stop, then “Installing Datebook 2026.12.25-6…” |
| It didn’t work | “Datebook 2026.12.25-6 couldn’t be installed: the disk is full. Nothing was changed.” with Later and Try Again |
| Another app opens calendar files | “Calendar files open in StyledEdit.” with Don’t Ask Again, Not Now and Use Datebook |

A refused change stays with its event, with Google's reason and Retry or Discard
Change. A conflict shows both versions and asks which to keep. The other accounts
keep working when one fails.

A new Datebook and calendar files are offers. They come only in a window with room for their
buttons. What the person asked for (asking, getting, installing) goes before everything else in
this line, as it is over in a moment.

For calendar files, Not Now is until Datebook opens again. Calendar ▸ Calendar Files has the
same choice, and Check When Datebook Opens turns the question off and on. It is about files
alone: the clock's menu and Deskbar go on opening Olo's own Calendar.

For a new Datebook, Later is until the next day. Calendar ▸ Check for Updates… always answers, in an
alert, and Check for Updates Automatically turns the daily look off and on. A Datebook that was
built from source never looks, and has neither. Datebook never installs anything by itself, and
sends no notification for it. After Install the window comes back as it was, as the new version. The
buttons stand as in that alert, with what goes on at the right, and so do those for calendar files.
Stop then comes in the place of Install, and Olo itself lets the second half of a double click go by
there.

An Olo that was built from source is known by its source (`docs/DESIGN.md`, section 9b), so nobody is
asked anything. Only where nothing tells does Install, at the foot and in the alert, ask first: “Does
your Olo include release 2026.12.30?” and under it “Datebook 2026.12.30-1 is made for it. Datebook can’t
tell, because your Olo was built from source. Without that release, Datebook may not work properly.”
The buttons are Install and Cancel. Return, Escape and closing the alert are all Cancel, and Cancel
leaves the line as it was. The words and buttons are those of `SPEC.md` in `olo-app-update`, which this app shares with
four others.

## 9. Undo

⌘Z undoes each step: making, moving, editing, replying and deleting.

An event without guests is deleted at once, and the change waits 10 seconds before it
goes to Google. Undo within that time leaves no trace. After it, undo asks
Google to bring the event back. An event with guests asks first: “Delete and tell 4
guests?”.

Removing someone else's event tells them that you aren't coming. Undo brings it back with
the answer it had, and tells them that too.

## 10. Menus and keys

- **Calendar**: About, Check for Updates…, Check for Updates Automatically, Keyboard
  Shortcuts…, Single Keys…, New Event… ⌘N, New Status ▸, New From Template ▸, New Calendar…,
  Copy Booking Link, Sync Now ⌘R, Accounts…, Reminders, Invitations, New Event from Anywhere ▸,
  Calendar Files ▸, Read-only, Close ⌘W, Quit ⌘Q
- **Edit**: Undo ⌘Z, Redo ⇧⌘Z, Copy ⌘C, Duplicate ⌘D, Delete… ⌘⌫, Find… ⌘F
- **Event**: Open ⌘O, Join ⌘J, what the blue button does ⌘Return, Find a Time…, Reply ▸, Move to
  Calendar ▸, Colour ▸, Show as Busy In ▸, Save as Template…, Copy Link, Copy as Text, Open in
  Google Calendar. A repeating event also has Previous Occurrence ⇧⌘[ and Next Occurrence ⇧⌘]
- **Go**: Today ⌘T, Back ⌘[, Forward ⌘], Go to Date… ⇧⌘T, Next Meeting, Unanswered
  Invitations
- **View**: Day ⌘1, Week ⌘2, Month ⌘3, Year ⌘4, Days ▸, Start on Today, Hide Weekends,
  Declined Events, Tasks from Tickbox, Side by Side, Colleague…, Time Zone…, Text Size ▸,
  Spacing ▸, Hour Height ▸, Animations, Sets ▸ (⌥⌘1 to ⌥⌘9), Show Sidebar ⌘S

Google's single keys work too: C or N new, T today, J and K forward and back, D W M Y
for the views, G go to a date, E open, F find a time, I invitations, / search, Z undo,
R sync, ? all keys. In Datebook N makes a new event. In Google it goes forward, as J
does.

Arrows go from event to event, Return opens the card and Tab goes through its lines.
⌘← and ⌘→ do what Back and Forward do: a day, a week, a month or a year, by what shows.
⌥← and ⌥→ go by a day in the week and the day, as a swipe does, and do nothing in the
month and the year. In a field all four move the caret.

![A search while the sidebar is hidden](pictures/found.png)

Search (⌘F or /) looks at titles, places, guests and notes in every calendar, offline.

- What it found takes the agenda's place in the sidebar. While the sidebar is hidden it is
  in a list at the right, under the field in the header, and the days stay beside it. The
  list comes with the first letter and goes with the last.
- In the week and the month, events that weren't found lose their colour.
- Up and down in the field go through the list, with the days along. Return opens the card.
  Escape ends the search.
- In a window too narrow for the field in the header, that keeps the button, and the field
  is at the top of the list. Without room for seven days beside the list, it lies over them.

The invitations to answer use the same place.

## 11. Text size, spacing and the height of an hour

Three choices in the View menu, each by itself:

| Choice | Steps | Starts at |
| --- | --- | --- |
| Text Size | 11 to 16 points. Bigger Text ⌘+, Smaller Text ⌘−, Usual Text Size ⌘0 | 12 |
| Spacing | Compact, Standard, Roomy | Standard |
| Hour Height | Taller Hours, Shorter Hours, Usual Hour Height. Also a pinch, or scrolling with ⌥ | What suits the other two: 48 at the start |

The first two have the names and steps of Tickbox. They change the sidebar, the week,
the month, the agenda and the card.

- Olo's menus, buttons and dialogs are always 12 points, in every app.
- Edges, lines and the gaps between events stay as thin as they are.
- A zoom keeps the hour under the pointer where it is.
- An hour is never lower than two lines of text need, so that half an hour shows its
  title. It is 160 points at most.
- The sidebar is as much wider as the text is larger, until somebody drags its edge.
- Larger text moves the limit for overlapping events (section 2): they stand side by
  side sooner.
- In the month, taller lines mean fewer events in a day and a higher number in
  “2 more”. Nothing is cut in half.

## 12. Narrow and tiled windows

![A narrow window](pictures/narrow.png)

| Width | What shows |
| --- | --- |
| 900 and more | Sidebar and seven days |
| 640 to 900 | Seven days without the sidebar. ⌘S lays it over the week |
| 480 to 640 | Three days |
| Under 480 | A strip with the week, and the agenda. The month's name opens the small month |

In a window too low for the small month and a list, the sidebar shows the list alone.
Under 640 the card fills the window below the menu bar. Olo's smallest tile is 417 ×
257. There the strip and three or four rows fit.

## 13. Light, dark and other looks

![Dark](pictures/event-dark.png)

Grounds, text and lines are Olo's palette roles, so Datebook follows every Olo look.
Google's colours go through `olo_theme::readable` against the ground they stand on.
Text on a selected event and on a person's letter is at least 4.5 to 1.

## 14. What moves

A movement says where something went, or where you are now. It takes a fifth of a second.

- An event that you move, retime or take back with ⌘Z glides to its new time. What shared
  its width takes the room.
- A new event grows from its start. A deleted one shrinks to nothing.
- The week slides to the side for Back and Forward, and the month up or down. A day that is
  further away is there at once.
- Yes and Maybe fill an invitation with its colour from the left. With No it fades.
- A card comes up from the side of its event, and closes at once.
- Taller and Shorter Hours grow and shrink them round the hour under the pointer.
- In Find a Time the event glides over the columns to its next time, and the hours go along
  when that is out of view.
- An event that you were brought to, by a reminder, a search, the agenda or New Event, is
  lit for a moment. When it has no line of its own, “3 more” is.

A click or a key finds everything where it will stand, not where it is drawn. What others
change, and what comes from another computer, is there at once. View ▸ Animations turns all
of it off. So does Reduce motion under Appearance in Olo's Preferences, for every program, and
Animations is grey while that is on. Then only the light still shows, as Olo's own does: it says
where something is and doesn't move.

## 15. Fastmail and other CalDAV accounts

Designed on 2026-12-28 and built that day, in three parts. How it works is in `DESIGN.md`,
section 14.

These accounts come from Integrations, like Google's. Their calendars stand in the same sidebar,
sets, week and search. An event looks and moves the same, whoever keeps it. What an account
can't do isn't offered for it.

| | Google | Fastmail | Other CalDAV servers |
| --- | --- | --- | --- |
| Making, moving and deleting events, repeats, undo | Yes | Yes | Yes |
| Guests, and Yes, Maybe and No | Yes | Yes | Only when the server mails invitations itself |
| Save Without Mail | Yes | No | No |
| A note with an answer | Yes | No | No |
| Busy times in Find a Time and of colleagues | Yes | When Fastmail tells | When the server tells |
| Titles and working hours of colleagues | When they share them | No | No |
| Google Meet | Yes | No | No |
| Join, for a link in the event | Yes | Yes | Yes |
| Focus time, out of office, working location | With an organisation's account | No | No |
| An event's own colour | Yes | No | No |
| Show as Busy In, in both directions | Yes | Yes | Yes |
| Open in Google Calendar, Copy Link | Yes | No | No |

### The first page

It is called “Your accounts”. Each row has the name of the provider behind the address, such as
“ada@example.org Fastmail”. For a CalDAV server that is the server's name. With Google accounts
alone it isn't there. A line that is too long for its row goes on under it.

| Account | What it says |
| --- | --- |
| Ready | “3 calendars, 214 events” and a tick |
| The password isn't taken | “Fastmail doesn’t accept this password.” with Open Integrations |
| An app password without calendars | “This app password gives no access to calendars.” with Open Integrations |
| No calendars there | “cloud.example.org has no calendars for this account.” with Try Now |
| An address without encryption | “The address of cloud.example.org has no https.” with Open Integrations. Under the list: “Without https others could read your password on its way there, so Datebook doesn’t use such an address. You can change it under Integrations.” |
| None at all | “Olo has no accounts with calendars yet.” with Open Integrations |

**Reminders** come once. When Olo's Calendar rings for one of these events, Datebook stays quiet. The
page says how to get Datebook's own, with Join and Snooze. Each kind of account has its own text,
because each has its own way:

- Fastmail, when Calendar is ticked for it: “Olo’s Calendar reminds you of what is at Fastmail, and
  Datebook stays quiet then. To have Datebook do it, untick Calendar for Fastmail under
  Integrations.”
- Another server: “Olo’s Calendar reminds you of what is at cloud.example.org, and Datebook stays
  quiet then. To have Datebook do it, hide those calendars in Olo’s Calendar.”

Deskbar's clock then doesn't show them either.

In the sidebar an account without a name of its own is called what its owner signs in with, in the
letters they type: “ada”, not “ADA”.

### Words that name Google

About 25 texts name Google. Those that mean the account get the name of whoever keeps it: Google,
Fastmail, or the server's name.

| Before | Now |
| --- | --- |
| “Harbour Studio: Google can’t be reached.” | “Ada: Fastmail can’t be reached.” |
| “Google refused 1 change.” | “Fastmail refused 1 change.” When more than one refused: “2 changes were refused.” |
| “Offline. 2 changes go to Google when you’re back.” | “Offline. 2 changes go out when you’re back.” |
| “Getting your events from Google…” | “Getting your events…” |
| “This was changed elsewhere too. At Google it says now:” with Keep Google’s | “This was changed elsewhere too. At Fastmail it says now:” with Keep Theirs, for Google too |

Texts about something that only Google has, such as Meet or its API, stay as they are.

### The card and New Event

- The foot has Send Changes and Revert for a meeting in such an account. The tip on Send Changes
  says: “Fastmail mails your guests when this is saved.”
- Where guests can't be invited, Guests isn't under the plus. A typed address in New Event says:
  “cloud.example.org doesn’t send invitations.” Another calendar can be chosen there.
- A meeting at a server that sends nothing can ring and be deleted, and nobody is asked about mail.
  Anything else says: “cloud.example.org doesn’t tell guests about a change.”
- In someone else's calendar guests can't be invited either: “Fastmail only sends invitations from
  your own calendars.” While a server hasn't said what it does, that is said.
- A guest whose mail couldn't go has “not reached” beside the name, with the reason in the tip.
- Deleting one's own meeting has Cancel and Delete and Tell.
- Removing someone else's asks: “Remove “Dinner” from your calendar and tell Lena that you aren’t
  coming?” with Cancel, Remove Without Mail and Remove and Tell. One day of their series can't go
  without a word, so there it is only Remove, and the question says that they hear of it.
- Undo of such a deletion, once it was sent, asks too: ““Drinks” comes back, and Fastmail invites its
  guests again.” Or it tells the organiser the person's answer again.
- Yes, Maybe and No have no Add a note.
- A calendar's right click has Standard Reminder ▸ No Reminder, At the start, 5, 10 or 30 minutes and
  1 hour before. It begins at 10 minutes and is “For new events”, as its menu says.
- Rename and Colour of a calendar change it in Datebook “On this computer alone”. The menu of colours
  says so, and so does the window for the name. Both can be done with a calendar that is only read.
- New Calendar… is only there with a Google account, because it opens Google's page.

### The name

In full it is “Datebook for Google Calendar” now. With this it becomes **Datebook**, and
About says: “A calendar for Google, Fastmail and other CalDAV accounts. None of them, nor the makers
of Olo, made it.” The app ID, the repository and the folder with the copy keep their names.
