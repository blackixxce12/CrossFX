# CrossFX architecture

This is the technical documentation of [CrossFX](README.md), for people who build it, package it,
script it or change it: why it is a rewrite, how it is built and what each part does, the audio
paths and the signal chains on both systems, the file formats, how the Windows installers and
FxSound LLC's driver fit together, and where CrossFX deliberately differs from the original
FxSound. What a user needs is in the [README](README.md); every option, the status document and
the files are in the manual page, [`packaging/crossfx.1`](packaging/crossfx.1) (`man crossfx`).

CrossFX is a native port of [FxSound](https://www.fxsound.com), FxSound LLC's system-wide audio
enhancer, written in Rust with [egui](https://github.com/emilk/egui). It runs on **Linux**,
rendering natively on Wayland and processing audio through PipeWire, and on **Windows 10 and 11**,
through WASAPI. It is a **fork**, not a wrapper: the original FxSound for Windows is C++/JUCE
talking to a virtual audio driver through WASAPI and COM, none of which exists on Linux, and every
layer has been re-implemented, but the DSP is ported from the original C rather than reinvented.
CrossFX is an independent community project, not affiliated with FxSound LLC.

**Contents**

- [Why a rewrite rather than a port of the existing code](#why-a-rewrite-rather-than-a-port-of-the-existing-code)
- [Requirements](#requirements)
- [The crates](#the-crates)
- [Building the packages](#building-the-packages)
- [Windows](#windows)
  - [The sound modes and the resolver](#the-sound-modes-and-the-resolver)
  - [The APO mode (Windows 11)](#the-apo-mode-windows-11)
  - [The virtual devices and the default devices](#the-virtual-devices-and-the-default-devices)
  - [The microphone lane](#the-microphone-lane)
  - [The original FxSound and other programs](#the-original-fxsound-and-other-programs)
  - [The FxSound driver](#the-fxsound-driver)
  - [The driver helper](#the-driver-helper)
  - [The APO helper](#the-apo-helper)
  - [Windows installers](#windows-installers)
  - [The release gate and CI](#the-release-gate-and-ci)
  - [The FxSound device's level after the original](#the-fxsound-devices-level-after-the-original)
  - [A real device that plays nothing](#a-real-device-that-plays-nothing)
  - [What Windows and the devices apply beside CrossFX](#what-windows-and-the-devices-apply-beside-crossfx)
  - [Where crossfx.exe finds its libraries](#where-crossfxexe-finds-its-libraries)
  - [The crash guard and the one restart](#the-crash-guard-and-the-one-restart)
  - [Settings, files and the command line](#settings-files-and-the-command-line)
- [Fonts](#fonts)
- [Running under Hyprland](#running-under-hyprland)
- [Scripts, status bars and D-Bus](#scripts-status-bars-and-d-bus)
- [How the audio path works](#how-the-audio-path-works)
- [The signal chain](#the-signal-chain)
- [The microphone chain](#the-microphone-chain)
- [Presets](#presets)
- [A preset per application](#a-preset-per-application)
- [Speed modes in the browser](#speed-modes-in-the-browser)
- [Deliberate differences from the original FxSound](#deliberate-differences-from-the-original-fxsound)
- [Implementation status](#implementation-status)
- [Documentation](#documentation)
- [Licences and notices](#licences-and-notices)


## Why a rewrite rather than a port of the existing code

| The original FxSound for Windows | Why it cannot come across | What replaces it |
|---|---|---|
| JUCE 6.1.6 GUI | AGPL framework built around its own event loop, `LookAndFeel` painting and HWND-backed windows | egui 0.38 with custom painters, one per JUCE `LookAndFeel` override |
| FxSound Audio Enhancer virtual driver | A signed Windows kernel driver, not in this source tree, and a driver of CrossFX's own would need Microsoft's signing; not buildable for Linux | Linux: a PipeWire virtual sink the application owns, plus a capture/render pair. Windows: a virtual playback device, which CrossFX captures from and plays on to the real device: FxSound LLC's driver itself, unmodified, which CrossFX's installers can install ([the driver](#the-fxsound-driver)); a virtual cable such as VB-CABLE that the user installs; or the driver of an original FxSound that is installed |
| WASAPI + COM endpoint enumeration | Windows-only API surface | Linux: the PipeWire registry. Windows: WASAPI and COM again, from Rust |
| `RegisterHotKey` global shortcuts | A Wayland client cannot grab global shortcuts, by design | Linux: the desktop's `GlobalShortcuts` portal, or compositor keybinds that call the CLI, forwarded over a control socket. Windows: `RegisterHotKey` again, with the chords the user records |
| Registry persistence | — | TOML under `$XDG_CONFIG_HOME` (Linux) or `%APPDATA%\CrossFX` (Windows), with the original's key names kept |

The DSP is the exception. `dsp/` in the original's tree is real C source, and it is ported
line-by-line: the filter designs, the effect algorithms and their coefficient mappings come from
the original, and where the original is defective 0.4.0 fixes it rather than copying it (see
[the deliberate differences](#deliberate-differences-from-the-original-fxsound)).

## Requirements

To build, on either system: Rust 1.100.0 or newer (edition 2024). `rust-toolchain.toml` pins 1.100.1,
which rustup installs by itself; `rust-version` in `Cargo.toml` is the floor a distribution's own
rustc must reach.

**Linux**

- PipeWire 1.0 or newer, and WirePlumber (or another session manager) to move the session default
  and applications' streams. Echo cancellation needs PipeWire's WebRTC canceller,
  `aec/libspa-aec-webrtc`; without it the microphone runs as before and says why.
- A Wayland compositor. Verified on a 17-check acceptance run across **sway, labwc, river, wayfire,
  KWin, niri and cosmic-comp**, and developed against Hyprland 0.56. X11 works through XWayland but
  is not a target.
- Build-time: `libxkbcommon`, `wayland`, `vulkan` or `libGL`, `pipewire` development headers, and
  `clang` — `pipewire-sys` runs bindgen in its build script and fails without libclang.

```bash
cargo build --release --bin crossfx
```

The binary lands at `target/release/crossfx` and can be run straight from there.

**Windows**

- Windows 10 version 1703 (build 15063) or later, or Windows 11, 64-bit. crossfx.exe uses
  functions that Windows 10 1607 brought, and the per-monitor DPI awareness (version 2) that 1703
  brought; both installers refuse an older Windows.
- A virtual playback device: FxSound LLC's driver, which CrossFX's setup program and `.msi` can
  install, or a virtual cable such as VB-Audio's VB-CABLE, which CrossFX never installs, downloads
  or bundles. On Windows 11 x64 the APO mode needs neither for the sound output: CrossFX's own
  render effect is installed by the x64 setup program and `.msi` and registered by its helper
  ([the APO mode](#the-apo-mode-windows-11)). [Windows](#windows) has the details.
- To build: the Windows Rust toolchain; `cargo build --release --bin crossfx` makes
  `target\release\crossfx.exe`. The packages are made by `packaging/windows/build-windows.ps1`
  (Inno Setup 6.3 or later for the setup program, WiX 7.0.1 with its UI and Util extensions for the
  `.msi`, the .NET SDK for WiX). The script also builds `crossfx-apo-setup.exe` from the root
  workspace and `crossfx_apo.dll` from the standalone `apo/` workspace with its own `Cargo.lock`;
  neither is part of the portable `.zip` or the Linux packages. The driver itself is added only by
  CI, from `packaging/windows/fetch-fxvad.ps1`'s checked output ([the driver](#the-fxsound-driver)).

## The crates

The workspace has fourteen crates: nine make up the program, and five are for Windows alone, mostly
the installers' and helpers' side (`crossfx-policy` is linked by the engine too). The dependencies
point one way. `crossfx-core`, `crossfx-rnnoise`, `sonora-aec3` and `crossfx-policy` depend on no
other crate of the workspace; the rest build on `crossfx-core`.

| Crate | What it is |
|---|---|
| `crossfx-core` | the shared vocabulary: units and scales, the settings and their file, the application store, the translations, the platform's capabilities, and the pure rules both systems share, among them the sound-mode resolver (`audio_mode`), what is known of FxSound LLC's driver (`fxvad`: the devnode classifier, the ownership rule, the record's reader, the bundled driver's constants) and, since 1.3.0, what stands between a device and the APO effect (`microphone_fit`, `apo_offers`), CrossFX's names on the virtual cable (`cable_names`), the speed modes' site rules and page tools, and the readers of OPRA's list and of a measurement microphone's file (`opra`, `mic_file`) |
| `crossfx-dsp` | the engine ported from the original: biquads, the graphic equalizer, the five effects, the limiter, the volume leveller, the spectrum, the voice chain; nothing allocates, locks or blocks once constructed |
| `crossfx-rnnoise` | RNNoise, vendored from `nnnoiseless`, with an in-place reset and its band gains exposed (BSD-3-Clause) |
| `crossfx-aec` | the echo canceller of the Windows microphone lane: WebRTC's AEC3 through `sonora`, a pure-Rust port (BSD-3-Clause, from crates.io), with only the canceller switched on |
| `sonora-aec3` | the AEC3 inside `sonora`, vendored from crates.io under its own name for one change to its delay estimate (`crates/sonora-aec3/README.md`), and put in the registry crate's place by `[patch.crates-io]` in both workspaces (BSD-3-Clause) |
| `crossfx-preset` | the `.fac` reader and writer, the TOML voice presets, the preset stores, the trash |
| `crossfx-audio` | the audio backends: PipeWire on Linux (two lanes, per-application routes, echo cancellation), WASAPI on Windows (two lanes on a virtual device; the sound modes' facts, the default devices, the exclusive-mode back-off, the guard's lane duty, the FxSound endpoint's level rule, and the APO mode: facts probe, CAPX transport, path U and the lease/blobs writer) |
| `crossfx-ui` | the egui front end: palettes, geometry, widgets, views and dialogs, among them the sound-mode and audio-input panes; it has no audio dependency and renders what it is handed |
| `crossfx-app` | the application: controller, command line, the control socket or pipe, D-Bus (Linux), the event stream, tray, notifications, the window shell, the browser script's server, the self-test, the crash guard |
| `crossfx-hardening` | Windows only: what an elevated helper needs ([the driver helper](#the-driver-helper)) |
| `crossfx-policy` | Windows only: `IPolicyConfig` for the default render endpoints and for the virtual cable's names, shared by the engine and the helper |
| `crossfx-driver-setup` | Windows only: `crossfx-driver-setup.exe`, the elevated helper the installers run to install and remove the driver; it also gives the virtual cable CrossFX's names and restores them where that needs administrator rights (`cable-names`) |
| `crossfx-apo-setup` | Windows only: `crossfx-apo-setup.exe`, the elevated helper that registers, repairs and removes CrossFX's APO effects ([the APO helper](#the-apo-helper)) |
| `crossfx-msi-actions` | Windows only: `crossfx_msi_actions.dll`, the custom actions the `.msi` needs besides what the helpers do, including the APO registration and rollback |

Besides the workspace, `apo/` is a standalone Cargo workspace for the Windows 11 APO effects:
`crossfx-apo` (the `crossfx_apo.dll` cdylib loaded by `audiodg.exe`: COM aggregation, the render
EFX and capture interfaces, the RT blocks around `crossfx_dsp`'s engines, the watcher threads and
CAPX heartbeats and meters; `+crt-static`, `/DEPENDENTLOADFLAG:0x800`, `panic = "unwind"`) and
`crossfx-apo-harness`
(its out-of-process COM and DSP tests). Its dependency tree is its own `apo/Cargo.lock`, included
in `THIRD-PARTY-NOTICES.txt`.

## Building the packages

Every [release](https://github.com/blackixxce12/CrossFX/releases) carries the packages below,
built by CI; the [README](README.md#install) says how to install them. This section is for
building them from a working tree. Build a real package rather than copying the binary around: it
puts the presets, the `.desktop` entry, the icons and the systemd user unit where the desktop
expects them, and your package manager takes all of it back out again. (The Windows packages are
under [Windows](#windows-installers).)

### Arch and derivatives

From the working tree you already have:

```bash
cd packaging
makepkg -f
sudo pacman -U crossfx-*-x86_64.pkg.tar.zst
```

`makepkg` runs the whole test suite as part of the build; pass `--nocheck` to skip it.

For the AUR there is one recipe, **`crossfx-bin`** (`packaging/aur/crossfx-bin/`): it
installs the prebuilt release tarball and needs no Rust toolchain. To build from source, use
`packaging/PKGBUILD` above.

### Debian and Ubuntu

`packaging/debian/` is a full Debian source package; `dpkg-buildpackage` wants it at the root of the
tree, so copy it there first:

```bash
cp -a packaging/debian debian
dpkg-buildpackage -us -uc -b
sudo apt install ../crossfx_*_amd64.deb
```

The `.deb` lands beside the source tree, not inside it. Use `apt` rather than `dpkg -i` so the
runtime dependencies are pulled in with it, and `-b` so only the binary package is built.
`DEB_BUILD_OPTIONS=nocheck` skips the test suite, which `debian/rules` otherwise runs in full.

One thing will bite before anything else: `Cargo.toml` sets `rust-version = "1.100.0"` and cargo
enforces that against any rustc, so neither Debian 13 (rustc 1.85) nor Ubuntu 24.04 (1.75) can build
this from the archive's toolchain. Install one from rustup, or build in a container. The reasoning,
and why lowering the floor is not the fix, is at the top of
[`packaging/debian/control`](packaging/debian/control).

### Fedora

```bash
rpmbuild -ba packaging/fedora/crossfx.spec
sudo dnf install ~/rpmbuild/RPMS/x86_64/crossfx-*.x86_64.rpm
```

The spec needs a vendored-dependency tarball beside it;
[`packaging/fedora/README.md`](packaging/fedora/README.md) says how to make one and how to build
in mock.

### Any distribution: the tarball

For anything else, or for anyone who would rather no package manager were involved:

```bash
packaging/build-tarball.sh
tar xf dist/crossfx-*-x86_64.tar.gz
sudo ./crossfx-*-x86_64/install.sh        # /usr/local unless you name another prefix
```

`/usr/local` is searched for presets alongside `/usr`, and first by a binary installed there, so
nothing needs configuring afterwards and a distribution package's presets under `/usr` never stand
in for the tarball's own.
The script always builds the binary from the tree it sits in first (with `--locked`; a no-op when
the build is current), and refuses to pack one whose `--version` is not the version in
`Cargo.toml`, so a binary left in `target/release` by an older checkout never ends up in a newer
archive.

A prebuilt tarball is attached to each [release](https://github.com/blackixxce12/CrossFX/releases);
check it against the release's `SHA256SUMS` before unpacking. It is this same script's output, built
on Debian 12's glibc so the binary runs on anything newer, and it carries the same `install.sh`. The
archive is a prefix in miniature: `bin/crossfx`, `lib/systemd/user/crossfx.service`,
`share/dbus-1/services/` (D-Bus activation), `share/applications/`, `share/icons/hicolor/` (the app
icon and the tray's three status icons), `share/crossfx/presets/`, `share/man/man1/crossfx.1`,
`share/metainfo/` and `share/doc/crossfx/` (README, this document, CHANGELOG, `NOTICE`, LICENSE, the
licences of the bundled RNNoise code, the Noto and Manrope faces and egui's Ubuntu Light, Hack and
icon faces, `THIRD-PARTY-NOTICES.txt`, the Hyprland rules and the autostart entry). `install.sh`
copies all of that into the prefix and rewrites the unit's `ExecStart` and `ExecStop`, and the
activation file's `Exec`, to `<prefix>/bin/crossfx`; it warns if the prefix is anything other than
`/usr` or `/usr/local`, because those are the only two the binary searches for presets. It refuses a
prefix inside a home folder, such as `~/.local`, where CrossFX keeps that user's own presets: the
home of whoever runs it, of the user `sudo`, `doas` or `pkexec` was run by, and of every account of
a person's the password database lists — any uid from `UID_MIN` of `/etc/login.defs` (1000 when it
names none) up, the high uids a directory service such as SSSD or FreeIPA gives people included, but
not 65534 or 4294967294, the ids of `nobody` and of an owner the system cannot map; run as root,
also anything under `/home` or root's home, and anything in a folder that belongs to a person's
account, which keeps clear the homes a directory service does not list. It also refuses a prefix
whose `share/crossfx` leads into such a folder, or already holds anything that neither the archive
ships nor an earlier `install.sh` put there, such as a user's own presets or unsaved edits. Over an
earlier install, `install.sh` upgrades: it removes the presets the earlier archive installed and
this one no longer ships, by the list `share/crossfx/.installed-files` it leaves at every install.
On an older distribution than Debian 12, build from source instead.

### What lands where

| Path | What |
|---|---|
| `/usr/bin/crossfx` | the binary |
| `/usr/share/crossfx/presets/Factsoft/`, `BonusPresets/` | the 34 factory and bonus `.fac` presets |
| `/usr/share/crossfx/presets/Input/` | the 13 voice presets, in TOML |
| `/usr/share/applications/io.github.blackixxce12.CrossFX.desktop` | the launcher entry |
| `/usr/lib/systemd/user/crossfx.service` | `systemctl --user enable --now crossfx` |
| `/usr/share/dbus-1/services/io.github.blackixxce12.CrossFX.service` | starts CrossFX, through that unit, for a D-Bus call |
| `/usr/share/icons/hicolor/*/apps/io.github.blackixxce12.CrossFX.{png,svg}` | CrossFX's icon, drawn at each size from 16 to 512 pixels and as an SVG, under the application id, the name the launcher and the notifications carry |
| `/usr/share/icons/hicolor/scalable/status/` | the tray's three status icons |
| `/usr/share/man/man1/crossfx.1` | the manual page: every option, the status document and the D-Bus interface |
| `/usr/share/metainfo/io.github.blackixxce12.CrossFX.metainfo.xml` | what GNOME Software and Discover show |
| `/usr/share/doc/crossfx/` | the README, this document and the CHANGELOG, `NOTICE` (the credits and the third-party components in one document), all four gzipped in the `.deb`, the Hyprland rules and the autostart entry |
| `/usr/share/licenses/crossfx/` | the AGPL, and the licences of the RNNoise code, the Noto and Manrope faces and egui's Ubuntu Light, Hack and icon faces built into the binary, and `THIRD-PARTY-NOTICES.txt`, the notices of the Rust crates it is built from (the `.deb` carries the licences in `/usr/share/doc/crossfx/copyright` and the crates' notices gzipped beside it); the Fedora package adds `LICENSE.dependencies`, the licence of each crate the binary is built from, and `cargo-vendor.txt`, the list of those crates |

CrossFX started by the user unit — enabled, or by a D-Bus call such as a status bar's — runs in the
systemd user manager's environment, not the compositor's. Where the compositor does not import
`WAYLAND_DISPLAY` into it (sway, and Hyprland without uwsm), that CrossFX has no display: it runs in
the tray, and asking for its window brings a notification that it could not be opened instead. A
window raised only because «Like the original FxSound LLC» is on — for a forwarded command line, as
the original does — that cannot be opened is just logged, and CrossFX keeps running, with or without
a tray. Import it when the compositor starts, with `exec dbus-update-activation-environment
--systemd WAYLAND_DISPLAY DISPLAY` in sway (`exec-once = ...` in Hyprland).

There is no AppImage or Flatpak. A Flatpak would be actively counterproductive here: the whole
point of the app is to own a node in your PipeWire graph and drive your real output device, and the
sandbox exists to prevent exactly that.

## Windows

CrossFX runs on Windows 10 version 1703 (build 15063) or later and on Windows 11, 64-bit. The
window, the presets, the equalizer, the effects, the voice chain, the translations and the command
line are one body of code on both systems; what differs is what sits under them: WASAPI instead of
PipeWire, a named pipe instead of the control socket and D-Bus, the notification area and toasts
instead of StatusNotifierItem and `org.freedesktop.Notifications`.
[`docs/1.0.0-windows-port.md`](docs/1.0.0-windows-port.md) lists every Linux feature and its state
on Windows, and [`docs/1.1.0-windows-modes.md`](docs/1.1.0-windows-modes.md) says, from a user's
side, what each sound mode is and how CrossFX lives beside the original FxSound and other users'
CrossFX. This section is the machinery: the sound modes, the virtual devices, the microphone lane,
FxSound LLC's driver and the installers that carry it, the crash guard, the status keys and the
files.

### The sound modes and the resolver

On Windows applications normally play into a virtual playback device; the **sound mode** says how
CrossFX processes that sound. In the APO mode there is no virtual device for the output: CrossFX's
own effect runs inside Windows' audio engine on the chosen speakers or headphones. The APO is the
only mode that does not use a virtual playback device. Application presets (Preset by
application) work in every mode, the APO mode since 1.3.0; the selector's application-presets
line is captioned **Preset by application** (W0), reads **One at a time** (W7) and its Details long
form is **The application's preset applies to all the sound** (W8).
`crossfx_core::audio_mode` holds the whole of the selector as pure code that
the engine, the window, `--status` and `--self-test` share:

| Entry | `audio_mode` value | What it is |
|---|---|---|
| 1 | `apo` | «APO», CrossFX's own render effect in Windows' audio engine (Windows 11 x64; [the APO mode](#the-apo-mode-windows-11)) |
| 2 | `cable` | a virtual cable, such as VB-CABLE, that the user installed |
| 3 | `fxsound-crossfx` | FxSound LLC's driver, installed by CrossFX's setup program or `.msi` |
| 4 | `fxsound-other` | the same driver, installed by the original FxSound or another program |

`auto`, "Choose automatically" in the window, is no entry of its own but the absence of a choice,
and is the default. The resolver, `audio_mode::resolve`, takes plain facts gathered by the Windows
backend (which devnodes are there and whether each works, the record of CrossFX's setup, the
installed edition, the cables, whether another session holds a lane, and the APO's `ApoFacts`:
Windows build, architecture, installed edition, Smart App Control, console session, eligible render
endpoints, registration and helper state, enhancements and effect packs, the engine's load verdict
and whether the APO is registered by default) and answers which entry runs and why each of the
others does not:

```text
auto:
  a working driver that CrossFX's setup installed, not held by another session  -> fxsound-crossfx
  else a working FxSound driver of another program, not held                    -> fxsound-other
  else the APO is usable and APO_DEFAULT_ON                                      -> apo
  else a virtual cable                                                          -> cable
  else                                                                          -> none (notice E3)
an explicit choice X: X if it can run, else `auto` without X, with notice N7; the choice stays saved
```

The order is deliberate: the driver, then the APO, then a cable. The APO is skipped by `auto` when
its build's default-on constant is false; an explicit choice of `apo` still runs it when it is
usable. Whether the original FxSound runs is no input: the mode does not change, the lane stands
aside while the original runs and the status says `waiting: original_fxsound`. A driver that is
disabled, has a problem code, has no playback device or is held by CrossFX in another user's
session counts as absent for `auto`, and its own reason still tells its state. The resolver never
writes the user's choice, so an unavailable choice comes back when its entry does, and it runs at
the start, after the endpoints are read, on `UiToAudio::SetAudioMode`, on resume, when the console
session changes and when the APO facts are re-read, never on a timer: only a change of the
effective entry acts, and switching hands the old lane's defaults back before the new one takes
them.

The reasons, as `--status` writes them, are for entry 1: `not_in_this_version`, `windows_10`,
`arm64`, `zip_edition`, `smart_app_control`, `other_session`, `no_eligible_device`,
`enhancements_disabled`, `effect_pack`, `not_loaded` (the engine's negative load verdict for this
run, before `not_set_up` and `restart_pending`), `not_set_up` and `restart_pending`; for the
entries 2 to 4: `no_cable`, `original_installed`, `arm64`, `install_failed` (with the helper's exit
code), `not_installed`, `msi_feature_off`, `no_driver_in_setup`, `zip_edition`, `removed`,
`restart_pending`, `no_endpoint`, `disabled_device`, `disabled_endpoint`, `problem_code` (with
Windows' code), `other_session` and `no_driver`. The old table row `in_development` remains only
for the selector's earlier wording and its translation audit; no 1.2 resolver produces it. Each
reason has a label in the translation tables, which is also the sentence notice N7 quotes: "“%s” is
unavailable, so CrossFX uses “%s”. %s."

The window's side is `crates/crossfx-ui`: `modes.rs` holds the entries' names, the reasons, the
remedies and the notices' texts, and `dialogs/mode_pane.rs` and `dialogs/mode_details.rs` draw
**Settings > Experimental**, whose audio selector has two tabs in its 24 pt heading row:
**Audio output** (the sound mode) and **Audio input** (the microphone path). `AudioTab` is UI
state only. The tabs are focusable with Enter/Space and Left/Right switching; the remembered
row is kept per tab and dropped when the tab changes. On **Audio output** the pane draws the four
rows in this order, a status line (In use, Chosen automatically, Waiting: the original FxSound is
running, Stopped: the device is in exclusive use, Stopped: another user's CrossFX uses it), seven
detail lines for the entry under the pointer or selected, and one button row with "Details…" and
the entry's action buttons. Entry 1 is focusable always and selectable when it is usable,
`not_set_up`, `not_loaded` or `restart_pending`; its buttons are <Set up:> (English "Set up:"),
<Restore> / <Start now:> for `not_loaded` and `restart_pending`, and the secondary
**<Remove APO:>** ("Remove APO:") whenever the APO is registered or its removal is pending.
A chosen APO with one of those primary actions keeps its panel and button while the pointer is
below the rows (1.2.2), so the rows crossed on the way to the button cannot hide it.
The actions open a confirmation dialog; the application then runs the elevated helper
`crossfx-apo-setup.exe` in the background (bounded time,
UAC cancel and exit codes turned into notices), sends `UiToAudio::RefreshApo` and re-reads the
facts. «Restore» and «Start now…» are disabled with a hover tooltip while the original FxSound
runs. Removing asks the engine first to disengage the side being removed: `UiToAudio::DisengageApoOutput`
on the output tab (render effect only) or `UiToAudio::DisengageApoInput` on the input tab (capture
effect only); the engine keeps that side disengaged until `RefreshApo`, so no engaged blob is
written while the helper removes the registration and restarts Windows Audio, and the other side
stays engaged. The legacy `UiToAudio::DisengageApo` disengages both. The saved `audio_mode` stays as
it was; a pending removal is told after a restart. The output tab's Remove APO runs `remove --render-only`; its Set
up runs the full path E (`register --restart-audio`), which also syncs a due capture microphone.
On **Audio input** the pane draws two rows — **APO** (1.3.0; "CrossFX microphone (APO)" before)
and **Virtual cable** —
a status line (In use, Chosen automatically, Microphone processing is off, or the hovered row's
honest reason), the "Choose automatically" link and right-click reset when the choice is explicit,
seven detail lines (Needs, Windows 10, Echo reference, PC sound, Voice Clarity, Default device,
The original FxSound), and one button row: Details, the primary action (Set up… / Restore / Start
now… for the capture effect's state, or **Get VB-CABLE…** for a missing cable), and a
capture-only **Remove APO…**. An unavailable APO row is greyed, focusable and reports why; a row
waiting for an audio-service restart or reload is selectable with its repair action, and its
panel and primary button stay while the pointer is below the rows (1.2.2); while
microphone processing is off both rows are selectable to save a choice for later and no primary
setup action is enabled. Entries 3 and 4 on the output tab open a "FxSound driver" dialog that
says whose driver it is (FxSound LLC's, unmodified, and that CrossFX is not affiliated with FxSound
LLC), its source and its two licences. Entry 1's Details dialog says what the APO effect is, its
scope, its limits and the remedy for its current reason; the Audio input Details dialog says the
capture paragraphs, the RAW and Voice Clarity limits and the remedy for the input reason. After an
explicit pick on either tab the link "Choose automatically" appears under the status line; it, and
a right click on a row, put the choice back to `auto`. The Audio output tab's Microphone line
reads "Chosen in Audio input".

Since 1.3.0 the Audio input tab and the Microphone page also say of the selected microphone whether
the APO works on it, needs the user's consent or cannot be used and why, name the connected
microphones that suit it, and mark the others "no APO". That is a first look, taken without
administrator rights (`crossfx_core::microphone_fit`); what can be agreed to in detail is the
elevated helper's answer ([consent](#the-apo-mode-windows-11)).

The **Audio input resolver** (`audio_mode::resolve_input`, `InputFacts`, `InputResolution`) is
independent of `AudioMode` and takes plain facts: whether a cable is installed, free and in use,
whether the output claims the only cable (by the actual output plan, including a twin playback
endpoint), whether the output is APO (effective, or chosen while being set up or waiting for a
restart), host eligibility facts (Windows 11 x64, installed copy, Smart App Control, console
session, capture build constant), the selected microphone's eligibility, `input_enabled`,
`pc_sound_in_mic`, capture restart-pending/load-failed flags and whether a capture registration
exists. `audio_input_mode = "auto" | "apo" | "cable"` is the saved choice (absent in older files,
read as `auto`; unknown values kept verbatim and run as `auto`). `auto` keeps 1.2.0: a free cable
wins; otherwise with an APO output an eligible registered microphone uses the capture APO and an
eligible unregistered one is the set-up target (`not_set_up`, `intended = apo`); unavailable APO
reports its honest reason; with a non-APO output and no free cable the path is `none` with the
cable reason and auto never chooses the APO. Explicit `apo` is independent of the output and of
an installed cable: it runs `apo` when available and registered, or reports `not_set_up`,
`restart_pending` or `not_loaded` with `intended = apo` and no cable fallback; when genuinely
unavailable (Windows 10, ARM64, ZIP, SAC, outside console, `mic_apo = none`, ineligible
microphone, `pc_sound_in_mic`, no microphone) the choice stays saved, reports
`unavailable = { apo, reason }` and falls back to `auto` without the APO (a free cable if there is
one, else `none`). Explicit `cable` requires a free cable and otherwise reports `unavailable =
{ cable, no_cable | needs_second_cable | cable_in_use }` with path `none`, never the APO.
`input_enabled = false` always gives path `none(input_off)` and clears setup targets and
unavailability while keeping the choice. Input reasons use their own vocabulary and codes under
the `audio_input` status namespace (`not_set_up`, `restart_pending`, `not_loaded`, `windows_10`,
`arm64`, `not_installed`, `smart_app_control`, `other_session`, `mic_apo_none`, `no_cable`,
`needs_second_cable`, `cable_in_use`, `enhancements_off`, `vendor_effects`, `effect_pack`,
`device_format`, `ineligible`, `input_off`, `no_microphone`, `pc_sound_in_mic`).

`audio_mode` in `settings.toml` is `auto` | `apo` | `cable` | `fxsound-crossfx` | `fxsound-other`,
written only when it is not `auto`, and read leniently: a value this version does not know is kept
as it was and run as `auto`, and written back verbatim, so a later version finds its own value again
and nothing is moved aside to `.bad`. `audio_input_mode` is `auto` | `apo` | `cable`, written only
when it is not `auto`, read the same lenient way, and absent in 1.2.0 and earlier files (read as
`auto`, so 1.2.0 files behave as before). A saved explicit `apo` that cannot run now shows the
reason and the usual N7 fallback and comes back when the APO is usable again; a 1.0 file has no such
key and reads as `auto`. The application writes a paper record of the mode in
`HKCU\Software\CrossFX\Mode` (`audio_mode`, `effective`, `effective_at`, `mic_apo_due`), on changes
and at exit, which the helper's `register --from-installer` reads from the console user's hive for
its due check and its capture path reads: the bare braced endpoint GUID of the microphone the
capture effect is due on, `""` when it is due on none, or `cable` when a virtual cable carries the
microphone in its place, the only value that takes registrations off. Before the engine's first
capture snapshot the app treats the due as unknown and preserves the stored value. Linux has no
sound modes and ignores the key.

On the command line, `--audio-mode=auto|apo|cable|fxsound-crossfx|fxsound-other` sets and saves
the output choice; for `apo` it prints a deterministic note pointing to Settings > Experimental >
Audio output and that no elevation is raised from the command line.
`--audio-input-mode=auto|apo|cable` (alias `--audio_input_mode`) sets and saves the input choice;
for `apo` it prints a deterministic note pointing to Settings > Experimental > Audio input; on
Linux both choices are saved with a note and change nothing. `--status --json` carries, additively
under schema 1:

- `audio_mode`: `chosen`, `effective` (`null` when no entry can run), `reason`, `waiting`
  (`original_fxsound` or `null`) and `entries`, the four entries each with `id`, `available` and
  `reason`; `null` on Linux and until the engine has read the endpoints;
- `audio_input` (1.2.1): `chosen`, `path` (`apo`, `cable` or `none`), `effective`, `intended`,
  `state` (the reason code of a `none` path), `unavailable` (`{ id, reason }` or `null`), `entries`
  (the two input entries each with `id`, `available`, `reason`), `capture_registered` and
  `capture_pending`; `null` on Linux and until the first input resolution;
- `apo`: `{ "shipped": false }` in a build without the APO; otherwise `shipped: true` and
  `registered`, `removed_by_user`, `state` (the reason code or `usable`), `render_slot: "efx"`,
  `default_on`, `registered_by`, `pending_removal`, `heartbeat` (`null` or the 1:1 fields of the
  80-byte heartbeat: `pid`, `lock_serial`, `mode`, `applied_generation`, `applied_major`,
  `applied_minor`, `state` as `processing|pass_through|disengaged|unsupported_format|
  out_of_memory|fxsound_endpoint`, `sample_rate`, `channels`, `frames_total`, `processed_frames`,
  `written_at`, `budget_left_frames`), `fresh` and `microphone`: `null` only when the build has
  no capture effect (`MIC_APO = none`); otherwise `{ path: cable|apo|none, endpoint, state,
  reference, echo, cap_held, reference_packets, raw_supported, heartbeat, fresh }`. Outside
  `path = "apo"` the public `microphone` object carries `endpoint`, `state`, `reference`, `echo`,
  `cap_held`, `reference_packets`, `raw_supported` and `heartbeat` as `null` and `fresh: false`
  (the internal snapshot stays for the UI and the due record); `state` is the endpoint reason
  code or `engaged`/`disengaged`/`not_set_up`/`not_registered`/`not_loaded`/`restart_pending`/
  `enhancements_off`/`effect_pack`/`device_format`/`unsupported_format`/`out_of_memory`/
  `reference_format`; since 1.3.0 it also has `meters` (`off`, `waiting`, `live`, `listening`,
  `old_effect`, `held_before`, `denied`, `in_use`, `no_microphone`, `no_answer`, `null` outside `apo`) and
  `alignment` (how the echo reference meets the microphone, `null` without live meters); the capture heartbeat has the 620-byte `CFXJ` fields 1:1 (`pid`,
  `lock_serial`, `mode`, `applied_generation`, `applied_major`, `applied_minor`, `state`,
  `sample_rate`, `channels`, `echo_cancel`, `reference_id`, `echo_verdict`, `cap_held`,
  `reference_packets`, `frames_total`, `processed_frames`, `written_at`, `budget_left_frames`);
- `fxsound_driver`: `present`, `kind` (`fxvad` or `dfx`), `version` and `date` where CrossFX's
  record has them, `installed_by` (`crossfx` or `other`), `problem`, `problem_code`,
  `held_by_other_session` and `last_install_outcome` (the helper's last exit code);
- `edition`: `setup`, `msi` or `zip` (any copy that is not an installed one);
- `exclusive_hold`: per lane, `virtual_device`, `device` or `null`;
- `original_fxsound_running`.

The text `--status` has `audio_mode:`, `audio_input:`, `apo: <state>`, `fxsound_driver:` and
`exclusive_hold:` lines; `--watch` has `audio_mode`, `audio_input` and `apo` events, `apo`
comparing the object without the moving frame counters, the capture frames/packets and
renewal-only generation/timestamp while emitting on capture path, state, echo verdict, cap,
reference and freshness changes; `--self-test` has `audio_mode`, `audio_input`, `apo_registration`
(registry-only, covering the capture COM class, lists and context keys too), `fxsound_driver`,
`original_fxsound` and `third_party_notices` checks, and its `virtual_device` check is
mode-aware.

Notices, as the application raises them (all in the 29 translation tables):

| Notice | When |
|---|---|
| N1, N2, N3 | another application holds the virtual device (N1), the real device (N2) or the microphone and its cable (N3) in exclusive mode; the lane stopped and gave the default back, the notice names the device and offers "Try again" |
| N4 | the driver the mode ran on is gone (variants for "never installed", "installed by CrossFX and gone", for the `.msi`, and for "installed with a restart pending that did not start") |
| N5 | the driver is installed but disabled in Device Manager or in Sound settings, has a problem code or no playback device |
| N6 | the original FxSound runs and the lane stands aside, with the hint that the original has its own start with Windows |
| N7 | the explicit choice cannot run, so CrossFX uses another entry |
| N8, N9, N10 | another program fights CrossFX for the FxSound device, and the lane stands aside, with "Try again" (N8); or the lane stands aside for a program the user told CrossFX to step aside for, while it runs, and N8 names it, with "Process in CrossFX again"; this session is not the console's, so another user's CrossFX has the device (N9); a program that plays to both the FxSound device and the real device may be processing it too, with a "Step aside for …" button naming it (N10), and a Windows notification whose click opens the window while the window is out of sight, once per program in a run |
| N11 | CrossFX was restarted after an unexpected stop |
| E3 | no mode can run: where CrossFX's setup could install the driver, "No playback device: add the FxSound driver", else 1.0's "No virtual playback device: install VB-CABLE" |
| A9 | once, to a 1.0 user whose cable CrossFX 1.1 no longer uses |

The settings file gains `audio_mode_notice` (absent in a 1.0 file, `checked` in a file 1.1 creates,
`shown` or `checked` once decided), `known_processors` (the programs the user told CrossFX to step
aside for: since 1.1.5 only asked about at once, never stood aside for without asking) and
`fxvad_restart_seen`, each written only when set.

A notice is kept as what it says, not as a finished text (`Words`, `crossfx-app/src/app/words.rs`):
the standing and the kept notices, the desktop alerts that wait for a window and the lines of the
diagnostics are put into words when they are shown, in the language in force then. When Settings or
`--language` changes the language, `App::language_changed` makes the tray's labels, the browser
summary and the notice that is up in the new language, its time and its button kept, or takes the
notice down if its words cannot follow; the event stream (`--watch`, the D-Bus `Notice` signal),
which was told when the notice was raised, is not told again.

### The APO mode (Windows 11)

CrossFX 1.2.0's APO is a **render EFX** (an effect for the whole device in the default playback
slot) loaded by Windows into `audiodg.exe` for the chosen speakers or headphones. The identifiers
are fixed in `crossfx_core::apo`: the render class
`{91BC3E81-F29D-42B3-BA25-D4B37A334F0A}`, the CAPX property-store context
`{26D96DA3-889A-428C-AF87-43F63C8EAB7A}`, the discovery context
`{E8BCF830-411E-4E16-8B82-EA21E4BDDE84}`, the blob format/property ids
`{A25D3749-77F6-4870-A404-01E60533DB2B}` PIDs 2 (control blob), 3 (heartbeat), 4 (meters) and,
since 1.3.0, 5 (the answer about a test sound); the
DLL is `crossfx_apo.dll`, the helper `crossfx-apo-setup.exe`. The endpoints carry the class in the
composite EFX list `{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15` and the mode list
`{d3993a3f-99c2-4402-b5ec-a92a0367664b},7` containing `{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}`
(DEFAULT); the classification and list rules are mirrored by the helper and the engine's read-only
probe so the selector and the helper agree. EFX is used everywhere for render in 1.2.0: there is
no MFX/pin path. The same DLL and helper also carry the **capture APO** for the microphone
("CrossFX microphone" in the registry, "APO" in the window; D31, rev 5): its own fixed identifiers in `crossfx_core::apo` are the capture class
`{7C4E2A91-5B63-4D8F-9E12-A6D3F0C4B8E7}`, discovery GUID
`{6F2B8C14-3E7A-4D95-A1C6-2B9E5D7F0A38}`, capture FMTID `{B6E2C4D1-9A57-4F38-8C20-5D1E7A9B3F64}`
with PID 2 (control blob) and PID 3 (heartbeat), the shared `APO_CONTEXT_GUID` for context keys,
list `{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14` and mode list
`{d3993a3f-99c2-4402-b5ec-a92a0367664b},6` (`{DEFAULT}`, or `{DEFAULT, COMMUNICATIONS}` in the
communications-only build); the `mic_apo` build constant is `default` in the 1.2.0 candidate. A
build with `APO_SHIPPED = false` has the entry `not_in_this_version` and ships no APO files;
`APO_DEFAULT_ON` is the separate default-on gate.

**The effect and its real-time path.** `crossfx-apo` is a cycle-collected custom COM aggregator
outside the loader lock path (the harness checks refcounts, `DllCanUnloadNow` and allocation-free
`APOProcess`/`Process` with a counting allocator and a one-shot panic arm that falls back to a
bit-exact copy). `Initialize` accepts `APOInitSystemEffects3`, `2` and `1`; the render EFX is not
per-stream-mode, so a zero `AudioProcessingMode` (or struct 1, which has no mode field) is DEFAULT
and explicit other modes (MEDIA, MOVIE, COMMUNICATIONS, RAW, SPEECH, unknown) stay direct
pass-through with latency 0 for the object's life. The device is the collection item whose endpoint
id yields a valid CrossFX context key; where that is not exactly one it falls back to the last item
(what E1b observed) and an object with no valid endpoint id stays pass-through with no
watcher/heartbeat. A locked DEFAULT object processes 2–8 channels and 16–192 kHz through
`crossfx_dsp::Engine` and, since 1.3.0, the stages the output lane has beside it (below).
Out-of-scope formats accept the lock
as direct pass-through with latency 0 and heartbeat `unsupported_format`; an allocation failure in
`LockForProcess` accepts pass-through and reports `out_of_memory`. `GetLatency` is the engine's
look-ahead latency when in scope (constant per lock, also during pass-through), 0 for non-DEFAULT
or unsupported locks. Every output block is produced by the current source and the shell fades to
silence over 10 ms and back over 20 ms when the source changes (no crossfade click); pass-through
is bit-exact *delayed* at unity, the Windows device volume being the only volume. `DspParams::mute`
is a 20 ms ramp to silence in the shell while the chain keeps running; `power = false` is never sent
as `engaged` and if seen is treated as disengaged. Events (filter-state reset, spectrum reset,
processed-time reset, reverb tail stopped/moved) travel as fixed wire counters; the legacy
`reset_filter_seq` fires only when slot 0 did not change with it. A fresh engagement syncs the event
counters so an old reset does not fire again.

**The wire and the watcher.** The writer puts a `VT_BLOB` in the endpoint's CAPX `User` store:
16-byte header ("CFXA", major 1, minor 0, body length 356, reserved), then `engaged`, `generation`,
`renewed_at` (UTC FILETIME), `lease_ms` (2 000–30 000 ms; 0 or out of range means stale, never
clamped), legacy `reset_filter_seq`, eight event counters, and the sanitised `DspParams` table.
Unknown major or bad length decodes to disengaged; a same-major higher minor decodes the v1.0 prefix
and ignores its tail; any future `renewed_at` is stale. The effect's non-RT watcher thread (one per
locked object, bounded join, re-armed registry notification plus a 1 s poll, a disjoint `Volatile`
store for its writes, at most four detached threads, `DllCanUnloadNow` refuses while one lives)
publishes the blob through a triple buffer, re-evaluates the lease, charges the RT frame budget, and
writes the **heartbeat** (80 bytes: magic "CFXK", schema 1, pid, lock serial, mode, applied
generation, applied major/minor, state, sample rate, channels, reserved, `frames_total`,
`processed_frames` zeroed by event slot 2, `written_at`, `budget_left_frames`) and **meters** (80
bytes: magic "CFXM", schema 1, processed frames, timestamp, sample rate, active, peaks, ten
spectrum bands, finite and clamped). `processing` is reported only when locked, DEFAULT, the
published blob is engaged with power on and the RT budget is positive; otherwise the state is
`pass_through`, `disengaged`, `unsupported_format` or `out_of_memory`. Unlock writes a final
pass-through heartbeat and inactive meters; the engine treats freshness as `written_at` non-zero,
not in the future and at most 5 s old, and `processing` as fresh + mode 0 + `Processing`. The RT
block never allocates, locks, reads a clock or makes a syscall; the watcher, CAPX and registry
calls are non-RT.

**Calibration, soft stop and test sound in the effect (1.3.0).** Blob minor 1 adds a custom
reverb; minor 2 appends a fixed 756-byte extension with the soft stop, the output calibration
(headphone profile, speakers, delays, room cuts, the hearing check's gains, the full-range
response) and the request for a test sound; the table of offsets is in the header of
`crossfx_core::apo_stages`. Minor 3 (1.3.5) appends the tuning by ear: 332 bytes, a profile's
filters and the loudness the window states for a preview; the largest blob is 1,492 bytes of the
4,096 the property may hold. Every part is read fail-closed on its own, and a writer uses minor 2, and 3, only when there is
something in it, so an older DLL plays what it knows as before; the heartbeat's `known_minor` tells
the window whether the sweep and the tuning can be asked for. The effect runs soft stop → chain → mute →
hearing → test sound → speakers → response → room; the filters are designed on the watcher thread
and reach the RT block through a triple buffer. A test sound plays at most once: its id is the
request's `FILETIME`, and an id older than the lock or than 3 s is not played. Its gain is worked
out by the effect itself, under the same ceilings as the lane's, whatever the blob says. The
heartbeat adds `known_minor` and `channel_mask`; an older DLL leaves them 0, and with something
saved to play the window and `--status` then say `effect_outdated` (Windows loads the new DLL after
a restart).

**The engine side.** The Windows engine (`crossfx-audio/src/wasapi/apo.rs` and `mod.rs`) probes the
read-only facts: Windows build, architecture, installed edition, Smart App Control, console session,
the eligible hardware render endpoints (not virtual, not an FxSound driver devnode, not combined
Bluetooth; audio enhancements not off; no Windows effect pack; valid EFX/mode lists), COM class,
DLL, `AudioEngine` entry, context key and endpoint lists, and the helper's readable `EngineState`
(`RemovedByUser`, `RestartPending` with the boot marker). It overlays its dynamic negative load
verdict and feeds `ApoFacts`. The writer keeps an `ApoSession` (generation, events, params, last
blob, last push, last write error) on the control beat (33 ms while APO wants work, heartbeat poll
200 ms, meters poll 100 ms), renews the lease every 2 s and writes immediately on parameter/event
changes or engage/disengage, with a 200 ms retry after a failed CAPX write and one log per distinct
error. It targets one registered eligible render endpoint at a time: the main-role Windows default
if it is registered, else the user's selected real output (and sets Console+Multimedia defaults to
it), else the first registered endpoint; none means no engagement. Picking a real registered
output in the UI sets it as target/defaults; picking a virtual or ineligible device while APO is
effective does not retarget. On engagement every other registered/listed endpoint gets a
disengaged blob first; leaving for a lane writes `engaged = false` and waits for a fresh
acknowledgement (`applied_generation >= disengage_generation`, state not Processing, or a 2 s
bounded wait) before the output lane stream starts; entering APO from a lane stops the lane and
hands the defaults back first. In APO mode the output lane is stopped and its target is the real
endpoint so the microphone lane's far-end rules see what the user hears; the input lane still plans
its cable and the far end. Power off, sleep, shutdown, detach, exit, the original FxSound running
and console loss disengage; the crash guard (`crossfx.exe --guard`) calls
`crossfx_audio::disengage_apo_all_registered()` as an explicit duty whenever it is free, and the
lease is the backstop if both processes die. If the target is playing with no fresh Processing
heartbeat for 5 s, or the registration has read broken for 30 s in a row, the engine runs path U: the
console-session app removes only its own compiled-in CLSID from the endpoint's composite EFX `,15`
by read-modify-write in `FxProperties` (re-reading before writing, deleting the value if empty,
never touching other CLSIDs or lists; bumping the same code never adds), sets the negative load
verdict, re-probes, resolves the next mode, disengages and waits for its acknowledgement before the
fallback lane starts (see "When CrossFX itself takes the output's effect off" below).
`UiToAudio::RefreshApo` clears the verdict and re-probes;
`UiToAudio::DisengageApoOutput` disengages and suspends the render effect until `RefreshApo`,
`UiToAudio::DisengageApoInput` does the same for the capture effect alone, and `UiToAudio::
DisengageApo` does both for older callers.
`AudioToUi::ApoStatus` carries the latest heartbeat snapshot, `fresh`, `processing`, `engaged`,
`target`, `load_failed`; output status and meters are synthesized from the heartbeat and CAPX
meters.

**When CrossFX itself takes the output's effect off.** The rule is the microphone's (below), since
1.3.1; before, one bad reading took the effect off every output for good. Besides "Remove APO…",
uninstalling and an installer under an enforcing Smart App Control, only path U does it:
- A fault of the registration has to be read for 30 s in a row (`apo::BrokenRegistration`, shared
  with the microphone: readings more than 5 s apart, as over a sleep, do not count together, and
  another fault has a time and one attempt of its own). A COM class, `AudioEngine` entry or DLL that
  is not as it should be, or Smart App Control, is every output's fault; a missing context key is
  that of its own output alone. Never while `restart_pending`, and only in the console session.
- The load watchdog's verdict is on the output it watched, and takes the effect off that one alone.

Until a fault has lasted that long, APO mode goes on as if nothing had been read, so that no mode,
default device or notice changes for a moment without the DLL: also at the start and right after a
set-up. It is not to hide unprocessed sound: when the target plays and its heartbeat is not fresh,
the mode is left at once with `not_loaded`, the registration stays, and the mode comes back with the
next healthy reading. An enforcing Smart App Control is no misreading and ends the mode at once.

Which outputs failed is kept until `RefreshApo` or a restart of CrossFX. The mode reads `not_loaded`
when the output the user hears is one of them (the main default, or the output lane's device while
that default is virtual), or when none is left that did not fail; another output that is set up is
processed again once it is chosen, and the sound is never moved to it. For the same reason an output
that has our context key and no longer lists our CLSID, which is how path U leaves one, reads
`not_set_up` while it is the one heard, at a later start too, even if others are set up. While there
is such a failure or such an output, so does an output that the effect was never set up on, unless
the user's pick has the effect: a lane processes its sound, which APO mode would pass by without a
word. With no failure, APO mode does pass it by.

**Between APO mode and a lane the sound stays on its output.** The mode is judged by the output that
is heard, so if the change of mode moved the sound, it could undo itself, and so on every few
seconds. Entering APO mode, the lane therefore gives the default back to the output it was heard on,
not to the user's last pick (`Lane::give_back_to`); only where that output has no effect and the
pick has one does the default go on to the pick. Leaving it, the lane's rules find the output the
effect ran on as the device the lane is on, whatever is ranked above it
(`Engine::leave_the_lane_where_the_effect_ran`). Three things still move the sound: a device that
went, whose place the rules fill; without a ranking, the user's pick that is back; and the user. A
pick of an output the effect failed on or has gone from, or after either of one it was never set up
on, in CrossFX or in Windows' settings, ends the mode and the lane goes there, with a ranking too. A
pick made in Windows' settings in APO mode is saved, with a ranking too
(`AudioToUi::DesktopPick::in_apo_mode`), if the effect is set up on that output or the pick ends the
mode. With a ranking, one that APO mode passes by is not saved: Windows may have gone there by itself,
to a monitor that woke, and the next start would leave the sound there unprocessed. At a start the
lane chooses by the ranking or the saved device, as in every other mode.

**The capture effect (the microphone's APO).** The capture object is a second COM class in
`crossfx-apo` (`capture.rs`, `capture_shell.rs`), with non-delegating inner/outer `IUnknown`,
`IApoAcousticEchoCancellation` + `IApoAcousticEchoCancellation2` (desired reference
`POST_VOLUME_LOOPBACK`; Windows may grant NONE), `IApoAuxiliaryInputConfiguration` and
`IApoAuxiliaryInputRT` (render exposes none of the four AEC interfaces). Since 1.3.0 it accepts
float32 microphones of 1–8 channels at 8–384 kHz (1–2 channels at 16–192 kHz before), else
`S_FALSE` with a float32 suggestion and channel clamp; a lock outside scope is bit-exact
pass-through with latency 0 and heartbeat `unsupported_format`. The canceller and the voice chain
always run at 48 kHz: any other rate is resampled on the way in and out (`resample.rs`), and of
more than two channels the voice is taken from the front pair or the centre as the channel mask
says (the first channel where there is no mask) and written to all. It processes its selected mode
(DEFAULT; or COMMUNICATIONS with DEFAULT pass-through in the communications-only build) and, where
the user agreed to it, RAW, with a heartbeat and meters of its own (PIDs 5 and 6); other and
unknown modes are bit-exact pass-through latency 0. `GetLatency` is fixed per lock: the canceller
+ voice-chain (and resampler) latency while engaged at lock, 0 for a
lock taken disengaged; mid-lock disengage/budget expiry uses the 10 ms/20 ms dip into delayed
bit-exact pass-through at the locked latency. Blob magic is **`CFXC`** (16-byte header, major 1,
minor 0, body length, body: engaged, generation, renewed_at FILETIME, lease_ms 2–30 s, echo_cancel,
then the `InputDspParams` frozen table; fail-closed decode, future/stale/`power=false` treated as
disengaged); it is written to the microphone's CAPX User store under capture FMTID PID 2 and
renewed every 2 s with a 10 s lease by the control thread (33 ms coalescing, 200 ms retry, one log
per distinct error). Heartbeat magic is **`CFXJ`**, schema 1, 620 bytes: pid, lock_serial, mode,
applied generation/major/minor, state (0 pass_through, 1 processing, 2 unsupported_format,
3 out_of_memory, 4 fxsound_endpoint, 5 disengaged, 6 reference_format), sample_rate, channels,
echo_cancel, cap_held, reserved, echo_verdict (0 unknown, 1 absent, 2 removed, 3 heard),
reference_len, reserved, reference_id [u16;260], ref_rate, ref_channels, ref_packets,
frames_total, processed_frames, written_at, budget_left_frames; freshness is written_at non-zero,
not future, at most 5 s old, `processing` requires fresh + processing mode + Processing.
`AcceptInput` transfers frames, `BUFFER_SILENT` and `u64QPCTime` (converted with
`QueryPerformanceFrequency`, so a non-10 MHz QPC machine is correct) only when the property
signature is `'ACP2'`, reads unaligned safely, and copies into a preallocated wait-free SPSC ring
sized in `AddAuxiliaryInput` (which is allowed only unlocked, at most one aux, fallible
`try_reserve_exact`; an oversized packet is dropped whole and counted, never truncated). The RT
path drains the ring into `crossfx-aec::lane` `FarFifo`, analyzes the render reference, runs the
canceller, presence test (cap while echo presence is not yet cleared), `InputEngine` voice chain,
and delay line with no allocation/lock/syscall/log (measured by the harness counting allocator;
a one-shot OOM arm yields pass-through + `out_of_memory`; headroom probe and `InputEngine::try_new`
failures do the same). The reference uses the last collection item or the `AddAuxiliaryInput`
init collection, `IsInputFormatSupported` answers `S_FALSE` float32 mono at the mic rate, and a
wrong reference format reports `reference_format` with `echo_cancel`/`cap_held` false and the
canceller bypassed (voice chain runs). The delay hint is set at creation and on a device/reference
change with `set_stream_delay_ms` without resetting the canceller; the presence test uses the same
hint. The capture watcher (one thread per locked capture object, epoch-guarded, bounded join,
detached cap, `DllCanUnloadNow` refuses while alive) reads User blob changes and writes the
Volatile heartbeat and, while a v1.1 blob asks for them (somebody is looking at the microphone's
page, or a `--watch --meters` stream is open), the live meters and spectrum (PID 4) with how the
echo reference meets the microphone. `Initialize` accepts structures 3/2/1, rejects a
repeat call with `APOERR_ALREADY_INITIALIZED`, selects the context-keyed collection item as own
endpoint (fallback last, invalid id => pass-through with no watcher), and a discovery-only call
never locks or watches.

**Capture paths, registration and the engine.** System eligibility requires `MIC_APO != none`,
Windows 11 x64, an installed setup/MSI edition and SAC not enforcing. Microphone eligibility is as
in 1.2.0 (hardware PnP devnode working, not FxSound, not combined Bluetooth, `FxProperties` present,
every capture CLSID list `{d04e05a6…}` 1,2,5..20 absent/empty, `,14` absent or exactly our CLSID
alone (duplicates rejected), `Disable_SysFx` not 1, effect pack absent/inactive or the exact Windows
default microphone pack allowlist (Voice Clarity; Enabled=1 without a name and any unknown active
pack fail closed), device format of 1–8 channels and REG_BINARY WAVEFORMATEX ≥ 18 bytes, mode list
well-formed). Since 1.3.0 two of these are questions to the user instead of refusals: disabled
enhancements and a maker's effects (**Consent**, below). The capture resolver is now `resolve_input`
(1.2.1) and is independent of the output mode: explicit `apo` runs the capture effect even with an
installed cable and whatever output mode; explicit `cable` requires a free cable and never falls
back to the APO; `auto` keeps 1.2.0 (free cable first; capture APO only with an APO output and no
free cable; potential capture APO unregistered -> `not_set_up` with `intended = apo`);
`input_enabled = false` gives `none(input_off)`. `pc_sound_in_mic` is unavailable in the capture
path and resolves to `none` with reason `pc_sound_in_mic`; the cable/lane path is required and its
lane handles the mixing. `resolve_capture_path` computes the actual output plan and cable plan (one
cable claimed by the output or its twin leaves none for the input; a second cable is free),
publishes `AudioToUi::AudioInput`, and runs after the output rules whenever the output took or freed
a cable, whatever the output mode. The helper registers the capture effect on path E (`repair`/
explicit `register`) and on the input tab's `register --capture-only` / `repair --capture-only`,
only for the single console-due eligible microphone from `mic_apo_due` (full endpoint id or bare
braced GUID normalized to the bare GUID), never from `register --from-installer` and never from task
C: it writes capture COM class + `AudioEngine` entry, protected context keys/DACL, `,14 = [capture
CLSID]`, mode list `{DEFAULT}` (or comms-only list exact), read-back and CAS. Registrations on other
microphones stay, and so does one on the due microphone when that is not eligible for now; only a
due of `cable` removes them, and a failed set-up rolls back the due microphone alone. Capture-only
registration runs the same elevation, placement, host, console-SID, journal-integrity and
`finalize_dll` checks as path E and touches only the capture side (render COM, lists and
`EngineState.Registered` untouched); its Audiosrv restart rule looks only at capture endpoints and
active recording sessions, never at the render fail-closed empty-list rule unless the shared APO DLL
was replaced while a render registration is present: then it also records the render restart
pending, checks active render sessions in the restart gate, and clears only the render pending it
raised itself (an older render `restart_pending` is preserved). It clears capture pending fields
only when the capture sync did not fail and no capture registration is present. Capture journal
entries (`flow = "capture"`, fixed capture keys, `context_created`/`context_prior_existed`, strict
validation) are written only when capture changed; failed registration rolls back lists, context
key, COM and journal; a write-ahead `CaptureRestartPending` + `CaptureAudiosrvPid`/`CaptureBootId`
in `EngineState` is written before the list change and restored on failure. Path E defers the render
restart decision until after the capture sync and makes one combined `Audiosrv` restart decision
covering render and capture changes (a capture write after a single render restart otherwise stayed
unloaded until reboot); task C clears the capture pending flag when a new Audiosrv instance/boot or
zero references ends it, and path U/path E/watchdog treat a pending add as not removable. The
helper's `plan`/`status` JSON/text add `capture_endpoints` and `microphone` documents;
`remove`/`unhook`/`finalize` scan both roots, use zero remaining references (not a removed flag) to
decide cleanup, restore capture COM/task/context as appropriate, and roll back a run's created
context/COM/task. `remove --capture-only` removes only the capture registration (render COM, lists,
journal entries and `EngineState.Registered` stay); `remove --render-only` removes only the render
registration and keeps the capture registration, capture journal entries, capture COM and context
keys; a render-only pending removal's finalizer and task C check whether a capture registration
remains and preserve the capture side and its journal. The app derives `mic_apo_due` as
`Option<String>`.

**When CrossFX itself takes the microphone's effect off.** Bringing a registration back needs an
administrator prompt, and one that is not in use passes the voice on as it is, so the rule is
narrow (since 1.3.1):
- `cable`, the one word that removes: the input's path is the cable, its lane has been heard
  processing on that path, and the saved and the running choice are both `cable` (one that `auto`
  found, or that stands in for a chosen APO, does not count: it can be gone in a moment). Once this
  is no longer so, a stored `cable` becomes `""`: a removal that has not come about does not come
  later.
- a GUID: the selected eligible microphone when the input runs in the capture APO (`path = apo`), is
  the APO set-up target (`not_set_up`, `restart_pending`, `not_loaded` with explicit `apo`, or
  `auto` with an APO output) or an input set-up is in progress. It says where the next set-up
  registers the effect; other microphones keep theirs.
- `""`: due on no microphone, with nothing registered or after a `cable`. It removes nothing.
- unknown (`None`): the stored record stays. So it is before the first capture snapshot and first
  input resolution, while a helper runs or its completion awaits the new resolution, in a copy no
  installer made, and whenever the effect is registered but out of use: processing off, no or a
  busy cable, `pc_sound_in_mic`, an ineligible or missing microphone, an unavailable APO.

An older version's `""` therefore removes nothing either. A failed or cancelled helper restores the
record from before it. Only a change to `cable` wakes task C. Besides this, the effect goes by
"Remove APO…", by uninstalling, by an installer under an enforcing Smart App Control, and by path U
below when Windows cannot load it.

A hidden SYSTEM task `CrossFX Engine Repair` (registered through Task Scheduler COM/XML with fixed
action `<ProgramFiles>\CrossFX\ crossfx-apo-setup.exe task-c`, SYSTEM principal, logon + one-minute
repetition + on-demand, IgnoreNew, PT2M, SDDL granting the console user's SID Run only; app wake via
COM `IRegisteredTask::Run`, failures logged, 2 s in-process cooldown; delete/query with System32
schtasks) reads `mic_apo_due` once: `cable` => remove all capture registrations; anything else,
absent, empty, a GUID or unreadable => no change (it never adds); `MIC_APO = None` => clear all
regardless of due. It removes only our compiled-in CLSID by CAS, restores the mode list only if it
still equals ours, deletes context keys at zero references, clears the capture pending flag, and
deletes the task/COM when zero capture references remain; it never restarts Audiosrv and never
writes `Disable_SysFx` or vendor values. Console-user SID resolution fails closed on failure and
never falls back to SYSTEM `S-1-5-18` (the SYSTEM hive is not the console user's); an absent or
unreadable due record therefore leaves capture registrations untouched rather than reading SYSTEM's
record.

**Capture engine, watchdog, calibration and UI.** With the input using the capture rules (`path =
apo`, or `apo` as set-up target) the input lane is off with no stream and no error, its target is
the selected microphone; with `cable` the ordinary lane runs. `CaptureApoSession` engages only on
the selected registered microphone when the capture path is `apo`, input enabled, awake, in the
console session, original FxSound not running, not suspended/restart-pending/no hold, and disengages
on power off/sleep/shutdown/exit/original/console loss/input switch to cable/ cable
arrival/DisengageApoInput (every registered/listed capture endpoint; failed disengage writes are
retried at 200 ms). `resolve_mode` no longer disengages or stops the capture path when the output
leaves APO: the input path is independent (1.2.1). `check_original` is armed on the frequent 2 s
beat whenever the input uses the capture rules (including a non-APO output with an explicit APO
input) and warns with the APO original wording; starting the original disengages the capture blob
and quitting re-engages it. A switch from the capture path to cable stops any capture-only
measurement, disengages the blob and does not hold the lane start on a capture acknowledge (unlike
render's bounded wait): the disengaged blob stops processing at the next lock and the lease is the
backstop. Heartbeat poll is 200 ms; status snapshot publishes meaningful changes at once and
coalesces frames/renewals to 1 s; `--status`/`--watch` expose the filtered `apo.microphone` object
(only `path = "apo"` carries endpoint/state/reference/echo/ heartbeat). Capture path U (console
only, never while `restart_pending`) runs on a registration that has read broken for 30 s in a row
(SAC enforcing, COM/DLL/context missing; a file being replaced or held for a moment does not count)
or, for the target microphone alone, on the load watchdog verdict: non-RAW (`raw_supported ==
Some(false)`), a fresh graph observed inactive→active, no fresh heartbeat of any state since arming
(any fresh heartbeat — pass-through/disengaged/terminal — proves load), the shared-mode
Initialize-only probe confirms `Shared` (exclusive `AUDCLNT_E_DEVICE_IN_USE` or unavailable never
counts), two such negative transitions under one registration; it removes only the capture CLSID,
sets the negative load verdict (`not_loaded`) of those microphones, re-probes and disengages; the attempt flag
resets on a healthy probe, `RefreshApo` or another fault (a fault being its kind and its
microphones), which also has 30 s of its own. No context-key removal marker is written (documented decision, same
as render: task C never re-adds, path E is explicit and U's removal is the durable state). The
calibration wizard in the capture path asks for its temporary capture-only measurement stream with
`UiToAudio::CaptureMeasurement(true)` (separate from `KeepInputAwake`, so viewing the microphone
meters opens no stream in this path; no render/cable stream, no device write, feeds
`InputDsp`/meters only while measuring): RAW where `raw_supported=true` with the blob engaged,
otherwise it holds the blob disengaged and starts a forced non-RAW stream only after a fresh
acknowledge with the disengage generation applied and a new lock (modular wrap-safe check; 2 s
bound; fresh old-lock Processing => `MicrophoneInUse`, otherwise `CouldNotConfirm` and endpoint/last
ack logged); the stream closes on end/cancel/error/power/sleep/device/cable/path change and the blob
re-engages exactly once on release; hold tokens are unique per wizard session, an active hold is not
overwritten, and an external Released ends the wait. Status failure texts "Another program is using
the microphone. Close it and try again." and "CrossFX could not confirm that the microphone's sound
is unprocessed. Try again." are in all 29 tables. Settings > Microphone shows the capture layout
whenever the input path is the capture APO or its set-up target, independent of the output mode:
path line, honest reason, read-only "Chosen by Windows: %s" echo reference with role hover, RAW hint
only when RAW is supported, and Set up/Restore/Start now for due states; the Audio input tab's
Details carries the capture paragraphs (independent of output, Windows choosing the echo reference,
possible virtual reference when output is on a driver or cable, RAW/Voice Clarity notes); the
no-cable notice names both paths and links to Settings > Experimental > Audio input when the host
and selected microphone support the capture APO, keeping the VB-CABLE wording and link otherwise.
The live meters (1.3.0) come from the effect's heartbeat while some program records from the
microphone; with the Microphone page in sight and nobody recording, CrossFX keeps a capture stream
of its own open for them (`crossfx_core::apo::CaptureMetersState`: `live` or `listening`), neither
reading nor storing the sound, and Windows shows its microphone icon. A `--watch --meters` stream
asks the effect for its meters (`UiToAudio::WatchInputMeters`) but, unlike `KeepInputAwake`, never
opens the microphone. Windows' Voice Clarity is likely off on that microphone while the effect is
set up there and returns when removed; the crash guard disengages capture blobs on exit like render;
`disengage_apo_all_registered` covers capture endpoints too.

**Consent (1.3.0).** The helper's `plan --json`, read without rights, says for one device what
stands against the effect and what would be changed; `crossfx_core::apo_offers` turns the user's
ticks into the switches of one `repair`. Each is a separate consent, none ticked in advance, asked
with one administrator prompt, and "Remove APO…" puts back what was there: audio enhancements on;
a microphone maker's effects **beside** CrossFX's (ours first, in the composite list) or
**instead** of them (the maker's stream and endpoint effects keep running); CrossFX's effect for
RAW streams too (not beside a maker's effects); exclusive control of the device forbidden; and
setting a known microphone up again on another port. Settings the plain journal could not restore
exactly are journalled in `HKLM\SOFTWARE\CrossFX\EndpointSettings`, which every account may read
and only administrators may write. A helper older than 1.3.0 is not given the switches.

**What the APO does not do.** Exclusive-mode streams (unless the user forbade exclusive control of
the device), calls on devices with a separate communications mode where Windows bypasses the
render effect, RAW render streams and unknown playback modes play unprocessed, and so do render
formats outside 16–192 kHz / 2–8 channels; the effect is unsigned, so Smart App Control blocks it
and the selector shows `smart_app_control` with the driver/cable fallback; a same-user process can
write the CAPX User/Volatile values of a device it owns, which is accepted as bounded by the
compiled-in DSP and lease and documented in the design's threat model. On the capture path the
effect does not process exclusive-mode streams, RAW streams it was not set up for, or unsupported
formats, a wrong-format reference bypasses the canceller, and PC-sound-in-mic is unavailable. The
release gate and live
E1b/L11 and capture M1/M4/M7/M8/M9 record is described below; the capture M rows passed the product
live check on the owner's PC on 2026-12-21.

### The virtual devices and the default devices

CrossFX stands on a virtual playback device that is installed. The Windows backend
(`crates/crossfx-audio/src/wasapi/`) finds FxSound's driver first by its devnode, never by an
endpoint's name or id: the bound service (`FXVAD`, or `DFX12`, `DFX11_1`, `DFX11_0` for the drivers
before it), else the hardware and compatible ids, and only where neither says anything the name.
`crossfx_core::fxvad::ownership` then says whose devnode it is: CrossFX's when its record and the
tag it wrote on the devnode say so, another program's otherwise (the original FxSound's on most
machines); the helper and the application call the same function. No endpoint GUID of FxSound's is
kept anywhere: FxSound re-creates its endpoint with a new one when it reinstalls its device.
Cables are recognised by their adapter's name, which their drivers set and Windows does not
translate; VB-Audio's also by the service and hardware id of the parent devnode, and by CrossFX's
journal of the names it changed.

**CrossFX's names on the virtual cable (1.3.0).** While CrossFX stands on VB-Audio's virtual cable,
the playback device the speakers' lane uses is called **CrossFX Output** and the recording side of
the cable the microphone's lane uses **CrossFX Input**; the cable's other devices keep VB-Audio's
names (`crossfx_core::cable_names`, `wasapi/cable_names.rs`). A second setting
(`cable_names_bare`, off) also takes "(VB-Audio Virtual Cable)" off those devices. The names are
properties of the endpoint written through `IPolicyConfig` without restarting the audio service;
where that is refused, the window offers to do it through `crossfx-driver-setup.exe cable-names`
with an administrator prompt. Nothing is written that cannot be put back: what a property held is
journalled before it is written (`cable-names.toml`; `HKLM\SOFTWARE\CrossFX\CableNames` for the
helper), a name the user gave is left alone, and a refused name undoes the ones given before it.
The names go back when the switch is turned off, each one when its lane no longer needs the cable
(the speakers through the APO or the FxSound driver; the microphone not through the cable), and at
uninstall (`crossfx.exe --uninstalling`, then the helper's
`--restore`). Which of the cable's two playback devices a lane takes does not change with the
names: the order is the one of the names they had before. A program that remembers a device by its
name rather than its id sees each of these changes as a new device. An entry of the journal
stops being `done` before its name goes back, so a return that was cut short is not taken for the
user's own change; and a name whose original is only inferred, because neither journal has it
(another account gave it), is marked `guessed` and goes back only when the switch is turned off or
at uninstall.

The output lane makes the virtual device the default of the two playback roles, console and
multimedia, while it runs, captures it with WASAPI loopback, runs the music chain and plays the
result on the device chosen in the window. It leaves the communications role where it was, so calls
keep the device the user chose for them. Each role is remembered before it is taken and given back
before the streams stop: on Exit, at the end of the Windows session and when the power goes off.
The input lane takes all three roles on its cable's recording side. A default that Windows puts on
a cable by itself (a cable just installed, a device that went away) is Windows' doing and is put
back where it was; a default the user put on a cable stays theirs. A record under
`%LOCALAPPDATA%\CrossFX` (`claimed-defaults.toml`) lets the next start put back what a killed run
left, and the crash guard does it at once ([the crash guard](#the-crash-guard-and-the-one-restart)).

**At the first installation of the driver Windows makes the new device the default in all three
roles.** The setup program's helper reads the three defaults before it installs, waits until no
default has changed for two seconds (at most fifteen), and puts every role that Windows moved back
to the device it was on, through `IPolicyConfig` (`crates/crossfx-policy`). A role it cannot put
back (an old device that is gone or was none, a restart that is needed, the `.msi`, which runs as
LocalSystem in session 0, and an installer started by another user's token) is left to CrossFX's
first start: the record says `DefaultsRestore = pending`, and the engine's start-time one-shot,
which acts only for the user the setup named (`DefaultsUser`), puts every role still on the FxSound
device back, communications included. `%LOCALAPPDATA%\CrossFX\fxvad-defaults-done.toml` marks it
done. A newly arrived FxSound endpoint's first defaults are put back the same way while CrossFX
runs. The lane then uses the FxSound device for music and system sounds while it processes.

With no virtual device on the machine CrossFX processes nothing and says so in the window, which
offers a **Get VB-CABLE…** button; Settings > Audio offers it too for as long as no virtual cable is
installed and the sound output could go through one (not while it runs through the APO or the
FxSound driver; 1.3.0)
(one row, with "No virtual cable installed" beside the button and the rest in its tooltip), and so
does the cable's entry under Settings > Experimental > Audio output. It opens
VB-Audio's own page, <https://vb-audio.com/Cable/>, in the browser. The user downloads and installs
VB-CABLE there, under VB-Audio's terms: CrossFX does not bundle, download or install it, and never
will. When it is installed, CrossFX picks it up without a restart.

A cable you install can take over the default devices on its own, because Windows offers a new
device every role. CrossFX does not take that for your choice: it puts such a default back where it
was, and leaves alone a default you put on a cable yourself.

### The microphone lane

The microphone has a lane of its own: a capture stream from the chosen microphone runs the voice
chain and writes to the playback side of a virtual cable, whose recording side applications record
from, and the cable's recording side becomes the default microphone. FxSound LLC's driver has no
recording side, so the lane itself needs a cable in every sound mode. It takes a cable the
speakers' lane does not stand on (`wasapi::endpoints::plan`): in the driver modes one cable is
enough, in the cable mode the two lanes need two. VB-CABLE has two playback points, `CABLE Input`
and `CABLE In 16ch`, which play into one recording point, so a lane on one of them leaves the other
no cable of the microphone's own: applications recording from that cable would hear the microphone
mixed with everything the speakers' lane plays into it. 1.0 let the microphone lane take that
twin; 1.1 does not (the shared-twin guard), and with one cable for both the microphone has none
until a second is installed. With the speakers' lane off, one cable can process the microphone.

**The capture APO path (1.2; independent input choice from 1.2.1)** is the alternative: an
independent input resolution decides whether the microphone runs through this ordinary lane
(`cable`), through CrossFX's capture effect in Windows' audio engine (`apo`), or not at all with an
honest reason ([the APO mode](#the-apo-mode-windows-11): the capture effect, eligibility, helper
registration, task C and the calibration stream). In 1.2.1 explicit **CrossFX microphone (APO)**
(named **APO** since 1.3.0) runs the capture effect whatever the output mode and even when a virtual
cable is installed; explicit **Virtual cable** needs a free cable (a second one when the output
claims the only one) and never falls back to the APO; `auto` keeps 1.2.0's rule (a free cable
installed wins; otherwise the capture APO only with an APO output and no free cable; a non-APO
output with no free cable leaves the microphone unprocessed with the cable reason). In the capture
path the lane is off with no stream and no error, PC-sound-in-mic resolves to `none` with reason
`pc_sound_in_mic`, and the calibration wizard opens a temporary capture-only stream.

**With no usable microphone path, no microphone can be picked (1.1.3; refined in 1.2.1).**
`App::read_cables` looks whether a cable is installed and asks the input resolution whether the
microphone can be processed: a free cable, or the capture APO when the host supports it and the
input can use or set it up (explicit APO, or auto with an APO output). Sets
`UiState::microphone_needs_cable` and `TrayState::microphone_needs_cable`; never on Linux. While
it stands, the microphones are grey in the Pro and the Lite view, in Settings > Microphone (the
whole list: its order picks a microphone too) and in the tray, the lists say Off, and every way to
pick one, `App::select_device` included, ends in `App::say_microphone_needs_cable`: the notice for
12 seconds. Where the capture APO can run the notice names both paths (virtual cable or APO for the
microphone) and links to Settings > Experimental > Audio input (`NoticeLink::AudioInput`);
otherwise it keeps the VB-CABLE wording with the button "Get VB-CABLE…" (`NoticeLink::VbCable`).
The tray menu cannot take a click on a grey row, so `TrayCommand::GetVbCable` is a row of its own
under the microphones, as the speed modes have theirs; Settings > Microphone has the button beside
its title, since the notice is behind that window. `--input=NAME` and `--next-input` are refused
whole, with exit code 1 (`commands::picks_a_microphone`), so that a `--preset` after them does not
go to the speakers; `--input=off` is not refused, and no keyboard shortcut picks a microphone.
The saved choice is not written by a refused pick, and a saved microphone stays saved: at the
start the notice comes with the same sentence, and `--status` still has `input.enabled = true` (it
is the setting). The greying ends when a cable appears or the input path becomes usable. 1.1.2
let the pick through and the lane failed with "No virtual cable left for the microphone: install
one".


**The microphone and echo cancellation.** Since 1.1 the microphone lane is an ordinary part of
CrossFX on Windows, as on Linux, and its voice chain has WebRTC's AEC3 echo canceller in front of
it (pure Rust, nothing to install). In a call with headphones, a little of the headphones' sound
leaks into the microphone; the call application's own canceller would take it out, but CrossFX's
voice chain changes that leak in ways a canceller cannot follow (a gate, a compressor, makeup gain,
noise suppression), so CrossFX takes it out first, where it is still a plain echo. **Settings >
Microphone > Echo cancellation** is on by default on Windows. The canceller takes the echo from
what you hear: a loopback of the real playback device, chosen in this order:

1. the device picked under **Settings > Microphone > Echo reference** («Источник эха» in Russian);
   "Automatic", the default, leaves the choice to the rules below;
2. the device a call application that records from CrossFX's cable plays to (AyuGram set to
   play to "Headphones", say);
3. the device CrossFX's speakers' lane plays to — also while the original FxSound runs and the
   lane stands aside. CrossFX cannot read which device the original plays to (that is in the
   original's own settings); normally it is the same one, and if you hear another, pick it under
   **Echo reference**;
4. the default playback device for communications, then the default device (a virtual one is
   skipped: nobody hears it directly);
5. the last device the speakers' lane played to.

With none of them, the microphone runs without cancellation and Settings says *unavailable ·
choose a device under "Echo reference"*. When the device chosen changes, the microphone's stream
restarts for it once the new choice has held for half a second, so the other side hears a short
break in your voice then; a choice that changes back sooner restarts nothing.

The list beside the checkbox (`echo_listening` in the settings file, `crossfx_core::EchoListening`)
says what the user hears the PC on. In headphones the canceller starts by counting on no echo. In
the lane "Automatic" goes by the far device's form factor. The microphone effect gets its reference
from Windows, so there "Automatic" takes headphones only where the default playback device and the
default communications device both are; the word travels in the capture blob's flags (bit 1) and is
taken at the effect's next lock.

Until the lane has
found that no echo is left, the voice preset's makeup gain is held up to 3 dB lower, so that a
preset with gain such as "Noisy Room" has no echo to build a howl from. `crossfx --status --json`
says under `echo_cancel` which device the echo comes from and why (`far_end`, `far_end_from`)
and what the lane measured: whether an echo is heard in the microphone at all (`echo_heard`; with
headphones that do not leak there is none), whether what is left of it is no louder than the room's
noise (`echo_removed`), how much came off (`removed_db`, which cannot exceed what the echo stands
over the noise), and `echo_left`, set when three judged seconds in a row heard an echo left in —
the one value that means something is wrong. AEC3's own `erle_db`, `converged` and `echo_found`
follow a slow estimate of its own and are no verdict.

The microphone lane is `Off` until you pick a microphone: CrossFX captures nothing and takes no
cable for it before that. Whether it comes up is its own switch's alone, as on Linux; 1.0's
Settings > Experimental > Microphone processing is gone and decides nothing. So settings from 1.0
that still have the lane switched on (it was turned on once, and Microphone processing turned off
later) bring it up at the first start of 1.1, with echo cancellation; pick `Off` under Settings >
Microphone to stop it.

**Your PC's sound along with the microphone (Windows, 1.2).** `Settings::pc_sound_in_mic` (off by
default; an older file reads as off and the key is written only when on) adds what other programs
play into the processed microphone after the whole voice chain, so that the other side of a call
hears a game or a video as well as the voice. The pure parts live in `crossfx-audio/src/pc_mix.rs`
and the Windows capture thread in `wasapi/pc_sound.rs`; the microphone stream calls
`PcMixSession::mix` on each block after the chain.

- **What is tapped, and what is excluded.** A thread of its own decides when recording programs
  are present; the whole playback endpoint is never looped back (a recorder may start at any
  moment and a call's far end could be in its loopback). With no recording program positively
  identified nothing is mixed (`Idle`). A capture session counts whether it is Active or Inactive
  (an open push-to-talk stream) on every active capture endpoint; the system sounds' session,
  CrossFX's own sessions and its own PID are skipped, and PID 0 or an unreadable session fails
  closed. While one or more programs record, only per-process loopback
  (`ActivateAudioInterfaceAsync` + `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK` on Windows 11 or
  Windows 10 build 20348 and newer) is used: one include stream per non-excluded process tree
  rendering on the tapped endpoint (CrossFX's output device, or the default playback device),
  mixed frame-aligned on a common 48 kHz QPC timeline. The recording program, its process tree,
  every process of the same executable and CrossFX's own PID are excluded. System sounds belong to
  no process tree with process loopback and are not added. A program that captures only playback
  (loopback) cannot be told apart by the Windows session API: a documented boundary.
- **Mixing.** Captured audio is converted to 48 kHz stereo `f32` into a lock-free ring (0.48 s)
  with a damped PI drift controller (about 2000 ppm) and adaptive polling (250 ms active, backing
  off to 1 s idle, woken at once by session notifications, with retry backoff for failed
  activations). The PC part is added at -6 dB with a 30 ms gain ramp; a soft limiter acts only on
  the PC component, so voice samples are never altered. It keeps mixing while the microphone is
  silent, muted or idle. The thread is cooperatively cancellable through the shared stop flag and
  publishes its state against the actual shared value; no state or audio is published after stop.
  Nothing touches another program's volume, mute or sessions.
- **Fail closed and status.** Per-process loopback is unavailable on older Windows, and whenever
  activation fails or processes/sessions/render endpoints cannot be read, nothing is mixed and the
  state says why: `old_windows`, `capture_unknown`, `process_unknown`, `render_unknown`,
  `unavailable`, `no_output`, `idle`, `starting`, `microphone_off` (the status also has the empty
  detail while mixing). `--status --json` carries `pc_sound_in_mic: { on, running, detail }`
  (additive under schema 1), the text status has a `pc_sound_in_mic:` line while on or blocked,
  and `--watch` emits a `pc_sound_in_mic` event when its state changes. In the capture APO path
  there is no output mix point: the capture path resolves to `none` with reason `pc_sound_in_mic`
  while a registration stays; the cable/lane path carries the mixing. Whether Windows ducks the
  voice sent to VB-CABLE during a call is a separate live check that needs VB-CABLE installed.

**Microphone calibration in the capture APO path.** The ordinary calibration wizard (room, normal
speech and loud speech) runs in the capture path through a temporary capture-only measurement
stream: RAW where `raw_supported=true` with the blob engaged, otherwise it holds the blob
disengaged and starts a forced non-RAW stream only after a fresh acknowledge with the disengage
generation applied and a new lock (2 s bound; a fresh old-lock Processing reports "Another program
is using the microphone...", otherwise "CrossFX could not confirm that the microphone's sound is
unprocessed..."); the stream closes on end/cancel/error/power/sleep/device/cable/path change and
the blob re-engages exactly once on release. The output calibration's microphone measurement
(K3/K5) is separate ([the output calibration](#the-output-calibration-114)); where the effect also
processes RAW streams, CrossFX switches it off on that microphone while either measurement runs,
so what it records is unprocessed.

Where the microphone supports it, CrossFX captures it in RAW mode, without Windows' own capture
processing (Voice Clarity, the driver's noise suppression or gain): nothing of Windows' stands in
front of the echo canceller and the voice chain, and the voice preset does the work. The voice
may be quieter than in 1.0, and the room's noise louder: nothing in CrossFX follows the input level
to make up for Windows' gain. Raise the voice preset's makeup gain, or run Settings > Microphone >
**Calibrate microphone…** again; if you calibrated the microphone in 1.0, calibrate it again,
since that calibration was measured with Windows' processing. A microphone that does not support
RAW is captured as in 1.0, with Windows' processing; `crossfx --status --json` says which as
`input.raw`. Applications that record the microphone themselves still get Windows'
processing.


### The original FxSound and other programs

Only one program can process a device at a time. While a process named `FxSound.exe` (in any case,
the engine's rule) runs, **the output lane stands aside** whatever the mode: it takes no default and
processes nothing, and says why (notice N6, the status line, the tray's tooltip and
`waiting: original_fxsound`), and it processes again when the original closes. CrossFX never reads,
changes or deletes the original's files, settings, driver or start-up entry: its own settings are in
`%APPDATA%\CrossFX`, its own start-up entry is the value `CrossFX`, and neither shares a name with
the original's. The original's own device and CrossFX's driver device are the same driver under the
same names, which is why CrossFX's setup never installs the driver while the original is installed
and never removes it while the original is installed.

Other users and other programs are handled by rules of their own:

- **Several users.** The console session wins: a CrossFX whose session is not the console's stands
  aside (N9, "Stopped: another user's CrossFX uses it"), whatever the mutex says, and a session
  notification handler tells it when that changes. The `Global\CrossFX.Lane.<hash>` mutex, one per
  virtual endpoint, is only a hand-over aid: the console session's lane waits for it at most two
  seconds and then renders anyway (`lane_mutex_untrusted` in the log), so that a program squatting
  the mutex cannot silence the console's user.
- **Another program processing the FxSound device.** A program that keeps taking the default device
  back from the lane (three moves within ten seconds) is fighting it: the lane stands aside by
  itself and offers "Try again" (N8). A program that plays both to the FxSound device and to the
  lane's real device may be processing the same sound: once it has done so for ten seconds, CrossFX
  goes on, names it and offers "Step aside for …" (N10); the notice goes when the program no longer
  plays to both. While the window is out of sight the question is a Windows notification too, once
  per program in a run, whose click opens the window. CrossFX never stands aside for such a program
  by itself (1.1.5): only the user's "Step aside for …" does, and then for as long as a process of
  that name runs in this session — its pauses change nothing, nor does a real device that goes and
  comes back; another user's process of that name counts for nothing (`WTSEnumerateProcessesW`
  gives every process's executable name and session ID without opening it, so an ordinary user's
  own processes are told from another user's too; a process whose session cannot be read counts as
  running, as does every one when this process's own session cannot, and an unreadable list ends
  nothing) — with N8 naming it and "Process in CrossFX again". The lane takes over again, and
  says so, when the program has closed, or when other programs could be heard on the FxSound
  device (a session's own meter above -60 dB, not a stream merely held open) for four seconds while
  it put nothing on the real device; "Process in CrossFX again" ends it too, without a word, and the
  program is then not asked about until it has closed. A lane switched off or moved off that
  FxSound device stands aside for nobody, without a word, and the program may be asked about again
  once the lane processes; whether it has closed is looked at whatever the lane does, with no real
  device too. "Step aside for …" that cannot be acted on at once (the lane off the FxSound device,
  or aside already) is kept until it can, for as long as the program runs, unless the lane is
  switched off or "Process in CrossFX again" is clicked first. The answer is kept in
  `known_processors`, which only has a program on it asked about at once, at its first look, rather
  than after ten seconds.
- **Exclusive mode.** When another application holds a device in exclusive mode
  (`AUDCLNT_E_DEVICE_IN_USE`), the lane stops, hands the default back and waits, without a retry on
  a timer, until the device or the session changes or the user clicks "Try again" in the notice
  (N1 to N3; `exclusive_hold` in the status). 1.0 retried every few seconds.

### The FxSound driver

CrossFX's installers can carry FxSound LLC's **FxSound Audio Enhancer** driver (`fxvad`, DriverVer
03/17/2021, 14.1.0.0), x64 only: unmodified, attestation-signed through Microsoft ("Microsoft
Windows Hardware Compatibility Publisher", which does not mean Microsoft tested or endorses it),
and with its own two licences: FxSound LLC's changes are under the GNU AGPL version 3 (Copyright
(C) 2021 FxSound LLC) and the parts derived from Microsoft's Virtual Audio Device Driver sample
under the Microsoft Limited Public License 1.1 (Portions Copyright (c) 1997-2000 Microsoft
Corporation). FxSound LLC stated its conditions for redistributing it in
[fxsound-app#668](https://github.com/fxsound2/fxsound-app/issues/668) (now Discussion
[#683](https://github.com/fxsound2/fxsound-app/discussions/683)) and said in
[fxsound-driver#10](https://github.com/fxsound2/fxsound-driver/issues/10) that it is fine with
CrossFX redistributing the driver on the same licensing terms and acknowledgement requirements.
That is a permission to redistribute and nothing more: CrossFX is not affiliated with FxSound LLC,
the device keeps FxSound's own names, and problems with the driver as CrossFX installed it go to
CrossFX. The same facts, written for a user, are in the README's "The FxSound driver (Windows)".

**The source, honestly.** FxSound LLC publishes the driver's source at
`https://github.com/fxsound2/fxsound-driver/tree/v14.1.0.0` (commit `2771cd28`). The shipped binary
was built by FxSound LLC in 2021 and predates that tag: at the tag, `fxvad/common.cpp` allocates the
timer and the DPC with `ExAllocatePool2`, which came with Windows 10 2004, while the shipped
`fxvad.sys` imports only `ExAllocatePoolWithTag`. So the tag is the source as FxSound LLC published
it, a copy of the tag as is is kept at `https://github.com/blackixxce12/fxsound-driver` and attached
to every release that carries the driver as `fxsound-driver-v14.1.0.0-source.zip`, and no text of
CrossFX may present the tag as the binary's own source: `crates/crossfx-core/tests/fxvad_manifest.rs`
and `release.yml` refuse the usual wordings for that in any paragraph that names the tag, the commit
or `fxsound-driver`. FxSound LLC confirmed in fxsound-driver#10 that
the shipped binary (seven of its ten pool allocations ask for executable `NonPagedPool`) loads and
runs on Windows 11 with Memory Integrity on; a later build with the fix would be an ordinary pin
bump.

**The pin.** `packaging/windows/fxvad/manifest.toml` is the one source of truth for the driver's
bytes: the package comes from `fxsound2/fxsound-app` at the commit of FxSound 1.2.16.0 (the same
three blobs are at 1.2.17.0 and in the 1.2.18.0 beta), each file with its size, git blob id and
SHA-256, the licences from the source repository at its pinned commit, the signer the catalog and
the `.sys` must carry and the `signtool` policy, the `[source]` table (tag, commit, fork, archive
name) and `bundle`. A test (`crossfx_core::fxvad` against the manifest) ties the constants the
helper and the application compile in to it, and `crates/crossfx-core/tests/fxvad_manifest.rs`
holds the manifest's form, `NOTICE.txt` and the release texts. A pin bump re-runs the checks and
invalidates the release gate's record.

**The fetch** (`packaging/windows/fetch-fxvad.ps1`, PowerShell 5.1). Every step fails closed, and
nothing is left in the output folder unless every step passed:

1. the bytes are fetched as the repository stores them, **by blob** (`gh api repos/…/git/blobs/<id>`,
   or raw.githubusercontent.com at the pinned commit), never by a checkout, whose `core.autocrlf`
   and `.gitattributes` would decide the line ends;
2. size, git blob id and SHA-256 of the stored bytes against the manifest;
3. **the INF's line ends.** fxsound-app stores `fxvad.inf` with LF, while its signed catalog,
   `fxvadntamd64.cat`, covers the CRLF form: an INF taken from GitHub as it is fails the signature
   check (fxsound-app#701). The fetch refuses an INF that already holds a CR, replaces every LF by
   CR LF and checks the result against `placed_size`, `placed_sha256` and `placed_git_blob`; the
   build places the CRLF bytes, which are FxSound LLC's signed bytes, and `NOTICE.txt` says why.
   The binaries are never converted;
4. Authenticode of the `.cat` and the `.sys`, by the manifest's signer;
5. **catalog membership decides:** `signtool verify /v /pa /c fxvadntamd64.cat` for the placed INF
   and the `.sys`, and independently the catalog's bytes must hold the placed INF's digest and not
   the digest of its LF form. The first-pin job feeds the LF form to this step once, which must fail
   (`-ProveLfRejected`);
6. the INF's facts, read with a strict parser: `DriverVer`, the catalog name, the provider and the
   model line with the hardware and compatible ids.

The same catalog check runs again on the stage and on the `.msi`'s administrative image
(`-CheckDir`). `-SourceZip` writes the corresponding-source archive from a clone of the driver's
repository: the pinned tag must resolve to the pinned commit, and every blob of its tree goes in as
git stores it, under `fxsound-driver-v14.1.0.0/`. **Nothing is fetched on a developer's machine**;
a build with the driver is CI's only. The installers that a push or pull-request run uploads never
carry it; that run's driver legs pack it into CI-only installers, which are never uploaded.

**Where it goes.**

| Artefact | The driver package | `LICENSE`, `license.rtf`, `NOTICE.txt` of the driver | `crossfx-driver-setup.exe` |
|---|---|---|---|
| setup program, `bundle = true` | inside; installed with the main program on non-ARM64 machines whether or not the task is chosen | inside; installed always | always |
| `.msi`, `bundle = true` | inside, the main feature `CrossFX` (not on ARM64); the `FxvadDriver` feature only chooses whether the driver itself is installed (a registry-only marker component, `FxvadDriverFeature` = 1, keeps its state published to Windows Installer across maintenance runs) | inside, the main feature | always |
| either, `bundle = false` | none | none, except what an earlier version installed while its record exists | always |
| `.zip`, Linux packages | none | none | none |

With `bundle = false` the installers still carry the helper and the uninstall step, so that a
CrossFX that installed the driver once can remove it. `bundle` is `false` in the tree until the
release gate has passed; a separate reviewed commit sets it.

### The driver helper

`crossfx-driver-setup.exe` (`crates/crossfx-driver-setup`) is the elevated helper that both
installers run to install and remove the driver. It runs only as `<Program Files>\CrossFX\
crossfx-driver-setup.exe`, with administrator rights, and acts only on a set compiled in: the
hardware id, the package's names and hashes, the record's key, the tag's keys and FxSound's
upgrade code are constants, no argument names an INF, a device or a key. It never touches the
original FxSound's files, registry keys, endpoint properties or power overrides, and never uses
`INSTALLFLAG_FORCE`, `UpdateDriverForPlugAndPlayDevices`, `DiUninstallDriver`, `SUOI_FORCEDELETE`
or `SetupDiRemoveDevice` (a test greps for them).

| Verb | What it does |
|---|---|
| `plan [--summary] [--json] [--owned-only]`, `status [--json]` | read only; say what `install` would do (the setup program's pages use `plan`; `status` is the same read for a person or a script, and no installer runs it) |
| `install [--owned-only] [--record-id ID] [--msi-user SID]` | one transaction, steps E0 to E6, each written ahead of itself in the record, with its undo and the recovery of an interrupted run |
| `remove [--dry-run]`, `forget` | removes CrossFX's own device, or only forgets the record; `--dry-run` says what would go |
| `rollback --record-id ID` | the `.msi`'s rollback action: undoes only what the run with that id created |

The decision table of `install` is: **the original FxSound installed** (the product registered per
machine under FxSound's upgrade code, or a process named `FxSound.exe`; a failing query counts as
installed) → nothing, exit 3; **another program's FxSound driver** present and working → nothing
(5), present and not working → nothing (6), CrossFX's own device disabled by the user → left so (7);
**no driver** → create CrossFX's device, install the package, wait for its endpoint and put the
defaults back; **CrossFX's own, older or damaged** → update or repair; **a newer driver** → never
replaced. CrossFX owns a device only when its record and its tag say so
(`crossfx_core::fxvad::ownership`), and `remove` removes exactly that, and only if the original
FxSound is not installed (exit 3: the record goes, the device stays for a later CrossFX); a
process named `FxSound.exe` alone (another user's portable copy, say) is exit 9 and changes
nothing.

The record is `HKLM\SOFTWARE\CrossFX\Fxvad`, under a protected DACL (SYSTEM and Administrators full
control, Users read), and the two values the helper writes at the end of every `install` run that
passes its place check are `FxvadOutcome` (a DWORD: the exit code) and `FxvadOutcomeTime`
(a QWORD: a UTC FILETIME) under `HKLM\SOFTWARE\CrossFX`, beside `Edition` (`setup` or `msi`) and
`FxvadBundled`, which both installers write and the uninstallers remove. The application reads the
outcome for the reason `install_failed` and, with the last boot time, for the exit-30 loss: a
driver installed with "restart needed" that has not appeared after the next Windows boot counts as
lost. It trusts the edition values only when it runs from the installed `crossfx.exe`.

`crates/crossfx-hardening` is the hardening an elevated helper needs, in a crate of its own so that
any other elevated helper can link it: the **place check** (the helper runs only from the Program Files folder named by the
known-folder API, never by the `ProgramFiles` variable, the image's path resolved through 8.3
names, `\\?\` forms and reparse points), `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`
first, a **single-run lock in a private namespace** bounded by `BUILTIN\Administrators`, the
write-ahead journal rules (the release build aborts on a panic, so steps are idempotent), a
bounded run time (180 seconds, exit 13) and the rule that user-writable data only ever selects
among what the helper found eligible. `crates/crossfx-policy` holds `IPolicyConfig` and the default
render endpoints, which the engine and the helper share without the helper linking the DSP.

**Exit codes**, as the installers map them:

| Code | Meaning |
|---|---|
| 0 | changed (installed, updated, repaired or removed) |
| 2 | nothing to do: CrossFX's device is current, or there is no record |
| 3 | kept: the original FxSound is installed |
| 4 | `remove --dry-run`: keep the device (both installers then run `forget`): another program has installed a driver on it since, or CrossFX runs in a session nobody is at (another account's, switched away) |
| 5, 6, 7 | nothing: another program's driver is present and working (5) or not (6); CrossFX's device is disabled (7) |
| 8 | `plan` only: would update or repair |
| 9 | `remove`: a program named `FxSound.exe` runs; nothing changed |
| 10 | not elevated, or not in its place, and every other refusal of the hardening crate |
| 11 | wrong architecture |
| 12 | `install`: a package file is absent or its hash differs (checked first: nothing was changed) |
| 13 | the time limit was reached, or another run holds the lock: the next run finishes or undoes it |
| 20 | failed and rolled back; also what an installer records when the helper could not start at all |
| 21 | failed, and the rollback is incomplete |
| 30 | done; Windows must restart before the device starts |

(14 is unused: the memory-integrity branch of an earlier plan was dropped.) A code of 12, 13, 20 or
21 is a failed install: it is what the application shows as "Could not be installed (code N)" (the
reason `install_failed`) and what the README's troubleshooting explains.

**Managing the driver in the app (1.2; honesty from 1.2.1).** Settings > Experimental > Audio
output entry 3 (**FxSound driver (installed by CrossFX)**) offers **Install driver** when the
installed setup or `.msi` copy carries the helper and package, is x64, and has no original FxSound,
no other program's FxSound driver, no CrossFX devnode and no restart pending; the panel selects
entry 3 by default when no mode runs and local installation is possible. The driver-bearing x64
installers always place the package files in `drivers\fxvad\x64` (not on ARM64), so the local
package is available even when the driver task or feature was not chosen. A reliable process
check for `FxSound.exe` (independent of the power and of the output lane's warning) blocks install
and remove while the original runs and hides the action. Entry 3 reports
`other_driver_present` with a neutral remedy when another program's FxSound driver is present and
CrossFX has no devnode of its own. It offers **Remove driver** while CrossFX's own devnode is
present and the helper is there, and not while the original FxSound is installed or running or
CrossFX runs in an unattended or other session. `crates/crossfx-app/src/app/driver_setup.rs` runs
`crossfx-driver-setup.exe` on a thread of its own, one run at a time, with the buttons disabled
while busy. `install` or `remove` is elevated through `runas` (the window waits at most 195 s; the
helper's own limits are 180 s for install and 120 s for remove; an elevated helper still running
after the window's timeout stays busy until its thread reaps the real exit code). Removal first
runs the unelevated read-only `remove --dry-run` (30 s): exit 4 (another program has put a driver
on CrossFX's device) asks a second question with **No** (leave the device) as the default; exit 15
(CrossFX runs in a session nobody is at) is kept without a question and is also what a real
`remove` returns there; exit 3 or 9 (the original FxSound is installed or a program named
`FxSound.exe` runs) leaves everything untouched. Before an elevated removal that may stop the
driver the mode runs on, the app asks the engine to hand the playback default back and waits up to
5 s for the acknowledgement ([`App::default_handed_back`]); if the engine could not hand it back
the driver stays in place and the default returns to CrossFX. Helper exit codes map to notices for
0, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13, 15, 20, 21, and unknown or negative codes keep the raw
signed code (with hex for negative); a cancelled UAC prompt is named; a missing helper or package
or an uninstalled/ARM64 edition says what to do.

The helper's `FxvadDeclined` marker (`HKLM\SOFTWARE\CrossFX`, DWORD 1, read back, written under the
change guard) records that the user removed the driver, declined it in an installer or the
installer left it out; a successful install clears it to 0. `setup.exe` and `.msi` updates honor
it: the setup wizard leaves the driver task unticked on an upgrade and the `.msi` feature is
`Level 0` on a major upgrade unless explicitly asked (`ADDLOCAL` naming `FxvadDriver` or `ALL`
overrides it), so an update does not bring back a removed or declined driver. Uninstall removes
the marker and the helper's outcome values; the manual buttons stay available regardless. The
once-only offer: CrossFX remembers that another program's FxSound driver (the original's) was seen
(`Settings::seen_external_fxsound`); once it is gone, no FxSound driver is installed, the
installed setup or `.msi` copy carried the helper and package, the architecture is x64, no restart
is pending, the original is not running, and the user has not declined or removed it, CrossFX
shows one notice with the **Install driver** button (`Settings::driver_offer_done` persists that
it was made). With the window hidden it is a desktop notification that opens the window where the
offer waits; the offer is marked done only when it reached the window, the notification was
accepted or its button was clicked, so a hidden start that exits before any of these leaves it
pending for the next run. Never for a declined or removed driver, and never a startup window. The
local **Install driver** button also replaces the setup/releases link in notices E3 and N4 when
the helper and package are available.

### The APO helper

`crossfx-apo-setup.exe` (`crates/crossfx-apo-setup`) is the elevated helper that registers, repairs
and removes the render APO and the capture APO for the microphone ("CrossFX microphone" in the
registry). It runs only as
`<Program Files>\CrossFX\crossfx-apo-setup.exe` with administrator rights, uses the hardening
crate's place check, DLL search order, private single-run lock and bounded run time, and acts on
compiled-in identifiers only: both CLSIDs, context GUID, property keys, Registry paths and
`<ProgramFiles>\CrossFX\crossfx_apo.dll` are constants. No argument names a path, DLL, key or
CLSID; `--dll` and unknown arguments are refused (exit 10). Capture registration happens only on
path E (`repair`/explicit `register`), only for the console-due eligible microphone in the hidden
`task-c` verb; installers (`--from-installer`) never add a capture endpoint or capture COM (they
may refresh an existing capture COM class's path alongside render). The journal records capture
entries (`flow = "capture"`) strictly, with fixed capture keys and `context_created`/
`context_prior_existed`; tampered capture entries refuse mutation. `plan`/`status` JSON/text
include `capture_endpoints` and a `microphone` document (eligibility, listed, planned, due when
readable), and the fake OS covers the capture paths with fault injection.

Since 1.3.0 `repair` also takes the user's consents, from `--capture-only` runs
`--microphone-effects=beside|instead`, `--microphone-raw=on|off`,
`--microphone-enhancements=on`, `--microphone-exclusive=block|allow` and
`--microphone-previous-port`, and for the output `--output-enhancements=on` and
`--output-exclusive=block|allow` ([consent](#the-apo-mode-windows-11)); `plan --json` offers each
one only where `repair`'s own planner would carry it out. The verbs `offer` (read only, no
elevation: may this PC have the output's APO, for the installers' item) and
`register --from-installer --apo=on|off|keep` carry the installers' APO item (below).

| Verb | What it does |
|---|---|
| `plan [--json]`, `status [--json]` | read only, no elevation, never writes and never reads the admin-only journal value; includes the render facts plus `capture_endpoints` and `microphone` (capture eligibility/listed/planned, due when readable), `EngineState` readable flags, DLL status, staged `.new`, journal presence only |
| `register [--from-installer] [--driver-outcome=<code\|not_run>] [--record-id=<id>] [--restart-audio] [--no-restart] [--capture-only]` | explicit set-up (the app, without `--from-installer`), or the installers' due-table entry point; explicit register/repair includes the capture path E and one combined restart decision after both writes; `--capture-only` (not with `--from-installer`, `--driver-outcome` or `--run-start`) runs the same checks and touches only the capture path, with its capture-only restart rule |
| `repair [--record-id=<id>] [--restart-audio] [--no-restart] [--capture-only]` | path E: re-points/re-registers an existing or missing render registration, renews the context DACL and fixes render lists, and syncs the due capture microphone (registers it; removes only on `cable`); "Start now" with `--restart-audio`; capture pending write-ahead state is keyed to the Audiosrv instance and boot; `--capture-only` repairs only the capture side |
| `remove [--restart-audio] [--no-restart] [--capture-only \| --render-only]` | "Remove APO…": two-phase removal of render and capture registrations, records `RemovedByUser = 1`; capture cleanup is decided by zero remaining references; `--capture-only` removes only the capture registration; `--render-only` removes only the render registration and keeps the capture side |
| `unhook [--record-id=<id>] [--restart-audio] [--no-restart]` | full uninstall removal (`unhook` without a record id; scans both Render and Capture roots and removes the capture repair task at zero references), or rollback of only one installer run's additions including its created capture context/COM/task (with a record id; no restart) |
| `task-c` (hidden, no arguments) | the SYSTEM task `CrossFX Engine Repair` one pass: reads `mic_apo_due` once (`cable` or `MIC_APO = None` => remove all capture registrations; anything else => no change, never add), CAS-removes only the capture CLSID, restores our mode list only if still ours, deletes context/COM/task at zero references, clears a stale/unreferenced capture pending flag, never restarts Audiosrv and never writes `Disable_SysFx`/vendor values; rate-limited by `IgnoreNew` and the app-side wake cooldown |

**From-installer due table.** The installers always start `register --from-installer
--driver-outcome=<run's driver outcome or not_run> --record-id=<run id>` after the driver step on
x64 (the `.msi` also rolls back with `unhook --record-id` and uninstalls with `unhook
--restart-audio` before files are removed). The helper exits 2 with no writes on Windows older than
11, ARM64, Smart App Control enforcing with no previous registration, a working driver outcome
(0, 30 or 2), an FxSound driver outcome that means present (5 or 3), a working FxSound-classified
PnP devnode, or `RemovedByUser = 1`. Otherwise it registers only when the console user's saved
`HKEY_USERS\<SID>\Software\CrossFX\Mode\audio_mode` is `apo`, or that value is absent/unreadable or
`auto` and the build's `APO_DEFAULT_ON` is true. A previous CrossFX registration is always
re-pointed/repaired regardless of the due check; Smart App Control state 1 with a previous
registration runs a two-phase unhook instead (`LastError = smart_app_control`), never leaving a
blocked COM class behind. When not due on a supported host it may ensure `EngineState` with
`Registered = 0, LastOutcome = nothing` and exits 2. The console user's SID comes from
`WTSGetActiveConsoleSessionId` → `WTSQuerySessionInformationW(WTSUserName, WTSDomainName)` →
`LookupAccountNameW` → `ConvertSidToStringSidW` (never `WTSQueryUserToken`; no `IU` fallback);
`remove`/`unhook` never need it.

**What registration writes.** The DLL is checked first (PE machine is native x64; if a staged
`crossfx_apo.dll.new` exists it is verified, any old final renamed to `.old` (a previous `.old`
is deleted; if it cannot be deleted because an older audiodg still maps it, it is moved to
`.old.prev` so the name is free, and cleanup after the restart removes both `.old` and
`.old.prev`), `.new` renamed into place and verified; missing or wrong PE exits 11 with no
registry writes). Then COM class
`HKLM\SOFTWARE\Classes\CLSID\{91BC3E81-F29D-42B3-BA25-D4B37A334F0A}` (`InprocServer32`, version,
threading) and `HKLM\SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{…}`; the context keys
`HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\<guid>\FxProperties\{context}`
with protected DACLs (SYSTEM/Administrators full, the console user `0x0002001b` on base/Default/User
and `KR` on Volatile, LOCAL SERVICE `KR` on base/Default/User and `0x0002001b` on Volatile), reset
and read back on repair; and the eligible endpoints' composite EFX `,15` (prepending the CLSID, or
building the composite from a single list under the copy bound — machine-wide registered classes
only, our CLSID once — and creating the DEFAULT mode list when clean), each write CAS-checked by a
re-read, read back, and reverted on mismatch. A write-ahead journal is under
`HKLM\SOFTWARE\CrossFX\Engine` (admin-only) with every prior value, `created_by` markers and the
COM prior state; `HKLM\SOFTWARE\CrossFX\EngineState` is Users-read and protected
(`Registered`, `RemovedByUser`, `RestartPending`, `PendingRemoval`, `RegisteredBy`, `AudiosrvPid`,
`BootId`, `LastOutcome`, `LastError`, `At`). A failed run rolls back its additions and restores
prior COM values; a tampered journal refuses mutation (exit 12) except that a full remove/unhook
rescans lists and touches only our CLSID. `plan`/`status` never read the journal value.

**Removal and restarts.** Phase 1 CAS-unhooks lists (restoring a prior value only when the current
value equals what CrossFX wrote; otherwise removing only our CLSID), then rescans all render
endpoints' `,15`, `,7`, `,14`, `,6` lists and both render and capture endpoints for our capture
CLSID/context: any residue or unreadable reference exits 20 and keeps COM, context, journal and
DLL loadable. Capture cleanup (context keys, capture COM, capture journal entries, repair task)
happens only when zero capture references remain and is never decided by a "removed" flag; a
failed CAS keeps the capture journal entry and its prior values for retry. Phase 2 deletes context
keys, COM, journal and `EngineState` only after a successful Windows Audio (`Audiosrv`) restart in
this run, or immediately when no endpoint was involved. `--restart-audio` requests the restart only
when the original FxSound is not installed or running and no affected render endpoint has an
active render session (fail-closed: unreadable/exclusive counts as active; capture endpoints are
recording endpoints and are not checked as render sessions), with the boot marker recorded;
`--no-restart` always wins and installers never auto-restart. Without a restart the lists stay
clear, `EngineState` records `Registered = 0`, `PendingRemoval = 1`, `RestartPending = 1`,
`RemovedByUser = 1` for `remove` (or leaves `RemovedByUser` as it was for `unhook`),
`LastOutcome = pending_removal`, exit 0; a later `remove`/`unhook --restart-audio` finalizes.
`unhook --record-id` restores only that run's prior endpoint and COM values byte for byte,
including a context key/COM/repair task the run created. The helper never deletes its own exe or
the DLL: the installers remove them (with restart-delete for a mapped DLL) after a successful
unhook, leaving them in place if the unhook failed so the registration stays loadable.

**Exit codes.** 0 changed (or pending phase 1 recorded); 2 nothing to do (already registered,
nothing registered, no-op from-installer, rollback with nothing of that run); 10 refused (not
elevated, not in place, unsupported host on explicit verbs, missing console user SID for
registration, bad arguments including `--dll`); 11 DLL missing or wrong architecture; 12 journal
tampered/unrecoverable; 13 time limit or single-run lock held; 20 failed (rolled back what it
could; `LastError`/`LastOutcome` carry the short step code).

### Windows installers

Each release has three Windows files, built by `packaging/windows/build-windows.ps1` from one
staged tree (`crossfx.exe`, `presets\`, the licences, `THIRD-PARTY-NOTICES.txt`, `NOTICE.txt` and
`README.txt`). The x64 edition installers also carry the APO helper `crossfx-apo-setup.exe` and
`crossfx_apo.dll` staged as `crossfx_apo.dll.new`; the stage, the portable `.zip` and ARM64 builds
carry neither APO file:

| File | Built with | Driver |
|---|---|---|
| `crossfx-<version>-windows-x64-setup.exe` | Inno Setup 6.3 or later (`crossfx.iss`) | task `fxvad`: ticked by default in the wizard; a silent install installs it only with `/MERGETASKS="fxvad"` (or `/TASKS`); never offered where the original FxSound is installed, on ARM64 or on Windows Server |
| `crossfx-<version>-windows-x64.msi` | WiX 7.0.1 with the UI and Util extensions (`crossfx.wxs`, the custom actions in `crates/crossfx-msi-actions`) | feature `FxvadDriver`: selected in the wizard; a silent install installs it only with `ADDLOCAL=ALL` (or `ADDLOCAL=CrossFX,FxvadDriver`); not offered where the original FxSound is installed; Modify adds or removes it. The package files are in the main feature `CrossFX` (not on ARM64), so they remain when `FxvadDriver` is removed and `Install driver` can install it later; the feature carries a registry-only marker component (`FxvadDriverFeature` = 1) so Windows Installer keeps its state across maintenance runs |
| `crossfx-<version>-windows-x64.zip` | the stage | none: portable; no APO files |

Since 1.3.0 both have an item for the APO of the sound output, a task in the setup program and a
page of its own after the features in the `.msi` (also in a build without the driver): ticked
where no driver was chosen, greyed with the reason where the PC cannot have it (Windows 10, ARM64,
Smart App Control). A silent install says `/MERGETASKS="apo"` or `"!apo"` to the setup program and
`APOCHOICE=on` or `APOCHOICE=off` to `msiexec` (or `ADDLOCAL` / `REMOVE` of the hidden feature
`ApoEffect`); unticked, the effect is not set up and an installed one is not removed, except by
the `.msi`'s Modify, which removes the output's APO (`remove --render-only`) and keeps the
microphone's. The installers never set up the microphone's effect.

Both x64 edition installers run `crossfx-apo-setup.exe register --from-installer
--driver-outcome=<the driver step's outcome or not_run> --record-id=<run id>` (with the item's
`--apo=`) after the driver step (`ApoInstallStep` in `crossfx.iss`; `ApoRunInit` / `ApoOutcomeInit` / `ApoRegister` in
`crossfx.wxs` with `WixQuietExec` as LocalSystem), and neither runs it on ARM64. The `.msi`'s
`ApoRegisterRollback` calls `unhook --record-id=<run id>` (no restart) if the install rolls back,
and its `.msi` components for the helper and DLL are `Permanent="yes"` so a major upgrade cannot
remove them before the new registration repoints the CLSID. On a real uninstall, before the driver
step and before any file is removed (`ApoUninstallStep` in `crossfx.iss`; `ApoUnhook` before
`FxvadRemove` in the `.msi`, never during a major upgrade's old-version removal), the installer
runs `unhook --restart-audio`; only exit 0 or 2 lets it remove the helper and the final, `.new`,
`.old` and `.old.prev` DLL files with restart-delete for a mapped DLL, while any other outcome
leaves them loadable and the uninstaller says so. `crossfx-apo-setup.exe` and
`crossfx_apo.dll.new` are never staged in the tree the `.zip` packs; both installers give the APO
helper and DLL the same hardened folder ACL as the driver helper, check the helper's manifest
(`asInvoker`), delay-load
list and static imports, verify the DLL's PE machine and `apo/.cargo/config.toml` flags, ensure the
helper's `--version` matches CrossFX's version, and prove that `plan --dll` is refused by name and
that no installer script passes `--dll`. A local build (`build-windows.ps1`) builds the helper from
the root workspace and the DLL from `apo/` (with the working directory in `apo/` so its
`.cargo/config.toml` applies); the driver itself is still added only by CI.

The two installers refuse to run over each other; switching means uninstalling first. Both write
`Edition` and `FxvadBundled`, run the helper after CrossFX's files are in place, and treat its
failure as the driver's alone: CrossFX stays installed. The setup program logs to `%TEMP%`
(`Setup Log <date> #<n>.txt`, always, without `/LOG`; the helper's lines go into it) and exits with
100 when the driver step failed and left nothing (helper exits 20, 12, 10 or 11, or a helper that
did not start), 101 when the rollback is incomplete (21) and 102 when the driver step did not finish
(13, or a code outside the table); it asks for a restart after exit 30. The `.msi` keeps no log
unless asked (`msiexec /i … /l*v file.log`); its deferred action runs the helper through
`WixQuietExec`, with `Return="ignore"`, and its own DLL asks for a restart at the end (msiexec ends
with 3010) when the helper's outcome was 30, and records exit 20 when the helper left no outcome.
Uninstalling asks the helper to `remove`: the setup program asks one question after a dry run
(Yes by default; No by default where another program has installed a driver on the device since), the
`.msi` asks nothing; a program named
`FxSound.exe` running at that moment (exit 9) leaves the device in place.

Uninstalling removes what CrossFX keeps for itself in `%LOCALAPPDATA%\CrossFX` (the notifications'
icon, the crash guard's restart mark and logs, the last crash report, unfinished temporary files)
and keeps what holds the user's own choices: the settings in `%APPDATA%\CrossFX`, and in
`%LOCALAPPDATA%\CrossFX` the browser script's key (`browser.toml`), the records of the default
devices (`claimed-defaults.toml`, `fxvad-defaults-done.toml`) and the record of the levels CrossFX
left on the FxSound device and on the real devices you levelled (`fxsound-level.toml`), by which a
device left raised is lowered at the next start. An upgrade keeps everything.

**Before it removes anything** (1.1.5), a real uninstall runs `crossfx.exe --uninstalling` once,
hidden, after CrossFX is closed and before the driver step: the setup program from
`CurUninstallStepChanged(usUninstall)` (`ExecAndCaptureOutput`, its lines and exit code in the
uninstall log), the `.msi` as the deferred `UninstallRepair` (WixQuietExec, `Impersonate="yes"`,
`Return="ignore"`, before `FxvadRemove` and `RemoveFiles`, on `REMOVE~="ALL" AND NOT
UPGRADINGPRODUCTCODE`); an upgrade runs nothing. It is the crash guard's repair
(`wasapi_guard::repair_after_crash` with the user's settings): a levelled device a run left raised
and still where CrossFX left it goes down to where it was heard, one the user has moved since stays,
and the defaults the claimed-defaults record names go back. No window, no pipe, no instance, no
guard; nothing while a CrossFX of the user answers on its pipe or the original FxSound runs; exit 0
always, and the process ends itself after 15 s, as neither uninstaller limits its wait. It and the
guard take one lock first, `Global\CrossFX-repair-<SID>` (a mutex open to that account alone), so
that the guard of the CrossFX just closed never repairs the same files at the same time: the guard
waits up to 30 s for it, `--uninstalling` up to 8 s and then leaves the repair to the guard. It
reads the `%LOCALAPPDATA%` of the account it runs as. The setup program's uninstaller is elevated,
so it runs as the account whose rights allowed the uninstall: with another administrator's account
it lowers nothing. The `.msi`'s deferred action (`UninstallRepair`, `Impersonate="yes"`) runs as
the account that started the uninstall, which Windows Installer does not change when it elevates
its own service (not yet checked live). A device that is not listed when the uninstall runs (a
monitor on HDMI or DisplayPort that is switched off, a USB DAC or a dock that is unplugged) is
skipped, as `leave_levelled` skips it at any time, and nothing lowers it until CrossFX is installed
and started again (the record stays). The repair's last line in the log names anything it left
still claimed or still recorded as raised, by the endpoint IDs the records keep, so a device
skipped that way is named rather than left behind a generic "something is still held".

**The setup program's own choices** are three tasks of `crossfx.iss` in a group of their own,
"Shortcuts and start-up", above the driver's: `startmenuicon` (ticked), `desktopicon` and
`autostart` (neither ticked). The shortcuts are `[Icons]` rows in the common Start menu and the
common desktop, so they are for every account and the uninstaller removes both, and the Start menu
one that an earlier version made as well: an upgrade goes on with the same uninstall log.
`autostart` is a `[Run]` row that starts `crossfx.exe --launch-on-startup` as the user who started
the setup (`runasoriginaluser`, not the account that elevates it; a setup started by a process that
is already elevated knows no other user than that one, which under a deployment tool is SYSTEM):
that option runs the program's own switch "Launch on system startup" (`platform::set_autostart`, the
`CrossFX` value under that user's `HKCU\...\Run`, never `HKLM`) and exits at once, starting nothing
and asking no running instance; the switch in Settings shows the value and turns it off, and an
uninstall removes the uninstalling user's value as before. Tasks only ever add: an unticked one
removes nothing. A silent install makes the Start menu shortcut and the others only when asked
(`/MERGETASKS="desktopicon,autostart"`; `fxvad` in the same list for the driver; `!startmenuicon`
takes the Start menu shortcut out). `UsePreviousTasks=no`, because Inno would otherwise tick
`autostart` again on every upgrade after the user has switched it off in the program; the two
choices that should last are kept by the script itself (`StartMenuTask` and `FxvadTask` in the
setup's previous data, read in `InitializeWizard` before Setup deletes the key they are in, applied
by `SetTaskDefaults` on the tasks page and by `StartMenuWanted` in a silent run), so an upgrade over
1.0, which kept none, ticks both. The `.msi` has the Start menu shortcut (`StartMenuShortcut`) and
neither of the others. A label that gets a text that may wrap only at run time is made as high as
that text (`AdjustHeight`, which knows the font, the language and the DPI): the page that says why
the driver is not offered, the driver's text on the tasks page and the finish page's, each for every
reason it can give; before, the first kept the height of an empty label and showed one line. The two
one-line status texts of the driver step are not. The driver feature's description in the `.msi` has
to fit the wizard's box, five lines of about 35 characters; the driver's source is in `NOTICE.txt`,
which both installers put beside the driver, on the setup program's driver page, in the paragraph
before the licence on the `.msi`'s licence page (`$MsiDriverLicenceLead` in `build-windows.ps1`) and
in the README.

The build checks its payload before anything is uploaded (`packaging/windows/payload-checks.ps1`):
the setup program's own manifest of compiled-in files and the `.msi`'s File, Component and Feature
tables against the stage and the two APO files, file by file with SHA-256; the `.zip` holds the
stage and nothing else, with no driver, helper or APO file; every x64 edition installer carries
`crossfx-apo-setup.exe` and `crossfx_apo.dll.new` (and no ARM64 build carries them), while the lite
build and every Linux package or tarball hold neither an APO file by name nor its bytes; no image
equals one of the pieces of FxSound LLC's artwork that this tree once had and no longer ships;
`crossfx.exe`, both helpers, `crossfx_msi_actions.dll` and `crossfx_apo.dll` import no C runtime
DLL, and the helpers and the APO DLL are linked with `/DEPENDENTLOADFLAG:0x800` (the APO helper's
delay-load list is `cfgmgr32.dll` and `wtsapi32.dll`, the hardening crate's check list); the APO
helper carries the `asInvoker` manifest and the fixed DLL path rules, and the APO DLL's release
flags come from `apo/.cargo/config.toml`. The setup program and the `.msi` of a release are built
on CI only.

### The release gate and CI

`packaging/windows/fxvad/release-gate.toml` is the record of the checks the driver has passed, and
`crates/crossfx-core/tests/support/release_gate.rs` is the rule's one place. `bundle = true` stands
only beside a record that passes it for the pins in the manifest; a row that was not run says so
with who decided, when and why. Every release with a Windows asset also needs the record's
statement about the restart after a crash. The checklist the checks follow, with a step file for
each, is `packaging/windows/gate-kit/` (`gate-kit.ps1`, built by `fxvad-gate-kit.yml`); it reads and
changes only what the checklist says, and never runs in a user's installation.

`packaging/windows/apo/release-gate.toml` is the separate record of the live APO checks (P1′, P4′,
P5′, P11′, P12′, P10′ with attempts/credited/failures, L11, and the capture rows M1, M4, M7, M8 and
M9), parsed strictly by `packaging/check-apo-gate.sh` and mirrored by `payload-checks.ps1` and the
installer tests. Since the capture APO the schema-1 record also carries the top-level `mic_apo`,
`ref_role` and `browser_raw` constants, matched to `MIC_APO`, `REF_ROLE` and `BROWSER_RAW` in
`crates/crossfx-core/src/apo.rs`. The 1.2.0 build has `APO_SHIPPED = true`,
`APO_DEFAULT_ON = true` and `MIC_APO = default`; all live E1b, L11 and capture rows were run on
the owner's PC on 2026-12-21 and recorded as `passed` (P10′ one attempt, credited, 0 failures).
Local builds and non-release CI check only the record's schema.
A release build (`CROSSFX_RELEASE_BUILD=1` in `release.yml`'s `verify` job) refuses the tag until
P1′, P4′, P5′, P11′ and P12′ are `passed`, P10′ is recorded with one to three attempts, at least one
credited and 0 counted failures, L11 is `passed` or `failed`, and `APO_DEFAULT_ON` matches L11's
result (`true` for passed, `false` for failed; if L11 fails the APO still ships as an explicit
choice, never silently as default). With `mic_apo != none` it also refuses the tag until M1, M4,
M7, M8 and M9 are `passed` (M1: the capture DLL loads as the only MFX of an eligible microphone
and receives the Windows reference and `ACP2` packets; M4: reference clock drift residual at most
20 ppm; M7: echo reduction; M8: audiodg CPU within the recorded bound; M9: no audiodg
crash/CodeIntegrity event, `Disable_SysFx` unchanged). The capture product rows passed the live
check on the owner's PC (the product capture APO has no residual-ppm telemetry; M4 combines the
continuous 10-minute lock, late-window echo reduction and the T-A15 harness residual proof). The
historical E1b-AEC spike of 2026-11-29 is not a substitute for those product rows. The evidence of
each live run lives under `crossfx-research\v1.2\e1b\`; a failed gate before the tag is fixed in
the code, and the record is only updated from real runs on the owner's PC with the
FxProperties/settings backup and restore.

`ci.yml` runs on every push to `main` and `release/**` and on every pull request. A push to any
other branch starts nothing: run it there by a dispatch, which takes a `run` input: `ci` (the
ordinary jobs), `first-pin` (the driver's first pin: fetches both binaries by blob and prints what
to pin) or `gate-kit` (the gate's kit). Beside the Linux jobs (tests on Ubuntu 24.04 and on Arch,
packages for Arch, Debian 13, Ubuntu 24.04, Fedora and the tarball (built on Debian 12), the
bit-for-bit comparisons of the output DSP against 0.4.0 and a pinned earlier commit, the manual
page, the dependency audit) it runs:

- **Windows tests and lint** (`windows`), and **the three Windows files** (`packages.yml`): the
  setup program and the `.msi` are installed, the `.zip` is unpacked, each is run (`crossfx --version`,
  `crossfx --self-test`) and the installed ones uninstalled, on a Windows Server 2025 runner, by
  `packaging/windows/smoke-test.ps1`;
- **the driver legs** (`windows-driver-legs`, `packaging/windows/driver-legs.ps1`): on a
  throw-away elevated runner, from a clean state each, both installers silent with and without the
  driver, the helper's install, adoption, update, repair, remove and rollback, a helper that cannot
  start, a foreign devnode, Restart Manager under the installers, and the crash guard's restart.
  Windows Server never loads the attestation-signed driver, so the legs run on CI-only builds of
  the installers and the helper (`CiServerDriverTest`, and the helper's `ci-faults` and
  `ci-server-accept` features) that no release carries, and prove that the published ones lack
  them. The real driver's own checks are the release gate's;
- **the APO workspace** (`apo/`): builds and tests `crossfx-apo` and `crossfx-apo-harness` on
  Windows x64 in release, checks an `aarch64-pc-windows-msvc` build, fetches each job's crates from
  `apo/Cargo.lock` and audits them; local and non-release CI runs check
  `packaging/windows/apo/release-gate.toml`'s schema only, while a release build enforces the full
  gate rule; the Linux package jobs name no APO build input and prove no APO file is packed;
- **the browser script's tests** under the pinned Node.js (`scripts/browser-tests.sh`), and its
  **end-to-end run** in Playwright's own Chromium and Firefox builds, headless, with a sound server
  for a device clock;
- **`workflows`**: actionlint over the workflow files, and the release's own scripts on made-up
  input, in every ordinary run: the asset checks (`packaging/test-check-release-assets.sh`) and the
  release notes' extraction (`packaging/test-release-notes.sh`, on fixtures and on `CHANGELOG.md`
  itself, under every awk the runner has).

`release.yml` on a `v*` tag runs `verify` (the tag against every version stamp; `bundle`; the fork's
tag; the release gate and the driver's texts), the packages and `publish`, which checks every asset
(no Linux package holds a driver file; the source archive exactly with the driver-bearing
installers; nothing built for crash tests) before it builds the release notes from the tag's
`CHANGELOG.md` section ([`packaging/release-notes.sh`](packaging/release-notes.sh) joins each
paragraph and list item into one line, since a GitHub release body shows every line break) and
attaches everything with one `SHA256SUMS`.

### The FxSound device's level after the original

The original FxSound since 1.2.16 keeps its "FxSound Speakers" volume equal to the real device's,
mirrored both ways. The driver lane applies the virtual endpoint's volume after the chain and the
real device's volume applies on top, so a lane that takes the FxSound endpoint after the original
played at real times real: at 40 % on both, about twice the attenuation the user heard before.

The rule (`crates/crossfx-audio/src/wasapi/level.rs`), at a lane start in a driver mode while the
original does not run: the FxSound endpoint's level **is the original's mirror** when it is not the
one CrossFX last left there and equals the real device's within one volume step (2 %). Then the
FxSound endpoint, never the real device, is set to 100 % once, and the heard level becomes the
real device's own. Otherwise nothing is written. When the lane stops the endpoint's level is kept
as CrossFX's own, in `%LOCALAPPDATA%\CrossFX\fxsound-level.toml` (one table per entry, never keyed
by an endpoint id; a 1.0 install has no such file). The rule never writes the real device's volume
or mute, never saves a level for putting back later, and writes nothing while the original runs.
In the cable mode the rule never runs.

### A real device that plays nothing

While a lane plays from a virtual device to a real one, the virtual device is Windows' default, and
the volume keys and Windows' slider move that one. A real device left muted or at 0 % (the original
may leave it so) stays silent whatever the user does, and CrossFX says so; it never unmutes a real
device or turns one up from 0 %. Two pure state machines in `crossfx_core::silent_output` carry the
rule, each given its time and its facts, so that the tests need no device:

- **`Watch`** runs on the engine's control thread (`wasapi/silent.rs`, with the lane's stream). It
  hears the levels (`Levels`: muted, slider in whole per cent) of the real and the virtual device as
  Windows reports them, and on every beat the loudest sample the lane wrote since the last one. A
  silence is there once the real device is known to be silent, the virtual one is known not to be (a
  muted virtual device is the user's own choice), and 3 of the last 10 seconds held something above
  -60 dBFS. Nothing counts in the first 5 seconds of a lane on a device, because drivers and other
  programs set levels back then, and "unknown" is never "silent". A virtual device picked as the
  output is not watched.
- **`Telling`** lives in the application and says it once per silence: as the window's notice, which
  stands like the driver's notices N1 to N3 (`app/device_notices.rs`) until the device is heard
  (also counted after the first 5 seconds) or the lane stops or moves, and as a desktop notification
  only when the lane found the device so and "Hide notifications" is off; a mute made while the
  sound played waits for the window, also when the lane's stream starts anew on the same device. A
  told silence is an entry `silent:<device label>` in `Settings::device_notices`, so that a user who
  keeps a device muted on purpose hears of it once. A lane restart does not bring the notice back.
  The list is written only when it has an entry, 1.1.0 ignores it, and an ordinary save merges it
  entry by entry into a file another program held.

The engine sends `AudioToUi::RealOutput` with the device's ID, label and levels; the notice's text
is built from those facts each time it is put up, in the language in force then. The button opens
the device's page: `ms-settings:sound-properties?endpointId=<id>` from Windows 11 build 22000,
otherwise (or when that fails) System32's `control.exe mmsys.cpl` (`mmsys.cpl,,1` for a microphone).
Only an ID made of braces, hexadecimal digits, dots and hyphens goes into the address, and the test
applications record the request and open nothing. `--status` gives the device as `real_output`.

### A real device that is low

The same two levels make everything quieter than Windows shows when the real device's own is low:
the slider at 100 % over speakers at 20 % is 20 %. `crossfx_core::quiet_output` decides, fed with
the same facts as the silence. Low is a slider below 50 % with more than 1 dB left to raise; a device
the lane changes to is told of after one second, one found so at the start once a sound has lasted 3
seconds, and one turned down while the lane played there at the first sound that starts a minute or
more later. The notice follows the silent one's rules (`quiet:<device label>` in
`Settings::device_notices`) and has two buttons. "Leave it" puts the endpoint ID into
`Settings::quiet_devices` until the device is at 50 % or more.

"Level" (`wasapi/levelling.rs`) has CrossFX keep that device's volume in line with Windows' slider.
It writes the volume of no other real device, and never a mute. In decibels, the virtual device
takes what the real one gains on its way to its full level (0 dB, or its highest below that). The
virtual device is lowered first and read back, the lane's gain follows, what was made at the old
gain plays out (a quarter of a second beside the ring's fill, 0.35 s more over Bluetooth), and only
then is the real device raised, so no moment is more than 1 dB louder. A failure puts back what was
there, the real device first. Nothing is written while the original FxSound runs, or while another
program plays to the real device itself, Windows' default is there, or that cannot be told. A
Bluetooth device that applies its volume itself is never levelled: it attenuates by a curve of its
own, and the notice offers Windows' settings instead. The level left on the FxSound device is kept
as CrossFX's own at once, for the rule above.

A levelled device is up only while the lane plays there. Before the default is handed back, or the
stream ended for another device, the device is lowered to what was heard (the two levels in
decibels, its channels' distance kept) and read back. One that was unplugged meanwhile is lowered
once it is listed again, wherever its driver set it. The crash guard does the same before it gives
the defaults back. If Windows' default goes to the device itself while the lane plays there (picked
by the user or a program, or because the virtual device is gone), the device is lowered as soon as
Windows tells of it, the lane makes up for it, and it stays down while the default is there. A
device whose range ends above what was heard, as with some USB headsets that go down by 30 dB only,
is set to its lowest level and is louder then, which the log says; after "Stop" the slider keeps the
rest. `fxsound-level.toml` keeps for each levelled device how loud it was heard, where the device
itself stands and its channels' distance (table `levelled`, there only after a "Level"), at most
once a second while a slider moves and at every stop. It is written before a device goes up and
after it came down, so a crash in between never leaves a device up that is said to be down. The file
is flushed before it replaces the old one, and no device goes up if it cannot be written. Only a
device that stands where CrossFX left it is lowered; one somebody moved is theirs.

A lane that starts to a levelled device takes the loudness from the device as it stands, or the
level kept if it stands where CrossFX left it, up or down. If nothing played there without CrossFX
since, it is never taken louder than the level kept, whatever level the device came back at. The
virtual device is set to that and read back. The real device goes up before the stream starts if
Windows' default is on the virtual device already and nobody plays to the real one. Otherwise it
stays down, the lane plays louder than the slider by the difference, which sounds the same, and the
device goes up in the first silence. Until then the slider turned up further raises the real device,
and the real device moved by hand moves the slider; turned to its full level and down again by hand,
it stays down. If the virtual device does not take its level, the real one stays down.
"Stop" in Settings > Audio (`UiToAudio::StopLevelling`) lowers the real
device to what is heard, sets the virtual one to 100 % and forgets the device.

The devices that are not levelled share one level of the virtual device. Before a levelled device
moves that slider to its own level, the file keeps where it stood (`sliders` in the same table), and
a lane that comes to a device that is not levelled, after a "Stop" for another device or a failed
start too, lowers the slider to that again if it stands higher. It raises it only to undo its own
lowering for the device before (`lowered_from`, `lowered_to`): up to what this device had, never
past where the slider stood, and not once anybody has moved it, or has listened for 3 seconds to a
levelled device it was lowered for. If the virtual device refuses, the lane is held to that level. A
start begins on the device the ranking names, and the device the settings save follows after the
device list, so the slider may stand lower for a moment on a device that only passes by: what was
kept stays kept until the user moves the slider on a device that is not levelled (1.1.3; before,
`give_the_slider_back` forgot it, and the slider fell from 100 % to 42 % in a check). A device that
has been listened to for 3 seconds (`LISTENED`, 15 beats) at the lower position keeps that as its
own, in `heard` and `heard_levels`, so that a later "Stop" does not make it louder; "Stop" for a
second device found the first's 100 % as the slider's place, and `stopped` is a list now
(`stopped_before` and `stopped_before_levels`). The six keys stand in the entries of `sliders`, only
when set, and 1.1.2 reads past them.

Settings > Audio has the row about all this always (1.1.3), under the list of devices: the text in
up to three lines of the small font, 396 points wide, and one button under it (`Quiet::room`,
`Quiet::bypassed`, `level_row` in `app/device_notices.rs`). "Level" is offered when more than 1 dB
is left to raise the device by (`FULL_WITHIN`), whatever the slider's position; the notice that
comes by itself keeps its 50 %. In the APO mode it stays grey (1.3.0): there is no virtual device,
and Windows' slider sets the whole volume. Otherwise the button is grey and the text says why, in this order:
CrossFX keeps the device ("Stop"); the sound does not go through CrossFX now (the power is off, no
lane runs, the original FxSound stands in front, or Windows' default is elsewhere, `bypassed`); the
volume cannot be read; the device is muted or at 0 %; a Bluetooth device that sets its volume itself
(`by_hand`, with "Open Windows settings"); the device is at its full volume. A virtual device the
user picked as the output has its own sentence. A device's name in the row is cut at 40 characters.
What came of a click is kept for 20 seconds at most, and goes when the row says something else. The
list above it shows four whole rows of devices (three beside the offer of VB-CABLE) and a scrolled
list stops on a whole row.

A program that plays straight to a levelled device while the lane plays there would be louder by all
it was raised; a call does, since the communications default stays on the real device. While the
lane's levelled device stands raised by CrossFX (`Engine::raised_levelled`), the control loop wakes
every `STRAIGHT_LOOK` (50 ms) besides its beat of 200 ms, and `played_straight_while_up`
(`wasapi/levelling.rs`) asks `is_played_to`: when another process has an active session there, the
device goes down first and the lane makes up (the order `default_goes_to` uses). The device is also
in the session watch meanwhile, and a session that another process opens on it (`Event::Session`,
`session_opened_on`) has it go down at once, before that session plays. It is not raised again
within `STRAIGHT_HOLD` (30 seconds), and then only in a silence in which nobody else plays there.
With no raised levelled device the loop wakes on its beat alone. A stream that starts while its
virtual device's level cannot be read plays at the last level known, and reads again on the
engine's beat.

Linux has no such notice: the engine does not follow the real sink's volume.

### What Windows and the devices apply beside CrossFX

Spatial sound (Windows Sonic, Dolby Atmos, DTS), the effects a device's maker installs and Voice
Clarity on a microphone work beside CrossFX, and CrossFX changes none of them: Windows does not let
a program. It reads them (`crossfx_audio::device_effects()`, `wasapi/enhancers.rs` and
`wasapi/com/effects.rs`) without administrator rights and without opening a stream: spatial sound
and its format through `SpatialAudioDeviceConfiguration`, the kinds of effects that run through
`AudioEffectsManager`, whose effects are installed from the device's `FxProperties` and the version
information of the effects' files, and Voice Clarity through `AudioEffectsPackConfiguration`. The
process keeps its multithreaded COM apartment from the first read on, as for the notifications
(below), since these classes' factories are kept too. Before a `Windows.Media` class is used the
code asks Windows whether it has the class, since the `windows` crate would otherwise look for
`Windows.Media.Audio.dll` in CrossFX's own folder on an older Windows 10. A read that comes back
late is taken, and no second one starts meanwhile. The facts are
`crossfx_core::enhancers::EffectFacts`, every one an `Option`: **unknown is not "off"**, and a
finding needs known facts on both sides. `AudioEffectsManager` repeats what each effect declares of
itself, and Dolby's declares its volume leveler even at a strength of 0, so a declared loudness
equalizer is checked against the settings of Dolby (`Runtime.xml` and the device's tuning file,
`enhancers/dolby.rs`) and Realtek, and dropped only when every product on the device is known to
level nothing and the switch of Windows' own effect is not on.

`enhancers::findings` is a pure function of the facts and of what CrossFX itself does (the power,
the noise reduction): `SpatialTwice` (spatial sound at both devices of the output lane) and
`VoiceTwice` (Voice Clarity and CrossFX's noise reduction on the same microphone) raise a notice;
in the capture APO path Settings > Microphone and the selector's Details say that Voice Clarity is
likely off on the microphone while CrossFX's capture effect is set up there and returns when it is
removed (the effect replaces it while registered);
`SpatialOtherPlace`, `VoiceCable` and `DeviceEffects` are said in the dialog only. The one rule the
user is given, "switch spatial sound on at X and leave it off at Y", has its place in
`enhancers::SPATIAL_PLACE`: at the real device, where it is applied after CrossFX, always heard and
never twice, at the price that games and films in 5.1 or 7.1 reach the user as stereo (the dialog
says so). Each notice is told once for a device, and at most one of them in a run: with the window
in front, nothing over it and the lane having run for 10 seconds. Windows does not say when an
effect is switched, so the effects are read again first (`UiToAudio::ReadDeviceEffects`, whose
number comes back as `DeviceEffects::answers`), and the notice comes only if the finding still
holds. Its button opens the dialog (`dialogs/device_effects.rs`), which has the effects read again
when it opens and when the window regains focus. A finding shown is an entry
`<finding id>:<device label>` in `Settings::device_notices`, and "Keep" adds
`<finding id>_kept:<device label>`, since a finding that was only shown keeps its buttons.
`--status --json` gives `device_effects`, and `--self-test` the checks `output_levels` and
`device_effects`, which cannot fail.

### Where crossfx.exe finds its libraries

`crossfx.exe` is linked with `/DEPENDENTLOADFLAG:0x800` (`crates/crossfx-app/build.rs`), so that the
libraries it imports are searched in Windows' System32 folder alone, not beside the program or in
the folder it is started from; Common Controls 6 still comes from WinSxS through the manifest.
`crates/crossfx-app/tests/dll_search.rs` reads the flag and the imports from the built file.

### The crash guard and the one restart

Every CrossFX instance on Windows starts a guard, `crossfx.exe --guard <pid>`, as its engine starts,
whatever the mode; the guard has a hidden top-level window so that it leaves at a session end, an
install or a Restart Manager shutdown, and lives as long as its parent. When the parent's handle
signals it takes the exit code and decides two things:

- **the repair:** if the claimed-defaults record still names an endpoint that a lane held a default
  on (what a run that ended without handing back leaves), the defaults go back as the next start
  would give them back;
- **the restart:** it starts `crossfx.exe --hide --after-crash` once, when all of these hold: the
  exit code is an exception (an NTSTATUS of error severity, such as `0xC0000409`, which is Rust's
  abort, or `0xC0000005`; never 1, which `taskkill /F` and Task Manager's "End task" give, nor
  `0xCFFFFFFF` (closed from the "not responding" dialog) or `0xFFFFFFFF` (`Stop-Process`), nor 0);
  the parent ran at least 60 seconds; the last such restart was more than ten minutes ago, by the
  mark `guard-restart.toml`, which is written before the start so that a restarted instance that
  crashes at once cannot loop; no session end is going on; the original FxSound does not run; no
  other CrossFX instance answers on the control pipe; and the user did not choose to quit. CrossFX
  tells its guard of a quit (the tray's Exit, `--quit`, Ctrl+C or the console closing) as it begins
  to quit, by setting an event the guard made for it (`Local\CrossFX-guard-quit-<pid>`, open to the
  user's own account alone), so that a crash on the way out does not bring back the program the user
  has just ended. The restarted instance shows notice N11.
  The first three exceptions (no session end, the original not running, no other instance answering) hold back the repair;
  a quit the user chose does not: the defaults a crashed program left are still given back.

The guard writes its decisions to `%LOCALAPPDATA%\CrossFX\guard.log` (64 KiB, then once to
`guard.old.log`) and N11's line goes there too. A panic hook in the running instance writes the
message, the place, the thread's name, CrossFX's version and the UTC time to
`%LOCALAPPDATA%\CrossFX\last-panic.txt` (at most 16 KiB, replaced at each panic) before the program
aborts; the guard writes its own as `last-panic-guard.txt`. Nothing is sent anywhere. Linux keeps
the default hook: its panics reach the journal or the terminal. **`taskkill /F /IM crossfx.exe`
ends the guard too**, and leaves the defaults to the next start; end the main instance by its
process id to see the guard act. The guard's restart is checked in CI by a crash-test build that
panics after a little over a minute (`-CrashTest` of `build-windows.ps1`, a Cargo feature that the
release build refuses); it is never released and no released file may hold it.

### Settings, files and the command line

Settings and applications are in `%APPDATA%\CrossFX` (`settings.toml`, `apps.toml`), your own
presets in `%APPDATA%\CrossFX\presets`, fonts you add in `%APPDATA%\CrossFX\fonts`, and what CrossFX
keeps only for this machine in `%LOCALAPPDATA%\CrossFX`: `browser.toml`, `claimed-defaults.toml`,
`fxvad-defaults-done.toml`, `fxsound-level.toml`, `guard-restart.toml`, `guard.log`,
`last-panic.txt`, `update-check.toml`, `opra.jsonl` and `opra.toml` (the headphone list, when you
have downloaded it), `cable-names.toml` (while the virtual cable carries CrossFX's names) and the
notifications' icon. A running CrossFX answers every option of `crossfx`
over the named pipe `\\.\pipe\crossfx-<user SID>`, which only your account can open and which is
also the single-instance lock, so `crossfx --status --json`, `--watch`, `--power=off` and the rest
work as on Linux. There is no D-Bus on Windows.
`crossfx.exe` is a program with a window; started from a terminal it attaches to that console to
print what its command line has to say. Its log goes there too, through a relay that always reads
and drops what a 1 MiB backlog cannot hold, so that a pipe nobody reads, such as the one Windows
PowerShell 5.1 gives `2> file`, never stops the program.

**Keyboard shortcuts** are set in Settings > General > Keyboard shortcuts; none is set until you set
one. Click a row, or press Enter in it, and press the keys: a letter or a digit with at least two of
Ctrl, Alt, Shift and Win; F1 to F12, an arrow, Insert, Delete, Home, End, Page Up, Page Down or a
numeric-pad key with at least one of Ctrl, Alt and Win; F13 to F24 alone. Esc cancels, Backspace or
Delete clears the row. The chords are registered with `RegisterHotKey` by virtual-key code, so they
work in every keyboard layout; a row shows the key as the active layout names it (a letter by its
Latin name if the layout's alphabet is not Latin, Greek or Cyrillic). A chord Windows
keeps for itself, one another row has and one another program holds are refused with the reason
under the row, and the old one stays. A saved chord that cannot be registered at a start keeps its
place and is tried again when Settings opens. On layouts with AltGr, Ctrl+Alt and a letter or a
digit is also what AltGr and that key type; the row names the characters such a shortcut takes, by
every layout the user has. While a row records, CrossFX reads the keys from its own window's
messages, installs no keyboard hook, and releases its own chords. The file keeps them in
`[hotkeys]`, for example `power = "Ctrl+Alt+P"`; the names are `power`, `window`, `next_preset`,
`previous_preset`, `next_output` and `next_speed_mode`. Each runs the option of the same meaning
(`--toggle-power`, `--toggle-window`, `--next-preset`, `--prev-preset`, `--next-output`,
`--next-speed-mode`), which any tool that binds a key to a command can run too.

**A settings or applications file that another program holds at the start** (an antivirus, a backup
tool, an editor) is neither read nor overwritten: the session starts from the defaults, says so, and
each save merges what the session changed into the user's file as it is then
(`crates/crossfx-core/src/held.rs`). `apps.toml`'s store keeps a journal of its operations, an
application seen, a preset set, a rule forgotten or renamed, and repeats each on the user's file
once, so an application that was only seen keeps its presets and a preset set for one direction
leaves the other's. `settings.toml` merges entry by entry, so one changed thing changes only that
thing, and what CrossFX did by itself, the devices its priority list learns and the first volume it
sees on a device, is no change of the user's and cannot replace the user's entry.

**Language.** The interface language is the first language in the list of preferred languages
(Windows Settings > Time & language) that CrossFX has a translation table for, the rule Windows
itself uses for an application, and not merely the display language: if the list starts with a
language CrossFX lacks, the next one is tried. `--language=` and the language list in Settings >
General choose another one; its "System" entry follows the rule above.

**Notifications** are toasts, one slot, registered under CrossFX's AppUserModelID. They use Windows
Runtime objects that CrossFX keeps for as long as it runs; because the Windows Runtime's activation
factories are kept for the whole process, the process holds its multithreaded COM apartment for its
whole life (`CoIncrementMTAUsage`, once, never released), so that COM never tears the apartment down
under a kept factory when the last audio thread in it ends.

What Windows does not have is per-application routes and microphone rules (Settings > Applications
exists on Windows since 1.2 for Preset by application, [below](#preset-by-application-on-windows-12)),
the D-Bus interface and the WirePlumber hook. Without per-application routes, the reverb CrossFX
adds for the [speed modes](#speed-modes-in-the-browser) cannot be kept to the browser on Windows:
it is on the whole speakers' lane while a slowed track needs it.

## Fonts

The interface is set in **Manrope**, a typeface under the SIL Open Font License that is built into
CrossFX. The original FxSound is set in **Gilroy**, Radomir Tinkov's commercial typeface, which
CrossFX neither ships nor downloads. If you have bought Gilroy, choose it in Settings > General >
"Interface font": add the font files there (CrossFX copies them into its own folder: `fonts`
beside the settings on Windows, `~/.local/share/crossfx/fonts` on Linux), or install Gilroy in the
system and CrossFX finds it in the system's font folders. Until the files are found the interface
stays in Manrope, and Settings shows a **Buy Gilroy** button that opens the typeface's page on
MyFonts, where it is sold; CrossFX itself neither ships nor downloads the font files.

## Running under Hyprland

This section is for Linux: Windows has no compositor to bind keys in (see
[Windows](#settings-files-and-the-command-line)).

The window is frameless and has a fixed design size, so it wants to float rather than tile. Copy the
rules from [`packaging/hyprland.conf.example`](packaging/hyprland.conf.example) into your
`hyprland.conf`:

```conf
windowrule {
    name = crossfx
    match:class = ^(io\.github\.blackixxce12\.CrossFX)$
    float = true
    border_size = 0
}
```

That is the block syntax Hyprland 0.53 and newer read: the release that rewrote window rules also
dropped `windowrulev2` (a config error now, not a warning) and renamed the window rule's `no_border`
to `border_size = 0`; the file passes `Hyprland --verify-config` on 0.56.2. The example keeps the
old `windowrulev2` lines as comments for 0.52 and older, and the `hl.window_rule` / `hl.bind`
spelling for the Lua config that Hyprland prefers over `hyprland.conf` from 0.55 on.

Closing the window never quits. The ✕ button and the compositor's own close request (`killactive`,
usually bound to `Super+Q`) hide the window while the audio keeps processing; the app lives on in
the system tray, and the tray's **Open** or `crossfx --show` bring the window back. **Exit** in the
tray menu or `crossfx --quit` are the only ways out. This is what the original FxSound for Windows
does too — with the difference that a Wayland client cannot unmap its own toplevel, so "hide" here
really destroys the window and recreates it on demand. The minimise button minimises the window, as
the original's does, on Windows and where `XDG_CURRENT_DESKTOP` names a desktop with a minimised
state and a list of windows (KDE, GNOME, XFCE, X-Cinnamon, MATE, LXQt, LXDE, Budgie, Pantheon,
Unity, Deepin, UKUI or COSMIC). Elsewhere, on Hyprland, sway and the other tiling compositors, which
have no such state, and on a desktop CrossFX does not know, it hides the window into the tray while
a tray icon is there to come back from, and minimises it when there is none. A minimised window
draws nothing, counts as out of sight for the notices, and does not make the next start begin in the
tray; the taskbar's *Close window* hides it as ✕ does. The tray's click, `--toggle-window`, a
keyboard shortcut, `crossfx --show` and launching CrossFX again bring it back (on Wayland as a fresh
window in its place, since an application cannot take its own window out of the minimised state
there). CrossFX quit with its window in the tray starts in the tray next time, unless it is started
with `--show` or no tray icon comes up to be in, when the window comes up minimised after a few
seconds.

Fullscreen (Hyprland's `fullscreen` dispatcher, Super+F in many configurations) and maximised
windows scale the fixed design up to fit the monitor and centre it; the app never draws into a
corner of an oversized surface. A tile narrower or shorter than the design — a tiling
compositor's column, such as niri's default half-screen one — scales it down to fit instead of
cutting it off, to half size at the least. The hamburger menu and the drop-down lists are drawn
inside the window, and the window does not grow for them: the menu scrolls under the hamburger,
and a list scrolls between the title bar and the window's bottom edge, over its own box when there
is no room under it — in the Lite view, four rows of the menu and two and a half of a list show at
a time. CrossFX gives the compositor each view's size as the window's smallest and largest, so
flipping between Pro and Lite and opening Settings resize a floating window on Hyprland too.
COSMIC (cosmic-comp 1.9) does not take the new size and keeps the window at the Pro size, so the
Lite view and the Settings pages are drawn scaled inside it.

Global shortcuts are the one feature that cannot work the way it does on Windows. A Wayland client
is not allowed to grab keys it does not have focus for — that is a deliberate security property of
the protocol, not a gap. Where the desktop has the `org.freedesktop.portal.GlobalShortcuts` portal,
Settings > General > Keyboard shortcuts has a "Set up shortcuts…" button: the desktop asks which
keys run which command and keeps them, and the rows show what it says they are. CrossFX proposes no
keys, speaks to the portal only once Settings is opened or the shortcuts were set up before
(`portal = true` under `[hotkeys]` in `settings.toml`), and tells it the application's id through
`org.freedesktop.host.portal.Registry` where that exists. Elsewhere the block lists the commands to
bind, and the same file binds them in the compositor, which reaches the running instance through
its control socket. It uses Super+Alt, which few desktops and no
applications use, because a compositor binding takes its keys from every application — the
original's own Ctrl+Shift+Q is how Chromium quits:

```conf
bind = SUPER ALT, P,            exec, crossfx --toggle-power
bind = SUPER ALT, bracketright, exec, crossfx --next-preset
```

In sway the same is `bindsym $mod+Mod1+p exec crossfx --toggle-power`. None of these raises the
window: on the command line only `--show`, `--view` and a bare `crossfx` do, and every option that
sets something — `--preset=Gaming` from a keybind included — does it without pulling the window over
what you are doing. That holds when the keybind is what starts CrossFX, too: it starts in the tray
(with no tray icon after a few seconds, minimised), and `--view` at a start sets the layout without
showing the window unless the tray state or `--show` says so.

## Scripts, status bars and D-Bus

This section is for Linux. Windows has no D-Bus; the command line there reaches the running instance
over a named pipe, and `--status`, `--watch` and the other options work the same ([Windows](#settings-files-and-the-command-line)).

A running CrossFX can be driven and watched without its window. `man crossfx` has every option, the
whole status document and the D-Bus interface; what follows is the short version.

Ask a running instance what it is doing, as one JSON document — both lanes, their devices and
presets, the microphone's readouts, every preset, every device, every band with its range, and the
applications:

```bash
crossfx --status --json | jq '.output'
```

It carries every key the original's `--status` writes, too, so a client written for either
reads it. For a bar, `crossfx --watch --json` is better than polling that: it stays connected,
opens with the whole status and prints one JSON object per line as things change — `power`,
`preset_changed`, `device_changed`, `audio_state`, `notice`, `app_routed` and the rest — until
CrossFX quits. It never starts CrossFX. A Waybar module that shows the speakers' preset, or *off*,
is a few lines of `jq` over it, saved as `~/.config/waybar/crossfx.sh` and made executable:

```sh
#!/bin/sh
crossfx --watch --json | jq --unbuffered -c -n '
  foreach inputs as $e ({on: false, preset: ""};
    if $e.event == "status" then {on: $e.status.power, preset: ($e.status.output.preset // "")}
    elif $e.event == "power" then .on = $e.on
    elif $e.event == "preset_changed" and $e.direction == "output" then .preset = $e.name
    else . end;
    if $e.event == "quit" then {text: ""}
    else {text: (if .on then .preset else "off" end),
          tooltip: "CrossFX: \(.preset)",
          class: (if .on then "on" else "off" end)} end)'
```

```jsonc
"custom/crossfx": {
    "exec": "~/.config/waybar/crossfx.sh",
    "return-type": "json",
    "restart-interval": 5,
    "on-click": "crossfx --toggle-power",
    "on-click-right": "crossfx --toggle-window"
}
```

The module hides while CrossFX is not running, and `restart-interval` picks the stream up again
once it is. `--meters` adds the microphone's readouts, at most four times a second.

The [speed modes](#speed-modes-in-the-browser) have `crossfx --speed-mode=slowed` (`original`,
`slowed`, `speed` or `slowed_reverb`) and `--next-speed-mode`, the `speed_mode` object of the status, the `speed_mode` and
`browser` events of `--watch`, and `crossfx --browser-install-url`, which prints a fresh link to
the script's install page for a browser that is not the default one.

The JSON is meant to be built on. Its `schema` (1), and `v` in each event, are compatibility
numbers: a new key never changes them, so read the keys you know and ignore the rest; a key
removed, renamed or given another meaning or type would raise them, and CrossFX gives a changed
meaning a key of its own instead. `man crossfx` has the rule under *STATUS DOCUMENT*.

The same commands are a D-Bus interface, `io.github.blackixxce12.CrossFX` at
`/io/github/blackixxce12/CrossFX` on the session bus, for anything that would rather hold a
connection than start a process:

```bash
busctl --user call io.github.blackixxce12.CrossFX /io/github/blackixxce12/CrossFX io.github.blackixxce12.CrossFX SetPreset s Music
busctl --user call io.github.blackixxce12.CrossFX /io/github/blackixxce12/CrossFX io.github.blackixxce12.CrossFX \
    Apply as 2 -- --preset=Music --set_effect=bass:7.5
busctl --user --auto-start=no call io.github.blackixxce12.CrossFX /io/github/blackixxce12/CrossFX \
    org.freedesktop.DBus.Properties Get ss io.github.blackixxce12.CrossFX Power
busctl --user monitor io.github.blackixxce12.CrossFX
```

Each method does what its option does — `TogglePower`, `SetPreset`, `SetOutput`, `SetInput`,
`SetNoiseSuppression`, `SetAppPreset`, `SetSpeedMode`, `GetStatus` and the rest — and `Apply`
runs a whole command line and answers with what it printed. Properties carry the power, the
edited lane's preset, both lanes' devices and the edit direction, and signals say when they
change. A call with no CrossFX running starts it in the tray, through the systemd user unit, so
anything that only reads — a bar module above all — should ask the bus not to
(`busctl --auto-start=no call`, or the `NO_AUTO_START` flag), or it brings CrossFX back seconds
after you quit it. Read a property with `call` and `org.freedesktop.DBus.Properties Get`, as
above: `busctl get-property` and `busctl introspect` start CrossFX whatever `--auto-start` says
(systemd 262). The command line keeps to its own socket and works without a session bus.

`crossfx --self-test` checks an installation without a display, a session or a sound server —
presets, settings, both chains run offline, the desktop entry, icons, unit, activation file, man
page and metainfo — and never touches a running CrossFX. Every package's CI job runs it.

## How the audio path works

```
   your apps
       │  play into
       ▼
┌──────────────────┐     ┌─────────────────────┐     ┌──────────────────┐
│  CrossFX sink    │────►│  music chain        │────►│  your real sink  │
│  (virtual, ours) │     │  EQ → effects → lim │     │  (you choose it) │
└──────────────────┘     └─────────────────────┘     └──────────────────┘

┌──────────────────┐     ┌─────────────────────┐     ┌──────────────────┐
│  your real mic   │────►│  voice chain        │────►│  CrossFX source  │
│  (you choose it) │     │  denoise → … → lim  │     │  (virtual, ours) │
└──────────────────┘     └─────────────────────┘     └──────────────────┘
                                                            │  record from
                                                            ▼
                                                        your apps
```

CrossFX publishes its own sink. Everything written there is processed and rendered to whichever real
device you pick in the app. That is the same shape as the original's virtual driver, implemented
with PipeWire nodes instead of a kernel driver — which also means uninstalling is `pkill crossfx`
and your audio comes straight back. The one exception is [*Smooth moves in
WirePlumber*](#deliberate-differences-from-the-original-fxsound): once ticked, it leaves a script
for WirePlumber in your home, which no package removes — untick it before uninstalling.

A microphone is a second lane beside it, not a switch: a capture stream from the microphone you pick
runs [the voice chain](#the-microphone-chain) and feeds a virtual source, `CrossFX (Input)`, that
applications record from. Each lane has its own device, preset, nodes and claim on the session
default, and either can be set to *Off* while the other runs; the one power button covers both.

Neither lane keeps anything awake for nothing. The stream to your speakers sleeps while no
application plays into CrossFX, and the microphone is opened only while something records from
`CrossFX (Input)`, the calibration runs or the Pro view shows the microphone's meters.

The volume the desktop shows for `CrossFX (Output)` is kept per output device, so a level set for
quiet laptop speakers does not come back at full on headphones, and it is applied after the chain
rather than in front of it, where the volume levelling would win part of a turn-down back.

**It does not take over your default output on its own.** The sink is published with
`priority.session = 500` so it never wins implicitly, and the default is only claimed when you ask
for it. When you do, the previous default is remembered first and handed back on the way out —
before the nodes are destroyed, so there is never a moment where the default names a node that no
longer exists. This is the one part of CrossFX that can affect audio for the whole session, and it
is written to fail safe.

On Windows the shape is the same, with a virtual playback device in place of the sink CrossFX
publishes on Linux, and WASAPI in place of PipeWire's nodes:

```
apps ──► virtual playback device ──► [CrossFX: loopback capture, music chain] ──► your real speakers
mic  ──► [CrossFX: capture, voice chain] ──► a cable's playback side ──► its recording side ──► apps
```

The virtual playback device is the sound mode's: the "FxSound Speakers" device of FxSound LLC's
driver (installed by CrossFX's setup, or by the original FxSound) or a virtual cable such as VB-CABLE,
which is the user's. The microphone lane writes into a cable of its own, a second one where the
speakers' lane stands on a cable. [The sound modes](#the-sound-modes-and-the-resolver) say which one
is used and why. In APO mode on Windows 11 x64 there is no virtual playback device: CrossFX's render
effect runs inside `audiodg.exe` on the chosen speakers or headphones, and without a virtual cable
CrossFX's capture effect runs the voice chain inside `audiodg.exe` on one eligible selected
microphone instead of writing to a cable; with a cable installed the microphone lane above applies.
[The APO mode](#the-apo-mode-windows-11) has that path, its limits and its release gates.

The virtual device and the real one run on two clocks. The output lane reads the loopback through a
ring and follows the difference between the clocks with a resampler whose speed a slow control loop
sets, by up to a few hundred millionths, so that a steady tone keeps its pitch. Since 1.1.2 the
lane reads the time stamps of the loopback's packets, which lie ahead of the moment the packet
arrives, against the lead most packets come with, takes a step of the fill for no drift, and begins
the first sound on a device that has been asleep with all the ring holds, working the delay off
afterwards with short cuts where the sound goes on as it does. [The Windows audio
notes](docs/1.1.0-windows-audio.md#the-output-lanes-pitch-and-the-beginning-of-a-sound-112) have the
rules and what was measured.

CrossFX makes the virtual device the default of the playback roles while the lane runs, remembers
what each role was first, and gives each back before the streams stop — on Exit, at the end of the
Windows session, and when the power goes off. The volume the lane plays at is the virtual device's
volume. There is no per-application routing on Windows: Preset by application switches the one
output preset by the application in charge instead. [Windows](#windows) says what it needs.

## The signal chain

For an output device, processing order is fixed by the original and is **not** the order the
sliders appear in:

```
in ─► master gain · balance ─► 31-band graphic EQ ─► volume levelling
                               └─── skipped while the EQ is off ───┘
   ─► Fidelity ─► Ambience ─► Surround ─► Bass ─► Dynamic Boost ─► out
```

The EQ, the master gain, the balance and the volume levelling are one block in the original, whose
switch the equalizer's is. Here the master gain and the balance play whatever the EQ switch and the
power button say, so neither switch moves the level or the balance: with the EQ off the curve and
the volume levelling are skipped and the effects run, and power off bypasses everything but the
master gain and the balance. On 5.1 and 7.1 the balance turns down a whole side — front, side and
rear — and leaves the centre and the subwoofer alone.

The window labels the effects Clarity (Fidelity here, in the DSP and in the preset files), Ambience,
Surround Sound, Bass Boost and Dynamic Boost.

| Effect | Algorithm |
|---|---|
| Fidelity | 2nd-order Butterworth high-pass at 1745.5 Hz into a sine waveshaper that deliberately folds over |
| Ambience | Dattorro/Lexicon-224-style figure-of-eight plate reverb |
| Surround | Mid/side gain widener, side ×(1+3i), mid ×(1−0.3i) |
| Bass | One parametric peaking biquad, 90 Hz, Q 2.5, 0–15 dB |
| Dynamic Boost | ~1.6 s RMS auto-gain plus a 0.75 ms look-ahead brick-wall limiter, linked across the channels, that holds its gain 20 ms before letting go |

Total added latency is the limiter's look-ahead: 0.75 ms.

**Soft stops (1.1.3).** In front of all this, the music lanes, which is the output lane and, on
Linux, the routes of single applications, soften a sound that its program cut off in the middle of a
wave (`crossfx_audio::soft_stop`, called from `lane_dsp::OutputDsp::process_bytes`). A browser whose
page is paused, sought or reloaded stops like that: the lane is handed the wave and then digital
silence, and the step between them is a click that the chain makes louder. Where sound goes over
into digital silence (every channel exactly zero, inside a block, at its edge, or as silence the
lane makes up), the first 8 ms of that silence carry the sound on by linear prediction (Burg's
method, order 32, from the last 10 ms) under a falling half cosine, or a shorter one where the
prediction would get more than 1.5 times as loud as the sound, or rougher than it; a sound that
comes back sooner is cross-faded over 4 ms, and a new one that comes from zero is added as it is,
though never to more than the louder of the two: where they would add up past that, the old one is
turned down, for good, as far as that takes. The next sound after a stop it found has its step, which its first three samples tell, subtracted
and dying away over 5 ms, or sooner where that would make it louder. The stage sits in front of
everything that has a memory, so it adds no delay. It counts a stop as a cut after 60 ms of sound
without a run of more than an eighth of a millisecond of zeros (six frames at 48 kHz), and only if
the last 2 ms went over -60 dBFS; so a wave that crosses zero, a train of clicks of 20 Hz or more,
gated noise with short bursts and a sound that died away stay bit for bit. It does nothing while the
power is off or where "Like the original FxSound LLC" asks for the original's sound
(`DspCompat::Windows`). Since 1.3.0 the APO effect runs the same stage
(`crossfx_dsp::soft_stop`). It leaves alone a cut while another program plays (the mix has no digital
silence), a sound cut less than 60 ms after it began, and a source that dithers its silence. On
Linux a cut between two blocks over -40 dBFS is faded in the ring already (`CutWatch`), and it
resets this stage, so the two never act together. A lane that wakes from idle starts its next sound
with a fade of 30 ms of its own; its first block, where it begins with digital silence, is faded
from the first sound in it, and not from the packet's first frame. A block of 10 ms takes about 3 µs
for stereo at 48 kHz, and about 100 µs if it holds a stop (release build).

Every stage follows the channel layout the device reports rather than assuming the first two
channels are the front pair.

### The output calibration (1.1.4)

Each real output device, and on Linux each port of it, can carry a calibration
(`crossfx_core::calibration`, `output_calibrations` in `settings.toml`): a headphone profile, the
speakers' sides, polarity and levels, per-position delays (`timing_on`, `delays_ms`, K3), room
bass cuts (`room_on`, `room_cuts`, K5), since 1.3.0 the hearing check's gains and a
full-range correction, and since 1.3.5 a tuning by ear. The stages in `crossfx-dsp` play it, on Linux and Windows, and since 1.3.0
in the APO effect too ([the APO mode](#the-apo-mode-windows-11)):

```
decode → soft stop → boost → [ profile → tuning → the chain above ] → mute → volume/fade → hearing
       → test sound → speakers (swap, polarity, level, delays) → response → room (bass cuts) → ring
```

A microphone measurement's probe takes a split path in the lane: `Probe::process_split` keeps the
music faded in place through `speakers` and `room` (calibrated, no whole-block bypass or restart
step) and returns the raw measurement samples to be added after `room`, so saved calibration never
feeds back into a measurement.

- **Profile** (`correction.rs`), the chain's first stage, in front of the presets: up to 20 peak
  and shelf filters with Q, in the RBJ forms AutoEq and Equalizer APO use, with `f64` coefficients
  and state; the subwoofer gets the preamp alone. The preamp is `min(file's preamp, -peak, 0)`, the
  peak searched on a 384-point grid from 1 Hz to 0.4999 of the rate (a high shelf with a high Q
  rises above its gain between its corner and half the rate), refined between neighbours, at every
  filter's frequency and just above DC and below half the rate, where shelves reach their full gain;
  a profile that needs less than -15 dB is refused. Its loudness `L` (pink noise, BS.1770-weighted,
  from the curve) is the gain of the resting profile, which plays without filters while the power
  is off, below 32 kHz and while "Hold to compare" is held, so these comparisons are level-matched
  and no filter runs in front of the bypass. Changes crossfade over 30 ms; the power switch lands in
  the engine's closed dip. When the sound would get louder (the profile off or another, another
  device, the original's sound) it starts at the old loudness and rises at most 3 dB a second.
- **Test sound** (`probe.rs`), behind the volume: band-limited pink noise at -14 dBFS RMS, peaks at
  -2 dBFS, each channel's gain `slider_ch / max(slider) x min(max(slider), cap) x balance`, the cap
  -46 to -28 dB for headphones (or no answer) and -32 to 0 dB for speakers by the user's answer, in
  6 dB steps. A sound lasts 1.5 s and ends by itself; no request outlives 3.6 s. The music fades out
  for it and back over 300 ms, never up. No device's volume is read or written. A microphone
  measurement probe uses equal gains on every channel (`measure_channel_gains`: no Balance and no
  per-channel ratio), the same caps and steps, and the same 20 ms fades.
- **Speakers** (`speakers.rs`): front pair swapped, polarity, cuts by position (front pair to -6 dB,
  the rest to -12), never by index, and one exact delay line per position (at most 4096 frames,
  capped at 20 ms at the lane's rate; delays are stored in millisecond precision and normalised by
  subtracting the earliest layout position's delay, so the added latency is max minus min and is
  reported as `added_latency_ms`). Swap and polarity change in a 10 ms dip; a level that rises
  outside the calibration window does so at most 3 dB a second.
- **Room** (`room.rs`): up to six RBJ peaking cuts in 30–300 Hz, -12 to 0 dB, Q 0.5–8, `f64`
  coefficients and state, same cuts on every channel including LFE; cuts only, never boosts;
  changes crossfade over 30 ms; a new pair/reset lands from zero state; switching to the original
  sound or restarting retargets to the newest cut set without getting stuck on an outgoing bank.

With nothing calibrated every stage returns before touching a sample: the chain is bit for bit what
it was (a unit test on 1 to 8 channels at five rates; the parity script is unchanged). At «Like the
original FxSound LLC» with sound both stages are off.

**Speaker delays and microphone measurement (K3/K5).** Manual delays are entered per layout
position on the Delays page (0–20 ms, range-validated; out-of-range text keeps the last valid
value; accessible per-position name includes the translated "Delay, ms" label), and the page shows
`max - min` added latency. Measurements are started with `UiToAudio::Measure(MeasureRequest)` and
`StopMeasure { generation }`; the engine answers with `AudioToUi::Measurement` or `MeasureRefused`.
The measurement signal generator and decoder are pure in `crossfx_dsp::measure`:

- Timing burst: 0.70 s lead, per position a 0.23 s restart marker (2 ms click + 30 ms gated 1 kHz
  burst at -14 dBFS RMS), a 1.0 s sweep 200 Hz-8 kHz at -14 dBFS RMS (peak -10.99 dBFS, under the
  -3 dBFS ceiling), 50 ms gap, closing marker and 50 ms tail; two runs back to back, at most
  9.58 s. Bass burst: 0.6 s lead, 4.0 s sweep 20–300 Hz at -14 dBFS RMS, closing marker at 4.65 s
  (clear of the sweep's 4.60 s end and its 40 ms post segment), 4.9 s total; identical signal on
  active bass-capable positions (FL, FR, LFE) scaled by their count so the coherent sum stays at
  the same RMS.
- The capture worker is a temporary RAW-only stream (`wasapi/measure.rs` on Windows, with COM
  apartment alive through the stream and no processed fallback; `engine/measure.rs` on Linux with a
  PipeWire capture client that refuses monitor, CrossFX, Bluetooth, echo-cancel and virtual
  (`Audio/Source/Virtual`) sources). A lock-free 16-second capture ring (`measure_session.rs`)
  receives channel 0 only: it holds the worst allowed three-position timing run — 0.3 s pre-roll,
  the full 3 s wait for the probe to start plus polling slack, the 60 ms lead, 9.58 s of signal
  and the 1.5 s post-roll (about 14.9 s) — without dropping its start. Opening has a 3 s deadline
  and `Worker::drop`/cancel detaches a hung open instead of joining. Pre-roll 300 ms, probe armed
  only after the lane reports it is actually `Playing` for this generation, collection only after
  the lane reports `Ended` plus 1.5 s post-roll; dropped ring frames refuse the capture.
  `StopMeasure` cancels the worker and sends `StopProbe` without an outcome. A mute during a
  measurement sets the lane's report to `Muted`: mid-signal it is refused with `OutputMuted`; in
  the post-roll tail it finishes the awaiting attempt as `Interrupted` instead of decoding a
  truncated capture. Sleep, mode/device/place change or a test sound cancel the worker, send
  `StopProbe` and clear `measurement_hold`, reporting a generation-matched `Measure(Interrupted)`
  (a test sound asked on Linux also abandons any measurement through `measure::abandon`).
  `measurement_hold` is the integration hook reserved for hooks that mix the computer's sound
  into the microphone or reroute either lane on their own; nothing else reads it in this build.
  Transport/analysis runs on a worker thread and the supervisor polls its result channel without
  blocking; the wizard has a 30 s UI safety deadline and stops a hung attempt.
- Clock ratio is fitted from repeated restart markers (|ratio - 1| <= 2,000 ppm; residual <= 20 ppm
  over span `period * (runs - 1)`; bass, with two markers on one path, is constrained by the ratio
  and opening/closing level checks only). Arrivals come from the peak of the deconvolved impulse
  response's analytic envelope (parabolic interpolation; the design's earlier -20 dB leading-edge
  wording was corrected, since peak and edge shift together and peak interpolation avoids
  band-limited edge ripple). SNR uses Hann-windowed band power `2*sum|X|^2/(nfft*sum w^2)` per slot
  and is carried per position in `TimingReading::snr_db`; "Louder" is offered only while TooNoisy or
  SNR < 30 dB and the lane volume does not limit this generation. Refusals: clipping, SNR < 20 dB,
  drift, missing marker, second arrival within 3 ms/4 dB, gain moved (opening/closing markers,
  between runs, across timing groups via the repeated reference `marker_db`, or gross bass-position
  marker spread), repeat disagreement (1 dB/0.1 ms), queue overflow/early stop. Timing groups repeat
  one fixed reference channel (FL when present, else first measured) in every group for a common
  timeline; a bass position whose marker conflicts is refused alone for Repeat. Room analysis
  power-averages the five positions after median-marker normalisation, detects peaks 3 dB over a
  1-octave baseline on the 377-point grid ending above 300 Hz, keeps at most six 1/3-octave-spaced
  cuts, gain -min(12, round0.5(excess+1)) dB, Q = 2.5 fc / -3 dB bandwidth clamped 0.5–8, Fc to
  0.5 Hz. Retries/MeasureAgain/Louder/Back apply trims from the pre-measurement baseline (no
  accumulation; zero trim removes an old trim; failure/rollback restores baseline; Back to Start
  ends the preview).
- **Limits and availability.** K3/K5 need separate speakers (no headphones or built-in-speaker
  measurement), are unavailable in «Like the original FxSound LLC» with sound, and need a RAW
  microphone on Windows (Windows 10/absent property = honest `MicNotRaw`). The wizard and
  `--status --json` (`output.calibration.measurement: {available, reason}`) share one pure
  `measure_availability` policy; in «Like the original» and while the original FxSound runs it
  reports `sound_mode_unsupported`, and while Windows still runs an older APO effect
  `effect_outdated`. The engine repeats the authoritative checks it knows (listening
  answer, lane/place, mute/sleep, APO/original, device effects, Bluetooth, Linux echo-cancel and
  virtual (`Audio/Source/Virtual`) nodes, Windows RAW property). Built-in microphone refusal only
  applies when the user answered "Speakers in a laptop or monitor", since localized endpoint names
  cannot prove an output is built in. No full-range microphone correction without a calibrated
  file, and no dips boosted in the bass. Presets and preset files
  are unchanged; with calibration inactive the parity script stays bit-exact. The ordinary
  microphone calibration wizard for the voice chain is a separate measurement and still works in
  the capture APO path through its temporary capture-only stream ([the microphone lane](#the-microphone-lane)).

The engine's control side holds the table (`lane_dsp::CalibrationFeed`, from
`StartOptions::output_calibrations` and `UiToAudio::SetOutputCalibrations`) and writes the entry of
the device and port the output lane plays on through a triple buffer of the lane's own before a
pair gets its DSP, so a pair plays its calibration from its first block: on Linux when a pair is
built or switched and when the port changes under it, on Windows before an output stream starts.
`UiToAudio::PreviewOutputCalibration` plays the calibration window's unsaved entry in its place.
Per-application routes on Linux play no calibration. `--status --json` reports it
(`output.calibration`, with normalised delays, room cut count, `timing_active`/`room_active`,
`added_latency_ms`, and `measurement: { available, reason }`; previews report unsaved/inactive
consistently and delays as the lane applies them), the text status adds a `measurement:` line, and
`--self-test` checks every profile, delay range (<= 4096 frames at 44.1–192 kHz) and room cut set
(stability, no boost) at 44.1, 48, 96 and 192 kHz without playing anything.

Cost, measured (release build, 10 ms blocks): a profile of 10 filters in stereo takes 0.14 % of a
block at 48 kHz and 0.6 % at 192 kHz; 20 filters on 8 channels at 192 kHz, the worst case, 5.5 %.
The speakers stage takes about 0.01 %.

**The channel check** (Settings > Audio > *Calibrate…*; `crossfx-app/src/output_calibration.rs`,
drawn by `crossfx-ui/src/dialogs/output_calibration.rs`) asks for each test sound with
`UiToAudio::PlayProbe`, naming the device and port it was asked for; the engine refuses one for any
other (`AudioToUi::ProbeRefused`) and hands the rest to the output lane as `DspEvent::Probe`. The
lane starts it once packets have flowed for 300 ms (a device that slept must not swallow it), drops
it unheard when it is older than 3 s by then, or on a new pair, and reports it in its meters
(`Meters::probe`): waiting, playing, ended, dropped, muted, and whether the volume rather than the
cap set its level. The window gives up on a sound not started within 3 s and says so.

A lane that stands still is run the way any player runs it: the engine plays a stream of silence
into the lane's own virtual device for the request and a second after it, 7.6 s at most. On Windows
it is a hidden shared-mode render stream on a thread of its own (`wasapi/test_sound.rs`), and the
pump counts a request as sound, so an idle lane starts and does not go idle under it; the pump's
silence path is untouched. On Linux it is `crossfx_probe`, a playback stream targeted at
`crossfx_sink` (`engine/test_sound.rs`), one of CrossFX's own nodes, in no list of devices or
applications; a request is refused while the real device's port stands above 100 % and a sound is
stopped when it rises there. A channel-check test sound asked while a measurement is running
abandons the measurement first on both engines (`test_sound::play` calls `measure::abandon` on
Linux; Windows interrupts it in `play_probe`), so the two probes never overlap. The window asks
under the headphones' cap until the user answers
"speakers"; "Louder" and "I hear nothing" take one step at a time, and a volume leveller behind
CrossFX keeps headphones at the first two. The phase page offers the polarity correction only after
five picks of the inverted sound out of five, which a guesser makes once in 32 runs.

**The hearing check (1.3.0)** (`crossfx_dsp::hearing`, *Hearing check…*) is for headphones: pure
tones of 500 Hz to 8 kHz in each ear, the usual down-10/up-5 search with silent trials, at most
8 minutes, no tone above −42 dBFS RMS, every one through the probe's own limit. Its result is a
bounded raise of 0 to 6 dB (0.3 of what stands more than 10 dB out), placed behind the volume and
in front of the test sounds; nothing gets louder than before. One volume holds for the whole
check: if it, mute, the mode or the lane's rate changes, the answers are thrown away. It is off
until saved, it is not a medical test, and its numbers are kept in `settings.toml`
(`hearing_*` in `[[output_calibrations]]`) and, in the APO mode, the gains alone in the device's
properties; they are never logged or put in `--status`.

**The tuning by ear (1.3.5)** (`crossfx_dsp::tuning`, *Sweep…* and *Tonal balance…*) is for
headphones, and is two parts of an entry, each with its own switch: `sweep_filters` (at most 8) and
`tone_filters` (at most 12). Together they fill one `ProfileSpec`, which a second `Correction` stage
plays right behind the profile, by the same rules: its own headroom, a 30 ms crossfade, and at most
3 dB/s where the sound gets louder. Without them the stage returns before touching a sample.

*The sweep* is a test sound (`ProbeSound::Sweep`): a sine, or a sixth of an octave of noise, at 6 s an
octave, in the headphones' row of caps whoever listens: about −66 dBFS RMS to begin with, up to 18 dB
more by "Louder", and never above −42 whatever is raised.
It joins behind the chain like the others, so `Probe::set_path` gives it the gain the profile and the
tuning have at its frequency: a second pass tells what the first one left. The window works out where
the tone stood from the moment the lane reports it as playing, less 190 ms of reaction; the
latency of the device itself is not known, and at this pace 200 ms of it (Bluetooth) are a thirtieth
of an octave. A mark becomes one peak, −9 to +3 dB.

*The tonal balance* keeps a mixture of gaussian models of the wanted curve at 41 quarter-octave knots,
asks for the best place along one shelf or bump at a time (bass, treble, then whatever tells the
most), and stops after 4 to 12 answers. Twelve fixed bands are fitted to the curve, and the model is
told the response of those filters, not the curve they were meant to draw. All places of one slider
have one loudness: BS.1770 weighting over the spectrum of the music, which is gathered from the ten
bands of the visualizer's meter with the tuning that plays taken out. The preview carries that
loudness beside its preamp (`tuning_loudness_db`, never saved), because the stage would otherwise
judge by pink noise and bring one end of the slider up slowly. On 1,200 simulated listeners with noise and
wrong answers about 36 % of the error was left after 7 to 8 questions, and 2.75 % of them ended worse
than they began; no trial with people has been made. The model, the choice of questions and the
rules of the marks are ported from [unveil-eq](https://github.com/EduardR02/unveil-eq) (MIT, see
NOTICE). The filters are never logged or put in `--status`, which has `tuning_active` alone.

**A measurement microphone's file and the full range (1.3.0).** `crossfx_core::mic_file` reads the
microphone's own calibration file whole or refuses it (at most 16 are kept, `mic_calibrations`);
it is subtracted from what the microphone hears, in the room-bass pages too. With it, **Full
range** (`crossfx_dsp::full_range`, sound `Full`: 8 s, 150 Hz–16 kHz on each front speaker in
turn) corrects the front pair from 350 Hz to 10 kHz with at most six wide filters a side, −6 to
+3 dB, at five places; where the places differ much nothing is done, and if the result is not
better it is not offered. **Subwoofer alignment** (`crossfx_dsp::subwoofer`, sound `Sub`: 7.8 s,
20–300 Hz on the front pair and then on the LFE channel) needs an LFE channel beside FL and FR
and no Bluetooth; it finds delay, polarity and level and stores them in the existing delays,
polarity and LFE level. Both have been checked on simulated rooms only.

**The headphone profile** is a page of the same window. CrossFX distributes no profile. *Find your
headphones…* (1.3.0) searches OPRA's open list (CC BY-SA 4.0): `opra.jsonl`, about 2 MB
compressed, is fetched from `opra.roonlabs.net` over HTTPS only when the user presses the button,
with no redirects or cookies, `If-None-Match` for updates, at most 32 MiB unpacked, by WinHTTP on
Windows and `curl` on Linux (`crossfx-app/src/catalogue.rs`); the file is untrusted input
(`crossfx_core::opra`) and Rtings' measurements in it are left out. The page also opens
`https://autoeq.app/` in the user's browser, and the file the user downloads there ("EqualizerAPO ParametricEq") is chosen with a picker that starts in Downloads,
dropped on the window or pasted as text; the shell reads it on a thread of its own, at most 64 kB
and one byte. `crossfx_core::profile_file` reads it all or nothing: `Preamp:` and `Filter n: ON|OFF`
with peaks and shelves with `Fc`, `Gain` and `Q`, comments, byte-order marks, UTF-16 and a decimal
comma; every other line is refused with its number, values out of range are refused rather than
clamped, and a graphic equalizer, more than 20 filters or no filter at all each have a reason of
their own. The window then designs the profile at 44.1, 48, 96 and 192 kHz and refuses one that
would need less than -15 dB of preamp at any of them, so a saved profile plays at every rate. A
profile read plays at once as a preview; "Hold to compare" sends the same entry with
`compare: true`, which rests the profile at its loudness `L`, and hiding the window or a change of
the power lets it go. Save keeps the profile in the device's entry beside its channel check;
"Remove the profile" keeps the check. The tests use made-up curves only.

## The microphone chain

A microphone does not get the music chain pointed at a different input. Music processing exists to
make music sound *bigger* — reverberation, a bass lift, a stereo widener — and every one of those is
the opposite of what a voice wants. So a microphone gets a chain of its own:

```
mic ─► RNNoise ─► de-reverb ─► high-pass ─► gate ─► 10-band EQ ─► de-esser ─► compressor ─► makeup ─► limiter ─► out
```

| Stage | What it does |
|---|---|
| RNNoise | Recurrent-network denoiser. Off unless the preset asks. ~44 dB off a desk microphone's hum-under-hiss; on undifferentiated white noise, ~1 dB — it separates speech from noise, and white noise gives it nothing to separate. Three levels, *Mild*, *Medium* and *Strong*, set how deep it may cut, how hard it holds down what is not a voice and how much of the voice it spares. A stereo microphone is denoised as *Mono*, *Linked stereo* (one analysis, the same mask on both sides, so the talker stays where they are) or *Independent* |
| De-reverb | Suppresses a bare room's late reverberation, *Mild*, *Medium* or *Strong*. Off unless the preset or Settings asks |
| High-pass | Butterworth, 2nd or 4th order. Desk rumble and plosives sit ten to twenty dB above the voice below 150 Hz; left in, they hold the gate open through every pause |
| Gate | Downward expander with a threshold, a ratio, a floor, hold, and peak or RMS detection — it turns the room down rather than switching it off. A preset can also hold it open on RNNoise's voice probability, so a quiet consonant gets through and a keyboard does not |
| Equalizer | The same graphic EQ the output chain uses, ten bands unless you pick five to 31 |
| De-esser | Split-band, fourth-order Linkwitz–Riley crossover, acting only on the high band. *Adaptive* takes the band from what the microphone really carries — a 16 kHz Bluetooth headset has nothing above 8 kHz — and stands aside where there is no sibilance band at all |
| Compressor | Threshold, ratio, soft knee, attack, release, peak or RMS detection |
| Makeup | Applied after everything that measures, so a preset's thresholds mean what they say |
| Limiter | 1 ms look-ahead, linked across the channels with a 20 ms hold, always running. It is the only stage that cannot be switched off: makeup gain is the one control here that can push a sample past full scale |

The order is not a preference — each position is argued, with its reason, at the top of
[`crates/crossfx-dsp/src/input/chain.rs`](crates/crossfx-dsp/src/input/chain.rs). Denoising goes
first because everything below it measures a level. The gate goes before the equalizer so that what
it measures is the microphone and not the preset's own presence lift. The de-esser goes before the
compressor, because a compressor in front would ride the sibilant and duck the word behind it. A
voice preset may still name another order, `chain = "podcast"`, `"broadcast"` or `"streaming"`, each
argued in [`crates/crossfx-dsp/src/input/processor.rs`](crates/crossfx-dsp/src/input/processor.rs).

**Echo cancellation** is PipeWire's own WebRTC canceller, loaded into CrossFX: the microphone and
what the speakers actually play go in, and the voice chain records from the echo-cancelled result,
so a call on speakers does not hear itself. It runs only while something records from
`CrossFX (Input)`, and if the WebRTC module is missing the microphone keeps working and the window
says so. On Windows the canceller is WebRTC's AEC3 inside CrossFX's own microphone lane, fed a
loopback of the device you hear ([Windows](#windows) has the details, and
[`docs/1.1.0-windows-aec.md`](docs/1.1.0-windows-aec.md) the design).

Added latency is the limiter's 1 ms, plus 20 ms for RNNoise and 10 ms for the de-reverb while they
run. All of it is published to PipeWire and kept current, so a recording application is never told a
figure that has since changed. The capture stream asks for 48 kHz whatever the microphone runs at —
RNNoise exists at 48 kHz and nowhere else — so a voice preset means one thing on every device.

**Settings > Microphone** holds what is not a preset: the noise-suppression level and the
denoiser's channels, each either *Preset* or one choice that every voice preset then runs at; the
de-esser mode and de-reverb, which can ask for more than a preset does but never less; echo
cancellation; the calibration; and the microphones' priority list, each with its own voice preset.
`--noise-suppression` sets the level from a script.

**Calibrate microphone…** on that page listens to the microphone before the chain touches it: three
seconds of the room, five of normal speech and two of loud speech, after a line asking
you to pause any music or video. From the floor, the level and the peaks it proposes a high-pass, a
gate, a compressor, makeup, a ceiling and a noise-suppression level, and *Apply* saves them as a
voice preset of the microphone's own, named after it. Every microphone is held open and timed from
its first sound that is not digital zeros: a headset is woken into its headset profile first. A
Bluetooth headset, known by its endpoint's bus on Windows and by its node's name on Linux, fails
after five seconds without sound. Any other may have a gate that sends zeros until somebody speaks:
it is measured after two and a half, less than the three the page asks the user to be quiet for, so
that their first words are not taken for the room.

The room is judged as it would stand under speech at −28 dBFS, a desk microphone at a normal level:
the floor is shifted by the distance of the measured speech from that level before the limits of
the noise-suppression level and of Laptop Mic apply, so a room gets the same answer at every input
gain. The de-esser's threshold, an absolute level before the makeup, moves with the voice by the
base preset's makeup less the makeup wanted before its limit, held to −60…0 dB; the high-pass is the
larger of the base preset's and the measured one, and the result page shows the number that *Apply*
writes. The gate is always on; `vad_gate`, with which the denoiser's voice probability holds it open,
is set whenever the noise suppression proposed, or the one pinned in Settings, is not *Off*. The
gate stands 8 dB over the room, or 12 dB under the speech if that is lower, and never nearer than
4 dB to the room as the gate hears it, behind the noise suppression: 3, 5 and 8 dB lower at *Mild*,
*Medium* and *Strong*, the least they were measured to take off a steady noise. With a level pinned
in Settings the weaker of the two counts, and the result page shows the pinned one.

A microphone whose device says it is a headset's starts from Headset. The array in a laptop, on
Windows an endpoint of that kind on the sound card's own bus, starts from Laptop Mic. Only where
neither is known do the crest of the speech and the room choose. The high-pass goes to 120 Hz when
more than a quarter of the silence's energy lies between 42 and 133 Hz, or more than 0.18 of it
where the Windows echo canceller stood in front: its high-pass (AEC3's) has taken most of 42 to
80 Hz out by then, so a room reads 0.09 there instead of 0.18, and a fan's 100 Hz hum 6 dB over it
0.27 instead of 0.33 (`crossfx_dsp::input::capture` has the reference cases for both).

Since 1.3.3 that corner also asks the voice, and only ever comes down for it.
`crossfx_dsp::input::pitch` compares the speech with itself every 25 ms and publishes the median
pitch, weighted by energy (`Meters::capture_pitch_hz`). The corner stays at or under 0.75 of that
pitch, in steps of 5 Hz, but not under the 80 Hz of a room without rumble. It is 80 Hz at once for
such a voice when it stands 20 dB or more over the rumble in the rumble's own band. A voice from 160
Hz up leaves the 120 Hz as they are, and so does speech without a pitch. Loud rumble can make a high
voice read as a hum's own pitch, or as a half or a third of itself; where the rumble lies less than
10 or 16 dB under the speech and the reading shows signs of either, the pitch is not believed. The
base preset's own corner still holds: Headset's 120 Hz are there against the proximity effect, not
the room.

Clipping is counted on the samples as the device delivered them, before the echo canceller and the
volume: those at full scale, and runs of five or more equal samples at the very top of the wave,
which is how a converter that ran out looks behind a volume under 100 %.

What no preset can put right has a sentence of its own, in one place over the buttons, and CrossFX
never writes a microphone's level to carry it out. *Sound was playing on the computer…* goes first,
since the other numbers may be that sound's: something over −50 dBFS for 0.7 s of the silence or of
the speech, in the output lane's meter or in what Windows' echo canceller hears, and neither on
headphones nor on a device that is muted or at 0 %. It stops nothing: *Apply* and *Retry* are both
there. The others are *The microphone is too quiet…* when the largest
makeup leaves speech 6 dB or more under the target, *Loud speech is distorted…* when the loud
phase clipped over its limit (this goes before it, since a microphone that clips is not to be turned
up), and, under *No speech was heard*, *If you did speak, raise the microphone's level…* when that
phase stood at −38 dBFS or lower, since in a loud room more level does not help. On Windows the
button *Open Windows settings* under it opens the microphone's own page, or the list of recording
devices before Windows 11. *Apply* selects and remembers the new preset only while the input lane
is on the measured microphone, or on one of the same name once the measured ID has left the list; a
lane that already runs a calibrated preset of that name reloads it, whatever its microphone, so that
it does not run numbers the file no longer has. Settings > Microphone shows the last calibration
for that microphone. For another it shows the name of that one's own calibrated preset, or *Not
calibrated yet* if it has none. The record keeps whether the capture was RAW (`capture_raw`) and the
microphone's level in Windows (`device_level_db`). Once the capture is the other way, or the level
more than 3 dB off, the line asks to calibrate again. A record without the keys is an older
version's: one from before 1.1.0 was made with Windows' processing.

### Voice presets

Thirteen ship, in TOML rather than `.fac`: a `.fac` is a byte-for-byte contract with the
original FxSound and has nowhere to put a gate threshold. A stage that is switched off has no table in the
file, so there is no way to ship a full set of numbers that nothing reads.

| Preset | For |
|---|---|
| Clean Voice | A desk microphone, tidied rather than styled — Discord, Teams, Zoom or in-game. The one to compare the others against |
| Flat | Protection and nothing else: the high-pass and the ceiling, no voicing at all |
| Headset | A boom microphone two to five centimetres from the mouth: proximity and plosives held down |
| Laptop Mic | A built-in microphone half a metre away, with a fan running — the repair preset |
| Broadcaster | The radio voice: chest, presence, and a compressor that rides phrases rather than syllables |
| Streaming | A live send to Twitch, YouTube or Kick: dense and bright, at the level a phone speaker needs |
| Podcast | Recorded speech on its way to an editor: gentle, warm, headroom left on purpose |
| Studio | Recording into a DAW: one gentle compressor and nothing else |
| Bright Voice | For a dull or chesty voice: presence and air lifted, the low end eased |
| Warm Voice | For a thin or distant-sounding microphone: chest added, presence eased back |
| Gaming Headset | A gaming headset's boom with a keyboard and fans behind it: denoised in linked stereo, gated on the voice, the adaptive de-esser, kept bright |
| Noisy Room | An open room with a fan or traffic in it: the denoiser at full strength, then a gate that only hears the voice |
| Mechanical Keyboard | A desk microphone beside a clicky keyboard: a fast peak gate between words, the denoiser at full strength |

The picker shows the voice set in front of a microphone and the `.fac` set in front of a speaker,
and never mixes them. Your choice is remembered **per direction**, so a preset picked for a
microphone does not follow you back to your speakers. Voice presets are edited, saved, renamed,
deleted, imported and exported like the `.fac` ones, and yours live in
`~/.local/share/crossfx/presets/Input/`. The reasoning behind every number in the shipped files is
in `docs/input-presets-decision.md`.

It is also remembered **per device**, in both directions: every output keeps the `.fac` preset and
every microphone the voice preset it was last used with, and brings it back whenever CrossFX moves
to it again — picked in the window or the tray, with `--output`, `--input`, `--next-output` or
`--next-input`, or chosen by the priority list when it is plugged in. A device used for the first
time leaves the preset alone. The rows of Settings > Audio's *Output Device Preference* and of
Settings > Microphone's *Input Device Preference* each have a combo that sets that device's preset
ahead of time; set on the device in use, it takes over at once. A renamed preset takes its devices
with it; a device whose preset was deleted shows *Select preset* and keeps whatever the lane is
running when it comes back.

While a microphone is selected the window says so rather than pretending: the five effect sliders
are drawn disabled with the reason underneath, and an equalizer band the device's sample rate cannot
carry is struck through instead of left looking live. Along the bottom of the panel the chain reads
out live — the denoiser's reduction, the noise floor, the voice probability, echo cancellation,
de-reverb, the gate, the compressor and the de-esser — and a stage with nothing to report reads
*off*, a dash, or *unavailable* with the reason, never a stale number. Turned over, the effect
column shows only what the voice chain has: the band count, the filter width, and the preset's
makeup gain in the master gain's place.

## Presets

`.fac` files are read and written in the original's format — a line-based text format, despite the
extension. Every preset that ships with the original FxSound round-trips byte-for-byte, so presets
copy in both directions between CrossFX and the original FxSound for Windows.

| | Path |
|---|---|
| Factory presets | `/usr/share/crossfx/presets/Factsoft/`, `BonusPresets/` |
| Voice presets | `/usr/share/crossfx/presets/Input/` |
| Your presets | `~/.local/share/crossfx/presets/`, voice presets under `Input/` |
| Unsaved edits | `~/.local/share/crossfx/presets/AutoSave/` |
| Settings | `~/.config/crossfx/settings.toml` |
| Applications and their presets | `~/.config/crossfx/apps.toml` |

The flip button at the top of the effect column turns it over to the equalizer's own controls, as in
the original since 1.2.12: the band count, the master gain, the volume leveling, the filter width,
the balance and Restore Defaults. Each slider has the original's range and step, except that the
master gain and the balance step by 1 dB where the original steps by 2, so every value
`--master_gain` and `--balance` take can be set from the window too. The volume leveling reads its 0
to 4 amount without the "dB" the original puts after it. A right-click or a
double-click puts any slider back to its default, the effects included (which it switches off), and
every slider's tooltip says so; the second press of a double-click moves nothing itself. A press
on a slider's thumb moves nothing until the pointer does, where the original jumps to the pointer
and can move the gain or the balance by a step, and one wheel notch is one step. Every title-bar
button and the flip button say on hover what they do, and *Hide help tips* hides that too.

With the power off the sliders are grey but still show their values, and a preset can still be
picked, from the window, the menu or the tray, as from the command line; switching back on plays it.

An effect slider has the original's eleven positions, but a preset stores 128 values: one between two
positions is shown with its decimal (General's Surround reads 1.6), a press on the thumb does not
move it, a plain arrow key or wheel notch takes it to the next position that way (Surround 1.6 to 2
or 1), and **Shift** with the arrow keys, the wheel or a drag steps one stored value at a time, so
loading a preset and saving it changes nothing. Ambience's positions 1 to 10 run over the values it
can be heard at; in the original positions 1 to 3 were all but silent.

The equalizer's curve goes through every band's point, and the real filters give it its shape
between them, so a narrower filter width draws narrower peaks; the original joins the points with
straight lines. In the sound, bands boosted side by side add up, and a band's tooltip says what is
heard there together with its neighbours. The first and last band's wheels on five and ten bands
turn both ways, reaching half a band past the ladder (on ten bands 46 Hz and 20 kHz); a preset
exported for the original has such a band put back at 62.5 Hz or 16 kHz, where its wheels stop,
unless, at «Like the original FxSound LLC» = Interface and sound, "Keep the end bands where they
are" is ticked in the Export window (`--export-unshifted`). **Ctrl+Alt**+drag on a band solos it, as
Alt+drag does in the original: every other band sinks to −10 dB while you listen and comes back when
you let go, or when a preset, the band count or the lane changes under it, and the preset is not
marked as changed. The solo is offered while the equalizer plays, not while it is switched off. A
press on a band's knob moves nothing until the pointer does, as on the sliders, and a band held when
a preset, the band count or the lane arrives from elsewhere stays where the new curve puts it until
you let go.

A preset lands on your band count, as in the original since 1.2.11: pick a ten-band preset while on
31 bands and its curve is fitted onto the 31, and changing the band count carries the curve over
instead of flattening it. Both go by frequency, so a boost stays where it was. The band count is
your setting, not an edit to the preset. Restore Defaults puts back the neutral levels and keeps the
band count and the curve. The twenty-band equalizer's bands sit every half octave; a twenty-band
preset of the original is moved onto them band for band, and exported back on the original's
ladder.
Export writes a preset as last saved, never its unsaved edits.

Unsaved edits are kept in `AutoSave/` a minute after the first one and whenever you switch presets
or quit, so a crash loses at most a minute. **Delete Preset** asks first and moves the file to the
desktop's trash, where a file manager can restore it, and its unsaved edits with it: restore both
and the preset is back with its `*`. **Save New Preset** also copies a preset with no unsaved
changes, and **Export Presets** and **Import Presets** work with unsaved changes; at «Like the
original FxSound LLC» = Interface, as in the original, the first waits for changes and the other two
for none. A new preset's name is cut to the 126 bytes the original FxSound for Windows reads a name
in (63 Cyrillic letters), and a line break or a tab in it becomes a space. Saving over one of your
presets writes the file it was listed from, whatever that file is called, such as a preset file you
copied in by hand. Unsaved edits of a preset whose name is another file's 8.3 short name (the
file system gives `Rock Collection.fac` the alias `ROCKCO~1.fac`, and a preset named `ROCKCO~1`
would be that file) go to `AutoSave/Short names/`, which 1.1.0 ignores, so that the alias cannot
take them; on Linux a FAT stick's aliases are found from the directory's listing. **Export Presets**
asks about overwriting only where the folder really has that file.
**Reset presets** in Settings asks first, then discards every unsaved change and keeps your saved
presets. `max_user_presets` in the settings file allows 10 to 1000 presets.

The settings file keeps the original's key names so it can be diffed against the original's
`FxSound.settings`. Settings and presets are written durably — temporary file, fsync, rename — so an
interrupted save cannot truncate what was there. A settings file that does not load (a typo, a
comment saved in a legacy encoding, permissions) is moved aside to `settings.toml.bad`, or
`settings.toml.2.bad` and so on, never over an earlier one, before the defaults are saved. Keys this
version does not know, such as those a later version wrote, are kept and written back as they
were, at the top of the file and inside a device's entry or the calibration record. A settings
file or preset that is a symbolic link, as GNU Stow or chezmoi leave them, stays one: the file it
points to is the one replaced. A link to a read-only file, or to one in a directory you may not
write, is never saved through, so every save of that file fails. home-manager's default links into
the Nix store are such links; link the file with `mkOutOfStoreSymlink` to let CrossFX save it.

## A preset per application

Every application that plays or records through CrossFX is remembered, and each can have a preset of
its own on either lane: a game on *Gaming*, a browser on *Volume Boost*, a voice chat's microphone
on *Headset*, all at the same time. One chain cannot run two presets at once, so CrossFX gives such
an application a pair of nodes of its own on the same device, `CrossFX (Output) · Gaming` for one,
running its preset, and moves the application's stream onto it the way a volume mixer moves a stream
— through the stream's target in PipeWire's `default` metadata, which WirePlumber honours. The rest
of the session keeps the lane's preset. Up to four presets of one lane run this way at a time; an
application past that stays on the lane's preset, and the window says so.

**Settings > Applications** lists every application CrossFX has seen, the ones running now first,
each with a preset combo for what it plays, what it records, or both; *CrossFX's preset* has it
follow the lane again, and the ✕ forgets it. The Pro view's preset combo says on hover which
applications are running on presets of their own. From a script:

```bash
crossfx --app-preset='bf6.exe=Gaming' --app-preset='firefox=Volume Boost' \
    --app-input-preset='com.discordapp.Discord=Headset'
crossfx --app-preset='firefox=default'     # back to the lane's preset
crossfx --list-apps
```

An application is named by its Flatpak id, its program or the name it gives itself, and one CrossFX
has never seen gets its preset the first time it plays. D-Bus has the same as `SetAppPreset` and
`ListApps`, and `--watch` reports every move as `app_routed`. The choices live in
`~/.config/crossfx/apps.toml`, which keeps the 500 applications heard most recently, forgetting
those that only follow the lanes first.

With the power off none of them is moved: every application plays and records through the system's
default devices, and power on takes them back onto their presets. A stream you move by hand onto
one of these nodes is moved back to where its application's preset puts it — give it a preset
instead — while a stream moved anywhere else, or a recorder pointed at such a node's monitor, stays
where you put it.

### Preset by application on Windows (1.2)

Windows has no per-stream routes (its endpoint is the lane's or the default), so 1.2 brings design
S: **one output preset at a time** follows the application in charge and applies to everything
CrossFX processes. `Platform::app_presets` is true on Windows, `app_presets_at_once` false and
`app_input_presets` false: the microphone has no rules there, and an input rule already in
`apps.toml` is kept and never used. The feature's name on Windows is **Preset by application**
(W0): the heading in the Applications tab, the sound mode selector's caption and the CHANGELOG.

**The chooser (`crossfx-core/src/app_choice.rs`) is pure.** Facts observed at the 200 ms tick and
on session events, and a logical clock in milliseconds, go in; `Option<AppKey>` comes out.
`ChoiceInput.rules` carries every output rule the app sent in store order as `ChoiceRule { app,
has_preset }`: `AppKey::best_match` picks the winning rule as in the store, and the application is
eligible only when that winner has a preset, so a more specific Follow rule masks a general rule
with a preset. A change of the list or of a flag releases or admits an application at once with no
flapping count. An application is **sounding** while active and heard within `SOUNDING_MS` (2 s);
one observation may count toward **established** (`ESTABLISH_MS`, 5 s) only once per 200 ms slot
(`HEARD_SLOT_MS`), up to 25 slots, so an event storm cannot establish it early or cut its hearing
short. Alone, an application with a rule takes over when its stream starts or it is heard; while
something else sounds, only the application whose window has been in front for 3 s without a break
and that is sounding itself may take over (a background application never does). Giving way:
established applications hold through 30 s gaps and give way 30 s after the last heard tick; a
stopped stream or gone process gives way in 0.5 s when something else sounds or 10 s in quiet; a
ping not established and not sounding gives way at once or after 10 s quiet. Two releases caused
by other sound within 60 s block the application for 60 s. While the lane waits (asleep,
`RETURN_WAIT`, a vanished device, reconnecting) the choice is frozen; when the lane ends for good
(power off, detached, stepping aside, no virtual device) it is nobody. The 3 s / 5 s / release
thresholds are initial values: the live checks of design §11 on a real PC are still pending.

**The Windows engine (`wasapi/apps.rs`, `wasapi/com.rs`, `wasapi/app_names.rs`).** The control
thread watches the sessions of the output lane's virtual playback endpoint (the cable or FxSound
device) on session events and the tick, and lists them read-only: active and inactive sessions are
enumerated for the chooser's release timing and events, while `AppStreams` (direction `Output`,
`route: None`) reports only active sessions as playing. CrossFX's own session, the system sounds'
session, PID 0 and processes of another Windows session are left out. Every session opens the
watch, and levels are read only while at least one rule has a preset: peak × master volume ×
loudest channel volume (muted counts as 0), heard above −60 dBFS (`HEARD_FLOOR`); without a
readable meter an active session counts as heard, logged once. The source test in the crate
asserts that no session volume or mute setter appears. The names worker `crossfx-app-names` reads
an executable's `FileDescription` off the control thread, cached by path; until it answers the key
uses the program's name without `.exe` (`program_display_name`). The window in front is
`GetForegroundWindow`'s PID (for `ApplicationFrameHost.exe` the hosted child window's PID),
matched by program name, so a browser's audio process matches its window; CrossFX's own, the shell
and unreadable windows leave the previous answer in place. A listing failure holds the last choice
for 3 s, then means nobody. The lane is enabled only while the output lane processes with a
virtual device and is not power-off, detached, yielded to the original FxSound, another user's
console or APO; it is frozen while asleep, for `RETURN_WAIT`, a vanished device, held or
reconnecting. In the APO mode (1.3.0) the watched device is the one the effect is engaged on, and
"nobody" when the lane, the power or the console says so or the APO is suspended; a short
disengagement holds the choice for 3 s, and while the effect's heartbeat is not fresh and
processing no rule comes into force. Other CrossFX processes are not counted as applications.
`SetAppRoutes` keeps every output-lane entry in store order with whether its preset
is non-empty and ignores a resend whose rules did not change (parameter changes); `AudioToUi::
AppInForce` is sent when the choice changes, and `AppStreams` when the active set changes.
`--self-test` adds `session_meters`, a read-only check on a thread of its own in the multithreaded
apartment that the default output endpoint's sessions can be listed.

**The controller (`crossfx-app/src/app/per_app.rs`, `app.rs`).** The app resolves the store into
routes as on Linux (the entries naming a loadable output preset plus the Follow rules that could
outrank one; `UiToAudio::SetAppRoutes`, `[]` with the power off). On Windows it keeps
`rule_wanted` (the engine's last word), `rule_in_force`, `rule_override` and `last_auto_switch`.
The preselected switch loads the rule's preset (or the override's, or the user's own when nobody
is wanted) through a non-publishing lane load; the user's `output_preset` on disk and
`device_configs` are never written by a rule, an automatic switch or a hand pick. Automatic
switches wait while a control is held, a band solo is on, a preset menu, save, rename or delete
dialog is open and for 2 s after, and after an edit while the window stays in front plus 2 s,
ending after 60 s without any input to the window. Explicit rule changes and Forget
(`set_app_preset`, `set_named_app_preset`, `forget_app`) take an explicit path that bypasses those
waits, ends an override, uses the ordinary 20 ms path rather than the 1 s glide, and still
refreshes the window, tray and status when stashing unsaved edits fails (the heard preset stays as
it is). A switch while the output lane is sounding takes 1 s in 20 parameter steps: effects move
straight; the equalizer moves straight when its layout is unchanged, or goes flat in the first
half, changes layout at the midpoint and rises in the second; `ResetFilterState` is sent on a
layout change, and the window shows the target preset at once. An edit, a pick, a switch to the
microphone (`sync_params_from_state`), an explicit rule change or a failed load ends the glide at
its target; the glide works whichever lane the window edits — while the microphone is shown the
output controls are swapped in quietly and the microphone's controls and snapshot stay untouched.
A failed stash keeps the old glide intact (the old glide lands at its target); a failed load
finishes the old glide at its target, ends the rule to the user's own preset and shows the
"Could not load %s" notice once.
Detaching the output lane or switching the power off ends the rule and override at once without a
glide and brings the user's own preset back; a stale `AppInForce(Some)` from before the detach is
ignored. A hand pick while a rule is in force plays as an override until the application gives way
or another takes over; notice W4 names the application and pointing to Settings > Applications,
picking the rule's own preset again ends it, Save as new plays as an override, Rename follows the
rules and the override, Delete of the override resumes the rule's preset at once on the explicit
path (no waits, no glide, not recorded as an automatic switch) and Delete of the rule's preset
ends its rules and brings the own preset back, Reset reloads the heard preset, and a device's
preset set in Output Device Preference becomes the own one silently while the rule stays in
force. Overwrite and Undo carry the lane and preset name they were offered for in the window,
menus and tray; `--undo_preset` and `--overwrite_preset` have no name to carry, are refused for
3 s after an automatic switch with notice W6 naming the new preset, and their reply always names
the preset acted on. A failed stash or failed load latches the rule switch until the edits are
gone or an explicit successful operation or autosave clears it. Keys are compared by application
identity (`same_app`), so a name that changes from a provisional program name to the executable's
`FileDescription` keeps the override, the rule, the
deadline and the override's name metadata; on adoption the rule's key is renamed (or a provisional
rule with no choice is dropped rather than shadowing a general name-only rule, which is never
narrowed) and the store is saved and routes resolved at once. A stream replacement sends the full
list; an application's streams share one `apps.toml` entry (500 applications, same Linux format)
and no new `settings.toml` key is added.

**Interface, status and command line.** Settings > Applications on Windows adds the heading
**Preset by application** (W0) and the two lines W1 ("On Windows one preset works at a time: while
an application with its own preset is in charge, that preset applies to everything CrossFX
processes.") and W2 ("While something else is playing, only the application whose window is in
front can switch the preset.") above the list, one output preset combo per application and no
input combo, with the dot filled for the application in force and W5 for an empty list. The Pro
and Lite preset box shows `Gaming · Battlefield 6` while a rule is in force (tooltip W3) and the
plain picked preset's name with an override; the application suffix ` · Application` is drawn and
elided separately from the preset label so the kept `*` marker is never lost, including beside the
Undo button and at the parity levels that keep it. The tray tick stays on the preset heard and its
tooltip adds `preset · application`. All strings W0–W8 and the APO Details sentence are in the 29
translation tables. `--app-preset APP=PRESET` and `--list-apps` work as on Linux (by program base
name or name in any case; an unseen name waits up to 3 s at a cold start); `--app-input-preset` is
refused on Windows with "presets for applications that record are not available on Windows" and
its long help says so. `--preset` while a rule is in force plays the pick and prints W4. `--status
--json` keeps the top-level `preset` the plain preset name with optional `*` (no application
suffix; `state.preset_label_plain`), keeps `output.preset` the preset heard, and adds
`output.app_rule`: `null`, or `{ app, binary, preset, own_preset }` where `preset` is the rule's
own preset even during a hand pick and `own_preset` is the user's own (falling back to the
device's remembered or the first output preset when the setting is empty or stale); the text
form adds `app rule: Gaming, for Battlefield 6 (own preset: Music)`. On Windows `AppStream.route` stays
`null`; `apps[].routed.output` (and `--list-apps`) is computed from the rule in force and names
its preset while it is in force, even during a hand pick, matching `app_routed`; `--watch` keeps
its `preset` and `app_routed` events, the latter meaning that application's preset is in force.
Programs sharing one executable (`javaw.exe`, a browser's web apps) are one application;
applications with their own executable are separate. Game and player cannot have different presets
at the same time, and a background application never takes over while something else sounds. The
live checks of design §11 (meters, two players, notification
over music, volumes before and after a kill, echo-cancelled microphone during switches, owner's
listening for clicks) have not been run on a real PC yet.

## Appearance: themes, visualizer styles and festive effects (1.2)

`crates/crossfx-core/src/customization.rs` holds the global theme presets (`ThemePreset`) and
visualizer styles (`VisualizerStyle`); the settings fields are `theme_preset`,
`visualizer_style`, `snow_animation`, `garland_animation` and `rainbow_wordmark`. They deserialize leniently per key: an unknown or mistyped value resets only that
key to its default, never the settings file, and default values are omitted when the file is
written. The theme cards are in Settings > Appearance (`crates/crossfx-ui/src/dialogs/settings.rs`,
`appearance_pane`), and the palette is built by `crossfx-ui/src/theme.rs`. Nine themes ship:
Default (the original dark/light pair), Nord, Gruvbox, Dracula, Tokyo Night, Rosé Pine, Kanagawa,
Everforest and Christmas. The seven external schemes are adapted from community colour schemes
(their names, authors, licences and copyright lines are in `THIRD-PARTY-NOTICES.txt`, appended by
`tests/third_party_notices.rs`, and credited in README): Nord by Sven Greb (MIT), Gruvbox by Pavel
Pertsev (MIT), Dracula by Zeno Rocha and the Dracula Theme contributors (MIT), Tokyo Night by
Folke Lemaitre (Apache-2.0), Rosé Pine by Rosé Pine (MIT), Kanagawa by Tommaso Laurenzi (MIT) and
Everforest by sainnhe (MIT); only colour values are adapted, no upstream code is included. Default
and Christmas are CrossFX's own. External presets are dark-only, so `theme` in status stays `dark`
even when the stored dark/light mode is light; the Light/Dark menu and tray items are hidden while
an external preset is active. `--status --json` reports the effective `theme` and, additive under
schema 1, `theme_preset` (`default`, `nord`, `gruvbox`, `dracula`, `tokyo-night`, `rose-pine`,
`kanagawa`, `everforest`, `christmas`), both giving way to `default` at «Like the original FxSound
LLC» = Interface and above; the stored choice stays in `settings.toml`.

Six visualizer styles ship for the Pro view's spectrum strip: Classic (the original 100-bar
mirrored ripple, default), Wave, Spectrum bars, Mirror pulse, LED matrix and Aurora, keyed
`classic`, `wave`, `bars`, `pulse`, `dots` and `aurora`. `visualizer_intensity` (1.3.1, 50 to 400
percent, written only when not 100) is applied in `widgets/visualizer.rs`, `intensify`, to the band
levels as they are drawn: a curve that lifts quiet bands and keeps full scale at full scale. The
analysis and the sound know nothing of it, and at Interface and above it is 100. Snowfall (`snow_animation`), the
fairy-light garland (`garland_animation`) and the rainbow wordmark (`rainbow_wordmark`) are
independent switches; when the snow or garland switch is absent (`None`) it follows the Christmas
theme (on there, off otherwise), while an explicit choice overrides it. The Christmas note in the
pane says so. `reduced_motion` ("Less motion" of 1.2 and 1.3.0) held all of these off over their
own switches; since 1.3.1 it is only read, and `Settings::sanitise` moves it into them once. Snow and garland animate only while sound is
active or in its fade tail and request no frames in silence; their phases stay continuous across
audio changes and the hour boundary.
**Animate without sound too** (`animate_without_sound`, 1.3.0, written only when on) lifts that
rule: the decorations then move in silence and with the power off, lit as with sound. Both views
ask for their frames in one place (`widgets::festive::request_frame`), 33 ms apart, and for none
while the window is out of sight: minimised, in the tray, behind the lock
screen (Windows' session change, logind's `LockedHint`) or on another virtual desktop on Windows.
Their clocks go by the time between frames, so a pointer moving over the window does not speed
them up. On Windows CrossFX draws the window's frame and shadow itself, in place of the ones
Windows would draw (`win/frame.rs`): the surface is larger than the window by a transparent band
(`widgets::window_frame::gutter`), handed to egui as `safe_area_insets` in `Shell::reserve_gutter`,
and everything is placed from `visible_window`, never from the surface's corner. Linux has no
band. At «Like the original FxSound LLC» = Interface and Interface
and sound the Appearance pane is one line saying so, and it is hidden
at Everything. None of this changes how presets sound.

## Speed modes in the browser

The speed modes play tracks in web players slower or faster, as the "slowed" and "sped up"
versions of songs are made: **Normal**, **Slowed** (0.85×), **Speed** (1.25×) and **Slowed +
Reverb** (0.85× with a reverb), the pitch moving with the speed unless **Keep the original pitch**
is on. A live output stream cannot be
slowed down, so the tempo changes where the track is played, in the browser's own player, through a
small script CrossFX gives the browser. The reverb is added in the tab itself where the browser
allows it, and by CrossFX otherwise.

- **Choosing a mode:** the four buttons in the Pro window's title bar (a second click or a right
  click on a mode opens its speeds and, where it has the reverb, the reverb's strength and type;
  Normal's opens only while the reverb is added to it), *Speed mode* in the Lite view's menu, and the tray menu on both
  systems, each with the mode's quick values. **Settings > Browser** sets each mode's speed (Slowed
  0.50×–0.95×, Speed 1.05×–1.50×), the reverb type and its seven controls (below),
  and *Remember the speed mode after a restart*, off by default; while it is on, the tray
  icon carries a small arrow whenever the mode is not Normal. With the power off, players play at
  normal speed.
- **Reverb types and seven sliders (1.2).** `crates/crossfx-core/src/reverb.rs` defines
  `ReverbAlgorithm` with five acoustic types and their keys and defaults: **Room**
  (`room`, RT60 0.7 s, pre-delay 8 ms, damping 7.5 kHz, high-pass 200 Hz, low-pass 14 kHz, width
  0.9), **Hall** (`hall`, the default: 2.64 s, 25 ms, 9.1976 kHz, 180 Hz, 20 kHz, width 1.0),
  **Plate** (`plate`: 1.8 s, 5 ms, 11.5 kHz, 250 Hz, 16 kHz, 1.15), **Ambient** (`ambient`:
  3.2 s, 45 ms, 6 kHz, 140 Hz, 11 kHz, 1.35) and **Cathedral** (`cathedral`: 4.5 s, 65 ms,
  5.2 kHz, 120 Hz, 10.5 kHz, 1.25). `ReverbConfig` (`speed_reverb_config` in `settings.toml`,
  lenient TOML: an unknown algorithm falls back to Hall but keeps valid fields, a bad field falls
  back to that type's default alone, non-finite values never reset the file) holds the type and six
  acoustic fields with their ranges: `rt60_s` 0.2–6.0 s, `pre_delay_ms` 0–200 ms, `damping_hz`
  1–16 kHz, `hp_hz` 20–1000 Hz, `lp_hz` 2–20 kHz (bypassed at or above 19.5 kHz) and
  `stereo_width` 0–2 (0 mono, 1 natural, 2 wide); the seventh slider is the existing strength
  (`speed_reverb_strength`, 10–100 %). **Reset reverb defaults** puts the type's defaults back.
  The default Hall resolves through the calibrated mapping of 1.1, whose strength also moves the
  tail's length (`ModeReverb::Hall`); any other choice is a resolved `ModeReverb::Custom` snapshot.
  At 50 % the two are the same sound (`tests/hall.rs`). Switching
  type and slider changes glide without a click (`hall.rs`), and every type, including the former
  Hall, has its tail gone within 0.4 s when the mode or reverb is turned off (0.3 s fade plus the
  ramp, `STOPPED_SECONDS`; before 1.2 the calibrated Hall rang for about 4 s). Presets and their
  sound are unchanged. The local server's `/v1/state` reverb object carries the resolved type and
  all seven values (`algorithm`, `strength`, `pre_ms`, `hp_hz`, `lp_hz`, `damp_hz`, `rt60_s`,
  `wet_db`, `stereo_width`) and browser script revision 8 follows them in the tab, with
  cost-based impulse rebuild throttling and the 0.4 s tail. The APO blob's v1.1 extension carries
  the same resolved payload for a Custom type while keeping v1.0 readers and minimal minor encoding
  compatible; a custom type is applied only with a fresh Processing heartbeat and applied minor 1
  (the shipping DLL understands it), otherwise status `speed_mode.reverb` is `unavailable` with
  reason `apo_cannot_apply_reverb` and the page's own reverb plays meanwhile. The default Hall and
  Off stay on the frozen v1.0 blob.
- **All five types (1.3.0)** run `Hall::tick`: the tank with a second pair of modulators on its
  other two all-passes (0.55 and 0.75 Hz), a tap of the diffused input that starts the sound when
  the pre-delay ends, three or four output all-passes per side, and, for Room, nine early
  reflections per side read from the pre-delay ring (`ROOM_REFLECTIONS`, shared with the script; a
  test compares the two tables). The Hall reads its modulated second all-passes through four points
  instead of two, which costs its highs nothing (`Geometry::ap_cubic`). The low-pass of the four
  others is prewarped (`wet_low_pass`), so its −3 dB point is the slider's at every rate; the Hall
  keeps `calc_butterworth_lowpass`, since a saved setting would sound brighter otherwise.
  `tests/hall_exact.rs` holds both Halls, the calibrated one and the one with its sliders moved, to
  what 1.3.0 was made to play: bit for bit on Windows x86-64, by a projection of the output
  elsewhere.
- **Before a script has connected,** while `script_seen` in `browser.toml` is 0 and no script polls,
  Slowed, Speed and Slowed + Reverb are greyed in the title bar, the Lite view's menu and both
  trays. A click on one in the window or the Lite menu does not choose it: the window says at once,
  every time, that the browser script is to be installed, with the way to its button on a line of
  its own, "Menu (the three lines next to the CrossFX name) > Settings > Browser > Install the
  browser script…", each step called what the window calls it, and the button for it (with every
  port busy, the line that says so instead, with no way); the notice stays up for twelve seconds.
  The grey button's tip says the same and is drawn also with the help tips hidden and in the "Like
  the original FxSound LLC" looks that draw the selector, where no other tip is, since a grey button
  with no word on it is a dead end (`crossfx_ui::speed::install_path_in`, the way built from the
  keys `Menu`, `Settings`, `Browser` and the button's own label). The Lite view's menu has *Install
  the browser script…* as its first row under *Speed mode*; the trays disable the items and add it
  too. From the first connection on they are ordinary, with no restart. Once the script has been
  asked for, CrossFX listens for it in this run and, `browser.toml` being there, in later ones.
  `--speed-mode`, D-Bus and a mode remembered from the last run still choose a mode, which is then
  shown as chosen.
- **When the script no longer answers.** The script asks only on a page with a player: twice a
  second while it plays, every five seconds while it is paused. While none asks, and one was seen
  before or a rate mode is in effect, the engine looks once a second whether a known browser
  (`crossfx_core::browsers`; Tor Browser is left out) can be heard through CrossFX: on Windows a
  session on the captured virtual device whose own meter is above -60 dBFS, on Linux a stream that
  runs. A browser that records from a microphone is in a call and does not count. Fifteen seconds of
  such sound within thirty, with no question meanwhile, make `browser.script_silent` true: the modes
  are greyed as above, and a click says to reload the page (F5), to restart the browser or to
  install the script again (the tip has the way to the install button under that sentence; the
  notice has no room for it and keeps its button). With a rate mode in effect the same is said once
  after five seconds, and not again until a mode is chosen again: in the window for twelve seconds,
  and on the desktop too unless the window has the focus. The first question of any script ends it
  and takes the notice down. The sites the script leaves alone (web messengers, game portals) and
  web players on Web Audio cannot be told from a script that is gone: there the modes turn grey,
  and the notice may come once, although the script works; the next page with a player it handles
  makes them ordinary. Nothing is judged in the server's first twenty seconds, when a script may
  still be looking for it. Only who plays, how loud, and who records is read; nothing of it is kept
  or logged (`crates/crossfx-app/src/app/speed/watch.rs`, `crates/crossfx-audio/src/wasapi/browsers.rs`).
- **What it needs:** Requires Tampermonkey, Violentmonkey or ScriptCat (one manager per browser
  profile). In Chrome, Edge, Brave and the other Chromium browsers the manager also needs its "Allow
  User Scripts" switch turned on once (Opera: Developer mode as well). In Firefox, ScriptCat needs
  its user scripts permission allowed once, in about:addons > ScriptCat > Permissions.
- **Installing:** Settings > Browser > *Install the browser script…* opens a CrossFX page in your
  default browser, and the manager asks you once to press *Install*. *Copy link* gives the same page
  for another browser. Then reload the tabs with players (F5); if the speed does not change, close
  the browser completely and open it again. From the moment a manager has fetched the script until
  one answers, the page, the window and Settings > Browser say so. The script never updates itself:
  when a CrossFX update brings a new one, Settings > Browser offers *Update the browser script…*,
  which is the same single press.
- **Browsers:** checked in December 2026 in Brave, Microsoft Edge and Firefox Nightly on Windows 11,
  with all three managers. Chrome, Firefox's other versions, Opera, Vivaldi, Yandex Browser and the
  other Chromium and Gecko browsers should work. CrossFX's CI (`browser-e2e` in `ci.yml`) checks the
  script's own behaviour in the two engines Playwright ships, a Chromium build and a Firefox build,
  headless: rates on attached, never-attached and shadow-root elements, a cross-origin frame, the
  in-page reverb's routing and level. It runs neither a script manager nor a particular browser
  product.
- **Not covered:** calls and web messengers (Telegram, WhatsApp, Discord, Slack, Meet, Zoom, Teams:
  the script skips them), the game portals itch.io, Poki and CrazyGames, native players, live
  streams, and web players and games that play through Web Audio. A game on any other site that
  plays through an ordinary audio or video element ten seconds or longer is slowed like any
  player. To keep a site at normal speed, add a rule for it in Settings > Browser > Sites.
- **Turning it off:** untick Settings > Browser > *Show the speed modes*. The modes leave the
  window, the menu and the tray, players play at normal speed, and CrossFX closes its local port.
- **Removing:** delete "CrossFX speed modes" in the manager (a manager in another language shows
  the name translated, such as «Режимы скорости CrossFX»). Uninstalling CrossFX does not remove
  it: without CrossFX the script leaves every player at normal speed, and after 14 days without an
  answer it sleeps, asking once per page load with media (on Spotify, SoundCloud and Apple Music
  once per page load). The script's key, `browser.toml` in
  `%LOCALAPPDATA%\CrossFX` or `~/.local/share/crossfx`, stays behind on purpose, like the
  settings.

**Privacy.** With speed modes in use CrossFX listens on 127.0.0.1 (port 27463, 21463, 23463 or
25463) for its browser script; nothing is reachable from the network and nothing leaves the
computer. In Tampermonkey, Violentmonkey and ScriptCat the script never updates itself from that
port. The script sends CrossFX only anonymous counts and flags (how many players play, whether a
reverb is needed, which manager and browser engine, the script's version, a random id for each frame
it runs in) and, only while there is a rule for some site, keyed fingerprints of the frame's site
name; never an address, a title or a page. Web pages can tell that the script is installed
and which mode is on: they can read the playback rate of their own media, and on Spotify,
SoundCloud and Apple Music the script's hooks are visible. A web page may also be able to tell
that the port is open. While the script sleeps, or on a page without media, a page cannot detect
it: the only listener it keeps answers an event name that is secret to each install.

**Unsupported managers.** Greasemonkey is not supported: it always updates a script from the
address it was installed from, which for this script is a plain-HTTP address on 127.0.0.1 that any
program may hold once CrossFX is closed or uninstalled. If you installed the script in
Greasemonkey, remove it there and use Tampermonkey, Violentmonkey or ScriptCat. Other managers are
not checked and may do the same; CrossFX's page warns when it sees one.

**Other accounts on this PC.** CrossFX talks to the browser script only on `127.0.0.1`, and only
with programs of your own user account. On Linux and on Windows it drops every connection that
comes from another account of the PC before reading it. A program of another user therefore cannot
change the playback speed or the reverb in your browser, even if it once held one of CrossFX's
ports and learned the script's key.

**What remains.** A program of your own account counts as yours: a Flatpak or Snap app with
network access, or a WSL or Docker service forwarded to localhost. If such a program holds one of
CrossFX's four ports while your browser script is looking for CrossFX, it learns the script's key,
and can then set the playback speed, the reverb and the script's site lists in your browser, and
send CrossFX false reports (for example keeping the reverb on). It cannot install or change code,
read your pages or data, or reach anything else.

**Windows: programs run as administrator.** On Windows, CrossFX answers a connection only when it
can confirm that the program that opened it runs as your user. It may not be able to confirm this
for a program with higher rights than its own — for example Firefox started "as administrator"
while CrossFX is not — or for a security product that intercepts local connections. (Brave and
Edge, checked on Windows 11, keep their connections in a helper process that CrossFX can still
check even when the browser runs as administrator; other Chromium-based browsers, as a rule, do the
same.) Such a browser gets no answer and plays at normal speed; start the browser and CrossFX the
same way, both normally or both as administrator. These refusals are counted in
`crossfx --status --json` as `speed_mode.browser.unidentified_clients`, and CrossFX's log names the
reason once.

**The reverb's reach.** Where a tab cannot add the reverb itself, CrossFX's reverb is on everything
the speakers' lane plays while such a slowed track is heard. On Windows there are no
per-application routes (Preset by application changes the one output preset instead), so the
reverb is on the whole output lane while a slowed track needs it; if the browser is set to play to
an output device that CrossFX does not process, a tab may get no reverb while another player in
the browser has CrossFX's reverb on.

**The reverb's end.** The reverb ends with the sound that fed it. In the tab, script revision 7
fades the convolver away in 0.4 s on a pause, the end, a mute or leaving the reverb and in 60 ms
on a seek or a new source, and the next sound gets a new, empty one with the same impulse; a quiet
passage, a stall, a new strength or another mode ends nothing. CrossFX's own reverb (the Hall or a
custom type) is told by `DspEvent::ReverbTail` when a frame reports that nothing plays any more,
when the script's counter `z` of such ends moves or when the frames fall silent: it fades the wet
away so the tail is gone within 0.4 s after a stop (0.3 s fade) and 60 ms after a move, and
empties its tank, and a lane that stood still for 250 ms drops the tail it stopped in. A silence
of that length inside a playing track, which the lane ran on through, keeps its tail: the sound
after it fades in alone, on the chain's input, over the same 30 ms a new stream's does, and
nothing the reverb still rings is cut (on PipeWire; Windows does not take this path). [The speed
modes notes](docs/1.1.0-speed-modes.md) have the details.

**When the script does not connect.** Settings > Browser says what CrossFX sees: connected (with
the script's revision), no player playing, not connected yet, silent for some days, or all ports
busy, and below it the checks that usually explain it — the "Allow User Scripts" switch, the
manager's site access ("On all sites"), the script turned on, not a private window, the tabs
reloaded. *Check* opens a page that tests the script in that browser. `crossfx --status --json`
has the details under `speed_mode.browser`:

- `listening` is the address while CrossFX listens; `error` says why it does not: `ports_busy`
  (other programs hold all four ports), `secrets_unreadable` (`browser.toml` could not be read,
  for example while another program holds it) or `start_failed` (see the log);
  `preferred_port_taken` is true while the port the script tries first is held by another program
  (the window says which port CrossFX took instead);
- `frames` and `playing` count the tabs and frames that poll (a closed one for up to 90 s more) and
  the players at the mode's speed;
  `script` and `oldest_script` the revisions served and polling; `script_silent` is true while a
  browser plays and the script, seen before, does not answer;
- `duplicates` above 0: the script is installed in two managers of one profile, keep it in one;
  `unsupported_handlers` or `stale_install_fetches` above 0: a manager CrossFX does not support
  (such as Greasemonkey) has the script, remove it there; `late` counts the frames where the
  manager started the script after the page's own scripts, which is usual and needs nothing done;
- `other_users` counts connections from other accounts of the PC, dropped; on Windows
  `unidentified_clients` counts connections whose program could not be confirmed as yours (above).

### Speeds, rules and page tools (1.3.0)

All of these need browser script revision 8; Settings > Browser offers the update.

- **Range.** With **Wider speed range (0.25×–4×)** the slowed modes go down to 0.25× and Speed up
  to 4×; an older script is answered with 0.5 to 2. A player that cannot keep up goes back to its
  own speed. **Also add the reverb in** Normal or Speed gives those modes Slowed + Reverb's reverb.
- **Site rules** (`[[speed_site_rules]]`, `crossfx_core::site_rules`, at most 64): a site with a
  speed mode of its own, whatever mode CrossFX is in, its subdomains and its players embedded in
  other pages included; the rule goes by the frame that holds the player. With the power off none
  applies. While there is a rule the script sends a keyed fingerprint (SipHash-2-4) of its frame's
  site name, and of up to three shorter forms of it, to 127.0.0.1; CrossFX can tell from it only
  whether that site has a rule, pages never see the list, and no site name is logged or put in the
  status.
- **Page tools** (`[page_tools]`, `crossfx_core::page_tools`, nothing on by default): keys for
  slower, faster, normal speed, hold for a speed and A–B repeat, each one physical key with or
  without Shift, never with Ctrl, Alt or Win, acting in the frame that has the focus; and the CFX
  badge on players of at least 300×150.
- **The speed as it is heard.** The script compares `currentTime` with the clock and writes the rate
  again, at most three times a source, where another speed plays than the one written; the status
  counts it (`rate_retries`, `rate_cured`, `rate_failed`).
- **Command line.** `--speed-rate` sets the speed of the mode `--speed-mode` names on the same
  line, else of the one in use, and refuses a speed outside the mode's range instead of moving it
  to the nearest end; `--keep-pitch` takes `--power`'s values. D-Bus has `SetSpeedRate` and
  `SetKeepPitch`.

### The local server

The script gets its mode from a small HTTP server inside CrossFX (`crates/crossfx-app/src/browser/`:
the threads in `mod.rs`, the HTTP subset in `http.rs`, the routes and checks in `api.rs`, the script
template in `script.rs`, the landing pages in `page.rs`, the secrets in `secrets.rs`, the managers
in `managers.rs`, the peer check in `peer.rs` and, for Windows, `win/peer.rs`). Only the primary
instance runs it, and only while the speed modes are shown and the mode is not Normal, or a script
has been seen, or an install link is alive, or the user has asked for the script since CrossFX
started (a click on a greyed mode, or a link made): a user who never touches the feature has no open
port.

- **Binding.** `127.0.0.1` only, never every address, on the first free of the ports 27463, 21463,
  23463 and 25463, the one it last used first. All four busy is `error: "ports_busy"` in the status.
- **HTTP.** A `GET`-only subset: four workers behind one accept thread, a head of at most 8 KiB, a
  host that must be `127.0.0.1` with the bound port (DNS rebinding gets `421`), no cookie, no CORS,
  `Cache-Control: no-store` on every answer.
- **Install and API.** The script is installed from `/install/NONCE/crossfx.user.js`, where the
  nonce (128 bits, ten minutes) is in the address and the key never is; it is served as `text/plain`
  and carries no update address. The running script polls `/v1/state` with its key in
  `X-CrossFX-Key` and checks the proof `X-CrossFX-Proof` in every answer, so that a program squatting
  a port is ignored. API 1 only gains fields. The key, the proof and the token of the duplicate guard are
  made together, kept in `browser.toml` beside the settings that stay on this computer (mode 600 on
  Linux), and never logged, shown in a URL or put in the status.
- **Whose connections.** Every accepted connection is checked before a byte is read: on Linux the
  owner of both ends of the connection in `/proc/net/tcp`, on Windows `GetExtendedTcpTable` and the
  token of the client's process, which must be this user's. The Windows check fails closed, so a
  program that CrossFX cannot inspect, such as a browser started as administrator beside a CrossFX
  that is not, gets no answer: `speed_mode.browser.unidentified_clients` counts them.
- **Stopping.** On a normal stop the server serves `rate: null` for a second, so that scripts restore
  normal speed at once; after a crash the script's own fail-safe does.

[`docs/1.1.0-speed-modes.md`](docs/1.1.0-speed-modes.md) describes the design: the script, the
local server and its protocol, the reverb and the security checks.

## Assistant (MCP)

CrossFX 1.2 adds an opt-in assistant bridge for AI clients that speak the Model Context Protocol
(`crates/crossfx-app/src/mcp/` and `src/app/mcp.rs`; `set_speed_mode` since 1.3.0). It is off by
default: `Settings::mcp_enabled`
is a lenient boolean that reads missing or malformed values as false, and while it is false every
tool call is refused with code `disabled` and a message naming Settings > Assistant (MCP). The
Settings window has an Assistant (MCP) tab with the consent switch, the direct data warning, the
configuration snippet and a copy button; the snippet uses `mcpServers` with `--mcp`, and VS Code
uses the same command under `servers` with `"type": "stdio"`.

- **Bridge.** `crossfx --mcp` is intercepted in `main` after the Windows crash guard and
  uninstaller repair checks, and before the single instance lock, settings load and audio engine.
  `--help` and `--version` still print and exit; combining `--mcp` with any other option is a
  command-line error (exit code 2). It is a stdio JSON-RPC 2.0 server (newline
  delimited, at most 1 MiB per line) built from `mod.rs` (shared limits, `McpOp`, cleaning),
  `schema.rs` (the twelve tools and strict argument parsing), `bridge.rs` (framing, version
  negotiation and error mapping) and `governor.rs` (the output-lane envelope). It opens no window
  or console of its own, takes no lock, reads no settings and starts no engine. Stdout carries
  protocol lines only; diagnostics go to stderr. There is no network transport, no listening
  socket, no token and no new crate: the assistant surface uses only the existing local control
  channel, and `tests/mcp_no_network.rs` checks the MCP modules, manifests and workspace lockfile
  for network APIs and crates. Release builds use `panic = "abort"`, so the bridge does not catch
  panics.
- **Protocol.** `initialize` negotiates protocol versions `2025-11-25`, `2025-06-18`, `2025-03-26`
  and `2024-11-05` (echoing a known one, otherwise answering the newest); `ping` and notifications
  are handled, `server/discover` answers `-32601` for clients that try modern discovery first, and
  `tools/list` returns the twelve tools in fixed order. Versions from `2025-06-18` on receive
  `structuredContent` beside the text content. The tools are `get_status`, `list_presets`,
  `list_devices`, `list_apps`, `set_power`, `select_preset`, `select_output_device`,
  `set_master_gain`, `set_bass`, `set_effects`, `set_eq_band` and `set_speed_mode`; unknown
  arguments and out-of-range values are refused, and the echoed names of unknown fields are cleaned of control
  and invisible characters (Unicode Cc, Cf, Zl, Zp) and capped.
- **Control channel v2.** Every valid `tools/call` crosses the existing IPC channel as protocol v2:
  `Request.mcp` carries an `McpOp`, `Response.mcp` carries an `McpResult`, with `argv`, `watch` and
  `meters` empty/off. Protocol v1 frames carrying `mcp` are refused by `read_request` and by
  `dispatch`, so they never reach the GUI thread; a v2 frame without an `mcp` operation is refused
  too. `set_speed_mode` was added in 1.3.0 within protocol v2: a CrossFX 1.2 refuses the frame as an
  unknown operation, and the bridge reports that the running CrossFX is older than it. It chooses
  the browser speed mode and, if asked, its speed, by the command line's limits; it is refused
  while the modes are hidden and, for any mode but Normal, while the browser script has never
  connected or cannot connect, and it moves no level control. `get_status` also says what carries
  the output (`sound_mode`) and the speed mode (`speed_mode`). The bridge uses `ipc::mcp_call` (5 s timeout) and the primary hands the operation to the GUI
  thread under the existing `HANDLER_TIMEOUT`; a closing instance answers an internal refusal and
  a timed-out call is marked abandoned and never retried. The application re-validates every
  `McpOp` inside `App::mcp_call`. Errors have the categories `disabled`, `not_running`, `invalid`,
  `not_found`, `refused`, `internal` and `timeout`; raw OS errors are logged to stderr, never
  returned in a tool result.
- **What the tools touch.** Every read and write acts on the speakers' (output) lane through the
  ordinary `UiAction` path, whichever lane the window edits: `in_lane(Output)` parks the window's
  lane, restores it afterwards and preserves `settings.device_direction`; the microphone hold is
  suppressed during the detour and recomputed once the edit lane is back, so an output-lane
  assistant write cannot drop the microphone's `KeepInputAwake`, while a global `set_power(false)`
  releases it exactly once. Master-gain, bass, effect and equalizer-band writes whose target is
  already the exact state value skip the `UiAction`, leaving the preset's modified mark, autosave
  timer and settings dirty flag untouched; selecting a preset or a playback device is not such a
  no-op (a device choice is saved, and a preset selection may load the preset that device
  remembers). Preset and device prechecks use the output lane's own live equalizer ladder and DSP
  compatibility even while the window edits the microphone; the whole selection is refused if any
  governed value would rise too far. Device display names use only the cleaned description, with
  duplicates numbered deterministically (`Speakers`, `Speakers (2)`, ...); raw endpoint/node names
  and uncleaned descriptions are never returned or accepted for matching: only an exact display
  label from `list_devices` matches, and anything else is not found.
  `list_apps` returns only names remembered in rules (never binary or Flatpak identifiers), the
  chosen output preset and `routed_preset`; on Linux an application with its own routed preset
  keeps it while these tools change the speaker lane's own sound.
- **Governor.** `McpGovernor` keeps per-parameter ceilings in memory only; it is never written to
  `settings.toml`. Master gain, bass, an equalizer band and each of the four governing effects
  (clarity, ambience, surround, dynamic boost) may be lowered freely; a raise is capped at one
  step per call (3 dB for master/bass/band, 2.0 units for an effect) and at the user's ceiling.
  Non-assistant actions call semantic hooks in `App` (UI, CLI, D-Bus, tray, presets, undo,
  Restore Defaults, device selection, Reset Presets, parity changes) that make the current values
  the ceiling even when the value stayed the same; during an assistant call an internal flag
  keeps those hooks from raising a ceiling. After a restart the saved level, including assistant
  changes, becomes the ceiling. A preset or device that would raise a governed value above the
  step/ceiling is refused whole without partial changes.
- **Names and power.** Display names are cleaned of control and invisible formatting characters
  (Unicode Cc, Cf, Zl, Zp), trimmed and capped at 256 characters, and request names are held to the
  same rule. `select_preset` matches an exact stored name first, else a unique stored preset whose
  cleaned display name matches, refusing an ambiguous match. The microphone's devices, settings
  and data are outside the tools' reach; the power switch is global and `set_power` turns both
  lanes' processing on or off, which the tool descriptions, instructions and Assistant pane state
  explicitly.
- **Channel security.** On Windows the control pipe's descriptor grants this user's SID alone at
  medium integrity and above, and the client checks the pipe owner and integrity label; the pipe
  name is per user rather than per desktop session, so another logon session of the same account
  at medium integrity or above can use the same control channel, as it could drive CrossFX's own
  window, while low-integrity processes are refused. On Linux the runtime directory is created
  `0700` (mode set through an opened handle, owner checked, existing symlinks refused), the socket
  is made `0600`, and `ipc::mcp_call` validates before connecting that the directory is a real
  private directory of this user and the socket is a socket owned by this user, never creating
  anything. `SO_PEERCRED` is still unstable in `std` and no unsafe/libc binding is added, so
  another process of the same account can connect by construction; the `/tmp` fallback's
  world-writable parent leaves a small name-lookup race between validation and bind/connect that
  `std`'s path operations cannot close.

## Deliberate differences from the original FxSound

Each of these is a considered decision, not an oversight. They describe CrossFX on Linux unless a
point says otherwise; what is different on Windows is in
[`docs/1.0.0-windows-port.md`](docs/1.0.0-windows-port.md) and, for 1.1, in
[`docs/1.1.0-windows-modes.md`](docs/1.1.0-windows-modes.md) and [Windows](#windows) above:

- **The sound is not quite the original's.** Since 0.4.0 defects of the original DSP are fixed
  rather than reproduced, so a preset plays close to, not exactly, as it does in the original. Bass
  driven into the limiter comes out clean: the limiter holds its gain for 20 ms and moves the
  channels together, where it breathed within each bass cycle — up to 18.6 % distortion on a limited
  bass tone with the shipped presets, at most 0.016 % now — and dragged the stereo image towards the
  other side. Loud, finished masters play 1.4 to 3.5 LU quieter for it, because the limiter no
  longer squeezes the bass into loudness. Dynamic Boost at 0 lifts nothing and judges loudness from
  both front channels; the volume levelling keeps deep bass clean, reacts at one speed whatever
  buffer size PipeWire runs at and lifts the subwoofer too; the balance on 5.1 and 7.1 turns down a
  whole side; an effect or band switched back on starts clean; the twenty-band equalizer's bands sit
  every half octave; a slider, a preset change or the EQ switch glides over about 20 ms instead
  of clicking; the power button, and on a microphone a preset change or a stage switched in or out,
  dips out and back in over 20 ms instead of stepping; and a sound moved onto CrossFX in the middle
  of a note — every application, when the power comes back on — fades in instead of starting at
  full level. No shipped preset was re-voiced, and each genre preset still ranks where it did for
  its genre.
- **«Like the original FxSound LLC» restores the original's behaviour.** The mode, in Settings >
  Experimental (`--windows-parity=off|interface|sound`), brings back the original's window, command
  line and tray (`interface`) and, with `sound`, plays Volume Leveling, Dynamic Boost, Ambience, the
  equalizer, the master gain and the balance as the original does and reads a preset as it does;
  moving between the levels while something plays does not click
  ([`docs/0.5.0-windows-parity.md`](docs/0.5.0-windows-parity.md)). Its fourth level, Everything,
  comes in a later version: this one refuses `full`, and runs a `settings.toml` that says `full` as
  `sound` while keeping `full` in the file for that version.
- **An update check only by consent, and no telemetry.** On Windows the window asks once whether
  CrossFX may look for updates; on Linux nothing asks, and the package manager updates CrossFX.
  Closing the question is a no. The switch and **Check now** are in Settings > Help; the answer is
  `update_check` in `settings.toml`, absent until there is one. CrossFX then asks
  `api.github.com` for its latest release, at most once in 24 hours across restarts whatever comes
  of it, and no sooner than a minute after a start. The request carries the name `CrossFX`, no
  version, no cookies and no credentials, is HTTPS alone, follows a redirect on the same host
  only, and is held to 15 seconds and 1 MiB: WinHTTP with the system's proxy on Windows, the
  `curl` program on Linux. A newer stable version is told once, with a button that opens its page;
  nothing is downloaded. The time, the ETag and the version last told are in `update-check.toml` in
  `%LOCALAPPDATA%\CrossFX` or `~/.local/share/crossfx`. The one other request is the headphone
  list, from `opra.roonlabs.net`, when the user presses *Find your headphones…* and asks for it
  ([the output calibration](#the-output-calibration-114)); it does not name any headphones.
  Nothing else contacts the network. The
  speed modes' server listens on 127.0.0.1 only, for the browser script, and neither
  CrossFX nor the supported script managers check that script for updates. The original's keys
  for the update check, the hotkey chords, the window position and always-on-top are read from an
  older `settings.toml` without complaint and no longer written back.
- **Deterministic preset ordering.** The original lists presets in filesystem-glob order, which is
  arbitrary. CrossFX lists the factory presets first, the numbered ones in the vendor's order and
  the rest by name, then the user's own presets by name; a user's copy of a factory preset keeps
  the factory one's place.
- **Frame-rate-independent visualizer decay.** The original decays its bars once per timer tick;
  CrossFX decays by elapsed time, so the animation looks the same at 60 and 165 Hz. Its steps lie
  on a clock of their own (`crossfx-ui`'s `widgets/cadence.rs`), thirty a second as in the
  original (`FxVisualizer.cpp:58`): an even grid that a late wake or a frame painted for something
  else does not move, and the window paints a frame when a step is due and not in between. Up to
  1.1.2 it painted sixty and let every second one step, and a frame that found the meters unchanged
  waited a thirtieth instead of a sixtieth, so twice a second a step came 50 to 60 ms late. On
  Windows the grid is the whole number of the display's refreshes nearest to a thirtieth of a
  second (2 at 60 Hz, 3 at 75 Hz, 5 at 144 Hz), each step a quarter into its own, from
  `DwmGetCompositionTimingInfo`. With two displays DWM speaks of the main one, and on a second
  display at another rate that is not occasionally but steadily wrong (beside a 144 Hz main
  display, a step on a 60 Hz one every twelfth is a refresh late), worse than no refresh at all:
  so the rate of the window's own monitor (`EnumDisplaySettingsW`, read again at most every two
  seconds) has to agree within a hertz and a hundredth, or the grid is the plain thirtieth, as on
  Linux. Two displays at one rate whose refreshes fall apart are not told from one. On the main
  display itself there is nothing to agree: the timing is that display's own, and the rate its
  settings give is the top of a panel that changes its rate (Windows 11's Dynamic Refresh Rate
  says 120 Hz in the mode while the compositor runs it at 60), so the window takes the compositor's
  period as it is (`MONITORINFOF_PRIMARY`). With the strip at rest the window asks for no frame.
- **Q multiplier no longer resets the band layout.** Changing the filter width in the original
  silently discards preset-supplied band frequencies and resets the sample rate to 44100 until the
  next buffer. That is a bug; CrossFX only redesigns the coefficients.
- **Presets work with the power off.** The original greys out its preset list, its menu's preset
  items and its tray's preset menu while processing is off, and its command line ignores `--preset`,
  `--save_preset` and the rest. Here all of them work either way, and a command is refused exactly
  where the hamburger menu greys the item out — an overwrite or rename of a factory preset, a rename
  with unsaved changes, a name already taken, the user-preset limit — with the reason on stderr,
  exit status 1, and `io.github.blackixxce12.CrossFX.Error.Refused` on D-Bus. «Like the original
  FxSound LLC» = Interface greys the window's list and menu items and drops the tray's preset menu
  with the power again; the command line and D-Bus still work.
- **No hotkey is set until you set one.** The original ships five chords. On Windows you record your
  own in Settings > General; on Linux the desktop's portal or the compositor has them. See above.
- **Window position is not restored.** Wayland gives a client no way to place its own toplevel, so
  the compositor places the window.
- **The command line raises the window only when asked to.** In the original every option but
  `--status` shows and raises the window; here only `--show`, `--view` and `crossfx` with no options
  do, so a keybind or a script sets a preset, the power or an effect without the window jumping in
  front — and a line of such options that starts CrossFX starts it in the tray. «Like the original
  FxSound LLC» = Interface raises it again for the options the original has; the keybind options and
  D-Bus never do.
- **The command line says what it will not do.** Two preset options on one line (`--save_preset=A
  --preset=B`, which the original reads as `--preset=B` alone), a new preset name that is nothing
  once the characters a `.fac` name cannot hold are gone, and a `--language` CrossFX has no
  translation for are parse errors; a band list naming a band the equalizer does not have
  (`--set_band_gain=12:2` on ten bands), or a `--set_band_freq` outside the band's range, is refused
  whole with the band named (at «Like the original FxSound LLC» = Interface the pairs that fit are
  set and the rest skipped, with a note). The original ignores all of them without a word.
  `--language` also takes the ISO codes the original spells its own way (`uk`, `bs`, `nb`) and
  locales.
- **Every option works when it starts CrossFX.** The original drops the band lists, `--set_effect`
  and the preset commands (`--next-preset` from a keybind included) when it is not running yet; here
  the start carries them out on the preset it selects. `--next-output` and `--next-input` have no
  device to step from until CrossFX runs, so with none running they are refused and nothing starts.
- **Two device menus in the tray.** The playback devices are under *Playback Device Select* and the
  microphones under *Recording Device Select*, and a long device name is shortened in its middle,
  where the original cut every name after 30 characters and PipeWire's names of one card's outputs
  all looked alike. «Like the original FxSound LLC» = Interface cuts the playback devices after 30
  again.
- **No Donate button, no updater, no bonus-preset download, no Help center.** The heart in
  the title bar and the Donate items in the menu and the tray are gone: CrossFX is not the
  original developers' product and must not solicit money for them. The original's "Check for
  updates" and "Automatic updates" run its updater, which CrossFX has none of, the bonus presets
  ship inside the package, and Settings > Help has the version, a **Changelog** that opens the
  bundled `CHANGELOG.md` in-app instead of the original's website, and **Third-party notices**, which
  opens the folder that holds the licences and notices (on Windows the installation folder, with
  `drivers\fxvad` where the setup program or the `.msi` carried the driver; on Linux the package's
  documentation folder), the update check above and **Save diagnostics…**. That writes one text file
  for a bug report, where you choose: the versions, the kind of install, `--status --json`,
  `--self-test`, the audio devices, the last panic and the end of the crash guard's log. The home
  folder's path, account SIDs and anything that looks like a secret are taken out, the settings
  files are not in it, and it is sent nowhere. "Always On Top" is also absent:
  winit ignores window levels on Wayland, and a control that does nothing is worse than none.
- **Translated, from the original's own tables.** The 29 JUCE `LocalisedStrings` files embedded in
  the original's Windows binary (`assets/translations/`, extracted from its `BinaryData.cpp` as of
  1.2.16.0, which added Bulgarian; Hungarian was declared but never shipped) are embedded here and
  looked up by the same English keys the C++ passes to `TRANS`, read as JUCE reads them, so the
  lines the original's tables leave unclosed translate here as they do there. The language follows
  the desktop session (`LC_ALL`/`LC_MESSAGES`/`LANG`; on Windows the first of the user's preferred
  languages that CrossFX has a table for, see [Windows](#settings-files-and-the-command-line)) unless one is picked in Settings > General or
  with `--language <code>` (`--language system` returns to following the desktop). The switch lists
  English and then every language by its own name, in alphabetical order, where the original used an
  order of its own and called three of them by the wrong word (Turkish "Türk", Thai "แบบไทย", Czech
  "Česky"). «Like the original FxSound LLC» = Interface brings back the original's order, not the
  wrong words. Strings CrossFX added are in `assets/translations/port/`, one table for each language,
  and a test (`crossfx-core/tests/translations.rs`) fails when a key the code passes to `tr` is
  missing from a table, when a table leaves one in English without the language spelling it so,
  and when strings shown side by side (the hotkey list, the tray menu, the channel check's channel
  names and answers) read alike in any language. Right-to-left scripts render left-to-right — egui
  has no bidi.
- **Desktop notifications** for preset, output and power changes, the way the original's tray
  balloons announce them, through `org.freedesktop.Notifications`; *Hide notifications* in Settings
  silences them. What has to be seen — where the window went, a lost output, a refused save, the
  power toggled from a keybind, a change made while the window is hidden or minimised — is sent at
  normal urgency; a preset or an output picked in the window is sent at low urgency, which GNOME
  files in the message list without a banner. Every notice stays in GNOME's list until it is
  dismissed or CrossFX quits.
- **Notices that ask you to do something, while the window is hidden**, are desktop notifications too,
  once a run each: a settings file another program held at the start, changes that cannot be saved,
  and, when it still holds after a minute, no audio mode at all, no virtual cable for the microphone,
  or a lane another program stopped (`crossfx-app/src/app/alerts.rs`).
- **Undo in the preset list.** A preset with unsaved changes has an *Undo Preset Changes* button in the
  closed list, left of the arrow, in Pro and Lite, whenever the menu offers the same item.
- **CrossFX takes the session default automatically — politely.** Picking an output device makes
  `CrossFX (Output)` the default sink so every application plays through it without any manual
  routing; the previous default is remembered first and handed back on exit or when a lane is
  switched `Off`. Only `default.configured.audio.*` is ever written; `default.audio.*` stays
  WirePlumber's.
- **Power off takes CrossFX out of the path; it is no longer a bypass alone.** 0.3.0 kept every
  application playing through its nodes with the effects switched off. Now, as in the original
  since 1.2.6, power off also hands both session defaults back to the real devices, so sound
  no longer passes through CrossFX at all (no added latency, and the desktop's own device switcher
  works), and power on takes them again. That goes for applications with a preset of their own
  too: while the power is off none of them is kept on its route, and each plays and records
  through the system's default devices like everything else, until the power comes back on and
  takes them onto their presets again (a stream that holds on to its preset's node by itself stays
  there, unprocessed). While it is off, the device lists show the system's
  default device, which is where the sound goes; a device picked then is the one CrossFX takes
  over when the power comes back on. Moving an application in the middle of its sound used to
  click; CrossFX now fades each application it is about to have moved to silence, and back in once
  it plays or records where it went — a short dip of about a tenth of a second instead of a click,
  for the power button and for an application's own preset switched on or off. Now and then —
  for a recording application, about one power switch in a hundred — PipeWire itself still plays a
  moment at full volume before the fade (it applies a new volume just before it starts the ramp
  to it), and that one clicks as before. The desktop's own device switcher still moves
  applications as plain Linux does, click and all — unless *Smooth moves in WirePlumber* is ticked
  (below).
- **Smooth moves in WirePlumber (Settings > Experimental, off by default).** A device picked in the
  desktop's sound settings is moved by WirePlumber itself, before CrossFX hears of it, so only
  WirePlumber can fade that move. Ticked, CrossFX puts a small WirePlumber 0.5 script,
  `~/.local/share/wireplumber/scripts/crossfx/fade-on-move.lua`, and the fragment that loads it,
  `~/.config/wireplumber/wireplumber.conf.d/90-crossfx-fade-on-move.conf`, where WirePlumber reads
  them: every stream WirePlumber moves while it plays — with CrossFX or without, on or off — is
  faded out before the move and back in after it, a dip of about a tenth of a second instead of the
  click (measured below −52 dBFS where it was −19 to −28). It changes WirePlumber's own policy for
  every application, needs WirePlumber 0.5 or newer (Ubuntu 24.04 ships 0.4, and the box is greyed
  out there), and WirePlumber reads it only when it starts: the pane then offers *Restart
  WirePlumber* (not after ticking and unticking again under the same WirePlumber), which asks first,
  since every application's sound stops for a moment, and restarts it with
  `systemctl --user try-restart wireplumber`, in the background, so the window never waits for it —
  a WirePlumber not started by systemd takes the change at the next login. The script is loaded as
  an optional component: one that fails on a later WirePlumber is logged and skipped, and never
  stops WirePlumber. Unticking deletes both files; by hand, delete them and restart WirePlumber.
  Untick it before uninstalling CrossFX: the package manager does not touch files in your home,
  and only CrossFX takes them away, so WirePlumber would go on loading the script with no CrossFX
  left to untick it. Otherwise delete the two files and run
  `systemctl --user restart wireplumber`.
  With *Follow the system's default device* ticked and the power off, CrossFX's own lane moving to
  the picked device still clicks the application that has just arrived there. An application closed
  in the tenth of a second the script holds it silent keeps its own volume: WirePlumber, which keeps
  each application's volume for its next start, never sees the script's silence, nor a point of its
  fades PipeWire reports on the way, and the script says the volume once more once its fade back is
  over, until PipeWire shows it. While it holds an application it says so in the `default` metadata
  (`crossfx.held`), and CrossFX's own fade leaves that application to it. An application whose own
  libpipewire is older than 0.3.68 has no ramp to fade with, and is moved as it is. An application
  whose new link fails — a recorder WirePlumber strands between a mono microphone and CrossFX's
  stereo source — gets its volume back only once CrossFX has linked it again, and one WirePlumber
  has not moved yet when CrossFX takes the default back is left to the script rather than faded by
  CrossFX too. Should an application ever start silent while the desktop's mixer shows 100 % all the
  same, `pw-cli set-param <id> Props '{ volume: 1.0 }'` on its node while it plays gives it its
  volume back for good (`wpctl status` lists the ids).
- **Changing the device keeps `CrossFX (Output)` and `CrossFX (Input)`.** A lane moved to another
  device — picked in CrossFX, `--output`, `--next-output`, `--input`, or followed from the
  desktop's sound settings — replaces only its own stream on the device when the new one takes the
  same channel count and rate, so nothing playing or recording through CrossFX is moved: the sound
  dips for about a tenth of a second instead of clicking twice as WirePlumber moved it away and
  back. After a pick in the desktop's sound settings, WirePlumber's own move to the picked device
  still clicks as plain Linux does where the application arrives, unprocessed; on the speakers
  CrossFX was playing through, the part of the sound it had not played yet fades out over 10 ms,
  as it does whenever an application is taken off CrossFX in the middle of its sound (the preset's
  ring-out after it is dropped, and the next sound fades in over 30 ms), and CrossFX's taking the
  default back is faded. A device with another channel count or rate still has both
  nodes built anew, as before.
- **An application silenced in the middle of a move gets its volume back.** For that tenth of a
  second CrossFX keeps each faded application's volume in `~/.local/state/crossfx/handover.toml`.
  Should CrossFX be killed right then, the application is left silent — WirePlumber even keeps the
  silence for its next start, while the desktop's mixer shows 100 % — and the next start of
  CrossFX gives it its volume back. Without CrossFX, `pw-cli set-param <id> Props '{ volume: 1.0 }'`
  on the application's node while it plays does the same (`wpctl status` lists the ids).
- **The device priority list can be told to step aside.** Settings > Audio's list (and Settings >
  Microphone's list of microphones, a CrossFX addition) picks the device as the original's does:
  every device seen joins it, at the bottom or, with *Prioritize new output devices*, at the top.
  Unlike the original's, it gives a device back its lane: one the lane was on that went by itself —
  a monitor asleep, a dock, a headset switched off — is played to again once it is back, however
  low it ranks, unless another was picked or a better-ranked one arrived meanwhile. On Windows a lane
  on a monitor's audio waits 2.5 s in silence for it, and after a wake any lane waits up to 5 s for
  the device that went with the sleep, before another one plays
  ([`docs/1.1.0-windows-audio.md`](docs/1.1.0-windows-audio.md) has the rules and the first start's
  guess at the device you hear).
  *Follow the system's default device*, which the original does not have (its issue #629),
  hands that choice back to the desktop's sound settings and keeps the list for later: a device
  picked there moves the lane and CrossFX stays the default, even after a device was picked in
  CrossFX, and the next start begins on the device picked there last. A device that
  is not connected has a ✕ beside it that forgets it and the preset it remembers, and
  `crossfx --forget-device=NAME` (D-Bus `ForgetDevice`) does the same from a script. With no
  CrossFX running it forgets the name from the settings file and exits, without starting CrossFX.
- **Mono outputs are accepted.** The original refuses an output with fewer than two channels,
  a workaround for a Windows driver (`sndDevices.h:32-39`). Here a Bluetooth headset in its
  hands-free (call) profile or a mono USB headset is an output like any other, and PipeWire mixes
  CrossFX's stereo down for it. And a device plugged in at the moment another goes — a USB DAC
  swapped for another, a headset changing profile — is noticed as a new device, which the original
  misses (its open PR #532).
- **A Bluetooth microphone wakes only when something records.** CrossFX holds a microphone open
  only while an application records from `CrossFX (Input)`, the calibration wizard runs, or the Pro
  view shows the microphone's meters, so a headset is not switched to its call profile — mono,
  16 kHz — just because its microphone is picked. The picker says so on hover, and using one
  headset for both lanes says what it costs.
- **Suspend mutes, resume starts clean, nothing waits.** CrossFX listens for logind's
  `PrepareForSleep` on the system bus: going to sleep mutes both lanes, and on resume their filters
  are cleared before they are unmuted, as the original does from its suspend notification. It
  never holds a sleep inhibitor, as the original decided too; without a system bus it simply
  does not listen.
- **A microphone gets a processor of its own, beside the speakers'.** The original has no input
  processing at all. Here the device lists are split into *Output* and *Input*, and choosing a
  microphone builds a second lane — a capture stream feeding a virtual source, `CrossFX (Input)`,
  which becomes the default microphone — running [the voice chain](#the-microphone-chain) rather
  than applying reverberation and a bass lift to someone's speech. The speakers' lane keeps running;
  either lane can be set to *Off* on its own.
- **System-visible names follow the system locale.** The node descriptions shown by pavucontrol and
  desktop volume widgets are `CrossFX (Вывод)` / `CrossFX (Ввод)` on a Russian desktop,
  `CrossFX (Ausgabe)` / `CrossFX (Eingabe)` on a German one, and so on for the thirteen languages
  the original ships; English otherwise. Node *names* (`crossfx_sink`, `crossfx_source`, …) are
  fixed ASCII, because they are what gets written into metadata.

The original's painting slips are fixed rather than reproduced: the slider fill no longer overshoots
its track by 8 px, the balance gradient no longer ends 8 px early, and the lit slider thumb is drawn
at its 16 points instead of a quarter of that (`widgets::slider::Fidelity::Faithful` keeps the first
two, and «Like the original FxSound LLC» = Interface paints them). In the light theme the power-off
spectrum and a bypassed equalizer go a grey that can be seen instead of white, the Settings rule and
the menu's edge get a colour that shows on the light background, and Settings' tab captions are set
smaller where a translation would run past the rule.

«Like the original FxSound LLC» = Interface puts the window back the way the original draws and
works it, and changes nothing you hear or have saved: the master gain and the balance step by 2 dB,
the volume leveling reads "dB", the light theme's power-off graphs turn white and its rules nearly
vanish again, the slider fill overshoots as it did, a long preset name loses its ` *` with the cut,
the equalizer's curve joins the band values with straight lines, the first and last wheels on five
and ten bands turn one way from 62.5 Hz and 16 kHz (a band a preset already put further out stays
there and can only come back in), the tooltips are the original's own and no more (none on the title
bar, the flip button or the level sliders, none of the reset and solo lines), the Audio, General
and Help captions are set in the normal font and cut where their button ends, the language list
runs in the original's order (with the right names), and with the power off the preset list, the
menu's preset items and the tray's preset menu go grey or away — the command line and D-Bus still
pick presets. CrossFX's own features, the microphone lane, the applications' presets and the other
Settings tabs among them, stay as they are.

## Implementation status

| Component | State |
|---|---|
| `crossfx-core` — shared types, scales, settings, the application store, translations | complete |
| `crossfx-preset` — `.fac` reader/writer, TOML voice presets, preset stores, the trash | complete |
| `crossfx-dsp` — biquads, graphic EQ, five effects, limiter, leveller, spectrum, engine, voice chain | complete |
| `crossfx-rnnoise` — RNNoise, vendored from `nnnoiseless`, with an in-place reset and its band gains exposed | complete |
| `crossfx-ui` — palettes, geometry, assets, widgets, views, dialogs | complete |
| `crossfx-aec` — WebRTC AEC3 for the Windows microphone lane | complete; the design is `docs/1.1.0-windows-aec.md` |
| `crossfx-audio` — the PipeWire backend (Linux): two lanes, per-application routes, echo cancellation; the WASAPI backend (Windows): two lanes on a virtual device, the sound modes' facts, echo cancellation in the microphone lane, the ring that follows the clocks' drift (`docs/1.1.0-windows-audio.md`) | Linux: complete, verified on a live PipeWire 1.6 session, its graph tests run a private daemon. Windows: what `docs/1.0.0-windows-port.md` lists, with 1.1's changes; the end-to-end checks on a live machine are run by hand, not in CI |
| `crossfx-app` — controller, CLI, IPC, D-Bus (Linux), event stream, tray, notifications, window shell, the browser script's server, the crash guard | complete on both systems |
| `crossfx-hardening`, `crossfx-policy`, `crossfx-driver-setup`, `crossfx-msi-actions` — the Windows installers' side | complete; CI exercises the helper and the installers in CI-only builds of both, with FxSound LLC's real package, which Windows Server does not load; the release gate records the checks that the driver itself has passed ([the release gate](#the-release-gate-and-ci)) |
| `crossfx-apo-setup` and the standalone `apo/` workspace — the APO helper, render and capture effects and their harness | complete (render EFX and the microphone's capture APO, with 1.3.0's calibration, soft stop and consents; the live checks recorded are those of 1.2.0, the capture M rows passed on 2026-12-21); unit, FakeOs and COM/DSP harness tests in CI; the live E1b, P10′ and L11 checks (and capture M1/M4/M7/M8/M9 for `mic_apo != none`) with their record gate the 1.2.0 release ([the APO mode](#the-apo-mode-windows-11), [the APO helper](#the-apo-helper)) |

The test counts are not kept here: `cargo test --workspace` is the count, and the Linux-only tests
run on Linux. On Windows the tests that open a stream on the machine's own devices (a loopback
capture, a moment of digital silence; `crossfx-audio`'s `wasapi::live`) run only with
`CROSSFX_LIVE_TESTS=1` in the environment, as in CI, and otherwise say that they were skipped: a
developer's machine may have a CrossFX at work. The ignored tests are live checks run by hand.
Preset by application on Windows is covered by the fake-clock chooser tests, the engine's fake
system tests and the controller's fake-engine tests; the live checks of design §11 are pending.

Verified end to end on Linux: the window opens on Wayland at the original's exact geometry, a preset
loads from disk and drives both the sliders and the equalizer curve, the Settings pane opens, the
CLI parses every original option and reaches a running instance over the control socket, audio
rendered offline through `cargo run -p crossfx-dsp --example process_wav` measures the preset's
equalizer curve back out of the rendered file, and on a live PipeWire session the sink is published
as **CrossFX (Output)**, claims the session default, accepts a stream, and hands processed samples
to the chosen output device. Verified on Hyprland 0.56 as well: the window survives on a hidden
workspace without tripping the compositor's "not responding" watchdog (the control socket keeps
answering while the surface is unmapped), ✕, the minimise button and `killactive` hide to the tray
and `crossfx --show` brings a fresh, fully painted window back, the hamburger menu opens with the
original's items, and picking a microphone moves the session default source to **CrossFX (Input)**
and hands it back afterwards.

The audio crate's graph tests start a PipeWire daemon of their own, with synthetic speakers and a
microphone, and watch it from outside with `pw-dump` and `pw-metadata`: both lanes' nodes at once
and a tone through each reaching only its own, a lane detached on its own, both defaults taken and
handed back, the speakers sleeping while nothing plays, the echo canceller put in front of the
microphone and holding nothing awake while nothing records, a headset's sink vanishing through a
profile switch and linked again, and the priority list choosing the device.

Beyond Hyprland, a 17-check acceptance run — window, tray, control socket, node publication,
default claim and hand-back — passes on **sway, labwc, river, wayfire, KWin, niri and cosmic-comp**,
each in a disposable session with its own PipeWire graph, so the checks never touch the host's audio.

Measuring a running instance from outside is harder than it looks: recording the output device's
monitor picks up **everything** playing on that device, so anything else the machine is playing
buries the test signal. Point CrossFX at an idle device, or instrument the ring between its two
nodes, rather than trusting a monitor capture.

### Known limitation: no second window on Linux

`eframe` 0.36's glow multi-viewport path (found on 0.36; the code of 0.38.1 was read again on
2026-12-24 and nothing in it was found to fix this; not tried on hardware since) creates a child
toplevel and its GL surface on Wayland and then never composites anything into it — confirmed here on Hyprland 0.56 with the NVIDIA driver,
where the Settings window appeared in `hyprctl clients` at the right size while even a solid fill
over its whole area stayed invisible. On Linux Settings and the other dialogs are therefore drawn
inside the main window over a dimmed backdrop, and the window grows to fit them. Worth re-testing
against the wgpu backend and against a Mesa driver before calling it an upstream bug.

### Dialogs in windows of their own on Windows

On Windows every dialog has a window of its own, as in the original: Settings, the list of changes,
both calibrations, preset import and export, and the question and message boxes. `own_windows.rs` in
the binary decides when, and `win/dialog.rs` in the library does what eframe has no call for. The
small dialogs of Settings itself are still drawn inside Settings.

- **One stack.** Each window is owned by the one under it, the first by the main window, in the fixed
  order of `Pane`: Settings asked for in the tray while Import is open come up under Import. Only the
  top one answers; the main window can still be moved, minimised and hidden. A new window comes up in
  the middle of the one under it, whole on its display, and one that grows past the bottom of the
  display is moved up. None has a button on the taskbar.
- **Owners go last.** Windows destroys a window together with its owner, and eframe does not expect
  that of its windows. A window that stays is therefore given another owner before the one under it
  goes. Windows also hides only what a minimised window itself owns, so each dialog's window passes
  that on to those over it.
- **eframe draws them** within the main window's frame (`show_viewport_immediate`), so the main
  window is drawn while a dialog is up, minimised or not. No dialog's window is made before the main
  window's first frame, nor while that is minimised.
- **The focus** goes to the top window, by `SetForegroundWindow`. eframe's own request makes up a
  press of Alt, which a row that records a keyboard shortcut would take for the user's; it is left for
  when Windows refuses the plain call, and by then no row records.
- **The window under takes over.** Windows is sure to turn to the owner of a window that goes only if
  that one is a `WS_POPUP`, which winit's are not: another program came to the front, over the main
  window. So before a window goes with the user in it, the one under it is made active.
- **Hiding to the tray** destroys them with the main window. Settings, the list of changes, import
  and export come up again over the next one; a calibration ends.
- **When there is no window to be had.** Before each one is asked for, one like it is made and drawn
  in out of sight: eframe panics over a window it cannot make, and a release build ends there, sound
  and all. If that trial fails, the dialogs are drawn inside the main window, as on Linux, until it
  is next opened.

## Documentation

[`README.md`](README.md) is for users: what CrossFX is, how to install and use it, and what to do
when something goes wrong. This file is the technical side. [`NOTICE`](NOTICE) names the
credits, the third-party components and FxSound LLC's driver with its licences and source, and
[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt) reproduces the notices of the Rust crates.

[`docs/1.0.0-windows-port.md`](docs/1.0.0-windows-port.md) is the porting matrix: each Linux feature and
its state in CrossFX for Windows 1.0 — the same, different and how, or not in 1.0 — and
[`docs/1.1.0-windows-modes.md`](docs/1.1.0-windows-modes.md) what 1.1 changed for Windows: the
sound modes, the microphone and the application presets in each, how CrossFX lives beside the
original FxSound and other users' CrossFX, exclusive mode, the driver's licences and the two
installers.
[`docs/1.1.0-windows-audio.md`](docs/1.1.0-windows-audio.md) describes how the Windows lanes follow
the drift between their two clocks, [`docs/1.1.0-windows-aec.md`](docs/1.1.0-windows-aec.md)
the Windows microphone lane's echo canceller, and
[`docs/1.1.0-speed-modes.md`](docs/1.1.0-speed-modes.md) the speed modes: the browser script, the
local server and its protocol, the reverb and the interface.

`man crossfx` ([`packaging/crossfx.1`](packaging/crossfx.1) in the tree, `man -l
packaging/crossfx.1` to read it there) is the reference for using it: every option and its exit
status, the `--status --json` document key by key, the `--watch` events, the D-Bus methods,
properties and signals, and the files CrossFX reads and writes.

[`docs/0.5.0-windows-parity.md`](docs/0.5.0-windows-parity.md) is the contract of «Like the original
FxSound LLC»: its levels (off, interface and sound; Everything, which hides CrossFX's own features, comes
later), which of CrossFX's changes and features each one reverts or hides and which none ever
does, and the setting, option, D-Bus members and status keys that carry it.
[`docs/0.5.0-dsp-inventory.md`](docs/0.5.0-dsp-inventory.md) lists every change to the output
lane's sound since the engine before the 0.4.0 audit, with the level each one belongs to, and
`scripts/windows-parity-bitexact.sh <commit>` holds the output lane to another build of itself bit
for bit — every shipped preset as the application plays it, on 10, 20 and 31 bands; CI holds it to
`v0.4.0`, and with `--compat=windows` holds Interface and sound to the engine before the 0.4.0
audit from a cold start. Where the original's C code is the reference instead (Ambience, the balance
on surround), `scripts/windows-vectors/build.sh` compiles it into the golden vectors the unit
tests hold.

`docs/0.4.0-design.md`, `docs/0.4.0-upstream.md` and `docs/0.4.0-apps.md` record how 0.4.0 was
built: the two lanes, the voice chain's new stages, D-Bus and the event stream; what was taken from
the original's own later releases; and the per-application presets.

`docs/spec/` holds the reverse-engineering specification CrossFX was written against — roughly
20,000 lines covering every subsystem of the original, with citations down to the source line. It is
worth reading before changing any DSP code. `docs/api/` holds verified API cheatsheets for
egui/eframe 0.36 (CrossFX now builds on 0.38) and pipewire-rs 0.10, quoted from the vendored crate sources. The voice chain has
its own reasoning in `docs/voice-presets-research.md`, `docs/input-presets-decision.md` and
`docs/preset-evaluation.md`. [`CHANGELOG.md`](CHANGELOG.md) is what changed and when.

## Licences and notices

CrossFX is under the AGPL-3.0-or-later, inherited from the original FxSound ([`LICENSE`](LICENSE)).
[`NOTICE`](NOTICE) at the root of the tree is the one document of credits and notices for a reader
of a package: CrossFX's copyright and licence, the credit to FxSound LLC and Theremino, the
components below, and FxSound LLC's driver. The paragraphs below are what a packager checks.

Three parts of the tree are under other licences and are compiled into the binary, and every
package installs their text beside `LICENSE` (the `.deb` in its `copyright` file): the noise
suppression in `crates/crossfx-rnnoise`, Joe Neeman's `nnnoiseless` port of Xiph's RNNoise with its
model, is BSD-3-Clause (`COPYING.rnnoise`), and the Noto fallback faces and the Manrope interface
faces are SIL OFL 1.1, each with its own notice (`OFL.noto`, from `assets/fonts/OFL.txt`, and
`OFL.manrope`, from `assets/fonts/OFL-Manrope.txt`). `crates/sonora-aec3`, the changed
copy of a registry crate, is BSD-3-Clause too; its notice stands in `THIRD-PARTY-NOTICES.txt` with
those of the other `sonora` crates.

The binary is also built from crates that `Cargo.lock` resolves from crates.io, and the Windows
APO and helper from the crates of `apo/Cargo.lock` beside it, which are not in the tree. Each comes
under a licence of its own, and `THIRD-PARTY-NOTICES.txt` at the root of the tree reproduces the
licence and copyright notices of every one of them, as their sources ship them (those in a crate's
subfolders too, with their path in the crate), and every package installs it beside the other
notices (the `.deb` gzipped in `/usr/share/doc/crossfx`); the Fedora package also names each
crate's licence in `LICENSE.dependencies`. The crates are those that `cargo tree` lists under
`crossfx-app` for each build of a shipped binary, with that build's target and package selection
(x86_64 and aarch64 Linux, and x86_64 Windows), together with the `apo/` workspace's crates on
Windows x64. The file is generated by `crates/crossfx-app/tests/third_party_notices.rs`. With every
target's crates on disk (`cargo fetch --locked` in the root and in `apo`),
`CROSSFX_CHECK_NOTICES=1 cargo test -p crossfx-app --test third_party_notices` fails when the file
is not what the lockfiles produce, which CI runs, and
`CROSSFX_WRITE_NOTICES=1 cargo test -p crossfx-app --test third_party_notices` rewrites the file
after a change to `Cargo.lock` or `apo/Cargo.lock`. Without either variable the test makes no
comparison, so a package build's check, offline and with its own target's crates only, passes it.
One of the crates brings faces rather than
code: egui's `epaint_default_fonts` 0.38.1. The window starts from egui's own set of faces and puts
its own before them, so three of that crate's faces are compiled into the binary as well: Ubuntu
Light (Ubuntu Font Licence 1.0, copyright Canonical Ltd.), Hack (MIT, and the Bitstream Vera
licence of the face it grew from) and egui's icons, a subset of emoji-icon-font (MIT). Their
notices, as that crate ships them, are in the tree (`assets/fonts/UFL-Ubuntu.txt`,
`assets/fonts/MIT-Hack.txt` and `assets/fonts/MIT-emoji-icon-font.txt`), and every package installs
them beside `LICENSE` as `UFL.ubuntu`, `MIT.hack` and `MIT.emoji-icons` (the `.deb` in its
`copyright` file).

The optional colour themes are adapted from community colour schemes whose names are kept:
Nord (Sven Greb, MIT), Gruvbox (Pavel Pertsev, MIT), Dracula (Zeno Rocha and the Dracula Theme
contributors, MIT), Tokyo Night (Folke Lemaitre, Apache-2.0), Rosé Pine (Rosé Pine, MIT), Kanagawa
(Tommaso Laurenzi, MIT) and Everforest (sainnhe, MIT); CrossFX's default dark/light palette and
Christmas theme are its own. Only colour values were adapted; no upstream code is included. Their
copyright notices and licence texts (MIT, and Apache-2.0 for Tokyo Night) are reproduced in
`THIRD-PARTY-NOTICES.txt` under "Colour schemes", appended by
`crates/crossfx-app/tests/third_party_notices.rs`, and credited in README's Credits section.

The interface artwork in `assets/images` is FxSound LLC's, from the original's repository and under
its licence, apart from `microphone.svg`, `applications.svg`, `experimental.svg`, `browser.svg`,
`customization.svg` and `assistant.svg`, which CrossFX drew to match. `assets/opra` holds the logo of OPRA, the open headphone-profile
project (`opra_logo.png`): it is the OPRA project's, shown beside its list as the project asks of
programs that show it, and the list itself (CC BY-SA 4.0) is downloaded, not shipped. CrossFX's
icon - the application icon in `assets/icons/apps`, the
tray's status icons in `assets/icons/status` and `assets/windows/crossfx.ico` — is CrossFX's own,
under CrossFX's licence: none of it is FxSound LLC's.

Gilroy, the original's typeface, is not in the tree, and CrossFX neither ships nor downloads it: it
is Radomir Tinkov's commercial typeface, which the window uses only when the user adds the files
they licensed themselves.


FxSound LLC's driver is not in the tree and is not one of the parts counted above: it is a separate
program, which CI fetches by pinned hashes when it builds the two Windows installers, carried
beside CrossFX under its own two licences (the GNU AGPL version 3 for FxSound LLC's changes, the
Microsoft Limited Public License 1.1 for the parts derived from Microsoft's sample), which the
installers install with it in `drivers\fxvad`. [The FxSound driver](#the-fxsound-driver) says where
its source is and on whose conditions CrossFX redistributes it. No Linux package and no `.zip`
carries it.
