# Spike: Rune vs GPUI for Voltrus Tools

2026-12-19. Not shipped: no release, no version bump, nothing in `apps/voltrus-tools`.

**Recommendation: wait.** Do not migrate Voltrus Tools to Rune now. Look again when Rune has tagged releases and Windows ARM64 in its own CI, or sooner if GPUI blocks us.
- **Where Rune wins:** testing. Agent-driven headless testing is far better than anything GPUI gives us, and it works on every platform we ship, Windows ARM64 included.
- **Runtime:** on this screen, Rune is no better than GPUI.
- **Distribution:** Rune is pre-release, only a git rev, takes no pull requests, and its API changes daily. Our gpui fork and the App Store build depend on things Rune does not promise.

## What was built

`spikes/rune-tools/` holds one screen built twice: the OPC UA live-values view.
- **The screen:** a connect bar, a browse tree, and a virtualised table of 10,000 monitored values that refreshes every 100 ms, in the stage dark palette (`#19191c / #232327 / #2c2c31`, accent `#00e575`).
- **Shared logic:** everything except the UI lives in `core/`: the mt-opcua session, the value table, the tree and the palette. Only the UI layer differs between the two apps.

| | GPUI | Rune |
|---|---|---|
| Crate | `gpui-app/` (its own workspace, see below) | `rune-app/` |
| Framework | gpui 0.2.2 plus the VoltrusID fork, and vt-ui (theme, fonts, `TextInput`), as Tools uses them, on Tools' exact `Cargo.lock` | `rune` at dev rev `2fc234b2` (2026-12-19), core API only (no rune-kit) |
| UI code (non-blank, non-comment lines) | 435, plus vt-ui's 1,489-line `TextInput` | 310; the text field, IME, clipboard and undo are built in |
| Virtual list | `uniform_list` | `El::virtual_rows` |
| Background wake | `async_channel` (1 slot), then `cx.spawn` and `cx.notify` | `AppSpec::setup` `Waker`, with `poll` returning true |

| GPUI, Linux (Wayland) | Rune, Linux (Wayland) |
|---|---|
| ![GPUI](rune-vs-gpui/gpui-linux-live.png) | ![Rune](rune-vs-gpui/rune-linux-live.png) |

Both windows above are live against opcua-sim, captured on a headless Hyprland output. The Rune headless snapshots, rendered without any display server, are [macOS](rune-vs-gpui/rune-macos-headless.png) and [Windows ARM64](rune-vs-gpui/rune-windows-arm64-headless.png).

## Numbers

### Linux runtime

- **Setup:** Linux, Wayland (Hyprland, a headless 1280×800 output), release builds.
- **Load:** opcua-sim with 10,000 doubles, all changing every 100 ms; one subscription with a 100 ms publishing interval.
- **Method:** three alternating rounds (`scripts/measure.sh`), with machine load average 3–5.
- **Background load:** a first run at load average 25–40, while other agents were building, gave the same ordering with noisier numbers. It is kept in the spike's run notes.

| | GPUI | Rune | Notes |
|---|---|---|---|
| Time to first frame (median, n=15) | 164 ms (144–980) | 63 ms (43–168) | Launcher to GPUI's next-frame callback, or to Rune's `on_ready` (after frame 1). Warm page cache. |
| Idle CPU (window open, nothing connected) | 0.5 % | 0.0 % | Rune draws nothing at rest; GPUI 0.2.2 keeps waking. |
| Idle memory, RSS / PSS | 54 / 40 MB | 77 / 61 MB | |
| Busy CPU (10k values, 100 ms) | 18.6 % | 22.9 % | % of one core, 30 s windows, mean of 3. |
| Same, minus the shared OPC UA ingest (9.9 %) | 8.7 % | 13.0 % | `spike-ingest`: the same core with no UI. |
| Frames drawn per second while busy | 8.5 | 12.2 | GPUI's one-slot channel coalesces more wakes. |
| UI CPU per frame | ≈10 ms | ≈11 ms | Busy UI CPU divided by frames: per frame they are the same. |
| View build, p50 / p95 | 0.04 / 0.06 ms | 0.06 / 0.09 ms | Element-tree construction only; layout, paint and GPU are in the CPU figure above. |
| Busy memory, RSS / PSS | 95 / 80 MB | 136 / 119 MB | |
| Threads | 24 | 15 | |

