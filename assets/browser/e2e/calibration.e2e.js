// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb's level and calibration in real engines (design 1.1.0 item 3.10 §4.6 and
// §8.2, fix r-1, r-3, R3-2, V-1, R-1; WP10), with the script's own graph code rendered in an
// OfflineAudioContext (calibration.page.js says how). The stated level and method:
// - calibration: pink noise band-limited to 20 Hz - 20 kHz at −20 dBFS RMS (peaks about 14 dB
//   higher, far under the limiter's −1 dBFS threshold), a dry render (send 0) and a wet render
//   (dry 0) of the same noise, each at least 10 s, the RMS from 5 s on; the wet relative to the
//   dry within [−7.5, −6.5] dB at 10 %, [−4.5, −3.5] dB at 50 % and [−1.5, −0.9] dB at 100 %
//   (the served −0.25 dB capped at −1 dB), at 44.1, 48 and 96 kHz; the script's c within 1 dB of
//   the closed form, as a sanity check only;
// - full scale: no sample above 1.0 at 100 % on a 0 dBFS sine and a 0 dBFS-peak pink noise;
// - the makeup gain undone: a −20 dBFS tone through the dry path and the limiter alone comes out at
//   −21 ± 0.2 dBFS;
// - the room's end: the wet 60 dB down within 0.42 s of a pause or the track's end (0.1 s of a seek
//   or a new source, 0.18 s of a pause played on after 0.1 s), over 2 s in a silence that a playing
//   track has; a new room plays at the old one's level;
// - the limiter's added delay: 6 ± 1 ms.
'use strict';

const { REVERB_AT } = require('./server.js');

const RATES = [44100, 48000, 96000];
const WINDOWS = { 10: [-7.5, -6.5], 50: [-4.5, -3.5], 100: [-1.5, -0.9] };

function served(strength) {
  return Object.assign({}, REVERB_AT[strength], { crossfx_available: true, crossfx_engaged: false });
}
async function calibrationPage(h) {
  const page = await h.page({ copies: 0 });
  await page.goto(h.url('player', 'calibration.html'));
  await page.waitForFunction(() => typeof window.crossfxCalibration === 'object');
  return page;
}
function fixed(value, places) {
  return (value >= 0 ? '+' : '') + value.toFixed(places === undefined ? 2 : places);
}

