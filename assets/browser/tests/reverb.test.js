// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb (design §4.6, §8.2): eligibility by blob: / same origin / crossOrigin / EME,
// a throwing createMediaElementSource, the context on demand (sticky activation, the autoplay
// policy, an element playing audibly, otherwise a gesture), one attempt per event, the pending
// count q and its 1 s window, and the re-evaluation on gestures, versions and loadstart.

function rec(t, el) {
  return t.cf.debug().record(el);
}
function audioView(t) {
  return t.cf.debug().audio;
}
function gesture(t) {
  t.page.gesture('pointerdown', [t.doc]);
}

test('reverb: an MSE (blob:) element is routed in Slowed + Reverb and reported as r, not q', function () {
  var t = reverbBoot();
  var el = playBlob(t);
  assert.equal(t.audio.created, 1, 'one context, made at the first answer (the element plays audibly)');
  assert(rec(t, el).route !== null, 'routed');
  assert.equal(el._audioSource.mediaElement, el);
  t.clock.advance(600);
  var q = lastState(t);
  assert.equal(q.p, '1');
  assert.equal(q.r, '1');
  assert.equal(q.q, '0');
  assert.equal(el.playbackRate, 0.85, 'the rate is the browser\'s as in Slowed');
});

test('reverb: same-origin and loaded CORS sources are eligible; cross-origin without CORS and EME are not', function () {
  var cases = [
    [{ currentSrc: 'https://example.com/media/track.mp4' }, true, 'same origin'],
    [{ currentSrc: 'HTTPS://EXAMPLE.COM/media/track.mp4' }, true, 'same origin, any case'],
    [{ currentSrc: 'https://cdn.example.net/track.mp4', crossOrigin: 'anonymous', readyState: 4 }, true, 'CORS, loaded'],
    [{ currentSrc: 'https://cdn.example.net/track.mp4', crossOrigin: 'anonymous', readyState: 0 }, false, 'CORS, not loaded'],
    [{ currentSrc: 'https://cdn.example.net/track.mp4' }, false, 'cross-origin, no CORS'],
    [{ currentSrc: 'https://example.com.evil.net/track.mp4' }, false, 'a look-alike host'],
    [{ currentSrc: 'https://example.com:8443/track.mp4' }, false, 'another port'],
    [{ currentSrc: 'http://example.com/track.mp4' }, false, 'another scheme'],
    [{ currentSrc: 'data:audio/wav;base64,AAAA' }, false, 'data:'],
    [{ currentSrc: '' }, false, 'no source URL (srcObject)'],
    [{ mediaKeys: {} }, false, 'EME'],
  ];
  cases.forEach(function (c) {
    var t = reverbBoot();
    var el = playBlob(t, c[0]);
    t.clock.advance(600);
    assert.equal(rec(t, el).route !== null, c[1], c[2]);
    var q = lastState(t);
    assert.equal(q.p, '1', c[2]);
    assert.equal(q.q, '0', c[2] + ': never pending');
    assert.equal(q.r, c[1] ? '1' : '0', c[2]);
    if (!c[1]) assert.equal(t.audio.created, 0, c[2] + ': no context for an element the page cannot reverb');
  });
});

test('reverb: a lasting condition is per source and re-armed at loadstart', function () {
  var t = reverbBoot();
  var el = playBlob(t, { currentSrc: 'https://cdn.example.net/track.mp4' });
  t.clock.advance(600);
  assert(rec(t, el).reverbNo, 'not eligible for this source');
  assert.equal(t.audio.created, 0);
  // The next video autoplays in the same element, from MSE (the element plays audibly).
  el.currentSrc = TEST_BLOB;
  el.fire('loadstart');
  assert.equal(rec(t, el).reverbNo, false);
  assert.equal(t.audio.created, 1, 'made without a gesture: the element plays audibly');
  assert(rec(t, el).route !== null, 'routed after loadstart');
});

