// SPDX-License-Identifier: AGPL-3.0-or-later
// The end-to-end tests' local web server (design 1.1.0 item 3.10 §8.2, WP10). One plain
// `node:http` server on 127.0.0.1, on a port the system picks (port 0: never one of CrossFX's
// candidates 27463, 21463, 23463 and 25463, design §8.1). The browsers reach it under two names,
// `player.crossfx.test` (the pages) and `cdn.crossfx.test` (a second origin for the cross-origin
// cases), which run-e2e.js maps to 127.0.0.1 in each engine.
//
// It serves:
// - the test pages of `pages/`, with `{PORT}` replaced by the port;
// - a generated tone (`/tone.wav`, and `/cors/tone.wav` with `Access-Control-Allow-Origin: *`),
//   with byte ranges, as the engines' media stacks ask for them;
// - the script's template, the in-house harness and fakes, and the calibration page's script, for
//   the calibration page (`/browser/...`);
// - a fake CrossFX behind the GM shim (`/__crossfx/<port>/v1/<hello|state>?...`). The script's
//   requests name `http://127.0.0.1:27463/...` as always; the shim in the page (gm-shim.js) turns
//   each into a same-origin request here, so nothing ever connects to a candidate port. It answers
//   like the real server (design §2.2-2.3): the key checked, the proof header, 204 for an
//   unchanged version, and the state the test serves. Only 27463 is "up"; the others refuse.
'use strict';

const http = require('node:http');
const fs = require('node:fs');
const path = require('node:path');

// The test values of the in-house fakes (assets/browser/tests/fakes.js).
const KEY = '0123456789abcdef0123456789abcdef';
const PROOF = 'fedcba9876543210fedcba9876543210';
const EVENTS = 'a1b2c3d4e5f60718';
const INSTANCE = '1a2b3c4d5e6f7081';
const PORTS = [27463, 21463, 23463, 25463];
const LIVE_PORT = 27463;

// The served reverb at the default tuning, as `ReverbParams::new` rounds it for the wire
// (crates/crossfx-app/src/browser/api.rs, crates/crossfx-core/src/reverb.rs): wet −7 / −4 /
// −0.25 dB and RT60 2.19 / 2.64 / 3.46 s at 10 / 50 / 100 %; pre-delay 25 ms, high-pass 180 Hz,
// damping 9198 Hz at every strength.
const REVERB_AT = {
  10: { algorithm: 'hall', strength: 10, pre_ms: 25, hp_hz: 180, lp_hz: 20000, damp_hz: 9198, rt60_s: 2.19,
    wet_db: -7, stereo_width: 1 },
  50: { algorithm: 'hall', strength: 50, pre_ms: 25, hp_hz: 180, lp_hz: 20000, damp_hz: 9198, rt60_s: 2.64,
    wet_db: -4, stereo_width: 1 },
  100: { algorithm: 'hall', strength: 100, pre_ms: 25, hp_hz: 180, lp_hz: 20000, damp_hz: 9198, rt60_s: 3.46,
    wet_db: -0.25, stereo_width: 1 },
};

const here = __dirname;
const browserDir = path.join(here, '..');

// A 60 s, 440 Hz tone at about −10 dBFS peak, 22.05 kHz mono 16-bit PCM: long enough to count
// as music (the script leaves anything under 10 s alone) and playable in every engine.
function makeWav() {
  const rate = 22050;
  const seconds = 60;
  const frames = rate * seconds;
  const data = Buffer.alloc(frames * 2);
  for (let n = 0; n < frames; n++) {
    data.writeInt16LE(Math.round(0.3 * 32767 * Math.sin(2 * Math.PI * 440 * n / rate)), n * 2);
  }
  const header = Buffer.alloc(44);
  header.write('RIFF', 0, 'ascii');
  header.writeUInt32LE(36 + data.length, 4);
  header.write('WAVE', 8, 'ascii');
  header.write('fmt ', 12, 'ascii');
  header.writeUInt32LE(16, 16);
  header.writeUInt16LE(1, 20);          // PCM
  header.writeUInt16LE(1, 22);          // mono
  header.writeUInt32LE(rate, 24);
  header.writeUInt32LE(rate * 2, 28);   // bytes per second
  header.writeUInt16LE(2, 32);          // block align
  header.writeUInt16LE(16, 34);         // bits per sample
  header.write('data', 36, 'ascii');
  header.writeUInt32LE(data.length, 40);
  return Buffer.concat([header, data]);
}

