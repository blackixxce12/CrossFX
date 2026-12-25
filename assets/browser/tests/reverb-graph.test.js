// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb's graph (design §4.6, fix r-1, r-3, V-1, R-1): one wet bus, one limiter and at
// most two convolvers per context however many elements are routed; each element with its own
// direct, dry and send gains; the convolver with normalize = false and an impulse of unit energy
// per channel; the limiter's settings with makeupGain 0 or the trim; the wet cap; the band
// correction c per rate, checked against the closed form and against the impulse's own spectrum.

function busOf(t) {
  return t.cf.debug().audio.bus;
}
function routeOf(t, el) {
  return t.cf.debug().record(el).route;
}
function dB(gain) {
  return 20 * Math.log10(gain);
}
// Node lists compared by identity (nodes point back at their context: no JSON).
function sameNodes(actual, expected, message) {
  var ok = actual.length === expected.length;
  for (var i = 0; ok && i < expected.length; i++) if (actual[i] !== expected[i]) ok = false;
  assert(ok, (message ? message + ': ' : '') + 'connections [' + actual.map(function (n) { return n.kind; }).join(', ')
    + '], expected [' + expected.map(function (n) { return n.kind; }).join(', ') + ']');
}
function near(actual, expected, tolerance, message) {
  assert(Math.abs(actual - expected) <= tolerance, (message ? message + ': ' : '') + 'expected ' + expected
    + ' +/- ' + tolerance + ', got ' + actual);
}
// A routed element in the reverb state (the first answer after the routing ends the hold).
function reverbed(options) {
  var t = reverbBoot(options);
  var el = playBlob(t);
  t.clock.advance(600);
  return { t: t, el: el };
}
// The closed form of design §4.6 (brick-wall high-pass, analog one-pole): the documented check.
function closedFormC(rate, hpHz, dampHz) {
  var nyquist = rate / 2;
  var a = 1 / ((dampHz / nyquist) * Math.atan(nyquist / dampHz));
  var l = Math.log(20000 / hpHz) - 0.5 * Math.log((1 + Math.pow(20000 / dampHz, 2)) / (1 + Math.pow(hpHz / dampHz, 2)));
  return 10 * Math.log10(Math.log(1000) / (a * l));
}

test('reverb graph: one wet bus, one limiter, one convolver for many elements; per-element gains', function () {
  var t = reverbBoot();
  var els = [playBlob(t), playBlob(t), playBlob(t), playBlob(t)];
  t.clock.advance(600);
  var ctx = t.audio.context();
  assert.equal(t.audio.nodes('compressor').length, 1, 'one limiter');
  assert.equal(t.audio.nodes('biquad').length, 1, 'one high-pass');
  assert.equal(t.audio.nodes('delay').length, 1, 'one pre-delay');
  assert.equal(t.audio.nodes('convolver').length, 1, 'one convolver');
  var bus = busOf(t);
  sameNodes(bus.wetIn.outputs, [bus.hp]);
  sameNodes(bus.hp.outputs, [bus.pre]);
  sameNodes(bus.pre.outputs, [bus.convolvers[0].node]);
  sameNodes(bus.convolvers[0].node.outputs, [bus.convolvers[0].out]);
  sameNodes(bus.convolvers[0].out.outputs, [bus.wet]);
  sameNodes(bus.wet.outputs, [bus.sum]);
  sameNodes(bus.sum.outputs, [bus.limiter]);
  sameNodes(bus.limiter.outputs, [bus.trim]);
  sameNodes(bus.trim.outputs, [bus.ceiling]);
  sameNodes(bus.ceiling.outputs, [ctx.destination]);
  assert.equal(t.audio.nodes('waveshaper').length, 1, 'one ceiling');
  var gains = [];
  els.forEach(function (el, i) {
    var r = routeOf(t, el);
    assert.equal(r.source.mediaElement, el, 'element ' + i);
    sameNodes(r.source.outputs, [r.direct, r.dry, r.send], 'element ' + i);
    sameNodes(r.direct.outputs, [ctx.destination]);
    sameNodes(r.dry.outputs, [bus.sum]);
    sameNodes(r.send.outputs, [bus.wetIn]);
    gains.push(r.direct, r.dry, r.send);
  });
  gains.forEach(function (g, i) {
    assert.equal(gains.indexOf(g), i, 'each element has its own three gains');
  });
  assert.equal(bus.sum.inputs.length, 5, 'four dry paths and the wet');
  assert.equal(bus.wetIn.inputs.length, 4, 'four sends into the one bus');
});

