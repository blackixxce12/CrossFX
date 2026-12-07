// SPDX-License-Identifier: AGPL-3.0-or-later
// The browser script's end-to-end tests in real engines (design 1.1.0 item 3.10 §8.2, WP10; the
// owner's answer 9.14): Playwright's Chromium and Firefox, headless, in CI only
// (.github/workflows/ci.yml, job `browser-e2e`). Playwright and its browsers are installed on the
// GitHub runner at the version package.json pins exactly; nothing here is meant to be installed
// on a developer's PC, and the in-house suite (assets/browser/tests, run-node.js) stays the local
// gate.
//
//   node assets/browser/e2e/run-e2e.js            # both engines
//   CROSSFX_E2E_BROWSERS=firefox node assets/browser/e2e/run-e2e.js
//
// It starts the local server (server.js, port 0), launches each engine, and runs every case of
// the `*.e2e.js` files of this directory, in name order, each in a fresh browser context. A case
// is `{ name, run(h), timeoutMs }`; `h` is made by helpers() below. Output: one line per case and
// engine (`ok` or `FAIL`, with the case's own measurements indented under it), then
// `cases: N, passed: P, failed: F`. The exit code is 1 on any failure or when nothing ran.
//
// Each page gets the GM shim and copies of the script before any page script (inject.js says
// how); the calibration page gets neither (calibration.page.js).
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { startServer } = require('./server.js');

let playwright;
try {
  playwright = require('playwright');
} catch (error) {
  process.stderr.write('Playwright is not installed next to this file (assets/browser/e2e/node_modules).\n'
    + 'These tests run in CI; see docs/1.1.0-speed-modes.md, "Tests".\n');
  process.exit(1);
}

const { initScript, testConfig } = require('./inject.js');

const here = __dirname;

// Each engine with the default autoplay policy stated (design §8.2: a context made without a
// gesture is tested under it) and the test names resolved to 127.0.0.1. Chromium's
// `--mute-audio`, which Playwright adds in headless mode, is left out so that the engines play to
// the runner's null sink as a desktop plays to a device; the analysers read the graph either way.
function launchOptions(engine) {
  if (engine === 'chromium') {
    return {
      headless: true,
      ignoreDefaultArgs: ['--mute-audio'],
      args: [
        '--host-resolver-rules=MAP *.crossfx.test 127.0.0.1',
        '--autoplay-policy=document-user-activation-required',
        // No --disable-features here: Playwright passes its own list (HttpsUpgrades among them),
        // and a second switch could replace it rather than add to it (review ub12).
      ],
    };
  }
  return {
    headless: true,
    firefoxUserPrefs: {
      'network.dns.forceResolve': '127.0.0.1',
      'dom.security.https_first': false,
      // Firefox's shipped defaults, stated: audible autoplay blocked until the document has had a
      // user gesture (sticky activation).
      'media.autoplay.default': 1,
      'media.autoplay.blocking_policy': 0,
    },
  };
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function AssertionFailed(message) {
  this.message = message;
}

// What a case gets: the engine, the fake CrossFX, pages with the script, waits and asserts, and
// `note()` for the measurements printed under its result line.
function helpers(browser, engine, server) {
  const contexts = [];
  const h = {
    engine: engine,
    crossfx: server.crossfx,
    notes: [],
    url: (host, file) => server.origin(host) + '/' + file,
    note: (line) => h.notes.push(line),
    async page(options) {
      options = options || {};
      const context = await browser.newContext();
      contexts.push(context);
      const copies = options.copies === undefined ? 1 : options.copies;
      if (copies > 0) await context.addInitScript({ content: initScript(copies, testConfig(options.config), options) });
      const page = await context.newPage();
      page.on('pageerror', (error) => h.notes.push('page error: ' + error.message));
      return page;
    },
    assert(condition, message) {
      if (!condition) throw new AssertionFailed(message || 'assertion failed');
    },
    // Polls `probe()` (an async function) until it returns a truthy value; fails with `what` and
    // the last value after `ms`.
    async waitFor(what, probe, ms) {
      const until = Date.now() + (ms || 8000);
      let last;
      for (;;) {
        last = await probe();
        if (last) return last;
        if (Date.now() > until) throw new AssertionFailed('timed out waiting for ' + what + '; last: ' + JSON.stringify(last));
        await sleep(100);
      }
    },
    sleep: sleep,
    async close() {
      for (const context of contexts) await context.close().catch(() => {});
    },
  };
  return h;
}

function withTimeout(promise, ms, name) {
  let timer;
  const timeout = new Promise((resolve, reject) => {
    timer = setTimeout(() => reject(new AssertionFailed('the case took longer than ' + ms + ' ms: ' + name)), ms);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

function describe(error) {
  if (error instanceof AssertionFailed) return error.message;
  return String(error && error.stack ? error.stack : error);
}

async function main() {
  const engines = (process.env.CROSSFX_E2E_BROWSERS || 'chromium,firefox').split(',').map((s) => s.trim())
    .filter(Boolean);
  const files = fs.readdirSync(here).filter((name) => name.endsWith('.e2e.js')).sort();
  const cases = [];
  for (const file of files) {
    for (const entry of require(path.join(here, file))) cases.push(Object.assign({ file: file }, entry));
  }
  const version = JSON.parse(fs.readFileSync(path.join(path.dirname(require.resolve('playwright')), 'package.json'), 'utf8'))
    .version;
  process.stdout.write('playwright ' + version + ', files: ' + files.length
    + ', cases per engine: ' + cases.length + '\n');
  const server = await startServer();
  let passed = 0;
  let failed = 0;
  try {
    for (const engine of engines) {
      const browser = await playwright[engine].launch(launchOptions(engine));
      process.stdout.write(engine + ' ' + browser.version() + '\n');
      try {
        for (const entry of cases) {
          server.crossfx.reset();
          const h = helpers(browser, engine, server);
          try {
            await withTimeout(entry.run(h), entry.timeoutMs || 60000, entry.name);
            passed++;
            process.stdout.write('ok   ' + engine + ': ' + entry.name + '\n');
          } catch (error) {
            failed++;
            process.stdout.write('FAIL ' + engine + ': ' + entry.name + '\n     ' + describe(error) + '\n');
          } finally {
            for (const line of h.notes) process.stdout.write('     ' + line + '\n');
            await h.close();
          }
        }
      } finally {
        await browser.close();
      }
    }
  } finally {
    await server.close();
  }
  process.stdout.write('cases: ' + (passed + failed) + ', passed: ' + passed + ', failed: ' + failed + '\n');
  if (failed > 0 || passed === 0) process.exitCode = 1;
}

main().catch((error) => {
  process.stderr.write(describe(error) + '\n');
  process.exitCode = 1;
});
