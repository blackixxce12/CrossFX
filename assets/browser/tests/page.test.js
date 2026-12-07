// SPDX-License-Identifier: AGPL-3.0-or-later
// The landing page's own script, assets/browser/page.js (design §5.3, §8.2 "page.js (V2-6)"): the
// local deadline under throttled timers, one fresh `seen` before each reload, the expiry line on
// a 404, the self-check, the warnings from the markers the browser script leaves on <html>, the
// detected browser's steps first and the copy button. page.js runs in a context of its own per
// simulated page load (run-node.js); its globals are the fake window below.

var PAGE_TEXTS = {
  't-installed': 'The script works (%s, revision %s). Reload the tabs with players (F5).',
  't-fetched': 'Confirm the installation in your script manager, then reload the tabs with players (F5).',
  't-expiring': 'This link is about to expire, or has expired.',
  't-greasemonkey': 'Greasemonkey is not supported: use Tampermonkey or Violentmonkey.',
  't-other': 'This manager (%s) is not supported: use Tampermonkey or Violentmonkey.',
  't-duplicate': 'The script is installed in more than one manager: keep it in one.',
  't-scriptcat': 'ScriptCat is not officially supported. More reliable: Tampermonkey or Violentmonkey.',
  'check-switch': 'the browser\'s “Allow User Scripts” switch for the manager;',
  status: 'Waiting for the script…',
  expiry: 'This link expires in 10 minutes.',
  link: 'http://127.0.0.1:27463/install/00112233445566778899aabbccddeeff/crossfx.user.js'
};
var PAGE_FAMILIES = ['chrome', 'edge', 'brave', 'opera', 'yandex', 'firefox', 'firefox'];

// ------------------------------------------------------------------------------ a small DOM
function PageElement(doc, tag, id) {
  this.ownerDocument = doc;
  this.localName = tag;
  this.id = id || '';
  this.textContent = '';
  this.hidden = false;
  this.className = '';
  this.attributes = {};
  this.children = [];
  this.parentNode = null;
  this.listeners = {};
}
PageElement.prototype.getAttribute = function (name) {
  return Object.prototype.hasOwnProperty.call(this.attributes, name) ? this.attributes[name] : null;
};
PageElement.prototype.hasAttribute = function (name) {
  return Object.prototype.hasOwnProperty.call(this.attributes, name);
};
PageElement.prototype.setAttribute = function (name, value) {
  this.attributes[name] = String(value);
  this.ownerDocument.mutated(this);
};
PageElement.prototype.appendChild = function (child) {
  return this.insertBefore(child, null);
};
PageElement.prototype.insertBefore = function (child, before) {
  if (child === before) return child; // the DOM's no-op
  if (child.parentNode) {
    var siblings = child.parentNode.children;
    siblings.splice(siblings.indexOf(child), 1);
  }
  var at = before === null ? this.children.length : this.children.indexOf(before);
  this.children.splice(at < 0 ? this.children.length : at, 0, child);
  child.parentNode = this;
  if (child.id) this.ownerDocument.ids[child.id] = child;
  return child;
};
Object.defineProperty(PageElement.prototype, 'firstChild', {
  get: function () {
    return this.children.length ? this.children[0] : null;
  }
});
PageElement.prototype.querySelectorAll = function (selector) {
  var match = /^li\[data-family="([a-z]+)"\]$/.exec(selector);
  if (!match) throw new Error('unexpected selector ' + selector);
  return this.children.filter(function (child) {
    return child.localName === 'li' && child.getAttribute('data-family') === match[1];
  });
};
PageElement.prototype.addEventListener = function (type, fn) {
  (this.listeners[type] = this.listeners[type] || []).push(fn);
};
PageElement.prototype.click = function () {
  (this.listeners.click || []).forEach(function (fn) { fn({ type: 'click' }); });
};

