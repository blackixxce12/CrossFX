// SPDX-License-Identifier: AGPL-3.0-or-later
// Talking to CrossFX (design §2.1.6, §2.3): requests from constants only, the proof, 204 and
// 200, the instance, the served rate, the port search, late answers, the cadence, the backoff
// and the reports' query (§2.1.7).

function ports(t) {
  return t.net.urls().map(function (u) { return parseUrl(u).port; });
}

function stateRequests(t) {
  return t.net.count('/v1/state');
}

test('requests: none before the first media element, then at once', function () {
  var t = boot();
  t.clock.advance(60000);
  assert.equal(t.net.log.length, 0);
  var el = t.page.media({ duration: 300 });
  el.fire('loadstart');
  t.clock.advance(1);
  assert.equal(stateRequests(t), 1, 'a new element asks at once');
});

test('requests: the options are a fresh literal with the fixed keys, the key header only', function () {
  var t = boot();
  playingMedia(t);
  t.clock.advance(2000);
  assert(t.net.log.length > 2);
  t.net.log.forEach(function (o) {
    assert.deepEqual(Object.keys(o).sort(), OPTION_KEYS);
    assert.equal(o.method, 'GET');
    assert.equal(o.anonymous, true);
    assert.equal(o.timeout, 1500);
    assert.deepEqual(Object.keys(o.headers), ['X-CrossFX-Key']);
    assert.equal(o.headers['X-CrossFX-Key'], TEST_KEY);
    assert(URL_PATTERN.test(o.url), o.url);
    // Fix sa2: nothing inherited from the page's Object.prototype.
    assert.equal(Object.getPrototypeOf(o), null, 'the options on a null prototype');
    assert.equal(Object.getPrototypeOf(o.headers), null, 'the headers on a null prototype');
  });
  assert(t.net.log[0] !== t.net.log[1], 'a fresh object per request');
});

test('requests: keys a page adds to Object.prototype never reach the manager (fix sa2)', function () {
  var added = ['onloadend', 'onreadystatechange', 'onprogress', 'onloadstart', 'onabort', 'data',
    'responseType', 'fetch', 'redirect', 'user', 'password', 'X-Tracker'];
  var t = boot();
  try {
    added.forEach(function (name) {
      Object.defineProperty(Object.prototype, name, { value: function () {}, enumerable: true,
        configurable: true, writable: true });
    });
    playingMedia(t);
    t.clock.advance(1200);
    assert(t.net.log.length > 1);
    t.net.log.forEach(function (o) {
      added.forEach(function (name) {
        assert.equal(name in o, false, 'options: ' + name);
        assert.equal(name in o.headers, false, 'headers: ' + name);
      });
      var names = [];
      for (var key in o.headers) names.push(key);
      assert.deepEqual(names, ['X-CrossFX-Key'], 'a for...in over the headers');
    });
  } finally {
    added.forEach(function (name) {
      delete Object.prototype[name];
    });
  }
});

