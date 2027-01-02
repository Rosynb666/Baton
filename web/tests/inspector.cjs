/**
 * 节点面板回归测试。在 web 目录执行 node tests/inspector.cjs。
 * 直接加载 React 组件，使用 linkedom 模拟文档和原生弹窗，不连接服务端。
 * 这里只测交互逻辑，不判断 CSS 布局或浏览器原生焦点行为。
 */
'use strict';

const assert = require('node:assert/strict');
const { test } = require('node:test');
const { resolve } = require('node:path');
const { compileFunction } = require('node:vm');
const { buildSync } = require('esbuild');
const { parseHTML } = require('linkedom');

const { window } = parseHTML('<!doctype html><html><body></body></html>');
const { document, HTMLElement } = window;
// Tell React's input event feature test this simulated document supports input.
document.oninput = null;
Object.assign(globalThis, { window, document, HTMLElement, IS_REACT_ACT_ENVIRONMENT: true });
Object.assign(HTMLElement.prototype, {
  showModal() {
    this.setAttribute('open', '');
  },
  close() {
    this.removeAttribute('open');
  },
  scrollIntoView() {},
  setSelectionRange(start, end) {
    this.selectionStart = start;
    this.selectionEnd = end;
  },
});

const { act, createElement } = require('react');
const { createRoot } = require('react-dom/client');

// 编译到内存，运行时复用与测试相同的 React 实例。
function loadComponents() {
  const build = buildSync({
    stdin: {
      contents: `
        export * from './src/components/InspectorPanel';
        export * from './src/components/InspectorTextField';
        export * from './src/components/AgentLaunchModal';
        export * from './src/components/ProviderModal';
        export * from './src/components/PromptLibraryModal';
        export * from './src/components/WorkflowManagerModal';
        export * from './src/workbench/RunConsole';
        export * from './src/utils/agent';
        export { api } from './src/api';
      `,
      resolveDir: resolve(__dirname, '..'),
    },
    write: false,
    loader: { '.css': 'empty' },
    format: 'cjs',
    platform: 'node',
    bundle: true,
    packages: 'external',
  });
  const compiled = { exports: {} };
  compileFunction(build.outputFiles[0].text, ['require', 'module'])(require, compiled);
  return compiled.exports;
}

const {
  InspectorPanel, upstreamNodes, promptVariables, AgentLaunchModal, ProviderModal, PromptLibraryModal, WorkflowManagerModal,
  RunConsole, parseCliArgs, formatCliArgs, api,
} = loadComponents();
const kinds = [
  'input',
  'llm_expert',
  'critic_gate',
  'merge',
  'model_arena',
  'human_checkpoint',
  'router',
  'prompt_template',
  'subflow',
  'tool_call',
  'code_sandbox',
];
const nodes = kinds.map((kind) => ({
  id: 'step_' + kind,
  kind,
  label: '测试节点 ' + kind,
  domain_tag: 'math',
  config: {
    enable_cache: true,
    user_template: '任务 {{ input }}',
    system_prompt: '角色',
    routes: [{ label: '分支', keyword_pattern: 'one', target_handle: 'one' }],
    context_dialect: 'markdown',
    code_template: '',
    sandbox_mode: 'python_exec',
    input_text: '示例文本',
    hitl_instructions: '审阅任务',
    arena_candidates: [{ provider_id: 'mock-demo', model: 'demo', label: '候选' }],
  },
}));
const nodeOf = (kind) => nodes.find((node) => node.kind === kind);
const edges = [
  { source: 'step_input', target: 'step_llm_expert' },
  { source: 'step_llm_expert', target: 'step_critic_gate' },
  { source: 'step_critic_gate', target: 'step_llm_expert', is_feedback: true },
  { source: 'step_human_checkpoint', target: 'step_model_arena' },
];

function mount(t, options = {}) {
  const container = document.body.appendChild(document.createElement('div'));
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  let updated;
  let props = {
    allNodes: nodes,
    node: nodeOf('llm_expert'),
    allWorkflows: [{ id: 'child', name: '子流', nodes }],
    edges,
    providers: [
      { name: 'Mock Demo', id: 'mock-demo', kind: 'mock', default_models: ['demo'], enabled: true },
    ],
    presets: [],
    activeRunId: 'run1',
    onUpdateNode(next) {
      updated = next;
    },
    ...options,
  };
  return {
    async render(changes) {
      props = { ...props, ...changes };
      await act(async () => root.render(createElement(InspectorPanel, props)));
    },
    updatedNode() {
      assert.ok(updated, '节点变更未传给画布');
      return updated;
    },
  };
}