test('reverb graph: the reverb state and the direct path', function () {
  var r = reverbed();
  var route = routeOf(r.t, r.el);
  assert.equal(route.state, 'reverb');
  assert.equal(route.direct.gain.target, 0, 'direct 0');
  near(route.dry.gain.target, Math.pow(10, -1 / 20), 1e-12, 'dry -1 dB');
  assert.equal(route.send.gain.target, 1, 'send 1');
  near(route.direct.gain.last()[3], 0.02 / 3, 1e-12, '20 ms between the paths');
  near(route.send.gain.last()[3], 0.1 / 3, 1e-12, '100 ms for the send');
  serveMode(r.t, 'slowed');
  r.t.clock.advance(600);
  assert.equal(route.state, 'direct');
  assert.equal(route.direct.gain.target, 1, 'outside the reverb state: direct 1');
  assert.equal(route.dry.gain.target, 0, 'dry 0');
  assert.equal(route.send.gain.target, 0, 'send 0');
  assert.equal(r.el.playbackRate, 0.85, 'Slowed: still the rate');
  serveMode(r.t, 'slowed_reverb');
  r.t.clock.advance(600);
  assert.equal(route.state, 'reverb', 'back in at the answer: the routing is older than it');
  serveMode(r.t, 'original');
  r.t.clock.advance(600);
  assert.equal(route.state, 'direct', 'Normal: the direct path, bypassing the limiter');
  assert.equal(r.el.playbackRate, 1, 'the page\'s rate back');
  var calls = route.direct.gain.calls.length;
  r.t.clock.advance(5000);
  assert.equal(route.direct.gain.calls.length, calls, 'no automation while nothing changes');
});

test('reverb graph: the convolver has normalize = false and each impulse channel unit energy', function () {
  var r = reverbed();
  var conv = busOf(r.t).convolvers[0].node;
  assert.equal(conv.normalize, false);
  assert.equal(conv.normalizeAtSet, false, 'normalize set before the buffer');
  var buffer = conv.buffer;
  assert.equal(buffer.numberOfChannels, 2);
  assert.equal(buffer.sampleRate, 48000);
  assert.equal(buffer.length, Math.ceil(1.2 * 2.7 * 48000), '1.2 x rt60_s long');
  var a = buffer.getChannelData(0);
  var b = buffer.getChannelData(1);
  var ea = 0;
  var eb = 0;
  var ab = 0;
  for (var i = 0; i < a.length; i++) {
    ea += a[i] * a[i];
    eb += b[i] * b[i];
    ab += a[i] * b[i];
  }
  near(ea, 1, 1e-4, 'left energy');
  near(eb, 1, 1e-4, 'right energy');
  assert(Math.abs(ab) < 0.05, 'decorrelated channels: ' + ab);
  // The envelope, once the beginning is over: under 1 kHz, where the damping takes next to nothing,
  // the energy of 0.1 x rt60 falls by exp(-6.908 t / rt60).
  var fall = ratioDb(energyBetween(a, 48000, 0.27, 0.54, 'below', 1000),
    energyBetween(a, 48000, 2.43, 2.7, 'below', 1000));
  near(fall, 48, 3, 'about 48 dB of decay over 0.8 x rt60');
});

