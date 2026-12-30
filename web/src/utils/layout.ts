import type { WorkflowGraph } from '../types';

/**
 * Deterministic layered DAG auto-layout (left-to-right horizontal signal flow).
 * Ignores Critic Loop feedback edges so back-edges never break layering.
 */
export function autoLayoutWorkflow(wf: WorkflowGraph): WorkflowGraph {
  const parents = new Map<string, string[]>();
  const children = new Map<string, string[]>();
  const inDegree = new Map<string, number>();

  for (const n of wf.nodes) {
    parents.set(n.id, []);
    children.set(n.id, []);
    inDegree.set(n.id, 0);
  }

  for (const e of wf.edges) {
    if (e.is_feedback) continue;
    if (!parents.has(e.target) || !children.has(e.source)) continue;
    parents.get(e.target)!.push(e.source);
    children.get(e.source)!.push(e.target);
    inDegree.set(e.target, (inDegree.get(e.target) ?? 0) + 1);
  }

  // Topological longest-path depth assignment
  const depth = new Map<string, number>();
  const queue: string[] = [];
  for (const n of wf.nodes) {
    if ((inDegree.get(n.id) ?? 0) === 0) {
      depth.set(n.id, 0);
      queue.push(n.id);
    }
  }

  while (queue.length > 0) {
    const curr = queue.shift()!;
    const currDepth = depth.get(curr) ?? 0;
    for (const next of children.get(curr) ?? []) {
      const candidate = currDepth + 1;
      if (candidate > (depth.get(next) ?? 0)) {
        depth.set(next, candidate);
      }
      const nextDeg = (inDegree.get(next) ?? 1) - 1;
      inDegree.set(next, nextDeg);
      if (nextDeg === 0) {
        queue.push(next);
      }
    }
  }

  // Group nodes by column (preserve relative vertical order from existing Y)
  const columns = new Map<number, string[]>();
  for (const n of wf.nodes) {
    const col = depth.get(n.id) ?? 0;
    if (!columns.has(col)) columns.set(col, []);
    columns.get(col)!.push(n.id);
  }

  const posById = new Map<string, { x: number; y: number }>();
  const nodeById = new Map(wf.nodes.map((n) => [n.id, n]));
  const COL_PITCH = 320;
  const ROW_PITCH = 216;
  const CENTER_Y = 240;

  for (const [col, ids] of columns.entries()) {
    ids.sort((a, b) => (nodeById.get(a)?.position.y ?? 0) - (nodeById.get(b)?.position.y ?? 0));
    const totalHeight = (ids.length - 1) * ROW_PITCH;
    const startY = CENTER_Y - totalHeight / 2;
    ids.forEach((id, rowIdx) => {
      posById.set(id, {
        x: 40 + col * COL_PITCH,
        y: Math.round(startY + rowIdx * ROW_PITCH),
      });
    });
  }

  return {
    ...wf,
    nodes: wf.nodes.map((n) => ({
      ...n,
      position: posById.get(n.id) ?? n.position,
    })),
  };
}
