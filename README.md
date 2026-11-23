<img src="assets/icons/apps/crossfx.svg" alt="CrossFX's icon" width="96" align="right">

# CrossFX

CrossFX is a native port of [FxSound](https://www.fxsound.com), FxSound LLC's system-wide audio
enhancer, written in Rust with [egui](https://github.com/emilk/egui). It runs on **Linux**,
rendering natively on Wayland and processing audio through PipeWire, and on **Windows 10 and 11**,
through WASAPI. [`docs/1.0.0-windows-port.md`](docs/1.0.0-windows-port.md) says, feature by
feature, what Windows 1.0 has, what works differently there and what it does not have.

This is a **fork**, not a wrapper: the original FxSound for Windows is C++/JUCE talking to a
proprietary virtual audio driver through WASAPI and COM, none of which exists here. Every layer has
been re-implemented, but the DSP is ported from the original C rather than reinvented. It also
fixes defects that came across with it, so a preset voiced in the original sounds close to, but not
exactly, the same here; [the deliberate
differences](#deliberate-differences-from-the-original-fxsound) say what changed. A mode that
restores the original behaviour, «Like the original FxSound LLC» in Settings ▸ Experimental
(`--windows-parity=off|interface|sound`), brings back the original's window, command line and tray
(`interface`) and, with `sound`, plays Volume Leveling, Dynamic Boost, Ambience, the equalizer, the
master gain and the balance as the original does and reads a preset as it does; moving between the
levels while something plays does not click
([`docs/0.5.0-windows-parity.md`](docs/0.5.0-windows-parity.md)). Its fourth level, Everything,
comes in a later version: this one refuses `full`, and runs a `settings.toml` that says `full` as
`sound` while keeping `full` in the file for that version.

It processes what the machine plays and, at the same time, a microphone: each has a lane of its
own, with its own device and preset. On Linux an application can have a preset of its own on either
lane, and a running instance answers on the command line, over D-Bus and to compositor keybindings,
and streams its changes to a status bar; on Windows the command line reaches it over a named pipe.
On Windows the microphone lane has an echo canceller of its own in front of its voice chain
([Windows](#windows) says how it finds the echo).

**On Windows, CrossFX needs a virtual playback device that you already have.** It ships no driver:
it processes the sound that reaches VB-Audio's VB-CABLE (or another virtual cable), or the
"FxSound Speakers" device of the original FxSound's driver. [Windows](#windows) says how to get
one, and what CrossFX does while the original FxSound runs.

CrossFX is an independent community project. It is not affiliated with, endorsed by or
supported by FxSound LLC; please report problems with CrossFX here, not to them. It has an icon of
its own and does not ship FxSound LLC's logo or the Gilroy font (see [Fonts](#fonts)).

> Status: it builds, runs and passes its test suite, on Linux and on Windows. On Linux the audio
> path has been verified end to end against a live PipeWire session — the virtual sink appears and
> becomes the session default, applications play through it, processed audio reaches the chosen
> output device, and a microphone feeds a virtual source through [a voice
> chain of its own](#the-microphone-chain). Both lanes at once, the per-application routes and echo
> cancellation are tested against a private PipeWire daemon. On Windows the device rules, the
> streams and the tray are tested in CI, and a check that changes the default device and plays
> the system's sound through CrossFX exists but is run by hand, not in CI. The interface speaks
> the desktop's language, using the original's own translation tables. See [Implementation
> status](#implementation-status).

---

## Why a rewrite rather than a port of the existing code

| The original FxSound for Windows | Why it cannot come across | What replaces it |
|---|---|---|
| JUCE 6.1.6 GUI | AGPL framework built around its own event loop, `LookAndFeel` painting and HWND-backed windows | egui 0.37 with custom painters, one per JUCE `LookAndFeel` override |
| FxSound Audio Enhancer virtual driver | A signed Windows kernel driver, not in this source tree, and a driver of its own would need Microsoft's signing; not buildable for Linux | Linux: a PipeWire virtual sink the application owns, plus a capture/render pair. Windows: a virtual playback device the user already has (VB-CABLE, or the original's own "FxSound Speakers"), which CrossFX captures from and plays on to the real device |
| WASAPI + COM endpoint enumeration | Windows-only API surface | Linux: the PipeWire registry. Windows: WASAPI and COM again, from Rust |
| `RegisterHotKey` global shortcuts | A Wayland client cannot grab global shortcuts, by design | Linux: compositor keybinds that call the CLI, forwarded over a control socket. Windows: the same commands, forwarded over a named pipe, for any tool that binds a key (a shortcut's Shortcut key, PowerToys, AutoHotkey) |
| Registry persistence | — | TOML under `$XDG_CONFIG_HOME` (Linux) or `%APPDATA%CrossFX` (Windows), with the original's key names kept |

The DSP is the exception. `dsp/` in the original's tree is real C source, and it is ported
line-by-line: the filter designs, the effect algorithms and their coefficient mappings come from
the original, and where the original is defective 0.4.0 fixes it rather than copying it (see
[the deliberate differences](#deliberate-differences-from-the-original-fxsound)).

## Requirements

To build, on either system: Rust 1.100.0 (edition 2024).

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
- A virtual playback device, which CrossFX does not install: VB-Audio's VB-CABLE (or another
  virtual cable), or the "FxSound Speakers" device that the original FxSound's driver adds.
  [Windows](#windows) has the details.
- To build: the Windows Rust toolchain; `cargo build --release
  --bin crossfx` makes `target\release\crossfx.exe`. The packages are made by
  `packaging/windows/build-windows.ps1` (Inno Setup 6.3 or later for the setup program and WiX 7
  for the `.msi`).

## Installing

Build a real package rather than copying the binary around: it puts the presets, the `.desktop`
entry, the icons and the systemd user unit where the desktop expects them, and your package manager
takes all of it back out again.

### Arch and derivatives

From the working tree you already have:

```bash
cd packaging
makepkg -f
sudo pacman -U crossfx-1.0.0-1-x86_64.pkg.tar.zst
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
sudo apt install ../crossfx_1.0.0-1_amd64.deb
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
sudo dnf install ~/rpmbuild/RPMS/x86_64/crossfx-1.0.0-1.*.x86_64.rpm
```

The spec needs a vendored-dependency tarball beside it;
[`packaging/fedora/README.md`](packaging/fedora/README.md) says how to make one and how to build
in mock.

### Any distribution: the tarball

For anything else, or for anyone who would rather no package manager were involved:

```bash
packaging/build-tarball.sh
tar xf dist/crossfx-1.0.0-x86_64.tar.gz
sudo ./crossfx-1.0.0-x86_64/install.sh        # /usr/local unless you name another prefix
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
`share/dbus-1/services/` (D-Bus activation), `share/applications/`, `share/icons/hicolor/` (the
app icon and the tray's three status icons), `share/crossfx/presets/`, `share/man/man1/crossfx.1`,
`share/metainfo/` and `share/doc/crossfx/` (README, CHANGELOG, LICENSE, the licences of
the bundled RNNoise code, the Noto and Manrope faces and egui's Ubuntu Light, Hack and icon faces,
`THIRD-PARTY-NOTICES.txt`, the Hyprland rules and the autostart
entry).
`install.sh` copies all of that into the prefix and rewrites the unit's `ExecStart` and
`ExecStop`, and the activation file's `Exec`, to `<prefix>/bin/crossfx`; it warns if the prefix
is anything other than `/usr` or `/usr/local`, because those are the only two the binary searches
for presets. It refuses a prefix inside a home folder, such as `~/.local`, where CrossFX keeps that
user's own presets: the home of whoever runs it, of the user `sudo`, `doas` or `pkexec` was run by,
and of every account of a person's the password database lists — any uid from `UID_MIN` of
`/etc/login.defs` (1000 when it names none) up, the high uids a directory service such as SSSD or
FreeIPA gives people included, but not 65534 or 4294967294, the ids of `nobody` and of an owner
the system cannot map; run as root, also anything under `/home` or root's home, and anything in a
folder that belongs to a person's account, which keeps clear the homes a directory service does
not list. It also refuses a prefix whose
`share/crossfx` leads into such a folder, or already holds anything that neither the archive ships
nor an earlier `install.sh` put there, such as a user's own presets or unsaved edits. Over an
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
| `/usr/share/doc/crossfx/` | the Hyprland rules and the autostart entry |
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

CrossFX 1.0 runs on Windows 10 version 1703 or later and Windows 11 (64-bit). [`docs/1.0.0-windows-port.md`](docs/1.0.0-windows-port.md)
lists every Linux feature and its state on Windows. This section is what you need to start.

### Installing

Each release has three Windows files, each with a SHA-256 sum beside it:

| File | What |
|---|---|
| `crossfx-1.0.0-windows-x64-setup.exe` | the setup program (Inno Setup) |
| `crossfx-1.0.0-windows-x64.msi` | the Windows Installer package (built with WiX 7), for deployment tools |
| `crossfx-1.0.0-windows-x64.zip` | portable: unpack it into a folder of your own, such as one under `%LOCALAPPDATA%\Programs`, keep the `presets` folder beside `crossfx.exe`, and run it |

The setup program and the `.msi` install into Program Files, for every account on the computer.
`crossfx.exe` is a program with a window: started from a terminal, it prints what its command line
has to say there (`crossfx --version`, `crossfx --status --json`) and then runs on its own.
Before deleting a portable copy, turn off "Launch on system startup" in its Settings, or Windows
keeps trying to start it.

### A virtual playback device is needed

CrossFX has no driver of its own. It processes the sound of applications by being the place they
play to: it makes a virtual playback device the default, captures what reaches it, runs the
processing and plays the result on the speakers you pick, and it gives the default back when it
stops. So a virtual playback device has to be installed first, and CrossFX uses, in this order of
preference:

- the **"FxSound Speakers"** device that the driver of the original FxSound adds, when the original
  is (or was) installed on the machine; otherwise
- a virtual cable: **VB-Audio's VB-CABLE**, which is donationware, or another virtual cable.

**The microphone and echo cancellation.** Since 1.1 the microphone lane is an ordinary part of
CrossFX on Windows, as on Linux, and its voice chain has WebRTC's AEC3 echo canceller in front of
it (pure Rust, nothing to install). In a call with headphones, a little of the headphones' sound
leaks into the microphone; the call application's own canceller would take it out, but CrossFX's
voice chain changes that leak in ways a canceller cannot follow (a gate, a compressor, makeup gain,
noise suppression), so CrossFX takes it out first, where it is still a plain echo. **Settings ▸
Microphone ▸ Echo cancellation** is on by default on Windows. The canceller takes the echo from
what you hear: a loopback of the real playback device, chosen in this order:

1. the device picked under **Settings ▸ Microphone ▸ Echo reference** («Источник эха» in Russian);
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
break in your voice then; a choice that changes back sooner restarts nothing. Until the lane has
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
Settings ▸ Experimental ▸ Microphone processing is gone and decides nothing. So settings from 1.0
that still have the lane switched on (it was turned on once, and Microphone processing turned off
later) bring it up at the first start of 1.1, with echo cancellation; pick `Off` under Settings ▸
Microphone to stop it.

Where the microphone supports it, CrossFX captures it in RAW mode, without Windows' own capture
processing (Voice Clarity, the driver's noise suppression or gain): nothing of Windows' stands in
front of the echo canceller and the voice chain, and the voice preset does the work. The voice
may be quieter than in 1.0, and the room's noise louder: nothing in CrossFX follows the input level
to make up for Windows' gain. Raise the voice preset's makeup gain, or run Settings ▸ Microphone
▸ **Calibrate microphone…** again; if you calibrated the microphone in 1.0, calibrate it again,
since that calibration was measured with Windows' processing. A microphone that does not support
RAW is captured as in 1.0, with Windows' processing; `crossfx --status --json` says which as
`input.raw`. Applications that record the microphone themselves still get Windows'
processing.

The microphone lane needs a virtual cable of its own besides (its playback side is where CrossFX
writes the processed voice; its recording side is what applications record from), so the
microphone and the speakers do not share one.

With no virtual device on the machine CrossFX processes nothing, and says so in the window, which
offers a **Get VB-CABLE…** button; Settings ▸ Audio offers it too for as long as no virtual cable
is installed (the original FxSound's driver is no cable: the microphone lane cannot use it). It
opens VB-Audio's own page, <https://vb-audio.com/Cable/>, in your browser. You download and
install VB-CABLE there yourself, under VB-Audio's terms: CrossFX does not bundle, download or
install it. When you have installed it, CrossFX picks it up without a restart.

A cable you install can take over the default devices on its own, because Windows offers a new
device every role. CrossFX does not take that for your choice: it puts such a default back where it
was, and leaves alone a default you put on a cable yourself.

### The original FxSound

CrossFX and the original FxSound can be installed on the same machine, but only one of them can
process at a time: both would take "FxSound Speakers" as the default device and play every sound
through two chains. While `FxSound.exe` is running, CrossFX's output lane **stands aside** — it
neither takes the default nor processes — and says why; close the original to let CrossFX work.
CrossFX never reads, changes or deletes the original's files, settings, driver or start-up entry:
its own settings are in `%APPDATA%\CrossFX`, its own start-up entry is the value `CrossFX`, and
neither shares a name with the original's.

### Settings, files and the command line

Settings and applications are in `%APPDATA%\CrossFX` (`settings.toml`, `apps.toml`), your own
presets in `%APPDATA%\CrossFX\presets`, fonts you add in `%APPDATA%\CrossFX\fonts`, and what CrossFX
keeps only for this machine in `%LOCALAPPDATA%\CrossFX`. A running CrossFX answers every option of
`crossfx` over a named pipe that only your account can open, so `crossfx --status --json`,
`--watch`, `--power=off` and the rest work as on Linux. There is no D-Bus on Windows. Windows has no
compositor to bind keys in either: `--toggle-power`, `--next-preset`, `--prev-preset`,
`--next-output` and `--toggle-window` are there for whatever tool binds a key to a command (a
shortcut's Shortcut key, PowerToys, AutoHotkey).

### Language

The interface language is the first language in your list of preferred languages (Windows Settings ▸ Time
& language) that CrossFX has a translation table for — the rule Windows
itself uses for an application — and not merely the display language: if the list starts with a
language CrossFX lacks, the next one is tried. `--language=` and the language switch in CrossFX's Settings ▸ General choose another one;
its "System" entry follows the rule above.

### What Windows does not have in 1.0

Applications' presets (Settings ▸ Applications), the D-Bus interface, the WirePlumber hook and
the compositor shortcuts are Linux's; echo cancellation, Linux's alone in 1.0, is on Windows too
since 1.1. Processing the sound through the real speakers' own system effects (an "APO" engine
mode), a driver that CrossFX bundles, a selector between audio modes and per-application presets
on Windows are not in 1.0. Without per-application presets, the reverb CrossFX adds for the
[speed modes](#speed-modes-in-the-browser) cannot be kept to the browser on Windows: it is on the
whole speakers' lane while a slowed track needs it.

## Fonts

The interface is set in **Manrope**, a typeface under the SIL Open Font License that is built into
CrossFX. The original FxSound is set in **Gilroy**, Radomir Tinkov's commercial typeface, which
CrossFX neither ships nor downloads. If you have bought Gilroy, choose it in Settings ▸ General ▸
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
really destroys the window and recreates it on demand. The minimise button hides the window into the
tray as well while a tray icon is there to come back from (Hyprland and sway have no minimised state
to put it in); on a desktop with no tray, such as GNOME without an AppIndicator extension, it
minimises the window as the original does, instead of making it vanish, and `crossfx --show` or
launching CrossFX again brings a minimised window back (on Wayland as a fresh window in its place,
since an application cannot take its own window out of the minimised state there). CrossFX quit with
its window in the tray starts in the tray next time, unless it is started with `--show` or no tray
icon comes up to be in, when the window comes up minimised after a few seconds.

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
the protocol, not a gap. The same file binds them in the compositor instead, which reaches the
running instance through its control socket. It uses Super+Alt, which few desktops and no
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
`slowed`, `speed` or `slowed_reverb`), the `speed_mode` object of the status, the `speed_mode` and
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

On Windows the shape is the same, with a virtual playback device that you installed in place of
the sink CrossFX publishes on Linux, and WASAPI in place of PipeWire's nodes:

```
apps ──► virtual playback device ──► [CrossFX: loopback capture, music chain] ──► your real speakers
mic  ──► [CrossFX: capture, voice chain] ──► a cable's playback side ──► its recording side ──► apps
```

The virtual playback device is VB-CABLE or "FxSound Speakers", and the cable of the microphone lane
is a second one; both are yours, not CrossFX's.

CrossFX makes the virtual device the default of the playback roles while the lane runs, remembers
what each role was first, and gives each back before the streams stop — on Exit, at the end of the
Windows session, and when the power goes off. The volume the lane plays at is the virtual device's
volume. There is no per-application routing on Windows. [Windows](#windows) says what it needs.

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

| Effect | Algorithm |
|---|---|
| Fidelity | 2nd-order Butterworth high-pass at 1745.5 Hz into a sine waveshaper that deliberately folds over |
| Ambience | Dattorro/Lexicon-224-style figure-of-eight plate reverb |
| Surround | Mid/side gain widener, side ×(1+3i), mid ×(1−0.3i) |
| Bass | One parametric peaking biquad, 90 Hz, Q 2.5, 0–15 dB |
| Dynamic Boost | ~1.6 s RMS auto-gain plus a 0.75 ms look-ahead brick-wall limiter, linked across the channels, that holds its gain 20 ms before letting go |

Total added latency is the limiter's look-ahead: 0.75 ms.

Every stage follows the channel layout the device reports rather than assuming the first two
channels are the front pair.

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

**Settings ▸ Microphone** holds what is not a preset: the noise-suppression level and the
denoiser's channels, each either *Preset* or one choice that every voice preset then runs at; the
de-esser mode and de-reverb, which can ask for more than a preset does but never less; echo
cancellation; the calibration; and the microphones' priority list, each with its own voice preset.
`--noise-suppression` sets the level from a script.

**Calibrate microphone…** on that page listens to the microphone before the chain touches it:
three seconds of the room, five of normal speech and two of loud speech. From the floor, the level
and the peaks it proposes a high-pass, a gate, a compressor, makeup, a ceiling and a
noise-suppression level, and *Apply* saves them as a voice preset of the microphone's own, named
after it. A Bluetooth headset is woken into its headset profile first, and the room is timed only
once it sends sound.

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
time leaves the preset alone. The rows of Settings ▸ Audio's *Output Device Preference* and of
Settings ▸ Microphone's *Input Device Preference* each have a combo that sets that device's preset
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
to 4 amount without the "dB" the original puts after it. A right-click puts any slider back to its
default, the effects included (which it switches off), and every slider's tooltip says so. A press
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

The equalizer's curve is the response the equalizer really has, filter width and all, where the
original joins the band values with straight lines: bands boosted side by side add up, and a
narrower filter width draws a narrower peak. The first and last band's wheels on five and ten bands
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
copied in by hand.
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

**Settings ▸ Applications** lists every application CrossFX has seen, the ones running now first,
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

## Speed modes in the browser

The speed modes play tracks in web players slower or faster, as the "slowed" and "sped up"
versions of songs are made: **Normal**, **Slowed** (0.85×), **Speed** (1.25×) and **Slowed +
Reverb** (0.85× with a hall reverb), the pitch moving with the speed. A live output stream cannot
be slowed down, so the tempo changes where the track is played, in the browser's own player,
through a small script CrossFX gives the browser. The reverb is added in the tab itself where the
browser allows it, and by CrossFX otherwise.

- **Choosing a mode:** the four buttons in the Pro window's title bar (a second click or a right
  click on a mode opens its speeds), *Speed mode* in the Lite view's menu, and the tray menu on both
  systems, each with the mode's quick values. **Settings ▸ Browser** sets each mode's speed (Slowed
  0.50×–0.95×, Speed 1.05×–1.50×), the reverb strength of Slowed + Reverb (10–100 %, 50 % by
  default) and *Remember the speed mode after a restart*, off by default; while it is on, the tray
  icon carries a small arrow whenever the mode is not Normal. With the power off, players play at
  normal speed.
- **What it needs:** Requires Tampermonkey or Violentmonkey (one manager per browser profile).
  ScriptCat should work but is not officially supported: it has not been checked yet. In Chrome,
  Edge, Brave and the other Chromium browsers the manager also needs its "Allow User Scripts"
  switch turned on once (Opera: Developer mode as well).
- **Installing:** Settings ▸ Browser ▸ *Install the browser script…* opens a CrossFX page in your
  default browser, and the manager asks you once to press *Install*. *Copy link* gives the same page
  for another browser. Reload the tabs that were already open. The script never updates itself:
  when a CrossFX update brings a new one, Settings ▸ Browser offers *Update the browser script…*,
  which is the same single press.
- **Browsers:** checked in Brave, Microsoft Edge and Firefox Nightly; Chrome, Firefox, Opera,
  Vivaldi, Yandex Browser and the other Chromium and Gecko browsers are expected to work.
- **Not covered:** games, calls and web messengers (Telegram, WhatsApp, Discord, Slack: the script
  skips them), native players, live streams, and web players that play through Web Audio. To keep a
  site at normal speed, turn the script off for that site in the manager's menu.
- **Turning it off:** untick Settings ▸ Browser ▸ *Show the speed modes*. The modes leave the
  window, the menu and the tray, players play at normal speed, and CrossFX closes its local port.
- **Removing:** delete "CrossFX speed modes" in the manager (a manager in another language shows
  the name translated, such as «Режимы скорости CrossFX»). Uninstalling CrossFX does not remove
  it: without CrossFX the script leaves every player at normal speed, and after 14 days without an
  answer it sleeps, asking once per page load with media. The script's key, `browser.toml` in
  `%LOCALAPPDATA%\CrossFX` or `~/.local/share/crossfx`, stays behind on purpose, like the
  settings.

**Privacy.** With speed modes in use CrossFX listens on 127.0.0.1 (port 27463, 21463, 23463 or
25463) for its browser script; nothing is reachable from the network and nothing leaves the
computer. In Tampermonkey and Violentmonkey the script never updates itself from that port. The
script sends CrossFX only anonymous counts and flags (how many players play, whether a reverb is
needed, which manager and browser engine, the script's version, a random id for each frame it
runs in), never an address, a title or a page. Web pages can tell that the script is installed
and which mode is on: they can read the playback rate of their own media, and on Spotify,
SoundCloud and Apple Music the script's hooks are visible. A web page may also be able to tell
that the port is open. While the script sleeps, or on a page without media, a page cannot detect
it: the only listener it keeps answers an event name that is secret to each install.

**Unsupported managers.** Greasemonkey is not supported: it always updates a script from the
address it was installed from, which for this script is a plain-HTTP address on 127.0.0.1 that any
program may hold once CrossFX is closed or uninstalled. If you installed the script in
Greasemonkey, remove it there and use Tampermonkey or Violentmonkey. Other managers are not
checked and may do the same; CrossFX's page warns when it sees one.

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
the speakers' lane plays while such a slowed track is heard (on Windows until per-application
presets arrive there). On Windows, if the browser is set to play to an output device that CrossFX
does not process, a tab may get no reverb while another player in the browser has CrossFX's reverb
on. This goes away with per-application presets.

**When the script does not connect.** Settings ▸ Browser says what CrossFX sees: connected (with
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
- `frames` and `playing` count the tabs and frames that poll and the players at the mode's speed;
  `script` and `oldest_script` the revisions served and polling;
- `duplicates` above 0: the script is installed in two managers of one profile, keep it in one;
  `unsupported_handlers` or `stale_install_fetches` above 0: a manager CrossFX does not support
  (such as Greasemonkey) has the script, remove it there; `late` above 0: Violentmonkey starts the
  script late, turn on its "Synchronous page mode" or "Alternative page mode", or use Tampermonkey;
- `other_users` counts connections from other accounts of the PC, dropped; on Windows
  `unidentified_clients` counts connections whose program could not be confirmed as yours (above).

[`docs/1.1.0-speed-modes.md`](docs/1.1.0-speed-modes.md) describes the design: the script, the
local server and its protocol, the reverb and the security checks.

## Deliberate differences from the original FxSound

Each of these is a considered decision, not an oversight. They describe CrossFX on Linux unless a
point says otherwise; what is different on Windows is in
[`docs/1.0.0-windows-port.md`](docs/1.0.0-windows-port.md):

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
- **No update check and no telemetry.** Nothing contacts the network; updates come from your package
  manager. The speed modes' server listens on 127.0.0.1 only, for the browser script, and neither
  CrossFX nor the supported script managers check that script for updates. The original's keys
  for the update check, the hotkey chords, the window position and always-on-top are read from an
  older `settings.toml` without complaint and no longer written back.
- **Deterministic preset ordering.** The original lists presets in filesystem-glob order, which is
  arbitrary. CrossFX lists the factory presets first, the numbered ones in the vendor's order and
  the rest by name, then the user's own presets by name; a user's copy of a factory preset keeps
  the factory one's place.
- **Frame-rate-independent visualizer decay.** The original decays its bars once per timer tick;
  CrossFX decays by elapsed time, so the animation looks the same at 60 and 165 Hz.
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
- **Global hotkeys live in the compositor.** See above.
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
- **No Donate button, no update check, no bonus-preset download, no Help center.** The heart in
  the title bar and the Donate items in the menu and the tray are gone: CrossFX is not the
  original developers' product and must not solicit money for them. "Check for updates" and the
  "Automatic updates" toggle need a network the package never uses, the bonus presets ship inside
  the package, and Settings ▸ Help keeps only the version and a **Changelog** that opens the
  bundled `CHANGELOG.md` in-app instead of the original's website. "Always On Top" is also absent:
  winit ignores window levels on Wayland, and a control that does nothing is worse than none.
- **Translated, from the original's own tables.** The 29 JUCE `LocalisedStrings` files embedded in
  the original's Windows binary (`assets/translations/`, extracted from its `BinaryData.cpp` as of
  1.2.16.0, which added Bulgarian; Hungarian was declared but never shipped) are embedded here and
  looked up by the same English keys the C++ passes to `TRANS`, read as JUCE reads them, so the
  lines the original's tables leave unclosed translate here as they do there. The language follows
  the desktop session (`LC_ALL`/`LC_MESSAGES`/`LANG`; on Windows the first of the user's preferred
  languages that CrossFX has a table for, see [Windows](#language)) unless one is picked in Settings ▸ General or
  with `--language <code>` (`--language system` returns to following the desktop). The switch lists
  English and then every language by its own name, in alphabetical order, where the original used an
  order of its own and called three of them by the wrong word (Turkish "Türk", Thai "แบบไทย", Czech
  "Česky"). «Like the original FxSound LLC» = Interface brings back the original's order, not the
  wrong words. Strings CrossFX added are in `assets/translations/port/`. Right-to-left scripts
  render left-to-right — egui has no bidi.
- **Desktop notifications** for preset, output and power changes, the way the original's tray
  balloons announce them, through `org.freedesktop.Notifications`; *Hide notifications* in Settings
  silences them. What has to be seen — where the window went, a lost output, a refused save, the
  power toggled from a keybind, a change made while the window is hidden or minimised — is sent at
  normal urgency; a preset or an output picked in the window is sent at low urgency, which GNOME
  files in the message list without a banner. Every notice stays in GNOME's list until it is
  dismissed or CrossFX quits.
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
- **Smooth moves in WirePlumber (Settings ▸ Experimental, off by default).** A device picked in the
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
- **The device priority list can be told to step aside.** Settings ▸ Audio's list (and Settings ▸
  Microphone's list of microphones, a CrossFX addition) picks the device as the original's does:
  every device seen joins it, at the bottom or, with *Prioritize new output devices*, at the top.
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
there and can only come back in), a right-click on an effect slider moves it as a click does instead
of switching the effect off, the tooltips are the original's own and no more (none on the title bar,
the flip button or the level sliders, none of the right-click and solo lines), the Audio, General
and Help captions are set in the normal font and cut where their button ends, the language switch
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
| `crossfx-audio` — the PipeWire backend (Linux): two lanes, per-application routes, echo cancellation; the WASAPI backend (Windows): two lanes on a virtual device, echo cancellation in the microphone lane (`crossfx-aec`) | Linux: complete, verified on a live PipeWire 1.6 session, its graph tests run a private daemon. Windows: what 1.0 has, as `docs/1.0.0-windows-port.md` lists it, and the echo canceller of `docs/1.1.0-windows-aec.md`; the end-to-end checks on a live machine are run by hand |
| `crossfx-app` — controller, CLI, IPC, D-Bus (Linux), event stream, tray, notifications, window shell | complete on both systems |

The test counts are not kept here: `cargo test --workspace` is the count, and the Linux-only tests
run on Linux.

Verified end to end on Linux: the window opens on Wayland at the original's exact geometry, a preset loads
from disk and drives both the sliders and the equalizer curve, the Settings pane opens, the CLI
parses every original option and reaches a running instance over the control socket, audio rendered
offline through `cargo run -p crossfx-dsp --example process_wav` measures the preset's equalizer
curve back out of the rendered file, and on a live PipeWire session the sink is published as
**CrossFX (Output)**, claims the session default, accepts a stream, and hands processed samples to
the chosen output device. Verified on Hyprland 0.56 as well: the window survives on a hidden
workspace without tripping the compositor's "not responding" watchdog (the control socket keeps
answering while the surface is unmapped), ✕ / minimise / `killactive` hide to the tray and
`crossfx --show` brings a fresh, fully painted window back, the hamburger menu opens with the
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

### Known limitation: no second window

`eframe` 0.36's glow multi-viewport path (found on 0.36; not re-tested on 0.37) creates a child toplevel and its GL surface on Wayland and
then never composites anything into it — confirmed here on Hyprland 0.56 with the NVIDIA driver,
where the Settings window appeared in `hyprctl clients` at the right size while even a solid fill
over its whole area stayed invisible. Settings is therefore drawn inside the main window over a
dimmed backdrop, and the window grows to fit it. Worth re-testing against the wgpu backend and
against a Mesa driver before calling it an upstream bug.

## Documentation

[`docs/1.0.0-windows-port.md`](docs/1.0.0-windows-port.md) is the porting matrix: each Linux feature and
its state in CrossFX for Windows 1.0 — the same, different and how, or not in 1.0.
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
egui/eframe 0.36 (CrossFX now builds on 0.37) and pipewire-rs 0.10, quoted from the vendored crate sources. The voice chain has
its own reasoning in `docs/voice-presets-research.md`, `docs/input-presets-decision.md` and
`docs/preset-evaluation.md`. [`CHANGELOG.md`](CHANGELOG.md) is what changed and when.

## Licence

AGPL-3.0-or-later, inherited from the original FxSound.

Three parts of the tree are under other licences and are compiled into the binary, and every
package installs their text beside `LICENSE` (the `.deb` in its `copyright` file): the noise
suppression in `crates/crossfx-rnnoise`, Joe Neeman's `nnnoiseless` port of Xiph's RNNoise with its
model, is BSD-3-Clause (`COPYING.rnnoise`), and the Noto fallback faces and the Manrope interface
faces are SIL OFL 1.1, each with its own notice (`OFL.noto`, from `assets/fonts/OFL.txt`, and
`OFL.manrope`, from `assets/fonts/OFL-Manrope.txt`).

The binary is also built from crates that `Cargo.lock` resolves from crates.io, which are not in
the tree. Each comes under a licence of its own, and `THIRD-PARTY-NOTICES.txt` at the root of the
tree reproduces the licence and copyright notices of every one of them, as their sources ship them
(those in a crate's subfolders too, with their path in the crate), and every package installs it
beside the other notices (the `.deb` gzipped in `/usr/share/doc/crossfx`); the Fedora package also
names each crate's licence in `LICENSE.dependencies`. The crates are exactly those that `cargo tree`
lists under `crossfx-app` for each build of a shipped binary, with that build's target and package
selection: x86_64 and aarch64 Linux, and x86_64 Windows. The file is generated by
`crates/crossfx-app/tests/third_party_notices.rs`. With every target's crates on disk
(`cargo fetch --locked`),
`CROSSFX_CHECK_NOTICES=1 cargo test -p crossfx-app --test third_party_notices` fails when the
file is not what `Cargo.lock` produces, which CI runs, and
`CROSSFX_WRITE_NOTICES=1 cargo test -p crossfx-app --test third_party_notices` rewrites the file
after a change to `Cargo.lock`. Without
either variable the test makes no comparison, so a package build's check, offline and with its own
target's crates only, passes it. One of the crates brings faces rather than
code: egui's `epaint_default_fonts` 0.37.0. The window starts from egui's own set of faces and puts
its own before them, so three of that crate's faces are compiled into the binary as well: Ubuntu
Light (Ubuntu Font Licence 1.0, copyright Canonical Ltd.), Hack (MIT, and the Bitstream Vera
licence of the face it grew from) and egui's icons, a subset of emoji-icon-font (MIT). Their
notices, as that crate ships them, are in the tree (`assets/fonts/UFL-Ubuntu.txt`,
`assets/fonts/MIT-Hack.txt` and `assets/fonts/MIT-emoji-icon-font.txt`), and every package installs
them beside `LICENSE` as `UFL.ubuntu`, `MIT.hack` and `MIT.emoji-icons` (the `.deb` in its
`copyright` file).

The interface artwork in `assets/images` is FxSound LLC's, from the original's repository and under
its licence, apart from `microphone.svg`, `applications.svg`, `experimental.svg` and `browser.svg`,
which CrossFX drew to match. CrossFX's icon — the application icon in `assets/icons/apps`, the
tray's status icons in `assets/icons/status` and `assets/windows/crossfx.ico` — is CrossFX's own,
under CrossFX's licence: none of it is FxSound LLC's.

Gilroy, the original's typeface, is not in the tree, and CrossFX neither ships nor downloads it: it
is Radomir Tinkov's commercial typeface, which the window uses only when the user adds the files
they licensed themselves.

## Credits

FxSound is by [FxSound LLC](https://www.fxsound.com), with major DSP contributions from
[Theremino](https://www.theremino.com). CrossFX would not be possible without their decision to
open the source. It is an independent community project, not affiliated with, endorsed by or
supported by FxSound LLC.
