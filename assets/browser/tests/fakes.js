// SPDX-License-Identifier: AGPL-3.0-or-later
// Fakes for the script's tests (design §8.2): a clock with timers, a page with a window, a
// document and media elements, the manager's request function backed by a fake CrossFX, and
// GM storage. Plain script, no imports: loaded after harness.js, before the *.test.js files.

var TEST_KEY = '0123456789abcdef0123456789abcdef';
var TEST_PROOF = 'fedcba9876543210fedcba9876543210';
var TEST_EVENTS = 'a1b2c3d4e5f60718';
var TEST_PORTS = [27463, 21463, 23463, 25463];
var TEST_INSTANCE = '1a2b3c4d5e6f7081';
var URL_PATTERN = /^http:\/\/127\.0\.0\.1:(27463|21463|23463|25463)\/v1\/(hello|state)(\?[a-z]=[A-Za-z0-9._-]{0,32}(&[a-z]=[A-Za-z0-9._-]{0,32})*)?$/;
var OPTION_KEYS = ['anonymous', 'headers', 'method', 'onerror', 'onload', 'ontimeout', 'timeout', 'url'];
var DAY_MS = 24 * 3600 * 1000;

function testConfig(overrides) {
  var config = {
    key: TEST_KEY,
    proof: TEST_PROOF,
    events: TEST_EVENTS,
    ports: TEST_PORTS.slice(),
    script_rev: 1,
  };
  for (var name in overrides || {}) config[name] = overrides[name];
  return config;
}

// ------------------------------------------------------------------------------------- clock
function FakeClock(start) {
  this.t = start === undefined ? 1800000000000 : start;
  this.timers = [];
  this.nextId = 1;
}
FakeClock.prototype.setTimer = function (fn, ms) {
  var id = this.nextId++;
  var delay = typeof ms === 'number' && ms > 0 ? ms : 0;
  this.timers.push({ id: id, at: this.t + delay, fn: fn });
  return id;
};
FakeClock.prototype.clearTimer = function (id) {
  for (var i = 0; i < this.timers.length; i++) {
    if (this.timers[i].id === id) {
      this.timers.splice(i, 1);
      return;
    }
  }
};
// Moves time forward by `ms`, running every timer that falls due, in time order (ties in the
// order they were set).
FakeClock.prototype.advance = function (ms) {
  var end = this.t + (ms || 0);
  for (;;) {
    var best = -1;
    for (var i = 0; i < this.timers.length; i++) {
      var timer = this.timers[i];
      if (timer.at <= end && (best < 0 || timer.at < this.timers[best].at
        || (timer.at === this.timers[best].at && timer.id < this.timers[best].id))) best = i;
    }
    if (best < 0) break;
    var due = this.timers.splice(best, 1)[0];
    if (due.at > this.t) this.t = due.at;
    due.fn();
  }
  this.t = end;
};
FakeClock.prototype.flush = function () {
  this.advance(0);
};

// -------------------------------------------------------------------------------------- events
function FakeEvent(type) {
  this.type = type;
  this.target = null;
}

function makeTarget(object) {
  object._listeners = [];
  object.addEventListener = function (type, fn, options) {
    var capture = typeof options === 'boolean' ? options : !!(options && options.capture);
    var once = !!(options && typeof options === 'object' && options.once);
    for (var i = 0; i < this._listeners.length; i++) {
      var l = this._listeners[i];
      if (l.type === type && l.fn === fn && l.capture === capture) return;
    }
    var passive = !!(options && typeof options === 'object' && options.passive);
    this._listeners.push({ type: type, fn: fn, capture: capture, once: once, passive: passive });
  };
  object.removeEventListener = function (type, fn, options) {
    var capture = typeof options === 'boolean' ? options : !!(options && options.capture);
    for (var i = 0; i < this._listeners.length; i++) {
      var l = this._listeners[i];
      if (l.type === type && l.fn === fn && l.capture === capture) {
        this._listeners.splice(i, 1);
        return;
      }
    }
  };
  object._fire = function (event, phase) {
    var list = this._listeners.slice();
    for (var i = 0; i < list.length; i++) {
      var l = list[i];
      if (l.type !== event.type) continue;
      if (phase === 'capture' && !l.capture) continue;
      if (l.once) this.removeEventListener(l.type, l.fn, l.capture);
      l.fn.call(this, event);
    }
  };
  object.dispatchEvent = function (event) {
    if (!event.target) event.target = this;
    this._fire(event, 'target');
    return true;
  };
  object.listenerCount = function (type) {
    var n = 0;
    for (var i = 0; i < this._listeners.length; i++) if (!type || this._listeners[i].type === type) n++;
    return n;
  };
  return object;
}

