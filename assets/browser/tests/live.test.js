// SPDX-License-Identifier: AGPL-3.0-or-later
// Eligibility and live detection (design §2.1.3, §2.1.3.1): MediaStream, short and unknown
// durations, each live rule (Infinity, over a day, YouTube's class, the Twitch paths, growth
// for 30 s near the end), the VODs that must not be read as live, the per-site rules re-read
// at each loadstart, and the stall guard (above normal speed only, and for a time, since 1.3.0).
// Live, given-up and stalled elements count as x.

function slowedOn(url, props) {
  var t = boot({ url: url });
  var el = t.page.media(props || {});
  el.play();
  t.clock.advance(30);
  return { t: t, el: el };
}

function stateX(t) {
  t.clock.advance(600);
  return lastQuery(t.server, '/v1/state').x;
}

// One second of a stream: the end moves by `grow`, playback by `play` (both in seconds), then
// the sweep runs.
function tick(t, el, grow, play, seekable) {
  if (seekable) el.seekable = timeRanges([[0, el._seekEnd += grow]]);
  else el.duration += grow;
  el.currentTime += play;
  t.clock.advance(1000);
}

test('eligibility: MediaStream, under 10 s and unknown durations are not taken', function () {
  var t = boot();
  var stream = playingMedia(t, { srcObject: { getTracks: function () { return []; } } });
  var short = playingMedia(t, { duration: 9.99 });
  var unknown = playingMedia(t, { duration: NaN });
  var ten = playingMedia(t, { duration: 10 });
  t.clock.advance(20);
  assert.equal(stream._writes.length, 0);
  assert.equal(short._writes.length, 0);
  assert.equal(unknown._writes.length, 0);
  assert.equal(ten.playbackRate, 0.85, 'exactly 10 s is eligible');
  assert.equal(stateX(t), '1', 'the MediaStream is uncontrolled; short and unknown are not');
});

test('eligibility: a throwing srcObject counts as a stream', function () {
  var t = boot();
  var el = t.page.media({ duration: 300 });
  Object.defineProperty(el, 'srcObject', { get: function () { throw new Error('page'); } });
  el.play();
  t.clock.advance(20);
  assert.equal(el._writes.length, 0);
});

test('live: Infinity and more than a day are live; exactly a day is not', function () {
  var t = boot();
  var inf = playingMedia(t, { duration: Infinity });
  var long = playingMedia(t, { duration: 86400.5 });
  var day = playingMedia(t, { duration: 86400 });
  t.clock.advance(20);
  assert.equal(inf._writes.length, 0);
  assert.equal(long._writes.length, 0);
  assert.equal(day.playbackRate, 0.85);
  assert.equal(stateX(t), '2');
});

test('live: a duration that turns Infinity restores the element at durationchange', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 300, rate: 1.1 });
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85);
  el.duration = Infinity;
  el.fire('durationchange');
  assert.equal(el.playbackRate, 1.1, 'the page\'s own value back');
  assert.equal(stateX(t), '1');
});

test('live: YouTube\'s live class on the player container, on youtube.com and youtube-nocookie.com', function () {
  ['https://www.youtube.com/watch?v=abc', 'https://youtube.com/live/abc', 'https://m.youtube.com/watch',
    'https://www.youtube-nocookie.com/embed/abc'].forEach(function (url) {
    var c = slowedOn(url, { duration: 7200, ancestorClasses: ['html5-video-player', 'ytp-live'] });
    assert.equal(c.el._writes.length, 0, url);
    assert.equal(stateX(c.t), '1', url + ': x');
    var vod = slowedOn(url, { duration: 7200, ancestorClasses: ['html5-video-player'] });
    assert.equal(vod.el.playbackRate, 0.85, url + ': a VOD');
  });
  var elsewhere = slowedOn('https://example.com/', { duration: 7200, ancestorClasses: ['ytp-live'] });
  assert.equal(elsewhere.el.playbackRate, 0.85, 'the class means nothing elsewhere');
});

test('live: the YouTube class added later is read at the next durationchange', function () {
  var c = slowedOn('https://www.youtube.com/watch?v=abc', { duration: 7200, ancestorClasses: [] });
  assert.equal(c.el.playbackRate, 0.85);
  c.el._ancestorClasses = ['ytp-live'];
  c.el.fire('durationchange');
  assert.equal(c.el.playbackRate, 1);
  assert.equal(stateX(c.t), '1');
});

