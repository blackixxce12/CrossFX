// SPDX-License-Identifier: AGPL-3.0-or-later
// The end of the sound that feeds the reverb (o1, 1.1.2): in the page the room closes, over 0.4 s
// after a pause, the end or a mute and over 60 ms after a seek or a new source, and the next sound
// gets a new one; for CrossFX's reverb the report's counter `z` says it. The level is measured in
// real engines by e2e/calibration.e2e.js ('room').

function tailAudio(t) {
  return t.cf.debug().audio;
}
function tailBus(t) {
  return tailAudio(t).bus;
}
function tailPlaying(options) {
  var t = reverbBoot(options);
  var el = playRouted(t);
  t.clock.advance(1000);
  assert.equal(tailAudio(t).roomOpen, true);
  return { t: t, el: el, entry: tailBus(t).convolvers[0] };
}
// The seconds from now until the entry's gain is at 0.
function silentIn(t, entry) {
  var last = entry.out.gain.last();
  assert.equal(last[0], 'linear');
  assert.equal(last[1], 0);
  return last[2] - tailAudio(t).context.currentTime;
}
function nearly(a, b, what) {
  assert(Math.abs(a - b) < 1e-9, what + ': ' + a + ', not ' + b);
}
function seekTo(r) {
  r.el.seeking = true;
  r.el.fire('seeking');
}
function seekDone(r) {
  r.el.seeking = false;
  r.el.fire('seeked');
}

test('reverb tail: a pause, the end and a mute fade the room away over 0.4 s; playing on gets an empty one', function () {
  [
    [function (r) { r.el.pause(); r.t.clock.advance(1); }, 0.399, function (r) { r.el.play(); }],
    [function (r) { r.el.paused = true; r.el.ended = true; r.el.fire('pause'); r.el.fire('ended'); }, 0.4,
      function (r) { r.el.ended = false; r.el.play(); }],
    [function (r) { r.el.muted = true; r.el.fire('volumechange'); }, 0.4,
      function (r) { r.el.muted = false; r.el.fire('volumechange'); }],
  ].forEach(function (way, i) {
    var r = tailPlaying();
    way[0](r);
    nearly(silentIn(r.t, r.entry), way[1], 'way ' + i);
    assert.equal(tailAudio(r.t).roomOpen, false);
    r.t.clock.advance(1000);
    assert.equal(tailBus(r.t).convolvers.length, 0, 'and out of the graph');
    assert.equal(r.t.audio.liveConvolvers().length, 0);
    way[2](r);
    r.t.clock.advance(5);
    var fresh = tailBus(r.t).convolvers[0];
    assert(fresh !== undefined && fresh !== r.entry, 'a new room');
    assert.equal(fresh.out.gain.value, r.entry.gain, 'at the same level, at once');
    assert.equal(fresh.node.buffer, r.entry.node.buffer, 'the same impulse, not built again');
    assert.equal(tailAudio(r.t).builds, 1);
    // Its input stays shut while the pre-delay may hold the old sound.
    assert.equal(fresh.input.gain.value, 0);
    var calls = fresh.input.gain.calls;
    assert(calls[calls.length - 2][2] - calls[calls.length - 3][2] >= 0.025);
    assert.equal(fresh.input.gain.last()[1], 1);
  });
});

test('reverb tail: played on before the old tail is gone, it only cross-fades', function () {
  var r = tailPlaying();
  r.el.pause();
  r.t.clock.advance(100);
  r.el.play();
  r.t.clock.advance(1);
  assert(silentIn(r.t, r.entry) <= 0.06 + 1e-9);
  // From where the 0.4 s fade had got to.
  var calls = r.entry.out.gain.calls;
  var from = calls[calls.length - 2][1];
  assert(from < r.entry.gain * 0.85 && from > r.entry.gain * 0.7, from + ' of ' + r.entry.gain);
  assert.equal(tailBus(r.t).convolvers.length, 2);
  r.t.clock.advance(200);
  assert.equal(tailBus(r.t).convolvers.length, 1);
  assert.equal(tailAudio(r.t).roomOpen, true);
});

test('reverb tail: a seek and a new source cross-fade into an empty room', function () {
  var r = tailPlaying();
  seekTo(r);
  nearly(silentIn(r.t, r.entry), 0.06, 'the seek');
  assert.equal(tailAudio(r.t).roomOpen, false, 'nothing sounds while it seeks');
  r.t.clock.advance(30);
  seekDone(r);
  assert.equal(tailAudio(r.t).roomOpen, true);
  // A seek already over when its event comes.
  r.t.clock.advance(1000);
  var second = tailBus(r.t).convolvers[0];
  r.el.fire('seeking');
  nearly(silentIn(r.t, second), 0.06, 'the quick seek');
  assert.equal(tailAudio(r.t).roomOpen, true);
  r.t.clock.advance(1000);
  var third = tailBus(r.t).convolvers[0];
  assert(third !== second);
  // The next video in the same element: emptied without a pause event.
  r.el.paused = true;
  r.el.fire('emptied');
  nearly(silentIn(r.t, third), 0.06, 'the source');
  r.el.fire('loadstart');
  r.el.play();
  r.t.clock.advance(5);
  assert.equal(tailAudio(r.t).roomOpen, true);
  // Skipped right after a pause: the tail still fading goes quickly too.
  r.t.clock.advance(1000);
  var fourth = tailBus(r.t).convolvers[0];
  r.el.pause();
  r.t.clock.advance(50);
  r.el.fire('emptied');
  nearly(silentIn(r.t, fourth), 0.06, 'skipped');
});

