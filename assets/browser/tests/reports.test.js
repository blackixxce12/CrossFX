// SPDX-License-Identifier: AGPL-3.0-or-later
// What the script reports (design §2.1.7): m, p, r, q, x, and the audible rule, re-reported at
// once on volumechange.

function reportAfter(t, ms) {
  t.clock.advance(ms === undefined ? 600 : ms);
  return lastQuery(t.server, '/v1/state');
}

test('reports: muted, volume 0 or no audio track is not audible (not in p), but keeps the rate', function () {
  var cases = [
    [{ muted: true }, 'muted'],
    [{ volume: 0 }, 'volume 0'],
    [{ mozHasAudio: false }, 'mozHasAudio false'],
    [{ audioTracks: { length: 0 } }, 'no audio track'],
  ];
  cases.forEach(function (c) {
    var t = boot();
    var el = playingMedia(t, c[0]);
    var q = reportAfter(t);
    assert.equal(q.p, '0', c[1]);
    assert.equal(q.m, '1');
    assert.equal(el.playbackRate, 0.85, c[1] + ' keeps the rate');
  });
  var t = boot();
  playingMedia(t, { mozHasAudio: true, audioTracks: { length: 1 }, webkitAudioDecodedByteCount: 1000 });
  assert.equal(reportAfter(t).p, '1');
});

test('reports: no decoded audio bytes counts as silent only after 2 s of playing', function () {
  var t = boot();
  playingMedia(t, { webkitAudioDecodedByteCount: 0 });
  assert.equal(reportAfter(t, 600).p, '1', 'too early to tell');
  assert.equal(reportAfter(t, 2000).p, '0');
});

test('reports: volumechange re-evaluates and re-reports at once', function () {
  var t = boot();
  var el = playingMedia(t);
  t.clock.advance(600);
  assert.equal(lastQuery(t.server, '/v1/state').p, '1');
  el.muted = true;
  var n = t.net.count('/v1/state');
  el.fire('volumechange');
  t.clock.advance(60);
  assert(t.net.count('/v1/state') > n);
  assert.equal(lastQuery(t.server, '/v1/state').p, '0');
});

test('reports: m counts registered elements; x the playing ones we do not control', function () {
  var t = boot();
  playingMedia(t);
  playingMedia(t, { srcObject: { getTracks: function () { return []; } } });
  playingMedia(t, { duration: Infinity });
  playingMedia(t, { duration: 90000 });
  t.page.media({ duration: 200 }).fire('loadstart');
  var paused = t.page.media({ duration: Infinity });
  paused.fire('loadstart');
  var q = reportAfter(t);
  assert.equal(q.m, '6');
  assert.equal(q.p, '1');
  assert.equal(q.x, '3', 'a MediaStream and two live ones, playing');
});

test('reports: x follows the current source in Normal too', function () {
  var t = boot();
  var stream = { getTracks: function () { return []; } };
  var el = playingMedia(t, { srcObject: stream, duration: 300 });
  assert.equal(reportAfter(t).x, '1', 'a MediaStream while Slowed');
  t.server.state.mode = 'original';
  t.server.state.rate = null;
  t.server.state.version++;
  t.server.state.mode_since = t.server.state.version;
  assert.equal(reportAfter(t).x, '1', 'still a stream in Normal');
  el.srcObject = null;
  el.fire('loadstart');
  assert.equal(reportAfter(t).x, '0', 'a file now: nothing left uncontrolled');
  assert.equal(el._writes.length, 0, 'Normal never writes');
});

test('reports: r and q come from the in-page reverb\'s records, and r + q never exceeds p', function () {
  var t = reverbBoot({ audio: { resumeWorks: false } });
  playBlob(t);                                  // routed: r
  var c = playBlob(t);                          // routed, then muted: not audible, not in p
  t.clock.advance(20);
  c.muted = true;
  c.fire('volumechange');
  t.audio.context().setState('suspended');      // the system suspends the context
  playBlob(t);                                  // waits for it: q
  var q = reportAfter(t, 400);
  assert.equal(q.p, '2');
  assert.equal(q.r, '1');
  assert.equal(q.q, '1');
  q = reportAfter(t, 1200);
  assert.equal(q.p, '2');
  assert.equal(q.r, '1');
  assert.equal(q.q, '0', 'the window ended: it counts for CrossFX');
});

test('reports: counts are clamped to 999', function () {
  var t = boot();
  for (var i = 0; i < 1005; i++) t.page.media({ duration: 100 }).fire('loadstart');
  assert.equal(reportAfter(t, 6000).m, '999');
});
