// SPDX-License-Identifier: AGPL-3.0-or-later
// The CFX badge and its panel (1.3.0, R-8). What the engines do with it (a strict policy, the
// full screen, the focus) is for e2e/badge.e2e.js.

var WORDS = { mode: 'Speed mode of CrossFX', rule: 'Rule for this site', tab: 'This tab only', slower: 'Slower',
  faster: 'Faster', reset: 'Normal speed', set_a: 'Set A', set_b: 'Set B', stop: 'Stop repeat',
  hide: 'Hide until reload', live: 'Live stream: the speed stays normal' };
var BADGE_PAGE = { badge: true, hold_rate: 2, keep_pitch: false, keys: [], text: WORDS };

function badgeBoot(state, options) {
  var all = { page: BADGE_PAGE };
  for (var name in state || {}) all[name] = state[name];
  options = options || {};
  options.server = new FakeServer(all);
  return boot(options);
}
function badgeOf(t) {
  return t.cf.debug().tools.badge;
}
function shownHosts(t) {
  return t.doc.documentElement.children.length;
}
function click(t, node, props) {
  var event = t.page.press(node, 'click', props);
  t.clock.advance(1);
  return event;
}
function withBadge(state, props) {
  var t = badgeBoot(state);
  t.el = withPlayhead(t, t.page.media(props));
  t.el.play();
  t.clock.advance(20);
  return t;
}

test('badge: not asked for, not one node; asked for, one, and none once the power is off', function () {
  var t = boot({ server: new FakeServer({ page: { badge: false, keys: [{ a: 'slower', c: 'KeyZ' }], text: WORDS } }) });
  playingMedia(t);
  t.clock.advance(2000);
  assert.equal(t.doc.created.length, 0);
  assert.equal(t.win.listenerCount('fullscreenchange'), 0);
  serve(t, { page: BADGE_PAGE });
  t.clock.advance(600);
  assert.equal(shownHosts(t), 1);
  assert.equal(badgeOf(t).badge.textContent, 'CFX 0.85\u00d7');
  assert.equal(t.win.listenerCount('fullscreenchange'), 1);
  delete t.server.state.page;
  serve(t, { mode: 'original', rate: null });
  t.clock.advance(600);
  assert.equal(shownHosts(t), 0);
  assert.equal(badgeOf(t), null);
  assert.equal(t.win.listenerCount('fullscreenchange'), 0);
});

test('badge: a closed root with nothing of the page\'s style, every style of it by setProperty', function () {
  var t = withBadge();
  var host = badgeOf(t).host;
  assert.equal(host._shadowRootForTests.mode, 'closed');
  assert.equal(host.shadowRoot, undefined);
  assert.equal(host.styles.all, 'initial !important');
  for (var name in host.styles) assert(/ !important$/.test(host.styles[name]), name);
  assert.equal(Object.keys(host._attributes).length, 0, 'nothing on it names CrossFX');
  // The hook hosts' own attachShadow hook does not take it for the page's.
  var hooked = badgeBoot({}, { url: 'https://soundcloud.com/x' });
  playingMedia(hooked);
  hooked.clock.advance(20);
  assert.equal(badgeOf(hooked).host._shadowRootForTests.listenerCount(), 0);
});

test('badge: only with a player that has played, in a frame of some size', function () {
  var t = badgeBoot();
  t.page.media();
  t.page.visibility('visible');
  t.clock.advance(1000);
  assert.equal(badgeOf(t), null, 'never played');
  [{ duration: 5 }, { srcObject: { getTracks: function () {} } }].forEach(function (props) {
    assert.equal(badgeOf(withBadge({}, props)), null, JSON.stringify(props));
  });
  [[299, 400], [400, 149]].forEach(function (size) {
    var small = badgeBoot();
    small.win.innerWidth = size[0];
    small.win.innerHeight = size[1];
    playingMedia(small);
    small.clock.advance(1000);
    assert.equal(badgeOf(small), null, size.join('x'));
  });
  // Spotify's element is never in the document: the badge is, all the same.
  var detached = badgeBoot({}, { url: 'https://open.spotify.com/' });
  detached.page.media({ attached: false }).play();
  detached.clock.advance(20);
  assert(badgeOf(detached) !== null);
});

