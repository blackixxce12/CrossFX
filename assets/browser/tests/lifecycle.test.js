// SPDX-License-Identifier: AGPL-3.0-or-later
// Start and lifecycle (design §2.1, §2.1.1): excluded hosts, dormancy and `seen_ms`, the
// landing page's hello, the handler's name, the world, the late start, the hooks and their
// self-check.

var NONCE = '00112233445566778899aabbccddeeff';

function helloCount(t) {
  return t.net.count('/v1/hello');
}

// ----------------------------------------------------------------------------- excluded hosts
test('start: every @exclude host, and its subdomains, leaves the script inert', function () {
  var source = typeof CROSSFX_TEMPLATE_SOURCE === 'string' ? CROSSFX_TEMPLATE_SOURCE : null;
  var patterns = source === null ? ['*://web.telegram.org/*', '*://*.discord.com/*']
    : source.split(/\r?\n/).filter(function (l) { return /^\/\/ @exclude/.test(l); }).map(function (l) {
      return l.split(/\s+/).pop();
    });
  assert(patterns.length >= 2);
  patterns.forEach(function (pattern) {
    var host = pattern.replace('*://', '').replace(/\/\*$/, '').replace(/^\*\./, 'sub.');
    var t = boot({ url: 'https://' + host + '/page' });
    assert.equal(t.cf.debug().inert, 'excluded', host);
    assert.equal(t.win.listenerCount(), 0, host + ': listeners');
    playingMedia(t);
    t.clock.advance(3000);
    assert.equal(t.net.log.length, 0, host + ': requests');
  });
  ['meet.google.com.example.com', 'notdiscord.com', 'example.com'].forEach(function (host) {
    var t = boot({ url: 'https://' + host + '/' });
    assert.equal(t.cf.debug().inert, '', host + ' is not excluded');
  });
});

// ---------------------------------------------------------------------------------- dormancy
test('dormancy: unset seen_ms: no hooks, exactly two listeners, no requests without media', function () {
  var t = boot({ store: {}, url: 'https://soundcloud.com/track' });
  var d = t.cf.debug();
  assert.equal(d.dormant, true);
  assert.equal(d.hooks, 0, 'no hooks on a hook-list host while dormant');
  assert.equal(t.win.listenerCount(), 2);
  assert.equal(t.win.listenerCount('play'), 1);
  assert.equal(t.win.listenerCount('crossfx-' + TEST_EVENTS + '-probe'), 1);
  t.clock.advance(60000);
  assert.equal(t.net.log.length, 0);
});

test('dormancy: 14 days old is dormant, just under 14 days is not', function () {
  var clock = new FakeClock();
  var old = boot({ clock: clock, store: { seen_ms: clock.t - 14 * DAY_MS - 1 } });
  assert.equal(old.cf.debug().dormant, true);
  var recent = boot({ store: { seen_ms: new FakeClock().t - 14 * DAY_MS + 60000 } });
  assert.equal(recent.cf.debug().dormant, false);
  var behind = boot({ store: { seen_ms: new FakeClock().t + DAY_MS - 60000 } });
  assert.equal(behind.cf.debug().dormant, false, 'a clock set back by under a day counts as recent');
  // Written while the clock ran far ahead (fix sb7): unset, or a script left behind after an
  // uninstall would never become dormant.
  var future = boot({ store: { seen_ms: new FakeClock().t + 30 * DAY_MS } });
  assert.equal(future.cf.debug().dormant, true, 'a month in the future counts as unset');
  var year = boot({ store: { seen_ms: new FakeClock().t + 365 * DAY_MS }, server: false });
  year.page.media({ duration: 300 }).play();
  year.clock.advance(20);
  assert.equal(year.net.count('/v1/hello'), 4, 'dormant: one probe on the first play');
  assert.equal(year.net.count('/v1/state'), 0);
  var junk = boot({ store: { seen_ms: 'yesterday' } });
  assert.equal(junk.cf.debug().dormant, true);
});

test('dormancy: the first play makes one probe, each candidate once, and no retries', function () {
  var t = boot({ store: {}, server: false });
  var el = playingMedia(t);
  t.clock.advance(100);
  assert.deepEqual(t.net.urls().map(function (u) { return parseUrl(u).port; }), TEST_PORTS);
  assert.equal(helloCount(t), 4);
  assert.equal(t.net.count('/v1/state'), 0);
  el.pause();
  el.play();
  playingMedia(t);
  t.clock.advance(120000);
  assert.equal(t.net.log.length, 4, 'one probe per page load');
  assert.equal(t.cf.debug().dormant, true);
  assert.equal(el._writes.length, 0);
});

