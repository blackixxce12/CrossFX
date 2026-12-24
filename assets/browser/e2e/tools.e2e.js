// SPDX-License-Identifier: AGPL-3.0-or-later
// The page tools in real engines (1.3.0): the A-B repeat (R-9).
'use strict';

// `page` of /v1/state as CrossFX 1.3.0 serves it with the suggested keys, without the badge.
const KEYS = [['slower', 'KeyZ'], ['faster', 'KeyX'], ['reset', 'KeyC'], ['hold', 'KeyV'], ['loop', 'KeyB']]
  .map(([action, code]) => ({ a: action, c: code, s: true }));
const TOOLS = { badge: false, hold_rate: 2, keep_pitch: false, keys: KEYS, text: {} };

function player(page) {
  return page.evaluate(() => {
    const el = document.getElementById('player');
    return { rate: el.playbackRate, pitch: el.preservesPitch, at: el.currentTime, playing: !el.paused && el.currentTime > 0 };
  });
}
async function startPlayer(h, options) {
  const page = await h.page(options);
  await page.goto(h.url('player', 'tools.html'));
  await page.click('#play');
  await h.waitFor('the player playing', async () => (await player(page)).playing);
  await h.waitFor('the page tools', () => page.evaluate(() => {
    const applied = window.__crossfxE2E.copies[0].debug().applied;
    return applied !== null && applied.page !== null;
  }));
  return page;
}

module.exports = [
  {
    name: 'tools: A-B keeps the player between 2 and 4 s, at 1x and at 4x',
    async run(h) {
      h.crossfx.serve({ page: TOOLS });
      const page = await startPlayer(h);
      for (const rate of [1, 4]) {
        h.crossfx.serve({ mode: rate === 1 ? 'original' : 'speed', rate: rate === 1 ? null : rate });
        await h.waitFor('the rate ' + rate, async () => (await player(page)).rate === rate);
        // In one task: A at 4 s and B at 2 s, which change places.
        const loop = await page.evaluate(async () => {
          const el = document.getElementById('player');
          const tools = window.__crossfxE2E.copies[0].debug().tools;
          const seek = (to) => new Promise((resolve) => {
            el.addEventListener('seeked', resolve, { once: true });
            el.currentTime = to;
          });
          await seek(4);
          tools.loopNext();
          await seek(2);
          tools.loopNext();
          const l = tools.loop();
          return l && { a: l.a, b: l.b };
        });
        h.assert(loop && Math.abs(loop.a - 2) < 0.3 && Math.abs(loop.b - 4) < 0.5, 'the stretch: ' + JSON.stringify(loop));
        // Every frame's position over 6 s, and how often it went back.
        const seen = await page.evaluate(() => new Promise((resolve) => {
          const el = document.getElementById('player');
          const out = { min: Infinity, max: -Infinity, jumps: 0 };
          let last = el.currentTime;
          const until = performance.now() + 6000;
          const id = setInterval(() => {
            const at = el.currentTime;
            out.min = Math.min(out.min, at);
            out.max = Math.max(out.max, at);
            if (at < last - 0.5) out.jumps++;
            last = at;
            if (performance.now() > until) {
              clearInterval(id);
              resolve(out);
            }
          }, 10);
        }));
        h.note('at ' + rate + 'x: ' + JSON.stringify(loop) + ' ' + JSON.stringify(seen));
        h.assert(seen.jumps >= 2, 'it went back: ' + JSON.stringify(seen));
        h.assert(seen.min > 1.6 && seen.max < loop.b + 0.3 * rate, 'inside the stretch: ' + JSON.stringify(seen));
        // The third turn: it runs on.
        await page.evaluate(() => window.__crossfxE2E.copies[0].debug().tools.loopNext());
        await h.waitFor('past B once the repeat is off', async () => (await player(page)).at > loop.b + 0.5 * rate);
      }
    },
  },
];