**On frame time:** neither framework reports frame time with GPU presentation on Wayland. "UI CPU per frame" is the comparable figure. Rune's `--bench` and `RUNE_FRAME_LOG` profiling are headless only.

### Builds and binaries

Clean release builds on GitHub runners (`.github/workflows/spike-rune-gpui.yml`, run 50415839634).
- **Clean means:** each build used its own empty target directory, so the shared OPC UA dependencies are counted in both.
- **Profile:** thin LTO with 4 codegen units, as Tools uses.

| | GPUI | Rune |
|---|---|---|
| Linux, ubuntu-22.04: clean build | 229 s | 306 s |
| Linux binary, as built / stripped | 37 / 29 MB | 73 / 58 MB (54 MB stripped without `tooling`) |
| macOS 15: clean build | 208 s | 348 s |
| macOS binary, as built / stripped | 19 / 15 MB | 60 / 47 MB |
| Windows x64: clean build / exe | not built (Tools already ships it) | 818 s / 60 MB |
| Windows ARM64, cross-built on x64 | Tools ships it | 753 s / 51 MB; **runs** on `windows-11-arm` (headless snapshot OK) |
| Local release rebuild after a small UI edit (load average ≈40) | 133 s | 222 s |

### Agent-driven headless testing

This is where Rune is clearly ahead.

| | GPUI 0.2.2 | Rune |
|---|---|---|
| Screenshot without a display server | No. Linux needs a real compositor (our headless Hyprland plus `grim`). Xvfb without a WM gives a black window. The macOS CI screenshots need a GUI session. | Yes. `spike-rune --demo --snap out.png --size 1280x800` takes 0.4–2.4 s on Linux (lavapipe), macOS (Metal), and Windows x64 and ARM64. |
| Scripted input | `send_shortcut` to our own window only: keyboard, no clicks (owner rule). The tests are `gpui::test` model tests with no pixels. | `--script` JSON (`tap` by element key, `type`, `key`, `scroll`). For example `scripts/tap-bench.json` opens the Bench folder by its key, with nothing on screen. |
| Element and a11y tree | None | `--tree tree.json`: rects, styles, roles, focus. |
| In `cargo test` | Model and action tests | `App::headless_runtime`, `Runtime::find`, `pointer_down`, `accessibility_json` |

With Rune, an agent can check a UI change on every platform in a minute without touching the owner's screen. With GPUI it needs a private compositor output and keyboard-only paths, which is the whole set of rules in our notes about headless GUI input and no pointer input.

## Rune, the facts that matter for us

- **Maturity.** It is pre-release: "Rune has no releases yet". Apps pin a commit of `dev`, which is fast-forward-only and never rewritten.
  - About 3,400 changelog fragments landed between 2026-11-29 and 2026-12-18. Roughly 180 of them mention renames, removals or required migrations.
  - Docs trail the code. `PLAN.md` and `ARCHITECTURE.md` still describe wgpu and AccessKit, both removed this month.
  - It has about 12k GitHub stars and is MIT-licensed.
- **Distribution.** It is a git dependency, or `rune-ui 0.0.0-dev.N` snapshots on crates.io. The repo pins Rust 1.99.1 and declares no MSRV; our 1.100.0 built it fine.
- **No pull requests.** "We don't take pull requests": we would file issues and wait for their agents to act. GPUI accepts PRs, and we already carry fixes in our own fork (Metal memory, frame pacing, no private blur API for App Review). With Rune, a blocker like those means waiting on them or keeping a fork of a moving target.
- **Platforms.**
  - macOS (Metal, minimum 13), Windows (DX12), and Linux Vulkan on both Wayland and X11 (XIM).
  - With no Vulkan driver it falls back to a CPU painter. It has no GL path.
  - **Windows ARM64** has build plumbing but no CI. Our cross-build ran on `windows-11-arm` headless, but nobody upstream guards it.
- **Text and IME.**
  - `TextEdit` gives single-line and multi-line editing with selection, multi-caret, undo and clipboard.
  - IME: NSTextInputClient on macOS, IMM32 on Windows (no TSF), `zwp_text_input_v3` on Wayland, XIM on X11.
  - Our vt-ui `TextInput` (1,489 lines) is a feature Rune gives us for free. Rune also has built-in Tab focus order; Tools' fields lack it today. The spike did not test this.