function PageDocument(kind, scriptcat) {
  this.ids = {};
  this.observers = [];
  this.listeners = {};
  this.visibilityState = 'visible';
  this.documentElement = new PageElement(this, 'html');
  this.documentElement.attributes['data-nonce-kind'] = kind;
  this.documentElement.attributes['data-crossfx-scriptcat'] = scriptcat;
  var body = new PageElement(this, 'body');
  this.documentElement.appendChild(body);
  var self = this;
  ['lead', 'install', 'status', 'warnings', 'checklist', 'check-switch', 'link', 'copy', 'copied',
    'expiry', 't-fetched', 't-installed', 't-expiring', 't-greasemonkey', 't-other', 't-duplicate',
    't-scriptcat']
    .forEach(function (id) {
      var el = new PageElement(self, id === 'copy' ? 'button' : 'p', id);
      el.textContent = PAGE_TEXTS[id] || '';
      body.appendChild(el);
    });
  this.ids.install.className = kind === 'link' ? 'primary' : '';
  this.ids.checklist.hidden = true;
  // The self-check's "Allow User Scripts" line, which Firefox does not have.
  this.ids['check-switch'].attributes['data-not-family'] = 'firefox';
  this.ids.copied.hidden = true;
  var steps = new PageElement(this, 'ul', 'steps');
  PAGE_FAMILIES.forEach(function (family, i) {
    var li = new PageElement(self, 'li');
    li.attributes['data-family'] = family;
    li.textContent = 'step ' + i + ' ' + family;
    steps.appendChild(li);
  });
  body.appendChild(steps);
}
PageDocument.prototype.getElementById = function (id) {
  return Object.prototype.hasOwnProperty.call(this.ids, id) ? this.ids[id] : null;
};
PageDocument.prototype.querySelectorAll = function (selector) {
  var match = /^\[data-not-family="([a-z]+)"\]$/.exec(selector);
  if (!match) throw new Error('unexpected selector ' + selector);
  var found = [];
  var walk = function (el) {
    if (el.getAttribute('data-not-family') === match[1]) found.push(el);
    el.children.forEach(walk);
  };
  walk(this.documentElement);
  return found;
};
PageDocument.prototype.createElement = function (tag) {
  return new PageElement(this, tag);
};
PageDocument.prototype.addEventListener = function (type, fn) {
  (this.listeners[type] = this.listeners[type] || []).push(fn);
};
PageDocument.prototype.mutated = function () {
  this.observers.forEach(function (fn) { fn([]); });
};

// ------------------------------------------------------------------------------ a page load
// One browser tab: wall clock and storage survive its reloads; each load gets a new document,
// a new performance clock starting at 0 and new timers. Intervals fire only through tick(), so
// a test throttles them by simply not ticking (a hidden tab).
function PageTab(options) {
  options = options || {};
  this.kind = options.kind || 'install';
  this.scriptcat = options.scriptcat || 'should_work';
  this.userAgent = options.userAgent || 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/142.0.0.0 Safari/537.36';
  this.brave = options.brave === true;
  this.storage = options.storage === undefined ? {} : options.storage;
  this.wall = 1800000000000;
  this.loads = 0;
  this.reloads = 0;
  this.clipboard = [];
  this.fetches = [];
  this.answers = [];
  this.answer = options.answer || { fetched: true, seen: false, expires_in_s: 600 };
  this.load('navigate');
}

PageTab.prototype.load = function (type) {
  var tab = this;
  tab.loads++;
  tab.perf = 0;
  tab.timeouts = [];
  tab.intervals = [];
  tab.windowListeners = {};
  tab.doc = new PageDocument(tab.kind, tab.scriptcat);
  var storage = tab.storage === null ? null : {
    getItem: function (k) { return Object.prototype.hasOwnProperty.call(tab.storage, k) ? tab.storage[k] : null; },
    setItem: function (k, v) { tab.storage[k] = String(v); }
  };
  var win = {
    document: tab.doc,
    navigator: {
      userAgent: tab.userAgent,
      brave: tab.brave ? {} : undefined,
      clipboard: { writeText: function (t) { tab.clipboard.push(t); return Promise.resolve(); } }
    },
    performance: {
      now: function () { return tab.perf; },
      getEntriesByType: function () { return [{ type: type }]; }
    },
    Date: { now: function () { return tab.wall; } },
    setTimeout: function (fn, ms) { tab.timeouts.push({ at: tab.perf + ms, fn: fn }); return tab.timeouts.length; },
    setInterval: function (fn) { tab.intervals.push(fn); return tab.intervals.length; },
    addEventListener: function (t, fn) { (tab.windowListeners[t] = tab.windowListeners[t] || []).push(fn); },
    location: { reload: function () { tab.reloads++; tab.pendingReload = true; } },
    MutationObserver: function (fn) {
      this.observe = function () { tab.doc.observers.push(fn); };
    },
    fetch: function (url) {
      tab.fetches.push(url);
      var answer = typeof tab.answer === 'function' ? tab.answer() : tab.answer;
      if (answer === 404) return Promise.resolve({ status: 404, ok: false, json: null });
      if (answer === 'error') return Promise.reject(new Error('offline'));
      var copy = JSON.parse(JSON.stringify(answer));
      return Promise.resolve({ status: 200, ok: true, json: function () { return Promise.resolve(copy); } });
    }
  };
  if (storage === null) {
    Object.defineProperty(win, 'sessionStorage', { get: function () { throw new Error('blocked'); } });
  } else {
    win.sessionStorage = storage;
  }
  win.window = win;
  tab.win = win;
  tab.pendingReload = false;
  CROSSFX_RUN_PAGE_JS(win);
};