function button(name) {
  return Array.from(document.querySelectorAll('button')).find(
    (element) => element.getAttribute('aria-label') === name || element.textContent.trim() === name
  );
}

async function click(element) {
  const target = typeof element === 'string' ? button(element) : element;
  assert.ok(target, '未找到按钮 ' + element);
  assert.ok(!target.disabled, '按钮被禁用 ' + element);
  await act(async () => target.click());
}

test('11 类节点可在配置和结果之间切换，取消选择后显示空面板', async (t) => {
  const panel = mount(t);
  for (const node of nodes) {
    await panel.render({ node });
    assert.equal(document.querySelector('#inspect-name').value, node.label);
    assert.ok(button('强制单跑'));
    await click('输出与校验');
    assert.ok(!button('强制单跑'));
    await click('节点配置');
    assert.ok(button('从此续跑'));
  }
  await panel.render({ node: null });
  assert.match(document.body.innerText, /在画布上选择节点/);
});

test('变量按上游顺序列出，排除无关分支和审稿回边', () => {
  const available = (id) => promptVariables(upstreamNodes(id, nodes, edges)).map((item) => item.key);
  assert.deepEqual(available('step_critic_gate'), [
    'input',
    'step_llm_expert.output',
    'step_input.output',
    'revision_feedback',
  ]);
  assert.deepEqual(available('step_llm_expert'), ['input', 'step_input.output', 'revision_feedback']);
});

test('插入变量只替换选区，并标记新旧两个变量', async (t) => {
  const panel = mount(t);
  await panel.render();
  const label = Array.from(document.querySelectorAll('label')).find((el) => el.textContent === '用户模板');
  document.getElementById(label.getAttribute('for')).setSelectionRange(0, 2);
  await click('在用户模板插入变量');
  const choices = Array.from(document.querySelectorAll('[role="option"]'));
  await click(choices.find((el) => el.textContent.includes('step_input.output')));
  const node = panel.updatedNode();
  assert.equal(node.config.user_template, '{{ step_input.output }} {{ input }}');
  await panel.render({ node });
  assert.deepEqual(
    Array.from(document.querySelectorAll('mark'), (el) => el.textContent),
    ['{{ step_input.output }}', '{{ input }}']
  );
});

test('输入法用回车确认候选词时不会插入提示词变量或提交约束', async (t) => {
  const updates = [];
  const panel = mount(t, { onUpdateNode: (node) => updates.push(node) });
  await panel.render();
  await click('在用户模板插入变量');
  const field = [...document.querySelectorAll('textarea')].find((el) => el.getAttribute('aria-autocomplete') === 'list');
  const legacyEnter = () => Object.assign(
    new window.Event('keydown', { bubbles: true, cancelable: true }),
    { key: 'Enter', keyCode: 229 },
  );
  await act(async () => field.dispatchEvent(legacyEnter()));
  assert.deepEqual(updates, []);
  assert.ok(document.querySelector('[role="option"]'));

  const guardrail = 'input[placeholder="输入约束后按回车"]';
  await edit(guardrail, '保留中文草稿');
  await act(async () => document.querySelector(guardrail).dispatchEvent(legacyEnter()));
  assert.equal(document.querySelector(guardrail).value, '保留中文草稿');
  assert.deepEqual(updates, []);
  const enter = Object.assign(new window.Event('keydown', { bubbles: true, cancelable: true }), {
    key: 'Enter',
  });
  await act(async () => document.querySelector(guardrail).dispatchEvent(enter));
  assert.equal(enter.defaultPrevented, true);
  assert.deepEqual(updates[0].config.guardrails, ['保留中文草稿']);
});

test('放大编辑器显示当前模板，完成后关闭弹窗', async (t) => {
  const panel = mount(t);
  await panel.render();
  await click('放大用户模板');
  assert.ok(document.querySelector('dialog[open] textarea'));
  assert.equal(
    document.querySelector('dialog[open] pre').textContent.trimEnd(),
    nodeOf('llm_expert').config.user_template
  );
  await click('完成');
  assert.equal(document.querySelector('dialog'), null);
});

