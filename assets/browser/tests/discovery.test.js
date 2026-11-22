// SPDX-License-Identifier: AGPL-3.0-or-later
// Discovery (design §2.1.2): gesture-driven shadow-root discovery, the scan of open shadow
// roots and same-origin about:blank / srcdoc frames, the rescan on visibilitychange, and the
// quiet rules (no listeners of this kind while dormant, nothing of a closed root outside the
// hook list).

function awake(options) {
  var t = boot(options);
  t.clock.advance(5);
  return t;
}

test('discovery: a click inside an open shadow root adds its listeners and scans it once', function () {
  var t = awake();
  var root = t.page.shadowRoot('open');
  var el = t.page.media({ root: root, duration: 300 });
  el.paused = false;
  el.fire('play');                       // a media event inside the root reaches no window listener
  t.clock.advance(20);
  assert.equal(t.cf.debug().record(el), null, 'unknown before the gesture');
  t.page.gesture('pointerdown', [el, root, root.host, t.doc, t.win]);
  assert.equal(root.listenerCount('play'), 1, 'media listeners on the new root');
  assert.equal(root.listenerCount('timeupdate'), 1);
  assert(t.cf.debug().record(el) !== null, 'the scan registered the element');
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85, 'and it plays slowed');
  var scans = root.queries.length;
  t.page.gesture('keydown', [el, root, root.host, t.doc, t.win]);
  t.page.gesture('pointerdown', [root, root.host, t.doc, t.win]);
  assert.equal(root.queries.length, scans, 'a known root is not scanned again by gestures');
  assert.equal(root.listenerCount('play'), 1, 'and gets no second listener');
});

test('discovery: a new element in a known root is heard through the root\'s listeners', function () {
  var t = awake();
  var root = t.page.shadowRoot('open');
  t.page.gesture('keydown', [root, root.host, t.doc, t.win]);
  var later = t.page.media({ root: root, duration: 200 });
  later.play();
  t.clock.advance(20);
  assert.equal(later.playbackRate, 0.85);
});

test('discovery: a hostile or odd composed path changes nothing and throws nothing', function () {
  var t = awake();
  var cases = [null, undefined, 5, 'x', [null, 1, 'a', {}], [{ nodeType: 11 }], [{ nodeType: 11, host: null }],
    [{ nodeType: 1, host: {} }]];
  cases.forEach(function (path) {
    var event = new FakeEvent('pointerdown');
    event.composedPath = function () {
      return path;
    };
    t.win._fire(event, 'capture');
  });
  var throwing = new FakeEvent('keydown');
  throwing.composedPath = function () {
    throw new Error('page');
  };
  t.win._fire(throwing, 'capture');
  var noPath = new FakeEvent('keydown');
  t.win._fire(noPath, 'capture');
  assert.equal(t.cf.debug().inert, '');
});

test('discovery: the start scan covers open shadow roots, nested ones too, but never closed ones', function () {
  var clock = new FakeClock();
  var t = makeEnv({ url: 'https://example.com/', readyState: 'complete', clock: clock });
  var outer = t.page.shadowRoot('open');
  var inner = t.page.shadowRoot('open', outer);
  var closed = t.page.shadowRoot('closed');
  var a = t.page.media({ root: outer, duration: 300, paused: false });
  var b = t.page.media({ root: inner, duration: 300, paused: false });
  var c = t.page.media({ root: closed, duration: 300, paused: false });
  t.cf = createCrossfx(t.env).start();
  t.clock.advance(20);
  assert(t.cf.debug().record(a) !== null, 'open root');
  assert(t.cf.debug().record(b) !== null, 'nested open root');
  assert.equal(t.cf.debug().record(c), null, 'a closed root outside the hook list stays unknown');
  assert.equal(a.playbackRate, 0.85);
  assert.equal(b.playbackRate, 0.85);
  assert.equal(c.playbackRate, 1);
  assert.equal(outer.listenerCount('play'), 1);
  assert.equal(inner.listenerCount('play'), 1);
});

test('discovery: same-origin about:blank and srcdoc frames are scanned and heard; others are not', function () {
  var clock = new FakeClock();
  var t = makeEnv({ url: 'https://example.com/', readyState: 'complete', clock: clock });
  var blank = t.page.frame('about:blank');
  var srcdoc = t.page.frame('about:srcdoc');
  var own = t.page.frame('https://example.com/embed');      // the manager injects its own copy
  var foreign = t.page.frame('https://player.example.net/', null, true);
  var a = t.page.media({ root: blank, duration: 300, paused: false });
  var b = t.page.media({ root: srcdoc, duration: 300, paused: false });
  var c = t.page.media({ root: own, duration: 300, paused: false });
  t.cf = createCrossfx(t.env).start();
  t.clock.advance(20);
  assert.equal(a.playbackRate, 0.85, 'about:blank');
  assert.equal(b.playbackRate, 0.85, 'about:srcdoc');
  assert.equal(c.playbackRate, 1, 'a frame with its own URL is left to its own copy');
  assert.equal(own.queries.length, 0);
  assert.equal(blank.listenerCount('play'), 1, 'the frame\'s document has the media listeners');
  var later = t.page.media({ root: blank, duration: 200 });
  later.play();
  t.clock.advance(20);
  assert.equal(later.playbackRate, 0.85, 'a new element in the frame is heard');
  assert(foreign !== null);
});