// Lets the page's promise chains settle.
PageTab.prototype.settle = function () {
  var p = Promise.resolve();
  for (var i = 0; i < 12; i++) p = p.then(function () {});
  return p;
};
// Moves both clocks by `ms`, firing the timeouts that fall due (not the intervals).
PageTab.prototype.advance = function (ms) {
  this.perf += ms;
  this.wall += ms;
  var due = this.timeouts.filter(function (t) { return t.at <= this.perf; }, this);
  this.timeouts = this.timeouts.filter(function (t) { return t.at > this.perf; }, this);
  due.forEach(function (t) { t.fn(); });
  return this.settle();
};
// One round of the page's intervals (its 2 s poll), then settle.
PageTab.prototype.tick = function () {
  this.intervals.forEach(function (fn) { fn(); });
  return this.settle();
};
PageTab.prototype.focus = function () {
  (this.windowListeners.focus || []).forEach(function (fn) { fn({ type: 'focus' }); });
  return this.settle();
};
PageTab.prototype.el = function (id) {
  return this.doc.getElementById(id);
};
PageTab.prototype.warnings = function () {
  return this.el('warnings').children.map(function (el) { return el.textContent; });
};
PageTab.prototype.mark = function (name, value) {
  this.doc.documentElement.setAttribute(name, value);
};

function pageTab(options) {
  if (typeof CROSSFX_RUN_PAGE_JS !== 'function') return null;
  return new PageTab(options);
}

// ------------------------------------------------------------------------------ the tests
test('page.js: the local deadline holds while the hidden tab\'s timers are throttled', function () {
  var tab = pageTab({ answer: { fetched: true, seen: false, expires_in_s: 400 } });
  if (tab === null) return;
  return tab.settle().then(function () {
    assert.equal(tab.fetches.length, 1, 'one seen at load');
    // Six minutes in the extension settings: no interval ran (throttled), only performance.now
    // moved. The last answer still said 400 s.
    return tab.advance(376000);
  }).then(function () {
    return tab.focus();
  }).then(function () {
    assert.equal(tab.reloads, 0, 'no reload onto a link with 24 s left');
    assert.equal(tab.fetches.length, 1, 'not even a question: the local deadline decided');
    assert.equal(tab.el('expiry').textContent, PAGE_TEXTS['t-expiring']);
    assert.equal(tab.el('expiry').className, 'warn');
  });
});