test('reverb: a throwing createMediaElementSource makes the element not eligible for good', function () {
  var t = reverbBoot({ audio: { throwFor: function (el) { return el.siteSource === true; } } });
  var el = playBlob(t, { siteSource: true });
  t.clock.advance(600);
  assert.equal(rec(t, el).route, null);
  assert(rec(t, el).reverbNever);
  var q = lastState(t);
  assert.equal(q.p, '1');
  assert.equal(q.r, '0');
  assert.equal(q.q, '0', 'counts for CrossFX at once');
  var calls = t.audio.sourceCalls;
  el.fire('loadstart');
  el.fire('playing');
  gesture(t);
  t.clock.advance(2000);
  assert.equal(t.audio.sourceCalls, calls, 'never tried again');
  assert.equal(lastState(t).p, '1');
  assert.equal(lastState(t).r, '0');
  // The element still plays: nothing of ours is connected to it.
  assert.equal(el.playbackRate, 0.85);
});

test('reverb: a suspended context is never used, and the element is not marked not eligible', function () {
  var resumes = false;
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: function () { return resumes; } },
    navigator: { userAgentData: {}, userActivation: { hasBeenActive: true } } });
  var el = playBlob(t);
  assert.equal(t.audio.created, 1, 'made: sticky activation');
  t.clock.advance(600);
  assert.equal(audioView(t).state, 'suspended');
  assert.equal(rec(t, el).route, null, 'nothing routed into a suspended context');
  assert.equal(t.audio.sourceCalls, 0);
  assert.equal(rec(t, el).reverbNo, false);
  assert.equal(rec(t, el).reverbNever, false);
  t.clock.advance(2000);
  assert.equal(t.audio.resumes, 0, 'no resume() outside a gesture');
  assert.equal(lastState(t).q, '0', 'the window ended');
  assert.equal(lastState(t).p, '1', 'CrossFX covers it meanwhile');
  resumes = true;
  gesture(t);
  assert.equal(t.audio.resumes, 1);
  t.clock.advance(10);
  assert.equal(audioView(t).state, 'running');
  assert(rec(t, el).route !== null, 'routed once the context runs');
  assert.equal(t.audio.created, 1, 'the same context');
  t.clock.advance(600);
  assert.equal(lastState(t).r, '1');
});

test('reverb: without a gesture the context is made on sticky activation or the autoplay policy only', function () {
  var navigators = [
    [{ userAgentData: {}, userActivation: { hasBeenActive: true } }, 1, 'sticky activation'],
    [{ getAutoplayPolicy: function (kind) { return kind === 'audiocontext' ? 'allowed' : 'disallowed'; } }, 1,
      'getAutoplayPolicy allowed'],
    [{ getAutoplayPolicy: function () { return 'allowed-muted'; } }, 0, 'getAutoplayPolicy allowed-muted'],
    [{ getAutoplayPolicy: function () { throw new Error('page'); } }, 0, 'a throwing getAutoplayPolicy'],
    [{ userAgentData: {}, userActivation: { hasBeenActive: false } }, 0, 'no activation'],
    [{ userAgentData: {} }, 0, 'nothing known'],
  ];
  navigators.forEach(function (c) {
    var t = reverbBoot({ navigator: c[0] });
    // A paused element, ours and audible: it wants the reverb, but does not play yet.
    var el = blobMedia(t);
    el.fire('loadstart');
    t.clock.advance(600);
    assert.equal(el.playbackRate, 0.85, c[2] + ': ours');
    assert.equal(t.audio.created, c[1], c[2]);
    assert.equal(rec(t, el).route !== null, c[1] === 1, c[2]);
  });
});

test('reverb: the mode switched from CrossFX mid-play makes the context without a gesture', function () {
  var t = reverbBoot({ state: { mode: 'slowed', reverb: undefined } });
  delete t.server.state.reverb;
  var el = playBlob(t);
  t.clock.advance(600);
  assert.equal(t.audio.created, 0, 'Slowed: no context');
  assert.equal(lastState(t).r, '0');
  serveMode(t, 'slowed_reverb');
  t.clock.advance(600);
  assert.equal(t.audio.created, 1, 'made: the element plays audibly');
  assert(rec(t, el).route !== null);
  t.clock.advance(600);
  assert.equal(lastState(t).r, '1');
});

test('reverb: no context until a gesture otherwise; muted autoplay never makes one', function () {
  var t = reverbBoot();
  var paused = blobMedia(t);
  paused.fire('loadstart');
  var preview = playBlob(t, { muted: true });
  t.clock.advance(3000);
  assert.equal(t.audio.created, 0, 'a paused element and a muted preview');
  assert.equal(audioView(t).attempts, 0);
  assert.equal(rec(t, preview).route, null);
  gesture(t);
  assert.equal(t.audio.created, 1, 'the gesture makes it');
  assert(rec(t, paused).route !== null, 'the paused, audible element is routed');
  assert.equal(rec(t, preview).route, null, 'the muted one is not');
  preview.muted = false;
  preview.fire('volumechange');
  assert(rec(t, preview).route !== null, 'unmuted: routed at volumechange');
  assert.equal(t.audio.created, 1, 'one context per frame');
});

