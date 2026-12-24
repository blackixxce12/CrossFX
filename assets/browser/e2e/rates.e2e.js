// SPDX-License-Identifier: AGPL-3.0-or-later
// The rate cases in real engines (design 1.1.0 item 3.10 §8.2, WP10): rate and pitch flag on an
// attached, a never-attached and a closed-shadow-root element, Normal putting them back, a rate
// change within a mode, a cross-origin frame, two copies of the script in one frame (§2.1.9), a
// late start on a hook-list host (b1), and a manager's own exportFunction with the rate guard (b2);
// the ends of the wide range, 0.25 and 4, with sound, and a rule for each of two sites (1.3.0).
'use strict';

const { initScript, testConfig } = require('./inject.js');
const { sitePrint } = require('./server.js');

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
    return { inert: d.inert, world: d.world, engine: d.engine, late: d.late, hooksOn: d.hooksOn, hooks: d.hooks,
      hookMiss: d.hookMiss, guard: d.guard, standInCalls: window.__crossfxE2E.standInCalls || 0,
      duplicateAnswered: d.duplicateAnswered, frameId: d.frameId, rate: d.rate };
  }, index);
}
// What the page itself hears of its `attached` element, through a source node of its own (the
// script makes none outside the reverb): the loudest of twelve reads 50 ms apart, in dBFS, the
// strongest frequency of the last one, and how far the element moved a second meanwhile.
function heard(page) {
  return page.evaluate(async () => {
    const el = document.getElementById('attached');
    if (!window.e2e.tap) {
      const ctx = new AudioContext();
      await ctx.resume();
      const analyser = new AnalyserNode(ctx, { fftSize: 8192, smoothingTimeConstant: 0 });
      ctx.createMediaElementSource(el).connect(analyser);
      analyser.connect(ctx.destination);
      window.e2e.tap = analyser;
    }
    const analyser = window.e2e.tap;
    el.currentTime = 1;                  // far from the loop's end, even at 4x
    await new Promise((resolve) => setTimeout(resolve, 500));
    const from = { at: performance.now(), position: el.currentTime };
    const data = new Float32Array(analyser.fftSize);
    let best = 0;
    for (let i = 0; i < 12; i++) {
      await new Promise((resolve) => setTimeout(resolve, 50));
      analyser.getFloatTimeDomainData(data);
      let sum = 0;
      for (let k = 0; k < data.length; k++) sum += data[k] * data[k];
      best = Math.max(best, Math.sqrt(sum / data.length));
    }
    const speed = (el.currentTime - from.position) / ((performance.now() - from.at) / 1000);
    const bins = new Float32Array(analyser.frequencyBinCount);
    analyser.getFloatFrequencyData(bins);
    let peak = 1;
    for (let k = 1; k < bins.length; k++) if (bins[k] > bins[peak]) peak = k;
    return { dbfs: best > 0 ? 20 * Math.log10(best) : -999,
      hz: Math.round(peak * analyser.context.sampleRate / analyser.fftSize), speed: speed };
  });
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
      // "Keep the original pitch", on the fly and back: the engine takes the flag while it plays.
      h.crossfx.serve({ preserves_pitch: true });
      const kept = await topAt(h, page, 0.9, true, 'Slowed with the original pitch');
      h.assert(every(kept, (s) => s.playing), 'still playing: ' + JSON.stringify(kept));
      await ownAt(h, page, 0.9, true, 'the page-set element keeps its pitch too');
      h.crossfx.serve({ preserves_pitch: false });
      await topAt(h, page, 0.9, false, 'the pitch moves with the speed again');
      h.crossfx.serveMode('speed', 1.25);
      await topAt(h, page, 1.25, false, 'Speed (1.25)');
      h.crossfx.serveMode('original');
      await topAt(h, page, 1, true, 'Normal: rate 1 and pitch correction back');
      // Not 1 and true: the page's own values, which a script writing the defaults would lose.
      await ownAt(h, page, 1.5, false, 'Normal: the page\'s own 1.5 and pitch flag false back');
    },
  },
  {
    // Firefox mutes an element outside 0.25-4: the two ends are inside, and must sound (R-10).
    name: 'rates: 0.25 and 4, the ends of the wide range, play with sound, with and without the original pitch',
    timeoutMs: 90000,
    async run(h) {
      const page = await h.page();
      await startTop(h, page);
      for (const rate of [0.25, 4]) {
        for (const keep of [false, true]) {
          h.crossfx.serve({ mode: rate < 1 ? 'slowed' : 'speed', rate: rate, preserves_pitch: keep });
          await topAt(h, page, rate, keep, rate + ', the original pitch ' + (keep ? 'kept' : 'not kept'));
          const sound = await heard(page);
          h.note(rate + (keep ? ' with' : ' without') + ' the original pitch: ' + JSON.stringify(sound));
          h.assert(sound.dbfs > -40, 'there is sound at ' + rate + ': ' + JSON.stringify(sound));
          h.assert(sound.speed > rate * 0.6 && sound.speed < rate * 1.4,
            'it really plays at about ' + rate + ': ' + JSON.stringify(sound));
        }
      }
      // Just outside, nothing is taken: a rate CrossFX never serves is no rate.
      h.crossfx.serve({ mode: 'speed', rate: 4.01, preserves_pitch: false });
      await topAt(h, page, 1, true, 'a rate above 4 is no rate');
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
    // R-6: the page and the player embedded in it are two sites, and each goes by its own rule.
    name: 'rates: a page and a cross-origin player in it, each by its own site\'s rule, with no other mode in between',
    async run(h) {
      h.crossfx.serveMode('slowed', 0.85);
      h.crossfx.serveRules({ 'player.crossfx.test': { mode: 'original', rate: null, preserves_pitch: true },
        'cdn.crossfx.test': { mode: 'speed', rate: 1.5 } });
      const page = await h.page();
      // Every rate the page's elements ever had, from before the first answer on.
      await page.addInitScript(() => {
        window.e2eRates = [];
        window.addEventListener('ratechange', (event) => window.e2eRates.push(event.target.id + ' '
          + event.target.playbackRate), true);
      });
      await startTop(h, page);
      const frame = await h.waitFor('the cross-origin frame', async () => page.frames()
        .find((f) => f.url().startsWith(h.url('cdn', 'frame.html'))) || false);
      await frame.waitForSelector('#play');
      await frame.click('#play');
      await h.waitFor('Speed by the rule in the frame', async () => {
        const s = await readFrame(frame);
        return s.rate === 1.5 && s.pitch === false ? s : false;
      });
      await topAt(h, page, 1, true, 'Normal by the rule on the page');
      const rates = await page.evaluate(() => window.e2eRates);
      h.note('rates seen on the page: ' + JSON.stringify(rates));
      h.assert(!rates.some((r) => r.endsWith(' 0.85')), 'the general mode never flashed up: ' + JSON.stringify(rates));
      // The fingerprints, worked out here by another implementation; the first query has none.
      for (const site of ['player.crossfx.test', 'cdn.crossfx.test']) {
        const queries = h.crossfx.stateQueries(site);
        h.assert(queries[0].u === undefined, site + ': the first query says nothing of the site');
        h.assert(queries[queries.length - 1].u === sitePrint(site) + sitePrint('crossfx.test'),
          site + ': u ' + JSON.stringify(queries[queries.length - 1]));
      }
      // Without rules the general mode is everybody's, and the fingerprints stop.
      h.crossfx.serveRules({});
      await topAt(h, page, 0.85, false, 'Slowed on the page without rules');
      await h.waitFor('no more fingerprints', () => h.crossfx.stateQueries('player.crossfx.test').slice(-1)[0].u === undefined);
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
  {
    // Tampermonkey starts the script after the page's own scripts (live check, b1).
    name: 'rates: a late start hooks too, over the page\'s patched play(); a play() just before it is no miss',
    async run(h) {
      const page = await h.page({ copies: 0 });
      await page.goto(h.url('player', 'rate.html'));
      // A gesture on the empty margin, so that the page may play.
      await page.mouse.click(2, 2);
      // In one task, as a manager's injection falls between two of the page's: the page patches
      // play(), plays a never-attached element and the two attached ones, and then the script
      // starts, with their `play` events still to come.
      await page.evaluate((script) => {
        const native = HTMLMediaElement.prototype.play;
        window.e2e.played = [];
        window.e2e.patched = HTMLMediaElement.prototype.play = function () {
          window.e2e.played.push(this);
          return native.apply(this, arguments);
        };
        window.e2e.early = new Audio('/tone.wav');
        window.e2e.early.loop = true;
        window.e2e.early.play();
        document.getElementById('attached').play();
        document.getElementById('own').play();
        const el = document.createElement('script');
        el.textContent = script;
        document.head.appendChild(el);
      }, initScript(1, testConfig()));
      const started = await debugOf(page, 0);
      h.note('script: ' + JSON.stringify(started));
      h.assert(started && started.inert === '' && started.world === 'page' && started.late === true
        && started.hooksOn === true && started.hooks === 4, 'a late start with its hooks: ' + JSON.stringify(started));
      const early = () => page.evaluate(() => ({ rate: window.e2e.early.playbackRate,
        playing: !window.e2e.early.paused && window.e2e.early.currentTime > 0 }));
      await h.waitFor('the early elements playing', async () => ((await early()).playing && (await readOwn(page)).playing));
      const settled = await debugOf(page, 0);
      h.assert(settled.hooksOn === true && settled.hookMiss === 0,
        'the two play events the hook did not see are no misses: ' + JSON.stringify(settled));
      // What the page starts from now on, never-attached and closed-shadow elements included.
      await page.click('#play');
      h.crossfx.serveMode('slowed', 0.85);
      await topAt(h, page, 0.85, false, 'Slowed on all three after a late start');
      h.assert(await page.evaluate(() => window.e2e.played.includes(window.e2e.detached)),
        'the page\'s own play() still gets the element');
      // The never-attached element that already played: unknown until the page's next call.
      h.assert((await early()).rate === 1, 'not found yet: ' + JSON.stringify(await early()));
      await page.evaluate(() => {
        window.e2e.early.pause();
        window.e2e.early.play();
      });
      await h.waitFor('Slowed on the early element', async () => ((await early()).rate === 0.85));
      h.crossfx.serveMode('original');
      await topAt(h, page, 1, true, 'Normal after a late start');
      const queries = h.crossfx.stateQueries('player.crossfx.test');
      h.assert(queries.length > 0 && queries.every((q) => q.j === '1' && q.o === '0'),
        'reported as late, no hook miss: ' + JSON.stringify(queries.slice(-1)));
    },
  },
  {
    // Tampermonkey and Violentmonkey have an exportFunction of their own on Chromium (b2).
    name: 'rates: a manager\'s own exportFunction is the page world with the rate guard on Chromium, the content world in Firefox',
    async run(h) {
      const page = await h.page({ standIn: true,
        config: { sites: { hook: ['crossfx.test'], guard: ['crossfx.test'], skip: [] } } });
      await startTop(h, page);
      const d = await debugOf(page, 0);
      h.note('script: ' + JSON.stringify(d));
      const gecko = h.engine === 'firefox';
      h.assert(d && d.inert === '' && d.hooks === 4 && d.hooksOn === true, 'its hooks: ' + JSON.stringify(d));
      h.assert(d.world === (gecko ? 'gecko' : 'page') && (d.engine === 'gecko') === gecko,
        'the world and the engine: ' + JSON.stringify(d));
      h.assert(d.guard === (gecko ? 0 : 2) && d.standInCalls === (gecko ? 4 : 0),
        'the guard, and who defines the hooks: ' + JSON.stringify(d));
      h.crossfx.serveMode('slowed', 0.85);
      // The real rate, past the guard's accessors: the getter of a fresh frame, which is on no list.
      const rates = () => page.evaluate(() => {
        if (!window.e2e.pristine) {
          const frame = document.body.appendChild(document.createElement('iframe'));
          window.e2e.pristine = Object.getOwnPropertyDescriptor(frame.contentWindow.HTMLMediaElement.prototype,
            'playbackRate').get;
        }
        const el = window.e2e.detached;
        return { real: window.e2e.pristine.call(el), page: el.playbackRate };
      });
      const slowed = await h.waitFor('Slowed on the never-attached element', async () => {
        const r = await rates();
        return r.real === 0.85 ? r : false;
      });
      h.assert(slowed.page === (gecko ? 0.85 : 1), 'what the page reads: ' + JSON.stringify(slowed));
      // The site sets its own rate back, as Spotify does at every track.
      await page.evaluate(() => {
        window.e2e.detached.playbackRate = 1;
      });
      if (!gecko) {
        const after = await rates();
        h.assert(after.real === 0.85, 'the guard keeps ours at once: ' + JSON.stringify(after));
      }
      h.crossfx.serveMode('original');
      await h.waitFor('Normal on the never-attached element', async () => ((await rates()).real === 1));
    },
  },
];
