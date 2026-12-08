# Roadmap

What is planned for CrossFX 1.1.3 and 1.2, and what may come after them. It is a plan, not a
promise: there are no dates, and something that turns out not to work well is changed or left out.
What has already changed is in [CHANGELOG.md](CHANGELOG.md). Wishes and ideas are welcome as
[issues](https://github.com/blackixxce12/CrossFX/issues).

## CrossFX 1.1.3

If APO, the main thing in 1.2, is ready by the time all this is, there will be no 1.1.3: everything
comes out together as 1.2.

### Soft stops

When you seek, pause or reload a page, a browser may cut the sound off in the middle of a wave, and
that is heard as a click. CrossFX will let the sound die away in a few milliseconds and begin the
next one without a jump.

### Small faults of 1.1.2 on Windows

- Settings > Audio: while no virtual cable is installed and a device is quiet or leveled, the list
  of devices is too short, and its second row lies over the text about the volume.
- After "Level" and then "Stop" for one device, Windows' slider can go down by itself when the sound
  moves on to another one, for example from 100 % to 42 %. It never goes up. Until this is fixed,
  set the slider again once; it stays where you put it.
- A microphone can be picked while no virtual cable is installed. CrossFX then records nothing and
  says that a cable is missing, but the list shows the microphone as if it were in use. It will stay
  at Off until there is a cable.

### "Level" always in its place

Settings > Audio on Windows will always have the row with the button "Level". Where there is nothing
to level, the button is grey and the row says why.

### Presets for applications on Windows

On Linux a game, a browser and a player can each have a preset of their own at the same time.
Windows gives CrossFX one sound for all programs, so there it starts with one preset at a time that
follows the program you are listening to.

### Calibration for speakers and headphones

- A check of every channel with a test tone, and its level and balance set for each device.
- Correction profiles for headphones from a public collection of measurements, if its licence allows
  it.
- With a microphone: the level and delay of each speaker, and the room's boom in the bass.

### Smaller things

- The rest of the improvements to the microphone calibration that 1.1.2 began.
- A smoother visualizer. In our [comparison](docs/1.1.1-comparison.md) its slowest frames took
  longer than the original's.
- The language chosen from a list.
- A review of the whole code, not only of what a version changes, and the small faults that have
  been waiting in our lists.

## CrossFX 1.2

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
and you can choose it yourself in Settings > Experimental. First tests on one PC went well; the mode
itself is still to be built.

### Your PC's sound along with the microphone

Some programs share your screen without its sound: Telegram Desktop does in one-to-one calls on
Windows. CrossFX will be able to add what your programs play to the processed microphone, so that
the other side hears the game or the video as well as your voice, and never themselves.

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
