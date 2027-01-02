import { lazy, Suspense, useEffect, useId, useRef, useState, type ComponentType } from 'react';
import {
  Activity,
  ChevronUp,
  ChartNoAxesColumn,
  FileText,
  ListFilter,
  Terminal,
  TriangleAlert,
  Timer,
  X,
} from 'lucide-react';
import type { WorkflowGraph, WorkflowRun, NodeRunState } from '../types';
import { isComposingKey } from '../utils/keyboard';

export interface TimelineEntry {
  id: string;
  time: string;
  level: 'info' | 'ok' | 'warn' | 'err';
  text: string;
  nodeId?: string;
}

export const RUN_STATUS_TEXT: Record<string, string> = {
  running: '运行中',
  waiting_human: '待审阅',
  completed: '已完成',
  failed: '运行失败',
  cancelled: '已停止',
};
type Props = {
  workflow: WorkflowGraph | null;
  run: WorkflowRun | null;
  states: Record<string, NodeRunState>;
  entries: TimelineEntry[];
  open: boolean;
  onToggle: () => void;
  onAnalytics: () => void;
  onLocate: (id: string) => void;
  onRead: (id: string) => void;
};
function elapsed(start: string, end: string, live: boolean, now: number) {
  const t = Math.max(0, Math.floor(((live ? now : Date.parse(end)) - Date.parse(start)) / 1000));
  return Number.isFinite(t)
    ? [Math.floor(t / 60), t % 60].map((s) => String(s).padStart(2, '0')).join(':')
    : '—';
}
const views = [
  ['log', '运行日志', Terminal],
  ['results', '节点输出', FileText],
  ['errors', '错误', TriangleAlert],
  ['time', '节点耗时', Timer],
] as const;
type View = (typeof views)[number][0];

const integerFormat = { numberingSystem: 'latn' };
const usdFormat = {
  ...integerFormat,
  minimumFractionDigits: 4,
  maximumFractionDigits: 4,
  useGrouping: false,
};
const tokenFormatter = new Intl.NumberFormat(undefined, integerFormat);
const usdFormatter = new Intl.NumberFormat(undefined, usdFormat);
const metricEasing = 'cubic-bezier(0.22, 1, 0.36, 1)';
const metricSlide = { duration: 240, easing: metricEasing };
const metricFade = { duration: 140, easing: metricEasing };

type MetricProps = { value: number; usd?: boolean };

function formatMetric({ value, usd }: MetricProps) {
  return usd ? `$${usdFormatter.format(value)}` : tokenFormatter.format(value);
}

// The idle workbench can render without loading the animation code.
const AnimatedMetric = lazy<ComponentType<MetricProps>>(async () => {
  try {
    const { default: NumberFlow } = await import('@number-flow/react');
    return {
      default: ({ value, usd }: MetricProps) => (
        <NumberFlow
          value={value}
          format={usd ? usdFormat : integerFormat}
          prefix={usd ? '$' : undefined}
          transformTiming={metricSlide}
          spinTiming={metricSlide}
          opacityTiming={metricFade}
          respectMotionPreference
        />
      ),
    };
  } catch {
    return { default: formatMetric };
  }
});

function ConsoleMetric(props: MetricProps) {
  const fallback = formatMetric(props);
  if (typeof customElements === 'undefined' || typeof HTMLElement.prototype.attachShadow !== 'function') {
    return fallback;
  }
  return (
    <Suspense fallback={fallback}>
      <AnimatedMetric {...props} />
    </Suspense>
  );
}

