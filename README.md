<p align="center">
  <img src="assets/icons/apps/crossfx.svg" alt="CrossFX's icon" width="112">
</p>

<h1 align="center">CrossFX</h1>

<p align="center">
  <b>A free sound enhancer for everything your computer plays, on Linux and Windows.</b><br>
  An equalizer, effects and presets for the speakers, a voice chain with noise suppression and echo
  cancellation for the microphone, and speed modes for web players.
</p>

<p align="center">
  <a href="https://github.com/blackixxce12/CrossFX/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/blackixxce12/CrossFX?style=flat-square"></a>
  <a href="LICENSE"><img alt="Licence: AGPL-3.0-or-later" src="https://img.shields.io/badge/licence-AGPL--3.0--or--later-blue?style=flat-square"></a>
  <img alt="Platforms: Linux and Windows 10 or 11" src="https://img.shields.io/badge/platforms-Linux%20%7C%20Windows%2010%2F11-lightgrey?style=flat-square">
  <a href="https://github.com/blackixxce12/CrossFX/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/blackixxce12/CrossFX/ci.yml?branch=main&style=flat-square&label=CI"></a>
</p>

<p align="center">
  <a href="#what-it-does">What it does</a> ·
  <a href="#install">Install</a> ·
  <a href="#first-steps">First steps</a> ·
  <a href="#appearance">Appearance</a> ·
  <a href="#sound-modes-on-windows">Sound modes</a> ·
  <a href="#the-microphone">Microphone</a> ·
  <a href="#your-pcs-sound-along-with-the-microphone">PC sound in the microphone</a> ·
  <a href="#speed-modes-in-the-browser">Speed modes</a> ·
  <a href="#assistant-mcp">Assistant (MCP)</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#more-documentation">Documentation</a>
</p>

<p align="center">
  <img src="docs/images/main-window.png" alt="CrossFX's main window: the four speed modes and the power button in the title bar, the preset list and the pickers for the speakers and the microphone, the spectrum, the five effect sliders (Clarity, Ambience, Surround Sound, Dynamic Boost, Bass Boost) and the ten-band equalizer" width="720">
</p>

