// SPDX-License-Identifier: AGPL-3.0-or-later
// The site rules (1.3.0, R-6) on the script's side: SipHash-2-4 against the official vectors, the
// names a frame has, `u` and `y` only once CrossFX says it has rules, and no flash of another
// mode before the site's own answer.

// Worked out apart from the script (a plain 64-bit SipHash-2-4 under TEST_PROOF's 16 bytes).
var PRINTS = {
  'example.com': '555a4747931f284c',
  'www.example.com': '88131e1bef6e4afa',
  'a.b.c.d.example.com': 'abd1dd19f9ea9a10',
  'c.d.example.com': 'deddd920ffd04476',
  'd.example.com': '87922702bac14a8c',
};
function stateQueries(t) {
  return t.server.queries.filter(function (q) { return q.path === '/v1/state'; }).map(function (q) { return q.query; });
}
function ratesWritten(el) {
  return el._writes.filter(function (w) { return w[0] === 'playbackRate'; }).map(function (w) { return w[1]; });
}
function rulesBoot(rules, options) {
  options = options || {};
  var server = new FakeServer(options.state);
  server.state.rules = true;
  for (var site in rules) server.siteRules[PRINTS[site]] = rules[site];
  return boot({ url: options.url, server: server });
}

test('site rules: SipHash-2-4 gives the official vectors', function () {
  var hash = boot({ noStart: true }).cf.debug().sipHash;
  var key = '000102030405060708090a0b0c0d0e0f';
  // vectors_sip64 of the reference implementation: the message is 00, 01, ... n-1.
  var expected = { 0: '726fdb47dd0e0e31', 1: '74f839c593dc67fd', 7: 'ab0200f58b01d137', 8: '93f5f5799a932462',
    9: '9e0082df0ba9e4b0', 14: 'f723ca908e7af2ee', 15: 'a129ca6149be45e5', 16: '3f2acc7f57c29bdb',
    31: '32d892fad841c342' };
  Object.keys(expected).forEach(function (length) {
    var message = '';
    for (var i = 0; i < Number(length); i++) message += String.fromCharCode(i);
    assert.equal(hash(key, message), expected[length], length + ' bytes');
  });
  for (var name in PRINTS) assert.equal(hash(TEST_PROOF, name), PRINTS[name], name);
});

test('site rules: the names of a site, the most exact first, never more than four', function () {
  var names = boot({ noStart: true }).cf.debug().siteNames;
  assert.deepEqual(names('example.com'), ['example.com']);
  assert.deepEqual(names('www.example.com'), ['www.example.com', 'example.com']);
  assert.deepEqual(names('a.b.example.com'), ['a.b.example.com', 'b.example.com', 'example.com']);
  assert.deepEqual(names('b.c.d.example.com'), ['b.c.d.example.com', 'c.d.example.com', 'd.example.com', 'example.com']);
  assert.deepEqual(names('a.b.c.d.example.com'), ['a.b.c.d.example.com', 'c.d.example.com', 'd.example.com', 'example.com']);
  assert.deepEqual(names('my_site.example.com'), ['my_site.example.com', 'example.com']);
  assert.deepEqual(names('xn--e1afmkfd.xn--p1ai'), ['xn--e1afmkfd.xn--p1ai']);
  ['', 'localhost', '127.0.0.1', '[::1]', '::1', 'a..com', '.com', 'пример.рф', 'a b.com',
    'a.' + 'b'.repeat(252)].forEach(function (none) {
    assert.deepEqual(names(none), [], JSON.stringify(none));
  });
});

test('site rules: nothing about the site leaves the page while CrossFX has no rules', function () {
  var t = boot();
  playingMedia(t);
  t.clock.advance(3000);
  assert(stateQueries(t).length > 3);
  stateQueries(t).forEach(function (q) {
    assert.equal(q.u, undefined);
    assert.equal(q.y, undefined);
  });
});

test('site rules: the first answer is not applied; the site\'s own comes at once, asked for whole', function () {
  var t = rulesBoot({ 'example.com': { mode: 'original', rate: null, preserves_pitch: true } });
  var el = playingMedia(t);
  t.clock.advance(10);
  var asked = stateQueries(t);
  assert.equal(asked[0].u, undefined);
  assert.equal(asked[1].u, PRINTS['example.com']);
  assert.equal(asked[1].y, undefined, 'one name, no y');
  assert.equal(asked[1].i, undefined, 'the whole state');
  assert.equal(t.cf.debug().applied.rule, true);
  assert.equal(t.cf.debug().applied.mode, 'original');
  assert.equal(el._writes.length, 0, 'Slowed never flashed up');
  t.clock.advance(2000);
  var last = lastState(t);
  assert.equal(last.u, PRINTS['example.com'], 'every later query has it');
  assert.equal(last.i, TEST_INSTANCE, 'and the instance: a 204 again');
  assert(stateQueries(t).length < 10, 'one query more, not a loop');
});

