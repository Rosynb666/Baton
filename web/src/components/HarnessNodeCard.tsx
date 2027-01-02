import { useLayoutEffect, type CSSProperties } from 'react';
import { Handle, Position, useStore, useUpdateNodeInternals, type NodeProps } from '@xyflow/react';
import {
  ArrowRight,
  Braces,
  Columns2,
  Cpu,
  FileInput,
  GitBranch,
  GitMerge,
  Layers,
  Maximize2,
  Play,
  ShieldCheck,
  Terminal,
  UserCheck,
  Wrench,
} from 'lucide-react';
import type {
  NodeKind,
  NodeRunState,
  NodeRunStatus,
  SandboxMode,
  ToolCallMode,
  WorkflowNode,
} from '../types';
import './canvas-cards.css';

export interface HarnessFlowNodeData extends Record<string, unknown> {
  wfNode: WorkflowNode;
  runState?: NodeRunState;
  runLocked?: boolean;
  tightRow?: boolean;
  onRunSingle: (nodeId: string) => void;
  onRunFromHere: (nodeId: string) => void;
  onOpenViewer?: (nodeId: string) => void;
}

const kinds = {
  input: [FileInput, '任务输入'],
  router: [GitBranch, '智能路由'],
  prompt_template: [Braces, '提示词模板'],
  llm_expert: [Cpu, '领域模型'],
  model_arena: [Columns2, '模型对比'],
  code_sandbox: [Terminal, '工程沙盒'],
  tool_call: [Wrench, '外部工具'],
  critic_gate: [ShieldCheck, '审稿'],
  human_checkpoint: [UserCheck, '人工确认'],
  merge: [GitMerge, '产物汇聚'],
  subflow: [Layers, '子工作流'],
} as const satisfies Record<NodeKind, readonly [typeof Cpu, string]>;

const states: Record<NodeRunStatus, string> = {
  idle: '就绪',
  pending: '排队',
  running: '运行中',
  cached: '已缓存',
  stale: '待刷新',
  waiting_human: '待审阅',
  passed: '已通过',
  revision_requested: '打回修订',
  skipped: '已跳过',
  failed: '失败',
};

const sandbox: Record<SandboxMode, string> = {
  python_exec: 'Python',
  sympy_math_verify: 'SymPy',
  latex_syntax_check: 'LaTeX',
  node_ts_check: 'Node · TS',
  rust_cargo_check: 'Rust',
  shell_command: 'Shell',
};
const tools: Record<ToolCallMode, string> = {
  http_fetch: 'HTTP',
  academic_doi_verify: 'DOI 核验',
  mcp_stdio_tool: 'MCP',
  local_command: '本地命令',
};

// Keep exact model identifiers in the detailed view and on hover. Only abbreviate
// the stock demo names in the graph overview, never a custom model identifier.
function caption(node: WorkflowNode, compact: boolean) {
  const { kind, config } = node;
  if (kind === 'llm_expert' || kind === 'critic_gate') {
    const model = config.model || '未指定模型';
    if (!compact || config.provider_id !== 'mock-demo') return model;
    if (/^gpt-/i.test(model)) return 'GPT · 演示';
    if (/^claude-/i.test(model)) return 'Claude · 演示';
    if (/^gemini-/i.test(model)) return 'Gemini · 演示';
    return model;
  }
  switch (kind) {
    case 'model_arena':
      return `${config.arena_candidates?.length || 3} 个模型`;
    case 'code_sandbox':
      return sandbox[config.sandbox_mode] ?? config.sandbox_mode;
    case 'tool_call':
      return tools[config.tool_mode ?? 'http_fetch'];
    case 'subflow':
      return config.subflow_inline_graph?.name || config.subflow_workflow_id || '未绑定子流';
    default:
      return kinds[kind][1];
  }
}

function modelDot(node: WorkflowNode) {
  if (node.kind !== 'llm_expert' && node.kind !== 'critic_gate') return;
  const id = node.config.model ?? '';
  if (/claude|opus/i.test(id)) return 'var(--sem-claude)';
  if (/gemini|carbon/i.test(id)) return 'var(--sem-gemini)';
  if (/gpt|codex/i.test(id)) return 'var(--sem-gpt)';
  if (/deepseek/i.test(id)) return 'var(--sem-critic)';
  return 'var(--text-muted)';
}

function summary(node: WorkflowNode, run?: NodeRunState) {
  const { kind, config } = node;
  if (run?.status === 'failed' && run.error) return run.error;
  if (run?.streaming_text || run?.output?.content) return run.streaming_text || run.output?.content;
  if (kind === 'input') return config.input_text;
  if (kind === 'human_checkpoint') return config.hitl_instructions;
  if (kind === 'code_sandbox') return config.code_template || config.sandbox_command || '校验上游产物';
  if (kind === 'tool_call') return config.mcp_tool_name || config.tool_endpoint;
  return config.user_template || config.system_prompt;
}

