// SPDX-License-Identifier: AGPL-3.0-or-later
// The page's keys and Hold (1.3.0, R-7).

var ALL_KEYS = [['slower', 'KeyZ'], ['faster', 'KeyX'], ['reset', 'KeyC'], ['hold', 'KeyV'], ['loop', 'KeyB']]
  .map(function (k) { return { a: k[0], c: k[1], s: true }; });
var KEYS_PAGE = { badge: false, hold_rate: 2, keep_pitch: false, keys: ALL_KEYS, text: {} };

function keysBoot(state, options) {
  var all = { page: KEYS_PAGE };
  for (var name in state || {}) all[name] = state[name];
  options = options || {};
  options.server = new FakeServer(all);
  return boot(options);
}
var NORMAL = { mode: 'original', rate: null, preserves_pitch: true };
function shift(t, code, props, target) {
  var all = { code: code, shiftKey: true };
  for (var name in props || {}) all[name] = props[name];
  return t.page.key('keydown', all, target);
}
function tap(t, code, props, target) {
  var event = shift(t, code, props, target);
  t.page.key('keyup', { code: code, shiftKey: true }, target);
  t.clock.advance(1);
  return event;
}

test('keys: none set, no listener; set, they come; the power off, they go', function () {
  var t = keysBoot({ page: undefined });
  var el = playingMedia(t);
  t.clock.advance(20);
  var keydown = t.win.listenerCount('keydown');   // the gestures' own
  assert.equal(t.win.listenerCount('keyup') + t.win.listenerCount('blur') + t.win.listenerCount('pagehide'), 0);
  assert.equal(tap(t, 'KeyX').prevented, false);
  assert.equal(el.playbackRate, 0.85);
  serve(t, { page: KEYS_PAGE });
  t.clock.advance(600);
  assert.equal(t.win.listenerCount('keydown'), keydown + 1);
  assert.equal(t.win.listenerCount('keyup'), 1);
  assert.equal(t.win._listeners.filter(function (l) { return l.type === 'keyup'; })[0].passive, false);
  assert.equal(tap(t, 'KeyX').prevented, true);
  // The power off is a new mode without `page`.
  delete t.server.state.page;
  serve(t, NORMAL);
  t.clock.advance(600);
  assert.equal(t.win.listenerCount('keydown'), keydown);
  assert.equal(t.win.listenerCount('keyup') + t.win.listenerCount('blur') + t.win.listenerCount('pagehide'), 0);
  assert.equal(el.playbackRate, 1);
  assert.equal(t.cf.debug().local.rate, null);
});

test('keys: they go with CrossFX and come back with it, and so does the speed set here', function () {
  var t = keysBoot();
  var el = playingMedia(t);
  t.clock.advance(20);
  tap(t, 'KeyX');
  assert.equal(el.playbackRate, 0.9);
  t.server.status = 'down';
  t.clock.advance(5000);
  assert.equal(el.playbackRate, 1);
  assert.equal(t.cf.debug().tools.keysOn, false);
  assert.equal(t.win.listenerCount('keyup'), 0);
  t.server.status = 'up';
  t.clock.advance(20000);
  assert.equal(el.playbackRate, 0.9);
  assert.equal(t.cf.debug().tools.keysOn, true);
});

test('keys: Slower and Faster step by 0.05 within 0.25-4, and back at the mode\'s speed follow it', function () {
  var t = keysBoot();
  var el = playingMedia(t);
  t.clock.advance(20);
  tap(t, 'KeyX');
  assert.equal(el.playbackRate, 0.9);
  assert.equal(t.cf.debug().local.rate, 0.9);
  tap(t, 'KeyZ');
  assert.equal(el.playbackRate, 0.85);
  assert.equal(t.cf.debug().local.rate, null, 'the mode\'s own again');
  for (var i = 0; i < 40; i++) tap(t, 'KeyZ');
  assert.equal(el.playbackRate, 0.25);
  for (i = 0; i < 100; i++) tap(t, 'KeyX');
  assert.equal(el.playbackRate, 4);
  // The mode's own speed, moved in CrossFX, does not touch the one set here; a new mode ends it.
  serve(t, { rate: 0.7 });
  t.clock.advance(600);
  assert.equal(el.playbackRate, 4);
  serve(t, { mode: 'speed', rate: 1.25 });
  t.clock.advance(600);
  assert.equal(el.playbackRate, 1.25);
});

