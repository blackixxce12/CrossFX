// SPDX-License-Identifier: AGPL-3.0-or-later
// Late answers (the owner's report of 2026-12-24): Slowed + Reverb on YouTube fell to the page's
// speed for some seconds and came back by itself, after ONE request that the browser held up. A
// port that is merely late or busy is asked again before the others, and has 10 s; a CrossFX that
// crashed is still found out, by a refusal at once and by silence after those 10 s.

// The two kinds of closed port: on Windows a connection to one is refused only after 2 s, longer
// than a request waits, so it is as silent as a late one; elsewhere it is refused at once.
var CLOSED_PORTS = [{ name: 'closed ports silent (Windows)', closed: 'hang', gone: 'hang' },
  { name: 'closed ports refuse (Linux)', closed: 'refuse', gone: 'down' }];
var LATE_LIMIT = 10000;

// A track in Slowed + Reverb, through the in-page reverb, in one of those worlds.
function lateTrack(world, options) {
  var t = reverbBoot(options);
  TEST_PORTS.slice(1).forEach(function (port) { t.net.ports[port] = world.closed; });
  var el = playRouted(t);
  t.clock.advance(1000);
  var f = { t: t, el: el, rec: t.cf.debug().record(el), drops: [] };
  assert(isSlowed(f), 'slowed, with the reverb');
  return f;
}
function isSlowed(f) {
  return f.el.playbackRate === 0.85 && f.rec.route.state === 'reverb';
}
function isPages(f) {
  return f.el.playbackRate === 1 && f.el.defaultPlaybackRate === 1 && f.rec.route.state === 'direct';
}
// Plays on for `ms`; false when the mode was not there for a moment: giving it up and taking it
// again both write to the element and move the route's gains.
function staysSlowed(f, ms) {
  var touched = function () { return f.el._writes.length + f.rec.route.direct.gain.calls.length; };
  var before = touched();
  f.t.clock.advance(ms);
  return isSlowed(f) && touched() === before;
}
// Plays on until the page has its own speed back: the milliseconds it took, or -1 after `limit`.
function untilPages(f, limit) {
  for (var at = 10; at <= limit; at += 10) {
    f.t.clock.advance(10);
    if (isPages(f)) return at;
  }
  return -1;
}
function toRequest(t) {
  var n = t.net.log.length;
  for (var i = 0; i < 70000 && t.net.log.length === n; i++) t.clock.advance(1);
  return n;
}
function portsFrom(t, from) {
  return t.net.urls().slice(from).map(function (u) { return parseUrl(u).port; });
}

test('late: no answer for 0.6, 2, 5 or 7 s: neither the speed nor the reverb moves', function () {
  CLOSED_PORTS.forEach(function (world) {
    [600, 2000, 5000, 7000].forEach(function (gap) {
      for (var phase = 0; phase < 500; phase += 90) {
        var f = lateTrack(world);
        f.t.clock.advance(phase);
        f.t.server.status = 'hang';
        assert(staysSlowed(f, gap), world.name + ', ' + gap + ' ms at ' + phase);
        f.t.server.status = 'up';
        assert(staysSlowed(f, 15000), world.name + ', after ' + gap + ' ms at ' + phase);
        assert.equal(f.t.cf.debug().lates, 0);
      }
    });
  });
});

test('late: one answer after 1.6 s is void, and the port is asked again at once', function () {
  CLOSED_PORTS.forEach(function (world) {
    var f = lateTrack(world);
    f.t.server.latency = 1600;
    var from = toRequest(f.t);
    f.t.server.latency = 1;
    f.t.clock.advance(1498);
    assert.equal(f.t.net.log.length - from, 1);
    f.t.clock.advance(5);
    assert.deepEqual(portsFrom(f.t, from), [27463, 27463], world.name);
    assert(isSlowed(f));
    // What the user picks in CrossFX meanwhile is in that second answer.
    var g = lateTrack(world);
    g.t.server.status = 'hang';
    toRequest(g.t);
    g.t.server.status = 'up';
    serveMode(g.t, 'original');
    g.t.clock.advance(1510);
    assert(isPages(g), 'Normal, 1.5 s later and not 6 s');
  });
});

