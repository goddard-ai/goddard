import type { GitTab } from './git-settings'

export const gitColumns = {
  worktrees: ['name', 'branch', 'changes', 'tasks', 'updated'],
  branches: ['branch', 'pull_request', 'divergence', 'last_commit', 'updated'],
} as const

// The branch name is flexible on Branches, but fixed on Worktrees.
const defaults = {
  worktrees: { branch: 160, changes: 64, tasks: 64, updated: 76 },
  branches: { pull_request: 56, divergence: 96, updated: 76 },
} as const
export type GitColumn = (typeof gitColumns)[GitTab][number]
export type ColumnWidths = Partial<Record<GitColumn, number>>
export const minimumColumnWidth = 40

export function gitColumnWidths(tab: GitTab, overrides: ColumnWidths = {}) {
  const fixed: ColumnWidths = defaults[tab]
  const widths: ColumnWidths = {}
  for (const column of gitColumns[tab]) {
    const initial = fixed[column]
    if (initial !== undefined)
      widths[column] = Math.max(minimumColumnWidth, overrides[column] ?? initial)
  }
  return widths
}

export function columnKey(
  width: number,
  event: { key: string; metaKey?: boolean; ctrlKey?: boolean; altKey?: boolean; shiftKey?: boolean },
) {
  if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return
  if (event.key === 'ArrowLeft') return Math.max(minimumColumnWidth, width - 16)
  if (event.key === 'ArrowRight') return width + 16
}

export function draggedColumn(start: { x: number; width: number }, x: number) {
  return Math.max(minimumColumnWidth, start.width + (x - start.x))
}
