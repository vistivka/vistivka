# Vistivka

[Website](https://vistivka.github.io) · [Download](https://github.com/vistivka/vistivka/releases/latest) ·
[What's new](CHANGELOG.md)

A light, fast email client for many mailboxes: Gmail, Outlook, Fastmail, iCloud or your own server, ten of them at
once. Calendars and contacts, OpenPGP, AI you control, and an MCP server through which your AI programs read the mail
you allow them to. Windows, Linux and macOS, in 11 languages.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/main-dark.png">
  <img alt="The Vistivka window: mailboxes on the left, all inboxes in one list, a letter with a meeting invitation, the sender's mail on the right" src="docs/screenshots/main-light.png" width="960">
</picture>

Built with Tauri 2, Rust and React + TypeScript.

> **Status: early development (0.1).** It is used every day on Windows and was tried on Linux (CachyOS, KDE Plasma on
> Wayland). macOS builds have not been tried yet.

## Features

- **Many mailboxes** over IMAP and SMTP. Server settings are found from the address (built-in presets, Mozilla's
  ISPDB). Gmail signs in through the browser (OAuth 2.0) or with an app password.
- **One inbox for all:** every inbox together, with the unread count of each mailbox; favorites (all inboxes, spam,
  outbox, unread, flagged, labels); the folder tree of each mailbox; drag mailboxes to reorder them.
- **New mail at once** through IMAP IDLE; other folders are checked on a timer. Notifications on the desktop and,
  if you like, in Telegram, Discord, Slack, ntfy, Pushover, Gotify or a webhook of your own, each with its own
  mailboxes, folders and text.
- **Works without the network:** mail is cached on this computer and opens instantly. A letter that cannot be sent
  waits in the Outbox and goes out by itself. Drafts are kept as you type, first on this computer, then in the
  server's Drafts folder.
- **One search for everything:** letters, events, contacts, summaries and the AI journal from one field, instantly
  across what is cached, and across the whole history on the server with one click (Gmail's own search on Gmail).
- **Writing:** formatting, attachments, signatures, templates, address completion from your contacts.
- **Reading safely:** scripts never run; tracking pixels and remote pictures stay blocked until you allow them, or
  always allowed for senders you choose. A block list sends mail from chosen addresses or domains to Spam. The
  information panel shows the sender, your mail with them and the files of both.
- **Calendars:** one on this computer, Google calendars through the mailbox's own Google sign-in, and CalDAV ones
  (Fastmail, iCloud, Nextcloud, mailbox.org and others). Day, week, month and list views, repeating events,
  reminders, invitations answered right in the letter. All calendars at once or one mailbox's with a click, and each
  event says which calendar it is from.
- **Contacts:** on this computer, Google contacts and CardDAV address books, listed by mailbox; vCard import and
  export; the sender of a letter added to the books you choose.
- **OpenPGP:** encrypt and sign, read encrypted mail, make or import keys, find keys through WKD and Autocrypt.
  Decrypted text is never cached.
- **AI:** connect Claude, OpenAI, OpenRouter, Ollama or any OpenAI-compatible server.
  - Draft a reply, or rewrite and translate what you write.
  - Chat about the open letter and its files, about one mailbox or about all mail, with as many chats as topics.
  - Sort new mail by rules that ask the AI ("is this an invoice?") and move, flag or label it by the answer.
  - Named summaries of new mail at the times and days you choose, delivered in Vistivka and to your channels.
  - The AI journal shows what AI rules and AI programs did with which letter, and takes it back on request.

  The AI reads only the folders you allow. Several connections are tried in the order you set: when one does not
  answer, the next one does.

- **MCP server:** Claude Desktop, Claude Code, Cursor and other MCP programs can search, read and sort your mail
  through Vistivka, never getting the mailbox passwords. It is off by default; you tick what they may do and in which
  folders, and changes can wait for your "Allow". Connecting a program takes one click, a sign-in or the key.
- **Import and export:** a Vistivka file (mailboxes, settings and, under a file password, passwords), Thunderbird
  and Betterbird mailboxes, folders to .mbox, and .mbox or .eml back to a server.
- **One data folder** holds accounts, settings, passwords sealed under a master password, and the mail cache. Move
  it to another disk or system, or keep it in a synced folder.
- **Print** and save as PDF; message source, headers and properties.
- **Interface:** English, Czech, Dutch, French, German, Italian, Polish, Portuguese, Russian, Spanish and Ukrainian;
  light, dark or the system's theme (letters are shown dark too). Lives in the tray, starts with the system if you
  like.
- **Updates:** checked daily, weekly or never; installed on your click or by themselves while the window is in the
  tray or when you quit; signed and checked before installing.

## Install

The files are on the [Releases](https://github.com/vistivka/vistivka/releases/latest) page. Installed copies offer
updates themselves (Settings → Updates).

### Windows

Download `Vistivka_x.y.z_x64-setup.exe` and run it. It installs for your user only, without administrator rights.

The installer is not code-signed yet, so Windows may say "Windows protected your PC". Choose **More info → Run
anyway**.

### macOS

Download `Vistivka_x.y.z_universal.dmg` (Apple silicon and Intel), open it and drag Vistivka to Applications.

The app is not notarized by Apple yet, so macOS blocks the first launch. Open **System Settings → Privacy &
Security** and press **Open Anyway** next to Vistivka.

### Linux

| Distribution                      | File and command                                                                     |
| --------------------------------- | ------------------------------------------------------------------------------------ |
| Debian, Ubuntu, Linux Mint        | `sudo apt install ./Vistivka_x.y.z_amd64.deb`                                        |
| Fedora, RHEL                      | `sudo dnf install ./Vistivka-x.y.z-1.x86_64.rpm`                                     |
| openSUSE                          | `sudo zypper install ./Vistivka-x.y.z-1.x86_64.rpm`                                  |
| Arch, CachyOS, Manjaro, any other | `chmod +x Vistivka_x.y.z_amd64.AppImage`, then run `./Vistivka_x.y.z_amd64.AppImage` |

The AppImage needs FUSE 2: if it does not start on Arch or CachyOS, run `sudo pacman -S fuse2`. Installing a `.deb`
or `.rpm` update asks for your password, as any system package does.

## Gmail and Google

**Through the browser (OAuth 2.0):** Vistivka shows a link; open it in the browser where you are signed in to that
Google account and allow access. Google brings you back to Vistivka by itself; if it does not, paste the address
from the browser's address bar into the dialog. Only a refresh token is kept, in the system keychain. The same
sign-in can also give Vistivka your Google calendars and contacts; you may untick them on Google's page.

The release builds sign in with Vistivka's own Google client. A copy you build yourself needs your own client, set up
once (the dialog explains how): Google Cloud Console → a project → enable the Gmail API (and the CalDAV and Google
Contacts CardDAV APIs for calendars and contacts) → Google Auth Platform: Audience External and **Publish app**
(otherwise the sign-in lasts 7 days) → Clients → "Desktop app". Enter its client ID and secret in the mailbox
dialog; any copy can use its own client this way.

**App password:** turn on 2-Step Verification and make one at myaccount.google.com/apppasswords. Outlook, Yahoo,
iCloud and others use app passwords too. For ukr.net, turn on IMAP in the mailbox's settings.

## Privacy

- **No server of its own:** Vistivka talks only to your mail, calendar and contact servers and to the services you
  connect. It collects nothing.
- **Passwords and tokens** are kept in the system keychain (Windows Credential Manager, macOS Keychain, Secret
  Service on Linux), or sealed with your master password in the data folder. The interface never sees them.
- **The data folder** (Windows: `%APPDATA%\io.github.vistivka.Vistivka`) holds accounts, settings and the mail
  cache. You can move it in Settings → Data.
- **AI services** get mail only from the folders you allow, plus the letter you ask them about yourself, and only
  when a feature you turned on or you yourself ask for it.
- **The MCP server** listens on this computer only (127.0.0.1), with a key or your approval, and is off until you
  turn it on.
- **Update check** downloads `latest.json` of the latest release from GitHub; nothing about you is sent.

The full text is the [privacy policy](https://vistivka.github.io/privacy.html); see also the
[terms of use](https://vistivka.github.io/terms.html).

## Development

You need Node.js 20.19+ and Rust (stable; `rust-toolchain.toml` adds rustfmt and clippy).

- **Windows:** Visual Studio Build Tools (C++).
- **macOS:** Xcode Command Line Tools.
- **Linux:** the packages listed in `.github/workflows/ci.yml` (`libwebkit2gtk-4.1-dev` and others).

```bash
npm install
npm run tauri dev      # the app, with hot reload
npm run dev            # the interface alone in a browser, on demo data: http://localhost:1420
npm run tauri build    # installers in src-tauri/target/release/bundle/
npm run check          # everything CI checks: formatting, lint, types, clippy, tests
npm run fmt            # format the code
```

In a git clone, `npm install` also sets up git hooks: formatting is checked before a commit, `npm run check` runs
before a push. See [CONTRIBUTING.md](CONTRIBUTING.md) for translations and releases, and [AGENTS.md](AGENTS.md) for
the project's rules in short.

## Project layout

```
src/                          interface (React + TypeScript)
  components/                 windows, panels and dialogs
  i18n/                       interface languages, one file each
  lib/api.ts                  the backend's commands
  lib/store.ts                the interface's state (zustand)
  lib/mock*.ts                demo backend for `npm run dev`
src-tauri/src/                Rust
  lib.rs, commands.rs         start-up, and the commands the interface calls
  imap.rs, sync.rs, idle.rs   IMAP connections, synchronisation, push mail
  mailparse.rs, utf7.rs       reading messages and folder names
  smtp.rs, outbox.rs          sending, and letters waiting for the network
  drafts.rs, templates.rs     drafts on this computer and on the server; letter templates
  search.rs, offline.rs       search on the server; the full-text index of the cache
  db.rs, mailhome.rs          the mail cache (SQLite), and which computer uses the data folder's
  store.rs, vault.rs          accounts, settings, passwords and the master password
  data.rs, datafile.rs        the data folder and its files
  autoconfig.rs, net.rs       finding server settings; connections
  oauth.rs                    signing in to Google
  calendar.rs, ics.rs         calendars and iCalendar
  contacts.rs, vcard.rs       contacts and vCard
  dav.rs                      CalDAV and CardDAV
  openpgp.rs, pgpmail.rs      OpenPGP keys and encrypted mail
  relay.rs, notify.rs         notifications and channels (Telegram, ntfy…)
  ai.rs, journal.rs           AI replies, chats, rules and summaries; the AI journal
  files.rs, doctext.rs        the files of letters and their text
  mcp.rs, mcp_auth.rs         the MCP server and its sign-in
  mcp_clients.rs              connecting Claude Desktop and Cursor in one click
  transfer.rs, mbox.rs        import and export
  print.rs                    printing and saving as PDF
  tray.rs, autostart.rs       the tray, starting with the system
  linux.rs                    the desktop entry and icon on Linux
  updates.rs                  update checks and installing
  i18n.rs                     the backend's own texts
```

## Contributing

Bug reports, ideas, translation fixes and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md).
Security problems: [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE)
