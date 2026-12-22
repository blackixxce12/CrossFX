CrossFX for Windows
===================

CrossFX is a free sound enhancer, a port of the open-source FxSound to Rust: the equalizer, the
effects and the factory presets of the original FxSound for everything Windows plays. It is made
by the CrossFX contributors and is not FxSound LLC's FxSound; the two can be installed side by
side, although the original is not needed (see the driver, below). If FxSound is installed now and
you want to replace it, uninstall it first, then run CrossFX's setup: the setup does not install
the driver while the original is there.

It runs on 64-bit Windows 10 version 1703 (build 15063) or later and on Windows 11.

SOUND MODES

CrossFX normally processes the sound that reaches a virtual playback device; the sound mode decides
how. In APO mode (Windows 11) there is no virtual playback device for the sound output: CrossFX's
own effect runs inside Windows' audio engine on the speakers or headphones you use. Settings >
Experimental has two tabs: Audio output chooses how the speakers are processed, and Audio input
chooses how the microphone is processed, independently of it. The Audio output tab has four
entries, in this order.

  APO                  CrossFX's own render effect in Windows' audio engine (Windows 11 x64; the
                       x64 setup program and .msi carry it). See "THE APO (WINDOWS 11)" below.
  Virtual cable        VB-Audio's VB-CABLE (https://vb-audio.com/Cable/, donationware that you
                       install yourself) or another virtual cable. CrossFX does not install,
                       download or bundle it.
  FxSound driver (installed by CrossFX)
                       FxSound LLC's driver, from CrossFX's setup program or .msi.
  FxSound driver (installed separately)
                       An FxSound driver that another program, such as the original FxSound,
                       installed. CrossFX uses it and never changes it.

By default CrossFX chooses automatically: it takes the FxSound driver that CrossFX installed, else
one that another program installed, else the APO on Windows 11 when it can run, else a virtual
cable. Once you have chosen an entry yourself, the link "Choose automatically" under the list gives
the choice back. A mode that cannot run says why in the window, and CrossFX uses the next one.
While the original FxSound runs, CrossFX leaves the speakers to it, whatever the mode: it neither
processes their sound nor changes the default playback device, and says so; it processes again when
the original is closed. Calls keep the device you chose for them, and sound that an application
sends in exclusive mode is not processed; in APO mode an unsupported device format, a stream mode
other than the ordinary one and a device Windows gives no usable render endpoint also play
unprocessed. When another application holds a device in exclusive mode, CrossFX stops, gives the
sound back and asks you to try again once that application lets go.

On Windows, Preset by application works one output preset at a time in the virtual-device modes:
while an application with its own output preset is in charge, that preset applies to everything
CrossFX processes; while something else plays, only the application whose window is in front can
switch the preset. The sound mode selector's line reads "One at a time" and its Details form
"The application's preset applies to all the sound". APO mode has no application presets.

The Audio input tab chooses the microphone path independently of the output mode: **CrossFX
microphone (APO)** or **Virtual cable**, with **Choose automatically** as the saved default.
Explicit CrossFX microphone (APO) runs the capture effect on Windows 11 x64 whatever output mode
runs and even when a virtual cable is installed; explicit Virtual cable needs a free virtual
cable (a second one when the output claims the only one) and never falls back to the APO; Choose
automatically keeps 1.2.0's rule (a free cable first, the capture APO only with an APO output and
no free cable). See "THE APO (WINDOWS 11)" and "THE MICROPHONE".

APPEARANCE

Settings > Appearance changes only the look, never the sound: presets and effects are unchanged.
It offers nine colour themes (Default, Nord, Gruvbox, Dracula, Tokyo Night, Rosé Pine, Kanagawa,
Everforest and Christmas), six styles for the Pro view's audio visualizer (Classic, Wave, Spectrum
bars, Mirror pulse, LED matrix and Aurora), and three festive effects (snowfall, a fairy-light
garland and a rainbow wordmark). Christmas turns snowfall and garland on automatically until you
change them; snow and garland animate only while sound is active or fading out and ask for no
redraws in silence. "Less motion" turns snow, garland and the rainbow wordmark off and uses the
Classic visualizer. The seven community colour schemes keep their names and are adapted from Nord
by Sven Greb (MIT), Gruvbox by Pavel Pertsev (MIT), Dracula by Zeno Rocha and the Dracula Theme
contributors (MIT), Tokyo Night by Folke Lemaitre (Apache-2.0), Rosé Pine by Rosé Pine (MIT),
Kanagawa by Tommaso Laurenzi (MIT) and Everforest by sainnhe (MIT); their notices and licence texts
are in THIRD-PARTY-NOTICES.txt. An external theme is dark-only; --status reports the theme drawn
and the preset (theme, theme_preset).

THE APO (WINDOWS 11)