test('requests: a fuzz of hostile element properties, location, DOM and answers keeps the pattern', function () {
  var rng = new Lcg(2026);
  var junk = ['', 'x&y=z', '?a=b', '../../etc', '<script>', 'http://evil/', '%00', 'a'.repeat(100), 'é', ' ',
    '1e999', '-1', '0x10', NaN, Infinity, -Infinity, -0, 1e308, null, undefined, {}, [], true, '27463'];
  for (var round = 0; round < 60; round++) {
    var host = rng.pick(['example.com', 'soundcloud.com', 'a-b.example', 'xn--d1a.example', 'x.y.z.example']);
    var path = rng.pick(['/', '/install/' + 'ab'.repeat(16) + '/', '/v1/state?i=evil', '/%2e%2e/', '/a&b=c']);
    var server = new FakeServer({
      instance: rng.next() < 0.8 ? TEST_INSTANCE : rng.pick(junk),
      version: rng.next() < 0.8 ? 3 : rng.pick(junk),
      mode_since: rng.pick([2, junk[0], -5, 1e20]),
      mode: rng.pick(['slowed', '<b>', 'a'.repeat(40), 7]),
      rate: rng.pick([0.85, 1.25, 0.4, 3, 'fast', null]),
      poll_ms: rng.pick([500, 0, -1, 1e9, 'soon']),
    });
    var t = boot({ url: 'https://' + host + path, server: server, info: { scriptHandler: rng.pick(junk) } });
    for (var i = 0; i < 3; i++) {
      var props = { duration: rng.pick([300, 5, NaN, Infinity, rng.pick(junk)]),
        volume: rng.pick([1, 0, 0.5, rng.pick(junk)]), muted: rng.pick([false, true, rng.pick(junk)]),
        srcObject: rng.pick([null, { getTracks: function () {} }, rng.pick(junk)]),
        localName: rng.pick(['video', 'audio']), currentSrc: rng.pick(junk), crossOrigin: rng.pick(junk),
        mozHasAudio: rng.pick(junk), webkitAudioDecodedByteCount: rng.pick(junk), audioTracks: rng.pick(junk) };
      var el = t.page.media(props);
      el.play();
    }
    t.clock.advance(rng.next() * 8000);
    t.net.log.forEach(function (o) {
      assert(URL_PATTERN.test(o.url), 'round ' + round + ': ' + o.url);
      assert.deepEqual(Object.keys(o).sort(), OPTION_KEYS);
      assert.deepEqual(Object.keys(o.headers), ['X-CrossFX-Key']);
    });
  }
});

test('protocol: the first answer is a 200; then i, v and k make it a 204', function () {
  var t = boot();
  playingMedia(t);
  t.clock.advance(20);
  var first = t.server.queries[0].query;
  assert.equal(first.i, undefined, 'no instance before the first answer');
  assert.equal(first.v, '0');
  assert.equal(first.k, '0');
  t.clock.advance(600);
  var later = lastQuery(t.server, '/v1/state');
  assert.equal(later.i, TEST_INSTANCE);
  assert.equal(later.v, '3');
  assert.equal(later.k, '1');
  assert.equal(t.cf.debug().applied.version, 3);
  assert.equal(t.cf.debug().rate, 0.85, 'a 204 keeps the state');
});

test('protocol: a rate change within one mode applies at the next poll, no restore, no new window', function () {
  var t = boot();
  var el = playingMedia(t, { rate: 1, defaultRate: 1 });
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85);
  el._writes = [];
  t.server.state.rate = 0.8;
  t.server.state.version = 4;
  t.clock.advance(600);
  assert.equal(el.playbackRate, 0.8);
  assert.deepEqual(el._writes, [['defaultPlaybackRate', 0.8], ['playbackRate', 0.8]], 'no page value in between');
  assert.equal(t.cf.debug().applied.modeSince, 2, 'the mode did not change');
});

test('protocol: the slider ends and a quick value are applied as served', function () {
  [0.25, 0.5, 0.95, 1.05, 1.5, 0.8, 1.2, 2.0, 4].forEach(function (rate) {
    var t = boot({ server: new FakeServer({ rate: rate }) });
    var el = playingMedia(t);
    t.clock.advance(20);
    assert.equal(el.playbackRate, rate);
    assert.equal(el.defaultPlaybackRate, rate);
    assert.equal(el.preservesPitch, false);
  });
});

test('protocol: a served rate outside 0.25-4, or not a number, is null (hands off)', function () {
  [0.24, 4.01, 0, -1, 16, '0.85', null, true, [0.85]].forEach(function (rate) {
    var t = boot({ server: new FakeServer({ rate: rate }) });
    var el = playingMedia(t, { rate: 1.1 });
    t.clock.advance(20);
    assert.equal(t.cf.debug().rate, null, JSON.stringify(rate));
    assert.equal(el._writes.length, 0, 'untouched for ' + JSON.stringify(rate));
  });
});

