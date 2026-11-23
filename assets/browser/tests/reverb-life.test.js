// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb over a long page life (design §4.6): the context suspended while no routed
// element plays and resumed at its play (sa8), routed elements that left the document taken out
// of the graph and put back (sc5), a routed element kept audible while the frame is quiet or
// inert (sc9, sb5), and later sources of a routed element that the lasting conditions refuse
// (sa5, sb2).

function lifeRec(t, el) {
  return t.cf.debug().record(el);
}
function lifeAudio(t) {
  return t.cf.debug().audio;
}
function connectedOut(route) {
  return route.source.outputs.length;
}

test('reverb life: the context is suspended once no routed element played for 8 s, and resumed at its play (sa8)', function () {
  var t = reverbBoot();
  var el = playRouted(t);
  t.clock.advance(600);
  assert.equal(lifeAudio(t).state, 'running');
  t.clock.advance(30000);
  assert.equal(t.audio.suspends, 0, 'never while it plays');
  el.pause();
  t.clock.advance(7000);
  assert.equal(t.audio.suspends, 0, 'the wet tail rings out first');
  t.clock.advance(1500);
  assert.equal(t.audio.suspends, 1, 'suspended after 8 s');
  assert.equal(lifeAudio(t).state, 'suspended');
  assert.equal(lifeAudio(t).selfSuspended, true);
  t.clock.advance(20000);
  assert.equal(t.audio.resumes, 0, 'its own suspension is not undone by statechange or polls');
  t.page.gesture('pointerdown', [t.doc]);
  assert.equal(t.audio.resumes, 0, 'nor by a gesture while nothing routed plays');
  el.play();
  t.clock.advance(1);
  assert.equal(t.audio.resumes, 1, 'resumed at the routed element\'s play');
  t.clock.advance(5);
  assert.equal(lifeAudio(t).state, 'running');
  assert.equal(lifeAudio(t).selfSuspended, false);
  assert.equal(t.audio.sourceCalls, 1, 'the same routing');
  // A frame that never routed anything is never suspended (it has no context).
  var u = reverbBoot({ state: { mode: 'slowed', reverb: undefined } });
  delete u.server.state.reverb;
  var plain = playBlob(u);
  plain.pause();
  u.clock.advance(20000);
  assert.equal(u.audio.created, 0);
});

test('reverb life: a waiting element keeps the context running; Normal lets it be suspended', function () {
  var t = reverbBoot();
  var routed = playRouted(t);
  routed.pause();
  // Another element starts while the first is paused: it settles, is routed, plays on.
  var next = playBlob(t);
  t.clock.advance(20000);
  assert.equal(t.audio.suspends, 0, 'something routed plays');
  assert(lifeRec(t, next).route !== null);
  next.pause();
  serveMode(t, 'original');
  t.clock.advance(9000);
  assert.equal(t.audio.suspends, 1, 'nothing plays: suspended in Normal too');
  next.play();
  t.clock.advance(10);
  assert.equal(lifeAudio(t).state, 'running', 'Normal still plays through the context: resumed');
});

