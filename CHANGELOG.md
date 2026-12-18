# Changelog

## 1.0.2 (2026-12-18)

### Added

- A picture shown in a received message can be copied (click it, then Ctrl+C, or right-click, Copy
  picture) at its own size, and saved (right-click, Save picture as…) as it was received, with
  Windows' "from the internet" mark.

### Fixed

- An Outlook.com/Hotmail account sends messages of more than 3 MB, as Outlook.com's web site does.
  Such a message is put together in Drafts (its text, then each file), then sent from there; a large
  draft is kept the same way. A file of 3 MB or more is uploaded to Microsoft's upload server
  (`outlook.office.com` or `outlook.office365.com` only), which is never given the account's access
  token. If a step fails, the unfinished draft is deleted: a message never leaves without one of its
  files.
- Attachments may weigh up to 25 MB together for every account (an Outlook account was held to
  about 3 MB).

## 1.0.1 (2026-12-11)

### Fixed

- MailALM no longer stops when a window opens (a new-mail alert, a reminder) while its own window
  is in the notification area, minimized, or not redrawn by Windows (covered by a fullscreen
  window, on another desktop, session locked, screen off). It stopped with "egui backend is
  implemented incorrectly - the user callback was never called". egui now carries emilk/egui's own
  fix (9bb68fc5, #8832), taken on the audited revision.

## 1.0.0 (2026-12-10)

The first release of MailALM, a mail and calendar client for Windows: every phase of [PLAN.md](PLAN.md)
is in.

### Accounts

- Outlook.com/Hotmail (Microsoft Graph), Gmail (Gmail API) and classic IMAP/SMTP accounts
  (Vidéotron, Bell and others) side by side, each kept clearly apart. Outlook and Gmail are signed
  in on the provider's page, in the browser.
- Reading, sending, folders and labels, moving, flags, a local cache, search in the cache, and
  changes made while offline. New mail arrives every 30 seconds for Outlook and Gmail, at once
  for IMAP (IDLE).
- Junk and spam reported to Outlook.com and Gmail; senders blocked or allowed with Gmail filters.

### Safety

- Attachments stay locked until reviewed one by one: real type found from the content, size,
  sender, SPF, DKIM and DMARC results, and warnings (double extension, program, script, macros,
  archive, shortcut, disk image). Saved files carry Windows' "from the internet" mark.
- Messages are shown formatted without a web engine. Links show their real domain and warn about
  look-alike names; pictures from the internet stay blocked unless loaded or approved for a
  sender; tracking pictures never load; a sender failing DMARC is flagged.

### Calendar, tasks and contacts

- Google Calendar (with Meet), Outlook calendars (with Teams), and a calendar kept on this PC for
  IMAP accounts; day, work week, week, month and list views; reminders; Google Tasks and
  Microsoft To Do; contacts.
- Invitations shown in the message with what they clash with in the user's own calendars, and
  the answer already given.

### Writing and reading

- Rich text or plain text, templates, signatures with pictures, undo send, send later, pasted
  and dropped pictures, and the Antidote corrector when it is installed.

### Organizing

- Search across accounts (on the servers too), search folders, rules (on the server for Outlook
  and Gmail, in MailALM for IMAP), snooze and follow-up, leaving a mailing list.
- MCP access for an agent, off by default, asking before every sensitive action.
- Export as .eml, PDF and .mbox; import of .eml, .mbox (Thunderbird, eM Client) and Outlook
  .pst/.ost files into "On this PC".

### Windows

- An eM Client-like look, dark, light or as Windows is set; English or French.
- An icon in the notification area: closing the window keeps MailALM running there; it can start
  with Windows.
- Drawing with Direct3D 12, and a journal on this PC (`%LOCALAPPDATA%\MailALM\logs`) that is
  never sent anywhere.
- French and English MSI installers.

### Known limits

- The MSI installers are not signed: Windows SmartScreen warns before installing.
- An Outlook account sends at most 3 MB of attachments.
- No PDF preview inside MailALM; Google contacts are read only.
- The local cache is not encrypted: BitLocker and the Windows session protect it.
- Windows only.
