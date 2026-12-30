import { BatonModal } from './BatonModal';
import React, { useEffect, useState } from 'react';
import { History, RotateCcw } from 'lucide-react';
import { api } from '../api';
import type { WorkflowRun } from '../types';

interface RunHistoryModalProps {
  workflowId: string;
  workflowName: string;
  activeRunId: string | null;
  onClose: () => void;
  onSelectRun: (run: WorkflowRun) => void;
}

const STATUS_TEXT: Record<string, string> = {
  running: '运行中',
  waiting_human: '待审阅',
  completed: '已完成',
  failed: '失败',
  cancelled: '已取消',
};

export const RunHistoryModal: React.FC<RunHistoryModalProps> = ({
  workflowId,
  workflowName,
  activeRunId,
  onClose,
  onSelectRun,
}) => {
  const [runs, setRuns] = useState<WorkflowRun[]>([]);
  const [loading, setLoading] = useState(true);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    (async () => {
      setLoading(true);
      setErr(null);
      try {
        const list = await api.listRuns(workflowId);
        setRuns(list);
      } catch (e) {
        setErr((e as Error).message);
      } finally {
        setLoading(false);
      }
    })();
  }, [workflowId]);

  return (
    <BatonModal variant="history" title="运行历史" subtitle={workflowName} onClose={onClose}>
      <div className="modal-body">
        {loading && <div className="count-meta">正在读取历史快照…</div>}
        {err && (
          <div className="output-box" style={{ borderColor: 'rgba(229,72,77,0.45)', color: '#f38b8f' }}>
            {err}
          </div>
        )}
        {!loading && !err && runs.length === 0 && (
          <div
            className="surface-card"
            style={{ alignItems: 'center', padding: 32, color: 'var(--text-muted)' }}
          >
            <History size={16} strokeWidth={1.5} />
            <span>运行工作流后，可以在这里查看并载入历史结果。</span>
          </div>
        )}

        {runs.map((run) => {
          const states = Object.values(run.node_states);
          const doneCount = states.filter((s) => s.status === 'passed' || s.status === 'cached').length;
          const isCurrent = run.id === activeRunId;
          const dotClass =
            run.status === 'completed'
              ? 'dot-ok'
              : run.status === 'failed'
                ? 'dot-err'
                : run.status === 'cancelled'
                  ? ''
                  : 'dot-warn';

          return (
            <div key={run.id} className="history-row" aria-current={isCurrent || undefined}>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                <div className="dialog-actions">
                  <span className={`status-dot ${dotClass}`} />
                  <span style={{ fontWeight: 500, color: 'var(--text-primary)' }}>
                    {STATUS_TEXT[run.status] ?? run.status}
                  </span>
                  <span className="count-meta">{run.id.slice(0, 8)}</span>
                  {isCurrent && <span className="keycap">当前视图</span>}
                </div>
                <div className="count-meta">
                  {new Date(run.updated_at).toLocaleString('zh-Hans', { hour12: false })} · 节点 {doneCount}/
                  {states.length} · {run.total_tokens.toLocaleString()} tokens · $
                  {run.total_cost_usd.toFixed(4)}
                </div>
              </div>

              <button
                className="btn btn-sm"
                onClick={() => {
                  onSelectRun(run);
                  onClose();
                }}
              >
                <RotateCcw size={16} strokeWidth={1.5} />
                <span>{run.status === 'waiting_human' ? '查看审批' : '载入画布'}</span>
              </button>
            </div>
          );
        })}
      </div>
    </BatonModal>
  );
};