test('page.js: one fresh seen right before each reload, and none when it leaves under 30 s', function () {
  var tab = pageTab({ answer: { fetched: true, seen: false, expires_in_s: 500 } });
  if (tab === null) return;
  return tab.settle().then(function () {
    return tab.advance(10000);
  }).then(function () {
    tab.answer = { fetched: true, seen: false, expires_in_s: 300 };
    return tab.focus();
  }).then(function () {
    assert.equal(tab.fetches.length, 2, 'one question before the reload');
    assert.equal(tab.reloads, 1);
    assert.equal(tab.el('expiry').textContent, PAGE_TEXTS.expiry);
    // The new load: back from the manager again within 3 s: no second reload.
    tab.load('reload');
    return tab.settle();
  }).then(function () {
    return tab.advance(1000);
  }).then(function () {
    return tab.focus();
  }).then(function () {
    assert.equal(tab.reloads, 1, 'at most one reload per 3 s, across loads');
    return tab.advance(3000);
  }).then(function () {
    // CrossFX's clock says 25 s are left (a sleeping laptop): no reload, the expiry line.
    tab.answer = { fetched: true, seen: false, expires_in_s: 25 };
    var before = tab.fetches.length;
    return tab.focus().then(function () {
      assert.equal(tab.fetches.length, before + 1, 'asked once more');
    });
  }).then(function () {
    assert.equal(tab.reloads, 1, 'no reload with under 30 s left');
    assert.equal(tab.el('expiry').textContent, PAGE_TEXTS['t-expiring']);
  });
});

test('page.js: a 404 from seen stops reloading and polling and shows the expiry line', function () {
  var tab = pageTab({ answer: { fetched: true, seen: false, expires_in_s: 30 } });
  if (tab === null) return;
  return tab.settle().then(function () {
    tab.answer = 404;
    return tab.advance(2000);
  }).then(function () {
    return tab.tick();
  }).then(function () {
    assert.equal(tab.el('expiry').textContent, PAGE_TEXTS['t-expiring']);
    var asked = tab.fetches.length;
    return tab.advance(4000).then(function () {
      return tab.focus();
    }).then(function () {
      return tab.tick();
    }).then(function () {
      assert.equal(tab.fetches.length, asked, 'nothing asked after the 404');
      assert.equal(tab.reloads, 0);
    });
  });
});

test('page.js: an install in the link\'s last 30 s still says Installed, and no expiry after it', function () {
  var tab = pageTab({ answer: { fetched: true, seen: false, expires_in_s: 40 } });
  if (tab === null) return;
  return tab.settle().then(function () {
    return tab.advance(15000);
  }).then(function () {
    return tab.tick();
  }).then(function () {
    assert.equal(tab.el('expiry').textContent, PAGE_TEXTS['t-expiring'], 'under 30 s: the line');
    tab.answer = { fetched: true, seen: true, script: 1, handler: 'tampermonkey', expires_in_s: 20 };
    return tab.tick();
  }).then(function () {
    assert.equal(tab.el('status').textContent,
      'The script works (Tampermonkey, revision 1). Reload the tabs with players (F5).');
    assert.equal(tab.el('expiry').hidden, true, 'the expiry line goes once installed');
    tab.answer = 404;
    return tab.tick();
  }).then(function () {
    assert.equal(tab.el('expiry').hidden, true, 'a later 404 brings no expiry line back');
    var asked = tab.fetches.length;
    return tab.tick().then(function () {
      assert.equal(tab.fetches.length, asked, 'polling stops at the 404');
    });
  });
});

test('page.js: the self-check comes 5 s after a reload with no hello, not after a hello', function () {
  var tab = pageTab({ answer: { fetched: true, seen: false, expires_in_s: 500 } });
  if (tab === null) return;
  return tab.settle().then(function () {
    assert.equal(tab.el('checklist').hidden, true);
    return tab.advance(6000);
  }).then(function () {
    assert.equal(tab.el('checklist').hidden, true, 'a first load is not a self-check');
    tab.wall += 10000;
    tab.load('reload');
    tab.answer = { fetched: true, seen: false, expires_in_s: 480 };
    return tab.settle();
  }).then(function () {
    return tab.advance(5000);
  }).then(function () {
    assert.equal(tab.el('checklist').hidden, false, 'the checklist after 5 s');
    assert.equal(tab.el('check-switch').hidden, false, 'Chrome has the switch the list names');
    assert.deepEqual(tab.warnings(), []);
    // Another reload where the hello lands at 4.9 s, between two polls.
    tab.wall += 10000;
    tab.load('reload');
    tab.answer = { fetched: true, seen: false, expires_in_s: 460 };
    return tab.settle();
  }).then(function () {
    tab.answer = { fetched: true, seen: true, script: 1, handler: 'violentmonkey', expires_in_s: 455 };
    return tab.advance(5000);
  }).then(function () {
    assert.equal(tab.el('checklist').hidden, true, 'the fresh answer said seen');
    assert(tab.el('status').textContent.indexOf('Violentmonkey') >= 0);
  });
});

