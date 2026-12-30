# What’s new in Datebook

The newest first. The top part also stands with each release, where What’s New in
Datebook leads.

## Back and forward with the arrows

- ⌘← and ⌘→ go back and forward: a week in Week, a day in Day, a month in Month. ⌥← and ⌥→ go by a
  day, as a swipe does. The arrows alone still go from event to event.
- View ▸ Hide Weekends is for Week alone now: Month always has all seven days. In Week the weekends
  stay hidden when you go on by a day.
- Calendar ▸ Single Keys… names the right keys for your sets: ⌥⌘1 to ⌥⌘9.

## Google Meet opens as the right account

- Join opens a Google Meet meeting as the account that was invited, also when your browser is signed in
  to several accounts. So does Open in Google Calendar.
- What you copy, such as the meeting’s link, never has your address in it.

## Meeting rooms

- Book a meeting room of your organisation with an event at Google: Add ▸ Room in its card, or the row
  Room in New Event. The list has the rooms you use most, how many people fit, what is in them,
  and whether they are free at that time.
- The card says whether the room said yes. When it says no, or is taken at a new time, Choose Another
  puts another room in its place. A notification tells you when an event of yours has no room any more.
- Type “at Quay Room” in New Event, and Datebook offers to book the room that is called that.
- In Find a Time a room has a column of its own, and a time when everyone is free is one when the room
  is free too.
- Booking a room sends nobody any mail.
- When you show a room's own calendar, what is in it no longer counts as your time.

## A whole calendar shown as busy, and small mends

### A whole calendar shown as busy

- Right-click a calendar in the sidebar and choose Show as Busy In. Every event in it then gets a
  private “Busy” in the main calendar of another account of yours, such as the one at work. That
  goes for events you make on your phone too. Colleagues see that you are taken, and nothing else.
- Datebook first says how many events that is, and asks whether it is only for your working hours.
  Nobody gets mail.
- The blocks follow when an event moves, is declined or goes away. One event can be left out.
  When you stop, you choose whether the blocks stay, and Undo takes back both.
- It works between Google, Fastmail and other CalDAV servers, and only while your computer is on.

### Small mends

- An event that you make a whole day and then give hours again has its old hours, its reminder and
  whether it shows as free. One of more days keeps its days.
- When an event becomes a whole day, a reminder of ten minutes before no longer rings just before
  midnight. It comes at 9:00 the day before.
- Repeat offers the last Friday and the last day of a month. Up to now it offered the fifth Friday
  and day 31, which not every month has.
- Join is there for a meeting whose link was rewritten by Outlook's Safe Links or by Proofpoint, for
  one without `https://`, and for GoTo Meeting and huddles in Slack.
- Searching for “kick-off” also finds “Kick off”, and the other way round, with any kind of dash.
- Datebook no longer offers to change or move an event that Google made from an email, because
  Google refuses that. You can change a duplicate.
- A reminder that Google sends by mail stays when you change the others.
- A double-click on Install no longer asks twice whether your Olo includes the release.
- In Japanese and Korean, the name Datebook stands in every sentence that is about it.

## An Olo that you built from source

- Datebook now finds out by itself which release is in an Olo that you built from source, and
  offers the Datebook for it, as it does for an Olo that you installed. Up to now it only said that
  there was one, and you had to fetch it by hand.
- Where it can't find out, Install asks you first whether your Olo includes that release.
- In French, the button to install a new version from Check for Updates… now says “Installer”.

## Reduce motion

- Datebook goes by Reduce motion, which Olo 2026.12.29 has under Appearance in its Preferences.
  Events, days and cards are then where they belong at once. The light round an event that you
  were brought to still shows.

## The card can be moved

- You can move the card of an event by its bar at the top, to see what is under it before you
  answer. It stays there until you close it, and a double-click on the bar puts it back.
- Datebook was tried with an account at Fastmail. Reading, changes, guests and answers all work
  there, also between Fastmail and Google.

## Fastmail, other CalDAV servers and your guests' day

### Fastmail and other CalDAV servers

- Calendars at Fastmail and at other CalDAV servers, such as Nextcloud, stand beside those at
  Google: in the same week, sets, search and reminders. The accounts come from Integrations in
  Olo's Preferences.
- You add, move, change and delete events there as at Google, also one day of a series, and Undo
  takes it back. What another program wrote in an event stays.
- Guests, Yes, Maybe and No, and Find a Time work where the server sends the mail itself, as
  Fastmail does. Datebook asks first. A server that mails can't save quietly, so Save Without Mail
  isn't there. When a mail couldn't go, the guest has “not reached” beside the name.
- Someone else's event can go from your calendar with a word to its organiser or without one.
- A server without `https` isn't used, because your password could be read on its way.
- This was tried with the servers Radicale and Cyrus, and not yet with an account at Fastmail.

### Your guests' day in New Event

- New Event shows the day of each guest under your own, and says behind the name whether that guest
  is free or busy then. Those who don't share their times have “not shared”.

### Meetings that move while you change them

- When someone else moves a meeting while your change waits for Send Changes, the card goes along,
  and you are asked when you both changed its time. Before, the meeting stood in the week twice and
  Send Changes did nothing.
- The two arrows of a series no longer lie over the time in a narrow card.

### Install stands at the right

- In the line at the foot that offers a new Datebook, Install and Try Again stand at the right, as
  in Olo's own alerts, and Later at the left. In the line about calendar files, Use Datebook is at
  the right.

## The button that finishes is blue

- In an event's card and in Find a Time the button for what is left to do is blue: Add Event,
  Invite People, Send Changes or Save. ⌘Return presses it, also while you type, and the Event menu
  has it too.

## Datebook looks for its own new version

- Once a day Datebook looks whether there is a newer one for the Olo you run, and says so
  at the foot of its window. Install puts it in place, and the window goes on where it was.
  Nothing is installed without your click.
- Calendar ▸ Check for Updates… looks at once, and Check for Updates Automatically, below it, turns
  the daily look off.
- `datebook --update` does it in Terminal, also when Datebook doesn't open any more after an
  upgrade of Olo.

## Calendar files

- A calendar file (`.ics`) opens as a filled-in New Event, or as a list when it has several
  events. Who is named in it is never invited.
- Datebook offers to be the app that opens such files.