test('dormancy: a valid answer stores seen_ms and wakes the script, DOM-only for this load', function () {
  var t = boot({ store: {}, url: 'https://soundcloud.com/x' });
  var el = playingMedia(t);
  t.clock.advance(50);
  assert.equal(helloCount(t), 1);
  assert.equal(t.store.setCount('seen_ms'), 1);
  assert(t.cf.debug().seen - t.store.values.seen_ms < 100, 'the memory copy moves on, the store once an hour');
  var d = t.cf.debug();
  assert.equal(d.dormant, false);
  assert.equal(d.hooks, 0, 'hooks only from the next load');
  assert.equal(el.playbackRate, 0.85, 'the element that woke it gets the rate');
  assert(t.net.count('/v1/state') >= 1);
  assert(t.win.listenerCount('timeupdate') === 1, 'the full listener set after waking');
  assert.equal(t.win.listenerCount('play'), 1, 'the dormant play listener is gone');
  var next = boot({ store: t.store.values, url: 'https://soundcloud.com/x' });
  assert.equal(next.cf.debug().hooks, 4, 'the next load hooks');
});

test('dormancy: a proof-less answer does not wake it', function () {
  var server = new FakeServer();
  server.status = 'noproof';
  var t = boot({ store: {}, server: server });
  playingMedia(t);
  t.clock.advance(100);
  assert.equal(t.cf.debug().dormant, true);
  assert.equal(t.store.setCount('seen_ms'), 0);
});

test('seen_ms: written only when the stored value is over an hour old (one write per hour)', function () {
  var clock = new FakeClock();
  var t = boot({ clock: clock, store: { seen_ms: clock.t - 10 * 60000 } });
  playingMedia(t, { duration: 7200 });
  var polls = t.net.count('/v1/state');
  t.clock.advance(3600 * 1000);
  assert(t.net.count('/v1/state') - polls > 7000, 'polled at 0.5 s for an hour');
  assert.equal(t.store.setCount('seen_ms'), 1);
});

// ------------------------------------------------------------------------------- landing page
test('landing: one hello with l=1 and n from the path, and the handler marker', function () {
  var t = boot({ url: 'http://127.0.0.1:27463/install/' + NONCE + '/' });
  t.clock.advance(50);
  assert.equal(helloCount(t), 1);
  var q = lastQuery(t.server, '/v1/hello');
  assert.equal(q.l, '1');
  assert.equal(q.n, NONCE);
  assert.equal(q.h, 'tampermonkey');
  assert.equal(t.doc.documentElement.getAttribute('data-crossfx-handler'), 'tampermonkey');
  assert.equal(t.doc.documentElement.getAttribute('data-crossfx-unsupported'), null);
  t.clock.advance(30000);
  assert.equal(t.net.log.length, 1, 'no polls without media');
});

test('landing: a dormant script probes on the landing page too, and wakes', function () {
  var t = boot({ store: {}, url: 'http://127.0.0.1:21463/install/' + NONCE + '/' });
  t.clock.advance(50);
  assert.equal(helloCount(t), 1);
  assert.equal(t.cf.debug().dormant, false);
  assert.equal(t.store.setCount('seen_ms'), 1);
});

test('landing: a wrong path, port, scheme or host is not the landing page', function () {
  var urls = [
    'http://127.0.0.1:27463/install/' + NONCE.toUpperCase() + '/',
    'http://127.0.0.1:27463/install/' + NONCE + '/page.js',
    'http://127.0.0.1:27463/install/' + NONCE,
    'http://127.0.0.1:27463/install/' + NONCE.slice(1) + '/',
    'http://127.0.0.1:27463/install/../' + NONCE + '/',
    'http://127.0.0.1:8080/install/' + NONCE + '/',
    'https://127.0.0.1:27463/install/' + NONCE + '/',
    'http://localhost:27463/install/' + NONCE + '/',
    'http://127.0.0.2:27463/install/' + NONCE + '/',
  ];
  urls.forEach(function (url) {
    var t = boot({ url: url });
    t.clock.advance(50);
    assert.equal(t.cf.debug().landing, null, url);
    assert.equal(t.net.log.length, 0, url + ': no hello');
    assert.equal(t.doc.documentElement.getAttribute('data-crossfx-handler'), null, url);
  });
});

