/**
 * Baton 画布状态回归测试。请在 web/ 目录执行。
 *
 *   npm ci
 *   npm test
 *
 * 已在 Node.js 24.22.1 验证。锁文件包含测试依赖，安装时请保留开发依赖，
 * 运行时请勿设置 NODE_ENV=production。
 * 测试渲染真实 App.tsx，并模拟 API、事件流、React Flow 与各子组件。
 * 不连接服务器，也不读写用户的数据库。测试失败时退出码为 1。
 */
'use strict';

const path = require('node:path');
const fs = require('node:fs');
const assert = require('node:assert/strict');
const fromWeb = require('node:module').createRequire(path.resolve('package.json'));
const esbuild = fromWeb('esbuild');
const { parseHTML } = fromWeb('linkedom');
const { window } = parseHTML('<!doctype html><html><body><div id="root"></div></body></html>');
Object.assign(window, { innerWidth: 1280, innerHeight: 800 });
Object.assign(globalThis, {
  window,
  document: window.document,
  HTMLElement: window.HTMLElement,
  IS_REACT_ACT_ENVIRONMENT: true,
});
const React = fromWeb('react');
const { act } = React;
const { createRoot } = fromWeb('react-dom/client');
const props = (globalThis.batonTestProps = {});
const api = (globalThis.batonTestApi = {});

async function loadApp() {
  // 记录子组件收到的最新 props，以便操作与观察 App 自己管理的状态。
  const adapters = {
    name: 'baton-test-adapters',
    setup(build) {
      build.onResolve({ filter: /^(?:@xyflow\/react|\.\/components\/|\.\/api$)/ }, (args) => ({
        path: args.path,
        namespace: 'test',
      }));
      build.onLoad({ filter: /.*/, namespace: 'test' }, ({ path: request }) => {
        if (request.endsWith('.css')) return { contents: '' };
        if (request === './api') return { contents: 'export const api=globalThis.batonTestApi' };
        if (request === '@xyflow/react') {
          return {
            contents: `
            export const Background=()=>null, Controls=()=>null, MiniMap=()=>null;
            export const MarkerType={ArrowClosed:'arrow'};
            export function ReactFlow(p) {globalThis.batonTestProps.ReactFlow=p; return null}
            export const addEdge=(edge,edges)=>[...edges,edge];
            export const applyEdgeChanges=(_,edges)=>edges, applyNodeChanges=(_,nodes)=>nodes;
          `,
          };
        }
        const name = request.split('/').at(-1);
        return {
          contents: `export function ${name}(p) {
          globalThis.batonTestProps.${name}=p; return null
        }`,
        };
      });
    },
  };
  // 临时文件放在 web 目录的独立子目录中，以便 Node 按项目锁文件解析 React。
  const dir = fs.mkdtempSync(path.resolve('.baton-ui-test-'));
  const outfile = path.join(dir, 'test.cjs');
  try {
    await esbuild.build({
      entryPoints: ['src/App.tsx'],
      platform: 'node',
      bundle: true,
      packages: 'external',
      outfile,
      format: 'cjs',
      plugins: [adapters],
    });
    return require(outfile).default;
  } finally {
    fs.rmSync(outfile, { force: true });
    fs.rmdirSync(dir);
  }
}

function workflow(id) {
  const nodes = ['X', 'U', 'A', 'B', 'Y', 'V'].map((key, i) => ({
    id: key,
    label: id + '-' + key,
    kind: i < 2 ? 'input' : 'prompt_template',
    position: { x: i * 100, y: 50 },
    domain_tag: '',
    config: { input_text: id + '-' + key, user_template: '{{ input }}' },
  }));
  const edges = ['XA', 'AY', 'UB', 'BV'].map(([source, target]) => ({
    id: source + target,
    source,
    target,
    is_feedback: false,
  }));
  return { id, name: id, nodes, edges, max_budget_usd: 2 };
}

function runSnapshot(id, workflow_id, props = {}) {
  return { id, workflow_id, status: 'running', total_tokens: 0, total_cost_usd: 0, node_states: {}, ...props };
}