test('badge: a page that takes it out gets it back three times, not a fourth', function () {
  var t = withBadge();
  for (var i = 0; i < 3; i++) {
    badgeOf(t).host.remove();
    assert.equal(shownHosts(t), 0);
    t.clock.advance(600);
    assert.equal(shownHosts(t), 1, 'back, time ' + (i + 1));
  }
  badgeOf(t).host.remove();
  t.clock.advance(5000);
  assert.equal(shownHosts(t), 0);
  assert.equal(badgeOf(t), null);
  assert.equal(t.cf.debug().inert, '', 'the modes go on');
  assert.equal(t.el.playbackRate, 0.85);
});

test('badge: the panel opens, and its buttons act on this page alone', function () {
  var t = withBadge();
  var n = badgeOf(t);
  assert.equal(n.box.styles.display, 'none');
  assert.equal(n.badge.getAttribute('aria-expanded'), 'false');
  click(t, n.badge);
  assert.equal(n.box.styles.display, 'flex');
  assert.equal(n.badge.getAttribute('aria-expanded'), 'true');
  assert.equal(n.source.textContent, '0.85\u00d7 \u00b7 Speed mode of CrossFX');
  assert.equal(n.slower.getAttribute('aria-label'), 'Slower');
  assert.equal(n.hide.getAttribute('aria-label'), 'Hide until reload');
  assert.equal(n.reset.textContent, 'Normal speed');
  var rounds = t.server.queries.length;
  click(t, n.faster);
  assert.equal(t.el.playbackRate, 0.9);
  assert.equal(n.badge.textContent, 'CFX 0.90\u00d7');
  assert.equal(n.source.textContent, '0.90\u00d7 \u00b7 This tab only');
  click(t, n.slower);
  click(t, n.slower);
  assert.equal(t.el.playbackRate, 0.8);
  click(t, n.reset);
  assert.equal(t.el.playbackRate, 1);
  assert.equal(n.badge.textContent, 'CFX 1.00\u00d7');
  t.el.currentTime = 10;
  t.clock.advance(1);
  assert.equal(n.loop.textContent, 'Set A');
  click(t, n.loop);
  assert.equal(n.loop.textContent, 'Set B');
  t.el.currentTime = 20;
  t.clock.advance(1);
  click(t, n.loop);
  assert.equal(n.loop.textContent, 'Stop repeat');
  click(t, n.loop);
  assert.equal(n.loop.textContent, 'Set A');
  assert.equal(t.server.queries.length, rounds, 'CrossFX hears of none of it');
  click(t, n.badge);
  assert.equal(n.box.styles.display, 'none');
});

test('badge: it says where the speed comes from, and that a live stream stays as it is', function () {
  var t = withBadge({ rules: true, rule: true });
  assert.equal(badgeOf(t).source.textContent, '0.85\u00d7 \u00b7 Rule for this site');
  t = withBadge({}, { duration: Infinity });
  var n = badgeOf(t);
  assert.equal(n.badge.textContent, 'CFX 1.00\u00d7');
  assert.equal(n.source.textContent, '1.00\u00d7 \u00b7 Live stream: the speed stays normal');
  [n.slower, n.faster, n.reset, n.loop].forEach(function (button) { assert.equal(button.disabled, true); });
  // Normal, and the player's own speed.
  t = withBadge({ mode: 'original', rate: null }, { rate: 1.5 });
  assert.equal(badgeOf(t).badge.textContent, 'CFX 1.50\u00d7');
  assert.equal(t.el._writes.length, 0);
});

