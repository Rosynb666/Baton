import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  BookmarkPlus,
  ChevronRight,
  GitBranch,
  PanelRightClose,
  Check,
  Eye,
  FolderOpen,
  History,
  Maximize2,
  Paperclip,
  Play,
  Plus,
  RotateCcw,
  Save,
  ShieldAlert,
  Trash2,
  UnfoldVertical,
  XCircle,
} from 'lucide-react';
import { InspectorTextField, promptVariables, upstreamNodes } from './InspectorTextField';
import './inspector.css';
import { api } from '../api';
import { usesCliModel } from '../utils/agent';
import { isComposingKey } from '../utils/keyboard';
import type {
  ArenaMode,
  ContextDialect,
  GitSandboxDiff,
  NodeRunState,
  PromptPreset,
  PromptVersion,
  PromptPreviewResponse,
  ProviderConfig,
  RouteConditionKind,
  SandboxMode,
  ToolCallMode,
  WorkflowGraph,
  WorkflowEdge,
  WorkflowNode,
  WorkspaceScanResponse,
} from '../types';

interface InspectorPanelProps {
  node: WorkflowNode | null;
  allNodes: WorkflowNode[];
  edges?: WorkflowEdge[];
  onClose?: () => void;
  focusRequest?: { nodeId: string; tab: 'config' | 'output'; nonce: number };
  runLocked?: boolean;
  snapshotOnly?: boolean;
  allWorkflows: WorkflowGraph[];
  providers: ProviderConfig[];
  presets: PromptPreset[];
  runState?: NodeRunState;
  reviewGraph?: WorkflowGraph | null;
  activeRunId: string | null;
  parentRunId?: string | null;
  onUpdateNode: (updated: WorkflowNode) => void;
  onDeleteNode: (nodeId: string) => void;
  onRunSingle: (nodeId: string, force?: boolean) => void;
  onRunFromHere: (nodeId: string) => void;
  onSaveAsPreset: (preset: PromptPreset) => Promise<void>;
  onOpenPromptLibrary: () => void;
  onOpenArtifactViewer: (nodeId: string) => void;
  onUnpackSubflow?: (nodeId: string) => void;
  onResumeHitl: (
    nodeId: string,
    action: 'approve' | 'reject_and_revise' | 'reject_and_discard',
    editedContent?: string,
    feedback?: string,
    rejectToNodeId?: string | null,
    budgetIncreaseUsd?: number | null
  ) => void;
}

const DOMAIN_SUGGESTIONS = [
  'frontend',
  'backend',
  'architecture',
  'database',
  'algorithm',
  'systems',
  'ai_eng',
  'refactoring',
  'debugging',
  'mobile',
  'devops',
  'code',
  'paper',
  'math',
  'pinn',
  'viz',
  'data_science',
  'interdisciplinary',
  'bioinfo',
  'quant',
  'social_science',
  'product',
  'strategy',
  'docs',
  'critic',
];

const nodeTypes: Record<WorkflowNode['kind'], string> = {
  input: '任务输入',
  llm_expert: '领域模型',
  code_sandbox: '工程沙盒',
  tool_call: '工具调用',
  human_checkpoint: '人工审阅',
  critic_gate: '审稿循环',
  merge: '产物汇聚',
  model_arena: '模型竞技场',
  router: '智能路由',
  prompt_template: '提示词模板',
  subflow: '子工作流',
};

function Fold({ title, children, note }: { title: string; children: React.ReactNode; note?: string }) {
  return (
    <details className="inspect-fold">
      <summary>
        <ChevronRight size={16} strokeWidth={1.5} />
        <span>{title}</span>
        {note && <small>{note}</small>}
      </summary>
      <div className="inspect-fold-content">{children}</div>
    </details>
  );
}

function SnapshotPreview({ snapshot, node }: { snapshot: PromptVersion; node: WorkflowNode }) {
  const fields = [
    ['系统提示词', snapshot.system_prompt, node.config.system_prompt],
    ['用户模板', snapshot.user_template, node.config.user_template],
    ['输出约束', snapshot.guardrails?.join('\n') || '', node.config.guardrails?.join('\n') || ''],
  ];
  const changes = fields.filter(([, before, after]) => before !== after);
  return (
    <div className="output-box">
      {changes.length ? (
        changes.map(([label, before, after]) => (
          <div key={label}>
            <h4>{label}</h4>
            <div className="inspect-old">快照　{before || '空'}</div>
            <div className="inspect-current">当前　{after || '空'}</div>
          </div>
        ))
      ) : (
        <>
          <span className="inspect-help">与当前提示词相同</span>
          {fields
            .filter(([, text]) => text)
            .map(([label, text]) => (
              <div key={label}>
                <h4>{label}</h4>
                {text}
              </div>
            ))}
        </>
      )}
    </div>
  );
}

function ClosePanel({ onClose }: Pick<InspectorPanelProps, 'onClose'>) {
  return onClose ? (
    <button className="inspect-icon" aria-label="收起节点面板" title="收起节点面板" onClick={onClose}>
      <PanelRightClose size={16} strokeWidth={1.5} />
    </button>
  ) : null;
}

interface ReviewDraft {
  key: string;
  text: string;
  feedback: string;
}

export function InspectorPanel(props: InspectorPanelProps) {
  const reviewDraft = useRef<ReviewDraft | null>(null);
  useEffect(() => {
    reviewDraft.current = null;
  }, [props.activeRunId]);
  if (!props.node) {
    return (
      <aside className="inspector baton-inspector" aria-label="节点面板">
        <div className="inspect-title">
          <h2>节点面板</h2>
          <ClosePanel onClose={props.onClose} />
        </div>
        <div className="inspect-empty">在画布上选择节点，编辑配置或查看运行结果。</div>
      </aside>
    );
  }
  return (
    <NodePanel
      key={JSON.stringify([props.node.id, !!props.snapshotOnly])}
      {...props}
      node={props.node}
      reviewDraft={reviewDraft}
    />
  );
}

const NodePanel: React.FC<
  InspectorPanelProps & {
    node: WorkflowNode;
    reviewDraft: React.RefObject<ReviewDraft | null>;
  }