// ------------------------------------------------------------------------- handler (V2-8)
test('handler: normalised once, sent as h and written as the landing marker, the same value', function () {
  var cases = [
    [{ scriptHandler: 'Tampermonkey' }, 'tampermonkey', false],
    [{ scriptHandler: 'Violentmonkey' }, 'violentmonkey', false],
    [{ scriptHandler: 'ScriptCat' }, 'scriptcat', false],
    [{ scriptHandler: 'Fire Monkey' }, 'fire_monkey', true],
    [{ scriptHandler: 'AdGuard' }, 'adguard', true],
    [{ scriptHandler: 'x'.repeat(40) }, 'other', true],
    [{ scriptHandler: 'bad/name' }, 'other', true],
    [{ scriptHandler: 42 }, 'other', true],
    [{}, 'other', true],
    [null, 'other', true],
  ];
  cases.forEach(function (c) {
    var landing = boot({ info: c[0], url: 'http://127.0.0.1:27463/install/' + NONCE + '/' });
    landing.clock.advance(20);
    var root = landing.doc.documentElement;
    assert.equal(lastQuery(landing.server, '/v1/hello').h, c[1], JSON.stringify(c[0]));
    assert.equal(root.getAttribute('data-crossfx-handler'), c[1]);
    assert.equal(root.getAttribute('data-crossfx-unsupported'), c[2] ? 'other' : null);
    var page = boot({ info: c[0] });
    var el = playingMedia(page);
    page.clock.advance(20);
    assert.equal(el.playbackRate, 0.85, 'works with ' + c[1]);
    assert.equal(lastQuery(page.server, '/v1/state').h, c[1]);
    assert.equal(page.doc.documentElement.getAttribute('data-crossfx-unsupported'), null, 'landing page only');
    assert.equal(page.doc.documentElement.getAttribute('data-crossfx-handler'), null, 'landing page only');
  });
});

// ------------------------------------------------------------------------- world (r-10, V-2)
// The manager's wrapper: a distinct `window` that forwards to the page's.
function wrapperOf(win) {
  var wrapper = Object.create(win);
  return wrapper;
}

test('world: each Gecko sign alone gives w=gecko', function () {
  var exported = [];
  var exportFunction = function (fn, target, options) {
    exported.push(options.defineAs);
    target[options.defineAs] = fn;
    return fn;
  };
  var a = boot({ exportFunction: exportFunction, url: 'https://soundcloud.com/' });
  assert.equal(a.cf.debug().world, 'gecko');
  assert.equal(a.cf.debug().engine, 'gecko');
  assert.deepEqual(exported.sort(), ['attachShadow', 'load', 'pause', 'play']);
  var b = makeEnv({ url: 'https://soundcloud.com/' });
  b.win.wrappedJSObject = {};
  var nativePlay = b.page.HTMLMediaElement.prototype.play;
  b.cf = createCrossfx(b.env).start();
  assert.equal(b.cf.debug().world, 'gecko');
  // Fix sb4: without exportFunction the Gecko world stays DOM-only, no plain defineProperty.
  assert.equal(b.cf.debug().hooks, 0, 'wrappedJSObject alone: no hooks');
  assert(b.page.HTMLMediaElement.prototype.play === nativePlay, 'the prototype of the page is untouched');
  var bel = b.page.media();
  bel.play();
  b.clock.advance(20);
  assert.equal(bel.playbackRate, 0.85, 'DOM-only still works');
  var c = boot({ exportFunction: exportFunction, info: { scriptHandler: 'Violentmonkey', injectInto: 'content' } });
  assert.equal(c.cf.debug().world, 'gecko', 'the Gecko sign comes before the setting');
});