export function RunConsole({
  workflow,
  run,
  states,
  entries,
  open,
  onToggle,
  onAnalytics,
  onLocate,
  onRead,
}: Props) {
  const [tab, setTab] = useState<View>('log');
  const [now, setNow] = useState(Date.now);
  const [filter, setFilter] = useState('');
  const trayId = useId();
  const toggle = useRef<HTMLButtonElement>(null);
  function collapse() {
    toggle.current?.focus({ preventScroll: true });
    onToggle();
  }
  useEffect(() => {
    if (run?.status !== 'running') return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [run?.status, run?.id]);
  const all = Object.values(states).filter((s) => s.status !== 'idle');
  const snapshotTotal = run?.progress_total ??
    Object.values(run?.node_states ?? {}).filter((s) => s.status !== 'idle').length;
  const total = Math.max(all.length, snapshotTotal);
  const finished = all.filter((s) => ['passed', 'cached', 'skipped'].includes(s.status)).length;
  const errors = all.filter((s) => s.status === 'failed');
  const active = all.find((s) => s.status === 'waiting_human') || all.find((s) => s.status === 'running');
  const label = (id: string) =>
    (run?.workflow_snapshot ?? workflow)?.nodes.find((n) => n.id === id)?.label || id;
  const logs = entries.filter((e) => e.text.toLowerCase().includes(filter.trim().toLowerCase()));
  const timing = all
    .filter((s) => s.output && s.status !== 'cached')
    .map((s) => ({ name: label(s.node_id), id: s.node_id, ms: s.output?.usage?.latency_ms ?? 0 }));
  const maxMs = Math.max(1, ...timing.map((n) => n.ms));
  const output = all.filter((s) => s.output || s.streaming_text);
  const detail = active ? label(active.node_id) : entries[0]?.text;
  return (
    <section className={'run-console' + (open ? ' is-open' : '')} aria-label="运行控制台">
      <div className="console-summary">
        <button ref={toggle} className="console-toggle" aria-expanded={open} aria-controls={trayId} onClick={onToggle}>
          <Terminal />
          <span>控制台</span>
          <ChevronUp className="console-chevron" />
        </button>
        <span className="rule" />
        <span className="summary-status" aria-live="polite">
          <i className={'status-dot dot-' + (run?.status === 'completed' ? 'ok' : (run?.status ?? 'idle'))} />
          {run ? RUN_STATUS_TEXT[run.status] : '就绪'}
        </span>
        {run && (
          <span className="console-progress">
            <progress
              value={finished}
              max={Math.max(1, total)}
              aria-label="节点完成进度"
              aria-valuetext={`已完成 ${finished} / ${total} 个节点`}
            />
            <span className="console-progress-value" aria-hidden="true">
              <ConsoleMetric key={run.id} value={finished} /> / {total}
            </span>
          </span>
        )}
        {detail && (
          <button
            title={detail}
            className={'last-event ' + (entries[0]?.level === 'err' ? 'log-error' : '')}
            onClick={() => (active ? onLocate(active.node_id) : onToggle())}
          >
            {detail}
          </button>
        )}
        <div className="console-spacer" />
        {run ? (
          <>
            <span className="console-clock">
              <Activity />
              {elapsed(run.started_at, run.updated_at, run.status === 'running', now)}
            </span>
            <button
              onClick={onAnalytics}
              className="console-cost"
              aria-label={`本次运行费用，${formatMetric({ value: run.total_tokens })} 个 Token，${formatMetric({
                value: run.total_cost_usd,
                usd: true,
              })}。查看费用分析`}
            >
              <ChartNoAxesColumn />
              <span className="console-token-value" aria-hidden="true">
                <ConsoleMetric key={run.id} value={run.total_tokens} /> tokens
              </span>
              <span className="console-cost-value" aria-hidden="true">
                <ConsoleMetric key={run.id} value={run.total_cost_usd} usd />
              </span>
            </button>
          </>
        ) : (
          <span className="console-counts">
            {workflow?.nodes.length ?? 0} 个节点<span>·</span>
            {workflow?.edges.length ?? 0} 条连线
          </span>
        )}
      </div>
      <div
        id={trayId}
        className="console-tray"
        hidden={!open}
        onKeyDown={(event) => {
          if (event.key !== 'Escape' || event.defaultPrevented || isComposingKey(event.nativeEvent)) return;
          event.preventDefault();
          collapse();
        }}
      >
        {open && (
          <>
            <div className="tray-controls">
              <div className="tray-tabs" role="group" aria-label="控制台视图">
                {views.map(([key, title, Icon]) => (
                  <button key={key} aria-pressed={key === tab} onClick={() => setTab(key)}>
                    <Icon />
                    {title}
                    {key === 'errors' && errors.length > 0 && (
                      <span className="tray-error-count">{errors.length}</span>
                    )}
                  </button>
                ))}
                <button onClick={onAnalytics} disabled={!workflow}>
                  <ChartNoAxesColumn />
                  费用分析
                </button>
              </div>
              <div className="tray-actions">
                {tab === 'log' && (
                  <label className="log-filter">
                    <ListFilter />
                    <input
                      aria-label="筛选日志"
                      value={filter}
                      onChange={(e) => setFilter(e.target.value)}
                      placeholder="筛选日志"
                    />
                  </label>
                )}
                <button className="tool tray-close" onClick={collapse} aria-label="收起控制台">
                  <X />
                </button>
              </div>
            </div>
            <div className="tray-list">
              {tab === 'log' &&
                (logs.length ? (
                  logs.map((e) => (
                    <div className={'tray-item ' + (e.level === 'err' ? 'log-error' : '')} key={e.id}>
                      <time>{e.time}</time>
                      <i className={'status-dot dot-' + e.level} />
                      <span>{e.text}</span>
                      {e.nodeId && <button onClick={() => onLocate(e.nodeId!)}>定位</button>}
                    </div>
                  ))
                ) : (
                  <p>{filter ? '没有匹配的日志' : '运行后会在这里记录每一步的状态。'}</p>
                ))}
              {tab === 'errors' &&
                (errors.length ? (
                  errors.map((s) => (
                    <div className="tray-item" key={s.node_id}>
                      <button onClick={() => onLocate(s.node_id)}>{label(s.node_id)}</button>
                      <span className="log-error">{s.error || '执行失败'}</span>
                    </div>
                  ))
                ) : (
                  <p>当前没有报错。</p>
                ))}
              {tab === 'results' &&
                (output.length ? (
                  output.map((s) => (
                    <div className="tray-item" key={s.node_id}>
                      <button onClick={() => onRead(s.node_id)}>{label(s.node_id)}</button>
                      <span className="one-line">{s.output?.content || s.streaming_text}</span>
                    </div>
                  ))
                ) : (
                  <p>节点有输出后，可在这里打开阅读器。</p>
                ))}
              {tab === 'time' &&
                (timing.length ? (
                  timing
                    .sort((a, b) => b.ms - a.ms)
                    .map((n) => (
                      <div key={n.id} className="tray-item tray-time">
                        <button onClick={() => onLocate(n.id)}>{n.name}</button>
                        <progress value={n.ms} max={maxMs} />
                        <time>{n.ms.toLocaleString()} ms</time>
                      </div>
                    ))
                ) : (
                  <p>运行后显示各节点报告的耗时，跳过缓存命中项。</p>
                ))}
            </div>
          </>
        )}
      </div>
    </section>
  );
}
