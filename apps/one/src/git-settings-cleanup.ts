import type { WakuClient } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import type { RepositoryEntry } from './git-settings-actions'
import { readGitSettings } from './git-settings'

export type GitCleanup =
  | { kind: 'remove'; entries: { path: string; head: string; branch: string | null }[] }
  | { kind: 'delete'; entries: { name: string; sha: string }[] }

export function gitCleanup(rows: readonly RepositoryEntry[]): GitCleanup | undefined {
  if (!rows.length) return
  if (rows[0]?.kind === 'worktree') {
    const entries = []
    for (const row of rows) {
      if (row.kind !== 'worktree' || row.entry.isMain) return
      const { path, head, branch } = row.entry
      entries.push({ path, head, branch: branch ?? null })
    }
    return { kind: 'remove', entries }
  }
  const entries = []
  for (const row of rows) {
    if (row.kind !== 'branch') return
    if (row.entry.remote == null) entries.push({ name: row.entry.name, sha: row.entry.sha })
  }
  if (entries.length) return { kind: 'delete', entries }
}

export function cleanupLabel(locale: DesktopLocale, worktrees: boolean, count: number) {
  return desktopText(
    locale,
    worktrees
      ? count === 1
        ? 'projects.remove_worktree'
        : 'projects.remove_worktrees'
      : count === 1
        ? 'projects.delete_branch'
        : 'projects.delete_branches',
    { count },
  )
}

export function cleanupPrompt(locale: DesktopLocale, plan: GitCleanup) {
  const count = plan.entries.length
  const name = plan.kind === 'remove' ? plan.entries[0]!.path : plan.entries[0]!.name
  return {
    title: desktopText(locale, `projects.confirm_${plan.kind}_${count === 1 ? 'one' : 'many'}`, {
      count,
      name,
    }),
    detail: desktopText(locale, `projects.confirm_${plan.kind}_detail`),
    confirm: desktopText(locale, `common.${plan.kind}`),
    cancel: desktopText(locale, 'common.cancel'),
  }
}

type Owner = { client: WakuClient; cwd: string; current(): boolean }
function check(owner: Owner) {
  if (!owner.current() || !owner.client.connected)
    throw Error('The project changed. Reopen Git settings.')
}

export async function pruneGitWorktrees(owner: Owner) {
  check(owner)
  const response = await owner.client.request({
    type: 'workspace',
    operation: { type: 'pruneWorktrees', cwd: owner.cwd },
  })
  if (response.type !== 'workspace' || response.result.type !== 'ack')
    throw Error('The daemon did not confirm pruning.')
}

// Use the confirmed identities, never the live selection. Validate the complete
// batch before the first write, then let Git protect dirty and unmerged work.
export async function applyGitCleanup(owner: Owner, plan: GitCleanup) {
  check(owner)
  if (!plan.entries.length) throw Error('Nothing selected.')
  const { client, cwd } = owner
  const rows = await readGitSettings(client, cwd, plan.kind === 'remove' ? 'worktrees' : 'branches')
  check(owner)
  const byKey = new Map(rows?.map((row) => [row.key, row]))
  if (plan.kind === 'delete') {
    for (const entry of plan.entries) {
      const row = byKey.get('heads/' + entry.name)
      if (row?.kind !== 'branch' || row.entry.remote != null || row.entry.sha !== entry.sha)
        throw Error('The branch changed. Refresh and select it again.')
    }
    const response = await client.request({
      type: 'workspace',
      operation: {
        type: 'deleteBranches',
        cwd,
        names: plan.entries.map((entry) => entry.name),
        force: false,
      },
    })
    if (response.type !== 'workspace' || response.result.type !== 'branchDeletions')
      throw Error('The daemon did not confirm branch deletion.')
    return response.result.failures.map(({ name, error }) => name + ': ' + error)
  }
  for (const entry of plan.entries) {
    const row = byKey.get(entry.path)
    if (
      row?.kind !== 'worktree' ||
      row.entry.isMain ||
      row.entry.head !== entry.head ||
      (row.entry.branch ?? null) !== entry.branch
    )
      throw Error('The worktree changed. Refresh and select it again.')
  }
  const failures: string[] = []
  for (const { path } of plan.entries) {
    if (!owner.current() || !client.connected) {
      failures.push('The project changed. Remaining worktrees were not removed.')
      break
    }
    try {
      const response = await client.request({
        type: 'workspace',
        operation: { type: 'removeWorktree', path, force: false },
      })
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw Error('The daemon did not confirm removal.')
    } catch (error) {
      failures.push(path + ': ' + (error instanceof Error ? error.message : String(error)))
    }
  }
  return failures
}
