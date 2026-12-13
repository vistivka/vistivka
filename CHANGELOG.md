# Changelog

Notable changes in each version of Vistivka. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); version numbers follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

The first version of Vistivka.

### Added

- **Mail:** many IMAP and SMTP mailboxes, their server settings found from the address; Gmail through Google's
  sign-in or an app password. All inboxes in one list with each mailbox's unread count, favorites (spam, outbox,
  unread, flagged, labels) and each mailbox's folders. New mail at once through IMAP IDLE.
- **Without the network:** mail is cached on this computer and opens instantly; a letter that cannot be sent waits
  in the Outbox and goes out by itself; drafts are kept as you type, here and in the server's Drafts.
- **One search** for letters, events, contacts, summaries and the AI journal; the whole server history with one
  click, with Gmail's own search on Gmail.
- **Writing and reading:** formatting, attachments, signatures, templates, address completion. Remote pictures
  blocked until you allow them, scripts never run, a block list for senders and domains. The information panel shows
  the sender, your mail with them and the files of both. Print, save as PDF, see the source and headers.
- **Calendars:** one on this computer, Google calendars through the mailbox's sign-in, CalDAV ones; day, week, month
  and list views, repeating events, reminders, invitations answered in the letter.
- **Contacts:** on this computer, Google contacts and CardDAV address books, listed by mailbox; vCard import and
  export.
- **OpenPGP:** encrypt and sign, read encrypted mail, make or import keys, find keys through WKD and Autocrypt.
  Decrypted text is never cached.
- **AI** with Claude, OpenAI, OpenRouter, Ollama or any OpenAI-compatible server, tried in the order you set: drafts
  and rewrites, chats about a letter, a mailbox or all mail, rules that sort new mail by the AI's answer, named
  summaries on a schedule, and the AI journal of what AI did, with undo. It reads only the folders you allow.
- **MCP server** for Claude Desktop, Claude Code, Cursor and other AI programs: off until you turn it on, on this
  computer only, with the actions and folders you allow and your OK for changes if you like; one-click connection.
- **Notifications** on the desktop and in Telegram, Discord, Slack, ntfy, Pushover, Gotify or a webhook, each with
  its own mailboxes, folders, text and AI instruction.
- **Import and export:** a Vistivka file with mailboxes, settings and, under a password, passwords; Thunderbird and
  Betterbird mailboxes; folders to .mbox, and .mbox or .eml back to a server.
- **One data folder** for accounts, settings and the mail cache, movable to another disk or system; passwords in the
  system keychain or sealed with a master password. A locked KDE Wallet or GNOME Keyring whose prompt was refused
  is asked again when mail is checked by hand, not every few minutes.
- **Interface** in English, Czech, Dutch, French, German, Italian, Polish, Portuguese, Russian, Spanish and
  Ukrainian; light, dark or the system's theme; the tray, start with the system.
- **Updates** checked daily, weekly or never, installed on your click or by themselves, signed and checked before
  installing.
