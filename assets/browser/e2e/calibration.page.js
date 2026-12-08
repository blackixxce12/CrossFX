// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb's level and calibration renders (design 1.1.0 item 3.10 §4.6 and §8.2, fix
// r-1, r-3, R3-2, V-1; WP10), run by calibration.e2e.js in each engine. A plain page script,
// loaded after the unfilled template, harness.js and fakes.js (pages/calibration.html).
//
// The method: the script's own graph code, rendered in an OfflineAudioContext. The script runs
// as in the in-house tests (fakes.js: a fake page, clock and CrossFX serving Slowed + Reverb), but
// its window's AudioContext is a constructor that returns a real OfflineAudioContext of the
// engine, reporting `running` (an offline context is `suspended` until it renders), whose
// createMediaElementSource() returns a buffer source playing the test signal. The script then
// builds its real bus in it: high-pass, pre-delay, its impulse in a ConvolverNode with its band
// correction c, the wet gain, the sum, the DynamicsCompressorNode limiter, its trim and the ceiling; and
// routes the element through its real direct, dry and send gains. Before the render the
// element's three gains are pinned to the values of the case (their ramps cancelled), so that a
// render starts in the steady state:
// - the reverb state: direct 0, dry −1 dB (the script's DRY_DB), send 1;
// - the dry render: send 0; the wet render: dry 0 (two separate renders of the same noise);
// - the makeup check: the dry path alone, the wet bus's gain at 0 as well.
// Everything else (the bus, the impulse, c, the limiter, the trim) is the script's.
(function () {
  'use strict';

  var DRY_GAIN = Math.pow(10, -1 / 20);
  var NOISE_SEED = 0x2545f491;

  function dB(power) {
    return 10 * Math.log10(power);
  }

  // xorshift32, as the script's own impulse noise.
  function random(seed) {
    var x = seed | 0 || 1;
    return function () {
      x ^= x << 13;
      x ^= x >>> 17;
      x ^= x << 5;
      return (x >>> 0) / 4294967296;
    };
  }

  // An in-place iterative radix-2 FFT; `inverse` without the 1/n (the noise is scaled after).
  function fft(re, im, inverse) {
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
      var angle = (inverse ? 2 : -2) * Math.PI / len;
      var half = len >> 1;
      for (var k = 0; k < half; k++) {
        var cr = Math.cos(angle * k);
        var ci = Math.sin(angle * k);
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

  // Pink noise band-limited to 20 Hz - 20 kHz, the band of the script's P (§4.6), at any rate:
  // |X(f)| proportional to f^(-1/2) inside the band and 0 outside, random phases, made by an
  // inverse FFT of a power-of-two length of at least `minSeconds`. The same seed gives the same
  // noise, so the dry and the wet renders hear the same signal.
  function pinkNoise(rate, minSeconds, seed) {
    var n = 1;
    while (n < rate * minSeconds) n *= 2;
    var re = new Float64Array(n);
    var im = new Float64Array(n);
    var next = random(seed);
    for (var k = 1; k < n / 2; k++) {
      var f = k * rate / n;
      var phase = 2 * Math.PI * next();
      if (f < 20 || f > 20000) continue;
      var magnitude = 1 / Math.sqrt(f);
      re[k] = magnitude * Math.cos(phase);
      im[k] = magnitude * Math.sin(phase);
      re[n - k] = re[k];
      im[n - k] = -im[k];
    }
    fft(re, im, true);
    var out = new Float32Array(n);
    for (var i = 0; i < n; i++) out[i] = re[i];
    return out;
  }
  function rmsOf(signal) {
    var sum = 0;
    for (var i = 0; i < signal.length; i++) sum += signal[i] * signal[i];
    return Math.sqrt(sum / signal.length);
  }
  function peakOf(signal) {
    var peak = 0;
    for (var i = 0; i < signal.length; i++) {
      var a = Math.abs(signal[i]);
      if (a > peak) peak = a;
    }
    return peak;
  }
  function scaled(signal, factor) {
    var out = new Float32Array(signal.length);
    for (var i = 0; i < signal.length; i++) out[i] = signal[i] * factor;
    return out;
  }
  function sine(rate, frames, hz, amplitude) {
    var out = new Float32Array(frames);
    for (var n = 0; n < frames; n++) out[n] = amplitude * Math.sin(2 * Math.PI * hz * n / rate);
    return out;
  }

  // The window's AudioContext for one render: a real OfflineAudioContext of `frames` stereo
  // frames at `rate`, `running` to the script, whose element source plays `input` (mono).
  function offlineAudio(rate, frames, input) {
    var made = { context: null };
    function AudioContext() {
      var ctx = new OfflineAudioContext({ numberOfChannels: 2, length: frames, sampleRate: rate });
      Object.defineProperty(ctx, 'state', {
        configurable: true,
        get: function () {
          return 'running';
        },
      });
      ctx.createMediaElementSource = function () {
        var buffer = ctx.createBuffer(1, input.length, rate);
        buffer.copyToChannel(input, 0);
        var node = ctx.createBufferSource();
        node.buffer = buffer;
        node.start(0);
        return node;
      };
      made.context = ctx;
      return ctx;
    }
    return { Ctor: AudioContext, Compressor: window.DynamicsCompressorNode, made: made };
  }

  // The script, serving Slowed + Reverb with `reverb`, with one routed blob: element in the
  // reverb state, in an offline context.
  function routedGraph(rate, frames, input, reverb) {
    var audio = offlineAudio(rate, frames, input);
    var clock = new FakeClock();
    var t = boot({ clock: clock, audio: audio, navigator: { userAgentData: {} },
      server: new FakeServer({ mode: 'slowed_reverb', rate: 0.85, reverb: reverb }) });
    var el = playBlob(t);
    clock.advance(1200);
    var d = t.cf.debug();
    var rec = d.record(el);
    if (!rec || !rec.route || rec.route.state !== 'reverb' || d.audio.context !== audio.made.context) {
      throw new Error('the script did not route the element into the offline context: '
        + JSON.stringify({ inert: d.inert, routed: d.audio.routed, state: d.audio.state, broken: d.audio.broken,
          route: rec && rec.route ? rec.route.state : null }));
    }
    return { ctx: d.audio.context, bus: d.audio.bus, route: rec.route };
  }
  function pin(param, value) {
    param.cancelScheduledValues(0);
    param.value = value;
  }
  function paths(graph, direct, dry, send) {
    pin(graph.route.direct.gain, direct);
    pin(graph.route.dry.gain, dry);
    pin(graph.route.send.gain, send);
  }
  function render(graph) {
    return graph.ctx.startRendering().then(function (buffer) {
      return [buffer.getChannelData(0), buffer.getChannelData(1)];
    });
  }
  // Mean power over both channels from frame `from` to the end.
  function powerFrom(channels, from) {
    var sum = 0;
    var count = 0;
    for (var c = 0; c < channels.length; c++) {
      var data = channels[c];
      for (var i = from; i < data.length; i++) sum += data[i] * data[i];
      count += data.length - from;
    }
    return sum / count;
  }
  // The closed form of §4.6 (brick-wall high-pass, analog one-pole): only the documented check.
  function closedFormC(rate, hpHz, dampHz) {
    var nyquist = rate / 2;
    var a = 1 / ((dampHz / nyquist) * Math.atan(nyquist / dampHz));
    var l = Math.log(20000 / hpHz) - 0.5 * Math.log((1 + Math.pow(20000 / dampHz, 2)) / (1 + Math.pow(hpHz / dampHz, 2)));
    return 10 * Math.log10(Math.log(1000) / (a * l));
  }

  // The calibration (§4.6, fix R3-2): pink noise at −20 dBFS RMS, two renders of at least 10 s
  // (the power-of-two length), each measured from 5 s on.
  function calibrate(rate, reverb) {
    var noise = pinkNoise(rate, 10, NOISE_SEED);
    var input = scaled(noise, 0.1 / rmsOf(noise));
    var frames = input.length;
    var from = Math.round(5 * rate);
    var inputPower = 0;
    for (var i = from; i < input.length; i++) inputPower += input[i] * input[i];
    inputPower /= input.length - from;
    var dryGraph = routedGraph(rate, frames, input, reverb);
    paths(dryGraph, 0, DRY_GAIN, 0);
    var wetGraph = routedGraph(rate, frames, input, reverb);
    paths(wetGraph, 0, 0, 1);
    var cDb = 20 * Math.log10(wetGraph.bus.convolvers[0].gain);
    return render(dryGraph).then(function (dry) {
      return render(wetGraph).then(function (wet) {
        var dryPower = powerFrom(dry, from);
        var wetPower = powerFrom(wet, from);
        return {
          seconds: frames / rate,
          inputRmsDb: 20 * Math.log10(rmsOf(input)),
          inputPeakDb: 20 * Math.log10(peakOf(input)),
          dryDb: dB(dryPower / inputPower),
          wetDb: dB(wetPower / inputPower),
          ratioDb: dB(wetPower / dryPower),
          cDb: cDb,
          closedFormCDb: closedFormC(rate, reverb.hp_hz, reverb.damp_hz),
          trimDb: 20 * Math.log10(wetGraph.bus.trim.gain.value),
        };
      });
    });
  }

  // Full scale (fix r-1): the reverb state at the strength served, on a 0 dBFS 1 kHz sine or on
  // the pink noise scaled to a 0 dBFS peak; the largest sample of 6 s on either channel.
  function fullScale(rate, reverb, kind) {
    var frames = 6 * rate;
    var input;
    if (kind === 'sine') {
      input = sine(rate, frames, 1000, 1);
    } else {
      var noise = pinkNoise(rate, 6, NOISE_SEED);
      input = scaled(noise, 1 / peakOf(noise));
    }
    var graph = routedGraph(rate, frames, input, reverb);
    paths(graph, 0, DRY_GAIN, 1);
    return render(graph).then(function (out) {
      return { inputPeak: peakOf(input), peak: Math.max(peakOf(out[0]), peakOf(out[1])) };
    });
  }

  // The makeup gain undone: a 1 kHz tone of −20 dBFS peak through the dry path and the limiter
  // alone (the send and the wet bus at 0); its level on the output from 1 s on, as a peak level
  // (the RMS times √2), expected −21 dBFS: the dry's −1 dB and nothing more.
  function makeup(rate, reverb) {
    var frames = 3 * rate;
    var input = sine(rate, frames, 1000, 0.1);
    var graph = routedGraph(rate, frames, input, reverb);
    paths(graph, 0, DRY_GAIN, 0);
    pin(graph.bus.wet.gain, 0);
    return render(graph).then(function (out) {
      var power = powerFrom(out, rate);
      return { outDb: 20 * Math.log10(Math.sqrt(2 * power)), trimDb: 20 * Math.log10(graph.bus.trim.gain.value) };
    });
  }

  // The limiter's added delay: one sample of 0.1 (−20 dBFS, under the threshold) at 0.5 s through
  // the same dry-only path; the delay of the output's largest sample.
  function limiterDelay(rate, reverb) {
    var frames = rate;
    var input = new Float32Array(frames);
    var at = Math.round(0.5 * rate);
    input[at] = 0.1;
    var graph = routedGraph(rate, frames, input, reverb);
    paths(graph, 0, DRY_GAIN, 0);
    pin(graph.bus.wet.gain, 0);
    return render(graph).then(function (out) {
      var data = out[0];
      var best = 0;
      for (var i = 1; i < data.length; i++) if (Math.abs(data[i]) > Math.abs(data[best])) best = i;
      return { ms: (best - at) / rate * 1000, peak: Math.abs(data[best]) };
    });
  }

  // The room's end (o1, 1.1.2): 3 s of pink noise at −20 dBFS RMS, then silence, while the element
  // pauses, ends, seeks, changes its source, plays on 100 ms after a pause, or (`quiet`) simply
  // goes on playing that silence. The script runs through it before the render: the context's
  // clock is the fake one, so its ramps land where they would, and its nodes keep their
  // connections, so a convolver it takes out after its fade is still in the render, at 0. The
  // wet path alone; its level in 10 ms windows, and the seconds after the noise until it is
  // 60 dB under its level before for good. `again`: 3 s more noise from 1 s after the event
  // on, and the wet's level over its last second against the first noise's.
  function roomEnd(rate, reverb, kind, again) {
    var at = 3;
    var frames = (again ? 8 : 9) * rate;
    var noise = pinkNoise(rate, 3, NOISE_SEED);
    var level = 0.1 / rmsOf(noise);
    var input = new Float32Array(frames);
    var i;
    for (i = 0; i < at * rate; i++) input[i] = noise[i] * level;
    if (again) for (i = 0; i < 3 * rate; i++) input[4 * rate + i] = noise[i] * level;
    var audio = offlineAudio(rate, frames, input);
    var clock = new FakeClock();
    var started = 0;
    function Ctor() {
      var ctx = new audio.Ctor();
      started = clock.t;
      Object.defineProperty(ctx, 'currentTime', {
        get: function () {
          return (clock.t - started) / 1000;
        },
      });
      ['createGain', 'createDelay', 'createConvolver'].forEach(function (name) {
        var make = ctx[name];
        ctx[name] = function () {
          var node = make.apply(ctx, arguments);
          node.disconnect = function () {};
          return node;
        };
      });
      return ctx;
    }
    var t = boot({ clock: clock, audio: { Ctor: Ctor, Compressor: audio.Compressor }, navigator: { userAgentData: {} },
      server: new FakeServer({ mode: 'slowed_reverb', rate: 0.85, reverb: reverb }) });
    var el = playBlob(t);
    clock.advance(1000);
    clock.advance(started + at * 1000 - clock.t);
    if (kind === 'pause') {
      el.pause();
    } else if (kind === 'end') {
      el.paused = true;
      el.ended = true;
      el.fire('pause');
      el.fire('ended');
    } else if (kind === 'seek') {
      el.seeking = true;
      el.fire('seeking');
      clock.advance(40);
      el.seeking = false;
      el.fire('seeked');
    } else if (kind === 'source') {
      el.paused = true;
      el.fire('emptied');
      el.fire('loadstart');
      clock.advance(40);
      el.play();
    } else if (kind === 'replay') {
      el.pause();
      clock.advance(100);
      el.play();
    }
    if (again && kind !== 'quiet') {
      clock.advance(400);
      el.ended = false;
      if (el.paused) el.play();
    }
    clock.advance(started + frames / rate * 1000 - clock.t);
    var d = t.cf.debug();
    var graph = { ctx: d.audio.context, bus: d.audio.bus, route: d.record(el).route };
    paths(graph, 0, 0, 1);
    return render(graph).then(function (out) {
      function power(from, to) {
        var sum = 0;
        for (var c = 0; c < 2; c++) for (var k = Math.round(from * rate); k < Math.round(to * rate); k++) sum += out[c][k] * out[c][k];
        return sum / (2 * (Math.round(to * rate) - Math.round(from * rate)));
      }
      var before = power(at - 1, at);
      var gone = 0;
      for (var w = 0; w < Math.round((again ? 0.9 : 5.5) * 100); w++) {
        if (power(at + w / 100, at + (w + 1) / 100) > before * 1e-6) gone = (w + 1) / 100;
      }
      return { beforeDb: dB(before), goneS: gone, firstTenthDb: dB(power(at + 0.09, at + 0.1) / before),
        againDb: again ? dB(power(6, 7) / before) : null, rooms: d.audio.rooms };
    });
  }

  window.crossfxCalibration = {
    roomEnd: roomEnd,
    calibrate: calibrate,
    fullScale: fullScale,
    makeup: makeup,
    limiterDelay: limiterDelay,
  };
})();
