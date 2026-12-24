'use strict';

const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { test } = require('node:test');
const { compileFunction } = require('node:vm');

// Give each desktop its own CommonJS module and browser bindings.
const filename = require.resolve('../../wiki/_assets/plugins/wiki-root-links/main.js');
const load = compileFunction(
  fs.readFileSync(filename, 'utf8'),
  ['require', 'module', 'document', 'window', 'Element'],
  { filename },
);

class Element {
  constructor(selector, ...children) {
    this.selector = selector;
    this.childNodes = children.map((child) =>
      typeof child === 'string'
        ? { nodeType: 3, TEXT_NODE: 3, data: child, childNodes: [] }
        : child,
    );
    for (const child of this.childNodes) child.parentElement = this;
  }

  closest(selector) {
    return this.selector === selector ? this : this.parentElement?.closest(selector) ?? null;
  }

  contains(node) {
    for (; node; node = node.parentElement) {
      if (node === this) return true;
    }
    return false;
  }
}

function desktop(t, { follow = true } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'wiki-root-links-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const vault = path.join(root, 'wiki');
  const manual = path.join(root, 'Manual');
  const source = 'chapter/note.md';
  const local = { path: 'Manual/First steps.md' };
  const page = path.join(manual, 'First steps.md');
  for (const file of [path.join(vault, source), path.join(vault, local.path), page]) {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, '');
  }
  const vaults = { wiki: { path: vault }, manual: { path: manual } };
  fs.writeFileSync(path.join(root, 'obsidian.json'), JSON.stringify({ vaults }));

  const events = [];
  const cleanups = [];
  const document = new EventEmitter();
  const window = { open: (uri) => events.push({ uri }) };
  class Plugin {
    register(cleanup) { cleanups.push(cleanup); }
    registerDomEvent(target, type, listener, options) {
      // Only capture listeners can stop a press before the editor gets it.
      if (options?.capture) target.on(type, listener);
      this.register(() => target.off(type, listener));
    }
  }
  class FileSystemAdapter {
    getBasePath() { return vault; }
  }
  class Notice {
    constructor(notice) { events.push({ notice }); }
  }
  function hostRequire(name) {
    if (name === 'obsidian') return { Plugin, FileSystemAdapter, Notice };
    if (name === 'electron') return { remote: { app: { getPath: () => root } } };
    return require(name);
  }

  const cache = Object.create({
    getFirstLinkpathDest() { return local; },
    getLinkpathDest() { return [local]; },
  });
  const workspace = Object.create(follow ? {
    openLinkText(...args) { events.push({ stock: args }); },
  } : {});
  const plugin = {};
  load(hostRequire, plugin, document, window, Element);
  const instance = new plugin.exports();
  instance.app = { metadataCache: cache, workspace, vault: { adapter: new FileSystemAdapter() } };
  instance.onload();
  const unload = () => cleanups.splice(0).forEach((cleanup) => cleanup());
  t.after(unload);
  const uri = 'obsidian://open?path=' + encodeURIComponent(page);
  return { root, vault, manual, source, local, cache, workspace, document, window, events, uri, unload };
}

test('only whole . and .. segments in a relative target suppress local resolution', (t) => {
  const { cache, source, local } = desktop(t);
  for (const link of ['.', '..', '\t ../file', 'a/./b', 'a/../b', '.. |alias', '.#heading']) {
    assert.equal(cache.getFirstLinkpathDest(link, source), null, link);
  }
  for (const link of ['/../x', '..\\file', '[../x', '.hidden', '.. #h', 'a#x/../b', 'a|x/../b']) {
    assert.equal(cache.getFirstLinkpathDest(link, source), local, link);
  }
});