test('keys: in Normal a step goes from the player\'s own speed, and Normal speed gives it back at 1', function () {
  var t = keysBoot(NORMAL);
  var el = playingMedia(t, { rate: 1.5, defaultRate: 1, pitch: true });
  t.clock.advance(1000);
  assert.equal(el._writes.length, 0, 'nothing before a key');
  tap(t, 'KeyX');
  assert.equal(el.playbackRate, 1.55);
  assert.equal(el.preservesPitch, false, 'the pitch as the setting says');
  tap(t, 'KeyZ');
  assert.equal(el.playbackRate, 1.5);
  assert.equal(el.preservesPitch, true);
  assert.equal(recordOf(t, el).ours, false, 'given back');
  tap(t, 'KeyX');
  tap(t, 'KeyC');
  assert.equal(el.playbackRate, 1);
  assert.equal(el.defaultPlaybackRate, 1);
  assert.equal(el.preservesPitch, true);
  assert.equal(recordOf(t, el).ours, false);
  // The page's own menu is free again.
  el.playbackRate = 1.75;
  t.clock.advance(3000);
  assert.equal(el.playbackRate, 1.75);
  // In a mode with a speed, Normal speed is 1 for this page.
  serve(t, { mode: 'slowed', rate: 0.85 });
  t.clock.advance(600);
  assert.equal(el.playbackRate, 0.85);
  tap(t, 'KeyC');
  assert.equal(el.playbackRate, 1);
  assert.equal(t.cf.debug().local.rate, 1);
});

test('keys: a key held down for 5 s does not use up the budget of writes', function () {
  var t = keysBoot(NORMAL);
  var el = playingMedia(t);
  t.clock.advance(20);
  shift(t, 'KeyX');
  for (var i = 0; i < 150; i++) {
    t.clock.advance(33);
    assert.equal(shift(t, 'KeyX', { repeat: true }).prevented, true);
  }
  assert.equal(el.playbackRate, 4);
  assert.equal(recordOf(t, el).givenUp, false);
  for (i = 0; i < 100; i++) shift(t, i % 2 ? 'KeyX' : 'KeyZ', { repeat: true });
  assert.equal(recordOf(t, el).givenUp, false);
  // One the page fought for and won is taken again by the user's own step.
  recordOf(t, el).givenUp = true;
  tap(t, 'KeyZ');
  assert.equal(recordOf(t, el).givenUp, false);
  assert.equal(recordOf(t, el).ours, true);
});

test('keys: Hold lasts while the key is down, and the speed before it comes back', function () {
  var t = keysBoot();
  var el = playingMedia(t);
  t.clock.advance(20);
  tap(t, 'KeyX');
  assert.equal(shift(t, 'KeyV').prevented, true);
  assert.equal(el.playbackRate, 2);
  // Shift let go first: the repeats and the keyup are still its own, and the page gets neither.
  var repeat = t.page.key('keydown', { code: 'KeyV', shiftKey: false, repeat: true });
  assert.equal(repeat.prevented && repeat.stopped, true);
  assert.equal(el.playbackRate, 2);
  var up = t.page.key('keyup', { code: 'KeyV', shiftKey: false });
  assert.equal(up.prevented && up.stopped, true);
  assert.equal(el.playbackRate, 0.9);
  // Another key's keyup is the page's.
  assert.equal(t.page.key('keyup', { code: 'KeyQ' }).stopped, false);
});

