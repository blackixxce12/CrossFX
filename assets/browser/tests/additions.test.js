// SPDX-License-Identifier: AGPL-3.0-or-later
// What revision 8 reads of CrossFX 1.3.0's answer: the reverb outside Slowed + Reverb
// (`reverb_on`), the frame's own rule (`rules`, `rule`), the page tools (`page`), the speed set on
// the page, and an older CrossFX that sends none of them.

function recordOf(t, el) {
  return t.cf.debug().record(el);
}
var SOME_PAGE = { badge: true, hold_rate: 2.5, keep_pitch: true,
  keys: [{ a: 'slower', c: 'KeyZ', s: true }, { a: 'hold', c: 'Numpad5', s: false }],
  text: { mode: 'Speed mode of CrossFX', slower: 'Slower' } };
function withPage(changes) {
  var page = {};
  for (var a in SOME_PAGE) page[a] = SOME_PAGE[a];
  for (var b in changes || {}) page[b] = changes[b];
  return page;
}

test('additions: an older CrossFX sends none of the fields, and nothing of them is in force', function () {
  var t = boot();
  var el = playingMedia(t);
  t.clock.advance(20);
  var applied = t.cf.debug().applied;
  assert.equal(applied.reverbOn, false);
  assert.equal(applied.rules, false);
  assert.equal(applied.rule, false);
  assert.equal(applied.page, null);
  assert.equal(recordOf(t, el).mine, true);
  assert.equal(recordOf(t, el).ours, true);
  var reverb = reverbBoot();
  playRouted(reverb);
  assert.equal(reverb.cf.debug().applied.reverbOn, true, 'Slowed + Reverb has it by itself');
  assert.equal(reverb.audio.sources.length, 1);
});

test('additions: no request carries more than revision 7 sent, whatever is served', function () {
  var t = boot({ server: new FakeServer({ rules: true, rule: true, reverb_on: false, page: SOME_PAGE }) });
  playingMedia(t);
  t.clock.advance(3000);
  assert(t.server.queries.length > 3);
  t.server.queries.forEach(function (q) {
    if (q.path !== '/v1/state') return;
    Object.keys(q.query).forEach(function (name) {
      assert('cvimprqxthejwosdkz'.indexOf(name) >= 0, 'unexpected ' + name);
    });
  });
});

test('additions: a field of the wrong type is as if it were absent', function () {
  ['yes', 1, null, {}].forEach(function (odd) {
    var t = reverbBoot({ state: { reverb_on: odd, rules: odd, rule: odd, page: odd } });
    var el = playRouted(t);
    var applied = t.cf.debug().applied;
    assert.equal(applied.reverbOn, true, JSON.stringify(odd));
    assert.equal(applied.rules, false);
    assert.equal(applied.rule, false);
    assert.equal(applied.page, null);
    assert(recordOf(t, el).route !== null);
  });
});

test('additions: Normal with the reverb routes the element and never writes its rate or pitch', function () {
  var t = reverbBoot({ state: { mode: 'original', rate: null, preserves_pitch: true, reverb_on: true } });
  var el = playRouted(t, { rate: 1.5, defaultRate: 1.5, pitch: false });
  t.clock.advance(3000);
  assert.equal(t.cf.debug().rate, null);
  assert.equal(recordOf(t, el).mine, true);
  assert.equal(recordOf(t, el).ours, false);
  assert.equal(recordOf(t, el).route.state, 'reverb');
  assert.equal(el._writes.length, 0, 'the element was never written to');
  assert.equal(el.playbackRate, 1.5);
  assert.equal(el.preservesPitch, false);
  assert.equal(lastState(t).p, '1');
  assert.equal(lastState(t).r, '1');
  assert.equal(t.cf.debug().sweeping, true, 'the live rules still run');
  // The user's own rate is not fought.
  el.playbackRate = 2;
  t.clock.advance(1200);
  assert.equal(el.playbackRate, 2);
  // Without the reverb it goes back to its direct path, untouched.
  serve(t, { mode: 'original', reverb_on: false, reverb: null });
  t.clock.advance(600);
  assert.equal(recordOf(t, el).mine, false);
  assert.equal(recordOf(t, el).route.state, 'direct');
  t.clock.advance(600);
  assert.equal(lastState(t).p, '0');
  assert.equal(t.cf.debug().sweeping, false);
});

test('additions: an element the page cannot reverb in Normal is reported to CrossFX (p > r + q)', function () {
  var t = reverbBoot({ state: { mode: 'original', rate: null, reverb_on: true } });
  playBlob(t, { mediaKeys: {} });
  t.clock.advance(1200);
  var q = lastState(t);
  assert.equal(q.p, '1');
  assert.equal(q.r, '0');
  assert.equal(q.q, '0');
});