test('protocol: an instance change drops the cached version and takes the state as new', function () {
  var t = boot();
  var el = playingMedia(t);
  t.clock.advance(20);
  t.server.state.instance = 'ffffffffffffffff';
  t.server.state.version = 1;
  t.server.state.mode_since = 1;
  t.server.state.rate = 1.25;
  t.server.state.mode = 'speed';
  t.clock.advance(600);
  assert.equal(t.cf.debug().applied.instance, 'ffffffffffffffff');
  assert.equal(t.cf.debug().applied.version, 1);
  assert.equal(el.playbackRate, 1.25);
  t.clock.advance(600);
  assert.equal(lastQuery(t.server, '/v1/state').v, '1');
});

test('protocol: a 200 with a proof but a broken instance or version is no answer', function () {
  ['../x', '', 'a'.repeat(33), 5].forEach(function (instance) {
    var t = boot({ server: new FakeServer({ instance: instance }) });
    playingMedia(t);
    t.clock.advance(20);
    assert.equal(t.cf.debug().applied, null, JSON.stringify(instance));
  });
  [-1, 1.5, '3', 1e13].forEach(function (version) {
    var t = boot({ server: new FakeServer({ version: version }) });
    playingMedia(t);
    t.clock.advance(20);
    assert.equal(t.cf.debug().applied, null, JSON.stringify(version));
  });
});

test('protocol: only the proof header and "app":"CrossFX" with api 1 make an answer', function () {
  var cases = [
    { status: 200, responseHeaders: 'X-CrossFX-Proof: ' + TEST_PROOF.toUpperCase() + '\r\n',
      responseText: JSON.stringify({ app: 'CrossFX', api: 1, instance: TEST_INSTANCE, version: 1, rate: 1.5 }) },
    { status: 200, responseHeaders: 'X-CrossFX-Proof: ' + TEST_PROOF + '0\r\n',
      responseText: JSON.stringify({ app: 'CrossFX', api: 1, instance: TEST_INSTANCE, version: 1, rate: 1.5 }) },
    { status: 200, responseHeaders: proofHeaders(TEST_PROOF),
      responseText: JSON.stringify({ app: 'crossfx', api: 1, instance: TEST_INSTANCE, version: 1, rate: 1.5 }) },
    { status: 200, responseHeaders: proofHeaders(TEST_PROOF),
      responseText: JSON.stringify({ app: 'CrossFX', api: 2, instance: TEST_INSTANCE, version: 1, rate: 1.5 }) },
    { status: 200, responseHeaders: proofHeaders(TEST_PROOF), responseText: '{"app":"CrossFX",' },
    { status: 201, responseHeaders: proofHeaders(TEST_PROOF),
      responseText: JSON.stringify({ app: 'CrossFX', api: 1, instance: TEST_INSTANCE, version: 1, rate: 1.5 }) },
    { status: 404, responseHeaders: proofHeaders(TEST_PROOF), responseText: '' },
  ];
  cases.forEach(function (response, i) {
    var t = boot({ server: false, ports: { 27463: function () { return response; } } });
    playingMedia(t);
    t.clock.advance(20);
    assert.equal(t.cf.debug().applied, null, 'case ' + i);
  });
  var good = boot({ server: false, ports: { 27463: function () {
    return { status: 200, responseHeaders: 'x-crossfx-proof:\t' + TEST_PROOF + ' \n',
      responseText: JSON.stringify({ app: 'CrossFX', api: 1, instance: TEST_INSTANCE, version: 1, rate: 1.5 }) };
  } } });
  playingMedia(good);
  good.clock.advance(20);
  assert.equal(good.cf.debug().rate, 1.5, 'header names are case-insensitive, the value trimmed');
});

test('ports: a squatter without the proof is skipped; the port that worked goes first', function () {
  var squatter = function () {
    return { status: 200, responseHeaders: 'content-type: application/json\r\n',
      responseText: JSON.stringify({ app: 'CrossFX', api: 1, instance: TEST_INSTANCE, version: 9, rate: 2 }) };
  };
  var t = boot({ server: false, ports: { 27463: squatter, 21463: 'refuse', 23463: new FakeServer() } });
  var el = playingMedia(t);
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85);
  assert.deepEqual(ports(t).slice(0, 3), [27463, 21463, 23463]);
  t.net.log = [];
  t.clock.advance(600);
  assert.equal(ports(t)[0], 23463, 'the last good port first');
  assert.equal(t.cf.debug().lastGoodPort, 23463);
});

