import type { WorkflowGraph } from '../types';

type Editor = {
  workflows: WorkflowGraph[];
  activeId: string | null;
  past: WorkflowGraph[];
  future: WorkflowGraph[];
  dragging: boolean;
};

export const emptyEditor: Editor = {
  workflows: [], activeId: null, past: [], future: [], dragging: false,
};

type Action =
  | { type: 'load'; workflows: WorkflowGraph[] }
  | { type: 'open'; workflow: WorkflowGraph }
  | { type: 'delete'; id: string }
  | { type: 'saved'; original: WorkflowGraph; saved: WorkflowGraph }
  | { type: 'edit'; id: string; change: (current: WorkflowGraph) => WorkflowGraph; drag?: boolean }
  | { type: 'undo' | 'redo' };

// Keep one current draft per workflow. The canvas and selector must always see the same version.
export function editorReducer(state: Editor, action: Action): Editor {
  const { workflows, activeId, past, future } = state;
  const current = workflows.find((wf) => wf.id === activeId);
  switch (action.type) {
    case 'load':
      return { ...emptyEditor, workflows: action.workflows, activeId: action.workflows[0]?.id ?? null };
    case 'open':
      return {
        ...emptyEditor,
        activeId: action.workflow.id,
        workflows: workflows.some((wf) => wf.id === action.workflow.id)
          ? workflows
          : [action.workflow, ...workflows],
      };
    case 'delete': {
      const remaining = workflows.filter((wf) => wf.id !== action.id);
      return action.id === activeId
        ? { ...emptyEditor, workflows: remaining, activeId: remaining[0]?.id ?? null }
        : { ...state, workflows: remaining };
    }
    case 'saved':
      // A later edit or a workflow switch may have occurred during the request.
      return {
        ...state,
        workflows: workflows.map((wf) => wf === action.original ? action.saved : wf),
      };
  }
  if (!current) return state;
  const replace = (next: WorkflowGraph) =>
    workflows.map((wf) => wf.id === current.id ? next : wf);
  if (action.type === 'edit') {
    if (action.id !== activeId) return state;
    const next = action.change(current);
    if (next === current || next.id !== current.id) {
      return state.dragging && !action.drag ? { ...state, dragging: false } : state;
    }
    return {
      ...state,
      workflows: replace(next),
      past: state.dragging && action.drag !== undefined ? past : [...past.slice(-39), current],
      future: [],
      dragging: !!action.drag,
    };
  }
  const previous = action.type === 'undo' ? past.at(-1) : future[0];
  if (!previous || previous.id !== activeId) return state;
  return {
    ...state,
    workflows: replace(previous),
    past: action.type === 'undo' ? past.slice(0, -1) : [...past.slice(-39), current],
    future: action.type === 'undo' ? [current, ...future.slice(0, 39)] : future.slice(1),
    dragging: false,
  };
}
