import React, { useRef, useState } from 'react';
import { ArrowUpRight, GitBranchPlus } from 'lucide-react';
import { api } from '../api';
import type { ModelRoutingProfile, ProviderConfig, WorkflowGraph } from '../types';
import { BatonModal } from './BatonModal';

interface GenerateWorkflowModalProps {
  providers: ProviderConfig[];
  profiles: ModelRoutingProfile[];
  onClose: () => void;
  onGenerated: (wf: WorkflowGraph, rationale: string) => void;
}

const EXAMPLES = [
  {
    label: '量化回测',
    goal: '从金融研报与历史数据出发，完成因子回测、Python 沙盒校验和数据可视化，最后撰写汇报 PPT。',
  },
  {
    label: '全栈知识库',
    goal: '搭建全栈 AI Agent 知识库系统，拆解架构，评测后端与 RAG，用 A/B 竞技场盲测前端方案并循环审计安全问题。',
  },
  {
    label: '科研论文',
    goal: '完成跨学科科研论文工作流，包括理论公式推导与 LaTeX 校验、深度学习 PINN 实验与 Python 沙盒、数据图可视化、Gemini 论文整合与审稿打回。',
  },
];

export const GenerateWorkflowModal: React.FC<GenerateWorkflowModalProps> = ({
  providers,
  profiles,
  onClose,
  onGenerated,
}) => {
  const [goal, setGoal] = useState('');
  const [providerId, setProviderId] = useState('mock-demo');
  const [model, setModel] = useState('');
  const [profileId, setProfileId] = useState('');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const selectedProvider = providers.find((p) => p.id === providerId);
  const selectedProfile = profiles.find((p) => p.id === profileId);
  const needsKey = providerId !== 'mock-demo' && !selectedProvider?.api_key?.trim();
  const useLocal = providerId === 'mock-demo' || needsKey;

  const handleGenerate = async () => {
    if (!goal.trim() || loading) return;
    setLoading(true);
    setError(null);
    try {
      const res = await api.generateWorkflow({
        goal: goal.trim(),
        provider_id: useLocal ? null : providerId,
        model: useLocal ? null : model.trim() || selectedProvider?.default_models[0] || null,
        routing_profile_id: profileId || null,
      });
      onGenerated(res.workflow, res.rationale);
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  };

  return (
    <BatonModal
      variant="generator"
      title="生成工作流"
      subtitle="描述目标，Baton 会将任务拆成节点并连好执行路径。"
      onClose={onClose}
      busy={loading}
    >
      <div className="modal-body">
        <div className="field">
          <label htmlFor="generation-goal">任务目标</label>
          <textarea
            id="generation-goal"
            ref={inputRef}
            className="textarea-input"
            rows={4}
            data-initial-focus
            disabled={loading}
            placeholder="例如，读取研报数据，运行 Python 回测并生成对比图。"
            value={goal}
            onChange={(e) => setGoal(e.target.value)}
          />
          <div className="dialog-actions goal-examples">
            <span className="count-meta">填入示例</span>
            {EXAMPLES.map(({ label, goal: example }) => (
              <button
                key={label}
                className="btn btn-sm"
                disabled={loading}
                aria-pressed={goal === example}
                title={example}
                onClick={() => {
                  setGoal(example);
                  inputRef.current?.focus();
                }}
              >
                {label}
                <ArrowUpRight size={16} strokeWidth={1.5} />
              </button>
            ))}
          </div>
        </div>

        <div className="field-row">
          <div className="field">
            <label htmlFor="generation-provider">编排方式</label>
            <select
              id="generation-provider"
              className="select-input"
              value={providerId}
              disabled={loading}
              onChange={(e) => {
                setProviderId(e.target.value);
                setModel(providers.find((p) => p.id === e.target.value)?.default_models[0] ?? '');
              }}
            >
              <option value="mock-demo">本地模板（免密钥）</option>
              {providers
                .filter((p) => p.kind !== 'mock' && p.kind !== 'agent_desktop' && p.kind !== 'agent_cli')
                .map((p) => (
                  <option key={p.id} value={p.id} disabled={!p.enabled}>
                    {p.name}
                    {!p.enabled && '（已停用）'}
                  </option>
                ))}
            </select>
          </div>
          <div className="field">
            <label htmlFor="generation-profile">节点路由策略</label>
            <select
              id="generation-profile"
              className="select-input"
              disabled={loading}
              title={selectedProfile?.name}
              value={profileId}
              onChange={(e) => setProfileId(e.target.value)}
            >
              <option value="">{useLocal ? '使用演示模型' : '沿用编排模型'}</option>
              {profiles.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
          </div>
        </div>
        {needsKey && (
          <p className="count-meta" role="status">
            该接入源未配置密钥，将使用本地模板。可在接入源设置中添加密钥。
          </p>
        )}
        {!useLocal && (
          <div className="field">
            <label htmlFor="generation-model">编排模型</label>
            <input
              id="generation-model"
              className="text-input"
              list="generation-models"
              disabled={loading}
              value={model}
              onChange={(e) => setModel(e.target.value)}
              placeholder="输入模型名称或使用接入源默认模型"
            />
            <datalist id="generation-models">
              {selectedProvider?.default_models.map((m) => (
                <option key={m} value={m} />
              ))}
            </datalist>
          </div>
        )}
        {selectedProfile && <p className="count-meta">{selectedProfile.name}</p>}
        {error && (
          <div role="alert" className="callout callout-danger">
            {error}
          </div>
        )}
      </div>
      <div className="modal-footer">
        <button className="btn btn-ghost" disabled={loading} onClick={onClose}>
          取消
        </button>
        <button className="btn btn-primary" disabled={loading || !goal.trim()} onClick={handleGenerate}>
          <GitBranchPlus size={16} strokeWidth={1.5} />
          <span>{loading ? '生成中…' : '生成并打开画布'}</span>
        </button>
      </div>
    </BatonModal>
  );
};