test('快照仅保留最近 12 版，编号持续递增并可恢复旧模板', async (t) => {
  const panel = mount(t);
  let node = nodeOf('llm_expert');
  for (let version = 1; version <= 14; version++) {
    node = { ...node, config: { ...node.config, user_template: '模板 ' + version } };
    await panel.render({ node });
    await click('存快照');
    node = panel.updatedNode();
  }
  assert.deepEqual(
    node.config.prompt_versions.map((snap) => snap.version),
    Array.from({ length: 12 }, (_, i) => 14 - i)
  );
  await panel.render({ node });
  const snapshots = document.querySelectorAll('.inspect-snapshot');
  const earliest = snapshots[snapshots.length - 1];
  assert.match(earliest.textContent, /快照　模板 3/);
  assert.match(earliest.textContent, /当前　模板 14/);
  await click(earliest.querySelector('button'));
  assert.equal(panel.updatedNode().config.user_template, '模板 3');
});

test('运行中禁用单跑和续跑，定位请求切换到输出视图', async (t) => {
  const panel = mount(t, { runLocked: true });
  await panel.render();
  assert.equal(button('强制单跑').disabled, true);
  assert.equal(button('从此续跑').disabled, true);
  await panel.render({ focusRequest: { nodeId: 'step_llm_expert', tab: 'output', nonce: 1 } });
  assert.equal(button('输出与校验').getAttribute('aria-pressed'), 'true');
});

test('人工检查点提交当前草稿，子流竞技场只能由父运行决策', async (t) => {
  let decision;
  const panel = mount(t, {
    onResumeHitl(...args) {
      decision = args;
    },
  });
  await panel.render({
    node: nodeOf('human_checkpoint'),
    runState: { status: 'waiting_human', output: { content: '草稿' } },
  });
  await click('确认放行');
  assert.deepEqual(decision, ['step_human_checkpoint', 'approve', '草稿']);
  await panel.render({
    node: nodeOf('subflow'),
    runState: {
      status: 'waiting_human',
      output: {
        content: '候选',
        structured_data: { arena_results: [{ content: '候选' }], waiting_node_id: 'inner' },
      },
    },
  });
  assert.ok(button('对比并选择方案'));
  await panel.render({ parentRunId: 'parent' });
  assert.ok(!button('对比并选择方案'));
  assert.ok(!button('确认放行'));
  assert.match(document.body.innerText, /父工作流/);
});

test('快照中的待审节点可放行，不能进入配置或删除节点', async (t) => {
  const node = nodeOf('human_checkpoint');
  let decision;
  const state = mount(t, {
    node,
    snapshotOnly: true,
    runState: { node_id: node.id, status: 'waiting_human', output: { content: '原始产物' } },
    onResumeHitl: (...args) => {
      decision = args;
    },
  });
  await state.render();
  assert.ok(!button('节点配置'));
  assert.ok(!button('删除节点'));
  assert.equal(document.querySelector('#inspect-name'), null);
  await click('确认放行');
  assert.deepEqual(decision, [node.id, 'approve', '原始产物']);
});

async function mountDialog(t, Component, props) {
  const container = document.body.appendChild(document.createElement('div'));
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
    container.remove();
  });
  const render = async (changes) => {
    props = { ...props, ...changes };
    await act(async () => root.render(createElement(Component, { onClose() {}, ...props })));
  };
  await render();
  return { container, render };
}

async function edit(selector, value) {
  const el = document.querySelector(selector);
  assert.ok(el, '未找到输入框 ' + selector);
  const isSelect = el.tagName === 'SELECT';
  // linkedom leaves an omitted input type empty. Browsers default it to text.
  if (el.tagName === 'INPUT' && !el.type) el.type = 'text';
  if (isSelect) Object.defineProperty(el, 'value', { configurable: true, value });
  else Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value').set.call(el, value);
  await act(async () => el.dispatchEvent(new window.Event(isSelect ? 'change' : 'input', { bubbles: true })));
}

