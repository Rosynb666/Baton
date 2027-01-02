import { BaseEdge, getBezierPath, useStore, type EdgeProps } from '@xyflow/react';
import type { CSSProperties } from 'react';
import './canvas-cards.css';

type LinkData = {
  feedback?: boolean;
  live?: boolean;
  zoom?: number;
  onInsert?: (edgeId: string) => void;
};

// Return paths pass below the nodes between the reviewer and the revision
// target. Round the corners in graph coordinates to keep the loop readable.
function returnPath(sx: number, sy: number, tx: number, ty: number, y: number) {
  const r = 16;
  const left = tx - 24;
  const right = sx + 24;
  const sign = right > left ? 1 : -1;
  const bend = Math.min(r, Math.abs(right - left) / 2);
  return [
    `M ${sx} ${sy} H ${right - r} Q ${right} ${sy} ${right} ${sy + r}`,
    `V ${y - bend} Q ${right} ${y} ${right - sign * bend} ${y}`,
    `H ${left + sign * bend} Q ${left} ${y} ${left} ${y - bend}`,
    `V ${ty + r} Q ${left} ${ty} ${left + r} ${ty} H ${tx}`,
  ].join(' ');
}

export function BatonEdge(props: EdgeProps) {
  const { id, sourceX: sx, sourceY: sy, targetX: tx, targetY: ty, style, label, selected } = props;
  const { feedback, live, zoom, onInsert } = (props.data ?? {}) as LinkData;
  const scale = useStore((s) => Math.round(s.transform[2] * 20) / 20);
  const unit = 1 / Math.max(0.4, Math.min(1, zoom || scale));
  const insertable = !!onInsert && !feedback;
  const returning = feedback || tx < sx;
  const bottom = useStore((s) => {
    if (!returning) return 0;
    let floor = Math.max(sy, ty) + 76;
    for (const n of s.nodeLookup.values()) {
      const { x, y } = n.internals.positionAbsolute;
      if (x < Math.max(sx, tx) && x + (n.measured.width || 260) > Math.min(sx, tx)) {
        floor = Math.max(floor, y + (n.measured.height || 152));
      }
    }
    return floor;
  });
  const [curve, cx, cy] = getBezierPath(props);
  const lane = bottom + 40 * unit;
  const path = returning ? returnPath(sx, sy, tx, ty, lane) : curve;
  const x = returning ? (sx + tx) / 2 : cx;
  const y = returning ? lane : cy;
  const direction = returning ? (sx > tx ? 180 : 0) : (Math.atan2(ty - sy, (tx - sx) * 0.5) * 180) / Math.PI;
  const text = typeof label === 'string' ? label : '';
  const width = Array.from(text).reduce((w, ch) => w + (ch.charCodeAt(0) > 255 ? 11 : 7), 0);
  const showLabel = text && (returning || Math.abs(tx - sx) >= (width + 16) * unit);
  const showDirection = returning || Math.hypot(tx - sx, ty - sy) >= 6 * unit;
  const color = style?.stroke || (feedback ? 'var(--sem-critic)' : 'var(--canvas-edge)');
  const isLive = live ?? props.animated;
  const [dash, gap] = feedback ? [5, 4] : [7, 5];
  const linkStyle = {
    ...style,
    stroke: 'currentColor',
    strokeWidth: (isLive || selected ? 2.25 : 1.5) * unit,
    strokeDasharray: feedback || isLive ? `${dash * unit} ${gap * unit}` : 'none',
    strokeLinecap: 'round',
  } satisfies CSSProperties;
  const insert = () => {
    if (insertable) onInsert(id);
  };
  return (
    <g
      className={`baton-link${isLive ? ' is-live' : ''}${selected ? ' is-selected' : ''}`}
      style={{ '--link-ink': color, '--link-travel': -2 * (dash + gap) * unit } as CSSProperties}
      onDoubleClick={
        insertable
          ? (event) => {
              event.stopPropagation();
              insert();
            }
          : undefined
      }
    >
      {text && <title>{text}</title>}
      <BaseEdge id={id} path={path} style={linkStyle} interactionWidth={18 * unit} />
      <g transform={`translate(${x} ${y}) scale(${unit})`}>
        {showDirection && (
          <polyline
            className="baton-direction"
            transform={`rotate(${direction})`}
            points="-2,-3.5 2,0 -2,3.5"
            stroke="currentColor"
            strokeWidth={1.8}
            strokeLinecap="round"
            strokeLinejoin="round"
            fill="none"
            pointerEvents="none"
          />
        )}
        {showLabel && (
          <text className="baton-link-label" y={-10} textAnchor="middle" pointerEvents="none">
            {text}
          </text>
        )}
        {insertable && (
          <g
            className="baton-link-insert nodrag nopan"
            tabIndex={0}
            role="button"
            aria-label="在连线上添加节点"
            onKeyDown={(e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.stopPropagation();
                e.preventDefault();
                insert();
              }
            }}
            onClick={(e) => {
              e.stopPropagation();
              insert();
            }}
            onDoubleClick={(e) => e.stopPropagation()}
          >
            <title>插入节点</title>
            <circle r={11} fill="var(--bg-surface)" stroke="currentColor" strokeWidth={1.5} />
            <path d="M -4 0 H 4 M 0 -4 V 4" stroke="currentColor" strokeWidth={1.5} strokeLinecap="round" />
          </g>
        )}
      </g>
    </g>
  );
}