test('live: the Twitch paths and the embedded player\'s query', function () {
  [['https://www.twitch.tv/somechannel', true], ['https://twitch.tv/', true], ['https://m.twitch.tv/somechannel', true],
    ['https://www.twitch.tv/videos/123456', false], ['https://www.twitch.tv/somechannel/clip/FunnyClip', false],
    ['https://clips.twitch.tv/FunnyClip', false], ['https://player.twitch.tv/?channel=somechannel&parent=a.example', true],
    ['https://player.twitch.tv/?video=v123&parent=a.example', false],
    ['https://player.twitch.tv/?channel=somechannel&video=v123', false],
    ['https://player.twitch.tv/?clip=FunnyClip', false], ['https://player.twitch.tv/?xchannel=a', false],
    ['https://nottwitch.tv/somechannel', false]].forEach(function (c) {
    var r = slowedOn(c[0], { duration: 3600 });
    if (c[1]) {
      assert.equal(r.el._writes.length, 0, c[0] + ' is live');
      assert.equal(stateX(r.t), '1', c[0] + ': x');
    } else {
      assert.equal(r.el.playbackRate, 0.85, c[0] + ' is not live');
    }
  });
});

test('live: a twitch.tv single-page move from a VOD to a channel and back, read at each loadstart', function () {
  var c = slowedOn('https://www.twitch.tv/videos/123456', { duration: 3600, rate: 1 });
  assert.equal(c.el.playbackRate, 0.85, 'the VOD plays slowed');
  c.t.win.location = parseLocation('https://www.twitch.tv/somechannel');
  c.el.fire('loadstart');
  assert.equal(c.el.playbackRate, 1, 'the channel: restored at its loadstart');
  assert.equal(stateX(c.t), '1');
  c.t.win.location = parseLocation('https://www.twitch.tv/videos/654321');
  c.el.fire('loadstart');
  c.el.fire('loadedmetadata');
  assert.equal(c.el.playbackRate, 0.85, 'back on a VOD: slowed again');
  assert.equal(stateX(c.t), '0');
});

test('live: growth for 30 s at the live edge makes it live; restored and counted as x', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 40, currentTime: 32, rate: 1 });
  t.clock.advance(20);
  assert.equal(el.playbackRate, 0.85, 'slowed at first: no rule has fired yet');
  for (var i = 0; i < 29; i++) tick(t, el, 1, 0.85);
  assert.equal(el.playbackRate, 0.85, 'not before 30 s');
  for (var j = 0; j < 3; j++) tick(t, el, 1, 0.85);
  assert.equal(el.playbackRate, 1, 'live after about 30 s of growth');
  assert.equal(t.cf.debug().record(el).grownLive, true);
  assert.equal(stateX(t), '1');
  for (var k = 0; k < 10; k++) tick(t, el, 1, 1);
  assert.equal(el.playbackRate, 1, 'stays live for this source');
  el.fire('loadstart');
  el.duration = 600;
  el.fire('loadedmetadata');
  assert.equal(el.playbackRate, 0.85, 'a new source starts over');
});

test('live: the seekable end growing at the live edge counts too', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 7200, currentTime: 100 });
  el._seekEnd = 110;
  el.seekable = timeRanges([[0, 110]]);
  t.clock.advance(20);
  for (var i = 0; i < 33; i++) tick(t, el, 1, 0.85, true);
  assert.equal(t.cf.debug().record(el).grownLive, true);
  assert.equal(el.playbackRate, 1);
});

test('live: not live: a VOD near its end with a constant duration', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 300, currentTime: 260 });
  t.clock.advance(20);
  for (var i = 0; i < 45; i++) tick(t, el, 0, 0.85);
  assert.equal(t.cf.debug().record(el).grownLive, false);
  assert.equal(el.playbackRate, 0.85);
});

test('live: not live: an MSE VOD whose duration grows from NaN with each append', function () {
  var t = boot();
  var el = playingMedia(t, { duration: NaN, currentTime: 0 });
  t.clock.advance(20);
  assert.equal(el._writes.length, 0, 'NaN: waiting');
  el.duration = 6;
  el.fire('durationchange');
  assert.equal(el._writes.length, 0, 'a first finite value under 10 s: not yet');
  el.duration = 12;
  el.fire('durationchange');
  assert.equal(el.playbackRate, 0.85, 'eligible once it reaches 10 s');
  for (var i = 0; i < 90; i++) {
    tick(t, el, 5, 0.85);       // the buffer runs ahead of playback while it grows
    el.fire('durationchange');
  }
  assert.equal(t.cf.debug().record(el).grownLive, false);
  assert.equal(el.playbackRate, 0.85);
});