const agentFixture = {
  agents: [
    { kind: 'custom_cli', id: 'cli', surface: 'cli', name: '自定义 CLI', installed: true },
    { kind: 'deepseek_harness', id: 'deep', surface: 'desktop', name: 'DeepSeek', desktop_app_name: 'Demo' },
    { kind: 'codex', id: 'cx', surface: 'cli_and_desktop', name: 'Codex', cli_installed: true, desktop_app_name: 'Codex' },
  ],
  workflowName: '示例',
  profiles: [],
};
const agentCard = (name) => [...document.querySelectorAll('.agent-card')].find((b) => b.textContent.startsWith(name));

test('切换到桌面端不再发送旧 CLI 命令，自动模式省略两类手动设置', async (t) => {
  const requests = [];
  await mountDialog(t, AgentLaunchModal, {
    ...agentFixture,
    async onLaunch(request) {
      requests.push(request);
      return { execution_status: 'bundle_ready', replacements_applied: [], launch_mode_used: request.launch_mode };
    },
  });
  await click(agentCard('自定义 CLI'));
  await edit('#agentlaunch-field-2', 'fixture-cli');
  await click('仅生成复现包');
  assert.equal(requests[0].custom_command, 'fixture-cli');
  assert.equal(requests[0].execute_now, false);
  await click(agentCard('DeepSeek'));
  assert.ok(!document.querySelector('#agentlaunch-field-2'));
  await click('仅生成复现包');
  assert.equal(requests[1].launch_mode, 'desktop');
  assert.equal(requests[1].desktop_app, 'Demo');
  assert.ok(!('custom_command' in requests[1]));
  await click(agentCard('Codex'));
  await edit('#agentlaunch-mode', 'desktop');
  await edit('#agentlaunch-desktop-app', 'changed');
  await edit('#agentlaunch-mode', 'auto');
  await click('仅生成复现包');
  assert.equal(requests[2].launch_mode, 'auto');
  assert.ok(!('custom_command' in requests[2]) && !('desktop_app' in requests[2]));
  await click(agentCard('自定义 CLI'));
  assert.equal(document.querySelector('#agentlaunch-field-2').value, '');
});

test('CLI 已启动但非零退出时展示失败及 stderr，编辑后清除旧结果', async (t) => {
  await mountDialog(t, AgentLaunchModal, {
    ...agentFixture,
    async onLaunch() {
      return {
        executed: true, execution_status: 'exited_with_code_12', replacements_applied: [],
        launch_mode_used: 'cli', stdout_preview: 'partial', stderr_preview: 'fixture error',
      };
    },
  });
  await click(agentCard('Codex'));
  await click('启动本机 CLI Agent');
  assert.match(document.querySelector('[role=alert]').textContent, /执行失败/);
  assert.match(document.body.textContent, /fixture error/);
  await edit('#agentlaunch-field-1', 'output');
  assert.ok(!document.querySelector('[role=alert]'));
});

test('CLI 参数保留引号内空格、反斜线和空参数，未闭合引号报错', () => {
  const args = ['-d', 'C:\\项目 目录\\', '--name=两个 字', 'say "hello"', '', '{{prompt}}', "O'Neil", '\\\\server\\docs'];
  assert.deepEqual(parseCliArgs(formatCliArgs(args)), args);
  assert.deepEqual(parseCliArgs('  -d  "C:\\项目 目录\\" --name=\'两个 字\'  ""  '), [args[0], args[1], args[2], '']);
  assert.throws(() => parseCliArgs('unclosed "path'), /没有闭合/);
});

