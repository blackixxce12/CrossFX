// SPDX-License-Identifier: AGPL-3.0-or-later
// The script never throws into the page and survives a hostile or odd environment (fixes sb5,
// sb6, sa10): hostile shadow-root values and listeners, an unexpected error at an entry point
// (the script restores and goes inert), a manager's wrapper window with unbound natives, and a
// page that replaces Reflect.apply after the start.

// Fires `fire()` and reports whether anything escaped into the page's dispatch.
function escapes(fire) {
  try {
    fire();
    return null;
  } catch (e) {
    return e;
  }
}

test('hardening: hostile shadowRoot values never throw out of a scan, a gesture or a late start', function () {
  function hostile(t) {
    var plain = makeElement('div');
    plain.shadowRoot = {};                       // an own property that is not a root
    var cyclic = makeElement('div');
    cyclic.shadowRoot = t.doc;                    // the document itself
    var getter = makeElement('div');
    Object.defineProperty(getter, 'shadowRoot', { get: function () { throw new Error('page'); } });
    // A fake fragment whose scan finds a node whose shadowRoot is the fragment again, many
    // times over: without the per-pass set this would never end.
    var fake = { nodeType: 11, host: {}, querySelectorAll: function (selector) {
      if (selector === 'video, audio') return [];
      var out = [];
      for (var i = 0; i < 50; i++) out.push(loop);
      return out;
    } };
    var loop = makeElement('div');
    loop.shadowRoot = fake;
    // A real open root whose own addEventListener the page replaced, and one with a getter.
    var replaced = t.page.shadowRoot('open');
    replaced.addEventListener = function () { throw new Error('page'); };
    var trap = t.page.shadowRoot('open');
    Object.defineProperty(trap, 'addEventListener', { get: function () { throw new Error('page'); } });
    t.doc._nodes.push(plain, cyclic, getter, loop);
    return { replaced: replaced, trap: trap, fake: fake };
  }
  // Early start, then a visibility rescan and gestures through the hostile roots.
  var t = makeEnv({});
  var roots = hostile(t);
  t.cf = createCrossfx(t.env).start();
  assert.equal(escapes(function () { t.page.visibility('visible'); }), null, 'visibilitychange');
  assert.equal(escapes(function () {
    t.page.gesture('pointerdown', [roots.replaced, roots.trap, roots.fake, t.doc]);
  }), null, 'a gesture');
  assert.equal(t.cf.debug().inert, '', 'odd values are not a fault');
  var el = playingMedia(t);
  t.clock.advance(600);
  assert.equal(el.playbackRate, 0.85, 'and the script keeps working');
  // A late start scans at once, from start().
  var late = makeEnv({ readyState: 'complete' });
  hostile(late);
  late.page.media({ duration: 120 });
  var thrown = escapes(function () {
    late.cf = createCrossfx(late.env).start();
  });
  assert.equal(thrown, null, 'start() at a late start');
  assert.equal(late.cf.debug().inert, '');
  assert.equal(late.cf.debug().late, true);
});