test('reverb graph: the limiter as designed; makeupGain 0 where the engine has it, else the trim (sc7)', function () {
  var r = reverbed();
  var bus = busOf(r.t);
  assert.equal(bus.limiter.threshold.value, -1);
  assert.equal(bus.limiter.knee.value, 0);
  assert.equal(bus.limiter.ratio.value, 20);
  assert.equal(bus.limiter.attack.value, 0.003);
  assert.equal(bus.limiter.release.value, 0.25);
  assert.equal(bus.limiter.makeupGain, undefined, 'this fake engine has no makeupGain');
  assert.equal(r.t.audio.compressorFactory, 1, 'made by createDynamicsCompressor()');
  // The spec's makeup gain for T = -1 dB, ratio 20, knee 0: 0.6 x 0.95 dB, undone by the trim.
  near(dB(bus.trim.gain.value), -0.57, 1e-9, 'trim');
  // An engine with the attribute: the constructor with makeupGain 0, never a write of the
  // value of an automatic one (the spec throws InvalidStateError then).
  var m = reverbed({ audio: { makeupGain: true } });
  var mbus = busOf(m.t);
  assert.equal(m.t.audio.compressorFactory, 0, 'not the factory method');
  assert.equal(mbus.limiter.constructedWith.makeupGain, 0, 'the option');
  assert.equal(Object.getPrototypeOf(mbus.limiter.constructedWith), null, 'options on a null prototype');
  assert.equal(mbus.limiter.threshold.value, -1, 'the settings through the options too');
  assert.equal(mbus.limiter.knee.value, 0);
  assert.equal(mbus.limiter.ratio.value, 20);
  assert.equal(mbus.limiter.attack.value, 0.003);
  assert.equal(mbus.limiter.release.value, 0.25);
  assert.equal(mbus.limiter.makeupGain.value, 0, 'makeupGain 0');
  assert.equal(mbus.trim.gain.value, 1, 'no trim then');
  // A constructor that takes no makeupGain option: the node stays automatic, and the trim
  // undoes what it reports.
  var a = reverbed({ audio: { makeupGain: true, ignoreMakeupOption: true } });
  var abus = busOf(a.t);
  near(abus.limiter.makeupGain.value, 0.57, 1e-9, 'automatic');
  near(dB(abus.trim.gain.value), -0.57, 1e-9, 'trimmed');
  assert.throws(function () {
    abus.limiter.makeupGain.value = 0;
  }, 'the fake follows the spec: an automatic makeupGain refuses writes');
});

test('reverb graph: the high-pass is a Butterworth as the spec computes it: -3 dB at hp_hz, no peak (sc3)', function () {
  [44100, 48000, 96000].forEach(function (rate) {
    [150, 180, 200].forEach(function (hpHz) {
      var r = reverbed({ audio: { sampleRate: rate }, reverb: { hp_hz: hpHz } });
      var hp = busOf(r.t).hp;
      var freqs = new Float32Array(400);
      for (var i = 0; i < freqs.length; i++) freqs[i] = 20 * Math.pow(1000, i / (freqs.length - 1));
      var mag = new Float32Array(freqs.length);
      var phase = new Float32Array(freqs.length);
      hp.getFrequencyResponse(freqs, mag, phase);
      var peak = -Infinity;
      for (var j = 0; j < mag.length; j++) if (dB(mag[j]) > peak) peak = dB(mag[j]);
      assert(peak <= 0.01, rate + '/' + hpHz + ': no resonance above 0 dB, got ' + peak.toFixed(3));
      var at = new Float32Array([hpHz]);
      var m = new Float32Array(1);
      hp.getFrequencyResponse(at, m, new Float32Array(1));
      near(dB(m[0]), -3.01, 0.05, rate + '/' + hpHz + ': at the corner');
    });
  });
  // The linear Q the code had before reads as a resonant filter in dB: what the test now rules out.
  var r2 = reverbed();
  var hp2 = busOf(r2.t).hp;
  hp2.Q.value = Math.SQRT1_2;
  var m2 = new Float32Array(1);
  hp2.getFrequencyResponse(new Float32Array([237]), m2, new Float32Array(1));
  assert(dB(m2[0]) > 1, 'a +1.7 dB bump near 240 Hz with Q 0.707 dB');
});

