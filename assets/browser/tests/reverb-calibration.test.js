// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb's calibration arithmetic, proven here before CI renders it in the engines
// (design §4.6 and §8.2; CI run 47648934265, where both engines put the wet at -0.85 dB and
// -0.80 dB relative to the dry at 100 % at 48 and 96 kHz, over the -1 dB cap, and 0.4 dB lower
// at 44.1 kHz than elsewhere). The wet path the script builds is rendered here in the time domain,
// independently of the script's own band sums, as calibration.page.js renders it in an
// OfflineAudioContext: the same pink noise (20 Hz - 20 kHz, -20 dBFS RMS, a power-of-two length
// of at least 10 s, RMS from 5 s on), the specification's high-pass biquad with the node's own
// frequency and Q (in dB), the pre-delay as the engines' delay line reads it (linear
// interpolation at delayTime x rate, delayTime a float32), the script's two-channel impulse, its
// c and its wet gain. The wet relative to the dry must fall in the design's windows and, as the
// model is exact, within 0.05 dB of the served level. Also: the pre-delay is a whole number of
// samples at every rate, and the ceiling after the limiter holds every sample at or under 1.0.

var CALIBRATION_AT_100 = { strength: 100, pre_ms: 25, hp_hz: 180, damp_hz: 9198, rt60_s: 3.46, wet_db: -0.25 };
var CALIBRATION_AT_10 = { strength: 10, pre_ms: 25, hp_hz: 180, damp_hz: 9198, rt60_s: 2.19, wet_db: -7 };

function calFft(re, im, inverse) {
  var n = re.length;
  for (var i = 1, j = 0; i < n; i++) {
    var bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) {
      var tr = re[i];
      re[i] = re[j];
      re[j] = tr;
      var ti = im[i];
      im[i] = im[j];
      im[j] = ti;
    }
  }
  for (var len = 2; len <= n; len <<= 1) {
    var half = len >> 1;
    var angle = (inverse ? 2 : -2) * Math.PI / len;
    var wr = Math.cos(angle);
    var wi = Math.sin(angle);
    for (var s0 = 0; s0 < n; s0 += len) {
      var cr = 1;
      var ci = 0;
      for (var k = 0; k < half; k++) {
        var s = s0 + k;
        var t = s + half;
        var br = re[t] * cr - im[t] * ci;
        var bi = re[t] * ci + im[t] * cr;
        re[t] = re[s] - br;
        im[t] = im[s] - bi;
        re[s] += br;
        im[s] += bi;
        var nr = cr * wr - ci * wi;
        ci = cr * wi + ci * wr;
        cr = nr;
      }
    }
  }
}

// calibration.page.js's pink noise, scaled to -20 dBFS RMS, as float32 samples.
function calPink(rate) {
  var n = 1;
  while (n < rate * 10) n *= 2;
  var re = new Float64Array(n);
  var im = new Float64Array(n);
  var x = 0x2545f491;
  for (var k = 1; k < n / 2; k++) {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    var phase = 2 * Math.PI * ((x >>> 0) / 4294967296);
    var f = k * rate / n;
    if (f < 20 || f > 20000) continue;
    var m = 1 / Math.sqrt(f);
    re[k] = m * Math.cos(phase);
    im[k] = m * Math.sin(phase);
    re[n - k] = re[k];
    im[n - k] = -im[k];
  }
  calFft(re, im, true);
  var out = new Float64Array(n);
  var sum = 0;
  for (var i = 0; i < n; i++) {
    out[i] = Math.fround(re[i]);
    sum += out[i] * out[i];
  }
  var g = 0.1 / Math.sqrt(sum / n);
  for (var j = 0; j < n; j++) out[j] = Math.fround(out[j] * g);
  return out;
}