The APO (Audio Processing Object) is CrossFX's own effect loaded by Windows into its audio engine
(audiodg.exe). It processes the speakers or headphones you actually use without the FxSound
Speakers virtual device and without a cable for the sound output, so your default device stays
yours and Windows' volume slider is simply that device's. It processes the render output in the
ordinary effect slot for 16-192 kHz and 2-8 channels. In APO mode on Windows 11 x64, without a
virtual cable, CrossFX can also register its microphone effect ("CrossFX microphone") on one
selected eligible hardware microphone; see "THE MICROPHONE".

  Requirements. Windows 11 x64, CrossFX installed by its setup program or .msi (the portable .zip
  carries no APO files), audio enhancements on for the device, no Windows effect pack active and
  Smart App Control off. The capture effect has the same host limits (unsigned, Windows 11 x64
  only, setup or .msi edition, not ARM64, not the .zip, Smart App Control off). The effects are
  unsigned: where Smart App Control is on, APO mode is unavailable and CrossFX uses the FxSound
  driver or a cable. Virtual devices, disabled devices and devices on other buses cannot run the
  render effect; an eligible microphone is a hardware microphone without vendor effect lists, with
  no active Windows effect pack other than the default Voice Clarity pack, enhancements on and a
  1-2 channel format in 16-192 kHz.

  Setting up and removing. Open Settings > Experimental > Audio output for the render effect and
  Audio input for the microphone effect; each entry says why it cannot run when it cannot. "Set
  up..." (or clicking the entry when it is not set up yet) asks for confirmation and then
  administrator rights; Windows may restart its audio service and sound stops for a moment. In
  Audio output, "Set up..." registers the render effect and, when the capture effect is due for
  the selected microphone, CrossFX's microphone effect too in the same helper run; in Audio
  input, "Set up..." registers only the microphone effect. "Restore" and "Start now..." repair
  the registration when Windows did not load the effect or waits for an audio-service restart
  (shown as pending). "Remove APO..." in Audio output removes only the render registration;
  "Remove APO..." in Audio input removes only the microphone registration; each asks for
  confirmation first, and sound may stop briefly and some applications may need restarting. If
  Windows Audio is busy, the removal finishes after Windows restarts. Uninstalling CrossFX
  removes both effects as well. CrossFX never registers the render effect while the original
  FxSound is installed or a working FxSound driver is set up as the chosen mode; the FxSound
  driver stays the first choice where it is installed.

  While it runs. The effect processes with the presets and effects you choose in CrossFX. When
  CrossFX exits, turns processing off or crashes, its lease runs out (at most a few seconds,
  normally at once on a clean exit) and the sound returns unprocessed at the device's own volume;
  pass-through is bit-exact delayed pass-through with no hidden gain. If the effect does not load,
  CrossFX removes its own entry from the device and falls back to the next mode, showing the reason.

  Microphone in APO mode. The microphone path is chosen in Audio input, independently of the
  output. Explicit CrossFX microphone (APO) needs an eligible hardware microphone without its
  maker's own effects (no vendor effect lists, no active Windows effect pack other than the
  default Voice Clarity pack, enhancements on, format 1-2 channels in 16-192 kHz); the selected
  microphone is then processed in Windows by CrossFX's microphone effect even when the output
  runs on the driver or a cable or a virtual cable is installed: the voice chain with echo
  cancellation on the reference Windows chooses. With the output on a driver or a cable the echo
  reference can be a virtual device; if calls hear echo, choose Virtual cable as the audio input.
  Settings > Microphone shows "Processed in Windows by CrossFX's effect" (or "Processed in
  Windows for call apps" in a communications-only build), "Chosen by Windows: ..." read-only for
  Echo reference (if the echo is heard, make the device the call app plays to the default, or the
  default communications device), the RAW hint where RAW is supported (the RAW hint itself names
  only RAW; the Audio input tab's Details carries the Voice Clarity note), and
  Set up.../Restore/Start now... for an eligible microphone that is not set up, not registered,
  not loaded or waits for restart. Windows' Voice Clarity is likely off on that microphone while
  the effect is set up there and comes back when it is removed. Apps that open the microphone in
  RAW mode (browsers) get it unprocessed where supported; exclusive-mode streams bypass the
  effect; a wrong-format reference reports reference_format and runs the voice chain without echo
  cancellation; the effect takes its latency per lock (held while engaged, 0 when disengaged);
  there is no live microphone meter in this path. The capture effect is registered only by
  set-up/restore or the Audio input tab's Set up... on the selected due microphone, never by an
  installer and never in the background, and a hidden SYSTEM task "CrossFX Engine Repair" removes
  it within about a minute once the microphone is no longer due (another microphone selected, the
  input set to Virtual cable with a free cable, microphone processing off, or the APO input no
  longer chosen), restoring Voice Clarity; Remove APO... in Audio input, Restore and uninstalling
  CrossFX remove it too. A registration waiting for the audio service restart is marked pending
  restart_pending with Start now.../Restore and is never removed as broken. The calibration wizard
  in this path uses a temporary capture-only stream: RAW where supported, otherwise the effect is
  disengaged and a new unprocessed lock is awaited up to two seconds, with "Another program is
  using the microphone..." or "CrossFX could not confirm that the microphone's sound is
  unprocessed..." on failure; the effect comes back once when measuring ends or fails. The
  capture release-gate rows M1, M4, M7, M8 and M9 passed the product live check on the owner's PC
  on 2026-12-21.

  What it does not do in 1.2. Speaker and headphone calibration, the channel check, speaker
  delays, room bass cuts, microphone measurement of speaker level and delay and the soft stop are
  applied in the virtual-device sound modes, not in APO render mode (the ordinary microphone
  calibration wizard for the voice chain still uses its own temporary stream in the capture
  path). Applications that take a device in exclusive mode, calls on devices with a separate
  communications mode where Windows bypasses the render effect, RAW render streams and unknown
  playback modes bypass the render effect. It has no application presets. In the capture path the
  "PC sound along with the microphone" feature is not available while the microphone effect runs
  (reason pc_sound_in_mic).

PRESET BY APPLICATION

Settings > Applications exists on Windows too. Its heading is "Preset by application": on Windows
one preset works at a time (W1: "On Windows one preset works at a time: while an application with
its own preset is in charge, that preset applies to everything CrossFX processes.") and while
something else is playing, only the application whose window is in front can switch the preset
(W2). The tab lists the applications CrossFX has heard, the ones playing now first, each with its
output preset combo ("CrossFX's preset" follows the lane again) and a filled dot for the
application whose rule is in force.

  What you see. While a rule is in force the preset box shows "Gaming · Battlefield 6" (tooltip
  W3: "Chosen for %s in Settings > Applications. Changes you make now go into this preset."); the
  tray's tooltip adds "preset · application". The sound mode selector's line reads "One at a time"
  (W7) with "The application's preset applies to all the sound" (W8) in Details. A hand pick while
  a rule is in force shows the plain name and notice W4 ("This preset plays until %s stops. To
  change it for good, open Settings > Applications."); picking the rule's own preset again ends
  the override. There is no toast on an automatic switch.

  How it chooses. An application with a rule takes over when it is heard alone. While something
  else is playing, only its window in front for 3 seconds without a break, and sounding itself,
  lets it take over. Once heard in 25 slots of 200 ms (5 seconds in all) it is established and
  keeps the preset through gaps of up to 30 seconds: a stopped stream or closed process gives way
  in 0.5 s when something else sounds or 10 s in quiet, a ping that never established gives way at
  once or after 10 s quiet, and an established silent stream after 30 s. An application released
  twice within 60 s because of other sound is left out for 60 s. A rule that gives way to a more
  specific rule following the lane stays masked by it.

  Switching the sound. An automatic switch while sound plays glides for 1 second in 20 steps,
  going flat at the midpoint when the equalizer layout changes; an edit or pick ends the glide at
  its target. Automatic switches wait while a control is held, while a band solo or a preset menu,
  save, rename or delete dialog is open and for 2 s after, and after an edit while the window
  stays in front plus 2 s (ending after 60 s without input to the window). Changing a rule in
  Settings or with --app-preset, or forgetting an application, acts at once, bypasses those waits
  and ends a hand pick. Power off or detaching the output lane ends the rule and override at once
  and brings your own preset back without a glide.

  Your own preset. output_preset on disk is always your own preset: a rule, automatic switch and
  hand pick never change it or a device's remembered preset. Edits made while a rule is in force
  go into the preset heard; Overwrite and Undo act on the preset they were offered for; picking
  another preset plays without recording, and Save as new plays as a hand pick; Rename moves
  rules, your own preset and device entries only where they held the old name; deleting the hand
  pick resumes the rule's preset and deleting the rule's preset ends its rules and brings your
  own back; Reset reloads the heard preset. Setting a device's preset in Output Device Preference
  makes it your own silently while the rule stays in force.

  Scripts and limits. --app-preset APP=PRESET, --list-apps and --watch work as on Linux;
  --app-input-preset is refused on Windows ("presets for applications that record are not
  available on Windows") and an input rule already in apps.toml is kept and never used. --preset
  while a rule is in force plays the pick and says until when (W4); --undo_preset and
  --overwrite_preset are refused for 3 seconds after an automatic switch (W6: "The preset has
  just changed to %s. Nothing was saved or undone.") and their reply always names the preset
  acted on. --status adds
  output.app_rule (app, binary, preset, own_preset) and the text line "app rule: Gaming, for
  Battlefield 6 (own preset: Music)"; its top-level preset stays the plain preset name with
  optional "*". apps[].routed.output and --list-apps name the rule's own preset while it is in
  force (stream routes stay null); --watch keeps app_routed, meaning that application's preset is
  in force. --self-test adds session_meters, whether session meters can be read. Programs sharing
  one executable are one application; applications with their own executable are separate. The
  microphone has no rules on Windows, and APO mode has no application presets. The timings above
  are initial values; the live checks on a real PC are still pending.

THE FXSOUND DRIVER

The setup program and the .msi can install the FxSound Audio Enhancer virtual audio driver (fxvad
14.1.0.0) by FxSound LLC: unmodified, as FxSound LLC publishes it, and attestation-signed through
Microsoft, which does not mean that Microsoft tested or endorses it. fxvad: Copyright (C) 2021
FxSound LLC. Portions Copyright (c) 1997-2000 Microsoft Corporation, all rights reserved. The
driver is based on Microsoft's Virtual Audio Device Driver sample: FxSound LLC's changes are under
the GNU AGPL 3.0 and the parts derived from Microsoft's sample under the Microsoft Limited Public
License 1.1. Both texts are in the drivers\fxvad folder, with the driver's own notice.

Source: the driver's source as published by FxSound LLC
(https://github.com/fxsound2/fxsound-driver/tree/v14.1.0.0, commit 2771cd28); the shipped binary
was built by FxSound LLC in 2021 and predates that tag. A copy is at
https://github.com/blackixxce12/fxsound-driver, and fxsound-driver-v14.1.0.0-source.zip is
attached to each release that includes the driver.

Redistribution: CrossFX includes the driver on the conditions FxSound LLC stated in
https://github.com/fxsound2/fxsound-app/issues/668 (now
https://github.com/fxsound2/fxsound-app/discussions/683); in
https://github.com/fxsound2/fxsound-driver/issues/10 FxSound LLC said that it is fine with CrossFX
redistributing it on those terms. CrossFX is not affiliated with FxSound LLC.

The driver is installed when you choose it: its box is ticked by default in the wizard of the
setup program and of the .msi, and a silent install installs it only when asked
(/MERGETASKS="fxvad" for the setup program, ADDLOCAL=ALL for the .msi). Only the setup program and
the .msi contain it; the portable .zip does not, and no installer offers it on ARM64 in this
version. On every non-ARM64 copy installed by those x64 installers, the package files are placed
in drivers\fxvad\x64 even when the driver itself is not installed, so "Install driver" in Settings
can install it later. It is installed only when no FxSound driver is there already, and never
replaces a newer one. CrossFX removes the driver only if CrossFX installed it, and never while the
original FxSound is installed. Please report problems with the driver as CrossFX installed it to
CrossFX, not to FxSound LLC.

In Settings > Experimental > Audio output, entry 3 ("FxSound driver (installed by CrossFX)") offers
"Install driver" and "Remove driver" when the installed setup or .msi carries the helper. Each
asks for confirmation and one administrator prompt, disables the buttons while busy, and reports
every outcome and failure code. "Install driver" installs the bundled driver when no FxSound
driver is installed; it is refused while the original FxSound is installed or running, while
another program's FxSound driver is present, and on ARM64. "Remove driver" is shown only for the
driver CrossFX installed, and neither action is shown while the original FxSound runs (a reliable
FxSound.exe process check): a read-only check first asks a second question (default No, leave the
device) if another program has installed a driver on CrossFX's device; it leaves the driver
untouched while the original FxSound is installed or running, in another user's session, or when
CrossFX cannot hand the playback default back first, and may ask for a Windows restart. CrossFX
remembers a driver you removed or declined in the installer (FxvadDeclined under
HKLM\SOFTWARE\CrossFX): an update through setup.exe or the .msi does not bring it back unless you
explicitly choose the driver task/feature again, and uninstall clears it. When another program's
FxSound driver was seen and is gone, no FxSound driver is installed and you have not declined or
removed it, CrossFX offers once to install the bundled driver with an "Install driver" button, in
the window or as a desktop notification at a hidden start (never a startup window). The manual
buttons remain available.

When the setup installs the driver, Windows makes the new FxSound device your default for
everything. The setup program puts your previous defaults back; the .msi leaves that to CrossFX's
first start, which does the same. If the install needs a restart, CrossFX does the same at its
first start after it. CrossFX then uses the FxSound device for music and system sounds while it
runs. Calls keep your own device.

If the driver could not be installed, CrossFX still works with a virtual cable. The setup program
writes a log, a "Setup Log" text file in your Temp folder; the .msi writes one only when asked:
uninstall CrossFX, then install it again with
msiexec /i crossfx-1.2.1-windows-x64.msi /l*v crossfx-install.log
The README at https://github.com/blackixxce12/CrossFX explains the codes the setup reports (12, 13,
20 and 21) and what to do.

THE FILES ARE NOT CODE-SIGNED

The Windows files are not code-signed. The first time you open the setup program or the .msi,
Microsoft Defender SmartScreen may say "Windows protected your PC". Choose More info, then Run
anyway; Windows asks once for that file.

Smart App Control (Windows 11) is stricter. While it is on, it blocks unsigned programs and
installers and offers no way to run them anyway — this includes CrossFX itself and its
uninstaller, so CrossFX can neither run nor be uninstalled while Smart App Control is on.
CrossFX's own audio effect (the APO, Windows 11) is unsigned too: where Smart App Control is on,
APO mode is unavailable and CrossFX uses the FxSound driver or a cable. To
install or remove CrossFX, turn it off in Windows Security > App & browser control > Smart App
Control settings. Microsoft says recent Windows updates let you turn Smart App Control back on
later without reinstalling Windows. While it is on, CrossFX does not run.

If the sound goes silent after Smart App Control blocked CrossFX, choose your speakers again in
Settings > System > Sound.

FxSound LLC's driver, which the setup program and the .msi can install, is attestation-signed
through Microsoft; what SmartScreen and Smart App Control react to are CrossFX's own unsigned
files.

THE SETUP PROGRAM'S CHOICES

The tasks page of the setup program has a group, "Shortcuts and start-up", with three boxes: "Add
CrossFX to the Start menu" (ticked), "Create a desktop shortcut" and "Start CrossFX with Windows"
(neither ticked). The shortcuts are made for every account on the computer, and uninstalling
CrossFX removes both. "Start CrossFX with Windows" does, for the account that runs the setup, what
Settings > General > Launch on system startup does: CrossFX then starts hidden, in the tray, when
that account logs in, and the same switch in Settings turns it off again. An unticked box never
removes anything: running the setup over an installed CrossFX keeps the shortcuts and the automatic
start that you have, and does not bring back an automatic start you switched off since. The
driver's own box, below that group, is described above.

A silent install of the setup program makes the Start menu shortcut and nothing else unless it is
asked, by task name, in one list: /MERGETASKS="fxvad,desktopicon,autostart" installs the driver
(fxvad), makes the desktop shortcut (desktopicon) and switches on starting with Windows (autostart),
for the account that starts the setup only: run by a deployment tool as SYSTEM, it starts CrossFX
for nobody. Name only the ones you want, and put !startmenuicon in the list to leave the Start menu
shortcut out. A silent install of the .msi makes the Start menu shortcut and installs the driver
only with ADDLOCAL=ALL.

The x64 setup program and .msi also carry the APO files (crossfx-apo-setup.exe and
crossfx_apo.dll); the .zip does not, and no installer uses them on ARM64. After the driver step the
installer registers the effect on Windows 11 only when it is needed and allowed (a saved APO
choice, or no working FxSound driver with APO chosen by default); otherwise you can set it up at
any time from Settings > Experimental > Audio output (or Audio input for the microphone effect).

THE MICROPHONE

The microphone has a lane of its own through a virtual cable: CrossFX writes the processed voice
to its playback side, and call and recording applications record from its recording side (with
VB-CABLE, "CABLE Output"), which is the default microphone while the lane runs. The FxSound driver
has no recording side, so the ordinary microphone lane needs a cable; with the speakers on the only
cable, it needs a second one. Settings > Experimental > Audio input chooses between **CrossFX
microphone (APO)** and **Virtual cable**, with Choose automatically as the saved default: an
explicit APO path runs the capture effect even beside a virtual cable and whatever output mode,
explicit Virtual cable never falls back to the APO, and auto uses a free cable first and the
capture APO only with an APO output and no free cable. The lane is off until you pick a
microphone. Until a usable path exists (a free cable, or the capture APO where the host and
selected microphone support it) the microphones are grey: a click on one opens Settings >
Experimental > Audio input and says why, and they are ordinary again as soon as a path is
usable. In front of its voice chain an
echo canceller takes the sound you hear out of the microphone, so that the other side of a call does
not hear themselves, even with headphones. It is on until you switch it off in
Settings > Microphone > Echo cancellation, and it takes the echo from the playback device you hear,
which CrossFX finds by itself; if it picks the wrong one, or finds none, choose it under Echo
reference on the same page. In the capture APO path Windows chooses the reference and the row is
read-only ("Chosen by Windows: ..."; its hover names the default output or default communications
device, and unknown reads as the default output). Where the microphone supports it, CrossFX
captures it in RAW mode, without Windows' own processing such as Voice Clarity. The voice may then
sound quieter than in 1.0: raise the voice preset's makeup gain, or run Settings > Microphone >
Calibrate microphone... again. If you calibrated the microphone in 1.0, calibrate it again: that
calibration was measured on the sound Windows had already processed. Calibrate microphone... asks
you to pause any music or video first and judges the room as it would stand under your voice, so a
room gets the same answer at any input level of the microphone; if the microphone itself is too
quiet or too loud, the result says so and offers "Open Windows settings": CrossFX never changes a
microphone's level. Settings from 1.0 that had the microphone lane switched on bring it up at the
first start of 1.1, without asking again. In the capture APO path the wizard records through a
temporary capture-only stream (RAW where supported; otherwise the effect is disengaged and a fresh
unprocessed lock is awaited up to two seconds, reporting "Another program is using the microphone.
Close it and try again." or "CrossFX could not confirm that the microphone's sound is unprocessed.
Try again.") and the effect comes back once when measuring ends or fails. There is no live
microphone meter in the capture path; apps that open the microphone in RAW mode (browsers) get it
unprocessed where supported, exclusive-mode streams bypass the effect, and a wrong reference
format reports reference_format and runs the voice chain without echo cancellation. The capture
effect is removed within about a minute by the hidden task "CrossFX Engine Repair" when the
microphone is no longer due, restoring Voice Clarity; Remove APO..., Restore and uninstalling
CrossFX remove it too, and a registration waiting for the audio service restart is pending with
Start now.../Restore. Its release-gate rows M1, M4, M7, M8 and M9 passed the product live check
on the owner's PC on 2026-12-21.

Settings > Microphone says "The microphone's signal has changed: calibrate again" in place of the
numbers of the last calibration when the microphone is captured otherwise than it was then (RAW
now, and Windows' processing then, as with a calibration of 1.0), or when its level in Windows has
moved by more than 3 dB since; CrossFX only reads that level. The calibration sees the rumble and
the clipping before CrossFX's own chain touches the sound, so a second calibration does not undo
the first; it sets the gate for the room as the noise suppression leaves it; it knows a headset,
and on Windows the array in a laptop, by the device, and waits for a Bluetooth microphone to wake;
and if the computer played sound during the measurement, the result says so: pause the music and
the video, and measure again.

YOUR PC'S SOUND ALONG WITH THE MICROPHONE

Settings > Microphone > "Your PC's sound along with the microphone" (off by default) adds to the
processed microphone what other programs play through CrossFX's output device (or the default
playback device), so that the other side of a call hears a game or a video as well as your voice.
It works only while a program is recording sound and microphone processing is on; with no
positively identified recording program nothing is mixed. Per-process loopback (Windows 11, or
Windows 10 build 20348 and newer) leaves out the recording program, its windows, child processes
and every process of the same executable, and Windows system sounds are not added; a program that
captures only playback (loopback) cannot be detected and stays a documented boundary. The PC part
is added after the whole voice chain at -6 dB with a 30 ms ramp and a soft limiter only on the PC
part (voice samples are never altered), with a 0.48 s ring and drift control. It fails closed on
older Windows or when recording programs, processes, render endpoints or capture cannot be read,
saying why. --status --json adds pc_sound_in_mic (on, running, detail; detail may be empty,
microphone_off, starting, idle, no_output, old_windows, capture_unknown, process_unknown,
render_unknown or unavailable), the text status has a pc_sound_in_mic: line while on or blocked,
and --watch emits a pc_sound_in_mic event. In the capture APO path (Audio input: CrossFX
microphone (APO) effective or the set-up target) there is no output mix point, so the feature is
unavailable while the microphone effect runs: the path resolves to none with reason
pc_sound_in_mic, and the cable/lane path is required.

SPEED MODES IN THE BROWSER

The speed modes Normal, Slowed, Speed and Slowed + Reverb play tracks in web players slower or
faster, the pitch moving with the speed; Slowed + Reverb adds a reverb. It ends with the sound:
after a pause, the end of a track or a mute it fades away within 0.4 s for every reverb type and
does not ring on under what plays next (in the tab itself that needs the current browser script,
revision 7: Settings > Browser > Update the browser script... if you still have an older one). The
modes work through a small script CrossFX gives the browser. Requires
Tampermonkey, Violentmonkey or ScriptCat (one manager per browser profile). Install the script once
with Settings > Browser > Install the browser script... and press Install in the manager, then
reload the tabs with players (F5); if the speed does not change, close the browser completely and
open it again. In Chrome, Edge, Brave and the other Chromium browsers, also turn on the manager's
"Allow User Scripts" switch once, and in Firefox allow ScriptCat its user scripts permission once,
in about:addons > ScriptCat > Permissions. Checked in December 2026 in Brave, Microsoft Edge and
Firefox Nightly with all three managers; other Chromium and Gecko browsers should work. Until the
script has connected for the first time, Slowed, Speed and Slowed + Reverb are grey in the title
bar, the Lite view's menu and the tray: a click on one does not choose it but says that the script
is to be installed, gives the way (Menu, the three lines next to the CrossFX name > Settings >
Browser > Install the browser script...) and offers the button for it (the tray and the Lite view's
menu have an "Install the browser script..." item), and the script connects the first time a page
with a player is open in a browser that has it. From then on the buttons are ordinary, with no
restart, and they turn grey again if a browser plays through CrossFX for a while and the script does
not answer (CrossFX looks at whether a browser plays sound, never at what it plays). The same
happens on sites the script leaves alone (web messengers, game portals, web players on Web Audio), until a
page with another player is open. A mode set with --speed-mode, or remembered from the last run, is
shown as chosen all the same. Settings > Browser also sets each mode's speed, the reverb strength,
whether the mode is remembered after a restart, and whether the speed modes are shown at all. With
speed modes in use CrossFX listens on 127.0.0.1 (port 27463, 21463, 23463 or 25463) for its browser
script; nothing is reachable from the network and nothing leaves the computer. In Tampermonkey,
Violentmonkey and ScriptCat the script never updates itself from that port. Greasemonkey is not
supported. CrossFX answers only programs of your own account: a browser started as administrator
while CrossFX is not may get no answer and play at normal speed, so start both the same way. To
remove the script, delete "CrossFX speed modes" in the manager: uninstalling CrossFX does not remove
it (players then play at normal speed). The script's key, browser.toml in %LOCALAPPDATA%\CrossFX,
stays behind on purpose, like the settings.

Slowed + Reverb offers five reverb types in Settings > Browser: Room, Hall (default), Plate,
Ambient and Cathedral, each with its own defaults, and seven controls: strength (10-100 %),
decay / RT60 (0.2-6.0 s), pre-delay (0-200 ms), damping (1-16 kHz), low cut / high-pass (20-1000
Hz), high cut / low-pass (2-20 kHz, off at 19.5 kHz and above) and stereo width (0-2), plus
"Reset reverb defaults". The default Hall with nothing changed is bit-for-bit the 1.1 Hall, and
presets and their sound are unchanged; switching type or moving a slider glides without a click.
In APO mode the default Hall uses the effect's v1.0 reverb payload and a custom type needs the
v1.1 payload with a fresh processing heartbeat; otherwise the status reports unavailable with
reason apo_cannot_apply_reverb and the tab's own reverb plays meanwhile.

ASSISTANT (MCP)

An AI assistant that supports the Model Context Protocol (for example Claude Desktop, Cursor or
VS Code) can control CrossFX if you allow it under Settings > Assistant (MCP). The switch is off
by default; the pane warns that the assistant receives the names of playback devices and of the
programs playing now, and that those names go to the assistant's service. Copy the configuration
snippet from the pane into the assistant (VS Code uses "servers" with "type": "stdio"), restart
the assistant, and keep CrossFX running. The assistant starts crossfx --mcp itself; there is no
network port and no token, and the bridge talks to the running CrossFX over its protected local
control channel. Its eleven tools act on the speakers' lane: they read the status, presets,
playback-device names and applications playing, switch the power, choose a preset or playback
device, and set master gain, bass, effects and equalizer bands. Lowering those governed values is
unrestricted; a raise is limited to a small step per call and never goes above the level you set
yourself in CrossFX, and selecting a preset or device is refused whole if it would raise one of
them further. Presets cannot be saved, deleted or renamed. The microphone's devices, settings and
data are not exposed, but the power switch is global: turning CrossFX off with the assistant also
stops the microphone's processing. The assistant's ceiling is kept only in memory; after a
restart the saved level, including assistant changes, is the limit. Another program of the same Windows
account running at medium integrity or above in another logon session can reach the same control
pipe, as it can drive the CrossFX window; low-integrity programs are refused.

KEYBOARD SHORTCUTS

Settings > General > Keyboard shortcuts runs six commands from anywhere: the power, the window, the
next and the previous preset, the next playback device and the next speed mode. None is set until
you set one. Click a row (or press Enter in it) and press the keys: a letter or a digit with at
least two of Ctrl, Alt, Shift and Win; F1 to F12, an arrow, Insert, Delete, Home, End, Page Up, Page
Down or a numeric-pad key with at least one of Ctrl, Alt and Win; or F13 to F24 alone. Esc cancels,
Backspace or Delete clears the row. A shortcut that Windows keeps for itself, that another row has
or that another program holds is refused, with the reason under the row, and the old one stays.
CrossFX installs no keyboard hook. On a keyboard layout with AltGr, Ctrl+Alt with a letter or
a digit is also what AltGr with that key types, so such a shortcut takes that character from every
program; a line under the row names it.

UPDATES

CrossFX does not update itself. The first time its window appears it asks whether it may look for a
newer version once a day; closing the question counts as no. If you say yes, it asks GitHub
(api.github.com, over HTTPS) for the latest release, at most once in 24 hours, and tells you once
when there is a newer one, with a button that opens its page. The request carries nothing about you
or your computer, not even the version you run, and nothing is downloaded. The switch, "Check now"
and the last result are in Settings > Help; when CrossFX last asked is in update-check.toml in
%LOCALAPPDATA%\CrossFX, which uninstalling removes.

DEVICES THAT GO AWAY AND COME BACK

A monitor that goes to sleep, a dock or a headset that is switched off takes its sound device with
it, and CrossFX plays on the next one meanwhile. When the device is back, CrossFX gives the sound to
it again, however low it ranks in the priority list, unless you picked another device meanwhile or
a better-ranked one was connected. A monitor's audio (HDMI or DisplayPort) goes a moment before
Windows says the PC is sleeping, so CrossFX waits 2.5 seconds in silence for it before it moves the
sound to the speakers; after a wake every lane waits up to 5 seconds, once, for the device that
went with the sleep.

NO SOUND?

While CrossFX plays from the virtual device (the FxSound driver or a cable) to your speakers or
headphones, the volume slider of Windows and the volume keys set the virtual device's volume, not
the real one's. A real device that is muted or at 0 % in Windows therefore stays silent whatever you
do with them; the original FxSound could leave a device so. About eight seconds after the sound
should have reached such a device, CrossFX says "No sound: … is muted in Windows" (or "… is at 0% in
Windows") in its window, with the button "Open Windows settings", which opens that device's page (on
Windows 10, the Sound control panel). Turn Windows' usual volume down first, then switch the mute
off or raise the volume there a little at a time.

With the window hidden, CrossFX shows a Windows notification only if the device was already silent
when the sound started, and none while "Hide notifications" is on. It tells of each silence once. If
it says nothing, look at the device's own mute and volume in Windows' sound settings, or run
"C:\Program Files\CrossFX\crossfx.exe" --status in a Command Prompt: it has a real_output line while
the device is muted or at 0 %. Check also that the output device picked in CrossFX's window is the
one you listen on. CrossFX never unmutes a real device, and changes the volume only of a device you
had leveled (below).

QUIETER THAN WINDOWS SHOWS?

For the same reason the sound is quiet when the real device's own volume is low, whatever the slider
of Windows shows. Below 50 % CrossFX says "It is quieter than Windows shows: …" with two buttons.
"Level" keeps what you hear as loud as it is (it is quieter for a moment), sets the real device to
its full level and lowers the slider of Windows by as much; from then on the slider tells the truth.
CrossFX then keeps the volume of that device in line with the slider: when you close CrossFX, turn
its processing off or move the sound to another device, and after a crash, the device first gets the
volume you hear, and at the next start CrossFX takes over the volume it finds there. While CrossFX
plays to it, the device itself is at its full level, so a program that plays straight to it would be
louder; a call does, because CrossFX leaves Windows' default for communications on your own device.
So CrossFX looks twenty times a second whether another program plays straight to the device, and
Windows tells it when another program opens a stream there; the device then goes down to the volume
you hear as soon as the stream is opened, or within about a twentieth of a second, while what you
play through CrossFX stays as loud as it was; it goes up again no sooner than 30 seconds later, in a
silence in which nobody else plays to it. "Stop" in Settings > Audio ends this: the device gets the
volume you hear, and the slider of Windows goes to 100 %. "Leave it" keeps a device as it is until
its volume is 50 % or more.
Settings > Audio always has a row about it under the list of devices: "Level" there works at any
volume, as long as the device has more than 1 dB to go; where there is nothing to level, the button
is grey and the row says why (the device is at its full volume, its volume cannot be read, it is
muted or at 0 %, it is a virtual device, or the sound does not go through CrossFX now). "Level" does
nothing while another program plays straight to that device or while the original FxSound runs. A
Bluetooth headset that sets its volume itself gets "Open Windows settings" in place of "Level":
Windows does not know how loud such a headset really plays.

A CLICK WHEN A PAGE IS PAUSED?

A browser that is paused, sought or reloaded ends its sound in the middle of a wave, which is heard
as a click. While processing is on, CrossFX lets such a sound die away within 8 milliseconds and
starts the next one without the step. It cannot find a cut while another program plays at the same
time, and with "Like the original FxSound LLC" set to "Interface and sound" it leaves the sound as
the original has it.

SPATIAL SOUND

Windows Sonic, Dolby Atmos, DTS and the like belong on one device. Settings > Audio > Device
effects… (the button at the right of the title) says where, with your devices' names: on at the
speakers you hear, off at the device CrossFX takes the sound from (the FxSound device or the cable);
games and films in 5.1 or 7.1 then reach you as stereo. Under it the window gives, for the device
you hear, its spatial sound, the effects that run there and whose effects are installed; for the
device CrossFX takes the sound from, its spatial sound; and the chosen microphone when Voice Clarity
is on there. When spatial sound is on at both devices, or Voice Clarity and CrossFX's noise
reduction clean the same microphone, a notice says so, once for each device and at most one in a
run; "Keep" in the window leaves things as they are, and "Open Windows settings" there goes to the
device's page. CrossFX only reads these settings, without administrator rights, and never changes
them: Windows does not let a program.

CALIBRATING SPEAKERS AND HEADPHONES

Settings > Audio > Calibrate… (the button at the right of the "Level" row) opens a window for the
device CrossFX plays on. What you save there is kept for that device and plays in front of the sound
card, after the volume; with nothing saved the sound is exactly as before. CrossFX never changes the
volume of a device for it.

The channel check plays a short, quiet test sound on one channel at a time (it starts below the
level of ordinary music, is louder only when you press "Louder", is quieter still in headphones
until you say you listen to speakers, and ends by itself after a second and a half) and asks where
you heard it. Left and right swapped are put back, a channel that is quieter is evened out, and the
two front speakers are balanced so that a sound from both comes from the middle. For separate
speakers a listening test finds one that is connected the wrong way round (plus and minus swapped);
CrossFX corrects it only when you press "Use the correction". Pause other sound first.

The headphone profile evens out how your model of headphones sounds. CrossFX ships no profile and
downloads none: "Open autoeq.app" opens that site in your browser, where you find your model,
choose "EqualizerAPO ParametricEq" under "Select equalizer app" and press the download arrow (you do
not need to install Equalizer APO). Choose the file in CrossFX, drop it on the window or paste its
text. A file is read whole or refused whole, with the line it cannot use. The profile plays in front
of the presets and makes the sound a few dB quieter, so that loud passages stay clean; "Hold to
compare" plays the sound without it at the same loudness, and a profile that is switched off or
removed lets the sound rise slowly, at most 3 dB a second.

For separate speakers the calibration window also offers manual speaker delays (0.00 to 20.00 ms
for each position, typed in and range-checked; the farthest speaker needs no delay, the nearer
ones are delayed to meet it, and the added latency max minus min is shown) and a microphone
measurement. The measurement plays two quiet timing bursts per press to find the relative level
and arrival delay of each non-LFE speaker from up to three positions per burst (all groups share
one fixed reference channel), or five short bass sweeps from five microphone places around your
seat to lower up to six room booms between 30 and 300 Hz by at most 12 dB (cuts only, dips are
never boosted, Q up to 8, the same cuts on every channel including LFE). Any of the five places
can be repeated on the result screen. It needs separate speakers (not headphones and not the
built-in-speakers answer), a raw microphone on Windows (an endpoint without RAW support is refused
honestly), and no active device effect on the output; Bluetooth microphones, virtual cables and
Windows' own mic array for built-in speakers are refused with the reason shown. "Louder" is offered
only when the result is too noisy or its SNR is below 30 dB, and not when the Windows volume
itself limits the test. The measurement signal is -14 dBFS RMS, uses the same quiet-start caps as
the channel check, and saved calibration never feeds back into it; music fades around it through
the calibrated stages. Room correction cannot fix dips, cannot measure a subwoofer's arrival
delay (use manual delay for LFE), and no full-range microphone correction is offered in 1.2.
The measurement is unavailable in APO render mode (the status reports reason
sound_mode_unsupported) and in "Like the original FxSound LLC" with sound; the ordinary
microphone calibration wizard for the voice chain still works in the capture APO path through
its temporary stream.

Some sound cards show their speakers and their headphone socket as one device, and CrossFX cannot
tell which is in use: what you save for it plays on both, and the window asks, when it matters,
whether you plug headphones into this device. Processing of the sound card or its software behind
CrossFX (Settings > Audio > Device effects…) can change what a test sound tells you. The calibration
is off while "Like the original FxSound LLC" is set to include the sound, and stops when CrossFX
quits, as a preset does. In 1.2 these corrections, the channel check, speaker delays, room cuts,
microphone measurement and the soft stop are applied in the virtual-device sound modes; in APO
render mode they are not applied, and microphone measurement is unavailable there. "Remove
calibration" in the window's first page deletes a device's.

WHAT IS IN THIS FOLDER

  crossfx.exe       the program
  crossfx-driver-setup.exe
                    the helper that installs and removes FxSound LLC's driver (the setup program
                    and the .msi only)
  crossfx-apo-setup.exe, crossfx_apo.dll
                    the APO registration helper and CrossFX's render and microphone audio effects
                    for Windows 11 (the x64 setup program and .msi only; not in the .zip)
  presets\          the factory presets: Factsoft and BonusPresets (.fac), Input (.toml)
  drivers\fxvad\    FxSound LLC's driver: its licences (LICENSE, license.rtf) and NOTICE.txt, and
                    in x64\ the driver package, installed on every non-ARM64 copy of the x64
                    setup program and .msi whether or not you chose to install the driver
  LICENSE           CrossFX's licence, the GNU Affero General Public License 3 or later
  NOTICE.txt        the credits, the third-party components and FxSound LLC's driver
  COPYING.rnnoise   BSD-3-Clause, for the RNNoise noise suppression built into crossfx.exe
  OFL.noto          SIL Open Font License 1.1, for the Noto fonts built into crossfx.exe
  OFL.manrope       SIL Open Font License 1.1, for the Manrope font built into crossfx.exe
  UFL.ubuntu        Ubuntu Font Licence 1.0, for the Ubuntu Light font built into crossfx.exe
  MIT.hack          MIT and Bitstream Vera licences, for the Hack font built into crossfx.exe
  MIT.emoji-icons   MIT licence, for the icons (from emoji-icon-font) built into crossfx.exe
  THIRD-PARTY-NOTICES.txt
                    licences and copyright notices of the Rust libraries built into crossfx.exe
  README.txt        this file

The setup program and the .msi install CrossFX into Program Files, and only there, for every account
on the computer; it can be uninstalled from the list of installed apps in Windows Settings.
Uninstalling removes the shortcuts, the start-up entry of the account that uninstalls and what
CrossFX keeps for itself in %LOCALAPPDATA%\CrossFX (the notifications' icon, the crash guard's
restart mark and logs, the last crash report, the record of the update check, unfinished temporary
files). It also removes CrossFX's APO registrations (render and microphone) and its APO files if
the effect was ever set up. It keeps your settings in %APPDATA%\CrossFX and, in
%LOCALAPPDATA%\CrossFX, the files that hold your own choices: the browser script's key
(browser.toml), the record of the default devices (claimed-defaults.toml, fxvad-defaults-done.toml)
and the record of the levels CrossFX left on the FxSound device and on the real devices you
levelled (fxsound-level.toml), by which a device left raised is lowered at the next start. Before
it removes anything, the uninstaller closes CrossFX and lowers a device you levelled that CrossFX
could not lower itself (after a power cut, say) to the volume you heard it at; a device whose
volume you have changed since is left as it is; the repair's last log line names each default
still claimed and each device still recorded as raised, by endpoint ID and with levels. A device
that is not connected then (a monitor on HDMI or DisplayPort that is switched off, a USB DAC or a
dock that is unplugged) stays as it is: connect it before you uninstall. The setup program's
uninstaller reads the files of the account whose rights allowed the uninstall, so with another
administrator's account it lowers nothing; the .msi reads those of the account that started the
uninstall. An upgrade keeps everything. The setup program asks whether to remove the driver as
well; the .msi removes it without asking. CrossFX removes the driver only if it installed it, and
not while the original FxSound is installed; if a program named FxSound.exe is running during the
uninstall, the FxSound device stays: install CrossFX again and uninstall it with that program
closed, and it is removed.

The .zip needs no installation: unpack it into a folder of your own, such as one in your user
folder (%LOCALAPPDATA%\Programs), and run crossfx.exe, keeping the presets folder beside it. Not
into a folder other accounts can change, as they can any new folder directly on C:\: whoever
replaces crossfx.exe there decides what runs when you start it. Before deleting a copy from the
.zip, turn off "Launch on system startup" in its settings, or Windows keeps trying to start it at
every login.

After an unexpected stop CrossFX restarts itself once and says so. What a stop leaves, the last
panic's message and the crash guard's log, is in %LOCALAPPDATA%\CrossFX (last-panic.txt,
guard.log): attach them to a report. The simplest report is the one that Settings > Help > Save
diagnostics... writes: one text file, where you choose, with the versions, what --status --json
and --self-test say, your audio devices and the end of those two files. It leaves out your settings
and anything that looks like a secret, but it names your audio devices and the programs that use
them, so look through it before you attach it. CrossFX sends nothing anywhere.

Source code, issues and releases: https://github.com/blackixxce12/CrossFX


CrossFX для Windows
===================

CrossFX — бесплатная программа для улучшения звука, созданная на основе открытого кода FxSound и
переписанная на Rust: эквалайзер, эффекты и заводские шаблоны оригинального FxSound для всего, что
воспроизводит Windows. Её делают участники проекта CrossFX, и это не FxSound от FxSound LLC; обе
программы можно установить на один компьютер, хотя оригинал не нужен (см. раздел о драйвере). Если
FxSound уже установлен и вы хотите от него отказаться, сначала удалите его, а затем запустите
установщик CrossFX: пока оригинал установлен, драйвер не ставится.

Программа работает в 64-разрядной Windows 10 версии 1703 (сборка 15063) и новее и в Windows 11.

РЕЖИМЫ ЗВУКА

Обычно CrossFX обрабатывает звук, который попадает на виртуальное устройство воспроизведения;
режим звука определяет, как именно. В режиме APO (Windows 11) виртуального устройства для вывода
звука нет: собственный эффект CrossFX работает внутри звукового движка Windows на ваших колонках
или наушниках. В «Настройки > Экспериментальное» две вкладки: «Аудиовыход» выбирает обработку
динамиков, а «Аудиовход» — обработку микрофона независимо от неё. На вкладке «Аудиовыход» четыре
пункта в таком порядке.

  APO                  Собственный эффект обработки звука CrossFX в звуковом движке Windows
                       (Windows 11 x64; его несут установщик и .msi для x64). Подробности — в
                       разделе «APO (WINDOWS 11)» ниже.
  Виртуальный кабель   VB-CABLE от VB-Audio (https://vb-audio.com/Cable/, распространяется за
                       добровольные пожертвования, устанавливаете его вы сами) или другой
                       виртуальный кабель. CrossFX не устанавливает, не скачивает и не включает
                       его в свой состав.
  Драйвер FxSound (установлен CrossFX)
                       Драйвер FxSound LLC из программы установки CrossFX или из пакета .msi.
  Драйвер FxSound (установлен отдельно)
                       Драйвер FxSound, который установила другая программа, например
                       оригинальный FxSound. CrossFX пользуется им и никогда не меняет его.

По умолчанию CrossFX выбирает режим сам: сначала драйвер FxSound, который установил CrossFX, затем
драйвер, который установила другая программа, затем APO в Windows 11, когда он может работать, затем
виртуальный кабель. Если вы выбрали пункт вручную, вернуть автоматический выбор можно ссылкой
«Выбирать автоматически» под списком. Если режим нельзя использовать, окно объясняет почему, и
CrossFX переходит к следующему. Пока работает оригинальный FxSound, CrossFX уступает ему динамики в
любом режиме: не обрабатывает их звук и не меняет устройство воспроизведения по умолчанию, о чём
говорит в окне; когда оригинал закрыт, обработка возобновляется. Звонки остаются на устройстве,
которое вы выбрали для них, а звук, который программа выводит в монопольном режиме, не
обрабатывается; в режиме APO ещё и неподдерживаемый формат устройства, режим потока, отличный от
обычного, и устройство, для которого Windows не даёт подходящей точки вывода, звучат без обработки.
Если другая программа заняла устройство в монопольном режиме, CrossFX останавливается, возвращает
звук и просит повторить попытку, когда та программа освободит устройство.

В Windows «Шаблон по приложению» работает по одному шаблону за раз в режимах с виртуальным
устройством: пока действует шаблон приложения, он применяется ко всему звуку, который обрабатывает
CrossFX; пока играет что-то ещё, сменить шаблон может только приложение, чьё окно впереди. Строка
в списке режимов звука называется «По одному», а в окне «Подробнее…» написано «Шаблон приложения
действует на весь звук». В режиме APO шаблонов по приложению нет.

Вкладка «Аудиовход» выбирает путь микрофона независимо от режима вывода: «Микрофон CrossFX (APO)»
или «Виртуальный кабель», по умолчанию сохранено «Выбирать автоматически». Явный «Микрофон CrossFX
(APO)» запускает микрофонный эффект в Windows 11 x64 при любом режиме вывода и даже при
установленном виртуальном кабеле; явному «Виртуальному кабелю» нужен свободный кабель (второй, если
вывод занимает единственный), и он никогда не переходит на APO; «Выбирать автоматически» сохраняет
правило 1.2.0 (сначала свободный кабель, микрофонный APO только при выводе APO и без свободного
кабеля). См. «APO (WINDOWS 11)» и «МИКРОФОН».

ОФОРМЛЕНИЕ

«Настройки > Оформление» меняют только вид окна, но не звук: шаблоны и эффекты остаются прежними.
Там девять цветовых тем («По умолчанию», Nord, Gruvbox, Dracula, Tokyo Night, Rosé Pine, Kanagawa,
Everforest и «Рождество»), шесть стилей визуализатора звука в окне Pro (классический, «Волна»,
«Полосы спектра», «Зеркальный импульс», «LED-матрица» и «Полярное сияние») и три праздничных
эффекта (снегопад, праздничная гирлянда и радужный логотип). В теме «Рождество» снег и гирлянда
включаются автоматически, пока вы их не измените; снег и гирлянда двигаются только пока звук
активен или затихает, и в тишине не запрашивают перерисовку окна. «Меньше движения» отключает
снег, гирлянду и радужный логотип и включает классический визуализатор. Семь тем по чужим схемам
сохраняют свои названия и сделаны по палитрам Nord (Sven Greb, MIT), Gruvbox (Pavel Pertsev, MIT),
Dracula (Zeno Rocha и участники Dracula Theme, MIT), Tokyo Night (Folke Lemaitre, Apache-2.0),
Rosé Pine (Rosé Pine, MIT), Kanagawa (Tommaso Laurenzi, MIT) и Everforest (sainnhe, MIT); их
уведомления и тексты лицензий лежат в THIRD-PARTY-NOTICES.txt. Внешняя тема только тёмная;
--status сообщает нарисованную тему и пресет (theme, theme_preset).

APO (WINDOWS 11)

APO (Audio Processing Object) — собственный эффект CrossFX, который Windows загружает в свой
звуковой движок (audiodg.exe). Он обрабатывает колонки или наушники, которыми вы реально
пользуетесь, без виртуального устройства «FxSound Speakers» и без кабеля для вывода звука: ваше
устройство по умолчанию остаётся вашим, а ползунок громкости Windows — это громкость этого
устройства. Эффект обрабатывает вывод звука в обычном слоте эффектов для 16–192 кГц и
2–8 каналов. В режиме APO без виртуального кабеля CrossFX может также зарегистрировать свой
микрофонный эффект («CrossFX microphone») на одном выбранном подходящем микрофоне без эффектов
производителя — см. «МИКРОФОН».

  Что нужно. Windows 11 x64, CrossFX из программы установки или .msi (в переносном архиве .zip
  файлов APO нет), включённые улучшения звука устройства, отсутствие активного набора эффектов
  Windows и выключенное интеллектуальное управление приложениями (Smart App Control). Эффект не
  подписан: при включённом Smart App Control режим APO недоступен, и CrossFX использует драйвер
  FxSound или кабель. Виртуальные устройства, отключённые устройства и устройства на других шинах
  работать с ним не могут.

  Настройка и удаление. Откройте «Настройки > Экспериментальное > Аудиовыход» для эффекта вывода и
  «Аудиовход» для микрофонного эффекта; каждый пункт пишет, почему он не может работать, когда не
  может. «Настроить…» (или щелчок по пункту, пока он не настроен) спрашивает подтверждение, а затем
  права администратора; Windows может перезапустить свою звуковую службу, и звук на мгновение
  пропадёт. На вкладке «Аудиовыход» кнопка «Настроить…» регистрирует эффект вывода и, когда для
  выбранного микрофона нужен микрофонный путь, заодно микрофонный эффект CrossFX в том же запуске
  помощника; на вкладке «Аудиовход» «Настроить…» регистрирует только микрофонный эффект.
  «Восстановить» и «Запустить сейчас…» исправляют регистрацию, если Windows не загрузила эффект или
  ждёт перезапуска звуковой службы (показывается как ожидающая). «Удалить APO…» на вкладке
  «Аудиовыход» убирает только регистрацию эффекта вывода, а «Удалить APO…» на вкладке «Аудиовход» —
  только регистрацию микрофонного эффекта; каждая кнопка сначала спрашивает подтверждение, звук
  может кратко пропасть, некоторым программам может понадобиться перезапуск. Если звуковая служба
  Windows занята, удаление завершится после перезагрузки Windows. Удаление CrossFX тоже убирает оба
  эффекта. CrossFX никогда не регистрирует эффект вывода, пока установлен оригинальный FxSound или
  выбранным режимом работает драйвер FxSound, установленный CrossFX; драйвер FxSound остаётся первым
  выбором там, где он установлен.
  Эффект не подписан: при включённом Smart App Control режим APO недоступен, и CrossFX использует
  драйвер FxSound или кабель. У микрофонного эффекта те же ограничения: Windows 11 x64, установка из
  setup.exe или .msi (не .zip), не ARM64, Smart App Control выключен; подходящий микрофон — аппаратный,
  без списков чужих эффектов, без активного набора эффектов Windows кроме стандартного набора Voice
  Clarity, с включёнными улучшениями звука и форматом 1–2 канала в 16–192 кГц.

  Пока эффект работает. Он обрабатывает звук выбранными в CrossFX шаблонами и эффектами. Когда
  CrossFX закрывается, выключает обработку или падает, срок его аренды истекает (не позже
  нескольких секунд, обычно сразу при обычном выходе), и звук возвращается без обработки с
  громкостью самого устройства; сквозной режим — побитово точная задержанная передача без скрытого
  усиления. Если эффект не загрузился, CrossFX убирает свою запись с устройства и переходит к
  следующему режиму, показав причину.

  Микрофон в режиме APO. Путь микрофона выбирается на вкладке «Аудиовход» независимо от вывода.
  Для явного «Микрофона CrossFX (APO)» нужен подходящий аппаратный микрофон без собственных эффектов
  производителя (нет списков чужих эффектов, нет активного набора эффектов Windows кроме стандартного
  набора Voice Clarity, улучшения звука включены, 1–2 канала в диапазоне 16–192 кГц); тогда
  выбранный микрофон обрабатывается микрофонным эффектом CrossFX в звуковом движке Windows даже при
  выводе через драйвер или кабель и при установленном виртуальном кабеле: голосовая цепочка и
  эхоподавление по источнику, который выбирает Windows. При выводе через драйвер или кабель источник
  эха может быть виртуальным устройством; если в звонках слышно эхо, выберите «Виртуальный кабель»
  как аудиовход. «Настройки > Микрофон» показывают
  «Обрабатывается в Windows эффектом CrossFX» (или «для программ звонков» в сборке только для
  звонков), недоступный для изменения пункт «Выбирает Windows: …» как «Источник эха» (если слышно
  эхо, сделайте устройством по умолчанию — или устройством связи по умолчанию — то, куда играет
  программа звонка; неизвестная роль читается как устройство вывода по умолчанию), подсказку о RAW
  там, где он поддерживается (сама подсказка говорит только о RAW, примечание о Voice Clarity — в
  «Подробнее…» вкладки «Аудиовход»), и кнопки «Настроить…»/«Восстановить»/«Запустить сейчас…» для
  подходящего микрофона, который не настроен, не зарегистрирован, не загружен или ждёт перезапуска.
  Voice Clarity на этом микрофоне, скорее всего, выключена, пока там настроен эффект, и возвращается
  после его удаления. Программы, открывающие микрофон в режиме RAW (браузеры), получают его без
  обработки там, где RAW поддерживается; монопольный режим обходит эффект; при неверном формате
  источника в ответе будет reference_format, и цепочка работает без эхоподавления; задержка берётся
  на каждую блокировку (держится, пока эффект включён, 0 когда выключен), а живого индикатора
  микрофона в этом пути нет. Микрофонный эффект регистрируется только при настройке/восстановлении
  на одном выбранном нужном микрофоне, никогда установщиком и никогда фоновой задачей, а скрытая
  системная задача «CrossFX Engine Repair» удаляет его примерно за минуту, когда микрофон больше не
  нужен (выбран другой микрофон, на «Аудиовходе» выбран «Виртуальный кабель» со свободным кабелем,
  обработка микрофона выключена или микрофонный APO больше не выбран), возвращая Voice Clarity;
  «Удалить APO…» на вкладке «Аудиовход», «Восстановить» и удаление CrossFX тоже его убирают.
  Регистрация, ждущая перезапуска звуковой службы, помечается restart_pending с кнопками «Запустить
  сейчас…»/«Восстановить» и не удаляется как сломанная; общий шаг регистрации принимает одно
  решение о перезапуске звуковой службы для вывода и микрофона. Мастер калибровки в этом пути
  записывает через временный поток только для измерения: RAW там, где поддерживается; иначе эффект
  отключается и до двух секунд ждётся новая блокировка без обработки (при неудаче — «Микрофон
  использует другая программа…» или «CrossFX не смог убедиться, что звук микрофона не
  обрабатывается…»), и эффект возвращается один раз после конца измерения или ошибки. Строки
  выпускного гейта M1, M4, M7, M8 и M9 для микрофонного эффекта прошли живую проверку продукта
  на компьютере владельца 21.12.2026.

  Чего эффект не делает в 1.2. Калибровка колонок и наушников, проверка каналов, задержки колонок,
  поправки комнаты, измерение уровня и задержки колонок микрофоном и мягкая остановка применяются в
  режимах с виртуальным устройством, а в режиме APO (вывод) не применяются (обычный мастер
  калибровки микрофона для голосовой цепочки по-прежнему использует собственный временный поток в
  микрофонном пути). Звук, который программа выводит в монопольном режиме, звонки на устройствах с
  отдельным режимом связи, где Windows обходит эффект вывода, потоки RAW вывода и неизвестные
  режимы воспроизведения проходят мимо эффекта вывода. Шаблонов по приложению у него нет. В
  микрофонном пути функция «звук компьютера вместе с микрофоном» недоступна, пока работает
  микрофонный эффект (причина pc_sound_in_mic).

ШАБЛОН ПО ПРИЛОЖЕНИЮ

Раздел «Настройки > Приложения» есть и в Windows. Его заголовок — «Шаблон по приложению»: в
Windows одновременно работает один шаблон («В Windows одновременно работает один шаблон: пока
действует шаблон приложения, он применяется ко всему звуку, который обрабатывает CrossFX»), а
пока играет что-то ещё, сменить шаблон может только приложение, чьё окно впереди. В списке —
приложения, звук которых слышал CrossFX: сначала играющие сейчас, у каждого свой список шаблонов
для вывода («Шаблон CrossFX» снова следует за устройством вывода) и заполненная точка у
приложения, чей шаблон сейчас действует.

  Что видно в окне. Пока действует шаблон приложения, в поле шаблона написано «Gaming ·
  Battlefield 6» (подсказка: «Выбран для приложения «%s» в разделе «Настройки > Приложения».
  Ваши изменения сейчас попадут в этот шаблон.»); подсказка в трее добавляет «шаблон ·
  приложение». В списке режимов звука строка называется «По одному», в «Подробнее…» — «Шаблон
  приложения действует на весь звук». Выбранный вручную шаблон при действующем шаблоне
  приложения показывается без имени приложения и с уведомлением: «Этот шаблон действует, пока
  играет «%s». Чтобы сменить его насовсем, откройте «Настройки > Приложения».» Выбор шаблона
  самого приложения снова отменяет ручной выбор. При автоматической смене всплывающего
  уведомления нет.

  Как выбирается шаблон. Приложение со своим шаблоном берёт управление, когда его звук слышен в
  одиночку. Пока играет что-то ещё, взять управление может только приложение, чьё окно было
  впереди 3 секунды без перерыва и чей звук слышен. Если приложение слышно в 25 слотах по 200 мс
  (всего 5 секунд), оно считается установившимся и держит шаблон через паузы до 30 секунд:
  остановленный поток или закрытый процесс уступает через 0,5 с, когда звучит что-то ещё, или
  через 10 с в тишине; короткий сигнал, который так и не установился, уступает сразу или через
  10 с тишины; установившийся молчащий поток — через 30 с. Приложение, уступившее дважды за 60 с
  из-за другого звука, исключается на 60 с. Если более общее правило уступает более точному
  правилу, следующему за устройством вывода, оно остаётся им перекрытым.

  Как меняется звук. Автоматическая смена при играющем звуке идёт плавно 1 секунду за 20 шагов;
  при смене раскладки эквалайзера кривая посередине выравнивается, меняет раскладку и снова
  поднимается. Правка или выбор шаблона сразу завершают плавный переход на цели. Автоматические
  смены ждут, пока удерживают элемент управления, открыто меню шаблона, сохранения, переименования
  или удаления, ещё 2 с после этого, а после правки — пока окно остаётся впереди, плюс 2 с (ожидание
  заканчивается после 60 с без ввода в окно). Смена правила в настройках или через --app-preset,
  как и забывание приложения, действует сразу, обходит это ожидание и отменяет ручной выбор.
  Выключение питания или отключение выходной линии сразу завершают правило и ручной выбор и
  возвращают ваш собственный шаблон без плавного перехода.

  Ваш собственный шаблон. output_preset на диске — всегда ваш собственный шаблон: правило,
  автоматическая смена и ручной выбор никогда не меняют его и запомненный шаблон устройства.
  Правки при действующем правиле идут в слышимый шаблон; «Перезаписать» и «Отменить» действуют на
  тот шаблон, для которого были предложены; выбор другого шаблона играет без записи, а «Сохранить
  как новый» — как ручной выбор; переименование переносит правила, ваш собственный шаблон и записи
  устройств только там, где стояло старое имя; удаление ручного выбора возвращает шаблон правила, а
  удаление шаблона правила завершает его правила и возвращает ваш собственный; сброс заново
  загружает слышимый шаблон. Выбор шаблона устройства в «Предпочтении устройств вывода» тихо
  делает его вашим собственным, пока правило остаётся в силе.

  Команды и ограничения. --app-preset APP=PRESET, --list-apps и --watch работают как в Linux;
  --app-input-preset в Windows отклоняется («presets for applications that record are not available
  on Windows»), а правило ввода, уже записанное в apps.toml, сохраняется и не используется.
  --preset при действующем правиле включает ручной выбор и пишет, до какого момента он действует;
  --undo_preset и --overwrite_preset отклоняются на 3 секунды после автоматической смены («Шаблон
  только что сменился на «%s». Ничего не сохранено и не отменено.»), а их ответ всегда называет
  шаблон, с которым они работали. --status добавляет output.app_rule (app, binary, preset,
  own_preset) и
  строку «app rule: Gaming, for Battlefield 6 (own preset: Music)»; его верхнеуровневый preset —
  просто имя шаблона с возможной «*». apps[].routed.output и --list-apps называют собственный
  шаблон правила, пока правило действует (маршруты потоков остаются null); --watch сохраняет
  app_routed, означающее, что шаблон этого приложения действует. --self-test добавляет
  session_meters — можно ли читать измерители сеансов. Программы, использующие один исполняемый
  файл, — одно приложение; приложения со своим исполняемым файлом — разные. У микрофона в Windows
  правил нет, и в режиме APO шаблонов по приложению нет. Значения времени выше — начальные;
  живые проверки на реальном компьютере ещё предстоят.

ДРАЙВЕР FXSOUND

Программа установки и пакет .msi могут установить виртуальный аудиодрайвер FxSound Audio Enhancer
(fxvad 14.1.0.0) от FxSound LLC: без изменений, в том виде, в каком его публикует FxSound LLC, и
с подписью аттестации Microsoft; это не значит, что Microsoft проверила его или одобряет.
fxvad: Copyright (C) 2021 FxSound LLC. Portions Copyright (c) 1997-2000 Microsoft Corporation,
all rights reserved. Драйвер основан на образце Virtual Audio Device Driver от Microsoft:
изменения FxSound LLC распространяются по лицензии GNU AGPL 3.0, а части, взятые из образца
Microsoft, — по Microsoft Limited Public License 1.1. Тексты обеих лицензий лежат в папке
drivers\fxvad вместе с файлом NOTICE.txt о самом драйвере.

Исходный код — в том виде, в каком его опубликовала FxSound LLC
(https://github.com/fxsound2/fxsound-driver/tree/v14.1.0.0, коммит 2771cd28); поставляемый
двоичный файл собран FxSound LLC в 2021 году, раньше этого тега. Копия лежит по адресу
https://github.com/blackixxce12/fxsound-driver, а архив fxsound-driver-v14.1.0.0-source.zip
прилагается к каждому выпуску, в который входит драйвер.

Распространение: CrossFX включает драйвер на условиях, которые FxSound LLC изложила в
https://github.com/fxsound2/fxsound-app/issues/668 (теперь это
https://github.com/fxsound2/fxsound-app/discussions/683); в
https://github.com/fxsound2/fxsound-driver/issues/10 FxSound LLC написала, что не возражает
против распространения драйвера в CrossFX на этих условиях. CrossFX не связан с FxSound LLC.

Драйвер устанавливается, если вы его выбрали: флажок отмечен по умолчанию в мастере программы
установки и пакета .msi, а при тихой установке драйвер ставится, только если это указано в
командной строке (/MERGETASKS="fxvad" для программы установки, ADDLOCAL=ALL для .msi). Драйвер
есть только в программе установки и в пакете .msi; в переносном архиве .zip его нет, и ни один
установщик не предлагает его на ARM64 в этой версии. В каждой копии для не-ARM64, установленной
этими установщиками x64, файлы пакета кладутся в drivers\fxvad\x64, даже если сам драйвер не
выбран, — чтобы «Установить драйвер» в настройках мог поставить его позже. Драйвер
устанавливается, только если драйвера FxSound ещё нет, и никогда не заменяет более новый. CrossFX
удаляет драйвер, только если сам его установил, и никогда не удаляет, пока установлен
оригинальный FxSound. О проблемах с драйвером, который установил CrossFX, сообщайте в проект
CrossFX, а не в FxSound LLC.

В «Настройки > Экспериментальное > Аудиовыход» пункт 3 («Драйвер FxSound (установлен CrossFX)»)
предлагает «Установить драйвер» и «Удалить драйвер», когда установка из setup.exe или .msi несёт
помощник. Каждое действие спрашивает подтверждение и один запрос прав администратора, блокирует
кнопки на время работы и сообщает об итоге и коде ошибки. «Установить драйвер» ставит поставляемый
драйвер, когда драйвера FxSound нет; отказ, если установлен или запущен оригинальный FxSound,
если есть драйвер FxSound другой программы, а также на ARM64. «Удалить драйвер» показывается
только для драйвера, установленного CrossFX, и ни одно из действий не показывается, пока запущен
оригинальный FxSound (это надёжно проверяет процесс FxSound.exe): сначала выполняется проверка только на чтение, и
если другая программа установила драйвер на устройство CrossFX, задаётся второй вопрос (по
умолчанию «Нет» — оставить устройство); драйвер не трогается, пока установлен или запущен
оригинальный FxSound, в сеансе другого пользователя или если CrossFX не смог вернуть устройство
воспроизведения по умолчанию, и может попросить перезапуск Windows. CrossFX помнит удалённый или
отклонённый в установщике драйвер (FxvadDeclined в HKLM\SOFTWARE\CrossFX): обновление через
setup.exe или .msi не возвращает его, если только вы снова явно не выберете задачу/компонент
драйвера, а удаление CrossFX стирает эту отметку. Если драйвер FxSound от другой программы был
виден и пропал, драйвер FxSound не установлен, а вы его не отклоняли и не удаляли, CrossFX один раз
предлагает установить поставляемый драйвер кнопкой «Установить драйвер» — в окне или уведомлением
Windows при скрытом запуске (никогда не открывая окно при запуске). Ручные кнопки остаются
доступными в любом случае.

При установке драйвера Windows делает новое устройство FxSound устройством по умолчанию для всех
звуков, в том числе для звонков. Программа установки сразу возвращает прежние устройства по
умолчанию, а после установки из .msi это делает сам CrossFX при первом запуске. Если нужна
перезагрузка, CrossFX вернёт их при первом запуске после неё. Затем, пока CrossFX работает, он
использует устройство FxSound для музыки и системных звуков. Звонки остаются на вашем устройстве.

Если драйвер не удалось установить, CrossFX всё равно работает с виртуальным кабелем. Программа
установки пишет журнал — текстовый файл «Setup Log» в вашей папке Temp; .msi пишет журнал только
по запросу: удалите CrossFX и установите его заново командой
msiexec /i crossfx-1.2.1-windows-x64.msi /l*v crossfx-install.log
Что означают коды установки (12, 13, 20 и 21) и что делать, объясняет README на странице
https://github.com/blackixxce12/CrossFX.

ФАЙЛЫ НЕ ПОДПИСАНЫ

Файлы CrossFX для Windows не подписаны. При первом запуске установщика или .msi SmartScreen
может показать «Система Windows защитила ваш компьютер»: нажмите «Подробнее», затем «Выполнить в
любом случае»; для каждого файла Windows спросит один раз.

Интеллектуальное управление приложениями (Smart App Control, Windows 11) строже. Пока оно
включено, неподписанные программы и установщики блокируются без кнопки «Выполнить в любом
случае» — в том числе сам CrossFX и его удаление: пока эта защита включена, CrossFX не
запустится и не удалится. Собственный звуковой эффект CrossFX (APO, Windows 11) тоже не подписан:
при включённом Smart App Control режим APO недоступен, и CrossFX использует драйвер FxSound или
кабель. Чтобы установить или удалить CrossFX, выключите её: «Безопасность
Windows» > «Управление приложениями и браузером» > «Параметры интеллектуального управления
приложениями». По словам Microsoft, в последних обновлениях Windows эту защиту можно снова
включить без переустановки системы. Пока она включена, CrossFX не работает.

Если после блокировки CrossFX пропал звук, снова выберите свои динамики в «Параметры > Система >
Звук» (в новых сборках Windows 11 приложение «Параметры» называется «Настройки»).

Драйвер FxSound LLC, который могут установить установщик и .msi, подписан Microsoft (подпись
аттестации); SmartScreen и интеллектуальное управление приложениями реагируют на собственные
неподписанные файлы CrossFX.

ВЫБОР В ПРОГРАММЕ УСТАНОВКИ

На странице задач программы установки есть группа «Ярлыки и автозагрузка» с тремя флажками:
«Добавить CrossFX в меню „Пуск“» (отмечен), «Создать ярлык на рабочем столе» и «Запускать CrossFX
вместе с Windows» (не отмечены). Ярлыки создаются для всех учётных записей компьютера, и при
удалении CrossFX исчезают оба. Флажок «Запускать CrossFX вместе с Windows» делает для учётной
записи, из которой запущена установка, то же, что переключатель «Настройки > Общие > Автоматически
запускать при входе в систему»: при входе этой учётной записи CrossFX запускается скрыто, в трее;
выключить автозапуск можно тем же переключателем. Снятый флажок никогда ничего не удаляет: при
установке поверх CrossFX сохраняются ярлыки и автозапуск, которые у вас уже есть, а автозапуск,
выключенный вами позже, заново не включается. Флажок драйвера, расположенный ниже этой группы,
описан выше.

При тихой установке программа установки создаёт только ярлык в меню «Пуск». Всё остальное нужно
указать в командной строке одним списком имён задач: /MERGETASKS="fxvad,desktopicon,autostart"
устанавливает драйвер (fxvad), создаёт ярлык на рабочем столе (desktopicon) и включает запуск вместе
с Windows (autostart). Автозапуск включается только для той учётной записи, из которой запущена
установка; если её запускает система развёртывания от имени SYSTEM, CrossFX не будет запускаться ни
у кого. Укажите только то, что нужно, а чтобы не создавать ярлык в меню «Пуск», добавьте в список
!startmenuicon. При тихой установке из .msi создаётся ярлык в меню «Пуск», а драйвер ставится только
с ADDLOCAL=ALL.

Установщик и .msi для x64 также несут файлы APO (crossfx-apo-setup.exe и crossfx_apo.dll); в
архиве .zip их нет, и на ARM64 установщики их не используют. После установки драйвера установщик
регистрирует эффект в Windows 11, только когда это нужно и разрешено (выбран режим APO или драйвер
FxSound не работает, а APO выбран по умолчанию); иначе его можно настроить в любой момент в
«Настройки > Экспериментальное > Аудиовыход» (или «Аудиовход» для микрофонного эффекта).

МИКРОФОН

У микрофона свой тракт через виртуальный кабель: CrossFX выводит обработанный голос на его сторону
воспроизведения, а программы для звонков и записи берут звук с его стороны записи (у VB-CABLE это
«CABLE Output»); пока тракт работает, эта сторона служит микрофоном по умолчанию. У драйвера
FxSound нет стороны записи, поэтому обычному микрофонному тракту нужен кабель, а если динамики
занимают единственный кабель, то второй. Вкладка «Настройки > Экспериментальное > Аудиовход»
выбирает между «Микрофоном CrossFX (APO)» и «Виртуальным кабелем», по умолчанию сохранено «Выбирать
автоматически»: явный APO запускает микрофонный эффект даже при установленном виртуальном кабеле и
при любом режиме вывода, явный «Виртуальный кабель» никогда не переходит на APO, а «авто» сначала
берёт свободный кабель и выбирает микрофонный APO только при выводе APO и без свободного кабеля.
Тракт выключен, пока вы не выберете микрофон. Пока нет пригодного пути (свободного кабеля или
микрофонного APO там, где его поддерживают компьютер и выбранный микрофон), микрофоны серые: щелчок
по одному из них открывает «Настройки > Экспериментальное > Аудиовход» и объясняет почему; как
только путь появится, микрофоны снова станут обычными. Перед голосовой цепочкой стоит
эхоподавление: оно убирает из сигнала микрофона звук, который вы слышите, чтобы собеседник не слышал
самого себя, даже если вы в наушниках. Эхоподавление включено, пока вы не выключите его в разделе
«Настройки > Микрофон > Эхоподавление», и берёт эхо с того устройства воспроизведения, которое вы
слышите: CrossFX находит его сам. Если CrossFX выбрал не то устройство или не нашёл никакого, укажите
нужное там же, в пункте «Источник эха». В микрофонном пути APO источник выбирает Windows, и пункт
только для чтения («Выбирает Windows: …»; подсказка называет устройство вывода по умолчанию или
устройство связи по умолчанию, а неизвестная роль читается как устройство вывода по умолчанию). Если микрофон
поддерживает режим RAW, CrossFX записывает его без обработки Windows (например, без Voice Clarity).
Голос тогда может звучать тише, чем в 1.0; громкость можно вернуть калибровкой микрофона
(«Настройки > Микрофон > Калибровать микрофон...») или компенсирующим усилением шаблона голоса. Если
вы калибровали микрофон в 1.0, откалибруйте его заново: та калибровка сделана по звуку, уже
обработанному Windows. Перед измерением CrossFX просит поставить музыку и видео на паузу. Шум
комнаты он сравнивает с громкостью вашего голоса, поэтому результат не зависит от того, какой
уровень выставлен у микрофона. Если сам микрофон слишком тихий или перегружен, CrossFX скажет об
этом и предложит кнопку «Открыть параметры Windows». Громкость микрофона CrossFX никогда не меняет.
Если в настройках 1.0 тракт микрофона был включён, при первом запуске 1.1 он заработает сразу, без
нового вопроса. В микрофонном пути APO мастер калибровки записывает через временный поток только для
измерения: в RAW там, где он поддерживается; иначе эффект отключается и до двух секунд ждётся новая
блокировка без обработки (при неудаче — «Микрофон использует другая программа…» или «CrossFX не смог
убедиться, что звук микрофона не обрабатывается…»), и эффект возвращается один раз после конца
измерения или ошибки. Живого индикатора микрофона в этом пути нет; программы, открывающие микрофон
в RAW (браузеры), получают его без обработки там, где RAW поддерживается, монопольный режим обходит
эффект, а при неверном формате источника в ответе будет reference_format, и цепочка работает без
эхоподавления. Скрытая задача «CrossFX Engine Repair» убирает эффект примерно за минуту, когда
микрофон больше не нужен, возвращая Voice Clarity; «Удалить APO…», «Восстановить» и удаление
CrossFX тоже его убирают, а регистрация, ждущая перезапуска звуковой службы, показывается ожидающей
с кнопками «Запустить сейчас…»/«Восстановить». Строки выпускного гейта M1, M4, M7, M8 и M9 для
микрофонного эффекта прошли живую проверку продукта на компьютере владельца 21.12.2026.

Если микрофон захватывается не так, как при калибровке (сейчас RAW, а тогда звук обрабатывал
Windows, как в калибровке 1.0), или его уровень в Windows с тех пор изменился больше чем на 3 дБ,
«Настройки > Микрофон» вместо цифр последней калибровки пишет «Сигнал микрофона изменился:
повторите калибровку»; уровень CrossFX только читает. Калибровка видит гул и перегрузку до того, как
звук пройдёт через цепочку самого CrossFX, поэтому вторая калибровка не отменяет первую; гейт она
настраивает по шуму комнаты, каким его оставляет подавление шума; гарнитуру, а в Windows и
микрофон в ноутбуке узнаёт по устройству и дожидается, пока проснётся микрофон Bluetooth; а если
во время измерения на компьютере что-то играло, результат скажет об этом: поставьте музыку и
видео на паузу и повторите измерение.

ЗВУК КОМПЬЮТЕРА ВМЕСТЕ С МИКРОФОНОМ

«Настройки > Микрофон > Звук компьютера вместе с микрофоном» (по умолчанию выключено) добавляет в
обработанный микрофон то, что другие программы играют через устройство вывода CrossFX (или
устройство воспроизведения по умолчанию), чтобы собеседник слышал игру или видео вместе с вашим
голосом. Функция работает только пока запущена программа записи и включена обработка микрофона; если
программа записи не определена, ничего не добавляется. Попроцессная петля (Windows 11 или Windows 10
сборки 20348 и новее) исключает программу записи, её окна, дочерние процессы и все процессы с тем же
исполняемым файлом; системные звуки Windows не добавляются; программа, которая захватывает только
воспроизведение (петлю), не обнаруживается и остаётся известной границей. Звук компьютера
подмешивается после всей голосовой цепочки на −6 дБ с плавным переходом 30 мс и мягким
ограничителем только для составляющей компьютера (голос не меняется), с кольцом 0,48 с и
регулировкой дрейфа. В старых Windows или если программы записи, процессы, устройства вывода или
захват не удаётся определить, ничего не добавляется, и причина показывается. --status --json
добавляет pc_sound_in_mic (on, running, detail: пусто, microphone_off, starting, idle, no_output,
old_windows, capture_unknown, process_unknown, render_unknown или unavailable), в текстовом статусе
есть строка pc_sound_in_mic: пока функция включена или заблокирована, а --watch выдаёт событие
pc_sound_in_mic. В микрофонном пути APO (на вкладке «Аудиовход»
выбран или настраивается «Микрофон CrossFX (APO)») точки подмешивания в выводе нет, поэтому пока
работает микрофонный эффект, функция недоступна: путь становится none с причиной pc_sound_in_mic,
нужен путь с кабелем/трактом.

РЕЖИМЫ СКОРОСТИ В БРАУЗЕРЕ

Режимы скорости «Обычный», «Замедленный», «Ускоренный» и «Замедленный + реверб» замедляют или
ускоряют треки в веб-плеерах, а высота звука меняется вместе со скоростью; «Замедленный + реверб»
добавляет ещё и реверберацию. Она затихает вместе со звуком: после паузы, конца трека или отключения
звука гаснет в пределах 0,4 с для каждого вида реверберации и не накладывается на то, что играет
дальше (в самой вкладке для этого нужен текущий скрипт для браузера ревизии 7: «Настройки > Браузер
> Обновить скрипт для браузера…», если у вас ещё старый). Режимы работают
через небольшой скрипт, который CrossFX передаёт браузеру. Нужен Tampermonkey, Violentmonkey или
ScriptCat (один менеджер на профиль браузера). Установите скрипт один раз кнопкой «Настройки >
Браузер > Установить скрипт для браузера...» и нажмите «Установить» в менеджере, затем обновите
вкладки с плеерами (F5); если скорость не меняется, полностью закройте браузер и откройте его снова.
В Chrome, Edge, Brave и других браузерах на Chromium один раз включите ещё у менеджера переключатель
«Allow User Scripts» («Разрешить пользовательские скрипты»), а в Firefox один раз разрешите
ScriptCat пользовательские скрипты: about:addons > ScriptCat > «Разрешения». Работа проверена в
декабре 2026 года в Brave, Microsoft Edge и Firefox Nightly со всеми тремя менеджерами; другие
браузеры на Chromium и Gecko тоже должны работать. Пока скрипт ни разу не подключился, режимы
«Замедленный», «Ускоренный» и «Замедленный + реверб» серые в заголовке окна, в меню вида Lite и в
трее: щелчок по такому режиму не включает его, а сообщает, что нужно установить скрипт, называет
путь («Меню» (три полоски рядом с названием CrossFX) > «Настройки» > «Браузер» > «Установить скрипт
для браузера…») и предлагает кнопку установки (такой же пункт «Установить скрипт для браузера…» есть
в трее и в меню вида Lite). Скрипт подключается, когда в браузере, где он установлен, открыта
страница с плеером. С первого подключения кнопки работают как обычные, перезапускать CrossFX не
нужно. Они снова станут серыми, если браузер какое-то время играет через CrossFX, а скрипт не
отвечает (CrossFX смотрит только на то, идёт ли из браузера звук, но не на то, что именно играет).
То же бывает на сайтах, которые скрипт не трогает (веб-мессенджеры, игровые порталы, веб-плееры на Web Audio),
пока не открыта страница с другим плеером. Режим, заданный параметром --speed-mode или сохранённый с
прошлого запуска, показывается как выбранный и в этом случае. В разделе «Настройки > Браузер» также
настраиваются скорость каждого режима, сила реверберации, запоминание режима после перезапуска и то,
показывать ли режимы скорости вообще. Когда режимы скорости используются, CrossFX слушает адрес
127.0.0.1 (порт 27463, 21463, 23463 или 25463) для своего скрипта для браузера; из сети к нему не
подключиться, и ничего не уходит с компьютера. В Tampermonkey, Violentmonkey и ScriptCat скрипт
никогда не обновляется с этого порта. Greasemonkey не поддерживается. CrossFX отвечает только
программам вашей учётной записи: браузер, запущенный от имени администратора, когда CrossFX запущен
без этих прав, может не получить ответа и будет играть с обычной скоростью, поэтому запускайте их
одинаково. Чтобы удалить скрипт, удалите в менеджере «Режимы скорости CrossFX» (в браузере на
английском — «CrossFX speed modes»): удаление CrossFX его не убирает (плееры тогда играют с обычной
скоростью). Ключ скрипта, файл browser.toml в %LOCALAPPDATA%\CrossFX, намеренно остаётся, как и
настройки.

В «Настройки > Браузер» для «Замедленный + реверб» есть пять видов реверберации: «Комната», «Зал»
(по умолчанию), «Пластина», «Атмосфера» и «Собор», у каждого свои значения по умолчанию, и семь
ползунков: сила (10–100 %), затухание / RT60 (0,2–6,0 с), предзадержка (0–200 мс), мягкость верхов
(1–16 кГц), срез низких частот (20–1000 Гц), срез высоких частот (2–20 кГц; при 19,5 кГц и выше
фильтр выключен) и ширина стерео (0–2), плюс «Сбросить настройки реверберации». «Зал» по умолчанию
без изменений побитово совпадает с «Залом» 1.1, а шаблоны и их звучание не меняются; смена вида
или ползунка проходит без щелчка. В режиме APO «Зал» по умолчанию идёт через данные реверберации
v1.0, а для другого вида нужны данные v1.1 и свежий признак работы эффекта; иначе статус сообщает
unavailable с причиной apo_cannot_apply_reverb, и пока звучит реверберация самой вкладки.

ПОМОЩНИК (MCP)

ИИ-помощник, поддерживающий протокол Model Context Protocol (например, Claude Desktop, Cursor
или VS Code), может управлять CrossFX, если вы разрешите это в разделе «Настройки > Помощник
(MCP)». Переключатель по умолчанию выключен; панель прямо предупреждает, что помощник получает
названия устройств воспроизведения и запущенных сейчас программ и что эти названия передаются в
сервис помощника. Скопируйте настройку подключения из панели в помощника (в VS Code используется
раздел «servers» со значением «"type": "stdio"»), перезапустите помощника и оставьте CrossFX
запущенным. Помощник сам запускает crossfx --mcp; сетевого порта и токена нет, а мост говорит с
запущенным CrossFX по его защищённому локальному каналу управления. Его одиннадцать инструментов
действуют на тракт динамиков: читают состояние, шаблоны, названия устройств воспроизведения и
играющие приложения, включают и выключают питание, выбирают шаблон или устройство
воспроизведения, задают общую громкость, бас, эффекты и полосы эквалайзера. Убавлять эти
управляемые значения можно без ограничений; прибавка ограничена небольшим шагом за запрос и
никогда не поднимается выше уровня, который вы выставили сами в CrossFX, а выбор шаблона или
устройства отклоняется целиком, если он поднял бы какое-то из них ещё выше. Шаблоны нельзя
сохранять, удалять или переименовывать.
Устройства, настройки и данные микрофона помощнику недоступны, но переключатель питания общий:
выключение CrossFX из помощника останавливает и обработку микрофона. Предел помощника хранится
только в памяти; после перезапуска сохранённый уровень, включая изменения помощника, становится
ограничением. Другая программа той же учётной записи Windows, работающая с обычным уровнем
целостности или выше в другом сеансе входа, может обратиться к тому же каналу управления, как и
к окну CrossFX; программы с низким уровнем целостности получают отказ.

ГОРЯЧИЕ КЛАВИШИ

«Настройки > Общие > Горячие клавиши» запускают из любого окна шесть команд: питание, окно,
следующий и предыдущий шаблон, следующее устройство вывода и следующий режим скорости. Пока вы
ничего не назначили, ни одно сочетание не действует. Щёлкните строку (или нажмите в ней Enter) и
нажмите нужные клавиши: букву или цифру вместе по меньшей мере с двумя из Ctrl, Alt, Shift и Win;
F1–F12, стрелку, Insert, Delete, Home, End, Page Up, Page Down или клавишу цифровой панели вместе
по меньшей мере с одной из Ctrl, Alt и Win; либо F13–F24 без других клавиш. Esc отменяет запись,
Backspace или Delete очищает строку. Сочетание, которое Windows оставляет за собой, которое уже
назначено в другой строке или занято другой программой, не принимается: причина написана под
строкой, а прежнее сочетание остаётся. CrossFX не ставит перехватчик клавиатуры. В раскладках с
AltGr сочетание Ctrl+Alt с буквой или цифрой вводит и то, что вводит AltGr с этой клавишей, поэтому
такое сочетание отнимет этот символ у всех программ; какой именно, написано под строкой.

ОБНОВЛЕНИЯ

CrossFX сам не обновляется. Когда его окно появляется впервые, он спрашивает, можно ли раз в день
проверять, не вышла ли новая версия; если закрыть вопрос, это считается ответом «Нет». Если вы
согласились, CrossFX не чаще раза в сутки спрашивает у GitHub (api.github.com, по HTTPS) о
последнем выпуске и один раз сообщает, что вышла более новая версия: кнопка в сообщении открывает
страницу выпуска. В запросе нет сведений ни о вас, ни о вашем компьютере, даже номера вашей версии,
и ничего не скачивается. Переключатель, кнопка «Проверить сейчас» и результат последней проверки —
в «Настройки > Справка»; когда CrossFX спрашивал в последний раз, записано в update-check.toml в
%LOCALAPPDATA%\CrossFX, и при удалении этот файл убирается.

УСТРОЙСТВА, КОТОРЫЕ ПРОПАДАЮТ И ВОЗВРАЩАЮТСЯ

Монитор, ушедший в сон, док-станция или выключенная гарнитура уносят с собой звуковое устройство, а
пока его нет, CrossFX играет на следующем. Когда устройство вернулось, CrossFX снова отдаёт звук
ему, как бы низко оно ни стояло в списке приоритетов, если только за это время вы не выбрали другое
устройство и не подключили устройство выше по списку. Звук монитора (HDMI или DisplayPort)
пропадает чуть раньше, чем Windows сообщает о сне, поэтому CrossFX ждёт его 2,5 секунды в тишине и
лишь потом переводит звук на колонки; после пробуждения каждый тракт один раз ждёт до 5 секунд
устройство, пропавшее вместе со сном.

НЕТ ЗВУКА?

Пока CrossFX выводит звук с виртуального устройства (драйвера FxSound или кабеля) на ваши колонки
или наушники, ползунок громкости Windows и клавиши громкости меняют громкость виртуального
устройства, а не настоящего. Поэтому если у настоящего устройства в Windows выключен звук или
громкость 0 %, звука не будет: обычный ползунок и клавиши тут не помогут. В таком состоянии
устройство мог оставить оригинальный FxSound. Примерно через восемь секунд после того, как звук
должен был дойти до такого устройства, CrossFX пишет в своём окне «Звука нет: в Windows у устройства
„…“ выключен звук» (или «… громкость 0 %») и показывает кнопку «Открыть параметры Windows», которая
открывает страницу этого устройства (в Windows 10 — панель управления «Звук»). Сначала убавьте
обычную громкость Windows, затем включите там звук или понемногу поднимайте громкость.

Если окно скрыто, CrossFX показывает уведомление Windows, только если устройство было без звука уже
тогда, когда началось воспроизведение, и не показывает, если включён параметр «Скрыть уведомления».
О каждом таком случае CrossFX сообщает один раз. Если он ни о чём не сообщает, проверьте в
параметрах звука Windows, не выключен ли звук у самого устройства и какая у него громкость, или
выполните в командной строке "C:\Program Files\CrossFX\crossfx.exe" --status: пока у устройства
выключен звук или громкость 0 %, в ответе есть строка real_output. Проверьте также, что в окне
CrossFX выбрано то устройство вывода, на котором вы слушаете. CrossFX никогда не
включает и не выключает звук настоящего устройства, а громкость меняет только у того, которое
вы выровняли (см. ниже).

ЗВУК ТИШЕ, ЧЕМ ПОКАЗЫВАЕТ WINDOWS?

По той же причине звук тихий, если мала громкость самого настоящего устройства, что бы ни показывал
ползунок Windows. Если она ниже 50 %, CrossFX пишет «Звук тише, чем показывает Windows: …» и
показывает две кнопки. «Выровнять» оставляет громкость на слух прежней (на мгновение звук станет
тише), ставит настоящее устройство на полную громкость и на столько же опускает ползунок Windows:
дальше он показывает правду. После этого CrossFX сам согласует громкость этого устройства с
ползунком: когда вы закрываете CrossFX, выключаете в нём обработку или переводите звук на другое
устройство, а также после сбоя устройство сначала получает ту громкость, которую вы слышите, а при
следующем запуске CrossFX подхватывает громкость, которая на нём стоит. Пока CrossFX играет на это
устройство, его собственная громкость полная, и программа, которая играет прямо на нём, звучала бы
громче. Так играют звонки: роль устройства связи по умолчанию CrossFX оставляет за вашим
устройством. Поэтому CrossFX двадцать раз в секунду смотрит, не играет ли на устройстве другая
программа, а Windows сообщает ему, когда другая программа открывает на устройстве поток. Тогда
CrossFX опускает устройство до громкости, которую вы слышите: сразу, как только поток открыт, или
примерно через двадцатую долю секунды; то, что идёт через CrossFX, звучит по-прежнему.
Обратно устройство поднимается не раньше чем через 30 секунд и только в тишине, когда на нём
больше никто не играет.
Кнопка «Прекратить управление» в «Настройки > Аудио» это отменяет: устройство получает
громкость, которую вы слышите, а ползунок Windows встаёт на 100 %. «Оставить так» оставляет
устройство как есть, пока его громкость не станет 50 % или больше. В «Настройки > Аудио» под списком
устройств всегда есть строка об этом: «Выровнять» там работает при любой громкости, пока у
устройства остаётся запас больше 1 дБ; если выравнивать нечего, кнопка серая, а строка объясняет
почему (устройство уже на полной громкости, громкость не удаётся узнать, в Windows у устройства
выключен звук или стоит 0 %, это виртуальное устройство или сейчас звук идёт не через CrossFX).
«Выровнять» ничего не меняет, пока другая программа играет прямо на этом устройстве или работает
оригинальный FxSound. Для Bluetooth-наушников, которые регулируют громкость сами, вместо «Выровнять»
показывается «Открыть параметры Windows»: Windows не знает, насколько громко такие наушники играют
на самом деле.

ЩЕЛЧОК, КОГДА СТРАНИЦУ СТАВЯТ НА ПАУЗУ?

Если браузер ставит страницу на паузу, перематывает или перезагружает её, он обрывает звук на
середине волны, и это слышно как щелчок. Пока обработка включена, CrossFX даёт такому звуку
затихнуть за 8 миллисекунд, а следующий начинает без скачка. Если в это время играет ещё какая-то
программа, обрыв найти нельзя, а при «Как в оригинальном FxSound LLC» = «Интерфейс и звук» звук
остаётся таким же, как в оригинале.

ПРОСТРАНСТВЕННЫЙ ЗВУК

Windows Sonic, Dolby Atmos, DTS и подобное нужно включать на одном устройстве. «Настройки > Аудио >
Эффекты устройств…» (кнопка справа от заголовка) подсказывает, на каком, с названиями ваших
устройств: включить на колонках, которые вы слышите, и выключить на устройстве, с которого CrossFX
берёт звук (устройство FxSound или кабель); игры и фильмы 5.1 и 7.1 тогда звучат в стерео. Ниже в
этом окне для устройства, которое вы слышите, указано, включён ли пространственный звук и в каком
формате, какие эффекты работают и чьи эффекты установлены; для устройства, с которого CrossFX берёт
звук, — включён ли пространственный звук; а выбранный микрофон показан, если на нём включена Voice
Clarity. Если пространственный звук включён на обоих устройствах или Voice Clarity и шумоподавление
CrossFX очищают звук одного и того же микрофона, об этом CrossFX сообщает один раз для каждого
устройства и не больше одного раза за запуск; кнопка «Оставить как есть» в окне ничего не меняет, а
«Открыть параметры Windows» ведёт на страницу устройства. CrossFX эти параметры только читает, без
прав администратора, и никогда не меняет: Windows не даёт этого программам.

КАЛИБРОВКА КОЛОНОК И НАУШНИКОВ

«Настройки > Аудио > Калибровка…» (кнопка справа от строки «Выровнять») открывает окно для
устройства, на которое играет CrossFX. Сохранённое там относится к этому устройству и звучит перед
звуковой картой, после громкости; пока ничего не сохранено, звук точно такой же, как раньше.
Громкость устройства CrossFX для этого не меняет никогда.

Проверка каналов включает короткий тихий звук по одному каналу и спрашивает, откуда он был слышен.
Звук начинается тише обычной музыки, громче становится только по кнопке «Громче», в наушниках он ещё
тише, пока вы не скажете, что слушаете колонки, и сам заканчивается через полторы секунды.
Перепутанные левый и правый каналы CrossFX ставит на место, более тихий канал выравнивает, а две
передние колонки балансирует так, чтобы общий звук шёл из середины. У отдельных колонок короткая
проверка на слух находит колонку, подключённую в обратной полярности (перепутаны плюс и минус);
CrossFX исправляет её, только когда вы нажмёте «Исправить». Другой звук перед проверкой поставьте на
паузу.

Профиль наушников выравнивает звучание вашей модели. CrossFX не поставляет профилей и ничего не
скачивает: «Открыть autoeq.app» открывает этот сайт в браузере, там вы находите свою модель, в поле
«Select equalizer app» выбираете «EqualizerAPO ParametricEq» и нажимаете стрелку загрузки
(устанавливать Equalizer APO не нужно). Скачанный файл выберите в CrossFX, перетащите в окно или
вставьте его текст. Файл читается целиком или отклоняется целиком, с указанием строки, которую
CrossFX использовать не может. Профиль работает перед шаблонами и делает звук на несколько дБ тише,
чтобы громкие места не искажались; «Удерживайте для сравнения» включает звук без профиля с той же
громкостью, а выключенный или удалённый профиль возвращает громкость плавно, не быстрее 3 дБ в
секунду.

Для отдельных колонок в окне калибровки есть ручные задержки колонок (от 0,00 до 20,00 мс для каждой
позиции, вводятся с проверкой диапазона; дальней колонке задержка не нужна, ближние задерживаются до
неё, а добавленная задержка max − min показывается) и измерение микрофоном. Измерение играет две тихие
серии импульсов на одно нажатие и находит относительный уровень и задержку прихода каждой колонки,
кроме LFE, до трёх позиций за серию (все группы используют один общий опорный канал), либо пять
коротких басовых свипов из пяти положений микрофона вокруг места прослушивания, чтобы убавить до шести
комнатных пиков от 30 до 300 Гц не более чем на 12 дБ (только убавление, провалы не поднимаются, Q до
8, одинаковые поправки на всех каналах, включая LFE). Любое из пяти положений можно повторить на
экране результата. Нужны отдельные колонки (не наушники и не ответ «колонки встроенные»), RAW-микрофон
в Windows (устройство без поддержки RAW честно отклоняется) и отсутствие активного эффекта на выходе;
Bluetooth-микрофоны, виртуальные кабели и встроенный микрофон-массив для встроенных колонок
отклоняются с показом причины. Кнопка «Громче» предлагается, только если запись слишком шумная или её
SNR ниже 30 дБ, и не предлагается, если уровень ограничен самой громкостью Windows. Сигнал измерения —
−14 дБс RMS, с теми же тихими ступенями, что у проверки каналов; сохранённая калибровка в измерение не
попадает. Коррекция комнаты не исправляет провалы, не измеряет задержку сабвуфера (для LFE есть ручная
задержка), а полночастотная коррекция по микрофону в 1.2 не предлагается. В режиме APO (вывод)
измерение недоступно (статус сообщает причину sound_mode_unsupported) и в режиме «Как в
оригинальном FxSound LLC» со звуком; обычный мастер калибровки микрофона для голосовой цепочки
по-прежнему работает в микрофонном пути APO через свой временный поток.

Некоторые звуковые карты показывают колонки и разъём для наушников как одно устройство, и CrossFX не
знает, что подключено: сохранённое для него звучит и там, и там, а когда это важно, окно спрашивает,
подключаете ли вы наушники к этому устройству. Обработка в самой звуковой карте или её программе за
CrossFX («Настройки > Аудио > Эффекты устройств…») может изменить то, что говорит проверочный звук.
Калибровка не работает, пока в режиме «Как в оригинальном FxSound LLC» включён звук оригинала, и
перестаёт действовать, когда CrossFX закрыт, как и шаблон. В 1.2 эти поправки, проверка каналов,
задержки колонок, поправки комнаты, измерение микрофоном и мягкая остановка применяются в режимах с
виртуальным устройством; в режиме APO (вывод) они не применяются, и измерение микрофоном там
недоступно. «Удалить калибровку» на первой странице окна стирает калибровку устройства.

СОДЕРЖИМОЕ ЭТОЙ ПАПКИ

  crossfx.exe       сама программа
  crossfx-driver-setup.exe
                    помощник, который устанавливает и удаляет драйвер FxSound LLC (только в
                    программе установки и в пакете .msi)
  crossfx-apo-setup.exe, crossfx_apo.dll
                    помощник регистрации APO и собственные звуковые эффекты CrossFX для вывода и
                    микрофона в Windows 11 (только в установщике и .msi для x64; в архиве .zip их нет)
  presets\          заводские шаблоны: Factsoft и BonusPresets (.fac), Input (.toml)
  drivers\fxvad\    драйвер FxSound LLC: его лицензии (LICENSE, license.rtf) и NOTICE.txt, а в
                    x64\ — пакет драйвера; он ставится в каждой копии для не-ARM64 из программы
                    установки и пакета .msi для x64, независимо от выбора установки драйвера
  LICENSE           лицензия CrossFX — GNU Affero General Public License версии 3 или более
                    поздней
  NOTICE.txt        благодарности, сторонние компоненты и драйвер FxSound LLC
  COPYING.rnnoise   лицензия BSD-3-Clause для встроенного в crossfx.exe шумоподавления RNNoise
  OFL.noto          SIL Open Font License 1.1 для встроенных в crossfx.exe шрифтов Noto
  OFL.manrope       SIL Open Font License 1.1 для встроенного в crossfx.exe шрифта Manrope
  UFL.ubuntu        Ubuntu Font Licence 1.0 для встроенного в crossfx.exe шрифта Ubuntu Light
  MIT.hack          лицензии MIT и Bitstream Vera для встроенного в crossfx.exe шрифта Hack
  MIT.emoji-icons   лицензия MIT для встроенных в crossfx.exe значков (из emoji-icon-font)
  THIRD-PARTY-NOTICES.txt
                    лицензии и уведомления об авторских правах библиотек Rust, встроенных в
                    crossfx.exe
  README.txt        этот файл

Программа установки и пакет .msi устанавливают CrossFX в Program Files, и только туда, для всех
учётных записей компьютера; удалить его можно из списка установленных приложений в параметрах
Windows. При удалении убираются ярлыки, запись автозапуска той учётной записи, из которой идёт
удаление, и то, что CrossFX хранит для себя в %LOCALAPPDATA%\CrossFX (значок уведомлений, отметка
о перезапуске после сбоя и журналы, отчёт о последнем сбое, запись о проверке обновлений,
недописанные временные файлы). Он также убирает регистрацию APO (вывод и микрофон) и файлы APO,
если эффект настраивался. Остаются ваши настройки в %APPDATA%\CrossFX, а в
%LOCALAPPDATA%\CrossFX — файлы с вашим собственным выбором: ключ скрипта для браузера (browser.toml),
запись об устройствах по умолчанию (claimed-defaults.toml, fxvad-defaults-done.toml) и запись об
уровнях громкости (fxsound-level.toml) на устройстве FxSound и на настоящих устройствах, выровненных
кнопкой «Выровнять»: по ней устройство, оставленное поднятым, опускается при следующем запуске.
Прежде чем что-либо удалить, деинсталлятор закрывает CrossFX и опускает выровненное устройство,
которое CrossFX не смог опустить сам (например, после отключения питания), до громкости, на которой
вы его слышали; устройство, громкость которого вы с тех пор меняли, остаётся как есть; последняя
строка журнала этой проверки называет каждое всё ещё удерживаемое устройство по умолчанию и каждое
всё ещё записанное поднятым устройство по идентификатору конечной точки и уровням. Устройство,
которое в это время не подключено (выключенный монитор на HDMI или DisplayPort, отключённые USB-ЦАП
или док-станция), остаётся как есть: подключите его до удаления. Деинсталлятор программы установки
читает файлы той учётной записи, чьими правами разрешено удаление, поэтому с учётной записью другого
администратора он ничего не опускает; .msi читает файлы той учётной записи, которая начала
удаление. При обновлении сохраняется всё. Программа
установки спрашивает, удалять ли и драйвер; .msi удаляет его без вопроса. CrossFX удаляет драйвер,
только если сам его установил, и никогда не удаляет, пока установлен оригинальный FxSound; если во
время удаления была запущена программа с именем FxSound.exe, устройство FxSound остаётся: снова
установите CrossFX и удалите его, закрыв эту программу, — тогда устройство будет удалено.

Архив .zip устанавливать не нужно: распакуйте его в свою папку, например в папку внутри вашего
профиля (%LOCALAPPDATA%\Programs), и запустите crossfx.exe, не отделяя от него папку presets.
Только не в папку, которую могут изменять другие учётные записи, как любую новую папку прямо на
диске C:\: кто заменит там crossfx.exe, тот и решает, что запустится у вас. Прежде чем удалить
копию из архива, выключите в её настройках параметр «Автоматически запускать при входе в систему»,
иначе Windows будет пытаться запускать её при каждом входе.

После неожиданной остановки CrossFX один раз запускается сам и сообщает об этом. То, что
остаётся после остановки, — сообщение о последнем сбое и служебный журнал — лежит в
%LOCALAPPDATA%\CrossFX (last-panic.txt, guard.log): приложите эти файлы к сообщению об ошибке. Проще
всего приложить отчёт, который пишет кнопка «Настройки > Справка > Сохранить диагностику...»: один
текстовый файл в выбранное вами место, с версиями, ответами --status --json и --self-test, вашими
звуковыми устройствами и концом этих двух файлов. Ваших настроек и всего, что похоже на секрет, в
нём нет, но есть названия ваших звуковых устройств и использующих их программ, поэтому просмотрите
его, прежде чем прикладывать. CrossFX ничего никуда не отправляет.

Исходный код, сообщения об ошибках и выпуски: https://github.com/blackixxce12/CrossFX
