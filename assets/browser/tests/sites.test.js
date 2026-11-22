// SPDX-License-Identifier: AGPL-3.0-or-later
// The site lists CrossFX serves (design §2.1.2): the cache for the next start, the constants'
// fallback, `GM_setValue("sites")` only on a new rev, hostile lists rejected list by list, and
// never anything from an answer without the proof.

var HOSTILE_ENTRIES = [
  'https://evil.example', 'evil.example:8080', '*.evil.example', '127.0.0.1', '10.0.0.1',
  '__proto__', 42, null, {}, ['a.b'], 'a'.repeat(64) + '.example', 'x.' + 'a'.repeat(250),
  'Evil.Example', 'localhost', '', '.example.com', 'example.com.', 'a..b', 'ex ample.com',
  'exa/mple.com', 'example.com/x', 'xn--', 'constructor',
];

function storedSites(rev, lists) {
  return { seen_ms: new FakeClock().t - 60000, sites: { rev: rev, hook: lists.hook, guard: lists.guard,
    skip: lists.skip } };
}

test('sites: no cache, no configured lists: the constants, k=0', function () {
  var t = boot({ url: 'https://soundcloud.com/', server: false });
  assert.equal(t.cf.debug().sites.rev, 0);
  assert.equal(t.cf.debug().hooks, 4);
  assert.deepEqual(t.cf.debug().sites.guard, ['open.spotify.com', 'music.apple.com']);
  assert.deepEqual(t.cf.debug().sites.skip, []);
});

test('sites: the configuration\'s lists stand in for the constants, still k=0', function () {
  var config = testConfig({ sites: { hook: ['www.youtube.com'], guard: [], skip: ['bad host'] } });
  var t = boot({ url: 'https://www.youtube.com/watch', config: config, server: false });
  assert.equal(t.cf.debug().sites.rev, 0);
  assert.equal(t.cf.debug().hooks, 4);
  assert.deepEqual(t.cf.debug().sites.guard, []);
  assert.deepEqual(t.cf.debug().sites.skip, [], 'an invalid list falls back alone');
});

test('sites: the cached served lists are used at the next start, with their rev as k', function () {
  var store = storedSites(5, { hook: ['www.youtube.com'], guard: [], skip: [] });
  var youtube = boot({ url: 'https://www.youtube.com/watch', store: store });
  assert.equal(youtube.cf.debug().hooks, 4);
  assert.equal(youtube.cf.debug().sites.rev, 5);
  playingMedia(youtube);
  youtube.clock.advance(20);
  assert.equal(youtube.server.queries[0].query.k, '5');
  var soundcloud = boot({ url: 'https://soundcloud.com/', store: storedSites(5, { hook: ['www.youtube.com'],
    guard: [], skip: [] }) });
  assert.equal(soundcloud.cf.debug().hooks, 0, 'the served list replaced the constant');
});

test('sites: a missing or invalid cache gives the constants', function () {
  [{ hook: ['a.example'] }, { rev: 0, hook: ['a.example'] }, { rev: '5', hook: ['a.example'] },
    { rev: 1.5, hook: ['a.example'] }, 'text', 7, null].forEach(function (cached) {
    var t = boot({ url: 'https://a.example/', store: { seen_ms: new FakeClock().t - 60000, sites: cached } });
    assert.equal(t.cf.debug().sites.rev, 0, JSON.stringify(cached));
    assert.equal(t.cf.debug().hooks, 0, JSON.stringify(cached));
  });
});

test('sites: a hostile entry rejects its list only, and the constant stays', function () {
  HOSTILE_ENTRIES.forEach(function (entry) {
    var t = boot({ url: 'https://soundcloud.com/', store: storedSites(3, {
      hook: ['www.youtube.com', entry], guard: ['open.spotify.com'], skip: ['skip.example'] }) });
    var sites = t.cf.debug().sites;
    assert.deepEqual(sites.hook, ['open.spotify.com', 'soundcloud.com', 'music.apple.com'], String(entry));
    assert.deepEqual(sites.guard, ['open.spotify.com']);
    assert.deepEqual(sites.skip, ['skip.example']);
    assert.equal(t.cf.debug().hooks, 4, 'the constant hook list for ' + String(entry));
  });
  var long = [];
  for (var i = 0; i < 33; i++) long.push('h' + i + '.example');
  var t = boot({ url: 'https://h1.example/', store: storedSites(3, { hook: long, guard: [], skip: [] }) });
  assert.equal(t.cf.debug().hooks, 0, 'more than 32 entries');
  var ok = boot({ url: 'https://h1.example/', store: storedSites(3, { hook: long.slice(0, 32), guard: [], skip: [] }) });
  assert.equal(ok.cf.debug().hooks, 4, '32 entries are fine');
});

