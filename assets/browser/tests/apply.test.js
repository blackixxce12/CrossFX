// SPDX-License-Identifier: AGPL-3.0-or-later
// Apply and restore as far as this stage has them (design §2.1.4, §2.1.5 budget): the page's
// own values come back exactly, untouched elements stay untouched, the toFixed(3) guard, the
// pitch names only where the engine has them, refused writes, and the bounded fight.

function slowed(t, props) {
  var el = playingMedia(t, props);
  t.clock.advance(20);
  return el;
}

function goNormal(t) {
  t.server.state.rate = null;
  t.server.state.mode = 'original';
  t.server.state.version++;
  t.server.state.mode_since = t.server.state.version;
  t.clock.advance(600);
}

test('apply: rate, default rate and pitch written; the page\'s values come back exactly', function () {
  var t = boot();
  var el = slowed(t, { rate: 1.1, defaultRate: 1.05, pitch: true });
  assert.equal(el.playbackRate, 0.85);
  assert.equal(el.defaultPlaybackRate, 0.85);
  assert.equal(el.preservesPitch, false);
  assert.deepEqual(el._writes.map(function (w) { return w[0]; }),
    ['preservesPitch', 'defaultPlaybackRate', 'playbackRate'], 'pitch first, then default, then rate');
  el._writes = [];
  goNormal(t);
  assert.equal(el.playbackRate, 1.1);
  assert.equal(el.defaultPlaybackRate, 1.05);
  assert.equal(el.preservesPitch, true);
  assert.deepEqual(el._writes, [['preservesPitch', true], ['defaultPlaybackRate', 1.05], ['playbackRate', 1.1]]);
  el._writes = [];
  t.clock.advance(5000);
  assert.equal(el._writes.length, 0, 'never written again in Normal');
});

test('apply: elements not eligible are never touched, and nothing is written as 1.0', function () {
  var t = boot();
  var short = slowed(t, { duration: 5, rate: 1 });
  var unknown = slowed(t, { duration: NaN });
  var stream = slowed(t, { srcObject: { getTracks: function () { return []; } } });
  var live = slowed(t, { duration: Infinity });
  [short, unknown, stream, live].forEach(function (el) {
    assert.equal(el._writes.length, 0);
  });
  goNormal(t);
  [short, unknown, stream, live].forEach(function (el) {
    assert.equal(el._writes.length, 0);
  });
});

test('apply: an element that becomes eligible (metadata) is taken then', function () {
  var t = boot();
  var el = slowed(t, { duration: NaN });
  assert.equal(el._writes.length, 0);
  el.duration = 240;
  el.fire('loadedmetadata');
  assert.equal(el.playbackRate, 0.85);
});

test('apply: the toFixed(3) guard skips a write that changes nothing', function () {
  var t = boot();
  var el = slowed(t, { rate: 0.8501, defaultRate: 0.85 });
  assert.deepEqual(el._writes.map(function (w) { return w[0]; }), ['preservesPitch']);
  assert.equal(el.playbackRate, 0.8501);
});

test('apply: the pitch aliases only where the engine has them', function () {
  var t = boot({ pitchNames: ['preservesPitch', 'mozPreservesPitch'] });
  var el = slowed(t);
  assert.equal(el.mozPreservesPitch, false);
  assert(!Object.prototype.hasOwnProperty.call(el, 'webkitPreservesPitch'), 'no expando');
  var plain = boot();
  var other = slowed(plain);
  assert(!Object.prototype.hasOwnProperty.call(other, 'mozPreservesPitch'));
  assert(!Object.prototype.hasOwnProperty.call(other, 'webkitPreservesPitch'));
});

test('apply: a refused write is caught and the others still go through', function () {
  var t = boot();
  var el = t.page.media({ duration: 300 });
  el._throwOn.preservesPitch = true;
  el.play();
  t.clock.advance(30);
  assert.equal(el.playbackRate, 0.85);
  assert.equal(t.cf.debug().inert, '');
  var other = t.page.media({ duration: 300 });
  other._throwOn.playbackRate = true;
  other.play();
  t.clock.advance(30);
  assert.equal(other.defaultPlaybackRate, 0.85);
});

test('fight: a foreign ratechange is re-applied; more than 20 in 10 s gives up until loadstart', function () {
  var t = boot();
  var el = slowed(t);
  for (var i = 0; i < 20; i++) {
    el.playbackRate = 1;       // the page sets it back
    t.clock.advance(2);
    assert.equal(el.playbackRate, 0.85, 'reasserted ' + i);
  }
  el.playbackRate = 1.5;
  t.clock.advance(2);
  assert.equal(el.playbackRate, 1.5, 'given up: the page keeps its value');
  assert.equal(t.cf.debug().record(el).givenUp, true);
  t.clock.advance(1000);
  assert.equal(el.playbackRate, 1.5);
  assert.equal(lastQuery(t.server, '/v1/state').x, '1', 'given up counts as uncontrolled');
  el.fire('loadstart');
  assert.equal(el.playbackRate, 0.85, 'a new source re-arms it');
  goNormal(t);
  assert.equal(el.playbackRate, 1.5, 'Normal puts back the page\'s last own value');
});

test('fight: a new mode re-arms every element', function () {
  var t = boot();
  var el = slowed(t);
  for (var i = 0; i < 21; i++) {
    el.playbackRate = 1;
    t.clock.advance(2);
  }
  assert.equal(t.cf.debug().record(el).givenUp, true);
  t.server.state.rate = 1.25;
  t.server.state.mode = 'speed';
  t.server.state.version++;
  t.server.state.mode_since = t.server.state.version;
  t.clock.advance(600);
  assert.equal(el.playbackRate, 1.25);
});
