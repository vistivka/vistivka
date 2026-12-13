# Contributing to Vistivka

Bug reports, ideas, translation fixes and pull requests are all welcome. For a bigger change, open an issue
first, so we can agree on the approach before you spend time on it.

## Setting up

- Node.js 20.19+ (CI uses the version in `.nvmrc`) and Rust stable.
- The system libraries Tauri needs: Visual Studio Build Tools (C++) on Windows, Xcode Command Line Tools on
  macOS, the packages from `.github/workflows/ci.yml` on Linux.

```bash
npm install            # in a git clone, also sets up the git hooks
npm run tauri dev      # the app, with hot reload
```

## Checks

`npm run check` runs everything CI runs: Prettier, rustfmt, oxlint, TypeScript and the page build, clippy,
Rust tests. `npm run fmt` formats the code.

The git hooks (lefthook) check formatting before a commit and run `npm run check` before a push. To skip them
once: `LEFTHOOK=0 git push`. CI runs the same checks on Windows, macOS and Linux anyway.

## Pull requests

- One change per pull request; say what it changes and why.
- Interface text is never written in a component: it goes into `src/i18n/` (below).
- Never test against real mailboxes in automated tests: use the local test servers.
- A change users will notice gets a line under "Unreleased" in `CHANGELOG.md`.

## Interface languages

`src/i18n/en.ts` is the source. Every other language file has the same keys, and TypeScript fails the build
if one is missing. The tray menu, notifications and a few backend texts have their own strings in
`src-tauri/src/i18n.rs`, the Google sign-in page in `src-tauri/src/oauth.rs`; English is the fallback there.

- **Fixing a translation:** edit the language's file. Keep the `{placeholders}` as they are.
- **A new string:** add it to every file in `src/i18n/`, in the same place as in `en.ts`. If you don't speak a
  language, put the English text there and say so in the pull request.
- **A new language:** copy `en.ts`, translate it, and add it to `src/i18n/index.ts` (with its locale in
  `LOCALES`), `src-tauri/src/i18n.rs`, `src-tauri/src/oauth.rs` and the AI's language names in `src-tauri/src/ai.rs`.

## Releasing

For maintainers.

1. In `CHANGELOG.md`, rename "Unreleased" to `## [x.y.z] - YYYY-MM-DD` and start a new empty "Unreleased"
   above it. Commit.
2. `npm version x.y.z`: sets the version in `package.json`, `src-tauri/Cargo.toml` and `Cargo.lock`
   (`tauri.conf.json` reads `package.json`), commits and tags `vx.y.z`.
3. `git push --follow-tags`.
4. The release workflow makes a draft release with the changelog section as its text, builds the installers
   and signed update files on Windows, macOS and Linux into it, and then adds `latest.json`
   (`scripts/latest-json.mjs`), which fails if a system's signed file is missing. Check the draft and press
   **Publish**: from then on, installed copies offer the update.

If the release run fails for a reason outside the tagged code (GitHub, the workflow itself), fix what needs
fixing on `main`, then Actions → release → **Run workflow** with the tag: it builds the tag's code with the
workflow from `main`, into the same draft.

Updates are signed. The repository secrets `TAURI_SIGNING_PRIVATE_KEY` (the private key file's contents) and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (empty if the key has none) sign them; the public key is in
`src-tauri/tauri.conf.json`. Keep a backup of the private key: without it, installed copies can no longer be
updated.
