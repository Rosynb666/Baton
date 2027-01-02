import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ComponentProps } from 'react';
import {
  ArrowUpRight,
  ChevronRight,
  FilePlus2,
  GitBranchPlus,
  Star,
  Search,
  X,
  type LucideIcon,
} from 'lucide-react';
import type { NodeKind, WorkflowGraph } from '../types';
import { BatonModal } from '../components/BatonModal';
import { isComposingKey } from '../utils/keyboard';
import type { InsertAt } from './canvas';

export interface Command {
  title: string;
  run: () => void;
  icon: LucideIcon;
  hint?: string;
  keywords?: string;
  disabled?: boolean;
}
export interface NodeItem {
  kind: NodeKind;
  title: string;
  tag: string;
  Icon: LucideIcon;
}
export const DRAG_NODE = 'application/x-baton-node';

function SearchField({
  value,
  onValueChange,
  ...inputProps
}: Omit<ComponentProps<'input'>, 'value' | 'onChange'> & {
  value: string;
  onValueChange: (value: string) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <div className="finder-field">
      <Search aria-hidden="true" />
      <input
        ref={input}
        autoComplete="off"
        spellCheck={false}
        value={value}
        onChange={(event) => onValueChange(event.target.value)}
        {...inputProps}
      />
      {value && (
        <button
          className="finder-clear"
          type="button"
          aria-label="清空搜索"
          title="清空搜索"
          onClick={() => {
            input.current?.focus();
            onValueChange('');
          }}
        >
          <X aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

function getStars(): NodeKind[] {
  try {
    const value = JSON.parse(localStorage.getItem('baton:stars') || '[]');
    return Array.isArray(value) ? value : [];
  } catch {
    return [];
  }
}
const groups: [string, NodeKind[]][] = [
  ['输入与模型', ['input', 'llm_expert', 'model_arena', 'prompt_template']],
  ['执行与校验', ['code_sandbox', 'tool_call', 'critic_gate', 'human_checkpoint']],
  ['流程控制', ['router', 'merge', 'subflow']],
];

export function Library({
  items,
  at,
  onAdd,
  onClose,
}: {
  items: NodeItem[];
  at: InsertAt;
  onAdd: (item: NodeItem) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState('');
  const [stars, setStars] = useState(getStars);
  const titleId = useId();
  const list = useRef<HTMLDivElement>(null);
  const focusedFavorite = useRef<NodeKind | null>(null);
  const term = query.trim().toLowerCase();
  const matches = items.filter(
    (i) =>
      (!at.edgeId || !['input', 'router'].includes(i.kind)) &&
      [i.title, i.kind, i.tag].join(' ').toLowerCase().includes(term)
  );
  useLayoutEffect(() => {
    if (focusedFavorite.current) {
      list.current?.querySelector<HTMLButtonElement>(`[data-star-kind="${focusedFavorite.current}"]`)?.focus();
      focusedFavorite.current = null;
    }
  }, [stars]);
  function toggle(kind: NodeKind) {
    const next = stars.includes(kind) ? stars.filter((k) => k !== kind) : [...stars, kind];
    setStars(next);
    try {
      localStorage.setItem('baton:stars', JSON.stringify(next));
    } catch {
      /* optional preference */
    }
  }
  const sections: [string, NodeKind[]][] = stars.length ? [['常用', stars], ...groups] : groups;
  const shown = sections
    .map(([label, kinds]) => ({
      label,
      items: matches.filter((i) => kinds.includes(i.kind) && (label === '常用' || !stars.includes(i.kind))),
    }))
    .filter((section) => section.items.length);
  return (
    <aside className="node-library" aria-labelledby={titleId}>
      <div className="lookup-title">
        <h2 id={titleId}>{at.edgeId ? '在线上插入节点' : '节点库'}</h2>
        <button className="tool" title="关闭" aria-label="关闭节点库" onClick={onClose}>
          <X />
        </button>
      </div>
      <SearchField
        autoFocus
        aria-label="搜索节点库"
        placeholder="搜索节点"
        value={query}
        onValueChange={setQuery}
        onKeyDown={(e) => {
          if (e.key !== 'Enter' || e.repeat || e.defaultPrevented || isComposingKey(e.nativeEvent)) return;
          if (!shown[0]) return;
          e.preventDefault();
          onAdd(shown[0].items[0]);
        }}
      />
      <div className="library-items" ref={list}>
        {shown.map((s) => (
          <section key={s.label}>
            <h3>{s.label}</h3>
            {s.items.map((item) => (
              <div className="library-entry" key={item.kind}>
                <button
                  draggable={!at.edgeId}
                  onDragStart={(e) => {
                    e.dataTransfer.setData(DRAG_NODE, item.kind);
                    e.dataTransfer.effectAllowed = 'copy';
                  }}
                  onClick={() => onAdd(item)}
                >
                  <item.Icon aria-hidden="true" />
                  <span title={item.title}>{item.title}</span>
                </button>
                <button
                  type="button"
                  data-star-kind={item.kind}
                  onClick={(event) => {
                    if (event.currentTarget === document.activeElement) focusedFavorite.current = item.kind;
                    toggle(item.kind);
                  }}
                  title={stars.includes(item.kind) ? '取消常用' : '设为常用'}
                  aria-label={`${item.title}（常用）`}
                  aria-pressed={stars.includes(item.kind)}
                >
                  <Star aria-hidden="true" />
                </button>
              </div>
            ))}
          </section>
        ))}
        <p className="finder-empty" role="status">
          {matches.length ? '' : '没有匹配的节点'}
        </p>
      </div>
      <p>
        {at.edgeId
          ? '选择一个节点，自动连接上下游。'
          : at.point
            ? '选择节点，放到刚才双击的位置。'
            : '点击添加，或拖到画布上。'}
      </p>
    </aside>
  );
}

export function Finder({
  commands,
  onClose,
  nodeOnly,
}: {
  commands: Command[];
  onClose: () => void;
  nodeOnly: boolean;
}) {
  const [query, setQuery] = useState('');
  const [index, setIndex] = useState(0);
  const listId = useId();
  const current = useRef<HTMLDivElement>(null);
  const term = query.trim().toLowerCase();
  const rows = commands.filter(
    (cmd) => !cmd.disabled && [cmd.title, cmd.keywords].join(' ').toLowerCase().includes(term)
  );
  const active = Math.min(index, rows.length - 1);
  useEffect(() => {
    current.current?.scrollIntoView?.({ block: 'nearest' });
  }, [active, query]);
  function trigger(c: Command) {
    onClose();
    c.run();
  }
  return (
    <BatonModal variant="finder" title={nodeOnly ? '定位节点' : '搜索与命令'} onClose={onClose}>
      <div className="finder-body">
        <SearchField
          data-initial-focus
          role="combobox"
          aria-label="输入关键词"
          aria-autocomplete="list"
          aria-expanded={rows.length > 0}
          aria-controls={listId}
          aria-activedescendant={active >= 0 ? `${listId}-${active}` : undefined}
          placeholder={nodeOnly ? '节点、模型或 ID' : '搜索操作、工作流或节点'}
          value={query}
          onValueChange={(value) => {
            setQuery(value);
            setIndex(0);
          }}
          onKeyDown={(e) => {
            if (e.defaultPrevented || isComposingKey(e.nativeEvent) || !rows.length) return;
            if (e.key === 'Enter' && !e.repeat) {
              e.preventDefault();
              trigger(rows[active]);
            } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
              e.preventDefault();
              setIndex((active + (e.key === 'ArrowDown' ? 1 : -1) + rows.length) % rows.length);
            }
          }}
        />
        <div className="finder-results">
          <div id={listId} role="listbox" aria-label="搜索结果" hidden={!rows.length}>
            {rows.map((c, i) => (
              <div
                key={i}
                id={`${listId}-${i}`}
                ref={i === active ? current : null}
                role="option"
                aria-selected={i === active}
                className="finder-option"
                onMouseDown={(e) => {
                  if (e.button === 0) e.preventDefault();
                }}
                onClick={() => trigger(c)}
              >
                <c.icon aria-hidden="true" />
                <span>{c.title}</span>
                {c.hint && <small>{c.hint}</small>}
                <ChevronRight aria-hidden="true" />
              </div>
            ))}
          </div>
          <p className="finder-empty" role="status">
            {rows.length ? '' : '没有匹配结果，请换个关键词。'}
          </p>
        </div>
        <div className="finder-guide">
          <span>
            <kbd>↑</kbd> <kbd>↓</kbd> 选择
          </span>
          <span>
            <kbd>↵</kbd> {nodeOnly ? '定位' : '执行'}
          </span>
        </div>
      </div>
    </BatonModal>
  );
}

// Real node positions, routes and joins are used for the previews.
function Diagram({ graph }: { graph: WorkflowGraph }) {
  const loc = useMemo(() => {
    const xs = graph.nodes.map((n) => n.position.x),
      ys = graph.nodes.map((n) => n.position.y);
    const scaled = (value: number, values: number[]) => {
      const min = Math.min(...values),
        span = Math.max(...values) - min;
      return span ? (value - min) / span : 0.5;
    };
    return new Map(
      graph.nodes.map((n) => [
        n.id,
        { x: 8 + scaled(n.position.x, xs) * 100, y: 6 + scaled(n.position.y, ys) * 30 },
      ])
    );
  }, [graph]);
  return (
    <svg className="mini-graph" viewBox="0 0 116 44" aria-hidden>
      {graph.edges
        .filter((e) => !e.is_feedback)
        .map((e) => {
          const s = loc.get(e.source),
            t = loc.get(e.target);
          if (!s || !t) return null;
          const mid = (s.x + t.x) / 2;
          return (
            <path
              key={e.id}
              d={`M${s.x} ${s.y} C${mid} ${s.y},${mid} ${t.y},${t.x} ${t.y}`}
              fill="none"
              stroke="currentColor"
            />
          );
        })}
      {graph.nodes.map((n) => {
        const p = loc.get(n.id)!;
        return (
          <rect
            key={n.id}
            x={p.x - 4}
            y={p.y - 3}
            width="8"
            height="6"
            rx="1.5"
            fill={n.kind === 'input' ? 'var(--accent)' : n.kind === 'llm_expert' ? '#9babbc' : 'currentColor'}
          />
        );
      })}
    </svg>
  );
}

export function ProjectList({
  graphs,
  activeId,
  onSelect,
  onNew,
  onGenerate,
  onClose,
}: {
  graphs: WorkflowGraph[];
  activeId: string | null;
  onSelect: (g: WorkflowGraph) => void;
  onNew: () => void;
  onGenerate: () => void;
  onClose: () => void;
}) {
  const [filter, setFilter] = useState('');
  const rows = graphs
    .filter((g) => g.name.toLowerCase().includes(filter.trim().toLowerCase()))
    .sort((a, b) => b.updated_at?.localeCompare(a.updated_at) || 0);
  return (
    <BatonModal variant="projects" title="我的工作流" onClose={onClose}>
      <div className="project-actions">
        <label className="finder-field">
          <Search />
          <input
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            data-initial-focus
            placeholder="按名称查找"
            aria-label="按名称查找"
          />
        </label>
        <button className="btn" onClick={onNew}>
          <FilePlus2 />
          新建
        </button>
        <button className="btn btn-primary" onClick={onGenerate}>
          <GitBranchPlus />
          生成工作流
        </button>
      </div>
      <div className="project-list">
        {rows.map((g) => (
          <button key={g.id} onClick={() => onSelect(g)} aria-current={g.id === activeId}>
            <Diagram graph={g} />
            <div>
              <strong>{g.name}</strong>
              <small>
                {g.id === activeId ? '当前工作流  ·  ' : ''}
                {g.nodes.length} 个节点 · {g.edges.length} 条连线
                {g.updated_at ? '  ·  ' + new Date(g.updated_at).toLocaleDateString('zh-CN') : ''}
              </small>
            </div>
            <ArrowUpRight />
          </button>
        ))}
        {!rows.length && <p>{graphs.length ? '没有匹配的工作流。' : '新建工作流或描述目标，开始编排。'}</p>}
      </div>
    </BatonModal>
  );
}
