// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb (design §4.6, §8.2): eligibility by blob: / a CORS-mode load / EME /
// sinkId, a throwing createMediaElementSource, the context on demand (only for a playing
// element that wants it), the routing after the element settled and never inside a page
// event, one attempt per event, the pending count q and its 1 s window, the re-evaluation on
// gestures, versions and loadstart, and the context's suspension while nothing routed plays.

function rec(t, el) {
  return t.cf.debug().record(el);
}
function audioView(t) {
  return t.cf.debug().audio;
}
function gesture(t) {
  t.page.gesture('pointerdown', [t.doc]);
}

test('reverb: an MSE (blob:) element is routed once it settled, and reported as r, not q', function () {
  var t = reverbBoot();
  var el = playBlob(t);
  assert.equal(t.audio.created, 1, 'one context, made at the first answer (the element plays audibly)');
  assert.equal(rec(t, el).route, null, 'not routed at once: the page\'s play-time setup goes first (sb3)');
  t.clock.advance(ROUTE_SETTLE_MS - 20);
  assert.equal(rec(t, el).route, null);
  t.clock.advance(30);
  assert(rec(t, el).route !== null, 'routed after ROUTE_SETTLE_MS of playing');
  assert.equal(el._audioSource.mediaElement, el);
  t.clock.advance(600);
  var q = lastState(t);
  assert.equal(q.p, '1');
  assert.equal(q.r, '1');
  assert.equal(q.q, '0');
  assert.equal(el.playbackRate, 0.85, 'the rate is the browser\'s as in Slowed');
});

test('reverb: blob: and loaded CORS-mode sources are eligible; a same-origin URL alone is not (sa1, sb1, sc1)', function () {
  var cases = [
    [{}, true, 'blob: (MSE)'],
    [{ currentSrc: 'https://example.com/media/track.mp4' }, false, 'same origin: it may redirect cross-origin'],
    [{ currentSrc: 'https://example.com/download/x.mp3', tag: 'audio' }, false,
      'a same-origin URL that the server redirects to its storage host'],
    [{ currentSrc: 'https://cdn.example.net/track.mp4', crossOrigin: 'anonymous' }, false,
      'crossorigin set, but not at the loadstart the script saw'],
    [{ currentSrc: 'https://cdn.example.net/track.mp4' }, false, 'cross-origin, no CORS'],
    [{ currentSrc: 'data:audio/wav;base64,AAAA' }, false, 'data:'],
    [{ currentSrc: '' }, false, 'no source URL (srcObject)'],
    [{ mediaKeys: {} }, false, 'EME'],
    [{ sinkId: 'a1b2c3' }, false, 'an output device the page chose (sa4, sc4)'],
    [{ sinkId: '' }, true, 'the default output device'],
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
  // A CORS-mode load: crossorigin at its loadstart, eligible once it loaded.
  var t = reverbBoot();
  var el = corsMedia(t);
  t.clock.advance(600);
  assert.equal(rec(t, el).reverbNo, false, 'loading: not decided yet');
  el.readyState = 4;
  el.fire('loadedmetadata');
  el.play();
  t.clock.advance(600);
  assert(rec(t, el).route !== null, 'a CORS-mode load that loaded');
  // One that never loads (a CORS failure) is never routed, and not marked either.
  var u = reverbBoot();
  var fails = corsMedia(u);
  fails.play();
  u.clock.advance(2000);
  assert.equal(rec(u, fails).route, null);
  assert.equal(u.audio.created, 0);
});

test('reverb: a CORS-mode source checked at its loadstart is "not yet", not refused (sa6)', function () {
  var t = reverbBoot();
  // The first source, ours and not routed (paused), MSE.
  var el = blobMedia(t);
  el.fire('loadstart');
  t.clock.advance(600);
  assert.equal(el.playbackRate, 0.85, 'ours');
  // The next source is CORS: at its loadstart readyState is 0 and the element is still ours.
  el.currentSrc = 'https://cdn.example.net/next.mp4';
  el.crossOrigin = 'anonymous';
  el.readyState = 0;
  el.fire('loadstart');
  t.clock.advance(1);
  assert.equal(rec(t, el).reverbNo, false, 'not refused for the source');
  el.readyState = 1;
  el.fire('loadedmetadata');
  el.play();
  t.clock.advance(600);
  assert(rec(t, el).route !== null, 'routed once loaded and playing');
  assert.equal(lastState(t).r, '1');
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
  el.fire('playing');
  assert.equal(t.audio.created, 1, 'made without a gesture: the element plays audibly');
  assert.equal(rec(t, el).route, null, 'not inside the event');
  settle(t);
  assert(rec(t, el).route !== null, 'routed after loadstart, once settled');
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

test('reverb: a page that makes its own source in its play or playing handler makes it first (sb3, sc2)', function () {
  ['play', 'playing'].forEach(function (type) {
    var t = reverbBoot();
    var own = new FakeAudio({ clock: t.clock });
    var pageCtx = new own.Ctor();
    var thrown = null;
    var el = blobMedia(t);
    el.fire('loadstart');
    t.clock.advance(600);
    assert.equal(el.playbackRate, 0.85, type + ': ours, paused');
    // The page's own handler on the element (target phase: after the script's capture one).
    el.addEventListener(type, function () {
      try {
        pageCtx.createMediaElementSource(el);
      } catch (e) {
        thrown = e;
      }
    });
    gesture(t);                     // the click on the play button
    assert.equal(t.audio.created, 0, type + ': a gesture with nothing playing makes no context');
    el.play();
    t.clock.advance(2000);
    assert.equal(thrown, null, type + ': the page\'s own call worked');
    assert.equal(el._audioSource.context, pageCtx, type + ': the page\'s source');
    assert(rec(t, el).reverbNever, type + ': ours fell cleanly to "not eligible"');
    assert.equal(lastState(t).r, '0');
    assert.equal(lastState(t).p, '1', 'CrossFX covers it');
  });
});

test('reverb: a suspended context is never used, and the element is not marked not eligible', function () {
  var resumes = false;
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: function () { return resumes; } } });
  var el = playBlob(t);
  assert.equal(t.audio.created, 1, 'made: the element plays');
  t.clock.advance(600);
  assert.equal(audioView(t).state, 'suspended');
  assert.equal(rec(t, el).route, null, 'nothing routed into a suspended context');
  assert.equal(t.audio.sourceCalls, 0);
  assert.equal(rec(t, el).reverbNo, false);
  assert.equal(rec(t, el).reverbNever, false);
  t.clock.advance(2000);
  assert.equal(t.audio.resumes, 0, 'no resume() outside a gesture for a context that never ran');
  assert.equal(lastState(t).q, '0', 'the window ended');
  assert.equal(lastState(t).p, '1', 'CrossFX covers it meanwhile');
  resumes = true;
  gesture(t);
  assert.equal(t.audio.resumes, 1);
  t.clock.advance(10);
  assert.equal(audioView(t).state, 'running');
  assert(rec(t, el).route !== null, 'routed at the statechange once the context runs');
  assert.equal(t.audio.created, 1, 'the same context');
  t.clock.advance(600);
  assert.equal(lastState(t).r, '1');
});