test('reverb graph: the wet never above -1 dB under the dry; the levels as served', function () {
  [[0, -1], [-0.25, -1], [-1, -1], [-4, -4], [-7, -7], [-12, -12], [-20, -12], [-40, -12], [5, -1]].forEach(function (c) {
    var r = reverbed({ reverb: { wet_db: c[0] } });
    var bus = busOf(r.t);
    near(dB(bus.wet.gain.value), c[1] - 1, 1e-9, 'served ' + c[0] + ' dB: the wet bus at the capped value plus the dry\'s -1 dB');
  });
  // The other values are clamped to their ranges (§2.3, §4.1).
  var r2 = reverbed({ reverb: { hp_hz: 20, pre_ms: 500, damp_hz: 20000, rt60_s: 60 } });
  var bus2 = busOf(r2.t);
  assert.equal(bus2.hp.frequency.value, 20);
  near(bus2.pre.delayTime.value, 0.2, 1e-12);
  assert.equal(bus2.convolvers[0].damp, 16000);
  assert.equal(bus2.convolvers[0].rt60, 6);
  assert.equal(bus2.hp.type, 'highpass');
  near(bus2.hp.Q.value, 20 * Math.log10(Math.SQRT1_2), 1e-12, 'Butterworth: Q 1/sqrt(2) in dB, as Web Audio reads it');
  var r3 = reverbed({ reverb: { hp_hz: 'x', pre_ms: null, damp_hz: NaN, rt60_s: -1, wet_db: {} } });
  var bus3 = busOf(r3.t);
  assert.equal(bus3.hp.frequency.value, 180, 'defaults for values that are not numbers');
  near(bus3.pre.delayTime.value, 0.025, 1e-12);
  assert.equal(bus3.convolvers[0].damp, 9200);
  assert.equal(bus3.convolvers[0].rt60, 0.2, 'clamped, not defaulted: a number');
  near(dB(bus3.wet.gain.value), -5, 1e-9);
  // The new acoustic controls clamp the same way, and an unknown type name is Hall.
  var r4 = reverbed({ reverb: { algorithm: 'bogus', hp_hz: 5000, lp_hz: 100, damp_hz: 10,
    rt60_s: 100, pre_ms: -5, wet_db: 100, stereo_width: 9 } });
  var bus4 = busOf(r4.t);
  assert.equal(bus4.convolvers[0].alg, 'hall');
  assert.equal(bus4.hp.frequency.value, 1000);
  assert(bus4.lp !== null, 'the clamped 2000 Hz low-pass is active');
  assert.equal(bus4.lp.frequency.value, 2000);
  assert.equal(bus4.lp.type, 'lowpass');
  assert.equal(bus4.convolvers[0].damp, 1000);
  assert.equal(bus4.convolvers[0].rt60, 6);
  near(bus4.pre.delayTime.value, 0, 1e-12);
  near(dB(bus4.wet.gain.value), -2, 1e-9, 'capped at -1 dB under the dry');
  assert(bus4.width !== null);
  var norm4 = 1 / Math.sqrt(0.5 * (1 + 4));
  near(bus4.width.ll.gain.value, 1.5 * norm4, 1e-12, 'width clamped to 2');
});

test('reverb graph: c per rate, within 1 dB of the closed form (about -0.5 / -0.8 / -3.2 dB)', function () {
  [[44100, -0.5], [48000, -0.8], [96000, -3.2]].forEach(function (c) {
    near(closedFormC(c[0], 180, 9200), c[1], 0.05, 'the closed form at ' + c[0]);
    var r = reverbed({ audio: { sampleRate: c[0] } });
    var bus = busOf(r.t);
    var entry = bus.convolvers[0];
    var cScript = dB(entry.gain);
    near(cScript, closedFormC(c[0], 180, 9200), 1, 'c at ' + c[0]);
    // The whole wet path: 10^((wet_db + dry_db + c) / 20).
    near(dB(bus.wet.gain.value * entry.gain), -4 - 1 + cScript, 1e-9, 'wet gain at ' + c[0]);
    assert.equal(entry.node.buffer.sampleRate, c[0], 'the impulse at the context\'s rate');
  });
  // The rates differ, so no constant could stand in for c.
  var a = dB(busOf(reverbed({ audio: { sampleRate: 44100 } }).t).convolvers[0].gain);
  var b = dB(busOf(reverbed({ audio: { sampleRate: 96000 } }).t).convolvers[0].gain);
  assert(a - b > 2, 'c moves with the rate');
});

