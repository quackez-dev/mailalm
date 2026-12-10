# MailALM privacy policy

MailALM is a mail and calendar client that runs on your own Windows computer. It has no server of its own and no
account system. This page says what it does with your data, including the data it reads from Google and Microsoft
accounts.

## What MailALM reads

When you add an account, MailALM reads, through the provider's own interface (Gmail API, Microsoft Graph, IMAP and
SMTP):

- your messages, folders or labels, and their read, flagged and junk states;
- your account's address and display name;
- on Gmail, your filters and automatic reply settings, when you manage them from MailALM.

It does so only to show you your mail and to carry out what you ask: send, move, mark, delete, report as junk,
block or allow a sender.

## Where your data goes

- **It stays on your computer.** Messages are cached in your Windows user profile, for reading offline and
  searching. Sign-in tokens and passwords are kept in the Windows Credential Manager, never in MailALM's files.
- **A journal stays on your computer too** (`%LOCALAPPDATA%\MailALM\logs\mailalm.log`): when MailALM starts and
  ends, the graphics card it draws with, warnings, errors and crashes, so that a problem can be found. It names
  accounts and servers at most, never what a message says, and is never sent anywhere.
- **MailALM connects only to your account's provider**: Google for Gmail, Microsoft for Outlook.com, your mail
  provider's servers for IMAP. The full list of addresses is in `docs/domaines.md`.
- **Sender pictures** (in Settings, Security, as a whole or source by source; at a new install, on with your
  contacts' and directory's photos only: every source that asks the internet below is off until you turn it
  on): instead of a sender's initials, MailALM shows the first picture it finds, in this order:
  - your contacts' photos, fetched from your own account (on Gmail, also your "Other contacts", the people you
    wrote to, and your organization's directory, read only); these stay between MailALM and your provider;
  - then, only for a message that passed DMARC and is not in Junk:
    - the logo a sender's domain publishes (BIMI): MailALM asks that domain's DNS records and fetches the logo's
      address the domain publishes; that domain's servers learn your computer's IP address and the time, never
      which message or recipient;
    - the sender's Gravatar picture: MailALM sends Gravatar the SHA-256 fingerprint of the sender's address, never
      the address itself; Gravatar can still learn who writes to you;
    - the icon of the sender's own website (never for public mail services such as gmail.com): MailALM asks for
      its usual icon files and, when there are none, reads the start of its home page only to find the icon it
      declares, on that same website; that website sees your computer's IP address ask for them;
    - only if you also turn on "Icon hosted elsewhere (CDN)": the icon that home page declares on another
      company's server (a content delivery network), never an address from a message; that server sees your
      computer's IP address and which website's icon is asked.
- **Nothing is sent to the authors of MailALM or to anyone else**, apart from the sender pictures' lookups above.
  There is no telemetry, no analytics, no advertising, no automatic update and no crash reporting.
- Your data is not sold, used for advertising, or used to train AI models. It is not shared or transferred to third
  parties, except the sender pictures' lookups above (a sender's address fingerprint to Gravatar, your IP address
  to a sender's domain or to the server hosting its website's icon), which are off at a new install and which
  you can turn off.

## Google user data

MailALM's use and transfer of information received from Google APIs adheres to the
[Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy),
including the Limited Use requirements. No human reads your Google data: it is processed only by MailALM on your
own computer.

## Removing your data

- Removing an account in MailALM deletes its local cache and its stored sign-in.
- You can also withdraw MailALM's access at any time: for Google at `https://myaccount.google.com/permissions`, for
  Microsoft at `https://account.live.com/consent/Manage`.

## Changes and contact

Changes to this policy are made in this file, and its history shows every version. MailALM is maintained by the
owner of the GitHub account `quackez-dev`.
