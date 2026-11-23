// SPDX-License-Identifier: AGPL-3.0-or-later
// The GM shim of the end-to-end tests (design 1.1.0 item 3.10 §8.2, WP10): what a userscript
// manager gives the script, in every frame of a test page, before any page script runs.
// run-e2e.js injects it as the first part of one init script; the script copies follow it, each
// wrapped in a function the way a manager wraps a script, with these functions as its
// GM_xmlhttpRequest, GM_getValue, GM_setValue and GM_info.
//
// GM_xmlhttpRequest answers like CrossFX: a request to `http://127.0.0.1:<candidate>/v1/...` goes
// to the same origin's `/__crossfx/<candidate>/v1/...`, where the test server's fake CrossFX
// answers with the state the test serves (server.js). Nothing connects to a candidate port. The
// manager's semantics the script relies on: callbacks after the call returns, `onerror` for a
// refused port, `ontimeout` after `timeout`, and a handle whose `abort()` ends the request with no
// callback.
//
// GM storage is per frame and starts with `seen_ms` a minute ago, so the script is not dormant.
// window.__crossfxE2E.copies collects what each copy's bootstrap returned, for the tests'
// `debug()` reads.
(function () {
  'use strict';
  var nativeFetch = window.fetch.bind(window);
  var NativeAbortController = window.AbortController;
  var nativeSetTimeout = window.setTimeout.bind(window);
  var nativeClearTimeout = window.clearTimeout.bind(window);
  var pattern = /^http:\/\/127\.0\.0\.1:(\d+)(\/v1\/(?:hello|state))(\?[^#]*)?$/;
  var store = { seen_ms: Date.now() - 60000 };

  function call(fn, arg) {
    if (typeof fn === 'function') fn(arg);
  }

  function xhr(details) {
    var done = false;
    var controller = new NativeAbortController();
    var timer = null;
    var handle = {
      abort: function () {
        if (done) return;
        done = true;
        if (timer !== null) nativeClearTimeout(timer);
        controller.abort();
      },
    };
    function settle(fn, arg) {
      if (done) return;
      done = true;
      if (timer !== null) nativeClearTimeout(timer);
      call(fn, arg);
    }
    var match = pattern.exec(String(details.url));
    if (!match || details.method !== 'GET') {
      nativeSetTimeout(function () {
        settle(details.onerror, {});
      }, 0);
      return handle;
    }
    if (typeof details.timeout === 'number' && details.timeout > 0) {
      timer = nativeSetTimeout(function () {
        timer = null;
        if (done) return;
        controller.abort();
        settle(details.ontimeout, {});
      }, details.timeout);
    }
    var headers = {};
    var key = details.headers ? details.headers['X-CrossFX-Key'] : undefined;
    if (typeof key === 'string') headers['X-CrossFX-Key'] = key;
    nativeFetch('/__crossfx/' + match[1] + match[2] + (match[3] || ''), {
      method: 'GET',
      headers: headers,
      cache: 'no-store',
      credentials: 'omit',
      signal: controller.signal,
    }).then(function (response) {
      if (response.headers.get('x-e2e-refused') === '1') {
        settle(details.onerror, {});
        return null;
      }
      return response.text().then(function (text) {
        var lines = '';
        response.headers.forEach(function (value, name) {
          lines += name + ': ' + value + '\r\n';
        });
        settle(details.onload, {
          status: response.status,
          statusText: response.statusText,
          responseHeaders: lines,
          responseText: text,
          finalUrl: details.url,
          readyState: 4,
        });
      });
    }).catch(function () {
      settle(details.onerror, {});
    });
    return handle;
  }

  window.__crossfxE2E = {
    copies: [],
    gm: {
      xhr: xhr,
      getValue: function (name, fallback) {
        return Object.prototype.hasOwnProperty.call(store, name) ? store[name] : fallback;
      },
      setValue: function (name, value) {
        store[name] = value;
      },
      info: { scriptHandler: 'Tampermonkey', version: '5.3.3', sandboxMode: 'raw', script: { version: '1' } },
    },
  };
})();
