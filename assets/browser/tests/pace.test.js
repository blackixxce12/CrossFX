// SPDX-License-Identifier: AGPL-3.0-or-later
// The speed as it is heard (the owner's report of 2026-12-24: after a playlist had moved on, a
// track played at normal speed although the mode was on, until a seek or the next track). The
// cause is not known, so these cases do not depend on one: the engine here has a speed of its own
// beside `playbackRate` (`el.engine`, withPlayhead). Then the players nothing told the script of,
// and those that only say that they play.

var STUCK = {
  // It passes over a write of the value that the property has.
  sameValue: function () { return { rate: 1, takes: function (value, before) { return value !== before; } }; },
  // It takes nothing at all.
  deaf: function () { return { rate: 1, takes: function () { return false; } }; },
};

// A track in Slowed + Reverb, or in the `state` given, that has played for a second.
function paceTrack(state, props) {
  var t = reverbBoot(state ? { state: state } : undefined);
  props = props || {};
  if (props.duration === undefined) props.duration = 7200;
  var el = withPlayhead(t, playRouted(t, props));
  t.clock.advance(1000);
  return { t: t, el: el, rec: t.cf.debug().record(el) };
}
// The engine goes on at `rate` from here on, with the property as it is.
function derail(f, engine) {
  f.el.engine = engine;
  f.el._writes = [];
}
// The element's position while `run` runs: where it was, or `rate` seconds on for each second of it.
function stoodStill(el, run, rate) {
  el.currentTime;                  // what was played so far
  el.engine = { rate: rate || 0, takes: function () { return false; } };
  run();
  el.currentTime;
  el.engine = null;
}
function heard(el) {
  return el.engine ? el.engine.rate : el.playbackRate;
}
function rateWrites(el) {
  return el._writes.filter(function (w) { return w[0] === 'playbackRate'; }).map(function (w) { return w[1]; });
}
function report(t) {
  t.clock.advance(600);
  return lastState(t);
}

test('pace: the property right and the speed wrong: written again by way of the value beside it', function () {
  [[0.85, 1], [0.7, 1], [1.25, 1], [1, 1.25], [4, 1]].forEach(function (pair) {
    var f = paceTrack({ mode: 'speed', rate: pair[0], reverb_on: true }, { rate: 1.1 });
    derail(f, STUCK.sameValue());
    f.el.engine.rate = pair[1];
    var took = 0;
    while (heard(f.el) !== pair[0] && took < 20000) {
      f.t.clock.advance(100);
      took += 100;
    }
    var what = pair[0] + ' heard as ' + pair[1];
    assert(took <= 9000, what + ': ' + took);
    var beside = pair[0] === 4 ? 3.99 : pair[0] + 0.01;
    assert.equal(rateWrites(f.el).length, 2, what);
    assert(Math.abs(rateWrites(f.el)[0] - beside) < 1e-9, what);
    assert.equal(rateWrites(f.el)[1], pair[0], what);
    assert.equal(f.rec.fights.length, 0, 'no quarrel with its own writes');
    assert.equal(f.el.defaultPlaybackRate, pair[0]);
    // It is heard to have helped, and then nothing more is written.
    f.t.clock.advance(600000);
    assert.equal(f.el._writes.length, 2, what);
    assert.deepEqual(f.t.cf.debug().paces, { tries: 1, cured: 1, failed: 0 });
    var q = report(f.t);
    assert.deepEqual([q.p, q.r, q.x, q.f], ['1', '1', '0', '1.1.0'], what);
  });
});

