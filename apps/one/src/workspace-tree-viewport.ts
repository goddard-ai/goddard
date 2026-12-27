import type { WorkspaceTreeState } from './workspace-tree-state'

export const TREE_ROW_HEIGHT = 30

/** Both native layout callbacks and the daemon response can arrive first. */
export function workspaceTreeViewport(tree: WorkspaceTreeState) {
  let restoring = true
  let revealed: number | undefined
  return {
    y: tree.getOffset(),
    height: 0,
    content: 0,
    scroll(y: number) {
      // An empty list reports zero before the first batch of rows arrives.
      if (restoring) return
      tree.setOffset(y)
      this.y = tree.getOffset()
    },
    resolve(count: number, request: number | undefined, selectedIndex: () => number) {
      if (!restoring && (request === undefined || request === revealed)) return null
      const rowsHeight = count * TREE_ROW_HEIGHT
      if (!count || this.height <= 0 || this.content < rowsHeight) return null

      let y = Math.min(this.y, Math.max(0, rowsHeight - this.height))
      if (request !== undefined && request !== revealed) {
        revealed = request
        const index = selectedIndex()
        if (index >= 0) {
          const top = index * TREE_ROW_HEIGHT
          y = Math.min(top, Math.max(y, top + TREE_ROW_HEIGHT - this.height))
        }
      }
      const previous = restoring ? 0 : this.y
      restoring = false
      this.scroll(y)
      return y === previous ? null : y
    },
  }
}