test('hardening: an unexpected error at an entry point restores, goes inert, and never reaches the page', function () {
  var t = makeEnv({});
  var boom = false;
  var clock = t.clock;
  t.env.now = function () {
    if (boom) throw new Error('unexpected');
    return clock.t;
  };
  t.cf = createCrossfx(t.env).start();
  var el = playingMedia(t);
  t.clock.advance(600);
  assert.equal(el.playbackRate, 0.85);
  boom = true;
  assert.equal(escapes(function () { el.fire('volumechange'); }), null, 'a media listener');
  assert.equal(t.cf.debug().inert, 'fault');
  assert.equal(el.playbackRate, 1, 'the page\'s rate back');
  assert.equal(el.preservesPitch, true, 'and its pitch flag');
  boom = false;
  var requests = t.net.log.length;
  assert.equal(escapes(function () {
    el.fire('play');
    t.page.gesture('pointerdown', [t.doc]);
    t.page.visibility('visible');
    t.clock.advance(20000);
  }), null);
  assert.equal(t.net.log.length, requests, 'inert: no more requests');
  assert.equal(el.playbackRate, 1, 'and no more writes');
  // A fault inside a timer (the poll) is caught the same way.
  var u = makeEnv({});
  var bang = false;
  var uclock = u.clock;
  u.env.now = function () {
    if (bang) throw new Error('unexpected');
    return uclock.t;
  };
  u.cf = createCrossfx(u.env).start();
  var other = playingMedia(u);
  u.clock.advance(600);
  bang = true;
  assert.equal(escapes(function () { u.clock.advance(2000); }), null, 'a timer');
  assert.equal(u.cf.debug().inert, 'fault');
  assert.equal(other.playbackRate, 1);
  // And inside start() itself: nothing escapes, nothing is left half done.
  var v = makeEnv({});
  v.env.randomHex = null;
  v.env.getValue = function () { throw new Error('storage'); };
  v.env.info = { get scriptHandler() { throw new Error('page'); } };
  assert.equal(escapes(function () { v.cf = createCrossfx(v.env).start(); }), null, 'start()');
});

test('hardening: a wrapper window with unbound natives works: the natives get an undefined receiver (fix sb6)', function () {
  // The manager's wrapper: its own copies of the natives, unbound, so a call with the wrapper
  // as receiver throws "Illegal invocation" (the fake natives behave so).
  function unboundWrapper(win) {
    var wrapper = Object.create(win);
    ['addEventListener', 'removeEventListener', 'dispatchEvent', 'setTimeout', 'clearTimeout'].forEach(function (name) {
      wrapper[name] = win[name];
    });
    assert.throws(function () {
      wrapper.addEventListener('x', function () {});
    }, 'the fake wrapper really is strict');
    return wrapper;
  }
  var t = makeEnv({});
  t.env.win = unboundWrapper(t.win);
  t.env.page = t.win;
  t.cf = createCrossfx(t.env).start();
  assert.equal(t.cf.debug().inert, '');
  var el = playingMedia(t);
  t.clock.advance(600);
  assert.equal(el.playbackRate, 0.85, 'listeners on the real window, through undefined');
  // The bootstrap's timers too.
  var b = makeEnv({ store: { seen_ms: Date.now() } });
  var cf = crossfxBootstrap({ xhr: b.net.request, getValue: b.env.getValue, setValue: b.env.setValue,
    win: unboundWrapper(b.win), page: b.win, configJson: JSON.stringify(testConfig()) });
  assert(cf !== null);
  assert.equal(cf.debug().inert, '');
  var bel = b.page.media({ duration: 200 });
  bel.play();
  b.clock.advance(1200);
  assert(b.net.count('/v1/state') >= 2, 'the bootstrap\'s timers run: polls go on');
  assert.equal(bel.playbackRate, 0.85);
});

test('hardening: a page that replaces Reflect.apply after the start gets none of the script\'s timers (fix sa10)', function () {
  var b = makeEnv({ store: { seen_ms: Date.now() } });
  var cf = crossfxBootstrap({ xhr: b.net.request, getValue: b.env.getValue, setValue: b.env.setValue,
    win: b.win, configJson: JSON.stringify(testConfig()) });
  var native = Reflect.apply;
  var swallowed = 0;
  try {
    Reflect.apply = function () {
      swallowed++;
      return undefined;
    };
    var el = b.page.media({ duration: 200 });
    el.play();
    b.clock.advance(2000);
    assert(b.net.count('/v1/state') >= 3, 'polls on time: ' + b.net.count('/v1/state'));
    assert.equal(el.playbackRate, 0.85);
    assert.equal(swallowed, 0, 'the page\'s Reflect.apply was never called');
    assert.equal(cf.debug().inert, '');
  } finally {
    Reflect.apply = native;
  }
});