test('badge: the words are the answer\'s and follow it; without them the signs are left', function () {
  var t = withBadge();
  var words = {};
  for (var name in WORDS) words[name] = '<b>' + name + '</b>';
  serve(t, { page: { badge: true, keys: [], text: words } });
  t.clock.advance(600);
  assert.equal(badgeOf(t).reset.textContent, '<b>reset</b>', 'text, never markup');
  assert.equal(badgeOf(t).slower.getAttribute('aria-label'), '<b>slower</b>');
  serve(t, { page: { badge: true, keys: [] } });
  t.clock.advance(600);
  assert.equal(badgeOf(t).slower.getAttribute('aria-label'), null);
  assert.equal(badgeOf(t).slower.textContent, '\u2212');
  assert.equal(badgeOf(t).loop.textContent, 'A\u2013B');
  assert.equal(badgeOf(t).source.textContent, '0.85\u00d7');
});

test('badge: nothing is written to it while nothing changes', function () {
  var t = withBadge();
  var said = badgeOf(t).said;
  var made = t.doc.created.length;
  t.clock.advance(10000);
  assert.equal(badgeOf(t).said, said);
  assert.equal(t.doc.created.length, made);
});

test('badge: only the user\'s own clicks count, and the page behind does not get them', function () {
  var t = withBadge();
  var n = badgeOf(t);
  assert.equal(click(t, n.faster, { isTrusted: false }).left, true);
  assert.equal(t.el.playbackRate, 0.85);
  ['click', 'pointerdown', 'mousedown', 'keydown', 'keyup', 'touchstart'].forEach(function (type) {
    assert.equal(t.page.press(n.source, type, { key: 'k' }).left, false, type);
  });
  assert.equal(t.page.press(n.faster, 'mousedown').prevented, true, 'the focus stays with the player');
});

test('badge: hidden by the user, it stays away until the reload', function () {
  var t = withBadge();
  click(t, badgeOf(t).badge);
  click(t, badgeOf(t).hide);
  assert.equal(shownHosts(t), 0);
  serve(t, { mode: 'speed', rate: 1.25 });
  t.clock.advance(3000);
  assert.equal(badgeOf(t), null);
  assert.equal(t.cf.debug().tools.badgeGone, true);
  assert.equal(t.el.playbackRate, 1.25);
});

test('badge: a repeat goes with the badge that alone could stop it, not with a key for it (N12-1)', function () {
  var key = { a: 'loop', c: 'KeyB', s: true };
  var hold = { a: 'hold', c: 'KeyV', s: true };
  // How the badge goes: the user hides it, or the page has taken it out four times.
  var ways = {
    hidden: function (t) { click(t, badgeOf(t).hide); },
    removed: function (t) {
      for (var i = 0; i < 4; i++) {
        badgeOf(t).host.remove();
        t.clock.advance(5000);
      }
    },
  };
  Object.keys(ways).forEach(function (way) {
    [[[], false], [[hold], false], [[key], true]].forEach(function (c) {
      var t = withBadge({ page: Object.assign({}, BADGE_PAGE, { keys: c[0] }) }, { duration: 600 });
      var n = badgeOf(t);
      click(t, n.badge);
      click(t, n.loop);
      t.clock.advance(4000);
      click(t, n.loop);
      click(t, n.slower);
      assert(t.cf.debug().tools.loop().b > 0);
      ways[way](t);
      assert.equal(badgeOf(t), null);
      assert.equal(t.cf.debug().tools.loop() !== null, c[1], way + ', keys: ' + JSON.stringify(c[0]));
      // The speed the user set stays, as hiding the badge undoes nothing else (R-7).
      assert.equal(t.el.playbackRate, 0.8);
      var from = t.el.currentTime;
      t.clock.advance(20000);
      assert.equal(t.el.currentTime > from + 10, !c[1], 'and the video goes on past B');
      assert.equal(t.cf.debug().inert, '');
    });
  });
});

