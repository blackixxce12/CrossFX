// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb over time (design §4.6, §8.2): the hold on crossfx_engaged (V2-3), the
// strength changes (wet_db ramp, rt60_s rebuild and crossfade, at most two convolvers and four
// builds a second), and the way back to the direct path on power off, the fail-safe, the served
// skip list and a given-up element.

function holdRoute(t, el) {
  return t.cf.debug().record(el).route;
}
function holdBus(t) {
  return t.cf.debug().audio.bus;
}
function isIn(route) {
  return route.state === 'reverb' && route.send.gain.target === 1 && route.direct.gain.target === 0;
}
function isOut(route) {
  return route.state === 'direct' && route.send.gain.target === 0 && route.direct.gain.target === 1
    && route.dry.gain.target === 0;
}

test('reverb hold: the wet stays at 0 while the answers say crossfx_engaged, and ramps in after the first false', function () {
  var t = reverbBoot({ reverb: { crossfx_engaged: true } });
  var el = playRouted(t);
  var route = holdRoute(t, el);
  assert(route !== null);
  assert(isOut(route), 'held at the routing');
  t.clock.advance(3000);
  assert(isOut(route), 'held through the polls (204s keep the engaged state)');
  assert(t.server.queries.length >= 6);
  assert.equal(lastState(t).r, '1', 'reported as r all along: it never raises CrossFX\'s gate');
  serve(t, { reverb: { crossfx_engaged: false } });
  t.clock.advance(600);
  assert(isIn(route), 'in at the first false');
  assert.equal(route.send.gain.last()[0], 'target');
  assert(Math.abs(route.send.gain.last()[3] - 0.1 / 3) < 1e-12, 'over 100 ms');
});

test('reverb hold: after the routing, the wet waits for an answer received after it', function () {
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: true } });
  var el = playBlob(t);
  t.clock.advance(1600);          // answered: Slowed + Reverb, nothing engaged
  assert.equal(holdRoute(t, el), null, 'the context waits for a gesture');
  t.page.gesture('pointerdown', [t.doc]);
  assert.equal(holdRoute(t, el), null, 'never routed inside the gesture');
  t.clock.advance(2);             // resume() settles: statechange, routed; the answer comes 1 ms later
  var route = holdRoute(t, el);
  assert(route !== null, 'routed at the statechange the gesture brought');
  assert(isOut(route), 'the answer from before the routing is not trusted');
  t.clock.advance(520);
  assert(isIn(route), 'in at the next answer (a 204)');
});

test('reverb hold: with crossfx_available false the wet ramps in at the first answer after the routing', function () {
  var t = reverbBoot({ reverb: { crossfx_available: false, crossfx_engaged: false } });
  var el = playBlob(t);
  t.clock.advance(ROUTE_SETTLE_MS - 5);   // the routing's timer; its report is answered 1 ms later
  var route = holdRoute(t, el);
  assert(isOut(route), 'the answer that routed it came before the routing');
  t.clock.advance(520);
  assert(isIn(route), 'the next answer');
});

test('reverb hold: true arriving while the wet is in ramps it out within one poll', function () {
  var t = reverbBoot();
  var el = playBlob(t);
  t.clock.advance(600);
  var route = holdRoute(t, el);
  assert(isIn(route));
  serve(t, { reverb: { crossfx_engaged: true } });   // a Spotify tab engaged CrossFX's reverb
  t.clock.advance(520);
  assert(isOut(route), 'out at the next poll');
  assert(Math.abs(route.direct.gain.last()[3] - 0.02 / 3) < 1e-12, 'the direct path back over 20 ms');
  serve(t, { reverb: { crossfx_engaged: false } });
  t.clock.advance(520);
  assert(isIn(route), 'and in again when it ends');
});

test('reverb hold: taking over an element CrossFX was covering waits for its gate to fall', function () {
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: true } });
  var el = playBlob(t);
  t.clock.advance(1600);
  assert.equal(lastState(t).q, '0');
  assert.equal(lastState(t).r, '0', 'in p only: CrossFX covers it, and its gate rises');
  serve(t, { reverb: { crossfx_engaged: true } });
  t.clock.advance(520);
  t.page.gesture('keydown', [t.doc]);
  t.clock.advance(10);
  var route = holdRoute(t, el);
  assert(route !== null, 'routed after the gesture');
  t.clock.advance(1500);
  assert(isOut(route), 'held while the gate is up');
  assert.equal(lastState(t).r, '1');
  serve(t, { reverb: { crossfx_engaged: false } });   // the gate fell 1.5 s after the last p > r + q
  t.clock.advance(520);
  assert(isIn(route));
});

test('reverb strength: a new wet_db ramps the wet gain over 100 ms', function () {
  var t = reverbBoot();
  playBlob(t);
  t.clock.advance(600);
  var bus = holdBus(t);
  serve(t, { strength: 70, reverb: { strength: 70, wet_db: -2.5 } });
  t.clock.advance(520);
  var last = bus.wet.gain.last();
  assert.equal(last[0], 'target');
  assert(Math.abs(last[1] - Math.pow(10, -3.5 / 20)) < 1e-12, 'wet_db -2.5 plus the dry\'s -1 dB');
  assert(Math.abs(last[3] - 0.1 / 3) < 1e-12);
  assert.equal(t.cf.debug().audio.builds, 1, 'no new impulse for a level change');
});

