// SPDX-License-Identifier: AGPL-3.0-or-later
// Bare answers (live check of 2026-12-07, b11): ScriptCat in Firefox hands the script many a 204
// without any header text, the proof with it. Such an answer is never believed; its port is asked
// again for the whole state, at once and then after 150 ms, three times a round at most, before
// the other candidates, which on Windows take the whole request timeout each ('hang' here).

// A port whose answers go through `strip(response, n)` (n: 1 for the first), true for a bare one.
function barePort(server, strip, none) {
  var n = 0;
  return function (parsed, options) {
    var response = server.answer(parsed, options.headers);
    n++;
    if (strip(response, n)) {
      response = { status: response.status, responseText: response.responseText };
      if (none !== undefined) response.responseHeaders = none;
    }
    return response;
  };
}
function bareBoot(strip, options) {
  options = options || {};
  var server = options.server || new FakeServer();
  var other = options.other || 'hang';
  var t = boot({ server: false, url: options.url, store: options.store,
    ports: { 27463: barePort(server, strip, options.none === undefined ? '' : options.none), 21463: other,
      23463: other, 25463: other } });
  t.server = server;
  return t;
}
function barePorts(t, from) {
  return t.net.urls().slice(from || 0).map(function (u) { return parseUrl(u).port; });
}
function every204(response) {
  return response.status === 204;
}
// Advances to just after the next request, and returns the number of requests before it.
function toNextRequest(t) {
  var before = t.net.log.length;
  for (var i = 0; i < 20000 && t.net.log.length === before; i++) t.clock.advance(1);
  return before;
}

test('bare: with every 204 bare the rate holds, and no other port is asked (b11)', function () {
  var t = bareBoot(every204);
  var el = playingMedia(t, { rate: 1, defaultRate: 1 });
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85);
  el._writes = [];
  t.clock.advance(60000);
  assert.deepEqual(el._writes, [], 'never put back to the page\'s speed');
  assert.equal(t.cf.debug().restored, false);
  assert(barePorts(t).every(function (port) { return port === 27463; }), 'only CrossFX\'s port');
  var queries = t.server.queries.map(function (q) { return q.query; });
  assert(queries.length > 200 && queries.length < 250, queries.length + ': two requests a poll');
  for (var i = 1; i + 1 < queries.length; i += 2) {
    assert.equal(queries[i].i, TEST_INSTANCE, 'the poll');
    assert.equal(queries[i + 1].i, undefined, 'the whole state: no instance');
    // Not v=0: beside this instance's `i` it would end CrossFX's hold of the reverb gate.
    assert.equal(queries[i + 1].v, '3', 'the version stays the frame\'s own');
  }
  t.net.log.forEach(function (o) { assert(URL_PATTERN.test(o.url), o.url); });
});

test('bare: one bare 204 is asked again at once, and a change waiting there is taken (b11)', function () {
  var t = bareBoot(function (response, n) { return n === 2; });
  var el = playingMedia(t);
  t.clock.advance(20);
  var before = toNextRequest(t);
  t.server.state.rate = 0.8;
  t.server.state.version = 4;
  t.clock.advance(2);
  assert.deepEqual(barePorts(t, before), [27463, 27463]);
  assert.equal(el.playbackRate, 0.8);
  assert.equal(t.cf.debug().applied.version, 4);
});

test('bare: several in a row are asked again at once, then every 150 ms, with one round in flight (b11)', function () {
  var t = bareBoot(function (response, n) { return n >= 2 && n <= 4; });
  var el = playingMedia(t);
  t.clock.advance(20);
  el._writes = [];
  var before = toNextRequest(t);
  t.clock.advance(1);
  assert.equal(t.net.log.length - before, 2, 'at once');
  t.clock.advance(1);
  el.fire('volumechange');           // wants an answer now: waits for the round in flight
  t.clock.advance(148);
  assert.equal(t.net.log.length - before, 2, 'not before 150 ms');
  t.clock.advance(2);
  assert.equal(t.net.log.length - before, 3);
  t.clock.advance(148);
  assert.equal(t.net.log.length - before, 3);
  t.clock.advance(5);
  assert(t.net.log.length - before >= 4);
  assert(barePorts(t).every(function (port) { return port === 27463; }));
  assert.equal(t.cf.debug().failStreak, 0, 'the fourth answer counted');
  assert.deepEqual(el._writes, []);
});