test('badge: Escape closes the panel and leaves the focus on the badge', function () {
  var t = withBadge();
  var n = badgeOf(t);
  click(t, n.badge, { detail: 0 });
  t.page.press(n.slower, 'keydown', { key: 'Escape' });
  assert.equal(n.box.styles.display, 'none');
  assert(t.doc.focused === n.badge);
});

test('badge: dragged, it stays inside the frame, and the click that ends the drag opens nothing', function () {
  var t = withBadge();
  var n = badgeOf(t);
  assert.equal(n.host.styles.left, '12px !important');
  assert.equal(n.host.styles.bottom, '64px !important');
  var at = function (type, x, y) {
    t.page.press(n.badge, type, { clientX: x, clientY: y, pointerId: 1 });
  };
  // A press that trembles is still a click.
  at('pointerdown', 20, 640);
  at('pointermove', 22, 641);
  at('pointerup', 22, 641);
  click(t, n.badge);
  assert.equal(n.box.styles.display, 'flex');
  click(t, n.badge);
  at('pointerdown', 20, 640);
  at('pointermove', 120, 540);
  assert.equal(n.host.styles.left, '112px !important');
  assert.equal(n.host.styles.bottom, '164px !important');
  at('pointermove', 5000, -5000);
  assert.equal(n.host.styles.left, '1200px !important');
  assert.equal(n.host.styles.bottom, '692px !important');
  at('pointerup', 5000, -5000);
  click(t, n.badge);
  assert.equal(n.box.styles.display, 'none', 'the end of the drag');
  at('pointermove', 0, 0);
  assert.equal(n.host.styles.left, '1200px !important', 'let go');
  // The keyboard's click is one, whatever came before.
  at('pointerdown', 20, 640);
  at('pointermove', 60, 600);
  at('pointerup', 60, 600);
  click(t, n.badge, { detail: 0 });
  assert.equal(n.box.styles.display, 'flex');
  // A smaller frame takes it along.
  t.win.innerWidth = 400;
  t.clock.advance(600);
  assert.equal(parseFloat(n.host.styles.left) <= 320, true, n.host.styles.left);
});

test('badge: in full screen it goes into that element and its top layer, and back into the page', function () {
  var t = withBadge();
  var host = badgeOf(t).host;
  var root = t.doc.documentElement;
  var over = function (el) {
    t.doc.fullscreenElement = el;
    t.page.windowEvent('fullscreenchange', el || t.el);
  };
  var stage = root.appendChild(t.doc.createElement('div'));
  assert.equal(host.hasAttribute('popover'), false);
  // Outside the element in full screen everything is inert: the badge has to be in it.
  over(stage);
  assert.equal(host.parentNode === stage, true);
  assert.equal(host.getAttribute('popover'), 'manual');
  assert.equal(host.shown, true);
  // Another element goes full screen over the first: into that one, above it.
  var inner = stage.appendChild(t.doc.createElement('div'));
  over(inner);
  assert.equal(host.parentNode === inner, true);
  assert.equal(host.shown, true);
  assert.equal(t.doc.lifted, 2);
  // Taken out and put back while in full screen.
  host.remove();
  t.clock.advance(600);
  assert.equal(host.parentNode === inner, true);
  assert.equal(host.shown, true);
  over(null);
  assert.equal(host.parentNode === root, true);
  assert.equal(host.hasAttribute('popover'), false);
  // The page takes its player away while it is in full screen, and the badge with it.
  over(stage);
  stage.remove();
  over(null);
  assert.equal(host.parentNode === root, true);
  // The whole page in full screen: the badge is in it as it is.
  over(root);
  assert.equal(host.parentNode === root, true);
  assert.equal(host.hasAttribute('popover'), false);
  over(null);
  assert.equal(t.cf.debug().inert, '');
});