test('reverb tail: a drag along the seek bar opens at most four rooms a second and never a third convolver', function () {
  var r = tailPlaying();
  var before = tailAudio(r.t).rooms;
  for (var i = 0; i < 40; i++) {
    seekTo(r);
    r.t.clock.advance(20);
    seekDone(r);
    r.t.clock.advance(30);
    assert(tailBus(r.t).convolvers.length <= 2);
  }
  var opened = tailAudio(r.t).rooms - before;
  assert(opened <= 9, opened + ' rooms in 2 s');
  r.t.clock.advance(1000);
  assert.equal(tailAudio(r.t).roomOpen, true, 'and the reverb is back once it ends');
  assert.equal(tailBus(r.t).convolvers.length, 1);
});

test('reverb tail: while the track plays nothing changes: a stall, a strength change, another mode', function () {
  var r = tailPlaying();
  withPlayhead(r.t, r.el);
  r.el.fire('waiting');
  r.el.fire('timeupdate');
  r.el.fire('playing');
  r.t.clock.advance(5000);
  assert.equal(r.entry.out.gain.calls.length, 0, 'not touched');
  assert.equal(tailBus(r.t).convolvers[0], r.entry);
  // Another mode, or CrossFX's own reverb: leaving the reverb state fades the tail within 0.4 s
  // instead of letting it ring out under the music.
  var before = tailAudio(r.t).context.currentTime;
  serve(r.t, { reverb: { crossfx_engaged: true } });
  r.t.clock.advance(600);
  assert.equal(r.t.cf.debug().record(r.el).route.state, 'direct');
  var stop = r.entry.out.gain.last();
  assert.equal(stop[0], 'linear');
  assert.equal(stop[1], 0);
  var fadeStart = r.entry.out.gain.calls[r.entry.out.gain.calls.length - 3][2];
  assert(fadeStart >= before, 'the fade starts at the answer');
  assert(Math.abs(stop[2] - fadeStart - 0.4) < 1e-9, 'the tail fades over 0.4 s: ' + (stop[2] - fadeStart));
  assert.equal(tailAudio(r.t).roomOpen, false, 'the room is closed on the direct path');
  assert.equal(tailBus(r.t).convolvers.length, 0);
  // The track pausing and playing on: still no room while the reverb is held off.
  r.el.pause();
  r.t.clock.advance(1);
  r.el.play();
  r.t.clock.advance(600);
  assert.equal(tailAudio(r.t).roomOpen, false);
  // Back in the reverb state: a fresh room takes the new values.
  serve(r.t, { reverb: { crossfx_engaged: false, rt60_s: 3.4 } });
  r.t.clock.advance(600);
  assert.equal(tailBus(r.t).convolvers.length, 1);
  assert.equal(tailBus(r.t).convolvers[0].rt60, 3.4);
  assert.equal(tailAudio(r.t).roomOpen, true);
});

test('reverb tail: with another element in the same room its tail goes by a warmed-up replacement', function () {
  var r = tailPlaying();
  var other = playRouted(r.t);
  r.t.clock.advance(1000);
  assert.equal(tailBus(r.t).convolvers.length, 1);
  r.el.pause();
  r.t.clock.advance(1);
  var bus = tailBus(r.t);
  assert.equal(bus.convolvers.length, 2);
  var warm = 2.7 / 6;
  var calls = r.entry.out.gain.calls;
  assert(Math.abs(calls[calls.length - 2][2] - calls[calls.length - 3][2] - warm) < 0.02, 'warmed up first');
  r.t.clock.advance(1000);
  assert.equal(tailBus(r.t).convolvers.length, 1);
  assert(tailBus(r.t).convolvers[0] !== r.entry);
  assert.equal(tailAudio(r.t).roomOpen, true);
  other.pause();
  r.t.clock.advance(1000);
  assert.equal(tailBus(r.t).convolvers.length, 0);
});

test('reverb tail: an element out of the document is heard too', function () {
  var r = tailPlaying();
  r.el.isConnected = false;
  r.el.paused = true;
  r.el.fire('pause');
  nearly(silentIn(r.t, r.entry), 0.4, 'the pause');
});

test('reverb tail: CrossFX is told of an end by the counter z, at once, and only of its own', function () {
  var t = reverbBoot();
  var el = playBlob(t, { currentSrc: 'https://media.example.net/track.mp3' });
  t.clock.advance(2000);
  assert.equal(t.cf.debug().record(el).route, null);
  assert.equal(lastState(t).z, '0');
  assert.equal(lastState(t).p, '1');
  el.seeking = true;
  el.fire('seeking');
  t.clock.advance(60);
  assert.equal(lastState(t).z, '1');
  assert.equal(lastState(t).p, '1', 'a seek: it plays on');
  el.seeking = false;
  el.fire('seeked');
  t.clock.advance(600);
  assert.equal(lastState(t).z, '1');
  el.pause();
  t.clock.advance(60);
  assert.equal(lastState(t).z, '2');
  assert.equal(lastState(t).p, '0');
  el.play();
  t.clock.advance(600);
  // Two of them: the room is the other's too.
  var other = playBlob(t, { currentSrc: 'https://media.example.net/two.mp3' });
  t.clock.advance(600);
  el.pause();
  t.clock.advance(600);
  assert.equal(lastState(t).z, '2');
  other.pause();
  t.clock.advance(600);
  assert.equal(lastState(t).z, '3');
  // An element reverbed in the page, or another mode: nothing to tell.
  var r = tailPlaying();
  r.el.pause();
  r.t.clock.advance(600);
  assert.equal(lastState(r.t).z, '0');
  serveMode(t, 'slowed');
  t.clock.advance(6000);
  el.play();
  t.clock.advance(600);
  el.pause();
  t.clock.advance(600);
  assert.equal(lastState(t).z, '3');
});