test('bare: always bare is no valid answer: the other candidates follow, then the fail-safe (b11)', function () {
  // The others refuse: restored when the round completes.
  ['', null].forEach(function (none) {
    var always = false;
    var t = bareBoot(function () { return always; }, { other: 'refuse', none: none });
    var el = playingMedia(t, { rate: 1, defaultRate: 1 });
    t.clock.advance(20);
    always = true;
    t.server.state.rate = 1.5;       // what a bare answer says is not believed
    t.server.state.version = 9;
    var before = toNextRequest(t);
    t.clock.advance(300);
    assert.equal(el.playbackRate, 0.85);
    t.clock.advance(20);
    assert.deepEqual(barePorts(t, before), [27463, 27463, 27463, 27463, 21463, 23463, 25463]);
    assert.equal(el.playbackRate, 1, 'restored at once');
    assert.equal(t.cf.debug().applied.version, 3);
    always = false;
    t.clock.advance(1100);
    assert.equal(el.playbackRate, 1.5, 'back at the next valid answer');
  });
  // The others hang: 3 s after the round's start, whatever the retries took.
  var on = false;
  var h = bareBoot(function () { return on; });
  var held = playingMedia(h, { rate: 1, defaultRate: 1 });
  h.clock.advance(20);
  on = true;
  toNextRequest(h);
  h.clock.advance(2950);
  assert.equal(held.playbackRate, 0.85);
  h.clock.advance(60);
  assert.equal(held.playbackRate, 1, 'FAILSAFE_MS stands');
});

test('bare: three retries a round, whatever the number of bare ports (b11)', function () {
  var bare = function () { return { status: 204, responseHeaders: '', responseText: '' }; };
  var t = boot({ server: false, ports: { 27463: bare, 21463: bare, 23463: bare, 25463: bare } });
  playingMedia(t);
  t.clock.advance(400);
  assert.deepEqual(barePorts(t), [27463, 27463, 27463, 27463, 21463, 23463, 25463]);
  assert.equal(t.cf.debug().applied, null);
});

test('bare: header text without the proof stays a miss, its port asked once (b11)', function () {
  [PLAIN_HEADERS, '\r\n', 'x-crossfx-proof: 0\r\n'].forEach(function (headers) {
    var t = bareBoot(function () { return true; }, { none: headers, other: 'refuse' });
    playingMedia(t);
    t.clock.advance(20);
    assert.deepEqual(barePorts(t), TEST_PORTS, JSON.stringify(headers));
    assert.equal(t.cf.debug().applied, null);
  });
});

test('bare: at a page\'s first poll and at a hello the same port is asked again (b11)', function () {
  var first = function (response, n) { return n === 1; };
  var t = bareBoot(first);
  var el = playingMedia(t);
  t.clock.advance(5);
  assert.deepEqual(barePorts(t), [27463, 27463]);
  assert.equal(el.playbackRate, 0.85);
  // The landing page's hello keeps its nonce; a dormant script wakes.
  var nonce = 'ab'.repeat(16);
  var landing = bareBoot(first, { url: 'http://127.0.0.1:27463/install/' + nonce + '/', store: {} });
  landing.clock.advance(5);
  assert.deepEqual(landing.server.queries.map(function (q) { return [q.path, q.query.l, q.query.n]; }),
    [['/v1/hello', '1', nonce], ['/v1/hello', '1', nonce]]);
  assert.equal(landing.cf.debug().dormant, false);
  // Never anything but bare: no wake, and no more requests in this load.
  var deaf = bareBoot(function () { return true; }, { store: {}, other: 'refuse' });
  playingMedia(deaf);
  deaf.clock.advance(60000);
  assert.equal(deaf.net.log.length, 7);
  assert.equal(deaf.cf.debug().dormant, true);
});

test('bare: a script gone inert during the 150 ms sends nothing more (b11)', function () {
  var boom = false;
  var t = makeEnv({ server: false, ports: { 27463: function () {
    return { status: 204, responseHeaders: '', responseText: '' };
  } } });
  t.env.now = function () {
    if (boom) throw new Error('unexpected');
    return t.clock.t;
  };
  t.cf = createCrossfx(t.env).start();
  var el = playingMedia(t);
  t.clock.advance(10);
  assert.equal(t.net.log.length, 2, 'waiting for the second retry');
  boom = true;
  el.fire('volumechange');
  assert.equal(t.cf.debug().inert, 'fault');
  boom = false;
  t.clock.advance(20000);
  assert.equal(t.net.log.length, 2);
});

test('bare: a 200 with the state in force is no version change for the in-page reverb (b11)', function () {
  var t = reverbBoot();
  t.net.ports[27463] = barePort(t.server, every204, '');
  var el = playBlob(t, { volume: 0 });
  t.clock.advance(600);
  el.volume = 1;                     // silently: only a version change would route it
  t.clock.advance(3000);
  assert.equal(t.cf.debug().record(el).route, null, 'no more than a 204 does');
  serve(t, { reverb: { wet_db: -5 } });
  t.clock.advance(600);
  assert(t.cf.debug().record(el).route !== null, 'a new version still does');
});

test('bare: site lists in a 200 with the state in force are still taken (b11)', function () {
  var t = boot();
  playingMedia(t);
  t.clock.advance(20);
  t.server.state.sites = { rev: 2, hook: [], guard: [], skip: ['skip.example'] };
  t.clock.advance(600);
  assert.equal(t.cf.debug().applied.version, 3);
  assert.equal(t.cf.debug().sites.rev, 2);
  assert.deepEqual(t.cf.debug().sites.skip, ['skip.example']);
});