test('badge: a video alone in full screen shows no child: no badge over it, and it is there afterwards', function () {
  var t = withBadge();
  var host = badgeOf(t).host;
  [t.el, null].forEach(function (full) {
    t.doc.fullscreenElement = full;
    t.page.windowEvent('fullscreenchange', t.el);
    assert.equal(host.parentNode === t.doc.documentElement, true);
    assert.equal(host.hasAttribute('popover'), false);
    assert.equal(host.shown, false);
    t.clock.advance(600);
    assert.equal(badgeOf(t).host === host, true);
  });
  // An engine without popovers: no badge there, and no fault.
  var old = badgeBoot();
  old.win.noPopover = true;
  playingMedia(old);
  old.clock.advance(20);
  var stage = old.doc.documentElement.appendChild(old.doc.createElement('div'));
  old.doc.fullscreenElement = stage;
  old.page.windowEvent('fullscreenchange', stage);
  assert.equal(badgeOf(old).host.parentNode === old.doc.documentElement, true);
  assert.equal(badgeOf(old).host.hasAttribute('popover'), false);
  assert.equal(old.cf.debug().inert, '');
});

test('badge: it goes with CrossFX and comes back; a skipped site and a fault take it out', function () {
  var t = withBadge();
  t.server.status = 'down';
  t.clock.advance(5000);
  assert.equal(shownHosts(t), 0);
  t.server.status = 'up';
  t.clock.advance(20000);
  assert.equal(shownHosts(t), 1);
  serve(t, { sites: { rev: 5, hook: [], guard: [], skip: ['example.com'] } });
  t.clock.advance(600);
  assert.equal(shownHosts(t), 0);
  assert.equal(t.el.playbackRate, 1);
});

test('badge: a document it cannot live in goes without it, and the modes go on', function () {
  var t = badgeBoot();
  t.doc.createElement = function () { throw new Error('no'); };
  var el = playingMedia(t);
  t.clock.advance(2000);
  assert.equal(el.playbackRate, 0.85);
  assert.equal(t.cf.debug().inert, '');
  assert.equal(t.cf.debug().tools.badgeGone, true);
});

test('badge: Hold by its key shows on it while it lasts', function () {
  var t = badgeBoot({ page: { badge: true, hold_rate: 2, keep_pitch: false, text: WORDS,
    keys: [{ a: 'hold', c: 'KeyV', s: true }] } });
  playingMedia(t);
  t.clock.advance(20);
  t.page.key('keydown', { code: 'KeyV', shiftKey: true });
  assert.equal(badgeOf(t).source.textContent, '2.00\u00d7 \u00b7 This tab only');
  t.page.key('keyup', { code: 'KeyV' });
  assert.equal(badgeOf(t).source.textContent, '0.85\u00d7 \u00b7 Speed mode of CrossFX');
});

test('badge: a fault takes the badge, the keys, Hold and the repeat out', function () {
  var t = makeEnv({ server: new FakeServer({ page: { badge: true, hold_rate: 2, keep_pitch: false, text: WORDS,
    keys: [{ a: 'hold', c: 'KeyV', s: true }, { a: 'loop', c: 'KeyB', s: true }] } }) });
  var boom = false;
  t.env.now = function () {
    if (boom) throw new Error('unexpected');
    return t.clock.t;
  };
  t.cf = createCrossfx(t.env).start();
  var el = playingMedia(t);
  t.clock.advance(20);
  t.page.key('keydown', { code: 'KeyB', shiftKey: true });
  t.page.key('keydown', { code: 'KeyV', shiftKey: true });
  assert.equal(el.playbackRate, 2);
  boom = true;
  el.fire('volumechange');
  assert.equal(t.cf.debug().inert, 'fault');
  assert.equal(el.playbackRate, 1);
  assert.equal(shownHosts(t), 0);
  assert.equal(t.cf.debug().local.hold, false);
  assert.equal(t.cf.debug().tools.loop(), null);
  assert.equal(t.win.listenerCount('keyup') + t.win.listenerCount('fullscreenchange'), 0);
});
