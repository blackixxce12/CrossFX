// SPDX-License-Identifier: AGPL-3.0-or-later
// The page tools in real engines (1.3.0): the page's keys with Hold (R-7), the A-B
// repeat (R-9), and the badge (R-8) under a strict policy, in full screen and by the keyboard.
'use strict';

// `page` of /v1/state as CrossFX 1.3.0 serves it with the suggested keys, without the badge.
const KEYS = [['slower', 'KeyZ'], ['faster', 'KeyX'], ['reset', 'KeyC'], ['hold', 'KeyV'], ['loop', 'KeyB']]
  .map(([action, code]) => ({ a: action, c: code, s: true }));
const TOOLS = { badge: false, hold_rate: 2, keep_pitch: false, keys: KEYS, text: {} };

const WORDS = { mode: 'Speed mode of CrossFX', rule: 'Rule for this site', tab: 'This tab only', slower: 'Slower',
  faster: 'Faster', reset: 'Normal speed', set_a: 'Set A', set_b: 'Set B', stop: 'Stop repeat',
  hide: 'Hide until reload', live: 'Live stream: the speed stays normal' };
const BADGE = { badge: true, hold_rate: 2, keep_pitch: false, keys: [], text: WORDS };

// The badge as tools.html has it: its texts, where its parts are, and whether a click there would
// meet it (elementFromPoint gives the host for anything in its closed tree).
function badgeOf(page) {
  return page.evaluate(() => {
    const n = window.__crossfxE2E.copies[0].debug().tools.badge;
    if (n === null) return null;
    const middle = (node) => {
      const box = node.getBoundingClientRect();
      const at = { x: box.left + box.width / 2, y: box.top + box.height / 2 };
      return Object.assign(at, { met: box.width > 0 && document.elementFromPoint(at.x, at.y) === n.host });
    };
    return { text: n.badge.textContent, source: n.source.textContent, open: n.badge.getAttribute('aria-expanded') === 'true',
      badge: middle(n.badge), faster: middle(n.faster), hide: middle(n.hide), focused: document.activeElement === n.host,
      full: document.fullscreenElement !== null, position: getComputedStyle(n.host).position };
  });
}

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
    timeoutMs: 100000,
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
        // Every position over 6 s, and on until it went back twice: an engine may take a second and
        // more after each seek to play on, by the delay of its sound output.
        const seen = await page.evaluate(() => new Promise((resolve) => {
          const el = document.getElementById('player');
          const out = { min: Infinity, max: -Infinity, jumps: 0, ms: 0 };
          let last = el.currentTime;
          const from = performance.now();
          const id = setInterval(() => {
            const at = el.currentTime;
            out.min = Math.min(out.min, at);
            out.max = Math.max(out.max, at);
            if (at < last - 0.5) out.jumps++;
            last = at;
            out.ms = Math.round(performance.now() - from);
            if (out.ms > (out.jumps >= 2 ? 6000 : 30000)) {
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
  {
    // Nothing is evaluated in this page: whether Playwright's own evaluation passes the policy is
    // no question of ours. The page logs how things stand (badge.html).
    name: 'tools: under a strict Content-Security-Policy with Trusted Types the badge is there, styled, and works',
    async run(h) {
      h.crossfx.serve({ mode: 'slowed', rate: 0.85, page: BADGE });
      const page = await h.page();
      let last = null;
      page.on('console', (message) => {
        const text = message.text();
        if (text.startsWith('e2e-badge ')) last = JSON.parse(text.slice('e2e-badge '.length));
      });
      const until = (what, test) => h.waitFor(what, () => (last !== null && test(last) ? last : false));
      await page.goto(h.url('player', 'badge.html'));
      const start = await until('the page', (r) => r.play !== null);
      await page.mouse.click(start.play.x, start.play.y);
      const shown = await until('the badge', (r) => r.badge !== null && r.rate === 0.85);
      h.note(JSON.stringify(shown));
      h.assert(shown.badge.text === 'CFX 0.85\u00d7', 'its text: ' + JSON.stringify(shown.badge));
      h.assert(shown.badge.position === 'fixed' && shown.badge.met && shown.badge.x < 200,
        'its style took hold, in the corner: ' + JSON.stringify(shown.badge));
      await page.mouse.click(shown.badge.x, shown.badge.y);
      const open = await until('the panel', (r) => r.badge !== null && r.badge.faster !== null);
      await page.mouse.click(open.badge.faster.x, open.badge.faster.y);
      await until('Faster', (r) => Math.abs(r.rate - 0.9) < 0.001 && r.badge.text === 'CFX 0.90\u00d7');
      await page.mouse.click(open.badge.hide.x, open.badge.hide.y);
      await until('hidden', (r) => r.badge === null);
      await h.sleep(600);
      h.assert(last.badge === null, 'it stays hidden');
      h.assert(last.violations.length === 0, 'no violation of the policy: ' + JSON.stringify(last.violations));
    },
  },
  {
    name: 'tools: the badge by the keyboard, over the full screen, and gone with the power',
    async run(h) {
      h.crossfx.serve({ page: BADGE });
      const page = await startPlayer(h);
      const shown = await h.waitFor('the badge', async () => {
        const b = await badgeOf(page);
        return b !== null && b.badge.met ? b : false;
      });
      h.assert(shown.text === 'CFX 1.00\u00d7' && !shown.open, 'in Normal: ' + JSON.stringify(shown));
      h.assert((await player(page)).rate === 1, 'and nothing is changed');
      // From the last field on: the page's own controls, then the badge, the last in the page.
      await page.click('#full', { trial: true });
      await page.evaluate(() => document.getElementById('full').focus());
      await page.keyboard.press('Tab');
      await h.waitFor('the focus on the badge', async () => (await badgeOf(page)).focused);
      await page.keyboard.press('Enter');
      await h.waitFor('the panel open', async () => (await badgeOf(page)).open);
      await page.keyboard.press('Tab');
      await page.keyboard.press('Tab');
      await page.keyboard.press('Enter');
      await h.waitFor('Faster by the keyboard', async () => (await badgeOf(page)).text === 'CFX 1.05\u00d7');
      await page.keyboard.press('Escape');
      const closed = await h.waitFor('the panel closed', async () => {
        const b = await badgeOf(page);
        return b.open ? false : b;
      });
      h.assert(closed.focused, 'the focus stays on the badge');

      const after = () => h.waitFor('the badge after the full screen', async () => {
        const b = await badgeOf(page);
        return !b.full && b.badge.met;
      });
      await page.click('#full');
      let full = null;
      try {
        full = await h.waitFor('full screen', async () => {
          const b = await badgeOf(page);
          return b !== null && b.full ? b : false;
        }, 5000);
      } catch (e) {
        h.note('NOT CHECKED: this headless engine gave no full screen ('
          + await page.evaluate(() => window.e2e.fullError || 'no error') + ')');
      }
      if (full !== null) {
        const over = await h.waitFor('the badge over the full screen', async () => {
          const b = await badgeOf(page);
          return b.badge.met ? b : false;
        });
        await page.mouse.click(over.badge.x, over.badge.y);
        await h.waitFor('the panel over the full screen', async () => {
          const b = await badgeOf(page);
          return b.open && b.faster.met;
        });
        await page.evaluate(() => document.exitFullscreen());
        await after();
        // A video alone shows nothing over itself that could be pressed: no badge there, and it is
        // back in its place afterwards.
        await page.click('#alone');
        await h.waitFor('the video in full screen', () => page.evaluate(() => document.fullscreenElement !== null
          && document.fullscreenElement.id === 'film'));
        await h.sleep(300);
        h.assert(!(await badgeOf(page)).badge.met, 'no badge over the video alone');
        h.assert(await page.evaluate(() => !window.__crossfxE2E.copies[0].debug().tools.badge.host.matches(':popover-open')),
          'nor one that is seen and cannot be pressed');
        await page.evaluate(() => document.exitFullscreen());
        await after();
        h.note('checked over the full screen');
      }

      const nodes = () => page.evaluate(() => document.documentElement.children.length);
      const before = await nodes();
      delete h.crossfx.state.page;
      h.crossfx.serve({ mode: 'original' });
      await h.waitFor('no badge', async () => (await badgeOf(page)) === null);
      h.assert(await nodes() === before - 1, 'no node of it is left');
      h.assert((await player(page)).rate === 1, 'the speed set here went too');
    },
  },
];
