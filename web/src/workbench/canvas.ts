import type { NodeRunState, WorkflowGraph, WorkflowNode, WorkflowEdge } from '../types';

export type Point = { x: number; y: number };
export type InsertAt = { point?: Point; edgeId?: string };
export const CARD_WIDTH = 260;
export const CARD_HEIGHT = 152;
export function freePosition(nodes: WorkflowNode[], point: Point) {
  const x = Math.round((point.x - CARD_WIDTH / 2) / 8) * 8;
  const y = Math.round((point.y - CARD_HEIGHT / 2) / 8) * 8;
  const fits = (a: number, b: number) =>
    !nodes.some(
      (n) =>
        Math.abs(n.position.x - a) < 284 &&
        Math.abs(n.position.y - b) <
          (n.kind === 'router' ? Math.max(208, 56 + (n.config.routes?.length ?? 0) * 40) : 208)
    );
  if (fits(x, y)) return { x, y };
  // Search around the point, avoiding a jump back to the graph origin.
  for (let ring = 1; ; ring++) {
    for (let offset = 0; offset <= ring; offset++) {
      for (const sign of [-1, 1])
        for (const other of [-1, 1]) {
          for (const [dx, dy] of [
            [ring, offset],
            [offset, ring],
          ]) {
            const a = x + sign * dx * 160,
              b = y + other * dy * 112;
            if (fits(a, b)) return { x: a, y: b };
          }
        }
    }
  }
}

export function insertBetween(
  g: WorkflowGraph,
  edge: WorkflowEdge,
  added: WorkflowNode,
  nextId: string
): WorkflowGraph {
  const source = g.nodes.find((n) => n.id === edge.source)!;
  const target = g.nodes.find((n) => n.id === edge.target)!;
  const gap = target.position.x - source.position.x;
  const shift = gap > 0 ? Math.max(0, 640 - gap) : 0;
  const nodes = g.nodes.map((n) =>
    shift && n.position.x >= target.position.x
      ? { ...n, position: { ...n.position, x: n.position.x + shift } }
      : n
  );
  const desired = {
    x: (source.position.x + target.position.x + shift) / 2 + CARD_WIDTH / 2,
    y: (source.position.y + target.position.y) / 2 + CARD_HEIGHT / 2,
  };
  const position = freePosition(nodes, desired);
  const edges = g.edges.flatMap((e) =>
    e.id === edge.id
      ? [
          { ...e, target: added.id, target_handle: null },
          {
            id: nextId,
            source: added.id,
            target: e.target,
            target_handle: e.target_handle,
            is_feedback: false,
          },
        ]
      : [e]
  );
  return { ...g, nodes: [...nodes, { ...added, position }], edges };
}

export function linkState(e: WorkflowEdge, states: Record<string, NodeRunState>) {
  const from = states[e.source],
    to = states[e.target];
  const data = from?.output?.structured_data as
    | { selected_handle?: string; boundary_outputs?: Record<string, unknown> }
    | undefined;
  const off =
    from?.status === 'skipped' ||
    to?.status === 'skipped' ||
    !!(e.source_handle && data?.selected_handle && e.source_handle !== data.selected_handle) ||
    data?.boundary_outputs?.[e.id] === null;
  const ready = from?.status === 'passed' || from?.status === 'cached';
  const live =
    !off &&
    (e.is_feedback
      ? from?.status === 'revision_requested' && to?.status === 'running'
      : ready && to?.status === 'running');
  const stroke = off
    ? 'var(--canvas-edge-muted)'
    : live
      ? 'var(--accent)'
      : e.is_feedback
        ? 'var(--sem-critic)'
        : ready && to?.status && ['passed', 'cached', 'waiting_human'].includes(to.status)
          ? 'var(--sem-positive)'
          : 'var(--canvas-edge)';
  return { live, stroke };
}

export function motionTime() {
  return window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ? 0 : 180;
}
