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
  // The envelope: energy in the first and the last 0.1 x rt60 follow exp(-6.908 t / rt60).
  var span = Math.floor(0.27 * 48000);
  var head = 0;
  var tail = 0;
  for (var j = 0; j < span; j++) head += a[j] * a[j];
  for (var k = Math.floor(2.43 * 48000); k < Math.floor(2.43 * 48000) + span; k++) tail += a[k] * a[k];
  near(10 * Math.log10(head / tail), 54, 3, 'about 54 dB of decay over 0.9 x rt60');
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
  [[0, -1], [-0.25, -1], [-1, -1], [-4, -4], [-7, -7], [-20, -20], [-40, -20], [5, -1]].forEach(function (c) {
    var r = reverbed({ reverb: { wet_db: c[0] } });
    var bus = busOf(r.t);
    near(dB(bus.wet.gain.value), c[1] - 1, 1e-9, 'served ' + c[0] + ' dB: the wet bus at the capped value plus the dry\'s -1 dB');
  });
  // The other values are clamped to their ranges (§2.3, §4.1).
  var r2 = reverbed({ reverb: { hp_hz: 20, pre_ms: 500, damp_hz: 20000, rt60_s: 60 } });
  var bus2 = busOf(r2.t);
  assert.equal(bus2.hp.frequency.value, 150);
  near(bus2.pre.delayTime.value, 0.03, 1e-12);
  assert.equal(bus2.convolvers[0].damp, 9200);
  assert.equal(bus2.convolvers[0].rt60, 5);
  assert.equal(bus2.hp.type, 'highpass');
  near(bus2.hp.Q.value, 20 * Math.log10(Math.SQRT1_2), 1e-12, 'Butterworth: Q 1/sqrt(2) in dB, as Web Audio reads it');
  var r3 = reverbed({ reverb: { hp_hz: 'x', pre_ms: null, damp_hz: NaN, rt60_s: -1, wet_db: {} } });
  var bus3 = busOf(r3.t);
  assert.equal(bus3.hp.frequency.value, 180, 'defaults for values that are not numbers');
  near(bus3.pre.delayTime.value, 0.025, 1e-12);
  assert.equal(bus3.convolvers[0].damp, 9200);
  assert.equal(bus3.convolvers[0].rt60, 1, 'clamped, not defaulted: a number');
  near(dB(bus3.wet.gain.value), -5, 1e-9);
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
