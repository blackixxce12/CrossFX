// SPDX-License-Identifier: AGPL-3.0-or-later
// The A-B repeat (1.3.0, R-9), with elements whose playhead runs with the test's clock.

var LOOP_PAGE = { badge: false, hold_rate: 2, keep_pitch: false, keys: [{ a: 'loop', c: 'KeyB', s: true }], text: {} };

function loopBoot(options) {
  options = options || {};
  var state = { mode: 'original', rate: null, preserves_pitch: true, page: LOOP_PAGE };
  for (var name in options.state || {}) state[name] = options.state[name];
  return boot({ url: options.url, server: new FakeServer(state) });
}
function runningMedia(t, props) {
  var el = t.page.media(props);
  withPlayhead(t, el);
  el.play();
  t.clock.advance(10);
  return el;
}
function next(t) {
  t.cf.debug().tools.loopNext();
}
function loopOf(t) {
  return t.cf.debug().tools.loop();
}
function near(actual, expected, within, message) {
  assert(Math.abs(actual - expected) <= within, (message || '') + ': ' + actual + ' is not about ' + expected);
}
// A at `a` seconds, B at `b`, by seeking there while it plays.
function loopBetween(t, el, a, b) {
  el.currentTime = a;
  t.clock.advance(1);
  next(t);
  el.currentTime = b;
  t.clock.advance(1);
  next(t);
  t.clock.advance(1);
}
// The highest and lowest position over `ms`, looked at every 20 ms.
function span(t, el, ms) {
  var out = { min: Infinity, max: -Infinity };
  for (var i = 0; i < ms; i += 20) {
    t.clock.advance(20);
    out.min = Math.min(out.min, el.currentTime);
    out.max = Math.max(out.max, el.currentTime);
  }
  return out;
}

test('loop: A, B, and back to A every time B is passed; the third press ends it', function () {
  var t = loopBoot();
  var el = runningMedia(t);
  t.clock.advance(1990);
  next(t);
  near(loopOf(t).a, 2, 0.02, 'A');
  assert.equal(loopOf(t).b, -1);
  t.clock.advance(2000);
  next(t);
  near(loopOf(t).b, 4, 0.02, 'B');
  t.clock.advance(1);
  near(el.currentTime, 2, 0.02, 'back to A at once');
  var seen = span(t, el, 9000);
  assert(seen.min >= 1.98 && seen.max <= 4.05, JSON.stringify(seen));
  assert.equal(el.seeks.length, 5, 'one jump a pass');
  assert.equal(el._writes.length, 0, 'the rate and the pitch are not written');
  next(t);
  assert.equal(loopOf(t), null);
  t.clock.advance(3000);
  assert(el.currentTime > 4.05, 'it runs on');
  assert.equal(el.seeks.length, 5);
});

test('loop: B before A change places; a stretch under half a second is not taken', function () {
  var t = loopBoot();
  var el = runningMedia(t);
  loopBetween(t, el, 10, 8);
  near(loopOf(t).a, 8, 0.01);
  near(loopOf(t).b, 10, 0.01);
  var seen = span(t, el, 5000);
  assert(seen.min >= 7.98 && seen.max <= 10.05, JSON.stringify(seen));
  next(t);
  el.currentTime = 20;
  t.clock.advance(1);
  next(t);
  t.clock.advance(300);
  next(t);
  assert.equal(loopOf(t).b, -1, 'too short: B still waits');
  t.clock.advance(400);
  next(t);
  near(loopOf(t).b - loopOf(t).a, 0.7, 0.02);
});

test('loop: at 0.25x and at 4x', function () {
  [0.25, 4].forEach(function (rate) {
    var t = loopBoot({ state: { mode: 'speed', rate: rate } });
    var el = runningMedia(t);
    assert.equal(el.playbackRate, rate);
    loopBetween(t, el, 30, 32);
    var seen = span(t, el, 20000);
    assert(seen.min >= 29.9 && seen.max <= 32 + 0.03 * rate + 0.08, rate + ': ' + JSON.stringify(seen));
    assert(el.seeks.length > 2);
    // The speed changes inside the stretch: the timer is aimed anew.
    serve(t, { rate: 1 });
    t.clock.advance(600);
    seen = span(t, el, 6000);
    assert(seen.max <= 32.05, 'after the change: ' + JSON.stringify(seen));
  });
});