test('discovery: frames inside frames are followed three levels deep, no further', function () {
  var clock = new FakeClock();
  var t = makeEnv({ url: 'https://example.com/', readyState: 'complete', clock: clock });
  var parent = t.doc;
  var levels = [];
  for (var i = 0; i < 4; i++) {
    parent = t.page.frame('about:blank', parent);
    levels.push(t.page.media({ root: parent, duration: 300, paused: false }));
  }
  t.cf = createCrossfx(t.env).start();
  t.clock.advance(20);
  assert.equal(levels[0].playbackRate, 0.85);
  assert.equal(levels[2].playbackRate, 0.85);
  assert.equal(levels[3].playbackRate, 1, 'the fourth level is not scanned');
});

test('discovery: visibilitychange to visible rescans; to hidden it does not', function () {
  var t = awake();
  var root = t.page.shadowRoot('open');
  var el = t.page.media({ root: root, duration: 300, paused: false });
  t.page.visibility('hidden');
  assert.equal(t.cf.debug().record(el), null, 'hidden: no scan');
  t.page.visibility('visible');
  assert(t.cf.debug().record(el) !== null, 'visible: the rescan found it');
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85);
});

test('discovery: a dormant copy adds no gesture or visibility listener, a woken one does', function () {
  var t = boot({ store: {} });
  assert.equal(t.cf.debug().dormant, true);
  ['pointerdown', 'keydown', 'visibilitychange'].forEach(function (type) {
    assert.equal(t.win.listenerCount(type), 0, type);
  });
  var root = t.page.shadowRoot('open');
  t.page.media({ root: root, duration: 300, paused: false });
  t.page.gesture('pointerdown', [root, root.host, t.doc, t.win]);
  t.page.visibility('visible');
  assert.equal(root.queries.length, 0, 'nothing scanned while dormant');
  assert.equal(t.net.log.length, 0);
  var el = playingMedia(t, { duration: 300 });
  t.clock.advance(50);
  assert.equal(t.cf.debug().dormant, false, 'woken by the first play');
  ['pointerdown', 'keydown', 'visibilitychange'].forEach(function (type) {
    assert.equal(t.win.listenerCount(type), 1, type + ' after waking');
  });
  assert(t.cf.debug().record(el) !== null);
});

test('discovery: the gesture and visibility listeners are capture and passive', function () {
  var t = awake();
  ['pointerdown', 'keydown', 'visibilitychange'].concat(['play', 'timeupdate']).forEach(function (type) {
    var found = t.win._listeners.filter(function (l) {
      return l.type === type;
    });
    assert.equal(found.length, 1, type);
    assert.equal(found[0].capture, true, type + ' capture');
    assert.equal(found[0].passive, true, type + ' passive');
  });
});

test('discovery: an excluded or inert frame adds no discovery listener', function () {
  var t = boot({ url: 'https://web.whatsapp.com/' });
  assert.equal(t.win.listenerCount(), 0);
  var u = boot({ config: testConfig({ key: 'nothex' }) });
  assert.equal(u.win.listenerCount(), 0);
});

test('discovery: a fuzz of hostile DOM values on the live, guard and discovery paths never throws', function () {
  var rng = new Lcg(1103);
  var thrower = {};
  Object.defineProperty(thrower, 'length', { get: function () { throw new Error('page'); } });
  var junk = [NaN, Infinity, -Infinity, -1, 0, 1e308, '30', null, undefined, {}, [], true, thrower,
    { length: 3, end: function () { throw new Error('page'); } }, { length: 1, end: 'x' }, { length: -4 },
    timeRanges([[0, 50]]), timeRanges([])];
  var urls = ['https://www.youtube.com/watch?v=a', 'https://www.twitch.tv/chan', 'https://player.twitch.tv/?channel=a',
    'https://open.spotify.com/', 'https://example.com/', 'https://www.twitch.tv/videos/1'];
  for (var round = 0; round < 40; round++) {
    var t = boot({ url: rng.pick(urls), readyState: rng.pick(['loading', 'complete']) });
    var root = t.page.shadowRoot(rng.pick(['open', 'closed']));
    var frameDoc = t.page.frame(rng.pick(['about:blank', 'about:srcdoc', 'https://example.com/x']));
    for (var i = 0; i < 4; i++) {
      var el = t.page.media({ root: rng.pick([null, root, frameDoc]), duration: rng.pick([300, 40, NaN, rng.pick(junk)]),
        currentTime: rng.pick(junk), seekable: rng.pick(junk) });
      if (rng.next() < 0.3) {
        Object.defineProperty(el, 'currentTime', { get: function () { throw new Error('page'); } });
      }
      if (rng.next() < 0.3) {
        el.closest = function () { throw new Error('page'); };
      }
      el.play();
      ['waiting', 'seeking', 'durationchange', 'loadstart', 'ratechange', 'emptied'].forEach(function (type) {
        if (rng.next() < 0.5) el.fire(type);
      });
      if (rng.next() < 0.5) el.playbackRate = rng.pick([1, 2, 0.5]);
    }
    if (rng.next() < 0.5) t.win.location = parseLocation(rng.pick(urls));
    t.page.gesture('pointerdown', rng.pick([[root, root.host, t.doc], [thrower], junk, []]));
    t.page.visibility('visible');
    t.clock.advance(rng.next() * 40000);
    t.net.log.forEach(function (o) {
      assert(URL_PATTERN.test(o.url), 'round ' + round + ': ' + o.url);
    });
    assert.equal(t.cf.debug().inert, '', 'round ' + round);
  }
});