test('reverb life: a paused routed element that left the document goes out of the graph and comes back (sc5)', function () {
  var t = reverbBoot();
  var kept = playRouted(t);
  var gone = playRouted(t);
  t.clock.advance(600);
  var keptRoute = lifeRec(t, kept).route;
  var goneRoute = lifeRec(t, gone).route;
  assert.equal(connectedOut(goneRoute), 3);
  assert.equal(lifeAudio(t).attached, 2);
  // The page removes one track's element (it pauses as it leaves) and pauses the other.
  gone.isConnected = false;
  gone.pause();
  kept.pause();
  t.clock.advance(10);
  assert.equal(connectedOut(goneRoute), 3, 'not at once: a page may move it, or play it again soon');
  t.clock.advance(36000);       // the polls go on every 5 s while elements are registered
  assert.equal(connectedOut(goneRoute), 0, 'its source is out of the graph after 30 s');
  assert.equal(goneRoute.direct.outputs.length + goneRoute.dry.outputs.length + goneRoute.send.outputs.length, 0,
    'and its gains');
  assert.equal(connectedOut(keptRoute), 3, 'a paused element still in the document stays');
  assert.equal(lifeAudio(t).attached, 1);
  var bus = lifeAudio(t).bus;
  assert.equal(bus.wetIn.inputs.length, 1, 'one send left in the bus');
  assert.equal(lifeAudio(t).watching, true, 'a route is out: the 1 s watch runs');
  // A detached Audio() element the page plays again on a host without hooks: its play event,
  // out of the document, reaches no listener (fix R2). Back within the watch's 1 s, not at the
  // next poll, and the context resumed then.
  gone.play();
  t.clock.advance(1);
  assert.equal(connectedOut(goneRoute), 0, 'the script did not hear the play');
  t.clock.advance(1000);
  assert.equal(connectedOut(goneRoute), 3, 'reconnected by the watch within 1 s');
  assert.equal(goneRoute.direct.outputs[0], t.audio.context().destination);
  assert.equal(lifeAudio(t).attached, 2);
  assert.equal(lifeAudio(t).watching, false, 'nothing out of the graph: no watch');
  assert.equal(t.audio.sourceCalls, 2, 'never a second source');
  // Out again, the context suspended, played again: the watch brings it back and resumes.
  gone.pause();
  t.clock.advance(40000);
  assert.equal(connectedOut(goneRoute), 0);
  assert.equal(lifeAudio(t).state, 'suspended', 'nothing routed played for 8 s');
  gone.paused = false;          // played with no event the script hears
  t.clock.advance(1005);
  assert.equal(connectedOut(goneRoute), 3, 'reattached by the watch');
  t.clock.advance(5);
  assert.equal(lifeAudio(t).state, 'running', 'and the context resumed');
});

test('reverb life: with CrossFX gone and nothing else playing, a detached element played out of the document comes back within 1 s, with no request (R2)', function () {
  var t = reverbBoot();
  var el = playRouted(t);
  t.clock.advance(600);
  var r = lifeRec(t, el).route;
  // The page drops the element; CrossFX goes away.
  el.isConnected = false;
  el.pause();
  t.server.status = 'down';
  t.clock.advance(20000);
  assert.equal(t.cf.debug().restored, true, 'the fail-safe put the page back');
  // Unrelated gestures re-evaluate: the first sees it out of the document, one 30 s later
  // takes the route out of the graph.
  t.page.gesture('pointerdown', [t.doc]);
  t.clock.advance(31000);
  assert.equal(connectedOut(r), 3, 'still in: no pass since the first gesture');
  t.page.gesture('pointerdown', [t.doc]);
  t.clock.advance(5);
  assert.equal(connectedOut(r), 0, 'out of the graph');
  assert.equal(lifeAudio(t).watching, true);
  // No poll runs any more (nothing plays, CrossFX is absent); the watch makes no request.
  var requests = t.net.log.length;
  t.clock.advance(30000);
  assert.equal(t.net.log.length, requests, 'the watch is local: no request in 30 s');
  // The page plays it again while it is out of the document: no event reaches the script.
  el.play();
  t.clock.advance(1);
  assert.equal(connectedOut(r), 0);
  t.clock.advance(1000);
  assert.equal(connectedOut(r), 3, 'back in the graph within 1 s: it plays, as in Normal');
  assert.equal(r.state, 'direct', 'the direct path: CrossFX is absent');
  t.clock.advance(5);
  assert.equal(lifeAudio(t).state, 'running', 'its context resumed');
});

