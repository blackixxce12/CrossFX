// SPDX-License-Identifier: AGPL-3.0-or-later
// The configuration's checks (§2.1) and the bootstrap: inert without GM_xmlhttpRequest, the
// Greasemonkey 4 marker on the landing page only, and the CONFIG string round trip.

var LANDING_URL = 'http://127.0.0.1:27463/install/00112233445566778899aabbccddeeff/';

test('config: every field is checked; a bad value leaves the script inert', function () {
  var bad = [
    null, 'text', {},
    testConfig({ key: 'ABCDEF0123456789abcdef0123456789' }),
    testConfig({ key: '0123' }),
    testConfig({ proof: 42 }),
    testConfig({ events: '0123456789abcdef0' }),
    testConfig({ events: 'zzzzzzzzzzzzzzzz' }),
    testConfig({ ports: [] }),
    testConfig({ ports: [80] }),
    testConfig({ ports: [27463, 27463] }),
    testConfig({ ports: ['27463'] }),
    testConfig({ ports: [27463, 21463, 23463, 25463, 27463] }),
    testConfig({ ports: '27463' }),
    testConfig({ script_rev: 0 }),
    testConfig({ script_rev: 1.5 }),
    testConfig({ script_rev: 1000 }),
    testConfig({ script_rev: '1' }),
  ];
  for (var i = 0; i < bad.length; i++) {
    var t = boot({ config: bad[i] });
    assert.equal(t.cf.debug().inert, 'config', 'case ' + i);
    assert.equal(t.win.listenerCount(), 0, 'case ' + i + ' listeners');
    var el = playingMedia(t);
    t.clock.advance(10000);
    assert.equal(t.net.log.length, 0, 'case ' + i + ' requests');
    assert.equal(el._writes.length, 0, 'case ' + i + ' writes');
  }
});

test('config: a valid one works, with the ports in its own order and a subset allowed', function () {
  var t = boot({ config: testConfig({ ports: [23463, 27463] }), server: false,
    ports: { 23463: 'refuse', 27463: new FakeServer() } });
  assert.equal(t.cf.debug().inert, '');
  playingMedia(t);
  t.clock.advance(20);
  var ports = t.net.urls().map(function (u) { return parseUrl(u).port; });
  assert.deepEqual(ports.slice(0, 2), [23463, 27463]);
  assert.equal(ports.indexOf(21463), -1, 'a port outside the configuration');
  assert.equal(t.cf.debug().rate, 0.85);
});

test('bootstrap: without GM_xmlhttpRequest nothing happens, whatever the configuration', function () {
  var t = makeEnv({ url: 'https://example.com/' });
  var json = JSON.stringify(testConfig());
  assert.equal(crossfxBootstrap({ win: t.win, getValue: t.env.getValue, setValue: t.env.setValue,
    configJson: json }), null);
  assert.equal(t.win.listenerCount(), 0);
  assert.equal(t.doc.documentElement.getAttribute('data-crossfx-unsupported'), null);
});

test('bootstrap: Greasemonkey 4 (GM object only) is inert and marks the landing page only', function () {
  var json = JSON.stringify(testConfig());
  var landing = makeEnv({ url: LANDING_URL });
  assert.equal(crossfxBootstrap({ gm: { info: {} }, win: landing.win, configJson: json }), null);
  assert.equal(landing.doc.documentElement.getAttribute('data-crossfx-unsupported'), 'greasemonkey');
  assert.equal(landing.net.log.length, 0);
  assert.equal(landing.win.listenerCount(), 0);

  var other = makeEnv({ url: 'https://example.com/watch' });
  assert.equal(crossfxBootstrap({ gm: { info: {} }, win: other.win, configJson: json }), null);
  assert.equal(other.doc.documentElement.getAttribute('data-crossfx-unsupported'), null);
  assert.equal(other.win.listenerCount(), 0);

  var wrong = makeEnv({ url: 'http://127.0.0.1:8080/install/00112233445566778899aabbccddeeff/' });
  crossfxBootstrap({ gm: {}, win: wrong.win, configJson: json });
  assert.equal(wrong.doc.documentElement.getAttribute('data-crossfx-unsupported'), null, 'not a candidate port');

  var early = makeEnv({ url: LANDING_URL, noRoot: true });
  crossfxBootstrap({ gm: {}, win: early.win, configJson: json });
  assert.equal(early.win.listenerCount('DOMContentLoaded'), 1, 'one listener, for the marker');
  assert.equal(early.win.listenerCount(), 1);
});

test('bootstrap: the CONFIG string round-trips hostile values through the server\'s escaping', function () {
  // The server writes the JSON as the contents of a JS string: serde_json's escaping, every `<`
  // as backslash-u-003c, U+2028/9 escaped the same way. Here the same escaping, then the
  // literal read back as JS source text would be.
  var LS = String.fromCharCode(0x2028);
  var PS = String.fromCharCode(0x2029);
  var BS = String.fromCharCode(92);
  var hostile = testConfig({ note: 'quote " back ' + BS + ' </script> ' + LS + ' ' + PS + ' <!-- end' });
  var json = JSON.stringify(hostile);
  var escaped = JSON.stringify(json).slice(1, -1).split('<').join(BS + 'u003c')
    .split(LS).join(BS + 'u2028').split(PS).join(BS + 'u2029');
  assert(escaped.indexOf('<') < 0 && escaped.indexOf(LS) < 0 && escaped.indexOf(PS) < 0);
  var literal = JSON.parse('"' + escaped + '"');
  assert.equal(literal, json);
  // The bootstrap's clock is the real Date.now; the timers are the fake window's.
  var t = makeEnv({ url: 'https://example.com/watch', store: { seen_ms: Date.now() } });
  var started = crossfxBootstrap({ xhr: t.net.request, getValue: t.env.getValue, setValue: t.env.setValue,
    win: t.win, configJson: literal });
  assert(started !== null, 'the bootstrap started the script');
  assert.equal(started.debug().inert, '');
  var el = t.page.media({ duration: 200 });
  el.play();
  t.clock.advance(20);
  assert.equal(t.net.log[0].headers['X-CrossFX-Key'], TEST_KEY, 'the key came through the escaping');
  assert.equal(el.playbackRate, 0.85, 'the proof came through too');
  assert(/^[0-9a-f]{16}$/.test(started.debug().frameId), 'a frame id without crypto');
});
