import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  createGitCheckout,
  startGitDraft,
  type RepositoryEntry,
  type GitDraft,
} from './git-settings-actions'

const branch = {
  kind: 'branch',
  key: 'remotes/origin/topic',
  entry: { name: 'topic', remote: 'origin', sha: 'abc' },
} as const
const tree = {
  kind: 'worktree',
  key: '/linked',
  entry: { path: '/linked', head: 'abc', branch: 'feature', isMain: false },
} as const
const preferences = { syncDefault: true, syncBranches: ['release'] }

function fixture(row: RepositoryEntry, current = () => true) {
  const operations: unknown[] = []
  const client = {
    request: async ({ operation }: { operation: { type: string } }) => {
      operations.push(operation)
      if (operation.type === 'createWorktree')
        return {
          type: 'workspace',
          result: {
            type: 'worktreeCreated',
            worktree: { name: 'new', path: '/new', lfs_skipped: true },
          },
        }
      return {
        type: 'workspace',
        result: { type: row.kind === 'branch' ? 'repoBranches' : 'repoWorktrees', entries: [row.entry] },
      }
    },
  } as unknown as WakuClient
  return {
    scope: {
      client,
      current,
      daemon: 'local',
      projectId: 'id',
      name: 'project',
      id: 'id',
      cwd: '/repo',
    },
    operations,
  }
}

test('starting a draft checks the current tracking branch without creating a checkout', async () => {
  const { scope, operations } = fixture(branch)
  const drafts: GitDraft[] = []
  await startGitDraft(scope, branch, (draft) => drafts.push(draft))
  expect(drafts).toEqual([{ fixBranch: 'origin/topic' }])
  expect(operations).toEqual([{ type: 'listRepoBranches', cwd: '/repo' }])
})

test('explicit create forwards sync preferences and preserves the daemon LFS warning', async () => {
  const { scope, operations } = fixture(branch)
  const checkout = await createGitCheckout(scope, branch, preferences)
  expect(checkout.lfs_skipped).toBe(true)
  expect(operations).toEqual([
    { type: 'listRepoBranches', cwd: '/repo' },
    {
      type: 'createWorktree',
      project_path: '/repo',
      name: null,
      base_ref: 'origin/topic',
      sync_default_branch: true,
      sync_branches: ['release'],
    },
  ])
})

test('a moved branch or stale project cannot create a checkout or redirect a draft', async () => {
  const { scope, operations } = fixture({ ...branch, entry: { ...branch.entry, sha: 'changed' } })
  await expect(createGitCheckout(scope, branch, preferences)).rejects.toThrow('branch changed')
  expect(operations).toHaveLength(1)
  let visits = 0
  const stale = fixture(branch, () => ++visits === 1)
  const drafts: GitDraft[] = []
  await expect(startGitDraft(stale.scope, branch, (draft) => drafts.push(draft))).rejects.toThrow()
  expect(drafts).toHaveLength(0)
})

test('only a verified linked checkout can be borrowed for a new task', async () => {
  const { scope } = fixture(tree)
  const drafts: GitDraft[] = []
  const start = (draft: GitDraft) => drafts.push(draft)
  await startGitDraft(scope, tree, start)
  expect(drafts).toEqual([
    {
      worktree: {
        kind: 'worktree',
        path: '/linked',
        name: 'linked',
        branch: 'feature',
        baseBranch: null,
        borrowed: true,
      },
    },
  ])
  await expect(
    startGitDraft(scope, { ...tree, entry: { ...tree.entry, isMain: true } }, start),
  ).rejects.toThrow()
  await expect(
    startGitDraft(scope, { ...tree, entry: { ...tree.entry, branch: 'renamed' } }, start),
  ).rejects.toThrow()
  expect(drafts).toHaveLength(1)
})