function setupApi() {
  const data = { wf1: workflow('wf1'), wf2: workflow('wf2') };
  const runs = [];
  const streams = [];
  const empty = async () => [];
  Object.assign(api, {
    listWorkflows: async () => structuredClone(Object.values(data)),
    listProviders: empty,
    listPromptPresets: empty,
    listRoutingProfiles: empty,
    listAgents: empty,
    listRuns: empty,
    saveWorkflow: async (wf) => {
      data[wf.id] = structuredClone(wf);
      return structuredClone(wf);
    },
    startRun: async (workflow_id, req) => {
      const id = 'run-' + (runs.length + 1);
      runs.push({ workflow_id, req, id });
      return runSnapshot(id, workflow_id);
    },
    getRun: async (id) => {
      const { workflow_id } = runs.find((r) => r.id === id);
      return {
        id,
        workflow_id,
        status: 'completed',
        total_tokens: 0,
        total_cost_usd: 0,
        node_states: { X: { status: 'passed', output: { content: workflow_id + '-result' } } },
      };
    },
    subscribeRunEvents: (id, onEvent) => {
      const stream = {
        id,
        closed: false,
        close() {
          this.closed = true;
        },
        finish() {
          if (!this.closed)
            onEvent({
              run_id: id,
              type: 'run_completed',
              status: 'completed',
              total_cost_usd: 0,
              total_tokens: 0,
            });
        },
      };
      streams.push(stream);
      return stream;
    },
  });
  return { data, runs, streams };
}

function button(label) {
  const b = [...document.querySelectorAll('button')].find(
    (el) => el.textContent.includes(label) || el.getAttribute('aria-label') === label
  );
  assert(b, '未找到按钮 ' + label);
  return b;
}
async function click(label) {
  const b = button(label);
  assert(!b.disabled, '按钮不可用 ' + label);
  await act(async () => b.click());
}
async function press(key, options = {}, target = window) {
  const event = new window.Event('keydown', { bubbles: true, cancelable: true });
  Object.assign(event, { key, ...options });
  await act(async () => {
    target.dispatchEvent(event);
  });
}
function node(id) {
  return props.InspectorPanel.allNodes.find((n) => n.id === id);
}
async function switchTo(id) {
  const select = document.querySelector('select[aria-label="选择工作流"]');
  Object.defineProperty(select, 'value', { configurable: true, value: id });
  await act(async () => {
    select.dispatchEvent(new window.Event('change', { bubbles: true }));
  });
  assert.equal(node('X').label, id + '-X', '未成功切换工作流');
}
async function editU() {
  await act(async () => props.InspectorPanel.onUpdateNode({ ...node('U'), label: 'edited' }));
  assert.equal(node('U').label, 'edited');
}
function savedU(data) {
  return data.wf1.nodes.find((n) => n.id === 'U').label;
}
function endpoints() {
  return props.ReactFlow.edges.map((e) => e.source + '→' + e.target).sort();
}