test('reverb: a paused element never makes a context, whatever the policy or a gesture (sc2)', function () {
  var navigators = [
    { userAgentData: {}, userActivation: { hasBeenActive: true } },
    { getAutoplayPolicy: function () { return 'allowed'; } },
    { userAgentData: {} },
  ];
  navigators.forEach(function (nav, i) {
    var t = reverbBoot({ navigator: nav });
    var els = [blobMedia(t), blobMedia(t), blobMedia(t)];   // a page of preloaded players
    els.forEach(function (el) {
      el.fire('loadstart');
    });
    t.clock.advance(600);
    assert.equal(els[0].playbackRate, 0.85, 'case ' + i + ': ours');
    gesture(t);
    t.page.gesture('keydown', [t.doc]);
    t.clock.advance(600);
    assert.equal(t.audio.created, 0, 'case ' + i + ': no context');
    assert.equal(t.audio.sourceCalls, 0, 'case ' + i + ': nothing routed');
    // The one the user plays gets it.
    els[1].play();
    t.clock.advance(5);
    assert.equal(t.audio.created, 1, 'case ' + i + ': made at its play');
    settle(t);
    assert(rec(t, els[1]).route !== null);
    assert.equal(rec(t, els[0]).route, null, 'case ' + i + ': the paused ones stay out');
    assert.equal(rec(t, els[2]).route, null);
  });
});

test('reverb: the mode switched from CrossFX mid-play routes at the answer', function () {
  var t = reverbBoot({ state: { mode: 'slowed', reverb: undefined } });
  delete t.server.state.reverb;
  var el = playBlob(t);
  t.clock.advance(600);
  assert.equal(t.audio.created, 0, 'Slowed: no context');
  assert.equal(lastState(t).r, '0');
  serveMode(t, 'slowed_reverb');
  t.clock.advance(520);
  assert.equal(t.audio.created, 1, 'made: the element plays audibly');
  assert(rec(t, el).route !== null, 'it has played for long: routed at the answer');
  t.clock.advance(600);
  assert.equal(lastState(t).r, '1');
});

test('reverb: muted autoplay never makes a context; unmuting routes it at a timer, not in the event', function () {
  var t = reverbBoot();
  var preview = playBlob(t, { muted: true });
  t.clock.advance(3000);
  assert.equal(t.audio.created, 0, 'a muted preview');
  assert.equal(audioView(t).attempts, 0);
  assert.equal(rec(t, preview).route, null);
  preview.muted = false;
  preview.fire('volumechange');
  assert.equal(t.audio.created, 1, 'the context at volumechange');
  assert.equal(rec(t, preview).route, null, 'not inside the page\'s volumechange');
  t.clock.advance(2);
  assert(rec(t, preview).route !== null, 'routed right after');
  gesture(t);
  assert.equal(t.audio.created, 1, 'one context per frame');
});

test('reverb: at most one creation or resume() per gesture or event: no stream of attempts', function () {
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: false } });
  var el = playBlob(t);
  assert.equal(t.audio.created, 1, 'made at the first answer, and it stays suspended');
  assert.equal(t.audio.resumes, 0, 'a new context is not resumed at once');
  gesture(t);
  gesture(t);
  assert.equal(t.audio.resumes, 0, 'nothing while the attempt waits (500 ms)');
  t.clock.advance(600);
  gesture(t);
  assert.equal(t.audio.resumes, 1, 'the next gesture resumes it');
  t.clock.advance(600);
  for (var i = 0; i < 10; i++) {
    el.fire('volumechange');
    el.fire('loadstart');
    el.fire('playing');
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
  assert.equal(audioView(t).state, 'running');
  settle(t);
  assert(rec(t, el).route !== null, 'routed once it settled in the running context');
});

test('reverb: a running context suspended later is resumed once at statechange and again at a gesture', function () {
  var t = reverbBoot({ audio: { resumeWorks: false } });
  var el = playRouted(t);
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
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: false } });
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
  var t = reverbBoot({ audio: { state: 'suspended', resumeWorks: false } });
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

test('reverb: re-evaluated on a version change and loadstart', function () {
  // A version change: the element becomes audible between polls and the next 200 routes it
  // (no event of its own).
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
  other.fire('playing');
  settle(t);
  assert(rec(t, other).route !== null, 'routed after loadstart');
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
