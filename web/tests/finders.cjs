'use strict';

const assert = require('node:assert/strict');
const { test } = require('node:test');
const { resolve } = require('node:path');
const { compileFunction } = require('node:vm');
const { buildSync } = require('esbuild');
const { parseHTML } = require('linkedom');

const { window } = parseHTML('<!doctype html><html><body></body></html>');
const { document, HTMLElement } = window;
document.oninput = null;
Object.assign(globalThis, { window, document, HTMLElement, IS_REACT_ACT_ENVIRONMENT: true });

const { act, createElement } = require('react');
const { createRoot } = require('react-dom/client');
const { outputFiles } = buildSync({
  entryPoints: [resolve(__dirname, '../src/workbench/Finders.tsx')],
  write: false,
  format: 'cjs',
  platform: 'node',
  bundle: true,
  packages: 'external',
});
const compiled = { exports: {} };
compileFunction(outputFiles[0].text, ['require', 'module'])(require, compiled);
const { Finder, Library } = compiled.exports;

async function mount(t, Component, props) {
  const container = document.body.appendChild(document.createElement('div'));
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
    container.remove();
  });
  await act(async () => root.render(createElement(Component, props)));
  return container;
}

async function change(input, value) {
  input.type = 'text';
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), 'value').set.call(input, value);
  await act(async () => input.dispatchEvent(new window.Event('input', { bubbles: true })));
}

async function press(input, key, properties = {}) {
  const event = new window.Event('keydown', { bubbles: true, cancelable: true });
  Object.assign(event, { key, ...properties });
  await act(async () => input.dispatchEvent(event));
  return event;
}

test('搜索筛选与方向键在 scrollIntoView 返回 Promise 时仍可用', async (t) => {
  let scrolled = 0;
  const priorScroll = HTMLElement.prototype.scrollIntoView;
  HTMLElement.prototype.scrollIntoView = () => {
    scrolled++;
    return Promise.resolve();
  };
  t.after(() => {
    if (priorScroll) HTMLElement.prototype.scrollIntoView = priorScroll;
    else delete HTMLElement.prototype.scrollIntoView;
  });
  const called = [];
  const entries = ['保存', '运行工作流', '新建工作流'];
  const view = await mount(t, Finder, {
    commands: entries.map((title) => ({ title, run: () => called.push(title), icon: () => null })),
    nodeOnly: false,
    onClose: () => called.push('关闭'),
  });
  const query = view.querySelector('input');
  const currentOption = () => {
    const option = view.querySelector('[role="option"][aria-selected="true"]');
    assert.equal(query.getAttribute('aria-activedescendant'), option.id);
    return option.querySelector('span').textContent;
  };
  assert.equal(scrolled, 1);
  assert.equal(currentOption(), '保存');
  await change(query, '没有匹配');
  assert.match(view.querySelector('[role="status"]').textContent, /没有匹配结果/);
  assert.equal(query.getAttribute('aria-expanded'), 'false');
  assert.equal(query.hasAttribute('aria-activedescendant'), false);
  await press(query, 'Enter');
  assert.deepEqual(called, []);
  const clear = view.querySelector('[aria-label="清空搜索"]');
  await act(async () => clear.dispatchEvent(new window.Event('click', { bubbles: true })));
  assert.equal(query.value, '');
  assert.equal(currentOption(), '保存');
  await change(query, '工作流');
  assert.equal(currentOption(), '运行工作流');
  await press(query, 'ArrowDown');
  assert.equal(currentOption(), '新建工作流');
  await press(query, 'Enter');
  assert.deepEqual(called, ['关闭', '新建工作流']);
});

test('两处搜索都保留输入法确认，确认后的普通回车才执行操作', async (t) => {
  const actions = [];
  const icon = () => null;
  const command = { title: '新建工作流', run: () => actions.push('命令'), icon };
  const node = { kind: 'prompt_template', title: '提示词模板', tag: 'prompt', Icon: icon };
  const finder = await mount(t, Finder, {
    commands: [command], onClose: () => {}, nodeOnly: false,
  });
  const library = await mount(t, Library, {
    items: [node], at: {}, onAdd: (item) => actions.push(item.kind), onClose: () => {},
  });
  const queries = [finder.querySelector('input'), library.querySelector('input')];
  await change(queries[0], '新建');
  await change(queries[1], '提示词');
  for (const query of queries) {
    assert.equal((await press(query, 'Enter', { isComposing: true })).defaultPrevented, false);
    assert.equal((await press(query, 'Enter', { isComposing: false, keyCode: 229 })).defaultPrevented, false);
    assert.equal((await press(query, 'Enter', { repeat: true })).defaultPrevented, false);
  }
  assert.deepEqual(actions, []);
  for (const query of queries) assert.equal((await press(query, 'Enter')).defaultPrevented, true);
  assert.deepEqual(actions, ['命令', 'prompt_template']);
});
