// SPDX-License-Identifier: AGPL-3.0-or-later
// Runs the browser script's tests under Node (design §8.2):
//   node assets/browser/tests/run-node.js
// It loads the unfilled template, harness.js, fakes.js and every *.test.js of this directory,
// in name order, into one `vm` context, as classic scripts in the order a browser page would
// load them, runs the tests and sets the exit code. Only this runner uses Node's modules; the
// test files stay plain JavaScript. The context gets nothing from Node: no timers, no console,
// no GM_* functions, so the template's bootstrap stays inert there as it must.
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const here = __dirname;
const template = path.join(here, '..', 'crossfx.user.js.in');
const context = vm.createContext({});

function load(file) {
  vm.runInContext(fs.readFileSync(file, 'utf8'), context, { filename: file });
}

// The template's own text, for the tests that read the metadata and grep the code. A browser
// page has no such global; those tests then say so and pass nothing.
context.CROSSFX_TEMPLATE_SOURCE = fs.readFileSync(template, 'utf8');
// The landing page's own script (page.test.js): run once per simulated page load in a context of
// its own, whose globals are the fake window the test hands over. A browser page has no such
// global; page.test.js then says so and passes nothing.
const pageJs = path.join(here, '..', 'page.js');
const pageJsSource = fs.readFileSync(pageJs, 'utf8');
context.CROSSFX_RUN_PAGE_JS = function (globals) {
  vm.runInContext(pageJsSource, vm.createContext(globals), { filename: pageJs });
};
load(template);
load(path.join(here, 'harness.js'));
load(path.join(here, 'fakes.js'));
const files = fs.readdirSync(here).filter((name) => name.endsWith('.test.js')).sort();
for (const name of files) load(path.join(here, name));

const lines = [];
vm.runInContext('runAllTests', context)((line) => {
  lines.push(line);
  process.stdout.write(line + '\n');
}).then((result) => {
  process.stdout.write('files: ' + files.length + '\n');
  if (result.failed > 0 || result.total === 0) process.exitCode = 1;
}, (error) => {
  process.stderr.write(String(error && error.stack ? error.stack : error) + '\n');
  process.exitCode = 1;
});