test('sites: GM_setValue("sites") only when the served rev is new', function () {
  var t = boot({ store: { seen_ms: new FakeClock().t - 60000 } });
  playingMedia(t);
  t.clock.advance(5000);
  assert.equal(t.store.setCount('sites'), 1);
  assert.equal(t.store.values.sites.rev, 1);
  assert.equal(t.cf.debug().sites.rev, 1, 'k follows at once');
  assert.equal(lastQuery(t.server, '/v1/state').k, '1');
  var again = boot({ store: t.store.values });
  playingMedia(again);
  again.clock.advance(5000);
  assert.equal(again.store.setCount('sites'), 0, 'the same rev is never written again');
  again.server.state.sites = { rev: 2, hook: ['www.youtube.com'], guard: [], skip: [] };
  again.server.state.version++;
  again.clock.advance(1000);
  assert.equal(again.store.setCount('sites'), 1);
  assert.deepEqual(again.store.values.sites.hook, ['www.youtube.com']);
  assert.equal(again.cf.debug().hooks, 0, 'hooks wait for the next load');
});

test('sites: a served skip list takes the frame out at once', function () {
  var server = new FakeServer({ sites: { rev: 4, hook: [], guard: [], skip: ['example.com'] } });
  var t = boot({ server: server });
  var el = playingMedia(t, { rate: 1.1, defaultRate: 1.1 });
  t.clock.advance(20);
  assert.equal(t.cf.debug().quiet, true);
  assert.equal(el.playbackRate, 1.1, 'restored');
  var before = t.net.log.length;
  t.clock.advance(30000);
  assert.equal(t.net.log.length, before, 'no more requests');
  var next = boot({ store: t.store.values });
  assert.equal(next.cf.debug().inert, 'excluded', 'skipped from the start on the next load');
});

test('sites: lists from an answer without the proof are ignored', function () {
  var squatter = function (parsed) {
    return { status: 200, responseHeaders: 'content-type: application/json\r\n', responseText: JSON.stringify({
      app: 'CrossFX', api: 1, instance: 'ffffffffffffffff', version: 9, mode_since: 9, rate: 1.5,
      sites: { rev: 99, hook: ['evil.example'], guard: ['evil.example'], skip: ['example.com'] } }) };
  };
  var t = boot({ server: false, ports: { 27463: squatter, 21463: new FakeServer() } });
  var el = playingMedia(t);
  t.clock.advance(5000);
  assert.equal(t.cf.debug().sites.rev, 1);
  assert.equal(t.store.values.sites.rev, 1);
  assert.equal(t.cf.debug().quiet, false);
  assert.equal(el.playbackRate, 0.85, 'the rate of the real CrossFX on the next port');
});

test('sites: whatever the lists, every request URL still matches the pattern', function () {
  var rng = new Lcg(7);
  for (var round = 0; round < 40; round++) {
    var lists = {};
    ['hook', 'guard', 'skip'].forEach(function (name) {
      var list = [];
      var n = Math.floor(rng.next() * 5);
      for (var i = 0; i < n; i++) list.push(rng.next() < 0.5 ? rng.pick(HOSTILE_ENTRIES) : 'h' + i + '.example');
      lists[name] = list;
    });
    var server = new FakeServer({ sites: { rev: 10 + round, hook: lists.hook, guard: lists.guard, skip: lists.skip } });
    var t = boot({ server: server, store: storedSites(round + 1, lists), url: 'https://h0.example/' });
    playingMedia(t);
    t.clock.advance(3000);
    t.net.log.forEach(function (options) {
      assert(URL_PATTERN.test(options.url), options.url);
    });
  }
});
