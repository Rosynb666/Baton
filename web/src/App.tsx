import React, { useCallback, useEffect, useId, useLayoutEffect, useMemo, useReducer, useRef, useState } from 'react';
import {
  addEdge,
  applyEdgeChanges,
  applyNodeChanges,
  Background,
  type ReactFlowInstance,
  MiniMap,
  ReactFlow,
  type Connection,
  type Edge,
  type EdgeChange,
  type Node,
  type NodeChange,
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';
import {
  ArrowRightLeft,
  Braces,
  ChevronDown,
  Check,
  CircleHelp,
  Copy,
  FilePlus2,
  Focus,
  ListTree,
  Map as MapIcon,
  Maximize2,
  Minimize2,
  Minus,
  MoreHorizontal,
  PanelRight,
  Plus,
  RefreshCw,
  Scan,
  Search,
  Trash2,
  FileText,
  CornerDownLeft,
  Workflow,
  BarChart3,
  BookOpen,
  Columns2,
  Cpu,
  Eraser,
  FileInput,
  FolderCog,
  GitBranch,
  GitBranchPlus,
  GitMerge,
  History,
  KeyRound,
  Layers,
  LayoutGrid,
  Play,
  Redo2,
  Save,
  Send,
  ShieldCheck,
  Square,
  Terminal,
  Undo2,
  UserCheck,
  Wrench,
} from 'lucide-react';
import { api } from './api';
import { agentActionFailed } from './utils/agent';
import { AgentLaunchModal } from './components/AgentLaunchModal';
import { ArtifactViewerModal } from './components/ArtifactViewerModal';
import { GenerateWorkflowModal } from './components/GenerateWorkflowModal';
import { HarnessNodeCard, type HarnessFlowNodeData } from './components/HarnessNodeCard';
import { InspectorPanel } from './components/InspectorPanel';
import { PromptLibraryModal } from './components/PromptLibraryModal';
import { ProviderModal } from './components/ProviderModal';
import { RoutingProfileModal } from './components/RoutingProfileModal';
import { RunAnalyticsModal } from './components/RunAnalyticsModal';
import { RunHistoryModal } from './components/RunHistoryModal';
import { WorkflowManagerModal } from './components/WorkflowManagerModal';
import { editorReducer, emptyEditor } from './utils/editor';
import { isComposingKey } from './utils/keyboard';
import { autoLayoutWorkflow } from './utils/layout';
import type {
  AgentCliStatus,
  InstalledDesktopApp,
  ModelRoutingProfile,
  NodeKind,
  NodeRunState,
  PromptPreset,
  ProviderConfig,
  RunEvent,
  WorkflowGraph,
  WorkflowNode,
  WorkflowRun,
} from './types';

import { BatonEdge } from './components/BatonEdge';
import { BatonModal } from './components/BatonModal';
import {
  freePosition,
  insertBetween,
  motionTime,
  linkState,
  type Point,
  type InsertAt,
  CARD_WIDTH,
  CARD_HEIGHT,
} from './workbench/canvas';
import { RunConsole, RUN_STATUS_TEXT, type TimelineEntry } from './workbench/RunConsole';
import { Library, Finder, ProjectList, DRAG_NODE, type Command, type NodeItem } from './workbench/Finders';

const EDGE_TYPES = { baton: BatonEdge };
const NODE_TYPES = { harnessNode: HarnessNodeCard };

async function findRunCandidates(
  workflowId: string,
  readRuns: () => Promise<WorkflowRun[]> = () => api.listRuns(workflowId)
) {
  let timeout: ReturnType<typeof setTimeout> | undefined;
  try {
    const runs = await Promise.race([
      readRuns(),
      new Promise<never>((_, reject) => {
        timeout = setTimeout(() => reject(new Error('检查超时')), 10_000);
      }),
    ]);
    const rootRuns = runs.filter((run) => run.workflow_id === workflowId && !run.parent_run_id);
    return {
      active: rootRuns.find((run) => run.status === 'running' || run.status === 'waiting_human'),
      latestCompleted: rootRuns.find((run) => run.status === 'completed'),
    };
  } finally {
    clearTimeout(timeout);
  }
}

// Use identifier-safe suffixes for templates, including HTTP deployments without randomUUID.
const uniqueSuffix = () =>
  Array.from(crypto.getRandomValues(new Uint32Array(2)), (n) => n.toString(36).padStart(7, '0')).join('');

const PALETTE: NodeItem[] = [
  { kind: 'input', title: '任务输入', tag: 'file/dir', Icon: FileInput },
  { kind: 'llm_expert', title: '领域模型', tag: 'model', Icon: Cpu },
  { kind: 'model_arena', title: 'A/B 竞技场', tag: 'arena', Icon: Columns2 },
  { kind: 'prompt_template', title: '提示词模板', tag: 'jinja', Icon: Braces },
  { kind: 'code_sandbox', title: '工程沙盒', tag: 'verify', Icon: Terminal },
  { kind: 'tool_call', title: '工具 / MCP', tag: 'mcp/doi', Icon: Wrench },
  { kind: 'router', title: '智能路由', tag: 'route', Icon: GitBranch },
  { kind: 'merge', title: '产物汇聚', tag: 'merge', Icon: GitMerge },
  { kind: 'human_checkpoint', title: '人工检查点', tag: 'hitl', Icon: UserCheck },
  { kind: 'critic_gate', title: '审稿循环', tag: 'critic', Icon: ShieldCheck },
  { kind: 'subflow', title: '子工作流', tag: 'subflow', Icon: Layers },
];

/** The Baton mark keeps its own contrast in either system appearance. */
const BatonMark: React.FC = () => (
  <span className="brand-mark" aria-hidden="true">
    <svg width="22" height="22" viewBox="0 0 14 14" fill="none">
      <line x1="2.4" y1="11.6" x2="10.2" y2="3.8" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" />
      <circle cx="11.2" cy="2.8" r="1.4" fill="#ffc38b" />
    </svg>
  </span>
);

function visibleMenuItems(root: HTMLElement | null) {
  return Array.from(root?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? []).filter(
    (button) => button.getClientRects().length > 0
  );
}

export default function App() {
  const [{ workflows, activeId, past, future }, dispatch] = useReducer(editorReducer, emptyEditor);
  const activeWorkflow = workflows.find((wf) => wf.id === activeId) ?? null;
  const [providers, setProviders] = useState<ProviderConfig[]>([]);
  const [profiles, setProfiles] = useState<ModelRoutingProfile[]>([]);
  const [agents, setAgents] = useState<AgentCliStatus[]>([]);
  const [desktopApps, setDesktopApps] = useState<InstalledDesktopApp[]>([]);
  const [presets, setPresets] = useState<PromptPreset[]>([]);
  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
  const [selectedNodeIds, setSelectedNodeIds] = useState<string[]>([]);
  const [activeRun, setActiveRun] = useState<WorkflowRun | null>(null);
  const [nodeStates, setNodeStates] = useState<Record<string, NodeRunState>>({});
  const [runLookup, setRunLookup] = useState<{
    workflowId: string;
    status: 'checking' | 'ready' | 'error';
  } | null>(null);
  const [timeline, setTimeline] = useState<TimelineEntry[]>([]);
  const [showProviders, setShowProviders] = useState(false);
  const [showRouting, setShowRouting] = useState(false);
  const [showAgentLaunch, setShowAgentLaunch] = useState(false);
  const [showWfManager, setShowWfManager] = useState(false);
  const [showHistory, setShowHistory] = useState(false);
  const [showPromptLibrary, setShowPromptLibrary] = useState(false);
  const [showGenerator, setShowGenerator] = useState(false);
  const [showAnalytics, setShowAnalytics] = useState(false);
  const [viewerNodeId, setViewerNodeId] = useState<string | null>(null);
  const [layoutTick, setLayoutTick] = useState(0);
  const [feedbackEdgeMode, setFeedbackEdgeMode] = useState(false);
  const [saving, setSaving] = useState(false);
  const [nodeMeasured, setNodeMeasured] = useState<Record<string, { width?: number; height?: number }>>({});
  const [panel, setPanel] = useState(false);
  const [panelSize, setPanelSize] = useState(372);
  const [panelRequest, requestPanel] = useState<{
    nodeId: string;
    tab: 'config' | 'output';
    nonce: number;
    snapshotId?: string;
  }>();
  const [insert, setInsert] = useState<InsertAt | null>(null);
  const [finder, setFinder] = useState<'all' | 'nodes' | null>(null);
  const [projects, setProjects] = useState(false);
  const [help, setHelp] = useState(false);
  const [clearPrompt, setClearPrompt] = useState(false);
  const [menu, setMenu] = useState(false);
  const [tray, setTray] = useState(false);
  const [map, setMap] = useState(true);
  const [zen, setZen] = useState(false);
  const [follow, setFollow] = useState(false);
  const [zoom, setZoom] = useState(1);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState('');
  const [edgeSelection, selectEdge] = useState<string | null>(null);
  const [context, setContext] = useState<{ id: string; x: number; y: number } | null>(null);
  const canvas = useRef<HTMLElement>(null);
  const flow = useRef<ReactFlowInstance<Node, Edge> | null>(null);
  const beforeTrayResize = useRef<{ graph: ReactFlowInstance<Node, Edge>; height: number } | null>(null);
  const libraryRef = useRef<HTMLDivElement>(null);
  const moreRef = useRef<HTMLDivElement>(null);
  const moreButton = useRef<HTMLButtonElement>(null);
  const moreFromEnd = useRef(false);
  const moreId = useId();
  const savedGraphs = useRef(new Map<string, WorkflowGraph>());
  const lookupStatus = runLookup?.workflowId === activeId ? runLookup.status : 'checking';
  const runLocked =
    lookupStatus !== 'ready' || activeRun?.status === 'running' || activeRun?.status === 'waiting_human';
  const dirty = !!activeWorkflow && savedGraphs.current.get(activeWorkflow.id) !== activeWorkflow;
  const stopMonitor = useRef<(() => void) | null>(null);
  const runEpoch = useRef(0);
  const pendingAction = useRef(false);
  const pendingRunRequests = useRef(new Map<string, Promise<unknown>>());
  const checkingRun = useRef<{ workflowId: string; epoch: number } | null>(null);
  const deferReviewFor = useRef<string | null>(null);
  const saveQueue = useRef(Promise.resolve());

  const toggleTray = useCallback(() => {
    if (canvas.current && flow.current) {
      beforeTrayResize.current = { graph: flow.current, height: canvas.current.clientHeight };
    }
    setTray((open) => !open);
  }, []);

  useLayoutEffect(() => {
    const previous = beforeTrayResize.current;
    beforeTrayResize.current = null;
    if (!previous || previous.graph !== flow.current || !canvas.current) return;
    // Keep the same point at the center of the space left for the canvas.
    const offset = (canvas.current.clientHeight - previous.height) / 2;
    if (!offset) return;
    const viewport = previous.graph.getViewport();
    void previous.graph.setViewport({ ...viewport, y: viewport.y + offset }, { duration: motionTime() });
  }, [tray]);

  const detachRun = useCallback(() => {
    stopMonitor.current?.();
    stopMonitor.current = null;
    pendingAction.current = false;
    deferReviewFor.current = null;
    return ++runEpoch.current;
  }, []);

  const resetCanvas = useCallback(
    (selection: string | null) => {
      detachRun();
      setSelectedNodeId(selection);
      setSelectedNodeIds([]);
      setNodeMeasured({});
      setActiveRun(null);
      setNodeStates({});
      setRunLookup(null);
      setTimeline([]);
      setViewerNodeId(null);
      setFeedbackEdgeMode(false);
      setPanel(false);
      setInsert(null);
      setContext(null);
      selectEdge(null);
      setZen(false);
      setTray(false);
      requestPanel(undefined);
      flow.current = null;
    },
    [detachRun]
  );

  const openWorkflow = useCallback(
    (workflow: WorkflowGraph) => {
      if (!savedGraphs.current.has(workflow.id)) savedGraphs.current.set(workflow.id, workflow);
      resetCanvas(null);
      dispatch({ type: 'open', workflow });
    },
    [resetCanvas]
  );

  const pushLog = useCallback((level: TimelineEntry['level'], text: string, nodeId?: string) => {
    setTimeline((prev) => [
      {
        id: `${Date.now()}-${Math.random()}`,
        time: new Date().toLocaleTimeString('zh-Hans', { hour12: false }),
        level,
        nodeId,
        text,
      },
      ...prev.slice(0, 50),
    ]);
  }, []);

  const commitWorkflow = useCallback((next: WorkflowGraph) => {
    dispatch({ type: 'edit', id: next.id, change: () => next });
  }, []);

  const handleUndo = useCallback(() => {
    if (!past.length) return;
    selectEdge(null);
    setInsert(null);
    setContext(null);
    dispatch({ type: 'undo' });
    pushLog('info', '已撤销上一步画布修改');
  }, [past.length, pushLog]);

  const handleRedo = useCallback(() => {
    if (!future.length) return;
    selectEdge(null);
    setInsert(null);
    setContext(null);
    dispatch({ type: 'redo' });
    pushLog('info', '已重做画布修改');
  }, [future.length, pushLog]);

  const packSelectedAsSubflow = useCallback(() => {
    if (!activeWorkflow || selectedNodeIds.length < 2) return;
    const selSet = new Set(selectedNodeIds);
    const innerNodes = activeWorkflow.nodes.filter((n) => selSet.has(n.id));
    if (innerNodes.length < 2) return;
    const innerEdges = activeWorkflow.edges.filter((e) => selSet.has(e.source) && selSet.has(e.target));
    const boundary = activeWorkflow.edges.filter((e) => selSet.has(e.source) !== selSet.has(e.target));
    const crossesReviewLoop = activeWorkflow.nodes.some(
      (n) =>
        n.kind === 'critic_gate' &&
        n.config.retry_target_node_id &&
        selSet.has(n.id) !== selSet.has(n.config.retry_target_node_id)
    );
    if (boundary.some((e) => e.is_feedback) || crossesReviewLoop) {
      pushLog('warn', '审稿与打回目标需要在同一工作流内，请一并选择后再打包。');
      return;
    }
    const subId = `subflow_${uniqueSuffix()}`;
    const avgX = innerNodes.reduce((s, n) => s + n.position.x, 0) / innerNodes.length;
    const avgY = innerNodes.reduce((s, n) => s + n.position.y, 0) / innerNodes.length;

    const now = new Date().toISOString();
    const inlineGraph: WorkflowGraph = {
      id: `${subId}_graph`,
      name: `子流 (${innerNodes.length} 节点)`,
      description: '从画布折叠封装的复用子工作流',
      nodes: innerNodes,
      edges: innerEdges,
      max_budget_usd: activeWorkflow.max_budget_usd,
      created_at: now,
      updated_at: now,
    };

    const subNode: WorkflowNode = {
      id: subId,
      label: `子工作流 (${innerNodes.length} 节点)`,
      kind: 'subflow',
      domain_tag: 'subflow',
      position: { x: avgX, y: avgY },
      config: {
        input_text: '',
        system_prompt: '',
        user_template: '{{ input }}',
        guardrails: [],
        context_dialect: 'markdown',
        few_shot_examples: [],
        prompt_versions: [],
        routes: [],
        sandbox_mode: 'python_exec',
        code_template: '',
        review_criteria: '',
        hitl_instructions: '',
        subflow_inline_graph: inlineGraph,
        subflow_boundary_edges: boundary,
        enable_cache: true,
      },
    };

    const outerEdges = activeWorkflow.edges
      .filter((e) => !(selSet.has(e.source) && selSet.has(e.target)))
      .map((e) => {
        if (selSet.has(e.target) && !selSet.has(e.source)) {
          return { ...e, target: subId, target_handle: null };
        }
        if (selSet.has(e.source) && !selSet.has(e.target)) {
          return { ...e, source: subId, source_handle: null };
        }
        return e;
      });

    commitWorkflow({
      ...activeWorkflow,
      nodes: [...activeWorkflow.nodes.filter((n) => !selSet.has(n.id)), subNode],
      edges: outerEdges,
    });
    setPanel(false);
    selectEdge(null);
    setSelectedNodeId(subId);
    setSelectedNodeIds([subId]);
    pushLog('ok', `已将 ${innerNodes.length} 个节点封装为子工作流 ${subId}`);
  }, [activeWorkflow, selectedNodeIds, commitWorkflow, pushLog]);

  const unpackSubflow = useCallback(
    (subNodeId: string) => {
      if (!activeWorkflow) return;
      const target = activeWorkflow.nodes.find((n) => n.id === subNodeId);
      const inline = target?.config.subflow_inline_graph;
      if (!target || !inline || inline.nodes.length === 0) return;

      const innerIds = new Set(inline.nodes.map((n) => n.id));
      if (activeWorkflow.nodes.some((n) => innerIds.has(n.id))) {
        pushLog('err', '展开后的节点 ID 与现有画布冲突，请先解决重复节点。');
        return;
      }
      const boundary = new Map((target.config.subflow_boundary_edges ?? []).map((e) => [e.id, e]));
      const roots = inline.nodes.filter(
        (n) => !inline.edges.some((e) => !e.is_feedback && e.target === n.id)
      );
      const ends = inline.nodes.filter((n) => !inline.edges.some((e) => !e.is_feedback && e.source === n.id));
      const remappedEdges: WorkflowGraph['edges'] = [];
      for (const edge of activeWorkflow.edges) {
        const original = boundary.get(edge.id);
        if (edge.target === subNodeId || edge.source === subNodeId) {
          const incoming = edge.target === subNodeId;
          const fallback = incoming ? roots : ends;
          const originalId = incoming ? original?.target : original?.source;
          const endpoint = originalId ?? (fallback.length === 1 ? fallback[0].id : null);
          if (!endpoint || !innerIds.has(endpoint)) {
            pushLog('warn', '存在未指定内部端点的连线，请先断开对应连线后再展开子流。');
            return;
          }
          remappedEdges.push(
            incoming
              ? { ...edge, target: endpoint, target_handle: original?.target_handle }
              : { ...edge, source: endpoint, source_handle: original?.source_handle }
          );
        } else {
          remappedEdges.push(edge);
        }
      }

      commitWorkflow({
        ...activeWorkflow,
        nodes: [...activeWorkflow.nodes.filter((n) => n.id !== subNodeId), ...inline.nodes],
        edges: [...remappedEdges, ...inline.edges],
      });
      setSelectedNodeId(inline.nodes[0].id);
      setSelectedNodeIds([inline.nodes[0].id]);
      setLayoutTick((t) => t + 1);
      pushLog('info', `已将子工作流展开为 ${inline.nodes.length} 个独立节点`);
    },
    [activeWorkflow, commitWorkflow, pushLog]
  );

  useEffect(() => {
    let disposed = false;
    (async () => {
      try {
        const [wfs, provs, psets, profs, agentList, desktopList] = await Promise.all([
          api.listWorkflows(),
          api.listProviders(),
          api.listPromptPresets(),
          api.listRoutingProfiles(),
          api.listAgents(),
          typeof api.listDesktopApps === 'function'
            ? api.listDesktopApps().catch(() => [] as InstalledDesktopApp[])
            : Promise.resolve([] as InstalledDesktopApp[]),
        ]);
        if (disposed) return;
        savedGraphs.current = new Map(wfs.map((w) => [w.id, w]));
        dispatch({ type: 'load', workflows: wfs });
        setLoading(false);
        setProviders(provs);
        setPresets(psets);
        setProfiles(profs);
        setAgents(agentList);
        setDesktopApps(desktopList);
      } catch (e) {
        if (!disposed) {
          setLoading(false);
          setLoadError((e as Error).message);
          pushLog('err', `加载后端失败：${(e as Error).message}`);
        }
      }
    })();
    return () => {
      disposed = true;
      detachRun();
    };
  }, [detachRun, pushLog]);

  const markDownstreamStale = useCallback((editedNodeId: string, wf: WorkflowGraph) => {
    const visited = new Set<string>();
    const queue = [editedNodeId];
    while (queue.length > 0) {
      const curr = queue.shift()!;
      for (const e of wf.edges) {
        if (!e.is_feedback && e.source === curr && !visited.has(e.target)) {
          visited.add(e.target);
          queue.push(e.target);
        }
      }
    }
    setNodeStates((prev) => {
      const next = { ...prev };
      for (const id of [editedNodeId, ...visited]) {
        if (next[id] && (next[id].status === 'passed' || next[id].status === 'cached')) {
          next[id] = { ...next[id], status: 'stale' };
        }
      }
      return next;
    });
  }, []);

  const subscribeRun = useCallback(
    (run: WorkflowRun) => {
      const { id: runId, workflow_id: workflowId } = run;
      const epoch = runEpoch.current;
      let eventCount = 0;
      let requestCount = 0;
      let applied = 0;
      let closed = false;
      let timer: ReturnType<typeof setInterval> | undefined;
      const current = () => !closed && runEpoch.current === epoch;
      const close = () => {
        closed = true;
        if (stopMonitor.current === close) stopMonitor.current = null;
        es.close();
        clearInterval(timer);
      };

      // A job may already have finished when the first connection (or a reconnect) opens.
      // Discard stale reads and preserve token deltas that have not reached SQLite yet.
      const sync = async () => {
        if (!current()) return;
        const version = eventCount;
        const request = ++requestCount;
        try {
          const snapshot = await api.getRun(runId);
          if (
            !current() ||
            request < applied ||
            snapshot.id !== runId ||
            snapshot.workflow_id !== workflowId ||
            version !== eventCount
          )
            return;
          applied = request;
          setActiveRun(snapshot);
          if (snapshot.status === 'running') {
            setNodeStates((prev) => {
              const states = { ...snapshot.node_states };
              for (const [id, state] of Object.entries(prev)) {
                const next = states[id];
                if (
                  state.status === 'running' &&
                  next &&
                  (next.status === 'pending' ||
                    next.iteration < state.iteration ||
                    (next.status === 'running' && next.iteration === state.iteration))
                ) {
                  states[id] = state;
                }
              }
              return states;
            });
            return;
          }
          setNodeStates(snapshot.node_states);
          if (snapshot.status === 'waiting_human') {
            const waiting = Object.values(snapshot.node_states).find((st) => st.status === 'waiting_human');
            if (waiting) {
              setSelectedNodeId(waiting.node_id);
              setSelectedNodeIds([waiting.node_id]);
            }
          }
          close();
        } catch {
          // Retry with the next connection or periodic status check.
        }
      };

      const es = api.subscribeRunEvents(runId, (ev: RunEvent) => {
        if (!current() || ev.run_id !== runId) return;
        eventCount++;
        switch (ev.type) {
          case 'run_started':
            pushLog('info', `开始执行工作流 (${ev.run_id.slice(0, 8)})`);
            break;
          case 'node_status_changed':
            setNodeStates((prev) => ({
              ...prev,
              [ev.node_id]: {
                ...(prev[ev.node_id] ?? { node_id: ev.node_id, iteration: 0 }),
                status: ev.status,
                iteration: ev.iteration,
                streaming_text: ev.status === 'running' ? '' : prev[ev.node_id]?.streaming_text,
              },
            }));
            break;
          case 'node_token_delta':
            setNodeStates((prev) => {
              const cur = prev[ev.node_id] ?? {
                node_id: ev.node_id,
                status: 'running',
                iteration: 1,
              };
              return {
                ...prev,
                [ev.node_id]: {
                  ...cur,
                  streaming_text: (cur.streaming_text ?? '') + ev.delta,
                },
              };
            });
            break;
          case 'node_completed':
            setNodeStates((prev) => {
              const prevHist = prev[ev.node_id]?.history ?? [];
              return {
                ...prev,
                [ev.node_id]: {
                  ...(prev[ev.node_id] ?? { node_id: ev.node_id, iteration: ev.artifact.iteration }),
                  status: ev.status,
                  output: ev.artifact,
                  history: [...prevHist, ev.artifact],
                  rendered_prompt: ev.rendered_prompt ?? prev[ev.node_id]?.rendered_prompt,
                  streaming_text: undefined,
                  error: null,
                },
              };
            });
            pushLog(
              ev.status === 'cached' || ev.status === 'waiting_human' ? 'info' : 'ok',
              ev.status === 'cached'
                ? `缓存命中 ${ev.node_id}，跳过重复调用`
                : ev.status === 'waiting_human'
                  ? `节点 ${ev.node_id} 需要人工确认`
                  : `完成 ${ev.node_id} (${ev.artifact.model_used || 'node'}, ${ev.artifact.usage.latency_ms}ms)`,
              ev.node_id
            );
            break;
          case 'node_failed':
            setNodeStates((prev) => ({
              ...prev,
              [ev.node_id]: {
                ...(prev[ev.node_id] ?? { node_id: ev.node_id, iteration: 1 }),
                status: 'failed',
                error: ev.error,
                streaming_text: undefined,
              },
            }));
            pushLog('err', `节点失败 ${ev.node_id}：${ev.error}`, ev.node_id);
            break;
          case 'critic_revision_triggered':
            pushLog('warn', `审稿打回 ${ev.critic_node_id} → ${ev.target_node_id} (第 ${ev.iteration} 轮)`);
            break;
          case 'human_input_required':
            setActiveRun((r) => (r?.id === runId ? { ...r, status: 'waiting_human' } : r));
            setSelectedNodeId(ev.node_id);
            setSelectedNodeIds([ev.node_id]);
            pushLog('warn', `节点 ${ev.node_id} 等待审阅`, ev.node_id);
            void sync();
            break;
          case 'run_completed':
            setActiveRun((r) =>
              r?.id === runId
                ? {
                    ...r,
                    status: ev.status,
                    total_cost_usd: ev.total_cost_usd,
                    total_tokens: ev.total_tokens,
                  }
                : r
            );
            pushLog(
              ev.status === 'completed' ? 'ok' : 'err',
              `执行结束 (${RUN_STATUS_TEXT[ev.status] ?? ev.status}) · ${ev.total_tokens} tok · $${ev.total_cost_usd.toFixed(4)}`
            );
            void sync();
            break;
        }
      });
      stopMonitor.current = close;
      es.onopen = () => void sync();
      es.onerror = () => void sync();
      timer = setInterval(() => void sync(), 5000);
    },
    [pushLog]
  );

  const showRecoveredRun = useCallback((run: WorkflowRun) => {
    // Returning to a canvas should not open the approval panel until asked.
    deferReviewFor.current = run.status === 'waiting_human' ? run.id : null;
    setActiveRun(run);
    setNodeStates(run.node_states);
    if (run.status === 'running') subscribeRun(run);
  }, [subscribeRun]);

  const restoreActiveRun = useCallback(async (workflowId: string) => {
    const epoch = runEpoch.current;
    if (checkingRun.current?.workflowId === workflowId && checkingRun.current.epoch === epoch) return;
    const check = { workflowId, epoch };
    checkingRun.current = check;
    const isCurrent = () => runEpoch.current === epoch && checkingRun.current === check;
    setRunLookup({ workflowId, status: 'checking' });

    try {
      const { active: run } = await findRunCandidates(workflowId, async () => {
        // The server may not have recorded a start or approval that is still being sent.
        await pendingRunRequests.current.get(workflowId)?.catch(() => undefined);
        return isCurrent() ? api.listRuns(workflowId) : [];
      });
      if (!isCurrent()) return;
      if (run) showRecoveredRun(run);
      setRunLookup({ workflowId, status: 'ready' });
    } catch (error) {
      if (!isCurrent()) return;
      setRunLookup({ workflowId, status: 'error' });
      pushLog('err', `无法检查正在运行的工作流：${(error as Error).message}`);
    } finally {
      if (checkingRun.current === check) checkingRun.current = null;
    }
  }, [showRecoveredRun, pushLog]);

  useEffect(() => {
    if (activeId) void restoreActiveRun(activeId);
  }, [activeId, restoreActiveRun]);

  // Serialize writes from shortcuts, the Run button and modal actions.
  const persistWorkflow = useCallback(async (original: WorkflowGraph, target = original) => {
    const request = saveQueue.current.then(() => api.saveWorkflow(target));
    saveQueue.current = request.then(
      () => undefined,
      () => undefined
    );
    const saved = await request;
    savedGraphs.current.set(saved.id, saved);
    dispatch({ type: 'saved', original, saved });
    return saved;
  }, []);

  const handleSaveWorkflow = useCallback(
    async (wfToSave?: WorkflowGraph) => {
      const target = wfToSave ?? activeWorkflow;
      if (!target || !activeWorkflow) return;
      setSaving(true);
      try {
        const saved = await persistWorkflow(activeWorkflow, target);
        pushLog('info', `已保存工作流“${saved.name}”`);
      } catch (e) {
        pushLog('err', `保存失败：${(e as Error).message}`);
      } finally {
        setSaving(false);
      }
    },
    [activeWorkflow, persistWorkflow, pushLog]
  );

  const startExecution = useCallback(
    async (opts: { onlyNodeId?: string; startNodeId?: string; forceRerun?: boolean } = {}) => {
      if (
        !activeWorkflow?.nodes.length ||
        pendingAction.current ||
        pendingRunRequests.current.has(activeWorkflow.id) ||
        activeRun?.status === 'running' ||
        activeRun?.status === 'waiting_human'
      )
        return;
      if (lookupStatus !== 'ready') {
        if (lookupStatus === 'error') void restoreActiveRun(activeWorkflow.id);
        return;
      }
      const workflowId = activeWorkflow.id;
      const epoch = detachRun();
      pendingAction.current = true;
      const request = (async () => {
        await persistWorkflow(activeWorkflow);
        if (runEpoch.current !== epoch) return;
        // A history entry may be on screen while another run of the same workflow is active.
        const candidates = await findRunCandidates(workflowId).catch((error) => {
          if (runEpoch.current === epoch) setRunLookup({ workflowId, status: 'error' });
          throw error;
        });
        if (runEpoch.current !== epoch) return;
        if (candidates.active) {
          showRecoveredRun(candidates.active);
          return;
        }
        const baseRunId = activeRun?.workflow_id === workflowId ? activeRun.id : null;
        setMenu(false);
        return api.startRun(workflowId, {
          base_run_id: baseRunId ?? (opts.startNodeId ? candidates.latestCompleted?.id ?? null : null),
          only_node_id: opts.onlyNodeId ?? null,
          start_node_id: opts.startNodeId ?? null,
          force_rerun: Boolean(opts.forceRerun),
        });
      })();
      pendingRunRequests.current.set(workflowId, request);
      try {
        const run = await request;
        if (!run || runEpoch.current !== epoch || run.workflow_id !== workflowId) return;
        setActiveRun(run);
        setNodeStates(run.node_states);
        if (run.status === 'running') subscribeRun(run);
      } catch (e) {
        if (runEpoch.current === epoch) {
          pushLog('err', `启动运行失败：${(e as Error).message}`);
          setTray(true);
        }
      } finally {
        pendingRunRequests.current.delete(workflowId);
        if (runEpoch.current === epoch) pendingAction.current = false;
      }
    },
    [
      activeWorkflow, activeRun, detachRun, lookupStatus, persistWorkflow,
      restoreActiveRun, showRecoveredRun, subscribeRun, pushLog,
    ]
  );

  const handleResumeHitl = useCallback(
    async (
      nodeId: string,
      action: 'approve' | 'reject_and_revise' | 'reject_and_discard',
      editedContent?: string,
      feedback?: string,
      rejectToNodeId?: string | null,
      budgetIncreaseUsd?: number | null
    ) => {
      if (
        !activeRun ||
        activeRun.workflow_id !== activeId ||
        activeRun.status !== 'waiting_human' ||
        pendingAction.current ||
        pendingRunRequests.current.has(activeRun.workflow_id)
      )
        return;
      if (activeRun.parent_run_id) {
        pushLog('warn', '请打开父工作流，从子流节点继续审批。');
        return;
      }
      const epoch = detachRun();
      pendingAction.current = true;
      const workflowId = activeRun.workflow_id;
      const request = Promise.resolve().then(() =>
        api.resumeHitl(activeRun.id, {
          node_id: nodeId,
          expected_updated_at: activeRun.updated_at,
          action,
          edited_content: editedContent ?? null,
          feedback: feedback ?? null,
          reject_to_node_id: rejectToNodeId ?? null,
          budget_increase_usd: budgetIncreaseUsd ?? null,
        })
      );
      pendingRunRequests.current.set(workflowId, request);
      try {
        await request;
        if (runEpoch.current !== epoch) return;
        const resumed: WorkflowRun = { ...activeRun, status: 'running' };
        setActiveRun(resumed);
        setNodeStates((states) => ({
          ...states,
          [nodeId]: { ...states[nodeId], status: 'running' },
        }));
        subscribeRun(resumed);
        pushLog(
          'info',
          action === 'approve'
            ? feedback?.trim()
              ? `已附带批注放行 ${nodeId}，继续执行下游`
              : `已确认放行 ${nodeId}，继续执行下游`
            : action === 'reject_and_discard'
              ? `已提交停止运行请求，节点 ${nodeId}`
              : rejectToNodeId
                ? `已将意见定点打回 ${rejectToNodeId} 重新执行`
                : '已将意见打回上游节点修订'
        );
      } catch (e) {
        if (runEpoch.current === epoch) pushLog('err', `恢复执行失败：${(e as Error).message}`);
      } finally {
        pendingRunRequests.current.delete(workflowId);
        if (runEpoch.current === epoch) pendingAction.current = false;
      }
    },
    [activeRun, activeId, detachRun, subscribeRun, pushLog]
  );

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        e.defaultPrevented ||
        isComposingKey(e) ||
        document.querySelector('dialog[open], [role="dialog"][aria-modal="true"]')
      )
        return;
      if (e.key === 'Escape') {
        if (insert || context || menu) {
          setInsert(null);
          setContext(null);
          setMenu(false);
          return;
        }
        if (zen) {
          setZen(false);
          return;
        }
        if (panel) {
          setPanel(false);
          return;
        }
        if (tray) {
          toggleTray();
          return;
        }
        setShowProviders(false);
        setShowRouting(false);
        setShowAgentLaunch(false);
        setShowWfManager(false);
        setShowHistory(false);
        setShowPromptLibrary(false);
        setShowGenerator(false);
        setShowAnalytics(false);
        setViewerNodeId(null);
        return;
      }

      const mod = e.metaKey || e.ctrlKey;
      const targetTag = (e.target as HTMLElement | null)?.tagName?.toLowerCase();
      const isTyping =
        (e.target as HTMLElement | null)?.isContentEditable ||
        targetTag === 'input' ||
        targetTag === 'textarea' ||
        targetTag === 'select';

      if (mod && e.key.toLowerCase() === 's') {
        e.preventDefault();
        handleSaveWorkflow();
        return;
      }
      if (isTyping) return;
      if (mod && e.key === 'Enter') {
        e.preventDefault();
        if (activeRun?.status === 'waiting_human') focusReview();
        else if (activeRun?.status !== 'running') startExecution({ forceRerun: false });
        return;
      }
      if (mod && ['k', 'f'].includes(e.key.toLowerCase())) {
        e.preventDefault();
        setInsert(null);
        setMenu(false);
        setFinder(e.key.toLowerCase() === 'f' ? 'nodes' : 'all');
        return;
      }
      if (mod && e.key.toLowerCase() === 'd' && selectedNodeId) {
        e.preventDefault();
        cloneNode(selectedNodeId);
        return;
      }
      if (
        e.key === 'Tab' &&
        !mod &&
        !e.shiftKey &&
        activeWorkflow &&
        (e.target === document.body ||
          e.target === canvas.current ||
          (e.target as HTMLElement)?.classList?.contains('react-flow__pane'))
      ) {
        e.preventDefault();
        setInsert({});
        return;
      }
      if (!mod && e.key === '?') {
        setHelp(true);
        return;
      }
      if (mod && e.key.toLowerCase() === 'z' && !e.shiftKey) {
        e.preventDefault();
        handleUndo();
      } else if (mod && (e.key.toLowerCase() === 'y' || (e.key.toLowerCase() === 'z' && e.shiftKey))) {
        e.preventDefault();
        handleRedo();
      } else if ((e.key === 'Delete' || e.key === 'Backspace') && activeWorkflow) {
        // React Flow includes incident edges in a box selection. Prefer the nodes.
        const selection = new Set(selectedNodeIds);
        if (selectedNodeId) selection.add(selectedNodeId);
        const delIds = new Set(activeWorkflow.nodes.filter((n) => selection.has(n.id)).map((n) => n.id));
        if (!delIds.size && !activeWorkflow.edges.some((edge) => edge.id === edgeSelection)) return;
        e.preventDefault();
        commitWorkflow({
          ...activeWorkflow,
          nodes: activeWorkflow.nodes.filter((n) => !delIds.has(n.id)),
          edges: activeWorkflow.edges.filter((ed) =>
            delIds.size ? !delIds.has(ed.source) && !delIds.has(ed.target) : ed.id !== edgeSelection
          ),
        });
        selectEdge(null);
        setPanel(false);
        setContext(null);
        setInsert(null);
        setSelectedNodeId(null);
        setSelectedNodeIds([]);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    handleSaveWorkflow,
    startExecution,
    activeRun,
    nodeStates,
    panel,
    menu,
    tray,
    toggleTray,
    insert,
    context,
    zen,
    edgeSelection,
    handleUndo,
    handleRedo,
    activeWorkflow,
    selectedNodeId,
    selectedNodeIds,
    commitWorkflow,
  ]);

  const handleSelectionChange = useCallback(({ nodes: sel }: { nodes: Node[] }) => {
    const ids = sel.map((n) => n.id).sort();
    setSelectedNodeIds((prev) => {
      if (prev.length === ids.length && prev.every((x, i) => x === ids[i])) {
        return prev;
      }
      return ids;
    });
    setSelectedNodeId((prev) => (prev && ids.includes(prev) ? prev : (ids[0] ?? null)));
    if (ids.length) selectEdge(null);
  }, []);

  const tightRows = useMemo(() => {
    const ids = new Set<string>();
    const all = activeWorkflow?.nodes ?? [];
    const ordered = [...all].sort((a, b) => a.position.x - b.position.x);
    for (let i = 0; i < ordered.length; i++) {
      const a = ordered[i];
      for (let j = i + 1; j < ordered.length && ordered[j].position.x - a.position.x < CARD_WIDTH; j++) {
        const b = ordered[j];
        if (Math.abs(a.position.y - b.position.y) < 196) {
          ids.add(a.id);
          ids.add(b.id);
        }
      }
    }
    return ids;
  }, [activeWorkflow?.nodes]);
  const rfNodes: Node[] = useMemo(() => {
    if (!activeWorkflow) return [];
    return activeWorkflow.nodes.map((wfNode) => ({
      id: wfNode.id,
      type: 'harnessNode',
      position: wfNode.position,
      selected: wfNode.id === selectedNodeId || selectedNodeIds.includes(wfNode.id),
      initialWidth: 260,
      initialHeight: tightRows.has(wfNode.id) ? 124 : CARD_HEIGHT,
      measured: nodeMeasured[wfNode.id],
      data: {
        wfNode,
        runLocked,
        tightRow: tightRows.has(wfNode.id),
        runState: nodeStates[wfNode.id],
        onRunSingle: (id: string) => startExecution({ onlyNodeId: id }),
        onRunFromHere: (id: string) => startExecution({ startNodeId: id }),
        onOpenViewer: (id: string) => setViewerNodeId(id),
      } satisfies HarnessFlowNodeData,
    }));
  }, [
    activeWorkflow,
    selectedNodeId,
    selectedNodeIds,
    nodeStates,
    nodeMeasured,
    startExecution,
    runLocked,
    tightRows,
  ]);

  const rfEdges: Edge[] = useMemo(() => {
    if (!activeWorkflow) return [];
    return activeWorkflow.edges.map((e) => {
      const { live, stroke } = linkState(e, nodeStates);
      const customBoundary = activeWorkflow.nodes.some(
        (n) =>
          n.kind === 'subflow' && n.config.subflow_boundary_edges?.some((original) => original.id === e.id)
      );
      return {
        id: e.id,
        source: e.source,
        target: e.target,
        type: 'baton',
        selected: edgeSelection === e.id,
        sourceHandle: e.source_handle ?? undefined,
        targetHandle: e.target_handle ?? undefined,
        label: e.label ?? (e.is_feedback ? '审稿打回' : undefined),
        animated: live,
        style: { stroke },
        data: {
          feedback: e.is_feedback,
          live,
          zoom,
          onInsert:
            !e.is_feedback && !customBoundary && !runLocked
              ? (edgeId: string) => {
                  setInsert({ edgeId });
                  setPanel(false);
                  setZen(false);
                }
              : undefined,
        },
      };
    });
  }, [activeWorkflow, nodeStates, zoom, runLocked, edgeSelection]);

  const onNodesChange = useCallback(
    (changes: NodeChange[]) => {
      if (!activeWorkflow) return;

      const selection = changes.filter((c) => c.type === 'select');
      if (selection.length) {
        const ids = new Set(rfNodes.filter((n) => n.selected).map((n) => n.id));
        for (const change of selection) {
          if (change.selected) ids.add(change.id);
          else ids.delete(change.id);
        }
        setSelectedNodeIds(Array.from(ids).sort());
        setSelectedNodeId((prev) => (prev && ids.has(prev) ? prev : (ids.values().next().value ?? null)));
      }

      const dimChanges = changes.filter((c) => c.type === 'dimensions');
      if (dimChanges.length > 0) {
        setNodeMeasured((prev) => {
          let changed = false;
          const next = { ...prev };
          for (const c of dimChanges) {
            if (c.type === 'dimensions' && c.dimensions) {
              const cur = prev[c.id];
              if (cur?.width !== c.dimensions.width || cur?.height !== c.dimensions.height) {
                next[c.id] = {
                  width: c.dimensions.width,
                  height: c.dimensions.height,
                };
                changed = true;
              }
            }
          }
          return changed ? next : prev;
        });
      }

      const mutations = changes.filter((c) => c.type === 'position' || c.type === 'remove');
      if (mutations.length) {
        const updated = applyNodeChanges(mutations, rfNodes);
        const positions = new Map(updated.map((n) => [n.id, n.position]));
        const dragging = mutations.some((c) => c.type === 'position' && c.dragging);
        dispatch({
          type: 'edit',
          id: activeWorkflow.id,
          drag: mutations.some((c) => c.type === 'remove') ? undefined : dragging,
          change: (wf) => {
            let changed = false;
            const nodes = wf.nodes
              .filter((n) => positions.has(n.id))
              .map((n) => {
                const position = positions.get(n.id)!;
                if (position.x === n.position.x && position.y === n.position.y) return n;
                changed = true;
                return { ...n, position };
              });
            if (nodes.length === wf.nodes.length && !changed) return wf;
            return {
              ...wf,
              nodes,
              edges: wf.edges.filter((e) => positions.has(e.source) && positions.has(e.target)),
            };
          },
        });
      }
    },
    [activeWorkflow, rfNodes]
  );

  const onEdgesChange = useCallback(
    (changes: EdgeChange[]) => {
      for (const change of changes)
        if (change.type === 'select') {
          selectEdge((prev) => (change.selected ? change.id : prev === change.id ? null : prev));
        }
      if (!activeWorkflow || !changes.some((c) => c.type === 'remove')) return;
      const nextRf = applyEdgeChanges(changes, rfEdges);
      const keepIds = new Set(nextRf.map((e) => e.id));
      dispatch({
        type: 'edit',
        id: activeWorkflow.id,
        change: (wf) => {
          const edges = wf.edges.filter((e) => keepIds.has(e.id));
          return edges.length === wf.edges.length ? wf : { ...wf, edges };
        },
      });
    },
    [activeWorkflow, rfEdges]
  );

  const onConnect = useCallback(
    (conn: Connection) => {
      if (!activeWorkflow || !conn.source || !conn.target) return;
      const nextEdges = addEdge(conn, rfEdges);
      if (nextEdges.length > rfEdges.length) {
        commitWorkflow({
          ...activeWorkflow,
          edges: [
            ...activeWorkflow.edges,
            {
              id: `e-${uniqueSuffix()}`,
              source: conn.source,
              target: conn.target,
              source_handle: conn.sourceHandle ?? null,
              target_handle: conn.targetHandle ?? null,
              label: feedbackEdgeMode ? '审稿打回' : null,
              is_feedback: feedbackEdgeMode,
            },
          ],
        });
      }
    },
    [activeWorkflow, rfEdges, feedbackEdgeMode, commitWorkflow]
  );

  const addNodeToCanvas = (kind: NodeKind, label: string, at: InsertAt = {}) => {
    if (!activeWorkflow) return;
    const id = `${kind}_${uniqueSuffix()}`;
    const newNode: WorkflowNode = {
      id,
      label,
      kind,
      domain_tag: kind === 'llm_expert' ? 'frontend' : kind,
      position: freePosition(activeWorkflow.nodes, at.point ?? viewCenter()),
      config: {
        input_text: '',
        provider_id: kind === 'llm_expert' || kind === 'critic_gate' ? 'mock-demo' : null,
        model:
          kind === 'llm_expert'
            ? 'claude-opus-5.6-demo'
            : kind === 'critic_gate'
              ? 'claude-opus-5.5-critic-demo'
              : null,
        temperature: 0.3,
        system_prompt: '',
        user_template: '{{ input }}',
        guardrails: [],
        context_dialect: 'markdown',
        few_shot_examples: [],
        prompt_versions: [],
        routes:
          kind === 'router'
            ? [
                {
                  label: '前端 · Claude',
                  keyword_pattern: '前端|react|ui|frontend',
                  target_handle: 'frontend',
                },
                { label: '后端 · GPT', keyword_pattern: '后端|api|backend|sql', target_handle: 'backend' },
              ]
            : [],
        sandbox_mode: 'python_exec',
        code_template: '',
        arena_candidates:
          kind === 'model_arena'
            ? [
                {
                  label: 'A · Claude Opus 5.6',
                  provider_id: 'mock-demo',
                  model: 'claude-opus-5.6-demo',
                  temperature: 0.3,
                },
                {
                  label: 'B · GPT-6.3 Astra',
                  provider_id: 'mock-demo',
                  model: 'gpt-6.3-astra-demo',
                  temperature: 0.3,
                },
                {
                  label: 'C · Gemini Neon',
                  provider_id: 'mock-demo',
                  model: 'gemini-neon-demo',
                  temperature: 0.35,
                },
              ]
            : [],
        arena_mode: 'manual_select',
        tool_mode: 'http_fetch',
        timeout_secs: 20,
        max_iterations: 3,
        pass_score_threshold: 8.5,
        review_criteria: '',
        hitl_instructions: '核对上游产物后确认放行，或填写修订意见打回上游。',
        enable_cache: true,
      },
    };
    const edge = activeWorkflow.edges.find((e) => e.id === at.edgeId);
    const next = edge
      ? insertBetween(activeWorkflow, edge, newNode, 'e-' + uniqueSuffix())
      : { ...activeWorkflow, nodes: [...activeWorkflow.nodes, newNode] };
    commitWorkflow(next);
    setInsert(null);
    if (edge) {
      markDownstreamStale(edge.target, next);
      const child = next.nodes.find((n) => n.id === edge.target);
      if (
        child &&
        [child.config.system_prompt, child.config.user_template].some((t) => t?.includes(edge.source + '.'))
      ) {
        pushLog(
          'warn',
          `“${child.label}”仍引用原节点。若要使用新增节点的输出，请在下游模板中插入 {{ ${id}.output }}。`,
          child.id
        );
      }
    }
    locate(id, 'config', next.nodes.find((n) => n.id === id)?.position);
  };

  const selectedNode = activeWorkflow?.nodes.find((n) => n.id === selectedNodeId) ?? null;
  // A historical approval can outlive its node. Show the frozen output without
  // restoring the old graph over the user's current draft.
  const snapshotNode =
    panelRequest?.snapshotId && panelRequest.snapshotId === activeRun?.id
      ? activeRun.workflow_snapshot?.nodes.find((n) => n.id === panelRequest.nodeId)
      : undefined;
  const panelNode = selectedNode ?? snapshotNode ?? null;
  const viewerNode =
    activeRun?.workflow_snapshot?.nodes.find((n) => n.id === viewerNodeId) ??
    activeWorkflow?.nodes.find((n) => n.id === viewerNodeId);
  useEffect(() => {
    if (selectedNodeId && !selectedNode) {
      setSelectedNodeId(null);
      setSelectedNodeIds([]);
      if (!snapshotNode) setPanel(false);
    }
  }, [selectedNodeId, selectedNode, snapshotNode]);

  const createWorkflow = async () => {
    const now = new Date().toISOString();
    const fresh: WorkflowGraph = {
      id: '',
      name: `新工作流 ${workflows.length + 1}`,
      description: '自定义多模型画布工作流',
      max_budget_usd: 2.0,
      created_at: now,
      updated_at: now,
      nodes: [
        {
          id: 'input_1',
          label: '任务输入',
          kind: 'input',
          domain_tag: 'input',
          position: { x: 60, y: 200 },
          config: {
            input_text: '在此输入你的需求或课题描述',
            system_prompt: '',
            user_template: '',
            guardrails: [],
            context_dialect: 'markdown',
            few_shot_examples: [],
            prompt_versions: [],
            routes: [],
            sandbox_mode: 'python_exec',
            code_template: '',
            review_criteria: '',
            hitl_instructions: '',
            enable_cache: true,
          },
        },
        {
          id: 'expert_1',
          label: '领域专家节点',
          kind: 'llm_expert',
          domain_tag: 'frontend',
          position: { x: 400, y: 200 },
          config: {
            input_text: '',
            provider_id: 'mock-demo',
            model: 'claude-opus-5.6-demo',
            temperature: 0.3,
            system_prompt: 'You are a domain specialist.',
            user_template: '{{ input }}',
            guardrails: [],
            context_dialect: 'claude_xml',
            few_shot_examples: [],
            prompt_versions: [],
            routes: [],
            sandbox_mode: 'python_exec',
            code_template: '',
            review_criteria: '',
            hitl_instructions: '',
            enable_cache: true,
          },
        },
      ],
      edges: [
        {
          id: 'e-init-1',
          source: 'input_1',
          target: 'expert_1',
          is_feedback: false,
        },
      ],
    };
    const created = await api.createWorkflow(fresh);
    openWorkflow(created);
    pushLog('ok', `已新建工作流“${created.name}”`);
  };
  const waiting = Object.values(nodeStates).find((n) => n.status === 'waiting_human');
  const failed = Object.values(nodeStates).find((n) => n.status === 'failed');
  const running = Object.values(nodeStates).find((n) => n.status === 'running');
  const lastOutput = activeWorkflow?.nodes
    .filter((n) => nodeStates[n.id]?.output)
    .sort(
      (a, b) =>
        Number(activeWorkflow.edges.some((e) => !e.is_feedback && e.source === a.id)) -
          Number(activeWorkflow.edges.some((e) => !e.is_feedback && e.source === b.id)) ||
        (nodeStates[b.id].output?.created_at ?? '').localeCompare(nodeStates[a.id].output?.created_at ?? '')
    )[0];
  const opened = panel && !zen && !!panelNode;
  const status = activeRun?.status;
  const hasDrafts = workflows.some((w) => savedGraphs.current.get(w.id) !== w);
  useEffect(() => {
    if (!hasDrafts) return;
    function leave(e: BeforeUnloadEvent) {
      e.preventDefault();
      e.returnValue = true;
    }
    window.addEventListener('beforeunload', leave);
    return () => window.removeEventListener('beforeunload', leave);
  }, [hasDrafts]);

  function viewCenter(): Point {
    const box = canvas.current?.getBoundingClientRect?.();
    return box && flow.current
      ? flow.current.screenToFlowPosition({ x: box.left + box.width / 2, y: box.top + box.height / 2 })
      : { x: 320, y: 240 };
  }
  function frameNode(position: Point, detail = false) {
    const graph = flow.current;
    if (!graph) return;
    window.requestAnimationFrame(() => {
      if (flow.current !== graph || !canvas.current) return;
      const center = { x: position.x + CARD_WIDTH / 2, y: position.y + CARD_HEIGHT / 2 };
      const p = graph.flowToScreenPosition(center);
      const b = canvas.current.getBoundingClientRect();
      const z = graph.getZoom();
      if (
        !detail &&
        p.x > b.left + 145 * z &&
        p.x < b.right - 145 * z &&
        p.y > b.top + 92 * z + 44 &&
        p.y < b.bottom - 92 * z - 48
      )
        return;
      void graph.setCenter(center.x, center.y, {
        zoom: detail ? Math.max(0.94, z) : z,
        duration: motionTime(),
      });
    });
  }
  function locate(id: string, tab: 'config' | 'output' = 'config', position?: Point) {
    const n = activeWorkflow?.nodes.find((n) => n.id === id);
    if (
      !n &&
      !position &&
      tab === 'output' &&
      activeRun?.workflow_snapshot?.nodes.some((node) => node.id === id)
    ) {
      setSelectedNodeIds([]);
      setSelectedNodeId(null);
      selectEdge(null);
      setPanel(true);
      setZen(false);
      setInsert(null);
      setContext(null);
      requestPanel((prev) => ({ nodeId: id, tab, nonce: (prev?.nonce ?? 0) + 1, snapshotId: activeRun.id }));
      return;
    }
    if (!n && !position) {
      pushLog('warn', '此节点不在当前画布中，请在运行历史中查看原始交付包。');
      return;
    }
    setSelectedNodeIds([id]);
    setSelectedNodeId(id);
    setPanel(true);
    setZen(false);
    setInsert(null);
    setContext(null);
    selectEdge(null);
    requestPanel((prev) => ({ nodeId: id, tab, nonce: (prev?.nonce ?? 0) + 1 }));
    frameNode(position ?? n!.position, true);
  }
  function focusReview() {
    if (waiting) locate(waiting.node_id, 'output');
    else if (status === 'waiting_human') pushLog('info', '正在同步待审阅的节点。');
  }
  useEffect(() => {
    // Loading the same history entry again supplies a fresh snapshot. Reopen
    // its review panel even when the node and iteration have not changed.
    if (waiting && status === 'waiting_human' && deferReviewFor.current !== activeRun?.id) focusReview();
  }, [waiting, status, activeRun?.id]);
  useEffect(() => {
    if (follow && running && status === 'running') {
      const n = activeWorkflow?.nodes.find((n) => n.id === running.node_id);
      if (n) frameNode(n.position, true);
    }
  }, [follow, running?.node_id, status]);
  useEffect(() => {
    if (!insert && !menu && !context) return;
    function outside(e: PointerEvent) {
      const el = e.target as HTMLElement;
      if (!moreRef.current?.contains(el)) setMenu(false);
      if (!libraryRef.current?.contains(el) && !el.closest?.('[data-library]')) setInsert(null);
      if (!el.closest?.('.canvas-context')) setContext(null);
    }
    document.addEventListener('pointerdown', outside);
    return () => document.removeEventListener('pointerdown', outside);
  }, [insert, menu, context]);
  useLayoutEffect(() => {
    if (!menu) return;
    const items = visibleMenuItems(moreRef.current);
    (moreFromEnd.current ? items.at(-1) : items[0])?.focus();
  }, [menu]);
  function closeMore() {
    moreButton.current?.focus({ preventScroll: true });
    setMenu(false);
  }
  function navigateMore(event: React.KeyboardEvent<HTMLDivElement>) {
    if (event.defaultPrevented || isComposingKey(event.nativeEvent)) return;
    if (!menu) {
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
      event.preventDefault();
      moreFromEnd.current = event.key === 'ArrowUp';
      setMenu(true);
      return;
    }
    if (event.key === 'Escape') {
      event.preventDefault();
      closeMore();
      return;
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const items = visibleMenuItems(moreRef.current);
    if (!items.length) return;
    const index = items.findIndex((item) => item === document.activeElement);
    if (event.key === 'Home' || (event.key === 'ArrowDown' && index < 0)) items[0].focus();
    else if (event.key === 'End' || index < 0) items.at(-1)?.focus();
    else items[(index + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length].focus();
  }
  const fit = () => void flow.current?.fitView({ padding: 0.12, maxZoom: 1.08, duration: motionTime() });
  function tidy() {
    if (!activeWorkflow) return;
    commitWorkflow(autoLayoutWorkflow(activeWorkflow));
    setLayoutTick((n) => n + 1);
    pushLog('info', '已按执行顺序整理节点');
  }
  function deleteOne(id: string) {
    if (!activeWorkflow) return;
    commitWorkflow({
      ...activeWorkflow,
      nodes: activeWorkflow.nodes.filter((n) => n.id !== id),
      edges: activeWorkflow.edges.filter((e) => e.source !== id && e.target !== id),
    });
    setSelectedNodeIds([]);
    setSelectedNodeId(null);
    selectEdge(null);
    setContext(null);
    setPanel(false);
  }
  function cloneNode(id: string) {
    const original = activeWorkflow?.nodes.find((n) => n.id === id);
    if (!activeWorkflow || !original) return;
    if (original.kind === 'subflow' && original.config.subflow_inline_graph) {
      pushLog('warn', '内联子流包含独立的连线映射，复制它可能产生重复节点。请先展开。');
      return;
    }
    const copy = structuredClone(original);
    copy.id = copy.kind + '_' + uniqueSuffix();
    copy.label += ' 副本';
    copy.position = freePosition(activeWorkflow.nodes, {
      x: original.position.x + 140,
      y: original.position.y + 300,
    });
    commitWorkflow({ ...activeWorkflow, nodes: [...activeWorkflow.nodes, copy] });
    locate(copy.id, 'config', copy.position);
  }
  function newProject() {
    setProjects(false);
    void createWorkflow().catch((e) => {
      pushLog('err', String(e));
      setTray(true);
    });
  }
  async function stop() {
    if (!activeRun) return;
    try {
      const { cancelled } = await api.cancelRun(activeRun.id);
      pushLog(cancelled ? 'warn' : 'info', cancelled ? '已请求停止运行' : '任务状态已更新，请查看运行记录');
    } catch (e) {
      pushLog('err', String(e));
    }
  }
  const action: Command =
    activeId && lookupStatus === 'checking'
      ? { title: '正在检查运行状态', icon: RefreshCw, run: () => {} }
      : activeId && lookupStatus === 'error'
        ? { title: '重试检查运行状态', icon: RefreshCw, run: () => void restoreActiveRun(activeId) }
        : status === 'running'
      ? { title: '停止运行', icon: Square, run: stop }
      : status === 'waiting_human'
        ? { title: '审阅并继续', icon: UserCheck, run: focusReview }
        : status === 'failed' &&
            failed &&
            activeWorkflow?.nodes.some((n) => n.id === failed.node_id) &&
            !dirty
          ? {
              title: '从失败处重试',
              icon: RefreshCw,
              run: () => startExecution({ startNodeId: failed.node_id, forceRerun: true }),
            }
          : status === 'completed' && lastOutput && !dirty
            ? { title: '查看结果', icon: FileText, run: () => setViewerNodeId(lastOutput.id) }
            : { title: '运行工作流', icon: Play, run: () => startExecution() };
  const tools: Command[] = [
    {
      title: '节点库',
      icon: Plus,
      run: () => {
        setInsert(insert ? null : {});
        setZen(false);
      },
      hint: 'Tab',
      disabled: !activeWorkflow,
    },
    { title: '提示词库', icon: BookOpen, run: () => setShowPromptLibrary(true) },
    { title: '路由策略', icon: ArrowRightLeft, run: () => setShowRouting(true), disabled: !activeWorkflow },
    { title: 'Agent 复现', icon: Send, run: () => setShowAgentLaunch(true), disabled: !activeWorkflow },
    { title: '运行历史记录', icon: History, run: () => setShowHistory(true), disabled: !activeWorkflow },
    { title: '费用分析看板', icon: BarChart3, run: () => setShowAnalytics(true), disabled: !activeWorkflow },
    { title: '接入源', icon: KeyRound, run: () => setShowProviders(true) },
    { title: '快捷键', icon: CircleHelp, run: () => setHelp(true), hint: '?' },
  ];
  const more: Command[] = [
    { title: '新建工作流', icon: FilePlus2, run: newProject },
    { title: '工作流管理', icon: FolderCog, run: () => setShowWfManager(true), disabled: !activeWorkflow },
    { title: '生成工作流', icon: GitBranchPlus, run: () => setShowGenerator(true) },
    {
      title: '保存',
      icon: Save,
      run: () => handleSaveWorkflow(),
      disabled: !activeWorkflow || saving,
      hint: '⌘ S',
    },
    {
      title: '运行工作流',
      icon: Play,
      run: () => startExecution(),
      disabled: !activeWorkflow?.nodes.length || runLocked,
      hint: '⌘ ↵',
    },
    {
      title: '强制重新运行',
      icon: RefreshCw,
      run: () => startExecution({ forceRerun: true }),
      disabled: !activeWorkflow?.nodes.length || runLocked,
    },
    { title: '清理节点缓存', icon: Eraser, run: () => setClearPrompt(true) },
    { title: '搜索与命令', icon: Search, run: () => setFinder('all'), hint: '⌘ K' },
    ...tools,
  ];
  const locations: Command[] =
    activeWorkflow?.nodes.map((n) => ({
      title: n.label,
      icon: PALETTE.find((p) => p.kind === n.kind)?.Icon ?? Focus,
      run: () => locate(n.id),
      hint: '定位节点',
      keywords: [n.id, n.kind, n.config.model, n.domain_tag].join(' '),
    })) ?? [];
  const commands: Command[] = [
    ...locations,
    ...more.slice(0, 7),
    ...tools,
    { title: '整理排版', icon: LayoutGrid, run: tidy },
    { title: '适应画布', icon: Scan, run: fit },
    { title: '专注模式', icon: Maximize2, run: () => setZen(!zen) },
    ...workflows.map((w) => ({
      title: w.name,
      run: () => {
        if (activeId !== w.id) openWorkflow(w);
      },
      icon: Workflow,
      hint: '切换工作流',
    })),
  ];
  const name = activeWorkflow?.name ?? (loading ? '加载中' : '选择工作流');
  const railLabel = ['节点', '提示词', '路由', '复现', '历史', '费用', '接入源', '帮助'];
  const primaryDisabled =
    !activeWorkflow || lookupStatus === 'checking' || (!runLocked && !activeWorkflow.nodes.length);
  const allMock =
    activeWorkflow?.nodes.some(
      (n) => n.kind === 'llm_expert' || n.kind === 'critic_gate' || n.kind === 'model_arena'
    ) &&
    activeWorkflow.nodes.every((n) => {
      const mock = (id?: string | null) =>
        !id || id === 'mock-demo' || providers.find((p) => p.id === id)?.kind === 'mock';
      if (n.kind === 'llm_expert' || n.kind === 'critic_gate')
        return mock(n.config.provider_id) && mock(n.config.fallback_provider_id);
      if (n.kind === 'model_arena')
        return (
          mock(n.config.arena_judge_provider_id) &&
          (n.config.arena_candidates ?? []).every((c) => mock(c.provider_id))
        );
      return n.kind !== 'subflow';
    });
  return (
    <div className={'app-shell' + (zen ? ' zen' : '')}>
      {!zen && (
        <header className="studio-header">
          <button
            className="studio-brand"
            title="我的工作流"
            aria-label="我的工作流"
            onClick={() => setProjects(true)}
          >
            <BatonMark />
            <span>Baton</span>
          </button>
          <span className="header-divider" aria-hidden="true" />
          <div className="graph-pick" title={name}>
            <span>{name.replace(/\s+[（(][^()（）]*[+＋][^()（）]*[)）]$/, '')}</span>
            <ChevronDown />
            <select
              value={activeId ?? ''}
              aria-label="选择工作流"
              onChange={(e) => {
                const w = workflows.find((g) => g.id === e.target.value);
                if (w && w.id !== activeId) openWorkflow(w);
              }}
            >
              {workflows.map((w) => (
                <option key={w.id} value={w.id}>
                  {w.name}
                </option>
              ))}
            </select>
          </div>
          <button
            className="tool manage"
            disabled={!activeWorkflow}
            onClick={() => setShowWfManager(true)}
            title="管理工作流、导入与导出"
            aria-label="工作流管理"
          >
            <FolderCog />
          </button>
          <span className={'save-indicator' + (dirty ? ' unsaved' : '')} role="status">
            {activeWorkflow &&
              (saving ? (
                '保存中'
              ) : dirty ? (
                '未保存'
              ) : (
                <>
                  <Check />
                  已保存
                </>
              ))}
          </span>
          <div className="header-actions">
            <button
              className="tool search-action"
              onClick={() => setFinder('all')}
              title="搜索操作与节点"
              aria-label="搜索与命令"
            >
              <Search />
              <span>搜索与命令</span>
              <kbd>⌘ K</kbd>
            </button>
            <button
              className="tool generate"
              aria-label="生成工作流"
              title="生成工作流"
              onClick={() => setShowGenerator(true)}
            >
              <GitBranchPlus />
              <span>生成工作流</span>
            </button>
            <button
              className="tool save"
              disabled={saving || !activeWorkflow}
              onClick={() => handleSaveWorkflow()}
              title="保存 ⌘ S"
              aria-label="保存"
            >
              <Save />
              <span>保存</span>
            </button>
            <button
              className={'tool launch ' + (status ?? 'idle')}
              disabled={primaryDisabled}
              onClick={action.run}
              aria-label={action.title}
            >
              <action.icon />
              <span>{action.title}</span>
            </button>
            <div
              ref={moreRef}
              className="more-wrap"
              onKeyDown={navigateMore}
              onBlur={(event) => {
                if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setMenu(false);
              }}
            >
              <button
                ref={moreButton}
                id={`${moreId}-trigger`}
                className="tool more"
                title="更多操作"
                aria-label="更多操作"
                aria-haspopup="menu"
                aria-expanded={menu}
                aria-controls={menu ? moreId : undefined}
                onClick={() => {
                  moreFromEnd.current = false;
                  setMenu((open) => !open);
                }}
              >
                <MoreHorizontal />
              </button>
              {menu && (
                <div id={moreId} className="action-menu" role="menu" aria-labelledby={`${moreId}-trigger`}>
                  {more.map((cmd, i) => (
                    <button
                      className={i >= 8 ? 'compact-option' : ''}
                      key={cmd.title}
                      role="menuitem"
                      tabIndex={-1}
                      aria-disabled={cmd.disabled || undefined}
                      onClick={() => {
                        if (cmd.disabled) return;
                        closeMore();
                        cmd.run();
                      }}
                    >
                      <cmd.icon />
                      {cmd.title}
                      {cmd.hint && <kbd>{cmd.hint}</kbd>}
                    </button>
                  ))}
                </div>
              )}
            </div>
          </div>
        </header>
      )}
      <div className="studio-workspace">
        {!zen && (
          <nav className="tool-rail" aria-label="工作台工具">
            {tools.map((cmd, i) => (
              <React.Fragment key={cmd.title}>
                {i === 1 || i === 4 ? (
                  <span className="rail-line" />
                ) : i === 6 ? (
                  <div className="rail-space" />
                ) : null}
                <button
                  aria-label={cmd.title}
                  title={cmd.title + (cmd.hint ? ' · ' + cmd.hint : '')}
                  disabled={cmd.disabled}
                  data-library={i === 0 ? '' : undefined}
                  aria-expanded={i === 0 ? !!insert : undefined}
                  onClick={cmd.run}
                >
                  <cmd.icon />
                  <span>{railLabel[i]}</span>
                </button>
              </React.Fragment>
            ))}
          </nav>
        )}
        {insert && (
          <div ref={libraryRef} className="library-anchor">
            <Library
              items={PALETTE}
              at={insert}
              onAdd={(item) => addNodeToCanvas(item.kind, item.title, insert)}
              onClose={() => setInsert(null)}
            />
          </div>
        )}
        <main
          ref={canvas}
          className="canvas-wrap"
          tabIndex={-1}
          aria-label="工作流画布"
          onDragOver={(e) => {
            if (e.dataTransfer.types.includes(DRAG_NODE)) {
              e.preventDefault();
              e.dataTransfer.dropEffect = 'copy';
            }
          }}
          onDrop={(e) => {
            const item = PALETTE.find((p) => p.kind === e.dataTransfer.getData(DRAG_NODE));
            if (item && flow.current) {
              e.preventDefault();
              addNodeToCanvas(item.kind, item.title, {
                point: flow.current.screenToFlowPosition({ x: e.clientX, y: e.clientY }),
              });
            }
          }}
        >
          <ReactFlow
            key={`${activeId ?? 'empty'}-${layoutTick}`}
            nodes={rfNodes}
            edges={rfEdges}
            nodeTypes={NODE_TYPES}
            edgeTypes={EDGE_TYPES}
            onNodesChange={onNodesChange}
            onEdgesChange={onEdgesChange}
            onConnect={onConnect}
            onInit={(r) => {
              flow.current = r;
              setZoom(r.getZoom());
            }}
            onMove={(_, p) => setZoom(Math.round(p.zoom * 100) / 100)}
            onMoveStart={(e) => {
              if (e) setFollow(false);
            }}
            onPaneClick={() => {
              setPanel(false);
              setSelectedNodeId(null);
              setSelectedNodeIds([]);
              selectEdge(null);
              canvas.current?.focus({ preventScroll: true });
            }}
            onDoubleClick={(e) => {
              if (
                !(e.target as HTMLElement).classList.contains('react-flow__pane') ||
                !flow.current ||
                !activeWorkflow
              )
                return;
              setZen(false);
              setInsert({ point: flow.current.screenToFlowPosition({ x: e.clientX, y: e.clientY }) });
            }}
            zoomOnDoubleClick={false}
            onNodeClick={(e, n) => {
              if (e.shiftKey) return;
              selectEdge(null);
              setSelectedNodeId(n.id);
              setSelectedNodeIds([n.id]);
              setPanel(true);
              setZen(false);
              if (n.id !== selectedNodeId)
                requestPanel({
                  nodeId: n.id,
                  tab:
                    nodeStates[n.id]?.status === 'waiting_human' || nodeStates[n.id]?.status === 'failed'
                      ? 'output'
                      : 'config',
                  nonce: Date.now(),
                });
              frameNode(n.position);
            }}
            onNodeContextMenu={(e, n) => {
              e.preventDefault();
              setContext({
                id: n.id,
                x: Math.min(e.clientX, window.innerWidth - 196),
                y: Math.min(e.clientY, window.innerHeight - 192),
              });
            }}
            onSelectionChange={handleSelectionChange}
            multiSelectionKeyCode="Shift"
            deleteKeyCode={null}
            minZoom={0.16}
            maxZoom={2}
            fitView
            fitViewOptions={{ padding: 0.12, maxZoom: 1.08, minZoom: 0.44 }}
            colorMode="system"
          >
            <Background color="var(--canvas-grid)" gap={24} size={1.1} />
            {map && (
              <MiniMap
                className="studio-map"
                nodeColor={(n) => {
                  const st = nodeStates[n.id]?.status;
                  return n.selected || st === 'running' || st === 'waiting_human'
                    ? 'var(--accent)'
                    : st === 'failed'
                      ? 'var(--sem-negative)'
                      : st === 'passed' || st === 'cached'
                        ? 'var(--sem-positive)'
                        : 'var(--canvas-edge)';
                }}
                nodeStrokeWidth={0}
                maskColor="var(--map-mask)"
                zoomable
                pannable
                ariaLabel="工作流缩略图"
                nodeBorderRadius={16}
              />
            )}
          </ReactFlow>
          {!activeWorkflow || !activeWorkflow.nodes.length ? (
            <div className="empty-board" role={loading ? 'status' : undefined}>
              <div className="empty-emblem" aria-hidden="true">
                {loading ? <RefreshCw /> : <Workflow />}
              </div>
              <h2>
                {loading
                  ? '正在加载工作流'
                  : loadError
                    ? '工作流加载失败'
                    : activeWorkflow
                      ? '添加第一个节点'
                      : '新建工作流'}
              </h2>
              {loadError ? (
                <>
                  <p>{loadError}</p>
                  <button className="btn" onClick={() => window.location.reload()}>
                    重新加载
                  </button>
                </>
              ) : (
                !loading && (
                  <div className="empty-actions">
                    <button className="btn" onClick={activeWorkflow ? () => setInsert({}) : newProject}>
                      <Plus />
                      {activeWorkflow ? '添加节点' : '新建工作流'}
                    </button>
                    <button className="btn btn-primary" onClick={() => setShowGenerator(true)}>
                      生成工作流
                    </button>
                  </div>
                )
              )}
            </div>
          ) : null}
          <div className="canvas-tools">
            <div className="tool-group">
              <button
                className="tool"
                aria-label="撤销"
                title="撤销 ⌘ Z"
                disabled={!past.length}
                onClick={handleUndo}
              >
                <Undo2 />
              </button>
              <button
                className="tool"
                aria-label="重做"
                title="重做 ⇧ ⌘ Z"
                disabled={!future.length}
                onClick={handleRedo}
              >
                <Redo2 />
              </button>
              <span className="rule" />
              <button
                className="tool"
                aria-label="整理排版"
                title="整理排版"
                disabled={!activeWorkflow}
                onClick={tidy}
              >
                <LayoutGrid />
                <span>整理排版</span>
              </button>
              <button
                className="tool"
                aria-pressed={feedbackEdgeMode}
                title="切换正向数据流与审稿打回连线"
                aria-label="切换连线模式"
                onClick={() => setFeedbackEdgeMode((v) => !v)}
              >
                {feedbackEdgeMode ? <CornerDownLeft /> : <GitBranch />}
                <span>{feedbackEdgeMode ? '审稿打回' : '正向连线'}</span>
              </button>
            </div>
            {selectedNodeIds.length >= 2 && (
              <button className="tool pack" onClick={packSelectedAsSubflow}>
                <Layers />
                打包为子流 ({selectedNodeIds.length})
              </button>
            )}
          </div>
          <div className="canvas-side">
            {status === 'running' && (
              <button
                className="tool"
                aria-label="跟随运行节点"
                title="跟随运行节点"
                onClick={() => setFollow(!follow)}
                aria-pressed={follow}
              >
                <Focus />
                跟随
              </button>
            )}
            <button
              className="tool"
              title="定位节点 ⌘ F"
              aria-label="定位节点"
              onClick={() => setFinder('nodes')}
            >
              <ListTree />
            </button>
            <button
              className="tool"
              title="节点面板"
              aria-label="节点面板"
              aria-pressed={opened}
              disabled={!activeWorkflow?.nodes.length}
              onClick={() => {
                if (opened) setPanel(false);
                else locate(selectedNode?.id ?? activeWorkflow!.nodes[0].id);
              }}
            >
              <PanelRight />
            </button>
          </div>
          <div className="canvas-zoom tool-group">
            <button
              className="tool"
              title="缩小"
              aria-label="缩小"
              onClick={() => flow.current?.zoomOut({ duration: motionTime() })}
            >
              <Minus />
            </button>
            <button
              className="tool zoom-label"
              title="恢复 100%"
              onClick={() => flow.current?.zoomTo(1, { duration: motionTime() })}
            >
              {Math.round(zoom * 100)}%
            </button>
            <button
              className="tool"
              title="放大"
              aria-label="放大"
              onClick={() => flow.current?.zoomIn({ duration: motionTime() })}
            >
              <Plus />
            </button>
            <span className="rule" />
            <button className="tool" title="适应画布" aria-label="适应画布" onClick={fit}>
              <Scan />
            </button>
            <button
              className="tool toggle-map"
              title="缩略图"
              aria-label="缩略图"
              aria-pressed={map}
              onClick={() => setMap(!map)}
            >
              <MapIcon />
            </button>
            <button
              className="tool"
              title={zen ? '退出专注模式' : '专注模式'}
              aria-label={zen ? '退出专注模式' : '专注模式'}
              onClick={() => {
                setZen(!zen);
                setPanel(false);
                setInsert(null);
              }}
            >
              {zen ? <Minimize2 /> : <Maximize2 />}
            </button>
          </div>
          {allMock && !zen && (
            <span className="demo-mode" title="当前工作流的模型节点均使用模拟接入源">
              模拟模型
            </span>
          )}
          {context && (
            <div className="action-menu canvas-context" style={{ left: context.x, top: context.y }}>
              <button onClick={() => locate(context.id)}>
                <PanelRight />
                编辑节点
              </button>
              <button
                onClick={() => {
                  setContext(null);
                  startExecution({ onlyNodeId: context.id });
                }}
                disabled={runLocked}
              >
                <Play />
                只运行此节点
              </button>
              <button onClick={() => cloneNode(context.id)}>
                <Copy />
                创建副本<kbd>⌘ D</kbd>
              </button>
              <button onClick={() => deleteOne(context.id)}>
                <Trash2 />
                删除节点
              </button>
            </div>
          )}
        </main>
        <div className="inspect-drawer" hidden={!opened} style={{ width: panelSize }}>
          <div
            className="resize-inspector"
            role="separator"
            aria-label="拖动调整面板宽度"
            tabIndex={0}
            aria-valuemin={320}
            aria-valuemax={520}
            aria-valuenow={panelSize}
            aria-orientation="vertical"
            onKeyDown={(e) => {
              if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
                e.preventDefault();
                setPanelSize((v) => Math.max(320, Math.min(520, v + (e.key === 'ArrowLeft' ? 16 : -16))));
              }
            }}
            onPointerDown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
            onPointerMove={(e) => {
              if (e.currentTarget.hasPointerCapture(e.pointerId)) {
                const right = e.currentTarget.parentElement?.getBoundingClientRect().right ?? window.innerWidth;
                setPanelSize(Math.max(320, Math.min(520, right - e.clientX)));
              }
            }}
          />

          <InspectorPanel
            node={panelNode}
            snapshotOnly={!selectedNode && !!snapshotNode}
            onClose={() => setPanel(false)}
            edges={activeWorkflow?.edges ?? []}
            focusRequest={panelRequest}
            runLocked={runLocked}
            allNodes={activeWorkflow?.nodes ?? []}
            allWorkflows={workflows.filter((wf) => wf.id !== activeId)}
            parentRunId={activeRun?.parent_run_id}
            reviewGraph={activeRun?.workflow_snapshot}
            key={activeId}
            providers={providers}
            presets={presets}
            runState={panelNode ? nodeStates[panelNode.id] : undefined}
            activeRunId={activeRun?.id ?? null}
            onUpdateNode={(updated) => {
              if (!activeWorkflow) return;
              const nextWf: WorkflowGraph = {
                ...activeWorkflow,
                nodes: activeWorkflow.nodes.map((n) => (n.id === updated.id ? updated : n)),
              };
              commitWorkflow(nextWf);
              markDownstreamStale(updated.id, nextWf);
            }}
            onDeleteNode={deleteOne}
            onRunSingle={(id, force) => startExecution({ onlyNodeId: id, forceRerun: force })}
            onRunFromHere={(id) => startExecution({ startNodeId: id })}
            onSaveAsPreset={async (preset) => {
              const saved = await api.upsertPromptPreset(preset);
              setPresets((prev) => [saved, ...prev.filter((p) => p.id !== saved.id)]);
              pushLog('ok', `已保存提示词模板“${saved.name}”`);
            }}
            onOpenPromptLibrary={() => setShowPromptLibrary(true)}
            onOpenArtifactViewer={(id) => setViewerNodeId(id)}
            onUnpackSubflow={unpackSubflow}
            onResumeHitl={handleResumeHitl}
          />
        </div>
      </div>
      {!zen && (
        <RunConsole
          key={activeId}
          workflow={activeWorkflow}
          run={activeRun}
          states={nodeStates}
          entries={timeline}
          open={tray}
          onToggle={toggleTray}
          onAnalytics={() => setShowAnalytics(true)}
          onLocate={(id) => locate(id, 'output')}
          onRead={(id) => setViewerNodeId(id)}
        />
      )}
      {finder && (
        <Finder
          commands={finder === 'nodes' ? locations : commands}
          nodeOnly={finder === 'nodes'}
          onClose={() => setFinder(null)}
        />
      )}
      {projects && (
        <ProjectList
          graphs={workflows}
          activeId={activeId}
          onClose={() => setProjects(false)}
          onSelect={(g) => {
            setProjects(false);
            if (g.id !== activeId) openWorkflow(g);
          }}
          onNew={newProject}
          onGenerate={() => {
            setProjects(false);
            setShowGenerator(true);
          }}
        />
      )}
      {clearPrompt && (
        <BatonModal variant="confirm" title="清理节点缓存" onClose={() => setClearPrompt(false)}>
          <div className="modal-body">
            所有工作流的缓存都会被移除。下次运行可能重新调用模型并产生费用，已有运行记录会保留。
          </div>
          <div className="modal-footer">
            <button className="btn" onClick={() => setClearPrompt(false)}>
              取消
            </button>
            <button
              className="btn btn-danger"
              onClick={async () => {
                setClearPrompt(false);
                try {
                  const res = await api.clearCache();
                  pushLog('info', `已清理 ${res.cleared} 条节点缓存`);
                } catch (e) {
                  pushLog('err', String(e));
                }
              }}
            >
              确认清理
            </button>
          </div>
        </BatonModal>
      )}
      {help && (
        <BatonModal variant="help" title="画布快捷键" onClose={() => setHelp(false)}>
          <div className="modal-body shortcuts">
            {[
              ['搜索与命令', '⌘ K'],
              ['定位节点', '⌘ F'],
              ['保存工作流', '⌘ S'],
              ['运行或前往审批', '⌘ ↵'],
              ['复制选中节点', '⌘ D'],
              ['撤销 / 重做', '⌘ Z  /  ⇧ ⌘ Z'],
              ['添加节点', '画布空白处双击或按 Tab'],
              ['选择多个节点', '⇧ 拖动或点选'],
              ['平移画布', '空格 + 拖动'],
              ['关闭面板或退出专注', 'Esc'],
            ].map(([title, key]) => (
              <div key={title}>
                {title}
                <kbd>{key}</kbd>
              </div>
            ))}
            <p>Windows 和 Linux 使用 Ctrl 对应 ⌘，Shift 对应 ⇧。</p>
          </div>
        </BatonModal>
      )}
      {showProviders && (
        <ProviderModal
          providers={providers}
          desktopApps={desktopApps}
          onClose={() => setShowProviders(false)}
          onSaveProvider={async (prov) => {
            const saved = await api.upsertProvider(prov);
            setProviders((prev) => {
              const exists = prev.some((p) => p.id === saved.id);
              return exists ? prev.map((p) => (p.id === saved.id ? saved : p)) : [...prev, saved];
            });
            pushLog('ok', `已保存接入源“${saved.name}”`);
          }}
          onDeleteProvider={async (id) => {
            await api.deleteProvider(id);
            setProviders((prev) => prev.filter((p) => p.id !== id));
            pushLog('info', `已删除接入源 ${id}`);
          }}
        />
      )}

      {showRouting && activeWorkflow && (
        <RoutingProfileModal
          profiles={profiles}
          providers={providers}
          workflowName={activeWorkflow.name}
          onClose={() => setShowRouting(false)}
          onSaveProfile={async (prof) => {
            const saved = await api.upsertRoutingProfile(prof);
            setProfiles((prev) => {
              const exists = prev.some((p) => p.id === saved.id);
              return exists ? prev.map((p) => (p.id === saved.id ? saved : p)) : [...prev, saved];
            });
            pushLog('info', `已保存路由策略“${saved.name}”`);
          }}
          onDeleteProfile={async (id) => {
            await api.deleteRoutingProfile(id);
            setProfiles((prev) => prev.filter((p) => p.id !== id));
          }}
          onApplyProfile={async (profileId, updateDialect) => {
            const saved = await persistWorkflow(activeWorkflow);
            const res = await api.applyRoutingProfile(activeWorkflow.id, profileId, updateDialect);
            savedGraphs.current.set(res.workflow.id, res.workflow);
            dispatch({ type: 'saved', original: saved, saved: res.workflow });
            pushLog('ok', `已按路由策略替换 ${res.replacements.length} 个节点的模型`);
            return res.replacements;
          }}
        />
      )}

      {showAgentLaunch && activeWorkflow && (
        <AgentLaunchModal
          agents={agents}
          desktopApps={desktopApps}
          profiles={profiles}
          workflowName={activeWorkflow.name}
          onClose={() => setShowAgentLaunch(false)}
          onLaunch={async (request) => {
            await persistWorkflow(activeWorkflow);
            const res = await api.launchAgent(activeWorkflow.id, request);
            const failed = agentActionFailed(res);
            const mode = res.launch_mode_used === 'desktop' ? '桌面端' : 'CLI';
            pushLog(
              failed ? 'err' : 'ok',
              failed
                ? `${request.agent}（${mode}）执行失败，复现包已保留。原因为 ${res.execution_status}`
                : `已生成 ${request.agent}（${mode}）复现包，替换了 ${res.replacements_applied.length} 个节点的模型`
            );
            return res;
          }}
        />
      )}

      {showWfManager && activeWorkflow && (
        <WorkflowManagerModal
          workflow={activeWorkflow}
          totalWorkflows={workflows.length}
          onClose={() => setShowWfManager(false)}
          onRename={async (name, description, budget) => {
            const updated: WorkflowGraph = {
              ...activeWorkflow,
              name,
              description,
              max_budget_usd: budget,
            };
            await persistWorkflow(activeWorkflow, updated);
            pushLog('ok', '工作流设置已保存');
          }}
          onCreateNew={createWorkflow}
          onDuplicate={async () => {
            const copy: WorkflowGraph = {
              ...structuredClone(activeWorkflow),
              id: '',
              name: `${activeWorkflow.name} (副本)`,
            };
            const created = await api.createWorkflow(copy);
            openWorkflow(created);
            pushLog('ok', `已复制工作流“${created.name}”`);
          }}
          onImportJson={async (imported) => {
            const prepared: WorkflowGraph = {
              ...imported,
              id: '',
              name: imported.name || '导入的工作流',
              created_at: new Date().toISOString(),
              updated_at: new Date().toISOString(),
            };
            const created = await api.createWorkflow(prepared);
            openWorkflow(created);
            pushLog('ok', `已导入工作流“${created.name}” (${created.nodes.length} 节点)`);
          }}
          onDeleteCurrent={async () => {
            const idToDelete = activeWorkflow.id;
            await saveQueue.current;
            await api.deleteWorkflow(idToDelete);
            const next = workflows.find((w) => w.id !== idToDelete);
            savedGraphs.current.delete(idToDelete);
            dispatch({ type: 'delete', id: idToDelete });
            resetCanvas(next?.nodes[0]?.id ?? null);
            pushLog('info', `已删除工作流 ${idToDelete}`);
          }}
        />
      )}

      {showHistory && activeWorkflow && (
        <RunHistoryModal
          workflowId={activeWorkflow.id}
          workflowName={activeWorkflow.name}
          activeRunId={activeRun?.id ?? null}
          onClose={() => setShowHistory(false)}
          onSelectRun={(run) => {
            if (run.workflow_id !== activeId) return;
            detachRun();
            setRunLookup({ workflowId: activeId, status: 'ready' });
            setActiveRun(run);
            setNodeStates(run.node_states);
            requestPanel(undefined);
            setViewerNodeId(null);
            if (run.status === 'running') subscribeRun(run);
            if (run.status === 'waiting_human') {
              const waiting = Object.values(run.node_states).find((st) => st.status === 'waiting_human');
              if (waiting) {
                setSelectedNodeId(waiting.node_id);
                setSelectedNodeIds([waiting.node_id]);
              }
            }
            pushLog('info', `已载入历史运行快照 (${run.id.slice(0, 8)})`);
          }}
        />
      )}

      {showPromptLibrary && (
        <PromptLibraryModal
          presets={presets}
          selectedNode={selectedNode}
          onClose={() => setShowPromptLibrary(false)}
          onSavePreset={async (preset) => {
            const saved = await api.upsertPromptPreset(preset);
            setPresets((prev) => {
              const exists = prev.some((p) => p.id === saved.id);
              return exists ? prev.map((p) => (p.id === saved.id ? saved : p)) : [saved, ...prev];
            });
            pushLog('ok', `已保存提示词模板“${saved.name}”`);
          }}
          onDeletePreset={async (id) => {
            await api.deletePromptPreset(id);
            setPresets((prev) => prev.filter((p) => p.id !== id));
            pushLog('info', `已删除提示词模板 ${id}`);
          }}
          onApplyPresetToNode={(preset) => {
            if (!activeWorkflow || !selectedNode) return;
            const updatedNode: WorkflowNode = {
              ...selectedNode,
              domain_tag: preset.domain_tag || selectedNode.domain_tag,
              config: {
                ...selectedNode.config,
                system_prompt: preset.system_prompt,
                user_template: preset.user_template,
                guardrails: [...(preset.guardrails ?? [])],
                output_schema: preset.output_schema ?? selectedNode.config.output_schema,
                context_dialect: preset.context_dialect,
              },
            };
            const nextWf: WorkflowGraph = {
              ...activeWorkflow,
              nodes: activeWorkflow.nodes.map((n) => (n.id === updatedNode.id ? updatedNode : n)),
            };
            commitWorkflow(nextWf);
            markDownstreamStale(updatedNode.id, nextWf);
            pushLog('ok', `已将模板“${preset.name}”套用到节点 ${selectedNode.label}`);
          }}
        />
      )}

      {showGenerator && (
        <GenerateWorkflowModal
          providers={providers}
          profiles={profiles}
          onClose={() => setShowGenerator(false)}
          onGenerated={(wf, rationale) => {
            openWorkflow(wf);
            setLayoutTick((t) => t + 1);
            pushLog('ok', `已生成新工作流“${wf.name}” (${wf.nodes.length} 节点)：${rationale}`);
          }}
        />
      )}

      {showAnalytics && activeWorkflow && (
        <RunAnalyticsModal
          workflow={activeRun?.workflow_snapshot ?? activeWorkflow}
          activeRun={activeRun}
          nodeStates={nodeStates}
          onClose={() => setShowAnalytics(false)}
        />
      )}

      {viewerNodeId && viewerNode && nodeStates[viewerNodeId] && (
        <ArtifactViewerModal
          node={viewerNode}
          runState={nodeStates[viewerNodeId]}
          activeRunId={activeRun?.id ?? null}
          onClose={() => setViewerNodeId(null)}
          onSelectArenaWinner={
            activeRun?.parent_run_id
              ? undefined
              : (nodeId, winningContent) => {
                  handleResumeHitl(nodeId, 'approve', winningContent);
                }
          }
        />
      )}
    </div>
  );
}
