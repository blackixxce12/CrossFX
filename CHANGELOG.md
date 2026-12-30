# Changelog

All notable changes to CrossFX — called the FxSound Linux port (`fxsound-linux`) up to 0.5.0,
whose entries keep the names of their time. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [1.3.5] - 2026-12-30

CrossFX 1.3.5 lets you tune your headphones by ear, on Windows and Linux: a **Sweep** that finds the
places where they get louder or quieter, and a **Tonal balance** that asks which sound you like best
over your own music. Until you save one of them everything sounds as before.

### Added
- **Sweep (headphones).** **Settings > Audio > Calibrate… > Sweep…** plays a quiet tone, or a narrow
  band of noise, that glides from 1 kHz up to 16 kHz, and down again if you want. Hold a button, or the Up or Down
  key, while it sounds louder or quieter than before; then go through the places one by one: each can be
  repeated while you change how strong and how wide its correction is. A place is turned down by 9 dB
  or raised by 3 dB at most, and narrow dips between 6.5 and 10.5 kHz, or a tone that fades away at the top,
  are not raised at all.
- **Tonal balance (headphones).** **Tonal balance…** asks 4 to 12 questions while your own music plays
  in any program. Each is a slider: put it where the music sounds best, or say that you hear no
  difference. Every place of a slider plays equally loud, measured on the music that plays, so that
  the louder one does not win for being louder. From the answers CrossFX works out one smooth curve.
  It is the sound you like, not the one correct sound.
- Both come behind the headphone profile and in front of the presets. Each is switched on and
  removed on its own, and nothing gets louder than before. `--status` says only that a tuning plays
  (`tuning_active`), and none of its numbers is in the log. In APO mode the effect has to be the one
  of 1.3.5: until Windows loads it, the two pages say so and the rest of the calibration plays.