test('late: CrossFX\'s port every other request, one of the others between, and all of them once it is given up', function () {
  var f = lateTrack(CLOSED_PORTS[0]);
  f.t.server.status = 'hang';
  var from = toRequest(f.t);
  f.t.clock.advance(LATE_LIMIT - 10);
  assert.deepEqual(portsFrom(f.t, from), [27463, 27463, 21463, 27463, 23463, 27463, 25463]);
  assert(isSlowed(f));
  f.t.clock.advance(20);
  assert(isPages(f));
  from = toRequest(f.t);             // 1 s after the request in flight has ended
  f.t.clock.advance(5000);
  assert.deepEqual(portsFrom(f.t, from), TEST_PORTS, 'the search of every round without CrossFX');
});

test('late: a CrossFX that crashed: the page\'s speed and no reverb, for good', function () {
  CLOSED_PORTS.forEach(function (world) {
    for (var phase = 0; phase < 500; phase += 90) {
      var f = lateTrack(world);
      f.t.clock.advance(phase);
      f.t.server.status = world.gone;
      var took = untilPages(f, 20000);
      if (world.gone === 'down') assert(took >= 1000 && took <= 1520, 'refused twice, 1 s apart: ' + took);
      else assert(took >= LATE_LIMIT && took <= LATE_LIMIT + 510, 'silent: 10 s from the first request: ' + took);
      f.el._writes = [];
      f.t.clock.advance(120000);
      assert(isPages(f), world.name);
      assert.equal(f.el._writes.length, 0);
      f.t.server.status = 'up';
      f.t.clock.advance(25000);
      assert(isSlowed(f), 'and back with CrossFX');
    }
  });
});

test('late: a normal quit says so and is heard within one poll, whatever closed ports do', function () {
  CLOSED_PORTS.forEach(function (world) {
    var f = lateTrack(world);
    serveMode(f.t, 'original');      // as `Server::stop` serves it for 1 s
    f.t.clock.advance(510);
    assert(isPages(f), world.name);
    f.t.clock.advance(490);
    f.t.server.status = world.gone;
    f.el._writes = [];
    f.t.clock.advance(60000);
    assert(isPages(f));
    assert.equal(f.el._writes.length, 0);
  });
});

test('late: a CrossFX that came back on another port is found before the mode is given up', function () {
  TEST_PORTS.slice(1).forEach(function (port, i) {
    CLOSED_PORTS.forEach(function (world) {
      var f = lateTrack(world);
      f.t.net.ports[27463] = world.closed;
      f.t.net.ports[port] = f.t.server;
      var from = toRequest(f.t);
      var took = 0;
      while (f.t.cf.debug().lastGoodPort !== port && took < 30000) {
        f.t.clock.advance(10);
        took += 10;
        assert(isSlowed(f), world.name + ', ' + port + ' at ' + took);
      }
      assert(took <= (world.closed === 'hang' ? 3010 + 3000 * i : 20), port + ' after ' + took);
      assert(portsFrom(f.t, from).indexOf(port) >= 0);
      assert(staysSlowed(f, 10000));
    });
  });
});

test('late: a new CrossFX on the same port: its state is taken, the page\'s speed or the mode without a gap', function () {
  CLOSED_PORTS.forEach(function (world) {
    ['original', 'slowed_reverb'].forEach(function (mode) {
      var f = lateTrack(world);
      f.t.server.status = 'hang';
      assert(staysSlowed(f, 4000));
      f.t.server.state.instance = 'ffee000011112222';
      f.t.server.state.version = 0;
      serveMode(f.t, mode);
      f.t.server.status = 'up';
      assert(staysSlowed(f, 1000) || mode === 'original');
      f.t.clock.advance(3500);
      assert.equal(f.t.cf.debug().applied.instance, 'ffee000011112222');
      assert(mode === 'original' ? isPages(f) : isSlowed(f), world.name + ', ' + mode);
    });
  });
});