// A document or shadow root as far as the script's scans go: `_media` (its video and audio
// elements) and `_nodes` (other elements: shadow hosts, frames), and the three selectors the
// script uses with querySelectorAll. `queries` logs them.
function makeContainer(object) {
  object._media = [];
  object._nodes = [];
  object.queries = [];
  object.querySelectorAll = function (selector) {
    this.queries.push(selector);
    if (selector === 'video, audio') return this._media.slice();
    if (selector === '*') return this._nodes.concat(this._media);
    if (selector === 'iframe, frame') {
      return this._nodes.filter(function (n) {
        return n.localName === 'iframe' || n.localName === 'frame';
      });
    }
    throw new Error('unexpected selector ' + selector);
  };
  return object;
}

// The ranges of `seekable` / `buffered`: [[start, end], ...].
function timeRanges(list) {
  return {
    length: list.length,
    start: function (i) {
      return list[i][0];
    },
    end: function (i) {
      if (i < 0 || i >= list.length) throw new Error('IndexSizeError');
      return list[i][1];
    },
  };
}

function makeElement(localName, attributes) {
  var el = {
    localName: localName,
    _attributes: {},
    setAttribute: function (name, value) {
      this._attributes[name] = String(value);
    },
    getAttribute: function (name) {
      return Object.prototype.hasOwnProperty.call(this._attributes, name) ? this._attributes[name] : null;
    },
    hasAttribute: function (name) {
      return Object.prototype.hasOwnProperty.call(this._attributes, name);
    },
  };
  for (var name in attributes || {}) el._attributes[name] = attributes[name];
  return el;
}

// A <script> element: `src` is the resolved URL, as the DOM gives it.
function makeScript(attributes) {
  var el = makeElement('script', attributes);
  el.src = attributes && attributes.src ? attributes.src : '';
  return el;
}