export function HarnessNodeCard({ data, selected }: NodeProps) {
  const {
    wfNode: node,
    runState: run,
    runLocked,
    tightRow,
    onRunSingle,
    onRunFromHere,
    onOpenViewer,
  } = data as HarnessFlowNodeData;
  const { id, kind, label, config } = node;
  // React Flow scales the entire node. Compensate type and port sizes in small
  // steps without changing the node footprint or re-rendering on each pan.
  const scale = useStore((s) => Math.round(s.transform[2] * 20) / 20);
  const full = scale >= 0.85 && !tightRow;
  const tiny = scale < 0.45;
  const unit = 1 / Math.max(0.4, Math.min(1, scale));
  const status = run?.status ?? 'idle';
  const active = status === 'running' || status === 'waiting_human';
  const note = states[status] + (run && run.iteration > 1 && !tiny ? ` · ${run.iteration}` : '');
  const [Icon, title] = kinds[kind];
  const meta = caption(node, !full);
  const dot = modelDot(node);
  const usage = run?.output?.usage;
  const preview = full ? summary(node, run)?.slice(0, 160) : null;
  const compactTitle = label.replace(/\s+\((?:Claude|Gemini|GPT|DeepSeek)[^)]*\)$/i, '').trim();
  const routes = kind === 'router' ? (config.routes ?? []) : [];
  const portKey = JSON.stringify(routes.map((route) => route.target_handle));
  const refresh = useUpdateNodeInternals();
  useLayoutEffect(() => {
    refresh(id);
  }, [id, portKey, refresh, full, unit]);

  const choice = (run?.output?.structured_data as { selected_handle?: string } | null)?.selected_handle;
  const showStatus = status !== 'idle';
  const blocked = runLocked || active;
  const style = {
    '--u': `${unit}px`,
    '--dot': dot,
  } as CSSProperties;
  const metrics = usage?.total_tokens
    ? `${usage.total_tokens.toLocaleString('zh-CN')} tok`
    : usage?.latency_ms
      ? `${usage.latency_ms} ms`
      : config.enable_cache &&
          kind !== 'input' &&
          kind !== 'subflow' &&
          kind !== 'human_checkpoint' &&
          kind !== 'critic_gate' &&
          !(kind === 'model_arena' && config.arena_mode === 'manual_select')
        ? '可用缓存'
        : '实时执行';

  return (
    <div
      className={`baton-card ${full ? 'is-full' : tiny ? 'is-tiny' : 'is-compact'}${selected ? ' is-selected' : ''}${tightRow ? ' is-tight' : ''}`}
      data-kind={kind}
      data-status={status}
      style={style}
      title={`${label} · ${note}\n${title} · ${caption(node, false)}\n${id}`}
    >
      {kind !== 'input' && <Handle type="target" position={Position.Left} className="baton-port" />}
      <div className="baton-card-top">
        <span className="baton-kind-icon">
          <Icon size={16} strokeWidth={1.8} aria-hidden />
        </span>
        {(!tiny || !showStatus) && <span className="baton-caption">{full ? title : meta}</span>}
        {showStatus && (
          <span className="baton-card-state">
            <span className="baton-state-dot" aria-hidden />
            {note}
          </span>
        )}
      </div>
      <div className="baton-card-name" title={label}>
        {full ? label : compactTitle || label}
      </div>
      {routes.length > 0 ? (
        <div className="baton-routes">
          {routes.map((rule, index) => (
            <div
              key={index}
              className="baton-route"
              data-picked={rule.target_handle === choice}
              title={`${rule.label} · ${rule.keyword_pattern} → ${rule.target_handle}`}
            >
              <span>{rule.label || rule.target_handle}</span>
              <Handle
                type="source"
                id={rule.target_handle}
                position={Position.Right}
                className="baton-port"
                title={rule.label || rule.target_handle}
              />
            </div>
          ))}
        </div>
      ) : (
        <>
          <Handle type="source" position={Position.Right} className="baton-port" />
          {full && (
            <>
              {(meta !== title || node.domain_tag) && (
                <div className="baton-details">
                  {dot && <span className="baton-model-dot" aria-hidden />}
                  {meta !== title && <span title={meta}>{meta}</span>}
                  {node.domain_tag && (
                    <span className="baton-card-domain" title={node.domain_tag}>
                      {node.domain_tag}
                    </span>
                  )}
                </div>
              )}
              {preview && (
                <div className="baton-card-preview">
                  <div className="baton-snippet">{preview}</div>
                </div>
              )}
            </>
          )}
        </>
      )}
      <div className="baton-card-actions nodrag nopan" onClick={(e) => e.stopPropagation()}>
        {full && (
          <span
            className="baton-card-usage"
            title={usage ? `${usage.total_tokens} tok · ${usage.latency_ms} ms` : metrics}
          >
            {metrics}
          </span>
        )}
        <div className="baton-card-controls">
          {(run?.output || run?.streaming_text) && onOpenViewer && (
            <button
              type="button"
              title="阅读产物与对比"
              aria-label="阅读产物与对比"
              onClick={() => onOpenViewer(id)}
            >
              <Maximize2 size={14} strokeWidth={1.8} aria-hidden />
            </button>
          )}
          <button
            type="button"
            disabled={blocked}
            title={blocked ? '请先处理当前运行' : '仅运行此节点，复用上游结果'}
            onClick={() => onRunSingle(id)}
          >
            <Play size={13} strokeWidth={1.8} aria-hidden />
            单跑
          </button>
          <button
            type="button"
            disabled={blocked}
            title={blocked ? '请先处理当前运行' : '从此节点开始运行下游'}
            onClick={() => onRunFromHere(id)}
          >
            <ArrowRight size={14} strokeWidth={1.8} aria-hidden />
            续跑
          </button>
        </div>
      </div>
    </div>
  );
}
