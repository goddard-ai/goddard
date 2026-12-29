import type { SyncProject } from './palette-sync'
import { checkedSearchWorkspace, type SearchWorkspace } from './worktree-search'
import { createDetachedWorktree, type WorktreeOptions } from './draft-workspace'
import { readGitSettings, type GitRow } from './git-settings'

export type RepositoryEntry = Exclude<GitRow, { kind: 'remote' }>
export type GitDraft = { worktree: SearchWorkspace } | { fixBranch: string }

export function rowRef(row: RepositoryEntry) {
  if (row.kind === 'worktree') return row.entry.path
  return (row.entry.remote ? row.entry.remote + '/' : '') + row.entry.name
}

async function checkedBase(project: SyncProject, row: Extract<GitRow, { kind: 'branch' }>) {
  if (!project.current()) throw Error('The project changed. Reopen Git settings.')
  const branches = await readGitSettings(project.client, project.cwd, 'branches')
  if (
    !project.current() ||
    !branches?.some(
      (candidate) =>
        candidate.kind === 'branch' &&
        candidate.key === row.key &&
        candidate.entry.sha === row.entry.sha,
    )
  )
    throw Error('The branch changed. Refresh and select it again.')
  return rowRef(row)
}

export async function startGitDraft(
  project: SyncProject,
  row: RepositoryEntry,
  start: (draft: GitDraft) => void,
) {
  if (row.kind === 'branch') {
    const fixBranch = await checkedBase(project, row)
    if (project.current()) start({ fixBranch })
    return
  }
  if (row.entry.isMain) throw Error('Select a linked worktree.')
  const worktree = await checkedSearchWorkspace(project, row.entry)
  if (project.current()) start({ worktree })
}

export async function createGitCheckout(
  project: SyncProject,
  row: Extract<GitRow, { kind: 'branch' }>,
  preferences: WorktreeOptions,
) {
  const base = await checkedBase(project, row)
  if (!project.current()) throw Error('The project changed. Reopen Git settings.')
  return createDetachedWorktree(project.client, project.cwd, base, preferences)
}