test('reverb: at most one creation or resume() per gesture or event: no stream of attempts', function () {
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: false } });
  var el = blobMedia(t);
  el.fire('loadstart');
  t.clock.advance(600);
  assert.equal(t.audio.created, 0);
  gesture(t);
  assert.equal(t.audio.created, 1, 'made at the gesture, and it stays suspended');
  assert.equal(t.audio.resumes, 0, 'a new context is not resumed at once');
  gesture(t);
  gesture(t);
  assert.equal(t.audio.resumes, 0, 'nothing while the attempt waits (500 ms)');
  t.clock.advance(600);
  gesture(t);
  assert.equal(t.audio.resumes, 1, 'the next gesture resumes it');
  for (var i = 0; i < 10; i++) {
    el.fire('volumechange');
    el.fire('loadstart');
  }
  serve(t, { rate: 0.8 });
  t.clock.advance(1200);
  assert.equal(t.audio.resumes, 1, 'events and versions never resume a context that did not start');
  assert.equal(t.audio.created, 1, 'and never make a second one');
  assert.equal(rec(t, el).route, null);
});

test('reverb: a context that starts a little later is used then (statechange)', function () {
  var t = reverbBoot({ audio: { state: 'suspended', startAfter: 30 } });
  var el = playBlob(t);
  assert.equal(t.audio.created, 1);
  assert.equal(rec(t, el).route, null);
  t.clock.advance(40);
  assert(rec(t, el).route !== null, 'routed at statechange');
});

test('reverb: a running context suspended later is resumed once at statechange and again at a gesture', function () {
  var t = reverbBoot({ audio: { resumeWorks: false } });
  var el = playBlob(t);
  assert(rec(t, el).route !== null);
  t.audio.context().setState('suspended');
  assert.equal(t.audio.resumes, 1, 'resumed at statechange');
  t.clock.advance(600);
  assert.equal(t.audio.resumes, 1, 'not again by itself');
  t.audio.options.resumeWorks = true;
  gesture(t);
  assert.equal(t.audio.resumes, 2, 'and at the next gesture');
  t.clock.advance(10);
  assert.equal(audioView(t).state, 'running');
  assert.equal(t.audio.sourceCalls, 1, 'the element stays routed, never routed twice');
});

test('reverb: q while pending from the first version >= mode_since, cleared within 1 s', function () {
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: false },
    navigator: { userAgentData: {}, userActivation: { hasBeenActive: true } } });
  var el = playBlob(t);
  var since = t.clock.t;
  t.clock.advance(520);
  var q = lastState(t);
  assert.equal(q.p, '1');
  assert.equal(q.q, '1', 'pending at the poll inside the window');
  assert.equal(q.r, '0');
  var n = t.net.count('/v1/state');
  t.clock.advance(since + 1000 - t.clock.t + 2);
  assert(t.net.count('/v1/state') > n, 'reported at once when the window ends');
  assert.equal(lastState(t).q, '0');
  assert.equal(lastState(t).p, '1');
  // A rate change within the mode opens no new window.
  serve(t, { rate: 0.8 });
  t.clock.advance(600);
  assert.equal(el.playbackRate, 0.8, 'the new rate, with no restore in between');
  assert.equal(lastState(t).q, '0', 'no new pending window');
  // A new mode_since does.
  serveMode(t, 'slowed');
  t.clock.advance(600);
  var from = t.server.queries.length;
  serveMode(t, 'slowed_reverb');
  t.clock.advance(2000);
  var qs = t.server.queries.slice(from).map(function (entry) {
    return entry.query.q;
  });
  assert(qs.indexOf('1') >= 0, 'a new window for the new mode_since: ' + qs.join(','));
  assert.equal(qs[qs.length - 1], '0', 'and it ends');
  assert(qs.filter(function (v) { return v === '1'; }).length <= 2, 'about 1 s: one or two polls');
});

