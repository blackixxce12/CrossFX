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
      if (event.stopped) return;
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
    nodeType: 1,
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
    origin: match[1] + '//' + match[2] + (match[3] ? ':' + match[3] : ''),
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
  // The window's natives as WebIDL makes them: an undefined (or null) receiver is the window
  // itself, the window is fine, anything else, such as a manager's wrapper object, throws
  // "Illegal invocation". The script calls them with undefined (fix sb6).
  ['addEventListener', 'removeEventListener', 'dispatchEvent', 'setTimeout', 'clearTimeout'].forEach(function (name) {
    var impl = win[name];
    win[name] = function () {
      'use strict';   // an undefined receiver stays undefined
      var self = this === undefined || this === null ? win : this;
      if (self !== win) throw new TypeError('Illegal invocation');
      return impl.apply(win, arguments);
    };
  });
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
    root.children = [];
    root.appendChild = function (child) {
      child.parentNode = this;
      this.children.push(child);
      return child;
    };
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
        // Chromium's range: 0 is taken (it pauses), anything else outside 0.0625-16 refused.
        if (value !== 0 && (value < 0.0625 || value > 16)) {
          var error = new Error('The provided playback rate (' + value + ') is not in the supported playback range.');
          error.name = 'NotSupportedError';
          throw error;
        }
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
  win.innerWidth = 1280;
  win.innerHeight = 720;
  // The nodes a script may add to the page (the badge): a small tree with attributes, inline
  // style by setProperty alone, popovers, focus, and events that go up to the shadow root.
  // `win.noPopover`: an engine without them. `doc.created` has every node made.
  doc.created = [];
  doc.createElement = function (name) {
    var node = makeTarget(Object.create(Element.prototype));
    var plain = makeElement(name);
    for (var key in plain) node[key] = plain[key];
    node.children = [];
    node.parentNode = null;
    node.textContent = '';
    node.disabled = false;
    node.styles = {};
    node.style = { setProperty: function (property, value, priority) {
      if (property === 'all') node.styles = {};
      node.styles[property] = value + (priority ? ' !' + priority : '');
    } };
    node.removeAttribute = function (attribute) {
      delete this._attributes[attribute];
      if (attribute === 'popover') this.shown = false;
    };
    node.appendChild = appendChild;
    node.remove = function () {
      if (this.parentNode === null) return;
      this.parentNode.children.splice(this.parentNode.children.indexOf(this), 1);
      this.parentNode = null;
      this.shown = false;
    };
    Object.defineProperty(node, 'isConnected', { get: function () {
      var up = this;
      while (up.parentNode || up.host) up = up.parentNode || up.host;
      return up === doc.documentElement;
    } });
    node.focus = function () { doc.focused = this; };
    node.box = { width: 80, height: 28 };
    node.getBoundingClientRect = function () {
      // A media element shows none of its children.
      if (this.parentNode instanceof HTMLMediaElement) return { left: 0, bottom: 0, right: 0, top: 0, width: 0, height: 0 };
      var left = parseFloat(this.styles.left);
      var bottom = win.innerHeight - parseFloat(this.styles.bottom);
      return { left: left, bottom: bottom, right: left + this.box.width, top: bottom - this.box.height,
        width: this.box.width, height: this.box.height };
    };
    if (!win.noPopover) {
      node.showPopover = function () {
        if (!this.hasAttribute('popover') || !this.isConnected || this.shown) throw new Error('InvalidStateError');
        this.shown = true;
        doc.lifted = (doc.lifted || 0) + 1;
      };
    }
    doc.created.push(node);
    return node;
  };
  function appendChild(child) {
    if (child.parentNode) child.remove();
    child.parentNode = this;
    this.children.push(child);
    return child;
  }
  if (doc.documentElement !== null) {
    doc.documentElement.children = [];
    doc.documentElement.appendChild = appendChild;
  }

  // Event path of a media event: the open shadow root it lives in (media events are not
  // composed and stop there), else the window when the element is in the document, else none;
  // then the element itself. An element the page took out of the document (`isConnected` set
  // false by a test) has no path to the window either: its events reach no window listener.
  function fire(type) {
    var event = new FakeEvent(type);
    event.target = this;
    if (this._root) this._root._fire(event, 'capture');
    else if (this._attached && this.isConnected !== false) win._fire(event, 'capture');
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
      el.children = [];
      el.parentNode = el._attached ? doc.documentElement : null;
      el.appendChild = appendChild;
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
    gesture: function (type, path, trusted) {
      var event = new FakeEvent(type);
      event.isTrusted = trusted === true;
      event.target = path && path.length ? path[0] : win;
      event.composedPath = function () {
        return (path || []).slice();
      };
      win._fire(event, 'capture');
    },
    // The user's own key on `target` (default: the body, i.e. nothing in particular), which has the
    // focus. `props`: code, key, shiftKey, repeat and the like, and `path` for composedPath().
    // Returns the event: `prevented`, and `stopped` once nobody after the listener got it.
    key: function (type, props, target) {
      var event = new FakeEvent(type);
      event.isTrusted = true;
      event.shiftKey = event.ctrlKey = event.altKey = event.metaKey = event.repeat = false;
      event.prevented = event.stopped = false;
      event.preventDefault = function () { this.prevented = true; };
      event.stopImmediatePropagation = function () { this.stopped = true; };
      event.target = target || makeElement('body');
      doc.activeElement = event.target;
      event.composedPath = function () {
        return this.path || [this.target, doc, win];
      };
      for (var name in props || {}) event[name] = props[name];
      win._fire(event, 'capture');
      return event;
    },
    // The user's own event on a node of the badge, up to its shadow root and out of it to the page
    // unless something stops it; `isTrusted: false` in `props` is the page's. Returns the event.
    press: function (node, type, props) {
      var event = new FakeEvent(type);
      event.isTrusted = true;
      event.detail = 1;
      event.button = 0;
      event.left = true;         // it left the shadow tree
      event.prevented = false;
      event.stopPropagation = function () { this.left = false; };
      event.preventDefault = function () { this.prevented = true; };
      event.target = node;
      for (var name in props || {}) event[name] = props[name];
      if (node.disabled && type === 'click') return event;
      for (var at = node; at && event.left; at = at.parentNode) at._fire(event, 'target');
      return event;
    },
    // An event of the window itself, or of a node in it seen on its way down: blur, pagehide.
    windowEvent: function (type, target) {
      var event = new FakeEvent(type);
      event.isTrusted = true;
      event.target = target || win;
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

// A real answer without the proof still has header text; none at all is a bare answer (b11).
var PLAIN_HEADERS = 'content-length: 0\r\ncache-control: no-store\r\n';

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
  // The site rules of 1.3.0: a site's fingerprint -> what the frame's answer then says instead.
  this.siteRules = {};
}
// The rule of the first fingerprint of `u`, then `y`, that has one; null without one.
FakeServer.prototype.ruleFor = function (query) {
  var prints = (query.u || '') + (query.y || '');
  for (var i = 0; i < prints.length; i += 16) {
    var rule = this.siteRules[prints.slice(i, i + 16)];
    if (rule) return rule;
  }
  return null;
};
FakeServer.prototype.answer = function (parsed, headers) {
  this.queries.push({ path: parsed.path, query: parsed.query });
  if (this.status === 'busy') return { status: 503, responseHeaders: 'retry-after: 1\r\n', responseText: '' };
  if (headers['X-CrossFX-Key'] !== this.key || this.status === 'notfound') {
    return { status: 404, responseHeaders: PLAIN_HEADERS, responseText: '' };
  }
  var proof = this.status === 'noproof' ? PLAIN_HEADERS : proofHeaders(this.proof);
  if (parsed.path === '/v1/hello') {
    return { status: 200, responseHeaders: proof, responseText: JSON.stringify({ app: 'CrossFX', version: '1.1.0',
      api: 1, script: 1, instance: this.state.instance }) };
  }
  if (parsed.path !== '/v1/state') return { status: 404, responseHeaders: PLAIN_HEADERS, responseText: '' };
  var q = parsed.query;
  var rev = this.state.sites ? this.state.sites.rev : 0;
  if (q.i === this.state.instance && q.v === String(this.state.version) && q.k === String(rev)) {
    return { status: 204, responseHeaders: proof, responseText: '' };
  }
  var body = { app: 'CrossFX', api: 1 };
  for (var name in this.state) if (name !== 'sites') body[name] = this.state[name];
  var rule = this.state.rules ? this.ruleFor(q) : null;
  for (var changed in rule || {}) body[changed] = rule[changed];
  if (rule) body.rule = true;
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
    // The manager's handle: abort() ends the request, and no callback of it runs afterwards
    // (the script passes no onabort).
    var handle = { aborted: false, url: options.url };
    handle.abort = function () {
      handle.aborted = true;
      self.aborts.push(options.url);
    };
    self.handles.push(handle);
    if (response === 'refuse') {
      clock.setTimer(function () {
        if (!handle.aborted) options.onerror({});
      }, 1);
    } else if (response === 'hang') {
      // never answers
    } else {
      clock.setTimer(function () {
        if (!handle.aborted) options.onload(response);
      }, latency);
    }
    return handle;
  };
  this.aborts = [];
  this.handles = [];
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
// per-port behaviours), page (override env.page), exportFunction, noStart, clock, navigator,
// audio (a FakeAudio: its constructor becomes the window's AudioContext).
function makeEnv(options) {
  options = options || {};
  var clock = options.clock || new FakeClock();
  var page = makePage({ url: options.url, readyState: options.readyState, scripts: options.scripts,
    clock: clock, top: options.top, navigator: options.navigator, pitchNames: options.pitchNames,
    noRoot: options.noRoot });
  if (options.audio) {
    page.win.AudioContext = options.audio.Ctor;
    page.win.DynamicsCompressorNode = options.audio.Compressor;
  }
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

// ---------------------------------------------------------------------------------- Web Audio
// A fake Web Audio for the in-page reverb (design §4.6, §8.2): contexts whose initial state the
// test chooses, nodes that remember their connections, AudioParams that log their automation,
// buffers with real Float32Array channels. options: clock (for currentTime and the timers),
// state ('running' default, or 'suspended'), startAfter (ms: a suspended context starts by
// itself then), resumeWorks (default true; or a function), sampleRate (48000), makeupGain (the
// compressor has the attribute), noResponse (getFrequencyResponse throws), throwFor(el)
// (createMediaElementSource throws for it), throwOnCreate.
// `value` is the param's current value; setting it (like the real attribute) also makes it the
// target, i.e. where the param ends up.
function FakeParam(value) {
  this._value = value;
  this.target = value;
  this.calls = [];
}
Object.defineProperty(FakeParam.prototype, 'value', {
  get: function () {
    return this._value;
  },
  set: function (value) {
    this._value = value;
    this.target = value;
  },
});
FakeParam.prototype.cancelScheduledValues = function (t) {
  this.calls.push(['cancel', t]);
};
FakeParam.prototype.setTargetAtTime = function (value, t, timeConstant) {
  this.calls.push(['target', value, t, timeConstant]);
  this.target = value;
};
FakeParam.prototype.setValueAtTime = function (value, t) {
  this.calls.push(['set', value, t]);
  this.target = value;
};
FakeParam.prototype.linearRampToValueAtTime = function (value, t) {
  this.calls.push(['linear', value, t]);
  this.target = value;
};
FakeParam.prototype.last = function () {
  return this.calls.length ? this.calls[this.calls.length - 1] : null;
};

function FakeNode(ctx, kind) {
  this.context = ctx;
  this.kind = kind;
  this.outputs = [];
  this.inputs = [];
  ctx.nodes.push(this);
}
FakeNode.prototype.connect = function (destination) {
  if (!(destination instanceof FakeNode)) throw new TypeError('not a node');
  this.outputs.push(destination);
  destination.inputs.push(this);
  return destination;
};
FakeNode.prototype.disconnect = function (destination) {
  var self = this;
  var keep = [];
  this.outputs.forEach(function (out) {
    if (destination !== undefined && out !== destination) {
      keep.push(out);
      return;
    }
    var at = out.inputs.indexOf(self);
    if (at >= 0) out.inputs.splice(at, 1);
  });
  this.outputs = keep;
};

function FakeAudio(options) {
  options = options || {};
  var audio = this;
  var clock = options.clock;
  this.contexts = [];
  this.created = 0;
  this.resumes = 0;
  this.sources = [];
  this.sourceCalls = 0;
  this.options = options;
  function AudioContext() {
    if (options.throwOnCreate) throw new Error('NotSupportedError');
    audio.created++;
    makeTarget(this);
    this.state = options.state || 'running';
    this.sampleRate = options.sampleRate || 48000;
    this._t0 = clock ? clock.t : 0;
    this.nodes = [];
    this.destination = new FakeNode(this, 'destination');
    audio.contexts.push(this);
    var self = this;
    if (this.state === 'suspended' && options.startAfter !== undefined && clock) {
      clock.setTimer(function () {
        self.setState('running');
      }, options.startAfter);
    }
  }
  Object.defineProperty(AudioContext.prototype, 'currentTime', {
    get: function () {
      return clock ? (clock.t - this._t0) / 1000 : 0;
    },
  });
  AudioContext.prototype.setState = function (state) {
    this.state = state;
    var event = new FakeEvent('statechange');
    event.target = this;
    this._fire(event, 'target');
  };
  AudioContext.prototype.resume = function () {
    audio.resumes++;
    var self = this;
    var works = typeof options.resumeWorks === 'function' ? options.resumeWorks() : options.resumeWorks !== false;
    return new Promise(function (resolve) {
      if (works && clock) {
        clock.setTimer(function () {
          self.setState('running');
          resolve();
        }, 2);
      }
    });
  };
  AudioContext.prototype.createGain = function () {
    var node = new FakeNode(this, 'gain');
    node.gain = new FakeParam(1);
    return node;
  };
  AudioContext.prototype.createBiquadFilter = function () {
    var node = new FakeNode(this, 'biquad');
    node.type = 'lowpass';
    node.frequency = new FakeParam(350);
    node.Q = new FakeParam(1);
    // The spec's biquad (Web Audio, BiquadFilterNode): for lowpass and highpass Q is in dB,
    // alpha = sin(w0) / (2 * 10^(Q / 20)) (fix sc3); |H| at each frequency of the digital filter.
    var rate = this.sampleRate;
    node.getFrequencyResponse = function (freqs, mag, phase) {
      if (options.noResponse) throw new Error('not supported');
      var w0 = 2 * Math.PI * node.frequency.value / rate;
      var cos0 = Math.cos(w0);
      var alpha = Math.sin(w0) / (2 * Math.pow(10, node.Q.value / 20));
      var high = node.type === 'highpass';
      var b0 = high ? (1 + cos0) / 2 : (1 - cos0) / 2;
      var b1 = high ? -(1 + cos0) : 1 - cos0;
      var b2 = b0;
      var a0 = 1 + alpha;
      var a1 = -2 * cos0;
      var a2 = 1 - alpha;
      for (var i = 0; i < freqs.length; i++) {
        var w = 2 * Math.PI * freqs[i] / rate;
        // z^-1 = e^(-jw), z^-2 = e^(-2jw)
        var nr = b0 + b1 * Math.cos(w) + b2 * Math.cos(2 * w);
        var ni = -b1 * Math.sin(w) - b2 * Math.sin(2 * w);
        var dr = a0 + a1 * Math.cos(w) + a2 * Math.cos(2 * w);
        var di = -a1 * Math.sin(w) - a2 * Math.sin(2 * w);
        mag[i] = Math.sqrt((nr * nr + ni * ni) / (dr * dr + di * di));
        phase[i] = Math.atan2(ni, nr) - Math.atan2(di, dr);
      }
    };
    return node;
  };
  AudioContext.prototype.createDelay = function (max) {
    var node = new FakeNode(this, 'delay');
    node.maxDelayTime = max === undefined ? 1 : max;
    node.delayTime = new FakeParam(0);
    return node;
  };
  AudioContext.prototype.createChannelSplitter = function (channels) {
    var node = new FakeNode(this, 'splitter');
    node.numberOfOutputs = channels === undefined ? 6 : channels;
    return node;
  };
  AudioContext.prototype.createChannelMerger = function (channels) {
    var node = new FakeNode(this, 'merger');
    node.numberOfInputs = channels === undefined ? 6 : channels;
    return node;
  };
  // The WaveShaperNode keeps its curve as given (the real one copies it) and its oversample.
  AudioContext.prototype.createWaveShaper = function () {
    var node = new FakeNode(this, 'waveshaper');
    node.curve = null;
    node.oversample = 'none';
    return node;
  };
  AudioContext.prototype.createConvolver = function () {
    var node = new FakeNode(this, 'convolver');
    var buffer = null;
    node.normalize = true;
    node.normalizeAtSet = null;
    Object.defineProperty(node, 'buffer', {
      get: function () {
        return buffer;
      },
      set: function (value) {
        node.normalizeAtSet = node.normalize;
        buffer = value;
      },
    });
    return node;
  };
  AudioContext.prototype.createDynamicsCompressor = function () {
    audio.compressorFactory++;
    return new DynamicsCompressorNode(this);
  };
  // The compressor as the spec has it (fix sc7). With `makeupGain` (options.makeupGain): the
  // attribute is on the prototype; automatic unless the constructor got a number for it, and
  // an automatic one refuses every write of its value with InvalidStateError. Its value is the
  // spec's automatic makeup for the node's settings at construction. options.ignoreMakeupOption:
  // a constructor that takes no makeupGain option (stays automatic).
  function DynamicsCompressorNode(ctx, opts) {
    FakeNode.call(this, ctx, 'compressor');
    opts = opts || {};
    var pick = function (name, fallback) {
      return typeof opts[name] === 'number' ? opts[name] : fallback;
    };
    this.threshold = new FakeParam(pick('threshold', -24));
    this.knee = new FakeParam(pick('knee', 30));
    this.ratio = new FakeParam(pick('ratio', 12));
    this.attack = new FakeParam(pick('attack', 0.003));
    this.release = new FakeParam(pick('release', 0.25));
    this.constructedWith = opts;
    if (options.makeupGain) {
      var automatic = options.ignoreMakeupOption || typeof opts.makeupGain !== 'number';
      var t = this.threshold.value;
      var full = t + (0 - t) / this.ratio.value;   // a hard knee, as the script sets it
      this._makeup = automatic ? -0.6 * full : opts.makeupGain;
      this._automatic = automatic;
    }
  }
  DynamicsCompressorNode.prototype = Object.create(FakeNode.prototype);
  if (options.makeupGain) {
    Object.defineProperty(DynamicsCompressorNode.prototype, 'makeupGain', {
      get: function () {
        var node = this;
        var param = new FakeParam(node._makeup);
        var locked = function () {
          if (!node._automatic) return;
          var error = new Error('InvalidStateError');
          error.name = 'InvalidStateError';
          throw error;
        };
        Object.defineProperty(param, 'value', {
          get: function () {
            return node._makeup;
          },
          set: function (value) {
            locked();
            node._makeup = value;
          },
        });
        ['setValueAtTime', 'setTargetAtTime', 'linearRampToValueAtTime', 'cancelScheduledValues'].forEach(function (m) {
          param[m] = function () {
            locked();
          };
        });
        return param;
      },
    });
  }
  this.compressorFactory = 0;
  this.Compressor = DynamicsCompressorNode;
  // suspend(): the context is suspended a moment later, with its statechange.
  AudioContext.prototype.suspend = function () {
    audio.suspends++;
    var self = this;
    return new Promise(function (resolve) {
      if (clock) {
        clock.setTimer(function () {
          self.setState('suspended');
          resolve();
        }, 1);
      }
    });
  };
  this.suspends = 0;
  AudioContext.prototype.createBuffer = function (channels, length, sampleRate) {
    var data = [];
    for (var i = 0; i < channels; i++) data.push(new Float32Array(length));
    return {
      numberOfChannels: channels,
      length: length,
      sampleRate: sampleRate,
      getChannelData: function (i) {
        return data[i];
      },
    };
  };
  AudioContext.prototype.createMediaElementSource = function (el) {
    audio.sourceCalls++;
    if (el._audioSource || (options.throwFor && options.throwFor(el))) {
      var error = new Error('InvalidStateError');
      error.name = 'InvalidStateError';
      throw error;
    }
    var node = new FakeNode(this, 'source');
    node.mediaElement = el;
    el._audioSource = node;
    audio.sources.push(node);
    return node;
  };
  this.Ctor = AudioContext;
}
FakeAudio.prototype.context = function () {
  return this.contexts.length ? this.contexts[this.contexts.length - 1] : null;
};
FakeAudio.prototype.nodes = function (kind) {
  var out = [];
  this.contexts.forEach(function (ctx) {
    ctx.nodes.forEach(function (node) {
      if (!kind || node.kind === kind) out.push(node);
    });
  });
  return out;
};
// Convolvers still connected to the graph (an input and an output).
FakeAudio.prototype.liveConvolvers = function () {
  return this.nodes('convolver').filter(function (node) {
    return node.inputs.length > 0 && node.outputs.length > 0;
  });
};

// The in-page reverb's test setup: a page whose CrossFX serves Slowed + Reverb with the
// defaults of design §2.3, and a FakeAudio on its window. options: audio (FakeAudio options),
// navigator, reverb (overrides of the served reverb), state (overrides of the served state),
// url, store.
var REVERB_DEFAULTS = { algorithm: 'hall', strength: 50, pre_ms: 25, hp_hz: 180, lp_hz: 20000,
  damp_hz: 9200, rt60_s: 2.7, wet_db: -4, stereo_width: 1,
  crossfx_available: true, crossfx_engaged: false };
var TEST_BLOB = 'blob:https://example.com/7d1c5a0e-1b2c-4d3e-8f90-a1b2c3d4e5f6';

function reverbBoot(options) {
  options = options || {};
  var clock = new FakeClock();
  var audioOptions = { clock: clock };
  for (var a in options.audio || {}) audioOptions[a] = options.audio[a];
  var audio = new FakeAudio(audioOptions);
  var reverb = {};
  for (var r in REVERB_DEFAULTS) reverb[r] = REVERB_DEFAULTS[r];
  for (var o in options.reverb || {}) reverb[o] = options.reverb[o];
  var state = { mode: 'slowed_reverb', rate: 0.85, reverb: reverb };
  for (var s in options.state || {}) state[s] = options.state[s];
  var t = boot({ clock: clock, audio: audio, server: new FakeServer(state),
    navigator: options.navigator || { userAgentData: {} }, url: options.url, store: options.store });
  t.audio = audio;
  return t;
}

// A media element whose source is an MSE blob: URL unless `props.currentSrc` says otherwise.
function blobMedia(t, props) {
  props = props || {};
  if (!Object.prototype.hasOwnProperty.call(props, 'currentSrc')) props.currentSrc = TEST_BLOB;
  if (!Object.prototype.hasOwnProperty.call(props, 'readyState')) props.readyState = 4;
  return t.page.media(props);
}
function playBlob(t, props) {
  var el = blobMedia(t, props);
  el.play();
  t.clock.advance(5);
  return el;
}
// The script routes an element once it has played ROUTE_SETTLE_MS since its latest `playing`
// (fix sb3), at a timer, never inside a page event.
var ROUTE_SETTLE_MS = 300;
function settle(t) {
  t.clock.advance(ROUTE_SETTLE_MS + 5);
}
function playRouted(t, props) {
  var el = playBlob(t, props);
  settle(t);
  return el;
}
// A CORS-mode source as the engine loads it: crossorigin set, loadstart at readyState 0, then
// the metadata.
function corsMedia(t, props) {
  props = props || {};
  var all = { currentSrc: 'https://cdn.example.net/track.mp4', crossOrigin: 'anonymous', readyState: 0 };
  for (var name in props) all[name] = props[name];
  var el = t.page.media(all);
  el.fire('loadstart');
  return el;
}

// CrossFX changes something: a new version; `mode` changes also move mode_since. `reverb`
// fields are merged into the served reverb; `reverb: null` drops it.
function serve(t, changes) {
  var state = t.server.state;
  for (var name in changes) {
    if (name === 'reverb' && changes.reverb !== null) {
      var next = {};
      for (var a in state.reverb || REVERB_DEFAULTS) next[a] = (state.reverb || REVERB_DEFAULTS)[a];
      for (var b in changes.reverb) next[b] = changes.reverb[b];
      state.reverb = next;
    } else if (name === 'reverb') {
      delete state.reverb;
    } else {
      state[name] = changes[name];
    }
  }
  state.version++;
  if (changes.mode !== undefined) state.mode_since = state.version;
}
// The modes as CrossFX serves them (§2.3): reverb only in Slowed + Reverb.
function serveMode(t, mode) {
  if (mode === 'slowed_reverb') {
    serve(t, { mode: mode, rate: 0.85, reverb: {} });
  } else if (mode === 'original') {
    serve(t, { mode: mode, rate: null, reverb: null });
  } else {
    serve(t, { mode: mode, rate: mode === 'speed' ? 1.25 : 0.85, reverb: null });
  }
}
function lastState(t) {
  return lastQuery(t.server, '/v1/state');
}

// ------------------------------------------------------------------- window wrappers (sb6, R1)
var WINDOW_NATIVES = ['addEventListener', 'removeEventListener', 'dispatchEvent', 'setTimeout', 'clearTimeout'];
// Gecko's content-script world as the script sees it (fix R1): `window` is an Xray of the page's
// window, and the natives read through it are made in the sandbox's compartment. Called with
// an undefined receiver, Gecko takes the callee's global, the sandbox, which is not a Window:
// TypeError. Called with the Xray itself, they act on the real window. `calls` counts the calls
// per receiver kind.
function xrayWindow(win) {
  var xray = Object.create(win);
  xray.calls = { undefined: 0, xray: 0 };
  WINDOW_NATIVES.forEach(function (name) {
    var impl = win[name];
    xray[name] = function () {
      'use strict';
      if (this === undefined || this === null) {
        xray.calls.undefined++;
        throw new TypeError('\'' + name + '\' called on an object that does not implement interface Window.');
      }
      if (this !== xray) throw new TypeError('Illegal invocation');
      xray.calls.xray++;
      return impl.apply(win, arguments);
    };
  });
  return xray;
}
// A window whose natives take no receiver at all: every call throws.
function refusingWindow(win) {
  var wrapper = Object.create(win);
  WINDOW_NATIVES.forEach(function (name) {
    wrapper[name] = function () {
      throw new TypeError('refused');
    };
  });
  return wrapper;
}

// ----------------------------------------------------------------------- a playhead that moves
// Gives a media element a `currentTime` that runs with the clock at its rate while it plays, a
// `timeupdate` every 250 ms, `ended` at its end, and seeks that take `el.seekMs` (0) with their
// events. `el.onSeek(from, to)` may answer where the player goes instead. `el.engine`, when a test
// sets it, is an engine with a speed of its own: { rate, takes(value, before) }, where `takes` says
// whether a write of `value` to a `playbackRate` of `before` reaches it. `el.rounding`, in seconds:
// what the browser rounds `currentTime` down to.
function withPlayhead(t, el) {
  var clock = t.clock;
  var at = el.currentTime;
  var since = clock.t;
  var rate = el._rate;
  var paused = el.paused;
  var tick = function () {
    var speed = el.engine ? el.engine.rate : rate;
    if (!paused && !el.seeking && !el.ended) at = Math.min(el.duration, at + (clock.t - since) / 1000 * speed);
    since = clock.t;
  };
  el.seekMs = 0;
  el.seeking = false;
  el.seeks = [];
  Object.defineProperty(el, '_rate', { get: function () { return rate; },
    set: function (value) {
      tick();
      if (el.engine && el.engine.takes(value, rate)) el.engine.rate = value;
      rate = value;
    } });
  Object.defineProperty(el, 'paused', { get: function () { return paused; },
    set: function (value) { tick(); paused = value; } });
  Object.defineProperty(el, 'currentTime', {
    get: function () { tick(); return el.rounding ? Math.floor(at / el.rounding) * el.rounding : at; },
    set: function (value) {
      tick();
      var to = el.onSeek ? el.onSeek(at, value) : value;
      el.seeks.push([at, value]);
      if (to === null) return;
      at = Math.max(0, Math.min(el.duration, to));
      el.ended = false;
      el.seeking = true;
      clock.setTimer(function () { el.fire('seeking'); }, 0);
      clock.setTimer(function () {
        tick();
        el.seeking = false;
        el.fire('seeked');
      }, el.seekMs);
    },
  });
  var beat = function () {
    tick();
    if (!paused && !el.seeking && !el.ended) {
      el.fire('timeupdate');
      if (at >= el.duration) {
        el.ended = true;
        el.paused = true;
        el.fire('pause');
        el.fire('ended');
      }
    }
    clock.setTimer(beat, 250);
  };
  clock.setTimer(beat, 250);
  return el;
}