test('接入源保留大写模型名和逗号原文，测试及保存时才解析列表', async (t) => {
  const providers = [
    { id: 'cli-deepseek', kind: 'agent_desktop', name: 'DeepSeek Harness', desktop_app: 'DeepSeek Harness', default_models: ['DSH-CODER'] },
    { id: 'relay', kind: 'openai_compatible', name: '中转站', default_models: ['RELAY'] },
  ].map((provider) => ({ api_key: '', base_url: 'https://example.invalid', enabled: true, ...provider }));
  const requests = [];
  t.mock.method(api, 'testProvider', async (provider) => {
    requests.push(provider);
    return { ok: true, latency_ms: 1, message: 'fixture', discovered_models: ['NEW-A', 'NEW-B'] };
  });
  await mountDialog(t, ProviderModal, {
    providers,
    onSaveProvider: async (provider) => { requests.push(provider); },
  });
  const models = '#provider-field-6';
  const text = ' DSH-CODER， CODE-2,, ';
  await edit(models, text);
  const enter = Object.assign(new window.Event('keydown', { bubbles: true, cancelable: true }), { key: 'Enter' });
  await act(async () => document.querySelector(models).dispatchEvent(enter));
  assert.equal(enter.defaultPrevented, false);
  assert.equal(document.querySelector(models).value, text);
  assert.equal(requests.length, 0);
  await edit('#active-provider', 'relay');
  assert.equal(document.querySelector(models).value, 'RELAY');
  await edit('#active-provider', 'cli-deepseek');
  assert.equal(document.querySelector(models).value, text);
  await click('查找桌面应用');
  await click('保存配置');
  assert.deepEqual(requests.map((item) => item.default_models), [['DSH-CODER', 'CODE-2'], ['DSH-CODER', 'CODE-2']]);
  await edit('#active-provider', 'relay');
  await click('测试并获取模型');
  await click('同步发现的 2 个模型');
  assert.equal(document.querySelector(models).value, 'NEW-A,NEW-B');
});

test('API 密钥的占位符和说明使用当前协议的环境变量', async (t) => {
  await mountDialog(t, ProviderModal, {
    providers: [{
      id: 'test-provider', kind: 'openai_compatible', name: '测试接入源',
      api_key: '', base_url: 'https://example.invalid', default_models: [], enabled: true,
    }],
  });
  const check = (placeholder) => {
    const input = document.querySelector('#provider-field-5');
    assert.equal(input.placeholder, '输入密钥或 ' + placeholder);
    assert.ok(document.getElementById(input.getAttribute('aria-describedby')).textContent.includes(placeholder));
  };
  check('${OPENAI_API_KEY}');
  await edit('#provider-field-1', 'anthropic');
  check('${ANTHROPIC_API_KEY}');
  await edit('#provider-field-1', 'gemini');
  check('${GEMINI_API_KEY}');
});

test('拒绝回滚后进度保留审批节点，先前未参与的节点仍不计入', async (t) => {
  const states = {
    a: { node_id: 'a', status: 'passed' },
    b: { node_id: 'b', status: 'cached' },
    c: { node_id: 'c', status: 'passed' },
    review: { node_id: 'review', status: 'waiting_human' },
    outside: { node_id: 'outside', status: 'idle' },
  };
  const waiting = {
    id: 'run-1', status: 'waiting_human', node_states: states, total_tokens: 0, total_cost_usd: 0,
  };
  const cancelledStates = { ...states, review: { node_id: 'review', status: 'idle' } };
  const { container, render } = await mountDialog(t, RunConsole, {
    run: waiting, states, entries: [], open: false,
  });
  const check = () => {
    assert.equal(container.querySelector('.console-progress').textContent.trim(), '3 / 4');
    assert.equal(container.querySelector('progress').getAttribute('max'), '4');
  };
  check();
  await render({ states: cancelledStates });
  check();
  await render({
    run: { ...waiting, status: 'cancelled', progress_total: 4, node_states: cancelledStates },
  });
  assert.equal(container.querySelector('.summary-status').textContent, '已停止');
  check();
});

test('提示词模板保留推荐模型原文，保存或套用时再解析', async (t) => {
  const preset = {
    id: 'preset-1', name: 'REVIEW', category: '工程', domain_tag: 'DEV',
    recommended_models: ['BASE'], guardrails: [], context_dialect: 'markdown',
    system_prompt: '', user_template: '',
  };
  const saved = [];
  const applied = [];
  await mountDialog(t, PromptLibraryModal, {
    presets: [preset],
    selectedNode: nodeOf('llm_expert'),
    onSavePreset: async (value) => { saved.push(value); },
    onApplyPresetToNode: (value) => { applied.push(value); },
  });
  const selector = '#promptlibrary-field-4';
  const text = ' CODE-1， CODE-2 ,,';
  await edit(selector, text);
  assert.equal(document.querySelector(selector).value, text);
  await click('保存模板');
  assert.equal(document.querySelector(selector).value, text);
  await click('套用到当前节点');
  assert.deepEqual(saved[0].recommended_models, ['CODE-1', 'CODE-2']);
  assert.deepEqual(applied[0].recommended_models, saved[0].recommended_models);
});

