// SPDX-License-Identifier: AGPL-3.0-or-later
// The in-house test harness of design §8.2: test(), assert() and a runner, in plain JavaScript
// with no imports and no modules, so that the same files run under Node (run-node.js) and in a
// browser page. A test may return a promise; the runner waits for it.

var CROSSFX_TESTS = [];

function test(name, fn) {
  CROSSFX_TESTS.push({ name: name, fn: fn });
}

function AssertionFailed(message) {
  this.message = message;
}

function assert(condition, message) {
  if (!condition) throw new AssertionFailed(message || 'assertion failed');
}

assert.equal = function (actual, expected, message) {
  if (actual !== expected && !(actual !== actual && expected !== expected)) {
    throw new AssertionFailed((message ? message + ': ' : '') + 'expected ' + JSON.stringify(expected)
      + ', got ' + JSON.stringify(actual));
  }
};

assert.deepEqual = function (actual, expected, message) {
  var a = JSON.stringify(actual);
  var b = JSON.stringify(expected);
  if (a !== b) throw new AssertionFailed((message ? message + ': ' : '') + 'expected ' + b + ', got ' + a);
};

assert.throws = function (fn, message) {
  var threw = false;
  try {
    fn();
  } catch (e) {
    threw = true;
  }
  if (!threw) throw new AssertionFailed(message || 'expected an exception');
};

// Runs every registered test in order; `report(line)` receives one line per test and a summary.
// Resolves to { passed, failed, total, failures }.
function runAllTests(report) {
  var passed = 0;
  var failed = 0;
  var failures = [];
  var index = 0;
  function describe(error) {
    if (error instanceof AssertionFailed) return error.message;
    if (error && error.stack) return String(error.stack);
    return String(error);
  }
  function finish() {
    report('cases: ' + CROSSFX_TESTS.length + ', passed: ' + passed + ', failed: ' + failed);
    return { passed: passed, failed: failed, total: CROSSFX_TESTS.length, failures: failures };
  }
  function next() {
    if (index >= CROSSFX_TESTS.length) return Promise.resolve(finish());
    var current = CROSSFX_TESTS[index++];
    var outcome;
    try {
      outcome = current.fn();
    } catch (e) {
      failed++;
      failures.push(current.name);
      report('FAIL ' + current.name + '\n     ' + describe(e));
      return next();
    }
    return Promise.resolve(outcome).then(function () {
      passed++;
      report('ok   ' + current.name);
      return next();
    }, function (e) {
      failed++;
      failures.push(current.name);
      report('FAIL ' + current.name + '\n     ' + describe(e));
      return next();
    });
  }
  return next();
}
