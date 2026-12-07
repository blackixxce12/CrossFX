// SPDX-License-Identifier: AGPL-3.0-or-later
// Sites that set the rate back (design §2.1.5) and the sweep (§2.1.4): the write budget, the
// fight's re-arm on loadstart, a page change of the default rate or the pitch flag, the
// guard's accessors on the guard-list hosts only (the spoof mode of owner's answer 11), and
// the four modes as the page applies them (§3).

function slowedGuarded(url, props, options) {
  var opts = options || {};
  opts.url = url;
  var t = boot(opts);
  var el = t.page.media(props || { duration: 300 });
  el.play();
  t.clock.advance(30);
  return { t: t, el: el };
}

function newMode(t, mode, rate) {
  t.server.state.mode = mode;
  t.server.state.rate = rate;
  t.server.state.version++;
  t.server.state.mode_since = t.server.state.version;
  t.clock.advance(600);
}

function writesOf(el, name) {
  return el._writes.filter(function (w) {
    return w[0] === name;
  }).length;
}

// ------------------------------------------------------------------------------ write budget
test('write budget: more than 60 writes in 10 s gives the element up; the 61st never happens', function () {
  // Two pitch names (Gecko's alias too): four writes per re-apply, so this budget runs out
  // after 15 re-applies, well before the fight's 20.
  var t = boot({ pitchNames: ['preservesPitch', 'mozPreservesPitch'] });
  var el = playingMedia(t, { duration: 300, rate: 1.1, defaultRate: 1.05, pitch: true });
  t.clock.advance(20);
  assert.equal(el._writes.length, 4, 'two pitch flags, default rate, rate');
  for (var i = 0; i < 25 && !t.cf.debug().record(el).givenUp; i++) {
    el._pitch = true;          // both flags, without an event
    el._mozPreservesPitch = true;
    el.defaultPlaybackRate = 1;
    el.playbackRate = 1;
    t.clock.advance(2);
  }
  var rec = t.cf.debug().record(el);
  assert.equal(rec.givenUp, true);
  assert.equal(rec.fights.length, 15, 'the write budget, not the fight budget, ran out');
  var ours = el._writes.filter(function (w) {
    return w[1] === 0.85 || w[1] === false;
  }).length;
  assert.equal(ours, 60, 'exactly 60 of ours in the window');
  assert.equal(el.playbackRate, 1, 'the page keeps its value');
  assert.equal(el.preservesPitch, true, 'and its pitch flag');
  var before = el._writes.length;
  t.clock.advance(3000);
  assert.equal(el._writes.length, before, 'nothing written while given up');
  el.fire('loadstart');
  el.fire('loadedmetadata');
  assert.equal(el.playbackRate, 0.85, 'a new source re-arms the budget');
});

test('write budget: a steady trickle under 60 in 10 s never gives up', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 3000 });
  t.clock.advance(20);
  for (var i = 0; i < 200; i++) {
    el._pitch = true;          // the page flips the flag without an event; the sweep fixes it
    t.clock.advance(1000);
  }
  assert.equal(t.cf.debug().record(el).givenUp, false);
  assert.equal(el.preservesPitch, false);
});

// ------------------------------------------------------------------------------------- fight
test('fight: a page change of the default rate alone is fought and remembered', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 300, rate: 1, defaultRate: 1 });
  t.clock.advance(20);
  el.defaultPlaybackRate = 1.2;
  t.clock.advance(5);
  assert.equal(el.defaultPlaybackRate, 0.85, 'reasserted');
  assert.equal(t.cf.debug().record(el).fights.length, 1);
  newMode(t, 'original', null);
  assert.equal(el.defaultPlaybackRate, 1.2, 'Normal puts back the page\'s last value');
  assert.equal(el.playbackRate, 1);
});

test('fight: our own writes are no fight', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 300 });
  t.clock.advance(3000);
  newMode(t, 'speed', 1.25);
  newMode(t, 'slowed', 0.8);
  t.clock.advance(3000);
  assert.equal(t.cf.debug().record(el).fights.length, 0);
});

test('fight: given up until the next loadstart, and that loadstart re-arms the budget', function () {
  var t = boot({ url: 'https://www.youtube.com/watch?v=a' });
  var el = playingMedia(t, { duration: 600 });
  t.clock.advance(20);
  for (var i = 0; i < 21; i++) {
    el.playbackRate = 2;     // the site's own press-and-hold
    t.clock.advance(2);
  }
  assert.equal(el.playbackRate, 2);
  t.clock.advance(12000);
  assert.equal(el.playbackRate, 2, 'not taken back by the sweep, even after the window');
  el.fire('loadstart');      // the next video in the same element
  el.fire('loadedmetadata');
  assert.equal(el.playbackRate, 0.85);
  for (var j = 0; j < 20; j++) {
    el.playbackRate = 1;
    t.clock.advance(2);
  }
  assert.equal(el.playbackRate, 0.85, 'a fresh budget of 20');
});