test('本机 CLI 版本检查不提供模型同步，编辑后清除旧测试状态并保留参数边界', async (t) => {
  let saved;
  t.mock.method(api, 'testProvider', async () => ({
    ok: true, latency_ms: 1, message: 'fixture', discovered_models: ['demo'],
  }));
  await mountDialog(t, ProviderModal, {
    providers: [{
      kind: 'agent_cli', id: 'example', name: '演示', cli_command: 'sample',
      cli_args_template: ['{{prompt}}'], default_models: ['demo'], enabled: true,
    }],
    onSaveProvider: async (data) => { saved = data; },
  });
  assert.match(document.body.textContent, /实际模型由 CLI/);
  await click('检查 CLI 版本');
  assert.match(document.body.textContent, /CLI 检查通过/);
  assert.doesNotMatch(document.body.textContent, /同步发现/);
  await edit('#provider-field-3', '--path "C:\\测试 目录" --model {{model}}');
  assert.doesNotMatch(document.body.textContent, /CLI 检查通过|实际模型由 CLI/);
  await click('保存配置');
  assert.deepEqual(saved.cli_args_template, ['--path', 'C:\\测试 目录', '--model', '{{model}}']);
  await edit('#provider-field-3', '"unfinished');
  await click('保存配置');
  assert.match(document.querySelector('[role=alert]').textContent, /没有闭合/);
});

test('桌面端等待回填时清空交接说明，只有实际输出才能放行', async (t) => {
  let decision;
  const panel = mount(t, { onResumeHitl: (...args) => { decision = args; } });
  await panel.render({
    runState: {
      status: 'waiting_human',
      output: { content: '旧交接说明', structured_data: { desktop_handoff: true, instructions: '请回填实际结果' } },
    },
  });
  assert.match(document.body.textContent, /请回填实际结果/);
  assert.equal(document.querySelector('.hitl-card textarea').value, '');
  assert.equal(button('确认放行').disabled, true);
  await edit('.hitl-card textarea', '  ');
  assert.equal(button('确认放行').disabled, true);
  await edit('.hitl-card textarea', '桌面端实际响应');
  await click('确认放行');
  assert.deepEqual(decision, ['step_llm_expert', 'approve', '桌面端实际响应']);
});

test('桌面端可作独立专家但不用于缓存、自动审稿或模型对比', async (t) => {
  const panel = mount(t, {
    providers: [
      { id: 'mock-demo', kind: 'mock', name: '模拟', default_models: ['demo'], enabled: true },
      { id: 'desktop', kind: 'agent_desktop', name: '桌面接入', default_models: ['demo'], enabled: true },
    ],
  });
  const expert = nodeOf('llm_expert');
  await panel.render({ node: { ...expert, config: { ...expert.config, provider_id: 'desktop' } } });
  assert.match(document.body.textContent, /实时执行/);
  assert.ok(!document.querySelector('#inspect-provider option[value=desktop]').disabled);
  await panel.render({ node: nodeOf('critic_gate') });
  assert.ok(document.querySelector('#inspect-provider option[value=desktop]').hasAttribute('disabled'));
  await panel.render({ node: nodeOf('model_arena') });
  assert.ok(document.querySelector('select[aria-label="候选 1 的接入源"] option[value=desktop]').hasAttribute('disabled'));
});


test('工作流名称可用回车保存，输入法确认与无效设置保留草稿', async (t) => {
  const workflow = {
    id: 'rename', name: '原名称', description: '说明', max_budget_usd: 1,
    nodes: [], edges: [],
  };
  const renames = [];
  let closes = 0;
  await mountDialog(t, WorkflowManagerModal, {
    workflow,
    totalWorkflows: 1,
    async onRename(...args) {
      renames.push(args);
    },
    onClose() {
      closes++;
    },
  });
  const name = document.querySelector('#workflow-name');
  const enter = async (properties = {}) => {
    const event = new window.Event('keydown', { bubbles: true, cancelable: true });
    Object.assign(event, { key: 'Enter', ...properties });
    await act(async () => name.dispatchEvent(event));
    return event;
  };

  await edit('#workflow-name', ' 审核工作流 ');
  assert.equal((await enter({ isComposing: true })).defaultPrevented, false);
  assert.equal((await enter({ keyCode: 229 })).defaultPrevented, false);
  assert.deepEqual(renames, []);
  assert.equal(name.value, ' 审核工作流 ');
  assert.equal(name.disabled, false);

  await edit('#workflow-name', '  ');
  await enter();
  assert.equal(name.value, '  ');
  await edit('#workflow-name', ' 审核工作流 ');
  await edit('#workflow-budget', '0');
  await enter();
  assert.deepEqual(renames, []);
  assert.equal(closes, 0);
  assert.equal(document.querySelector('#workflow-name'), name);

  await edit('#workflow-budget', '1');
  await enter();
  assert.deepEqual(renames, [['审核工作流', '说明', 1]]);
  assert.equal(closes, 1);
});

