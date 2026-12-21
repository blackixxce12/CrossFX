# Roadmap

What is planned for CrossFX 1.2, and what may come after it. It is a plan, not a promise: there are
no dates, and something that turns out not to work well is changed or left out. What has already
changed is in [CHANGELOG.md](CHANGELOG.md). Wishes and ideas are welcome as
[issues](https://github.com/blackixxce12/CrossFX/issues).

## CrossFX 1.2

### Assistant (MCP)

CrossFX 1.2 includes an opt-in bridge for AI assistants that speak the Model Context Protocol:
`crossfx --mcp` is a local stdio server that reaches the running CrossFX over its protected
control channel, with no network port or token. It is off by default under Settings > Assistant
(MCP). Its eleven tools read and adjust the output lane (speakers) and can lower freely; raises
are capped per call and never above the level the user set in CrossFX, with the ceiling kept only
in memory. The microphone's devices, settings and data are not exposed, while the power switch is
global and also turns microphone processing on or off. Device and program names shown to the
assistant are sent to its service, which the pane warns about directly.

### APO: the effect right on your speakers (Windows 11)

Today CrossFX takes the sound from a virtual device, processes it and plays it to your speakers. In
1.2 it can work as an effect inside Windows' own audio engine instead, on the speakers or headphones
themselves.

- The sound output needs neither a driver nor a virtual cable. Your speakers stay the default
  device, and Windows' volume slider is simply theirs.
- The sound is processed at the rate your device is set to. The virtual device stops at 48 kHz.
- There are no two devices whose clocks have to be matched, and less delay.

What it will not do: it needs Windows 11, it cannot tell applications apart, and a program that
takes the device for itself (exclusive mode) plays past it. The effect is not signed, so where Smart
App Control blocks it, CrossFX goes on with the driver or a cable.

The driver stays the first choice where it is installed. The effect steps in where there is none,
and you can choose it yourself in Settings > Experimental. First tests on one PC went well; the
render effect and the microphone effect below are built for 1.2.0, with the live checks before the
release still to pass.

- **A microphone without a cable in APO mode.** On Windows 11, without a virtual cable, CrossFX's
  own microphone effect ("CrossFX microphone") runs in Windows' audio engine on one selected
  hardware microphone without its maker's own effects: voice chain and echo cancellation on the
  reference Windows chooses (read-only "Chosen by Windows"), RAW apps bypass it where supported,
  Voice Clarity is likely off while it is set up and returns when the effect is removed, and the
  effect is removed automatically within about a minute once the microphone is no longer due.
  Calibration works in this path through a temporary capture-only measurement stream. PC sound
  along with the microphone still needs the virtual-cable path. The capture release-gate rows
  (M1, M4, M7, M8, M9) await the product live check on the owner's PC.

### Your PC's sound along with the microphone

Some programs share your screen without its sound: Telegram Desktop does in one-to-one calls on
Windows. CrossFX will be able to add what your programs play to the processed microphone, so that
the other side hears the game or the video as well as your voice, and never themselves. In the
capture APO path this needs the cable/lane path (the capture effect has no output mix point), so
the microphone path reports `pc_sound_in_mic` and a cable is required while the feature is on.

### Preset by application on Windows

On Linux a game, a browser and a player can each have a preset of their own at the same time.
Windows gives CrossFX one sound for all programs, so CrossFX 1.2 brings **Preset by application**:
one output preset at a time follows the application in charge and applies to everything CrossFX
processes. Settings > Applications lists the applications heard, each with an output preset combo;
a rule acts at once when changed, a hand pick while a rule is in force plays as an override with
notice W4, and an automatic switch while sound plays glides for 1 second. The preset box shows
`Gaming · Battlefield 6` with tooltip W3, the tray adds `preset · application`, and the sound mode
selector says **One at a time** (W7) and **The application's preset applies to all the sound** (W8).
`--app-preset`, `--list-apps`, `--status` (`output.app_rule`, `apps[].routed.output`) and
`--watch` work on Windows; `--app-input-preset` is refused there, programs that share one executable
are one application, and APO mode has no application presets (the virtual-device modes do). The
chooser's timings — window in front for 3 s, established after 5 s, 0.5/10/30 s releases — are
initial values; the live checks on a real PC (design §11) are still pending.

### More calibration

Shipped in CrossFX 1.2.0: manual speaker delays (0–20 ms, with latency note) and microphone
measurement of relative channel level/arrival delay plus five-position room bass cuts (30–300 Hz,
up to six cuts, cuts only). The limits are documented in README and ARCHITECTURE: separate speakers
only, no headphones, RAW microphone required on Windows, APO mode has no calibration in 1.2.0, no
dips boosted, no subwoofer arrival measurement by microphone and no full-range microphone
correction without a calibrated microphone file.

Left for later: a hearing test (K4), a calibrated-microphone-file importer for full-range
correction, the AutoEq database download, and subwoofer alignment.

### A newer driver

A newer build of FxSound LLC's driver once there is a signed one, with what was reported in
[#10](https://github.com/fxsound2/fxsound-driver/issues/10) and
[#12](https://github.com/fxsound2/fxsound-driver/issues/12).

## A driver of our own: wanted most, and in need of a signature

If it could be had, this would come before everything above: CrossFX's own virtual speakers and its
own virtual microphone. It would need neither FxSound LLC's driver nor VB-CABLE, and calls and
recordings would simply choose the CrossFX microphone.

What stands in the way is not the code but the signature. Windows loads a new driver only if
Microsoft has signed it, and Microsoft does that for companies registered in its hardware program.
There is no company behind CrossFX, so it takes an organisation that would review the driver and
have it signed. If yours could, please open an
[issue](https://github.com/blackixxce12/CrossFX/issues).

The other way leads through FxSound LLC's driver, which is open source too. A steadier clock
([#12](https://github.com/fxsound2/fxsound-driver/issues/12)) and rates above 48 kHz
([#8](https://github.com/fxsound2/fxsound-driver/pull/8), by another contributor) have been proposed
there already, and a virtual microphone could be next.

## Later, perhaps

- A microphone without VB-CABLE, as a virtual USB microphone over the open-source
  [usbip-win2](https://github.com/vadimgrn/usbip-win2), whose driver Microsoft has signed. We are
  waiting for a release without the crash reported in
  [#208](https://github.com/vadimgrn/usbip-win2/issues/208).
- Right-to-left text for Arabic and Persian, once the toolkit CrossFX is drawn with supports it.
- Signed installers, so that Windows does not warn about them.