test('additions: a short, a live and a streamed element get no reverb in Normal', function () {
  [{ duration: 5 }, { duration: Infinity }, { srcObject: { getTracks: function () {} } }].forEach(function (props) {
    var t = reverbBoot({ state: { mode: 'original', rate: null, reverb_on: true } });
    var el = playBlob(t, props);
    t.clock.advance(1200);
    assert.equal(recordOf(t, el).mine, false, JSON.stringify(props));
    assert.equal(recordOf(t, el).route, null);
    assert.equal(lastState(t).p, '0');
  });
});

test('additions: Speed with the reverb; the room stays when only the speed changes', function () {
  var t = reverbBoot();
  var el = playRouted(t, { rate: 1 });
  t.clock.advance(600);
  assert.equal(recordOf(t, el).route.state, 'reverb');
  serve(t, { mode: 'speed', rate: 1.25, reverb_on: true });
  t.clock.advance(600);
  assert.equal(el.playbackRate, 1.25);
  assert.equal(recordOf(t, el).route.state, 'reverb');
  assert.equal(t.audio.sources.length, 1);
  // To Normal with the reverb: the page's own rate comes back, the reverb stays.
  serve(t, { mode: 'original', rate: null, reverb_on: true });
  t.clock.advance(600);
  assert.equal(el.playbackRate, 1);
  assert.equal(recordOf(t, el).ours, false);
  assert.equal(recordOf(t, el).route.state, 'reverb');
  // `reverb_on: false` turns it off in Slowed + Reverb too.
  serve(t, { mode: 'slowed_reverb', rate: 0.85, reverb_on: false });
  t.clock.advance(600);
  assert.equal(el.playbackRate, 0.85);
  assert.equal(recordOf(t, el).route.state, 'direct');
});

test('additions: a source the stall guard gave up still gets the reverb of Normal, and no rate', function () {
  var t = reverbBoot({ state: { mode: 'speed', rate: 1.25, reverb_on: false } });
  var el = playRouted(t, { rate: 1, duration: 600 });
  assert.equal(el.playbackRate, 1.25);
  for (var i = 0; i < 3; i++) {
    el.fire('waiting');
    t.clock.advance(2000);
  }
  assert.equal(recordOf(t, el).stalled, true);
  assert.equal(el.playbackRate, 1);
  // Normal alone: nothing to do to it, and it is counted as before.
  serve(t, { mode: 'original', rate: null, reverb_on: false });
  t.clock.advance(1200);
  assert.equal(recordOf(t, el).mine, false);
  assert.equal(lastState(t).x, '1');
  el._writes = [];
  serve(t, { mode: 'original', rate: null, reverb_on: true });
  t.clock.advance(1200);
  assert.equal(recordOf(t, el).mine, true);
  assert.equal(recordOf(t, el).route.state, 'reverb');
  assert.equal(lastState(t).p, '1');
  assert.equal(lastState(t).r, '1');
  assert.equal(lastState(t).x, '0');
  // The same source in Speed again: the guard still holds for the rate.
  serve(t, { mode: 'speed', rate: 1.25, reverb_on: true });
  t.clock.advance(1200);
  assert.equal(recordOf(t, el).mine, false);
  assert.equal(recordOf(t, el).route.state, 'direct');
  assert.equal(lastState(t).x, '1');
  assert.equal(el.playbackRate, 1);
  assert.equal(el._writes.length, 0, 'the element was never written to');
});

test('additions: the fail-safe takes the reverb of Normal away and an answer brings it back', function () {
  var t = reverbBoot({ state: { mode: 'original', rate: null, reverb_on: true } });
  var el = playRouted(t);
  t.clock.advance(600);
  assert.equal(recordOf(t, el).route.state, 'reverb');
  t.server.status = 'down';
  t.clock.advance(5000);
  assert.equal(t.cf.debug().restored, true);
  assert.equal(recordOf(t, el).mine, false);
  assert.equal(recordOf(t, el).route.state, 'direct');
  t.server.status = 'up';
  t.clock.advance(20000);
  assert.equal(recordOf(t, el).mine, true);
  assert.equal(recordOf(t, el).route.state, 'reverb');
});

test('additions: a rule answered under the same version is taken', function () {
  var t = boot({ server: new FakeServer({ rules: true }) });
  var el = playingMedia(t, { rate: 1 });
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85);
  assert.equal(t.cf.debug().applied.rules, true);
  // The same version, but another list revision makes it a 200.
  t.server.state.rule = true;
  t.server.state.mode = 'original';
  t.server.state.rate = null;
  t.server.state.sites = { rev: 2, hook: [], guard: [], skip: [] };
  t.clock.advance(600);
  assert.equal(t.cf.debug().applied.rule, true);
  assert.equal(el.playbackRate, 1);
});