test('site rules: a rule in general Normal, and a site without a rule', function () {
  var t = rulesBoot({ 'example.com': { mode: 'speed', rate: 1.5 } }, { url: 'https://www.example.com/',
    state: { mode: 'original', rate: null, preserves_pitch: true } });
  var el = playingMedia(t);
  t.clock.advance(20);
  assert.equal(el.playbackRate, 1.5);
  assert.equal(lastState(t).u, PRINTS['www.example.com'] + PRINTS['example.com']);
  var other = rulesBoot({ 'example.com': { mode: 'original', rate: null } }, { url: 'https://other.net/' });
  var plain = playingMedia(other);
  other.clock.advance(20);
  assert.equal(plain.playbackRate, 0.85, 'the general mode');
  assert.equal(other.cf.debug().applied.rule, false);
  assert.equal(lastState(other).u.length, 16);
});

test('site rules: a long name fills u and y with two each, and the exact rule wins', function () {
  var t = rulesBoot({ 'example.com': { rate: 0.7 }, 'c.d.example.com': { rate: 0.6 } },
    { url: 'https://A.B.C.D.Example.com./x' });
  var el = playingMedia(t);
  t.clock.advance(20);
  assert.equal(lastState(t).u, PRINTS['a.b.c.d.example.com'] + PRINTS['c.d.example.com']);
  assert.equal(lastState(t).y, PRINTS['d.example.com'] + PRINTS['example.com']);
  assert.equal(el.playbackRate, 0.6);
  t.net.urls().forEach(function (url) {
    assert(URL_PATTERN.test(url), url);
    assert(url.indexOf('example') < 0, 'no name in the clear');
  });
});

test('site rules: a site no rule can name takes the first answer', function () {
  ['http://192.168.1.10/', 'http://nas/'].forEach(function (url) {
    var t = rulesBoot({}, { url: url });
    var el = playingMedia(t);
    t.clock.advance(5);
    assert.equal(el.playbackRate, 0.85, url);
    t.clock.advance(2000);
    stateQueries(t).forEach(function (q) { assert.equal(q.u, undefined); });
    assert.equal(lastState(t).i, TEST_INSTANCE);
  });
});

test('site rules: the first rule keeps what is in force until the site\'s answer; the last one ends the queries', function () {
  var t = boot();
  var el = playingMedia(t);
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85);
  el._writes = [];
  t.server.siteRules[PRINTS['example.com']] = { mode: 'speed', rate: 1.25 };
  serve(t, { mode: 'speed', rate: 1.4, rules: true });
  t.clock.advance(1000);
  assert.deepEqual(ratesWritten(el), [1.25], 'the general 1.4 never came through');
  var before = stateQueries(t).length;
  serve(t, { rules: false });
  t.clock.advance(1500);
  assert.equal(el.playbackRate, 1.4);
  assert(stateQueries(t).length > before + 1);
  assert.equal(lastState(t).u, undefined);
  assert.equal(lastState(t).y, undefined);
});

test('site rules: an answer lost in between applies nothing, and the next round asks for the site again', function () {
  var t = rulesBoot({ 'example.com': { mode: 'original', rate: null } });
  var answers = 0;
  t.net.ports[27463] = function (parsed, options) {
    answers++;
    if (answers === 2 || answers === 3) return 'refuse';
    return t.server.answer(parsed, options.headers);
  };
  var el = playingMedia(t);
  t.clock.advance(5000);
  assert.equal(el._writes.length, 0);
  assert.equal(t.cf.debug().applied.rule, true);
  assert.equal(lastState(t).u, PRINTS['example.com']);
});

test('site rules: a broken first answer is a miss, not a reason to ask', function () {
  var t = rulesBoot({}, { state: { version: 'x' } });
  playingMedia(t);
  t.clock.advance(500);
  assert.equal(stateQueries(t).length, 1);
  assert.equal(stateQueries(t)[0].u, undefined);
  assert.equal(t.cf.debug().failStreak, 1);
});

test('site rules: a rule does not speed a live stream up', function () {
  var t = rulesBoot({ 'example.com': { mode: 'speed', rate: 1.5 } });
  var el = playingMedia(t, { duration: Infinity });
  t.clock.advance(2000);
  assert.equal(t.cf.debug().applied.rate, 1.5);
  assert.equal(el._writes.length, 0);
});

test('site rules: a new instance of CrossFX with the rules still there is answered in one round', function () {
  var t = rulesBoot({ 'example.com': { rate: 0.7 } });
  var el = playingMedia(t);
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.7);
  el._writes = [];
  t.server.state.instance = 'ffff000011112222';
  t.clock.advance(1200);
  assert.equal(t.cf.debug().applied.instance, 'ffff000011112222');
  assert.equal(el._writes.length, 0);
});