test('live: not live: a Firefox-style VOD whose seekable end grows with buffered, playback far behind', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 1800, currentTime: 0 });
  el._seekEnd = 20;
  el.seekable = timeRanges([[0, 20]]);
  t.clock.advance(20);
  for (var i = 0; i < 90; i++) tick(t, el, 2, 0.85, true);
  assert.equal(t.cf.debug().record(el).grownLive, false);
  assert.equal(el.playbackRate, 0.85);
});

test('live: not live: a single burst of appends', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 200, currentTime: 190 });
  t.clock.advance(20);
  tick(t, el, 20, 0.85);
  for (var i = 0; i < 40; i++) tick(t, el, 0, 0.85);
  assert.equal(t.cf.debug().record(el).grownLive, false);
  assert.equal(el.playbackRate, 0.85);
});

test('live: growth while paused does not count', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 40, currentTime: 32 });
  t.clock.advance(20);
  el.pause();
  t.clock.advance(5);
  for (var i = 0; i < 40; i++) tick(t, el, 1, 0);
  assert.equal(t.cf.debug().record(el).grownLive, false);
});

test('live: the growth rules run only while a rate is in force (no sweep in Normal)', function () {
  var t = boot();
  t.server.state.mode = 'original';
  t.server.state.rate = null;
  var el = playingMedia(t, { duration: 40, currentTime: 32 });
  t.clock.advance(20);
  assert.equal(t.cf.debug().sweeping, false);
  for (var i = 0; i < 40; i++) tick(t, el, 1, 1);
  assert.equal(t.cf.debug().record(el).grownLive, false);
  assert.equal(el._writes.length, 0);
});

// A mode at `rate`; the stall guard is for the speeds above 1x.
function atRate(rate, props) {
  var t = boot({ server: new FakeServer({ mode: 'speed', rate: rate }) });
  props = props || {};
  if (props.duration === undefined) props.duration = 7200;
  var el = withPlayhead(t, playingMedia(t, props));
  t.clock.advance(20);
  assert.equal(el.playbackRate, rate);
  return { t: t, el: el, rec: t.cf.debug().record(el) };
}
// One buffer stop: `waiting`, then `playing` after 300 ms, then 2 s of playing.
function stop(f, times) {
  for (var i = 0; i < (times || 1); i++) {
    f.el.fire('waiting');
    f.t.clock.advance(300);
    f.el.fire('playing');
    f.t.clock.advance(2000);
  }
}
// Plays on until the element's speed changes: the seconds it took, rounded; -1 after `limit` s.
function secondsToChange(f, limit) {
  var from = f.t.clock.t;
  var rate = f.el.playbackRate;
  while (f.t.clock.t - from < limit * 1000) {
    f.t.clock.advance(50);
    if (f.el.playbackRate !== rate) return Math.round((f.t.clock.t - from) / 1000);
  }
  return -1;
}

test('stall guard: at 1x and below no wait counts: Slowed + Reverb stays through a bad network', function () {
  [0.85, 1].forEach(function (rate) {
    var t = reverbBoot({ state: { rate: rate } });
    var el = playRouted(t, { rate: 1.1, duration: 600 });
    t.clock.advance(1000);
    var f = { t: t, el: el };
    el._writes = [];
    stop(f, 20);
    assert.equal(el._writes.length, 0, 'at ' + rate);
    assert.equal(t.cf.debug().record(el).stalled, false);
    assert.equal(t.cf.debug().record(el).route.state, 'reverb');
    assert.equal(stateX(t), '0');
  });
});

test('stall guard: above 1x given back, and tried again after 30 s of smooth playing, then 60, 120 ... 480 s', function () {
  var f = atRate(1.5);
  [30, 60, 120, 240, 480, 480].forEach(function (rest) {
    stop(f, 3);
    assert.equal(f.el.playbackRate, 1, 'given back');
    assert.equal(stateX(f.t), '1');
    var took = secondsToChange(f, 1000);
    // 2 s of it went by in stop(), 0.6 s in stateX().
    assert(took >= rest - 4 && took <= rest, rest + ' s of smooth playing: ' + took);
    assert.equal(f.el.playbackRate, 1.5, 'and taken again by itself');
    assert.equal(stateX(f.t), '0');
    f.t.clock.advance(60000);
    assert.equal(f.el.playbackRate, 1.5, 'to stay');
  });
  // A new source knows nothing of it.
  stop(f, 3);
  f.el.fire('loadstart');
  f.el.fire('loadedmetadata');
  assert.equal(f.el.playbackRate, 1.5);
  stop(f, 3);
  assert.equal(f.el.playbackRate, 1);
  assert(secondsToChange(f, 40) >= 26, '30 s again');
});