// SipHash-2-4 of a site's name under PROOF's 16 bytes, as the script sends it (R-6): the plain
// 64-bit form, so that the script's 32-bit one is checked against another.
function sitePrint(name) {
  const mask = 0xffffffffffffffffn;
  const rot = (x, n) => ((x << n) | (x >> (64n - n))) & mask;
  const key = Buffer.from(PROOF, 'hex');
  const k0 = key.readBigUInt64LE(0);
  const k1 = key.readBigUInt64LE(8);
  const v = [k0 ^ 0x736f6d6570736575n, k1 ^ 0x646f72616e646f6dn, k0 ^ 0x6c7967656e657261n, k1 ^ 0x7465646279746573n];
  const round = () => {
    v[0] = (v[0] + v[1]) & mask;
    v[1] = rot(v[1], 13n) ^ v[0];
    v[0] = rot(v[0], 32n);
    v[2] = (v[2] + v[3]) & mask;
    v[3] = rot(v[3], 16n) ^ v[2];
    v[0] = (v[0] + v[3]) & mask;
    v[3] = rot(v[3], 21n) ^ v[0];
    v[2] = (v[2] + v[1]) & mask;
    v[1] = rot(v[1], 17n) ^ v[2];
    v[2] = rot(v[2], 32n);
  };
  const text = Buffer.from(name, 'ascii');
  const data = Buffer.alloc((Math.floor(text.length / 8) + 1) * 8);
  text.copy(data);
  data[data.length - 1] = text.length & 255;
  for (let at = 0; at < data.length; at += 8) {
    const block = data.readBigUInt64LE(at);
    v[3] ^= block;
    round();
    round();
    v[0] ^= block;
  }
  v[2] ^= 0xffn;
  for (let i = 0; i < 4; i++) round();
  return (v[0] ^ v[1] ^ v[2] ^ v[3]).toString(16).padStart(16, '0');
}

// The fake CrossFX's state, as `/v1/state` serves it (design §2.3). `serve()` changes it the way
// the application does: every change is a new version, a new mode also a new `mode_since`.
function FakeCrossfx() {
  this.reset();
}
FakeCrossfx.prototype.reset = function () {
  const version = this.state ? this.state.version + 1 : 1;
  this.state = {
    instance: INSTANCE,
    version: version,
    mode_since: version,
    mode: 'original',
    rate: null,
    preserves_pitch: false,
    poll_ms: 250,
  };
  this.queries = [];
  this.siteRules = [];
};
// The site rules (R-6): `{ 'cdn.crossfx.test': { mode: 'speed', rate: 1.5 }, ... }`; none of them
// ends `rules`.
FakeCrossfx.prototype.serveRules = function (rules) {
  this.siteRules = Object.keys(rules).map((site) => ({ print: sitePrint(site), answer: rules[site] }));
  if (this.siteRules.length > 0) this.state.rules = true;
  else delete this.state.rules;
  this.state.version++;
  this.state.mode_since = this.state.version;
};
FakeCrossfx.prototype.ruleFor = function (query) {
  for (const print of ((query.u || '') + (query.y || '')).match(/.{16}/g) || []) {
    const rule = this.siteRules.find((r) => r.print === print);
    if (rule) return Object.assign({ rule: true }, rule.answer);
  }
  return {};
};
// `changes`: mode, rate, preserves_pitch, poll_ms, and `reverb` (an object merged into the
// served one, starting from the 50 % values; null drops it).
FakeCrossfx.prototype.serve = function (changes) {
  const state = this.state;
  for (const name of Object.keys(changes)) {
    if (name === 'reverb') {
      if (changes.reverb === null) {
        delete state.reverb;
      } else {
        state.reverb = Object.assign({}, REVERB_AT[50], { crossfx_available: true, crossfx_engaged: false },
          state.reverb || {}, changes.reverb);
      }
    } else {
      state[name] = changes[name];
    }
  }
  state.version++;
  if (changes.mode !== undefined) state.mode_since = state.version;
};
// The modes as the application serves them: a rate in Slowed, Speed and Slowed + Reverb, a reverb
// only in Slowed + Reverb, nothing in Normal.
FakeCrossfx.prototype.serveMode = function (mode, rate, reverb) {
  if (mode === 'original') this.serve({ mode: mode, rate: null, reverb: null });
  else if (mode === 'slowed_reverb') this.serve({ mode: mode, rate: rate || 0.85, reverb: reverb || {} });
  else this.serve({ mode: mode, rate: rate || (mode === 'speed' ? 1.25 : 0.85), reverb: null });
};
FakeCrossfx.prototype.answer = function (host, port, apiPath, query, key) {
  const parsed = {};
  for (const [name, value] of new URLSearchParams(query)) parsed[name] = value;
  this.queries.push({ host: host, port: port, path: apiPath, query: parsed });
  if (port !== LIVE_PORT) return { refused: true };
  if (key !== KEY) return { status: 404, headers: {}, body: '' };
  const proof = { 'X-CrossFX-Proof': PROOF, 'Cache-Control': 'no-store' };
  if (apiPath === '/v1/hello') {
    return { status: 200, headers: proof, body: JSON.stringify({ app: 'CrossFX', version: '1.1.0', api: 1, script: 1,
      instance: this.state.instance }) };
  }
  if (apiPath !== '/v1/state') return { status: 404, headers: {}, body: '' };
  // No `sites` are served: the configuration's lists stay in force (`k` is 0).
  if (parsed.i === this.state.instance && parsed.v === String(this.state.version) && parsed.k === '0') {
    return { status: 204, headers: proof, body: '' };
  }
  const body = Object.assign({ app: 'CrossFX', api: 1 }, this.state, this.ruleFor(parsed));
  return { status: 200, headers: Object.assign({ 'Content-Type': 'application/json' }, proof), body: JSON.stringify(body) };
};
// The state queries one frame sent, by host (`player.crossfx.test` or `cdn.crossfx.test`).
FakeCrossfx.prototype.stateQueries = function (host) {
  return this.queries.filter((q) => q.path === '/v1/state' && (!host || q.host === host)).map((q) => q.query);
};