test('loop: the user may leave the stretch both ways; it takes hold again from inside', function () {
  var t = loopBoot();
  var el = runningMedia(t);
  loopBetween(t, el, 10, 12);
  t.clock.advance(5000);
  var jumps = el.seeks.length;
  el.currentTime = 50;
  t.clock.advance(5000);
  near(el.currentTime, 55, 0.05, 'left alone past B');
  el.currentTime = 5;
  t.clock.advance(4000);
  near(el.currentTime, 9, 0.05, 'left alone before A');
  assert.equal(el.seeks.length, jumps + 2, 'no jump of ours');
  t.clock.advance(3500);
  assert(el.currentTime < 12.05, 'then it runs into the stretch and repeats');
  // A seek over B whose event is still to come is no run past B either.
  el.seekMs = 700;
  el.currentTime = 30;
  t.clock.advance(1000);
  near(el.currentTime, 30.3, 0.05);
});

test('loop: a pause inside the stretch holds no timer, and it goes on afterwards', function () {
  var t = loopBoot();
  var el = runningMedia(t);
  loopBetween(t, el, 10, 12);
  t.clock.advance(1000);
  assert.equal(loopOf(t).timed, true);
  el.pause();
  t.clock.advance(1);
  assert.equal(loopOf(t).timed, false);
  t.clock.advance(60000);
  near(el.currentTime, 11, 0.05);
  el.play();
  var seen = span(t, el, 5000);
  assert(seen.max <= 12.05 && seen.min >= 9.98, JSON.stringify(seen));
});

test('loop: B at the very end is a little before it; a late timer meets the end and starts again', function () {
  var t = loopBoot();
  var el = runningMedia(t, { duration: 60 });
  el.currentTime = 57;
  t.clock.advance(1);
  next(t);
  el.pause();
  el.currentTime = 60;
  t.clock.advance(1);
  next(t);
  near(loopOf(t).b, 59.75, 0.001);
  el.play();
  t.clock.advance(5);
  assert(el.currentTime < 58, 'from B back to A');
  // The tab in the background: no timer in time, no timeupdate; only `ended`.
  el.paused = true;
  el.ended = true;
  el.fire('ended');
  t.clock.advance(5);
  assert.equal(el.paused, false);
  near(el.currentTime, 57, 0.05);
  // The end reached from past B, by the user's own seek: the end it is.
  el.currentTime = 59.9;
  t.clock.advance(1000);
  assert.equal(el.ended, true);
});

test('loop: a new source ends it, and its listeners go', function () {
  ['loadstart', 'emptied'].forEach(function (type) {
    var t = loopBoot();
    var el = runningMedia(t);
    var before = el.listenerCount();
    next(t);
    assert(el.listenerCount() > before);
    el.currentTime = 20;
    t.clock.advance(1);
    next(t);
    assert(loopOf(t).b > 0);
    el.fire(type);
    assert.equal(loopOf(t), null, type);
    assert.equal(el.listenerCount(), before);
  });
});

test('loop: no repeat of a live, streamed or short element, nor of one that never played', function () {
  [{ duration: Infinity }, { duration: 5 }, { duration: NaN }, { srcObject: { getTracks: function () {} } }].forEach(function (props) {
    var t = loopBoot();
    var el = t.page.media(props);
    el.play();
    t.clock.advance(10);
    next(t);
    assert.equal(loopOf(t), null, JSON.stringify(props));
  });
  var t = loopBoot({ url: 'https://www.youtube.com/watch' });
  var live = t.page.media({ ancestorClasses: ['ytp-live'], currentTime: 5 });
  live.play();
  t.clock.advance(10);
  next(t);
  assert.equal(loopOf(t), null);
  var idle = loopBoot();
  idle.page.media({ currentTime: 5 });
  idle.page.visibility('visible');
  next(idle);
  assert.equal(loopOf(idle), null);
});

test('loop: a player that refuses the jump, or takes it back, is left alone after a second', function () {
  // Refused outright.
  var t = loopBoot();
  var el = runningMedia(t);
  loopBetween(t, el, 10, 12);
  t.clock.advance(1000);
  var tries = el.seeks.length;
  el.onSeek = function () { return null; };
  t.clock.advance(1500);
  assert(loopOf(t) !== null, 'not at once');
  assert.equal(el.seeks.length, tries + 1, 'one try');
  t.clock.advance(1000);
  assert.equal(loopOf(t), null);
  // Taken, and put back by the player.
  var back = loopBoot();
  var song = runningMedia(back);
  loopBetween(back, song, 10, 12);
  back.clock.advance(1900);
  back.clock.setTimer(function () { song.currentTime = 12.4; }, 300);
  back.clock.advance(1500);
  assert.equal(loopOf(back), null);
  assert(song.currentTime > 12.4);
});

