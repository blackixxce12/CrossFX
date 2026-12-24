// SPDX-License-Identifier: AGPL-3.0-or-later
// The page tools in real engines (1.3.0): the page's keys with Hold (R-7) and the
// A-B repeat (R-9).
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
  {
    name: 'tools: the keys change this page\'s speed, Hold lasts while it is down, and what is typed is the page\'s',
    async run(h) {
      h.crossfx.serve({ page: TOOLS });
      const page = await startPlayer(h);
      const rateIs = (rate, what) => h.waitFor(what, async () => {
        const s = await player(page);
        return Math.abs(s.rate - rate) < 0.001 ? s : false;
      });
      const heard = () => page.evaluate(() => window.e2e.keys.filter((k) => !k.endsWith('ShiftLeft')));
      await page.keyboard.press('Shift+KeyX');
      await rateIs(1.05, 'Faster');
      await page.keyboard.press('Shift+KeyZ');
      await page.keyboard.press('Shift+KeyZ');
      await rateIs(0.95, 'Slower twice');
      await page.keyboard.down('Shift');
      await page.keyboard.down('KeyV');
      await rateIs(2, 'Hold');
      // The key's own repeats, and Shift let go first.
      await page.keyboard.up('Shift');
      await page.keyboard.down('KeyV');
      await h.sleep(300);
      await rateIs(2, 'still held');
      await page.keyboard.up('KeyV');
      await rateIs(0.95, 'the speed before Hold');
      h.assert((await heard()).length === 0, 'the page heard none of them: ' + JSON.stringify(await heard()));

      await page.keyboard.press('Shift+KeyC');
      const normal = await rateIs(1, 'Normal speed');
      h.assert(normal.pitch === true, 'the page\'s own pitch flag is back: ' + JSON.stringify(normal));

      // Typed into a field and into an editable text; without Shift; and forged by the page.
      await page.click('#field');
      await page.keyboard.press('Shift+KeyX');
      h.assert(await page.evaluate(() => document.getElementById('field').value) === 'X', 'the field got its letter');
      await page.click('#editor');
      await page.keyboard.press('Shift+KeyX');
      h.assert((await page.evaluate(() => document.getElementById('editor').textContent)).includes('X'),
        'the editable text got its letter');
      await page.click('#play');
      await page.keyboard.press('KeyX');
      await page.evaluate(() => document.body.dispatchEvent(new KeyboardEvent('keydown',
        { code: 'KeyX', key: 'X', shiftKey: true, bubbles: true, cancelable: true, composed: true })));
      h.assert((await player(page)).rate === 1, 'none of these changed the speed');
      h.assert((await heard()).filter((k) => k === 'keydown KeyX').length === 4, 'the page heard all four: '
        + JSON.stringify(await heard()));

      // A-B by its key.
      await page.keyboard.press('Shift+KeyB');
      h.assert(await page.evaluate(() => window.__crossfxE2E.copies[0].debug().tools.loop() !== null), 'A is set');

      // The power off: `page` goes, and the keys with it.
      delete h.crossfx.state.page;
      h.crossfx.serve({ mode: 'original' });
      await h.waitFor('no key listeners', () => page.evaluate(() => !window.__crossfxE2E.copies[0].debug().tools.keysOn));
      await page.keyboard.press('Shift+KeyX');
      h.assert((await player(page)).rate === 1, 'the key does nothing any more');
      h.assert(h.crossfx.stateQueries().every((q) => Object.keys(q).every((name) => 'cvimprqxthejwosdkz'.includes(name))),
        'no query says anything of the keys');
    },
  },
];