test('stall guard: only smooth playing counts: a wait, a pause or an empty buffer begins the 30 s anew', function () {
  var f = atRate(1.5);
  stop(f, 3);
  f.t.clock.advance(20000);
  f.el.fire('waiting');
  f.t.clock.advance(5000);
  f.el.fire('playing');
  f.t.clock.advance(29000);
  assert.equal(f.el.playbackRate, 1, 'after a wait');
  f.el.fire('waiting');            // and no `playing` yet
  f.t.clock.advance(20000);
  assert.equal(f.el.playbackRate, 1, 'in one');
  f.el.pause();
  f.t.clock.advance(300000);
  assert.equal(f.el.playbackRate, 1, 'a pause is no playing');
  f.el.play();
  f.t.clock.advance(29000);
  assert.equal(f.el.playbackRate, 1);
  f.el.readyState = 2;
  f.t.clock.advance(60000);
  assert.equal(f.el.playbackRate, 1, 'nothing in the buffer');
  f.el.readyState = 4;
  assert(secondsToChange(f, 40) >= 29);
  assert.equal(f.el.playbackRate, 1.5);
});

test('stall guard: a seek gives the speed a new chance at once; a jump of the A-B repeat does not', function () {
  var f = atRate(1.5);
  stop(f, 3);
  f.t.clock.advance(5000);
  assert.equal(f.el.playbackRate, 1);
  f.el.currentTime += 5;
  f.el.fire('seeking');
  assert.equal(f.el.playbackRate, 1.5, 'without a new source');
  f.el.fire('waiting');
  f.el.fire('seeked');
  f.el.fire('playing');
  assert.equal(stateX(f.t), '0');
  f.t.clock.advance(2000);
  stop(f, 2);
  assert.equal(f.el.playbackRate, 1.5, 'three new waits are needed');
  stop(f, 1);
  assert.equal(f.el.playbackRate, 1);
  assert(secondsToChange(f, 70) >= 56, 'and the second rest is the longer one');
  var t = boot({ server: new FakeServer({ mode: 'speed', rate: 1.5,
    page: { badge: false, hold_rate: 2, keep_pitch: true, keys: [{ a: 'loop', c: 'KeyB', s: false }] } }) });
  var el = playingMedia(t, { duration: 600 });
  withPlayhead(t, el);
  t.clock.advance(1000);
  t.cf.debug().tools.loopNext();
  t.clock.advance(6000);
  t.cf.debug().tools.loopNext();
  t.clock.advance(1100);             // at B it went back to A at once
  for (var i = 0; i < 3; i++) el.fire('waiting');
  assert.equal(el.playbackRate, 1);
  var jumps = el.seeks.length;
  t.clock.advance(20000);
  assert(el.seeks.length > jumps, 'it went back to A');
  assert.equal(el.playbackRate, 1, 'by itself: no new chance');
});

test('stall guard: a player that hops over the gaps in its buffer gets no new chance by that', function () {
  [0.1, 0.5].forEach(function (gap) {
    var t = boot({ server: new FakeServer({ mode: 'speed', rate: 1.25 }) });
    var el = withPlayhead(t, playingMedia(t, { duration: 7200 }));
    t.clock.advance(1000);
    var changes = 0;
    var last = el.playbackRate;
    assert.equal(last, 1.25);
    for (var s = 0; s < 600; s++) {
      if (s % 9 === 8) {
        el.fire('waiting');
        el.currentTime += gap;
        t.clock.advance(100);
        el.fire('playing');
        t.clock.advance(900);
      } else {
        t.clock.advance(1000);
      }
      if (el.playbackRate !== last) changes++;
      last = el.playbackRate;
    }
    assert.equal(el.playbackRate, 1, gap + ' s');
    assert.equal(changes, 1, gap + ' s: given back once');
    el.currentTime += 30;
    t.clock.advance(100);
    assert.equal(el.playbackRate, 1.25, 'a seek of the user is another part of the video');
  });
});