test('requests: an answer after the request\'s own 1.5 s timer is void', function () {
  var late = function () {
    var r = new FakeServer().answer({ path: '/v1/state', query: {} }, { 'X-CrossFX-Key': TEST_KEY });
    r.delay = 2000;
    return r;
  };
  var t = boot({ server: false, ports: { 27463: late } });
  var el = playingMedia(t);
  t.clock.advance(1490);
  assert.equal(ports(t).length, 1, 'still waiting on the first');
  t.clock.advance(10);
  assert.deepEqual(ports(t).slice(0, 2), [27463, 21463], 'the timer moved on');
  t.clock.advance(1000);
  assert.equal(t.cf.debug().applied, null, 'the late answer was dropped');
  assert.equal(el._writes.length, 0);
});

test('requests: the own 1.5 s timer aborts the hung request in the manager; an answered one is never aborted (fix sa9)', function () {
  var t = boot({ server: false, ports: { 27463: 'hang', 21463: 'hang' } });
  playingMedia(t);
  t.clock.advance(1490);
  assert.equal(t.net.aborts.length, 0, 'not before the timer');
  t.clock.advance(10);
  assert.deepEqual(t.net.aborts, [t.net.log[0].url], 'the hung request, once');
  t.clock.advance(1500);
  assert.equal(t.net.aborts.length, 2, 'the second hung port too');
  t.clock.advance(60000);
  var hung = t.net.log.filter(function (o) {
    var port = parseUrl(o.url).port;
    return port === 27463 || port === 21463;
  }).length;
  assert.equal(t.net.aborts.length, hung, 'every hung request ends: nothing piles up in the manager');
  var up = boot();
  playingMedia(up);
  up.clock.advance(5000);
  assert.equal(up.net.aborts.length, 0, 'answers and refusals need no abort');
  // A handle without its own abort (or none at all) is fine.
  var odd = makeEnv({ server: false, ports: { 27463: 'hang' } });
  var request = odd.env.request;
  var cf = createCrossfx({ config: odd.env.config, request: function (o) { request(o); return 7; },
    getValue: odd.env.getValue, setValue: odd.env.setValue, info: odd.env.info, win: odd.win, now: odd.env.now,
    setTimer: odd.env.setTimer, clearTimer: odd.env.clearTimer }).start();
  odd.page.media().play();
  odd.clock.advance(4000);
  assert.equal(cf.debug().inert, '');
});

test('backoff: while CrossFX is absent, retries after 1, 2, 4, 8 s, then every 15 s, while playing', function () {
  var t = boot({ server: false });
  playingMedia(t);
  var starts = [];
  var seen = 0;
  for (var ms = 0; ms < 70000; ms += 10) {
    t.clock.advance(10);
    var rounds = Math.floor(t.net.log.length / 4);
    if (rounds > seen) {
      seen = rounds;
      starts.push(t.clock.t);
    }
  }
  var gaps = [];
  for (var i = 1; i < starts.length; i++) gaps.push(Math.round((starts[i] - starts[i - 1]) / 1000));
  assert.deepEqual(gaps.slice(0, 7), [1, 2, 4, 8, 15, 15, 15]);
});