test('keys: Hold ends with the window\'s blur, the tab, the page, ten minutes, a mode and CrossFX', function () {
  var ends = {
    blur: function (t) { t.page.windowEvent('blur'); },
    pagehide: function (t) { t.page.windowEvent('pagehide'); },
    tab: function (t) { t.page.visibility('hidden'); },
    minutes: function (t) { t.clock.advance(600001); },
    mode: function (t) { serve(t, { mode: 'speed', rate: 1.25 }); t.clock.advance(600); },
    key: function (t) { serve(t, { page: { keys: ALL_KEYS.slice(0, 2) } }); t.clock.advance(600); },
    down: function (t) { t.server.status = 'down'; t.clock.advance(5000); },
    skip: function (t) { serve(t, { sites: { rev: 5, hook: [], guard: [], skip: ['example.com'] } }); t.clock.advance(600); },
  };
  var after = { mode: 1.25, down: 1, skip: 1 };
  Object.keys(ends).forEach(function (name) {
    var t = keysBoot();
    var el = playingMedia(t);
    t.clock.advance(20);
    shift(t, 'KeyV');
    assert.equal(el.playbackRate, 2, name);
    // The focus moving inside the page is no blur of the window.
    t.page.windowEvent('blur', makeElement('button'));
    assert.equal(el.playbackRate, 2, name);
    ends[name](t);
    t.clock.advance(5);
    assert.equal(t.cf.debug().local.hold, false, name);
    assert.equal(el.playbackRate, after[name] || 0.85, name);
    // The key is still down: its repeats start nothing.
    shift(t, 'KeyV', { repeat: true });
    assert.equal(t.cf.debug().local.hold, false, name);
  });
});

test('keys: buffer waits while Hold is down take neither Hold nor the mode away (N12-2)', function () {
  [{ mode: 'slowed', rate: 0.85 }, { mode: 'speed', rate: 1.25 }].forEach(function (mode) {
    var t = keysBoot(mode);
    var el = playingMedia(t, { duration: 600 });
    t.clock.advance(20);
    shift(t, 'KeyV');
    for (var i = 0; i < 4; i++) {
      el.fire('waiting');
      t.clock.advance(500);
    }
    assert.equal(el.playbackRate, 2, 'the key is still down');
    t.page.key('keyup', { code: 'KeyV', shiftKey: true });
    assert.equal(el.playbackRate, mode.rate);
    assert.equal(t.cf.debug().record(el).stalled, false);
    assert.equal(tap(t, 'KeyZ').prevented, true, 'Slower acts');
    tap(t, 'KeyX');
    assert.equal(el.playbackRate, mode.rate);
    // The mode's own speed is guarded as before, and none of Hold's waits is counted with its own.
    el.fire('waiting');
    el.fire('waiting');
    assert.equal(el.playbackRate, mode.rate);
    el.fire('waiting');
    assert.equal(el.playbackRate, mode.rate > 1 ? 1 : mode.rate);
  });
});

test('keys: what is typed goes to the page', function () {
  var t = keysBoot();
  var el = playingMedia(t);
  t.clock.advance(20);
  var input = function (type) {
    var node = makeElement('input');
    node.type = type;
    return node;
  };
  var editable = makeElement('div');
  editable.isContentEditable = true;
  [input('text'), input('search'), input(undefined), makeElement('textarea'), makeElement('select'), editable,
    makeElement('div', { role: 'textbox' }), makeElement('span', { role: 'SearchBox' }), makeElement('x-search'),
  ].forEach(function (node) {
    var event = tap(t, 'KeyX', {}, node);
    assert.equal(event.prevented || event.stopped, false, node.localName);
    assert.equal(el.playbackRate, 0.85, node.localName);
  });
  // A field in an open shadow tree: the path begins with it, and the focus leads to it.
  var host = makeElement('x-form');
  var root = makeContainer(makeTarget({ nodeType: 11, host: host }));
  host.shadowRoot = root;
  root.activeElement = input('text');
  assert.equal(tap(t, 'KeyX', { path: [root.activeElement, root, host, t.doc, t.win] }, host).prevented, false);
  assert.equal(tap(t, 'KeyX', {}, host).prevented, false, 'by the focus alone');
  t.doc.designMode = 'on';
  assert.equal(tap(t, 'KeyX').prevented, false);
  t.doc.designMode = 'off';
  assert.equal(el.playbackRate, 0.85);
  // These type nothing.
  root.activeElement = makeElement('button');
  [input('button'), input('checkbox'), input('range'), makeElement('button'), makeElement('div'), host].forEach(function (node) {
    assert.equal(tap(t, 'KeyX', {}, node).prevented, true, node.localName + ' ' + node.type);
    tap(t, 'KeyZ', {}, node);
  });
});