test('world: a wrapped window with "raw" or "page" is the page world, hooks on unsafeWindow', function () {
  [{ scriptHandler: 'Tampermonkey', sandboxMode: 'raw' }, { scriptHandler: 'Violentmonkey', injectInto: 'page' },
    { scriptHandler: 'Violentmonkey', injectInto: 'PAGE' }].forEach(function (info) {
    var t = makeEnv({ url: 'https://open.spotify.com/', info: info });
    var realWin = t.win;
    var nativePlay = t.page.HTMLMediaElement.prototype.play;
    t.env.win = wrapperOf(realWin);
    t.env.page = realWin;
    t.cf = createCrossfx(t.env).start();
    var d = t.cf.debug();
    assert.equal(d.world, 'page', JSON.stringify(info));
    assert.equal(d.hooks, 4);
    assert(t.page.HTMLMediaElement.prototype.play !== nativePlay, 'patched the page\'s prototype');
    // A never-attached element, started by page code: its events reach no window listener.
    var el = t.page.media({ attached: false, duration: 240 });
    el.play();
    t.clock.advance(20);
    assert(t.cf.debug().record(el) !== null, 'the hook registered it');
    assert.equal(el._rate, 0.85, "the element's real rate (open.spotify.com has the guard: the page reads its own)");
    el.fire('play');
    el.fire('play');
    assert.equal(t.cf.debug().hookMiss, 0, 'o=0');
    assert.equal(lastQuery(t.server, '/v1/state').w, 'page');
  });
});

test('world: a handler setting that says isolated gives w=isolated and DOM-only', function () {
  [{ scriptHandler: 'Tampermonkey', sandboxMode: 'js' }, { scriptHandler: 'Tampermonkey', sandboxMode: 'DOM' },
    { scriptHandler: 'Violentmonkey', injectInto: 'content' }].forEach(function (info) {
    var t = boot({ url: 'https://soundcloud.com/', info: info });
    assert.equal(t.cf.debug().world, 'isolated', JSON.stringify(info));
    assert.equal(t.cf.debug().hooks, 0);
    var el = playingMedia(t);
    t.clock.advance(20);
    assert.equal(el.playbackRate, 0.85, 'DOM-only still works');
    assert.equal(lastQuery(t.server, '/v1/state').w, 'isolated');
  });
});

test('world: ScriptCat with no setting is a provisional page world with hooks', function () {
  var t = boot({ url: 'https://soundcloud.com/', info: { scriptHandler: 'ScriptCat', version: '1.0' } });
  assert.equal(t.cf.debug().world, 'page');
  assert.equal(t.cf.debug().hooks, 4);
});

test('self-check: two plays the hook never saw drop the hooks (o=1); autoplay does not count', function () {
  var t = boot({ url: 'https://soundcloud.com/' });
  var proto = t.page.HTMLMediaElement.prototype;
  var patched = proto.play;
  var auto = t.page.media({ autoplay: true });
  auto.fire('play');
  var controls = t.page.media({ controls: true });
  controls.fire('play');
  assert.equal(t.cf.debug().hooksOn, true, 'autoplay and controls are no misses');
  var a = t.page.media();
  a.fire('play');
  assert.equal(t.cf.debug().hooksOn, true, 'one miss is not enough');
  var b = t.page.media();
  b.fire('play');
  var d = t.cf.debug();
  assert.equal(d.hookMiss, 1);
  assert.equal(d.hooksOn, false);
  assert(proto.play !== patched, 'the native is back');
  assert(Object.getOwnPropertyDescriptor(proto, 'play').value === proto.play);
  t.clock.advance(20);
  assert.equal(lastQuery(t.server, '/v1/state').o, '1');
  assert.equal(lastQuery(t.server, '/v1/state').w, 'page');
});

test('self-check: an isolated world behind a "raw" setting loses its hooks after two misses', function () {
  var t = makeEnv({ url: 'https://soundcloud.com/' });
  var isolated = makePage({ url: 'https://soundcloud.com/', clock: t.clock });
  t.env.page = isolated.win;   // the hooks land on prototypes the page never calls
  t.cf = createCrossfx(t.env).start();
  assert.equal(t.cf.debug().hooks, 4);
  var first = t.page.media();
  first.play();
  t.clock.advance(5);
  var second = t.page.media();
  second.play();
  t.clock.advance(5);
  assert.equal(t.cf.debug().hookMiss, 1);
  assert.equal(t.cf.debug().hooksOn, false);
  assert.equal(first.playbackRate, 0.85, 'DOM-only keeps working');
});