test('stall guard: a lower speed is taken at once, the same or a higher one waits', function () {
  var f = atRate(1.5);
  stop(f, 3);
  serve(f.t, { mode: 'speed', rate: 1.6 });
  f.t.clock.advance(600);
  assert.equal(f.el.playbackRate, 1, 'higher');
  serve(f.t, { mode: 'speed', rate: 1.25 });
  f.t.clock.advance(600);
  assert.equal(f.el.playbackRate, 1.25);
  assert.equal(stateX(f.t), '0');
  serve(f.t, { mode: 'slowed', rate: 0.85 });
  f.t.clock.advance(600);
  assert.equal(f.el.playbackRate, 0.85);
  serve(f.t, { mode: 'speed', rate: 1.5 });
  f.t.clock.advance(600);
  assert.equal(f.el.playbackRate, 1, 'back at the speed that stalled');
  // The time in Normal counts as well.
  serve(f.t, { mode: 'original', rate: null });
  f.t.clock.advance(31000);
  serve(f.t, { mode: 'speed', rate: 1.5 });
  f.t.clock.advance(600);
  assert.equal(f.el.playbackRate, 1.5);
});

test('stall guard: three waits in 30 s while ours give the element back, whatever the mode', function () {
  var t = boot({ server: new FakeServer({ mode: 'speed', rate: 1.25 }) });
  var el = withPlayhead(t, playingMedia(t, { duration: 600, rate: 1 }));
  t.clock.advance(20);
  el.fire('waiting');
  t.clock.advance(10000);
  el.fire('waiting');
  t.clock.advance(10000);
  assert.equal(el.playbackRate, 1.25, 'two waits are not enough');
  el.fire('waiting');
  assert.equal(el.playbackRate, 1, 'the third within 30 s gives up');
  assert.equal(t.cf.debug().record(el).stalled, true);
  assert.equal(stateX(t), '1');
  t.server.state.rate = 1.3;
  t.server.state.version++;
  t.server.state.mode_since = t.server.state.version;
  t.clock.advance(600);
  assert.equal(el.playbackRate, 1, 'a mode change does not re-arm a stalled source');
  el.fire('loadstart');
  el.fire('loadedmetadata');
  assert.equal(el.playbackRate, 1.3, 'a new source does');
});

test('stall guard: waits spread over more than 30 s, or within 1 s after a seek, do not count', function () {
  var t = boot({ server: new FakeServer({ mode: 'speed', rate: 1.25 }) });
  var el = playingMedia(t, { duration: 600 });
  t.clock.advance(20);
  for (var i = 0; i < 6; i++) {
    el.fire('waiting');
    t.clock.advance(15100);
  }
  assert.equal(t.cf.debug().record(el).stalled, false, 'spread out');
  for (var j = 0; j < 6; j++) {
    el.fire('seeking');
    t.clock.advance(900);
    el.fire('waiting');
    t.clock.advance(100);
  }
  assert.equal(t.cf.debug().record(el).stalled, false, 'after seeks');
  t.clock.advance(31000);   // the spread-out waits leave the window
  el.fire('seeking');
  t.clock.advance(1100);
  el.fire('waiting');
  el.fire('waiting');
  assert.equal(t.cf.debug().record(el).stalled, false, 'two more');
  el.fire('waiting');
  assert.equal(t.cf.debug().record(el).stalled, true, 'once the seek is over a second ago they count');
});

test('stall guard: waits while the rate is not ours do not count', function () {
  var t = boot();
  t.server.state.mode = 'original';
  t.server.state.rate = null;
  var el = playingMedia(t, { duration: 600 });
  t.clock.advance(20);
  for (var i = 0; i < 5; i++) el.fire('waiting');
  assert.equal(t.cf.debug().record(el).stalled, false);
});

test('eligibility: a new source with an unknown duration keeps ours until its metadata', function () {
  var t = boot();
  var el = playingMedia(t, { duration: 300, rate: 1, defaultRate: 1 });
  t.clock.advance(20);
  el._writes = [];
  el.duration = NaN;
  el.fire('loadstart');
  assert.equal(el._writes.length, 0, 'no restore while waiting for metadata');
  assert.equal(el.defaultPlaybackRate, 0.85, 'the default rate carries over the source change');
  el.duration = 4;
  el.fire('durationchange');
  assert.equal(el.playbackRate, 1, 'a short new source is put back');
  el.duration = 240;
  el.fire('durationchange');
  assert.equal(el.playbackRate, 0.85, 'and taken again when it grows past 10 s');
});