test('pace: what cannot be cured is written three times, and then the report does not claim the mode', function () {
  var f = paceTrack();
  assert.deepEqual([report(f.t).p, lastState(f.t).r, lastState(f.t).f], ['1', '1', undefined]);
  derail(f, STUCK.deaf());
  f.t.clock.advance(40000);
  assert.equal(f.el._writes.length, 6);
  var q = report(f.t);
  assert.deepEqual([q.m, q.p, q.r, q.q, q.x, q.f], ['1', '0', '0', '0', '1', '3.0.1']);
  f.t.clock.advance(600000);
  assert.equal(f.el._writes.length, 6, 'three for one source');
  assert.equal(report(f.t).f, '3.0.1');
  assert.equal(f.rec.givenUp, false);
  // Heard at its speed after all: the report says so, by itself.
  f.el.engine = null;
  f.t.clock.advance(6000);
  q = report(f.t);
  assert.deepEqual([q.p, q.r, q.x, q.f], ['1', '1', '0', '3.0.1']);
  // The next source has three of its own.
  derail(f, STUCK.deaf());
  f.el.fire('loadstart');
  f.el.fire('loadedmetadata');
  f.el.fire('playing');
  f.el._writes = [];
  f.t.clock.advance(60000);
  assert.equal(f.el._writes.length, 6);
  assert.deepEqual([report(f.t).p, lastState(f.t).f], ['0', '6.0.2']);
  // And a source that plays as it should is the mode's from its first moment.
  f.el.engine = null;
  f.el.fire('loadstart');
  f.el.fire('loadedmetadata');
  f.el.fire('playing');
  q = report(f.t);
  assert.deepEqual([q.p, q.r, q.x], ['1', '1', '0']);
  derail(f, STUCK.deaf());
  f.t.clock.advance(60000);
  assert.equal(report(f.t).x, '1');
  // Normal with the reverb asks for no speed: nothing is wrong with it there.
  serve(f.t, { mode: 'original', rate: null, reverb_on: true });
  f.t.clock.advance(2000);
  q = report(f.t);
  assert.deepEqual([q.p, q.r, q.x], ['1', '1', '0']);
});

test('pace: ten minutes of a healthy element bring no write, whatever rounds or delays the numbers', function () {
  [0.25, 0.5, 0.85, 1, 1.25, 2, 4].forEach(function (rate) {
    [0, 0.04, 0.1].forEach(function (rounding) {
      [0, 900, 5000].forEach(function (late) {
        var random = new Lcg(rate * 1000 + late);
        var t = makeEnv({ server: new FakeServer({ mode: 'speed', rate: rate }) });
        t.env.setTimer = function (fn, ms) {
          return t.clock.setTimer(fn, ms + Math.floor(random.next() * late));
        };
        t.cf = createCrossfx(t.env).start();
        var el = t.page.media({ duration: 7200, rate: 1.1 });
        withPlayhead(t, el);
        el.rounding = rounding;
        el.play();
        t.clock.advance(1000 + 2 * late);
        el._writes = [];
        t.clock.advance(600000);
        assert.equal(el._writes.length, 0, [rate, rounding, late].join(', '));
        assert.equal(lastState(t).p, '1');
        assert.equal(lastState(t).f, undefined);
      });
    });
  });
});

test('pace: a page with a coarse `currentTime` of its own is not believed', function () {
  [0.8, 0.9, 1.1, 1.25].forEach(function (rate) {
    [0.5, 1, 100000].forEach(function (rounding) {
      var t = makeEnv({ server: new FakeServer({ mode: 'speed', rate: rate }) });
      Object.defineProperty(t.env.page.HTMLMediaElement.prototype, 'currentTime', { configurable: true,
        get: function () { return this.realTime ? this.realTime() : 0; }, set: function () {} });
      t.cf = createCrossfx(t.env).start();
      var el = withPlayhead(t, t.page.media({ duration: 7200, rate: 1 }));
      el.realTime = function () {
        el.rounding = 0;
        var at = el.currentTime;
        el.rounding = rounding;
        return at;
      };
      el.rounding = rounding;
      el.play();
      t.clock.advance(1000);
      el._writes = [];
      t.clock.advance(600000);
      var what = rate + ', ' + rounding;
      assert.equal(el._writes.length, 0, what);
      assert.deepEqual([lastState(t).p, lastState(t).x, lastState(t).f], ['1', '0', undefined], what);
    });
  });
});