test('hardening: setters on Array.prototype after the start see no fingerprint and change no name (N12-3)', function () {
  var slowed = { mode: 'slowed', rate: 0.7 };
  var other = { mode: 'speed', rate: 1.5 };
  // [the site, its rule, what the page would like to pass for]
  [['https://www.example.com/', { 'example.com': slowed, 'c.d.example.com': other }, 'c.d.example.com'],
    ['https://a.b.c.d.example.com/', { 'd.example.com': slowed, 'example.com': other }, 'example.com']].forEach(function (c) {
    var t = rulesBoot(c[1], { url: c[0] });
    var seen = '';               // no array: its writes would come here too
    var el;
    try {
      [0, 1, 2, 3].forEach(function (index) {
        Object.defineProperty(Array.prototype, String(index), { configurable: true, set: function (value) {
          if (typeof value === 'string') seen += '|' + value;
          var given = typeof value === 'string' && /example\.com$/.test(value) ? c[2] : value;
          Object.defineProperty(this, String(index), { value: given, writable: true, enumerable: true, configurable: true });
        } });
      });
      el = playingMedia(t);
      t.clock.advance(20);
    } finally {
      [0, 1, 2, 3].forEach(function (index) { delete Array.prototype[index]; });
    }
    assert.equal(/[0-9a-f]{16}/.test(seen), false, 'no fingerprint: ' + seen);
    assert.equal(seen.indexOf('example'), -1, 'nor the name: ' + seen);
    assert.equal(el.playbackRate, 0.7, 'the site\'s own rule');
    assert.equal(t.cf.debug().inert, '');
  });
});

test('hardening: in Gecko\'s content world (an Xray window), the natives take the window itself as receiver (fix R1)', function () {
  // The factory: the probe finds that undefined throws and the Xray works, and uses it.
  var t = makeEnv({});
  var xray = xrayWindow(t.win);
  assert.throws(function () {
    xray.addEventListener.call(undefined, 'x', function () {});
  }, 'the fake really refuses an undefined receiver');
  xray.calls.undefined = 0;
  t.env.win = xray;
  t.env.page = t.win;
  t.cf = createCrossfx(t.env).start();
  assert.equal(t.cf.debug().inert, '', 'not inert: the handshake and the listeners work');
  assert.equal(t.cf.debug().receiver, 'win');
  assert.equal(xray.calls.undefined, 1, 'undefined was tried once, by the probe');
  var el = playingMedia(t);
  t.clock.advance(600);
  assert.equal(el.playbackRate, 0.85, 'media events reach the script through listeners on the real window');
  // A plain window, and the unbound wrapper of sb6, keep the undefined receiver.
  var plain = boot({});
  assert.equal(plain.cf.debug().receiver, 'undefined');
  // The bootstrap's timers in the same world.
  var b = makeEnv({ store: { seen_ms: Date.now() } });
  var bx = xrayWindow(b.win);
  var cf = crossfxBootstrap({ xhr: b.net.request, getValue: b.env.getValue, setValue: b.env.setValue,
    win: bx, page: b.win, configJson: JSON.stringify(testConfig()) });
  assert(cf !== null);
  assert.equal(cf.debug().inert, '');
  assert.equal(cf.debug().receiver, 'win');
  var bel = b.page.media({ duration: 200 });
  bel.play();
  b.clock.advance(1200);
  assert(b.net.count('/v1/state') >= 2, 'the bootstrap\'s timers run: polls go on');
  assert.equal(bel.playbackRate, 0.85);
  assert.equal(bx.calls.undefined, 2, 'one probe each: the factory\'s listeners and the bootstrap\'s timers');
});

test('hardening: a window whose natives take no receiver at all leaves the script inert, and nothing escapes (fix R1)', function () {
  var t = makeEnv({});
  t.env.win = refusingWindow(t.win);
  t.env.page = t.win;
  var thrown = escapes(function () {
    t.cf = createCrossfx(t.env).start();
  });
  assert.equal(thrown, null);
  assert(t.cf.debug().inert !== '', 'inert: ' + t.cf.debug().inert);
  var el = t.page.media({ duration: 200 });
  el.play();
  t.clock.advance(2000);
  assert.equal(el.playbackRate, 1, 'the page plays normally');
});