// -------------------------------------------------------------------------------------- sweep
test('sweep: only while a rate is in force and an element is registered', function () {
  var t = boot();
  assert.equal(t.cf.debug().sweeping, false, 'no element');
  var el = playingMedia(t, { duration: 300 });
  t.clock.advance(20);
  assert.equal(t.cf.debug().sweeping, true);
  newMode(t, 'original', null);
  assert.equal(t.cf.debug().sweeping, false, 'Normal');
  newMode(t, 'slowed', 0.85);
  assert.equal(t.cf.debug().sweeping, true);
  t.server.status = 'down';
  t.clock.advance(1600);
  assert.equal(t.cf.debug().restored, true);
  assert.equal(t.cf.debug().sweeping, false, 'the fail-safe stops it');
  assert.equal(el.playbackRate, 1);
});

test('sweep: no sweep while dormant', function () {
  var t = boot({ store: {}, server: false });
  playingMedia(t, { duration: 300 });
  t.clock.advance(5000);
  assert.equal(t.cf.debug().dormant, true);
  assert.equal(t.cf.debug().sweeping, false);
});

test('sweep: a pitch flag the page changed is its value to restore', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 300, pitch: false });
  t.clock.advance(20);
  newMode(t, 'speed', 1.25);
  el._pitch = true;          // the page turns pitch keeping on while ours
  t.clock.advance(1000);
  assert.equal(el.preservesPitch, false, 'the sweep puts ours back');
  newMode(t, 'original', null);
  assert.equal(el.preservesPitch, true, 'Normal puts back the page\'s last choice');
});

// -------------------------------------------------------------------------------------- guard
test('guard: on Spotify and Apple Music the page writes to the record and reads its own values', function () {
  ['https://open.spotify.com/album/x', 'https://music.apple.com/us/album/x'].forEach(function (url) {
    var c = slowedGuarded(url, { duration: 300, rate: 1, defaultRate: 1 });
    var t = c.t;
    var el = c.el;
    assert.equal(t.cf.debug().guard, 2, url);
    assert.equal(el._rate, 0.85, 'the element plays ours');
    assert.equal(el.playbackRate, 1, 'the page reads its own value');
    assert.equal(el.defaultPlaybackRate, 1);
    var writes = el._writes.length;
    el.playbackRate = 1;       // the site sets the rate back at each track
    el.defaultPlaybackRate = 1.5;
    el.playbackRate = '1.2';   // converted like the native does
    t.clock.advance(2000);
    assert.equal(el._writes.length, writes, 'no write reached the element');
    assert.equal(el._rate, 0.85);
    assert.equal(el.playbackRate, 1.2);
    assert.equal(el.defaultPlaybackRate, 1.5);
    assert.equal(t.cf.debug().record(el).fights.length, 0, 'no fight needed');
    assert.throws(function () {
      el.playbackRate = NaN;
    }, 'a non-finite value is refused as the native refuses it');
    assert.equal(el._rate, 0.85);
    newMode(t, 'original', null);
    assert.equal(el._rate, 1.2, 'Normal puts back the page\'s last value');
    assert.equal(el._defaultRate, 1.5);
    assert.equal(el.playbackRate, 1.2, 'and the page reads the real one again');
    el.playbackRate = 1;
    assert.equal(el._rate, 1, 'not ours: writes pass through');
  });
});

test('guard: a page value the engine refuses goes to the native and throws; Normal still restores (fix sb8)', function () {
  var c = slowedGuarded('https://open.spotify.com/album/x', { duration: 300, rate: 1, defaultRate: 1 });
  var t = c.t;
  var el = c.el;
  assert.equal(el._rate, 0.85);
  [20, -1, 0.01, 1e6].forEach(function (value) {
    assert.throws(function () {
      el.playbackRate = value;
    }, value + ' is refused as the native refuses it');
    assert.equal(el._rate, 0.85, 'the element unchanged');
    assert.equal(el.playbackRate, 1, 'and the page still reads its last good value');
  });
  el.playbackRate = 1.5;          // a value the engine takes is kept by the guard
  assert.equal(el._rate, 0.85);
  newMode(t, 'original', null);
  assert.equal(el._rate, 1.5, 'Normal puts back the page\'s last valid value');
  // 0 is taken by this engine: it goes to the element, and the page's own value is then 0.
  var d = slowedGuarded('https://music.apple.com/us/album/x', { duration: 300, rate: 1, defaultRate: 1 });
  d.el.playbackRate = 0;
  d.t.clock.advance(20);
  assert.equal(d.el.playbackRate, 0, 'the page reads its 0');
  newMode(d.t, 'original', null);
  assert.equal(d.el._rate, 0, 'and gets it back in Normal');
});