test('pace: rare timers of a hidden tab, a PC that slept and a clock that was set judge nothing', function () {
  var t = makeEnv();
  var step = 1;
  t.env.setTimer = function (fn, ms) {
    return t.clock.setTimer(fn, Math.ceil((t.clock.t + ms) / step) * step - t.clock.t);
  };
  t.cf = createCrossfx(t.env).start();
  var el = t.page.media({ duration: 20000, rate: 1.1 });
  withPlayhead(t, el);
  el.play();
  t.clock.advance(1000);
  assert.equal(el.playbackRate, 0.85);
  el._writes = [];
  // Whatever its position does between two rare looks, it is no measure of the speed.
  el.engine = { rate: 0.5, takes: function () { return false; } };
  step = 60000;
  t.clock.advance(30 * 60000);
  assert.equal(el._writes.length, 0, 'once a minute');
  assert.equal(lastState(t).p, '1');
  el.engine = null;
  step = 1000;
  t.clock.advance(30 * 60000);
  assert.equal(el._writes.length, 0, 'once a second');
  step = 1;
  for (var i = 0; i < 60; i++) {
    t.clock.advance(2000 + 370 * i % 3000);
    var ms = [3000, 8 * 3600000, -5000][i % 3];
    stoodStill(el, function () { t.clock.t += ms; });
  }
  assert.equal(el._writes.length, 0, 'asleep, or another time of day');
  assert.equal(t.cf.debug().paces.tries, 0);
});

test('pace: seeks, waits, pauses and leaps nobody told of judge nothing', function () {
  var f = paceTrack();
  f.el._writes = [];
  var random = new Lcg(11);
  for (var i = 0; i < 200; i++) {
    var kind = Math.floor(random.next() * 4);
    if (kind === 0) {
      f.el.currentTime = random.next() * 7000;
    } else if (kind === 1) {
      f.el.fire('waiting');
      stoodStill(f.el, function () { f.t.clock.advance(random.next() * 4000); });
      f.el.fire('playing');
    } else if (kind === 2) {
      f.el.pause();
      f.t.clock.advance(random.next() * 9000);
      f.el.play();
    } else {
      // The site skips some seconds and lets no event of it through; not twice in one measure.
      stoodStill(f.el, function () { f.t.clock.advance(10); }, 100 + 3000 * random.next());
      f.t.clock.advance(3600);
    }
    f.t.clock.advance(random.next() * 9000);
    if (f.el.currentTime > 6500) f.el.currentTime = 0;
  }
  assert.equal(f.el._writes.length, 0);
  assert.equal(f.t.cf.debug().paces.tries, 0);
  // Two such leaps in measures next to each other do not agree on a speed.
  f.el.currentTime = 0;
  f.t.clock.advance(5000);
  for (var n = 0; n < 6; n++) {
    stoodStill(f.el, function () { f.t.clock.advance(10); }, [300, 1200, 2700][n % 3]);
    f.t.clock.advance(2990);
  }
  assert.equal(f.el._writes.length, 0, 'leaps in a row');
  // An engine still filling its buffer or on its way to a place in the track, whatever it shows.
  [['readyState', 2, 4], ['seeking', true, false]].forEach(function (busy) {
    var g = paceTrack();
    derail(g, STUCK.deaf());
    g.el[busy[0]] = busy[1];
    if (busy[0] === 'seeking') {
      Object.defineProperty(g.el, 'currentTime', { get: function () { return g.t.clock.t / 1000 % 5000; } });
    }
    g.t.clock.advance(30000);
    assert.equal(g.el._writes.length, 0, busy[0]);
    g.el[busy[0]] = busy[2];
    g.t.clock.advance(9000);
    assert.equal(g.el._writes.length, 2, busy[0] + ' over: judged');
  });
});

