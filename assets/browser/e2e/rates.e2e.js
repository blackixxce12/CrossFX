// SPDX-License-Identifier: AGPL-3.0-or-later
// The rate cases in real engines (design 1.1.0 item 3.10 §8.2, WP10): rate and pitch flag on an
// attached, a never-attached and a closed-shadow-root element, Normal putting them back, a rate
// change within a mode, a cross-origin frame, and two copies of the script in one frame (§2.1.9).
'use strict';

// The elements of rate.html as the page sees them.
function readTop(page) {
  return page.evaluate(() => {
    const read = (el) => (el ? { rate: el.playbackRate, pitch: el.preservesPitch,
      playing: !el.paused && el.currentTime > 0 } : null);
    return {
      attached: read(document.getElementById('attached')),
      detached: read(window.e2e.detached),
      inShadow: read(window.e2e.inShadow),
    };
  });
}
// The element the page set to its own rate and pitch flag before any mode.
function readOwn(page) {
  return page.evaluate(() => {
    const el = document.getElementById('own');
    return { rate: el.playbackRate, pitch: el.preservesPitch, playing: !el.paused && el.currentTime > 0 };
  });
}
async function ownAt(h, page, rate, pitch, what) {
  return h.waitFor(what, async () => {
    const s = await readOwn(page);
    return s.rate === rate && s.pitch === pitch ? s : false;
  });
}
function readFrame(frame) {
  return frame.evaluate(() => {
    const el = document.getElementById('inFrame');
    return { rate: el.playbackRate, pitch: el.preservesPitch, playing: !el.paused && el.currentTime > 0 };
  });
}
function every(states, test) {
  return Object.keys(states).every((name) => states[name] !== null && test(states[name]));
}
// Waits until all three elements of the top page play at `rate` with the pitch flag `pitch`.
async function topAt(h, page, rate, pitch, what) {
  return h.waitFor(what, async () => {
    const states = await readTop(page);
    return every(states, (s) => s.rate === rate && s.pitch === pitch) ? states : false;
  });
}
async function startTop(h, page) {
  await page.goto(h.url('player', 'rate.html'));
  await page.click('#play');
  await h.waitFor('the three elements playing', async () => {
    const states = await readTop(page);
    return every(states, (s) => s.playing) ? states : false;
  });
  await h.waitFor('the page-set element playing', async () => ((await readOwn(page)).playing ? true : false));
}
function debugOf(page, index) {
  return page.evaluate((i) => {
    const copy = window.__crossfxE2E.copies[i];
    if (!copy) return null;
    const d = copy.debug();
    return { inert: d.inert, world: d.world, late: d.late, hooksOn: d.hooksOn, hooks: d.hooks,
      duplicateAnswered: d.duplicateAnswered, frameId: d.frameId, rate: d.rate };
  }, index);
}

module.exports = [
  {
    name: 'rates: attached, never-attached and closed-shadow elements; within-mode change; Normal restores the page\'s own values',
    async run(h) {
      const page = await h.page();
      await startTop(h, page);
      const d = await debugOf(page, 0);
      h.note('script: ' + JSON.stringify(d));
      h.assert(d && d.inert === '' && d.world === 'page' && d.late === false && d.hooksOn === true,
        'the copy started early in the page world with its hooks: ' + JSON.stringify(d));
      // Normal: the script leaves the elements as the page set them.
      const before = await readTop(page);
      h.assert(every(before, (s) => s.rate === 1 && s.pitch === true), 'Normal before any mode: ' + JSON.stringify(before));
      const own = await readOwn(page);
      h.assert(own.rate === 1.5 && own.pitch === false, 'Normal before any mode leaves the page\'s own 1.5 and false: ' + JSON.stringify(own));

      h.crossfx.serveMode('slowed', 0.85);
      await topAt(h, page, 0.85, false, 'Slowed (0.85, no pitch correction) on all three');
      await ownAt(h, page, 0.85, false, 'Slowed on the page-set element too');
      // A rate change within the mode: the same mode_since, a new version.
      h.crossfx.serve({ rate: 0.9 });
      await topAt(h, page, 0.9, false, 'the new rate 0.9 within Slowed');
      h.crossfx.serveMode('speed', 1.25);
      await topAt(h, page, 1.25, false, 'Speed (1.25)');
      h.crossfx.serveMode('original');
      await topAt(h, page, 1, true, 'Normal: rate 1 and pitch correction back');
      // Not 1 and true: the page's own values, which a script writing the defaults would lose.
      await ownAt(h, page, 1.5, false, 'Normal: the page\'s own 1.5 and pitch flag false back');
    },
  },
  {
    name: 'rates: a cross-origin frame takes the mode through its own copy',
    async run(h) {
      const page = await h.page();
      await page.goto(h.url('player', 'rate.html'));
      const frame = await h.waitFor('the cross-origin frame', async () => page.frames()
        .find((f) => f.url().startsWith(h.url('cdn', 'frame.html'))) || false);
      await frame.waitForSelector('#play');
      await frame.click('#play');
      await h.waitFor('the frame\'s element playing', async () => ((await readFrame(frame)).playing ? true : false));
      h.crossfx.serveMode('slowed', 0.85);
      await h.waitFor('Slowed in the frame', async () => {
        const s = await readFrame(frame);
        return s.rate === 0.85 && s.pitch === false ? s : false;
      });
      h.crossfx.serveMode('original');
      await h.waitFor('Normal in the frame', async () => {
        const s = await readFrame(frame);
        return s.rate === 1 && s.pitch === true ? s : false;
      });
      const fromFrame = h.crossfx.stateQueries('cdn.crossfx.test');
      h.assert(fromFrame.length > 0, 'the frame asked CrossFX itself');
      h.assert(fromFrame.every((q) => q.t === '0'), 'the frame reports t=0: ' + JSON.stringify(fromFrame.slice(-1)));
      const fromTop = h.crossfx.stateQueries('player.crossfx.test');
      const ids = new Set(fromFrame.map((q) => q.c));
      h.assert(ids.size === 1, 'one frame id in the frame: ' + JSON.stringify([...ids]));
      h.assert(fromTop.every((q) => !ids.has(q.c)), 'the top frame has its own frame id');
      h.note('state queries: frame ' + fromFrame.length + ', top ' + fromTop.length);
    },
  },
  {
    name: 'rates: two copies in one frame, the second inert, the first working (§2.1.9)',
    async run(h) {
      const page = await h.page({ copies: 2 });
      await page.goto(h.url('player', 'rate.html'));
      const first = await debugOf(page, 0);
      const second = await debugOf(page, 1);
      h.note('first: ' + JSON.stringify(first) + '; second: ' + JSON.stringify(second));
      h.assert(first && first.inert === '' && first.duplicateAnswered === true, 'the first copy works and answered the probe');
      h.assert(second && second.inert === 'duplicate', 'the second copy went inert');
      await page.click('#play');
      h.crossfx.serveMode('slowed', 0.85);
      await topAt(h, page, 0.85, false, 'Slowed on all three with two copies');
      const queries = h.crossfx.stateQueries('player.crossfx.test');
      const ids = new Set(queries.map((q) => q.c));
      h.assert(ids.size === 1, 'only one copy asks CrossFX in the top frame: ' + JSON.stringify([...ids]));
      h.assert(queries.length > 0 && queries[queries.length - 1].d === '1', 'the working copy reports d=1');
    },
  },
];