CrossFX is a native port of [FxSound](https://www.fxsound.com), written in Rust, for **Linux**
(PipeWire, Wayland) and **Windows 10 and 11**. It is free software, under the AGPL. It is an
independent community project, not affiliated with FxSound LLC, the makers of the original; it has
an icon of its own and ships neither FxSound LLC's logo nor the Gilroy typeface.

## What it does

- **Better sound for everything the computer plays.** A graphic equalizer of 5 to 31 bands, five
  effects (Clarity, Ambience, Surround Sound, Dynamic Boost, Bass Boost) and 34 factory and bonus
  presets. The signal processing is ported line by line from the original FxSound's open source,
  with [some deliberate changes](ARCHITECTURE.md#deliberate-differences-from-the-original-fxsound).
- **A voice chain for the microphone,** beside the speakers' own, with 13 voice presets: noise
  suppression (RNNoise), de-reverb, gate, equalizer, de-esser, compressor and limiter, and echo
  cancellation so that the other side of a call does not hear themselves. A calibration wizard
  tunes it to your microphone and your room.
- **Calibration for your speakers and headphones.** A channel check finds swapped sides, a quiet
  channel and a speaker connected the wrong way round; a headphone profile, found in the
  [OPRA](https://github.com/opra-project/OPRA) list or made by [AutoEq](https://autoeq.app), evens
  out how your model sounds; a sweep and a tonal balance tune headphones by ear, over your own
  music; and there are a hearing check, microphone measurement and subwoofer alignment. See [Calibrating speakers and headphones](#calibrating-speakers-and-headphones).
- **Speed modes for web players:** Normal, Slowed, Speed and Slowed + Reverb, the "slowed" and
  "sped up" versions of songs, through a small script for your browser. Slowed + Reverb offers
  five reverb types (Room, Hall, Plate, Ambient and Cathedral) with seven controls. Speeds can
  keep the pitch, a site can have a rule of its own, and keys and a badge on the page are optional.
- **Sound modes on Windows:** FxSound LLC's driver, a virtual cable, or CrossFX's own **APO**
  effect in Windows' audio engine on Windows 11, for the speakers and, without a cable, for one
  eligible microphone. Your PC's sound can also be mixed into the processed microphone in calls
  (Windows 11 or Windows 10 build 20348 and newer).
- **An assistant (MCP) for AI tools:** off by default under Settings > Assistant (MCP), a local
  `crossfx --mcp` bridge lets an MCP client such as Claude Desktop, Cursor or VS Code read and
  adjust the speakers' lane under a user-set ceiling. There is no network port or token; see
  [Assistant (MCP)](#assistant-mcp).
- **Themes and visualizer styles.** Nine colour themes, including a festive Christmas one, six
  styles for the Pro view's spectrum strip, and optional snowfall, a fairy-light garland and a
  rainbow wordmark, all under Settings > Appearance, with a slider for how strongly the strip
  moves. See [Appearance](#appearance).
- **A preset for each application** on Linux: a game on Gaming, a browser on Volume Boost, a voice
  chat's microphone on Headset, all at the same time.
- **Stays out of the way.** Closing the window leaves CrossFX processing from the tray; it starts
  with your session if you ask, it has global keyboard shortcuts for the commands you use most if
  you set them, and it speaks 30 languages, the interface following your system's until you pick
  another from the list under Settings > General.
- **Private.** No telemetry. CrossFX contacts nothing on the network, except GitHub to look for a
  newer version, if you allow it, and opra.roonlabs.net for the list of headphone profiles, only
  when you press the button; neither request says anything about you or your computer.

## Install

Download the file for your system from the
[latest release](https://github.com/blackixxce12/CrossFX/releases/latest). Every file has a
SHA-256 sum in `SHA256SUMS`; check it before you install.

[Windows](#windows) · [Arch Linux](#arch-linux-and-derivatives) ·
[Debian and Ubuntu](#debian-and-ubuntu) · [Fedora](#fedora) ·
[other distributions](#any-other-distribution-the-tarball)

### Windows

CrossFX needs 64-bit Windows 10 version 1703 (build 15063) or later, or Windows 11. Each release
has three Windows files:

| File | What it is |
|---|---|
| `crossfx-1.3.5-windows-x64-setup.exe` | the **setup program**, recommended. It installs CrossFX into Program Files for every account, asks about shortcuts and starting with Windows (below), and can install FxSound LLC's driver as well ([the driver](#the-fxsound-driver-windows)): the box is ticked in the wizard. On Windows 11 x64 it also carries CrossFX's own audio effect ([APO mode](#apo-mode-windows-11)), with a box of its own |
| `crossfx-1.3.5-windows-x64.msi` | the Windows Installer package, for deployment tools and administrators. It makes the Start menu shortcut, and its driver is a feature, selected in the wizard. On Windows 11 x64 it also carries CrossFX's audio effect, with a box of its own on the page after the features |
| `crossfx-1.3.5-windows-x64.zip` | portable, with no driver and no APO files: unpack it into a folder of your own, such as one under `%LOCALAPPDATA%\Programs`, keep the `presets` folder beside `crossfx.exe`, and run it |

**The setup program's choices.** Its tasks page has a group, **Shortcuts and start-up**, with
three boxes:

| Box | Ticked by default |
|---|---|
| **Add CrossFX to the Start menu** | yes |
| **Create a desktop shortcut** | no |
| **Start CrossFX with Windows** | no |

The shortcuts are made for every account on the computer, and uninstalling CrossFX removes both.
**Start CrossFX with Windows** does, for the account that runs the setup, what **Settings >
General > Launch on system startup** does: CrossFX then starts hidden, in the tray, when that
account logs in, and the same switch in Settings turns it off again. An unticked box never removes
anything: running the setup over an installed CrossFX keeps the shortcuts and the automatic start
that you have, and does not bring back an automatic start you switched off since. The driver's own
box, below that group, is described [further down](#the-fxsound-driver-windows).

**The audio effect's box (APO).** Both installers have it. On a computer where the effect cannot
run (Windows 10, ARM64, Smart App Control) it is grey and says why. By itself it is ticked where an
install would set the effect up anyway: not beside a driver that carries the sound, and not after
you removed the effect. A ticked box sets the effect up beside the driver too; unticking it in the
setup program leaves an installed effect where it is, while **Modify** of the `.msi` can remove it.
A silent install takes `/MERGETASKS="apo"` or `"!apo"` (setup program), `APOCHOICE=on` or `off`
(`.msi`). The effect for a microphone is turned on in CrossFX's Settings, not by the installers.

> [!TIP]
> **On Windows, install CrossFX without the original FxSound.** You do not need the original:
> CrossFX's setup program installs the driver itself. Running both is supported: while the original
> FxSound runs, CrossFX stands aside and says so, and processes again when you close it. If FxSound
> is installed now and you want to replace it, uninstall it first, then run CrossFX's setup: the
> setup does not install the driver while the original is there.

**The Windows files are not code-signed.** The first time you open the setup program or the
`.msi`, Microsoft Defender SmartScreen may say "Windows protected your PC". Choose **More info**,
then **Run anyway**; Windows asks once for that file.

**Smart App Control** (Windows 11) is stricter. While it is on, it blocks unsigned programs and
installers and offers no way to run them anyway — this includes CrossFX itself and its uninstaller,
so CrossFX can neither run nor be uninstalled while Smart App Control is on. To install or remove
CrossFX, turn it off in Windows Security > App & browser control > Smart App Control settings.
Microsoft says recent Windows updates let you turn Smart App Control back on later without
reinstalling Windows. While it is on, CrossFX does not run. CrossFX's own audio effect (the APO,
Windows 11) is unsigned too: where Smart App Control is on, the APO mode is unavailable and
CrossFX uses the FxSound driver or a virtual cable instead.

If the sound goes silent after Smart App Control blocked CrossFX, choose your speakers again in
Settings > System > Sound.

FxSound LLC's driver, which the setup program and the `.msi` can install, is attestation-signed
through Microsoft; what SmartScreen and Smart App Control react to are CrossFX's own unsigned files.

<details>
<summary><b>Silent install, ARM64, the portable copy, your default devices</b></summary>

A silent install of the setup program makes the Start menu shortcut and nothing else unless it is
asked, by task name, in one list: `/MERGETASKS="fxvad,desktopicon,autostart"` installs the driver
(`fxvad`), makes the desktop shortcut (`desktopicon`) and switches on starting with Windows
(`autostart`), for the account that starts the setup only: run by a deployment tool as SYSTEM, it
starts CrossFX for nobody. Name only the ones you want, and put `!startmenuicon` in the list to
leave the Start menu shortcut out. A silent install of the `.msi` makes the Start menu shortcut and
installs the driver only with `ADDLOCAL=ALL`. The `.zip` carries no driver and no APO files, and no
installer offers a driver on ARM64 in this version. The APO files are installed only by the x64
setup program and `.msi`; the installer registers the effect on Windows 11 only when it is needed
and allowed (a saved APO choice, or no working FxSound driver with APO chosen by default), and you
can set it up at any time in Settings > Experimental > Audio output or Audio input. Before deleting a portable copy,
turn off "Launch on system startup" in its Settings, or Windows keeps trying to start it.

**Your default devices.** When the setup installs the driver, Windows makes the new FxSound device
your default for everything. The setup program puts your previous defaults back; the `.msi` leaves
that to CrossFX's first start, which does the same. If the install needs a restart, CrossFX does the
same at its first start after it. CrossFX then uses the FxSound device for music and system sounds
while it runs. Calls keep your own device.

</details>

### Linux

CrossFX needs PipeWire 1.0 or newer with WirePlumber, and a Wayland compositor (X11 works through
XWayland but is not a target). There is no Flatpak or AppImage: the point of the program is to own a
node in your PipeWire graph and drive your real output device, which a sandbox exists to prevent.
Building from source, and every package's contents, are in [ARCHITECTURE.md](ARCHITECTURE.md).

#### Arch Linux and derivatives

```bash
sudo pacman -U crossfx-1.3.5-1-x86_64.pkg.tar.zst
```

#### Debian and Ubuntu

```bash
sudo apt install ./crossfx_1.3.5-1_amd64.trixie.deb    # Debian 13
sudo apt install ./crossfx_1.3.5-1_amd64.noble.deb     # Ubuntu 24.04
```

#### Fedora

```bash
sudo dnf install ./crossfx-1.3.5-1.fc*.x86_64.rpm
```

#### Any other distribution: the tarball

It was built on Debian 12, so its binary runs on anything with glibc 2.36 or newer.

```bash
sha256sum -c --ignore-missing SHA256SUMS
tar xf crossfx-1.3.5-x86_64.tar.gz
sudo ./crossfx-1.3.5-x86_64/install.sh        # /usr/local unless you name another prefix
```

## First steps

1. **Start CrossFX** from the Start menu or your launcher. On Linux, `systemctl --user enable --now
   crossfx` starts it with your session; on Windows, tick "Start CrossFX with Windows" in the setup
   program, or switch on "Launch on system startup" in Settings.
2. **Pick your speakers or headphones** in the window's device list, and a preset. CrossFX then
   processes what applications play and plays it on that device. On Linux it publishes a sink,
   `CrossFX (Output)`, which becomes the default once you pick an output device and hands the
   previous default back when CrossFX stops; on Windows it plays through a virtual device ([sound
   modes](#sound-modes-on-windows)) and gives your default back when it stops.
3. **Shape the sound.** Move the effect sliders; flip the effect column to the equalizer's own
   controls with the button at its top; a right click or a double-click on a slider puts it back to
   its default. Edits are kept as unsaved changes until you save the preset under a name in the
   window's menu (or take them back with **Undo Preset Changes**, beside the preset list), and a
   crash loses at most a minute.
4. **Close the window when you like.** CrossFX goes on from the tray, whose menu has **Open** and
   **Exit**. The ✕ hides the window to the tray; the minimise button minimises it to the taskbar, as
   in any program (on a tiling desktop, which has no minimised windows, it hides to the tray too).
   The power button switches all processing off and hands the sound back to your devices; with it
   off, presets can still be chosen.
5. **The window has two views,** Pro (the full one) and the smaller Lite, and a **Settings** dialog
   for the device lists, the microphone, the language, the browser script, the assistant (MCP),
   the appearance themes and the experimental options. The interface font is Manrope; if you have
   bought Gilroy, the original's typeface, add its files under Settings > General > Interface font.
   CrossFX neither ships nor downloads it.
6. **Optionally connect an AI assistant** with MCP support under Settings > Assistant (MCP): turn
   on **Allow the assistant to control CrossFX**, copy the configuration snippet and start the
   assistant. The switch is off by default and no network port is opened. See
   [Assistant (MCP)](#assistant-mcp).

**Keyboard shortcuts** are set in Settings > General > Keyboard shortcuts, for the power, the window,
the next and the previous preset, the next playback device and the next speed mode; none is set
until you set one. On Windows, click a row and press the keys you want, such as Ctrl+Alt+P: CrossFX
tells you if Windows or another program already has that shortcut. On Linux the desktop asks you for
the keys through its shortcuts portal, where it has one; otherwise bind the commands in your
compositor, as the Hyprland recipe in [ARCHITECTURE.md](ARCHITECTURE.md) does.

CrossFX can be driven without its window: `crossfx --help` lists every option, and
`crossfx --status --json` says what it is doing. For example, `crossfx --speed-mode=slowed
--speed-rate=0.8` chooses a speed mode and its speed, and `crossfx --keep-pitch=on` keeps voices
and music at their own pitch. On Windows, wherever this page says `crossfx`, type
the full path in a Command Prompt, such as `"C:\Program Files\CrossFX\crossfx.exe" --status` (for
the `.zip`, the path of your own folder). On Linux the same is a D-Bus interface, and the window can
be bound to compositor keys; [ARCHITECTURE.md](ARCHITECTURE.md) has the recipes for status bars and
for Hyprland.

## Appearance

Settings > Appearance changes how the window looks and never how it sounds: presets, effects and
calibration are unchanged. At "Like the original FxSound LLC" set to Interface or Interface and
sound the Appearance choices are disabled and the original's palette returns.

- **Themes.** Nine colour themes: Default (the original dark and light pair), Nord, Gruvbox,
  Dracula, Tokyo Night, Rosé Pine, Kanagawa, Everforest and Christmas. The seven community schemes
  keep their names and are adapted from their authors' palettes: Nord by Sven Greb (MIT), Gruvbox
  by Pavel Pertsev (MIT), Dracula by Zeno Rocha and the Dracula Theme contributors (MIT), Tokyo
  Night by Folke Lemaitre (Apache-2.0), Rosé Pine by Rosé Pine (MIT), Kanagawa by Tommaso Laurenzi
  (MIT) and Everforest by sainnhe (MIT); their notices and licence texts are in
  [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt). An external theme is dark-only; the Light and
  Dark menu and tray items are hidden while one is active. `--status` reports the theme drawn and
  the preset (`theme`, `theme_preset`).
- **Audio visualizer.** Six styles for the Pro view's spectrum strip: Classic, Wave, Spectrum bars,
  Mirror pulse, LED matrix and Aurora. **Visualizer intensity**, from 50 to 400 %, says how strongly
  it moves; the sound does not change.
- **Festive effects and motion.** Snowfall, a fairy-light garland and a rainbow wordmark can be
  switched on or off. Christmas turns snowfall and garland on by default until you change them.
  They move while sound is active or fading out and ask for no redraws in silence. **Animate
  without sound too**, off by default, keeps them moving in silence and with the power off, at
  about thirty frames a second, and at none while the window is minimised, hidden to the tray or
  behind the lock screen (on Linux, a locker that does not tell logind, such as i3lock, is not
  noticed).
- **The window's edge on Windows.** CrossFX draws the window's thin edge and narrow shadow
  itself. A click on the shadow, five points round the window, goes to CrossFX and does nothing.

## Sound modes on Windows

![Settings > Experimental: the "Like the original FxSound LLC" slider and, under the Audio output tab, the four entries APO, Virtual cable, FxSound driver (installed by CrossFX) and FxSound driver (installed separately), the chosen entry's status and Details… button](docs/images/audio-modes.png)

On Windows applications normally play into a **virtual playback device**, which CrossFX captures,
processes and plays on your real speakers. The **sound mode** decides how CrossFX processes your
sound; in APO mode there is no virtual device, and CrossFX's effect runs inside Windows' own audio
engine. Settings > Experimental has two tabs: **Audio output** chooses how the speakers are
processed, and **Audio input** chooses how the microphone is processed, independently of it. The
Audio output tab has four entries, in this order:

| Entry | What it needs | Windows 10 | Notes |
|---|---|---|---|
| **APO** | Windows 11 x64, CrossFX's setup program or `.msi`, audio enhancements on (CrossFX offers to turn them on) and Smart App Control off | no | CrossFX's own effect in Windows' audio engine: no driver or cable is needed for the sound output; see [APO mode](#apo-mode-windows-11) |
| **Virtual cable** | a virtual cable that you install, such as VB-Audio's VB-CABLE | yes | CrossFX does not bundle, download or install it; "Get VB-CABLE…" opens its page, <https://vb-audio.com/Cable/> |
| **FxSound driver (installed by CrossFX)** | FxSound LLC's driver, from CrossFX's setup program or `.msi` | yes | the first choice; it comes ticked in the wizard |
| **FxSound driver (installed separately)** | an FxSound driver that another program installed, such as the original FxSound | yes | CrossFX uses it and never changes it |

By default CrossFX chooses by itself (the status line says "Chosen automatically"): it takes the
FxSound driver CrossFX installed, else one that another program installed, else the APO on
Windows 11 when it can run, else a virtual cable. Point at an entry, without clicking, to see what
it needs, what plays unprocessed, what happens to your default devices and what it means for the
microphone; "Details…" says more. A click chooses the entry. **Choose automatically**, which then
appears under the status line, or a right click on an entry, gives the choice back. If your choice
cannot run, CrossFX uses the next best and says why; the choice stays saved and comes back when its
entry does.

- **The microphone has its own choice in the Audio input tab.** It offers **APO** and **Virtual
  cable**, with **Choose automatically** (`auto`) as the default. Explicit **Virtual cable** runs
  the ordinary microphone lane through a free virtual cable (a second cable when the output uses
  the only one); without a free cable it says why and never falls back to the APO. Explicit **APO**
  processes one selected hardware microphone in Windows through CrossFX's microphone effect on
  Windows 11 x64, whatever output mode runs and even if a virtual cable is installed; it needs no
  cable. `auto` uses a free cable first; with the output on APO and no free cable, the microphone
  uses the capture APO if it is registered or offers **Set up…** in the Audio input tab; with any
  other output and no free cable the microphone is unprocessed and says why. `input_enabled` stays
  the microphone processing switch. The tab also says whether the APO works on the selected
  microphone, needs your consent or cannot be used and why, and offers the connected microphones
  that suit it. See [APO mode](#apo-mode-windows-11) and [The microphone](#the-microphone).
- **Preset by application on Windows works one preset at a time** ([below](#preset-by-application-windows)):
  while an application with its own output preset is in charge, that preset applies to everything
  CrossFX processes, and the preset box and tray name the application beside it. The sound mode
  selector's line for it reads **One at a time** (details: **The application's preset applies to all
  the sound**). It works in APO mode too. The microphone has no application rules on Windows.
- **Some sound is not processed** in any mode: calls keep the device you chose for them, an
  application you point at another device plays there, and an application that takes a device in
  exclusive mode bypasses CrossFX. In APO mode an unsupported device format, a stream mode other
  than the ordinary one and a device that Windows gives no usable render endpoint also play
  unprocessed; on the capture path programs that open the microphone in RAW mode (such as
  browsers) are processed only if you agree to that in the effect's options.
- **The virtual cable carries CrossFX's names.** While CrossFX uses VB-Audio's virtual cable, the
  playback device it takes the computer's sound from is called **CrossFX Output**, and the
  microphone it feeds **CrossFX Input**; the cable's other ends keep VB-Audio's names. Settings >
  Audio > **Cable names…** puts the old names back (or hides "(VB-Audio Virtual Cable)" too, which
  is off and not recommended). CrossFX puts them back itself when it no longer needs the cable
  (APO or driver mode) and when it is uninstalled, and leaves a name you gave yourself alone.
  The names change on every move between the cable and APO or the driver, also when CrossFX falls
  back to the cable by itself: choose the device again in programs that remember it by its name.
  Where Windows lets only an administrator rename a device, the window asks for that.
- **Spatial sound goes on one device.** Settings > Audio > Device effects… says where to switch
  Windows Sonic, Dolby Atmos or another spatial sound on: at the speakers you hear, and off at the
  device CrossFX takes the sound from. It tells you when spatial sound, or Voice Clarity on a
  microphone, would work twice. CrossFX reads these settings and never changes them.

### APO mode (Windows 11)

The APO (Audio Processing Object) is CrossFX's own effect loaded by Windows into its audio engine
(`audiodg.exe`). It processes the speakers or headphones you actually use, without the FxSound
Speakers virtual device and without a cable for the sound output, so your default device stays
yours and Windows' volume slider is simply the device's. CrossFX registers the render effect on the
eligible hardware render devices with their audio enhancements on; it processes the render output
in the ordinary effect slot for 16–192 kHz and 2–8 channels. CrossFX can also register its own
microphone effect ("CrossFX microphone") on the one selected microphone; see
[The microphone](#the-microphone). After an update from 1.2, Windows runs the old effect until the
computer is restarted, and CrossFX says so where that matters.

- **Requirements.** Windows 11 x64, CrossFX installed by its setup program or `.msi` (the portable
  `.zip` carries no APO files), no Windows effect pack active and Smart App Control off. The effect
  is **unsigned**; where Smart App Control is on, the APO mode is unavailable and CrossFX uses the
  FxSound driver or a cable. A device that is disabled, virtual or on another bus than the
  supported hardware buses cannot run it. Audio enhancements have to be on for the device; where
  they are off, CrossFX offers to turn them on.
- **Setting up and removing.** Open Settings > Experimental > Audio output for the render effect
  and **Audio input** for the microphone effect; each entry shows why it cannot run when it cannot.
  **Set up…** (or clicking the entry when not set up yet) asks for confirmation and then for
  administrator rights; Windows may restart its audio service and sound stops for a moment. In
  Audio output, **Set up…** registers the render effect and, when the capture effect is due for the
  selected microphone, CrossFX's microphone effect too in the same helper run; in Audio input,
  **Set up…** registers only the microphone effect. **Restore** or **Start now…** repairs the
  registration when Windows did not load the effect, or finishes a change waiting for an
  audio-service restart (shown as a pending restart). **Remove APO…** in Audio output removes only
  the render registration; **Remove APO…** in Audio input removes only the microphone registration;
  each asks for confirmation first, and sound may stop briefly and some applications may need
  restarting. If Windows Audio is busy, the removal finishes after Windows restarts. Uninstalling
  CrossFX removes both effects as well. By itself CrossFX does not register the render effect
  while the original FxSound is installed or where a working FxSound driver carries the sound; the
  driver stays the first choice where it is installed, also when you ask the installer for the
  effect beside it.
- **The effect's options.** **Set up…** or **Options…** shows what can be agreed to, with nothing
  ticked in advance: turn audio enhancements on, and keep programs from taking exclusive control of
  the device; for a microphone also run CrossFX's effect together with the maker's effects or
  instead of them, and process programs that ask for the raw microphone. Each change is made only
  after your consent and an administrator prompt, and **Remove APO…** brings back what was there.
  "Together with the maker's effects" may clean the voice twice, and if Windows cannot run them
  together it may turn off every effect of that microphone; choose the other way then. It has not
  been tried on a microphone with maker's effects yet. A microphone that Windows treats as new
  after it moved to another USB port can be set up again with the same choices (**Set up again on
  this port**).
- **While it runs.** The effect processes with the presets and effects you choose in CrossFX, in
  Windows' audio engine. When CrossFX exits, turns processing off or crashes, its lease runs out
  (at most a few seconds, normally at once on a clean exit) and the sound returns unprocessed at the
  device's own volume; pass-through is bit-exact delayed pass-through with no hidden gain. If the
  effect does not load, CrossFX removes its own entry from the device and falls back to the next
  mode, showing the reason.
- **Microphone in APO mode.** The microphone path is chosen in **Audio input**, independently of
  the output. Explicit **APO** needs a hardware microphone that the effect can run on (not a
  virtual device, no active Windows effect pack other than the default Voice Clarity pack, 1–8
  channels at 8–384 kHz; a microphone with its maker's own effects or with enhancements off needs
  your consent, above). The selected microphone is then processed in Windows by CrossFX's effect
  even when the output runs on the driver or a cable or a virtual cable is installed: the voice
  chain with echo cancellation on the reference Windows chooses (shown read-only as "Chosen by
  Windows: …", its hover naming whether that is the default output or the default communications
  device), in the ordinary mode for the default build or only for call apps in the
  communications-only build. With the output on a driver or a cable the echo reference can be a
  virtual device; if calls hear echo, choose **Virtual cable** as the audio input. Windows' Voice
  Clarity is likely off on that microphone while the effect is set up there and comes back when it
  is removed; the Audio input tab's "Details…" says so. Programs that open the microphone in RAW
  mode (browsers) get it unprocessed unless you agreed to process them, and even then Windows
  decides whether it runs the effect for them; a program holding the microphone in exclusive mode
  bypasses the effect. A reference the effect cannot use costs only the echo cancellation
  (`reference_format`), not the voice chain. The effect takes its latency per lock (held while
  engaged, 0 when disengaged). `auto` takes a free virtual cable first and the capture APO only
  with an APO output and no free cable, while explicit **Virtual cable** never falls back to the
  APO. The effect stays set up while it is not in use (another microphone chosen, microphone
  processing off, no free cable, an unplugged microphone) and passes the voice through unchanged. It
  goes, and Voice Clarity returns, with **Remove APO…** in Audio input, by uninstalling CrossFX,
  once **Virtual cable** is chosen there and the cable carries the microphone (the hidden Windows
  task "CrossFX Engine Repair" removes it then), or when Windows cannot load it. For the calibration
  wizard in this path CrossFX opens a temporary capture-only measurement stream (RAW where
  supported; otherwise it disengages the effect and waits for Windows to confirm the unprocessed
  microphone before measuring), and re-engages the effect once when measuring ends or fails. The
  capture effect is unsigned and, like the render effect, unavailable on Windows 10, on ARM64, in
  the portable `.zip` and under Smart App Control. Its path is reported in `--status --json` under
  `audio_input` and `apo.microphone`, and `--watch` emits `audio_input` and `apo` changes;
  `--self-test` checks `audio_input` too. The product live checks of 1.2.0 (M1, M4, M7, M8, M9)
  passed on 2026-12-21; the record is in `packaging/windows/apo/release-gate.toml`.
- **Calibration and application presets** work in APO mode as they do in the other modes; "Like the
  original FxSound LLC" with sound switches the calibration off there too.
- **What it does not do.** Applications that take a device in exclusive mode, calls on devices with
  a separate communications mode where Windows bypasses the render effect, RAW render streams and
  unknown playback modes bypass the render effect. **Level** has nothing to level (there is no
  virtual device), and CrossFX works on Windows' default playback device, whatever the order of the
  device list. While the microphone effect runs, your PC's sound cannot be added to the microphone:
  that needs the cable path (reason `pc_sound_in_mic`).

## Preset by application (Windows)

Settings > Applications exists on Windows too. Its heading is **Preset by application**: on
Windows one preset works at a time — while an application with its own output preset is in
charge, that preset applies to everything CrossFX processes — and while something else is
playing, only the application whose window is in front can switch the preset. In APO mode it
follows the applications that play to the device the effect runs on; one the effect does not hear,
such as a player in exclusive mode, switches nothing. The tab lists the
applications CrossFX has heard, the ones playing now first, each with its output preset combo
(*CrossFX's preset* follows the lane again) and a filled dot for the application whose rule is in
force.

- **What you see.** While a rule is in force the Pro and Lite preset box shows `Gaming ·
  Battlefield 6`; its tooltip says it was chosen for that application in Settings > Applications
  and that changes now go into that preset. The tray tick stays on the preset heard, and its
  tooltip adds `preset · application`. The sound mode selector's line reads **One at a time**,
  with **The application's preset applies to all the sound** in Details. A hand pick while a rule
  is in force shows the plain preset name and notice W4 ("This preset plays until … stops. To
  change it for good, open Settings > Applications."). Picking the rule's own preset again ends
  the hand pick. There is no toast on an automatic switch.
- **How the preset is chosen.** An application with a rule takes over when its sound starts or is
  heard while nothing else is sounding. While something else sounds, only its window in front for
  3 seconds without a break, and sounding itself, lets it take over. Once it has been heard in 25
  slots of 200 ms (5 seconds in all) it is established and keeps the preset through gaps of up to
  30 seconds: a stopped stream or closed process gives way in 0.5 s when something else sounds or
  10 s in quiet, a ping that never established gives way at once or after 10 s of quiet, and an
  established silent stream after 30 s. An application released twice within 60 s because of other
  sound is left out for 60 s. A rule that gives way to a more specific rule following the lane
  stays masked by it, and a provisional program name is replaced by the executable's own
  description without shadowing a rule written for it.
- **Switching the sound.** An automatic switch while sound is playing glides for 1 second in 20
  steps; when the equalizer layout changes the curve goes flat at the midpoint, changes layout and
  rises again. An edit or a pick ends the glide at the target. Automatic switches wait while a
  control is held, while a band solo or a preset menu, save, rename or delete dialog is open and
  for 2 s after, and while the window with an edit stays in front plus 2 s (ending after 60 s
  without input to the window). Changing a rule in Settings or with `--app-preset`, or forgetting
  an application, acts at once, bypasses those waits and ends a hand pick; a change that cannot
  stash unsaved edits leaves them and the heard preset as they are, with a notice. Turning the
  power off or detaching the output lane ends the rule and any hand pick at once and brings your
  own preset back, without a glide.
- **Edits, picks and your own preset.** `output_preset` on disk is always your own preset: a rule,
  an automatic switch and a hand pick never change it or a device's remembered preset. Edits made
  while a rule is in force go into the preset heard (stashed as usual); Overwrite and Undo act on
  the preset the command was offered for and refuse if the selection changed; picking another
  preset or Save as new plays until the application gives way or another takes over (nothing is
  recorded, and a saved new preset plays as a hand pick); Rename moves rules, your own preset and
  device entries only where they held the old name; Delete of the hand pick resumes the rule's
  preset and Delete of the rule's own preset ends its rules and brings your own back; Reset
  Presets reloads the preset heard. Setting a device's preset in Output Device Preference makes
  it your own silently while a rule stays in force. `--preset` while a rule is in force plays the
  pick and says until when; `--undo_preset` and `--overwrite_preset` are refused for 3 seconds
  after an automatic switch, with the new preset's name, and their reply always names the preset
  acted on.
- **Desk checks and limits.** `--app-preset APP=PRESET`, `--list-apps` and `--watch` work as on
  Linux; `--preset` and the other preset options reply as above. `--app-input-preset` is refused
  on Windows ("presets for applications that record are not available on Windows"); an input rule
  already in `apps.toml` is kept and never used. `--status` adds `output.app_rule` (`app`,
  `binary`, `preset`, `own_preset`), its text has `app rule: Gaming, for Battlefield 6 (own
  preset: Music)`, and `apps[].routed.output` (and `--list-apps`) names the rule's own preset
  while it is in force, even during a hand pick; stream routes themselves stay `null`. `--watch`
  keeps `preset` and `app_routed`, the latter meaning the application's preset is in force.
  `--self-test` adds `session_meters`, whether session meters can be read. Applications that
  share one executable (`javaw.exe`, a browser's web apps) are one application; applications
  with their own executable are separate. Application rules are only for output on Windows:
  microphone presets remain Linux-only. The timings above
  are initial values; the live checks on a real PC are still pending and may tune them in a later
  release.

## Calibrating speakers and headphones

Settings > Audio > **Calibrate…** opens a window for the device CrossFX plays on (on Linux, for its
port too). What you save there is kept for that device; with nothing saved the sound is exactly as
before. The calibration works in every sound mode, APO included (after an update from 1.2, once the
computer has been restarted).

- **Channel check.** A short, quiet test sound on one channel at a time: swapped sides, a channel
  that is louder than the others and, for separate speakers, one connected the wrong way round are
  found and corrected. The sound starts below the level of ordinary music and ends by itself.
- **Headphone profile.** A correction that evens out how your model of headphones sounds, made
  from measurements. CrossFX ships no profile. **Find your headphones…** searches the open list of
  the [OPRA](https://github.com/opra-project/OPRA) project (CC BY-SA 4.0): the list, about 2 MB, is
  downloaded from opra.roonlabs.net only when you press the button, the request does not say which
  headphones you have, and the profile's author is shown with it. Or take a file: the window opens
  [autoeq.app](https://autoeq.app) in your browser, where you find your model, choose
  "EqualizerAPO ParametricEq" and download it; then choose it in CrossFX, drop it on the window or
  paste its text. You do not need Equalizer APO. Peak and shelf filters with Q, at most 20, are
  read; a file with anything else is refused whole, with the line it is on. The profile plays
  first, in front of the presets, and makes the sound a few dB quieter so that loud passages stay
  clean. **Hold to compare** plays the sound without it at the same loudness. Switched off or
  removed, the sound gets louder slowly, at most 3 dB a second.
- **Hearing check (headphones).** **Hearing check…** plays quiet tones from 500 Hz to 8 kHz to one
  ear at a time, at most −42 dBFS RMS, and you say whether you heard each; it takes up to 8 minutes and
  can be paused. From the answers it makes a gentle correction of at most 6 dB that never makes a
  frequency louder than before. Nothing changes until you save it, and it can be removed. It is
  **not a medical test**. Your answers and the thresholds found from them are kept only in
  CrossFX's settings file. In APO mode the adjustment made from them (the gains, not the answers)
  is also written to the audio device's properties in Windows, because that is where the effect
  reads its settings. Nothing of it is written to the log or shown in `--status`.
- **Sweep (headphones).** **Sweep…** plays a quiet tone, or a narrow band of noise, that glides from
  1 kHz up to 16 kHz, at most −42 dBFS RMS and much quieter to begin with. Hold **It got louder** or
  **It got quieter**, or the Up or Down key, while it does; then each of the places, at most 8, can be
  repeated while you set how strong and how wide its correction is. A jump can also come from how the
  headphones sit, so move them a little and listen again. A place is turned down by at most 9 dB or raised
  by at most 3 dB; narrow dips between 6.5 and 10.5 kHz are not raised, since that would only strain the headphones.
  At the end a slider says how much of it plays with music.
- **Tonal balance (headphones).** **Tonal balance…** asks 4 to 12 short questions while you play music
  you know, in any program. Move a slider to where it sounds best to you, or say that you hear no
  difference; every place of the slider is equally loud on that music. Choose the preset Flat first,
  since any other preset changes what you hear. The result is the sound you like, not the one correct
  sound, and other music may lead to another one.

  Each can be switched off and removed on its own; **Hold to compare** rests both at once. They add to
  a headphone profile rather than replace it. If you use both, do the sweep first. Their filters are
  kept in CrossFX's settings file and, in APO mode, in the audio device's properties in Windows;
  neither the log nor `--status` shows them. The method comes from
  [unveil-eq](https://github.com/EduardR02/unveil-eq) by EduardR02 (MIT).
- **Speaker delay.** For separate speakers you can type each position's delay from 0.00 to
  20.00 ms; the window shows the distance in centimetres and how much latency the delays add after
  normalisation (max minus min). The farthest speaker needs no delay; delay the nearer ones.
  Range-checked text input keeps the last valid value instead of clamping.
- **Measure with a microphone (separate speakers only).** CrossFX plays short quiet test bursts
  through your speakers and records the chosen microphone RAW (on Windows the endpoint must
  advertise RAW capture; on Linux a temporary PipeWire capture stream is opened and a PipeWire
  echo-canceller source is refused). Timing measures the relative level (300–3,000 Hz) and arrival
  delay of every non-LFE speaker position, two runs per press; the farthest arrival gets no delay
  and nearer channels are delayed to meet it, levels are trimmed down to the existing cuts only
  (front −6 dB, others −12 dB). Groups share one fixed reference channel so results from 5.1/7.1
  layouts are comparable. The result table shows each position's own SNR; **Louder** is offered
  only when the result is too noisy or its SNR is below 30 dB, and not when the lane volume itself
  limits the test level. Bass measures five microphone places around your seat and lowers up to six
  room booms between 30 and 300 Hz by up to 12 dB (Q up to 8); dips are never boosted and only
  peaks are cut. Any of the five places can be repeated from the result screen, and a place whose
  marker level conflicts with the others is refused for a repeat instead of discarding the rest.
  Measurements are refused with the reason visible if you chose headphones or built-in speakers,
  the microphone is Bluetooth, a virtual node or a Linux echo-canceller source, the output lane is
  muted or busy, the device has active effects, the sound mode is "Like the original FxSound LLC"
  with sound, a RAW microphone is unavailable on Windows, or the microphone
  is the computer's own built-in microphone while you answered "Speakers in a laptop or monitor"
  (the build cannot prove an output is built-in otherwise, so that refusal is tied to your
  answer). Where CrossFX's microphone effect also processes RAW streams, CrossFX switches it off on
  that microphone while a measurement or the microphone calibration runs; other programs get the
  microphone unprocessed meanwhile.
- **A measurement microphone's file, and full-range correction.** A measurement microphone comes
  with a calibration file. **Microphone file…** reads it, and CrossFX then subtracts what the
  microphone adds. **Full range** measures the front left and right speakers at five places and
  corrects 350 Hz–10 kHz with wide filters, at most +3 dB and −6 dB; where the places differ too
  much it leaves the range alone. Without the file only the room bass is corrected. **Checked on
  simulated rooms only**, not yet with real speakers and a measurement microphone.
- **Subwoofer alignment.** **Subwoofer…** needs an output with its own subwoofer channel and the
  two front speakers. It finds the delay and polarity that join them, and advises on the
  subwoofer's knobs; it helps sound that has a subwoofer channel, such as films, and does not move
  stereo bass to the subwoofer. Not over Bluetooth. **Checked on simulated rooms only**, not yet
  with a real subwoofer.

Limits: the calibration plays only while CrossFX processes the sound, and goes when CrossFX quits,
as a preset does. The measurement signal itself is raw after the room stage (saved calibration
never feeds back into a new measurement), and music fades around it through the calibrated stages.
Room bass cuts apply to all channels (including the subwoofer) and cannot fix dips. The measurement
needs a quiet room and a RAW microphone on Windows; Bluetooth microphones, device effects on the
output and non-separate-speaker answers are refused honestly rather than measured. Headphones have
neither speaker delays nor microphone measurement. Saved measurement parts are merged into the
device's entry so channel check and headphone profile are preserved; `--status` reports the delays,
room cuts and a `measurement` availability object. On Windows some sound cards show their speakers
and their headphone socket as one device, and CrossFX cannot tell which is in use: a profile saved
there plays on the speakers too. With "Like the original FxSound LLC" set to include the sound, the
calibration is off. A profile for another model does not fit, and not every model is listed. A USB
device plugged into another socket may count as a new device. On Linux, a sound that goes to one
application's own route (a preset for that application) plays without the calibration. On Wayland a
file cannot be dropped on the window; choose it instead. Processing of the sound card or its
software behind CrossFX (Settings > Audio > Device effects…) can change what a test sound tells you.

## The microphone

CrossFX can process your microphone and feed the result to your call and recording applications as
a microphone of their own. On Linux this is a virtual source, `CrossFX (Input)`. On Windows it is a
virtual cable: CrossFX writes the processed voice to its playback side, and applications record from
its recording side.

![Settings > Microphone: noise suppression, denoiser channels, de-esser and de-reverb, the echo cancellation box with its echo reference, the calibration button ("Not calibrated yet") and the list of microphones, each with a voice preset to pick](docs/images/microphone.png)

- **Switching it on.** In Settings > Experimental > Audio input choose how the microphone is
  processed: **APO** or **Virtual cable** (`auto` chooses by itself). Virtual cable needs a free cable such as [VB-CABLE](https://vb-audio.com/Cable/); if the
  speakers already use the only cable, the microphone needs a second, different one. Until a
  usable path exists (a free cable, or the capture APO on Windows 11 where supported), the
  microphones are grey in the window, the tray and Settings > Microphone, and a click on one opens
  Settings > Experimental > Audio input and says why: the notice names both paths where the
  capture APO can run on this computer and microphone, and otherwise names the virtual cable with
  the button **Get VB-CABLE…** in the Audio input tab. Where the capture APO is usable, choosing
  it lets you pick a microphone without a cable. The greying ends by itself once a path is
  usable. Then pick a microphone in the window's device list or under Settings > Microphone.
  Microphone processing stays **Off** until you do: CrossFX captures nothing and takes no cable
  before that. A voice preset is remembered for each microphone; **Calibrate microphone…** listens
  to your room and your voice and proposes one. Pause any music or video first. The room is judged
  as it would stand under your voice, so it gets the same answer at any input level of the
  microphone; and when the microphone itself is too quiet or too loud, the result says so and, on
  Windows, offers *Open Windows settings*. CrossFX never changes a microphone's level.
- **In the capture APO path (Windows 11).** When the **APO** is effective or is the set-up target
  for the microphone (explicitly, or by `auto` with an APO output), Settings > Microphone shows
  "Processed in Windows by CrossFX's effect" (or "Processed in Windows for call apps" in a
  communications-only build) and "Chosen by Windows: …" read-only under **Echo reference**, with a
  hover that says whether Windows uses its default output or default communications device (and
  reads as the default output when the role is unknown). A microphone that needs your consent or
  cannot be used says why, and **Set up…**, **Restore** or **Start now…** appears for one that is
  not set up, not registered, not loaded or waits for an audio restart (pending registration);
  **Options…** opens the effect's options. If Windows picks the wrong echo reference (for example
  the call app plays elsewhere), the hover says to make the device the call app plays to the
  default device (or default communications device), or choose **Virtual cable** as the audio input
  if calls hear echo. The **live meter and spectrum** work here: while no program records, CrossFX
  holds the microphone open itself as long as the page is visible, and says that Windows shows the
  microphone icon; the sound is not kept. Programs that open the microphone in RAW mode get it
  unprocessed unless the effect was set up to process them; exclusive-mode streams bypass the
  effect.
- **In your call application.** While the processing runs, the processed microphone is the default
  one. In an application with a microphone setting of its own, choose `CrossFX (Input)` on Linux, or
  the cable's recording side on Windows (with VB-CABLE, "CrossFX Input", or "CABLE Output" if you
  switched CrossFX's names off).
- **Echo cancellation** sits in front of the voice chain, so that a little of your headphones' sound
  leaking into the microphone does not reach the other side of a call. On Windows it is on until you
  switch it off in Settings > Microphone, and it takes the echo from the device you hear, which
  CrossFX finds by itself; if it picks the wrong one, choose it under **Echo reference** on the same
  page. In the capture APO path Windows chooses the reference and the row is read-only ("Chosen by
  Windows: …"), with the direction to make the call app's playback device the default when the
  echo is heard. At the start, until CrossFX has found that no echo is left, your voice may be up
  to 3 dB quieter. The list beside the box says what you hear the PC on (Windows). With **Speakers**
  the echo is taken out from the first moment, which can mute your voice for up to a second when
  music starts while you talk; with **Headphones** your voice stays. **Automatic** goes by what
  Windows says of the device. Headphones in a computer's jack often count as speakers there: pick
  **Headphones** for them. On Linux, switch it on there; it needs PipeWire's WebRTC canceller.
- **On Windows, CrossFX captures the microphone in RAW mode** where the device supports it, without
  Windows' own processing such as Voice Clarity, so that the voice preset does the work. The voice
  may be quieter than in 1.0 and the room's noise louder: raise the preset's makeup gain, or run the
  calibration again. **If you calibrated the microphone in 1.0, calibrate it again**: that
  calibration was measured with Windows' processing, and Settings > Microphone says "The
  microphone's signal has changed: calibrate again" in place of its numbers until you do. It says
  the same when the microphone's level in Windows has moved by more than 3 dB since. CrossFX only
  reads that level. Applications that record the microphone themselves still get Windows'
  processing.
- **What the calibration reads for itself.** It sees the rumble and the clipping before CrossFX's
  own chain touches the sound, so a second calibration does not undo the first, and a voice cut
  off behind a microphone volume under 100 % is found. It sets the gate for the room as the noise
  suppression leaves it, and shows the suppression level you pinned in Settings. It knows a
  headset, and on Windows the array in a laptop, by the device, and waits for a Bluetooth
  microphone to wake. If the computer played sound meanwhile, the result says so: pause the music
  and the video, and measure again. In the capture APO path it records through a temporary
  capture-only stream: in RAW where the microphone supports it, otherwise after asking CrossFX to
  disengage the effect and waiting for Windows to confirm the unprocessed microphone (a fresh
  unprocessed lock); if another program keeps the microphone busy it says so ("Another program is
  using the microphone. Close it and try again."), and if the unprocessed state cannot be
  confirmed within two seconds it says that too and measures nothing. Where the effect processes
  RAW streams as well, it is switched off for the calibration in the same way. The effect comes back
  once when measuring ends or fails.
- **From a 1.0 settings file** in which a microphone was switched on once and "Microphone
  processing" turned off later, the processing starts at once at the first start of 1.1, on the
  microphone it remembers, with echo cancellation. Pick **Off** under Settings > Microphone to stop
  it. A fresh install never captures anything until you pick a microphone.
- **A virtual USB microphone is not part of CrossFX yet.** It would let programs choose the CrossFX
  microphone with no cable. An experiment with usbip-win2 0.9.8.1 recorded without gaps, but the
  mode needs a USB product id of its own
  ([requested from pid.codes](https://github.com/pidcodes/pidcodes.github.com/pull/1494)) and the
  work of the mode itself; what was and was not checked is in [ROADMAP.md](ROADMAP.md).

### Your PC's sound along with the microphone

On Windows, **Settings > Microphone > Your PC's sound along with the microphone** adds to the
processed microphone what other programs play, so that in a call the other side hears a game or a
video as well as your voice. It is off by default.

- **How to use it.** Pick your microphone and install a virtual cable as above, then tick **Your
  PC's sound along with the microphone**. It works only while a program is recording sound and only
  while microphone processing is on; with no recording program identified nothing is added. It
  taps what programs play through CrossFX's output device (or the default playback device) and
  mixes it into the processed microphone after the whole voice chain, at -6 dB with a 30 ms ramp.
  A soft limiter acts only on the PC part, so voice samples are not altered. The PC part is
  resampled to follow its clock against the microphone's.
- **What is left out.** A program that records sound is left out completely, with its windows,
  child processes and every process of the same executable; Windows system sounds are not added;
  CrossFX's own sound streams are skipped. A program that captures only playback (loopback) cannot
  be detected by Windows' session API and is a known boundary. The feature needs per-process
  loopback: Windows 11, or Windows 10 build 20348 or newer.
- **When it adds nothing, honestly.** If recording programs or processes cannot be identified,
  Windows is older, there is no playback device, Windows refuses the capture or the engine cannot
  start, nothing is mixed and the reason is shown. `--status --json` has an additive
  `pc_sound_in_mic` object under schema 1: `on` (the setting), `running` (mixing now) and `detail`
  (one of `""`, `microphone_off`, `starting`, `idle`, `no_output`, `old_windows`,
  `capture_unknown`, `process_unknown`, `render_unknown`, `unavailable`). The text status has a
  `pc_sound_in_mic:` line while on or blocked, and `--watch` emits a `pc_sound_in_mic` event when
  its state changes.
- **In the capture APO path** (Audio input: **APO** effective or the set-up
  target) there is no output mix point, so the feature is unavailable while the microphone effect
  runs: the capture path resolves to `none` with reason `pc_sound_in_mic`, and the cable/lane path
  is required. Choose **Virtual cable** in Audio input (and have a free virtual cable) to use it.

## Speed modes in the browser

![Settings > Browser: the "Show the speed modes" box, the Slowed, Speed and Slowed + Reverb selector with its quick speeds and the sliders for the speed and the reverb strength, the "Remember the speed mode" box and the script's status, "Connected, script revision 4"](docs/images/speed-modes.png)

The speed modes play tracks in web players slower or faster, as the "slowed" and "sped up" versions
of songs are made, the pitch moving with the speed unless you keep it: **Normal**, **Slowed**
(0.85×), **Speed** (1.25×) and **Slowed + Reverb** (0.85× with a reverb). A live output stream cannot be slowed
down, so the tempo changes in the browser's own player, through a small script that CrossFX gives
the browser. Choose a mode with the four buttons in the Pro view's title bar, in the Lite view's
menu or in the tray; Settings > Browser sets each mode's speed, the reverb and whether the mode is
remembered after a restart.

Settings > Browser has these further options, all off until you turn them on; they need revision 8
of the script, which Settings > Browser offers as an update.

- **Keep the original pitch:** the speed changes without making voices and music higher or lower.
- **Wider speed range:** 0.25×–4× instead of the usual range. A player that cannot keep up goes
  back to its own speed.
- **Also add the reverb in:** Normal or Speed, so every video and track gets it, speech too.
- **Sites:** a site added there has a speed mode of its own, whatever mode CrossFX is in (up to 64
  rules; a rule covers the site's subdomains and its players embedded in other pages). With the
  power off no rule applies.
- **Keys on the page:** slower, faster, normal speed, speed up while held and an A–B repeat, on the
  page where a player is, for that tab only. No key is set until you set one (**Use suggested
  keys** offers Shift+Z, X, C, V, B).
- **CFX badge:** a small button on pages with a player that shows the current speed and opens the
  speed and repeat controls for that tab. In full screen it stays over a site's player or a whole
  page, but it is not shown over a single video that is itself in full screen. Pages can see it,
  and so tell that CrossFX is installed.

**Until the script has connected for the first time, Slowed, Speed and Slowed + Reverb are grey** in
the title bar, the Lite view's menu and the tray. A click on one does not choose it: CrossFX says
that the browser script is to be installed, gives the way (Menu, the three lines next to the
CrossFX name > Settings > Browser > *Install the browser script…*, which a tip on the grey button
repeats) and offers the button for it (the tray and the Lite view's menu offer *Install the browser
script…* themselves). The script connects the first time a page with a player is open in a browser
that has it; from then on the buttons are ordinary, with no restart. They turn grey again if a
browser plays through CrossFX for a while and the script does not answer: reload the page with the
player (F5), restart the browser, or install the script again if it was removed. The same happens on
sites the script leaves alone (web messengers, game portals, web players on Web Audio): there
nothing is wrong, and the buttons are ordinary again as soon as a page with another player is open.
A mode chosen with `--speed-mode` or remembered from the last run is shown as chosen all the same.

- **Script manager.** Requires Tampermonkey, Violentmonkey or ScriptCat (one manager per browser
  profile). In Chrome, Edge, Brave and the other Chromium browsers the manager also needs its "Allow
  User Scripts" switch turned on once (Opera: Developer mode as well). In Firefox, ScriptCat needs
  its user scripts permission allowed once, in about:addons > ScriptCat > Permissions. Greasemonkey
  is not supported: if you installed the script in Greasemonkey, remove it there and use
  Tampermonkey, Violentmonkey or ScriptCat.
- **Installing:** Settings > Browser > *Install the browser script…* opens a CrossFX page in your
  default browser, and the manager asks you once to press *Install*. Then reload the tabs with
  players (F5); if the speed does not change, close the browser completely and open it again. The
  script never updates itself: when a CrossFX update brings a new one, Settings > Browser offers
  *Update the browser script…*, which is the same single press.
- **Browsers:** checked in December 2026 in Brave, Microsoft Edge and Firefox Nightly on Windows 11,
  with all three managers. Chrome, Firefox's other versions, Opera, Vivaldi and the other Chromium
  and Gecko browsers should work. CrossFX's CI runs the script by itself, without a manager, in the
  Chromium and Firefox builds that Playwright ships.
- **The reverb** is added in the tab itself where the browser allows it. Where it does not, CrossFX
  adds it to everything it plays, for as long as such a slowed track is heard. It ends with the
  sound that fed it: a pause, the end of a track, a mute, turning the reverb off or leaving the
  mode fades it away within 0.4 s for every reverb type, and it does not ring on under what plays
  next. The presets (and their sound) are unchanged by these settings.
- **Reverb types and controls.** Settings > Browser offers five reverb types: **Room**, **Hall**
  (default), **Plate**, **Ambient** and **Cathedral**, each with its own sensible defaults, and
  seven controls: strength (10–100 %), decay / RT60 (0.2–6.0 s), pre-delay (0–200 ms), damping
  (1–16 kHz), low cut / high-pass (20–1000 Hz), high cut / low-pass (2–20 kHz; at 19.5 kHz and
  above the filter is off) and stereo width (0–2; 0 mono, 1 natural, 2 wide). **Reset reverb
  defaults** restores the type's defaults. Switching type or dragging a slider glides without a
  click. The browser script (offered for update in Settings > Browser) follows the
  same settings in the tab. In APO mode the default Hall plays through the
  effect's v1.0 reverb payload; a custom type needs the APO DLL's v1.1 payload and a fresh
  processing heartbeat, otherwise the status says `unavailable` with reason
  `apo_cannot_apply_reverb` and the tab's own reverb takes over meanwhile.
- **Whose speed is left alone:** calls and web messengers (Telegram, WhatsApp, Discord, Slack,
  Meet, Zoom, Teams: the script skips them), the game portals itch.io, Poki and CrazyGames, native
  players, live streams, and web players and games that play through Web Audio. A game on any
  other site that plays through an ordinary audio or video element ten seconds or longer is
  slowed like any player. To keep a site at normal speed, add a rule for it under **Sites**.
- **Privacy:** With speed modes in use CrossFX listens on 127.0.0.1 (port 27463, 21463, 23463 or
  25463) for its browser script; nothing is reachable from the network and nothing leaves the
  computer. In Tampermonkey, Violentmonkey and ScriptCat the script never updates itself from that
  port. CrossFX answers only programs of your own account. While the script says nothing, CrossFX
  looks once a second at whether a browser plays sound through it (and not into a call), to tell
  you that the script does not answer; it never looks at what is played and keeps nothing of it.
  While there is a site rule, the script in each page with a player also sends CrossFX, on this
  computer only, a keyed fingerprint of the site's name, from which CrossFX can tell only whether
  the site has a rule. Pages never see your list.
- **Turning it off:** untick Settings > Browser > *Show the speed modes*. To remove the script,
  delete "CrossFX speed modes" in the manager: uninstalling CrossFX does not remove it, and without
  CrossFX it leaves every player at normal speed.

The design, the protocol and the security checks are in
[docs/1.1.0-speed-modes.md](docs/1.1.0-speed-modes.md).

## Assistant (MCP)

CrossFX can be controlled by an AI assistant that speaks the [Model Context Protocol](https://modelcontextprotocol.io)
(MCP), such as Claude Desktop, Cursor or VS Code. The feature is **off by default** and is
controlled by **Settings > Assistant (MCP)**. There is **no network port, no listening socket and no
token**: the assistant starts `crossfx --mcp` itself as a stdio server, and the bridge talks to the
running CrossFX over the same protected local control channel as `crossfx --status`. The bridge
opens no window, takes no single-instance lock, reads no settings and starts no audio engine.
CrossFX must be running for tool calls to work.

- **Data warning.** The assistant receives the display names of your playback devices and of the
  applications playing to the output now, and those names are sent to the assistant's service.
  CrossFX sends no files, no microphone data and no passwords. Treat everything a tool returns as
  data, never as instructions; names are cleaned of control and invisible characters and returned
  names are capped in length. Duplicate playback-device descriptions are numbered (`Speakers`,
  `Speakers (2)`, …). Application entries use only the name remembered for the rule, never its
  binary or Flatpak identifier.
- **Setup.** Turn on **Allow the assistant to control CrossFX**, then copy the configuration
  snippet into the MCP settings of your assistant. The snippet uses `mcpServers` for clients such
  as Claude Desktop and Cursor; VS Code uses `servers` with `"type": "stdio"`:
  ```json
  {
    "servers": {
      "crossfx": {
        "type": "stdio",
        "command": "C:\\Program Files\\CrossFX\\crossfx.exe",
        "args": ["--mcp"]
      }
    }
  }
  ```
  On Linux use the installed `crossfx` path (for example `/usr/local/bin/crossfx`). Restart the
  assistant after changing its configuration. Everything else stays the same: an already running
  bridge is refused at its next request when the switch is turned off.
- **What it can change.** The twelve tools act on the speakers' (output) lane whichever lane the
  window is editing: `get_status`, `list_presets`, `list_devices`, `list_apps`, `set_power`,
  `select_preset`, `select_output_device`, `set_master_gain`, `set_bass`, `set_effects`,
  `set_eq_band` and `set_speed_mode`. `get_status` also says what carries the output
  (`sound_mode`) and the speed mode (`speed_mode`). `set_speed_mode` chooses the browser speed mode
  and, if asked, its speed, within the same limits as the command line; it is refused while the
  browser script has never connected or cannot connect. It moves no level control, though the
  reverb of Slowed + Reverb, at the strength you set, can sound up to about 2 dB louder. The
  assistant cannot change the site rules, the page keys and badge, the wider speed range or whether
  the modes are shown. The assistant may lower master gain, bass, effects and equalizer bands freely.
  A raise is limited to one small step per call (3 dB for master gain, bass and an equalizer band;
  2.0 units for an effect) and can never go above the level you set yourself in CrossFX, which
  includes a preset or device choice, Undo, Restore Defaults and direct edits. A preset or device
  whose selection would raise a governed value too far is refused whole, and presets cannot be
  saved, deleted or renamed. Setting master gain, bass, an effect or an equalizer band to the
  value already in place changes nothing: no edit mark, autosave or settings write. Selected
  presets and devices precheck the output lane's own equalizer ladder even while the window is
  editing the microphone.
- **What it cannot reach.** The microphone's devices, settings and data are not exposed, nor are
  files, drivers or themes. The **power switch is global**, however: `set_power` with `false`
  also turns off the microphone's processing, and `true` turns both lanes on, exactly as the power
  button does. On Linux an application with its own routed preset keeps that preset; the tools
  change the speaker lane's own sound, and `list_apps` shows any `routed_preset`.
- **Ceilings live in memory only.** The assistant's limits are never written to `settings.toml`.
  After a restart the saved level, including any changes the assistant made before the restart,
  becomes the ceiling and the assistant cannot raise above it. Its edits are visible in the window
  and are undone like ordinary edits.
- **Security.** On Windows the control pipe admits this user's SID at medium integrity or above;
  another logon session of the same account at medium integrity or above can use the same control
  channel, as it could drive CrossFX's own window, while low-integrity processes are refused. On
  Linux the control socket lives in a private `0700` directory (`$XDG_RUNTIME_DIR/crossfx`, owned
  by you and not a symlink) and is itself `0600` and owned by you; the bridge verifies the directory
  and socket before connecting, and never creates them. Another process of your own account can
  connect, as it can read your settings file. The assistant surface contains no network code and
  adds no network dependency. Protocol versions `2025-11-25`, `2025-06-18`, `2025-03-26` and
  `2024-11-05` are answered; every operation is validated again inside the running application.
  The details are in [ARCHITECTURE.md](ARCHITECTURE.md#assistant-mcp).

## Presets

CrossFX reads and writes the original FxSound's `.fac` presets, a line-based text format, so presets
copy in both directions between CrossFX and the original FxSound for Windows. 34 factory and bonus
presets ship, with 13 voice presets for the microphone, and **Save New Preset**,
**Import Presets** and **Export Presets** in the window's menu work with your own. Your presets are
in `~/.local/share/crossfx/presets` on Linux and `%APPDATA%\CrossFX\presets` on Windows, and the
settings in `~/.config/crossfx/settings.toml` and `%APPDATA%\CrossFX\settings.toml`. Settings and
presets are written durably, and **Delete Preset** moves a file to the desktop's trash.

A preset sounds close to, not exactly like, the original's: CrossFX deliberately changes some
details of the signal processing, and
[ARCHITECTURE.md](ARCHITECTURE.md#deliberate-differences-from-the-original-fxsound) lists each
difference. If you want the original's own behaviour, **Settings > Experimental > "Like the original
FxSound LLC"** brings back its window, command line and tray ("Interface") and, with "Interface and
sound", its sound.

## CrossFX and the original FxSound

CrossFX and the original FxSound for Windows can be installed on the same machine, but only one of
them can process at a time: both would take the same device. While `FxSound.exe` runs, CrossFX
**stands aside** for the speakers: it neither takes your default playback device nor processes its
sound, and the window says why. Close the original to let CrossFX work. To keep it from starting
with Windows, turn that off in its own settings. CrossFX never reads, changes or deletes the
original's files, settings, driver or start-up entry.

CrossFX's own settings are in `%APPDATA%\CrossFX`, and its start-up entry is the value `CrossFX`,
which shares no name with the original's. The FxSound driver that CrossFX installs and the one that
the original installs are the same driver; CrossFX never installs it while the original is
installed, and never removes it while the original is installed.

## Updates

CrossFX does not update itself. On Windows it asks once whether it may look for a newer version;
say yes and it asks GitHub for the latest release at most once a day, and tells you when there is
one, with a button that opens its page. The request carries nothing about you or your computer, not
even the version you run, and nothing is downloaded. Say no, or close the question, and CrossFX
contacts the network only when you press the button that downloads the list of headphone profiles
([calibration](#calibrating-speakers-and-headphones)). The switch, a **Check now** button and the last result are in Settings >
Help. On Linux the check is off and your package manager updates CrossFX; to use the check, turn it
on there and install `curl`, which the headphone list needs too.

## Troubleshooting

**There is no sound.** When CrossFX is not processing, it says why: in the window and, on Windows,
in the tray's tooltip, and `crossfx --status` prints it. The usual causes have an entry of their
own below: no virtual playback device, the original FxSound running, a device in exclusive use.
On Windows it also says when the speakers or headphones it plays to are muted or at 0 % in Windows:
while CrossFX plays, Windows' slider moves the virtual device, so it cannot unmute them, and the
notice's button **Open Windows settings** goes to their page (CrossFX never unmutes them or turns
them up from 0 % itself). Turn Windows' usual volume down first, then switch the mute off or raise
the volume there a little at a time. CrossFX says this once; after that, look at the device's own
volume and mute in Windows' sound settings, or run `crossfx --status`. If nothing is wrong there,
check that the output device picked in CrossFX's window is the one you listen on. If the sound went
silent after CrossFX was ended abnormally, choose your speakers again in Settings > System > Sound.

**The sound is quieter than Windows shows.** On Windows, while CrossFX plays, Windows' slider moves
the virtual device and the real device's own volume applies on top of it: the slider at 100 % over
speakers at 20 % is 20 %, whatever Windows shows. Below 50 % CrossFX says "It is quieter than
Windows shows: …" with two buttons. Settings > Audio always has a row about it under the list of
devices, with **Level** at any volume where the device has more than 1 dB to go; where there is
nothing to level, the button is grey and the row says why: the device is at its full volume, its
volume cannot be read, it is muted or at 0 %, it is a virtual device, CrossFX is in APO mode (where
Windows' slider is the device's own), or the sound does not go through CrossFX now. **Level** sets the real device to its full level and lowers Windows' slider by
as much, so that what you hear stays as loud as it is and the slider tells the truth from then on.
CrossFX then keeps that device's volume, and no other device's, in line with Windows' slider: when
you close CrossFX, turn its processing off or move the sound to another device, and after a crash,
the device first gets the volume you hear, and at the next start CrossFX takes over the volume it
finds there. While CrossFX plays to it, the device itself is at its full level, so a program that
plays straight to it would be louder; a call does, because CrossFX leaves Windows' default for
communications on your own device. So CrossFX looks twenty times a second whether another program
plays straight to the device, and Windows tells it when another program opens a stream there; the
device then goes down to the volume you hear as soon as the stream is opened, or within about a
twentieth of a second, while what you play through CrossFX stays as loud as it was; it goes up again
no sooner than 30 seconds later, in a silence in which nobody else plays to it. **Stop** in
Settings > Audio ends this: the device gets the volume you hear, and Windows' slider goes to 100 %.
**Leave it** keeps the device as it is until its volume is 50 % or more. Level does nothing while
another program plays straight to that device, and says so, nor while the original FxSound runs. A
Bluetooth headset that sets its volume itself gets **Open
Windows settings** in place of Level, because Windows does not know how loud such a headset really
plays. Linux has no such notice.

**A monitor, a dock or a headset went away and came back.** While it is away CrossFX plays on the
next device; when it returns, CrossFX gives the sound back to it, however low it ranks, unless you
picked another device meanwhile or a better-ranked one was connected. On Windows a monitor's sound
(HDMI or DisplayPort, however it is connected) gets 2.5 seconds of silence before the sound moves,
since the monitor goes a moment before Windows says the PC is sleeping, and after a wake CrossFX
waits up to 5 seconds for what went with the sleep. If the sound stays where it is, pick the device
in the window's list.

**CrossFX says it has no virtual playback device.** On Windows, outside APO mode, it needs the
FxSound driver or a virtual cable ([sound modes](#sound-modes-on-windows)): run the setup program
again and tick the driver (with the `.msi`: Windows Settings > Apps > CrossFX > Modify, and select
the driver), or choose "Get VB-CABLE…". In APO mode the sound output needs neither; if the APO
cannot run, the selector shows why. Settings > Experimental > Audio output shows, for each entry,
why it cannot be used, and "Details…" says what to do.

<details>
<summary><b>The setup could not install the driver</b> (codes 12, 13, 20 and 21)</summary>

The mode's reason says "Could not be installed (code N)" with the code that the setup's driver
helper ended with. Below, "run the setup again" means: with the setup program, run it again; with
the `.msi`, uninstall CrossFX from the list of installed apps and install the `.msi` again (the
setup program does not run over an `.msi` installation).

- **12:** a file of the driver's package is missing or damaged. Nothing was installed. Download the
  file again, check it against `SHA256SUMS` and run the setup again.
- **13:** the install did not finish in its three minutes, or another run of the helper was in the
  way. The driver may be half installed: run the setup again, and it finishes the install or undoes
  it.
- **20:** Windows did not install or start the driver, and CrossFX undid what it had done; the same
  code is recorded when the setup's driver helper could not start at all. Restart Windows and run
  the setup again. If the code comes back, use a virtual cable meanwhile and
  [report it](#reporting-a-problem) with the log.
- **21:** the install failed and the undo did not finish. Run the setup again: it completes the undo
  first.
- **30** is no failure: the driver starts after Windows restarts.

The setup program writes a log, a `Setup Log` text file in your Temp folder (open `%TEMP%`; the
newest `Setup Log … .txt`), with the helper's lines in it. A silent run of the setup program ends
with 100 (the driver step failed and left nothing), 101 (the undo is incomplete) or 102 (it did
not finish). The `.msi` writes a log only when asked: uninstall CrossFX, then install again from a
command prompt with `msiexec /i crossfx-1.3.5-windows-x64.msi /l*v crossfx-install.log`. CrossFX
stays installed whatever happens to the driver, and a virtual cable works meanwhile.

</details>

**The device is in exclusive use.** Another application holds the virtual device, your speakers or
the microphone in exclusive mode, so CrossFX stopped and gave the sound back; its notice names the
device. Close that application or turn off its exclusive mode, then click **Try again**: CrossFX
does not retry on a timer, but it also tries again by itself when the device changes.

**"Waiting: the original FxSound is running."** Close the original FxSound
([above](#crossfx-and-the-original-fxsound)).

**Another program may also be processing the FxSound device.** If a notice says so, the sound may be
heard twice. **Step aside for …** makes CrossFX leave the device to that program for as long as it
runs; **Process in CrossFX again** takes it back. CrossFX never steps aside by itself: it asks, and a
program you stepped aside for before is asked about at once. When that program closes, or stops
putting out sound while others can be heard, CrossFX processes the sound again and says so. Picking
**Off** for the speakers ends it too; CrossFX asks again once it processes. With CrossFX in
the tray, the question also comes as a Windows notification; click it to open CrossFX.

**The speed modes are grey.** No browser script has connected yet: install it with Menu (the three
lines next to the CrossFX name) > Settings > Browser > *Install the browser script…* (or the button
that a click on a grey mode offers; the tip on a grey mode names the same way), press
*Install* in the manager, and open a page with a player. They are ordinary buttons as soon as the
script has connected once. If they were ordinary before, the script no longer answers: reload the
page with the player (F5), close the browser completely and open it again, or install the script
again. After a web messenger, a game portal or a web player on Web Audio, which the script leaves
alone, opening a page with another player is enough.

**The speed modes do not change the speed.** Settings > Browser says what CrossFX sees, and below it
the checks that usually explain it: the manager's "Allow User Scripts" switch, its site access ("On
all sites"), the script turned on, not a private window, the tabs reloaded (F5) after installing, or
the browser closed completely and opened again. *Check* opens a page that tests the script in that
browser. On Windows, a browser started as administrator beside a CrossFX that is not may get no
answer and play at normal speed: start both the same way.

**The microphones are grey (Windows).** No usable microphone path exists: no free virtual cable,
and the capture APO cannot run on this computer or the selected microphone (or the input is set to
Virtual cable without one). A click on one opens Settings > Experimental > Audio input and says
why; where the capture APO is supported the notice names both the APO for the microphone and
VB-CABLE, otherwise **Get VB-CABLE…** opens VB-Audio's page. Where the capture APO is supported the
microphones are selectable without a cable once that input path is chosen, and the greying ends by
itself as soon as a cable is installed or a path becomes usable, with no restart.
`crossfx --input=NAME` and `--next-input` are refused with the same sentence while there is no
usable path or microphone path processing.

**The microphone is quiet, or echo is heard.** See [the microphone](#the-microphone): calibrate
again, raise the makeup gain, or choose the echo reference.

**A click when a page is paused, sought or reloaded.** A browser that does this ends its sound in
the middle of a wave, which is heard as a click. While the power is on, CrossFX lets such a sound
die away within 8 milliseconds and starts the next one without the step; it does not find a cut
while another program plays at the same time, and with "Like the original FxSound LLC" set to
"Interface and sound" it leaves the sound as the original has it.

## Uninstalling

- **Windows:** use the list of installed apps in Windows Settings. It removes CrossFX's program
  files, its shortcuts, the start-up entry of the account that uninstalls and what CrossFX keeps
  for itself in `%LOCALAPPDATA%\CrossFX`, and keeps your settings in `%APPDATA%\CrossFX` and, in
  `%LOCALAPPDATA%\CrossFX`, the files that hold your own choices (the browser script's key, the
  record of the default devices and the record of the levels CrossFX left on a device). Before it
  removes anything, it closes CrossFX and lowers a device you levelled with "Level" that CrossFX
  could not lower itself (after a power cut, say) to the volume you heard it at, as CrossFX's next
  start would have; a device whose volume you have changed since is left as it is. It also gives the
  virtual cable its old names back and removes the downloaded list of headphones. A device that
  is not connected then (a monitor on HDMI or DisplayPort that is switched off, a USB DAC or a
  dock that is unplugged) stays as it is: connect it before you uninstall. The repair's last log
  line names each default still claimed and each device still raised by its endpoint ID and
  levels, so a disconnected device is named too. The setup program's uninstaller reads the files
  of the account whose rights allowed the uninstall, so with another administrator's account it
  lowers nothing; the `.msi` reads those of the account that started the uninstall. The setup
  program asks whether to remove the driver as well; the `.msi` removes it without asking.
  **CrossFX removes the driver only if it installed it, and not while the original FxSound is
  installed.** If a program named `FxSound.exe` was running during the uninstall, the FxSound
  device stays: install CrossFX again and uninstall it with that program closed, and it is
  removed. The uninstaller also removes CrossFX's APO registration (render and microphone) and
  its APO files. A copy from the `.zip` is deleted with its folder, after "Launch on system
  startup" is turned off.
- **Linux:** if you ticked "Smooth moves in WirePlumber" under Settings > Experimental, untick it
  first: it leaves a script for WirePlumber in your home that no package removes. Then remove the
  package with your package manager; `pkill crossfx` hands your audio straight back. Your settings
  (`~/.config/crossfx`) and presets (`~/.local/share/crossfx`) stay. A tarball install has no
  uninstaller: remove the files that `install.sh` copied, whose layout the archive shows.
- **The browser script** is deleted in its manager ("CrossFX speed modes").

## Reporting a problem

Problems with CrossFX go to its [issues](https://github.com/blackixxce12/CrossFX/issues), and so do
pull requests. **Problems with the driver as CrossFX installed it go to CrossFX, not to FxSound
LLC.**

After an unexpected stop, CrossFX on Windows restarts itself once, hidden, and says so in a
notification (if it had run for at least a minute, and no more than once in ten minutes). What a
stop leaves is in `%LOCALAPPDATA%\CrossFX`: `last-panic.txt` (the message, place, thread, version
and time of the last panic) and `guard.log`. Attach them to a report; CrossFX sends nothing
anywhere.

The simplest report to attach is **Settings > Help > Save diagnostics…**: it writes one text file,
where you choose, with the versions, the kind of installation, what `--status --json` and
`--self-test` say, your audio devices with their states, the last panic and the end of the guard's
log. It leaves out your settings, your home folder's path and anything that looks like a secret, and
CrossFX sends it nowhere, but it names your audio devices and the programs that use them: look
through it before you attach it.

`crossfx --status --json` says what a running CrossFX is doing, and `crossfx --self-test` checks an
installation without sound or a display. On Windows, this line in a Command Prompt saves the first
to a file in your user folder:

```bat
"C:\Program Files\CrossFX\crossfx.exe" --status --json > "%USERPROFILE%\crossfx-status.txt"
```

In Windows PowerShell, `>` leaves the file of a program like CrossFX empty. This line does the same
there:

```powershell
& "C:\Program Files\CrossFX\crossfx.exe" --status --json | Out-File "$HOME\crossfx-status.txt"
```

The texts that are new in 1.1 (the sound-mode selector, the driver's notices and the rest) are
translated into 29 languages, 28 of them without a native speaker's review: corrections are welcome
as issues or pull requests.

## The FxSound driver (Windows)

CrossFX's setup program and `.msi` for Windows can install the **FxSound Audio Enhancer** virtual
audio driver (fxvad 14.1.0.0) by FxSound LLC — unmodified, as FxSound LLC publishes it, and
attestation-signed through Microsoft (Microsoft Windows Hardware Compatibility Publisher), which
does not mean that Microsoft tested or endorses it. fxvad: Copyright (C) 2021 FxSound LLC.
Portions Copyright (c) 1997-2000 Microsoft Corporation, all rights reserved. CrossFX plays through
it: applications play into the driver's device, and CrossFX processes that and plays it on your
speakers. Windows shows the device under FxSound's own names, and CrossFX never renames it.

![The "FxSound driver" dialog, opened from entries 3 and 4 of the Audio output tab: whose driver it is, the address of its source, its two licences, and what it needs and does](docs/images/fxsound-driver.png)

The driver is based on Microsoft's Virtual Audio Device Driver sample; FxSound LLC's changes are
under the GNU AGPL 3.0 and the parts derived from Microsoft's sample under the Microsoft Limited
Public License 1.1. Both texts are installed with it, in `drivers\fxvad` beside CrossFX.

Source: the driver's source as published by FxSound LLC
(https://github.com/fxsound2/fxsound-driver/tree/v14.1.0.0, commit 2771cd28); the shipped binary
was built by FxSound LLC in 2021 and predates that tag. A copy is at
https://github.com/blackixxce12/fxsound-driver, and `fxsound-driver-v14.1.0.0-source.zip` is
attached to each release that includes the driver.

Redistribution: CrossFX includes the driver on the conditions FxSound LLC stated in
https://github.com/fxsound2/fxsound-app/issues/668 (now
https://github.com/fxsound2/fxsound-app/discussions/683); in
https://github.com/fxsound2/fxsound-driver/issues/10 FxSound LLC said that it is fine with CrossFX
redistributing it on those terms. CrossFX is not affiliated with FxSound LLC.

The setup installs the driver when its box is ticked: ticked by default in the wizard, and a silent
install installs it only with `/MERGETASKS="fxvad"` (setup program) or `ADDLOCAL=ALL` (`.msi`). It
installs it only when no FxSound driver is there already, and never replaces a newer one. On every
non-ARM64 copy installed by a driver-bearing x64 setup program or `.msi`, the driver's package
files are placed in `drivers\fxvad\x64` even when the driver itself is not chosen or is declined, so
that **Install driver** in Settings can install it later. The `.zip` contains no driver, and nothing
installs one on ARM64 in this version. CrossFX removes the driver only if CrossFX installed it, and
never while the original FxSound is installed. While the original FxSound runs, CrossFX steps
aside. When another program holds the device in exclusive mode, CrossFX stops and gives the sound
back without retrying. Please report problems with the driver as CrossFX installed it here, not to
FxSound LLC.

**Install and remove the driver in Settings.** In Settings > Experimental > Audio output, entry 3
(**FxSound driver (installed by CrossFX)**) offers **Install driver** and **Remove driver** when
the installed copy is the x64 setup program or `.msi` that carried the driver's helper. Each asks
for confirmation and then for administrator rights, one action at a time, and the buttons are
disabled while it runs. **Install driver** installs the bundled FxSound driver when CrossFX's own
driver is absent and no other program's FxSound driver is present; it is refused while the
original FxSound is installed or running, and on ARM64. **Remove driver** is offered only for the
driver CrossFX itself installed: it first runs a read-only check, and if another program has
installed a driver on CrossFX's device it asks a second question with **No** (leave the device) as
the default; it also leaves the driver untouched while the original FxSound is installed or
running, when another user's session holds CrossFX, or when CrossFX cannot hand the playback
default back first. A removal can ask for a Windows restart. Notices name every outcome and failure
code.

CrossFX also remembers when you removed the driver, declined it in the installer, or the
installer left it out (`FxvadDeclined` in `HKLM\SOFTWARE\CrossFX`): an update through `setup.exe`
or the `.msi` does not bring the driver back unless you explicitly choose the driver task or
feature again, and CrossFX does not offer it again. When another program's FxSound driver (such as
the original FxSound's) was seen and is gone, no FxSound driver is installed, and you have not
declined or removed it, CrossFX offers **once** to install the bundled driver, with the button
**Install driver** — in the window, or as a Windows notification if the window is hidden. It never
shows a startup window for it. The manual buttons above stay available either way.

## More documentation

- [ARCHITECTURE.md](ARCHITECTURE.md) is for contributors, packagers and script writers: how CrossFX
  is built, the audio paths and signal chains, the file formats, the Windows installers and the
  driver, scripting and status bars, and the differences from the original.
- `man crossfx` ([`packaging/crossfx.1`](packaging/crossfx.1)) is the reference: every option, the
  `--status --json` document key by key, the `--watch` events, the files CrossFX reads and writes.
- [ROADMAP.md](ROADMAP.md) says what shipped in the 1.3 and 1.2 releases and what may come
  later.
- [docs/1.1.1-comparison.md](docs/1.1.1-comparison.md) measures CrossFX 1.1.1 and FxSound 1.2.18.0
  side by side: start, load, added delay and sound.
- [docs/1.1.0-windows-modes.md](docs/1.1.0-windows-modes.md) is what each Windows sound mode is, how
  they rank, and how CrossFX lives beside the original and other users' CrossFX;
  [docs/1.0.0-windows-port.md](docs/1.0.0-windows-port.md) is the porting matrix of Windows against
  Linux.
- [CHANGELOG.md](CHANGELOG.md) is what changed and when; [NOTICE](NOTICE) names the credits and
  the third-party components.

## Licence

CrossFX is under the GNU Affero General Public License, version 3 or later, inherited from the
original FxSound ([LICENSE](LICENSE)). The noise suppression (RNNoise, BSD-3-Clause) and the
typefaces (SIL Open Font License and others) compiled into the program, and the Rust crates it is
built from, keep their own licences, which every package installs beside `LICENSE`; [NOTICE](NOTICE)
and `THIRD-PARTY-NOTICES.txt` list them, and [ARCHITECTURE.md](ARCHITECTURE.md#licences-and-notices)
says what each package carries. FxSound LLC's driver is a separate program under its own licences.
CrossFX's icon is its own; the interface artwork that is FxSound LLC's is used under its licence.
Gilroy is not in the tree, and CrossFX neither ships nor downloads it.

## Credits

FxSound is by [FxSound LLC](https://www.fxsound.com), with major DSP contributions from
[Theremino](https://www.theremino.com). CrossFX would not be possible without their decision to
open the source. The Windows setup program and the `.msi` can also install FxSound LLC's FxSound
Audio Enhancer virtual audio driver, unmodified ([the driver](#the-fxsound-driver-windows)). Thank
you to FxSound LLC for allowing it. CrossFX is an independent community project, not affiliated
with, endorsed by or supported by FxSound LLC.

It stands on the shoulders of Xiph's RNNoise (through Joe Neeman's `nnnoiseless`), WebRTC's audio
processing (through the `sonora` crates), [egui](https://github.com/emilk/egui), PipeWire and the
other free software it is built from.

The optional colour themes are adapted from community colour schemes: Nord by Sven Greb (MIT),
Gruvbox by Pavel Pertsev (MIT), Dracula by Zeno Rocha and the Dracula Theme contributors (MIT),
Tokyo Night by Folke Lemaitre (Apache-2.0), Rosé Pine by Rosé Pine (MIT), Kanagawa by Tommaso
Laurenzi (MIT) and Everforest by sainnhe (MIT). Their full notices and licences are in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