const cases = [
  [
    '首次打开恢复旧版待审批运行，跳过子流程，等待用户主动打开审阅',
    async () => {
      const opened = button('节点面板').getAttribute('aria-pressed');
      await click('审阅并继续');
      return {
        actual: [opened, props.InspectorPanel.activeRunId, props.InspectorPanel.node?.id],
        expected: ['false', 'parent-pending', 'A'],
      };
    },
    () => {
      api.listRuns = async () => [
        runSnapshot('child-pending', 'wf1', { status: 'waiting_human', parent_run_id: 'parent-pending' }),
        runSnapshot('recent-completed', 'wf1', { status: 'completed' }),
        runSnapshot('parent-pending', 'wf1', {
          status: 'waiting_human',
          updated_at: '2026-12-29T00:00:00.500000000Z',
          node_states: { A: { node_id: 'A', status: 'waiting_human', output: { content: 'draft' } } },
        }),
      ];
    },
  ],
  [
    '切回正在运行的工作流时重新订阅，保留未保存的编辑',
    async ({ runs, streams }) => {
      api.listRuns = async (id) => runs.filter((run) => run.workflow_id === id)
        .map((run) => runSnapshot(run.id, id));
      await click('运行工作流');
      await editU();
      await switchTo('wf2');
      await switchTo('wf1');
      await press('Enter', { ctrlKey: true });
      return {
        actual: [runs.length, streams[0].closed, streams[1]?.id, node('U').label],
        expected: [1, true, 'run-1', 'edited'],
      };
    },
  ],
  [
    '启动请求返回前切换工作流，可运行另一工作流且再次打开原图时不会启动两次',
    async ({ runs, streams }) => {
      let resolveStart;
      let wf1Starts = 0;
      const start = api.startRun;
      api.startRun = (id, request) => {
        if (id !== 'wf1') return start(id, request);
        wf1Starts++;
        return new Promise((resolve) => { resolveStart = () => resolve(start(id, request)); });
      };
      api.listRuns = async (id) => runs.filter((run) => run.workflow_id === id)
        .map((run) => runSnapshot(run.id, id));
      await click('运行工作流');
      assert.equal(typeof resolveStart, 'function');
      await switchTo('wf2');
      await click('运行工作流');
      await switchTo('wf1');
      assert.equal(button('正在检查运行状态').disabled, true);
      await press('Enter', { ctrlKey: true });
      await act(async () => resolveStart());
      await press('Enter', { ctrlKey: true });
      return {
        actual: [wf1Starts, runs.map((run) => run.workflow_id), streams.map((stream) => stream.id), streams[0]?.closed],
        expected: [1, ['wf2', 'wf1'], ['run-1', 'run-2'], true],
      };
    },
  ],
  [
    '切图后忽略上一张工作流晚到的活动运行',
    async ({ streams, runs }) => {
      await switchTo('wf2');
      await act(async () => api.finishLookup());
      await click('运行工作流');
      return {
        actual: [runs.map((run) => run.workflow_id), streams.map((stream) => stream.id)],
        expected: [['wf2'], ['run-1']],
      };
    },
    () => {
      const pending = new Promise((resolve) => {
        api.finishLookup = () => resolve([runSnapshot('old-run', 'wf1')]);
      });
      api.listRuns = async (id) => id === 'wf1' ? pending : [];
    },
  ],
  [
    '检查运行状态失败可重试，成功后恢复原运行',
    async ({ streams }) => {
      await click('重试检查运行状态');
      return {
        actual: [streams[0]?.id, button('停止运行').disabled],
        expected: ['restored-run', false],
      };
    },
    () => {
      let queries = 0;
      api.listRuns = async () => {
        if (++queries === 1) throw Error('temporary connection failure');
        return [runSnapshot('restored-run', 'wf1')];
      };
    },
  ],
  [
    '载入旧的已完成快照后，运行快捷键仍恢复该图正在执行的任务',
    async ({ runs, streams }) => {
      api.listRuns = async (id) => runs.filter((run) => run.workflow_id === id)
        .map((run) => runSnapshot(run.id, id));
      await click('运行工作流');
      await click('运行历史记录');
      await act(async () => {
        props.RunHistoryModal.onSelectRun(runSnapshot('past-run', 'wf1', { status: 'completed' }));
        props.RunHistoryModal.onClose();
      });
      assert.equal(props.InspectorPanel.activeRunId, 'past-run');
      await press('Enter', { metaKey: true });
      return {
        actual: [runs.length, streams[0].closed, streams[1]?.id, props.InspectorPanel.activeRunId],
        expected: [1, true, 'run-1', 'run-1'],
      };
    },
  ],
  [
    '无正在运行的任务时，从旧快照单跑继续使用该快照作为基准',
    async ({ runs }) => {
      await click('运行历史记录');
      await act(async () => {
        props.RunHistoryModal.onSelectRun(runSnapshot('past-run', 'wf1', { status: 'completed' }));
        props.RunHistoryModal.onClose();
      });
      await act(async () => props.InspectorPanel.onRunSingle('A', false));
      return {
        actual: [runs.length, runs[0]?.req.base_run_id, runs[0]?.req.only_node_id],
        expected: [1, 'past-run', 'A'],
      };
    },
  ],
  [
    '重新打开工作流后修改提示词并续跑，使用本工作流最近完成的根运行',
    async ({ data, runs }) => {
      assert.equal(props.InspectorPanel.activeRunId, null);
      const user_template = '{{ X.output }}\n补充验收标准';
      const current = node('A');
      await act(async () => props.InspectorPanel.onUpdateNode({
        ...current,
        config: { ...current.config, user_template },
      }));
      await act(async () => props.InspectorPanel.onRunFromHere('A'));
      assert.equal(data.wf1.nodes.find((n) => n.id === 'A').config.user_template, user_template);
      return {
        actual: [runs.length, runs[0]?.req.base_run_id, runs[0]?.req.start_node_id],
        expected: [1, 'prior-completed', 'A'],
      };
    },
    () => {
      api.listRuns = async () => [
        runSnapshot('recent-failure', 'wf1', { status: 'failed' }),
        runSnapshot('unrelated-completed', 'wf2', { status: 'completed' }),
        runSnapshot('child-completed', 'wf1', { status: 'completed', parent_run_id: 'prior-completed' }),
        runSnapshot('prior-completed', 'wf1', { status: 'completed' }),
        runSnapshot('older-completed', 'wf1', { status: 'completed' }),
      ];
    },
  ],
  [
    '输入和输入法组合期间 Ctrl / Cmd+Enter 不启动工作流，画布快捷键仍可运行',
    async ({ runs }) => {
      const input = document.body.appendChild(document.createElement('input'));
      try {
        await press('Enter', { ctrlKey: true }, input);
        assert.equal(runs.length, 0, '文本输入期间不应启动运行');
        await press('Enter', { metaKey: true, keyCode: 229 });
        assert.equal(runs.length, 0, '输入法确认期间不应启动运行');
        await press('Enter', { metaKey: true });
        return {
          actual: runs.map((run) => run.workflow_id),
          expected: ['wf1'],
        };
      } finally {
        input.remove();
      }
    },
  ],
  [
    '框选节点与相连边后 Delete 删除所选节点及全部关联边',
    async () => {
      const nodes = [{ id: 'A' }, { id: 'Y' }];
      const edges = [{ id: 'XA' }, { id: 'AY' }];
      const select = ({ id }) => ({ type: 'select', id, selected: true });
      await act(async () => {
        props.ReactFlow.onNodesChange(nodes.map(select));
        props.ReactFlow.onEdgesChange(edges.map(select));
      });
      await act(async () => props.ReactFlow.onSelectionChange({ nodes, edges }));
      await press('Delete');
      return {
        actual: { nodes: props.ReactFlow.nodes.map((n) => n.id), edges: endpoints() },
        expected: { nodes: ['X', 'U', 'B', 'V'], edges: ['B→V', 'U→B'] },
      };
    },
  ],
  [
    '单选连线后 Delete 仅删除该边',
    async () => {
      const before = props.ReactFlow.nodes.map((n) => n.id);
      await act(async () => props.ReactFlow.onEdgesChange([{ type: 'select', id: 'XA', selected: true }]));
      await act(async () => props.ReactFlow.onSelectionChange({ nodes: [], edges: [{ id: 'XA' }] }));
      await press('Delete');
      return {
        actual: { nodes: props.ReactFlow.nodes.map((n) => n.id), edges: endpoints() },
        expected: { nodes: before, edges: ['A→Y', 'B→V', 'U→B'] },
      };
    },
  ],
  [
    '撤销创建副本后重新打开节点面板，选中首个有效节点',
    async () => {
      await act(async () =>
        props.ReactFlow.onNodeContextMenu({ preventDefault() {}, clientX: 20, clientY: 20 }, { id: 'A' })
      );
      await click('创建副本');
      const copy = props.InspectorPanel.node;
      assert.equal(copy.label, 'wf1-A 副本');
      await click('撤销');
      assert.equal(node(copy.id), undefined);
      await act(async () => props.ReactFlow.onSelectionChange({ nodes: [], edges: [] }));
      await click('节点面板');
      return {
        actual: { open: button('节点面板').getAttribute('aria-pressed'), id: props.InspectorPanel.node?.id },
        expected: { open: 'true', id: 'X' },
      };
    },
  ],
  [
    '历史待审节点已删除时从快照打开只读输出审批并保留当前图',
    async ({ data }) => {
      const snapshot = structuredClone(data.wf1);
      const review = snapshot.nodes.find((n) => n.id === 'A');
      await act(async () => props.InspectorPanel.onDeleteNode(review.id));
      await editU();
      const before = structuredClone(props.ReactFlow.nodes.map((n) => n.data.wfNode));
      const edges = endpoints();
      assert.equal(node(review.id), undefined);
      await click('运行历史记录');
      await act(async () => {
        props.RunHistoryModal.onSelectRun({
          id: 'old-review',
          workflow_id: 'wf1',
          workflow_snapshot: snapshot,
          status: 'waiting_human',
          total_tokens: 0,
          total_cost_usd: 0,
          node_states: { A: { node_id: 'A', status: 'waiting_human', output: { content: 'draft' } } },
        });
        props.RunHistoryModal.onClose();
      });
      assert.deepEqual(
        props.ReactFlow.nodes.map((n) => n.data.wfNode),
        before
      );
      assert.deepEqual(endpoints(), edges);
      const panel = props.InspectorPanel;
      assert.deepEqual(panel.node, review);
      return {
        actual: {
          open: button('节点面板').getAttribute('aria-pressed'),
          snapshotOnly: panel.snapshotOnly,
          tab: panel.focusRequest?.tab,
          output: panel.runState?.output?.content,
        },
        expected: { open: 'true', snapshotOnly: true, tab: 'output', output: 'draft' },
      };
    },
  ],
  [
    '再次打开历史中的桌面端专家，定位回填面板并提交原运行版本',
    async ({ data }) => {
      const snapshot = structuredClone(data.wf1);
      const expert = snapshot.nodes.find((n) => n.id === 'A');
      expert.kind = 'llm_expert';
      await act(async () => props.InspectorPanel.onDeleteNode(expert.id));
      const run = {
        id: 'desktop-run', workflow_id: 'wf1', workflow_snapshot: snapshot,
        updated_at: '2026-12-30T00:00:00.123456Z',
        status: 'waiting_human', total_tokens: 0, total_cost_usd: 0,
        node_states: {
          A: {
            node_id: 'A', status: 'waiting_human', iteration: 1,
            output: { content: '', structured_data: { desktop_handoff: true, instructions: '等待回填' } },
          },
        },
      };
      const reopen = async () => {
        await click('运行历史记录');
        await act(async () => {
          props.RunHistoryModal.onSelectRun(structuredClone(run));
          props.RunHistoryModal.onClose();
        });
        assert.equal(button('节点面板').getAttribute('aria-pressed'), 'true');
        assert.equal(props.InspectorPanel.node?.kind, 'llm_expert');
        assert.equal(props.InspectorPanel.focusRequest?.tab, 'output');
        assert.equal(props.InspectorPanel.runState?.output.structured_data.desktop_handoff, true);
      };
      await reopen();
      await act(async () => props.InspectorPanel.onClose());
      await reopen();
      let sent;
      api.resumeHitl = async (id, decision) => {
        sent = [id, decision.node_id, decision.action, decision.edited_content, decision.expected_updated_at];
        return { status: 'resuming', run_id: id };
      };
      await act(async () => props.InspectorPanel.onResumeHitl('A', 'approve', '桌面端回复'));
      return { actual: sent, expected: [run.id, 'A', 'approve', '桌面端回复', run.updated_at] };
    },
  ],
  [
    '晚连接时通过快照恢复已完成的节点',
    async ({ streams }) => {
      await click('运行工作流');
      await act(async () => streams[0].onopen());
      return {
        actual: {
          closed: streams[0].closed,
          output: props.ReactFlow.nodes[0].data.runState?.output?.content,
        },
        expected: { closed: true, output: 'wf1-result' },
      };
    },
  ],
  [
    '重连后通过快照恢复完成状态',
    async ({ streams }) => {
      const get = api.getRun;
      api.getRun = async (id) => ({ ...(await get(id)), status: 'running', node_states: {} });
      await click('运行工作流');
      await act(async () => streams[0].onopen());
      assert.equal(streams[0].closed, false);
      api.getRun = get;
      await act(async () => streams[0].onopen());
      return {
        actual: {
          closed: streams[0].closed,
          output: props.ReactFlow.nodes[0].data.runState?.output?.content,
        },
        expected: { closed: true, output: 'wf1-result' },
      };
    },
  ],
  [
    '切图丢弃尚未到达的 GET 结果',
    async ({ streams }) => {
      const get = api.getRun;
      let release;
      const gate = new Promise((resolve) => {
        release = resolve;
      });
      api.getRun = async (id) => {
        await gate;
        return get(id);
      };
      await click('运行工作流');
      await act(async () => streams[0].onopen());
      await switchTo('wf2');
      await act(async () => release());
      return {
        actual: {
          closed: streams[0].closed,
          output: props.ReactFlow.nodes[0].data.runState?.output?.content,
        },
        expected: { closed: true, output: undefined },
      };
    },
  ],
  [
    '按运行历史重新订阅，旧事件不会切换状态',
    async ({ streams }) => {
      await click('运行工作流');
      await click('运行历史记录');
      await act(async () =>
        props.RunHistoryModal.onSelectRun({
          id: 'test',
          workflow_id: 'wf1',
          status: 'running',
          node_states: {},
          total_tokens: 0,
          total_cost_usd: 0,
        })
      );
      await act(async () => streams[0].finish());
      return {
        actual: {
          closed: streams[0].closed,
          n: streams.length,
          output: props.ReactFlow.nodes[0].data.runState?.output?.content,
        },
        expected: { closed: true, n: 2, output: undefined },
      };
    },
  ],
  [
    '保存期间产生的新编辑保留在画布',
    async () => {
      let release;
      const gate = new Promise((resolve) => {
        release = resolve;
      });
      const save = api.saveWorkflow;
      api.saveWorkflow = async (wf) => {
        await gate;
        return save(wf);
      };
      await click('保存');
      await editU();
      await act(async () => release());
      await switchTo('wf2');
      await switchTo('wf1');
      return { actual: node('U').label, expected: 'edited' };
    },
  ],
  [
    '同图撤销和重做各只生效一次',
    async () => {
      await editU();
      await click('撤销');
      const afterUndo = node('U').label;
      await click('重做');
      const afterRedo = node('U').label;
      return { actual: [afterUndo, afterRedo], expected: ['wf1-U', 'edited'] };
    },
  ],
  [
    '内联子图的边界映射可以保存和重载',
    async ({ data }) => {
      const before = endpoints();
      await act(async () => props.ReactFlow.onSelectionChange({ nodes: [{ id: 'A' }, { id: 'B' }] }));
      await click('打包为子流');
      const sub = props.InspectorPanel.node;
      await click('保存');
      assert.equal(data.wf1.nodes.find((n) => n.id === sub.id).config.subflow_boundary_edges.length, 4);
      await switchTo('wf2');
      await switchTo('wf1');
      await act(async () => props.InspectorPanel.onUnpackSubflow(sub.id));
      return { actual: endpoints(), expected: before };
    },
  ],
  [
    '终点审批后立即结束也能恢复',
    async ({ streams }) => {
      const get = api.getRun;
      const version = '2026-12-29T00:00:00.500000000Z';
      api.getRun = async (id) => ({
        ...(await get(id)),
        updated_at: version,
        status: 'waiting_human',
        node_states: { A: { node_id: 'A', status: 'waiting_human', output: { content: 'draft' } } },
      });
      let submitted;
      api.resumeHitl = async (id, req) => {
        submitted = req.expected_updated_at;
        api.getRun = get;
        return { status: 'resuming', run_id: id };
      };
      await click('运行工作流');
      await act(async () => streams[0].onopen());
      assert.equal(props.InspectorPanel.node.id, 'A');
      await act(async () => props.InspectorPanel.onResumeHitl('A', 'approve', 'draft'));
      assert.equal(submitted, version);
      await act(async () => streams[1].onopen());
      return {
        actual: {
          closed: streams[1].closed,
          output: props.ReactFlow.nodes[0].data.runState?.output?.content,
        },
        expected: { closed: true, output: 'wf1-result' },
      };
    },
  ],

  [
    '运行时自动保存的修改应在切换后保留',
    async ({ data, streams }) => {
      await editU();
      await click('运行工作流');
      await act(async () => streams[0].finish());
      const saved = savedU(data);
      await switchTo('wf2');
      await switchTo('wf1');
      const reopened = node('U').label;
      await click('保存');
      return {
        actual: { saved, reopened, savedAgain: savedU(data) },
        expected: { saved: 'edited', reopened: 'edited', savedAgain: 'edited' },
      };
    },
  ],
  [
    '旧运行的完成事件不应影响另一工作流的产物和单跑请求',
    async ({ runs, streams }) => {
      await click('运行工作流');
      await switchTo('wf2');
      await act(async () => streams[0].finish());
      const output = props.ReactFlow.nodes.find((n) => n.id === 'X').data.runState?.output?.content ?? null;
      await act(async () => props.InspectorPanel.onRunSingle('A', false));
      return {
        actual: { output, workflow: runs[1]?.workflow_id, baseRun: runs[1]?.req.base_run_id ?? null },
        expected: { output: null, workflow: 'wf2', baseRun: null },
      };
    },
  ],
  [
    '两条支路打包后再展开应保留原连线',
    async () => {
      const before = endpoints();
      await act(async () => props.ReactFlow.onSelectionChange({ nodes: [{ id: 'A' }, { id: 'B' }] }));
      await click('打包为子流');
      const sub = props.InspectorPanel.node;
      assert.equal(sub.kind, 'subflow', '未生成子流');
      await act(async () => props.InspectorPanel.onUnpackSubflow(sub.id));
      return { actual: endpoints(), expected: before };
    },
  ],
  [
    '在新切换的工作流中撤销不应恢复或覆盖上一工作流',
    async ({ data }) => {
      await editU();
      await click('保存');
      assert.equal(savedU(data), 'edited');
      await switchTo('wf2');
      if (!button('撤销').disabled) await click('撤销');
      const visibleNode = node('X').label;
      await click('保存');
      return {
        actual: { visibleNode, wf1StoredLabel: savedU(data) },
        expected: { visibleNode: 'wf2-X', wf1StoredLabel: 'edited' },
      };
    },
  ],
];

async function main() {
  const App = await loadApp();
  let failures = 0;
  for (const [name, run, beforeRender] of cases) {
    const state = setupApi();
    const root = createRoot(document.getElementById('root'));
    let result;
    try {
      beforeRender?.();
      await act(async () => {
        root.render(React.createElement(React.StrictMode, null, React.createElement(App)));
      });
      result = await run(state);
      assert.deepEqual(result.actual, result.expected);
      console.log('PASS', name, JSON.stringify(result.actual));
    } catch (error) {
      failures++;
      console.log('FAIL', name);
      if (result) {
        console.log('  预期', JSON.stringify(result.expected));
        console.log('  实际', JSON.stringify(result.actual));
      } else {
        console.log('  执行异常', error.message);
      }
    } finally {
      await act(async () => root.unmount());
    }
  }
  console.log('共 ' + cases.length + ' 项，失败 ' + failures + ' 项。');
  if (failures) process.exitCode = 1;
}
main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
