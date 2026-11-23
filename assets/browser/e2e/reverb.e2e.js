// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb in real engines (design 1.1.0 item 3.10 §4.6 and §8.2, WP10): a context made
// without a gesture after audible playback runs (the engines at their default autoplay policy);
// a blob: element and an MSE element routed into Web Audio are heard there; a cross-origin
// element without CORS is left alone, one in CORS mode is routed and heard; `crossfx_engaged`
// holds the in-page wet; a context suspended from outside is resumed.
'use strict';

// Below this RMS an element's sound in the graph counts as silence. The tones play at about
// −13 dBFS RMS; a tainted (cross-origin, no CORS) source gives digital zero.
const HEARD_DBFS = -40;

function debugAudio(page) {
  return page.evaluate(() => {
    const a = window.__crossfxE2E.copies[0].debug().audio;
    return { state: a.state, attempts: a.attempts, routed: a.routed, builds: a.builds, broken: a.broken,
      context: a.context !== null, convolvers: a.convolvers, unsafeSources: a.unsafeSources };
  });
}
function recordOf(page, id) {
  return page.evaluate((elementId) => {
    const el = document.getElementById(elementId);
    const rec = window.__crossfxE2E.copies[0].debug().record(el);
    return {
      rate: el.playbackRate,
      pitch: el.preservesPitch,
      playing: !el.paused && el.currentTime > 0,
      known: rec !== null,
      route: rec && rec.route ? rec.route.state : null,
      reverbNo: rec ? rec.reverbNo : null,
      reverbNever: rec ? rec.reverbNever : null,
    };
  }, id);
}
// The RMS (dBFS, the loudest of twelve 2048-sample reads 50 ms apart) that an AnalyserNode in the
// script's own context sees: at the element's source node (`source`), or at what the script sends
// to the destination for it (`output`: the bus after the limiter and trim, plus the element's
// direct path). The analyser goes to the destination through a gain of 0, so that every engine
// pulls it, and is taken out afterwards.
function level(page, id, tap) {
  return page.evaluate(async ([elementId, where]) => {
    const d = window.__crossfxE2E.copies[0].debug();
    const rec = d.record(document.getElementById(elementId));
    if (!rec || !rec.route) return null;
    const ctx = d.audio.context;
    const analyser = ctx.createAnalyser();
    analyser.fftSize = 2048;
    const sink = ctx.createGain();
    sink.gain.value = 0;
    analyser.connect(sink);
    sink.connect(ctx.destination);
    const inputs = where === 'source' ? [rec.route.source] : [d.audio.bus.trim, rec.route.direct];
    for (const node of inputs) node.connect(analyser);
    const data = new Float32Array(analyser.fftSize);
    let best = 0;
    for (let i = 0; i < 12; i++) {
      await new Promise((resolve) => setTimeout(resolve, 50));
      analyser.getFloatTimeDomainData(data);
      let sum = 0;
      for (let k = 0; k < data.length; k++) sum += data[k] * data[k];
      best = Math.max(best, Math.sqrt(sum / data.length));
    }
    for (const node of inputs) node.disconnect(analyser);
    analyser.disconnect();
    sink.disconnect();
    return best > 0 ? 20 * Math.log10(best) : -999;
  }, [id, tap]);
}
async function routedInReverb(h, page, id) {
  return h.waitFor(id + ' routed, in the reverb state', async () => {
    const rec = await recordOf(page, id);
    return rec.route === 'reverb' ? rec : false;
  }, 10000);
}

