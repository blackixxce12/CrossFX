# Roadmap

What has shipped in CrossFX 1.3.5, 1.3.4, 1.3.3, 1.3.2, 1.3.1, 1.3.0, 1.2.2, 1.2.1 and 1.2.0, and what may come after them. It is a
plan, not a promise: there are no dates, and something that turns out not to work well is changed or left out.
What has already changed is in [CHANGELOG.md](CHANGELOG.md). Wishes and ideas are welcome as
[issues](https://github.com/blackixxce12/CrossFX/issues).

## CrossFX 1.3.5

Shipped in CrossFX 1.3.5: headphones tuned by ear, with a sweep that marks where they get louder or
quieter and a tonal balance chosen over your own music.

## CrossFX 1.3.4

Shipped in CrossFX 1.3.4: with echo cancellation on, the voice no longer goes missing when music
starts in headphones, and a list says whether you listen on headphones or speakers (Windows).

## CrossFX 1.3.3

Shipped in CrossFX 1.3.3: the microphone's calibration asks the pitch of the voice before it sets the
low cut, so that a low voice keeps its lowest part.

## CrossFX 1.3.2

Shipped in CrossFX 1.3.2: the microphone's calibration works again in APO mode while echo
cancellation is on (Windows).

## CrossFX 1.3.1

### Settings and dialogs in windows of their own (Windows)

Shipped in CrossFX 1.3.1: as in the original FxSound, Settings, preset import and export and the
questions CrossFX asks open as separate windows, and so do CrossFX's own calibration wizards and
changelog. For Linux it is still a plan, see below.

### Less echo after a pause, and a steadier APO mode (Windows)

Shipped in CrossFX 1.3.1: the echo canceller no longer loses track of the echo while a note fades, so
much less echo comes back with the next beats. The effect no longer goes from the microphone or the
speakers because of a moment's fault or a setting that does not need it to.

### Smaller things

Shipped in CrossFX 1.3.1: the visualizer's intensity, the reverb's type in the speed popup, and a
microphone that comes up after CrossFX is processed.

## CrossFX 1.3.0

### Fewer limits of the APO mode (Windows 11)

Shipped in CrossFX 1.3.0: the output calibration (headphone profile, levels, speaker delays, room
cuts, channel check, microphone measurement and soft stop) and **Preset by application** work in APO
mode. The microphone effect takes 1–8 channels at 8–384 kHz, has a live meter and spectrum, and can
be set up beside or instead of the maker's effects, with audio enhancements turned on, for RAW
programs and with exclusive control forbidden, each only with your consent. CrossFX says which
microphone suits it and offers one that does, and the installers have an APO item of their own.

### Calibration

Shipped in CrossFX 1.3.0: a hearing check for headphones, a measurement microphone's calibration
file with full-range correction of the front speakers, subwoofer alignment, and a search of OPRA's
list of headphone profiles. Full-range correction and subwoofer alignment were checked on simulated
rooms only; reports from real speakers, subwoofers and measurement microphones are welcome.

### Speed modes

Shipped in CrossFX 1.3.0: keep the original pitch, speeds of 0.25–4×, rules for sites set only in
CrossFX, keys on the page with speed-up while held, an A–B repeat, a CFX badge with a panel, and
reverb at normal and faster speeds. Everything new is off by default. All five reverbs begin sooner
and ring less, and Hall, the default, keeps its length, loudness and tone.

### Smaller things

Shipped in CrossFX 1.3.0: CrossFX's names on VB-Audio's virtual cable (Windows), `--speed-rate`,
`--keep-pitch` and an assistant tool for the speed modes, decorations that can move without sound,
clean window corners on Windows and better Room, Plate, Ambient and Cathedral reverbs.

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
and speaker calibration were not available in APO render mode until 1.3.0.

- **A microphone without a cable in APO mode.** On Windows 11 x64, without a virtual cable,
  CrossFX's capture effect ("CrossFX microphone") runs in Windows' audio engine on one selected
  eligible hardware microphone without its maker's own effects: the voice chain and WebRTC echo
  cancellation on the reference Windows chooses (read-only "Chosen by Windows: …"), RAW apps
  bypass it where supported, exclusive-mode streams bypass it, a wrong-format reference reports
  `reference_format`, there is no live microphone meter, Voice Clarity is likely off while it is
  set up and returns when the effect is removed, and the hidden task "CrossFX Engine Repair"
  removes the capture registration once a virtual cable chosen by the user carries the microphone.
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
executable are one application, and APO mode had no application presets until 1.3.0. The chooser's
timings —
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
silence. Presets and their sound are unchanged.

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

## After 1.3.5

### A newer driver

A newer signed build of FxSound LLC's driver once it ships with the fixes reported in
[#10](https://github.com/fxsound2/fxsound-driver/issues/10) and
[#12](https://github.com/fxsound2/fxsound-driver/issues/12): bump the pin, reset the release gate
and run the driver checks in CI again.

### Settings and dialogs in windows of their own on Linux

On Windows they open so since 1.3.1; on Linux this is still a plan. There they are all drawn inside
the main window, which grows to fit them. It waits for a check on real hardware. On Hyprland with
the NVIDIA driver a second window opened at the right size and stayed empty, and we have found no
fix for that in egui, the toolkit CrossFX is drawn with, up to version 0.38.1. Two more faults of
second windows on Wayland are open there: [#5145](https://github.com/emilk/egui/issues/5145), a
freeze when the main window covers the second one, and
[#9296](https://github.com/emilk/egui/issues/9296), an empty window left after closing. Until this
works, the dialogs stay inside the main window there.

### Tuning by ear, closer to unveil-eq

The sweep and the tonal balance of 1.3.5 follow [unveil-eq](https://github.com/EduardR02/unveil-eq),
and leave two things of it out:

- **A few more comparisons at the end of the tonal balance**, offered once the questions are over and
  never required. They go back to what the answers left least certain and are weighed together with
  all of them, rather than one after another.
- **A strength for every place of the sweep.** Now one slider at the end holds for all of them, at 70 %
  to begin with. Each place would start from a strength of its own, by its width, its frequency and
  whether it is raised or cut, and could be set by itself over music.

Both come after people have used 1.3.5: how loud the sweep is, and how well its marks meet what was
heard, over Bluetooth too, is looked at first.

### A microphone calibration that hears more of the voice

A plan, not a promise. The first part, a low cut that looks at the pitch of the voice, came with
1.3.3. The second is an **advanced calibration** beside the one there is, for whoever has two or
three minutes. A prompter in CrossFX leads through free speech, typing without speech, sounds that
pop and sounds that hiss, and quiet, loud and distant speech. From these come the low cut and its
steepness, the gate, the de-esser, the gain and a gentle equalizer curve, of 2 dB at most either
way. At the end you hear yourself with the settings before and after, equally loud, and choose. The
recording would stay in memory only and be gone when the window closes.

To be tried first: whether the same rules suit low and high voices and different microphones. If
they do not, it stays with the first part.

### Your PC's sound in the microphone without a cable (Windows)

A plan, not a promise. Today **Your PC's sound along with the microphone** needs a virtual cable:
the microphone effect (APO) has no way to receive that sound. The idea is that CrossFX goes on
capturing it program by program, with recording programs left out, and hands it to the effect
through shared memory, where it is added after the voice processing. To be tried first: access
rights that keep other programs from reading the sound, no waiting on the audio thread, several
copies of the effect at once, and the voice going on undisturbed when CrossFX closes. If that does
not work well, the cable stays the way to do it.

### Echo at the start of loud music

With loud music from the speakers beside the microphone, some echo stays in the first second or two,
until the echo canceller has learned the sound. The echo that came back later, with the first drum
beats after a pause, had another cause, which has been found and changed (see `CHANGELOG.md`); that
was judged on recordings from one Windows 11 PC and still has to prove itself in use.

Trusting the canceller's first guess after 1 s in place of 0.4 s was tried for 1.3.3, on music and a
voice put together on the computer, and compared by ear. It left less echo, but it also took away most
of what was said between about half a second and a second after the music began, even over a faint
echo. So 0.4 s stays. The canceller's library, `sonora`, has an open proposal that makes this wait a
setting ([sonora#60](https://github.com/dignifiedquire/sonora/pull/60)); a cleaner start needs another
way than a longer wait.

### A clearer original pitch in the speed modes

**Keep the original pitch** leaves the stretching to the browser. In Chromium browsers music then
trembles a little, already at 0.85×, the default of Slowed: in a recording from one PC with Brave,
YouTube's own player at the same speed trembled as much. With the setting off the pitch moves along
with the speed and nothing is stretched.

The plan is a stretching of CrossFX's own inside the page script, better suited to music than the
browser's. To find out first: how much clearer it sounds, what it costs the processor, whether the
sound stays with the picture, and on which sites the page lets a script work on its sound (where it
does not, the browser's stretching stays). Some traces will remain at strong slowing: no method is
free of them.

### Plugins (CLAP) in the chain, and the chain to see (Windows and Linux)

A plan, not a promise, and large enough for a version of its own. The idea is that effects in the
open [CLAP](https://github.com/free-audio/clap) format work beside CrossFX's own, for the PC's sound
and for the microphone.

**The chain as a picture.** The stages stand in a row as blocks: drag them, add one with "+", bypass
it, or put a plugin in its place. Each shows its level in and out, its delay and what it costs the
processor, and under them stands the delay of the whole. A plugin's own window opens separately. The
chain, with the plugins' settings, is saved in the preset; where a plugin is missing, its block is
passed over and says so. The picture is of use without plugins too.

**Where a plugin can go.** Between any two stages, in the place of one (a compressor or equalizer of
your own; the built-in one is switched off, not removed), or alone, with all of CrossFX's own stages
bypassed. Two places are fixed: the echo canceller stays first on the microphone, and a protective
limiter stays last.

**Plugins run in a process of their own,** never in the effect inside Windows' audio engine (APO)
nor in CrossFX itself: a plugin that crashes there would take the sound of the whole system with it.
In APO mode the effect and that process exchange sound through shared memory:

- The effect never waits. It hands over the newest block and takes back one that is ready; where none
  is, it fades to its own chain, without the plugins. By a rough estimate that costs 10 to 20 ms, and
  the plugins' own delay comes on top.
- The sound goes over once, not once for each plugin. The process runs CrossFX's own stages and the
  plugins together, in any order; the echo canceller and the last limiter stay in the effect.
- The effect makes the shared memory, opens it to the user only, and checks all that comes back.
- The delay is told to Windows when a stream opens. If a plugin changes its delay, the stream is
  opened again, with a short break in the sound.
- After a crash the process is started again; after several in a row, the plugin at fault is switched
  off. A process of its own guards against a plugin's faults, not against a malicious one.

On Linux the same process would do the work, with PipeWire bringing the sound. Placing a plugin's
window inside another is hard on Wayland, so there too the windows open on their own.

In this order:

1. A trial with no plugin at all: the effect sends the sound to an empty process and back. Measured:
   the delay, blocks that come late under load, and what is heard when the process is killed. If that
   does not work well, plugins stay out of APO mode, and a driver or a cable carries the sound for them.
2. The chain as a picture, with CrossFX's own stages.
3. One plugin on the microphone.
4. Plugins between the stages and in their place, in both chains.

VST3 is not part of the plan for now.

### A microphone without VB-CABLE: the virtual USB microphone (Windows)

Programs would simply choose the CrossFX microphone and hear the processed voice, with no virtual
cable. CrossFX would present a USB microphone over the open-source
[usbip-win2](https://github.com/vadimgrn/usbip-win2), whose driver Microsoft has signed. It is not
part of 1.3.0 or any earlier release. The code of the experiment is in the
[experiment/usb-microphone](https://github.com/blackixxce12/CrossFX/tree/experiment/usb-microphone/crates/crossfx-usbmic)
branch.

It was tried with version 0.9.8.1 on one Windows 11 PC, with Secure Boot and memory integrity off:

| Check | Result |
|---|---|
| U-1: connecting | worked, with administrator rights; without them not tried |
| U-2: audio transfers in time | worked |
| U-3: volume | not checked |
| U-4: 60 seconds of sound, shared (RAW) and exclusive | no gaps |
| U-5: time stamps and clock | steady, and no recording stayed empty |
| U-6: Discord, a browser, OBS | not checked |
| U-7: sleep | not checked |
| U-8: after the program was killed | cleaned up, and the microphone came back as the same device |
| U-9: ten reconnections and fifty recordings | no errors, no leak seen, no blue screen |

The delay was not measured; that needs the mode itself. Two things were learned as well. Windows
put its own voice effect (Voice Clarity) on the new microphone, and with it the test tone was
recorded as silence in shared mode. And Windows makes the new microphone the default one while it
is connected.

What has to happen first:

- a USB product id of our own, requested from pid.codes in
  [#1494](https://github.com/pidcodes/pidcodes.github.com/pull/1494);
- the mode itself: the processed voice instead of the experiment's test tone, connecting and
  cleaning up by itself, and a switch in Settings;
- a way around Voice Clarity, and a decision about the default microphone;
- the checks not made yet (volume, call programs, browsers, OBS and sleep), also with Secure Boot
  and memory integrity on.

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

- Right-to-left text for Arabic and Persian. The letters inside a word are already right; what
  remains is putting the words of a line in order, which does not need a newer version of the
  toolkit CrossFX is drawn with.
- Signed installers, so that Windows does not warn about them.

### A convolver: your own impulse response over the whole sound

Not planned for any version; it may appear one day, or not. A convolver plays the sound through a
recorded *impulse response*: a room, a plate, a pair of headphones or speakers. The design is ready
and its core has been tried in a prototype; nothing of it is in CrossFX yet. What it would be:

- **One stage for everything.** The same convolver in CrossFX's own sound processing on Windows and
  Linux, the APO mode included, rather than PipeWire's, which is only on Linux and stands outside
  CrossFX's order of effects and its limiter. It would sit after the reverb and before Dynamic
  Boost, whose limiter stays last.
- **Off by default, with one slider.** You would choose a WAV or `.irs` file of one, two or four
  channels and up to 6 seconds (3 at 192 kHz), and set **Mix**. The level would be matched by
  loudness, so switching it on does not make the music louder.
- **No added delay.** The impulse is split into short and long parts, and the work on the long ones
  is spread evenly. In the prototype a 6-second stereo impulse at 48 kHz took about 0.5 % of the
  time of a 10 ms block on average and 2 % at its worst thousandth.
- **The open question is the APO mode.** Its effect runs inside Windows' audio engine and would have
  to read the prepared impulse from a file there. Whether that works on real PCs has not been
  tried; if it does not, the convolver would be greyed in that mode, with the reason.

Further off still, and only if the convolver itself comes:

- an impulse of your own as the reverb of the speed modes in the browser script;
- an impulse saved inside a preset;
- impulse files in FLAC.