test('restore: a page value the engine refuses falls back to the element\'s own value at the take (fix sb8)', function () {
  var t = boot();
  var el = playingMedia(t, { rate: 1.1, defaultRate: 1.1 });
  t.clock.advance(600);
  assert.equal(el._rate, 0.85);
  var rec = t.cf.debug().record(el);
  rec.pageRate = 40;               // however it came there: not a value the engine takes
  rec.pageDefaultRate = -2;
  t.server.state.mode = 'original';
  t.server.state.rate = null;
  t.server.state.version++;
  t.server.state.mode_since = t.server.state.version;
  t.clock.advance(600);
  assert.equal(el._rate, 1.1, 'the rate it had when taken, not ours');
  assert.equal(el._defaultRate, 1.1);
});

test('guard: an element not ours passes straight through, a registered short one too', function () {
  var c = slowedGuarded('https://open.spotify.com/', { duration: 5, rate: 1 });
  c.el.playbackRate = 1.5;
  assert.equal(c.el._rate, 1.5);
  assert.equal(c.el.playbackRate, 1.5);
  var other = c.t.page.media({ attached: false, duration: 300 });
  other.playbackRate = 0.7;
  assert.equal(other._rate, 0.7);
});

test('guard: only on the guard list\'s hosts, in the page world', function () {
  [['https://www.youtube.com/watch', {}], ['https://soundcloud.com/a', {}], ['https://spotify.com/', {}],
    ['https://notopen.spotify.com.example/', {}],
    ['https://open.spotify.com/', { info: { scriptHandler: 'Tampermonkey', sandboxMode: 'js' } }],
    ['https://open.spotify.com/', { exportFunction: function (fn, target, o) { target[o.defineAs] = fn; },
      navigator: { oscpu: 'Windows NT 10.0; Win64; x64' } }],
  ].forEach(function (c) {
    var opts = c[1];
    opts.url = c[0];
    var t = boot(opts);
    var proto = t.page.HTMLMediaElement.prototype;
    assert.equal(t.cf.debug().guard, 0, c[0] + ' ' + JSON.stringify(Object.keys(opts)));
    assert.equal(typeof Object.getOwnPropertyDescriptor(proto, 'playbackRate').get, 'function');
    var el = playingMedia(t, { duration: 300 });
    t.clock.advance(20);
    assert.equal(el.playbackRate, el._rate, 'the page sees the real rate');
  });
});

test('guard: a late start and a wake-up out of dormancy install it too, over the page\'s own accessors (b1, b10)', function () {
  [{ readyState: 'interactive' }, { scripts: [makeScript({ src: 'https://cdn.example.com/app.js' })] },
    { store: {} }].forEach(function (opts) {
    opts.url = 'https://open.spotify.com/';
    var t = makeEnv(opts);
    // The page wrapped the rate accessor before the script came.
    var proto = t.page.HTMLMediaElement.prototype;
    var native = Object.getOwnPropertyDescriptor(proto, 'playbackRate');
    var through = 0;
    Object.defineProperty(proto, 'playbackRate', { configurable: true, enumerable: true, get: native.get,
      set: function (value) {
        through++;
        native.set.call(this, value);
      } });
    t.cf = createCrossfx(t.env).start();
    t.clock.advance(50);
    var what = JSON.stringify(Object.keys(opts));
    assert.equal(t.cf.debug().dormant, false, what);
    assert.equal(t.cf.debug().guard, 2, what);
    var el = t.page.media({ attached: false, duration: 300 });
    el.play();
    t.clock.advance(50);
    assert.equal(el._rate, 0.85, what + ': the element plays ours');
    assert.equal(el.playbackRate, 1, what + ': the page reads its own value');
    assert.equal(through, 1, what + ': our write went through what the prototype held');
    el.playbackRate = 1;
    t.clock.advance(2000);
    assert.equal(el._rate, 0.85, what + ': the site does not set it back');
    newMode(t, 'original', null);
    assert.equal(el._rate, 1, what + ': Normal restores');
  });
});