test('keys: only the user\'s own, exact key, in any layout', function () {
  var t = keysBoot();
  var el = playingMedia(t);
  t.clock.advance(20);
  [{ isTrusted: false }, { shiftKey: false }, { ctrlKey: true }, { altKey: true }, { metaKey: true },
    { ctrlKey: true, altKey: true }, { isComposing: true }, { keyCode: 229 },
    { getModifierState: function (name) { return name === 'AltGraph'; } }, { code: 'KeyY' }, { code: '' },
    { code: undefined }].forEach(function (odd) {
    var event = shift(t, 'KeyX', odd);
    assert.equal(event.prevented || event.stopped, false, JSON.stringify(odd));
  });
  assert.equal(el.playbackRate, 0.85);
  var event = tap(t, 'KeyX', { key: 'Ч' });
  assert.equal(event.prevented && event.stopped, true, 'the physical key, in Russian');
  assert.equal(el.playbackRate, 0.9);
  // A forged keyup does not end Hold.
  shift(t, 'KeyV');
  t.page.key('keyup', { code: 'KeyV', isTrusted: false });
  assert.equal(el.playbackRate, 2);
});

test('keys: without a player it could act on, a key is the page\'s', function () {
  [null, { duration: 5 }, { duration: Infinity }, { srcObject: { getTracks: function () {} } }].forEach(function (props) {
    var t = keysBoot();
    if (props === null) t.cf.debug();
    var el = props === null ? null : playingMedia(t, props);
    t.clock.advance(600);
    ALL_KEYS.forEach(function (key) {
      var event = tap(t, key.c);
      assert.equal(event.prevented || event.stopped, false, key.a + ' ' + JSON.stringify(props));
    });
    if (el !== null) assert.equal(el._writes.length, 0);
    assert.equal(t.cf.debug().local.rate, null);
  });
  // The stall guard's element stays with the page, as in a mode.
  var t = keysBoot({ mode: 'speed', rate: 1.25 });
  var el = playingMedia(t);
  t.clock.advance(20);
  for (var i = 0; i < 3; i++) el.fire('waiting');
  assert.equal(tap(t, 'KeyX').prevented, false);
  assert.equal(el.playbackRate, 1);
});

test('keys: every element of the frame follows; A-B has its key', function () {
  var t = keysBoot(NORMAL);
  var one = playingMedia(t);
  var two = playingMedia(t, { tag: 'audio' });
  var live = playingMedia(t, { duration: Infinity });
  t.clock.advance(20);
  tap(t, 'KeyX');
  assert.equal(one.playbackRate, 1.05);
  assert.equal(two.playbackRate, 1.05);
  assert.equal(live.playbackRate, 1);
  var late = playingMedia(t);
  assert.equal(late.playbackRate, 1.05, 'one that comes later too');
  one.currentTime = 10;
  assert.equal(tap(t, 'KeyB').prevented, true);
  assert(t.cf.debug().tools.loop() !== null);
  shift(t, 'KeyB', { repeat: true });
  assert(t.cf.debug().tools.loop() !== null, 'a repeat is no second press');
});

test('keys: no key says anything to CrossFX', function () {
  var t = keysBoot();
  playingMedia(t);
  t.clock.advance(20);
  var rounds = t.server.queries.length;
  tap(t, 'KeyX');
  tap(t, 'KeyC');
  shift(t, 'KeyV');
  t.page.key('keyup', { code: 'KeyV' });
  t.clock.advance(100);
  assert.equal(t.server.queries.length, rounds);
});