test('page.js: a check page shows the self-check without a reload; an install page does not', function () {
  var check = pageTab({ kind: 'check', answer: { fetched: false, seen: false, expires_in_s: 600 } });
  if (check === null) return;
  return check.advance(5000).then(function () {
    assert.equal(check.el('checklist').hidden, false);
    return check.focus();
  }).then(function () {
    assert.equal(check.reloads, 0, 'nothing installed from a check page: no reload');
  });
});

test('page.js: the markers warn at once, through textContent, ScriptCat by its status', function () {
  var tab = pageTab({ scriptcat: 'should_work' });
  if (tab === null) return;
  return tab.settle().then(function () {
    assert.deepEqual(tab.warnings(), []);
    tab.mark('data-crossfx-duplicate', 'violentmonkey');
    assert.deepEqual(tab.warnings(), [PAGE_TEXTS['t-duplicate']]);
    tab.mark('data-crossfx-handler', '<img_src=x>');
    tab.mark('data-crossfx-unsupported', 'other');
    var other = tab.el('w-other');
    assert.equal(other.textContent,
      'This manager (<img_src=x>) is not supported: use Tampermonkey or Violentmonkey.');
    assert.equal(other.innerHTML, undefined, 'text only');
    assert.equal(other.className, 'warn');

    var gm = pageTab();
    gm.mark('data-crossfx-unsupported', 'greasemonkey');
    assert.deepEqual(gm.warnings(), [PAGE_TEXTS['t-greasemonkey']]);

    var dollar = pageTab();
    dollar.mark('data-crossfx-handler', 'a$&b');
    dollar.mark('data-crossfx-unsupported', 'other');
    assert(dollar.el('w-other').textContent.indexOf('(a$&b)') >= 0, 'no $ pattern');

    var statuses = { official: [], should_work: [PAGE_TEXTS['t-scriptcat']],
      unsupported: ['This manager (ScriptCat) is not supported: use Tampermonkey or Violentmonkey.'] };
    Object.keys(statuses).forEach(function (status) {
      var sc = pageTab({ scriptcat: status });
      sc.mark('data-crossfx-handler', 'scriptcat');
      assert.deepEqual(sc.warnings(), statuses[status], status);
    });
  });
});

test('page.js: Installed names the manager from a fixed map, others as they are', function () {
  var tab = pageTab({ scriptcat: 'should_work',
    answer: { fetched: true, seen: true, script: 1, handler: 'scriptcat', expires_in_s: 300 } });
  if (tab === null) return;
  return tab.settle().then(function () {
    assert.equal(tab.el('status').textContent,
      'The script works (ScriptCat, revision 1). Reload the tabs with players (F5).');
    assert.deepEqual(tab.warnings(), [PAGE_TEXTS['t-scriptcat']]);
    var other = pageTab({ answer: { fetched: true, seen: true, script: 2, handler: 'fire.monkey', expires_in_s: 300 } });
    return other.settle().then(function () {
      assert.equal(other.el('status').textContent,
        'The script works (fire.monkey, revision 2). Reload the tabs with players (F5).');
    });
  });
});

test('page.js: once installed, no line says to install and the main button is a plain link (b6)', function () {
  // Until the served revision answers (an older one does not make `seen`), both stay.
  var tab = pageTab({ kind: 'link', answer: { fetched: true, seen: false, expires_in_s: 300 } });
  if (tab === null) return;
  return tab.settle().then(function () {
    assert.equal(tab.el('lead').hidden, false);
    assert.equal(tab.el('install').className, 'primary');
    tab.answer = { fetched: true, seen: true, script: 1, handler: 'tampermonkey', expires_in_s: 290 };
    return tab.tick();
  }).then(function () {
    assert.equal(tab.el('lead').hidden, true);
    assert.equal(tab.el('install').className, '');
    assert.equal(tab.el('install').hidden, false, 'the link itself stays');
    assert(tab.el('status').textContent.indexOf('The script works (Tampermonkey') === 0);
  });
});

