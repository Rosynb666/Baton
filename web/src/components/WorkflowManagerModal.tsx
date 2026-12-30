import React, { useRef, useState } from 'react';
import { Copy, Download, Plus, Save, Trash2, Upload } from 'lucide-react';
import type { WorkflowGraph } from '../types';
import { BatonModal } from './BatonModal';

interface WorkflowManagerModalProps {
  workflow: WorkflowGraph;
  totalWorkflows: number;
  onClose: () => void;
  onRename: (name: string, description: string, budget: number) => Promise<void>;
  onCreateNew: () => Promise<void>;
  onDuplicate: () => Promise<void>;
  onImportJson: (graph: WorkflowGraph) => Promise<void>;
  onDeleteCurrent: () => Promise<void>;
}

export const WorkflowManagerModal: React.FC<WorkflowManagerModalProps> = ({
  workflow,
  totalWorkflows,
  onClose,
  onRename,
  onCreateNew,
  onDuplicate,
  onImportJson,
  onDeleteCurrent,
}) => {
  const [name, setName] = useState(workflow.name);
  const [description, setDescription] = useState(workflow.description ?? '');
  const [budget, setBudget] = useState(String(workflow.max_budget_usd));
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);
  const validBudget = Number.isFinite(Number(budget)) && Number(budget) >= 0.1;

  const submit = async (action: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    setErr(null);
    try {
      await action();
      onClose();
    } catch (e) {
      setErr((e as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const handleExport = () => {
    const blob = new Blob([JSON.stringify(workflow, null, 2)], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${workflow.id}.baton.json`;
    a.click();
    URL.revokeObjectURL(url);
  };

  const handleFileChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    void submit(async () => {
      const parsed = JSON.parse(await file.text()) as WorkflowGraph;
      if (!Array.isArray(parsed?.nodes) || !Array.isArray(parsed?.edges)) {
        throw new Error('工作流文件缺少 nodes 或 edges 字段。');
      }
      await onImportJson(parsed);
    });
  };

  const dismiss = () => {
    if (deleting) {
      setDeleting(false);
      setErr(null);
    } else onClose();
  };

  return (
    <BatonModal
      variant="workflows"
      title="工作流管理"
      subtitle={`${workflow.nodes.length} 个节点 · ${workflow.edges.length} 条连线 · ${workflow.id}`}
      onClose={dismiss}
      busy={busy}
    >
      <div className="modal-body">
        {deleting ? (
          <p role="alert">确认删除“{workflow.name}”？工作流将从列表中移除，无法在画布上撤销。</p>
        ) : (
          <>
            <div className="workflow-tools">
              <button className="btn" disabled={busy} onClick={() => submit(onCreateNew)}>
                <Plus size={16} strokeWidth={1.5} />
                新建工作流
              </button>
              <button className="btn" disabled={busy} onClick={() => submit(onDuplicate)}>
                <Copy size={16} strokeWidth={1.5} />
                创建副本
              </button>
              <button className="btn" disabled={busy} onClick={() => fileRef.current?.click()}>
                <Upload size={16} strokeWidth={1.5} />
                导入 JSON
              </button>
              <button className="btn" disabled={busy} onClick={handleExport}>
                <Download size={16} strokeWidth={1.5} />
                导出 JSON
              </button>
              <input
                ref={fileRef}
                type="file"
                accept=".json,application/json"
                hidden
                onChange={handleFileChange}
              />
            </div>
            <div className="field">
              <label htmlFor="workflow-name">工作流名称</label>
              <input
                id="workflow-name"
                className="text-input"
                data-initial-focus
                value={name}
                onChange={(e) => setName(e.target.value)}
                disabled={busy}
              />
            </div>
            <div className="field">
              <label htmlFor="workflow-description">说明</label>
              <textarea
                id="workflow-description"
                className="textarea-input"
                rows={3}
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                disabled={busy}
              />
            </div>
            <div className="field">
              <label htmlFor="workflow-budget">单次运行预算上限（美元）</label>
              <input
                id="workflow-budget"
                className="text-input tabular"
                type="number"
                step="any"
                min="0.1"
                value={budget}
                onChange={(e) => setBudget(e.target.value)}
                disabled={busy}
                aria-invalid={!validBudget}
              />
              {!validBudget && (
                <p role="alert" className="count-meta">
                  请输入不低于 0.10 美元的预算。
                </p>
              )}
            </div>
          </>
        )}
        {err && (
          <div role="alert" className="callout callout-danger">
            {err}
          </div>
        )}
      </div>

      <div className="modal-footer">
        {deleting ? (
          <>
            <button className="btn" disabled={busy} onClick={dismiss}>
              取消
            </button>
            <button className="btn btn-danger" disabled={busy} onClick={() => submit(onDeleteCurrent)}>
              <Trash2 size={16} strokeWidth={1.5} />
              确认删除
            </button>
          </>
        ) : (
          <>
            {totalWorkflows > 1 && (
              <button
                className="btn btn-danger"
                disabled={busy}
                onClick={() => {
                  setDeleting(true);
                  setErr(null);
                }}
              >
                <Trash2 size={16} strokeWidth={1.5} />
                删除
              </button>
            )}
            <button
              className="btn btn-primary"
              disabled={busy || !name.trim() || !validBudget}
              onClick={() => submit(() => onRename(name.trim(), description, Number(budget)))}
            >
              <Save size={16} strokeWidth={1.5} />
              保存设置
            </button>
          </>
        )}
      </div>
    </BatonModal>
  );
};