module.exports = [
  {
    name: 'reverb: a context made without a gesture after audible playback runs; blob: element heard; hold; resume',
    timeoutMs: 90000,
    async run(h) {
      const page = await h.page();
      await page.goto(h.url('player', 'reverb.html'));
      await h.waitFor('the blob: source', () => page.evaluate(() => window.e2e.blobReady));
      await page.click('#play-blob');
      await h.waitFor('the blob: element playing', async () => ((await recordOf(page, 'blob')).playing ? true : false));
      h.assert(!(await debugAudio(page)).context, 'no context in Normal');
      // The click's transient activation lasts 5 s in both engines; after it only the sticky
      // activation of the audible playback is left, which is what the script counts on (§4.6).
      await h.sleep(5500);
      const transient = await page.evaluate(() => (navigator.userActivation ? navigator.userActivation.isActive : null));
      h.note('transient user activation after 5.5 s: ' + transient);
      h.assert(transient !== true, 'the click\'s transient activation has expired');

      h.crossfx.serveMode('slowed_reverb', 0.85);
      const audio = await h.waitFor('the script\'s context running', async () => {
        const a = await debugAudio(page);
        return a.state === 'running' ? a : false;
      }, 5000);
      h.note('context: ' + JSON.stringify(audio));
      const rec = await routedInReverb(h, page, 'blob');
      h.assert(rec.rate === 0.85 && rec.pitch === false, 'the rate on the routed element: ' + JSON.stringify(rec));
      const source = await level(page, 'blob', 'source');
      const output = await level(page, 'blob', 'output');
      h.note('blob: element: ' + source.toFixed(1) + ' dBFS at its source node, ' + output.toFixed(1) + ' dBFS to the destination');
      h.assert(source > HEARD_DBFS && output > HEARD_DBFS, 'the routed blob: element is heard in the graph');

      // CrossFX's own reverb engaged: the in-page wet is held, the element on its direct path.
      h.crossfx.serve({ reverb: { crossfx_engaged: true } });
      await h.waitFor('the hold (direct path) while CrossFX\'s reverb is engaged', async () => {
        const r = await recordOf(page, 'blob');
        return r.route === 'direct' ? r : false;
      }, 5000);
      h.crossfx.serve({ reverb: { crossfx_engaged: false } });
      await routedInReverb(h, page, 'blob');

      // Suspended from outside (as a device change does): the script resumes it.
      await page.evaluate(() => {
        window.e2e.states = [];
        const ctx = window.__crossfxE2E.copies[0].debug().audio.context;
        ctx.addEventListener('statechange', () => window.e2e.states.push(ctx.state));
        return ctx.suspend();
      });
      const states = await h.waitFor('the context running again', async () => {
        const s = await page.evaluate(() => window.e2e.states.slice());
        return s.indexOf('suspended') >= 0 && s[s.length - 1] === 'running' ? s : false;
      }, 5000);
      h.note('states after an outside suspend(): ' + states.join(', '));
    },
  },
  {
    name: 'reverb: MSE element heard; cross-origin without CORS left alone; CORS-mode element heard',
    timeoutMs: 90000,
    async run(h) {
      const page = await h.page();
      await page.goto(h.url('player', 'reverb.html'));
      await page.click('#prepare-mse');
      const prepared = await h.waitFor('the MSE element\'s recording', () => page.evaluate(() => (window.e2e.mseReady
        ? 'ready' : window.e2e.mseError || false)), 30000);
      h.assert(prepared === 'ready', 'the MSE source: ' + prepared);
      h.crossfx.serveMode('slowed_reverb', 0.85);
      await page.click('#play-rest');

      const mse = await routedInReverb(h, page, 'mse');
      const cors = await routedInReverb(h, page, 'cors');
      const xorigin = await h.waitFor('the cross-origin element without CORS at 0.85, not routed', async () => {
        const r = await recordOf(page, 'xorigin');
        return r.playing && r.rate === 0.85 && r.reverbNo === true && r.route === null ? r : false;
      }, 10000);
      h.note('mse ' + JSON.stringify(mse) + '; cors ' + JSON.stringify(cors) + '; xorigin ' + JSON.stringify(xorigin));
      const mseLevel = await level(page, 'mse', 'source');
      const corsLevel = await level(page, 'cors', 'source');
      h.note('at the source nodes: MSE ' + mseLevel.toFixed(1) + ' dBFS, CORS-mode ' + corsLevel.toFixed(1) + ' dBFS');
      h.assert(mseLevel > HEARD_DBFS, 'the routed MSE (blob:) element is heard in the graph');
      h.assert(corsLevel > HEARD_DBFS, 'the routed CORS-mode element is heard in the graph');
      const audio = await debugAudio(page);
      h.assert(audio.routed === 2, 'exactly the MSE and the CORS-mode element routed: ' + JSON.stringify(audio));
    },
  },
];
