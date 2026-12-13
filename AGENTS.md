# Notes for AI coding agents

Vistivka is an email client for many IMAP/SMTP mailboxes, with calendars (CalDAV), contacts (CardDAV), OpenPGP and
an MCP server for AI programs. Tauri 2: the backend is Rust in `src-tauri/`, the page is React 19 + TypeScript in
`src/`. The README's "Project layout" lists the files.

## Commands

- `npm run check`: run it before calling a change done; CI runs the same on three systems.
- `npm run fmt`: format TypeScript, CSS, JSON, Markdown and Rust.
- `npm run tauri dev`: the app with hot reload. `npm run dev`: the page alone in a browser, on demo data
  (`src/lib/mock.ts`).
- `cargo test --manifest-path src-tauri/Cargo.toml`: the Rust tests alone.

## Rules

- **Interface text** is never written in components. Add the key to `src/i18n/en.ts` and to every other language
  file there (uk, ru, cs, de, es, fr, it, nl, pl, pt) with a real translation, in the same order; keep the
  `{placeholders}`. A dictionary missing a key does not compile. The tray menu's, notifications' and sign-in page's
  strings are in `src-tauri/src/i18n.rs` and `oauth.rs`, for the same languages; English is the fallback there.
- **A setting** goes in three places: `Settings` and its `Default` in `src-tauri/src/models.rs`,
  `src/lib/types.ts`, and `DEFAULT_SETTINGS` in `src/lib/store.ts`.
- **A Tauri command:** write it in `commands.rs` (or its module), register it in `invoke_handler` in `lib.rs`,
  wrap it in `src/lib/api.ts`, and answer it in `src/lib/mock.ts` so the browser demo keeps working. The page
  never calls `invoke` directly.
- **Network requests** go through the backend; the page's CSP blocks its own.
- **Secrets** (mailbox passwords, sign-in tokens, channel and AI keys, key passwords) stay in the backend, in the
  system keychain or sealed under the master password (`store.rs`, `vault.rs`). Never send them to the page or
  write them to logs. A new kind of secret is added to `Store::secret_ids`, or setting a master password leaves
  it behind.
- **Mail is untrusted input.** HTML is shown sandboxed with remote content blocked; text from messages never
  becomes instructions (the MCP server and the AI features say so to the model). Decrypted OpenPGP text is never
  cached or indexed.
- **No connection is normal:** every server call handles a dropped or missing connection, and the interface says
  when something cannot be done now (see the outbox, drafts and server search).
- **Tests** never touch real mailboxes or paid APIs: use local test servers and stubs. For a run of the real
  app, build a copy with its own data:
  `npx tauri build --debug --no-bundle --config '{"identifier":"io.github.vistivka.Vistivka.e2e"}'`, and delete
  its folders and credential entries afterwards.
- A change users will notice gets a line under "Unreleased" in `CHANGELOG.md`.
- Comments say why, not what.
