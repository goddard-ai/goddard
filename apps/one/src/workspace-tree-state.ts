import { fittedTreeWidth, TREE_DEFAULT_WIDTH } from './workspace-tree-width'

type TreeState = { visible: boolean; expanded: readonly string[]; width: number }

/** Keep each task's tree independent while its panel is unmounted. */
export function createWorkspaceTreeState() {
  let state: TreeState = { visible: false, expanded: [], width: TREE_DEFAULT_WIDTH }
  let revealed: string | null = null
  const listeners = new Set<() => void>()
  function update(next: TreeState) {
    state = next
    for (const listener of listeners) listener()
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    setVisible(visible: boolean) {
      if (visible !== state.visible) update({ ...state, visible })
    },
    setWidth(width: number) {
      const next = fittedTreeWidth(0, width)
      if (next !== state.width) update({ ...state, width: next })
    },
    toggle(path: string) {
      const expanded = state.expanded.includes(path)
        ? state.expanded.filter((item) => item !== path)
        : [...state.expanded, path]
      update({ ...state, expanded })
    },
    reveal(selection: string, parents: readonly string[], force = false) {
      if (selection === revealed && !force) return
      revealed = selection
      const expanded = [...new Set([...state.expanded, ...parents])]
      if (expanded.length !== state.expanded.length) update({ ...state, expanded })
    },
  }
}

export type WorkspaceTreeState = ReturnType<typeof createWorkspaceTreeState>

const trees = new Map<string, WorkspaceTreeState>()

export function workspaceTreeState(daemon: string, task: string, root: string): WorkspaceTreeState {
  const key = JSON.stringify([daemon, task, root])
  let tree = trees.get(key)
  if (!tree) {
    tree = createWorkspaceTreeState()
    trees.set(key, tree)
  }
  return tree
}