- **Tables, trees and accessibility.**
  - rune-kit has `Table` (resizable, sortable, frozen columns, 100k+ rows), `EditableGrid` and `Tree`/`FileTree`. The spike used none of them, to keep the comparison fair.
  - Accessibility uses its own bridges: NSAccessibility, UI Automation and AT-SPI2. GPUI 0.2.2 has no screen-reader support.
- **Packaging.** `rune bundle` produces app/dmg, exe setup, msix, AppImage, deb and tar.gz, with signing and notarisation. `rune-update` serves signed update feeds. It has no MSI or NSIS, so we would keep our own installer scripts.
- **Size.** Binaries are about twice GPUI's. The default feature set brings in media, PDF preview, spellcheck and more. Trimming features with `default-features = false` was not tried.

## Problems found while building

1. **The two stacks can't share one Cargo.lock.**
   - gpui 0.2.2 pulls `xattr 0.2.3` (through `zed-async-tar`), which no longer compiles with `libc ≥ 0.2.191`.
   - This Rune rev requires `libc ≥ 0.2.191`.
   - So the GPUI app is a workspace of its own here. **A gradual, screen-by-screen migration inside one binary would first need gpui patched.**
2. **The cargo workspace-root cache.** vt-ui's `*.workspace = true` fields resolve against the root manifest when mt-opcua loads first. That is worked around in `Cargo.toml` and is unrelated to Rune.
3. **Rune API discovery.** Rune has its own idioms: `padding` not `p`, `border_sides`, `align_y` for text in a box, and `flex-shrink: 0` by default. `docs/api-index.md` answers each one quickly, and the first headless snapshot rendered correctly on the first run.
4. **The Rune window has no Wayland `app_id`** unless `rune::set_app_id` is called. Window rules by class need it.

## What a full migration would cost

Voltrus Tools today:
- `vt-app` is 61.8k lines: 27.5k in views and 26.5k in a model written against GPUI's `Context`, `Entity` and `spawn`.
- vt-ui is another 4.3k lines.
- On top of that: CI screenshots, App Store, Windows and Linux packaging.

Rune's model is a plain `State` plus `view` and `poll`. The model layer would need restructuring, not just its views translated.

| Work | Estimate |
|---|---|
| Pull model state out of GPUI entities into plain state plus commands, as `spike-core` does | 3–4 weeks |
| Rewrite views, charts and the design system (vt-ui → rune or rune-kit), screen by screen | 5–8 weeks |
| Packaging: DMG/App Store (sandbox, App Review), NSIS and portable for Windows x64/ARM64, AppImage, update feed, deep links, OAuth sign-in | 2–3 weeks |
| Rebuild the CI screenshot pipeline on `--snap`/`--script` (this part gets cheaper) | 1 week |
| **Total** | **roughly 3 months of focused agent work**, plus tracking Rune's churn every week |

The new Rune pins and the GPUI dependency conflict above rule out a gradual move inside one binary.

## When to look again

Reopen this if any of these happens:
- Rune tags a release or commits to a semver-ish cadence.
- Rune adds Windows ARM64 to its CI.
- We hit a GPUI wall we can't patch in the fork, such as accessibility being demanded by a customer, or IME/TSF.

Meanwhile, two things are cheap and worth doing:
- Move to **gpui 0.3.0** from crates.io.
- Borrow Rune's ideas: a `--snap` style offscreen render for our CI screenshots, and keeping model state out of UI entities, as `spike-core` shows. That keeps any future migration cheaper too.

## Reproduce

```sh
cd spikes/rune-tools
cargo build --release -p spike-rune -p spike-core      # Rune app and spike-ingest
(cd gpui-app && cargo build --release)                  # GPUI app (own workspace)
target/release/spike-rune --demo --snap rune.png --size 1280x800   # headless, any OS
opcua-sim --tags 10000 --rate-ms 100 --change-pct 100 --port 48610 # from opcua-bench
SPIKE_WS=<workspace on your own headless output> scripts/measure.sh 3 opc.tcp://127.0.0.1:48610
```

Both apps take the same launch flags:
- `--connect URL`, `--expand NODE` and `--monitor NODE`
- `--demo`, which fills 10k values without a server
- `SPIKE_METRICS=1`, which prints view-build timings