// What YouTube does to its one element when a playlist moves on (Brave, 2026-12-24), with the
// events in the order they came. `props` for the new source.
function youtubeNext(f, duration) {
  var el = f.el;
  var step = function (ms) { f.t.clock.advance(ms); };
  el.pause();
  step(30);
  el.ended = true;
  el.fire('ended');
  step(30);
  el.srcObject = null;
  for (var i = 0; i < 3; i++) {
    el.playbackRate = 1;           // and load(), whose loadstart does not come: the next one ends it
    if (i === 0) el.fire('emptied');
    step(40);
  }
  el.duration = NaN;
  el.readyState = 0;
  el.ended = false;
  el.playbackRate = 1;
  el.paused = false;               // play()
  step(40);
  el.fire('emptied');
  el.fire('ratechange');
  el.fire('play');
  el.fire('waiting');
  step(20);
  el.fire('loadstart');
  step(10);
  el.duration = duration;
  el.fire('durationchange');
  step(250);
  el.readyState = 1;
  el.fire('loadedmetadata');
  step(30);
  el.readyState = 4;
  el.fire('playing');
}

test('pace: the next track of a YouTube playlist: written once more as it begins to play', function () {
  var f = paceTrack();
  f.el.readyState = 4;
  // An engine that starts each source at normal speed and takes a speed only while it plays.
  derail(f, { rate: 0.85, takes: function () { return f.el.readyState >= 3; } });
  for (var track = 0; track < 20; track++) {
    f.el._writes = [];
    var restart = f.t.clock.setTimer(function () { f.el.engine.rate = 1; }, 150);
    youtubeNext(f, 180 + track);
    f.t.clock.clearTimer(restart);
    assert.equal(heard(f.el), 0.85, 'track ' + track + ', at once');
    assert.equal(f.el.playbackRate, 0.85);
    assert.equal(f.el.preservesPitch, false);
    assert(f.el._writes.length <= 20, 'writes, the page\'s with them: ' + f.el._writes.length);
    assert.deepEqual([f.rec.givenUp, f.rec.stalled], [false, false]);
    f.el._writes = [];
    f.t.clock.advance(100000);
    assert.equal(f.el._writes.length, 0, 'and nothing after that');
    var q = report(f.t);
    assert.deepEqual([q.m, q.p, q.r, q.x, q.f], ['1', '1', '1', '0', undefined]);
  }
  // An advertisement under 10 s plays at its own speed, and the track after it at the mode's.
  youtubeNext(f, 6.1);
  assert.equal(f.el.playbackRate, 1);
  f.t.clock.advance(5000);
  assert.equal(f.el.playbackRate, 1);
  youtubeNext(f, 200);
  assert.equal(heard(f.el), 0.85);
  serveMode(f.t, 'original');
  f.t.clock.advance(1000);
  assert.deepEqual([f.el.playbackRate, f.el.defaultPlaybackRate, f.el.preservesPitch], [1, 1, true],
    'the page\'s own values are still the ones to put back');
});

test('pace: the write as a source begins comes once: not after a wait or a pause in it', function () {
  var f = paceTrack();
  f.el.fire('loadstart');
  f.el.fire('loadedmetadata');
  f.el._writes = [];
  f.el.fire('playing');
  assert.deepEqual(f.el._writes, [['preservesPitch', false], ['playbackRate', 0.85]]);
  for (var i = 0; i < 5; i++) {
    f.el.fire('waiting');
    f.t.clock.advance(300);
    f.el.fire('playing');
    f.t.clock.advance(3000);
    f.el.pause();
    f.t.clock.advance(300);
    f.el.play();
    f.t.clock.advance(3000);
  }
  assert.equal(f.el._writes.length, 2);
});

// An element in `root` that plays and whose events reach nobody.
function unheard(t, root, props) {
  var el = t.page.media({ attached: false, paused: false, duration: 600 });
  for (var name in props || {}) el[name] = props[name];
  root._media.push(el);
  return el;
}

