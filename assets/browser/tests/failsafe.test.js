// SPDX-License-Identifier: AGPL-3.0-or-later
// The per-round fail-safe (design §2.1.6, G5, V2-2): a round without a valid answer is a miss
// and restores at once when all its requests have completed; a busy round (a 503, the last good
// port silent, or refusing for the first time while its answer is under 5 s old) waits, as does a
// round with a request still pending: 3 s, or 10 s while that port is only late or busy (1.3.0;
// late.test.js has the cases).

// A frame playing at the served 0.85x, its page values 1.0x and pitch on.
function slowedFrame(options) {
  var t = boot(options);
  var el = playingMedia(t, { rate: 1, defaultRate: 1, pitch: true });
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85, 'slowed at the start');
  return { t: t, el: el };
}

// Advances until just after the next state request goes out, and returns its time.
function untilNextRequest(t) {
  var n = t.net.count('/v1/state');
  for (var i = 0; i < 20000 && t.net.count('/v1/state') === n; i++) t.clock.advance(1);
  return t.clock.t;
}

function isRestored(el) {
  return el.playbackRate === 1 && el.defaultPlaybackRate === 1 && el.preservesPitch === true;
}

test('fail-safe: every candidate refuses and the last valid answer is over 5 s old: at once', function () {
  var f = slowedFrame();
  f.el.pause();
  f.t.clock.advance(10);
  // Paused: one poll every 5 s. CrossFX quits right after one of them.
  untilNextRequest(f.t);
  f.t.clock.advance(5);
  f.t.server.status = 'down';
  var at = untilNextRequest(f.t);
  assert(isRestored(f.el) === false, 'not before the round');
  f.t.clock.advance(10);
  assert(isRestored(f.el), 'restored as soon as the round completed');
  assert(f.t.clock.t - at <= 10);
});

test('fail-safe: a paused tab played long after CrossFX quit restores on its first round', function () {
  var f = slowedFrame();
  f.el.pause();
  f.t.clock.advance(10);
  f.t.server.status = 'down';
  f.t.clock.advance(60000);
  f.el.play();
  f.t.clock.advance(20);
  assert(isRestored(f.el));
});

test('fail-safe: a fast 404 or a proof-less answer plus refusals restores at once', function () {
  ['notfound', 'noproof'].forEach(function (status) {
    var f = slowedFrame();
    f.t.server.status = status;
    var at = untilNextRequest(f.t);
    f.t.clock.advance(10);
    assert(isRestored(f.el), status);
    assert(f.t.clock.t - at <= 10);
  });
});

test('fail-safe (busy): a 503 plus refusals: no restore before 10 s, restore at 10 s', function () {
  var f = slowedFrame();
  f.t.server.status = 'busy';
  var at = untilNextRequest(f.t);
  f.t.clock.advance(9900);
  assert.equal(f.el.playbackRate, 0.85, 'still slowed at 9.9 s');
  f.t.clock.advance(150);
  assert(isRestored(f.el), 'restored by 10.05 s after the first busy round');
  assert(f.t.clock.t - at < 10100);
});

test('fail-safe (busy): a 503 of another port only, the last good one refusing: 3 s', function () {
  var busy = function () { return { status: 503, responseHeaders: '', responseText: '' }; };
  var f = slowedFrame({ ports: { 21463: busy } });
  f.t.server.status = 'down';
  var at = untilNextRequest(f.t);
  f.t.clock.advance(2900);
  assert.equal(f.el.playbackRate, 0.85);
  f.t.clock.advance(150);
  assert(isRestored(f.el));
  assert(f.t.clock.t - at < 3100);
});

test('fail-safe (busy): the last good port refusing with a recent answer: restore in the next round', function () {
  var f = slowedFrame();
  f.t.server.status = 'down';
  var first = untilNextRequest(f.t);
  f.t.clock.advance(10);
  assert.equal(f.el.playbackRate, 0.85, 'the first failed round is busy');
  var second = untilNextRequest(f.t);
  assert(Math.abs(second - first - 1000) <= 20, 'the next round about 1 s later');
  f.t.clock.advance(10);
  assert(isRestored(f.el), 'the second refusal is a miss');
});

test('fail-safe: the same refusal with a valid answer over 5 s old restores at once', function () {
  var f = slowedFrame();
  f.el.pause();
  f.t.clock.advance(10);
  untilNextRequest(f.t);
  f.t.clock.advance(5);
  f.t.server.status = 'down';
  f.t.clock.advance(5100);  // the next paused poll is the first round after 5 s
  assert(isRestored(f.el));
  var g = slowedFrame();
  g.el.pause();
  g.t.clock.advance(10);
  untilNextRequest(g.t);
  g.t.clock.advance(5);
  g.t.server.status = 'down';
  g.t.clock.advance(3000);
  g.el.play();             // under 5 s: busy, no restore yet
  g.t.clock.advance(10);
  assert.equal(g.el.playbackRate, 0.85);
  g.t.clock.advance(1100);
  assert(isRestored(g.el), 'the retry is a miss');
});

test('fail-safe: 10 s while the last good port is silent, whatever the others do, never sooner', function () {
  ['hang', 'refuse'].forEach(function (others) {
    var f = slowedFrame({ ports: { 21463: others, 23463: others, 25463: others } });
    f.t.server.status = 'hang';
    var at = untilNextRequest(f.t);
    f.t.clock.advance(9950);
    assert.equal(f.el.playbackRate, 0.85, 'still slowed: ' + others);
    f.t.clock.advance(100);
    assert(isRestored(f.el), 'restored at 10 s: ' + others);
    assert(f.t.clock.t - at <= 10060);
  });
});

test('fail-safe: 3 s, not 10, once the last good port has said it is no CrossFX and the others hang', function () {
  ['notfound', 'noproof'].forEach(function (status) {
    var f = slowedFrame({ ports: { 21463: 'hang', 23463: 'hang', 25463: 'hang' } });
    f.t.server.status = status;
    untilNextRequest(f.t);
    f.t.clock.advance(2950);
    assert.equal(f.el.playbackRate, 0.85, 'the round is pending: ' + status);
    f.t.clock.advance(100);
    assert(isRestored(f.el), 'restored at 3 s: ' + status);
  });
});

test('fail-safe: the rate comes back at the first valid answer of a later round', function () {
  var f = slowedFrame();
  f.t.server.status = 'notfound';
  untilNextRequest(f.t);
  f.t.clock.advance(10);
  assert(isRestored(f.el));
  f.t.server.status = 'up';
  f.t.clock.advance(1100);
  assert.equal(f.el.playbackRate, 0.85);
  assert.equal(f.t.cf.debug().restored, false);
});

test('fail-safe: a graceful quit (rate null) restores within one poll', function () {
  var f = slowedFrame();
  f.t.server.state.rate = null;
  f.t.server.state.mode = 'original';
  f.t.server.state.version++;
  f.t.clock.advance(520);
  assert(isRestored(f.el));
  f.t.server.status = 'down';
  f.t.clock.advance(10000);
  assert(isRestored(f.el));
  assert.equal(f.el.playbackRate, 1);
});

test('fail-safe: power off (rate null) puts the page\'s own values back, not 1.0', function () {
  var t = boot();
  var el = playingMedia(t, { rate: 1.1, defaultRate: 1.2, pitch: false });
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85);
  t.server.state.rate = null;
  t.server.state.version++;
  t.clock.advance(520);
  assert.equal(el.playbackRate, 1.1);
  assert.equal(el.defaultPlaybackRate, 1.2);
  assert.equal(el.preservesPitch, false);
});