test('a nested note opens only a registered sibling page, never the local namesake', async (t) => {
  const { root, vault, manual, source, local, cache, workspace, events, uri, unload } = desktop(t);
  const link = '../Manual/First steps#Setup|Start here';
  assert.equal(cache.getFirstLinkpathDest(link, source), null);
  assert.deepEqual(cache.getLinkpathDest(link, source), []);
  await workspace.openLinkText(link, source);
  assert.deepEqual(events.splice(0), [{ uri }]);

  fs.mkdirSync(path.join(root, 'Manual2'));
  fs.writeFileSync(path.join(root, 'Manual2', 'other.md'), '');
  fs.writeFileSync(path.join(manual, 'run.sh'), '');
  fs.mkdirSync(path.join(manual, 'report'));
  fs.mkdirSync(path.join(manual, 'report.md'));
  fs.writeFileSync(path.join(vault, 'chapter', '_index.md'), '');
  for (const [target, notice] of [
    ['../Manual2/other', 'Outside the vault: ../Manual2/other'],
    ['../Manual/run.sh', 'Outside the vault: ../Manual/run.sh'],
    ['../Manual/missing', 'Outside the vault: ../Manual/missing (not found)'],
    ['../Manual/report', 'Outside the vault: ../Manual/report'],
    ['../Manual/report.md', 'Outside the vault: ../Manual/report.md'],
    ['./chapter', 'Inside the vault: use [[chapter/_index]]'],
    ['./missing', 'Inside the vault: missing (not found)'],
  ]) {
    await workspace.openLinkText(target, source);
    assert.deepEqual(events.splice(0), [{ notice }]);
  }

  const plain = 'Manual/First steps';
  assert.deepEqual(cache.getLinkpathDest(plain, source), [local]);
  await workspace.openLinkText(plain, source, true);
  assert.deepEqual(events.splice(0), [{ stock: [plain, source, true] }]);
  unload();
  assert.equal(cache.getFirstLinkpathDest(link, source), local);
  await workspace.openLinkText(link, source);
  assert.deepEqual(events, [{ stock: [link, source] }]);
});

test('a registry or dispatch failure reports the link without a stock follow', async (t) => {
  const { root, workspace, window, events, source } = desktop(t);
  const link = '../Manual/First steps';
  const notice = 'Outside the vault: ../Manual/First steps';
  const open = window.open;
  window.open = () => { throw new Error('no handler'); };
  await workspace.openLinkText(link, source);
  assert.deepEqual(events.splice(0), [{ notice }]);

  window.open = open;
  fs.writeFileSync(path.join(root, 'obsidian.json'), '{');
  await workspace.openLinkText(link, source);
  assert.deepEqual(events, [{ notice }]);
});

test('reading view and Live Preview guard presses even without the follow method', (t) => {
  const { document, events, uri, unload } = desktop(t, { follow: false });
  assert.equal(events.length, 1);
  assert.match(events.shift().notice, /Wiki Root Links: .*missing layer/);

  function send(type, target, button, shiftKey = false) {
    let prevented = false;
    let stopped = false;
    document.emit(type, {
      type, target, button, shiftKey,
      preventDefault() { prevented = true; },
      stopImmediatePropagation() { stopped = true; },
    });
    assert.equal(prevented, stopped, type);
    return stopped;
  }

  const anchor = new Element('a.internal-link');
  anchor.dataset = { href: '../Manual/First steps.md' };
  assert.ok(send('mousedown', anchor, 0));
  assert.deepEqual(events, []);
  assert.ok(send('click', anchor, 0));
  assert.deepEqual(events.splice(0), [{ uri }]);

  const hit = new Element('.cm-hmd-internal-link', 'First');
  new Element('.cm-line',
    new Element('.cm-underline',
      new Element('.cm-hmd-internal-link', '../Manual/'),
      new Element('.search-match', hit),
      new Element('.cm-hmd-internal-link', ' steps'),
    ),
  );
  assert.equal(send('mousedown', hit, 0, true), false);
  assert.equal(send('click', hit, 0, true), false);
  assert.ok(send('mousedown', hit, 1));
  assert.deepEqual(events, []);
  assert.ok(send('auxclick', hit, 1));
  assert.deepEqual(events.splice(0), [{ uri }]);

  unload();
  assert.equal(send('click', anchor, 0), false);
  assert.deepEqual(events, []);
});