test('late: CrossFX busy (503): its port again after 1 s, the mode kept for 10 s', function () {
  CLOSED_PORTS.forEach(function (world) {
    var f = lateTrack(world);
    f.t.server.status = 'busy';
    var from = toRequest(f.t);
    f.t.clock.advance(995);
    assert.deepEqual(portsFrom(f.t, from), [27463], 'it asks for a second: no other port meanwhile');
    f.el.fire('volumechange');       // nor does an event of the page make it a flood
    f.t.clock.advance(3);
    assert.equal(f.t.net.log.length - from, 1);
    f.t.server.status = 'up';
    assert(staysSlowed(f, 10000), world.name);
    f.t.server.status = 'busy';
    assert(staysSlowed(f, 8000), world.name + ': 8 s of it');
    f.t.server.status = 'up';
    assert(staysSlowed(f, 10000));
    f.t.server.status = 'busy';
    toRequest(f.t);
    var took = untilPages(f, 20000);
    assert(took >= LATE_LIMIT - 10 && took <= LATE_LIMIT + 10, 'and not for ever: ' + took);
  });
});

test('late: then refused: once is forgiven, twice is a CrossFX that is gone', function () {
  var f = lateTrack(CLOSED_PORTS[1]);
  f.t.server.status = 'hang';
  toRequest(f.t);
  assert(staysSlowed(f, 5900));      // the last valid answer is over 5 s old
  f.t.server.status = 'down';
  f.t.clock.advance(150);            // the request that hangs ends, the next one is refused
  assert(isSlowed(f));
  assert.equal(f.t.cf.debug().failStreak, 1);
  f.t.server.status = 'up';
  assert(staysSlowed(f, 5000));
  f.t.server.status = 'hang';
  toRequest(f.t);
  f.t.clock.advance(5900);
  f.t.server.status = 'down';
  f.t.clock.advance(150);
  assert(isSlowed(f));
  f.t.clock.advance(1000);
  assert(isPages(f));
});

test('late: paused: a lost poll changes nothing, a crash gives the speed back and the asking ends', function () {
  CLOSED_PORTS.forEach(function (world) {
    var f = lateTrack(world);
    f.el.pause();
    f.t.clock.advance(100);
    f.t.server.status = 'hang';
    toRequest(f.t);
    f.t.clock.advance(1000);
    f.t.server.status = 'up';
    f.el._writes = [];
    f.t.clock.advance(20000);
    f.el.play();
    f.t.clock.advance(2000);
    assert.equal(f.el._writes.length, 0, world.name);
    f.el.pause();
    f.t.clock.advance(100);
    f.t.server.status = 'hang';
    toRequest(f.t);
    f.t.clock.advance(LATE_LIMIT + 10);
    assert.equal(f.el.playbackRate, 1);
    f.t.clock.advance(6000);
    var sent = f.t.net.log.length;
    f.t.clock.advance(60000);
    assert.equal(f.t.net.log.length, sent, 'nothing plays: nothing more is asked');
  });
});

// The script's own timers, on every `step` ms only: a hidden tab (1 s), or one that is silent too
// and hidden for 5 minutes (1 min). The answers are no timers; that no manager ends a hung request
// by itself here is the worst case.
function throttledTrack(world, step) {
  var ports = {};
  TEST_PORTS.slice(1).forEach(function (port) { ports[port] = world.closed; });
  var t = makeEnv({ ports: ports });
  var hidden = false;
  t.env.setTimer = function (fn, ms) {
    var due = t.clock.t + Math.max(ms, 0);
    if (hidden) due = Math.ceil(due / step) * step;
    return t.clock.setTimer(fn, due - t.clock.t);
  };
  t.cf = createCrossfx(t.env).start();
  var el = playingMedia(t);
  t.clock.advance(1000);
  hidden = true;
  t.clock.advance(3 * step);
  assert.equal(el.playbackRate, 0.85);
  return { t: t, el: el };
}

test('late: a hidden tab, its timers once a second or once a minute: the same, and a crash still ends it', function () {
  CLOSED_PORTS.forEach(function (world) {
    [1000, 60000].forEach(function (step) {
      var f = throttledTrack(world, step);
      f.t.server.status = 'hang';
      toRequest(f.t);
      f.t.server.status = 'up';
      f.el._writes = [];
      f.t.clock.advance(10 * step);
      assert.equal(f.el._writes.length, 0, world.name + ', every ' + step + ' ms: one lost');
      assert.equal(f.t.cf.debug().failStreak + f.t.cf.debug().lates, 0);
      f.t.server.status = world.gone;
      toRequest(f.t);
      var took = 0;
      while (f.el.playbackRate !== 1 && took < 30 * 60000) {
        f.t.clock.advance(100);
        took += 100;
      }
      assert(took <= (step === 1000 ? 11100 : 2 * 60000 + 100), world.name + ', every ' + step + ' ms: crash, ' + took);
    });
  });
});

