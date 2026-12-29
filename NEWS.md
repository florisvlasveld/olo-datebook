# What’s new in Datebook

The newest first. The top part also stands with each release, where What’s New in
Datebook leads.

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