// ---------------------------------------------------------------------------------------- page
function parseLocation(url) {
  var match = /^([a-z]+:)\/\/([^/:?#]+)(?::(\d+))?([^?#]*)(\?[^#]*)?/.exec(url);
  return {
    href: url,
    protocol: match[1],
    hostname: match[2],
    port: match[3] || '',
    pathname: match[4] || '/',
    search: match[5] || '',
  };
}

// A page: window, document, the media and element prototypes, and helpers to make media.
// options: url, readyState, scripts, top, navigator, clock, pitchNames.
function makePage(options) {
  options = options || {};
  var clock = options.clock || new FakeClock();
  var win = makeTarget({});
  win.Event = FakeEvent;
  win.self = win;
  win.top = options.top || win;
  win.location = parseLocation(options.url || 'https://example.com/watch');
  win.navigator = options.navigator || { userAgentData: {} };
  win.setTimeout = function (fn, ms) {
    return clock.setTimer(fn, ms);
  };
  win.clearTimeout = function (id) {
    clock.clearTimer(id);
  };
  var doc = makeContainer(makeTarget({
    nodeType: 9,
    URL: options.url || 'https://example.com/watch',
    readyState: options.readyState || 'loading',
    visibilityState: 'visible',
    currentScript: options.currentScript || null,
    documentElement: options.noRoot ? null : makeElement('html'),
    _scripts: options.scripts || [],
    getElementsByTagName: function (tag) {
      if (tag === 'script') return this._scripts.slice();
      var out = [];
      for (var i = 0; i < this._media.length; i++) if (this._media[i].localName === tag) out.push(this._media[i]);
      return out;
    },
  }));
  win.document = doc;

  function HTMLMediaElement() {}
  function Element() {}
  Element.prototype.attachShadow = function (init) {
    var root = makeContainer(makeTarget({ nodeType: 11, host: this, mode: init && init.mode }));
    this._shadowRootForTests = root;
    if (init && init.mode === 'open') this.shadowRoot = root;
    return root;
  };
  // `closest(selector)` for the YouTube live rule: the classes of the element's ancestors.
  Element.prototype.closest = function (selector) {
    var classes = this._ancestorClasses || [];
    for (var i = 0; i < classes.length; i++) if (selector === '.' + classes[i]) return { className: classes[i] };
    return null;
  };
  Object.setPrototypeOf(HTMLMediaElement.prototype, Element.prototype);
  function queue(el, type) {
    clock.setTimer(function () {
      el.fire(type);
    }, 0);
  }
  function rateAccessor(slot, name) {
    return {
      configurable: true,
      enumerable: true,
      get: function () {
        return this[slot];
      },
      set: function (value) {
        if (this._throwOn[name]) throw new Error('refused');
        value = Number(value);   // WebIDL double: converted, and a non-finite value refused
        if (!isFinite(value)) throw new TypeError('The provided double value is non-finite.');
        this._writes.push([name, value]);
        var changed = this[slot] !== value;
        this[slot] = value;
        if (changed) queue(this, 'ratechange');
      },
    };
  }
  Object.defineProperty(HTMLMediaElement.prototype, 'playbackRate', rateAccessor('_rate', 'playbackRate'));
  Object.defineProperty(HTMLMediaElement.prototype, 'defaultPlaybackRate',
    rateAccessor('_defaultRate', 'defaultPlaybackRate'));
  var pitchNames = options.pitchNames || ['preservesPitch'];
  pitchNames.forEach(function (name) {
    Object.defineProperty(HTMLMediaElement.prototype, name, {
      configurable: true,
      enumerable: true,
      get: function () {
        return name === 'preservesPitch' ? this._pitch : this['_' + name];   // each alias its own slot
      },
      set: function (value) {
        if (this._throwOn[name]) throw new Error('refused');
        this._writes.push([name, value]);
        if (name === 'preservesPitch') this._pitch = value;
        else this['_' + name] = value;
      },
    });
  });
  HTMLMediaElement.prototype.play = function () {
    this.paused = false;
    this.ended = false;
    queue(this, 'play');
    queue(this, 'playing');
  };
  HTMLMediaElement.prototype.pause = function () {
    this.paused = true;
    queue(this, 'pause');
  };
  HTMLMediaElement.prototype.load = function () {
    queue(this, 'loadstart');
  };
  win.HTMLMediaElement = HTMLMediaElement;
  win.Element = Element;

  // Event path of a media event: the open shadow root it lives in (media events are not
  // composed and stop there), else the window when the element is in the document, else none;
  // then the element itself.
  function fire(type) {
    var event = new FakeEvent(type);
    event.target = this;
    if (this._root) this._root._fire(event, 'capture');
    else if (this._attached) win._fire(event, 'capture');
    this._fire(event, 'target');
  }

  var page = {
    win: win,
    doc: doc,
    clock: clock,
    HTMLMediaElement: HTMLMediaElement,
    Element: Element,
    // A media element. options: tag, attached (default true), root (a shadow root), duration,
    // paused, muted, volume, rate, defaultRate, pitch, srcObject, and any other own property.
    media: function (props) {
      props = props || {};
      var el = makeTarget(Object.create(HTMLMediaElement.prototype));
      el.localName = props.tag || 'video';
      el._rate = props.rate === undefined ? 1 : props.rate;
      el._defaultRate = props.defaultRate === undefined ? 1 : props.defaultRate;
      el._pitch = props.pitch === undefined ? true : props.pitch;
      el._mozPreservesPitch = el._pitch;
      el._webkitPreservesPitch = el._pitch;
      el._writes = [];
      el._throwOn = {};
      // `root`: a shadow root or a frame's document the element lives in (its events stop
      // there); else attached to the page's document unless `attached` is false.
      el._attached = props.attached !== false && !props.root;
      el._root = props.root || null;
      el._ancestorClasses = props.ancestorClasses || [];
      el.paused = props.paused === undefined ? true : props.paused;
      el.ended = false;
      el.duration = props.duration === undefined ? 180 : props.duration;
      el.currentTime = props.currentTime === undefined ? 0 : props.currentTime;
      el.muted = !!props.muted;
      el.volume = props.volume === undefined ? 1 : props.volume;
      el.srcObject = props.srcObject === undefined ? null : props.srcObject;
      el.autoplay = !!props.autoplay;
      el.controls = !!props.controls;
      el.fire = fire;
      var skip = { tag: 1, attached: 1, root: 1, duration: 1, paused: 1, muted: 1, volume: 1, rate: 1,
        defaultRate: 1, pitch: 1, srcObject: 1, autoplay: 1, controls: 1, ancestorClasses: 1, currentTime: 1 };
      for (var name in props) if (!skip[name]) el[name] = props[name];
      if (el._attached) doc._media.push(el);
      if (el._root && el._root._media) el._root._media.push(el);
      return el;
    },
    // An element hosting a shadow root (open: reachable as `shadowRoot`; closed: not), placed in
    // `parent` (the document by default). Returns the root.
    shadowRoot: function (mode, parent) {
      var host = makeElement('div');
      Object.setPrototypeOf(host, Element.prototype);
      (parent || doc)._nodes.push(host);
      return host.attachShadow({ mode: mode || 'open' });
    },
    // A child frame in `parent`: `url` 'about:blank', 'about:srcdoc' or a URL (same-origin with
    // its own URL), or `crossOrigin` (contentDocument null). Returns the frame's document.
    frame: function (url, parent, crossOrigin) {
      var frame = makeElement('iframe');
      var frameDoc = makeContainer(makeTarget({ nodeType: 9, URL: url || 'about:blank' }));
      frame.contentDocument = crossOrigin ? null : frameDoc;
      (parent || doc)._nodes.push(frame);
      return frameDoc;
    },
    // A composed gesture: `path` is what composedPath() gives, from the target outwards.
    gesture: function (type, path) {
      var event = new FakeEvent(type);
      event.target = path && path.length ? path[0] : win;
      event.composedPath = function () {
        return (path || []).slice();
      };
      win._fire(event, 'capture');
    },
    // The tab becomes visible (or hidden): a visibilitychange from the document.
    visibility: function (state) {
      doc.visibilityState = state;
      var event = new FakeEvent('visibilitychange');
      event.target = doc;
      win._fire(event, 'capture');
    },
  };
  return page;
}

// --------------------------------------------------------------------------- GM storage, requests
function FakeStore(values) {
  this.values = {};
  this.sets = [];
  for (var name in values || {}) this.values[name] = values[name];
}
FakeStore.prototype.getValue = function (name, fallback) {
  return Object.prototype.hasOwnProperty.call(this.values, name)
    ? JSON.parse(JSON.stringify(this.values[name])) : fallback;
};
FakeStore.prototype.setValue = function (name, value) {
  this.sets.push([name, value]);
  this.values[name] = JSON.parse(JSON.stringify(value));
};
FakeStore.prototype.setCount = function (name) {
  var n = 0;
  for (var i = 0; i < this.sets.length; i++) if (this.sets[i][0] === name) n++;
  return n;
};

function parseUrl(url) {
  var match = /^http:\/\/127\.0\.0\.1:(\d+)(\/[^?]*)(\?.*)?$/.exec(url);
  if (!match) return null;
  var query = {};
  if (match[3]) {
    match[3].slice(1).split('&').forEach(function (part) {
      var at = part.indexOf('=');
      query[part.slice(0, at)] = part.slice(at + 1);
    });
  }
  return { port: Number(match[1]), path: match[2], query: query };
}

function proofHeaders(proof) {
  return 'content-type: application/json\r\nX-CrossFX-Proof: ' + proof + '\r\ncache-control: no-store\r\n';
}

// A fake CrossFX: answers /v1/hello and /v1/state like design §2.2-2.3.
function FakeServer(state) {
  this.key = TEST_KEY;
  this.proof = TEST_PROOF;
  this.state = {
    instance: TEST_INSTANCE,
    version: 3,
    mode_since: 2,
    mode: 'slowed',
    rate: 0.85,
    preserves_pitch: false,
    poll_ms: 500,
    sites: { rev: 1, hook: ['open.spotify.com', 'soundcloud.com', 'music.apple.com'],
      guard: ['open.spotify.com', 'music.apple.com'], skip: [] },
  };
  for (var name in state || {}) this.state[name] = state[name];
  this.queries = [];
  this.status = 'up';   // 'up', 'busy' (503), 'noproof', 'notfound'
  this.latency = 1;
}
FakeServer.prototype.answer = function (parsed, headers) {
  this.queries.push({ path: parsed.path, query: parsed.query });
  if (this.status === 'busy') return { status: 503, responseHeaders: 'retry-after: 1\r\n', responseText: '' };
  if (headers['X-CrossFX-Key'] !== this.key || this.status === 'notfound') {
    return { status: 404, responseHeaders: '', responseText: '' };
  }
  var proof = this.status === 'noproof' ? '' : proofHeaders(this.proof);
  if (parsed.path === '/v1/hello') {
    return { status: 200, responseHeaders: proof, responseText: JSON.stringify({ app: 'CrossFX', version: '1.1.0',
      api: 1, script: 1, instance: this.state.instance }) };
  }
  if (parsed.path !== '/v1/state') return { status: 404, responseHeaders: '', responseText: '' };
  var q = parsed.query;
  var rev = this.state.sites ? this.state.sites.rev : 0;
  if (q.i === this.state.instance && q.v === String(this.state.version) && q.k === String(rev)) {
    return { status: 204, responseHeaders: proof, responseText: '' };
  }
  var body = { app: 'CrossFX', api: 1 };
  for (var name in this.state) if (name !== 'sites') body[name] = this.state[name];
  if (this.state.sites && q.k !== String(rev)) body.sites = this.state.sites;
  return { status: 200, responseHeaders: proof, responseText: JSON.stringify(body) };
};

// The manager's GM_xmlhttpRequest. Each port has a behaviour: 'refuse' (onerror after 1 ms),
// 'hang' (nothing), a FakeServer, or a function(parsed, options) returning a response object or
// one of those strings. Every call is logged with its options.
function FakeNet(clock) {
  this.clock = clock;
  this.log = [];
  this.ports = {};
  var self = this;
  this.request = function (options) {
    self.log.push(options);
    var parsed = parseUrl(options.url);
    var behaviour = parsed ? self.ports[parsed.port] : 'refuse';
    if (behaviour === undefined) behaviour = 'refuse';
    var response = behaviour;
    var latency = 1;
    if (behaviour instanceof FakeServer) {
      if (behaviour.status === 'down') response = 'refuse';
      else if (behaviour.status === 'hang') response = 'hang';
      else response = behaviour.answer(parsed, options.headers || {});
      latency = behaviour.latency;
    } else if (typeof behaviour === 'function') {
      response = behaviour(parsed, options);
    }
    if (response && typeof response === 'object' && response.delay !== undefined) latency = response.delay;
    if (response === 'refuse') {
      clock.setTimer(function () {
        options.onerror({});
      }, 1);
    } else if (response === 'hang') {
      // never answers
    } else {
      clock.setTimer(function () {
        options.onload(response);
      }, latency);
    }
  };
}
FakeNet.prototype.urls = function () {
  return this.log.map(function (o) {
    return o.url;
  });
};
FakeNet.prototype.count = function (path) {
  var n = 0;
  for (var i = 0; i < this.log.length; i++) if (!path || this.log[i].url.indexOf(path) >= 0) n++;
  return n;
};

// --------------------------------------------------------------------------------- environment
// options: url, readyState, scripts, store (initial GM values; default: seen a minute ago),
// info (GM_info; default Tampermonkey raw), config, server (FakeServer or false), ports (extra
// per-port behaviours), page (override env.page), exportFunction, noStart.
function makeEnv(options) {
  options = options || {};
  var clock = options.clock || new FakeClock();
  var page = makePage({ url: options.url, readyState: options.readyState, scripts: options.scripts,
    clock: clock, top: options.top, navigator: options.navigator, pitchNames: options.pitchNames,
    noRoot: options.noRoot });
  var store = new FakeStore(options.store === undefined ? { seen_ms: clock.t - 60000 } : options.store);
  var net = new FakeNet(clock);
  var server = options.server === undefined ? new FakeServer() : options.server;
  if (server) net.ports[27463] = server;
  for (var port in options.ports || {}) net.ports[port] = options.ports[port];
  var env = {
    config: options.config === undefined ? testConfig() : options.config,
    request: net.request,
    getValue: function (name, fallback) {
      return store.getValue(name, fallback);
    },
    setValue: function (name, value) {
      store.setValue(name, value);
    },
    info: options.info === undefined ? { scriptHandler: 'Tampermonkey', sandboxMode: 'raw' } : options.info,
    win: page.win,
    page: options.page || page.win,
    exportFunction: options.exportFunction,
    now: function () {
      return clock.t;
    },
    setTimer: function (fn, ms) {
      return clock.setTimer(fn, ms);
    },
    clearTimer: function (id) {
      clock.clearTimer(id);
    },
    randomHex: function () {
      return '0123456789abcdef';
    },
  };
  return { env: env, clock: clock, page: page, win: page.win, doc: page.doc, store: store, net: net,
    server: server };
}

function boot(options) {
  var t = makeEnv(options);
  t.cf = createCrossfx(t.env);
  if (!(options && options.noStart)) t.cf.start();
  return t;
}

// Shortcut: an attached, playing media element, started the way a page starts it.
function playingMedia(t, props) {
  var el = t.page.media(props);
  el.play();
  t.clock.advance(5);
  return el;
}

// A small deterministic random source for the fuzz cases.
function Lcg(seed) {
  this.s = seed >>> 0;
}
Lcg.prototype.next = function () {
  this.s = (Math.imul(this.s, 1664525) + 1013904223) >>> 0;
  return this.s / 4294967296;
};
Lcg.prototype.pick = function (list) {
  return list[Math.floor(this.next() * list.length)];
};

function lastQuery(server, path) {
  for (var i = server.queries.length - 1; i >= 0; i--) {
    if (!path || server.queries[i].path === path) return server.queries[i].query;
  }
  return null;
}