test('reverb strength: a new rt60_s builds a second convolver and crossfades, then the old one goes', function () {
  var t = reverbBoot();
  playBlob(t);
  t.clock.advance(600);
  var bus = holdBus(t);
  var old = bus.convolvers[0];
  serve(t, { reverb: { rt60_s: 2.75 } });
  t.clock.advance(520);
  assert.equal(t.cf.debug().audio.builds, 1, 'under 0.1 s apart: the impulse stays');
  serve(t, { reverb: { rt60_s: 3.1 } });
  t.clock.advance(510);
  assert.equal(bus.convolvers.length, 2, 'two while they crossfade');
  var fresh = bus.convolvers[1];
  assert.equal(fresh.rt60, 3.1);
  assert.equal(fresh.node.buffer.length, Math.ceil(1.2 * 3.1 * 48000));
  // The warm-up (fix sc6): the new one is fed at 0 for rt60 / 6, then both crossfade.
  var warm = 3.1 / 6;
  var calls = fresh.out.gain.calls;
  assert.deepEqual(calls.slice(-3).map(function (c) { return c[0]; }), ['set', 'set', 'linear']);
  assert.equal(calls[calls.length - 3][1], 0, 'at 0 now');
  assert.equal(calls[calls.length - 2][1], 0, 'still 0 when the crossfade starts');
  assert(Math.abs(calls[calls.length - 2][2] - calls[calls.length - 3][2] - warm) < 1e-9, 'after rt60 / 6');
  assert.equal(fresh.out.gain.last()[1], fresh.gain, 'the new one fades in to its calibrated gain');
  assert.equal(old.out.gain.last()[0], 'linear');
  assert.equal(old.out.gain.last()[1], 0, 'the old one fades out to exactly 0');
  var span = old.out.gain.last()[2] - old.out.gain.calls[old.out.gain.calls.length - 2][2];
  assert(Math.abs(span - 0.1) < 1e-9, 'over 100 ms');
  assert(Math.abs(old.out.gain.calls[old.out.gain.calls.length - 2][2] - calls[calls.length - 2][2]) < 1e-9,
    'the two ramps start together, after the warm-up');
  t.clock.advance(200);
  assert.equal(bus.convolvers.length, 2, 'still warming up');
  t.clock.advance(Math.ceil(warm * 1000));
  assert.equal(bus.convolvers.length, 1);
  assert.equal(bus.convolvers[0], fresh);
  assert.equal(old.node.inputs.length + old.node.outputs.length + old.out.outputs.length, 0, 'disconnected');
  assert.equal(t.audio.liveConvolvers().length, 1);
  // A new damp_hz (a tuning change) rebuilds too.
  serve(t, { reverb: { damp_hz: 7000 } });
  t.clock.advance(520);
  assert.equal(t.cf.debug().audio.builds, 3);
});

test('reverb strength: a drag rebuilds at most four times a second, never more than two convolvers', function () {
  var t = reverbBoot();
  var el = playBlob(t);
  t.clock.advance(600);
  var rt60 = 2.2;
  var maxLive = 0;
  var start = t.clock.t;
  for (var i = 0; i < 40; i++) {
    rt60 = Math.round((rt60 + 0.12) * 100) / 100;
    if (rt60 > 4.9) rt60 = 2.2;
    serve(t, { reverb: { rt60_s: rt60 } });
    el.fire('volumechange');   // each event asks at once: answers every ~50 ms
    t.clock.advance(50);
    var live = t.audio.liveConvolvers().length;
    if (live > maxLive) maxLive = live;
    assert(holdBus(t).convolvers.length <= 2, 'never three convolvers');
  }
  var seconds = (t.clock.t - start) / 1000;
  var builds = t.cf.debug().audio.builds - 1;
  assert(t.server.queries.length > 40, 'the answers came that fast');
  assert(builds <= Math.ceil(seconds * 4) + 1, builds + ' builds in ' + seconds + ' s');
  // Each rebuild warms up for rt60 / 6 before the crossfade (sc6), and two convolvers at most:
  // a drag rebuilds about once per warm-up and crossfade.
  assert(builds >= 2, 'but it does follow the drag: ' + builds);
  assert(maxLive <= 2);
  t.clock.advance(3000);
  var bus = holdBus(t);
  assert.equal(bus.convolvers.length, 1);
  assert(Math.abs(bus.convolvers[0].rt60 - rt60) < 0.1, 'the last value wins: ' + bus.convolvers[0].rt60 + ' vs ' + rt60);
});