test('reverb graph: c follows hp_hz and damp_hz, and the high-pass node\'s own response', function () {
  var base = dB(busOf(reverbed().t).convolvers[0].gain);
  var damp = dB(busOf(reverbed({ reverb: { damp_hz: 5000 } }).t).convolvers[0].gain);
  var hp = dB(busOf(reverbed({ reverb: { hp_hz: 200 } }).t).convolvers[0].gain);
  near(damp, closedFormC(48000, 180, 5000), 1, 'damp 5 kHz');
  near(hp, closedFormC(48000, 200, 9200), 1, 'high-pass 200 Hz');
  assert(damp < base, 'a darker impulse has more passband gain: c falls');
  assert(hp > base, 'a higher high-pass leaves less power: c rises');
  // An engine whose node cannot give its response: the analog Butterworth stands in.
  var fallback = dB(busOf(reverbed({ audio: { noResponse: true } }).t).convolvers[0].gain);
  near(fallback, base, 1e-3, 'the analog Butterworth agrees with the digital one of the spec at these corners');
});

test('reverb graph: c matches the impulse\'s own measured band power within 0.5 dB', function () {
  [44100, 96000].forEach(function (rate) {
    var r = reverbed({ audio: { sampleRate: rate }, reverb: { rt60_s: 1 } });
    var bus = busOf(r.t);
    var entry = bus.convolvers[0];
    var buffer = entry.node.buffer;
    var sum = 0;
    var used = 0;
    for (var i = 0; i < 200; i++) {
      var f = Math.fround(20 * Math.pow(1000, (i + 0.5) / 200));
      if (f >= rate / 2) continue;
      var x = Math.pow(f / 180, 4);
      var h2 = x / (1 + x);
      var cw = 2 * Math.cos(2 * Math.PI * f / rate);
      for (var ch = 0; ch < 2; ch++) {
        var d = buffer.getChannelData(ch);
        var s1 = 0;
        var s2 = 0;
        for (var n = 0; n < d.length; n++) {
          var s0 = d[n] + cw * s1 - s2;
          s2 = s1;
          s1 = s0;
        }
        sum += h2 * (s1 * s1 + s2 * s2 - cw * s1 * s2);
        used++;
      }
    }
    var measured = 10 * Math.log10(used / sum);
    near(dB(entry.gain), measured, 0.5, 'c at ' + rate);
  });
});

test('reverb graph: default Hall keeps the old graph; custom types add only active low-pass and width nodes', function () {
  var h = reverbed();
  var hb = busOf(h.t);
  assert.equal(hb.lp, null, 'no low-pass node for Hall');
  assert.equal(hb.width, null, 'no width matrix for Hall');
  sameNodes(hb.convolvers[0].out.outputs, [hb.wet]);
  assert.equal(h.t.audio.nodes('biquad').length, 1, 'only the high-pass');
  assert.equal(h.t.audio.nodes('splitter').length, 0);
  assert.equal(h.t.audio.nodes('merger').length, 0);

  var room = { algorithm: 'room', rt60_s: 0.7, pre_ms: 8, hp_hz: 200, lp_hz: 14000, damp_hz: 7500,
    stereo_width: 0.9 };
  var r = reverbed({ reverb: room });
  var bus = busOf(r.t);
  assert(bus.lp !== null, 'custom low-pass node');
  assert.equal(bus.lp.type, 'lowpass');
  assert.equal(bus.lp.kind, 'biquad');
  assert.equal(bus.lp.frequency.value, 14000);
  near(bus.lp.Q.value, 20 * Math.log10(Math.SQRT1_2), 1e-12, 'Butterworth low-pass Q in dB');
  assert(bus.width !== null, 'custom width matrix');
  assert.equal(bus.width.split.kind, 'splitter');
  assert.equal(bus.width.merge.kind, 'merger');
  sameNodes(bus.convolvers[0].out.outputs, [bus.lp]);
  sameNodes(bus.lp.outputs, [bus.width.split]);
  sameNodes(bus.width.merge.outputs, [bus.wet]);
  assert.equal(bus.width.split.outputs.length, 4, 'left and right into four gains');
  var norm = 1 / Math.sqrt(0.5 * (1 + 0.9 * 0.9));
  var same = (0.5 + 0.45) * norm;
  var cross = (0.5 - 0.45) * norm;
  near(bus.width.ll.gain.value, same, 1e-12, 'L to L');
  near(bus.width.rr.gain.value, same, 1e-12, 'R to R');
  near(bus.width.lr.gain.value, cross, 1e-12, 'L to R');
  near(bus.width.rl.gain.value, cross, 1e-12, 'R to L');
  var gainWithLp = bus.convolvers[0].gain;
  assert.equal(bus.convolvers[0].alg, 'room');

  // Removing the cut and returning the width to 1 takes both nodes out and reconnects the old path.
  serve(r.t, { reverb: { lp_hz: 20000, stereo_width: 1 } });
  r.t.clock.advance(520);
  assert.equal(bus.lp, null);
  assert.equal(bus.width, null);
  sameNodes(bus.convolvers[0].out.outputs, [bus.wet]);
  assert(bus.convolvers[0].gain < gainWithLp, 'removing the low-pass cut lowers the correction');

  // 19499 Hz is still active; a new corner glides, and the width gains move with the slider.
  serve(r.t, { reverb: { lp_hz: 19499, stereo_width: 1.5 } });
  r.t.clock.advance(520);
  assert(bus.lp !== null);
  assert.equal(bus.lp.frequency.target, 19499);
  assert(bus.width !== null);
  var norm2 = 1 / Math.sqrt(0.5 * (1 + 1.5 * 1.5));
  near(bus.width.ll.gain.target, (0.5 + 0.75) * norm2, 1e-12, 'width 1.5: L to L');
  near(bus.width.lr.gain.target, (0.5 - 0.75) * norm2, 1e-12, 'width 1.5: L to R');
});

