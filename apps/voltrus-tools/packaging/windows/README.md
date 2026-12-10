# Voltrus Tools on Windows

| File | What it is |
| --- | --- |
| `AppxManifest.xml` | The MSIX manifest, with `@…@` placeholders filled by `scripts/build-msix.ps1`. |
| `Assets/` | The Start menu, taskbar and Store logos at every scale, from `packaging/AppIcon.svg`, and `AppIcon-small.svg` at 32 px and below (`scripts/windows-assets.sh`). |
| `store/StoreLogo-300x300.png` | The 300 × 300 logo for the Store listing in Partner Center (uploaded by hand, not packaged), from the same script. |
| `installer.nsi` | The direct download's NSIS installer (per user, `%LOCALAPPDATA%\Programs\Voltrus Tools`), built with the portable zip by `scripts/build-windows.ps1` and checked by `scripts/smoke-windows.ps1` in release.yml. |
| `voltrus-tools.ico` | The exe's icon (resource 1, which gpui uses for its windows), embedded by `crates/vt-app/build.rs`. The exe's application manifest (per-monitor DPI awareness v2) comes from gpui's default `windows-manifest` feature. |

CI (`.github/workflows/voltrus-tools.yml`, job `windows`, on main and `full-ci` pull requests) builds the exe
(artifact `voltrus-tools-windows`), screenshots of a few demo scenarios
(`voltrus-tools-windows-screenshots`) and the MSIX (`voltrus-tools-msix`):

- `Voltrus Tools.msix`: unsigned, for Partner Center, which signs Store
  packages itself.
- `sideload/Voltrus Tools.msix` and `sideload/voltrus-tools-test.cer`: the same
  package signed with a throwaway certificate made in that run, to install on
  a test machine.

The job also installs the test-signed package on the runner and checks that
`voltrus-voltrus-tools:` and `voltrus-tools:` links start the packaged app and
reach the running instance, and the `voltrus` command-line tool runs through
its app execution alias (`voltrus.exe`, the manifest's second application,
which has no Start menu entry; `build-msix.ps1 -Cli` adds it, see
`docs/cli.md`).

## Package identity (from Partner Center)

The Store assigns the identity when the app name is reserved: Partner Center
→ the app → *Product management* → *Product identity*. Until then the build
uses stand-ins, which sideload but can't be submitted.

| Environment variable | Partner Center field | Stand-in |
| --- | --- | --- |
| `MSIX_IDENTITY_NAME` | Package/Identity/Name | `PartnerCenter.IdentityName.VoltrusTools` |
| `MSIX_PUBLISHER` | Package/Identity/Publisher (`CN=…`, a GUID) | `CN=PARTNER-CENTER-PUBLISHER-ID` |
| `MSIX_PUBLISHER_DISPLAY_NAME` | Package/Properties/PublisherDisplayName | `PT Joyo Digitama Solusi` |