test('page.js: from the fetch until the script answers, the page says what is left to do (o5)', function () {
  var tab = pageTab({ answer: { fetched: false, seen: false, expires_in_s: 600 } });
  if (tab === null) return;
  return tab.settle().then(function () {
    assert.equal(tab.el('status').textContent, PAGE_TEXTS.status);
    tab.answer = { fetched: true, seen: false, expires_in_s: 590 };
    return tab.tick();
  }).then(function () {
    assert.equal(tab.el('status').textContent, PAGE_TEXTS['t-fetched']);
    assert.equal(tab.el('status').className, 'status next', 'large');
    tab.answer = { fetched: true, seen: true, script: 1, handler: 'scriptcat', expires_in_s: 580 };
    return tab.tick();
  }).then(function () {
    assert(tab.el('status').textContent.indexOf('The script works (ScriptCat') === 0);
    assert.equal(tab.el('status').className, 'status');
  });
});

test('page.js: a late start is no warning (b3)', function () {
  var tab = pageTab({ answer: { fetched: true, seen: true, late: true, script: 1,
    handler: 'tampermonkey', expires_in_s: 300 } });
  if (tab === null) return;
  return tab.settle().then(function () {
    assert(tab.el('status').textContent.indexOf('Tampermonkey') >= 0, 'Installed');
    assert.deepEqual(tab.warnings(), []);
    assert.equal(tab.el('checklist').hidden, true, 'no self-check after an answer');
  });
});

test('page.js: Firefox hides the self-check\'s "Allow User Scripts" line', function () {
  var tab = pageTab({ kind: 'check', userAgent: 'Mozilla/5.0 (Windows NT 10.0; rv:147.0) Gecko/20100101 Firefox/147.0',
    answer: { fetched: false, seen: false, expires_in_s: 600 } });
  if (tab === null) return;
  return tab.advance(5000).then(function () {
    assert.equal(tab.el('checklist').hidden, false);
    assert.equal(tab.el('check-switch').hidden, true);
  });
});

test('page.js: the detected browser\'s steps come first', function () {
  var cases = [
    [{ userAgent: 'Mozilla/5.0 (Windows NT 10.0) Chrome/142.0.0.0 Safari/537.36 Edg/142.0.0.0' }, ['edge']],
    [{ userAgent: 'Mozilla/5.0 (Windows NT 10.0) Chrome/142.0.0.0 Safari/537.36', brave: true }, ['brave']],
    [{ userAgent: 'Mozilla/5.0 (Windows NT 10.0) Chrome/140.0.0.0 Safari/537.36 OPR/124.0.0.0' }, ['opera']],
    [{ userAgent: 'Mozilla/5.0 (Windows NT 10.0) Chrome/140.0.0.0 YaBrowser/25.10.0.0 Safari/537.36' }, ['yandex']],
    [{ userAgent: 'Mozilla/5.0 (Windows NT 10.0; rv:147.0) Gecko/20100101 Firefox/147.0' }, ['firefox', 'firefox']],
    [{ userAgent: 'Mozilla/5.0 (Windows NT 10.0) Chrome/142.0.0.0 Safari/537.36' }, ['chrome']]
  ];
  for (var i = 0; i < cases.length; i++) {
    var tab = pageTab(cases[i][0]);
    if (tab === null) return;
    var expected = cases[i][1];
    var items = tab.el('steps').children;
    for (var j = 0; j < items.length; j++) {
      var first = j < expected.length;
      assert.equal(items[j].getAttribute('data-family'), first ? expected[j] : items[j].getAttribute('data-family'));
      assert.equal(items[j].className, first ? 'here' : '', expected[0] + ' ' + j);
    }
    assert.equal(items.length, PAGE_FAMILIES.length, 'every step stays');
  }
});

test('page.js: the copy button copies the script link; no storage is no problem', function () {
  var tab = pageTab({ storage: null, answer: { fetched: true, seen: false, expires_in_s: 500 } });
  if (tab === null) return;
  tab.el('copy').click();
  return tab.settle().then(function () {
    assert.deepEqual(tab.clipboard, [PAGE_TEXTS.link]);
    assert.equal(tab.el('copied').hidden, false);
    return tab.advance(5000);
  }).then(function () {
    return tab.focus();
  }).then(function () {
    assert.equal(tab.reloads, 1, 'reloads without sessionStorage too');
  });
});