// The specification's high-pass biquad (Q in dB), in the time domain.
function calHighpass(input, hz, qDb, rate) {
  var w0 = 2 * Math.PI * hz / rate;
  var cos0 = Math.cos(w0);
  var alpha = Math.sin(w0) / (2 * Math.pow(10, qDb / 20));
  var a0 = 1 + alpha;
  var b0 = (1 + cos0) / 2 / a0;
  var b1 = -(1 + cos0) / a0;
  var b2 = b0;
  var a1 = -2 * cos0 / a0;
  var a2 = (1 - alpha) / a0;
  var out = new Float64Array(input.length);
  var x1 = 0;
  var x2 = 0;
  var y1 = 0;
  var y2 = 0;
  for (var n = 0; n < input.length; n++) {
    var y = b0 * input[n] + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
    x2 = x1;
    x1 = input[n];
    y2 = y1;
    y1 = y;
    out[n] = y;
  }
  return out;
}

// A delay line read as the engines read it: `frames` = delayTime x rate, linear interpolation.
function calDelay(input, frames) {
  var whole = Math.floor(frames);
  var frac = frames - whole;
  var out = new Float64Array(input.length);
  for (var n = 0; n < input.length; n++) {
    var a = n - whole >= 0 ? input[n - whole] : 0;
    var b = n - whole - 1 >= 0 ? input[n - whole - 1] : 0;
    out[n] = (1 - frac) * a + frac * b;
  }
  return out;
}

// The mean power from `from` on of input * left and input * right (linear convolution), in one
// complex FFT: input (real) times left + j right.
function calConvolvedPower(input, left, right, from) {
  var n = 1;
  while (n < input.length + left.length) n *= 2;
  var xr = new Float64Array(n);
  var xi = new Float64Array(n);
  var hr = new Float64Array(n);
  var hi = new Float64Array(n);
  xr.set(input);
  for (var i = 0; i < left.length; i++) {
    hr[i] = left[i];
    hi[i] = right[i];
  }
  calFft(xr, xi, false);
  calFft(hr, hi, false);
  for (var k = 0; k < n; k++) {
    var r = xr[k] * hr[k] - xi[k] * hi[k];
    var m = xr[k] * hi[k] + xi[k] * hr[k];
    xr[k] = r;
    xi[k] = m;
  }
  calFft(xr, xi, true);
  var sum = 0;
  for (var j = from; j < input.length; j++) sum += (xr[j] / n) * (xr[j] / n) + (xi[j] / n) * (xi[j] / n);
  return sum / (2 * (input.length - from));
}

// The wet relative to the dry (dB) of the script's bus at `rate` serving `reverb`.
function calibratedRatio(rate, reverb) {
  var t = reverbBoot({ audio: { sampleRate: rate }, reverb: reverb });
  playBlob(t);
  t.clock.advance(1200);
  var bus = t.cf.debug().audio.bus;
  assert(bus !== null && bus.convolvers.length === 1, rate + ': one convolver on the bus');
  var entry = bus.convolvers[0];
  var input = calPink(rate);
  var from = Math.round(5 * rate);
  var inputPower = 0;
  for (var i = from; i < input.length; i++) inputPower += input[i] * input[i];
  inputPower /= input.length - from;
  var shaped = calHighpass(input, bus.hp.frequency.value, bus.hp.Q.value, rate);
  var delayed = calDelay(shaped, Math.fround(bus.pre.delayTime.value) * rate);
  var buffer = entry.node.buffer;
  var wetGain = entry.gain * bus.wet.gain.value;
  var wetPower = calConvolvedPower(delayed, buffer.getChannelData(0), buffer.getChannelData(1), from) * wetGain * wetGain;
  var dryPower = inputPower * Math.pow(10, -2 / 20);
  return { ratioDb: 10 * Math.log10(wetPower / dryPower), cDb: 20 * Math.log10(entry.gain) };
}

