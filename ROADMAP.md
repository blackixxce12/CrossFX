# Roadmap

What has shipped in CrossFX 1.2.2, 1.2.1 and 1.2.0, and what may come after them. It is a plan, not a
promise: there are no dates, and something that turns out not to work well is changed or left out.
What has already changed is in [CHANGELOG.md](CHANGELOG.md). Wishes and ideas are welcome as
[issues](https://github.com/blackixxce12/CrossFX/issues).

## CrossFX 1.2.2

### APO action buttons reachable below the rows (Windows)

Shipped in CrossFX 1.2.2: the chosen APO's panel and its primary action (Set up, Restore, Start now)
stay on the Audio output and Audio input tabs while the pointer moves below the rows, so moving
from the APO row to its button no longer replaces the button with another entry's panel. An APO
row waiting for a restart or reload is selectable on the Audio output tab as well. Presets and
their sound are unchanged.

## CrossFX 1.2.1

### Audio output and Audio input as two independent choices (Windows)

Shipped in CrossFX 1.2.1: Settings > Experimental now has two sub-tabs, **Audio output** (the four
sound modes: APO, Virtual cable, FxSound driver installed by CrossFX, FxSound driver installed
separately) and **Audio input** (CrossFX microphone (APO) or Virtual cable, with Choose
automatically as the default). The microphone path no longer follows the output mode: explicit
**CrossFX microphone (APO)** runs the capture effect on Windows 11 x64 even with a virtual cable
installed and whatever the output runs on; explicit **Virtual cable** uses a free cable (a second
one when the output claims the only one) and never falls back to the APO; `auto` keeps 1.2.0's
rule (a free cable first, the capture APO only with an APO output and no free cable). The Audio
input tab shows the path, honest reasons, seven detail lines, Details, Set up / Restore / Start
now and a capture-only Remove APO; the Audio output tab's Remove APO removes only the render
effect. The helper gained `register`/`repair --capture-only`, `remove --capture-only` and `remove
--render-only`; `--status --json` adds `audio_input` and `--watch` emits `audio_input`;
`--audio-input-mode=auto|apo|cable` sets the saved choice (`audio_input_mode` in `settings.toml`,
absent in older files and read as `auto`); `--self-test` adds `audio_input`. The microphone
notice now names both paths and opens Settings > Experimental > Audio input. Presets and their
sound are unchanged.

### Honest Install driver and Remove driver (Windows)

Shipped in CrossFX 1.2.1: a driver-bearing x64 setup or `.msi` always places the FxSound driver
package files in `drivers\fxvad\x64` (not on ARM64), even when the driver itself is not installed,
so **Install driver** is available later; **Install driver** appears in the Audio output panel
without hovering entry 3 where no mode runs and installing locally is possible. **Remove driver**
is offered only for CrossFX's own devnode, and both actions are blocked (and their buttons
hidden or disabled) while the original FxSound is installed or its process runs, using a reliable
process check. Another program's FxSound driver on entry 3 has its own reason and neutral remedy.
The licence-files line and notices describe the package placed even when the driver is not
chosen. Unchanged: the driver pin, its bytes, the owner-approved policy to never remove a driver
while the original FxSound is installed, and the FxSound LLC conditions.

## CrossFX 1.2.0

### APO mode: the effect inside Windows' audio engine (Windows 11)

CrossFX 1.2.0 includes **APO mode** on Windows 11 x64. CrossFX's own render effect runs inside
Windows' audio engine on the speakers or headphones you use: the sound output needs neither
FxSound LLC's driver nor a virtual cable, your speakers stay the default device, Windows' volume
slider is simply theirs, and the sound is processed at the rate your device is set to (16–192 kHz,
2–8 channels; the virtual device stops at 48 kHz). The driver stays the first choice where it is
installed; the effect steps in where there is none and can be chosen in Settings > Experimental >
Audio output (Audio mode in 1.2.0). The effect is unsigned, so Smart App Control blocks it and
CrossFX goes on with the driver or a cable. Exclusive-mode streams, calls on devices with a separate communications mode,
RAW render streams, unknown modes and unsupported formats play unprocessed; application presets
and speaker calibration are not available in APO render mode.

- **A microphone without a cable in APO mode.** On Windows 11 x64, without a virtual cable,
  CrossFX's capture effect ("CrossFX microphone") runs in Windows' audio engine on one selected
  eligible hardware microphone without its maker's own effects: the voice chain and WebRTC echo
  cancellation on the reference Windows chooses (read-only "Chosen by Windows: …"), RAW apps
  bypass it where supported, exclusive-mode streams bypass it, a wrong-format reference reports
  `reference_format`, there is no live microphone meter, Voice Clarity is likely off while it is
  set up and returns when the effect is removed, and the hidden task "CrossFX Engine Repair"
  removes the capture registration within about a minute once the microphone is no longer due.
  A virtual cable installed wins and keeps the microphone on its ordinary lane. Calibration of
  the voice chain works in this path through a temporary capture-only measurement stream; PC
  sound along with the microphone needs the cable/lane path. The capture release-gate rows
  (M1, M4, M7, M8, M9) passed the product capture-object live check on the owner's PC on
  2026-12-21; the live checks are recorded in `packaging/windows/apo/release-gate.toml`.

