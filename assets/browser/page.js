// SPDX-License-Identifier: AGPL-3.0-or-later
// The landing page's own script (design 1.1.0 item 3.10, section 5.3), served by CrossFX beside the
// page under the same one-time link. It asks CrossFX every 2 s whether the browser script has
// answered from this page (`seen`), reloads the page when the user comes back from the manager
// (managers inject only on navigation), keeps a local deadline for the link, shows the
// self-check after a reload with no answer, and the warnings the browser script leaves on <html>.
// Every text comes from the page itself (already in the interface language) and is written with
// textContent only.
(function () {
  'use strict';

  var root = document.documentElement;
  var kind = root.getAttribute('data-nonce-kind') || 'install';
  var scriptcat = root.getAttribute('data-crossfx-scriptcat') || 'should_work';
  var NAMES = { tampermonkey: 'Tampermonkey', violentmonkey: 'Violentmonkey', scriptcat: 'ScriptCat' };
  var RELOAD_KEY = 'crossfx-reload-at';
  var MIN_LEFT_MS = 30000;

  var state = { fetched: false, seen: false, script: null, handler: null };
  var deadline = null;
  // No more reloads: the link has under 30 s left, or is gone (the expiry line is up).
  var noReload = false;
  // No more questions either: `seen` answered 404, the link is gone.
  var stopped = false;
  var lastReload = 0;
  var checkShown = false;

  function byId(id) {
    return document.getElementById(id);
  }

  function text(id) {
    var el = byId(id);
    return el ? el.textContent : '';
  }

  function fill(template, values) {
    var out = template;
    // A function replacement: a value is inserted as it is, never read as a `$` pattern.
    var value = function (i) {
      return function () {
        return String(values[i]);
      };
    };
    for (var i = 0; i < values.length; i++) out = out.replace('%s', value(i));
    return out;
  }

  function nowMs() {
    return window.performance && performance.now ? performance.now() : Date.now();
  }

  function setStatus(line, next) {
    var status = byId('status');
    if (!status) return;
    status.className = next ? 'status next' : 'status';
    if (status.textContent !== line) status.textContent = line;
  }

  // --------------------------------------------------------------------------- warnings
  var shown = {};

  function warn(id, line) {
    if (shown[id] === line) return;
    var box = byId('warnings');
    if (!box) return;
    var el = byId('w-' + id);
    if (!el) {
      el = document.createElement('p');
      el.id = 'w-' + id;
      el.className = 'warn';
      box.appendChild(el);
    }
    el.textContent = line;
    shown[id] = line;
  }

  function handlerName(handler) {
    return Object.prototype.hasOwnProperty.call(NAMES, handler) ? NAMES[handler] : handler;
  }

  // ScriptCat's note or warning by CrossFX's status for it (design §2.1, 9.N2): from the
  // handler marker at once, and again from `seen`.
  function scriptcatNote(handler) {
    if (handler !== 'scriptcat') return;
    if (scriptcat === 'should_work') warn('scriptcat', text('t-scriptcat'));
    else if (scriptcat === 'unsupported') warn('other', fill(text('t-other'), ['ScriptCat']));
  }

  function markers() {
    if (root.hasAttribute('data-crossfx-duplicate')) warn('duplicate', text('t-duplicate'));
    var handler = root.getAttribute('data-crossfx-handler');
    var unsupported = root.getAttribute('data-crossfx-unsupported');
    if (unsupported === 'greasemonkey') warn('greasemonkey', text('t-greasemonkey'));
    if (unsupported === 'other') warn('other', fill(text('t-other'), [handlerName(handler || 'other')]));
    scriptcatNote(handler);
  }

  // --------------------------------------------------------------------------- expiry
  // The link has under 30 s left, or is gone: no more reloads, and unless the script has already
  // answered from this page, the expiry line in place of "This link expires in 10 minutes".
  function expiring() {
    noReload = true;
    if (state.seen) return;
    var expiry = byId('expiry');
    if (expiry) {
      expiry.textContent = text('t-expiring');
      expiry.className = 'warn';
    }
  }

  // `seen` answered 404: the link is gone, CrossFX is asked nothing more.
  function gone() {
    stopped = true;
    expiring();
  }

  function leftMs() {
    return deadline === null ? Infinity : deadline - nowMs();
  }

  // --------------------------------------------------------------------------- seen
  function apply(answer) {
    if (!answer || typeof answer !== 'object') return;
    if (typeof answer.expires_in_s === 'number' && isFinite(answer.expires_in_s)) {
      deadline = nowMs() + answer.expires_in_s * 1000;
    }
    state.fetched = answer.fetched === true;
    state.seen = answer.seen === true;
    state.script = typeof answer.script === 'number' ? answer.script : null;
    state.handler = typeof answer.handler === 'string' ? answer.handler : null;
    // The manager has the script: what is left to do, large, until the script answers.
    if (state.fetched && !state.seen) setStatus(text('t-fetched'), true);
    // CrossFX says `seen` only for the revision it serves (an update's page keeps its button
    // until the new one answers): nothing left to install, so no line that says to, and the
    // button is a plain link.
    if (state.seen) {
      var expiry = byId('expiry');
      if (expiry) expiry.hidden = true;
      var lead = byId('lead');
      if (lead) lead.hidden = true;
      var install = byId('install');
      if (install) install.className = '';
      setStatus(fill(text('t-installed'), [handlerName(state.handler || 'other'),
        String(state.script === null ? '?' : state.script)]), false);
      var checklist = byId('checklist');
      if (checklist) checklist.hidden = true;
      scriptcatNote(state.handler);
    }
  }

  // One question to CrossFX: the parsed answer, 'gone' for a 404 (the link expired), or null.
  function ask() {
    return fetch('seen', { cache: 'no-store', credentials: 'omit' }).then(function (response) {
      if (response.status === 404) return 'gone';
      if (!response.ok) return null;
      return response.json();
    }).then(function (answer) {
      if (answer === 'gone') gone();
      else apply(answer);
      return answer;
    }, function () {
      return null;
    });
  }

  // Every 2 s until the link is gone: an install in its last 30 s still says "Installed".
  function poll() {
    if (stopped) return;
    if (leftMs() < MIN_LEFT_MS) expiring();
    ask();
  }

  // --------------------------------------------------------------------------- self-reload
  function readReloadAt() {
    try {
      var at = Number(window.sessionStorage.getItem(RELOAD_KEY));
      return isFinite(at) ? at : 0;
    } catch (e) {
      return 0;
    }
  }

  function noteReload() {
    try {
      window.sessionStorage.setItem(RELOAD_KEY, String(Date.now()));
    } catch (e) { /* the 3 s spacing then holds within this load only */ }
  }

  function maybeReload() {
    if (noReload || stopped || state.seen || !state.fetched) return;
    var now = Date.now();
    if (now - Math.max(lastReload, readReloadAt()) < 3000) return;
    lastReload = now;
    if (leftMs() < MIN_LEFT_MS) {
      expiring();
      return;
    }
    // Ask once more right before reloading: reload only on an answer that leaves at least 30 s.
    ask().then(function (answer) {
      if (!answer || answer === 'gone' || noReload || stopped) return;
      if (answer.seen === true) return;
      if (typeof answer.expires_in_s !== 'number' || answer.expires_in_s * 1000 < MIN_LEFT_MS) {
        expiring();
        return;
      }
      noteReload();
      window.location.reload();
    });
  }

  function reloaded() {
    try {
      var entries = performance.getEntriesByType('navigation');
      if (entries && entries.length) return entries[0].type === 'reload';
    } catch (e) { /* older engines */ }
    return readReloadAt() > 0 && Date.now() - readReloadAt() < 15000;
  }

  function selfCheck() {
    if (checkShown) return;
    var show = function () {
      if (state.seen || checkShown) return;
      checkShown = true;
      var checklist = byId('checklist');
      if (checklist) checklist.hidden = false;
    };
    // At 5 s, one fresh question first: a `hello` just before then must not show the list.
    window.setTimeout(function () {
      if (state.seen || checkShown) return;
      if (stopped) show();
      else ask().then(show);
    }, 5000);
  }

  // --------------------------------------------------------------------------- the steps
  function family() {
    var ua = navigator.userAgent || '';
    var brands = [];
    try {
      var data = navigator.userAgentData;
      if (data && data.brands) {
        for (var i = 0; i < data.brands.length; i++) brands.push(String(data.brands[i].brand));
      }
    } catch (e) { /* no client hints */ }
    var has = function (name) {
      return brands.indexOf(name) !== -1;
    };
    if (ua.indexOf('Edg/') !== -1 || has('Microsoft Edge')) return 'edge';
    if (ua.indexOf('OPR/') !== -1 || has('Opera')) return 'opera';
    if (ua.indexOf('YaBrowser/') !== -1 || has('Yandex')) return 'yandex';
    if (navigator.brave || has('Brave')) return 'brave';
    if (ua.indexOf('Firefox/') !== -1) return 'firefox';
    if (ua.indexOf('Chrome/') !== -1 || has('Google Chrome') || has('Chromium')) return 'chrome';
    return '';
  }

  function orderSteps() {
    var list = byId('steps');
    var current = family();
    if (!current) return;
    // Lines that name a switch this browser does not have (the self-check's "Allow User Scripts"
    // in Firefox).
    var absent = document.querySelectorAll('[data-not-family="' + current + '"]');
    for (var j = 0; j < absent.length; j++) absent[j].hidden = true;
    if (!list) return;
    var items = list.querySelectorAll('li[data-family="' + current + '"]');
    for (var i = items.length - 1; i >= 0; i--) {
      items[i].className = 'here';
      list.insertBefore(items[i], list.firstChild);
    }
  }

  // --------------------------------------------------------------------------- copy
  function copy() {
    var link = text('link');
    var done = function () {
      var copied = byId('copied');
      if (copied) copied.hidden = false;
    };
    try {
      navigator.clipboard.writeText(link).then(done, function () { /* the link stays visible */ });
    } catch (e) { /* no clipboard: the link stays visible */ }
  }

  // --------------------------------------------------------------------------- start
  orderSteps();
  markers();
  if (window.MutationObserver) {
    new MutationObserver(markers).observe(root, { attributes: true });
  }
  var button = byId('copy');
  if (button) button.addEventListener('click', copy);
  document.addEventListener('visibilitychange', function () {
    if (document.visibilityState === 'visible') maybeReload();
  });
  window.addEventListener('focus', maybeReload);
  if (kind === 'check' || reloaded()) selfCheck();
  ask();
  window.setInterval(poll, 2000);
})();