test('search: a player no event told of is found within 10 s, in the document, a shadow tree and a frame', function () {
  var t = boot();
  var shadow = t.page.shadowRoot('open');
  var frame = t.page.frame('about:blank');
  var known = withPlayhead(t, playingMedia(t, { duration: 7200 }));
  t.page.visibility('visible');    // the trees are known from here on
  t.clock.advance(11000);
  var whole = function () { return t.doc.queries.filter(function (q) { return q === '*'; }).length; };
  var walks = whole();
  [t.doc, shadow, frame].forEach(function (root) {
    var el = unheard(t, root);
    var idle = unheard(t, root, { paused: true });
    t.clock.advance(5);
    assert.equal(el._writes.length, 0);
    t.clock.advance(11000);
    assert.equal(el.playbackRate, 0.85);
    assert(!t.cf.debug().record(idle), 'one that does not play waits for its events');
  });
  assert.equal(whole(), walks, 'without a walk through every node');
  var looks = t.doc.queries.length;
  t.clock.advance(600000);
  assert(t.doc.queries.length - looks <= 60, 'every 10 s at most');
  t.clock.t -= 3600000;            // the clock set back
  looks = t.doc.queries.length;
  t.clock.timers.forEach(function (timer) { timer.at -= 3600000; });
  t.clock.advance(21000);
  assert(t.doc.queries.length > looks, 'goes on by the new time');
  serveMode(t, 'original');
  t.clock.advance(1000);
  looks = t.doc.queries.length;
  t.clock.advance(60000);
  assert.equal(t.doc.queries.length, looks, 'and not at all in Normal');
  assert.equal(known.playbackRate, 1);
});

test('search: of a thousand shadow trees two hundred at a time, each in its turn', function () {
  var t = boot();
  var roots = [];
  for (var i = 0; i < 1000; i++) roots.push(t.page.shadowRoot('open'));
  withPlayhead(t, playingMedia(t, { duration: 7200 }));
  t.page.visibility('visible');
  roots.forEach(function (root) { root.queries = []; });
  var asked = function () {
    return roots.reduce(function (sum, root) { return sum + root.queries.length; }, 0);
  };
  var before = 0;
  for (var round = 0; round < 12; round++) {
    t.clock.advance(5000);
    assert(asked() - before <= 200, 'at a time');
    before = asked();
  }
  roots.forEach(function (root, n) { assert(root.queries.length >= 1, 'tree ' + n); });
});

test('standing: what says that it plays and stands still is in no count, until it goes on', function () {
  var f = paceTrack();
  var other = withPlayhead(f.t, playRouted(f.t, { duration: 7200 }));
  assert.deepEqual([report(f.t).p, lastState(f.t).r], ['2', '2']);
  derail(f, { rate: 0, takes: function () { return false; } });
  f.t.clock.advance(3000);
  assert.equal(lastState(f.t).p, '2', 'a short stop says nothing');
  f.t.clock.advance(4000);
  var q = lastState(f.t);
  assert.deepEqual([q.m, q.p, q.r, q.q, q.x, q.f], ['2', '1', '1', '0', '0', undefined]);
  assert.equal(f.el._writes.length, 0, 'and no cure is tried on it');
  f.el.engine = null;
  f.el.fire('playing');
  f.t.clock.advance(300);
  assert.equal(lastState(f.t).p, '2', 'at once with `playing`');
  // Without an event: with the next look.
  derail(f, { rate: 0, takes: function () { return false; } });
  f.t.clock.advance(30000);
  assert.equal(lastState(f.t).p, '1');
  assert.equal(f.el._writes.length, 0, 'standing is no wrong speed');
  f.el.engine = null;
  f.t.clock.advance(1600);
  assert.equal(lastState(f.t).p, '2');
  // A pause is no standing: the element counts again as soon as it plays on.
  f.el.pause();
  f.t.clock.advance(60000);
  assert.equal(lastState(f.t).p, '1');
  f.el.play();
  f.t.clock.advance(300);
  assert.equal(lastState(f.t).p, '2');
  assert.equal(other.playbackRate, 0.85);
  // Nor when no event of the pause and of the play comes here.
  f.el.paused = true;
  f.t.clock.advance(60000);
  f.el.paused = false;
  var asked = f.t.server.queries.length;
  f.t.clock.advance(2000);
  // Nor is a short stop in which the PC slept.
  stoodStill(f.el, function () {
    f.t.clock.advance(1100);
    f.t.clock.t += 60000;
    f.t.clock.advance(1100);
  });
  f.t.clock.advance(1000);
  f.t.server.queries.slice(asked).forEach(function (q, i) { assert.equal(q.query.p, '2', 'report ' + i); });
});