test('安全导出提交当前草稿，只下载服务端处理后的文件，失败时停止下载', async (t) => {
  const workflow = {
    id: 'draft', name: '未保存的画布', description: '原说明', max_budget_usd: 1,
    nodes: [nodeOf('input')], edges: [],
  };
  const downloads = [];
  t.mock.method(URL, 'createObjectURL', (blob) => {
    downloads.push(blob);
    return 'blob:fixture';
  });
  const cleaned = { ...workflow, description: '已处理的说明' };
  const fetchMock = t.mock.method(globalThis, 'fetch', async () => new Response(JSON.stringify({
    workflow: cleaned, report: { redacted_secrets: 1, normalized_paths: 0 },
  })));
  await mountDialog(t, WorkflowManagerModal, { workflow, totalWorkflows: 1 });
  await edit('#workflow-description', '刚修改的说明');
  await click('安全导出 JSON');
  const [url, opts] = fetchMock.mock.calls[0].arguments;
  assert.equal(url, '/api/workflows/draft/export');
  assert.equal(opts.method, 'POST');
  assert.deepEqual(JSON.parse(opts.body), { ...workflow, description: '刚修改的说明' });
  assert.equal(downloads.length, 1);
  assert.deepEqual(JSON.parse(await downloads[0].text()), cleaned);
  assert.match(document.querySelector('[role=status]').textContent, /已脱敏 1 处/);
  fetchMock.mock.mockImplementation(async () => new Response('服务不可用', { status: 503 }));
  await click('安全导出 JSON');
  assert.equal(downloads.length, 1);
  assert.match(document.querySelector('[role=alert]').textContent, /安全导出失败/);
  assert.equal(document.querySelector('[role=status]'), null);
});

test('路由规则增删后仍使用唯一标识，已连接的出口需先断开连线', async (t) => {
  const panel = mount(t, {
    node: nodeOf('router'),
    edges: [{ source: 'step_router', source_handle: 'one', target: 'step_merge' }],
  });
  await panel.render();
  for (const action of ['添加规则', '添加规则', '删除分支 2', '添加规则']) {
    await click(action);
    await panel.render({ node: panel.updatedNode() });
  }
  const routes = panel.updatedNode().config.routes;
  assert.deepEqual(routes.map((r) => r.target_handle), ['one', 'branch_3', 'branch_4']);
  assert.equal(document.querySelector('input[aria-label="分支 1 的标识"]').disabled, true);
  assert.equal(button('删除分支 1').disabled, true);
  await edit('input[aria-label="分支 2 的标识"]', 'one');
  assert.equal(panel.updatedNode().config.routes[1].target_handle, 'branch_3');
  assert.match(document.querySelector('[role=alert]').textContent, /不重复/);
  await edit('input[aria-label="分支 2 的标识"]', 'release');
  assert.equal(panel.updatedNode().config.routes[1].target_handle, 'release');
  await panel.render({ node: panel.updatedNode() });
  await edit('input[aria-label="分支 2 的标识"]', 'release ');
  assert.equal(document.querySelector('input[aria-label="分支 2 的标识"]').value, 'release ');
  assert.equal(panel.updatedNode().config.routes[1].target_handle, 'release');
  await edit('input[aria-label="分支 2 的标识"]', 'release NEXT');
  assert.equal(panel.updatedNode().config.routes[1].target_handle, 'release NEXT');
  await panel.render({ node: panel.updatedNode(), edges: [] });
  assert.equal(button('删除分支 1').disabled, false);
});