test('reverb graph: custom algorithms rebuild the impulse; Hall impulse stays the calibrated one', function () {
  var hall = reverbed({ reverb: { algorithm: 'hall', rt60_s: 0.7, damp_hz: 7500 } });
  var room = reverbed({ reverb: { algorithm: 'room', rt60_s: 0.7, damp_hz: 7500, hp_hz: 200,
    lp_hz: 14000, stereo_width: 0.9 } });
  var hbuf = busOf(hall.t).convolvers[0].node.buffer;
  var rbuf = busOf(room.t).convolvers[0].node.buffer;
  assert.equal(hbuf.length, rbuf.length);
  assert.equal(busOf(hall.t).convolvers[0].alg, 'hall');
  assert.equal(busOf(room.t).convolvers[0].alg, 'room');
  var ha = hbuf.getChannelData(0);
  var ra = rbuf.getChannelData(0);
  var differs = false;
  var energy = 0;
  for (var i = 0; i < ha.length; i++) {
    if (ha[i] !== ra[i]) differs = true;
    energy += ra[i] * ra[i];
  }
  assert(differs, 'the Room impulse is shaped differently');
  near(energy, 1, 1e-4, 'Room impulse still has unit energy');
  ['room', 'hall', 'plate', 'ambient', 'cathedral'].forEach(function (alg) {
    var r = reverbed({ reverb: { algorithm: alg, rt60_s: 0.7, damp_hz: 7500 } });
    assert.equal(busOf(r.t).convolvers[0].alg, alg);
    var buffer = busOf(r.t).convolvers[0].node.buffer;
    var e = 0;
    var d = buffer.getChannelData(0);
    for (var n = 0; n < d.length; n++) e += d[n] * d[n];
    near(e, 1, 1e-4, alg + ' impulse unit energy');
  });

  var t = reverbBoot();
  var el = playBlob(t);
  t.clock.advance(600);
  var bus = busOf(t);
  assert.equal(bus.convolvers[0].alg, 'hall');
  var builds = t.cf.debug().audio.builds;
  serve(t, { reverb: { algorithm: 'plate', rt60_s: 1.8, pre_ms: 5, hp_hz: 250, lp_hz: 16000,
    damp_hz: 11500, stereo_width: 1.15 } });
  t.clock.advance(600);
  assert(t.cf.debug().audio.builds > builds, 'changing the type builds a new impulse');
  assert.equal(bus.convolvers[bus.convolvers.length - 1].alg, 'plate');
  assert(bus.lp !== null && bus.width !== null, 'Plate brings its low-pass and width');
  t.clock.advance(2500);
  assert.equal(bus.convolvers.length, 1);
  assert.equal(bus.convolvers[0].alg, 'plate');
  // An unknown type name falls back to Hall; the Hall defaults take the extra nodes out again.
  serve(t, { reverb: { algorithm: 'future-type', lp_hz: 20000, stereo_width: 1 } });
  t.clock.advance(2500);
  assert.equal(bus.convolvers[0].alg, 'hall');
  assert.equal(bus.lp, null);
  assert.equal(bus.width, null);
  assert.equal(el.playbackRate, 0.85);
});