test('reverb calibration: the wet relative to the dry on pink noise in the design\'s windows at 44.1, 48 and 96 kHz', function () {
  var cases = [
    [44100, CALIBRATION_AT_100, -1, [-1.5, -0.9]],
    [48000, CALIBRATION_AT_100, -1, [-1.5, -0.9]],
    [96000, CALIBRATION_AT_100, -1, [-1.5, -0.9]],
    [44100, CALIBRATION_AT_10, -7, [-7.5, -6.5]],
    [96000, CALIBRATION_AT_10, -7, [-7.5, -6.5]],
  ];
  var misses = [];
  cases.forEach(function (c) {
    var r = calibratedRatio(c[0], c[1]);
    var line = c[0] + ' Hz, ' + c[1].strength + ' %: ' + r.ratioDb.toFixed(3) + ' dB (c ' + r.cDb.toFixed(3) + ' dB)';
    if (!(r.ratioDb >= c[3][0] && r.ratioDb <= c[3][1])) misses.push(line + ' outside [' + c[3] + ']');
    else if (!(Math.abs(r.ratioDb - c[2]) <= 0.05)) misses.push(line + ' more than 0.05 dB from ' + c[2]);
  });
  assert(misses.length === 0, misses.join('; '));
});

test('reverb calibration: the pre-delay is a whole number of samples at every rate, built and changed', function () {
  [22050, 44100, 48000, 88200, 96000].forEach(function (rate) {
    [20, 22.7, 25, 27.31, 30].forEach(function (preMs) {
      var t = reverbBoot({ audio: { sampleRate: rate }, reverb: { pre_ms: preMs } });
      playBlob(t);
      t.clock.advance(600);
      var bus = t.cf.debug().audio.bus;
      var frames = Math.fround(bus.pre.delayTime.value) * rate;
      assert(Math.abs(frames - Math.round(frames)) < 1e-3, rate + ' Hz, ' + preMs + ' ms: ' + frames + ' frames');
      assert(Math.abs(Math.round(frames) - preMs * rate / 1000) <= 0.5, rate + '/' + preMs + ': the nearest sample');
    });
    // A new pre_ms glides to a whole number of samples too.
    var t2 = reverbBoot({ audio: { sampleRate: rate } });
    playBlob(t2);
    t2.clock.advance(600);
    serve(t2, { reverb: { pre_ms: 22.7 } });
    t2.clock.advance(1200);
    var target = t2.cf.debug().audio.bus.pre.delayTime.target;
    var at = Math.fround(target) * rate;
    assert(Math.abs(at - Math.round(at)) < 1e-3, rate + ' Hz: the glide to 22.7 ms ends at ' + at + ' frames');
  });
});

// The specification's WaveShaperNode (no oversampling) on a curve of N values: v = (N - 1)(x + 1)
// / 2; under 0 the first value, at or over N - 1 the last, else linear between the two around v.
function waveShaped(curve, x) {
  var v = (curve.length - 1) * (x + 1) / 2;
  if (v < 0) return curve[0];
  if (v >= curve.length - 1) return curve[curve.length - 1];
  var k = Math.floor(v);
  var f = v - k;
  return (1 - f) * curve[k] + f * curve[k + 1];
}

test('reverb calibration: the ceiling passes every sample under full scale and holds the rest at 1.0', function () {
  var t = reverbBoot();
  playBlob(t);
  t.clock.advance(600);
  var bus = t.cf.debug().audio.bus;
  var curve = bus.ceiling.curve;
  assert(curve !== null && curve.length === 2, 'a curve of two values');
  assert.equal(bus.ceiling.oversample, 'none', 'no oversampling, no added delay');
  [-1, -0.5, -0.0001, 0, 1e-7, 0.25, 0.9924, 1].forEach(function (x) {
    assert(Math.abs(waveShaped(curve, x) - x) < 1e-6, x + ' passes as it is: ' + waveShaped(curve, x));
  });
  [1.0076, 1.5, 7, -1.0076, -3].forEach(function (x) {
    assert.equal(waveShaped(curve, x), x > 0 ? 1 : -1, x + ' is held at full scale');
  });
});