### Your PC's sound along with the microphone

Shipped on Windows in Settings > Microphone, off by default: CrossFX adds what other programs play
through CrossFX's output device (or the default playback device) to the processed microphone after
the whole voice chain, so that the other side hears a game or a video as well as your voice. With
no recording program identified nothing is mixed; while one records, per-process loopback
(Windows 11 or Windows 10 build 20348 and newer) leaves out the recording program, its windows,
child processes and every process of the same executable, and Windows system sounds are not added.
A loopback-only recorder stays a documented boundary. In the capture APO path the feature is
unavailable with reason `pc_sound_in_mic` (the cable/lane path carries it). Whether Windows ducks
the voice sent to VB-CABLE during a call is a separate live check that needs VB-CABLE installed.

### Preset by application on Windows

Shipped in CrossFX 1.2.0: **Preset by application** (design S) gives Windows one output preset at
a time that follows the application in charge and applies to everything CrossFX processes.
Settings > Applications lists the applications heard, each with an output preset combo; a rule
acts at once when changed, a hand pick while a rule is in force plays as an override with notice
W4, and an automatic switch while sound plays glides for 1 second. The preset box shows
`Gaming · Battlefield 6` with tooltip W3, the tray adds `preset · application`, and the sound mode
selector says **One at a time** (W7) and **The application's preset applies to all the sound**
(W8). `--app-preset`, `--list-apps`, `--status` (`output.app_rule`, `apps[].routed.output`) and
`--watch` work on Windows; `--app-input-preset` is refused there, programs that share one
executable are one application, and APO mode has no application presets. The chooser's timings —
window in front for 3 s, established after 5 s, 0.5/10/30 s releases — remain initial values; the
live checks on a real PC (design §11) are still pending.

### Calibration

Shipped in CrossFX 1.2.0: manual speaker delays (0–20 ms, with the added latency shown) and
microphone measurement of relative channel level and arrival delay (separate speakers only) plus
five-position room bass cuts (30–300 Hz, up to six cuts, cuts only). The limits are documented in
README and ARCHITECTURE: separate speakers only, no headphones, RAW microphone required on
Windows, APO render mode has no calibration in 1.2.0 (the measurement policy refuses with
`sound_mode_unsupported`; the microphone calibration wizard for the voice chain still works in
the capture APO path), no dips boosted, no subwoofer arrival measurement by microphone and no
full-range microphone correction without a calibrated microphone file. Presets and their sound
are unchanged.

### Themes, visualizer styles and festive effects

Shipped under Settings > Appearance: nine colour themes (Default, Nord, Gruvbox, Dracula, Tokyo
Night, Rosé Pine, Kanagawa, Everforest and CrossFX's own Christmas), with the community schemes'
authors and licences in README and `THIRD-PARTY-NOTICES.txt`; six visualizer styles (Classic,
Wave, Spectrum bars, Mirror pulse, LED matrix, Aurora); snowfall, a fairy-light garland and a
rainbow wordmark that animate only while sound is active or fading out and request no redraws in
silence; and Less motion, which disables the decorations and keeps Classic. Presets and their
sound are unchanged.

### Five reverbs and seven sliders

Shipped for Slowed + Reverb: Room, Hall, Plate, Ambient and Cathedral, each with its defaults and
seven controls (strength, RT60, pre-delay, damping, low cut, high cut, stereo width), a reset
button, click-free type/parameter gliding and a tail gone within 0.4 s for every type after
turning the reverb or mode off. The default Hall with nothing changed is bit-for-bit the 1.1 Hall;
presets are unchanged. The browser script moves to revision 7.

### Driver actions

Shipped in Settings > Experimental > Audio mode: **Install driver** and **Remove driver** for the
FxSound driver CrossFX installed, with confirmation, one administrator prompt, safe refusal while
the original FxSound is installed or running, protection of another program's driver (No keeps the
device by default), and one-time offer to install the bundled driver after another program's
FxSound driver is gone, never for users who declined or removed it. A removed or declined driver
is remembered (`FxvadDeclined`) and is not brought back by an update through `setup.exe` or the
`.msi` unless explicitly chosen again.

### Assistant (MCP)

Shipped in CrossFX 1.2.0: an opt-in bridge for AI assistants that speak the Model Context Protocol
under Settings > Assistant (MCP). `crossfx --mcp` is a local stdio server that reaches the running
CrossFX over its protected control channel, with no network port or token. Its eleven tools read
and adjust the output lane (speakers) and can lower freely; raises are capped per call and never
above the level the user set in CrossFX, with the ceiling kept only in memory. The microphone's
devices, settings and data are not exposed, while the power switch is global and also turns
microphone processing on or off. Device and program names shown to the assistant are sent to its
service, which the pane warns about directly.

