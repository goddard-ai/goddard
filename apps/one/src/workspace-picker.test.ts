import { expect, test } from 'bun:test'
import type { AgentSession, BranchSnapshot, RepoWorktree, WakuClient } from '@waku/client'
import {
  chooseDraftWorkspace,
  existingWorktrees,
  workspaceBases,
  workspaceDefaults,
  workspacePreference,
} from './workspace-picker'
import { picksWorktreeBase } from './git-base'
const draft = {
  id: 'draft',
  workspace: { kind: 'local' },
  status: 'idle',
  turns: [],
  messages: [],
} as unknown as AgentSession
const checkout = {
  path: '/dev/worktrees/repo/coral/repo',
  branch: 'Feature',
  isMain: false,
} as RepoWorktree
const entries = [
  checkout,
  { ...checkout, path: '/project' },
  { ...checkout, isMain: true, path: '/main' },
  { ...checkout, path: '/other/second', branch: null },
]
function fixture(onRead = () => {}) {
  const operations: unknown[] = []
  const client = {
    connected: true,
    async request(command: { operation: { type: string } }) {
      operations.push(command.operation)
      onRead()
      return {
        type: 'workspace',
        result:
          command.operation.type === 'listWorktrees'
            ? { type: 'repoWorktrees', entries }
            : { type: 'worktreeCreated', worktree: { name: 'test', path: '/test' } },
      }
    },
  } as unknown as WakuClient
  return { client, operations }
}
test('workspace bases match the project checkout, default and a distinct saved draft base', () => {
  expect(workspaceBases(undefined, null)).toEqual(['HEAD', null])
  expect(
    workspaceBases({ kind: 'newWorktree', baseBranch: 'topic' }, {
      detached_head: '123abc',
      default_branch: 'main',
    } as BranchSnapshot),
  ).toEqual(['123abc', 'main', 'topic'])
  expect(
    workspaceBases({ kind: 'newWorktree', baseBranch: 'main' }, {
      current: 'main',
      default_branch: 'main',
    } as BranchSnapshot),
  ).toEqual(['main'])
})
test('existing checkout search excludes main and project, matches branch and path, and names nested Goddard worktrees', () => {
  expect(existingWorktrees(entries, '/project', '').map((row) => row.name)).toEqual([
    'coral',
    'second',
  ])
  expect(existingWorktrees(entries, '/project', '  feATure  ').map((row) => row.name)).toEqual([
    'coral',
  ])
  expect(existingWorktrees(entries, '/project', 'OTHER/').map((row) => row.name)).toEqual([
    'second',
  ])
})
test('borrowed worktrees are rechecked, never reset and never converted from an owned checkout at the same path', async () => {
  const { client, operations } = fixture()
  const choice = existingWorktrees(entries, '/project', 'coral')[0]!
  const select = (task: AgentSession) =>
    chooseDraftWorkspace(client, task, '/project', choice, workspaceDefaults, () => true)
  const borrowed = await select(draft)
  expect(borrowed).toEqual({
    kind: 'worktree',
    path: checkout.path,
    name: 'coral',
    branch: 'Feature',
    baseBranch: null,
    borrowed: true,
  })
  expect(picksWorktreeBase({ ...draft, workspace: borrowed })).toBe(false)
  const owned = {
    kind: 'worktree' as const,
    path: checkout.path,
    name: 'coral',
    baseBranch: 'main',
  }
  expect(await select({ ...draft, workspace: owned })).toBe(owned)
  expect(picksWorktreeBase({ ...draft, workspace: owned })).toBe(true)
  expect(picksWorktreeBase({ ...draft, workspace: { ...owned, adoptedBy: 'other' } })).toBe(false)
  expect(operations).toEqual(
    Array(2).fill({ type: 'listWorktrees', cwd: '/project', skip_status: true }),
  )
})
test('a changed branch or disconnected remote draft cannot take a stale selection', async () => {
  const choice = existingWorktrees(entries, '/project', 'coral')[0]!
  let current = true
  await expect(
    chooseDraftWorkspace(
      fixture().client,
      draft,
      '/project',
      { ...choice, branch: 'old' },
      workspaceDefaults,
      () => true,
    ),
  ).rejects.toThrow('worktree changed')
  const { client } = fixture(() => {
    current = false
  })
  await expect(
    chooseDraftWorkspace(client, draft, '/project', choice, workspaceDefaults, () => current),
  ).rejects.toThrow('draft or its checkout changed')
})
test('creating from a base carries the name and sync preferences while moving copies current changes', async () => {
  const { client, operations } = fixture()
  const created = await chooseDraftWorkspace(
    client,
    draft,
    '/project',
    { kind: 'create', name: 'test', base: 'main' },
    { accent: false, syncDefault: true, syncBranches: ['dev'] },
    () => true,
  )
  expect(created).toEqual({
    kind: 'worktree',
    path: '/test',
    name: 'test',
    branch: null,
    baseBranch: 'main',
  })
  const moved = await chooseDraftWorkspace(
    client,
    draft,
    '/project',
    { kind: 'move', name: 'test' },
    workspaceDefaults,
    () => true,
  )
  expect(moved).toEqual({ kind: 'worktree', path: '/test', name: 'test' })
  expect(
    await chooseDraftWorkspace(
      client,
      { ...draft, workspace: created },
      '/project',
      { kind: 'local' },
      workspaceDefaults,
      () => true,
    ),
  ).toEqual({ kind: 'local' })
  expect(operations).toEqual([
    {
      type: 'createWorktree',
      project_path: '/project',
      name: 'test',
      base_ref: 'main',
      sync_default_branch: true,
      sync_branches: ['dev'],
    },
    { type: 'listWorktrees', cwd: '/project', skip_status: true },
    { type: 'createWorktreeFromCheckout', project_path: '/project', name: 'test' },
  ])
})

test('a keyboard workspace choice plans the checkout without creating or copying one', async () => {
  const { client, operations } = fixture()
  const choice = { kind: 'planned' as const, base: 'dev' }
  const planned = await chooseDraftWorkspace(
    client,
    draft,
    '/project',
    choice,
    workspaceDefaults,
    () => true,
  )
  expect(planned).toEqual({ kind: 'newWorktree', baseBranch: 'dev' })
  expect(
    await chooseDraftWorkspace(
      client,
      draft,
      '/project',
      choice,
      { ...workspaceDefaults, defaultBase: true },
      () => true,
    ),
  ).toEqual({ kind: 'newWorktree', baseBranch: null })
  expect(
    await chooseDraftWorkspace(
      client,
      { ...draft, workspace: planned },
      '/project',
      { kind: 'local' },
      workspaceDefaults,
      () => true,
    ),
  ).toEqual({ kind: 'local' })
  await expect(
    chooseDraftWorkspace(client, draft, '/project', choice, workspaceDefaults, () => false),
  ).rejects.toThrow('changed')
  expect(operations).toEqual([])
})

test('creating a checkout remembers only its mode and an explicit reset also remembers the selected branch', () => {
  const checkout = { kind: 'worktree', path: '/tree', name: 'tree', baseBranch: 'dev' } as const
  expect(workspacePreference({ kind: 'create', base: 'dev', name: 'tree' }, checkout)).toEqual({
    kind: 'newWorktree',
  })
  expect(workspacePreference({ kind: 'branch', mode: 'reset', name: 'dev' }, checkout)).toEqual({
    kind: 'newWorktree',
    baseBranch: 'dev',
  })
})
