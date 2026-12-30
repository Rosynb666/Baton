import { BatonModal } from './BatonModal';
import React, { useMemo } from 'react';
import { Download } from 'lucide-react';
import { api } from '../api';
import type { ModelUsageSummary, NodeRunState, WorkflowGraph, WorkflowRun } from '../types';

const STATES: Record<NodeRunState['status'], string> = {
  idle: '空闲',
  pending: '排队',
  running: '运行中',
  cached: '命中缓存',
  stale: '待刷新',
  waiting_human: '待审阅',
  passed: '已通过',
  revision_requested: '打回修订',
  skipped: '已跳过',
  failed: '失败',
};

interface RunAnalyticsModalProps {
  workflow: WorkflowGraph;
  activeRun: WorkflowRun | null;
  nodeStates: Record<string, NodeRunState>;
  onClose: () => void;
}

export const RunAnalyticsModal: React.FC<RunAnalyticsModalProps> = ({
  workflow,
  activeRun,
  nodeStates,
  onClose,
}) => {
  const stats = useMemo(() => {
    let totalTokens = activeRun?.total_tokens ?? 0;
    let totalCost = activeRun?.total_cost_usd ?? 0;
    let cacheHits = activeRun?.cache_hits ?? 0;
    let cachedTokensSaved = activeRun?.cached_tokens_saved ?? 0;
    let cachedCostSaved = activeRun?.cached_cost_saved_usd ?? 0;
    const byModel: Record<string, ModelUsageSummary> = {};

    // An empty usage map is valid for a run that reused cached results.
    if (activeRun?.per_model_usage) {
      Object.assign(byModel, activeRun.per_model_usage);
    } else {
      totalTokens = 0;
      totalCost = 0;
      cacheHits = 0;
      cachedTokensSaved = 0;
      cachedCostSaved = 0;
      for (const st of Object.values(nodeStates)) {
        const art = st.output;
        if (!art) continue;
        if (st.status === 'cached') {
          cacheHits += 1;
          cachedTokensSaved += art.usage.total_tokens;
          cachedCostSaved += art.usage.estimated_cost_usd;
          continue;
        }
        totalTokens += art.usage.total_tokens;
        totalCost += art.usage.estimated_cost_usd;
        const model = art.model_used || 'node';
        if (!byModel[model]) {
          byModel[model] = {
            model,
            calls: 0,
            prompt_tokens: 0,
            completion_tokens: 0,
            total_tokens: 0,
            estimated_cost_usd: 0,
            total_latency_ms: 0,
          };
        }
        byModel[model].calls += 1;
        byModel[model].prompt_tokens += art.usage.prompt_tokens;
        byModel[model].completion_tokens += art.usage.completion_tokens;
        byModel[model].total_tokens += art.usage.total_tokens;
        byModel[model].estimated_cost_usd += art.usage.estimated_cost_usd;
        byModel[model].total_latency_ms += art.usage.latency_ms;
      }
    }

    const models = Object.values(byModel).sort((a, b) => b.total_tokens - a.total_tokens);
    const maxModelTokens = Math.max(1, ...models.map((m) => m.total_tokens));

    const nodeTimings = workflow.nodes
      .map((n) => {
        const st = nodeStates[n.id];
        return {
          id: n.id,
          label: n.label,
          status: st?.status ?? 'idle',
          model: st?.output?.model_used ?? n.config.model ?? n.kind,
          tokens: st?.output?.usage.total_tokens ?? 0,
          latency: st?.status === 'cached' ? 0 : (st?.output?.usage.latency_ms ?? 0),
          cost: st?.output?.usage.estimated_cost_usd ?? 0,
          iterations: st?.iteration ?? 0,
        };
      })
      .filter((x) => x.status !== 'idle');
    const maxLatency = Math.max(1, ...nodeTimings.map((x) => x.latency));

    const executed =
      activeRun?.total_nodes_executed ??
      Object.values(nodeStates).filter((n) => n.output && n.status !== 'cached').length;
    const totalFinished = executed + cacheHits;
    const hitRate = totalFinished > 0 ? Math.round((cacheHits / totalFinished) * 100) : 0;

    return {
      totalTokens,
      totalCost,
      cacheHits,
      cachedTokensSaved,
      cachedCostSaved,
      hitRate,
      models,
      maxModelTokens,
      nodeTimings,
      maxLatency,
    };
  }, [workflow.nodes, activeRun, nodeStates]);

  return (
    <BatonModal
      variant="analytics"
      title="运行统计"
      subtitle={`${workflow.name} · 预算 $${workflow.max_budget_usd.toFixed(2)}`}
      onClose={onClose}
      actions={
        <>
          {activeRun && (
            <a className="btn btn-sm btn-primary" href={api.exportRunZipUrl(activeRun.id)} download>
              <Download size={16} strokeWidth={1.5} />
              <span>交付包 .zip</span>
            </a>
          )}
        </>
      }
    >
      <div className="modal-body">
        <div className="kpi-grid">
          <div className="kpi-card">
            <span className="kpi-label">本次 Token 用量</span>
            <span className="kpi-value">{stats.totalTokens.toLocaleString()}</span>
          </div>
          <div className="kpi-card">
            <span className="kpi-label">预估费用（美元）</span>
            <span className="kpi-value">${stats.totalCost.toFixed(4)}</span>
          </div>
          <div className="kpi-card">
            <span className="kpi-label">缓存命中率</span>
            <span className="kpi-value">{stats.hitRate}%</span>
            <span className="count-meta">跳过 {stats.cacheHits} 次重算</span>
          </div>
          <div className="kpi-card">
            <span className="kpi-label">缓存节省</span>
            <span className="kpi-value">{stats.cachedTokensSaved.toLocaleString()} tokens</span>
            <span className="count-meta">约省 ${stats.cachedCostSaved.toFixed(4)}</span>
          </div>
        </div>

        <div className="section-block">
          <div className="section-title">模型 Token 用量</div>
          {stats.models.length === 0 ? (
            <div className="count-meta">
              {activeRun ? '本次运行暂无模型调用记录。' : '运行工作流后可查看各模型的 Token、费用与耗时。'}
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              {stats.models.map((m) => (
                <div key={m.model} className="bar-row">
                  <div className="bar-meta">
                    <span className="mono">{m.model}</span>
                    <span className="count-meta">
                      {m.calls} 次 · {m.total_tokens.toLocaleString()} tokens · $
                      {m.estimated_cost_usd.toFixed(4)} · {m.total_latency_ms} ms
                    </span>
                  </div>
                  <div className="bar-track">
                    <div
                      className="bar-fill"
                      style={{ width: `${(m.total_tokens / stats.maxModelTokens) * 100}%` }}
                    />
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="section-block timing-bars">
          <div className="section-title">节点耗时</div>
          {stats.nodeTimings.length === 0 ? (
            <div className="count-meta">暂无节点运行记录</div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              {stats.nodeTimings.map((nt) => (
                <div key={nt.id} className="bar-row">
                  <div className="bar-meta">
                    <span>
                      {nt.label} <span className="count-meta">{STATES[nt.status]}</span>
                    </span>
                    <span className="count-meta">
                      {nt.status === 'cached' ? '复用缓存' : `${nt.latency} ms`} ·{' '}
                      {nt.tokens.toLocaleString()} tokens · 第 {nt.iterations} 轮
                    </span>
                  </div>
                  <div className="bar-track">
                    <div
                      className={`bar-fill ${nt.status === 'cached' ? 'bar-cached' : ''}`}
                      style={{ width: `${(nt.latency / stats.maxLatency) * 100}%` }}
                    />
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </BatonModal>
  );
};