test('loop: a slow seek is no refusal, nor is the user\'s own seek right after a jump', function () {
  var t = loopBoot();
  var el = runningMedia(t);
  loopBetween(t, el, 10, 12);
  t.clock.advance(1000);
  el.seekMs = 4500;
  t.clock.advance(5000);
  assert(loopOf(t) !== null, 'still loading');
  el.seekMs = 0;
  t.clock.advance(1000);
  assert(loopOf(t) !== null);
  t.clock.advance(1100);
  var user = loopBoot();
  var song = runningMedia(user);
  loopBetween(user, song, 10, 12);
  user.clock.advance(2010);
  near(song.currentTime, 10, 0.1);
  user.page.gesture('pointerdown', [], true);
  song.currentTime = 40;
  user.clock.advance(3000);
  assert(loopOf(user) !== null, 'the user went elsewhere: the repeat waits');
  near(song.currentTime, 43, 0.05);
});

test('loop: the largest playing element is the one, and a heard one before a silent clip', function () {
  var box = function (w, h) {
    return function () { return { left: 0, top: 0, right: w, bottom: h }; };
  };
  var t = loopBoot();
  t.win.innerWidth = 1000;
  t.win.innerHeight = 800;
  var small = runningMedia(t, { getBoundingClientRect: box(100, 100) });
  var large = runningMedia(t, { getBoundingClientRect: box(600, 400) });
  runningMedia(t, { getBoundingClientRect: box(1000, 800), muted: true });
  runningMedia(t, { getBoundingClientRect: function () { return { left: 2000, top: 0, right: 3000, bottom: 800 }; } });
  next(t);
  assert(loopOf(t).el === large);
  next(t);
  // A is set, then another plays alone: A starts over there.
  large.pause();
  t.clock.advance(5);
  next(t);
  assert(loopOf(t).el === small);
  // Sounds alone: the last one started.
  var audio = loopBoot();
  runningMedia(audio, { tag: 'audio' });
  var last = runningMedia(audio, { tag: 'audio' });
  next(audio);
  assert(loopOf(audio).el === last);
});

test('loop: it goes with the key and the badge, with the power, and with CrossFX', function () {
  var started = function () {
    var t = loopBoot();
    var el = runningMedia(t);
    loopBetween(t, el, 10, 12);
    t.clock.advance(100);
    assert(loopOf(t) !== null);
    t.el = el;
    return t;
  };
  var t = started();
  serve(t, { page: { badge: false, keys: [{ a: 'slower', c: 'KeyZ' }] } });
  t.clock.advance(600);
  assert.equal(loopOf(t), null, 'the key went');
  t = started();
  serve(t, { page: { badge: true, keys: [] } });
  t.clock.advance(600);
  assert(loopOf(t) !== null, 'the badge has it too');
  t = started();
  delete t.server.state.page;
  serve(t, {});
  t.clock.advance(600);
  assert.equal(loopOf(t), null, 'the power went');
  t = started();
  t.server.status = 'down';
  t.clock.advance(5000);
  assert.equal(loopOf(t), null, 'CrossFX went');
  assert(t.el.currentTime > 12.5);
  t.server.status = 'up';
  t.clock.advance(20000);
  assert.equal(loopOf(t), null, 'and it does not come back by itself');
  // A new mode leaves it: it is no speed.
  t = started();
  serve(t, { mode: 'slowed', rate: 0.85 });
  t.clock.advance(3000);
  assert(loopOf(t) !== null);
});

test('loop: a repeat through the reverb closes the room by its seek and keeps the element routed', function () {
  var t = reverbBoot({ state: { page: LOOP_PAGE } });
  var el = blobMedia(t);
  withPlayhead(t, el);
  el.play();
  t.clock.advance(400);
  assert.equal(t.cf.debug().record(el).route.state, 'reverb');
  loopBetween(t, el, 10, 12);
  t.clock.advance(6000);
  assert(el.currentTime < 12.1);
  assert.equal(t.cf.debug().record(el).stalled, false);
  assert.equal(t.cf.debug().record(el).route.state, 'reverb');
  assert.equal(t.cf.debug().inert, '');
});