test('guard: Tampermonkey and Violentmonkey on Chromium, with their own exportFunction, get the guard (b2)', function () {
  [{ scriptHandler: 'Tampermonkey', sandboxMode: 'raw' }, { scriptHandler: 'Violentmonkey', injectInto: 'page' }]
    .forEach(function (info) {
      var t = boot({ url: 'https://open.spotify.com/', info: info,
        exportFunction: function (fn, target, o) { target[o.defineAs] = fn; } });
      assert.equal(t.cf.debug().guard, 2, info.scriptHandler);
      var el = playingMedia(t, { duration: 300 });
      t.clock.advance(20);
      el.playbackRate = 1;
      assert.equal(el._rate, 0.85, info.scriptHandler);
    });
});

test('guard: a served guard list replaces the constant at the next start', function () {
  var cached = { rev: 4, hook: ['open.spotify.com'], guard: ['www.deezer.com'], skip: [] };
  var deezer = boot({ url: 'https://www.deezer.com/', store: { seen_ms: new FakeClock().t - 1000, sites: cached } });
  assert.equal(deezer.cf.debug().guard, 2);
  var spotify = boot({ url: 'https://open.spotify.com/', store: { seen_ms: new FakeClock().t - 1000, sites: cached } });
  assert.equal(spotify.cf.debug().guard, 0);
});

test('guard: dropped with the hooks when the self-check fails; the natives are back', function () {
  var t = boot({ url: 'https://open.spotify.com/' });
  var proto = t.page.HTMLMediaElement.prototype;
  var guarded = Object.getOwnPropertyDescriptor(proto, 'playbackRate').get;
  assert.equal(t.cf.debug().guard, 2);
  var a = t.page.media({ duration: 300 });
  a.fire('play');
  var b = t.page.media({ duration: 300 });
  b.fire('play');
  assert.equal(t.cf.debug().hookMiss, 1);
  assert.equal(t.cf.debug().guard, 0);
  assert(Object.getOwnPropertyDescriptor(proto, 'playbackRate').get !== guarded, 'the native getter is back');
  var el = playingMedia(t, { duration: 300 });
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85, 'DOM-only, unguarded');
});

test('guard: accessors the page cannot configure leave the guard out', function () {
  var t = makeEnv({ url: 'https://open.spotify.com/' });
  var proto = t.page.HTMLMediaElement.prototype;
  var desc = Object.getOwnPropertyDescriptor(proto, 'defaultPlaybackRate');
  desc.configurable = false;
  Object.defineProperty(proto, 'defaultPlaybackRate', desc);
  t.cf = createCrossfx(t.env).start();
  assert.equal(t.cf.debug().guard, 0, 'both or neither');
  assert.equal(typeof Object.getOwnPropertyDescriptor(proto, 'playbackRate').set, 'function');
});

// -------------------------------------------------------------------------------- the modes
test('modes: Normal hands off; Slowed, Speed and Slowed + Reverb take the served rates, pitch off', function () {
  var t = boot();
  t.server.state.mode = 'original';
  t.server.state.rate = null;
  var el = playingMedia(t, { duration: 300, rate: 1, pitch: true });
  t.clock.advance(20);
  assert.equal(el._writes.length, 0, 'Normal never writes');
  [['slowed', 0.85], ['speed', 1.25], ['slowed_reverb', 0.85], ['slowed', 0.75], ['speed', 1.35]].forEach(function (m) {
    newMode(t, m[0], m[1]);
    assert.equal(el.playbackRate, m[1], m[0]);
    assert.equal(el.defaultPlaybackRate, m[1], m[0]);
    assert.equal(el.preservesPitch, false, m[0] + ': pitch follows the rate');
  });
  newMode(t, 'original', null);
  assert.equal(el.playbackRate, 1);
  assert.equal(el.preservesPitch, true);
});

test('modes: with the power off CrossFX serves rate null and the page plays normally', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 300, rate: 1 });
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85);
  t.server.state.rate = null;    // the mode stays, the power is off: no rate (§3.2)
  t.server.state.version++;
  t.clock.advance(600);
  assert.equal(el.playbackRate, 1);
});

test('modes: a served preserves_pitch change is not taken for a page write', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 300, pitch: true });
  t.clock.advance(20);
  assert.equal(el.preservesPitch, false);
  t.server.state.preserves_pitch = true;
  t.server.state.version++;
  t.clock.advance(600);
  assert.equal(el.preservesPitch, true, 'the served flag applied');
  t.server.state.preserves_pitch = false;
  t.server.state.version++;
  t.clock.advance(600);
  assert.equal(el.preservesPitch, false);
  newMode(t, 'original', null);
  assert.equal(el.preservesPitch, true, 'the page\'s own value, not ours, comes back');
});