// ------------------------------------------------------------------ the cost of a build
// A build's band sums (impulseBands) once ran a plain radix-2 FFT of the impulse's two channels
// on the page's main thread, with its twiddles from Math.cos and Math.sin at every stage and
// index, its bins put in order by a swap pass and each one's band found by a logarithm: 150 ms
// at 96 kHz for rt60 3.46 s, 360 ms for 5 s, a second at 192 kHz (CI run 47648934265's fix
// round 2, calib-fft-main-thread-cost). Below, that algorithm is the reference. The script's own
// sums must equal it at every length, and must cost a fraction of it: counted in the calls it
// makes, which no machine changes, and timed against it in the same process, which any machine
// scales alike.
var calReferenceBands = (function () {
  'use strict';
  // The natives are taken once, as the script takes its own: a lookup of `Math` in the global
  // scope of a test context costs more than the arithmetic.
  var cos = Math.cos;
  var sin = Math.sin;
  var log = Math.log;
  var floor = Math.floor;
  var PI = Math.PI;
  function fft(re, im) {
    var n = re.length;
    for (var i = 1, j = 0; i < n; i++) {
      var bit = n >> 1;
      for (; j & bit; bit >>= 1) j ^= bit;
      j ^= bit;
      if (i < j) {
        var tr = re[i];
        re[i] = re[j];
        re[j] = tr;
        var ti = im[i];
        im[i] = im[j];
        im[j] = ti;
      }
    }
    for (var len = 2; len <= n; len <<= 1) {
      var half = len >> 1;
      var angle = -2 * PI / len;
      for (var k = 0; k < half; k++) {
        var cr = cos(angle * k);
        var ci = sin(angle * k);
        for (var s = k; s < n; s += len) {
          var t = s + half;
          var br = re[t] * cr - im[t] * ci;
          var bi = re[t] * ci + im[t] * cr;
          re[t] = re[s] - br;
          im[t] = im[s] - bi;
          re[s] += br;
          im[s] += bi;
        }
      }
    }
  }
  // The pink-weighted band sums of the impulse as the first version took them: both channels in
  // one FFT, left as the real part and right as the imaginary, each bin of 20 Hz - 20 kHz under
  // Nyquist adding its two channels' mean power over f to the log band (200 of them) it falls in.
  return function (left, right, rate) {
    var n = 1;
    while (n < left.length) n *= 2;
    var re = new Float64Array(n);
    var im = new Float64Array(n);
    for (var i = 0; i < left.length; i++) {
      re[i] = left[i];
      im[i] = right[i];
    }
    fft(re, im);
    var energy = new Float64Array(200);
    var span = log(20000 / 20);
    var weight = 0;
    for (var k = 1; k < n / 2; k++) {
      var f = k * rate / n;
      if (f < 20 || f > 20000) continue;
      var lr = (re[k] + re[n - k]) / 2;
      var li = (im[k] - im[n - k]) / 2;
      var rr = (im[k] + im[n - k]) / 2;
      var ri = (re[n - k] - re[k]) / 2;
      var band = floor(200 * log(f / 20) / span);
      if (band >= 200) band = 199;
      if (band < 0) band = 0;
      energy[band] += (lr * lr + li * li + rr * rr + ri * ri) / 2 / f;
      weight += 1 / f;
    }
    return { energy: energy, weight: weight };
  };
})();

// A build at `rate` for `rt60`: the page, its play, the bus and the one convolver.
function costBuild(rate, rt60) {
  var t = reverbBoot({ audio: { sampleRate: rate }, reverb: { rt60_s: rt60 } });
  playBlob(t);
  t.clock.advance(1200);
  var bus = t.cf.debug().audio.bus;
  assert(bus !== null && bus.convolvers.length === 1, rate + ': one convolver on the bus');
  return bus.convolvers[0];
}

