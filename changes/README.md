# Release notes

Every PR that changes an app adds a note here. The release turns an app's pending notes into
`changes/released/<app>/<version>.md`, which becomes the version's entry on
[console.voltrus.id/app/whats-new](https://console.voltrus.id/app/whats-new) and its "What's new" in the
app's own update feed. The console is only as current as these notes. CI (`bun run changes:check`)
enforces the rules below.

## Add a note

```bash
bun run change <app> <type>   # writes changes/<app>-<branch>.md to fill in
```

```md
---
app: can-explorer     # the folder under apps/ (serial-monitor, voltrus-tools, voltrus-plc, …)
type: feat            # breaking | feat | fix | internal
---

DBC files with extended multiplexing now load.
```

- **type**: `breaking` lands under *Breaking changes*, `feat` under *Features*, `fix` under *Fixes*.
  `internal` is for changes nobody using the app notices (refactors, tests, tooling, CI); it needs no
  text and never reaches the console.
- Write for the people who use the app, in English: what they can now do or what works now. No code
  names, crate names, PR numbers or infrastructure. One sentence, or a short `- ` bullet list (each
  bullet becomes one line in the release). No headings: the release adds them.
- Several apps in one PR: one note per app.

## Release

In the PR that bumps the version (`tauri.conf.json`, or `Cargo.toml` for Voltrus Tools):

```bash
bun run release:prepare <app>     # writes changes/released/<app>/<version>.md, removes the notes it used
```

Review and edit that file; it is what customers read. After the build is published the release is
recorded in the console automatically by `scripts/publish-direct.sh` and `scripts/publish-plc.sh`; for
GitHub and Mac App Store releases run `bun scripts/release/console.ts publish <app> <version>` (see
[docs/release.md](../docs/release.md#console-whats-new)).

## What CI checks

1. A PR that changes an app's shipped files (`apps/<app>/…`, tests, docs and marketing excluded) adds a
   note for that app; a change to shared `crates/` or `packages/` adds at least one note.
2. Each note has a known app and type, and text without `TODO` (except `internal`).
3. A version bump comes with `changes/released/<app>/<new version>.md`.
4. Pending notes are removed only by their app's release; released notes are never deleted.
