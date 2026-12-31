import { BatonModal } from './BatonModal';
import React, { useMemo, useState } from 'react';
import { Check, Plus, Save, Search, Trash2 } from 'lucide-react';
import type { ContextDialect, PromptPreset, WorkflowNode } from '../types';

interface PromptLibraryModalProps {
  presets: PromptPreset[];
  selectedNode: WorkflowNode | null;
  onClose: () => void;
  onSavePreset: (preset: PromptPreset) => Promise<void>;
  onDeletePreset: (id: string) => Promise<void>;
  onApplyPresetToNode: (preset: PromptPreset) => void;
}

export const PromptLibraryModal: React.FC<PromptLibraryModalProps> = ({
  presets,
  selectedNode,
  onClose,
  onSavePreset,
  onDeletePreset,
  onApplyPresetToNode,
}) => {
  const [query, setQuery] = useState('');
  const [activeCategory, setActiveCategory] = useState<string>('全部');
  const [selectedId, setSelectedId] = useState<string>(presets[0]?.id ?? '');
  const [draft, setDraft] = useState<PromptPreset | null>(presets[0] ? structuredClone(presets[0]) : null);
  const [modelListDraft, setModelListDraft] = useState<string | null>(null);
  const [feedback, setFeedback] = useState('');
  const [err, setErr] = useState('');
  const [saving, setSaving] = useState(false);

  const categories = useMemo(() => {
    const set = new Set<string>();
    for (const p of presets) set.add(p.category || '其他');
    return ['全部', ...Array.from(set)];
  }, [presets]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return presets.filter((p) => {
      if (activeCategory !== '全部' && (p.category || '其他') !== activeCategory) return false;
      if (!q) return true;
      return (
        p.name.toLowerCase().includes(q) ||
        (p.category || '其他').toLowerCase().includes(q) ||
        p.domain_tag.toLowerCase().includes(q) ||
        p.system_prompt.toLowerCase().includes(q) ||
        p.recommended_models.some((m) => m.toLowerCase().includes(q))
      );
    });
  }, [presets, activeCategory, query]);

  const selectPreset = (p: PromptPreset) => {
    setFeedback('');
    setErr('');
    setSelectedId(p.id);
    setDraft(structuredClone(p));
    setModelListDraft(null);
  };

  const createNew = () => {
    const fresh: PromptPreset = {
      id: `preset-custom-${Date.now().toString(36)}`,
      name: '新自定义提示词模板',
      category: '自定义模板',
      domain_tag: 'general',
      recommended_models: ['claude-opus-5.6', 'gpt-6.3-astra', 'gemini-neon'],
      system_prompt: 'You are a domain specialist. Deliver precise, verifiable output.',
      user_template: '请基于以下上下文完成任务：\n\n{{ input }}',
      guardrails: ['严禁编造上游未提供的数据或引用'],
      output_schema: null,
      context_dialect: 'markdown',
    };
    setFeedback('');
    setErr('');
    setSelectedId(fresh.id);
    setDraft(fresh);
    setModelListDraft(null);
  };

  const normalize = (preset: PromptPreset) => ({
    ...preset,
    recommended_models: (modelListDraft?.split(/[,，]/) ?? preset.recommended_models)
      .map((m) => m.trim()).filter(Boolean),
    guardrails: (preset.guardrails ?? []).map((rule) => rule.trim()).filter(Boolean),
  });
  const canApplyToSelected =
    selectedNode !== null &&
    (selectedNode.kind === 'llm_expert' ||
      selectedNode.kind === 'critic_gate' ||
      selectedNode.kind === 'prompt_template');

  return (
    <BatonModal
      variant="library"
      title="提示词库"
      subtitle={`${presets.length} 个模板 · ${categories.length - 1} 个分类`}
      onClose={onClose}
      busy={saving}
      actions={
        <>
          <button className="btn btn-sm" disabled={saving} onClick={createNew}>
            <Plus size={16} strokeWidth={1.5} />
            <span>新建模板</span>
          </button>
        </>
      }
    >
      <div className="library-search">
        <div className="query-field">
          <Search size={16} strokeWidth={1.5} />
          <input
            className="text-input"
            type="search"
            data-initial-focus
            aria-label="搜索模板"
            placeholder="搜索模板、模型或领域"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
        <select
          className="select-input"
          aria-label="模板分类"
          value={activeCategory}
          onChange={(e) => setActiveCategory(e.target.value)}
        >
          {categories.map((cat) => (
            <option key={cat} value={cat}>
              {cat === '全部' ? '全部分类' : cat}
            </option>
          ))}
        </select>
      </div>

      <div className="library-split">
        <div className="library-items">
          {filtered.length === 0 ? (
            <div className="count-meta" style={{ padding: 16 }}>
              未找到匹配的提示词模板
            </div>
          ) : (
            filtered.map((p) => {
              const isSelected = p.id === selectedId;
              return (
                <button
                  key={p.id}
                  className={`agent-card ${isSelected ? 'active' : ''}`}
                  aria-pressed={isSelected}
                  disabled={saving}
                  onClick={() => selectPreset(p)}
                >
                  <div
                    style={{ fontWeight: 500, fontSize: 13, color: 'var(--text-primary)', lineHeight: 1.4 }}
                  >
                    {p.name}
                  </div>
                  <div
                    style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}
                  >
                    <span className="count-meta">{p.category}</span>
                    <span className="mono count-meta">{p.domain_tag || 'general'}</span>
                  </div>
                </button>
              );
            })
          )}
        </div>

        <div className="library-editor" key={selectedId} onChange={() => setFeedback('')}>
          {draft ? (
            <>
              <div className="field-row">
                <div className="field">
                  <label htmlFor="promptlibrary-field-0">模板名称</label>
                  <input
                    id="promptlibrary-field-0"
                    className="text-input"
                    value={draft.name}
                    onChange={(e) => setDraft({ ...draft, name: e.target.value })}
                  />
                </div>
                <div className="field">
                  <label htmlFor="promptlibrary-field-1">所属分类</label>
                  <input
                    id="promptlibrary-field-1"
                    className="text-input"
                    value={draft.category}
                    onChange={(e) => setDraft({ ...draft, category: e.target.value })}
                  />
                </div>
              </div>

              <div className="field-row">
                <div className="field">
                  <label htmlFor="promptlibrary-field-2">领域标签</label>
                  <input
                    id="promptlibrary-field-2"
                    className="text-input"
                    value={draft.domain_tag}
                    onChange={(e) => setDraft({ ...draft, domain_tag: e.target.value })}
                  />
                </div>
                <div className="field">
                  <label htmlFor="promptlibrary-field-3">上下文格式</label>
                  <select
                    id="promptlibrary-field-3"
                    className="select-input"
                    value={draft.context_dialect}
                    onChange={(e) =>
                      setDraft({ ...draft, context_dialect: e.target.value as ContextDialect })
                    }
                  >
                    <option value="markdown">Markdown</option>
                    <option value="claude_xml">Claude XML</option>
                    <option value="gpt_json">GPT JSON</option>
                    <option value="gemini_long_context">Gemini 长文</option>
                  </select>
                </div>
              </div>

              <div className="field">
                <label htmlFor="promptlibrary-field-4">推荐模型（逗号分隔）</label>
                <input
                  id="promptlibrary-field-4"
                  className="text-input"
                  value={modelListDraft ?? draft.recommended_models.join(',')}
                  onChange={(e) => setModelListDraft(e.currentTarget.value)}
                />
              </div>

              <div className="field">
                <label htmlFor="promptlibrary-field-5">系统提示词</label>
                <textarea
                  id="promptlibrary-field-5"
                  className="textarea-input"
                  rows={4}
                  value={draft.system_prompt}
                  onChange={(e) => setDraft({ ...draft, system_prompt: e.target.value })}
                />
              </div>

              <div className="field">
                <label htmlFor="promptlibrary-field-6">约束条件（每行一条）</label>
                <textarea
                  id="promptlibrary-field-6"
                  className="textarea-input"
                  rows={4}
                  value={(draft.guardrails ?? []).join('\n')}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      guardrails: e.target.value.split('\n'),
                    })
                  }
                />
              </div>

              <div className="field">
                <label htmlFor="promptlibrary-field-7">用户提示词（MiniJinja）</label>
                <textarea
                  id="promptlibrary-field-7"
                  className="textarea-input"
                  rows={3}
                  value={draft.user_template}
                  onChange={(e) => setDraft({ ...draft, user_template: e.target.value })}
                />
              </div>

              <div className="field">
                <label htmlFor="promptlibrary-field-8">输出格式（可选 JSON Schema）</label>
                <textarea
                  id="promptlibrary-field-8"
                  className="textarea-input"
                  rows={2}
                  value={draft.output_schema ?? ''}
                  onChange={(e) => setDraft({ ...draft, output_schema: e.target.value || null })}
                />
              </div>

              {err && (
                <div role="alert" className="callout callout-danger">
                  {err}
                </div>
              )}
              <div className="dialog-row library-actions">
                <span className="count-meta" role="status">
                  {feedback ||
                    (canApplyToSelected
                      ? `选中节点 · ${selectedNode?.label}`
                      : '选中模型、模板或审稿节点后可套用')}
                </span>
                <div className="dialog-actions">
                  {presets.some((p) => p.id === draft.id) && (
                    <button
                      className="btn btn-sm btn-danger"
                      disabled={saving}
                      onClick={async () => {
                        if (!window.confirm(`确认删除模板“${draft.name}”？`)) return;
                        setSaving(true);
                        try {
                          await onDeletePreset(draft.id);
                          const rest = presets.filter((p) => p.id !== draft.id);
                          if (rest[0]) selectPreset(rest[0]);
                          else setDraft(null);
                        } catch (e) {
                          setErr((e as Error).message);
                        } finally {
                          setSaving(false);
                        }
                      }}
                    >
                      <Trash2 size={16} strokeWidth={1.5} />
                      <span>删除</span>
                    </button>
                  )}
                  <button
                    className="btn btn-sm"
                    disabled={saving}
                    onClick={async () => {
                      setSaving(true);
                      try {
                        setErr('');
                        await onSavePreset(normalize(draft));
                        setFeedback('已保存模板');
                      } catch (e) {
                        setErr((e as Error).message);
                      } finally {
                        setSaving(false);
                      }
                    }}
                  >
                    <Save size={16} strokeWidth={1.5} />
                    <span>{saving ? '保存中' : '保存模板'}</span>
                  </button>
                  <button
                    className="btn btn-sm btn-primary"
                    disabled={saving || !canApplyToSelected}
                    title={
                      canApplyToSelected
                        ? `套用到节点 ${selectedNode?.label}`
                        : '请先在画布中选中一个模型、模板或审稿节点'
                    }
                    onClick={() => {
                      onApplyPresetToNode(normalize(draft));
                      onClose();
                    }}
                  >
                    <Check size={16} strokeWidth={1.5} />
                    <span>套用到当前节点</span>
                  </button>
                </div>
              </div>
            </>
          ) : (
            <div className="count-meta">请从左侧选择一个模板或点击右上角新建模板</div>
          )}
        </div>
      </div>
    </BatonModal>
  );
};
