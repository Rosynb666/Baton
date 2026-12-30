import { BatonModal } from './BatonModal';
import React, { useState } from 'react';
import { ArrowRightLeft, Plus, Save, Trash2 } from 'lucide-react';
import type {
  ContextDialect,
  DomainModelBinding,
  ModelRoutingProfile,
  NodeModelReplacement,
  ProviderConfig,
} from '../types';

interface RoutingProfileModalProps {
  profiles: ModelRoutingProfile[];
  providers: ProviderConfig[];
  workflowName: string;
  onClose: () => void;
  onSaveProfile: (profile: ModelRoutingProfile) => Promise<void>;
  onDeleteProfile: (id: string) => Promise<void>;
  onApplyProfile: (profileId: string, updateDialect: boolean) => Promise<NodeModelReplacement[]>;
}

export const RoutingProfileModal: React.FC<RoutingProfileModalProps> = ({
  profiles,
  providers,
  workflowName,
  onClose,
  onSaveProfile,
  onDeleteProfile,
  onApplyProfile,
}) => {
  const [selectedId, setSelectedId] = useState<string>(profiles[0]?.id ?? '');
  const [draft, setDraft] = useState<ModelRoutingProfile | null>(
    profiles[0] ? structuredClone(profiles[0]) : null
  );
  const [updateDialect, setUpdateDialect] = useState(true);
  const [applying, setApplying] = useState(false);
  const [saving, setSaving] = useState(false);
  const [err, setErr] = useState('');
  const [saved, setSaved] = useState(false);
  const [lastDiffs, setLastDiffs] = useState<NodeModelReplacement[] | null>(null);

  const selectProfile = (id: string) => {
    setSelectedId(id);
    const found = profiles.find((p) => p.id === id);
    setDraft(found ? structuredClone(found) : null);
    setLastDiffs(null);
    setSaved(false);
    setErr('');
  };

  const createCustomProfile = () => {
    const id = `profile-custom-${Date.now().toString(36)}`;
    const fresh: ModelRoutingProfile = {
      id,
      name: '自定义分工策略',
      description: '按领域标签映射接入源与模型，支持前端、后端、论文、数学或任意自定义标签。',
      preferred_agent: null,
      bindings: [
        {
          domain_tag: 'frontend',
          display_name: '前端开发',
          provider_id: 'relay-openai',
          model: 'claude-opus-5.6',
          preferred_dialect: 'claude_xml',
          notes: '',
        },
        {
          domain_tag: 'backend',
          display_name: '后端开发',
          provider_id: 'relay-openai',
          model: 'gpt-6.3-astra',
          preferred_dialect: 'gpt_json',
          notes: '',
        },
        {
          domain_tag: 'paper',
          display_name: '论文写作',
          provider_id: 'relay-openai',
          model: 'gemini-neon',
          preferred_dialect: 'gemini_long_context',
          notes: '',
        },
      ],
      default_binding: {
        domain_tag: 'general',
        display_name: '默认兜底',
        provider_id: 'relay-openai',
        model: 'gpt-6.3-astra',
        preferred_dialect: 'markdown',
        notes: '',
      },
    };
    setSelectedId(id);
    setDraft(fresh);
    setLastDiffs(null);
    setSaved(false);
    setErr('');
  };

  const updateBinding = (idx: number, patch: Partial<DomainModelBinding>) => {
    if (!draft) return;
    setDraft({
      ...draft,
      bindings: draft.bindings.map((b, i) => (i === idx ? { ...b, ...patch } : b)),
    });
  };

  const addBindingRow = () => {
    if (!draft) return;
    setDraft({
      ...draft,
      bindings: [
        ...draft.bindings,
        {
          domain_tag: 'custom',
          display_name: '新领域',
          provider_id: providers[0]?.id ?? 'relay-openai',
          model: providers[0]?.default_models[0] ?? 'gpt-6.3-astra',
          preferred_dialect: 'markdown',
          notes: '',
        },
      ],
    });
  };

  const handleSave = async () => {
    if (!draft) return;
    setSaving(true);
    setSaved(false);
    setErr('');
    try {
      await onSaveProfile(draft);
      setSaved(true);
    } catch (e) {
      setErr((e as Error).message);
    } finally {
      setSaving(false);
    }
  };

  const handleApply = async () => {
    if (!draft) return;
    setApplying(true);
    setLastDiffs(null);
    setErr('');
    setSaved(false);
    try {
      await onSaveProfile(draft);
      const diffs = await onApplyProfile(draft.id, updateDialect);
      setLastDiffs(diffs);
    } catch (e) {
      setErr((e as Error).message);
    } finally {
      setApplying(false);
    }
  };

  return (
    <BatonModal
      variant="routing"
      title="路由策略"
      subtitle={workflowName}
      onClose={onClose}
      busy={saving || applying}
      actions={
        <>
          <button className="btn btn-sm" onClick={createCustomProfile} disabled={saving || applying}>
            <Plus size={16} strokeWidth={1.5} />
            <span>新建策略</span>
          </button>
        </>
      }
    >
      <div className="modal-body">
        <div className="field">
          <label htmlFor="profile-picker">路由策略（{profiles.length}）</label>
          <select
            className="select-input"
            id="profile-picker"
            value={selectedId}
            disabled={saving || applying}
            onChange={(event) => selectProfile(event.target.value)}
          >
            {!profiles.some((p) => p.id === selectedId) && (
              <option value={selectedId}>{draft?.name ?? '请先新建策略'}</option>
            )}
            {profiles.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </div>

        {draft && (
          <fieldset className="surface-card" disabled={saving || applying} onChange={() => setSaved(false)}>
            <div className="field-row">
              <div className="field">
                <label htmlFor="routingprofile-field-0">策略名称</label>
                <input
                  id="routingprofile-field-0"
                  className="text-input"
                  value={draft.name}
                  onChange={(e) => setDraft({ ...draft, name: e.target.value })}
                />
              </div>
              <div className="field">
                <label htmlFor="routingprofile-field-1">策略说明</label>
                <input
                  id="routingprofile-field-1"
                  className="text-input"
                  value={draft.description}
                  onChange={(e) => setDraft({ ...draft, description: e.target.value })}
                />
              </div>
            </div>

            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
              <span style={{ fontWeight: 500, fontSize: 12, color: 'var(--text-secondary)' }}>
                领域映射规则 ({draft.bindings.length})
              </span>
              <button className="btn btn-sm" onClick={addBindingRow}>
                <Plus size={16} strokeWidth={1.5} />
                <span>添加映射</span>
              </button>
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              <div className="binding-row binding-legend" aria-hidden="true">
                <span>领域标签</span>
                <span>接入源</span>
                <span>模型</span>
                <span>上下文格式</span>
              </div>
              {draft.bindings.map((b, idx) => {
                const prov = providers.find((p) => p.id === b.provider_id);
                return (
                  <div className="binding-row" key={idx}>
                    <input
                      className="text-input"
                      aria-label={`第 ${idx + 1} 条规则的领域标签`}
                      value={b.domain_tag}
                      placeholder="frontend"
                      onChange={(e) => updateBinding(idx, { domain_tag: e.target.value })}
                    />
                    <select
                      className="select-input"
                      aria-label={`第 ${idx + 1} 条规则的接入源`}
                      value={b.provider_id}
                      onChange={(e) => {
                        const nextP = providers.find((p) => p.id === e.target.value);
                        updateBinding(idx, {
                          provider_id: e.target.value,
                          model: nextP?.default_models[0] ?? b.model,
                        });
                      }}
                    >
                      {!prov && <option value={b.provider_id}>接入源不存在</option>}
                      {providers.map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.name}
                        </option>
                      ))}
                    </select>
                    <input
                      className="text-input"
                      list={`routing-models-${idx}`}
                      aria-label={`第 ${idx + 1} 条规则的模型`}
                      value={b.model}
                      placeholder="模型名称"
                      onChange={(e) => updateBinding(idx, { model: e.target.value })}
                    />
                    <datalist id={`routing-models-${idx}`}>
                      {(prov?.default_models ?? []).map((m) => (
                        <option key={m} value={m} />
                      ))}
                    </datalist>
                    <select
                      className="select-input"
                      aria-label={`第 ${idx + 1} 条规则的上下文格式`}
                      value={b.preferred_dialect ?? 'markdown'}
                      onChange={(e) =>
                        updateBinding(idx, {
                          preferred_dialect: e.target.value as ContextDialect,
                        })
                      }
                    >
                      <option value="markdown">Markdown</option>
                      <option value="claude_xml">Claude XML</option>
                      <option value="gpt_json">GPT JSON</option>
                      <option value="gemini_long_context">Gemini 长文</option>
                    </select>
                    <button
                      className="btn btn-sm btn-icon btn-ghost"
                      onClick={() =>
                        setDraft({
                          ...draft,
                          bindings: draft.bindings.filter((_, i) => i !== idx),
                        })
                      }
                      aria-label="删除映射"
                    >
                      <Trash2 size={16} strokeWidth={1.5} />
                    </button>
                  </div>
                );
              })}
            </div>

            <div className="dialog-row binding-actions">
              <label
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: 8,
                  cursor: 'pointer',
                  color: 'var(--text-secondary)',
                  fontSize: 12,
                }}
              >
                <input
                  type="checkbox"
                  checked={updateDialect}
                  onChange={(e) => setUpdateDialect(e.target.checked)}
                />
                <span>同步更新上下文格式</span>
              </label>

              <div className="dialog-actions">
                {profiles.some((p) => p.id === draft.id) && profiles.length > 1 && (
                  <button
                    className="btn btn-sm btn-danger"
                    onClick={async () => {
                      if (!window.confirm(`确认删除策略“${draft.name}”？`)) return;
                      setSaving(true);
                      try {
                        await onDeleteProfile(draft.id);
                        const rest = profiles.filter((p) => p.id !== draft.id);
                        if (rest[0]) selectProfile(rest[0].id);
                      } catch (e) {
                        setErr((e as Error).message);
                      } finally {
                        setSaving(false);
                      }
                    }}
                  >
                    删除
                  </button>
                )}
                <button className="btn btn-sm" disabled={saving} onClick={handleSave}>
                  <Save size={16} strokeWidth={1.5} />
                  <span>{saving ? '保存中' : '保存策略'}</span>
                </button>
                <button className="btn btn-sm btn-primary" disabled={applying} onClick={handleApply}>
                  <ArrowRightLeft size={16} strokeWidth={1.5} />
                  <span>{applying ? '替换中' : '应用到工作流'}</span>
                </button>
              </div>
            </div>
            {err && (
              <div className="callout callout-danger" role="alert">
                {err}
              </div>
            )}
            {saved && (
              <p className="count-meta" role="status">
                已保存策略
              </p>
            )}
          </fieldset>
        )}

        {lastDiffs && (
          <div className="success-card">
            <div
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 8,
                fontWeight: 500,
                color: 'var(--text-primary)',
              }}
            >
              <span className="status-dot dot-ok" />
              <span>已更新 {lastDiffs.length} 个节点的模型</span>
            </div>
            <div
              style={{
                display: 'flex',
                flexDirection: 'column',
                gap: 4,
                fontFamily: 'var(--font-mono)',
                fontSize: 12,
                color: 'var(--text-secondary)',
              }}
            >
              {lastDiffs.map((d) => (
                <div key={d.node_id}>
                  {d.node_label} [{d.domain_tag}] · {d.old_model || 'unset'} →{' '}
                  <span style={{ color: 'var(--text-primary)' }}>{d.new_model}</span> ({d.new_provider_id})
                </div>
              ))}
            </div>
          </div>
        )}
      </div>
    </BatonModal>
  );
};