test('hooks: only on the hook list\'s hosts; never a patch of the functions\' text form', function () {
  var textForm = Function.prototype[['to', 'String'].join('')];
  [['https://example.com/', 0], ['https://www.youtube.com/watch', 0], ['https://soundcloud.com/a', 4],
    ['https://m.soundcloud.com/a', 4], ['https://open.spotify.com/', 4], ['https://music.apple.com/', 4],
    ['https://spotify.com/', 0], ['https://notsoundcloud.com/', 0]].forEach(function (c) {
    // The natives are read before the script starts (fix sa12): a patch off the hook list,
    // recorded or not, shows as a changed prototype.
    var t = makeEnv({ url: c[0] });
    var media = t.page.HTMLMediaElement.prototype;
    var natives = { play: media.play, pause: media.pause, load: media.load,
      attachShadow: t.page.Element.prototype.attachShadow };
    t.cf = createCrossfx(t.env).start();
    assert.equal(t.cf.debug().hooks, c[1], c[0]);
    var changed = [media.play !== natives.play, media.pause !== natives.pause, media.load !== natives.load,
      t.page.Element.prototype.attachShadow !== natives.attachShadow].filter(Boolean).length;
    assert.equal(changed, c[1], c[0] + ': the prototypes themselves');
  });
  assert(Function.prototype[['to', 'String'].join('')] === textForm);
});

test('hooks: attachShadow registers the root, open or closed, and its media events are heard', function () {
  var t = boot({ url: 'https://open.spotify.com/' });
  var host = new t.page.Element();
  var root = host.attachShadow({ mode: 'closed' });
  assert.equal(root.listenerCount('play'), 1);
  var el = t.page.media({ root: root, duration: 300 });
  el.fire('play');
  t.clock.advance(20);
  assert(t.cf.debug().record(el) !== null);
  assert.equal(el._rate, 0.85, "the element's real rate, behind the guard");
});

// ------------------------------------------------------------------------------- late start
test('late start: readyState past loading: DOM-only, an initial scan, j=1', function () {
  var clock = new FakeClock();
  var t = makeEnv({ url: 'https://soundcloud.com/', readyState: 'interactive', clock: clock });
  var existing = t.page.media({ paused: false, duration: 200 });
  t.cf = createCrossfx(t.env).start();
  assert.equal(t.cf.debug().late, true);
  assert.equal(t.cf.debug().hooks, 0);
  t.clock.advance(20);
  assert(t.cf.debug().record(existing) !== null, 'scanned');
  assert.equal(existing.playbackRate, 0.85);
  assert.equal(lastQuery(t.server, '/v1/state').j, '1');
});

test('late start: a parser-style <script src="https://..."> already in the document', function () {
  var t = boot({ url: 'https://soundcloud.com/', scripts: [makeScript({ src: 'https://cdn.example.com/app.js' })] });
  assert.equal(t.cf.debug().late, true);
  assert.equal(t.cf.debug().hooks, 0);
  var http = boot({ url: 'https://soundcloud.com/', scripts: [makeScript({ src: 'http://cdn.example.com/a.js' })] });
  assert.equal(http.cf.debug().late, true);
});

test('late start: not late with inline, extension, blob:, async, defer or module scripts only', function () {
  var own = makeScript({});
  var scripts = [
    makeScript({}),
    makeScript({ src: 'chrome-extension://abc/inject.js' }),
    makeScript({ src: 'moz-extension://abc/inject.js' }),
    makeScript({ src: 'blob:https://soundcloud.com/123' }),
    makeScript({ src: 'data:text/javascript,1' }),
    makeScript({ src: 'https://cdn.example.com/a.js', async: '' }),
    makeScript({ src: 'https://cdn.example.com/b.js', defer: '' }),
    makeScript({ src: 'https://cdn.example.com/c.js', type: 'module' }),
    makeScript({ src: 'https://cdn.example.com/d.js', type: 'Module' }),
    own,
  ];
  var t = makeEnv({ url: 'https://soundcloud.com/', scripts: scripts });
  t.doc.currentScript = own;
  own.src = 'https://cdn.example.com/own.js';
  t.cf = createCrossfx(t.env).start();
  assert.equal(t.cf.debug().late, false);
  assert.equal(t.cf.debug().hooks, 4);
  t.page.media({ duration: 100 }).play();
  t.clock.advance(20);
  assert.equal(lastQuery(t.server, '/v1/state').j, '0');
});