> = ({
  reviewDraft,
  edges,
  runLocked,
  snapshotOnly,
  focusRequest,
  onClose,
  node,
  allNodes,
  allWorkflows,
  providers,
  presets,
  runState,
  reviewGraph,
  activeRunId,
  parentRunId,
  onUpdateNode,
  onDeleteNode,
  onRunSingle,
  onRunFromHere,
  onSaveAsPreset,
  onOpenPromptLibrary,
  onOpenArtifactViewer,
  onUnpackSubflow,
  onResumeHitl,
}) => {
  const review = runState?.output?.structured_data as {
    instructions?: string;
    desktop_handoff?: boolean;
    waiting_node_id?: string;
    arena_results?: unknown[];
    git_sandbox?: GitSandboxDiff;
    budget_exceeded?: boolean;
    spent_usd?: number;
    budget_cap_usd?: number;
    repair_circuit_breaker?: boolean;
  } | null;
  const desktopHandoff = review?.desktop_handoff === true && runState?.status === 'waiting_human';
  const isBudgetPause = review?.budget_exceeded === true && runState?.status === 'waiting_human';
  const gitDiff = review?.git_sandbox && review.git_sandbox.status === 'pending' ? review.git_sandbox : null;
  const isArena =
    (node.kind === 'model_arena' || node.kind === 'subflow') &&
    Array.isArray(review?.arena_results) &&
    review.arena_results.length > 0;
  const [tab, setTab] = useState<'config' | 'output'>(snapshotOnly ? 'output' : 'config');
  const [hitlDraft, setHitlDraft] = useState('');
  const [hitlFeedback, setHitlFeedback] = useState('');
  const [rejectTargetId, setRejectTargetId] = useState('');
  const [budgetBump, setBudgetBump] = useState('2.0');
  const validBudgetBump = Number.isFinite(Number(budgetBump)) && Number(budgetBump) >= 0.1;
  const [handleDraft, setHandleDraft] = useState<{ index: number; value: string; invalid: boolean } | null>(null);
  const connectedHandles = new Set(
    node.kind === 'router' ? edges?.filter((e) => e.source === node.id).map((e) => e.source_handle) : []
  );
  const [showRenderedPrompt, setShowRenderedPrompt] = useState(false);
  const [newGuardrail, setNewGuardrail] = useState('');
  const [previewing, setPreviewing] = useState(false);
  const [previewResult, setPreviewResult] = useState<PromptPreviewResponse | null>(null);
  const [previewErr, setPreviewErr] = useState<string | null>(null);
  const [presetError, setPresetError] = useState('');
  const [presetSaving, setPresetSaving] = useState(false);
  const [presetSavedTip, setPresetSavedTip] = useState(false);
  const [argumentText, setArgumentText] = useState<string | null>(null);
  const [dirPathInput, setDirPathInput] = useState('');
  const [dirScan, setDirScan] = useState<WorkspaceScanResponse | null>(null);
  const [selectedRelPaths, setSelectedRelPaths] = useState<string[]>([]);
  const [attachBusy, setAttachBusy] = useState(false);
  const [attachErr, setAttachErr] = useState<string | null>(null);

  const panel = useRef<HTMLDivElement>(null);
  const previewId = useRef(0);
  const mounted = useRef(false);
  const currentEdit = useRef({ node, onUpdateNode });
  const noticeTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const upstreamVars = useMemo(() => upstreamNodes(node.id, allNodes, edges), [node.id, allNodes, edges]);
  // The engine resumes the saved run graph. A nested checkpoint resolves its targets in the child graph.
  const reviewTargets = useMemo(() => {
    if (node.kind === 'subflow') return [];
    return reviewGraph ? upstreamNodes(node.id, reviewGraph.nodes, reviewGraph.edges) : upstreamVars;
  }, [node.id, node.kind, reviewGraph, upstreamVars]);
  const variables = useMemo(() => promptVariables(upstreamVars), [upstreamVars]);
  const reviewKey = JSON.stringify([
    activeRunId,
    node.id,
    runState?.iteration,
    runState?.output?.created_at,
    review?.waiting_node_id,
  ]);
  const locked = runLocked || runState?.status === 'waiting_human' || runState?.status === 'running';
  const selectedProvider = providers.find((p) => p.id === (node.config.provider_id || 'mock-demo'));
  const desktopProvider = selectedProvider?.kind === 'agent_desktop' ||
    providers.some((p) => p.id === node.config.fallback_provider_id && p.kind === 'agent_desktop');
  const cacheable =
    !desktopProvider &&
    !node.config.git_sandbox_enabled &&
    !['input', 'subflow', 'human_checkpoint', 'critic_gate'].includes(node.kind) &&
    !(node.kind === 'model_arena' && node.config.arena_mode === 'manual_select');
  const guardrails = node.config.guardrails ?? [];
  const fewShots = node.config.few_shot_examples ?? [];
  const snapshots = node.config.prompt_versions ?? [];

  useLayoutEffect(() => {
    currentEdit.current = { node, onUpdateNode };
  }, [node, onUpdateNode]);

  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (noticeTimer.current) clearTimeout(noticeTimer.current);
    };
  }, []);

  useEffect(() => {
    previewId.current++;
    setPreviewing(false);
    setPreviewResult(null);
    setPreviewErr(null);
    setPresetSavedTip(false);
    setPresetError('');
  }, [node.config, edges]);

  useEffect(() => {
    if (focusRequest?.nodeId === node.id) {
      setTab(snapshotOnly ? 'output' : focusRequest.tab);
      if (panel.current) panel.current.scrollTop = 0;
    }
  }, [focusRequest?.nonce, focusRequest?.nodeId, focusRequest?.tab, node.id, snapshotOnly]);

  useLayoutEffect(() => {
    if (panel.current) panel.current.scrollTop = 0;
  }, [tab]);

  useEffect(() => {
    setShowRenderedPrompt(false);
    if (runState?.status === 'waiting_human') {
      setTab('output');
      const saved = reviewDraft.current?.key === reviewKey ? reviewDraft.current : null;
      setHitlDraft(saved?.text ?? (desktopHandoff ? '' : runState.output?.content ?? ''));
      setHitlFeedback(saved?.feedback ?? '');
      setRejectTargetId('');
      setBudgetBump('2.0');
      if (panel.current) panel.current.scrollTop = 0;
    }
  }, [reviewKey, reviewDraft, runState?.status, runState?.output?.content, desktopHandoff]);

  const updateConfig = (patch: Partial<WorkflowNode['config']>) => {
    onUpdateNode({ ...node, config: { ...node.config, ...patch } });
  };

  // An upload can finish after a label edit or a selection change. Append
  // to the latest draft only if this exact panel is still mounted.
  const appendAttachments = (items: NonNullable<WorkflowNode['config']['attachments']>) => {
    if (!mounted.current) return;
    const { node: current, onUpdateNode: update } = currentEdit.current;
    update({
      ...current,
      config: {
        ...current.config,
        attachments: [...(current.config.attachments ?? []), ...items],
      },
    });
  };

  const savePromptSnapshot = () => {
    const nextVer = Math.max(0, ...snapshots.map(({ version }) => version)) + 1;
    const snap = {
      version: nextVer,
      label: `v${nextVer} · ${node.config.model || nodeTypes[node.kind]}`,
      system_prompt: node.config.system_prompt,
      user_template: node.config.user_template,
      guardrails: [...guardrails],
      created_at: new Date().toISOString(),
    };
    updateConfig({
      prompt_versions: [snap, ...snapshots].slice(0, 12),
    });
  };

  const handleSaveGlobalPreset = async () => {
    const preset: PromptPreset = {
      id: `preset-custom-${crypto.getRandomValues(new Uint32Array(2)).join('-')}`,
      name: `${node.label}（自定义）`,
      category: '自定义模板',
      domain_tag: node.domain_tag || 'general',
      recommended_models: node.config.model ? [node.config.model] : [],
      system_prompt: node.config.system_prompt,
      user_template: node.config.user_template,
      guardrails,
      output_schema: node.config.output_schema ?? null,
      context_dialect: node.config.context_dialect,
    };
    setPresetSaving(true);
    setPresetError('');
    try {
      await onSaveAsPreset(preset);
      if (!mounted.current) return;
      setPresetSavedTip(true);
      if (noticeTimer.current) clearTimeout(noticeTimer.current);
      noticeTimer.current = setTimeout(() => setPresetSavedTip(false), 2000);
    } catch (e) {
      setPresetError(String(e));
    } finally {
      setPresetSaving(false);
    }
  };

  const handleCompilePreview = async () => {
    const request = ++previewId.current;
    setPreviewing(true);
    setPreviewResult(null);
    setPreviewErr(null);
    const sampleInputs: Record<string, string> = {};
    for (const u of upstreamVars) {
      sampleInputs[u.id] = `<${u.label} 的上游示例输出>`;
    }
    try {
      const res = await api.previewPrompt(node.config, sampleInputs);
      if (request === previewId.current) setPreviewResult(res);
    } catch (e) {
      if (request === previewId.current) setPreviewErr((e as Error).message);
    } finally {
      if (request === previewId.current) setPreviewing(false);
    }
  };

  const isModelNode = node.kind === 'llm_expert' || node.kind === 'critic_gate';
  const supportsPromptEngineering =
    isModelNode || node.kind === 'model_arena' || node.kind === 'prompt_template' || node.kind === 'merge';

  const handleUploadFiles = async (fileList: FileList | null) => {
    if (attachBusy || !fileList || fileList.length === 0) return;
    setAttachBusy(true);
    setAttachErr(null);
    try {
      const added = [];
      for (const file of Array.from(fileList)) {
        const isBinary =
          file.type.startsWith('image/') ||
          file.type === 'application/pdf' ||
          file.name.toLowerCase().endsWith('.pdf');
        if (isBinary) {
          const dataUrl = await new Promise<string>((resolve, reject) => {
            const r = new FileReader();
            r.onload = () => resolve(String(r.result || ''));
            r.onerror = () => reject(new Error('读取文件失败'));
            r.readAsDataURL(file);
          });
          const b64 = dataUrl.includes(',') ? dataUrl.split(',')[1] : dataUrl;
          const att = await api.importFile({
            name: file.name,
            mime_type: file.type,
            base64_data: b64,
          });
          added.push(att);
        } else {
          const text = await file.text();
          const att = await api.importFile({
            name: file.name,
            mime_type: file.type || 'text/plain',
            content_text: text,
          });
          added.push(att);
        }
      }
      appendAttachments(added);
    } catch (e) {
      setAttachErr(String(e));
    } finally {
      setAttachBusy(false);
    }
  };

  const handleScanDir = async () => {
    if (!dirPathInput.trim()) return;
    setAttachBusy(true);
    setAttachErr(null);
    try {
      const res = await api.scanWorkspaceDir(dirPathInput.trim());
      setDirScan(res);
      setSelectedRelPaths(res.files.slice(0, 8).map((f) => f.rel_path));
    } catch (e) {
      setAttachErr(String(e));
    } finally {
      setAttachBusy(false);
    }
  };

  const handleBundleDir = async () => {
    if (attachBusy || !dirScan || selectedRelPaths.length === 0) return;
    setAttachBusy(true);
    setAttachErr(null);
    try {
      const att = await api.bundleWorkspaceFiles(dirScan.dir_path, selectedRelPaths);
      appendAttachments([att]);
      setDirScan(null);
    } catch (e) {
      setAttachErr(String(e));
    } finally {
      setAttachBusy(false);
    }
  };

  return (
    <aside className="inspector baton-inspector" aria-label="节点面板">
      <div className="inspect-title">
        <h2 title={node.label}>{nodeTypes[node.kind]}</h2>
        <code title={node.id}>{tab === 'config' ? node.id : node.label}</code>
        <ClosePanel onClose={onClose} />
      </div>
      <div className="inspector-tabs" role="group" aria-label="面板视图">
        {snapshotOnly ? (
          <span className="inspect-help">运行快照</span>
        ) : (
          <button
            className={`inspector-tab ${tab === 'config' ? 'active' : ''}`}
            aria-pressed={tab === 'config'}
            onClick={() => setTab('config')}
          >
            节点配置
          </button>
        )}
        <button
          className={`inspector-tab ${tab === 'output' ? 'active' : ''}`}
          aria-pressed={tab === 'output'}
          onClick={() => setTab('output')}
        >
          {runState?.status === 'waiting_human' && <span className="status-dot dot-warn" />}
          {runState?.status === 'waiting_human' ? '待审阅' : '输出与校验'}
        </button>
      </div>
      <div ref={panel} className="inspector-body">
        {tab === 'config' ? (
          <>
            <div className="inspector-section">
              <div className="field">
                <label htmlFor="inspect-name">节点名称</label>
                <input
                  id="inspect-name"
                  className="text-input"
                  value={node.label}
                  onChange={(e) => onUpdateNode({ ...node, label: e.target.value })}
                />
              </div>
              {node.kind === 'input' && (
                <>
                  <InspectorTextField
                    label="任务输入"
                    rows={7}
                    value={node.config.input_text}
                    onChange={(input_text) => updateConfig({ input_text })}
                  />

                  <div className="field">
                    <label>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
                        <Paperclip size={16} strokeWidth={1.5} />
                        <span>附件</span>
                      </span>
                      <span className="count-meta">
                        {(node.config.attachments ?? []).reduce((a, b) => a + (b.token_estimate || 0), 0)} tok
                      </span>
                    </label>
                    <label
                      className="dropzone"
                      onDragOver={(e) => e.preventDefault()}
                      onDrop={(e) => {
                        e.preventDefault();
                        handleUploadFiles(e.dataTransfer.files);
                      }}
                    >
                      <input
                        type="file"
                        multiple
                        className="inspect-file"
                        disabled={attachBusy}
                        onChange={(e) => {
                          handleUploadFiles(e.target.files);
                          e.currentTarget.value = '';
                        }}
                      />
                      <span>{attachBusy ? '解析文件中…' : '选择或拖入文档、图片和代码'}</span>
                    </label>
                    {(node.config.attachments ?? []).length > 0 && (
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                        {(node.config.attachments ?? []).map((att) => (
                          <div key={att.id} className="attach-chip">
                            <div
                              style={{
                                minWidth: 0,
                                overflow: 'hidden',
                                textOverflow: 'ellipsis',
                                whiteSpace: 'nowrap',
                              }}
                            >
                              <strong style={{ fontWeight: 500 }}>{att.name}</strong>{' '}
                              <span className="count-meta">
                                {att.kind} · ~{att.token_estimate} tok
                              </span>
                            </div>
                            <button
                              className="btn btn-sm btn-icon btn-ghost"
                              aria-label={`移除附件 ${att.name}`}
                              onClick={() =>
                                updateConfig({
                                  attachments: (node.config.attachments ?? []).filter((x) => x.id !== att.id),
                                })
                              }
                            >
                              <Trash2 size={16} strokeWidth={1.5} />
                            </button>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>

                  <div className="field">
                    <label>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
                        <FolderOpen size={16} strokeWidth={1.5} />
                        <span>添加本地目录</span>
                      </span>
                    </label>
                    <div style={{ display: 'flex', gap: 8 }}>
                      <input
                        aria-label="本地目录"
                        className="text-input"
                        placeholder="本地项目路径，如 C:\Users\you\project 或 /path/to/project"
                        value={dirPathInput}
                        disabled={attachBusy}
                        onChange={(e) => {
                          setDirPathInput(e.target.value);
                          setDirScan(null);
                        }}
                      />
                      <button className="btn btn-sm" disabled={attachBusy} onClick={handleScanDir}>
                        扫描
                      </button>
                    </div>
                    {attachErr && (
                      <div style={{ color: 'var(--sem-negative)', fontSize: 12 }}>{attachErr}</div>
                    )}
                    {dirScan && (
                      <div className="surface-card" style={{ padding: 12, gap: 8 }}>
                        <div
                          style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}
                        >
                          <span className="count-meta">
                            共 {dirScan.files.length} 个文件 · 已选 {selectedRelPaths.length}
                          </span>
                          <button
                            className="btn btn-sm btn-primary"
                            disabled={attachBusy || !selectedRelPaths.length}
                            onClick={handleBundleDir}
                          >
                            添加所选
                          </button>
                        </div>
                        <div
                          style={{
                            maxHeight: 152,
                            overflowY: 'auto',
                            display: 'flex',
                            flexDirection: 'column',
                            gap: 4,
                          }}
                        >
                          {dirScan.files.map((f) => {
                            const checked = selectedRelPaths.includes(f.rel_path);
                            return (
                              <label
                                key={f.rel_path}
                                style={{
                                  display: 'flex',
                                  alignItems: 'center',
                                  gap: 8,
                                  fontSize: 12,
                                  cursor: 'pointer',
                                }}
                              >
                                <input
                                  type="checkbox"
                                  checked={checked}
                                  onChange={(e) =>
                                    setSelectedRelPaths((prev) =>
                                      e.target.checked
                                        ? [...prev, f.rel_path]
                                        : prev.filter((x) => x !== f.rel_path)
                                    )
                                  }
                                />
                                <span
                                  style={{
                                    flex: 1,
                                    overflow: 'hidden',
                                    textOverflow: 'ellipsis',
                                    whiteSpace: 'nowrap',
                                  }}
                                >
                                  {f.rel_path}
                                </span>
                                <span className="count-meta">{f.token_estimate}t</span>
                              </label>
                            );
                          })}
                        </div>
                      </div>
                    )}
                  </div>
                </>
              )}

              {node.kind === 'model_arena' && (
                <>
                  <div className="field">
                    <label>裁决模式</label>
                    <select
                      aria-label="裁决模式"
                      className="select-input"
                      value={node.config.arena_mode ?? 'manual_select'}
                      onChange={(e) => updateConfig({ arena_mode: e.target.value as ArenaMode })}
                    >
                      <option value="manual_select">人工选择</option>
                      <option value="auto_judge">裁判模型自动择优</option>
                      <option value="synthesize_best">裁判模型融合方案</option>
                    </select>
                  </div>

                  <div className="field">
                    <label>
                      <span>候选模型 · {(node.config.arena_candidates ?? []).length}</span>
                      <button
                        className="btn btn-sm btn-ghost"
                        onClick={() =>
                          updateConfig({
                            arena_candidates: [
                              ...(node.config.arena_candidates ?? []),
                              {
                                label: `候选 #${(node.config.arena_candidates ?? []).length + 1}`,
                                provider_id: 'mock-demo',
                                model: 'gemini-neon-demo',
                                temperature: 0.3,
                              },
                            ],
                          })
                        }
                      >
                        添加候选
                      </button>
                    </label>
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                      {(node.config.arena_candidates ?? []).map((cand, idx) => (
                        <div key={idx} className="surface-card" style={{ padding: 8, gap: 8 }}>
                          <div style={{ display: 'flex', gap: 8 }}>
                            <input
                              className="text-input"
                              style={{ flex: 1 }}
                              aria-label={`候选 ${idx + 1} 的名称`}
                              value={cand.label}
                              placeholder="标签"
                              onChange={(e) => {
                                const next = [...(node.config.arena_candidates ?? [])];
                                next[idx] = { ...cand, label: e.target.value };
                                updateConfig({ arena_candidates: next });
                              }}
                            />
                            <button
                              className="btn btn-sm btn-icon btn-danger"
                              aria-label={`移除候选 ${cand.label}`}
                              onClick={() =>
                                updateConfig({
                                  arena_candidates: (node.config.arena_candidates ?? []).filter(
                                    (_, i) => i !== idx
                                  ),
                                })
                              }
                            >
                              <Trash2 size={16} strokeWidth={1.5} />
                            </button>
                          </div>
                          <div className="field-row">
                            <select
                              className="select-input"
                              aria-label={`候选 ${idx + 1} 的接入源`}
                              value={cand.provider_id}
                              onChange={(e) => {
                                const next = [...(node.config.arena_candidates ?? [])];
                                const prov = providers.find((p) => p.id === e.target.value);
                                next[idx] = {
                                  ...cand,
                                  provider_id: e.target.value,
                                  model: prov?.default_models[0] ?? cand.model,
                                };
                                updateConfig({ arena_candidates: next });
                              }}
                            >
                              {providers.map((p) => (
                                <option key={p.id} value={p.id} disabled={p.kind === 'agent_desktop'}>
                                  {p.name}{p.kind === 'agent_desktop' && '（不支持模型对比）'}
                                </option>
                              ))}
                            </select>
                            <input
                              className="text-input"
                              aria-label={`候选 ${idx + 1} 的模型`}
                              value={cand.model}
                              onChange={(e) => {
                                const next = [...(node.config.arena_candidates ?? [])];
                                next[idx] = { ...cand, model: e.target.value };
                                updateConfig({ arena_candidates: next });
                              }}
                            />
                          </div>
                        </div>
                      ))}
                    </div>
                  </div>
                </>
              )}

              {node.kind === 'tool_call' && (
                <>
                  <div className="field">
                    <label>调用方式</label>
                    <select
                      aria-label="调用方式"
                      className="select-input"
                      value={node.config.tool_mode ?? 'http_fetch'}
                      onChange={(e) => updateConfig({ tool_mode: e.target.value as ToolCallMode })}
                    >
                      <option value="http_fetch">HTTP / REST 接口检索</option>
                      <option value="academic_doi_verify">Crossref 文献核验</option>
                      <option value="mcp_stdio_tool">本机 MCP 服务</option>
                      <option value="local_command">本地 Shell 工具命令</option>
                    </select>
                  </div>
                  {(node.config.tool_mode ?? 'http_fetch') === 'mcp_stdio_tool' ? (
                    <>
                      <div className="field-row">
                        <div className="field">
                          <label>MCP 启动命令</label>
                          <input
                            aria-label="MCP 启动命令"
                            className="text-input"
                            placeholder="npx / uvx / node"
                            value={node.config.mcp_command ?? ''}
                            onChange={(e) => updateConfig({ mcp_command: e.target.value })}
                          />
                        </div>
                        <div className="field">
                          <label>MCP 工具名</label>
                          <input
                            aria-label="MCP 工具名"
                            className="text-input"
                            placeholder="search_docs"
                            value={node.config.mcp_tool_name ?? ''}
                            onChange={(e) => updateConfig({ mcp_tool_name: e.target.value })}
                          />
                        </div>
                      </div>
                      <div className="field">
                        <label>启动参数（空格分隔）</label>
                        <input
                          aria-label="启动参数（空格分隔）"
                          className="text-input"
                          placeholder="-y @modelcontextprotocol/server-filesystem /path"
                          value={argumentText ?? (node.config.mcp_args ?? []).join(' ')}
                          onChange={(e) => {
                            // Keep a trailing space visible while the next argument is being typed.
                            setArgumentText(e.target.value);
                            updateConfig({ mcp_args: e.target.value.split(/\s+/).filter(Boolean) });
                          }}
                          onBlur={() => setArgumentText(null)}
                        />
                      </div>
                    </>
                  ) : (
                    <div className="field">
                      <label>
                        {(node.config.tool_mode ?? 'http_fetch') === 'local_command'
                          ? '本地命令'
                          : '目标 URL / 附加 DOI'}
                      </label>
                      <input
                        aria-label="本地命令或目标地址"
                        className="text-input"
                        placeholder={
                          node.config.tool_mode === 'local_command'
                            ? '输入本地命令'
                            : 'https://api.example.com/data 或 10.1038/…'
                        }
                        value={node.config.tool_endpoint ?? ''}
                        onChange={(e) => updateConfig({ tool_endpoint: e.target.value })}
                      />
                    </div>
                  )}
                  <div className="field">
                    <label>工具参数（JSON，可选）</label>
                    <textarea
                      aria-label="工具参数（JSON，可选）"
                      className="textarea-input"
                      rows={3}
                      placeholder='{"query": "keyword"}'
                      value={node.config.tool_args_json ?? ''}
                      onChange={(e) => updateConfig({ tool_args_json: e.target.value || null })}
                    />
                  </div>
                </>
              )}

              {node.kind === 'subflow' && (
                <>
                  <div className="field">
                    <label>引用的子工作流</label>
                    <select
                      aria-label="引用的子工作流"
                      className="select-input"
                      value={node.config.subflow_workflow_id ?? ''}
                      onChange={(e) =>
                        updateConfig({
                          subflow_workflow_id: e.target.value || null,
                          subflow_inline_graph: e.target.value ? null : node.config.subflow_inline_graph,
                          subflow_boundary_edges: e.target.value ? [] : node.config.subflow_boundary_edges,
                        })
                      }
                    >
                      <option value="">
                        {node.config.subflow_inline_graph
                          ? `内联打包子流 (${node.config.subflow_inline_graph.nodes.length} 节点)`
                          : '选择已保存的工作流作为子流'}
                      </option>
                      {allWorkflows.map((wf) => (
                        <option key={wf.id} value={wf.id}>
                          {wf.name} ({wf.nodes.length} 节点)
                        </option>
                      ))}
                    </select>
                  </div>
                  {node.config.subflow_inline_graph && onUnpackSubflow && (
                    <button className="btn btn-sm" onClick={() => onUnpackSubflow(node.id)}>
                      <UnfoldVertical size={16} strokeWidth={1.5} />
                      <span>展开内联子流回画布 ({node.config.subflow_inline_graph.nodes.length} 节点)</span>
                    </button>
                  )}
                </>
              )}

              {isModelNode && (
                <>
                  <div className="field">
                    <label htmlFor="inspect-provider">模型接入源</label>
                    <select
                      className="select-input"
                      id="inspect-provider"
                      value={node.config.provider_id || 'mock-demo'}
                      onChange={(e) => {
                        const nextProv = providers.find((p) => p.id === e.target.value);
                        updateConfig({
                          provider_id: e.target.value,
                          model: nextProv?.default_models[0] ?? node.config.model,
                        });
                      }}
                    >
                      {!selectedProvider && (
                        <option value={node.config.provider_id || 'mock-demo'}>
                          接入源不存在，请重新选择
                        </option>
                      )}
                      {providers.map((p) => (
                        <option key={p.id} value={p.id} disabled={node.kind === 'critic_gate' && p.kind === 'agent_desktop'}>
                          {p.kind === 'mock' ? '本地演示' : p.name}
                          {node.kind === 'critic_gate' && p.kind === 'agent_desktop' && '（不支持自动审稿）'}
                          {p.enabled ? '' : '（已停用）'}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="field">
                    <label htmlFor="inspect-model">模型名称</label>
                    <input
                      className="text-input"
                      id="inspect-model"
                      list={`models-${node.id}`}
                      value={node.config.model ?? ''}
                      onChange={(e) => updateConfig({ model: e.target.value })}
                      placeholder="选择或输入模型名称"
                    />
                    <datalist id={`models-${node.id}`}>
                      {(selectedProvider?.default_models ?? []).map((m) => (
                        <option key={m} value={m} />
                      ))}
                    </datalist>
                    {selectedProvider?.kind === 'agent_cli' && !usesCliModel(selectedProvider) && (
                      <span className="inspect-help">参数模板未使用 {'{{model}}'}，实际模型由 CLI 配置或固定参数决定。</span>
                    )}
                    {desktopProvider && (
                      <span className="inspect-help">
                        {node.kind === 'critic_gate'
                          ? '自动审稿需要直接返回评分，请更换桌面端接入源。'
                          : '使用桌面端时，请在应用中选择模型，完成后把结果粘贴回此节点。'}
                      </span>
                    )}
                  </div>
                  {node.kind === 'llm_expert' && (
                    <div className="field">
                      <label style={{ justifyContent: 'flex-start', gap: 8, cursor: 'pointer' }}>
                        <input
                          type="checkbox"
                          checked={Boolean(node.config.git_sandbox_enabled)}
                          onChange={(e) => updateConfig({ git_sandbox_enabled: e.target.checked })}
                        />
                        <GitBranch size={14} strokeWidth={1.6} />
                        <span>开启 Git Worktree 沙盒保护（隔离修改本地仓库）</span>
                      </label>
                      {node.config.git_sandbox_enabled && (
                        <div className="field-row" style={{ marginTop: 6 }}>
                          <div className="field">
                            <label>Git 仓库目录</label>
                            <input
                              aria-label="Git 仓库目录"
                              className="text-input"
                              placeholder="${WORKSPACE} 或 /path/to/repo"
                              value={node.config.git_repo_path ?? ''}
                              onChange={(e) => updateConfig({ git_repo_path: e.target.value || null })}
                            />
                          </div>
                          <div className="field">
                            <label>基准分支（可选）</label>
                            <input
                              aria-label="基准分支（可选）"
                              className="text-input"
                              placeholder="默认 HEAD"
                              value={node.config.git_base_branch ?? ''}
                              onChange={(e) => updateConfig({ git_base_branch: e.target.value || null })}
                            />
                          </div>
                        </div>
                      )}
                    </div>
                  )}
                </>
              )}

              {node.kind === 'code_sandbox' && (
                <>
                  <div className="field">
                    <label>校验方式</label>
                    <select
                      aria-label="校验方式"
                      className="select-input"
                      value={node.config.sandbox_mode}
                      onChange={(e) => updateConfig({ sandbox_mode: e.target.value as SandboxMode })}
                    >
                      <option value="python_exec">Python 代码执行</option>
                      <option value="latex_syntax_check">LaTeX 公式语法校验</option>
                      <option value="sympy_math_verify">LaTeX + Python 联合验算</option>
                      <option value="node_ts_check">JavaScript 执行与 TS 语法检查</option>
                      <option value="rust_cargo_check">Rust 编译校验</option>
                      <option value="shell_command">自定义命令</option>
                    </select>
                  </div>
                  {(node.config.sandbox_mode === 'shell_command' ||
                    node.config.sandbox_mode === 'rust_cargo_check') && (
                    <div className="field-row">
                      <div className="field">
                        <label>校验命令</label>
                        <input
                          aria-label="校验命令"
                          className="text-input"
                          placeholder="pytest / npm test / cargo check"
                          value={node.config.sandbox_command ?? ''}
                          onChange={(e) => updateConfig({ sandbox_command: e.target.value || null })}
                        />
                      </div>
                      <div className="field">
                        <label>工程目录（可选）</label>
                        <input
                          aria-label="工程目录（可选）"
                          className="text-input"
                          placeholder="/path/to/repo"
                          value={node.config.sandbox_workdir ?? ''}
                          onChange={(e) => updateConfig({ sandbox_workdir: e.target.value || null })}
                        />
                      </div>
                    </div>
                  )}
                  <InspectorTextField
                    code
                    label="校验脚本"
                    rows={7}
                    value={node.config.code_template}
                    placeholder="留空时从上游提取代码块"
                    onChange={(code_template) => updateConfig({ code_template })}
                  />
                  <div className="field">
                    <label style={{ justifyContent: 'flex-start', gap: 8, cursor: 'pointer' }}>
                      <input
                        type="checkbox"
                        checked={Boolean(node.config.git_sandbox_enabled)}
                        onChange={(e) => updateConfig({ git_sandbox_enabled: e.target.checked })}
                      />
                      <GitBranch size={14} strokeWidth={1.6} />
                      <span>在独立 Git Worktree 沙盒中运行</span>
                    </label>
                    {node.config.git_sandbox_enabled && (
                      <input
                        aria-label="沙盒 Git 仓库目录"
                        className="text-input"
                        placeholder="${WORKSPACE} 或本地 Git 仓库路径"
                        value={node.config.git_repo_path ?? ''}
                        onChange={(e) => updateConfig({ git_repo_path: e.target.value || null })}
                      />
                    )}
                  </div>
                  <div className="field-row">
                    <div className="field">
                      <label>失败回流目标（受控修复循环）</label>
                      <select
                        aria-label="失败回流目标"
                        className="select-input"
                        value={node.config.retry_target_node_id ?? ''}
                        onChange={(e) => updateConfig({ retry_target_node_id: e.target.value || null })}
                      >
                        <option value="">不自动回流（失败即停止）</option>
                        {upstreamVars.map((n) => (
                          <option key={n.id} value={n.id}>
                            {n.label} ({n.id})
                          </option>
                        ))}
                      </select>
                    </div>
                    <div className="field">
                      <label>最大重试次数 (Max Retries)</label>
                      <input
                        aria-label="最大重试次数"
                        className="text-input tabular"
                        type="number"
                        min="1"
                        max="20"
                        value={node.config.max_iterations ?? 3}
                        onChange={(e) =>
                          updateConfig({ max_iterations: Math.max(1, parseInt(e.target.value, 10) || 3) })
                        }
                      />
                    </div>
                  </div>
                </>
              )}

              {node.kind === 'critic_gate' && (
                <div className="field-row">
                  <div className="field">
                    <label>通过分数（0–10）</label>
                    <input
                      aria-label="通过分数（0–10）"
                      className="text-input tabular"
                      type="number"
                      min="0"
                      max="10"
                      step="0.5"
                      value={node.config.pass_score_threshold ?? 8.5}
                      onChange={(e) =>
                        updateConfig({
                          pass_score_threshold: e.target.value === '' ? null : Number(e.target.value),
                        })
                      }
                    />
                  </div>
                  <div className="field">
                    <label>最多轮次</label>
                    <input
                      aria-label="最多轮次"
                      className="text-input tabular"
                      type="number"
                      min="1"
                      max="6"
                      value={node.config.max_iterations ?? 3}
                      onChange={(e) => updateConfig({ max_iterations: parseInt(e.target.value, 10) || 2 })}
                    />
                  </div>
                  <div className="field" style={{ gridColumn: '1 / -1' }}>
                    <label>打回目标</label>
                    <select
                      aria-label="打回目标"
                      className="select-input"
                      value={node.config.retry_target_node_id ?? ''}
                      onChange={(e) => updateConfig({ retry_target_node_id: e.target.value || null })}
                    >
                      <option value="">跟随审稿环线</option>
                      {node.config.retry_target_node_id &&
                        !upstreamVars.some((n) => n.id === node.config.retry_target_node_id) && (
                          <option value={node.config.retry_target_node_id}>原目标未连接，请重新选择</option>
                        )}
                      {upstreamVars.map((n) => (
                        <option key={n.id} value={n.id}>
                          {n.label} ({n.id})
                        </option>
                      ))}
                    </select>
                  </div>
                </div>
              )}

              {node.kind === 'human_checkpoint' && (
                <InspectorTextField
                  label="审阅指引"
                  rows={5}
                  value={node.config.hitl_instructions}
                  onChange={(hitl_instructions) => updateConfig({ hitl_instructions })}
                />
              )}

              {node.kind === 'router' && (
                <div className="field">
                  <label>
                    <span>条件路由规则（关键词 / 退出码 / 正则 / JSON 字段）</span>
                    <button
                      className="btn btn-sm btn-ghost"
                      onClick={() => {
                        const routes = node.config.routes;
                        let suffix = routes.length + 1;
                        while (routes.some((r) => r.target_handle === `branch_${suffix}` || r.label === `分支 ${suffix}`)) {
                          suffix++;
                        }
                        updateConfig({
                          routes: [
                            ...routes,
                            {
                              label: `分支 ${suffix}`,
                              keyword_pattern: '',
                              target_handle: `branch_${suffix}`,
                              condition_kind: 'keyword',
                            },
                          ],
                        });
                      }}
                    >
                      <Plus size={14} strokeWidth={1.5} />
                      添加规则
                    </button>
                  </label>
                  {connectedHandles.size > 0 && (
                    <span className="count-meta">修改已连接的分支标识或删除分支前，请先断开对应连线。</span>
                  )}
                  {node.config.routes.map((r, idx) => (
                    <div key={idx} className="surface-card" style={{ padding: 8, gap: 6 }}>
                      <div className="field-row">
                        <input
                          className="text-input"
                          aria-label={`分支 ${idx + 1} 的标识`}
                          value={handleDraft?.index === idx ? handleDraft.value : r.target_handle}
                          disabled={connectedHandles.has(r.target_handle)}
                          aria-invalid={handleDraft?.index === idx && handleDraft.invalid}
                          placeholder="分支标识 (handle)"
                          onBlur={() => setHandleDraft(null)}
                          onChange={(e) => {
                            const value = e.currentTarget.value;
                            const handle = value.trim();
                            const invalid = !handle || node.config.routes.some((route, i) =>
                              i !== idx && route.target_handle === handle
                            );
                            setHandleDraft(invalid || value !== handle ? { index: idx, value, invalid } : null);
                            if (invalid || handle === r.target_handle) return;
                            const routes = [...node.config.routes];
                            routes[idx] = { ...r, target_handle: handle };
                            updateConfig({ routes });
                          }}
                        />
                        <select
                          className="select-input"
                          aria-label={`分支 ${idx + 1} 的条件类型`}
                          value={r.condition_kind ?? 'keyword'}
                          onChange={(e) => {
                            const routes = [...node.config.routes];
                            routes[idx] = { ...r, condition_kind: e.target.value as RouteConditionKind };
                            updateConfig({ routes });
                          }}
                        >
                          <option value="keyword">关键词 (| 分隔)</option>
                          <option value="exit_code">退出码 (==0 / !=0)</option>
                          <option value="regex">正则匹配 (Regex)</option>
                          <option value="json_field">JSON 结构判断</option>
                        </select>
                      </div>
                      {handleDraft?.index === idx && handleDraft.invalid && (
                        <span role="alert" className="count-meta">请输入非空且不重复的分支标识。</span>
                      )}
                      <div style={{ display: 'flex', gap: 6 }}>
                        <input
                          className="text-input"
                          style={{ flex: 1 }}
                          aria-label={`分支 ${idx + 1} 的关键词`}
                          value={r.keyword_pattern}
                          placeholder={
                            r.condition_kind === 'exit_code'
                              ? '==0 或 !=0'
                              : r.condition_kind === 'regex'
                                ? '例如 ERR_\\d+|FAIL'
                                : r.condition_kind === 'json_field'
                                  ? '例如 verdict==pass 或 score>=8.5'
                                  : '关键词1|关键词2'
                          }
                          onChange={(e) => {
                            const routes = [...node.config.routes];
                            routes[idx] = { ...r, keyword_pattern: e.target.value };
                            updateConfig({ routes });
                          }}
                        />
                        {node.config.routes.length > 1 && (
                          <button
                            className="btn btn-sm btn-icon btn-ghost"
                            aria-label={`删除分支 ${idx + 1}`}
                            disabled={connectedHandles.has(r.target_handle)}
                            onClick={() =>
                              updateConfig({ routes: node.config.routes.filter((_, i) => i !== idx) })
                            }
                          >
                            <Trash2 size={14} strokeWidth={1.5} />
                          </button>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>

            {supportsPromptEngineering && (
              <div className="inspector-section">
                <div className="inspect-row">
                  <h3>提示词</h3>
                  <button
                    className="btn btn-sm btn-ghost"
                    onClick={savePromptSnapshot}
                    title="快照保留系统提示词、用户模板与约束，最多 12 条"
                  >
                    <Save size={16} strokeWidth={1.5} />
                    存快照
                  </button>
                </div>
                {(isModelNode || node.kind === 'model_arena') && (
                  <InspectorTextField
                    label="系统提示词"
                    variables={variables}
                    value={node.config.system_prompt}
                    placeholder="设置角色、目标和边界"
                    onChange={(system_prompt) => updateConfig({ system_prompt })}
                  />
                )}
                <InspectorTextField
                  label="用户模板"
                  variables={variables}
                  rows={5}
                  value={node.config.user_template}
                  placeholder="输入 {{ 插入上游变量"
                  onChange={(user_template) => updateConfig({ user_template })}
                />
                <button className="btn" onClick={handleCompilePreview} disabled={previewing}>
                  <Eye size={16} strokeWidth={1.5} />
                  {previewing ? '正在生成预览…' : '预览完整提示词'}
                </button>
                {previewErr && (
                  <span role="alert" className="inspect-warning">
                    {previewErr}
                  </span>
                )}
                {previewResult && (
                  <div className="output-box">
                    <div className="count-meta">
                      示例输入 · 约 {previewResult.estimated_tokens.toLocaleString()} token
                    </div>
                    {previewResult.system_prompt && (
                      <>
                        <h4>系统提示词</h4>
                        <div>{previewResult.system_prompt}</div>
                      </>
                    )}
                    <h4>用户提示词</h4>
                    <div>{previewResult.user_prompt}</div>
                  </div>
                )}
              </div>
            )}

            {supportsPromptEngineering && (
              <Fold title={isModelNode ? '模板与快照' : '提示词快照'} note={snapshots.length + ' 个快照'}>
                {isModelNode && (
                  <div className="field">
                    <label>
                      <span>模板 · {presets.length}</span>
                      <div style={{ display: 'flex', gap: 4 }}>
                        <button className="btn btn-sm btn-ghost" onClick={onOpenPromptLibrary}>
                          浏览全部
                        </button>
                        <button
                          className="btn btn-sm btn-ghost"
                          onClick={handleSaveGlobalPreset}
                          disabled={presetSaving}
                        >
                          <BookmarkPlus size={16} strokeWidth={1.5} />
                          <span>{presetSavedTip ? '已存库' : '存为模板'}</span>
                        </button>
                      </div>
                    </label>
                    <select
                      className="select-input"
                      aria-label="应用模板"
                      value=""
                      onChange={(e) => {
                        const preset = presets.find((p) => p.id === e.target.value);
                        if (preset) {
                          onUpdateNode({
                            ...node,
                            domain_tag: preset.domain_tag || node.domain_tag,
                            config: {
                              ...node.config,
                              system_prompt: preset.system_prompt,
                              user_template: preset.user_template,
                              guardrails: [...(preset.guardrails ?? [])],
                              output_schema: preset.output_schema ?? node.config.output_schema,
                              context_dialect: preset.context_dialect,
                            },
                          });
                        }
                      }}
                    >
                      <option value="">应用模板</option>
                      {presets.map((p) => (
                        <option key={p.id} value={p.id}>
                          [{p.category}] {p.name}
                        </option>
                      ))}
                    </select>
                  </div>
                )}
                {presetError && (
                  <span role="alert" className="inspect-warning">
                    {presetError}
                  </span>
                )}
                {snapshots.length > 0 ? (
                  <div className="field">
                    <label>
                      <span>
                        <History size={16} strokeWidth={1.5} /> 近期快照
                      </span>
                    </label>
                    {snapshots.map((snap) => (
                      <details className="inspect-snapshot" key={snap.version + snap.created_at}>
                        <summary title={snap.label}>{snap.label}</summary>
                        <SnapshotPreview snapshot={snap} node={node} />
                        <button
                          className="btn btn-sm"
                          onClick={() =>
                            updateConfig({
                              system_prompt: snap.system_prompt,
                              user_template: snap.user_template,
                              guardrails: snap.guardrails ?? guardrails,
                            })
                          }
                        >
                          恢复快照
                        </button>
                      </details>
                    ))}
                  </div>
                ) : (
                  <p className="inspect-help">保存快照后，可以在这里预览并恢复提示词。</p>
                )}
              </Fold>
            )}

            {isModelNode && (
              <Fold title="约束与示例" note={guardrails.length + ' 条约束 · ' + fewShots.length + ' 个示例'}>
                <div className="field">
                  <label>输出约束</label>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                    {guardrails.map((g, idx) => (
                      <div key={idx} style={{ display: 'flex', gap: 8 }}>
                        <input
                          className="text-input"
                          style={{ flex: 1, height: 32 }}
                          aria-label={`约束 ${idx + 1}`}
                          value={g}
                          onChange={(e) => {
                            const next = [...guardrails];
                            next[idx] = e.target.value;
                            updateConfig({ guardrails: next });
                          }}
                        />
                        <button
                          className="btn btn-sm btn-icon btn-ghost"
                          onClick={() =>
                            updateConfig({
                              guardrails: guardrails.filter((_, i) => i !== idx),
                            })
                          }
                          aria-label="删除约束"
                        >
                          <Trash2 size={16} strokeWidth={1.5} />
                        </button>
                      </div>
                    ))}
                    <div style={{ display: 'flex', gap: 8 }}>
                      <input
                        className="text-input"
                        style={{ flex: 1, height: 32 }}
                        placeholder="输入约束后按回车"
                        value={newGuardrail}
                        onChange={(e) => setNewGuardrail(e.target.value)}
                        onKeyDown={(e) => {
                          if (!isComposingKey(e.nativeEvent) && e.key === 'Enter' && !e.repeat && newGuardrail.trim()) {
                            e.preventDefault();
                            updateConfig({ guardrails: [...guardrails, newGuardrail.trim()] });
                            setNewGuardrail('');
                          }
                        }}
                      />
                      <button
                        className="btn btn-sm btn-icon"
                        onClick={() => {
                          if (newGuardrail.trim()) {
                            updateConfig({ guardrails: [...guardrails, newGuardrail.trim()] });
                            setNewGuardrail('');
                          }
                        }}
                        aria-label="添加约束"
                      >
                        <Plus size={16} strokeWidth={1.5} />
                      </button>
                    </div>
                  </div>
                </div>
                <div className="field">
                  <label>
                    <span>输入输出示例 · {fewShots.length}</span>
                    <button
                      className="btn btn-sm btn-ghost"
                      onClick={() =>
                        updateConfig({
                          few_shot_examples: [...fewShots, { input: '', output: '' }],
                        })
                      }
                    >
                      <Plus size={16} strokeWidth={1.5} />
                      <span>添加</span>
                    </button>
                  </label>
                  {fewShots.map((ex, idx) => (
                    <div key={idx} className="surface-card" style={{ padding: 12, gap: 8 }}>
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                        <span className="count-meta">示例 #{idx + 1}</span>
                        <button
                          className="btn btn-sm btn-ghost"
                          onClick={() =>
                            updateConfig({
                              few_shot_examples: fewShots.filter((_, i) => i !== idx),
                            })
                          }
                        >
                          删除
                        </button>
                      </div>
                      <input
                        className="text-input"
                        style={{ height: 32 }}
                        placeholder="输入示例"
                        value={ex.input}
                        onChange={(e) => {
                          const next = [...fewShots];
                          next[idx] = { ...ex, input: e.target.value };
                          updateConfig({ few_shot_examples: next });
                        }}
                      />
                      <textarea
                        className="textarea-input"
                        rows={2}
                        placeholder="期望输出"
                        value={ex.output}
                        onChange={(e) => {
                          const next = [...fewShots];
                          next[idx] = { ...ex, output: e.target.value };
                          updateConfig({ few_shot_examples: next });
                        }}
                      />
                    </div>
                  ))}
                </div>

                <div className="field">
                  <label>输出格式（JSON Schema）</label>
                  <textarea
                    aria-label="输出格式（JSON Schema）"
                    className="textarea-input"
                    rows={3}
                    placeholder='可选，例如 {"status": "ok"}'
                    value={node.config.output_schema ?? ''}
                    onChange={(e) => updateConfig({ output_schema: e.target.value || null })}
                  />
                </div>
              </Fold>
            )}
            <Fold title="高级设置" note={node.domain_tag}>
              <div className="field">
                <label>领域标签</label>
                <input
                  aria-label="领域标签"
                  className="text-input"
                  list="domain-tag-suggestions"
                  value={node.domain_tag}
                  placeholder="frontend / backend / paper"
                  onChange={(e) => onUpdateNode({ ...node, domain_tag: e.target.value })}
                />
                <datalist id="domain-tag-suggestions">
                  {DOMAIN_SUGGESTIONS.map((d) => (
                    <option key={d} value={d} />
                  ))}
                </datalist>
              </div>
              {isModelNode && (
                <>
                  <div className="field">
                    <label>采样温度</label>
                    <input
                      aria-label="采样温度"
                      className="text-input tabular"
                      type="number"
                      step="0.1"
                      min="0"
                      max="2"
                      value={node.config.temperature ?? 0.3}
                      onChange={(e) => updateConfig({ temperature: parseFloat(e.target.value) || 0 })}
                    />
                  </div>
                  <div className="field-row">
                    <div className="field">
                      <label>备用接入源</label>
                      <select
                        aria-label="备用接入源"
                        className="select-input"
                        value={node.config.fallback_provider_id ?? ''}
                        onChange={(e) => updateConfig({ fallback_provider_id: e.target.value || null })}
                      >
                        <option value="">不启用备用</option>
                        {providers.map((p) => (
                          <option key={p.id} value={p.id} disabled={node.kind === 'critic_gate' && p.kind === 'agent_desktop'}>
                            {p.name}
                            {node.kind === 'critic_gate' && p.kind === 'agent_desktop' && '（不支持自动审稿）'}
                          </option>
                        ))}
                      </select>
                    </div>
                    <div className="field">
                      <label>备用模型</label>
                      <input
                        aria-label="备用模型"
                        className="text-input"
                        value={node.config.fallback_model ?? ''}
                        onChange={(e) => updateConfig({ fallback_model: e.target.value || null })}
                        placeholder="可选"
                      />
                    </div>
                  </div>
                </>
              )}
              {supportsPromptEngineering && (
                <div className="field">
                  <label>上游内容格式</label>
                  <select
                    aria-label="上游内容格式"
                    className="select-input"
                    value={node.config.context_dialect}
                    onChange={(e) => updateConfig({ context_dialect: e.target.value as ContextDialect })}
                  >
                    <option value="markdown">Markdown</option>
                    <option value="claude_xml">Claude XML</option>
                    <option value="gpt_json">GPT JSON</option>
                    <option value="gemini_long_context">Gemini 长文区块</option>
                  </select>
                </div>
              )}
              <code className="inspect-help">节点 ID　{node.id}</code>
            </Fold>
          </>
        ) : (
          <>
            {runState?.status === 'waiting_human' && activeRunId && (
              <div className="hitl-card">
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    gap: 8,
                    fontWeight: 500,
                    color: 'var(--text-primary)',
                  }}
                >
                  <span className="status-dot dot-warn" />
                  <span>
                    {isBudgetPause
                      ? '单次运行预算熔断已挂起'
                      : gitDiff
                        ? 'Git 沙盒代码变更等待审核'
                        : isArena
                          ? '请选择竞技场胜出方案'
                          : desktopHandoff
                            ? '等待桌面端结果'
                            : '人工检查点等待审阅'}
                  </span>
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-secondary)', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
                  {parentRunId
                    ? `请在父工作流的运行历史中打开 ${parentRunId.slice(0, 8)}，从对应子流节点继续审批。`
                    : (typeof review?.instructions === 'string' && review.instructions) ||
                      (desktopHandoff && '请粘贴桌面端的实际结果，确认后继续执行下游节点。') ||
                      (node.kind === 'critic_gate' && runState.review_feedback) ||
                      (isArena ? '对比各候选结果，采纳后继续运行。' : node.config.hitl_instructions) ||
                      '核对产物内容，可直接编辑或附带批注放行，也可定点打回上游重跑。'}
                </div>
                {!parentRunId && gitDiff && (
                  <div className="git-diff-card">
                    <div className="git-diff-head">
                      <span>
                        <GitBranch size={14} strokeWidth={1.6} /> {gitDiff.branch_name}
                      </span>
                      <span className="count-meta">{gitDiff.changed_files.length} 个变更文件</span>
                    </div>
                    {gitDiff.workspace_was_dirty && (
                      <div className="git-diff-warn">
                        <ShieldAlert size={14} strokeWidth={1.6} /> 主工作区有未提交的改动。如果补丁与现有内容冲突，Baton 会保留沙盒。
                      </div>
                    )}
                    {gitDiff.changed_files.length > 0 && (
                      <div className="git-diff-files">
                        {gitDiff.changed_files.map((f, i) => (
                          <code key={i}>{f}</code>
                        ))}
                      </div>
                    )}
                    <pre className="git-diff-pre">
                      {(gitDiff.unified_diff || '(沙盒中无文件变更)').split('\n').map((line, i) => {
                        const cls = line.startsWith('+++') || line.startsWith('---') || line.startsWith('diff --git')
                          ? 'diff-line-file'
                          : line.startsWith('@@')
                            ? 'diff-line-hunk'
                            : line.startsWith('+')
                              ? 'diff-line-add'
                              : line.startsWith('-')
                                ? 'diff-line-del'
                                : '';
                        return (
                          <span key={i} className={cls}>{line}</span>
                        );
                      })}
                    </pre>
                  </div>
                )}
                {!parentRunId &&
                  (isBudgetPause ? (
                    <>
                      <div className="field">
                        <label htmlFor="budget-bump-input">追加本次运行预算（美元）</label>
                        <input
                          id="budget-bump-input"
                          className="text-input tabular"
                          type="number"
                          min="0.1"
                          step="any"
                          aria-invalid={!validBudgetBump}
                          value={budgetBump}
                          onChange={(e) => setBudgetBump(e.target.value)}
                        />
                        {!validBudgetBump && <span role="alert">追加金额不能低于 0.10 美元。</span>}
                      </div>
                      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
                        <button
                          className="btn btn-primary"
                          style={{ flex: 1 }}
                          disabled={!validBudgetBump}
                          onClick={() =>
                            onResumeHitl(
                              node.id,
                              'approve',
                              undefined,
                              undefined,
                              null,
                              Number(budgetBump)
                            )
                          }
                        >
                          <Check size={16} strokeWidth={1.5} />
                          <span>提高预算并继续</span>
                        </button>
                        <button
                          className="btn btn-danger"
                          onClick={() => onResumeHitl(node.id, 'reject_and_discard')}
                        >
                          <XCircle size={16} strokeWidth={1.5} />
                          <span>停止运行</span>
                        </button>
                      </div>
                    </>
                  ) : isArena ? (
                    <button className="btn btn-primary" onClick={() => onOpenArtifactViewer(node.id)}>
                      对比并选择方案
                    </button>
                  ) : (
                    <>
                      <InspectorTextField
                        label={desktopHandoff ? '桌面端输出' : '审阅草稿（可直接编辑后放行）'}
                        placeholder={desktopHandoff ? '在此粘贴桌面端的实际结果' : undefined}
                        rows={8}
                        value={hitlDraft}
                        onChange={(text) => {
                          reviewDraft.current = { key: reviewKey, text, feedback: hitlFeedback };
                          setHitlDraft(text);
                        }}
                      />
                      {!desktopHandoff && (
                        <>
                          <input
                            aria-label="打回修订意见"
                            className="text-input"
                            placeholder="审阅批注或修改意见（放行时自动注入下游；打回时传给目标节点）"
                            value={hitlFeedback}
                            onChange={(e) => {
                              reviewDraft.current = { key: reviewKey, text: hitlDraft, feedback: e.target.value };
                              setHitlFeedback(e.target.value);
                            }}
                          />
                          {reviewTargets.length > 0 && (
                            <div className="field">
                              <label htmlFor="hitl-reject-target">定点打回目标节点</label>
                              <select
                                id="hitl-reject-target"
                                aria-label="定点打回目标节点"
                                className="select-input"
                                value={rejectTargetId}
                                onChange={(e) => setRejectTargetId(e.target.value)}
                              >
                                <option value="">直接上游节点（默认）</option>
                                {reviewTargets.map((u) => (
                                  <option key={u.id} value={u.id}>
                                    {u.label} ({u.id})
                                  </option>
                                ))}
                              </select>
                            </div>
                          )}
                        </>
                      )}
                      {(runState.history?.length ?? 0) >= 2 && (
                        <button
                          className="btn btn-sm btn-ghost"
                          onClick={() => onOpenArtifactViewer(node.id)}
                        >
                          <History size={15} strokeWidth={1.5} />
                          <span>对比历史尝试（{runState.history!.length} 轮）</span>
                        </button>
                      )}
                      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
                        <button
                          className="btn btn-primary"
                          style={{ flex: 1 }}
                          disabled={desktopHandoff && !hitlDraft.trim()}
                          onClick={() => {
                            const note = hitlFeedback.trim();
                            if (note) {
                              onResumeHitl(node.id, 'approve', hitlDraft, note);
                            } else {
                              onResumeHitl(node.id, 'approve', hitlDraft);
                            }
                          }}
                        >
                          <Check size={16} strokeWidth={1.5} />
                          <span>{gitDiff ? '通过并应用到主工作区' : '确认放行'}</span>
                        </button>
                        {!desktopHandoff && (reviewTargets.length > 0 || review?.waiting_node_id) && (
                          <button
                            className="btn"
                            onClick={() =>
                              onResumeHitl(
                                node.id,
                                'reject_and_revise',
                                undefined,
                                hitlFeedback || '请结合上游实测数据修订',
                                rejectTargetId || null
                              )
                            }
                          >
                            <RotateCcw size={16} strokeWidth={1.5} />
                            <span>打回上游</span>
                          </button>
                        )}
                        {(gitDiff || review?.repair_circuit_breaker) && (
                          <button
                            className="btn btn-danger"
                            onClick={() =>
                              onResumeHitl(
                                node.id,
                                'reject_and_discard',
                                undefined,
                                hitlFeedback || '拒绝并回滚沙盒变更'
                              )
                            }
                          >
                            <XCircle size={16} strokeWidth={1.5} />
                            <span>拒绝并回滚</span>
                          </button>
                        )}
                      </div>
                    </>
                  ))}
              </div>
            )}
            {runState?.error && (
              <div className="output-box inspect-warning" role="alert">
                {runState.error}
              </div>
            )}
            {runState?.output?.usage && (
              <div className="inspect-usage">
                <span>{runState.output.model_used || nodeTypes[node.kind]}</span>
                <span>
                  {runState.output.usage.total_tokens.toLocaleString()} token ·{' '}
                  {runState.output.usage.latency_ms.toLocaleString()} ms · $
                  {runState.output.usage.estimated_cost_usd.toFixed(4)}
                </span>
              </div>
            )}
            <div className="field">
              <div className="inspect-row">
                <h3>{showRenderedPrompt ? '本轮提示词' : '节点产出'}</h3>
                <div className="inspect-actions">
                  {runState?.rendered_prompt && (
                    <button className="btn btn-sm btn-ghost" onClick={() => setShowRenderedPrompt((v) => !v)}>
                      {showRenderedPrompt ? '查看产出' : '查看提示词'}
                    </button>
                  )}
                  {(runState?.output || runState?.streaming_text) && (
                    <button
                      className="inspect-icon"
                      title="全屏阅读与版本对比"
                      aria-label="全屏阅读与版本对比"
                      onClick={() => onOpenArtifactViewer(node.id)}
                    >
                      <Maximize2 size={16} strokeWidth={1.5} />
                    </button>
                  )}
                </div>
              </div>
              <div className="output-box">
                {showRenderedPrompt
                  ? runState?.rendered_prompt
                  : runState?.streaming_text ||
                    runState?.output?.content ||
                    (runState?.status === 'running'
                      ? '正在等待输出…'
                      : runState?.status === 'skipped'
                        ? '本次运行跳过了此节点。'
                        : '暂无输出。')}
              </div>
            </div>
            {runState?.output?.cache_key && (
              <code className="inspect-help" title={runState.output.cache_key}>
                缓存标识　{runState.output.cache_key.slice(0, 20)}
              </code>
            )}
          </>
        )}
      </div>
      {tab === 'config' && (
        <div className="inspect-footer">
          {cacheable ? (
            <label title="复用相同输入和配置的结果。">
              <input
                type="checkbox"
                checked={node.config.enable_cache}
                onChange={(e) => updateConfig({ enable_cache: e.target.checked })}
              />
              缓存
            </label>
          ) : (
            <span
              className="inspect-help"
              title={node.kind === 'subflow' ? '子流内部节点可独立使用缓存。' : '此步骤始终重新执行。'}
            >
              实时执行
            </span>
          )}
          <button
            className="btn btn-sm btn-ghost"
            disabled={locked}
            onClick={() => onRunSingle(node.id, true)}
            title="忽略缓存，只运行当前节点"
          >
            强制单跑
          </button>
          <button
            className="btn btn-sm"
            disabled={locked}
            onClick={() => onRunFromHere(node.id)}
            title="从当前节点开始，继续运行下游节点"
          >
            <Play size={16} strokeWidth={1.5} />
            从此续跑
          </button>
          <button
            className="inspect-icon inspect-remove"
            onClick={() => onDeleteNode(node.id)}
            title="删除节点"
            aria-label="删除节点"
          >
            <Trash2 size={16} strokeWidth={1.5} />
          </button>
        </div>
      )}
    </aside>
  );
};