test('reverb cost: the band sums equal the straightforward transform\'s at every length, odd and even in stages', function () {
  // FFT lengths 2^14 .. 2^19: 8 kHz 1 s, 16 kHz 1 s, 22.05 kHz 2.7 s, 44.1 kHz 2.7 s, 48 kHz 3.46 s, 96 kHz 3.46 s.
  var cases = [[8000, 1], [16000, 1], [22050, 2.7], [44100, 2.7], [48000, 3.46], [96000, 3.46]];
  var misses = [];
  cases.forEach(function (c) {
    var entry = costBuild(c[0], c[1]);
    var buffer = entry.node.buffer;
    var ref = calReferenceBands(buffer.getChannelData(0), buffer.getChannelData(1), c[0]);
    var label = c[0] + ' Hz, rt60 ' + c[1] + ' s';
    var got = entry.bands;
    if (!(got.energy.length === 200)) misses.push(label + ': ' + got.energy.length + ' bands');
    if (!(Math.abs(got.weight - ref.weight) <= 1e-12 * ref.weight)) {
      misses.push(label + ': weight ' + got.weight + ', the reference ' + ref.weight);
    }
    var worst = 0;
    var at = -1;
    for (var i = 0; i < 200; i++) {
      var miss = Math.abs(got.energy[i] - ref.energy[i]) / (ref.energy[i] > 0 ? ref.energy[i] : 1);
      if (!(miss <= worst)) {
        worst = miss;
        at = i;
      }
    }
    if (!(worst <= 1e-9)) misses.push(label + ': band ' + at + ' is ' + got.energy[at] + ', the reference ' + ref.energy[at]);
  });
  assert(misses.length === 0, misses.join('; '));
});

test('reverb cost: a build at 96 kHz takes its twiddles from a table and its bands from a lookup, not a call per stage, index and bin', function () {
  var saved = { cos: Math.cos, sin: Math.sin, log: Math.log };
  var counts = { cos: 0, sin: 0, log: 0 };
  Object.keys(saved).forEach(function (name) {
    Math[name] = function (x) {
      counts[name]++;
      return saved[name](x);
    };
  });
  try {
    costBuild(96000, 3.46);
  } finally {
    Object.keys(saved).forEach(function (name) {
      Math[name] = saved[name];
    });
  }
  // The FFT is 2^19 long. One Math.cos and one Math.sin for each of n - 1 twiddles (a stage's
  // each index) was over a million calls, a Math.log for each of the 109 thousand bins in
  // the band another; now an eighth of the circle, and a handful.
  var n = 524288;
  var trig = counts.cos + counts.sin;
  assert(trig <= n / 2, trig + ' calls of Math.cos and Math.sin, at most ' + n / 2 + ' allowed');
  assert(counts.log <= 1000, counts.log + ' calls of Math.log, at most 1000 allowed');
});

test('reverb cost: a build at 96 kHz, the impulse and the sums, takes under half of the straightforward transform alone', function () {
  var script = Infinity;
  var reference = Infinity;
  for (var i = 0; i < 3 || (i < 15 && script > 0.5 * reference); i++) {
    var t0 = Date.now();
    var entry = costBuild(96000, 3.46);
    script = Math.min(script, Date.now() - t0);
    var buffer = entry.node.buffer;
    t0 = Date.now();
    calReferenceBands(buffer.getChannelData(0), buffer.getChannelData(1), 96000);
    reference = Math.min(reference, Date.now() - t0);
  }
  // About 30 ms against 150 on a development PC, the first version's build about as long as
  // the reference. The best of three of each, so a busy moment does not decide it, and both in
  // this process, so a slow machine slows both. More rounds, up to fifteen, where three are not
  // enough: a shared runner is busy for longer than a moment, and the engine compiles the build
  // only once it has seen it a few times.
  assert(script <= 0.5 * reference, 'a build takes ' + script + ' ms, the straightforward sums alone ' + reference + ' ms');
});