test('backoff: a feed adding autoplaying elements every 300 ms keeps the 1, 2, 4, 8, 15 s pattern (fix sa3)', function () {
  var t = boot({ server: false, store: { seen_ms: new FakeClock().t - DAY_MS } });
  playingMedia(t);
  var starts = [];
  var seen = 0;
  for (var ms = 0; ms < 60000; ms += 10) {
    t.clock.advance(10);
    if (ms % 300 === 0) t.page.media({ duration: 30 }).play();   // the feed, each one plays
    var rounds = Math.floor(t.net.log.length / 4);
    if (rounds > seen) {
      seen = rounds;
      starts.push(t.clock.t);
    }
  }
  assert.equal(t.net.log.length % 4, 0, 'whole rounds only');
  var gaps = [];
  for (var i = 1; i < starts.length; i++) gaps.push(Math.round((starts[i] - starts[i - 1]) / 1000));
  assert.deepEqual(gaps.slice(0, 6), [1, 2, 4, 8, 15, 15]);
  assert(seen <= 8, seen + ' rounds in 60 s, as by the backoff alone');
  // A paused known element played again while a retry waits: no extra round either.
  var before = t.net.log.length;
  var el = t.page.media({ duration: 30 });
  el.play();
  t.clock.advance(5);
  el.pause();
  el.play();
  t.clock.advance(5);
  assert.equal(t.net.log.length, before, 'the scheduled retry covers it');
});

test('backoff: none while everything is paused; the next play tries once', function () {
  var t = boot({ server: false });
  var el = playingMedia(t);
  t.clock.advance(20);
  el.pause();
  t.clock.advance(1);
  var before = t.net.log.length;
  t.clock.advance(120000);
  assert(t.net.log.length - before <= 4, 'at most the round already started');
  before = t.net.log.length;
  el.play();
  t.clock.advance(20);
  assert.equal(t.net.log.length - before, 4, 'one round on play');
});

test('cadence: poll_ms while playing, 5 s while all paused, at once on play, pause, volume, rate', function () {
  var t = boot();
  var el = playingMedia(t);
  t.clock.advance(100);
  var before = stateRequests(t);
  t.clock.advance(5000);
  assert.equal(stateRequests(t) - before, 10, 'every 500 ms while playing');
  t.server.state.poll_ms = 1000;
  t.server.state.version++;
  t.clock.advance(600);
  before = stateRequests(t);
  t.clock.advance(5000);
  assert.equal(stateRequests(t) - before, 5, 'the served poll_ms');
  el.pause();
  t.clock.advance(10);
  before = stateRequests(t);
  t.clock.advance(20000);
  assert.equal(stateRequests(t) - before, 4, 'every 5 s while paused');
  ['play', 'pause', 'volumechange', 'ended'].forEach(function (type) {
    t.clock.advance(200);
    var n = stateRequests(t);
    if (type === 'play') el.play();
    else el.fire(type);
    t.clock.advance(60);
    assert(stateRequests(t) > n, type + ' asks at once');
  });
  var n = stateRequests(t);
  el.play();
  t.clock.advance(100);
  n = stateRequests(t);
  el._rate = 2;
  el.fire('ratechange');
  t.clock.advance(60);
  assert(stateRequests(t) > n, 'a foreign ratechange asks at once');
});

test('reports: the query carries the frame\'s values, all within the token rule', function () {
  var t = boot({ url: 'https://soundcloud.com/' });
  playingMedia(t);
  t.clock.advance(700);
  var q = lastQuery(t.server, '/v1/state');
  assert.equal(q.c, '0123456789abcdef');
  assert.equal(q.s, '1');
  assert.equal(q.t, '1');
  assert.equal(q.h, 'tampermonkey');
  assert.equal(q.e, 'chromium');
  assert.equal(q.j, '0');
  assert.equal(q.w, 'page');
  assert.equal(q.o, '0');
  assert.equal(q.d, '0');
  assert.equal(q.m, '1');
  assert.equal(q.p, '1');
  assert.equal(q.r, '0');
  assert.equal(q.q, '0');
  assert.equal(q.x, '0');
  assert.equal(q.l, undefined, 'l and n on the landing page only');
  assert.equal(q.n, undefined);
  var names = Object.keys(q).join('');
  assert.equal(names, 'cvimprqxthejwosdkz');
  var top = makePage();
  var frame = boot({ top: top.win, navigator: {} });
  playingMedia(frame);
  frame.clock.advance(20);
  assert.equal(lastQuery(frame.server, '/v1/state').t, '0', 'a subframe');
  assert.equal(lastQuery(frame.server, '/v1/state').e, 'other');
});