// FNV-1a over the bits of an impulse's two channels.
function impulsePrint(buffer) {
  var hash = 0x811c9dc5;
  for (var ch = 0; ch < 2; ch++) {
    var data = buffer.getChannelData(ch);
    var bytes = new Uint8Array(data.buffer, data.byteOffset, data.length * 4);
    for (var i = 0; i < bytes.length; i++) hash = Math.imul(hash ^ bytes[i], 0x01000193);
  }
  return (hash >>> 0).toString(16);
}

test('reverb graph: the default Hall\'s impulse is held bit for bit', function () {
  // Taken when 1.3.0 gave it the darkening tail and the beginning of CrossFX's own Hall; a change
  // that is meant takes new ones. Math.exp may round its last bit another way in
  // another engine, so a browser page skips the bits; Node is where they were taken.
  if (typeof CROSSFX_TEMPLATE_SOURCE === 'undefined') return;
  var prints = [44100, 48000, 96000, 192000].map(function (rate) {
    return [{}, { rt60_s: 0.7, damp_hz: 7500, lp_hz: 14000 }].map(function (reverb) {
      var r = reverbed({ audio: { sampleRate: rate }, reverb: reverb });
      return impulsePrint(busOf(r.t).convolvers[0].node.buffer);
    }).join(' ');
  });
  assert.equal(prints.join(', '), 'c5c81b6b ff51670e, e022e75 59540441, '
    + '4d2dd3b f5c8b445, 51b8c575 b46beebe');
});

// The impulse of `reverb` at `rate`, its two channels.
function impulseOf(rate, reverb) {
  var buffer = busOf(reverbed({ audio: { sampleRate: rate }, reverb: reverb }).t).convolvers[0].node.buffer;
  return [buffer.getChannelData(0), buffer.getChannelData(1)];
}
// The energy of data between two times, s: all of it, or what is above or below `hz` (two one-pole
// filters).
function energyBetween(data, rate, from, to, band, hz) {
  var pole = band ? Math.exp(-2 * Math.PI * hz / rate) : 0;
  var l1 = 0;
  var l2 = 0;
  var sum = 0;
  var end = Math.min(data.length, Math.round(to * rate));
  for (var i = 0; i < end; i++) {
    var x = data[i];
    if (band) {
      l1 = (1 - pole) * x + pole * l1;
      x = band === 'above' ? x - l1 : l1;
      l2 = (1 - pole) * x + pole * l2;
      x = band === 'above' ? x - l2 : l2;
    }
    if (i >= from * rate) sum += x * x;
  }
  return sum;
}
function ratioDb(a, b) {
  return 10 * Math.log10(a / b);
}
var TYPE_DEFAULTS = {
  room: { algorithm: 'room', rt60_s: 0.7, damp_hz: 7500 },
  hall: { algorithm: 'hall', rt60_s: 2.64, damp_hz: 9197.6 },
  plate: { algorithm: 'plate', rt60_s: 1.8, damp_hz: 11500 },
  ambient: { algorithm: 'ambient', rt60_s: 3.2, damp_hz: 6000 },
  cathedral: { algorithm: 'cathedral', rt60_s: 4.5, damp_hz: 5200 },
};

test('reverb graph: the tail of every type darkens, as CrossFX\'s own does', function () {
  Object.keys(TYPE_DEFAULTS).forEach(function (alg) {
    var reverb = TYPE_DEFAULTS[alg];
    [44100, 96000].forEach(function (rate) {
      var data = impulseOf(rate, reverb)[0];
      var early = 0.15 * reverb.rt60_s;
      var late = 0.55 * reverb.rt60_s;
      var span = 0.1 * reverb.rt60_s;
      var fall = function (band, hz) {
        return ratioDb(energyBetween(data, rate, late, late + span, band, hz),
          energyBetween(data, rate, early, early + span, band, hz));
      };
      var middle = fall('below', 1000);
      var top = fall('above', 7000);
      // The middle falls by what rt60_s says (24 dB over 0.4 of it), the top by more.
      near(middle, -24, 3, alg + ' at ' + rate + ': the middle');
      assert(top < middle - 2, alg + ' at ' + rate + ': the top falls by ' + top + ' dB, the middle by ' + middle);
    });
  });
});