test('reverb life: on a hook host the play() hook reattaches a routed element played out of the document (sc5)', function () {
  var t = reverbBoot({ url: 'https://soundcloud.com/a/b' });
  assert.equal(t.cf.debug().hooks, 4);
  var el = blobMedia(t, { attached: false });
  el.play();                    // the hook registers it: it is never in the document
  t.clock.advance(5);
  el.fire('playing');
  settle(t);
  var route = lifeRec(t, el).route;
  assert(route !== null, 'routed');
  el.isConnected = false;
  el.pause();
  t.clock.advance(45000);
  assert.equal(route.source.outputs.length, 0, 'out of the graph');
  el.play();                    // no event reaches a listener; the hook sees it
  assert.equal(route.source.outputs.length, 3, 'back in before its sound starts');
  t.clock.advance(5);
  assert.equal(lifeAudio(t).state, 'running');
});

test('reverb life: while quiet, a routed element keeps its sound: resumed at statechange, gesture and play (sc9)', function () {
  var t = reverbBoot({ audio: { resumeWorks: false } });
  var el = playRouted(t);
  t.clock.advance(600);
  t.server.state.sites = { rev: 2, hook: [], guard: [], skip: ['example.com'] };
  serve(t, {});
  t.clock.advance(520);
  assert(t.cf.debug().quiet);
  assert.equal(lifeRec(t, el).route.state, 'direct');
  t.audio.context().setState('suspended');     // a device change
  assert.equal(t.audio.resumes, 1, 'resumed at statechange while quiet');
  t.clock.advance(600);
  t.audio.options.resumeWorks = true;
  t.page.gesture('pointerdown', [t.doc]);
  assert.equal(t.audio.resumes, 2, 'and at a gesture');
  t.clock.advance(5);
  assert.equal(lifeAudio(t).state, 'running');
  // Paused, then played again while quiet: back into the graph at its play event. (A route
  // cannot really leave the graph while quiet: goQuiet puts every one back and nothing
  // re-evaluates afterwards; this checks the event path that keeps it so.)
  var route = lifeRec(t, el).route;
  el.pause();
  t.clock.advance(1);
  route.source.disconnect();                    // as if it had left the graph before
  route.attached = false;
  el.play();
  t.clock.advance(1);
  assert.equal(route.source.outputs.length, 3, 'reattached while quiet');
});

test('reverb life: after a fault, a routed element still plays: reattached and its context resumed (sb5, sc9)', function () {
  var t = reverbBoot();
  var el = playRouted(t);
  el.pause();
  t.clock.advance(9000);
  assert.equal(lifeAudio(t).selfSuspended, true);
  // A fault: another element's record is broken, so the next pass throws inside the script.
  var other = blobMedia(t);
  other.fire('loadstart');
  t.cf.debug().record(other).route = {};
  var thrown = null;
  try {
    t.page.gesture('pointerdown', [t.doc]);
  } catch (e) {
    thrown = e;
  }
  assert.equal(thrown, null, 'nothing reached the page');
  assert.equal(t.cf.debug().inert, 'fault');
  assert.equal(t.audio.resumes, 1, 'its own suspension undone at once: nothing watches the graph now');
  el.play();
  t.clock.advance(5);
  assert.equal(t.audio.resumes, 1);
  assert.equal(lifeAudio(t).state, 'running');
});

test('reverb life: a later source of a routed element that the conditions refuse is counted once (sa5, sb2)', function () {
  var t = reverbBoot();
  var el = playRouted(t);
  t.clock.advance(600);
  assert.equal(lifeAudio(t).unsafeSources, 0);
  // An ad reuses the content element for a cross-origin MP4 without CORS.
  el.currentSrc = 'https://ads.example.net/spot.mp4';
  el.fire('loadstart');
  el.fire('playing');
  t.clock.advance(600);
  assert.equal(lifeAudio(t).unsafeSources, 1, 'counted');
  assert(lifeRec(t, el).route !== null, 'the routing cannot be undone');
  el.fire('volumechange');
  t.clock.advance(600);
  assert.equal(lifeAudio(t).unsafeSources, 1, 'once per source');
  el.currentSrc = TEST_BLOB;
  el.fire('loadstart');
  t.clock.advance(600);
  assert.equal(lifeAudio(t).unsafeSources, 1, 'an MSE source is fine again');
  assert.equal(lifeRec(t, el).reverbNo, false);
});
