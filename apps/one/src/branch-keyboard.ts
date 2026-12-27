import type { BranchEntry } from '@waku/client'
import { branchRows, type BranchChoice } from './branch-choice'

type Row = { name: string | null; enabled: boolean; selected: boolean }
export type BranchCursor = {
  rows: Row[]
  index: number
  query: string
  armed: boolean
  cycled: boolean
}

export function branchOptions(
  branches: readonly BranchEntry[],
  selected: string,
  mode: BranchChoice['mode'],
  query: string,
  armed: boolean,
  now = Math.floor(Date.now() / 1000),
): BranchCursor {
  const rows: Row[] = branchRows(branches, selected, query, now).map((branch) => ({
    name: branch.name,
    selected: branch.name === selected,
    enabled: mode !== 'checkout' || !branch.checked_out_elsewhere,
  }))
  if (mode === 'checkout') rows.push({ name: null, enabled: true, selected: false })
  const index = query.trim()
    ? rows.findIndex((row) => row.enabled)
    : rows.findIndex((row) => row.selected && row.enabled)
  return {
    rows,
    index: index < 0 ? rows.findIndex((row) => row.enabled) : index,
    query,
    armed,
    cycled: false,
  }
}

export function stepBranch(cursor: BranchCursor, direction: 1 | -1, chord = false) {
  const { rows } = cursor
  let index = cursor.index
  for (let i = 0; i < rows.length; i++) {
    index = (index + direction + rows.length) % rows.length
    if (rows[index]?.enabled) return { ...cursor, index, cycled: chord || cursor.cycled }
  }
  return cursor
}

// Only a repeated shortcut commits on release. A tap leaves search focused.
export function releaseBranch(cursor: BranchCursor, held: boolean) {
  if (!cursor.armed || held) return 'ignore'
  return cursor.cycled ? 'commit' : 'search'
}
