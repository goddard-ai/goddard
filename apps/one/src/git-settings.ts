import type { RepoBranch, RepoWorktree, WakuClient } from '@waku/client'

export type GitTab = 'worktrees' | 'branches'
export type GitRow =
  | { kind: 'worktree'; key: string; entry: RepoWorktree }
  | { kind: 'branch'; key: string; entry: RepoBranch }
  | { kind: 'remote'; key: string; remote: string; expanded: boolean; count: number }

export async function readGitSettings(
  client: WakuClient,
  cwd: string,
  tab: GitTab,
): Promise<GitRow[] | null> {
  const response = await client.request({
    type: 'workspace',
    operation:
      tab === 'worktrees'
        ? { type: 'listWorktrees', cwd, skip_status: false }
        : { type: 'listRepoBranches', cwd },
  })
  if (response.type === 'workspace') {
    const result = response.result
    if (tab === 'worktrees' && result.type === 'repoWorktrees')
      return result.entries?.map((entry) => ({ kind: 'worktree', key: entry.path, entry })) ?? null
    if (tab === 'branches' && result.type === 'repoBranches')
      return (
        result.entries?.map((entry) => ({
          kind: 'branch',
          key: entry.remote ? 'remotes/' + entry.remote + '/' + entry.name : 'heads/' + entry.name,
          entry,
        })) ?? null
      )
  }
  throw Error('Unexpected repository list response')
}

export function visibleGitRows(rows: readonly GitRow[], filter: string, expanded: ReadonlySet<string>) {
  const term = filter.trim().toLowerCase()
  const visible: GitRow[] = []
  const groups = new Map<string, GitRow[]>()
  for (const row of rows) {
    if (row.kind === 'remote') continue
    if (term) {
      const values =
        row.kind === 'worktree' ? [row.entry.path, row.entry.branch] : [row.entry.name, row.entry.remote]
      if (values.some((value) => value?.toLowerCase().includes(term))) visible.push(row)
    } else if (row.kind === 'branch' && row.entry.remote) {
      const remote = row.entry.remote
      const group = groups.get(remote) ?? []
      group.push(row)
      groups.set(remote, group)
    } else visible.push(row)
  }
  for (const remote of [...groups.keys()].sort(
    (a, b) => Number(b === 'origin') - Number(a === 'origin'),
  )) {
    const group = groups.get(remote)!
    const open = expanded.has(remote)
    visible.push({ kind: 'remote', remote, key: 'group/' + remote, count: group.length, expanded: open })
    if (open) for (const row of group) visible.push(row)
  }
  return visible
}

export type GitSelection = { keys: Set<string>; anchor?: string }
export function selectGitRow(
  current: GitSelection,
  ordered: string[],
  key: string,
  modifiers: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean },
): GitSelection {
  if (modifiers.shiftKey) {
    const from = current.anchor === undefined ? -1 : ordered.indexOf(current.anchor)
    const to = ordered.indexOf(key)
    if (from >= 0 && to >= 0)
      return {
        anchor: current.anchor,
        keys: new Set(ordered.slice(Math.min(from, to), Math.max(from, to) + 1)),
      }
  } else if (modifiers.metaKey || modifiers.ctrlKey) {
    const keys = new Set(current.keys)
    if (!keys.delete(key)) keys.add(key)
    return { keys, anchor: key }
  } else if (current.keys.size === 1 && current.keys.has(key)) return { anchor: key, keys: new Set() }
  return { anchor: key, keys: new Set([key]) }
}

// Filters and collapsed remotes affect range selection, but the bulk bar
// represents the entire tab. Only a repository refresh can invalidate keys.
export function selectedGitRows(rows: readonly GitRow[], selection: GitSelection) {
  return rows.filter(
    (row): row is Exclude<GitRow, { kind: 'remote' }> =>
      row.kind !== 'remote' && selection.keys.has(row.key),
  )
}

export function retainGitSelection(previous: GitSelection, rows: readonly GitRow[]): GitSelection {
  const present = new Set(rows.map((row) => row.key))
  return {
    keys: new Set([...previous.keys].filter((key) => present.has(key))),
    anchor: previous.anchor && present.has(previous.anchor) ? previous.anchor : undefined,
  }
}