None of them is secret. Once known, set them as repository variables (the
release workflow's `msstore` job reads them):

```
gh variable set MSIX_IDENTITY_NAME -R VoltrusID/voltrus-explorers -b '<Package/Identity/Name>'
gh variable set MSIX_PUBLISHER -R VoltrusID/voltrus-explorers -b 'CN=<GUID>'
gh variable set MSIX_PUBLISHER_DISPLAY_NAME -R VoltrusID/voltrus-explorers -b '<PublisherDisplayName>'
```

## The Store build

`scripts/build-msix-store.ps1` builds `voltrus-tools.exe` and `voltrus.exe`
for x64 and ARM64 with the `msstore` feature (the direct download's licence
without the update check: the Store installs updates) and bundles the two
MSIX packages into `Voltrus-Tools-<version>.msixbundle`, unsigned, for
Partner Center. In CI:

```
gh workflow run release.yml --ref main -f app=voltrus-tools -f appstore=false -f dmg=false -f msstore=true
```

The run's artifact `voltrus-tools-msstore-<run>` holds the bundle to upload;
`voltrus-tools-msstore-sideload-<run>` a test-signed copy and its
certificate. The smoke job installs that copy on x64 and ARM64 runners,
starts it through `voltrus-voltrus-tools://`, runs the `voltrus` alias and
uninstalls it. Without the three variables the bundle carries the stand-ins
and Partner Center refuses it.

The package version is the workspace version with a fourth part of 0
(`1.1.0` → `1.1.0.0`); the Store requires that last part to be 0, and each
submission needs a higher version than the last.

## Store submission: dry run

Before the first submission:

1. Reserve the name **Voltrus Tools** in Partner Center and copy the three
   identity values above into the build.
2. Build: run the release workflow with `msstore` (above); download
   `voltrus-tools-msstore-<run>`.
3. Check the package locally: trust `sideload/voltrus-tools-test.cer`
   (Local Machine → Trusted People), install `sideload/Voltrus Tools.msix`,
   start it from the Start menu, open `voltrus-voltrus-tools://connect` from
   the Run dialog (Win+R) and see the running window come forward rather
   than a second one start. Uninstall when done.
4. Optional: run the Windows App Certification Kit (`appcertui.exe`, in the
   Windows SDK) on the installed package.
5. Submission (Partner Center → the app → *Start your submission*):
   - *Packages*: upload the unsigned `Voltrus-Tools-<version>.msixbundle`.
     Device family Desktop only.
   - *Properties*: category Developer tools (or Utilities & tools); the
     app connects to devices on the local network and the internet; privacy
     policy URL required.
   - *Age ratings*: the IARC questionnaire (answers in
     `store/listing.md`).
   - *Properties* / *Submission options*: the app sells Pro through a
     third-party purchase API (the Voltrus account, Polar checkout in the
     browser); say so where Partner Center asks (policy 10.8.2).
   - *Store listings*: description, at least one screenshot (1366×768 or
     larger; the CI screenshots are 1440×900), the 300×300 Store logo if
     asked (`Assets/StoreLogo.scale-400.png` is 200×200: render a bigger one
     from `packaging/AppIcon.svg`).
   - *Pricing and availability*: markets, price or free with trial.
   - *Submission options*: explain the `runFullTrust` restricted capability:
     "Voltrus Tools is a desktop (Win32) application packaged as MSIX; it
     needs full trust to open serial ports, Bluetooth LE devices and raw
     network sockets to industrial devices."
6. Certification takes up to three business days.

## The exe without MSIX: registering the deep links

The MSIX registers `voltrus-voltrus-tools:` (the sign-in redirect and the
Explorers' links) and `voltrus-tools:` (Voltrus Commissioning's links) through
its `windows.protocol` extensions. An unpackaged copy of `voltrus-tools.exe`
(a zip or an installer) registers both per user in the registry instead:

```
Windows Registry Editor Version 5.00

[HKEY_CURRENT_USER\Software\Classes\voltrus-voltrus-tools]
@="URL:Voltrus Tools"
"URL Protocol"=""

[HKEY_CURRENT_USER\Software\Classes\voltrus-voltrus-tools\DefaultIcon]
@="\"C:\\Program Files\\Voltrus Tools\\voltrus-tools.exe\",0"

[HKEY_CURRENT_USER\Software\Classes\voltrus-voltrus-tools\shell\open\command]
@="\"C:\\Program Files\\Voltrus Tools\\voltrus-tools.exe\" \"%1\""

[HKEY_CURRENT_USER\Software\Classes\voltrus-tools]
@="URL:Voltrus Tools"
"URL Protocol"=""

[HKEY_CURRENT_USER\Software\Classes\voltrus-tools\DefaultIcon]
@="\"C:\\Program Files\\Voltrus Tools\\voltrus-tools.exe\",0"

[HKEY_CURRENT_USER\Software\Classes\voltrus-tools\shell\open\command]
@="\"C:\\Program Files\\Voltrus Tools\\voltrus-tools.exe\" \"%1\""
```

(with the exe's real path). The direct download's installer
(`installer.nsi`, built by `scripts/build-windows.ps1`) writes these keys and
removes them on uninstall; a copy from the portable zip writes them for itself
when sign-in starts (`deep_link::ensure_registered`). Either way Windows starts the exe with the URL as its argument.
The app runs one instance per user: a second launch sends its URLs to the
running one over the named pipe `\\.\pipe\id.voltrus.tools-<user>` and
exits, and the running window comes forward (`crates/vt-app/src/deep_link.rs`).
