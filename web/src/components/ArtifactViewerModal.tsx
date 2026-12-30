import { BatonModal } from './BatonModal';
import React, { useMemo, useState } from 'react';
import { Check, Columns2, Copy, Download, FileCode2, FileText, GitCompare } from 'lucide-react';
import { api } from '../api';
import type { ArenaCandidateResult, Artifact, NodeRunState, WorkflowNode } from '../types';

interface ArtifactViewerModalProps {
  node: WorkflowNode;
  runState: NodeRunState;
  activeRunId: string | null;
  onClose: () => void;
  onSelectArenaWinner?: (nodeId: string, winningContent: string) => void;
}

interface DiffLine {
  kind: 'same' | 'add' | 'del';
  text: string;
  oldNum?: number;
  newNum?: number;
}

/** Lightweight LCS line diff for round-by-round Critic / Arena comparisons. */
function computeLineDiff(before: string, after: string): DiffLine[] {
  const a = before.split('\n');
  const b = after.split('\n');
  if (a.length * b.length > 180_000) {
    return [
      ...a.map((text, idx) => ({ kind: 'del' as const, text, oldNum: idx + 1 })),
      ...b.map((text, idx) => ({ kind: 'add' as const, text, newNum: idx + 1 })),
    ];
  }
  const m = a.length;
  const n = b.length;
  const dp: number[][] = Array.from({ length: m + 1 }, () => Array(n + 1).fill(0));
  for (let i = m - 1; i >= 0; i--) {
    for (let j = n - 1; j >= 0; j--) {
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const result: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < m && j < n) {
    if (a[i] === b[j]) {
      result.push({ kind: 'same', text: a[i], oldNum: i + 1, newNum: j + 1 });
      i++;
      j++;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      result.push({ kind: 'del', text: a[i], oldNum: i + 1 });
      i++;
    } else {
      result.push({ kind: 'add', text: b[j], newNum: j + 1 });
      j++;
    }
  }
  while (i < m) {
    result.push({ kind: 'del', text: a[i], oldNum: i + 1 });
    i++;
  }
  while (j < n) {
    result.push({ kind: 'add', text: b[j], newNum: j + 1 });
    j++;
  }
  return result;
}

/** Clean offline Markdown + LaTeX display math + GFM three-line table + fenced code block renderer. */
function renderRichMarkdown(md: string, onCopyCode: (code: string) => void): React.ReactNode[] {
  const blocks: React.ReactNode[] = [];
  const lines = md.split('\n');
  let i = 0;
  let key = 0;

  while (i < lines.length) {
    const line = lines[i];

    // Fenced code block
    if (line.trim().startsWith('```')) {
      const lang = line.trim().slice(3).trim() || 'code';
      const codeLines: string[] = [];
      i++;
      while (i < lines.length && !lines[i].trim().startsWith('```')) {
        codeLines.push(lines[i]);
        i++;
      }
      i++;
      const codeStr = codeLines.join('\n');
      blocks.push(
        <div key={key++} className="md-code-block">
          <div className="md-code-head">
            <span>{lang}</span>
            <button className="btn btn-xs btn-ghost" onClick={() => onCopyCode(codeStr)}>
              <Copy size={16} strokeWidth={1.5} />
              <span>复制</span>
            </button>
          </div>
          <pre className="md-code-pre">{codeStr}</pre>
        </div>
      );
      continue;
    }

    // Display LaTeX math block $$...$$
    if (line.trim().startsWith('$$')) {
      const mathLines: string[] = [];
      const trimmed = line.trim();
      if (trimmed.length > 4 && trimmed.endsWith('$$')) {
        mathLines.push(trimmed.slice(2, -2).trim());
        i++;
      } else {
        mathLines.push(trimmed.slice(2));
        i++;
        while (i < lines.length && !lines[i].trim().endsWith('$$')) {
          mathLines.push(lines[i]);
          i++;
        }
        if (i < lines.length) {
          mathLines.push(lines[i].trim().slice(0, -2));
          i++;
        }
      }
      blocks.push(
        <div key={key++} className="md-math-block">
          <span className="md-math-tag">LaTeX</span>
          <code>{mathLines.join('\n').trim()}</code>
        </div>
      );
      continue;
    }

    // Markdown table
    if (line.includes('|') && i + 1 < lines.length && /^\s*\|?[\s:-]+\|/.test(lines[i + 1])) {
      const parseRow = (r: string) =>
        r
          .trim()
          .replace(/^\|/, '')
          .replace(/\|$/, '')
          .split('|')
          .map((c) => c.trim());
      const headers = parseRow(line);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i].includes('|') && lines[i].trim() !== '') {
        rows.push(parseRow(lines[i]));
        i++;
      }
      blocks.push(
        <div key={key++} style={{ overflowX: 'auto', margin: '10px 0' }}>
          <table className="md-table">
            <thead>
              <tr>
                {headers.map((h, idx) => (
                  <th key={idx}>{h}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((r, rIdx) => (
                <tr key={rIdx}>
                  {r.map((cell, cIdx) => (
                    <td key={cIdx}>{cell}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
      continue;
    }

    // Headings
    const hMatch = /^(#{1,4})\s+(.*)$/.exec(line);
    if (hMatch) {
      const level = hMatch[1].length;
      blocks.push(
        <div key={key++} className={`md-h md-h${level}`}>
          {hMatch[2]}
        </div>
      );
      i++;
      continue;
    }

    // Blockquote
    if (line.trim().startsWith('>')) {
      blocks.push(
        <blockquote key={key++} className="md-quote">
          {line.trim().replace(/^>\s?/, '')}
        </blockquote>
      );
      i++;
      continue;
    }

    // List item
    if (/^\s*([-*]|\d+\.)\s+/.test(line)) {
      blocks.push(
        <div key={key++} className="md-li">
          {line.replace(/^\s*([-*]|\d+\.)\s+/, '· ')}
        </div>
      );
      i++;
      continue;
    }

    if (line.trim() === '---') {
      blocks.push(<hr key={key++} className="md-hr" />);
      i++;
      continue;
    }

    if (line.trim() === '') {
      i++;
      continue;
    }

    blocks.push(
      <p key={key++} className="md-p">
        {line}
      </p>
    );
    i++;
  }

  return blocks;
}

export const ArtifactViewerModal: React.FC<ArtifactViewerModalProps> = ({
  node,
  runState,
  activeRunId,
  onClose,
  onSelectArenaWinner,
}) => {
  const history: Artifact[] = useMemo(() => {
    const list = runState.history && runState.history.length > 0 ? runState.history : [];
    if (list.length > 0) return list;
    return runState.output ? [runState.output] : [];
  }, [runState.history, runState.output]);

  const arenaResults: ArenaCandidateResult[] = useMemo(() => {
    const sd = runState.output?.structured_data as
      | { arena_results?: ArenaCandidateResult[] }
      | null
      | undefined;
    return Array.isArray(sd?.arena_results) ? sd.arena_results : [];
  }, [runState.output?.structured_data]);

  const [tab, setTab] = useState<'rendered' | 'diff' | 'arena' | 'raw'>(
    arenaResults.length > 0 ? 'arena' : 'rendered'
  );
  const [leftIdx, setLeftIdx] = useState<number>(Math.max(0, history.length - 2));
  const [rightIdx, setRightIdx] = useState<number>(Math.max(0, history.length - 1));
  const [copiedTip, setCopiedTip] = useState<string | null>(null);
  const [exportingMd, setExportingMd] = useState(false);

  const currentContent = runState.output?.content ?? runState.streaming_text ?? '';

  const diffLines = useMemo(() => {
    if (history.length < 2) return [];
    const a = history[Math.min(leftIdx, history.length - 1)]?.content ?? '';
    const b = history[Math.min(rightIdx, history.length - 1)]?.content ?? '';
    return computeLineDiff(a, b);
  }, [history, leftIdx, rightIdx]);

  const handleCopy = async (text: string, label = '已复制') => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedTip(label);
    } catch {
      setCopiedTip('复制失败，请手动复制');
    }
    setTimeout(() => setCopiedTip(null), 1600);
  };

  const handleDownloadReportMd = async () => {
    if (!activeRunId) return;
    setExportingMd(true);
    try {
      const bundle = await api.exportRunBundle(activeRunId);
      const blob = new Blob([bundle.markdown_report], { type: 'text/markdown;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `${bundle.filename}.md`;
      a.click();
      URL.revokeObjectURL(url);
    } catch {
      setCopiedTip('报告导出失败');
    } finally {
      setExportingMd(false);
    }
  };

  return (
    <BatonModal
      variant="viewer"
      title={node.label}
      subtitle={`${runState.output?.model_used ?? node.config.model ?? '节点输出'} · 第 ${runState.iteration} 轮 · ${(runState.output?.usage.total_tokens ?? 0).toLocaleString()} tokens · ${runState.output?.usage.latency_ms ?? 0} ms`}
      onClose={onClose}
      actions={
        <>
          {copiedTip && (
            <span role="status" className="count-meta">
              {copiedTip}
            </span>
          )}
          <button className="btn btn-sm" onClick={() => handleCopy(currentContent, '已复制全文')}>
            <Copy size={16} strokeWidth={1.5} />
            <span>复制全文</span>
          </button>
          {activeRunId && (
            <>
              <button className="btn btn-sm" disabled={exportingMd} onClick={handleDownloadReportMd}>
                <FileText size={16} strokeWidth={1.5} />
                <span>报告 .md</span>
              </button>
              <a className="btn btn-sm btn-primary" href={api.exportRunZipUrl(activeRunId)} download>
                <Download size={16} strokeWidth={1.5} />
                <span>交付包 .zip</span>
              </a>
            </>
          )}
        </>
      }
    >
      <div className="viewer-tabs">
        <button
          className={`viewer-tab ${tab === 'rendered' ? 'active' : ''}`}
          aria-pressed={tab === 'rendered'}
          onClick={() => setTab('rendered')}
        >
          <FileText size={16} strokeWidth={1.5} />
          <span>阅读</span>
        </button>
        {arenaResults.length > 0 && (
          <button
            className={`viewer-tab ${tab === 'arena' ? 'active' : ''}`}
            aria-pressed={tab === 'arena'}
            onClick={() => setTab('arena')}
          >
            <Columns2 size={16} strokeWidth={1.5} />
            <span>方案对比（{arenaResults.length}）</span>
          </button>
        )}
        <button
          className={`viewer-tab ${tab === 'diff' ? 'active' : ''}`}
          aria-pressed={tab === 'diff'}
          onClick={() => setTab('diff')}
        >
          <GitCompare size={16} strokeWidth={1.5} />
          <span>版本差异（{history.length}）</span>
        </button>
        <button
          className={`viewer-tab ${tab === 'raw' ? 'active' : ''}`}
          aria-pressed={tab === 'raw'}
          onClick={() => setTab('raw')}
        >
          <FileCode2 size={16} strokeWidth={1.5} />
          <span>原文</span>
        </button>
      </div>

      <div className="modal-body">
        {tab === 'rendered' && (
          <div className="md-surface">
            {currentContent ? (
              renderRichMarkdown(currentContent, (c) => handleCopy(c, '已复制代码'))
            ) : (
              <div className="count-meta">暂无输出内容</div>
            )}
          </div>
        )}

        {tab === 'arena' && (
          <div className="arena-grid">
            {arenaResults.map((cand, idx) => (
              <div key={idx} className="arena-col">
                <div className="arena-col-head">
                  <div>
                    <div style={{ fontWeight: 600, fontSize: 13 }}>{cand.label}</div>
                    <div className="count-meta">
                      {cand.model} · {cand.usage.total_tokens.toLocaleString()} tokens ·{' '}
                      {cand.usage.latency_ms} ms · ${cand.usage.estimated_cost_usd.toFixed(4)}
                    </div>
                  </div>
                  {runState.status === 'waiting_human' && onSelectArenaWinner && !cand.error && (
                    <button
                      className="btn btn-sm btn-primary"
                      onClick={() => {
                        onSelectArenaWinner(node.id, cand.content);
                        onClose();
                      }}
                    >
                      <Check size={16} strokeWidth={1.5} />
                      <span>采纳此方案</span>
                    </button>
                  )}
                </div>
                <div className="arena-col-body">
                  {cand.error ? (
                    <div className="callout callout-danger">{cand.error}</div>
                  ) : (
                    <div className="md-surface">
                      {renderRichMarkdown(cand.content, (c) => handleCopy(c, '已复制代码'))}
                    </div>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}

        {tab === 'diff' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            {history.length < 2 ? (
              <div className="callout">保留两个或更多版本后，可以在这里逐行对比修改。</div>
            ) : (
              <>
                <div className="field-row">
                  <div className="field">
                    <label htmlFor="artifactviewer-field-0">基准版本</label>
                    <select
                      id="artifactviewer-field-0"
                      className="select-input"
                      value={leftIdx}
                      onChange={(e) => setLeftIdx(Number(e.target.value))}
                    >
                      {history.map((h, idx) => (
                        <option key={idx} value={idx}>
                          版本 #{idx + 1} (iter {h.iteration} · {h.model_used ?? 'node'} ·{' '}
                          {h.usage.total_tokens} tok)
                        </option>
                      ))}
                    </select>
                  </div>
                  <div className="field">
                    <label htmlFor="artifactviewer-field-1">修订版本</label>
                    <select
                      id="artifactviewer-field-1"
                      className="select-input"
                      value={rightIdx}
                      onChange={(e) => setRightIdx(Number(e.target.value))}
                    >
                      {history.map((h, idx) => (
                        <option key={idx} value={idx}>
                          版本 #{idx + 1} (iter {h.iteration} · {h.model_used ?? 'node'} ·{' '}
                          {h.usage.total_tokens} tok)
                        </option>
                      ))}
                    </select>
                  </div>
                </div>
                <div className="diff-box">
                  {diffLines.map((line, idx) => (
                    <div key={idx} className={`diff-line diff-${line.kind}`}>
                      <span className="diff-gutter">
                        {line.kind === 'add' ? '+' : line.kind === 'del' ? '-' : ' '}
                      </span>
                      <span className="diff-text">{line.text || ' '}</span>
                    </div>
                  ))}
                </div>
              </>
            )}
          </div>
        )}

        {tab === 'raw' && (
          <pre className="output-pre" style={{ maxHeight: 'none' }}>
            {currentContent}
          </pre>
        )}
      </div>
    </BatonModal>
  );
};