test('reverb strength: the rebuild throttle follows the impulse cost (FFT size), not a fixed 250 ms', function () {
  var t = reverbBoot();
  var gap = t.cf.debug().audio.rebuildGapMs;
  assert.equal(gap(48000, 2.7), 250, '48 kHz / 2.7 s keeps the 250 ms floor');
  assert.equal(gap(44100, 3.46), 250, '44.1 kHz / 3.46 s keeps the 250 ms floor');
  assert(gap(96000, 3.46) >= 250 && gap(96000, 3.46) > gap(48000, 3.46), '96 kHz waits longer');
  assert(gap(192000, 6) >= 800, '192 kHz / 6 s waits for its ~200 ms build: ' + gap(192000, 6));
  assert(gap(192000, 6) > gap(96000, 6), 'longer still at the higher rate');
  assert.equal(gap(NaN, 6), 250, 'bad rate keeps the floor');
  assert.equal(gap(48000, -1), 250, 'bad rt60 keeps the floor');
});

test('reverb strength: dragging at 192 kHz and 6 s does not rebuild four times a second', function () {
  var t = reverbBoot({ audio: { sampleRate: 192000 }, reverb: { rt60_s: 6 } });
  var el = playBlob(t);
  t.clock.advance(600);
  var bus = holdBus(t);
  var initial = t.cf.debug().audio.builds;
  var start = t.clock.t;
  var rt60 = 6;
  var maxLive = 0;
  for (var i = 0; i < 50; i++) {
    rt60 = Math.round((i % 2 === 0 ? 5.7 : 5.9) * 100) / 100;
    serve(t, { reverb: { rt60_s: rt60 } });
    el.fire('volumechange');
    t.clock.advance(50);
    var live = t.audio.liveConvolvers().length;
    if (live > maxLive) maxLive = live;
    assert(bus.convolvers.length <= 2, 'never three convolvers');
  }
  var seconds = (t.clock.t - start) / 1000;
  var builds = t.cf.debug().audio.builds - initial;
  // A fixed 250 ms gap would allow ~8 builds in 2.5 s; the cost-based gap allows at most ~3.
  assert(builds <= Math.ceil(seconds * 1000 / 800) + 1, builds + ' builds in ' + seconds + ' s');
  assert(builds >= 1, 'the drag still follows: ' + builds);
  assert(maxLive <= 2);
  t.clock.advance(3000);
  bus = holdBus(t);
  assert.equal(bus.convolvers.length, 1);
  assert(Math.abs(bus.convolvers[0].rt60 - 5.9) < 0.1, 'the last value wins: ' + bus.convolvers[0].rt60);
});

test('reverb strength: a new hp_hz re-calibrates the convolver gain; a new pre_ms glides the delay', function () {
  var t = reverbBoot();
  playBlob(t);
  t.clock.advance(600);
  var bus = holdBus(t);
  var before = bus.convolvers[0].gain;
  serve(t, { reverb: { hp_hz: 200, pre_ms: 22 } });
  t.clock.advance(520);
  assert.equal(bus.hp.frequency.value, 200);
  assert(bus.convolvers[0].gain > before, 'less power through a higher high-pass: more gain');
  assert.equal(bus.convolvers[0].out.gain.last()[1], bus.convolvers[0].gain);
  assert.equal(bus.pre.delayTime.last()[0], 'target');
  assert(Math.abs(bus.pre.delayTime.last()[1] - 0.022) < 1e-12);
});

test('reverb: power off, the fail-safe and the skip list put routed elements on their direct path', function () {
  var t = reverbBoot();
  var el = playBlob(t);
  t.clock.advance(600);
  var route = holdRoute(t, el);
  assert(isIn(route));
  serve(t, { mode: 'original', rate: null, reverb: null });   // CrossFX's power off
  t.clock.advance(520);
  assert(isOut(route), 'power off: plays normally');
  assert.equal(el.playbackRate, 1);
  serveMode(t, 'slowed_reverb');
  t.clock.advance(520);
  assert(isIn(route));
  t.server.status = 'down';   // refused: one retry (about 1 s), since CrossFX answered just now
  t.clock.advance(2000);
  assert(t.cf.debug().restored, 'the fail-safe');
  assert(isOut(route), 'no valid answer: no wet');
  assert.equal(el.playbackRate, 1);
  t.server.status = 'up';
  el.fire('play');
  t.clock.advance(100);
  assert(isOut(route), 'a play while a retry is scheduled waits for it (fix sa3)');
  t.clock.advance(4000);
  assert(isIn(route), 'back with the first valid answer, at the next retry');
  t.server.state.sites = { rev: 2, hook: [], guard: [], skip: ['example.com'] };
  serve(t, {});
  t.clock.advance(520);
  assert(t.cf.debug().quiet);
  assert(isOut(route), 'the served skip list: hands off');
});

test('reverb: an element given up by the stall guard leaves the reverb at once', function () {
  var t = reverbBoot({ state: { mode: 'speed', rate: 1.25, reverb_on: true } });
  var el = withPlayhead(t, playBlob(t));
  t.clock.advance(600);
  var route = holdRoute(t, el);
  assert(isIn(route));
  for (var i = 0; i < 3; i++) {
    el.fire('waiting');
    t.clock.advance(2000);
  }
  assert.equal(el.playbackRate, 1, 'given up: the page\'s rate');
  assert(isOut(route), 'and no wet');
  t.clock.advance(600);
  var q = lastState(t);
  assert.equal(q.r, '0');
  assert.equal(q.x, '1');
});