The way the questions are chosen and the marks are read comes from
[unveil-eq](https://github.com/EduardR02/unveil-eq) by EduardR02 (MIT). It was checked on made-up
listeners on the computer, not yet with people.

### Security
- **The D-Bus library is updated (Linux).** Another program of the same user could cut CrossFX off from
  D-Bus or make it use a lot of memory with one message
  ([RUSTSEC-2026-0740](https://rustsec.org/advisories/RUSTSEC-2026-0740.html),
  [RUSTSEC-2026-0741](https://rustsec.org/advisories/RUSTSEC-2026-0741.html)).

## [1.3.4] - 2026-12-28

CrossFX 1.3.4 is about one thing on Windows: with echo cancellation on, your voice no longer goes
missing when music starts while you talk in headphones. Nothing changes on Linux but the version.

### Added
- **What you hear the PC on: Automatic, Headphones or Speakers.** The list stands beside **Echo
  cancellation** in Settings > Microphone. With **Headphones** the echo canceller starts by counting
  on no echo, so your voice stays from the first moment; an echo that comes all the same is taken out
  once the canceller has found it. With **Speakers** the echo is taken out from the start, as before.
  **Automatic** goes by what Windows says of the device. Headphones in a computer's jack often count
  as speakers there: pick **Headphones** for them, and never while you listen on speakers, or the
  others hear the start of your music. In APO mode a change counts from the next time a program opens
  the microphone.

### Fixed
- **The voice under the start of music (Windows).** Until it had found an echo, or found that there
  was none, the echo canceller took the echo to be as loud as the music and muted what was quieter.
  In two recordings with Bluetooth headphones half a second and about a second of speech were lost.
  It now takes the echo to be no louder than the microphone allows. That also gives the voice back
  sooner on **Speakers**, where the first half second can still be lost. The new modes were measured
  on made-up sound on the computer, not yet in live use.

## [1.3.3] - 2026-12-28

CrossFX 1.3.3 changes one thing, on Windows and Linux: **Calibrate microphone** now listens to how
low your voice is before it cuts the low sounds. The presets and the calibrations you already have
sound as they did; to get the new low cut, calibrate the microphone once more.

### Changed
- **Calibrate microphone keeps a low voice whole.** In a room with mostly low noise, such as a fan or
  traffic, the calibration put the high-pass at 120 Hz, however quiet that noise was, and so took
  away the lowest part of a low voice. It now measures the pitch of the voice while you speak, and how
  far the noise lies under it, and keeps the cut under the pitch: at 80 Hz for most low voices, and in
  between for the voices in between. A high voice gets the 120 Hz as before, and so does a voice whose
  pitch cannot be told. A calibration that starts from the Headset preset keeps that preset's 120 Hz,
  which are there against the boom of a microphone close to the mouth.

## [1.3.2] - 2026-12-28

CrossFX 1.3.2 repairs one thing: on Windows, the microphone's calibration works again in **APO mode**
while echo cancellation is on. Nothing else has changed since 1.3.1.

### Fixed
- **Calibrate microphone (Windows, APO mode).** With **Echo cancellation** on, as it is by default,
  the calibration always ended with "The microphone delivered no signal." after the first three
  seconds, however well the microphone worked: CrossFX restarted its own measurement about ten times
  a second. It now measures to the end. Whoever switched echo cancellation off for the calibration
  can leave it on.

## [1.3.1] - 2026-12-28

CrossFX 1.3.1 is mostly fixes. On Windows, Settings and the other dialogs open in **windows of their
own**, much less echo comes back into the microphone after a pause in the music, and in **APO mode**
the effect no longer goes from the microphone or the speakers without a good reason. New everywhere
are the visualizer's intensity and the reverb in the speed popup. Presets, their sound and the
browser script are unchanged. After an update on Windows, restart the computer if CrossFX asks for
it, so that Windows loads the new effect.

**Known limits.** After you choose a folder in the preset import on Windows, another program's window
can come in front of CrossFX. With **Keep the original pitch** the browser stretches the sound, and
slowed music can tremble a little.

### Added
- **Visualizer intensity (Settings > Appearance).** A slider from 50 to 400 % says how strongly the
  visualizer moves, for the speakers and the microphone and in every style. Quiet sound gains the
  most, and loud sound keeps its shape. What you hear does not change; 100 % is as before.
- **The reverb in the speed popup.** The popup under the speed modes now also has the reverb's
  type (Room, Hall, Plate, Ambient, Cathedral), and it opens for Normal too while the reverb is
  added to Normal in Settings > Browser. Click the chosen mode once more, or right-click any.

### Changed
- **Settings and the other dialogs open in windows of their own (Windows).** As in the original
  FxSound, Settings, preset import and export and the questions CrossFX asks are separate windows,
  and so are the calibration wizards and the list of changes. They stand over the main window, can
  be dragged anywhere and have no buttons of their own on the taskbar, and the main window no longer
  grows or darkens for them. On Linux they are still drawn inside the main window.

### Removed
- **"Less motion" (Settings > Appearance).** It only held off what has switches of its own beside
  it: snow, the garland, the rainbow wordmark and the visualizer styles. Whoever had it on gets
  those switched off, and the Classic visualizer, once; nothing starts moving by itself.

### Fixed
- **A microphone that comes up after CrossFX is processed.** A USB microphone that Windows or Linux
  brought up a moment after CrossFX had started, as can happen after a restart of the computer,
  stayed unprocessed until it was chosen again.
- **CrossFX no longer takes the microphone's effect off without a reason (APO mode).** Switching
  the microphone's processing off, choosing or setting up another microphone, choosing a virtual
  cable that is missing or busy, the computer's sound with the microphone without a cable, and a
  mode that cannot run for now each took it off, and only another set-up with an administrator
  prompt brought it back. It now stays and passes the voice through unchanged while it is not in
  use. It goes when you click **Remove APO…**, uninstall CrossFX, choose **Virtual cable** and the
  cable does carry the microphone, or when Windows cannot load it. An effect that an earlier version
  has already taken off the microphone does not come back with the update: set it up once more with
  **Set up…** in Settings > Experimental > Audio input.
- **CrossFX no longer takes the effect off the speakers because of a moment's fault (APO mode).**
  When the effect's file could not be read for a moment, for example while an antivirus looked at
  it, the effect went from every playback device for good and the sound moved to another audio mode.
  CrossFX now goes on as before, and takes the effect off only when the fault has lasted 30 seconds,
  or when Windows does not load the effect while sound plays, and then only from the devices that
  have the fault. If sound goes unprocessed meanwhile, CrossFX leaves APO mode; Settings >
  Experimental shows why. If the effect is gone from the device you listen to, APO mode is not set
  up for it, even if other devices have the effect. After such a fault, a device that never had the
  effect is processed through the cable or the driver, if there is one.
- **The end of APO mode no longer moves the sound to another device (Windows).** When CrossFX went
  over to a virtual cable or the FxSound driver, by itself or by your choice, the sound could go to
  another device that stood higher in your order of devices. It now stays on the one you listen to.
- **A playback device chosen in Windows' settings in APO mode is kept (Windows).** At its next start,
  CrossFX moved the sound back to the device last chosen in CrossFX. It still does so when the
  effect is not set up on the device chosen in Windows' settings and APO mode went on without
  processing it, unless CrossFX follows the system's default device.
- **Without APO mode for want of its effect, CrossFX says how to get it back (Windows).** When
  Windows did not load the effect or it is not set up, and there is no cable or driver to use
  instead, the window advised installing VB-CABLE. It now names **Restore** or **Set up…**.
- **Echo comes back far less often with the first beats after a pause (Windows, echo
  cancellation).** While a held or fading chord played, CrossFX could lose track of how late the
  echo arrives, and the next beats after a pause then passed from the speakers into the microphone.
  In recordings from one computer, a beat after such a pause now loses most of its echo; a few
  hundredths of a second at its start can still pass, and so can the first second or two of loud
  music. `--status --json` now has `delay_ms` in `apo.microphone.alignment`.
- **No more advice to install VB-CABLE while the APO is only being started (Windows).** Setting the
  effect up restarts the audio service, and for a moment the window said that there was no virtual
  playback device. It now waits for the APO, and says so when all it needs is a restart.
- **CrossFX says when the microphone is not processed yet (APO mode).** A program that had the
  microphone open before the processing was switched on goes on hearing it unprocessed until every
  program using the microphone has closed it. The Microphone page now says so, and `--status --json`
  has `held_before` in `apo.microphone.meters`.
- **Snow, the garland, the wordmark and the visualizer no longer stutter while the window is dragged
  or its title bar is held (Windows).** They were drawn only a few times a second for as long.
- **The whole of a dialog's close button answers a click.** A click on a strip along its left edge
  did nothing.
- **Only the left mouse button drags the main window.** The right or the middle button, held on the
  title bar, no longer starts moving it.
- **"Device effects" no longer says that volume levelling is on when it does nothing (Windows).**
  Dolby's effect declares its leveler to Windows even at a strength of 0, as in the "Game" profile
  of many laptops. CrossFX now checks Dolby's and Realtek's own settings.
- **Another program can no longer cut CrossFX off from D-Bus (Linux).** With an unusual message, a
  program on your session bus could stop CrossFX's tray icon, notifications and D-Bus service until
  it was started again. The D-Bus library, zbus, is updated
  ([RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html)).

## [1.3.0] - 2026-12-25

CrossFX 1.3.0 lifts many limits of the **APO mode** on Windows 11: calibration and **Preset by
application** now work there, and the microphone effect takes far more microphones, has a live
meter and can be set up beside or instead of the maker's own effects. Everywhere it adds a
**hearing check**, correction with a measurement microphone's file, subwoofer alignment, a list of
headphone profiles and new options for the speed modes. Presets and their sound are unchanged.
Calibration you saved now plays in APO mode as well. After an update on Windows, restart the
computer so that Windows loads the new effect, and update the browser script in Settings > Browser.

**The virtual USB microphone is not in this release.** An experiment with usbip-win2 0.9.8.1 on
one Windows 11 PC, with Secure Boot and memory integrity off, connected the microphone (with
administrator rights), recorded 60 seconds in shared (RAW) and exclusive mode without gaps, and
survived a crash and repeated connections. Sleep, volume, call programs, browsers and OBS were not
checked, and Windows put its Voice Clarity effect on the new microphone, which silenced the test
tone. It needs a USB product id of CrossFX's own
([requested from pid.codes](https://github.com/pidcodes/pidcodes.github.com/pull/1494)) and the
mode itself; [ROADMAP.md](ROADMAP.md) has the rest.

### Added
- **Calibration in APO mode (Windows 11).** The headphone profile, levels, polarity, speaker
  delays, room bass cuts and the soft stop are applied by CrossFX's effect, and the channel check
  and the microphone measurement run there too. Until Windows has loaded the new effect, the
  calibration window says so. "Like the original FxSound LLC" with sound still switches it off.
- **Preset by application in APO mode.** It follows the applications that play to the device the
  effect runs on.
- **Live microphone meter and spectrum in APO mode.** While nothing records, CrossFX itself holds
  the microphone open as long as its page is visible, and says that Windows shows the microphone
  icon; the sound is not kept.
- **Options of the microphone effect (Windows).** **Set up…** or **Options…** can run CrossFX's
  effect together with the maker's effects or instead of them, turn on audio enhancements, process
  programs that ask for the raw microphone and keep programs from taking exclusive control. Each
  needs your consent and an administrator prompt; **Remove APO…** brings back what was there. The
  output effect has the options for enhancements and exclusive control.
- **Which microphone the APO works on (Windows).** Audio input and the Microphone page say whether
  the selected microphone suits it, needs your consent or cannot be used and why, and offer the
  connected microphones that do. A microphone moved to another USB port that Windows treats as new
  can be set up again with the same choices (**Set up again on this port**).
- **Hearing check (Calibrate… > Hearing check…).** For headphones: quiet tones from 500 Hz to
  8 kHz, one ear at a time, in up to 8 minutes, then a gentle correction of at most 6 dB that never
  makes a frequency louder than before. Off until you save it; not a medical test. Your answers stay
  in the settings file; in APO mode the resulting gains are also written to the audio device's
  properties in Windows.
- **A measurement microphone's file, and full-range correction.** **Microphone file…** reads the
  calibration file that came with the microphone; with it **Full range** measures your front
  speakers at five places and corrects 350 Hz–10 kHz with wide filters (at most +3 dB and −6 dB).
  Checked on simulated rooms only, not yet with real speakers and a measurement microphone.
- **Subwoofer alignment (Subwoofer…).** On an output with its own subwoofer channel, finds the
  delay, polarity and level that join the subwoofer to the front speakers. Not over Bluetooth.
  Checked on simulated rooms only, not yet with a real subwoofer.
- **Find your headphones….** Searches the open list of headphone profiles of the
  [OPRA](https://github.com/opra-project/OPRA) project (CC BY-SA 4.0). The list, about 2 MB, is
  downloaded from opra.roonlabs.net only when you press the button, and the request does not say
  which headphones you have. Files and autoeq.app work as before.
- **CrossFX's names on the virtual cable (Windows).** While CrossFX uses VB-Audio's virtual cable,
  the playback device it takes the computer's sound from is called **CrossFX Output** and the
  microphone it feeds **CrossFX Input**. Settings > Audio > **Cable names…** puts the old names
  back; so do leaving the cable for another mode and uninstalling. A name you gave yourself stays.
  The names change on every move between the cable and APO or the driver: choose the device again
  in programs that remember it by its name.
- **An APO item in the installers.** Setup.exe and the `.msi` let you choose whether to install the
  output effect, grey with the reason where it cannot run. Silent installs: `/MERGETASKS="apo"` or
  `"!apo"`, and `APOCHOICE=on` or `off`. The microphone effect is still set up in Settings.
- **Speed modes: pitch and range.** **Keep the original pitch**, and a **Wider speed range** of
  0.25×–4×.
- **Speed modes: rules for sites** (Settings > Browser > Sites), up to 64: a site keeps a speed
  mode of its own, whatever mode CrossFX is in. No rule applies with the power off.
- **Speed modes: controls on the page,** all off by default: keys (slower, faster, normal speed,
  speed up while held, A–B repeat) and a **CFX** badge with a small panel for the tab.
- **Reverb in Normal and Speed.** **Also add the reverb in:** adds it outside Slowed + Reverb.
- **Command line and D-Bus:** `--speed-rate` and `--keep-pitch`; `SetSpeedRate` and `SetKeepPitch`.
- **Assistant (MCP):** a twelfth tool, `set_speed_mode`; `get_status` adds `sound_mode` and
  `speed_mode`.
- **Status and watch:** new fields for the microphone effect's meters, the new calibration parts
  and the speed modes; `--watch` says which players the script leaves alone and how often it had to
  set a speed again.
- **Animate without sound too** (Settings > Appearance), off by default: snow, the garland and the
  rainbow wordmark move in silence and with the power off, but not while the window is minimised,
  hidden or behind the lock screen (on Linux, a locker that does not tell logind, such as i3lock,
  is not noticed). **Less motion** still turns them off.

### Changed
- **The microphone effect takes 1–8 channels at 8–384 kHz** (1.2 took 1–2 channels at
  16–192 kHz) and also processes programs that open the microphone in RAW mode, once you agree
  to that in its options.
- **Audio input calls the APO "APO",** as Audio output does.
- **Controls that have nothing to do say why.** In APO mode **Level** is grey, **Get VB-CABLE…** is
  offered only where the output could use a cable, and grey buttons in Settings name the reason.
- **All five reverbs sound different.** They begin the moment their pre-delay ends instead of 5 to
  10 ms later, their tails ring and waver less, and dragging the decay time no longer steps. Hall,
  the default, keeps its length, loudness and tone; with a slider moved, it no longer loses its
  highs to the pre-delay on a 44.1 kHz device. The Room has early reflections and falls away
  from its first moment. The low-pass of Room, Plate, Ambient and Cathedral cuts where its slider
  says, whatever the device's sample rate. All settings are unchanged. The browser script plays the
  same rooms, and its Hall now darkens as it fades, as CrossFX's own does.
- **The browser script is revision 8.** Update it in Settings > Browser to get the new options and
  the new reverbs.
- Built with egui 0.38.1 and the newest compatible versions of the other Rust libraries.

### Fixed
- **Microphone effect on microphones not at 48 kHz (Windows 11).** Such a microphone was left
  unprocessed or without noise suppression. An unusable echo reference now costs only the echo
  cancelling, not the voice chain; Windows' time stamps are used; the reference device's name is
  right on Windows 11 21H2–23H2; and switching noise suppression no longer shifts the sound.
- **The microphone keeps its effect** when it is unplugged, or when Windows switches the default
  microphone. A virtual cable is no longer taken for the microphone the effect works on, and
  `--next-input` and its shortcut skip cables. Under **Choose automatically**, an unsuitable
  microphone no longer leaves every microphone grey. Starting a copy from the `.zip` beside an
  installed CrossFX no longer takes the effect off the installation's microphone.
- **Hold to compare lasts as long as you hold it.** It let go by itself after 0.8 seconds.
- **A fifth audio stream is processed again,** and with VoiceMeeter as the default microphone the
  effect goes to the real microphone beside it.
- **APO mode and other programs.** Exclusive playback no longer removes the effect; sound and
  microphone are no longer silent after a sleep and a change of mode; CrossFX no longer fights the
  original FxSound or a device you chose in Windows over the default output; and a switch-off that
  Windows refuses is tried again, so sound is not processed twice.
- **Picking an output without the APO** now says so, keeps the preset of the device that really
  plays, switches the output on if it was off, and is not remembered as your device. **Prioritize
  new output devices** no longer saves a new device in APO mode.
- **Installers (Windows).** An upgrade with only the microphone set up no longer sets up the output
  effect; an audio restart is no longer blocked by an absent device or leaves the PC without sound;
  other programs' effects and your choice to remove the driver are kept; removal finishes after a
  restart, also on battery; and the signed-in user can start the microphone repair task.
- **Your PC's sound in the microphone** no longer inserts silence or clicks, hears a game started
  from the same launcher as the recording program, and notices a new recording program at once.
  Preset by application no longer holds its choice for 3 seconds after one failed listing.
- **Calibration.** Delay measurement no longer fails as "too noisy" from the room's own echo; a new
  measurement replaces the old levels; room correction leaves a speaker's own roll-off alone; test
  sounds played in quick succession with the driver or a cable no longer fail or stay at
  "Playing…"; and leaving the channel check plays what is saved at once.
- **Speed modes in the browser.** A player no longer drops to normal speed when one answer from
  CrossFX comes late or the video buffers, the script checks the speed a track really plays at,
  and Settings no longer says that no player is playing when CrossFX leaves one alone.
- **Small things in the window.** **Install driver**, **Remove driver** and **Get VB-CABLE…** can be
  reached with the mouse, Tab and touch; Escape in a field leaves the calibration open; a reverb
  type changed during a pause now plays; a switched-off equalizer is no longer heard during a preset
  glide; and Device effects… covers the devices the APO runs on.
- **On Windows the window's corners are clean:** CrossFX now draws the window's frame and shadow
  itself, in place of those of Windows, which left a notch in the corners. Snow no longer speeds up
  while the pointer moves.
- **Settings and diagnostics.** A settings file held by another program no longer loses keyboard
  shortcuts; a file that does not parse is reported by line number, without copying the line into
  the log or diagnostics; `--status`, `--watch` and the tray show the microphone as processing
  while the effect works; `--self-test` reports a broken output effect beside a sound microphone
  one; and the assistant's changes are checked against the equalizer you hear.
- **Settings are no longer lost over one damaged calibration key.** Setting that part anew wrote
  the key twice, and the next start began with the defaults. The new value now takes its place.
- **Translations.** Thirty-nine strings of the Bosnian translation, most of them about
  calibration, were in another language, and the Croatian “Audio” was in Hungarian.

## [1.2.2] - 2026-12-22

CrossFX 1.2.2 fixes the APO actions in Settings > Experimental on Windows: a chosen APO that
needs setting up, restoring or restarting keeps its panel and its primary button while the
pointer moves down to the buttons, so crossing the rows in between no longer changes the panel
and hides the action. Rows waiting for an audio-service restart or reload are selectable as
well. Settings, presets and their sound are unchanged.

### Fixed
- **APO action buttons reachable below the rows (Windows).** On both the Audio output and
  Audio input tabs the panel and the primary action (Set up, Restore, Start now) of the chosen
  APO stay while the pointer is below the rows; moving the mouse from the first APO row to the
  button no longer replaces it with another entry's panel. On the Audio output tab an APO row
  waiting for a restart or reload can be chosen like the one not set up yet. The buttons open
  the same confirmation dialogs and helper actions as before.

## [1.2.1] - 2026-12-22

CrossFX 1.2.1 makes the Windows sound modes and microphone independent choices and makes
**Install driver** and **Remove driver** honest about what is installed. Settings > Experimental
now has two tabs: **Audio output** (the four sound modes: APO, Virtual cable, FxSound driver
installed by CrossFX, FxSound driver installed separately) and **Audio input** (CrossFX
microphone (APO) or Virtual cable, with Choose automatically as the default). The microphone path
no longer depends on the output mode: an explicit CrossFX microphone (APO) runs on Windows 11 x64
even beside a virtual cable and whatever the output uses; an explicit Virtual cable never falls
back to the APO; `auto` keeps 1.2.0's behaviour. The driver-bearing x64 setup program and `.msi`
now always place the driver package files in `drivers\fxvad\x64` (not on ARM64) so that Install
driver is available later, and the driver actions respect the original FxSound's running process.
Presets and their sound are unchanged; settings files of 1.2.0 and earlier read as before.

### Added
- **Audio input tab (Windows).** Settings > Experimental > Audio input offers **CrossFX microphone
  (APO)** and **Virtual cable** (with **Choose automatically** as the saved default). It shows
  both rows with their honest reasons, the status line, **Choose automatically** and right-click
  reset, seven captioned detail lines (Needs, Windows 10, Echo reference, PC sound, Voice Clarity,
  Default device, The original FxSound), **Details...**, **Set up...** / **Restore** /
  **Start now...** and a capture-only **Remove APO...**. The Audio output tab keeps the four sound
  modes; its Microphone line now says "Chosen in Audio input" and its Details point to the new
  tab. Tabs are keyboard accessible (Tab, Enter/Space, Left/Right on a focused tab).
- **Independent microphone path.** `audio_input_mode = "auto" | "apo" | "cable"` in
  `settings.toml` (default `auto`; absent in older files; unknown values kept verbatim and run as
  `auto`). `input_enabled` remains the microphone processing switch. Explicit `apo` runs the
  capture effect regardless of the output mode and of an installed virtual cable; explicit `cable`
  requires a free virtual cable (a second cable when the output claims the only one), never falls
  back to the APO, and reports `no_cable`, `needs_second_cable` or `cable_in_use`. `auto` keeps
  1.2.0's rule: a free virtual cable first, then the capture APO only with an APO output and no
  free cable (eligible registered microphone -> `apo`, unregistered -> `not_set_up` with the
  Set up action, others their honest reason); with a non-APO output and no free cable, the
  microphone stays unprocessed and says why. While microphone processing is off both rows can be
  chosen and saved, the status says "Microphone processing is off", and no helper is started.
- **Capture-only and render-only APO helper actions.** `crossfx-apo-setup.exe` accepts
  `register --capture-only`, `repair --capture-only`, `remove --capture-only` and
  `remove --render-only` (the existing `remove` without flags still removes both for the
  uninstaller). Capture-only registration runs the same elevation, journal, host, Console SID
  and DLL checks as path E, touches only the capture registration, and its Audiosrv restart rule
  looks only at capture endpoints and active recording sessions, never at the render fail-closed
  rule unless the shared DLL was replaced while a render registration is present (then it also
  records the render restart pending and checks active render sessions). Render-only removal
  keeps the capture registration, its journal entries and capture COM;
  the pending-removal finalizer and task C preserve the microphone side in that case. The Audio
  output tab removes only the render effect; the Audio input tab removes only the capture effect.
- **Status, watch, command line and self-test.** `--status --json` adds `audio_input` (chosen,
  effective, intended, path, state, unavailable, entries, capture_registered, capture_pending)
  and the text status adds an `audio_input:` line; `--watch` emits `audio_input` (JSON and plain).
  `--audio-input-mode=auto|apo|cable` (alias `--audio_input_mode`) sets and saves the choice and
  prints a deterministic note for `apo` pointing to Settings > Experimental > Audio input.
  `--self-test` adds an `audio_input` check. `--audio-mode` and `--audio-mode=apo` notes now name
  Settings > Experimental > Audio output.
- **Microphone notice and microphone pane (Windows).** A grey microphone or a no-cable notice now
  names both paths where the capture APO can run (virtual cable or CrossFX microphone (APO)) and
  opens Settings > Experimental > Audio input (in the main window via a notice link); where the
  APO is not supported it keeps the VB-CABLE wording and link. Settings > Microphone shows the
  capture layout whenever the input path is the capture APO or its set-up target, independent of
  the output mode, with honest reasons for `input_off`, `pc_sound_in_mic`, `no_microphone`,
  `no_cable`, `needs_second_cable`, `cable_in_use` and the capture states.
- **Honest driver installation (Windows).** Driver-bearing x64 setup program and `.msi` install
  the FxSound driver package files in `drivers\fxvad\x64` on every non-ARM64 machine even when the
  driver itself is not chosen, so **Install driver** in Settings can install it later; on ARM64
  the files are not installed. In the `.msi` the package components belong to the main CrossFX
  feature and the `FxvadDriver` feature remains the choice whether to install the driver. The
  Audio output panel shows **Install driver** by default when no mode runs and local installation
  is possible, without hovering entry 3. Entry 3 has a new honest reason
  `other_driver_present` when another program's FxSound driver is present, with a neutral remedy,
  and it is never offered as installable. **Remove driver** is shown only when CrossFX's own
  devnode exists and not while the original FxSound is installed or running; a reliable
  `FxSound.exe` process check blocks install and remove and hides the action while the original
  runs. The licence-files text, notices and README describe the package placed even when the
  driver is not chosen.

### Changed
- **Leaving the output APO no longer disengages the capture effect.** The capture path, capture
  writer, input rules, device pick, detach/attach and original-FxSound check are independent of
  `apo_effective`/`apo_chosen`; output mode changes and cable plans resolve the input path again
  after the output rules run. Choosing the cable output with the only cable makes an `auto` or
  explicit-cable input report `needs_second_cable` and never turns to the APO; a free second cable
  or a freed cable restores it.
- **Original FxSound checking while the capture APO runs.** `check_original` is armed on the
  frequent beat whenever the input uses the capture rules, including a non-APO output with an
  explicit APO input, and warns with the APO wording; starting the original disengages the capture
  blob and quitting re-engages it.
- **Capture registration in status.** `audio_input` reports `capture_registered` and
  `capture_pending`; the Audio input tab's Remove APO appears for a capture registration even
  when the render effect is not registered.
- **Capture-only setup and removal notices.** New confirmation texts for setting up, restoring
  and removing CrossFX's microphone effect, translated in all 29 languages, and new translated
  labels and details for the Audio input tab, its reasons and the no-cable notice.
- **Installer texts and docs.** `packaging/windows/README.txt` (English and Russian), README,
  ARCHITECTURE, ROADMAP, man page and metainfo describe the two audio tabs, the independent input
  choice, the helper flags, `audio_input` status/watch and the package files installed with the
  driver-bearing installers.

### Fixed
- **Input status and capture due races.** `mic_apo_due` is `None` until both the input resolution
  and capture snapshot exist, stays `None` during the start-up `input_off` before the input lane
  has its device (so a stored registration is not removed on every start), stays `""` when
  microphone processing is off or an explicit cable cannot run, keeps the selected microphone
  GUID through a successful input set-up until both the new input resolution and capture snapshot
  confirm it (a stale resolution from before the new choice cannot drop the hold), and clears
  when the input switches to a cable or becomes ineligible. `input_enabled = false` clears stale
  unavailability and setup targets; unknown `audio_input_mode` values are preserved verbatim in
  the resolution.
- **Capture-only helper with a shared DLL update.** If a capture-only set-up replaces the shared
  APO DLL while the render effect is registered, the helper records the render restart pending and
  its safe restart gate checks active render sessions too (an older render pending is preserved);
  the restarted audio service makes the new DLL live for both effects. A failed capture sync keeps
  an active capture pending marker instead of clearing it. On an upgrade, an older `.old` DLL that
  an audiodg still holds mapped is moved aside to `.old.prev` so the replacement can proceed; the
  restart cleanup and uninstallers remove both backup names. While an APO helper runs or its
  completion awaits the new resolution, a transient loss of the microphone during the Audiosrv
  restart no longer clears `mic_apo_due` or wakes task C to remove the capture registration the
  helper just made.
- **Input reasons and UI states.** Input reasons use their own stable codes and labels
  (`input_off`, `no_microphone`, `no_cable`, `needs_second_cable`, `cable_in_use`,
  `pc_sound_in_mic`, ...); an explicit choice that is unavailable does not raise N7 when no
  fallback entry runs; unavailable APO rows are focusable and show their reason while pending
  restart/reload rows remain selectable with their repair action; the Audio input tab's
  remembered row resets when switching tabs. A busy second cable reports `cable_in_use` instead of
  asking for a second cable, pending/not-loaded entry hints follow the resolved path, input
  details show the cable explanation once and no playback spatial-sound section, and driver
  details say when the original FxSound blocks installation. The `--audio-input-mode=apo` note no
  longer promises a fallback, the grey-microphone notice prefers Audio input wherever the capture
  APO is selectable, and `--self-test audio_input` reads the capture probe and the real cable
  count instead of the render facts.
- **Driver package and removal checks.** The ARM64 exclusion and CRLF/catalog checks cover the
  always-installed package files; the driver helper's reliable process check is covered by tests
  for install, remove and the original's start/stop. The `.msi`'s `FxvadDriver` feature carries a
  registry-only marker component (`FxvadDriverFeature` = 1) so Windows Installer publishes its
  installed state: an empty feature read back as `Null` in a maintenance run, which skipped
  `FxvadInstall`; the marker is removed with the feature and uninstall and is never read by
  CrossFX.

## [1.2.0] - 2026-12-22

CrossFX 1.2.0 adds the **APO mode** on Windows 11: CrossFX's own audio effect now runs inside
Windows' audio engine on the chosen speakers or headphones, with no virtual device and no cable
needed for the sound output, and without a virtual cable an eligible microphone is processed in
Windows by CrossFX's own capture effect as well. Windows also gets **Preset by application** (one
output preset at a time follows the application in charge, design S), **your PC's sound along
with the microphone**, and **Install driver** and **Remove driver** actions. Everywhere it adds
speaker-delay and microphone measurement calibration, **Appearance** (nine themes, six visualizer
styles and festive effects) and five **reverb types** with seven sliders for Slowed + Reverb. It
reads the settings and files of 1.0 and every 1.1 as they are; the new APO state lives in separate
keys and values, and a 1.1 file with `audio_mode = "apo"` comes back when the APO can run again.

### Added
- **Speaker delay (Settings > Audio > Calibrate… > Speaker delay…).** Every speaker position
  (including LFE) can be delayed by 0.00–20.00 ms, typed in; the distance in centimetres and the
  added latency after normalisation (max minus min) are shown. The farthest speaker needs no delay;
  nearer speakers are delayed to meet it. Text input is range-checked and keeps the last valid
  value instead of clamping; the field has a translated "Delay, ms" label and accessible
  per-position name in all 29 languages. Settings stay in milliseconds; the lane quantises to
  frames at its rate and reports `added_latency_ms`. Presets and preset files are unchanged.
- **Microphone measurement (separate speakers only).** With a microphone, CrossFX measures the
  relative level (300–3,000 Hz) and arrival delay of every non-LFE speaker position from two quiet
  timing bursts (up to three positions per burst, one fixed reference channel in every group so
  5.1/7.1 results share a timeline), and room bass booms from five microphone places around the
  seat: up to six cuts in 30–300 Hz, 30–300 Hz grid ending above 300 Hz, cuts only (no boosts),
  -12 to 0 dB, Q up to 8, applied to every channel; dips are ignored. Any of the five places can be
  repeated from the result screen; a place whose marker level conflicts is refused alone for a
  repeat. Both measurement signals use the channel-check caps and steps (-32 to 0 dB speakers,
  -46 to -28 dB headphones by answer; measurement is refused for headphones), -14 dBFS RMS sweeps
  (peaks under -3 dBFS), equal channel gains independent of Balance and per-channel volume ratios,
  and the coherent bass sweep is scaled by the number of active bass channels. The table shows each
  position's SNR; "Louder" is offered only when the measurement is too noisy or SNR is below
  30 dB, and not when the lane volume limits that generation. Refusals are honest and shown with
  their reason (mute, busy output, Bluetooth, virtual/echo-cancel node, built-in mic for built-in
  speakers answer, active device effects, APO/original-sound mode, Windows non-RAW endpoint,
  clipping/noise/drift/missing marker/two arrivals/gain moved/repeat mismatch); on Windows a
  microphone without RAW support is refused rather than measured processed. Saved parts merge into
  the device's calibration beside the channel check and headphone profile.
- **Calibration status and diagnostics.** `--status --json` reports normalised delays, room cut
  count, `timing_active`/`room_active`, `added_latency_ms` and a new
  `output.calibration.measurement: { available, reason }` from the same pure availability policy
  the wizard uses; the text status adds a `measurement:` line. Preview status no longer reports
  unsaved profile/timing/room parts as active with empty data. `--self-test` validates delay ranges
  and room cut stability/no-boost at 44.1, 48, 96 and 192 kHz.
- **APO mode on Windows 11 (render output effect).** The four entries of Settings > Experimental >
  Audio mode keep their order, and **APO** is now a working entry on Windows 11 x64: CrossFX's own
  render effect (APO) is loaded by Windows into its audio engine for the speakers or headphones you
  use. The output needs neither FxSound's driver nor a cable, your default device stays yours, and
  Windows' volume slider is the device's own. By default CrossFX still prefers the FxSound driver,
  then the APO, then a virtual cable; on Windows 10, ARM64 and the portable `.zip` the APO entry
  shows why it cannot run. The effect is unsigned; where Smart App Control is on, the APO mode is
  unavailable and CrossFX uses the driver or a cable. The entry's Details dialog explains the
  effect, its limits, and the two microphone paths (in Windows on an eligible microphone without a
  cable, or through a virtual cable). The effect processes 16-192 kHz and 2-8 channels;
  exclusive-mode streams, calls on devices with a separate communications mode where Windows
  bypasses the effect, RAW streams, unknown modes and unsupported formats play unprocessed. It has
  no application presets; speaker calibration, the channel check, speaker delays, room cuts,
  microphone measurement and the soft stop are not applied in APO render mode in this version.
- **The microphone effect in Windows (capture APO, "CrossFX microphone").** In APO mode on Windows
  11 x64 without a virtual cable, CrossFX's own capture effect processes the one selected eligible
  hardware microphone through the voice chain and WebRTC echo cancellation on the reference Windows
  chooses (read-only "Chosen by Windows: %s" in Settings > Microphone, with hover text chosen by
  the reference role; unknown reads as the default output). Eligible means a hardware microphone
  without vendor effect lists in any of its capture CLSID lists, with no active Windows effect
  pack other than the default Voice Clarity pack, audio enhancements on, and a 1-2 channel format
  in 16-192 kHz; the feature needs Windows 11 x64, an installed setup or `.msi` edition (not the
  portable `.zip`), ARM64 excluded and Smart App Control off. A virtual cable installed wins: the
  microphone then keeps its ordinary lane. The effect is registered only by the set-up/repair
  helper (path E, one confirmation and UAC, with the render effect), never by an installer and
  never by background tasks; only one microphone is registered at a time. Windows' Voice Clarity
  is likely off on that microphone while the effect is set up there and comes back when it is
  removed; apps that open the microphone in RAW mode (such as browsers) get it unprocessed where
  the microphone supports RAW (the RAW hint itself carries no Voice Clarity note; the selector's
  Details does). Exclusive-mode streams bypass it; a wrong-format reference reports
  `reference_format` and runs the voice chain without the canceller; the effect's latency is
  taken per lock (held while engaged, 0 when disengaged). There is no live microphone meter in
  this path. When the microphone is no longer due (another microphone selected, a cable
  installed, microphone processing off, leaving APO mode), the hidden SYSTEM task "CrossFX Engine
  Repair" removes the capture registration within about a minute, restoring Voice Clarity;
  **Remove APO...**, **Restore** and uninstalling CrossFX remove it as well. A write-ahead pending
  flag keyed to the Audio service instance and boot marks a registration that waits for the audio
  service restart, suppresses path U while pending, and offers "Start now..." / Restore; path E
  makes one combined audio-restart decision for render and capture changes. A clean-exit lease and
  guard still disengage the capture blob. The capture release-gate rows M1, M4, M7, M8 and M9
  in `packaging/windows/apo/release-gate.toml` passed the product capture-object live checks on
  the owner's PC on 2026-12-21; a release build refuses `mic_apo != none` until they pass, and
  the historical E1b-AEC spike is not a substitute.
- **Microphone settings and calibration in the capture path.** Settings > Microphone in the
  capture path shows "Processed in Windows by CrossFX's effect" (or "Processed in Windows for
  call apps" in the communications-only build), remaining honest reasons (maker effects,
  enhancements off, effect pack, format, not set up/registered/loaded, restart pending), the
  read-only echo reference and its hover, the RAW hint where RAW is supported (the Voice Clarity
  note is in the selector's Details), and **Set up...** / **Restore** / **Start now...** for the
  microphone's due state. The no-cable notice prefers APO mode where the capture effect is
  supported for the host and microphone, and keeps the VB-CABLE wording and link otherwise. The
  calibration wizard runs a temporary capture-only measurement stream for the calibration in
  this path (RAW where supported; otherwise it disengages the effect and waits for a fresh
  unprocessed lock acknowledge, up to two seconds, reporting "Another program is using the
  microphone..." or that CrossFX could not confirm the microphone's sound is unprocessed),
  re-engaging once when measuring ends or fails. PC-sound-in-mic mixing is unavailable in the
  capture path with reason `pc_sound_in_mic` (it needs the cable/lane path). The capture path's
  microphone and echo-reference names are not exposed outside `path = "apo"`.
- **APO controls in Settings > Experimental > Audio mode.** Entry 1 shows its state (not set up,
  waiting for a restart, Windows did not load the effect, why the device cannot run it). **Set
  up...** registers the render effect and, when the capture path is due, the capture effect on
  the selected microphone after confirmation, asking for administrator rights; Windows may
  restart its audio service once for both and sound stops briefly. **Restore** and **Start now...**
  repair a registration Windows did not load or finish (including a registration waiting for the
  audio service restart, shown as a pending restart), and are disabled while the original FxSound
  runs. **Remove APO...** disengages CrossFX's effects and removes their registrations after
  confirmation (sound may stop briefly, some applications may need restarting; if Windows Audio is
  busy the removal finishes after Windows restarts). Uninstalling CrossFX removes the effects as
  well.
- **The APO's registration is written only where it is needed:** by the x64 setup program and
  `.msi` after the driver step when no FxSound driver works and the saved mode allows it (or the
  saved choice is APO), by **Set up...**, or when restoring a registration; the helper refuses
  arguments that name a path, DLL or class, and never changes another program's registration.
- **Status, watch and self-test for the APO:** `--status --json` carries the full `apo` object
  (registration state and reason, default-on, pending removal, the effect's heartbeat and whether
  it is fresh) and, additively under schema 1, `apo.microphone` (`path`, `endpoint`, `state`,
  `reference`, `echo`, `cap_held`, `reference_packets`, `raw_supported`, the capture `CFXJ`
  heartbeat and `fresh`; `null` in a build without the capture effect, and `endpoint`/`state`/
  reference/echo/heartbeat `null` outside `path = "apo"`), the text status has `apo: <state>`,
  `--watch` has an `apo` event that ignores moving frame counters, capture frames/packets and
  lease renewals while emitting on capture path/state/echo/cap/reference/freshness changes,
  `--self-test` adds `apo_registration` covering the capture COM class, list and context too, and
  `--audio-mode=apo` saves the choice and says that set-up is done from Settings by confirmation
  (no elevation is raised from the command line).
- **The Windows x64 installers carry the APO helper and DLL** (`crossfx-apo-setup.exe`,
  `crossfx_apo.dll.new`); the portable `.zip`, ARM64 builds and Linux packages carry no APO files.
  The helper runs only from Program Files and both installers keep the APO files loadable if
  removal fails.
- **Assistant (MCP) for AI clients.** CrossFX can be controlled by an MCP-speaking AI assistant
  such as Claude Desktop, Cursor or VS Code through `crossfx --mcp`, a local stdio JSON-RPC 2.0
  server with no network port, listening socket or token; it talks to the running CrossFX over the
  existing protected local control channel (protocol v2) and opens no window, lock, settings or
  audio engine. It is off by default in Settings > Assistant (MCP), where the consent switch, the
  direct data warning about device and program names sent to the assistant service, the
  configuration snippet, a copy button and the limits note are in all 29 languages. The eleven
  tools (`get_status`, `list_presets`, `list_devices`, `list_apps`, `set_power`, `select_preset`,
  `select_output_device`, `set_master_gain`, `set_bass`, `set_effects`, `set_eq_band`) act on the
  speakers' (output) lane, preserve the window's edit direction and microphone hold, skip
  no-op writes and precheck presets and devices on the output lane's own equalizer ladder. The
  assistant may lower master gain, bass, effects and bands freely; raises are capped per call and
  at the level you set in CrossFX, and the ceiling is kept only in memory, so after a restart the
  saved level including assistant changes is the limit. Presets cannot be saved, deleted or
  renamed. The microphone's devices, settings and data are not exposed, while the power switch is
  global and `set_power` also turns microphone processing on or off. Duplicate playback-device
  labels are numbered, application names never fall back to binary or Flatpak identifiers, and
  control or invisible characters are cleaned from names and echoed fields. On Linux an
  application with its own routed preset keeps it and `list_apps` reports `routed_preset`. The
  control channel checks the user's private directory and owned socket on Linux and the user SID
  at medium integrity on Windows; the bridge is covered by network-free, isolation and
  end-to-end tests.
- **Preset by application on Windows (design S).** Settings > Applications now exists on Windows:
  one output preset works at a time and follows the application in charge, applying to everything
  CrossFX processes (W1). The pane opens with the heading **Preset by application** (W0), the two
  lines W1 and W2, and one output preset combo per application, with a filled dot for the
  application in force. While an application with a rule is alone it takes over when heard; while
  something else plays, only its window in front for 3 seconds and sounding lets it take over; an
  application is established after 5 seconds of hearing (counted in 200 ms slots), holds the
  preset through 30-second gaps, and gives way after 0.5 s, 10 s or 30 s by its state; an
  application released twice in 60 s for other sound is left out for 60 s. A waiting lane (sleep,
  a vanished device, reconnecting), a held control, an open preset dialog or menu and the tuning
  wait freeze automatic switches; power off and detaching the output lane end the rule and
  override at once. An automatic switch while sound plays glides for 1 second in 20 steps, going
  flat through the midpoint when the equalizer layout changes; an edit or pick ends it at the
  target. A hand pick while a rule is in force plays as an override until the application gives
  way, with notice W4, and picking the rule's own preset ends it; `save as new` plays as an
  override and records nothing. Rule edits and Forget act at once, bypassing the waits, and end
  an override. The user's own output preset and device preferences are never changed by a rule,
  an automatic switch or a pick. Programs sharing one executable are one application; input
  presets stay Linux-only (an input rule already in `apps.toml` is kept and never used); APO mode
  has no application presets.
- **Windows interface, command line and status for Preset by application.** The Pro and Lite
  preset box shows `Gaming · Battlefield 6` while a rule is in force (plain name for a hand pick),
  with tooltip W3; the tray's tooltip adds `preset · application`. The sound mode selector's
  caption is **Preset by application** (W0), its short value is **One at a time** (W7) and its
  Details long form is **The application's preset applies to all the sound** (W8); APO's Details
  now say application presets are not available in APO mode. `--app-preset APP=PRESET` and
  `--list-apps` work on Windows, and `--app-input-preset` is refused there with "presets for
  applications that record are not available on Windows". `--preset` while a rule is in force
  plays the pick as an override and says until when; `--undo_preset` and `--overwrite_preset` are
  refused for 3 seconds after an automatic switch with notice W6, and their reply always names the
  preset they acted on. `--status` keeps the top-level `preset` the plain preset name (with `*` for
  unsaved changes) and adds `output.app_rule` (`app`, `binary`, `preset`, `own_preset`), with the
  text line `app rule: Gaming, for Battlefield 6 (own preset: Music)`; `apps[].routed.output` on
  Windows is the rule's own preset while it is in force, even during a hand pick (stream routes
  stay `null`). `--watch` keeps its `preset` and `app_routed` events, the latter meaning the
  application's preset is in force. `--self-test` adds `session_meters`, whether the playback
  sessions' meters can be read. Names come from the executable's `FileDescription`; the
  provisional program name is replaced when the description arrives and never shadows a rule
  written for the description.

- **Themes, visualizer styles and festive effects (Settings > Appearance).** Nine colour themes
  ship: Default (the original dark/light pair), Nord, Gruvbox, Dracula, Tokyo Night, Rosé Pine,
  Kanagawa, Everforest and Christmas; the seven community schemes keep their names and are
  credited in README and `THIRD-PARTY-NOTICES.txt` (Nord by Sven Greb, MIT; Gruvbox by Pavel
  Pertsev, MIT; Dracula by Zeno Rocha and the Dracula Theme contributors, MIT; Tokyo Night by
  Folke Lemaitre, Apache-2.0; Rosé Pine by Rosé Pine, MIT; Kanagawa by Tommaso Laurenzi, MIT;
  Everforest by sainnhe, MIT). External presets are dark-only and hide the Light/Dark menu and
  tray items; the new settings (`theme_preset`, `visualizer_style`, `snow_animation`,
  `garland_animation`, `rainbow_wordmark`, `reduced_motion`) deserialize leniently per key, are
  omitted at their defaults, and `--status` reports the effective `theme` plus additive
  `theme_preset` under schema 1. Six visualizer styles ship for the Pro view's spectrum strip:
  Classic, Wave, Spectrum bars, Mirror pulse, LED matrix and Aurora. Festive snowfall, a
  fairy-light garland and a rainbow wordmark can be switched on or off; Christmas turns snowfall
  and garland on by default until changed, and snow and garland animate only while sound is
  active or fading out, requesting no redraws in silence. **Less motion** turns snow, garland and
  the rainbow wordmark off and uses the Classic visualizer. Presets and their sound are unchanged.
- **Five reverb types and seven sliders for Slowed + Reverb.** Room, Hall (default), Plate, Ambient
  and Cathedral ship with their own defaults, and seven controls: strength (10-100 %), decay /
  RT60 (0.2-6.0 s), pre-delay (0-200 ms), damping (1-16 kHz), low cut / high-pass (20-1000 Hz),
  high cut / low-pass (2-20 kHz, off at 19.5 kHz and above) and stereo width (0-2; 0 mono, 1
  natural, 2 wide), with **Reset reverb defaults**. `speed_reverb_config` is stored leniently in
  `settings.toml` (an unknown type falls back to Hall while keeping valid fields; a bad field
  falls back to that type's default alone). The default Hall with nothing changed keeps the
  calibrated 1.1 mapping and is bit-for-bit the 1.1 Hall; switching type or changing a slider
  glides without a click, and every type's tail is gone within 0.4 s after turning the reverb or
  mode off (including the former Hall's long tail). The browser script moves to revision 7 with
  the type and slider fields, cost-based impulse rebuild throttling and the 0.4 s tail. The APO
  blob gains a v1.1 custom reverb payload while keeping v1.0 readers compatible: the default Hall
  and Off stay on the v1.0 blob, and a custom type applies only with a fresh processing heartbeat
  and applied minor 1, otherwise `speed_mode.reverb` reports `unavailable` with reason
  `apo_cannot_apply_reverb` and the page's own reverb plays meanwhile. Presets and their sound
  are unchanged.
- **Your PC's sound along with the microphone (Windows).** Settings > Microphone has an opt-in
  switch, off by default, that adds what other programs play through CrossFX's output device (or
  the default playback device) to the processed microphone after the whole voice chain, so that
  the other side of a call hears a game or a video as well as the voice. With no positively
  identified recording program nothing is mixed; while one records, per-process WASAPI loopback
  (Windows 11, or Windows 10 build 20348 and newer) includes only non-excluded process trees: the
  recording program, its windows, child processes, every process of the same executable and
  CrossFX's own streams are left out, and Windows system sounds are not added. A loopback-only
  recorder stays a documented boundary. Multiple streams are mixed frame-aligned on a 48 kHz QPC
  timeline, added at -6 dB with a 30 ms ramp, a 0.48 s ring and a damped PI drift controller; a
  soft limiter acts only on the PC component, so voice samples are never altered. It fails closed
  on older Windows or when recording programs, processes, render endpoints or capture are
  unreadable, saying why. `--status --json` adds `pc_sound_in_mic: { on, running, detail }` under
  schema 1 (`detail` one of `""`, `microphone_off`, `starting`, `idle`, `no_output`, `old_windows`,
  `capture_unknown`, `process_unknown`, `render_unknown`, `unavailable`), the text status has a
  `pc_sound_in_mic:` line while on or blocked, and `--watch` emits a `pc_sound_in_mic` event. In
  the capture APO path the feature is unavailable with reason `pc_sound_in_mic`; the cable/lane
  path carries the mixing.
- **Install driver and Remove driver in Settings > Experimental > Audio mode.** Entry 3 offers
  **Install driver** (when the installed setup or `.msi` carries the helper and package, on x64,
  with no original FxSound, other FxSound driver, CrossFX device or restart pending) and **Remove
  driver** (while CrossFX's own device is present). Each asks for confirmation, makes one
  administrator prompt, disables the buttons while busy, and reports every outcome and helper exit
  code in clear notices. Removal first runs a read-only unelevated dry run: if another program has
  installed a driver on CrossFX's device it asks a second question with No as the default, leaves
  the driver untouched while the original FxSound is installed or running, in another user's
  session or when CrossFX cannot hand the playback default back first, and may ask for a Windows
  restart. The helper's `FxvadDeclined` marker (DWORD under `HKLM\SOFTWARE\CrossFX`) records a
  removal or a decline in the installer; `setup.exe` and `.msi` updates honor it (an upgrade does
  not restore the driver unless explicitly chosen again) and uninstall clears it. When another
  program's FxSound driver was seen and is gone, no FxSound driver is installed and the user has
  not declined or removed it, CrossFX offers once to install the bundled driver with an **Install
  driver** button, in the window or as a desktop notification at a hidden start, never a startup
  window; the manual buttons remain available.

### Changed
- **Calibration limits in 1.2.0.** Speaker delays and microphone measurement are applied in the
  virtual-device sound modes (driver and cable), not in APO render mode, and are off while "Like
  the original FxSound LLC" includes the sound; headphones get neither speaker delays nor
  microphone measurement. Measurement requires RAW capture on Windows and separate speakers; room correction
  applies the same cuts to all channels including LFE, does not boost dips and does not measure a
  subwoofer's arrival delay (manual LFE delay remains available). No full-range microphone
  correction without a calibrated microphone file in 1.2.0. During a measurement the music fades
  through the calibrated stages while the raw measurement signal is added after the room stage, so
  saved calibration never feeds back into a new measurement. In APO render mode the measurement
  availability policy refuses with `sound_mode_unsupported`; the ordinary microphone calibration
  wizard for the voice chain still works in the capture APO path through its temporary
  capture-only stream.
- **Settings > Experimental > Audio mode entry 1 is no longer "in development"** and no longer
  says "CrossFX 1.2"; its texts and the new confirmation and status texts are in all 29 languages.
  The sound-mode selector's default precedence (driver, APO, cable) and the saved `audio_mode`
  key are unchanged; unavailable choices still fall back with the reason and come back when the
  entry can run. The selector's application-presets line is now **Preset by application** (W0)
  with **One at a time** (W7) and **The application's preset applies to all the sound** (W8) on
  the virtual-device modes; APO's Details say application presets are not available in APO mode.
- **Preset by application texts are in all 29 languages** (W0–W8 and the APO Details sentence),
  and the Windows Applications pane shows the heading and W1/W2 instead of Linux's empty-list
  line. The initial chooser timings (3 s in front, 5 s to establish, 0.5/10/30 s releases) are
  not yet tuned by live checks on a real PC; those checks (design §11) are still pending.
- **`--status --json` stays schema 1:** the `apo` object now carries the shipping build's fields
  (`registered`, `removed_by_user`, `state`, `render_slot`, `default_on`, `registered_by`,
  `pending_removal`, `heartbeat`, `fresh`) instead of `{ "shipped": false }` in a build that ships
  the APO; a build without it keeps `{ "shipped": false }`. The document also gains `theme_preset`,
  `pc_sound_in_mic`, `apo.microphone`, `output.calibration.measurement` and `output.app_rule` as
  additive keys under schema 1.
- **The APO remembers the console user's chosen mode** in `HKCU\Software\CrossFX\Mode` as a paper
  record for the installer's check, together with `mic_apo_due` (the bare braced GUID of the
  selected microphone the capture effect is due on, or the empty string when not due; absent or
  unreadable keeps registrations unchanged); the original FxSound is never asked to change and its
  files, settings and autostart are left alone.
- **Capture-path limitations and release gate.** The capture effect is unsigned like the render
  effect and unavailable under Smart App Control, on Windows 10, on ARM64 and in the portable
  `.zip`; a microphone in exclusive mode, RAW streams where supported and a microphone with its
  maker's own effects are not processed by it, and there are no application presets. Its release
  gate rows M1, M4, M7, M8 and M9 in `packaging/windows/apo/release-gate.toml` passed the product
  capture-object live checks on the owner's PC on 2026-12-21; a release build refuses
  `mic_apo != none` until they pass. The render gate's record keeps schema 1 with the capture
  constants (`mic_apo`, `ref_role`, `browser_raw`) and rows added as required fields of the same
  1.2.0 record.
### Fixed
- **Windows same-session process checks no longer open other processes.** The stand-aside and
  coexistence checks use `WTSEnumerateProcessesW` to read every running process's executable name
  and session ID without opening it, so an ordinary user's own processes are told from another
  user's of the same name without elevation; a process whose session cannot be read counts as
  running, every process counts when this process's own session cannot be read, and an unreadable
  list ends nothing. The matching texts were updated.
- **`--uninstalling` names what it left behind.** The uninstaller repair's last log line names
  each still-claimed default and each levelled device still recorded as raised, by endpoint ID
  and with its standing and heard levels, instead of a generic "something is still held … the
  lines above say which"; a disconnected device skipped that way is now named.
- **Small hygiene and documentation fixes.** The `ms_ago` test helper tolerates a fresh uptime
  (tests that need an older boot skip themselves instead of failing), a shadowed `frames` variable
  in `take_block` was renamed to `block_frames`, and the Windows README, man page and ARCHITECTURE
  paragraphs were reflowed; they now note that a lane moved off the FxSound device (to the cable or
  another device) stands aside for nobody and asks again only once it processes on an FxSound
  device.

## [1.1.5] — 2026-12-20

CrossFX 1.1.5 is a release of fixes. It brings what a review of the whole code found, and two
changes on Windows: CrossFX no longer steps aside by itself for another program that processes the
sound of the FxSound device, but asks you, and uninstalling CrossFX lowers a device that "Level"
raised and a crashed run left up. It reads the settings and files of 1.0 and every 1.1 as they
are, and what it writes stays readable by 1.1.4.

### Changed
- **CrossFX no longer steps aside by itself for another program that processes the FxSound
  device's sound.** When a program such as another sound enhancer plays both to the FxSound device
  and to your real device, CrossFX asks whether to step aside for it: at once for a program you let
  process the sound before, otherwise after ten seconds, and while CrossFX is in the tray as a
  Windows notification too, which opens the window. Once you say so, it stays aside for as long as
  that program runs, so the program's pauses no longer have both play at once when the sound
  resumes. CrossFX processes the sound again, and says so, when the program closes, or when other
  programs play sound you can hear and that program has put out nothing for four seconds; "Process
  in CrossFX again" ends the step-aside at any time, and the program is not asked about again until
  it is started anew. The notices are in every language.
- **Uninstalling CrossFX now lowers a device you levelled with "Level" that a run left raised**
  (after a power cut, say) to the volume you heard it at, and gives back the default devices
  CrossFX held, before it removes anything, as CrossFX's next start would have. A device whose
  volume you have changed since is left as it is, and so is one that is not connected then (a
  monitor that is switched off, a USB DAC or a dock that is unplugged): connect it before you
  uninstall. The setup program's uninstaller reads the files of the account whose rights allowed
  the uninstall, the .msi those of the account that started it. Uninstalling keeps the record of
  the devices you levelled (`fxsound-level.toml`), so that a device left raised is still lowered
  after a reinstall.
- **The hover text of "Level"** (Settings > Audio and the quiet-output notice) now says that
  CrossFX lowers the device within about a twentieth of a second when another program plays
  straight to it, instead of promising louder programs. It is reworded in all 29 languages.
- **The speed-mode texts in the README and the manuals no longer say that games are left alone:**
  the browser script skips only the game portals itch.io, Poki and CrazyGames, and a game elsewhere
  that plays an ordinary audio or video element of ten seconds or longer is slowed like any player.

### Fixed
- **Starting CrossFX again right after quitting it, or while a status check is running, now waits
  for the old one to finish and starts,** instead of silently doing nothing.
- **Switching presets no longer loses unsaved changes that cannot be stored.** When the changes of a
  preset cannot be saved to its autosave, CrossFX now says "Could not save <preset>" and stays on
  that preset instead of switching; the same notice appears, once, when the autosave of the last
  minute fails.
- **A refused `--output` or `--input` on the command line now stops the rest of that line,** so
  gains, effects and presets after it no longer land on the other device's lane. `--next-input` or
  `--next-output` with no other device to move to still makes the options after it act on that
  lane.
- **A `--app-preset` choice that is taken back again while CrossFX is still starting leaves no rule
  behind,** also when the program is named in another case or by its path the second time.
- **A device, program or preset name that contains the characters `%s` no longer garbles the notice
  or settings row that names it.**
- **In Settings > Audio the selected device row now stays with its device** when a new device is
  added above it or a row above it is removed, so Shift+Up and Shift+Down move the device you
  clicked.
- **A preset that cannot be loaded no longer leaves the equalizer playing a band solo that the
  window has already ended.**
- **Escape now dismisses the questions about resetting presets and restarting WirePlumber without
  closing Settings.**
- **A seek in a browser right after another one no longer leaves a rare click in the sound.**
- **A web page that floods CrossFX's local server with requests can no longer make the browser
  script's polls fail with 503,** so the speed modes keep working while it does.
- **Saving, renaming or importing a preset under a name Windows reserves for devices (such as Aux,
  Con or Nul) now files it as Aux_, Con_ or Nul_** instead of failing on Windows 10. Presets already
  on disk keep their names.
- **With "Like the original FxSound LLC" set to "Interface and sound", switching Volume Leveling off
  no longer thumps the subwoofer** on 5.1 and 7.1 outputs.
- **Windows: a call no longer plays too loud on a levelled device that was already at 100 % when
  CrossFX came back to it** (Settings > Audio > Level).
- **Windows: if a device stops answering while CrossFX moves its sound, Windows' sound goes straight
  back to a real device** and CrossFX shows "The audio device is unavailable" instead of leaving
  every program silent.
- **Windows: CrossFX no longer restarts itself after you close it from Windows' "not responding"
  dialog or end it with `Stop-Process`,** and no longer comes back by itself when it crashes while
  you are closing it with Exit.
- **Windows: "Try again" in the notice that CrossFX stepped aside for a program did nothing** for a
  program you had let process the sound; that notice now offers "Process in CrossFX again", which
  takes the device back.
- **Windows: the .msi uninstall from one account no longer removes the FxSound Audio Enhancer driver
  device while another account that switched away still has CrossFX running.** The setup program
  already kept it.
- **Windows: a sandboxed program running as the same user can no longer tie up the control pipe**
  so that the keyboard shortcuts and the command line answer "too many callers".
- **The manual page now says that an uninstall keeps four of CrossFX's local files,** not three:
  `fxsound-level.toml` stays too.
- **Linux: a sound device or a Bluetooth card that appears and vanishes at once no longer makes
  CrossFX reconnect to PipeWire,** so CrossFX no longer drops its processing for a moment when
  another program adds and removes a device in quick succession.
- **Linux: a rare crash when the microphone or speakers were switched, or a pair of streams was
  rebuilt, while sound played is gone.**
- **Linux: a route that follows the speakers or microphone you pick in CrossFX no longer clicks on
  the old device.**
- **Linux: an application's sound no longer stays silent after CrossFX is switched on or off or the
  output changes while it plays.**
- **Linux: after PipeWire itself is restarted, CrossFX no longer moves a player back** that you put
  on a new device whose number was used before.
- **Linux: a preset or device name with an underscore is now shown as it is in the tray menu**
  instead of losing the underscore and underlining a letter.
- **Linux: "Launch on system startup" is unticked in Settings when GNOME's Startup Applications has
  switched the entry off.**
- **Linux: `crossfx --self-test` now reports `runtime_dir` as failed, with the reason,** for a
  directory CrossFX cannot use.
- **Linux: with Slowed + Reverb on, a sound that comes back after a break of digital silence inside
  a track no longer cuts the Hall's reverb tail short:** the tail keeps ringing and only the new
  sound fades in, over the same 30 milliseconds.

## [1.1.4] — 2026-12-13

CrossFX 1.1.4 brings a calibration of speakers and headphones: Settings > Audio > Calibrate…
checks the channels with a quiet test sound and can apply a headphone profile from AutoEq. Nothing
else changes from 1.1.3. It reads the settings and files of 1.0, 1.1.0, 1.1.1, 1.1.2 and 1.1.3 as
they are, and what it writes stays readable by 1.1.2 and 1.1.3: the calibration is written only
when something is saved.

### Added
- **Settings > Audio > Calibrate… checks the channels of your speakers or headphones.** A short,
  quiet test sound plays on one channel at a time, and you say where you heard it: left and right
  swapped are put back, a channel that is quieter is evened out with the others, and the two front
  speakers are balanced so that a sound from both comes from the middle. For separate speakers a
  short listening test finds one that is connected the wrong way round, and CrossFX corrects it
  only when you press the button. The sound starts below the level of ordinary music, louder only
  when you ask for it, and quieter still in headphones until you say you are listening to speakers;
  it ends by itself after a second and a half, and no device's volume is changed. What you save is
  kept per device (on Linux per port) and played in front of the sound card, after the volume; with
  nothing saved the sound is bit for bit as before. It is kept in `settings.toml` as
  `output_calibrations`, written only when something is saved, so that 1.1.2 and 1.1.3 still read
  the file and keep the list. On Windows the button is at the right of the "Level" row, on Linux at
  the right of the pane's title. The window is in every language CrossFX speaks.
- **A headphone profile evens out how your headphones sound.** Calibrate… > Headphone profile… opens
  autoeq.app in your browser, where you find your model and download its "EqualizerAPO
  ParametricEq" file; choose it in CrossFX, drop it on the window or paste its text. CrossFX ships
  and downloads no profile. A file is read whole or refused whole, with the line it cannot use. The
  profile plays in front of the presets and makes the sound a few dB quieter, so that loud passages
  stay clean; "Hold to compare" plays the sound without it at the same loudness, and switched off
  or removed it gets louder at most 3 dB a second.

## [1.1.3] — 2026-12-13

CrossFX 1.1.3 is a release of fixes and small improvements. A sound that a program cuts off in the
middle of a wave no longer clicks, the equalizer's curve goes through its points, the language is
picked from a list, the visualizer moves evenly, and a click where the mouse already stood counts
after Alt+Tab. On Windows, a call no longer comes out louder on speakers that "Level" raised,
Settings > Audio always shows the row about their volume, and no microphone can be picked while no
virtual cable is installed. The microphone calibration judges rumble, clipping, noisy rooms and
sound played meanwhile better. It reads the settings and files of 1.0, 1.1.0, 1.1.1 and 1.1.2 as
they are, and what it writes stays readable by 1.1.2: every new key is written only when it is set.

### Added
- **A sound that a program cuts off in the middle of a wave no longer clicks.** A browser that is
  paused, sought or reloaded ends its sound at once, wherever the wave happens to be, and the step
  that leaves is heard as a click, which a boost makes louder. In front of the boost and the chain,
  CrossFX now carries the sound on for the first 8 milliseconds of the silence that follows, along
  the wave it was drawing, under a falling half cosine, and takes the step out of the start of the
  next sound, which it lets die away over up to 5 milliseconds. Where a sound swells or glides, so
  that its wave cannot be told in advance, it is let go sooner. A sound that comes back within those
  8 milliseconds is cross-faded over 4; a new one that comes from zero keeps its attack, but does not
  add up with what is carried on to more than the louder of the two (a hit that lands on a loud
  tone has its first wave held to that level). CrossFX takes a stop for a cut only after 60
  milliseconds of sound without a gap of more than six frames (at 48 kHz) and only if the last 2
  milliseconds were louder than -60 dBFS, so a sound that dies away by itself is left as it is,
  and an attack from zero stays bit for bit (but for its first sample where that is the last one
  of a packet). In tests with steady sounds, what a cut puts above 4 kHz falls by 20 dB or more,
  or to what the sound itself has up there, through Volume Boost too, and the largest step between
  two samples is no more than 1.2 times the sound's own; swelling, gliding and clipped sounds come
  out no rougher than the cut or the sound. It adds no delay and has no setting. It acts in the
  output lane on Windows and Linux, and on Linux in the routes of single applications, while the
  power is on, and not where "Like the original FxSound LLC" is set to "Interface and sound",
  whose sound stays the original's. The microphone is left as it is. What it cannot find: a cut
  while another program plays at the same time, a source that dithers its silence, and a sound
  cut less than 60 milliseconds after it began. On Linux, a cut between two blocks louder than
  -40 dBFS was faded already; that fade stays, and the new stage starts afresh after it.

### Changed
- **The equalizer's curve goes through its points.** Since 0.4.0 it had been the response that
  plays, and because neighbouring bands add up it passed by the points, which looked like a fault.
  Now it goes through every one of them. Between them the filters still give it its shape, so the
  filter width changes the picture as before, and a band's tooltip says what is heard there together
  with its neighbours. The sound is the same.
- **Windows: Settings > Audio always has the row about the volume, and says why its button is
  grey.** Under the list of devices there is now always the row with the real device's state in up
  to three lines, and one button under it. "Level" works whenever more than 1 dB is left to raise
  the device by, at any volume (the notice "It is quieter than Windows shows" still comes below
  50 % only). Where there is nothing to do, the button is grey and the row says why: "Speakers is
  at its full volume.", "The volume of Speakers cannot be read.", the device is muted or at 0 %, it
  is a virtual device you picked as the output ("... is a virtual device: there is nothing to
  level."), or "The sound does not go through CrossFX now." (the power is off, no output runs, the
  original FxSound plays, or Windows' default stands on another device). A Bluetooth headset that
  sets its volume itself keeps "Open Windows settings", now with the sentence "... sets its volume
  itself." A device that CrossFX keeps shows "Stop", as before. What came of a click on "Level" or
  "Stop" stays in the row for 20 seconds at most and gives way as soon as the device stands
  otherwise. A device name of more than 40 characters is cut short with an ellipsis in that row. The
  list shows four whole rows of devices, three where the offer of VB-CABLE stands under it, and one
  that is scrolled comes to rest on a whole row. That offer, when no virtual cable is installed, is
  one row now: "Get VB-CABLE…", "No virtual cable installed", and the rest in its tooltip.
- **Windows: with no virtual cable installed, no microphone can be picked.** The microphone's lane
  plays to a virtual cable and nothing can come of it without one, and a microphone picked
  anyway used to fail later, with a message of its own. Now the microphones are grey in the Pro and
  the Lite view, in Settings > Microphone and in the tray, the list says Off, and a click on one
  does not pick it: CrossFX says "CrossFX needs a virtual cable to process the microphone, such as
  VB-CABLE." for 12 seconds, with the button "Get VB-CABLE…". The Windows tray menu cannot take a
  click on a grey row, so it has "Get VB-CABLE…" under the microphones, as the speed modes have
  their install row; in Settings > Microphone the whole list is out of use and the button stands
  beside the title of the page. `--input=DEVICE` and `--next-input` are refused, the whole line,
  with the same sentence and exit code 1, so that a `--preset` after them does not go to the
  speakers; `--input=off` still works. No keyboard shortcut picks a microphone. When a cable is
  installed, the greying ends by itself. A microphone saved earlier stays saved: `--status` still
  reports `input.enabled` for it, as it is the setting, and at the start the notice comes as before,
  with the new sentence. Linux has no such rule.
- **Settings > General: the language is picked from a list.** In place of the two arrows that went
  through the 31 entries one by one, the same box opens a drop-down with every language under its
  own name and "System language" first, at every level of "Like the original FxSound LLC". It opens
  with the current language in view and works without the mouse: Enter, Space, Up or Down opens it,
  the arrows, Page Up, Page Down, Home and End go through it, Enter or Space picks, and Esc closes
  the list and not Settings with it.
- **The microphone calibration measures the rumble before the voice chain.** The share of the sound
  between 42 and 133 Hz is taken from the microphone as the device delivers it, so the preset that
  is running no longer hides it from the next calibration. On Windows, CrossFX's echo canceller
  still takes part of the rumble first, and the calibration holds what is left to a lower limit,
  so a fan's hum is still found there.
- **The microphone calibration counts clipping before everything else.** Clipped samples are
  counted right after the device's block is decoded, in front of the echo canceller and the volume:
  those at full scale, and the flat tops of a wave that was cut off below it (five samples or more
  exactly equal at the top, from -12 dBFS up). A voice cut off behind a microphone volume under
  100 % now shows "Loud speech is distorted".
- **The microphone calibration says when sound played on the computer meanwhile.** If the
  computer's own sound was louder than -50 dBFS for 0.7 seconds during the silence or the speech,
  the result says "Sound was playing on the computer during the measurement. Pause it and measure
  again." It stops nothing; Apply and Retry stay. It does not count while the output is headphones
  or a headset, or the device is muted or at 0 %.
- **The microphone calibration sets the gate for the room as the gate hears it.** The lowest the
  gate may open is 4 dB over the room's noise after the noise suppression has taken what it takes
  (the room less 3, 5 or 8 dB at Mild, Medium or Strong). Only rooms less than 16 dB under your
  voice change; a quiet room such as a home office keeps what it had. When you have pinned a
  noise suppression level in Settings, the result shows "Noise suppression: Strong (set in
  Settings)", and the gate fits the weaker of that level and the proposed one.
- **The microphone calibration knows a headset and, on Windows, a laptop's own microphone by the
  device.** A device that is a headset gets the Headset preset and a microphone array on the sound
  card's own bus gets Laptop Mic, before the measurement says anything. A Bluetooth microphone on
  Windows gets the five seconds to wake that it already had on Linux, and "no signal" after them.
  On Linux only the headset is known by the device.
- **Settings > Microphone asks for a new calibration when the microphone has changed.** The
  calibration record now keeps whether the capture was RAW and the microphone's level in Windows
  (`capture_raw` and `device_level_db`, written only when known; 1.1.2 keeps them as keys it does
  not know). When the capture is the other way, or the level is more than 3 dB off, Settings shows
  "The microphone's signal has changed: calibrate again" in place of the last calibration's
  numbers. A calibration made before 1.1.0 stands for a capture with Windows' processing, so it
  asks for a new one as soon as the microphone is captured RAW; one made by 1.1.0 to 1.1.2, which
  has neither key, is left alone, and so is any while the capture is not yet known. CrossFX only
  reads the microphone's level, and never writes it.

### Fixed
- **Windows: Windows' slider no longer goes down by itself.** After "Level", "Stop" and a move to
  other speakers, the slider could fall on its own (from 100 % to 42 % in a check): a start begins
  on the device the ranking names and only then goes to the device the settings name, and CrossFX
  took the slider's lower position at the first for the choice you had made for all the devices that
  are not levelled. The level it kept now stays until you move the slider yourself on such a device;
  and a device that has been listened to for 3 seconds at the lower position keeps that as its own,
  so that a later "Stop" does not make it louder. The slider of a device that is not levelled goes
  up by itself in one case only: CrossFX had lowered it for the device before, and nobody has moved
  it since. Then the device gets back what it had, and no more; so speakers you pressed "Stop" for
  stay as loud after a restart or a while on the headset. `fxsound-level.toml` gains, in the entries
  of `sliders`, the keys `heard`, `heard_levels`, `stopped_before`, `stopped_before_levels`,
  `lowered_from` and `lowered_to`, written only when set; 1.1.2 reads past them.
- **Windows: "Stop" for a second device no longer takes the first one's 100 %.** With two levelled
  devices, the second "Stop" gave the slider back the place that the first had left; each device
  now gets back where the slider stood for it.
- **A sound that wakes a sleeping lane in the middle of a packet no longer starts halfway up a
  fade.** A lane that wakes from idle fades in over 30 milliseconds from the first frame of the
  packet; a sound that set in later in that packet started part-way up the fade, with a step of up
  to 8 times the sound's own (in a simulation of 2 seconds of silence). The fade now waits for the
  sound in that packet, with the power on and CrossFX's own sound.
- **The visualizer's steps came unevenly, and with twice the frames they needed.** The strip steps
  thirty times a second, but the window painted sixty frames a second and every second one was a
  step; a frame that found the engine's meters unchanged was followed by a wait of a thirtieth
  instead of a sixtieth, so twice a second a step came 50 to 60 ms after the one before, and in the
  comparison with FxSound 1 % of the pictures were 56 ms or more apart where 33 is meant. The steps
  now lie on a grid of their own that a late wake or a frame painted for something else does not
  move, and the window paints a frame when a step is due and not in between: thirty frames a
  second instead of sixty. On Windows the grid is the nearest whole number of the display's
  refreshes (2 at 60 Hz, 3 at 75 Hz, 5 at 144 Hz), each step a quarter into its own; on a second
  display whose rate is not the main one's, the plain thirtieth. With the strip at rest the window
  still asks for no frame.
- **Windows: after Alt+Tab a click where the mouse already stood did nothing.** With the mouse at
  rest, every click was lost until the mouse had moved: Windows sends the window a "mouse left"
  message when it is switched away, the toolkit under CrossFX forgets the pointer's place on it
  and drops a button it has no place for, and the move that Windows makes up on the return is
  taken for no change. CrossFX now sends the window a move by one pixel and back before such a
  press. A press made while another button is held, by touch or by pen, or the press that itself
  makes the window active (the first click on an inactive window) is left as it was.
- **A second microphone calibration could bring the rumble back.** The high-pass it proposed
  followed the rumble the running preset left, so a calibration made with the first one's preset
  found less to cut and undid it.
- **The calibration's gate cut word endings in noisy rooms.** It was set 4 dB over the room's noise
  as measured before the noise suppression, and the voice chain leaves the noise lower than that, so
  the gate stayed shut over the quiet ends of words.
- **Clipping behind a microphone volume under 100 % was not seen by the calibration.**
- **Windows: a Bluetooth microphone was measured before it was awake.** The calibration went on
  after 2.5 seconds with whatever the microphone had sent by then, which may be nothing. It now
  waits five seconds for a signal, as on Linux, and says "no signal" if none comes.
- **Windows: a call no longer stays louder on a device that "Level" has raised.** CrossFX leaves
  Windows' default for communications on your own device, so call programs play straight to it;
  once "Level" had put that device to its full volume, a call came out louder by all that had been
  levelled, for as long as it lasted. Now, while such a device is up, CrossFX looks twenty times a
  second whether another program plays straight to it, and Windows tells it when another program
  opens a stream there. Either way the device goes down to the volume you hear: as soon as the
  stream is opened, before it plays, or within about a twentieth of a second, while what you play
  through CrossFX stays as loud as it was. The device goes up again no sooner than 30 seconds later,
  and only in a silence in which nobody else plays to it. "Level" itself works as before. A call
  that plays through a stream it had opened before can still be heard at the device's full volume
  for about a twentieth of a second.

## [1.1.2] — 2026-12-08

CrossFX 1.1.2 is a release of fixes. On Windows a steady tone keeps its pitch, the beginning of a
sound is no longer lost on a device that has been asleep, and CrossFX tells you when the speakers it
plays to are much quieter than Windows' slider shows and offers to level the two. On both systems
the reverb of Slowed + Reverb now ends with the sound that fed it, instead of ringing on under the
next one. The microphone calibration now judges the room as it would stand under your voice and says
when the microphone itself is too quiet or too loud, and a grey speed button tells you where to
install the browser script. It reads the settings and files of 1.0, 1.1.0 and 1.1.1 as they are, and
what it writes stays readable by 1.1.1: every new key is written only when it is set.

### Added
- **Windows: "It is quieter than Windows shows", with the buttons "Level" and "Leave it".** Windows'
  slider moves the virtual device, and the real device's own volume applies on top of it: with the
  slider at 100 % and the speakers at 20 %, everything you hear is at 20 %, whatever Windows shows.
  When the real device is below 50 % (a muted device, or one at 0 %, has had its own notice since
  1.1.1), CrossFX says "It is quieter than Windows shows: Speakers is at 20 %." in the window, as a
  desktop notification, under the device list in Settings > Audio and in `--status` (a text line,
  and `real_output.quiet` in the JSON). It looks at every device the sound goes to: a device the
  sound has just moved to after a second, the one found at the start once a sound has lasted three
  seconds, and a device you turn down while CrossFX plays there at the first sound that starts a
  minute or more later. "Level" lowers the virtual device by what the real one gains, lets the sound
  made at the old volume play out and sets the real device to its full level, so that what you hear
  stays as loud as it is, after a short dip, and Windows' slider sets the whole volume from then on.
  CrossFX then keeps that device's volume in line with Windows' slider: before it closes, is
  updated, has its output switched off, moves to another device or makes way for the original
  FxSound, it sets the device to what you hear, and after a crash the guard process does; at the
  next start it takes over the volume the device has then, without a jump. While music already plays
  straight to the device, it stays at that volume and goes to its full level in the next pause; what
  you hear is the same. A device unplugged while it played is turned down when it is connected again
  and CrossFX runs. A device you pick in Windows as the default while CrossFX plays to it is turned
  down to what you hear, too. When the sound moves on to headphones you have not leveled, Windows'
  slider goes back down to where it stood for them, and never up. A device that cannot be set as low
  as what you hear is set to its lowest volume. While CrossFX plays to it, the device itself is at
  its full level, so a program that plays straight to it is louder. Settings > Audio says which
  device CrossFX keeps, with the button "Stop": the device gets the volume you hear, Windows' slider
  goes to 100 %, and the device is left alone. CrossFX writes the volume of no other real device,
  and never a mute. "Leave it" keeps a device as it is until its volume is 50 % or more. "Level"
  does nothing while another program plays straight to that device, and says so, nor while the
  original FxSound runs. A Bluetooth headset that sets its volume itself gets "Open Windows
  settings" in place of "Level": Windows does not know how loud such a headset really plays. A
  device you turn down while CrossFX plays there is told of in the window only, never as a desktop
  notification. The settings file gains `quiet_devices` (endpoint IDs, at most 64), written only
  when a device is left as it is, and `fxsound-level.toml` a table `levelled`, written only after
  "Level". Linux has no such notice: CrossFX there does not follow the real device's volume.

### Changed
- **Windows: a steady tone keeps a steady pitch.** In the comparison with FxSound a steady tone
  through CrossFX 1.1.1 showed two "smooth skips" in 180 seconds: for about two seconds the speed
  changed by up to 0.14 % (2.4 cents). No sound was lost. The loopback of FxSound LLC's driver
  stamps its packets with the moment the device will play them and now and then hands the second of
  two packets over early; CrossFX threw the stamps away and took the early packet for the one on
  time, so the fill its drift control watched jumped, and the pitch followed. The output lane now
  reads the stamps, takes a step of the fill for no drift, starts its control slowly and hurries
  only when the fill runs away. In replays of packet traces recorded on the same computer, the
  comparison's detector counts no change of speed. The microphone's lane and the echo canceller
  keep the control they had.
- **Windows: the output lane's resampler needs about a third of the processor time:** 480 stereo
  frames take about 17 microseconds instead of 58.
- **Calibrate microphone…: the room is judged as it would stand under your voice, and the microphone
  itself gets advice.** The wizard now asks you to pause any music or video first, and then, as
  before, to stay quiet, speak normally and speak loudly. It used to judge the noise floor as it was
  measured, so the same room could get another noise-suppression level, or Laptop Mic or not, at
  another input level of the microphone. It now judges the floor as it would stand with speech at a
  normal desk level (-28 dBFS), with the same limits: a room gets the same answer at every level,
  and a quiet room still gets Light noise suppression and Clean Voice. The de-esser's threshold
  moves with your voice instead of staying where the preset put it, the high-pass is never lower
  than the preset's own (Headset keeps its guard against plosives), the page shows the very number
  that Apply writes, and while noise suppression runs, the voice it detects holds the gate open, so
  that soft word endings are not cut. Every microphone is now timed from its first sound that is not
  digital silence, so a headset that is slow to wake, which Windows does not label as Bluetooth, no
  longer has its silent first seconds taken for the room. A known Bluetooth headset fails after five
  seconds of digital silence; any other microphone is measured after two and a half, since some have
  a gate that is silent until you speak. When the microphone itself is the trouble, the result says
  so in one sentence, whatever the preset: "The microphone is too quiet. Raise its level in the
  sound settings or speak closer to it, then measure again." when the preset's largest makeup would
  still leave your voice 6 dB or more under its target, and "Loud speech is distorted. Turn down the
  gain on the microphone or its level in the sound settings, then measure again." when the loud
  phase clipped (this one goes first: a microphone that clips is not to be turned up). A run that
  heard no speech at -38 dBFS or lower adds "If you did speak, raise the microphone's level in the
  sound settings and try again." On Windows the button "Open Windows settings" opens the
  microphone's page in the settings (the list of recording devices on Windows 10); CrossFX never
  changes a microphone's level. Apply saves the preset, and selects and remembers it only while
  CrossFX still uses the microphone that was measured (one plugged in again under another ID counts
  by its name). Settings > Microphone shows the numbers of the last calibration for the microphone
  it was made on. For another microphone it shows the name of the preset an earlier calibration made
  for it, or "Not calibrated yet".
- **A grey speed button says how to switch it on.** Until the browser script has connected, Slowed,
  Speed and Slowed + Reverb are grey. The tip of such a button, and the notice that a click on it
  raises, now give the way as well as the reason: "Menu (the three lines next to the CrossFX name) >
  Settings > Browser > Install the browser script…", each step called what the window calls it in
  your language. Where the script was seen before and no longer answers, its own sentence stays and
  the tip has the way under it. The tip is shown also with "Hide help tips for audio controls"
  ticked and in the "Like the original FxSound LLC" looks that draw the selector, since a grey
  button with no word on it is a dead end, and the notice stays up for 12 seconds instead of 4. The
  Lite view's menu has the row "Install the browser script…" first under "Speed mode", in sight
  without scrolling, and the notice that the keyboard shortcut raises on the desktop gives the way
  too.

### Fixed
- **Windows: the beginning of a sound after a long silence is no longer cut off.** A sound card that
  has been asleep takes nothing for a while after a stream starts (0.29 s on one laptop), then
  several periods at once, and CrossFX took the empty buffer for a late thread and jumped over the
  first 0.26 s of the sound. The output lane now gives the buffer all the ring holds until the
  device has settled, then works the delay off with cuts of 10 to 30 ms, each where the sound goes
  on as it does and never in place of a drum hit or a click, at most a sixth faster than real time.
  A source that stops or goes silent plays to its end first, and a sound that ended before the
  device started is kept for up to three seconds, so a notification on a slow headset plays late
  instead of not at all. The lane also no longer cuts up to 2 ms off the beginning of every sound. A
  device more than about 0.4 s late still loses what a long sound brings beyond the first 0.1 s.
- **Slowed + Reverb: the reverb ends with the sound that fed it.** After a pause or the end of a
  track it rang on for about 2.7 seconds at the default strength, and into the next track; CrossFX's
  own reverb, which plays where the tab cannot add one (Spotify, plain files), could stop in the
  middle on Windows and then play on under the next sound. Now a pause, the end of a track or a mute
  fades the reverb in the tab away in 0.4 s, a seek or a new source in 60 ms, and the next sound
  starts without the old reverb; CrossFX's own reverb fades away in 0.3 s after a stop and in 60 ms
  after a move, and a closed tab ends it within about two seconds. A quiet passage, a stall, a new
  strength or another mode ends nothing. The browser script is now revision 5: CrossFX offers to
  update it, as before; until you do, the reverb in the tab ends as it did, while CrossFX's own
  reverb ends with any revision.
- **The comparison with FxSound states the processor load from the processor's cycle counter.**
  Its figures had come from Windows' processor-time count, which moves in steps of about 16 ms and
  is too coarse for loads this small. CrossFX 1.1.1 needs less of the processor than FxSound in all
  four states (3.0 % against 4.4 % with the window closed and sound playing, 0.3 % against 4.1 %
  without sound), not about as much; the audio engine's 9.2 % beside CrossFX is what the same noise
  costs on the real and the virtual device together, and the page says so.

## [1.1.1] — 2026-12-08

CrossFX 1.1.1 is a release of fixes and comforts. It adds global keyboard shortcuts, an update check
that runs only if you allow it, a diagnostics file you can save for a bug report, a double-click
that resets a slider, a minimise button that minimises the window (only the close button hides it to
the tray) and a hint, on the speed modes, for when the browser script does not answer, and it gives
the sound back to a monitor, a dock or a headset that went to sleep and returned. On Windows it also
tells you when the speakers or headphones it plays to are muted or at 0 % and where to switch
spatial sound on. It is built with Rust 1.100.1 and the newest versions of its libraries. It reads
the settings and files of 1.0 and 1.1.0 as they are, and what it writes stays readable by 1.1.0:
every new key is written only when it is set.

### Added
- **Global keyboard shortcuts.** Settings > General > Keyboard shortcuts runs six commands: "Turn
  CrossFX On/Off", "Open/Close CrossFX", "Use Next Preset", "Use Previous Preset", "Change Playback
  Device" and "Use Next Speed Mode". None is set until you set one, so nothing changes for anyone
  who does not. On Windows, click a row (or press Enter in it) and press the keys: a letter or a
  digit with at least two of Ctrl, Alt, Shift and Win; F1 to F12, an arrow, Insert, Delete, Home,
  End, Page Up, Page Down or a numeric-pad key with at least one of Ctrl, Alt and Win; F13 to F24
  alone. Esc cancels, Backspace or Delete clears the row. A shortcut that Windows keeps for itself,
  that another row has or that another program holds is refused with the reason under the row, and
  the old one stays. CrossFX installs no keyboard hook. On Linux the desktop's GlobalShortcuts
  portal asks you for the keys when you press "Set up shortcuts…"; a desktop without the portal
  lists the commands to bind in its compositor, as before. The settings file gains a `[hotkeys]`
  table, written only when a shortcut is set. New for scripts: `--next-speed-mode`.
- **An update check, only if you allow it.** On Windows CrossFX asks once, when its window first
  appears, whether it may look for updates once a day; closing the question is a no. Settings > Help
  has the switch "Check for updates once a day", a "Check now" button and a line that says what the
  last check found. With your consent CrossFX asks api.github.com for its latest release, over
  HTTPS, at most once in 24 hours, and sends nothing about you or your computer: no version, no
  cookies, no credentials. Nothing is downloaded: a newer version is told once, in the window or as
  a notification, with the button "CrossFX releases…" that opens its page. On Linux the check is
  off, nothing asks, and your package manager keeps CrossFX up to date; turned on, it needs the
  `curl` program, which the packages now list as optional. The settings file gains `update_check`,
  and when CrossFX last asked is in `update-check.toml` in `%LOCALAPPDATA%\CrossFX` (or
  `~/.local/share/crossfx`), which both Windows uninstallers remove.
- **"Save diagnostics…" in Settings > Help** writes one text file for a bug report, where you
  choose: the versions, the kind of installation, `--status --json`, `--self-test`, every audio
  device with its state and roles, the last crash report and the end of the crash guard's log. Your
  home folder's path, account ids and anything that looks like a secret are taken out; your
  settings files are not in it, and nothing is sent anywhere. Look through it before you attach it
  to an issue: it names your audio devices and the programs that use them.
- **A double-click resets** an effect, a level slider, an equalizer band or a frequency wheel, as a
  right-click does; their tooltips say "Right-click or double-click to reset". The second press of
  the double-click moves nothing itself.
- **"Undo Preset Changes" in the preset list.** While the preset has unsaved changes, its closed
  list shows a button for it, left of the arrow, in Pro and Lite, whenever the menu offers the same.
- **Desktop notifications for what asks you to act while the window is hidden.** A settings file
  that another program held at the start, changes that could not be saved and, if they still hold
  after a minute, no audio mode, no virtual cable for the microphone or a lane that another program
  stopped now also come as a notification, once a run each; the two about files also show in the
  window the first time it is in sight. 1.1.0 raised them in the window alone, which a notice leaves
  after four seconds.
- **Windows: "No sound: … is muted in Windows" and "… is at 0% in Windows", with the button
  "Open Windows settings".** While CrossFX plays from FxSound LLC's driver or from a virtual cable
  to your speakers or headphones, the volume slider of Windows and the volume keys move the virtual
  device, so a real device that is muted or at 0 % stays silent whatever you do with them; the
  original FxSound could leave a device so. CrossFX now says so once its sound has gone to the
  device for about eight seconds and nothing could be heard. The notice stands in the window like
  the driver's, until the device can be heard or you close it, and its button opens the device's
  page in Windows settings (the Sound control panel before Windows 11 build 22000). Turn Windows'
  usual volume down first, then switch the mute off or raise the volume there a little at a time.
  With the window hidden a notification of Windows comes at once, if the device was already silent
  when the sound started; a mute you made while the sound played, and everything while "Hide
  notifications" is on, waits for the window. Each silence is told once: the settings file gains a
  `device_notices` list that remembers it, written only when it has an entry. CrossFX never changes
  a real device's volume or mute.
- **Windows: Settings > Audio > "Device effects…" says where to switch spatial sound on.** The
  window gives the rule with your devices' names ("Switch spatial sound on at … and leave it off
  at …": on the speakers you hear, off at the device CrossFX takes the sound from) and says what
  it costs: games and films in 5.1 or 7.1 then reach you as stereo. Under it, for the device you
  hear, whether spatial sound is on and in which format, which effects work there now (equaliser,
  volume levelling, bass boost, virtual surround) and whose effects are installed (Dolby, Realtek
  and so on); for the device CrossFX takes the sound from, its spatial sound; and the chosen
  microphone when Voice Clarity is on there. CrossFX reads all of this without administrator rights
  and without opening a sound stream, and changes none of it: Windows does not let a program. Where
  Windows says nothing, as before Windows 10 1809, nothing is claimed.
- **Two notices about effects that work twice, with the button "Device effects…".** One says that
  spatial sound is on at both devices of the output; the other that Voice Clarity already cleans the
  microphone CrossFX's noise reduction cleans too. Each is told once for a device, remembered in
  `device_notices`, and at most one of them in a run: with the window in front, once CrossFX has
  played for ten seconds and has read the effects again. The button opens the dialog, where "Keep"
  leaves things as they are, remembered too, and "Open Windows settings" goes to the device's page.
  The Details of the driver and cable modes say: "Switch spatial sound on at one device only."
- **`--status --json` and `--self-test` have them too.** `real_output` (`name`, `id`, `muted`,
  `percent`; `null` on Linux and while the sound does not play) and `device_effects` (`outputs`,
  `microphones` and `findings`) are new in the status document. The text status gives
  `real_output: … is muted in Windows` (or `is at 0 %`) while the device is silent and one
  `device_effects:` line per notice. `--self-test` has `output_levels` and `device_effects`, neither
  of which can fail: they say what Windows did not answer.

### Changed
- **Windows: `crossfx.exe` loads its libraries from Windows' System32 folder alone.** A library
  placed beside it, or in the folder it is started from, is no longer taken in place of Windows'
  own; the link flag `/DEPENDENTLOADFLAG:0x800` does it, and a test reads it from the built file.
- **A device that goes by itself gets its sound back when it returns,** however low it ranks in the
  priority list: a monitor that sleeps, a dock, a USB or Bluetooth headset switched off. It does
  not, if you picked another device meanwhile or one that ranks higher was connected. On Windows a
  lane on a monitor's audio (HDMI or DisplayPort, however it is connected) waits 2.5 seconds in
  silence for it before the sound moves to the speakers, and after the PC wakes every lane waits up
  to 5 seconds, once, for the device that went with the sleep. Picking a device, turning the power
  off, "Try again" and switching the lane off end a wait. `docs/1.1.0-windows-audio.md` has the
  rules.
- **At "Like the original FxSound LLC" = Interface and above, the effect sliders reset too,** as the
  original's do since its 1.2.17; until now a right-click there moved the slider instead.
- **The audio modes' descriptions say when the virtual cable the microphone needs is installed:**
  "A virtual cable is installed" in the two driver modes, "A second cable is installed" in the
  cable mode.
- **Settings and the other panes show CrossFX's mark before their titles,** and the window has its
  icon on X11 too.
- **Built with Rust 1.100.1 and the newest versions of the libraries:** egui and eframe 0.38,
  windows 0.101, tray-icon 0.28, zbus 6.6, jiff 1.1, getrandom 0.4 and about a hundred more. The
  new egui sets Chinese, Japanese and Korean text on a different baseline: it is drawn about two
  pixels higher than in 1.1.0, as level as the Latin letters beside it. A focused text field on
  Wayland no longer makes the window repaint all the time, and on Windows 10 before 1809 the tray
  menu no longer calls undocumented functions of the theme library, which could crash it.
- **The minimise button minimises the window; the close button hides it to the tray.** In 1.1.0 both
  did the latter. The window now stays in the taskbar and comes back from there, with Alt+Tab, from
  the tray, with a keyboard shortcut, with `crossfx --show` or by starting CrossFX again, and the
  tooltip of each button says what it does. The same holds on the Linux desktops that have a list of
  windows (KDE, GNOME, XFCE, Cinnamon, MATE, LXQt, LXDE, Budgie, Pantheon, Unity, Deepin, UKUI and
  COSMIC); on Hyprland, sway and other tiling compositors the button goes on hiding the window to
  the tray. A click on the tray icon brings a minimised window back instead of hiding it.
- **The speed modes are grey again when the browser script does not answer.** If a browser has been
  playing through CrossFX for about 15 seconds and no script has asked for the speed mode, a click
  on a mode says to reload the page with the player (F5), to restart the browser or to install the
  script again; with a mode already chosen CrossFX says so once, after about five seconds of sound,
  and on the desktop too unless its window is in front. The buttons are ordinary again as soon as a
  script answers. A browser in a call does not count. On sites the script leaves alone (web
  messengers, games, web players on Web Audio) the modes can turn grey too, until a page with
  another player is open. For this CrossFX looks at whether a browser plays sound, never at what it
  plays, and keeps nothing of it. `--status --json` gains `speed_mode.browser.script_silent`.
- **After installing the browser script CrossFX says what comes next:** the install page, the window
  and Settings > Browser say to confirm the installation in the script manager, to reload the tabs
  with players (F5) and, if the speed does not change, to close the browser completely and open it
  again.

### Fixed
- **Windows: "… may also be processing the sound of …" no longer comes for a program that plays for
  a moment.** CrossFX names a program only once it has played both to the FxSound device and to the
  real one for ten seconds, and the notice goes by itself when the program ends.
- **A notice no longer stays in another language than the window** after the language is changed in
  Settings.
- **Windows: the sound no longer jumps to the speakers when a monitor with the sound on it goes to
  sleep with the PC.** Windows removes the monitor's audio before it says the PC is sleeping, and
  CrossFX moved at once; the lane now waits for it.
- **Windows: a first start beside the original FxSound no longer takes a USB microphone's headphone
  jack for the speakers.** With only a virtual device as the default, CrossFX looks for the device
  you most likely hear: where the original plays, the communications default, the last default
  Windows recorded, then the kind of device. The first priority list follows that order.
- **Windows: three cases where a default device on a virtual cable was moved or remembered wrongly
  around CrossFX's start.**
- **Linux: a device connected while music plays gets the sound when it should.** If it ranked above
  the device in use, or there was no priority list, the sound faded out for a moment and came back
  where it was.
- **A settings or applications file that another program held at the start no longer loses device
  presets, names, order or application presets when CrossFX saves into it.**
- **Unsaved changes of a preset named like a short file name (`ROCKCO~1`) are no longer lost;** they
  are kept in `AutoSave\Short names`. An export to a FAT stick on Linux no longer replaces another
  preset that way, and the Export window no longer asks about overwriting a file the folder does
  not have.
- **Windows: CrossFX started from Windows PowerShell 5.1 with `2> file` no longer stops after a
  while.** PowerShell gives it a pipe that nothing reads, and CrossFX stopped when it was full; it
  now drops what does not fit. The README says how to write the file in PowerShell and in cmd.exe.
- **Windows: the setup program no longer removes a file that only looks like a preset of an older
  version.**
- **`--self-test` says what a refusal or a lasting "busy" from `--status` means,** and its error
  no longer claims that CrossFX is running when it is not.
- **Libraries flagged by 1.1.0's dependency audit are updated:** serde_json 1.0.157
  (RUSTSEC-2026-0649 and -0650), rustix 1.1.6 (RUSTSEC-2026-0486) and the yanked clipboard-win and
  pin-project-lite. The AUR recipe `crossfx-bin` had a wrong checksum; CI now checks it and builds
  the package.

## [1.1.0] — 2026-12-07

CrossFX 1.1 brings FxSound LLC's FxSound Audio Enhancer driver into CrossFX's Windows installers,
so that the speakers no longer need a virtual cable or the original FxSound (the microphone still
needs a cable), with a selector for the sound mode. It adds echo cancellation to the Windows
microphone, speed modes for web players, a smoother Windows engine and a restart after a crash. It
reads the settings and files of 1.0 as they are. **On Windows, install CrossFX without the original
FxSound:** it is not needed, since CrossFX's setup program installs the driver itself. To replace
it, uninstall FxSound first, then run CrossFX's setup. Running both is supported: CrossFX stands
aside while the original runs.

### Added
- **Windows: the setup program and the `.msi` can install FxSound LLC's driver,** the FxSound Audio
  Enhancer virtual audio device that CrossFX plays through, unmodified and attestation-signed
  through Microsoft. Its box is ticked by default in each wizard; a silent install installs it only
  with `/MERGETASKS="fxvad"` (setup program) or `ADDLOCAL=ALL` (`.msi`). It is never installed where
  an FxSound driver is already installed, never replaces a newer one, and is removed only if CrossFX
  installed it and the original FxSound is not installed. Its two licences are installed beside it
  and its source is linked and attached to the release; the shipped driver was built by FxSound LLC
  in 2021 and predates the published source tag. The `.zip` has no driver, and no installer offers
  one on ARM64. The setup puts your default devices back after installing the driver (the `.msi`
  leaves that to CrossFX's first start); calls keep your own device. CrossFX is not affiliated with
  FxSound LLC.
- **Windows: the setup program asks about shortcuts and starting with Windows.** Its tasks page has
  a group of three boxes: "Add CrossFX to the Start menu" (ticked), "Create a desktop shortcut" and
  "Start CrossFX with Windows" (neither ticked). The shortcuts are made for every account, and
  uninstalling removes both. Starting with Windows does, for the account that runs the setup, what
  Settings > General > Launch on system startup does, and that switch turns it off again; an
  unticked box never removes anything, so an upgrade keeps the shortcuts and the automatic start you
  have. A silent install makes the Start menu shortcut, and the other two only with
  `/MERGETASKS="desktopicon,autostart"` (`!startmenuicon` leaves it out; the driver's `fxvad` is
  named in the same list); the `.msi` makes the Start menu shortcut only. New for scripts:
  `--launch-on-startup[=0|1]`, which sets that switch and exits.
- **Windows: a selector for the sound mode** under Settings > Experimental > Audio mode: "APO"
  (CrossFX's own effect, in development for CrossFX 1.2 and not selectable yet), "Virtual cable",
  "FxSound driver (installed by CrossFX)" and "FxSound driver (installed separately)", each with
  what it needs and why it cannot run. By default CrossFX chooses automatically: the driver, then a
  virtual cable. New for scripts: `--audio-mode=auto|apo|cable|fxsound-crossfx|fxsound-other`;
  `--status --json` gains `audio_mode`, `apo`, `fxsound_driver`, `edition`, `exclusive_hold` and
  `original_fxsound_running`, `--watch` an `audio_mode` event, `--self-test` the checks
  `audio_mode`, `fxsound_driver`, `original_fxsound` and `third_party_notices`; the settings file
  gains `audio_mode`, `audio_mode_notice`, `known_processors` and `fxvad_restart_seen`, each written
  only when set.
- **Windows: notices that say what happened.** When another application holds the virtual device,
  the speakers or the microphone in exclusive mode, CrossFX stops, gives the sound back and offers
  "Try again", naming the device. It also says when the FxSound driver is gone or not working, when
  another program may be processing the FxSound device (with a "Step aside" button naming it), when
  CrossFX in another user's session holds it, and that it was restarted after a crash.
- **Windows: CrossFX restarts itself once after an unexpected stop** and says so. A guard process
  beside every instance also gives the default devices back at once if CrossFX ends without doing
  so. A panic leaves its message, place and time in `%LOCALAPPDATA%\CrossFX\last-panic.txt` (the
  guard's log is `guard.log` beside it); nothing is sent anywhere.
- **Settings > Help > Third-party notices** opens the folder that holds the licences and notices,
  including the driver's. A new `NOTICE` file names the credits, the third-party components and the
  driver, and every package carries it.
- **Echo cancellation on Windows.** The microphone lane runs WebRTC's AEC3 in front of the voice
  chain, so that the other side of a call does not hear themselves when the headphones' sound leaks
  into the microphone, and a preset with gain such as "Noisy Room" has no echo to build a howl from.
  It takes the echo from a loopback of the device you hear: the one picked under Settings >
  Microphone > "Echo reference", else the device a call application plays to, the speakers' lane's
  device, the communications default, the default, the last one used. With none found the microphone
  runs without cancellation and says so. `--status --json` reports under `echo_cancel` where the
  echo comes from and what the lane measured. The settings file gains `echo_reference` and
  `echo_cancel_chosen`; without the latter, Windows takes a 1.0 file's `echo_cancel = false` for
  on. `docs/1.1.0-windows-aec.md` has the design.
- **Speed modes for web players: Normal, Slowed, Speed and Slowed + Reverb,** as the "slowed" and
  "sped up" versions of songs are made, the pitch moving with the speed. A small script that CrossFX
  serves to Tampermonkey, Violentmonkey or ScriptCat (Greasemonkey is not supported) sets the speed
  in the browser's own player, and a reverb is added in the tab or in CrossFX's output chain.
  Settings > Browser installs the script with one press of "Install" and sets each mode's speed
  (Slowed and Slowed + Reverb 0.85x, Speed 1.25x), the reverb strength and whether the mode is
  remembered. The four modes are in the Pro title bar, the Lite menu and the tray. Slowed, Speed and
  Slowed + Reverb are grey until a script has connected for the first time: a click on one does not
  choose it but offers the script's installation (the tray has an item for it), and they are
  ordinary buttons from the first connection on, with no restart. CrossFX listens on 127.0.0.1 only,
  for programs of your own account; nothing leaves the computer. New for scripts: `--speed-mode`,
  `--browser-install-url`, a `speed_mode` object in the status, `--watch` events, D-Bus members and
  a `browser_server` self-test check. The settings file gains `speed_modes_off`,
  `speed_mode_remember`, `speed_mode`, `speed_rate_slowed`, `speed_rate_speed`,
  `speed_rate_slowed_reverb` and `speed_reverb_strength`. Uninstalling CrossFX does not remove the
  script: delete "CrossFX speed modes" in the manager. `docs/1.1.0-speed-modes.md` has the design.
- **`--status --json` reports each lane's ring:** `output.ring` and `input.ring` with
  `device_starved`, `overflow_jumps`, `drift_ppm`, `fill_frames` and `target_frames`, and
  `processed_secs` for each lane. Every key of 1.0 keeps its place; the new counters are 0 on Linux.

### Changed
- **The microphone on Windows is no longer experimental.** Settings > Experimental > Microphone
  processing is gone: the microphone lane, with echo cancellation (on until you switch it off), is
  shown in the window, the tray and Settings, and comes up by its own switch alone, as on Linux.
  What a 1.0 user finds on the first start of 1.1:
  - lane never switched on: the microphone is shown and the lane stays `Off` until you pick a
    microphone; nothing is captured and no cable is taken before that;
  - **"Microphone processing" off, but the lane still switched on in the file** (1.0 kept it for
    next time): **the lane comes up at once** on the microphone it remembers, with echo
    cancellation. Pick `Off` under Settings > Microphone to stop it;
  - command lines with `--input`, `--next-input`, `--edit=input` or `--noise-suppression` are no
    longer refused.
- **Windows: the microphone is captured without Windows' own processing** (RAW mode) where the
  device supports it, so that Voice Clarity and a driver's noise suppression or gain no longer run
  in front of the echo canceller. **The voice may be quieter and the room's noise louder** than in
  1.0: raise the voice preset's makeup gain, or run Settings > Microphone > Calibrate microphone…
  again. **If you calibrated in 1.0, calibrate again:** that calibration was measured with
  Windows' processing. `input.raw` in the status says which way a microphone is opened.
- **Windows: the microphone no longer takes the other playback point of the speakers' cable.**
  VB-CABLE's two playback points play into one recording point, so recording from it heard the
  microphone mixed with everything the speakers played. With one cable for both, the microphone has
  none until a second is installed. In the driver modes one cable is enough.
- **Windows: CrossFX stands aside** while its session is not the console's, so that another user's
  CrossFX can work, and when another program keeps taking the default device back from it.
- **Windows: exclusive use no longer causes a retry every few seconds;** the lane waits for the
  device or the session to change, or for "Try again".
- **Windows: a 1.0 user who ran on a virtual cable is moved to the FxSound driver** if the upgrade
  brings one, and is told once; the choice is in Settings > Experimental > Audio mode.
- **Windows: the self-test's `virtual_device` names the mode,** its notice about the original
  FxSound says how to keep it from starting with Windows, and the tray's tooltip says what stops the
  processing. "The audio device is unavailable" is replaced by the notices above.
- **The Windows lanes follow the drift between their two clocks smoothly.** 1.0 skipped or repeated
  a frame per write, which covered about 2000 ppm at 48 kHz; the ring is now read at a fractional
  rate through a 32-tap interpolator and held by a controller that settles on the clocks'
  difference, up to 5000 ppm either way. Nothing is skipped or repeated, and a pause of 20 ms or
  longer neither drops sound nor moves the pitch audibly. `docs/1.1.0-windows-audio.md` has the
  design.
- **Windows: both installers install the driver helper** (`crossfx-driver-setup.exe`) and write
  their edition under `HKLM\SOFTWARE\CrossFX`; the setup program logs to `%TEMP%`. Uninstalling now
  also removes what CrossFX keeps for itself in `%LOCALAPPDATA%\CrossFX` (the notifications' icon,
  the guard's mark and logs, the last crash report, the level left on the FxSound device,
  temporary files) and keeps your settings and the files that hold your own choices
  (`browser.toml`, `claimed-defaults.toml`, `fxvad-defaults-done.toml`). An upgrade keeps all.
- **The technical documentation is now in `ARCHITECTURE.md`,** which the Linux packages install
  beside the README: status bars and D-Bus, Hyprland, the presets' file formats, the audio paths.

### Fixed
- **Windows: sound was quieter than with the original FxSound right after taking over its device.**
  The original keeps the FxSound device at the real device's volume, so the two volumes
  multiplied. CrossFX now sets the FxSound device to 100 % once when it only mirrored the
  speakers' volume, and never writes the real device's volume.
- **Copying and pasting between CrossFX's text fields and other programs works,** on Windows and
  Linux. 1.0 kept what was copied inside the program and pasted nothing from outside.
- **A stalled Windows lane comes back at its latency, not a third of a second behind it.** 1.0
  dropped the newest audio on overflow and then played late for about two and a half minutes;
  CrossFX drops the oldest, in one short cross-fade.
- **The Windows microphone is no longer padded with silence when its packets come late,** which
  made the delay grow with every gap, and a render device that ran empty is counted in
  `device_starved` and costs no latency.
- **Windows: CrossFX can no longer crash when it shows a notification after an audio lane stopped.**
  The notifications' Windows Runtime objects outlived their COM apartment when the last audio
  thread in it ended; CrossFX now keeps the apartment for the life of the process. 1.0.0 has the
  same flaw.

## [1.0.0] — 2026-11-17

CrossFX 1.0 is for Linux and for Windows 10 (version 1703 or later) and 11, and it is the release in
which the program leaves the grey zone: what it ships, it ships on the terms of its licence. It no
longer ships the Gilroy font: Manrope is the default, and anyone who bought Gilroy imports it. It
has an icon of its own where it showed FxSound LLC's logo. And every package installs, beside
CrossFX's own licence, the notices of RNNoise and of the Noto, Manrope and egui faces built into it,
and THIRD-PARTY-NOTICES.txt, the licence and copyright notices of the Rust crates it is built from.
Its name, and the clean break that comes with the name, are below.

### Added
- **CrossFX for Windows 10 (version 1703 or later) and 11, 64-bit.** The same window, presets,
  equalizer, effects, voice chain and command line as on Linux, on WASAPI: a setup program
  (`crossfx-1.0.0-windows-x64-setup.exe`), a Windows Installer package
  (`crossfx-1.0.0-windows-x64.msi`, built with WiX 7) and a portable `.zip`. The tray icon lives in
  the notification area, notices are toasts, `crossfx --status`, `--watch` and every other option
  reach the running instance over a named pipe, "Launch on system startup" is a `CrossFX` value
  under `HKCU\…\Run`, and ending the session or quitting hands the default devices back before the
  sound stops. `docs/1.0.0-windows-port.md` says, feature by feature, what is the same, what differs
  and what Windows does not have.
- **What Windows needs: a virtual playback device that is already installed.** CrossFX ships no
  driver. It processes the sound that reaches VB-Audio's VB-CABLE (or another virtual cable),
  or the "FxSound Speakers" device of the driver of the original FxSound, and plays the result
  to the speakers you pick. The microphone lane needs a cable of its own besides. When no
  virtual device is found the window says so and offers **Get VB-CABLE…**, which opens VB-Audio's
  own page, <https://vb-audio.com/Cable/>. VB-CABLE is VB-Audio's donationware: you install it
  yourself, and CrossFX never bundles it.
- **On Windows the microphone is experimental, and off by default.** CrossFX does not cancel echo
  on Windows yet, so in a call the other person could hear themselves, even with headphones, and
  a preset with gain such as "Noisy Room" could howl. Until **Settings > Experimental >
  Microphone processing** is turned on, CrossFX does not capture the microphone or take a cable
  for it, the window, the tray and Settings show no microphone, `--status --json` reports the
  input lane as `"hidden": true` and not enabled, and a command line with `--input`,
  `--next-input`, `--edit=input` or `--noise-suppression` is refused whole; turned off again, the
  lane stops and gives the recording default back, with no restart. Linux is unchanged.
- **CrossFX stands aside while the original FxSound runs.** Both programs would take the same
  default device from each other, so while `FxSound.exe` runs the output lane neither takes the
  default nor processes, and says why. CrossFX never reads or changes the original's files,
  settings or driver.
- **The tray icon is drawn for the monitor it is on.** It is rendered for the DPI of the
  taskbar's monitor, and again when the scale changes.

### Changed
- **The Gilroy font is no longer shipped.** Gilroy is Radomir Tinkov's commercial typeface, and
  CrossFX neither ships nor downloads it. The interface is set in Manrope (SIL Open Font
  License), which is built in. The "Interface font" choice in Settings, General tab, offers
  Gilroy to anyone who bought it: add the font files, or have them installed in the system.
- **The notices of RNNoise, of the fonts and of the Rust crates ship.** The licences of RNNoise, of
  the Noto and Manrope faces and of egui's built-in fonts (Ubuntu Light, Hack, egui's icons) are
  installed by every package, beside CrossFX's own, with `THIRD-PARTY-NOTICES.txt`: the licence and
  copyright notices of the Rust crates compiled into the binary, generated from `Cargo.lock` and
  kept current by a test.
- **The Windows interface language follows the user's list of preferred languages:** the first
  language in it that CrossFX has a table for, which is Windows' own rule for applications, and not
  merely the display language. `--language=` and the language switch in Settings still override it.
- **The program is called CrossFX, on Linux and on Windows.** Up to 0.5.0 it was the FxSound
  Linux port, packaged as `fxsound-linux`. "FxSound" now means only the original FxSound by
  FxSound LLC: its driver, FxSound Speakers, the presets taken from it, and the "Like the original
  FxSound LLC" mode — the Experimental mode's name on Linux too, where it was "Like FxSound for
  Windows".
- **CrossFX has an icon of its own,** a white diagonal crossed by a cyan wave on a dark tile,
  where it showed FxSound LLC's five bars: on `crossfx.exe`, both Windows installers and the
  window, in the tray (grey while off, white while on, cyan while sound plays; near-black on a
  light Windows taskbar) and on the notifications, and as the application icon the Linux packages
  install, now at every size from 16 to 512 pixels and as an SVG. The title bar and the message
  boxes show its glyph before the name CrossFX, where the original shows its logotype.
- **Settings and data of earlier versions are not carried over.** CrossFX starts with folders of
  its own and reads nothing fxsound-linux 0.x left. The folders of 0.x, `~/.config/fxsound`,
  `~/.local/share/fxsound` and `~/.local/state/fxsound`, can be deleted by hand, and so can, where
  0.x made them, its start-up entry `~/.config/autostart/fxsound.desktop` and its WirePlumber hook,
  `~/.local/share/wireplumber/scripts/fxsound` and
  `~/.config/wireplumber/wireplumber.conf.d/90-fxsound-fade-on-move.conf`.

### Fixed
- **A cable the user routes themselves is left alone when Windows moves a default onto a newly
  installed cable.** Windows gives a device just installed the first chance at every role, so a
  cable installed for CrossFX's microphone can take the speakers' default, and a device that goes
  away has its roles fall back to a cable. Neither is the user's choice, and CrossFX no longer
  treats either as one; a default that the user put on a cable themselves stays theirs.
- **A crash when CrossFX writes to a console that has been closed** — a command line started from
  a terminal that was closed while it ran — is gone.
- **A `settings.toml` or `apps.toml` that another program holds is no longer set aside or
  replaced by the defaults** (an antivirus scan or a sync client, say). When it is still held as
  CrossFX starts, CrossFX runs on the defaults that time and says so, and once the file can be
  read it writes only the changes made since into it: the user's other settings stay as they were.

### Breaking changes
- **The command is `crossfx`.** `crossfx --version` prints `crossfx <version>`, the manual is
  `crossfx(1)`, and `--status` and `--watch` say `CrossFX is not running` where they said
  `FxSound is not running`.
- **The packages are `crossfx`** for Debian and Ubuntu, Fedora and Arch, and `crossfx-bin` on the
  AUR. The user unit is `crossfx.service`.
- **D-Bus:** the name, object path and interface are `io.github.blackixxce12.CrossFX`,
  `/io/github/blackixxce12/CrossFX` and `io.github.blackixxce12.CrossFX` (they were
  `org.fxsound.FxSound`, `/org/fxsound/FxSound` and `org.fxsound.FxSound`; `com.fxsound.FxSound`
  is no longer owned), and a refusal is `io.github.blackixxce12.CrossFX.Error.Refused`. The
  control socket is `$XDG_RUNTIME_DIR/crossfx/instance.sock`.
- **The application id, desktop file and icon are `io.github.blackixxce12.CrossFX`** (they were
  `com.fxsound.FxSound`, and the icon also `fxsound`): dock pins, window rules that match the
  class or `app_id` (`packaging/hyprland.conf.example` shows the new ones), launchers and
  `notify-send -i` lines that name the icon, and per-application notification settings need the
  new name. Notifications come from `CrossFX`, and KDE asks again whether to show the tray icon.
- **The sound settings list `CrossFX (Output)` and `CrossFX (Input)`,** and their PipeWire names
  are `crossfx_sink` and `crossfx_source`: programs that remember a device by name — OBS, Discord,
  browsers, `pactl` scripts, WirePlumber rules, patchbays — need it picked again.
- **Exported presets** go to `Documents/CrossFX/Presets/Export`.
- **WirePlumber's log topic of the hook** is `s-crossfx` (it was `s-fxsound`):
  `WIREPLUMBER_DEBUG=2,s-crossfx:4`.
- **CrossFX's own log lines name its modules `crossfx_…`** (`crossfx_audio::engine`,
  `crossfx_app::tray`; they were `fxsound_…`), so a `RUST_LOG` that picks a module needs the new
  name. `RUST_LOG=debug` is as it was.
- **`--output` and D-Bus `SetOutput` refuse a microphone,** as `--input` and `SetInput` refuse a
  speaker: `--input` selects it. They took it for the input lane and switched that lane on.
- **`--status --json`, D-Bus `GetStatus` and `--watch`'s `status` event name the edit direction
  once, as `edit_direction`:** `direction`, which said the same, is gone, and `schema`, which the
  listings (`--list-apps --json`, D-Bus `ListPresets`, `ListDevices` and `ListApps`) carry too,
  is 1.

### Not in 1.0
CrossFX for Windows 1.0 stays on a virtual playback device that you have. These are not in 1.0,
and nothing in CrossFX promises them: an engine mode that processes the sound of the real
speakers as a system effect, instead of through a virtual device; a bundled driver; a selector
between audio modes; and per-application presets on Windows (Linux has them). Echo cancellation
and the compositor, D-Bus and WirePlumber parts are Linux's.

## [0.5.0] — 2026-09-30

### Added
- **«Like FxSound for Windows», in a new Experimental tab of Settings.** A slider of three
  positions — Off, Interface, Interface and sound — with a line under it that says what each
  does, and `fxsound --windows-parity=off|interface|sound` for the same. The level is saved,
  shown in `--status` (`windows_parity`), announced by `--watch` (`windows_parity`) and on D-Bus
  (the `WindowsParity` property and `SetWindowsParity`); the entries below say what each level
  changes (`docs/0.5.0-windows-parity.md`). Everything, the fourth level, comes in a later
  version: `full` is refused from the command line and D-Bus, `--force` or not, and a
  `settings.toml` that says `full` runs as `sound` and keeps saying `full`, so the later version
  finds Everything again. A tab caption too long for one line, as
  «Экспериментальное» is, takes two, broken where its translation marks the word.
- **«Like FxSound for Windows» = Interface brings back the Windows command line and tray.** A
  command line with an option the Windows build has raises the window again, and a start from one
  shows it unless FxSound was last quit hidden; the keybind options (`--toggle-power`,
  `--next-preset`, `--prev-preset`, `--next-output`) and D-Bus still never raise it. A window
  raised this way that cannot be opened — FxSound started with no display to open it on — leaves
  FxSound running as it was, tray or none, rather than quitting and taking the sound with it. Save
  New Preset and `--save_preset` want unsaved changes, and Export Presets and Import Presets want
  none. A `--set_band_gain` or `--set_band_freq` list sets the pairs that fit and skips the
  others, with a note, where Off refuses the whole list. The tray cuts a playback device's name
  after 30 characters.
- **«Like FxSound for Windows» = Interface brings back the Windows window.** Master Gain and
  Balance step by 2 dB, Volume Leveling reads "dB", the light theme's power-off graphs and rules
  are the original's again, the slider fill is painted as the original paints it, a long preset
  name is cut together with its ` *`, the equalizer's curve is the straight line through the
  bands, the end bands' wheels on five and ten bands turn one way from 62.5 Hz and 16 kHz, a
  right-click on an effect slider no longer switches the effect off, only the Windows build's
  tooltips are shown, Audio, General and Help are captioned in the normal font, the language
  switch runs in the Windows order, and with the power off the preset list, the menu's preset
  items and the tray's preset menu are not offered. Nothing you hear or have saved changes, the
  command line and D-Bus still pick presets with the power off, and the microphone lane, which
  Windows does not have, keeps its tooltips.
- **At «Like FxSound for Windows» = Interface and sound, Volume Leveling and Dynamic Boost play
  as on Windows.** The levelling steps once a buffer, reads its peak from the bass-light side
  chain, leaves the subwoofer alone and pulls the gain down at the top of a buffer, and Dynamic
  Boost lifts loud material by half a decibel at 0, hears the left channel alone and limits each
  channel on its own, with no hold: the Windows build's arithmetic, sample for sample, on the
  output and on the applications' output routes. The transitions stay FxSound for Linux's.
- **At «Like FxSound for Windows» = Interface and sound, Ambience, the equalizer, the master gain
  and the balance play as on Windows, and a preset is read as there.** Ambience's slider stores
  13, 25 and 38 at its first three positions again, and the reverb plays them as the Windows build
  does; a band below 20 Hz is the flat gain it is there; the master gain and the balance sit
  between the equalizer and the levelling, go off with the equalizer's switch, and with FxSound
  off the master gain alone plays, while the equalizer is on; the balance plays on stereo only. A
  preset of another band count is read onto yours by position, and twenty bands are the Windows
  build's ladder: a twenty-band preset moves to it and back band for band, and nothing is saved
  on the way.
- **«Like FxSound for Windows» moves between Off and Interface and sound without a click, while
  it plays.** What the level changes goes from one sound to the other over 20 ms instead of
  between two samples: the master gain and the balance move to their Windows place and back, the
  subwoofer under Volume Leveling fades between levelled and not, and Dynamic Boost hands its
  limiting over from one design to the other. At −6 dB of master gain and +4 dB of balance the
  switch clicked at −6 to −20 dBFS; it now leaves about −52 dBFS at most, and the same for an
  application with a preset of its own.
- **The Export window can keep the end bands where they are.** From «Like FxSound for Windows» =
  Interface and sound on it has a tick box, "Keep the end bands where they are", and
  `fxsound --export-unshifted[=0|1]` sets the same: a `.fac` then keeps its first and last band
  where you tuned them, instead of moving them into the range FxSound for Windows tunes them in,
  which stays the default. An Export window left open follows the level as it changes, and exports
  as it shows.
- **Smooth moves in WirePlumber, in the Experimental tab of Settings, off by default.**
  WirePlumber moves an application to a device picked in the desktop's sound settings before
  FxSound hears of it, and that move clicked as in plain Linux, −19 to −28 dBFS, with FxSound on or
  off. Ticked, FxSound installs a WirePlumber 0.5 script that fades every stream WirePlumber moves
  while it plays, out before the move and back in after it: the desktop's pick then leaves
  −52 dBFS or less on the speakers with FxSound on, and −59 with it off; on a recording, usually
  −58 dBFS or less. Not always: now and then FxSound's taking a recording application back onto
  its lane after the pick still clicks as loud as plain Linux, −18 dBFS in one switch of 24 —
  PipeWire's own converter applies the new volume a moment before it starts the ramp to it, as
  with the power button. With *Follow the system's default device* ticked and the power off,
  FxSound's own lane, moving to the picked device after it, still clicks the application that has
  just arrived there, at −23 to −32 dBFS. It changes WirePlumber's policy for every application, so
  it is an option: it needs WirePlumber 0.5 or newer, WirePlumber reads it when it starts —
  *Restart WirePlumber* is offered, asks first, and restarts it without holding up the window;
  a box ticked and unticked again under the same WirePlumber asks for no restart —
  and unticking takes it away again. WirePlumber loads it as an optional component, which it skips
  rather than stop over when it cannot load it. Untick it before uninstalling FxSound or going
  back to 0.4.0: the script and its fragment live in your home
  (`~/.local/share/wireplumber/scripts/fxsound/fade-on-move.lua`,
  `~/.config/wireplumber/wireplumber.conf.d/90-fxsound-fade-on-move.conf`), which the package
  manager does not touch, and only FxSound 0.5.0 or later takes them away; otherwise delete both
  and run `systemctl --user restart wireplumber`. An application closed in the tenth of a second the
  script holds it silent starts again at its own volume: WirePlumber, which keeps each
  application's volume for its next start, never keeps the script's silence, nor a point of its
  fades that PipeWire's converter reported on the way. Since the converter may never report the
  end of a fade, the script says the volume once more when its fade back is over, until PipeWire
  shows it; otherwise an application could stay silent, or 20 dB down, while every mixer said
  100 %. While the script holds an application it says so in PipeWire's `default` metadata
  (`fxsound.held`), and FxSound's own fade leaves that application to it. An application with a
  libpipewire of its own older than 0.3.68 — from an older Flatpak runtime, say — is moved without
  a fade, by the script and by FxSound alike: its converter has no ramp, and would jump to silence
  and back, two clicks for one. FxSound, taking the default back after the desktop's pick, leaves
  out of its own fade an application WirePlumber has not moved yet, which the script fades if
  WirePlumber still moves it; and the script gives an application whose new link failed its volume
  back only once it is linked again. Before, either clicked at −18 to −38 dBFS on about one claim
  in twenty in the click test.
- **Settings keep what a later version wrote.** A key of `settings.toml` this version does not
  know is written back as it was — at the top of the file, or inside an entry of
  `[[device_configs]]` or `[[device_volumes]]` or inside `[calibration]` — so going back a version
  and up again keeps the newer version's settings. An entry this version drops takes its unknown
  keys with it: a device forgotten in Settings, a volume or a calibration record that is not a
  number. 0.4.0 does not keep them: after a downgrade to 0.4.0 its next save drops the keys 0.5.0
  added, `windows_parity` among them.

### Changed
- **`--status --json` is schema 3.** Every key of schema 2 is kept; `windows_parity`,
  `apps_hidden` and `input.hidden` are new. `--status` prints a `windows_parity:` line.
- **The JSON's compatibility rule is written down** (`man fxsound`, STATUS DOCUMENT). `schema` and
  the events' `v` are compatibility numbers: a new key never changes them; a key removed, renamed
  or given another meaning or type raises them. `schema` stays 3 while keys are only added.
- **A deleted preset on another drive goes to that drive's trash**, `.Trash-UID` at its top (or
  the shared `.Trash`), where file managers list it, instead of staying beside itself as
  `NAME.fac.1.bak`, which is kept for a drive FxSound cannot write a trash to.
- **Tested on the newest PipeWire as well as the oldest.** Besides Ubuntu 24.04 and its
  PipeWire 1.0, CI runs the tests in an Arch Linux container with the newest PipeWire and
  WirePlumber 0.5, where the tests of WirePlumber's own policy, which Ubuntu's 0.4 has to skip,
  must run. The workflows moved to the Node 24 releases of their actions, run on Ubuntu 24.04
  everywhere rather than on whatever `ubuntu-latest` becomes, and are checked by actionlint.
- **Clicks are measured by the tests.** A steady tone plays through FxSound on a private PipeWire
  with WirePlumber while the power button, an application's own preset, FxSound's and the
  desktop's choice of device, the equalizer and the music and voice presets are switched, and each
  switch's worst click is read from the recording, against the level of the sound it cuts. The
  equalizer, the presets and the power button under sound that stays on FxSound must stay below
  −40 dBFS. The moves FxSound makes itself — the power button, an application's own preset, a
  device chosen in FxSound and FxSound's taking the default back after the desktop's choice — are
  held to −40 dBFS too, with the gap they leave held to 200 ms, for `pw-cat` and for PulseAudio
  applications alike, and every run of them counted, not only the median: one switch over
  −40 dBFS in a pass is listed (PipeWire's own, under Fixed), a second fails it. The desktop's own
  move, before FxSound hears of it, is held to the same choice with FxSound off, plus 3 dB. An
  application recording from the default source has to record again within a second of each
  switch of the power button. CI shows the measurements in the job's summary.
- **The sound is checked bit for bit against 0.4.0.** CI renders every shipped preset at 10, 20
  and 31 bands through this version and through v0.4.0, from a cold start and while a preset, the
  band count and a slider are switched, and requires the same output: identical, or nowhere more
  than −120 dBFS apart. It also renders Interface and sound against the engine before the 0.4.0
  audit and requires the same output from a cold start, except the two presets whose Ambience is
  stored at 51 (Classic Rock, R&B), which are held to the Windows C code instead. The offline
  renderer (`process_wav`, with `--compat windows` for Interface and sound) and the blind A/B of
  `scripts/voicing` now play a preset the way the application does, through the application's
  own reading of a preset, and the drift measurement (`preset_drift`) sets Interface and sound
  beside Off with `PRESET_DRIFT_COMPAT=windows`. Moving the level is in the click tests, on the
  output and in an application's own preset.

### Fixed
- **A tray that was already running is found.** FxSound took a system tray that was there before
  it started — KDE's, Waybar's, a Quickshell shell's, Noctalia's, GNOME's with the AppIndicator
  extension — for none, until the tray restarted: minimise went to the taskbar, closing into the
  tray was not remembered, and a start with the tray remembered brought the window up minimised.
- **Notifications show on GNOME.** GNOME never shows a banner for low urgency and removed every
  FxSound notification a few milliseconds after it arrived. What you have to see — where the
  window went and how to get it back, a lost output, a refused save, the power toggled from a
  keybind, and any change made while the window is hidden or minimised — now pops up, a preset or
  an output picked in the window goes quietly to the message list, and every notice stays in the
  list until it is dismissed or FxSound quits.
- **The power button no longer clicks in the applications it moves.** Power off hands the
  defaults back to your devices and power on takes them again, and WirePlumber moved every
  application that follows the default in the middle of its sound: −18 to −41 dBFS on the
  speakers and in a recording. FxSound now fades each application it is about to have moved to
  silence over 20 ms, and back in over 50 ms once it plays or records where it went: a gap of
  about a tenth of a second, which usually leaves −46 dBFS or less. Not always: PipeWire's own
  converter applies a new volume a moment before it starts the ramp to it, and now and then plays
  one cycle at the new volume first, a click as loud as the sound itself — measured for a
  recording application at about one power switch in a hundred. FxSound makes it rarer, and
  cannot end it. An application given a preset of its own, or losing it, is moved the same way,
  where it clicked as loud as −5 dBFS, and the preset's own reverb tail fades out rather than
  stopping. PipeWire older than 0.3.68 has no such fade, and moves them as before — the server's,
  or an application's own libpipewire, whose converter does the fade. Should FxSound
  be killed within that tenth of a second, its next start gives the application its volume back
  (`~/.local/state/fxsound/handover.toml`).
- **Changing the device no longer clicks.** A lane moved to another device took FxSound's own
  output or input down and built it again there, and meanwhile WirePlumber moved every application
  on it onto a device of its own, unprocessed, and back: two clicks, as loud as −5 dBFS on the
  speakers. When the new device takes the same channel count and rate, FxSound (Output) and
  FxSound (Input) now stay, and only FxSound's own stream on the device is replaced, its sound
  faded out before and in again once the new device plays it: a gap of about a tenth of a second,
  −59 dBFS or less. That goes for a device picked in the window or the tray, `--output`,
  `--next-output` and `--input`, and for echo cancellation switched on or off. After a pick in the
  desktop's sound settings FxSound takes the default back without a click too; WirePlumber's own
  move to the picked device, before FxSound hears of it, still clicks, as in plain Linux and no
  louder for the sound it cuts.
- **A sound cut off in the middle no longer ends in a click on FxSound's side.** When an
  application is taken off FxSound in the middle of its sound — the desktop's sound settings
  picking another device, a mixer moving it — the part FxSound had not played yet stopped in a
  step, as loud as the sound, followed by the ring-out of the preset. It now fades out over 10 ms;
  the preset's ring-out after such a cut, its reverb's and filters', is dropped with it, and the
  next sound fades in over 30 ms. On the speakers FxSound was playing through, the desktop's pick
  went from that step to −89 dBFS or less in 136 picks of 144; what is left of the move is the
  application arriving on the picked device, as in plain Linux. A sound an application itself
  ends in a step, partway through the last of its sound it hands over, still ends as it was given.
- **Following the system's default device, FxSound starts where the desktop last put it.** With
  *Follow the system's default device* on, a device picked in the desktop's sound settings moved
  the lane but was forgotten at the next start, which began on the device last picked in FxSound.
- **A recording application is not left recording nothing when the power goes off.** WirePlumber
  now and then linked an application that records from the default source to nothing when the
  power button handed the microphone back — about one power off in fifteen, with four such
  applications — and it then recorded silence until the default changed again. For three seconds
  after it hands a default back, FxSound now moves such an application onto the device, as it
  already did onto FxSound when the power comes back on; and it finds one sooner, a quarter of a
  second after it lost its link, so that it records again within a second of the switch.
- **The notifications have their icon.** The packages install the application icon under the
  name the notifications ask for, `com.fxsound.FxSound`, as well as `fxsound`.
- **`NextOutput` and `NextInput` over D-Bus step when they start FxSound.** A call that started
  FxSound through the bus reached it before PipeWire had listed the devices, went nowhere and still
  succeeded; it now waits for the list, up to three seconds, as `ForgetDevice` does, and so does a
  `--next-output` or `--next-input` sent to an FxSound that has only just started.
- **A band count the window does not offer sounds as it is drawn.** Twelve bands, say, from a
  microphone preset made by hand or a `num_bands` edited in `settings.toml`, were played with the
  band width of whichever count came before them, and drawn with another; they now play and are
  drawn with the ten-band equalizer's edges, whatever came before. (A `.fac` of such a count is
  still fitted onto the window's count, as before.)
- **A band dragged while the same preset is read back stops following the pointer.** An undo
  from the command line, the tray or D-Bus with the button down on a band let the drag go on over
  the curve read back, writing the pointer's gain into it.
- **Translations.** Arabic's Bass Boost is no longer left in English; Simplified and Traditional
  Chinese no longer name the window's hotkey as the power's (打开/关闭 FxSound 窗口,
  開啟/關閉 FxSound 視窗); Italian's tray says Esci to quit, where it said Uscita, its word for the
  output, and Seleziona dispositivo di riproduzione, with the verb first.

## [0.4.0] — 2026-09-27

### Added
- **The speakers and a microphone at once.** Output and input are two lanes now, each with its
  own device, preset, nodes and claim on the session default, so `FxSound (Output)` and
  `FxSound (Input)` exist side by side. Picking a microphone no longer takes the speakers down;
  either lane can be switched Off on its own, and one power button covers both. The Pro view has a
  device picker per lane and the Lite view one list holding both, each lane with an Off row; the
  window marks the chain it is editing, and the tray lists both lanes.
- **Noise suppression you can set.** RNNoise runs at Mild, Medium or Strong — how deep it cuts,
  how hard it holds down what is not a voice, how much of the voice it spares — and a stereo
  microphone can be denoised as Mono, Linked stereo (one analysis and the same mask on both
  sides, so the talker stays where they are) or Independent. A voice preset names its own;
  Settings > Microphone and `--noise-suppression` can hold every preset to one level.
- **An adaptive de-esser.** Its Adaptive mode takes its band from what the microphone really
  carries rather than from the stream's rate — a 16 kHz Bluetooth headset has nothing above
  8 kHz to de-ess — and stands aside where there is no sibilance band at all.
- **De-reverb** for a microphone in a bare room: Mild, Medium or Strong, right after the
  denoiser. It adds 10 ms while it runs, published to PipeWire like the rest of the chain's delay.
- **Echo cancellation**, through PipeWire's own WebRTC canceller loaded into FxSound: what the
  speakers actually play is taken back out of the microphone, so a call on speakers does not hear
  itself. It runs only while something records from `FxSound (Input)`. Without PipeWire's WebRTC
  module the microphone keeps working and the window says why echo cancellation is unavailable.
- **A gate that listens for a voice.** A voice preset can open its gate on RNNoise's voice
  probability as well as on level, so a quiet consonant gets through and a keyboard does not.
- **A calibration wizard.** Settings > Microphone > *Calibrate microphone…* listens to three
  seconds of the room, five of normal speech and two of loud speech, measured before the chain
  touches them, and proposes a high-pass, a gate, a compressor, makeup, a ceiling and a noise
  suppression level. Apply saves them as the microphone's own voice preset, named after it. A
  Bluetooth headset is woken into its headset profile first, and the room is timed only once it
  sends sound.
- **The voice chain reads out live** along the bottom of the Pro view: the denoiser's reduction,
  the noise floor, the voice probability, echo cancellation, de-reverb, the gate, the compressor
  and the de-esser. A slot that has nothing to say reads off, a dash or unavailable with the
  reason, never a stale number.
- **Settings > Microphone**, a page for what is not a preset: noise suppression and the
  denoiser's channels, which can override every voice preset; the de-esser mode and de-reverb,
  which can ask for more than a preset does; echo cancellation; the calibration; and the
  microphones' own priority list.
- **Voice presets are presets like any other**: edited, saved, renamed, deleted, imported and
  exported, their unsaved edits kept, where 0.3.0 showed them read-only while its save machinery
  still ran on them. Three new ones ship — Gaming Headset, Noisy Room and Mechanical Keyboard —
  and a hand-written one can name the order of its chain: voice, podcast, broadcast or streaming.
- **A preset per application.** Every application that plays or records through FxSound is
  remembered, and each can have a preset of its own on either lane — a game on Gaming, a browser
  on Volume Boost, a voice chat's microphone on Headset, all at once. FxSound runs that preset
  for it alone, on a pair of nodes of its own on the same device, and moves its stream there the
  way a volume mixer moves a stream; the rest of the session keeps the lane's preset. Settings >
  Applications lists them, running ones first, and `--app-preset`, `--app-input-preset`,
  `--list-apps` and D-Bus do the same from a script. The choices live in
  `~/.config/fxsound/apps.toml`, which keeps the 500 applications heard most recently, forgetting
  those that only follow the lanes first. Up to four presets of one lane run this way at a time.
- **A preset per device, both ways.** Every output keeps the music preset and every microphone
  the voice preset it was last used with, and brings it back whenever FxSound moves to it again:
  picked in the window or the tray, named on the command line, or chosen by the priority list
  when it is plugged in. The rows of Settings > Audio's and Settings > Microphone's priority
  lists set it ahead of time.
- **A D-Bus interface, `org.fxsound.FxSound`.** Everything the command line does is a method,
  and `Apply` runs a whole command line and answers with what it printed; properties carry the
  current state and signals report each change. A call with no FxSound running starts it, in the
  tray, through the systemd user unit. The command line itself stays on the control socket and
  works without a session bus.
- **`fxsound --watch [--json] [--meters]`**, an event stream for Waybar, Noctalia and scripts. It
  opens with the whole status and then prints one line per change — power, preset, device, audio
  state, notices, where an application's streams went — until FxSound quits, so a bar never polls.
- **`fxsound --status --json` is a full document**: both lanes, the microphone's readouts and the
  echo canceller, every preset, both device lists, every band with its range, and the
  applications. It keeps every key 0.3.0 printed and carries every key the Windows build's
  `--status` writes, so a client written for either reads it.
- **`fxsound --self-test [--json]`** checks an installation without a display, a session or a
  sound server: the presets, the settings, both chains run offline with RNNoise, the desktop
  entry, the icons, the unit, the activation file, the man page and the metainfo. It is what CI
  runs after installing each package.
- **The command line reaches the microphone**: `--input`, `--next-input`, `--output=off` and
  `--input=off`, `--edit=output|input` and `--noise-suppression`.
- **The device priority list works.** Settings > Audio's list was drawn and never read. Every
  device now joins it and the engine follows it — a new device takes over only when it ranks
  above the one playing, and a lost one is replaced by the next one down — and the pickers, the
  tray and `--next-output` go in its order. The microphones have a list of their own. *Follow the
  system's default device* hands the choice back to the desktop, and a device that is no longer
  connected can be forgotten with the cross beside it, `--forget-device` or D-Bus `ForgetDevice`.
- **The effects column's second face.** The flip button turns it over, as in the original since
  1.2.12, to the band count, master gain, volume leveling, filter width, balance and Restore
  Defaults, which only the command line could reach before; on a microphone it shows the band
  count, the preset's makeup gain and the filter width.
- **Solo.** Ctrl+Alt+drag on an equalizer band, Alt+drag on Windows, sinks every other band while
  you listen and brings them back when you let go, without marking the preset changed.
- **Bulgarian**, new in the Windows build's 1.2.16, is the thirtieth language.
- **Every package built, installed and tested.** CI builds the Arch package, the Debian 13 and
  Ubuntu 24.04 `.deb`s, the Fedora RPM and the tarball in their own containers, installs each one
  and runs `fxsound --self-test`; a release carries all of them and one `SHA256SUMS`. Every package
  now installs the man page, the tray's status icons (which none shipped before), the AppStream
  metainfo, the D-Bus activation file, and the licences of the RNNoise code and the Noto faces
  built into the binary.

### Changed
- **FxSound's volume belongs to the device, and comes after the chain.** WirePlumber restored one
  volume for FxSound whatever it played to, so a level set for quiet laptop speakers came back at
  full on headphones. Each output now keeps its own, a device FxSound has no volume for is never
  given a louder one than it had, and a new device fades in over 30 ms. The volume is applied
  after the processing rather than in front of it, where Volume Leveling won back about 8 dB of a
  20 dB turn-down: turning FxSound down now turns it down.
- **Nothing runs while nothing plays.** The stream to the speakers sleeps while no application
  plays into FxSound, so the device and its real-time callback rest. A microphone is held open
  only while something records from `FxSound (Input)`, the calibration runs or the Pro view shows
  its meters, so a Bluetooth headset is not switched to call quality merely because its
  microphone is picked. The window repaints only when something has happened: idle on screen it
  takes 0.12 % of a core, where 0.3.0's ten repaints a second took 1–1.4 %.
- **Bluetooth headsets ride out their profile switches.** Opening a headset's microphone switches
  it to call mode, and its playback node vanishes and returns half a second later under the same
  name. FxSound now waits for it instead of jumping to the laptop speakers, and links it again when
  it returns. WirePlumber 0.5's Bluetooth microphone is recognised, and using one headset for both
  lanes says what that costs.
- **Mono outputs are accepted** — a Bluetooth headset in call mode, a mono USB headset — where
  0.3.0 refused them, as the Windows build does for a Windows driver's sake. A device that arrives
  in the same moment another leaves, a USB DAC swapped or a profile switch, is noticed as new.
- **A port that cannot be heard is not chosen**, such as an HDMI output with no monitor on it,
  while anything else of its direction can be; when nothing can be heard FxSound stays where it
  is, so a monitor that wakes simply plays again.
- **Suspend and resume.** Going to sleep mutes both lanes; waking clears their filters and runs
  the device rules again, giving Bluetooth a moment to come back, before the sound returns; should
  the wake-up never be announced, the sound returns after a minute awake. No sleep inhibitor is
  ever held.
- **Every change glides.** Master gain, balance, the effects, the equalizer's bands and filter
  width, the band count, the EQ switch, a preset change, a lane's mute and the microphone's makeup
  gain now move over about 20 ms instead of in one sample, so moving a slider no longer clicks or
  zips. What cannot glide dips: the power button, and on a microphone a preset change or the
  denoiser, the high-pass, the gate, the equalizer, the de-esser or the compressor switched in or
  out, fade the sound out over 10 ms, switch in silence and fade back in over 10 ms. The settled
  sound is the same.
- **The equalizer's curve is the response that plays**, filter width and neighbouring bands adding
  up included, where the Windows build joins the band values with straight lines.
- **The first and last bands turn both ways** on five and ten bands, reaching half a band past the
  old ends (46 Hz and 20 kHz on ten bands), where Windows lets the first only go up and the last
  only down.
- **The band count is yours.** Changing it carries the curve over, and a preset made for another
  count lands on yours, as in the original since 1.2.11 — but by frequency, where the original
  goes by position, so a boost stays where it was and a round trip between counts gives back the
  same curve. Changing the count is not an edit to the preset, and Restore Defaults keeps the
  count and the curve.
- **The window's controls.** Master gain and balance step by 1 dB, so every value the command line
  takes can be set by hand; an effect slider standing between two positions shows the decimal its
  preset stores, and Shift steps one stored value at a time; a press on a thumb or a band's knob
  moves nothing until the pointer does, and one wheel notch is one step; a right-click puts any
  slider back to its default, an effect to 0. The Volume Leveling readout shows a bare number, 1.5
  rather than 1.5 dB, since the setting is a strength, not decibels. With the power off the values
  stay on screen, the sliders greyed as the equalizer is, and a preset can still be picked, from
  the window and the tray. Every title-bar button and the flip say on hover what they do.
- **Presets are harder to lose.** Delete Preset asks first and moves the file, with its unsaved
  edits, to the desktop's trash; unsaved edits are written to disk a minute after the first one;
  Save New Preset also copies a preset with no changes; a rename can change only the letter case.
  Reset presets is offered only while some preset has unsaved changes, asks first, and says what it
  did — unsaved changes discarded, every saved preset kept — where it claimed to have restored the
  factory defaults.
- **Names that travel.** A new preset's name is cut to the 126 bytes a Windows FxSound reads a name
  in (63 Cyrillic letters), a line break or a tab in it becomes a space, and an import of two
  files that come out under one name keeps the first and says it skipped the second.
- **The command line leaves the window alone.** Only `--show`, `--view` and a bare `fxsound` bring
  it up, so a keybind's `--preset=Gaming` changes the preset without pulling FxSound over the
  game, and a line of such options that starts FxSound starts it in the tray. Every option now
  also works when it is what starts FxSound, where band lists, effects and preset commands were
  dropped.
- **The command line says what it will not do.** Two preset options on one line, a band the
  equalizer does not have, a band frequency outside its band's range, an unknown preset and an
  unknown language are errors that say so, where they did nothing, or half of it, without a word.
- **The tray** lists outputs under *Playback Device Select* and microphones under *Recording
  Device Select*, shortens a long device name in its middle rather than cutting it at 30
  characters, and draws its own icon for each state.
- **Languages** are listed by their own names, in alphabetical order after English, and
  `--language` also takes the ISO codes Windows spells its own way (`uk`, `bs`, `nb`, `nn`) and
  locales such as `ru_RU.UTF-8`.
- **Where the window goes.** FxSound quit with its window in the tray starts in the tray again, as
  on Windows. On a desktop with no tray icon the minimise button minimises rather than hides, and
  a start that would have hidden the window brings it up minimised. An FxSound started with no
  display to open a window on — by a D-Bus call through the systemd user unit, say — stays in the
  tray and says so when its window is asked for.
- **Settings files.** One that does not load is moved aside to `settings.toml.bad`, never over an
  earlier one, before the defaults are used; a settings file, `apps.toml` or a preset that is a
  symbolic link, as GNU Stow or chezmoi leave them, stays a link when it is saved, and a link to a
  read-only file is neither written through nor replaced, so every save of that file fails.
- **The light theme** keeps the greyed equalizer and visualizer, the borders, the dividers and the
  Settings tab captions visible, where they came out nearly white on white.
- **The suggested keybindings use Super+Alt**, in the man page, the README and the Hyprland
  example: a compositor binding takes its keys from every application, and the Windows build's
  Ctrl+Shift+Q is how Chromium quits.
- The package descriptions — the `.deb`'s, and the AppStream metainfo GNOME Software and Discover
  show — no longer say a preset voiced on Windows sounds the same here, since this release fixes
  defects of the original DSP, and the metainfo now describes the release itself.
- The Fedora package's `License` tag is taken again from this release's dependency tree: it no
  longer names BlueOak-1.0.0, which only a crate the vendored RNNoise has stopped linking carried.
- The README describes both lanes, per-application presets, the D-Bus interface and a Waybar module
  built on `fxsound --watch --json`, and says that this port is not affiliated with FxSound LLC;
  the manual page's examples name a preset that ships.

### Fixed
- **Bass comes out clean.** The limiter behind Dynamic Boost overshot on the rise of a bass note
  and breathed within each of its cycles; it now holds its gain for 20 ms before letting go. A bass
  tone driven into it had up to 18.6 % distortion with the shipped presets, and has at most
  0.016 % now.
- **Volume Leveling no longer clips the bass.** It took its safety peak from a high-passed side
  chain, so it lifted deep bass and equalizer bass boosts past full scale into a hard clip. It
  also runs at one speed whatever buffer size and rate PipeWire uses, where it sped up when a game
  or a voice chat shrank the buffer; it lifts the subwoofer with the other speakers on 5.1 and
  7.1; and it dips over a couple of milliseconds just before a loud hit instead of stepping down
  10 ms early.
- **Dynamic Boost at 0 lifts nothing.** Loud music was pushed half a decibel into the limiter at 0,
  which is where Flat and the lowest values Windows stores sit. Its loudness is also judged from
  both front channels instead of the left one alone.
- **The limiter turns both sides down together**, so a loud peak on one side no longer drags the
  stereo image towards the other by up to 5.6 dB; on 5.1 and 7.1 each side is linked, and the
  centre and the subwoofer keep their own. The microphone's limiter is linked the same way.
- **Effects and bands start clean.** Switching Ambience, Bass or Fidelity off and on no longer
  replays up to 150 ms of old music or clicks, and a band back from 0 dB, the EQ switch and the
  power button no longer thump with bass heard before they were switched off.
- **The power button and the microphone's presets no longer click.** Under a steady tone, the power
  button stepped the speakers by up to -5 dBFS (high-passed at 2 kHz) for an application that
  stays on FxSound's sink, and a voice preset change or the voice equalizer's switch stepped the
  recording by up to -21 dBFS; now the power button stays at or under -48 dBFS and the voice
  presets under -70 dBFS. An application moved back onto FxSound when the power comes on, in the
  middle of a note, fades in instead of starting at full level after the ring's priming (it
  popped at -5 dBFS), as does any sound after a quarter of a second of digital silence. What is
  left on a power toggle, about -19 to -26 dBFS, is WirePlumber moving the stream between FxSound
  and the device, the same as moving it between two devices without FxSound.
- **Following the system's default device no longer loses FxSound.** Once a device had been
  picked in FxSound, a device picked in the desktop's sound settings moved nothing, and the
  default stayed on it, so every application played past FxSound; now the lane follows the
  desktop's pick and FxSound takes the default back, also when the desktop picks the very device
  FxSound is playing to.
- **An application recording from the default source records FxSound again after the power
  button.** Now and then WirePlumber moved such a recorder from the microphone back onto FxSound
  (Input) and linked it to nothing, and it recorded nothing until the default changed again (3 to
  6 of 9 quick toggles in the live check); FxSound now finds a stream it took over that was left
  unlinked and has WirePlumber link it again within about a second.
- The README and the manual page told a status bar to read a property with `busctl --user
  --auto-start=no get-property`, which starts FxSound anyway (systemd 262's `busctl` honours the
  flag only for `call`); they now read it with `busctl --user --auto-start=no call …
  org.freedesktop.DBus.Properties Get ss org.fxsound.FxSound Power`.
- The terminal and the journal no longer get six lines of the D-Bus library's authentication
  handshake, raw bytes and all, for every desktop notification and every bus connection:
  FxSound logs the bus library's warnings and errors only, unless `RUST_LOG` says otherwise.
- An equalizer band set below 20 Hz, which only a hand-made or imported preset can do, raised the
  whole spectrum by its gain; it now lifts only the deep bass around it.
- The balance on 5.1 and 7.1 turned down only the front speaker of a side; it turns down the whole
  side now, and leaves the centre and the subwoofer alone.
- Ambience's positions 1 to 3 were all but silent; its ten positions now run over the values that
  can be heard.
- The 20-band equalizer's bands were paired up on the Windows ladder, so a broad boost rippled by
  3.9 dB; spaced every half octave they ripple by 1.9 dB.
- The denoiser's delay was reported to PipeWire as 10 ms and is 20 ms, so a recording application
  drifted out of lip sync by the difference; and every preset change rebuilt eight of its network
  states on the audio thread.
- The notice in the window that sixteen code paths had been writing since 0.2.0 is drawn at last.
- The tray had no icon on any packaged install.
- Six microphone strings from 0.3.0 were English in every language. A test now fails if any
  language misses a string.
- A voice preset's master gain or filter width could leak onto the speakers, and saving on a
  microphone could write a `.fac` named after a voice preset.
- A settings file with one error in it was reset to the defaults, and one unreadable voice preset
  hid all of them.
- Picking a preset that does not exist, from the command line, succeeded without doing anything.
- Export wrote a preset's unsaved edits instead of the preset as saved.
- A device picked before its channel count arrived stayed at the wrong width, and a profile switch
  that changed the channel count was not followed.
- A preset 0.3.0 saved under a name with `:`, `?` or another character a file name cannot hold is
  saved to its own file again, and the unsaved edits 0.3.0 kept for it come back.
- A preset named with a line break in it, a pasted `--save_preset` say, was saved as a file that
  could not be read back, picked, renamed or deleted.
- A Windows preset of version 7 or older keeps its equalizer when it is saved again, and a version
  1 file is no longer written back unreadable.
- Changing the number of bands on the speakers marked the preset as changed, and saved the fitted
  curve over it on the way out.
- Enter in the Rename Preset box renamed whichever preset was selected by then.
- `max_user_presets` outside 10–120 was read as 120; it is now held to 10–1000.
- The lines the Windows translation tables leave unclosed, or write without a space after the `=`,
  show translated, as they do on Windows.
- A muted microphone kept the voice chain doing slow arithmetic for as long as it stayed muted.
- After every preset change Dynamic Boost played its full boost for about a second and a half,
  having forgotten how loud the music was; it now keeps listening across the change.
- The lit thumbs of the sliders and of the equalizer were drawn a quarter of their width, and a
  slider's coloured fill ran 8 px past the end of its track.
- A preset name too long for its box lost the mark that says it has unsaved changes; it is
  shortened with an ellipsis now and keeps the mark.
- The question and notice boxes cut their text after one line; they wrap it, so a long translation
  or preset name is shown whole.
- Some of the Settings tabs' captions ran into the divider or were cut off; they now fit whole
  short of it in every language, set a little smaller where a translation is long.
- Export and Import Presets were greyed out while the selected preset had unsaved changes.
- The changelog in Settings > Help showed an empty box for a symbol the window's fonts do not
  have; a test now holds it to the characters they do.
- `packaging/build-tarball.sh` packed whatever binary was left in `target/release`; it now builds
  the tree it sits in first and refuses a binary of another version.
- In the Lite view the hamburger menu lost Export Presets, Import Presets and Theme below the
  window's 189-point edge and was pushed up over the title bar, and the preset and device lists
  showed three rows with a cut edge. The menu now hangs under the hamburger and scrolls inside
  the window, and a list scrolls between the title bar and the window's bottom edge, over its own
  box when there is no room under it. The window does not grow for them: a compositor that draws
  round or behind a window draws round the grown, transparent part too (niri filled it with its
  focus ring's colour), and Hyprland does not let a floating window grow at all.
- On Hyprland the floating window stayed at the size it was started at: flipping between Pro and
  Lite or opening Settings from the Lite view left the view cut off. The window now gives the
  compositor each view's size as its smallest and largest, which Hyprland holds a floating window
  to.
- A long preset list in the Pro view was pushed up over the title bar; it now hangs under its box
  and scrolls there.
- The hamburger menu kept a fixed width, and a long item ran over its edge — German
  "Voreinstellungs-Änderung verwerfen", English "Overwrite Existing Preset - My Preset"; it is as
  wide as its longest item now, and the name field under Save New Preset and Rename Preset shows
  its hint whole.
- A dialog button's label one word too long for it was broken over two lines and out of the button
  (German "Exportieren", Russian "Сохранить" under Export Presets); it is set smaller instead, and
  so are the Import and Export dialogs' headings and Settings > General's hotkey names where a
  translation is long, rather than cut off with an ellipsis.
- The user's presets were sorted in among the unnumbered factory presets, so the list's rule
  between factory and user presets fell among factory ones and the window's list read otherwise
  than the tray's; the user's presets now follow all the factory ones, by name.
- The folder picker for Import Presets was titled in English whatever the window's language.
- A tiling compositor's column narrower than the window (niri's default half-screen one) cut the
  Pro view off on both sides; the window is scaled down to fit instead, and a size asked for while
  scaled no longer comes out scaled too.
- The German and Russian texts FxSound added called a preset "Preset" or "пресет" where the rest
  of the window says "Voreinstellung" or "шаблон", and German Settings > Apps cut "Preset von
  FxSound" to "Preset von FxSo…"; it reads "Wie FxSound".
- Italian and Arabic Settings > Apps cut "FxSound's preset" in the same way ("Preset di
  FxSou…"); they read "Come FxSound" and "قالب FxSound".
- With the name field of Save New Preset or Rename Preset open, the hamburger menu in the Pro
  view kept the height it had without it, and Light was lost below Dark; it now grows to hold the
  field.
- The note under the effect sliders while a microphone is selected ran past the edge of their
  panel in Italian ("Senza effetto su un microfono"); it is set a little smaller where a
  translation would run past it.
- The Russian question before exporting over several existing preset files read "2 файлов
  шаблонов…", the number before a noun it does not agree with; it now gives the number at the end.
- A binary installed under `/usr/local`, as the tarball installs it, took the factory and voice
  presets a distribution package had left under `/usr` before its own, so beside an older package
  it listed that release's copies, older genre voicings among them; each binary now looks under
  its own prefix first.

### Removed
- The tray's *Always On Top* item, which winit cannot honour on Wayland.
- The Windows keys nothing reads — the hotkey chords, the window position, always-on-top and the
  update check — are no longer written to `settings.toml`. An older file that has them still loads.

### Upgrading from 0.3.0
- **A microphone left on comes back beside the speakers.** Settings, presets and unsaved edits
  carry over. If 0.3.0 was left on a microphone, the microphone comes back and the speakers now
  play through FxSound beside it; pick Off in the output picker, or run `fxsound --output=off`, to
  keep FxSound on the microphone alone.
- **Power off takes FxSound out of the path.** 0.3.0 kept every application on FxSound's nodes
  with the effects off. Now, as in the Windows build since 1.2.6, power off hands the session's
  default output and input back to the real devices, applications with a preset of their own
  included, and power on takes them again. An FxSound started with its power off leaves them there.
- **Neither the power button nor the EQ switch moves the level any more.** Master gain and balance
  play whatever either says: switching FxSound off no longer re-centres the balance, and switching
  the equalizer off, which now takes Volume Leveling with it as on Windows, keeps the master gain
  and the balance, which Windows drops.
- **Picking the preset that is already selected changes nothing.** `--preset` with the current
  preset's name, D-Bus `SetPreset` and a lone `--next-preset` on a one-preset list used to reload
  it from disk and throw away the edits since the last autosave; they keep them now, as picking it
  again in the window does. `--undo_preset` reads a preset back from its file.
- **The command line is stricter.** The errors listed under Changed exit with status 2 or 1 where
  0.3.0 carried on; `--next-output` and `--next-input` with no FxSound running are refused rather
  than starting it; and options that set something no longer show the window, so add `--show`
  where a script wants it.
- **The 20-band equalizer's centres moved** to every half octave from 20 Hz to 16 kHz, and its
  captions read 28 Hz, 57 Hz, 1.4 kHz and so on. A 20-band curve on the Windows frequencies, from
  a Windows preset or saved by 0.3.0, is moved onto the new bands band for band as it loads, and
  exported back on the Windows frequencies. The 10- and 31-band equalizers are unchanged.
- **Ambience reads lower on the factory presets.** Its positions now cover only the values that
  can be heard, so a factory preset sounds exactly as it did but shows lower on the slider: a
  stored 64 reads 3.6 instead of 5.
- **An exported `.fac` puts the end bands back in the Windows ranges.** A first band below 62.5 Hz
  or a last band above 16 kHz, which the wheels can now reach, is written at 62.5 Hz or 16 kHz, so
  Windows FxSound reads the file as it always did. That also moves the first band of the port's own
  Trap (50 Hz) and Competitive FPS (60 Hz) in their exports.
- **The sound differs from 0.3.0 and from the Windows build, on purpose.** This release fixes the
  original DSP's defects rather than copying them, so a preset plays close to, not exactly as, it
  did: bass driven into the limiter comes out clean, and loud, finished masters play 1.4–3.5 LU
  quieter because the limiter no longer squeezes the bass into loudness; Dynamic Boost at 0 lifts
  nothing and hears both front channels; the stereo image stays put under limiting; Volume
  Leveling keeps deep bass clean, reacts at one speed and lifts the subwoofer too; a band count
  change keeps the curve by frequency; the balance turns down a whole side on surround; and no
  control clicks when it moves. No shipped preset was re-voiced, and each genre preset still ranks
  where it did for its genre.
- **The volume on `FxSound (Output)` means what it says.** It is applied after the chain now, so
  a turned-down FxSound with Volume Leveling on plays quieter than 0.3.0 did, by up to 8 dB, and it
  is remembered per output device.
- **Delete Preset asks, and moves the preset to the trash** rather than deleting it for good at one
  click; a file manager restores it, unsaved edits and all.
- **FxSound quit with its window in the tray starts in the tray**, from the launcher too; launching
  it again, or `fxsound --show`, brings the window.
- **A stream parked by hand on one of FxSound's per-application nodes**, named like
  `FxSound (Output) · Gaming`, is moved back to where its application's rule puts it; choose an
  application's preset in Settings > Applications instead. A stream moved by hand anywhere else
  stays where you put it, and so does a recorder pointed at such a node's monitor.
- **A settings file linked to a read-only file is no longer saved.** 0.3.0 saved a settings file,
  `apps.toml` or a preset that is a link by replacing the link with a plain file. A link to a
  read-only file, as home-manager's default links into the Nix store are, is now left alone and
  every save of that file fails; link it with home-manager's `mkOutOfStoreSymlink` to let FxSound
  save it.
- **Keybindings.** If you copied the Windows build's chords from an older example, Ctrl+Shift+Q
  among them, move them: see the man page's EXAMPLES.

## [0.3.0] — 2026-09-21

### Added
- **A microphone chain of its own.** A voice runs through denoising, a high-pass, a downward
  expander, the ten-band equalizer, a de-esser, a compressor, makeup gain and a look-ahead
  limiter — a separate path from the music chain, which exists to make music sound bigger and is
  the opposite of what a voice wants. Picking a microphone now runs the voice chain rather than
  applying reverberation and a bass lift to someone's speech.
- **RNNoise**, in front of everything that measures a level. Off unless a preset asks for it. On
  a desk microphone's own floor — hum under hiss — it removes about 44 dB.
- **Voice presets**, in TOML rather than `.fac`: the `.fac` format is a byte-for-byte contract
  with the Windows build and has nowhere to put a gate threshold. The preset picker shows the
  voice set in front of a microphone and the `.fac` set in front of a speaker, and never mixes
  them.
- Presets are remembered **per direction**: a preset chosen for a microphone no longer follows you
  back to your speakers.
- The window says what a microphone does and does not use: the five effect sliders are drawn
  disabled with the reason underneath, the voice chain's stages read out along the bottom of the
  panel, and an equalizer band the device cannot carry is struck through rather than left looking
  live.
- Continuous integration, a release workflow that refuses a tag that disagrees with `Cargo.toml`,
  and two AUR packages.

### Changed
- Every stage now follows the channel layout the device reports instead of assuming the first two
  channels are the front pair. A node's PipeWire registry entry carries no channel count at all —
  it arrives once the node is bound — so before this every device ran as stereo.
- The DSP's latency is published to PipeWire and **kept up to date**: switching the denoiser on
  adds ten milliseconds, and a recording application that was told the old figure drifts out of
  lip sync by exactly that much.
- A capture stream is asked for at 48 kHz whatever the microphone runs at, so that a voice preset
  means one thing on every device.
- Settings and presets are written durably: a temporary file, an fsync, a rename. An interrupted
  save can no longer truncate what was there.
- Twelve of the shipped genre presets were revoiced away from each other, and three new ones
  added: Flat, Laptop & Small Speakers and Competitive FPS.

### Fixed
- Eight presets stored an Ambience value the engine silently ignored — the slider had been moved,
  the file recorded it, and nothing happened.
- Three presets had two equalizer bands one hertz apart, so the pair added and the preset was
  6 dB louder there than it read.
- Nothing non-finite can reach the filters any more, from a device, a corrupt settings file or a
  hand-edited preset. A stage that blows up on its own is reset rather than shipped.
- The audio ring's cushion is sized from the block the consumer actually takes rather than from a
  hard-coded 512, which stops a persistently short consumer clicking every cycle.

## [0.2.0] — 2026-09-14

### Added
- **Input mode.** The device list is split into *Output* and *Input* sections. Picking a
  microphone turns FxSound into a virtual source (`FxSound (Input)`) that becomes the session's
  default microphone; picking an output again reverses it.
- FxSound now becomes the session default output automatically when an output device is chosen,
  and hands the previous default back on exit, on a mode switch, and on `SIGTERM`/`SIGINT`.
- System-visible node names follow the desktop locale (`FxSound (Вывод)` / `FxSound (Ввод)` on a
  Russian desktop).
- The user interface is translated: the Windows build's 28 translation tables are embedded, the
  language follows the desktop session by default, and it can be picked explicitly in Settings.
- The hamburger menu carries the original's items: Save New Preset and Rename Preset with their
  inline name editors, Export and Import Presets, and a Dark/Light theme switch.
- Desktop notifications for preset, output and power changes, honouring *Hide notifications*.
- This changelog, readable from Settings > Help.

### Changed
- Closing the window (the close button, the minimise button, or the compositor's close request
  such as Hyprland's `killactive`) hides FxSound to the system tray; audio keeps processing. Only
  the tray's Exit or `fxsound --quit` quit.
- The window no longer stops answering the compositor when it sits on a hidden workspace: the
  GL surface runs without vsync and the UI paces its own repaints.
- The first effect is labelled *Clarity* and the third *Surround Sound*, as in the current
  Windows build.
- The window scales itself to fit when the compositor makes it larger than its design size
  (fullscreen or maximised), instead of drawing into a corner.
- *Launch on system startup* reflects the real state of the XDG autostart entry.

### Removed
- The Donate button, the Donate menu and tray items, *Check for updates*, *Download Bonus
  Presets*, *Help center* and the inert *Automatic updates* toggle. This fork does not solicit
  money for the upstream developers and never contacts the network.

### Fixed
- Presets were listed by file name (`1`, `2`, …) instead of by the name inside the file.
- No output device was ever accepted: a device whose channel count was not yet known was
  treated as mono and refused, so the engine never started.
- Switching output devices failed with "PipeWire disconnected" because the DSP state was not
  handed back before the new nodes were built.
- The default-device hand-back on exit was queued after the event loop had stopped and never
  reached the server, leaving `default.configured.audio.sink` pointing at a node that no longer
  existed.
- `fxsound --quit` and `fxsound --status` with no running instance started a new one.
- The tray menu went stale: *Always On Top*, modified-preset markers and device names were not
  refreshed.
- The hamburger menu closed on the frame it opened.

## [0.1.0] — 2026-09-13

### Added
- Initial Rust/egui port for Linux: native Wayland window at the original's geometry, PipeWire
  virtual sink with the DSP ported line by line from the original C, factory and bonus presets,
  the Settings pane, a StatusNotifierItem tray, a single-instance control socket for compositor
  keybinds, and an Arch package.