module.exports = [
  {
    name: 'calibration: the wet relative to the dry at 10, 50 and 100 % and 44.1, 48 and 96 kHz',
    timeoutMs: 900000,
    async run(h) {
      const page = await calibrationPage(h);
      const misses = [];
      for (const rate of RATES) {
        for (const strength of [10, 50, 100]) {
          const r = await page.evaluate(([sampleRate, reverb]) => window.crossfxCalibration.calibrate(sampleRate, reverb),
            [rate, served(strength)]);
          const [low, high] = WINDOWS[strength];
          h.note(rate + ' Hz, ' + strength + ' %: wet - dry ' + fixed(r.ratioDb) + ' dB in [' + low + ', ' + high + ']'
            + '; dry ' + fixed(r.dryDb) + ', wet ' + fixed(r.wetDb) + ' dB re input; c ' + fixed(r.cDb)
            + ' dB (closed form ' + fixed(r.closedFormCDb) + '); trim ' + fixed(r.trimDb) + ' dB; input '
            + fixed(r.inputRmsDb) + ' dBFS RMS, ' + fixed(r.inputPeakDb) + ' dBFS peak; ' + r.seconds.toFixed(2) + ' s');
          if (Math.abs(r.inputRmsDb + 20) > 0.01) misses.push(rate + '/' + strength + ': input not at -20 dBFS RMS');
          if (!(r.ratioDb >= low && r.ratioDb <= high)) {
            misses.push(rate + ' Hz ' + strength + ' %: ' + r.ratioDb.toFixed(2) + ' dB outside [' + low + ', ' + high + ']');
          }
          if (!(Math.abs(r.cDb - r.closedFormCDb) <= 1)) {
            misses.push(rate + ' Hz: c ' + r.cDb.toFixed(2) + ' dB more than 1 dB from the closed form '
              + r.closedFormCDb.toFixed(2));
          }
        }
      }
      h.assert(misses.length === 0, misses.join('; '));
    },
  },
  {
    name: 'level: no sample above 1.0 at 100 % on a 0 dBFS sine and a 0 dBFS-peak pink noise',
    timeoutMs: 300000,
    async run(h) {
      const page = await calibrationPage(h);
      const misses = [];
      for (const rate of RATES) {
        for (const kind of ['sine', 'pink']) {
          const r = await page.evaluate(([sampleRate, reverb, signal]) => window.crossfxCalibration.fullScale(sampleRate,
            reverb, signal), [rate, served(100), kind]);
          h.note(rate + ' Hz, ' + kind + ' (input peak ' + r.inputPeak.toFixed(4) + '): output peak ' + r.peak.toFixed(4));
          if (!(r.peak <= 1)) misses.push(rate + ' Hz ' + kind + ': peak ' + r.peak.toFixed(4));
        }
      }
      h.assert(misses.length === 0, misses.join('; '));
    },
  },
  {
    name: 'room: the tail ends with the sound that fed it, and a silence inside a track keeps it',
    timeoutMs: 600000,
    async run(h) {
      const page = await calibrationPage(h);
      const misses = [];
      const limits = { quiet: [2, 4], pause: [0.3, 0.42], end: [0.3, 0.42], seek: [0, 0.1], source: [0, 0.1], replay: [0.1, 0.18] };
      for (const rate of [44100, 48000]) {
        for (const kind of Object.keys(limits)) {
          const r = await page.evaluate(([sampleRate, reverb, what]) => window.crossfxCalibration.roomEnd(sampleRate, reverb,
            what, false), [rate, served(50), kind]);
          const [low, high] = limits[kind];
          h.note(rate + ' Hz, ' + kind + ': 60 dB down after ' + r.goneS.toFixed(2) + ' s in [' + low + ', ' + high + ']; '
            + fixed(r.firstTenthDb) + ' dB at 0.1 s; rooms opened ' + r.rooms);
          if (!(r.goneS >= low && r.goneS <= high)) misses.push(rate + ' Hz ' + kind + ': ' + r.goneS.toFixed(2) + ' s');
        }
      }
      for (const kind of ['quiet', 'pause', 'seek']) {
        const r = await page.evaluate(([reverb, what]) => window.crossfxCalibration.roomEnd(48000, reverb, what, true),
          [served(50), kind]);
        h.note(kind + ', then the same noise again: ' + fixed(r.againDb) + ' dB against the first time');
        if (!(Math.abs(r.againDb) <= 0.5)) misses.push(kind + ' again: ' + r.againDb.toFixed(2) + ' dB');
      }
      h.assert(misses.length === 0, misses.join('; '));
    },
  },
  {
    name: 'limiter: the makeup gain undone (-21 +/- 0.2 dBFS) and 6 +/- 1 ms of added delay',
    timeoutMs: 120000,
    async run(h) {
      const page = await calibrationPage(h);
      const misses = [];
      for (const rate of RATES) {
        const m = await page.evaluate(([sampleRate, reverb]) => window.crossfxCalibration.makeup(sampleRate, reverb),
          [rate, served(50)]);
        const d = await page.evaluate(([sampleRate, reverb]) => window.crossfxCalibration.limiterDelay(sampleRate, reverb),
          [rate, served(50)]);
        h.note(rate + ' Hz: -20 dBFS tone out at ' + fixed(m.outDb) + ' dBFS (trim ' + fixed(m.trimDb) + ' dB); delay '
          + d.ms.toFixed(2) + ' ms');
        if (!(Math.abs(m.outDb + 21) <= 0.2)) misses.push(rate + ' Hz: ' + m.outDb.toFixed(2) + ' dBFS, not -21 +/- 0.2');
        if (!(Math.abs(d.ms - 6) <= 1)) misses.push(rate + ' Hz: delay ' + d.ms.toFixed(2) + ' ms, not 6 +/- 1');
      }
      h.assert(misses.length === 0, misses.join('; '));
    },
  },
];
