import React, { useRef, useState } from 'react';
import { Copy, Download, Plus, Save, ShieldCheck, Trash2, Upload } from 'lucide-react';
import { api } from '../api';
import type { WorkflowGraph } from '../types';
import { isComposingKey } from '../utils/keyboard';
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
  const [exportNotice, setExportNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);
  const validBudget = Number.isFinite(Number(budget)) && Number(budget) >= 0.1;
  const canSave = !busy && name.trim().length > 0 && validBudget;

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

  const saveSettings = () => {
    if (canSave) void submit(() => onRename(name.trim(), description, Number(budget)));
  };

  const handleExport = async () => {
    if (!canSave) return;
    setBusy(true);
    setErr(null);
    setExportNotice(null);
    try {
      // Export current edits without overwriting the saved workflow.
      const { workflow: exportedGraph, report } = await api.exportWorkflowDraft({
        ...workflow,
        name: name.trim(),
        description,
        max_budget_usd: Number(budget),
      });
      const { redacted_secrets, normalized_paths } = report;
      const notice = `导出完成，已脱敏 ${redacted_secrets} 处凭证，规范化 ${normalized_paths} 处本机路径。分享前请复查文件内容。`;
      const blob = new Blob([JSON.stringify(exportedGraph, null, 2)], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `${workflow.id}.baton.json`;
      a.click();
      URL.revokeObjectURL(url);
      setExportNotice(notice);
    } catch (e) {
      setErr(`安全导出失败，未下载文件。${(e as Error).message}`);
    } finally {
      setBusy(false);
    }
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
              <button className="btn" disabled={!canSave} onClick={() => void handleExport()}>
                <Download size={16} strokeWidth={1.5} />
                安全导出 JSON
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
                onKeyDown={(event) => {
                  if (
                    event.key !== 'Enter' || event.repeat || event.defaultPrevented ||
                    event.altKey || event.ctrlKey || event.metaKey || event.shiftKey ||
                    isComposingKey(event.nativeEvent) || !canSave
                  ) return;
                  event.preventDefault();
                  saveSettings();
                }}
                readOnly={busy}
                aria-invalid={!name.trim()}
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
        {exportNotice && (
          <div role="status" className="callout callout-ok" style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <ShieldCheck size={16} strokeWidth={1.5} />
            <span>{exportNotice}</span>
          </div>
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
              disabled={!canSave}
              onClick={saveSettings}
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