## After 1.2.0 (1.2.x and later)

### A newer driver

A newer signed build of FxSound LLC's driver once it ships with the fixes reported in
[#10](https://github.com/fxsound2/fxsound-driver/issues/10) and
[#12](https://github.com/fxsound2/fxsound-driver/issues/12): bump the pin, reset the release gate
and run the driver checks in CI again.

### APO calibration and speed-mode extras

- Calibration stages (speaker delays, room cuts, microphone measurement) inside APO render mode:
  not applied there in 1.2.0.
- Speed-mode extras requested from TestHydrogen, with no version promised: keep original pitch,
  per-site rules set only in CrossFX and respecting power-off, hotkeys and hold-to-speed (off by
  default, no Alt+←/Alt+→), a panel and CFX badge on the page, A–B repeat, speeds 0.25–4× and
  reverb at normal and fast speeds (which changes the earlier Slowed-only reverb answer).

### More calibration

Left for later: a hearing test (K4), a calibrated-microphone-file importer for full-range
correction, the AutoEq database download, and subwoofer alignment.

### Settings and dialogs in windows of their own

Planned for after 1.3.0. As in the original FxSound, Settings, preset import and export and the
questions CrossFX asks would open as separate windows, and so would CrossFX's own calibration
wizards and changelog. Today they are all drawn inside the main window, which grows to fit them.

- **Windows** comes first.
- **Linux** waits for a check on real hardware. On Hyprland with the NVIDIA driver a second window
  opened at the right size and stayed empty, and we have found no fix for that in egui, the toolkit
  CrossFX is drawn with, up to version 0.38.1. Two more faults of second windows on Wayland are open
  there: [#5145](https://github.com/emilk/egui/issues/5145), a freeze when the main window covers
  the second one, and [#9296](https://github.com/emilk/egui/issues/9296), an empty window left after
  closing. Until this works, the dialogs stay inside the main window there.

### A microphone without VB-CABLE: the virtual USB microphone (Windows)

Programs would simply choose the CrossFX microphone and hear the processed voice, with no virtual
cable. CrossFX would present a USB microphone over the open-source
[usbip-win2](https://github.com/vadimgrn/usbip-win2), whose driver Microsoft has signed. An
experiment with version 0.9.8.1 on one Windows 11 PC worked: recordings of 60 seconds had no gaps,
and the microphone came back after repeated connections and after a crash. It is not part of any
release. The code is in the
[experiment/usb-microphone](https://github.com/blackixxce12/CrossFX/tree/experiment/usb-microphone/crates/crossfx-usbmic)
branch.

What has to happen first:

- a USB product id of our own, requested from pid.codes in
  [#1494](https://github.com/pidcodes/pidcodes.github.com/pull/1494);
- the mode itself: the processed voice instead of the experiment's test tone, and a switch in
  Settings;
- a way around Windows' own voice effect (Voice Clarity), which Windows put on the new microphone
  and which silenced the test tone;
- checks in Discord, browsers and OBS, with sleep, and with Secure Boot and memory integrity on.

Together with the mode, the installers would offer its driver:

- **Setup.exe**: an item of its own next to FxSound LLC's driver and CrossFX's APO. It would say
  what the driver is for, whose it is, and that Windows has to be restarted. It would be off unless
  you tick it, and grey with the reason on a PC where the driver should not be installed: one with
  an ARM64 processor, one that starts Windows from a USB disk, or one with the other driver behind
  the crash reported in [#208](https://github.com/vadimgrn/usbip-win2/issues/208).
- **.msi**: the same item, if a package of that kind can install and remove the driver as reliably.
- **Uninstalling CrossFX** would offer to remove the driver only if CrossFX had installed it.

## A driver of our own: wanted most, and in need of a signature

If it could be had, this would come before everything above: CrossFX's own virtual speakers and its
own virtual microphone. It would need neither FxSound LLC's driver nor VB-CABLE, and calls and
recordings would simply choose the CrossFX microphone.

What stands in the way is not the code but the signature. Windows loads a new driver only if
Microsoft has signed it, and Microsoft does that for companies registered in its hardware program.
There is no company behind CrossFX, so it takes an organisation that would review the driver and
have it signed. If yours could, please open an
[issue](https://github.com/blackixxce12/CrossFX/issues). Work on the code does not start before a
signature path exists.

The other way leads through FxSound LLC's driver, which is open source too. A steadier clock
([#12](https://github.com/fxsound2/fxsound-driver/issues/12)) and rates above 48 kHz
([#8](https://github.com/fxsound2/fxsound-driver/pull/8), by another contributor) have been proposed
there already, and a virtual microphone could be next.

## Later, perhaps

- Right-to-left text for Arabic and Persian, once the toolkit CrossFX is drawn with supports it.
- Signed installers, so that Windows does not warn about them.