test('Git Worktree 沙盒审核展示 Diff 并支持应用或拒绝回滚', async (t) => {
  let decision;
  const panel = mount(t, { onResumeHitl: (...args) => { decision = args; } });
  await panel.render({
    node: nodeOf('human_checkpoint'),
    runState: {
      status: 'waiting_human',
      output: {
        content: '变更摘要',
        structured_data: {
          git_sandbox: {
            repo_path: '/tmp/repo',
            worktree_path: '/tmp/wt',
            branch_name: 'baton/sandbox-demo',
            base_commit: 'abc1234',
            changed_files: ['M app.ts'],
            diff_stat: '1 file changed',
            unified_diff: '--- a/app.ts\n+++ b/app.ts\n@@ -1 +1 @@\n-old\n+new',
            status: 'pending',
            workspace_was_dirty: false,
          },
        },
      },
    },
  });
  assert.match(document.body.textContent, /baton\/sandbox-demo/);
  assert.match(document.querySelector('.git-diff-pre').textContent, /\+new/);
  await click('通过并应用到主工作区');
  assert.deepEqual(decision, ['step_human_checkpoint', 'approve', '变更摘要']);
  await click('拒绝并回滚');
  assert.equal(decision[1], 'reject_and_discard');
});

test('人工审核支持附带批注放行与定点打回指定上游节点', async (t) => {
  let decision;
  const panel = mount(t, {
    edges: [
      { source: 'step_input', target: 'step_llm_expert' },
      { source: 'step_llm_expert', target: 'step_human_checkpoint' },
    ],
    onResumeHitl: (...args) => { decision = args; },
  });
  await panel.render({
    node: nodeOf('human_checkpoint'),
    runState: { status: 'waiting_human', output: { content: '初稿' } },
  });
  await edit('input[aria-label="打回修订意见"]', '请补充边界测试');
  await click('确认放行');
  assert.deepEqual(decision, ['step_human_checkpoint', 'approve', '初稿', '请补充边界测试']);
  await edit('select[aria-label="定点打回目标节点"]', 'step_input');
  await click('打回上游');
  assert.deepEqual(decision, ['step_human_checkpoint', 'reject_and_revise', undefined, '请补充边界测试', 'step_input']);
  await panel.render({
    activeRunId: 'run2',
    reviewGraph: { nodes, edges: [{ source: 'step_merge', target: 'step_human_checkpoint' }] },
  });
  assert.ok(document.querySelector('#hitl-reject-target option[value=step_merge]'));
  assert.equal(document.querySelector('#hitl-reject-target option[value=step_input]'), null);
  await click('打回上游');
  assert.equal(decision[4], null);
});

test('子流审核不向子流传递父图的上游节点 ID', async (t) => {
  let decision;
  const panel = mount(t, {
    node: nodeOf('subflow'),
    edges: [{ source: 'step_input', target: 'step_subflow' }],
    onResumeHitl: (...args) => { decision = args; },
    runState: {
      status: 'waiting_human',
      output: { content: '初稿', structured_data: { waiting_node_id: 'inner' } },
    },
  });
  await panel.render();
  assert.equal(document.querySelector('#hitl-reject-target'), null);
  await edit('input[aria-label="打回修订意见"]', '补充测试');
  await click('打回上游');
  assert.deepEqual(decision, ['step_subflow', 'reject_and_revise', undefined, '补充测试', null]);
});

test('预算熔断挂起时允许追加预算继续或停止运行', async (t) => {
  let decision;
  const panel = mount(t, { onResumeHitl: (...args) => { decision = args; } });
  await panel.render({
    node: nodeOf('llm_expert'),
    runState: {
      status: 'waiting_human',
      output: {
        content: '预算已达上限',
        structured_data: {
          budget_exceeded: true,
          spent_usd: 2.05,
          budget_cap_usd: 2.0,
          instructions: '预算熔断已触发',
        },
      },
    },
  });
  assert.match(document.body.textContent, /预算熔断已挂起/);
  await edit('#budget-bump-input', '');
  assert.equal(button('提高预算并继续').disabled, true);
  await edit('#budget-bump-input', '-1');
  assert.equal(button('提高预算并继续').disabled, true);
  await edit('#budget-bump-input', '3.5');
  await click('提高预算并继续');
  assert.deepEqual(decision, ['step_llm_expert', 'approve', undefined, undefined, null, 3.5]);
  await click('停止运行');
  assert.deepEqual(decision, ['step_llm_expert', 'reject_and_discard']);
});