const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.in': 'text/javascript; charset=utf-8',
};
// The files the calibration page loads, by their path on the server.
const FILES = {
  '/browser/crossfx.user.js.in': path.join(browserDir, 'crossfx.user.js.in'),
  '/browser/tests/harness.js': path.join(browserDir, 'tests', 'harness.js'),
  '/browser/tests/fakes.js': path.join(browserDir, 'tests', 'fakes.js'),
  '/browser/e2e/calibration.page.js': path.join(here, 'calibration.page.js'),
};

// The headers a page has besides the common ones. badge.html has the strictest policy a site with
// a player can have: no style and no markup from a string, by any way (R-8). `connect-src` is for
// the GM shim, whose requests a manager would make outside the page.
const PAGE_HEADERS = {
  'badge.html': { 'Content-Security-Policy': "default-src 'none'; media-src *; connect-src 'self'; "
    + "script-src 'nonce-e2e'; require-trusted-types-for 'script'" },
};

function sendMedia(req, res, body, extra) {
  const headers = Object.assign({ 'Content-Type': 'audio/wav', 'Accept-Ranges': 'bytes', 'Cache-Control': 'no-store' },
    extra);
  const range = /^bytes=(\d*)-(\d*)$/.exec(req.headers.range || '');
  if (range && (range[1] !== '' || range[2] !== '')) {
    let start;
    let end;
    if (range[1] === '') {
      start = Math.max(0, body.length - Number(range[2]));
      end = body.length - 1;
    } else {
      start = Number(range[1]);
      end = range[2] === '' ? body.length - 1 : Math.min(Number(range[2]), body.length - 1);
    }
    if (start >= body.length || start > end) {
      res.writeHead(416, Object.assign(headers, { 'Content-Range': 'bytes */' + body.length }));
      res.end();
      return;
    }
    res.writeHead(206, Object.assign(headers, { 'Content-Range': 'bytes ' + start + '-' + end + '/' + body.length,
      'Content-Length': end - start + 1 }));
    res.end(req.method === 'HEAD' ? undefined : body.subarray(start, end + 1));
    return;
  }
  res.writeHead(200, Object.assign(headers, { 'Content-Length': body.length }));
  res.end(req.method === 'HEAD' ? undefined : body);
}

// Starts the server; resolves to { port, crossfx, origin(host), close() }.
function startServer() {
  const wav = makeWav();
  const crossfx = new FakeCrossfx();
  let port = 0;
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://localhost');
    const host = String(req.headers.host || '').replace(/:\d+$/, '');
    const api = /^\/__crossfx\/(\d+)(\/v1\/[a-z]+)$/.exec(url.pathname);
    if (api) {
      const answer = crossfx.answer(host, Number(api[1]), api[2], url.search, req.headers['x-crossfx-key']);
      if (answer.refused) {
        // The shim turns this into the manager's onerror: a port where nothing listens.
        res.writeHead(502, { 'X-E2E-Refused': '1', 'Cache-Control': 'no-store' });
        res.end();
        return;
      }
      res.writeHead(answer.status, answer.headers);
      res.end(answer.body);
      return;
    }
    if (url.pathname === '/tone.wav') {
      sendMedia(req, res, wav, {});
      return;
    }
    if (url.pathname === '/cors/tone.wav') {
      sendMedia(req, res, wav, { 'Access-Control-Allow-Origin': '*' });
      return;
    }
    const page = /^\/([a-z-]+\.html)$/.exec(url.pathname);
    let file = FILES[url.pathname];
    if (page) file = path.join(here, 'pages', page[1]);
    if (!file || !fs.existsSync(file)) {
      res.writeHead(404, { 'Content-Type': 'text/plain' });
      res.end('not found');
      return;
    }
    let text = fs.readFileSync(file, 'utf8');
    if (page) text = text.split('{PORT}').join(String(port));
    res.writeHead(200, Object.assign({ 'Content-Type': TYPES[path.extname(file)] || 'text/plain',
      'Cache-Control': 'no-store' }, page ? PAGE_HEADERS[page[1]] : {}));
    res.end(text);
  });
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      port = server.address().port;
      resolve({
        port: port,
        crossfx: crossfx,
        origin: (name) => 'http://' + name + '.crossfx.test:' + port,
        close: () => new Promise((done) => {
          server.close(() => done());
          server.closeAllConnections();
        }),
      });
    });
  });
}

module.exports = { startServer, sitePrint, KEY, PROOF, EVENTS, PORTS, LIVE_PORT, REVERB_AT };
