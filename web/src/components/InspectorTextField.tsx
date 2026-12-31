import React, { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Braces, Expand, Minimize2 } from 'lucide-react';
import type { WorkflowEdge, WorkflowNode } from '../types';
import { isComposingKey } from '../utils/keyboard';

export function upstreamNodes(id: string, nodes: WorkflowNode[], edges?: WorkflowEdge[]) {
  if (!edges) return nodes.filter((node) => node.id !== id);
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const parents = new Map<string, string[]>();
  for (const edge of edges) {
    if (edge.is_feedback) continue;
    if (!parents.has(edge.target)) parents.set(edge.target, []);
    parents.get(edge.target)!.push(edge.source);
  }
  // Direct parents first, with one entry per ancestor even when branches meet.
  const visited = new Set([id]);
  const queue = [id];
  const result: WorkflowNode[] = [];
  for (const item of queue) {
    for (const source of parents.get(item) ?? []) {
      const parent = byId.get(source);
      if (!visited.has(source) && parent) {
        visited.add(source);
        result.push(parent);
        queue.push(source);
      }
    }
  }
  return result;
}

type Variable = { key: string; label: string };
export function promptVariables(ancestors: WorkflowNode[]): Variable[] {
  return [
    { key: 'input', label: '直接上游的合并内容' },
    ...ancestors
      .filter((n) => /^[a-zA-Z_][a-zA-Z0-9_]*$/.test(n.id) && !['input', 'revision_feedback'].includes(n.id))
      .map((n) => ({ key: n.id + '.output', label: n.label })),
    { key: 'revision_feedback', label: '本轮修订意见' },
  ];
}

interface TextFieldProps {
  label: string;
  value: string;
  onChange: (value: string) => void;
  rows?: number;
  placeholder?: string;
  variables?: Variable[];
  code?: boolean;
}

function markVariables(value: string) {
  return value.split(/(\{\{[^{}]*\}\})/g).map((part, i) => (i % 2 ? <mark key={i}>{part}</mark> : part));
}

