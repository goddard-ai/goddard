import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  gitCleanup,
  applyGitCleanup,
  cleanupLabel,
  cleanupPrompt,
  pruneGitWorktrees,
} from './git-settings-cleanup'

function worktree(path: string, isMain = false) {
  return { kind: 'worktree', key: path, entry: { path, head: 'a', branch: null, isMain } } as const
}
function branch(name: string, remote: string | null = null) {
  return {
    kind: 'branch',
    key: remote ? 'remotes/' + remote + '/' + name : 'heads/' + name,
    entry: { name, sha: 'b', remote },
  } as const
}

function fixture(replies: unknown[], current = () => true) {
  const ops: unknown[] = []
  const client = {
    connected: true,
    request: async ({ operation }: { operation: unknown }) => {
      ops.push(operation)
      const result = replies.shift()
      if (result instanceof Error) throw result
      return { type: 'workspace', result }
    },
  } as unknown as WakuClient
  return { owner: { client, cwd: '/repo', current }, ops }
}

test('cleanup excludes tracking refs, rejects the main checkout and freezes the confirmed targets', () => {
  const linked = worktree('/one')
  expect(gitCleanup([])).toBeUndefined()
  expect(gitCleanup([linked, worktree('/main', true)])).toBeUndefined()
  expect(gitCleanup([branch('dev', 'origin')])).toBeUndefined()
  expect(gitCleanup([linked, branch('dev')])).toBeUndefined()
  const local = branch('dev')
  const plan = gitCleanup([local, branch('dev', 'origin')])!
  Object.assign(local.entry, { name: 'other' })
  expect(plan).toEqual({ kind: 'delete', entries: [{ name: 'dev', sha: 'b' }] })
  expect(cleanupPrompt('en', plan).title).toBe('Delete dev?')
  expect(cleanupLabel('en', false, 1)).toBe('Delete branch')
  expect(cleanupPrompt('en', gitCleanup([linked])!).title).toBe('Remove /one?')
  const many = gitCleanup([linked, worktree('/two')])!
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    expect(cleanupLabel(locale, true, 2)).toContain('2')
    expect(cleanupPrompt(locale, many).title).toContain('2')
  }
})

test('a changed checkout invalidates the whole selection before any write', async () => {
  const a = worktree('/one'),
    b = worktree('/two')
  for (const changed of [
    [],
    [{ ...b.entry, isMain: true }],
    [{ ...b.entry, head: 'new' }],
    [{ ...b.entry, branch: 'topic' }],
  ]) {
    const { owner, ops } = fixture([{ type: 'repoWorktrees', entries: [a.entry, ...changed] }])
    await expect(applyGitCleanup(owner, gitCleanup([a, b])!)).rejects.toThrow('worktree changed')
    expect(ops).toEqual([{ type: 'listWorktrees', cwd: '/repo', skip_status: false }])
  }
})

test('worktree cleanup reports individual refusals, never forces, and stops after a project switch', async () => {
  const rows = ['/a', '/b', '/c'].map((path) => worktree(path))
  let checks = 0
  const { owner, ops } = fixture(
    [
      { type: 'repoWorktrees', entries: rows.map((row) => row.entry) },
      new Error('dirty'),
      { type: 'ack' },
    ],
    () => ++checks <= 4,
  )
  const failures = await applyGitCleanup(owner, gitCleanup(rows)!)
  expect(failures[0]).toBe('/a: dirty')
  expect(failures[1]).toContain('project changed')
  expect(ops.slice(1)).toEqual([
    { type: 'removeWorktree', path: '/a', force: false },
    { type: 'removeWorktree', path: '/b', force: false },
  ])
})

test('local branch deletion rechecks tips and reports refusals without retrying', async () => {
  const local = branch('dev'),
    remote = branch('dev', 'origin')
  const plan = gitCleanup([remote, local])!
  const { owner, ops } = fixture([
    { type: 'repoBranches', entries: [remote.entry, local.entry] },
    { type: 'branchDeletions', failures: [{ name: 'dev', error: 'checked out' }] },
  ])
  expect(await applyGitCleanup(owner, plan)).toEqual(['dev: checked out'])
  expect(ops).toEqual([
    { type: 'listRepoBranches', cwd: '/repo' },
    { type: 'deleteBranches', names: ['dev'], force: false, cwd: '/repo' },
  ])
  const moved = fixture([
    { type: 'repoBranches', entries: [remote.entry, { ...local.entry, sha: 'new' }] },
  ])
  await expect(applyGitCleanup(moved.owner, plan)).rejects.toThrow('branch changed')
  expect(moved.ops).toHaveLength(1)
})

test('pruning targets the current project and requires acknowledgement', async () => {
  const stale = fixture([], () => false)
  await expect(pruneGitWorktrees(stale.owner)).rejects.toThrow('project changed')
  expect(stale.ops).toHaveLength(0)
  const wrong = fixture([{ type: 'bool', value: true }])
  await expect(pruneGitWorktrees(wrong.owner)).rejects.toThrow('confirm pruning')
  expect(wrong.ops).toEqual([{ type: 'pruneWorktrees', cwd: '/repo' }])
})