test('reverb graph: each type begins in its own way, the same at every rate', function () {
  // The share of the energy in the first 50 ms: CrossFX's own plays 62, 13, 40, 6 and 4 %.
  var wanted = { room: 0.65, hall: 0.10, plate: 0.32, ambient: 0.06, cathedral: 0.05 };
  Object.keys(TYPE_DEFAULTS).forEach(function (alg) {
    [44100, 48000, 192000].forEach(function (rate) {
      var pair = impulseOf(rate, TYPE_DEFAULTS[alg]);
      var share = (energyBetween(pair[0], rate, 0, 0.05) + energyBetween(pair[1], rate, 0, 0.05)) / 2;
      near(share, wanted[alg], 0.05, alg + ' at ' + rate + ': the first 50 ms');
    });
  });
});

// CrossFX's own table (ROOM_REFLECTIONS of effects/hall.rs), ms: written out, so that a script that
// loses them is found out.
var ROOM_REFLECTIONS_MS = [
  [3.03, 7.32, 10.57, 14.60, 17.66, 21.47, 24.52, 28.48, 34.79],
  [2.78, 5.59, 9.61, 12.10, 16.04, 18.99, 22.37, 24.98, 35.22],
];

test('reverb graph: the Room\'s early reflections stand out of its noise, at their own times', function () {
  [48000, 192000].forEach(function (rate) {
    var pair = impulseOf(rate, TYPE_DEFAULTS.room);
    pair.forEach(function (data, ch) {
      // Against the noise around it, the energy of the first 0.1 ms from each time: a weak one can
      // meet a sample of noise of the other sign, so all nine together.
      var width = Math.round(rate / 10000);
      var energyAt = function (ms) {
        var from = Math.round(ms * rate / 1000);
        var sum = 0;
        for (var i = from; i < from + width; i++) sum += data[i] * data[i];
        return sum;
      };
      var noise = [];
      for (var ms = 1; ms < 40; ms += 0.1) noise.push(energyAt(ms));
      noise.sort(function (a, b) { return a - b; });
      var middle = noise[noise.length >> 1];
      var times = ROOM_REFLECTIONS_MS[ch];
      var mean = times.reduce(function (sum, ms) { return sum + energyAt(ms); }, 0) / times.length;
      // About 6 dB with them, 0 without.
      var above = ratioDb(mean, middle);
      assert(above > 4, 'at ' + rate + ', side ' + ch + ': ' + above + ' dB over the noise');
    });
  });
});

test('reverb graph: a type\'s impulse stays finite at the ends of every slider', function () {
  Object.keys(TYPE_DEFAULTS).forEach(function (alg) {
    [[8000, 0.2, 1000], [44100, 0.2, 16000], [48000, 6, 1000], [48000, 6, 16000]].forEach(function (c) {
      var pair = impulseOf(c[0], { algorithm: alg, rt60_s: c[1], damp_hz: c[2] });
      pair.forEach(function (data) {
        near(energyBetween(data, c[0], 0, 10), 1, 1e-3, alg + ' ' + c.join(' ') + ': unit energy');
      });
    });
  });
});

test('reverb: power off with a custom type plays normally, without the in-page wet', function () {
  var t = reverbBoot({ reverb: { algorithm: 'cathedral', rt60_s: 4.5, pre_ms: 65, hp_hz: 120,
    lp_hz: 10500, damp_hz: 5200, stereo_width: 1.25 } });
  var el = playBlob(t);
  t.clock.advance(600);
  var route = routeOf(t, el);
  assert.equal(route.state, 'reverb');
  serve(t, { mode: 'original', rate: null, reverb: null });
  t.clock.advance(520);
  assert.equal(route.state, 'direct');
  assert.equal(route.direct.gain.target, 1);
  assert.equal(route.dry.gain.target, 0);
  assert.equal(route.send.gain.target, 0);
  assert.equal(el.playbackRate, 1);
});
