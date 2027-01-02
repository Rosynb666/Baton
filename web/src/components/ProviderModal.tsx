import { BatonModal } from './BatonModal';
import React, { useState } from 'react';
import { Activity, Check, Monitor, Plus, Save, Terminal, Trash2 } from 'lucide-react';
import { api } from '../api';
import { formatCliArgs, parseCliArgs } from '../utils/agent';
import type { InstalledDesktopApp, ProviderConfig, ProviderKind, ProviderTestResponse } from '../types';

interface ProviderModalProps {
  providers: ProviderConfig[];
  desktopApps?: InstalledDesktopApp[];
  onClose: () => void;
  onSaveProvider: (provider: ProviderConfig) => Promise<void>;
  onDeleteProvider: (id: string) => Promise<void>;
}

const isLocalAgent = (kind: ProviderKind) => kind === 'agent_cli' || kind === 'agent_desktop';
const apiKeyPlaceholders = {
  openai_compatible: '${OPENAI_API_KEY}',
  anthropic: '${ANTHROPIC_API_KEY}',
  gemini: '${GEMINI_API_KEY}',
};

export const ProviderModal: React.FC<ProviderModalProps> = ({
  providers,
  desktopApps = [],
  onClose,
  onSaveProvider,
  onDeleteProvider,
}) => {
  const [drafts, setDrafts] = useState<ProviderConfig[]>(providers);
  const [activeId, setActiveId] = useState(providers[0]?.id ?? '');
  const [message, setMessage] = useState('');
  const [saved, setSaved] = useState(false);
  const [savingId, setSavingId] = useState<string | null>(null);
  const [testingId, setTestingId] = useState<string | null>(null);
  const [testResults, setTestResults] = useState<Record<string, ProviderTestResponse>>({});

  // Store free-form input separately so incomplete quotes survive a switch between drafts.
  const [argDrafts, setArgDrafts] = useState<Record<string, string>>({});
  const argumentText = (p: ProviderConfig) => argDrafts[p.id] ?? formatCliArgs(p.cli_args_template);
  // Keep the exact text while the user is typing, including when an IME is composing it.
  const [modelListDrafts, setModelListDrafts] = useState<Record<string, string>>({});
  const modelListText = (p: ProviderConfig) => modelListDrafts[p.id] ?? p.default_models.join(',');
  const normalized = (provider: ProviderConfig) => ({
    ...provider,
    default_models: (modelListDrafts[provider.id]?.split(/[,，]/) ?? provider.default_models)
      .map((model) => model.trim()).filter(Boolean),
    cli_args_template: provider.kind === 'agent_cli'
      ? parseCliArgs(argumentText(provider))
      : provider.cli_args_template ?? [],
  });

  const handleTest = async (p: ProviderConfig) => {
    setTestingId(p.id);
    setMessage('');
    setSaved(false);
    try {
      const res = await api.testProvider(normalized(p));
      setTestResults((prev) => ({ ...prev, [p.id]: res }));
    } catch (e) {
      setTestResults((prev) => ({
        ...prev,
        [p.id]: { ok: false, latency_ms: 0, discovered_models: [], message: String(e) },
      }));
    } finally {
      setTestingId(null);
    }
  };

  const updateDraft = (idx: number, patch: Partial<ProviderConfig>) => {
    setSaved(false);
    setMessage('');
    const id = drafts[idx].id;
    setTestResults((prev) => {
      if (!prev[id]) return prev;
      const next = { ...prev };
      delete next[id];
      return next;
    });
    setDrafts((prev) => prev.map((item, i) => (i === idx ? { ...item, ...patch } : item)));
  };

  const updateModelList = (idx: number, text: string) => {
    const id = drafts[idx].id;
    setModelListDrafts((prev) => ({ ...prev, [id]: text }));
    updateDraft(idx, {});
  };

  const useDiscoveredModels = (idx: number) => {
    const id = drafts[idx].id;
    const models = testResults[id].discovered_models.slice(0, 30);
    setModelListDrafts((prev) => {
      const next = { ...prev };
      delete next[id];
      return next;
    });
    updateDraft(idx, { default_models: models });
  };

  const addNewRelay = () => {
    const id = `relay-${Date.now().toString(36)}`;
    setActiveId(id);
    setSaved(false);
    setMessage('');
    setDrafts((prev) => [
      ...prev,
      {
        id,
        name: '自定义中转站',
        kind: 'openai_compatible',
        base_url: 'https://your-relay-domain.com/v1',
        api_key: '',
        default_models: [
          'claude-opus-5.6',
          'claude-opus-5.5',
          'gpt-6.3-astra',
          'gpt-6.2-sol',
          'gemini-neon',
          'gemini-carbon',
          'deepseek-reasoner',
        ],
        extra_headers: {},
        cli_command: null,
        cli_args_template: [],
        enabled: true,
      },
    ]);
  };

  const addNewAgentCli = () => {
    const id = `cli-custom-${Date.now().toString(36)}`;
    setActiveId(id);
    setSaved(false);
    setMessage('');
    setDrafts((prev) => [
      ...prev,
      {
        id,
        name: '自定义 Agent CLI',
        kind: 'agent_cli',
        base_url: 'cli://custom',
        api_key: '',
        default_models: ['custom-agent'],
        extra_headers: {},
        cli_command: 'claude',
        cli_args_template: ['-p', '{{prompt}}'],
        enabled: true,
      },
    ]);
  };

  const addNewAgentDesktop = () => {
    const id = `desktop-custom-${Date.now().toString(36)}`;
    const suggested = desktopApps.find((d) => d.is_ai_agent);
    setActiveId(id);
    setSaved(false);
    setMessage('');
    setDrafts((prev) => [
      ...prev,
      {
        id,
        name: suggested ? `Agent Desktop · ${suggested.name}` : '自定义 Agent Desktop (桌面端)',
        kind: 'agent_desktop',
        base_url: `desktop://${suggested?.name ?? 'DeepSeek Harness'}`,
        api_key: '',
        default_models: ['desktop-agent'],
        extra_headers: {},
        cli_command: null,
        cli_args_template: [],
        desktop_app: suggested?.path ?? 'DeepSeek Harness',
        enabled: true,
      },
    ]);
  };

  const handleSave = async (provider: ProviderConfig) => {
    setSavingId(provider.id);
    setMessage('');
    setSaved(false);
    try {
      await onSaveProvider(normalized(provider));
      setSaved(true);
    } catch (e) {
      setMessage((e as Error).message);
    } finally {
      setSavingId(null);
    }
  };

  const busy = savingId !== null || testingId !== null;
  const remove = async (p: ProviderConfig) => {
    const persisted = providers.some((item) => item.id === p.id);
    if (persisted && !window.confirm(`删除接入源“${p.name}”？使用它的节点需要重新配置。`)) return;
    setSavingId(p.id);
    setMessage('');
    setSaved(false);
    try {
      if (persisted) await onDeleteProvider(p.id);
      const remaining = drafts.filter((item) => item.id !== p.id);
      setDrafts(remaining);
      setActiveId(remaining[0]?.id ?? '');
    } catch (e) {
      setMessage((e as Error).message);
    } finally {
      setSavingId(null);
    }
  };

  return (
    <BatonModal
      variant="provider"
      title="模型接入源"
      subtitle="配置 API、中转站或本机 Agent。"
      onClose={onClose}
      busy={savingId !== null}
      actions={
        <>
          <button className="btn btn-sm" disabled={busy} onClick={addNewAgentDesktop}>
            <Monitor size={16} strokeWidth={1.5} />
            <span>新增桌面端</span>
          </button>
          <button className="btn btn-sm" disabled={busy} onClick={addNewAgentCli}>
            <Terminal size={16} strokeWidth={1.5} />
            <span>新增 CLI</span>
          </button>
          <button className="btn btn-sm btn-primary" disabled={busy} onClick={addNewRelay}>
            <Plus size={16} strokeWidth={1.5} />
            <span>新增中转站</span>
          </button>
        </>
      }
    >
      <div className="modal-body">
        {drafts.length > 0 ? (
          <div className="field">
            <label htmlFor="active-provider">选择接入源（{drafts.length}）</label>
            <select
              id="active-provider"
              className="select-input"
              value={activeId}
              disabled={busy}
              onChange={(e) => {
                setActiveId(e.target.value);
                setMessage('');
                setSaved(false);
              }}
            >
              {drafts.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name} · {p.id}
                </option>
              ))}
            </select>
          </div>
        ) : (
          <p className="count-meta">还没有接入源，请先添加。</p>
        )}
        {drafts.map(
          (p, idx) =>
            p.id === activeId && (
              <fieldset key={p.id} className="surface-card" disabled={busy}>
                <div className="field-row">
                  <div className="field">
                    <label htmlFor="provider-field-0">名称</label>
                    <input
                      id="provider-field-0"
                      className="text-input"
                      value={p.name}
                      onChange={(e) => updateDraft(idx, { name: e.target.value })}
                    />
                  </div>
                  <div className="field">
                    <label htmlFor="provider-field-1">协议类型</label>
                    <select
                      id="provider-field-1"
                      className="select-input"
                      value={p.kind}
                      disabled={p.id === 'mock-demo'}
                      onChange={(e) => updateDraft(idx, { kind: e.target.value as ProviderKind })}
                    >
                      <option value="openai_compatible">OpenAI 兼容 / 中转站</option>
                      <option value="anthropic">Anthropic 原生</option>
                      <option value="gemini">Google Gemini 原生</option>
                      <option value="agent_cli">本机 Agent CLI (终端)</option>
                      <option value="agent_desktop">本机 Agent Desktop (桌面端)</option>
                      <option value="mock">Mock Demo</option>
                    </select>
                  </div>
                </div>

                {p.kind === 'agent_desktop' ? (
                  <div className="field">
                    <label htmlFor="provider-desktop-app">
                      桌面端应用名称或可执行路径 (.app / .exe / .lnk，如 DeepSeek Harness / Antigravity / Claude / Codex)
                    </label>
                    <input
                      id="provider-desktop-app"
                      className="text-input"
                      list="provider-installed-desktop-apps"
                      placeholder="DeepSeek Harness、C:\...\DeepSeek Harness.exe 或 /Applications/DeepSeek Harness.app"
                      value={p.desktop_app ?? ''}
                      onChange={(e) =>
                        updateDraft(idx, {
                          desktop_app: e.target.value,
                          base_url: `desktop://${e.target.value}`,
                        })
                      }
                    />
                    <span className="count-meta">桌面应用打开后，请将结果粘贴回待审阅的节点再继续。</span>
                    <datalist id="provider-installed-desktop-apps">
                      {desktopApps.map((app) => (
                        <option key={app.path} value={app.path}>
                          {app.name}
                        </option>
                      ))}
                    </datalist>
                  </div>
                ) : p.kind === 'agent_cli' ? (
                  <div className="field-row">
                    <div className="field">
                      <label htmlFor="provider-field-2">启动命令</label>
                      <input
                        id="provider-field-2"
                        className="text-input"
                        value={p.cli_command ?? ''}
                        onChange={(e) => updateDraft(idx, { cli_command: e.target.value })}
                      />
                    </div>
                    <div className="field">
                      <label htmlFor="provider-field-3">
                        参数模板（可用 {'{{prompt}}'} 与 {'{{model}}'}）
                      </label>
                      <input
                        id="provider-field-3"
                        className="text-input"
                        value={argumentText(p)}
                        aria-describedby="cli-args-help"
                        onChange={(e) => {
                          const value = e.target.value;
                          setArgDrafts((prev) => ({ ...prev, [p.id]: value }));
                          updateDraft(idx, {});
                        }}
                      />
                      <span id="cli-args-help" className="count-meta">
                        含空格的参数请用引号包围，例如 "C:\工作 目录"。
                        {!argumentText(p).includes('{{model}}') &&
                          ' 未使用 {{model}}，实际模型由 CLI 配置或固定参数决定。'}
                      </span>
                    </div>
                  </div>
                ) : (
                  p.kind !== 'mock' && (
                    <div className="field-row">
                      <div className="field">
                        <label htmlFor="provider-field-4">Base URL</label>
                        <input
                          id="provider-field-4"
                          className="text-input"
                          value={p.base_url}
                          onChange={(e) => updateDraft(idx, { base_url: e.target.value })}
                        />
                      </div>
                      <div className="field">
                        <label htmlFor="provider-field-5">API 密钥（支持 ${'{ENV_VAR}'}，优先存入系统钥匙串）</label>
                        <input
                          id="provider-field-5"
                          className="text-input"
                          type={
                            p.api_key.trim().startsWith('${') || p.api_key.includes('系统钥匙串')
                              ? 'text'
                              : 'password'
                          }
                          placeholder={'输入密钥或 ' + apiKeyPlaceholders[p.kind]}
                          aria-describedby="provider-api-key-help"
                          value={p.api_key}
                          onChange={(e) => updateDraft(idx, { api_key: e.target.value })}
                        />
                        <span id="provider-api-key-help" className="count-meta">
                          支持环境变量占位符如 {apiKeyPlaceholders[p.kind]}；明文密钥优先写入系统钥匙串，不落盘到工作流与快照。
                        </span>
                      </div>
                    </div>
                  )
                )}

                <div className="field">
                  <label htmlFor="provider-field-6">模型列表（逗号分隔）</label>
                  <input
                    id="provider-field-6"
                    className="text-input"
                    value={modelListText(p)}
                    onChange={(e) => updateModelList(idx, e.currentTarget.value)}
                  />
                </div>

                {testResults[p.id] && (
                  <div
                    className={`dialog-row callout ${testResults[p.id].ok ? 'callout-ok' : 'callout-danger'}`}
                    role="status"
                  >
                    <div>
                      <strong>
                        {isLocalAgent(p.kind)
                          ? testResults[p.id].ok
                            ? (p.kind === 'agent_cli' ? 'CLI 检查通过' : '已找到桌面应用')
                            : '本机工具检查失败'
                          : testResults[p.id].ok ? '连通正常' : '连通失败'}
                      </strong>
                      {' · '}
                      <span className="tabular">{testResults[p.id].latency_ms} ms</span>
                      {' · '}
                      {testResults[p.id].message}
                    </div>
                    {!isLocalAgent(p.kind) && p.kind !== 'mock' && testResults[p.id].ok && testResults[p.id].discovered_models.length > 0 && (
                      <button
                        className="btn btn-sm"
                        onClick={() => useDiscoveredModels(idx)}
                      >
                        <Check size={16} strokeWidth={1.5} />
                        <span>
                          同步发现的 {Math.min(30, testResults[p.id].discovered_models.length)} 个模型
                        </span>
                      </button>
                    )}
                  </div>
                )}

                {message && (
                  <p role="alert" className="callout callout-danger">
                    {message}
                  </p>
                )}
                <div className="dialog-row">
                  <span className="count-meta" role="status">
                    {saved ? '已保存' : p.enabled ? '已启用' : '已停用'}
                  </span>
                  <div className="dialog-actions">
                    <button
                      className="btn btn-sm"
                      disabled={testingId === p.id}
                      onClick={() => handleTest(p)}
                    >
                      <Activity size={16} strokeWidth={1.5} />
                      <span>
                        {testingId === p.id ? '测试中…'
                          : p.kind === 'agent_cli' ? '检查 CLI 版本'
                          : p.kind === 'agent_desktop' ? '查找桌面应用'
                          : p.kind === 'mock' ? '测试模拟接入源' : '测试并获取模型'}
                      </span>
                    </button>
                    {p.id !== 'mock-demo' && (
                      <button className="btn btn-sm btn-danger" onClick={() => remove(p)}>
                        <Trash2 size={16} strokeWidth={1.5} />
                        <span>删除</span>
                      </button>
                    )}
                    <button
                      className="btn btn-sm btn-primary"
                      disabled={savingId === p.id}
                      onClick={() => handleSave(p)}
                    >
                      <Save size={16} strokeWidth={1.5} />
                      <span>{savingId === p.id ? '保存中' : '保存配置'}</span>
                    </button>
                  </div>
                </div>
              </fieldset>
            )
        )}
      </div>
    </BatonModal>
  );
};