function TextArea({
  label,
  value,
  onChange,
  variables,
  rows = 4,
  placeholder,
  code,
  expanded = false,
  toggle,
}: TextFieldProps & { expanded?: boolean; toggle: (event: React.MouseEvent<HTMLButtonElement>) => void }) {
  const id = useId();
  const field = useRef<HTMLTextAreaElement>(null);
  const highlighter = useRef<HTMLPreElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState<string | null>(null);
  const [index, setIndex] = useState(0);
  const caret = useRef<number | null>(null);
  const options =
    variables?.filter(
      ({ key, label }) =>
        query === '' || (query != null && (key + ' ' + label).toLowerCase().includes(query.toLowerCase()))
    ) ?? [];
  const show = options.length > 0;
  // Keep the same rough character heuristic as the server's compiled preview.
  const estimate = variables ? Math.ceil(Array.from(value).length / 3.2) : 0;

  const syncScroll = () => {
    if (!field.current || !highlighter.current) return;
    highlighter.current.scrollTop = field.current.scrollTop;
    highlighter.current.scrollLeft = field.current.scrollLeft;
  };
  useLayoutEffect(() => {
    if (caret.current != null && field.current) {
      field.current.setSelectionRange(caret.current, caret.current);
      caret.current = null;
    }
    syncScroll();
  }, [value, query]);
  useEffect(() => {
    if (show) menu.current?.children[index]?.scrollIntoView?.({ block: 'nearest' });
  }, [show, index]);
  const partial = (el: HTMLTextAreaElement) =>
    el.value.slice(0, el.selectionStart).match(/\{\{[ \t]*([a-zA-Z0-9_.]*)$/);

  const insert = (item: Variable) => {
    const el = field.current;
    if (!el) return;
    const match = partial(el);
    const before = value.slice(0, el.selectionStart - (match?.[0].length ?? 0));
    let after = value.slice(el.selectionEnd);
    if (match) after = after.replace(/^[ \t]*\}\}/, '');
    const token = '{{ ' + item.key + ' }}';
    caret.current = before.length + token.length;
    el.focus();
    setQuery(null);
    onChange(before + token + after);
  };

  const suggest = (el: HTMLTextAreaElement) => {
    if (!variables) return;
    setQuery(partial(el)?.[1] ?? null);
    setIndex(0);
  };
  const onKey = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (isComposingKey(event.nativeEvent) || !variables) return;
    if (event.ctrlKey && event.code === 'Space') {
      event.preventDefault();
      setIndex(0);
      setQuery('');
      return;
    }
    if (!show) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      setQuery(null);
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      setIndex((index + (event.key === 'ArrowDown' ? 1 : -1) + options.length) % options.length);
    } else if (event.key === 'Enter' && !event.metaKey && !event.ctrlKey) {
      event.preventDefault();
      insert(options[index] ?? options[0]);
    } else if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) {
      setQuery(null);
    }
  };

  return (
    <div
      className={'inspect-editor' + (expanded ? ' is-expanded' : '')}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) setQuery(null);
      }}
    >
      <div className="inspect-editor-head">
        <label htmlFor={id}>{label}</label>
        {variables && (
          <>
            <span className="inspect-estimate" title="按当前文字长度估算，不含上游实际内容">
              约 {estimate.toLocaleString()} token
            </span>
            <button
              type="button"
              className="inspect-icon"
              title="插入变量，也可输入 {{"
              aria-label={'在' + label + '插入变量'}
              aria-controls={show ? id + '-options' : undefined}
              aria-expanded={show}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => {
                field.current?.focus();
                setQuery(show ? null : '');
                setIndex(0);
              }}
            >
              <Braces size={16} strokeWidth={1.5} />
            </button>
          </>
        )}
        <button
          type="button"
          className="inspect-icon"
          onClick={toggle}
          aria-label={(expanded ? '收起' : '放大') + label}
          title={expanded ? '收起编辑器（Esc）' : '放大编辑器'}
        >
          {expanded ? <Minimize2 size={16} strokeWidth={1.5} /> : <Expand size={16} strokeWidth={1.5} />}
        </button>
      </div>
      <div className={'inspect-write' + (code ? ' code' : '')}>
        {variables && (
          <pre ref={highlighter} aria-hidden="true">
            {markVariables(value)}
            {'\n'}
          </pre>
        )}
        <textarea
          ref={field}
          id={id}
          value={value}
          rows={rows}
          spellCheck={false}
          aria-autocomplete={variables ? 'list' : undefined}
          aria-controls={show ? id + '-options' : undefined}
          aria-activedescendant={show ? id + '-item-' + index : undefined}
          placeholder={placeholder}
          onChange={(e) => {
            onChange(e.currentTarget.value);
            if (!(e.nativeEvent as InputEvent).isComposing) suggest(e.currentTarget);
          }}
          onCompositionEnd={(e) => suggest(e.currentTarget)}
          onClick={() => setQuery(null)}
          onKeyDown={onKey}
          onScroll={syncScroll}
        />
        {show && (
          <div
            id={id + '-options'}
            className="inspect-options"
            ref={menu}
            role="listbox"
            aria-label="插入变量"
          >
            {options.map((item, i) => (
              <button
                type="button"
                key={item.key}
                id={id + '-item-' + i}
                role="option"
                aria-selected={i === index}
                tabIndex={-1}
                title={item.key + ' · ' + item.label}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => insert(item)}
              >
                <code>{item.key}</code>
                <span>{item.label}</span>
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

export function InspectorTextField(props: TextFieldProps) {
  const [expanded, setExpanded] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const close = () => setExpanded(false);
  useLayoutEffect(() => {
    const el = dialog.current;
    if (!expanded || !el) return;
    el.showModal();
    el.querySelector('textarea')?.focus();
    return () => {
      el.close();
      trigger.current?.focus({ preventScroll: true });
    };
  }, [expanded]);

  return (
    <>
      <TextArea
        {...props}
        toggle={(event) => {
          trigger.current = event.currentTarget;
          setExpanded(true);
        }}
      />
      {expanded &&
        createPortal(
          <dialog
            ref={dialog}
            role="dialog"
            aria-modal="true"
            aria-label={props.label}
            className="inspect-dialog"
            onCancel={(e) => {
              e.preventDefault();
              close();
            }}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (isComposingKey(e.nativeEvent)) return;
              if (e.key === 'Escape') {
                e.preventDefault();
                close();
              }
              if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') e.preventDefault();
            }}
          >
            <TextArea {...props} expanded toggle={close} />
            <footer>
              <span>{props.variables ? '输入 {{ 插入变量。' : ''}修改已同步到草稿。</span>
              <button className="btn btn-primary" type="button" onClick={close}>
                完成
              </button>
            </footer>
          </dialog>,
          document.body
        )}
    </>
  );
}
