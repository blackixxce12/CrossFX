// SPDX-License-Identifier: AGPL-3.0-or-later
// The template's text: the metadata block exactly as design §2.1 gives it, the placeholders,
// the tokens it must never contain, and the inert bootstrap.

function templateSource() {
  return typeof CROSSFX_TEMPLATE_SOURCE === 'string' ? CROSSFX_TEMPLATE_SOURCE : null;
}

function metadataLines(source) {
  var lines = source.split(/\r?\n/);
  var start = lines.indexOf('// ==UserScript==');
  var end = lines.indexOf('// ==/UserScript==');
  return lines.slice(start, end + 1);
}

test('template: the metadata block is the design\'s, line for line', function () {
  var source = templateSource();
  if (source === null) return;
  var expected = [
    '// ==UserScript==',
    '// @name         CrossFX speed modes',
    '// @name:{LANG}  {NAME}',
    '// @namespace    https://github.com/blackixxce12/CrossFX',
    '// @version      {SCRIPT_REV}',
    '// @description  Normal / Slowed / Speed / Slowed + Reverb modes of CrossFX for web players',
    '// @description:{LANG} {DESCRIPTION}',
    '// @author       CrossFX contributors',
    '// @license      AGPL-3.0-or-later',
    '// @homepageURL  https://github.com/blackixxce12/CrossFX',
    '// @supportURL   https://github.com/blackixxce12/CrossFX/issues',
    '// @icon         data:image/png;base64,{ICON_32}',
    '// @match        *://*/*',
    '// @exclude      *://meet.google.com/*',
    '// @exclude      *://zoom.us/*',
    '// @exclude      *://*.zoom.us/*',
    '// @exclude      *://teams.microsoft.com/*',
    '// @exclude      *://teams.live.com/*',
    '// @exclude      *://teams.cloud.microsoft/*',
    '// @exclude      *://web.telegram.org/*',
    '// @exclude      *://web.whatsapp.com/*',
    '// @exclude      *://discord.com/*',
    '// @exclude      *://*.discord.com/*',
    '// @exclude      *://app.slack.com/*',
    '// @exclude      *://*.itch.zone/*',
    '// @exclude      *://itch.io/*',
    '// @exclude      *://*.itch.io/*',
    '// @exclude      *://poki.com/*',
    '// @exclude      *://*.poki.com/*',
    '// @exclude      *://*.poki-gdn.com/*',
    '// @exclude      *://crazygames.com/*',
    '// @exclude      *://*.crazygames.com/*',
    '// @run-at       document-start',
    '// @sandbox      raw',
    '// @inject-into  auto',
    '// @grant        GM_xmlhttpRequest',
    '// @grant        GM_getValue',
    '// @grant        GM_setValue',
    '// @grant        GM_info',
    '// @connect      127.0.0.1',
    '// @updateURL    none',
    '// @downloadURL  none',
    '// ==/UserScript==',
  ];
  assert.deepEqual(metadataLines(source), expected);
  var lines = source.split(/\r?\n/);
  var end = lines.indexOf('// ==/UserScript==');
  assert.equal(lines[end + 1], '// {FALLBACK_NOTE}', 'the fallback note comes right after the block');
  assert.equal(lines[end + 2], '// SPDX-License-Identifier: AGPL-3.0-or-later');
});

test('template: @name and @namespace are pinned (a change makes a duplicate in every manager)', function () {
  var source = templateSource();
  if (source === null) return;
  var meta = metadataLines(source);
  assert.equal(meta.filter(function (l) { return /^\/\/ @name\s/.test(l); }).join('|'),
    '// @name         CrossFX speed modes');
  assert.equal(meta.filter(function (l) { return /^\/\/ @namespace\s/.test(l); }).join('|'),
    '// @namespace    https://github.com/blackixxce12/CrossFX');
});

