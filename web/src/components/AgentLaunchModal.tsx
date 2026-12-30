import { agentActionFailed } from '../utils/agent';
import { BatonModal } from './BatonModal';
import React, { useMemo, useState } from 'react';
import { Check, Copy, Monitor, Play, Terminal } from 'lucide-react';
import type {
  AgentCliStatus,
  AgentHarnessKind,
  AgentLaunchMode,
  InstalledDesktopApp,
  LaunchAgentRequest,
  LaunchAgentResponse,
  ModelRoutingProfile,
} from '../types';

interface AgentLaunchModalProps {
  agents: AgentCliStatus[];
  desktopApps?: InstalledDesktopApp[];
  profiles: ModelRoutingProfile[];
  workflowName: string;
  onClose: () => void;
  onLaunch: (request: LaunchAgentRequest) => Promise<LaunchAgentResponse>;
}

const SURFACE_LABEL: Record<string, string> = {
  cli: '仅终端 CLI',
  desktop: '仅桌面端',
  cli_and_desktop: 'CLI + 桌面端',
};

export const AgentLaunchModal: React.FC<AgentLaunchModalProps> = ({
  agents,
  desktopApps = [],
  profiles,
  workflowName,
  onClose,
  onLaunch,
}) => {
  const [selectedAgent, setSelectedAgent] = useState<AgentHarnessKind>('antigravity');
  const [launchMode, setLaunchMode] = useState<AgentLaunchMode>('auto');
  const [desktopApp, setDesktopApp] = useState('');
  const [profileId, setProfileId] = useState<string>(profiles[0]?.id ?? '');
  const [workspaceDir, setWorkspaceDir] = useState('');
  const [customCommand, setCustomCommand] = useState('');
  const [action, setAction] = useState<'export' | 'launch' | null>(null);
  const busy = action !== null;
  const [result, setResult] = useState<LaunchAgentResponse | null>(null);
  const [copied, setCopied] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const activeInfo = useMemo(
    () => agents.find((a) => a.kind === selectedAgent) ?? null,
    [agents, selectedAgent]
  );

  const isDesktopOnly =
    activeInfo?.surface === 'desktop' ||
    selectedAgent === 'deepseek_harness' ||
    selectedAgent === 'custom_desktop';
  const isCliOnly = activeInfo?.surface === 'cli' || selectedAgent === 'custom_cli';

  const effectiveMode: AgentLaunchMode = isDesktopOnly
    ? 'desktop'
    : isCliOnly
      ? 'cli'
      : launchMode;

  const showDesktopPicker = effectiveMode === 'desktop';
  const launchDesktop = showDesktopPicker ||
    (effectiveMode === 'auto' && !activeInfo?.cli_installed && activeInfo?.desktop_installed);
  const failed = result && agentActionFailed(result);

  const resetResult = () => {
    setResult(null);
    setErr(null);
    setCopied(false);
  };

  const handleSelectAgent = (a: AgentCliStatus) => {
    if (selectedAgent === a.kind) return;
    setSelectedAgent(a.kind);
    resetResult();
    setCustomCommand('');
    setLaunchMode('auto');
    setDesktopApp(a.surface === 'desktop' ? a.desktop_app_path ?? a.desktop_app_name ?? '' : '');
  };

  const runAction = async (executeNow: boolean) => {
    if (busy) return;
    resetResult();
    if (selectedAgent === 'custom_cli' && !customCommand.trim()) {
      setErr('请填写自定义 CLI 启动命令。');
      return;
    }
    if (selectedAgent === 'custom_desktop' && !desktopApp.trim()) {
      setErr('请指定要打开的桌面应用。');
      return;
    }
    setAction(executeNow ? 'launch' : 'export');
    try {
      const resp = await onLaunch({
        agent: selectedAgent,
        routing_profile_id: profileId || null,
        workspace_dir: workspaceDir.trim() || null,
        launch_mode: effectiveMode,
        execute_now: executeNow,
        ...(selectedAgent === 'custom_cli' && { custom_command: customCommand.trim() }),
        ...(showDesktopPicker && desktopApp.trim() && { desktop_app: desktopApp.trim() }),
      });
      setResult(resp);
    } catch (e) {
      setErr((e as Error).message);
    } finally {
      setAction(null);
    }
  };

  const copyCommand = async () => {
    if (!result) return;
    try {
      await navigator.clipboard.writeText(result.launch_command);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      setErr('无法写入剪贴板，请手动复制启动命令。');
    }
  };

  const aiDesktopApps = useMemo(
    () => desktopApps.filter((d) => d.is_ai_agent),
    [desktopApps]
  );

  return (
    <BatonModal
      variant="agent"
      title="Agent 复现 (CLI + Desktop 桌面端)"
      subtitle={workflowName}
      onClose={onClose}
      busy={busy}
    >
      <div className="modal-body" onChange={resetResult}>
        <div className="agent-grid">
          {agents.map((a) => {
            const surface = a.surface ?? 'cli';
            const cliOk = a.cli_installed ?? (surface !== 'desktop' && a.installed);
            const deskOk = a.desktop_installed ?? false;
            return (
              <button
                key={a.id}
                disabled={busy}
                aria-pressed={selectedAgent === a.kind}
                className={`agent-card ${selectedAgent === a.kind ? 'active' : ''}`}
                onClick={() => handleSelectAgent(a)}
              >
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                  <span style={{ fontWeight: 500, fontSize: 13, color: 'var(--text-primary)' }}>
                    {a.name}
                  </span>
                  <span
                    style={{
                      display: 'inline-flex',
                      alignItems: 'center',
                      gap: 6,
                      fontSize: 11.5,
                      color: 'var(--text-muted)',
                      flexShrink: 0,
                    }}
                  >
                    <span className={`status-dot ${a.installed ? 'dot-ok' : ''}`} />
                    <span>{a.installed ? '可用' : '仅导出'}</span>
                  </span>
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-secondary)', lineHeight: 1.5 }}>
                  {a.description}
                </div>
                <div
                  className="count-meta"
                  style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}
                >
                  <span>{SURFACE_LABEL[surface] ?? surface}</span>
                  {surface !== 'desktop' && a.binary && (
                    <span>· CLI: {a.binary} {cliOk ? '✓' : '未检出'}</span>
                  )}
                  {surface !== 'cli' && (
                    <span>
                      · 桌面端: {a.desktop_app_name || '自定义'}{' '}
                      {deskOk ? '✓' : '未检出'}
                    </span>
                  )}
                </div>
                {(a.desktop_app_path || a.resolved_path) && (
                  <div
                    className="count-meta"
                    style={{
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                      maxWidth: '100%',
                    }}
                    title={a.desktop_app_path || a.resolved_path || ''}
                  >
                    {a.desktop_app_path || a.resolved_path}
                  </div>
                )}
              </button>
            );
          })}
        </div>

        <div className="surface-card">
          <div className="field-row">
            <div className="field">
              <label htmlFor="agentlaunch-mode">启动方式</label>
              <select
                id="agentlaunch-mode"
                className="select-input"
                disabled={busy || isDesktopOnly || isCliOnly}
                value={effectiveMode}
                onChange={(e) => {
                  const mode = e.target.value as AgentLaunchMode;
                  setLaunchMode(mode);
                  setDesktopApp(mode === 'desktop' ? activeInfo?.desktop_app_path ?? activeInfo?.desktop_app_name ?? '' : '');
                }}
              >
                {!isDesktopOnly && !isCliOnly && (
                  <option value="auto">自动选择（优先使用已安装的 CLI）</option>
                )}
                {!isDesktopOnly && <option value="cli">终端 Agent CLI</option>}
                {!isCliOnly && <option value="desktop">桌面端 Agent Desktop (.app / .exe)</option>}
              </select>
            </div>
            <div className="field">
              <label htmlFor="agentlaunch-field-0">路由策略</label>
              <select
                id="agentlaunch-field-0"
                className="select-input"
                disabled={busy}
                value={profileId}
                onChange={(e) => setProfileId(e.target.value)}
              >
                <option value="">保持当前画布节点模型不变</option>
                {profiles.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </div>
          </div>

          <div className="field-row">
            <div className="field">
              <label htmlFor="agentlaunch-field-1">复现包输出目录</label>
              <input
                id="agentlaunch-field-1"
                className="text-input"
                placeholder="留空默认 ./data/agent-bundles"
                disabled={busy}
                value={workspaceDir}
                onChange={(e) => setWorkspaceDir(e.target.value)}
              />
            </div>

            {showDesktopPicker && (
              <div className="field">
                <label htmlFor="agentlaunch-desktop-app">
                  桌面端应用名称或可执行路径 (.app / .exe / .lnk，本机已检出 {aiDesktopApps.length} 个 AI 桌面应用)
                </label>
                <input
                  id="agentlaunch-desktop-app"
                  className="text-input"
                  list="baton-installed-desktop-apps"
                  placeholder="例如：DeepSeek Harness、C:\...\DeepSeek Harness.exe 或 /Applications/DeepSeek Harness.app"
                  disabled={busy}
                  value={desktopApp}
                  onChange={(e) => setDesktopApp(e.target.value)}
                />
                <datalist id="baton-installed-desktop-apps">
                  {desktopApps.map((app) => (
                    <option key={app.path} value={app.path}>
                      {app.name}
                    </option>
                  ))}
                </datalist>
              </div>
            )}
          </div>

          {selectedAgent === 'custom_cli' && (
            <div className="field">
              <label htmlFor="agentlaunch-field-2">
                启动命令（可用 {'{{runbook}}'} 与 {'{{manifest}}'}）
              </label>
              <input
                id="agentlaunch-field-2"
                className="text-input"
                placeholder="my-agent run --plan {{runbook}} --spec {{manifest}}"
                disabled={busy}
                value={customCommand}
                onChange={(e) => setCustomCommand(e.target.value)}
              />
            </div>
          )}

          {launchDesktop && (
            <div className="callout" style={{ fontSize: 12 }}>
              启动桌面端时会打开应用并尝试复制提示词。请在应用中粘贴，或打开 <code>PROMPT.txt</code> 查看。仅生成复现包不会启动应用或改动剪贴板。
            </div>
          )}

          <div className="dialog-row">
            <span className="count-meta">生成复现包会保存当前工作流。</span>
            <div className="dialog-actions">
              <button className="btn" disabled={busy} onClick={() => runAction(false)}>
                <Terminal size={16} strokeWidth={1.5} />
                <span>{action === 'export' ? '生成中…' : '仅生成复现包'}</span>
              </button>
              <button className="btn btn-primary" disabled={busy} onClick={() => runAction(true)}>
                {launchDesktop ? (
                  <Monitor size={16} strokeWidth={1.5} />
                ) : (
                  <Play size={16} strokeWidth={1.5} />
                )}
                <span>
                  {action === 'launch'
                    ? '拉起中…'
                    : launchDesktop
                      ? '启动桌面端 Agent'
                      : effectiveMode === 'auto' && !activeInfo?.cli_installed
                        ? '启动本机 Agent'
                        : '启动本机 CLI Agent'}
                </span>
              </button>
            </div>
          </div>
        </div>

        {err && (
          <div className="callout callout-danger" role="alert">{err}</div>
        )}

        {result && (
          <div className="surface-card">
            <div className="dialog-row">
              <span
                style={{
                  display: 'inline-flex',
                  alignItems: 'center',
                  gap: 8,
                  fontWeight: 500,
                  color: 'var(--text-primary)',
                }}
              >
                <span className={failed ? 'status-dot dot-err' : 'status-dot dot-ok'} />
                <span role={failed ? 'alert' : 'status'}>
                  {failed ? 'Agent 执行失败，复现包已保留' : '复现包已就绪'}
                  （{result.launch_mode_used === 'desktop' ? '桌面端' : 'CLI'}）
                  {result.execution_status !== 'bundle_ready' && <> · {result.execution_status}</>}
                </span>
              </span>
              <button className="btn btn-sm btn-primary" onClick={copyCommand}>
                {copied ? <Check size={16} strokeWidth={1.5} /> : <Copy size={16} strokeWidth={1.5} />}
                <span>{copied ? '已复制' : '复制启动命令'}</span>
              </button>
            </div>

            <div className="field">
              <label>{result.launch_mode_used === 'desktop' ? '桌面端拉起命令' : '终端启动命令'}</label>
              <div className="output-box" style={{ maxHeight: 88 }}>
                {result.launch_command}
              </div>
            </div>

            <div className="count-meta" style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
              <div>Runbook · {result.runbook_path}</div>
              <div>Manifest · {result.manifest_path}</div>
              {result.prompt_path && <div>Prompt · {result.prompt_path}</div>}
              {result.desktop_app_path && <div>Desktop App · {result.desktop_app_path}</div>}
            </div>

            {result.replacements_applied.length > 0 && (
              <div style={{ fontSize: 12, color: 'var(--text-secondary)', fontFamily: 'var(--font-mono)' }}>
                已替换 {result.replacements_applied.length} 个节点的模型　
                {result.replacements_applied.map((r) => `${r.node_id}→${r.new_model}`).join(' · ')}
              </div>
            )}

            {(result.stdout_preview || result.stderr_preview) && (
              <div className="field">
                <label>Agent 输出</label>
                <div className="output-box" style={{ maxHeight: 160 }}>
                  {[result.stdout_preview, result.stderr_preview].filter(Boolean).join('\n')}
                </div>
              </div>
            )}

            <div className="field">
              <label>Agent Runbook 预览</label>
              <div className="output-box" style={{ maxHeight: 220 }}>
                {result.runbook_markdown}
              </div>
            </div>
          </div>
        )}
      </div>
    </BatonModal>
  );
};