test('reverb: loadstart opens a new pending window; a paused element is never pending', function () {
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: false },
    navigator: { userAgentData: {}, userActivation: { hasBeenActive: true } } });
  var el = playBlob(t);
  t.clock.advance(1600);
  assert.equal(lastState(t).q, '0');
  el.fire('loadstart');
  t.clock.advance(300);
  assert.equal(lastState(t).q, '1', 'the next video: pending again');
  t.clock.advance(1200);
  assert.equal(lastState(t).q, '0');
  var other = blobMedia(t);
  other.fire('loadstart');
  t.clock.advance(600);
  assert.equal(lastState(t).q, '0', 'paused: not in p, never q');
});

test('reverb: re-evaluated on a gesture, a version change and loadstart', function () {
  // A gesture: shown above. A version change: the element becomes audible between polls and
  // the next 200 routes it (no event of its own).
  var t = reverbBoot();
  var el = playBlob(t, { volume: 0 });
  t.clock.advance(600);
  assert.equal(rec(t, el).route, null, 'volume 0: not audible');
  el.volume = 1;   // no volumechange event (a page that sets the property silently)
  serve(t, { reverb: { wet_db: -5 } });
  t.clock.advance(600);
  assert(rec(t, el).route !== null, 'routed at the version change');
  // loadstart: an element whose source was cross-origin becomes MSE.
  var other = playBlob(t, { currentSrc: 'https://cdn.example.net/a.mp4' });
  t.clock.advance(600);
  assert.equal(rec(t, other).route, null);
  other.currentSrc = TEST_BLOB;
  other.fire('loadstart');
  assert(rec(t, other).route !== null, 'routed at loadstart');
});

test('reverb: one context per frame however many elements and mode changes', function () {
  var t = reverbBoot();
  for (var i = 0; i < 5; i++) playBlob(t);
  t.clock.advance(600);
  serveMode(t, 'original');
  t.clock.advance(600);
  serveMode(t, 'slowed_reverb');
  t.clock.advance(600);
  for (var j = 0; j < 3; j++) playBlob(t);
  t.clock.advance(600);
  assert.equal(t.audio.created, 1);
  assert.equal(t.audio.sources.length, 8, 'each element routed once');
  assert.equal(lastState(t).r, '8');
});

test('reverb: none in Normal, Slowed or Speed; none while dormant, duplicate or without Web Audio', function () {
  ['original', 'slowed', 'speed'].forEach(function (mode) {
    var t = reverbBoot();
    serveMode(t, mode);
    playBlob(t);
    gesture(t);
    t.clock.advance(2000);
    assert.equal(t.audio.created, 0, mode);
  });
  var dormant = reverbBoot({ store: {} });
  dormant.server.status = 'down';
  var el = playBlob(dormant);
  dormant.clock.advance(2000);
  gesture(dormant);
  assert.equal(dormant.audio.created, 0, 'dormant: no context before a valid answer wakes it');
  // A served reverb without the mode, or the mode without a reverb block: none either.
  var odd = reverbBoot({ state: { mode: 'slowed' } });
  playBlob(odd);
  odd.clock.advance(600);
  assert.equal(odd.audio.created, 0, 'a reverb block outside Slowed + Reverb');
  var bare = reverbBoot();
  delete bare.server.state.reverb;
  playBlob(bare);
  bare.clock.advance(600);
  assert.equal(bare.audio.created, 0, 'Slowed + Reverb without a reverb block');
  // No Web Audio at all: Slowed + Reverb still plays at the rate, CrossFX covers the reverb.
  var clock = new FakeClock();
  var none = boot({ clock: clock, server: new FakeServer({ mode: 'slowed_reverb', reverb: REVERB_DEFAULTS }) });
  var plain = playBlob(none);
  none.clock.advance(600);
  assert.equal(plain.playbackRate, 0.85);
  assert.equal(lastState(none).p, '1');
  assert.equal(lastState(none).r, '0');
  assert.equal(lastState(none).q, '0');
  // A constructor that throws: broken for this load, never tried again.
  var throwing = reverbBoot({ audio: { throwOnCreate: true } });
  var x = playBlob(throwing);
  throwing.clock.advance(600);
  gesture(throwing);
  assert(throwing.cf.debug().audio.broken);
  assert.equal(throwing.cf.debug().audio.attempts, 1);
  assert.equal(x.playbackRate, 0.85);
  assert.equal(el.playbackRate, 1, 'the dormant frame never took the element');
});
