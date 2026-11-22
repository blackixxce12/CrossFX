// SPDX-License-Identifier: AGPL-3.0-or-later
// One script in two managers (design §2.1.9, fix r-2): the handshake on event names that carry
// the install's token E. The second copy goes inert, the first reports d=1; a page that does
// not know E can neither detect the guard nor fake an answer.

var PROBE = 'crossfx-' + TEST_EVENTS + '-probe';
var PRESENT = 'crossfx-' + TEST_EVENTS + '-present';

// A second copy in the same frame: the same window and install values, its own manager's
// storage and request function.
function secondCopy(t, options) {
  options = options || {};
  var store = new FakeStore(options.store === undefined ? { seen_ms: t.clock.t - 60000 } : options.store);
  var net = new FakeNet(t.clock);
  net.ports[27463] = t.server;
  var env = {};
  for (var name in t.env) env[name] = t.env[name];
  env.request = net.request;
  env.getValue = function (n, f) { return store.getValue(n, f); };
  env.setValue = function (n, v) { store.setValue(n, v); };
  env.info = options.info || { scriptHandler: 'Violentmonkey', injectInto: 'page' };
  if (options.config) env.config = options.config;
  var cf = createCrossfx(env).start();
  return { cf: cf, net: net, store: store };
}

test('duplicates: the second copy goes inert; the first answers and reports d=1', function () {
  var t = boot({ url: 'https://soundcloud.com/' });
  var listeners = t.win.listenerCount();
  var hooks = t.cf.debug().hooks;
  var two = secondCopy(t);
  assert.equal(two.cf.debug().inert, 'duplicate');
  assert.equal(t.win.listenerCount(), listeners, 'the second copy left no listener');
  assert.equal(two.cf.debug().hooks, 0);
  assert.equal(t.cf.debug().hooks, hooks);
  assert.equal(t.cf.debug().duplicateAnswered, true);
  var el = playingMedia(t);
  t.clock.advance(1000);
  assert.equal(two.net.log.length, 0, 'the second copy sends nothing');
  assert.equal(el.playbackRate, 0.85);
  var writes = el._writes.length;
  t.clock.advance(5000);
  assert.equal(el._writes.length, writes, 'one copy writes, once: no fight');
  assert.equal(lastQuery(t.server, '/v1/state').d, '1');
  assert.equal(t.doc.documentElement.getAttribute('data-crossfx-duplicate'), null, 'landing page only');
});

test('duplicates: on the landing page the second copy sets the marker with its handler', function () {
  var t = boot({ url: 'http://127.0.0.1:27463/install/00112233445566778899aabbccddeeff/' });
  var two = secondCopy(t, { info: { scriptHandler: 'Violent Monkey' } });
  t.clock.advance(50);
  assert.equal(two.cf.debug().inert, 'duplicate');
  assert.equal(t.doc.documentElement.getAttribute('data-crossfx-duplicate'), 'violent_monkey');
  assert.equal(two.net.log.length, 0, 'no hello from the duplicate');
  assert.equal(t.net.count('/v1/hello'), 1);
});

test('duplicates: a single copy never answers its own probe', function () {
  var t = boot();
  assert.equal(t.cf.debug().duplicateAnswered, false);
  assert.equal(t.cf.debug().inert, '');
  playingMedia(t);
  t.clock.advance(20);
  assert.equal(lastQuery(t.server, '/v1/state').d, '0');
});

test('duplicates: a page probe under a name without E gets no answer; a fake present changes nothing', function () {
  var t = boot();
  var answers = [];
  ['crossfx-speed-probe', 'crossfx-probe', 'crossfx-0000000000000000-probe', 'crossfx-' + TEST_EVENTS,
    'crossfx-' + TEST_EVENTS.toUpperCase() + '-probe'].forEach(function (name) {
    var heard = false;
    var listener = function () { heard = true; };
    ['crossfx-speed-present', 'crossfx-present', 'crossfx-0000000000000000-present', PRESENT].forEach(function (p) {
      t.win.addEventListener(p, listener, true);
    });
    t.win.dispatchEvent(new FakeEvent(name));
    answers.push(heard);
  });
  assert.deepEqual(answers, [false, false, false, false, false]);
  assert.equal(t.cf.debug().duplicateAnswered, false);
  // A page that fakes `present` under guessable names before the script starts changes nothing.
  var u = makeEnv();
  ['crossfx-speed-present', 'crossfx-present'].forEach(function (p) {
    u.win.addEventListener('crossfx-speed-probe', function () { u.win.dispatchEvent(new FakeEvent(p)); }, true);
  });
  u.cf = createCrossfx(u.env).start();
  assert.equal(u.cf.debug().inert, '');
  var late = boot();
  late.win.dispatchEvent(new FakeEvent(PRESENT));
  assert.equal(late.cf.debug().inert, '', 'a present after the start is not heard');
});

test('duplicates: a fake present with E makes the script inert in that frame only', function () {
  var t = makeEnv();
  t.win.addEventListener(PROBE, function () { t.win.dispatchEvent(new FakeEvent(PRESENT)); }, true);
  t.cf = createCrossfx(t.env).start();
  assert.equal(t.cf.debug().inert, 'duplicate');
  playingMedia(t);
  t.clock.advance(1000);
  assert.equal(t.net.log.length, 0);
  var other = boot();
  assert.equal(other.cf.debug().inert, '', 'another frame is not affected');
});

test('duplicates: a dormant copy keeps exactly two listeners and still makes the second inert', function () {
  var t = boot({ store: {} });
  assert.equal(t.cf.debug().dormant, true);
  assert.equal(t.win.listenerCount(), 2);
  var two = secondCopy(t, { store: {} });
  assert.equal(two.cf.debug().inert, 'duplicate');
  assert.equal(t.win.listenerCount(), 2);
  assert.equal(t.cf.debug().duplicateAnswered, true);
});

test('duplicates: a copy of an older install (another E) does not hear this one', function () {
  var t = boot();
  var old = secondCopy(t, { config: testConfig({ events: '0f0f0f0f0f0f0f0f', key: 'ab'.repeat(16) }) });
  assert.equal(old.cf.debug().inert, '');
  assert.equal(t.cf.debug().duplicateAnswered, false);
  var el = playingMedia(t);
  t.clock.advance(1000);
  assert.equal(el.playbackRate, 0.85);
  assert.equal(old.net.log.filter(function (o) { return /state/.test(o.url); }).length > 0, true);
  assert.equal(old.cf.debug().applied, null, 'its old key gets only 404s, it never applies a rate');
});
