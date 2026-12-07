// SPDX-License-Identifier: AGPL-3.0-or-later
// What the end-to-end tests put into every frame before any page script (design 1.1.0 item 3.10
// §8.2, WP10): the GM shim (gm-shim.js), then copies of the script, as one init script.
//
// The script under test is the unfilled template (assets/browser/crossfx.user.js.in). Each copy
// is wrapped in a function, as a manager wraps a script, whose parameters are the shim's
// functions under the managers' names. The template's own bootstrap then finds the managers'
// functions but no configuration ("{CONFIG}" does not parse) and stays inert, and the wrapper
// calls the template's crossfxBootstrap() itself with the test configuration, exactly as that
// bootstrap would with a filled one, keeping what it returns in window.__crossfxE2E.copies for
// the tests' debug() reads. The filling itself is tested by
// crates/crossfx-app/tests/browser_script.rs.
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { KEY, PROOF, EVENTS, PORTS } = require('./server.js');

const here = __dirname;
const TEMPLATE = fs.readFileSync(path.join(here, '..', 'crossfx.user.js.in'), 'utf8');
const SHIM = fs.readFileSync(path.join(here, 'gm-shim.js'), 'utf8');

// The test hosts are on the hook list (so the play() and attachShadow() hooks are in place, as on
// Spotify), and on no guard or skip list. Hosts that are IP addresses or single labels cannot be
// on a list (§2.1.2), hence the `*.crossfx.test` names.
function testConfig(overrides) {
  return Object.assign({
    key: KEY,
    proof: PROOF,
    events: EVENTS,
    ports: PORTS.slice(),
    script_rev: 1,
    sites: { hook: ['crossfx.test'], guard: [], skip: [] },
  }, overrides || {});
}

// What Tampermonkey and Violentmonkey give scripts on Chromium under Firefox's name (b2): a plain
// define on the target, counted in window.__crossfxE2E.standInCalls.
const STAND_IN = '(function (fn, target, options) {'
  + ' window.__crossfxE2E.standInCalls = (window.__crossfxE2E.standInCalls || 0) + 1;'
  + ' if (options && options.defineAs) Object.defineProperty(target, options.defineAs,'
  + ' { value: fn, writable: true, enumerable: true, configurable: true });'
  + ' return fn; })';

// One init script: the shim, then `copies` copies of the script. One script rather than several,
// because Playwright does not define the order in which several run. `options.standIn`: the copies
// get a manager's own exportFunction.
function initScript(copies, config, options) {
  const configJson = JSON.stringify(JSON.stringify(config));
  const exportFunction = options && options.standIn ? STAND_IN : 'undefined';
  let text = SHIM + '\n';
  for (let i = 0; i < copies; i++) {
    text += '(function (GM_xmlhttpRequest, GM_getValue, GM_setValue, GM_info) {\n'
      + TEMPLATE
      + '\n;window.__crossfxE2E.copies.push(crossfxBootstrap({ xhr: GM_xmlhttpRequest, getValue: GM_getValue,'
      + ' setValue: GM_setValue, info: GM_info, win: window, page: window, exportFunction: ' + exportFunction
      + ', configJson: ' + configJson + ' }));\n'
      + '})(window.__crossfxE2E.gm.xhr, window.__crossfxE2E.gm.getValue, window.__crossfxE2E.gm.setValue,'
      + ' window.__crossfxE2E.gm.info);\n';
  }
  return text + '//# sourceURL=crossfx-e2e-init.js\n';
}

module.exports = { initScript, testConfig };