test('template: no automatic updates, both keys none, and no http:// URL in the metadata', function () {
  var source = templateSource();
  if (source === null) return;
  var meta = metadataLines(source);
  assert.equal(meta.filter(function (l) { return /^\/\/ @updateURL\s+none$/.test(l); }).length, 1);
  assert.equal(meta.filter(function (l) { return /^\/\/ @downloadURL\s+none$/.test(l); }).length, 1);
  assert.equal(meta.filter(function (l) { return /@(updateURL|downloadURL|installURL)/.test(l); }).length, 2);
  assert(!/http:\/\//.test(meta.join('\n')), 'an http:// URL in the metadata');
  assert(!/localhost/.test(source), 'localhost anywhere in the template');
});

test('template: @connect names 127.0.0.1 only, and the grants are exactly the four', function () {
  var source = templateSource();
  if (source === null) return;
  var meta = metadataLines(source);
  assert.deepEqual(meta.filter(function (l) { return /@connect/.test(l); }), ['// @connect      127.0.0.1']);
  assert.deepEqual(meta.filter(function (l) { return /@grant/.test(l); }).map(function (l) {
    return l.split(/\s+/).pop();
  }), ['GM_xmlhttpRequest', 'GM_getValue', 'GM_setValue', 'GM_info']);
  assert(!/@require|@resource|@noframes/.test(meta.join('\n')));
});

test('template: exactly one code placeholder, a string literal', function () {
  var source = templateSource();
  if (source === null) return;
  assert.equal(source.split('{CONFIG}').length - 1, 1, 'the CONFIG token appears once');
  assert.equal(source.split('const CONFIG_JSON = "{CONFIG}";').length - 1, 1);
  assert.equal(CONFIG_JSON, '{CONFIG}');
  var code = source.split(/\r?\n/).filter(function (l) { return !/^\s*\/\//.test(l); }).join('\n');
  var braces = code.match(/\{[A-Z_0-9]+\}/g) || [];
  assert.deepEqual(braces, ['{CONFIG}'], 'placeholders outside the comments');
});

// Fix sa11: the note placeholder stands after "// ", and the filler writes the first line as it
// is and each further one as a newline, "// ", the line. Every note line then has one marker.
test('template: the fallback note placeholder, filled as documented, gives lines with one comment marker each', function () {
  var source = templateSource();
  if (source === null) return;
  var lines = source.split(/\r?\n/);
  var at = lines.indexOf('// ==/UserScript==');
  assert.equal(lines[at + 1], '// {FALLBACK_NOTE}', 'the placeholder line right after the metadata');
  assert.equal(source.split('{FALLBACK_NOTE}').length - 1, 1, 'once');
  var wrapped = ['If you see this text instead of an install page:', 'install Tampermonkey or Violentmonkey,',
    'or choose Import from URL in the manager.'];
  var filled = source.replace('{FALLBACK_NOTE}', wrapped.join('\n// ')).split(/\r?\n/);
  for (var i = 0; i < wrapped.length; i++) {
    assert.equal(filled[at + 1 + i], '// ' + wrapped[i]);
    assert(filled[at + 1 + i].indexOf('// //') !== 0, 'no doubled marker');
  }
  assert.equal(filled[at + 1 + wrapped.length], '// SPDX-License-Identifier: AGPL-3.0-or-later');
});

test('template: none of the forbidden tokens (Trusted Types, no observers, no text-form patch)', function () {
  var source = templateSource();
  if (source === null) return;
  var forbidden = [
    /\binnerHTML\b/, /\bouterHTML\b/, /\binsertAdjacentHTML\b/, /\bdocument\.write/, /\beval\s*\(/,
    /\bnew\s+Function\b/, /\bFunction\s*\(/, /\bscript\.text\b/, /\.text\s*=/,
    /setTimeout\s*\(\s*['"`]/, /setInterval\s*\(\s*['"`]/, /\btoString\b/, /\bMutationObserver\b/,
    /\bimportScripts\b/, /\bAudioWorklet\b/, /@require/, /\bcssText\b/, /setAttribute\(\s*['"]style/,
    /createElement\(\s*['"](style|script|img|link|iframe)/, /\.style\.(?!setProperty)/,
  ];
  for (var i = 0; i < forbidden.length; i++) {
    assert(!forbidden[i].test(source), 'forbidden token ' + forbidden[i]);
  }
});

test('template: the request URL prefix is the one literal, built from 127.0.0.1 and the ports', function () {
  var source = templateSource();
  if (source === null) return;
  var urls = source.match(/['"]https?:\/\/[^'"]*['"]/g) || [];
  assert.deepEqual(urls, ["'http://127.0.0.1:'", "'http://127.0.0.1:'"]);
  assert(/Object\.freeze\(\[27463, 21463, 23463, 25463\]\)/.test(source));
});

test('template: the unfilled bootstrap is inert (no GM functions, CONFIG_JSON does not parse)', function () {
  assert.equal(typeof createCrossfx, 'function');
  assert.equal(typeof crossfxBootstrap, 'function');
  assert.equal(crossfxBootstrap({}), null);
  assert.throws(function () {
    JSON.parse(CONFIG_JSON);
  });
  var t = makeEnv();
  var scope = { xhr: t.net.request, getValue: t.env.getValue, setValue: t.env.setValue, win: t.win,
    configJson: CONFIG_JSON };
  assert.equal(crossfxBootstrap(scope), null, 'unfilled configuration');
  assert.equal(t.win.listenerCount(), 0);
  assert.equal(t.net.log.length, 0);
});