test('additions: the page tools are read, and what is broken in them is left out', function () {
  var read = function (page) {
    var t = boot({ server: new FakeServer({ page: page }) });
    playingMedia(t);
    t.clock.advance(20);
    return t.cf.debug().applied.page;
  };
  var page = read(SOME_PAGE);
  assert.equal(page.badge, true);
  assert.equal(page.holdRate, 2.5);
  assert.equal(page.keepPitch, true);
  assert.deepEqual(page.keys, [{ action: 'slower', code: 'KeyZ', shift: true },
    { action: 'hold', code: 'Numpad5', shift: false }]);
  assert.equal(page.text.slower, 'Slower');
  assert.equal(page.text.faster, '', 'a word that did not come');
  [[1.0, 1.05], [9, 4], ['fast', 2], [undefined, 2]].forEach(function (c) {
    assert.equal(read(withPage({ hold_rate: c[0] })).holdRate, c[1], JSON.stringify(c[0]));
  });
  [{ a: 'slower', c: 'ArrowLeft' }, { a: 'slower', c: 'Enter' }, { a: 'slower', c: 'Space' }, { a: 'slower', c: 'F1' },
    { a: 'slower', c: 'Keyz' }, { a: 'slower', c: 'KeyZZ' }, { a: 'slower', c: 'Digit' }, { a: 'slower', c: 'NumpadEnter' },
    { a: 'quit', c: 'KeyZ' }, { a: 'slower' }, { c: 'KeyZ' }, null, 'KeyZ', 7].forEach(function (key) {
    assert.deepEqual(read(withPage({ keys: [key] })).keys, [], JSON.stringify(key));
    assert.equal(read(withPage({ badge: false, keys: [key] })), null, 'nothing left: ' + JSON.stringify(key));
  });
  ['KeyA', 'Digit0', 'Digit9', 'Numpad0', 'NumpadAdd', 'IntlBackslash', 'Slash'].forEach(function (code) {
    assert.equal(read(withPage({ keys: [{ a: 'loop', c: code, s: false }] })).keys.length, 1, code);
  });
  assert.equal(read(withPage({ keys: [{ a: 'loop', c: 'KeyA' }, { a: 'loop', c: 'KeyB' }] })).keys.length, 1,
    'one key for one action');
  assert.deepEqual(read(withPage({ keys: 'KeyZ' })).keys, []);
  var long = read(withPage({ text: { slower: 'a'.repeat(61), faster: 5, live: 'b'.repeat(60) } })).text;
  assert.equal(long.slower, '');
  assert.equal(long.faster, '');
  assert.equal(long.live, 'b'.repeat(60));
});

test('additions: Hold goes before the speed set on the page, and that before the served one', function () {
  var t = boot({ server: new FakeServer({ page: SOME_PAGE }) });
  var el = playingMedia(t, { pitch: false });
  t.clock.advance(20);
  var local = t.cf.debug().local;
  assert.equal(t.cf.debug().rate, 0.85);
  assert.equal(el.preservesPitch, false);
  local.rate = 1.1;
  assert.equal(t.cf.debug().rate, 1.1);
  t.clock.advance(1000);
  assert.equal(el.playbackRate, 1.1);
  assert.equal(el.preservesPitch, true, 'a speed set on the page goes by the setting');
  local.hold = true;
  assert.equal(t.cf.debug().rate, 2.5);
  local.hold = false;
  assert.equal(t.cf.debug().rate, 1.1);
  // A new rate within the mode leaves it; a new mode, and page tools that went, do not.
  serve(t, { rate: 0.8 });
  t.clock.advance(600);
  assert.equal(t.cf.debug().rate, 1.1);
  serve(t, { mode: 'speed', rate: 1.25 });
  t.clock.advance(600);
  assert.equal(t.cf.debug().rate, 1.25);
  local.rate = 1.1;
  local.hold = true;
  delete t.server.state.page;
  serve(t, { rate: 1.3 });
  t.clock.advance(600);
  assert.equal(t.cf.debug().rate, 1.3);
  assert.equal(local.hold, false);
});

test('additions: keeping the pitch is switched on the fly, with no write to the rate', function () {
  var t = boot();
  var el = playingMedia(t, { pitch: true });
  t.clock.advance(20);
  assert.equal(el.preservesPitch, false);
  el._writes = [];
  serve(t, { preserves_pitch: true });
  t.clock.advance(600);
  assert.equal(el.preservesPitch, true);
  assert.equal(el.playbackRate, 0.85);
  assert.equal(el._writes.filter(function (w) { return /Rate$/.test(w[0]); }).length, 0);
  serve(t, { mode: 'original', rate: null, preserves_pitch: true });
  t.clock.advance(600);
  assert.equal(el.preservesPitch, true, 'the page\'s own value');
});