// The PC sleeps for `ms`. `counted`: the timers' clock runs on meanwhile (Windows), so that all of
// them are due at the wake-up; else it stood still (Linux, macOS).
function sleep(t, ms, counted) {
  t.clock.t += ms;
  if (!counted) t.clock.timers.forEach(function (timer) { timer.at += ms; });
}

test('late: the PC sleeps with a request on its way: the mode is there at the wake-up, a crash found out', function () {
  CLOSED_PORTS.forEach(function (world) {
    [true, false].forEach(function (counted) {
      [0, 700, 1600, 5000].forEach(function (after) {
        var f = lateTrack(world);
        f.t.server.status = 'hang';
        toRequest(f.t);
        f.t.clock.advance(after);
        sleep(f.t, 8 * 3600 * 1000, counted);
        // The browser itself takes some seconds to wake up.
        assert(staysSlowed(f, 4000), world.name + ', ' + counted + ', asleep after ' + after);
        f.t.server.status = 'up';
        assert(staysSlowed(f, 15000));
        // No request on its way: the first one after the wake-up is the first that can be missed.
        f.t.clock.advance(100);
        sleep(f.t, 8 * 3600 * 1000, counted);
        assert(staysSlowed(f, 5000));
        f.t.server.status = 'hang';
        toRequest(f.t);
        f.t.clock.advance(after);
        sleep(f.t, 8 * 3600 * 1000, counted);
        f.t.server.status = world.gone;
        var took = untilPages(f, 60000);
        assert(took > 0 && took <= 2 * LATE_LIMIT + 10, world.name + ', gone in the sleep: ' + took);
      });
    });
  });
});

test('late: the clock set back or forward does not make the 10 s endless', function () {
  [-3600000, -5000, 3600000].forEach(function (step) {
    // With a request on its way, and between an answer and the next request.
    [2000, 0].forEach(function (after) {
      var f = lateTrack(CLOSED_PORTS[0]);
      f.t.server.status = 'hang';
      if (after > 0) toRequest(f.t);
      f.t.clock.advance(after);
      sleep(f.t, step, false);
      var took = untilPages(f, 60000);
      assert(took > 0 && took <= 2 * LATE_LIMIT + 510, step + ' after ' + after + ': ' + took);
    });
  });
});

test('late: a manager that reports every time-out at once is not asked without a pause', function () {
  var t = makeEnv();
  var request = t.env.request;
  var broken = false;
  t.env.request = function (options) {
    if (!broken) return request(options);
    t.net.log.push(options);
    t.clock.setTimer(function () { options.ontimeout({}); }, 1);
    return {};
  };
  t.cf = createCrossfx(t.env).start();
  var el = playingMedia(t);
  t.clock.advance(20);
  broken = true;
  var from = toRequest(t);
  t.clock.advance(8000);
  assert(t.net.log.length - from <= 16, (t.net.log.length - from) + ' requests in 8 s');
  assert.equal(el.playbackRate, 0.85);
  t.clock.advance(2100);
  assert.equal(el.playbackRate, 1);
});

test('late: random gaps: up to 7 s never show, and 30 s after any gap the mode is there', function () {
  CLOSED_PORTS.forEach(function (world) {
    for (var seed = 1; seed <= 12; seed++) {
      var random = new Lcg(seed);
      var f = lateTrack(world);
      for (var i = 0; i < 12; i++) {
        f.t.clock.advance(random.next() * 3000);
        f.t.server.status = random.pick(['hang', 'hang', 'busy']);
        assert(staysSlowed(f, random.next() * 7000), world.name + ', seed ' + seed + ', gap ' + i);
        f.t.server.status = 'up';
        assert(staysSlowed(f, 4000), world.name + ', seed ' + seed + ', after gap ' + i);
      }
      for (var j = 0; j < 6; j++) {
        f.t.server.status = random.pick(['hang', 'busy', 'down', 'notfound', 'noproof']);
        f.t.clock.advance(random.next() * 60000);
        f.t.server.status = 'up';
        f.t.clock.advance(30000);
        assert(isSlowed(f), world.name + ', seed ' + seed + ', long gap ' + j);
      }
    }
  });
});
