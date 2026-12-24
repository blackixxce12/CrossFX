// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-page reverb in real engines (design 1.1.0 item 3.10 §4.6 and §8.2, WP10): a context made
// without a gesture after audible playback runs (the engines at their default autoplay policy);
// a blob: element and an MSE element routed into Web Audio are heard there; a cross-origin
// element without CORS is left alone, one in CORS mode is routed and heard; `crossfx_engaged`
// holds the in-page wet; a context suspended from outside is resumed; the reverb in Normal and in
// Speed (`reverb_on`, 1.3.0).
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
// to the destination for it (`output`: the bus after the limiter, trim and ceiling, plus the element's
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
    const inputs = where === 'source' ? [rec.route.source] : [d.audio.bus.ceiling, rec.route.direct];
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
      // The page's own reports (reverb.html, watchBlob): from the click until the script's
      // context runs, nothing is evaluated in the page. Playwright runs page.evaluate() with a
      // user gesture (CI's first run read isActive true 5.5 s after the click, through the very
      // evaluate that read it), and a probe there would give the page the transient activation
      // whose absence this case is about.
      const reports = [];
      page.on('console', (message) => {
        const text = message.text();
        if (text.startsWith('e2e-watch ')) reports.push(JSON.parse(text.slice('e2e-watch '.length)));
      });
      const latest = () => (reports.length > 0 ? reports[reports.length - 1] : null);
      await page.goto(h.url('player', 'reverb.html'));
      await h.waitFor('the blob: source', () => page.evaluate(() => window.e2e.blobReady));
      await page.click('#play-blob');
      // The click's transient activation lasts about 5 s in both engines; after it only the
      // sticky activation of the audible playback is left, which is what the script counts on
      // (§4.6). Waited for as the page reports it, not slept.
      const expired = await h.waitFor('the blob: element playing and the click\'s transient activation expired', () => {
        const r = latest();
        return r !== null && r.playing && r.active === false ? r : false;
      }, 15000);
      const from = reports.length - 1;
      h.note('transient user activation gone ' + expired.ms + ' ms after the click: ' + JSON.stringify(expired));
      h.assert(expired.sticky === true, 'the sticky activation of the click is there');
      h.assert(expired.context === false, 'no context in Normal');

      h.crossfx.serveMode('slowed_reverb', 0.85);
      const running = await h.waitFor('the script\'s context running', () => {
        for (let i = from; i < reports.length; i++) if (reports[i].state === 'running') return reports[i];
        return false;
      }, 5000);
      const between = reports.slice(from, reports.indexOf(running) + 1);
      h.note('from the expiry to the context running: ' + between.map((r) => JSON.stringify(r)).join(' '));
      h.assert(between.every((r) => r.active === false),
        'no transient activation from the expiry until the context ran: ' + JSON.stringify(between));
      // Only now may the test evaluate in the page again.
      const audio = await debugAudio(page);
      h.note('context: ' + JSON.stringify(audio));
      h.assert(audio.state === 'running', 'the context still runs: ' + JSON.stringify(audio));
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
    name: 'reverb: a custom type builds its graph; leaving Slowed + Reverb while playing returns to the direct path',
    timeoutMs: 90000,
    async run(h) {
      const page = await h.page();
      await page.goto(h.url('player', 'reverb.html'));
      await h.waitFor('the blob: source', () => page.evaluate(() => window.e2e.blobReady));
      await page.click('#play-blob');
      const custom = {
        algorithm: 'cathedral', strength: 50, pre_ms: 65, hp_hz: 120, lp_hz: 10500,
        damp_hz: 5200, rt60_s: 4.5, wet_db: -4, stereo_width: 1.25,
      };
      h.crossfx.serveMode('slowed_reverb', 0.85, custom);
      const rec = await routedInReverb(h, page, 'blob');
      h.assert(rec.rate === 0.85 && rec.pitch === false, 'the custom type routes at Slowed + Reverb: ' + JSON.stringify(rec));
      const graph = await page.evaluate(() => {
        const a = window.__crossfxE2E.copies[0].debug().audio;
        const bus = a.bus;
        const last = bus.convolvers[bus.convolvers.length - 1];
        return { alg: last.alg, rt60: last.rt60, lp: bus.lp !== null, lpHz: bus.lpHz,
          width: bus.width !== null, stereoWidth: bus.stereoWidth, builds: a.builds, state: a.state };
      });
      h.note('custom Cathedral graph: ' + JSON.stringify(graph));
      h.assert(graph.alg === 'cathedral', 'the in-page impulse is Cathedral: ' + JSON.stringify(graph));
      h.assert(Math.abs(graph.rt60 - 4.5) < 0.03, 'the tail length follows rt60_s: ' + JSON.stringify(graph));
      h.assert(graph.lp && Math.abs(graph.lpHz - 10500) < 1, 'the low-pass is in the graph: ' + JSON.stringify(graph));
      h.assert(graph.width && Math.abs(graph.stereoWidth - 1.25) < 0.01, 'the width matrix is in the graph: ' + JSON.stringify(graph));
      h.assert(graph.state === 'running' && graph.builds >= 1, 'the context runs with the custom impulse');
      const before = await level(page, 'blob', 'output');
      h.assert(before > HEARD_DBFS, 'the custom-type element is heard: ' + before.toFixed(1) + ' dBFS');

      // Leaving Slowed + Reverb while the element keeps playing: back to the direct path, no wet,
      // still heard, at Slowed's rate (the rate is not reset to Normal by leaving the reverb).
      h.crossfx.serveMode('slowed');
      const direct = await h.waitFor('the direct path after leaving Slowed + Reverb', async () => {
        const r = await recordOf(page, 'blob');
        return r.route === 'direct' ? r : false;
      }, 5000);
      h.assert(direct.rate === 0.85 && direct.pitch === false, 'the Slowed rate stays: ' + JSON.stringify(direct));
      const after = await level(page, 'blob', 'output');
      h.assert(after > HEARD_DBFS, 'still heard after leaving the reverb mode: ' + after.toFixed(1) + ' dBFS');
      const audio = await debugAudio(page);
      h.assert(audio.state === 'running' && !audio.broken, 'the context is still healthy: ' + JSON.stringify(audio));

      // Normal while playing too: direct path and the page's rate back, context healthy.
      h.crossfx.serveMode('original');
      const normal = await h.waitFor('Normal while playing', async () => {
        const r = await recordOf(page, 'blob');
        return r.route === 'direct' && r.rate === 1 ? r : false;
      }, 5000);
      h.assert(normal.playing, 'the element keeps playing at Normal: ' + JSON.stringify(normal));
      const normalLevel = await level(page, 'blob', 'output');
      h.assert(normalLevel > HEARD_DBFS, 'heard at Normal: ' + normalLevel.toFixed(1) + ' dBFS');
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
  {
    // R-11: `reverb_on` in Normal. The rate and the pitch flag stay the page's, to the end.
    name: 'reverb: in Normal an MSE element is reverbed and heard, at the rate the page gave it',
    timeoutMs: 90000,
    async run(h) {
      const page = await h.page();
      await page.goto(h.url('player', 'reverb.html'));
      await page.click('#prepare-mse');
      const prepared = await h.waitFor('the MSE element\'s recording', () => page.evaluate(() => (window.e2e.mseReady
        ? 'ready' : window.e2e.mseError || false)), 30000);
      h.assert(prepared === 'ready', 'the MSE source: ' + prepared);
      // The page's own rate, and a count of the changes to it from here on.
      await page.evaluate(() => {
        const el = document.getElementById('mse');
        el.playbackRate = 0.75;
        el.preservesPitch = false;
        window.e2e.rateChanges = 0;
        setTimeout(() => el.addEventListener('ratechange', () => window.e2e.rateChanges++), 100);
      });
      h.crossfx.serve({ mode: 'original', rate: null, preserves_pitch: true, reverb_on: true, reverb: {} });
      await page.click('#play-rest');
      const own = (r) => r.rate === 0.75 && r.pitch === false;
      const rec = await routedInReverb(h, page, 'mse');
      h.assert(own(rec), 'the page\'s own rate and pitch flag: ' + JSON.stringify(rec));
      const output = await level(page, 'mse', 'output');
      h.note('in Normal: ' + output.toFixed(1) + ' dBFS to the destination');
      h.assert(output > HEARD_DBFS, 'the reverbed element is heard: ' + output.toFixed(1) + ' dBFS');
      const queries = h.crossfx.stateQueries('player.crossfx.test');
      h.assert(queries.some((q) => q.r !== '0'), 'reported as reverbed: ' + JSON.stringify(queries.slice(-1)));

      // Speed with the reverb, then plain Normal: the direct path, and the page's own values.
      h.crossfx.serve({ mode: 'speed', rate: 1.25, preserves_pitch: false, reverb_on: true });
      await h.waitFor('Speed with the reverb', async () => {
        const r = await recordOf(page, 'mse');
        return r.rate === 1.25 && r.route === 'reverb' ? r : false;
      }, 5000);
      h.crossfx.serve({ mode: 'original', rate: null, preserves_pitch: true, reverb_on: false, reverb: null });
      const normal = await h.waitFor('Normal without the reverb', async () => {
        const r = await recordOf(page, 'mse');
        return r.route === 'direct' && own(r) ? r : false;
      }, 5000);
      h.note('back in Normal: ' + JSON.stringify(normal) + ', rate changes '
        + await page.evaluate(() => window.e2e.rateChanges));
      h.assert(await page.evaluate(() => window.e2e.rateChanges) === 2,
        'the rate changed into Speed and back, never in Normal');
    },
  },
];
