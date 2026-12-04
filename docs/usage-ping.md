# Daily usage ping

The Explorer apps tell Voltrus how many installs are in use, how many are Pro, and how often free users hit a
free-tier limit. Code: `crates/mt-store/src/ping.rs` (Rust) and `packages/mt-ui/src/pro.tsx` (limit reports and the
About checkbox). Server side: `workers-shared/usage.ts` in voltrus-dl-workers.

## What is sent

At launch, at most once per UTC day, after the app knows whether Pro is unlocked:

```text
GET https://dl-<app>.voltrus.id/ping?v=1.4.0&os=mac&id=0b0e4a3c-6f1d-4c55-9a51-3c1b2d4e5f60&pro=0&hits=3&limits=values:2,profiles:1
```

| Field | Meaning |
| --- | --- |
| `v` | App version |
| `os` | `mac`, `windows`, `linux` or `ios` |
| `id` | Random UUID made on first use, kept in `usage-ping.json` in the app data folder. Not derived from the machine, the licence key or an account |
| `pro` | `1` when Pro is unlocked, else `0` |
| `hits` | Free-limit hits since the last ping that went through |
| `limits` | Which limits, `name:count`, short names such as `values`, `tags`, `profiles`, `devices`, `sessions` (Pro-only features use a short slug of their name, e.g. `sdo-writes`) |

Nothing else: no licence key, email, account, device or host name, serial number, IP address field, or file contents.
The request runs in the background with a 5 second timeout. If it fails (offline, blocked), the app works as before
and tries again on a later launch the same day.

The worker answers `204`. It stores the fields above, the country Cloudflare derives from the connection, and a
salted hash of the install id. It does not store the raw id, the IP address or the network name.

## Which builds send it

Only builds that sell Pro: `mt-store` features `store` (App Store), `license` (licence-key DMGs) and `keys` (Windows
installer) turn on its `ping` feature. Builds from source and GitHub CI builds without those features never ping. The
URL comes from `ping` in each app's `src-tauri/store.json`; without it the app does not ping.

## Turning it off

- About dialog: untick "Send an anonymous daily usage ping". The install id and counted hits are deleted; turning it
  on again makes a new id.
- Environment: `VOLTRUS_NO_PING=1` (any value but empty or `0`). The checkbox is then hidden.

## Limit hits

`useProStatus().requirePro(feature, limit)` and `openUpsell(feature, limit)` count a hit when a free user runs into
the upsell; `limit` is the short name (without it the feature text is slugged). Limits that apply silently (only the
first N items update live) use `useLimitNotice(name, active)`, which counts once per launch. The counts are kept in
`usage-ping.json` until the next ping carries them.

## App Store privacy label (not changed yet)

The Mac (and iOS) App Store builds send the ping, so their App Privacy answers in App Store Connect need updating
before the first release that contains it:

- Data types collected: **Identifiers → Device ID** (the random install id; Apple counts app-generated identifiers
  here) and **Usage Data → Product Interaction** (app opened, free-limit hits). Version and platform go with Product
  Interaction; no Diagnostics type is needed.
- For each: purpose **Analytics**; **Not linked to the user's identity** (the id is random and never joined with a
  licence, purchase or account); **Not used for tracking** (no third parties, no ad networks, no data broker).
- Purchases stay as they are today (StoreKit handles them; the ping only says free or Pro).
- Update the privacy policy URL's page (voltrus.id/privacy) at the same time; the label must match it.
