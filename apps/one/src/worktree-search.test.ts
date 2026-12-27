import { expect, test } from 'bun:test'
import type { AgentSession, RepoWorktree, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import type { SyncProject } from './palette-sync'
import {
  checkedSearchWorkspace,
  initialWorktreePages,
  worktreeChoices,
  type WorktreePage,
} from './worktree-search'

const main = { path: '/dev/repo', branch: 'main', isMain: true, head: 'a' } as RepoWorktree
const linked = {
  path: '/dev/worktrees/repo/coral/repo',
  branch: 'topic',
  isMain: false,
  head: 'b',
} as RepoWorktree
const unused = { ...linked, path: '/dev/amber', branch: null }
const project: SyncProject = {
  id: 'local',
  projectId: 'p',
  name: 'repo',
  cwd: main.path,
  daemon: 'local',
  client: {} as WakuClient,
  current: () => true,
}
const remote: SyncProject = {
  ...project,
  id: 'remote',
  projectId: 'remote-p',
  host: 'Box',
  remote: { hostId: 'box', identity: {}, projectId: 'p' },
}
const task = (id: string, updated_at: number, changes: Partial<AgentSession> = {}) => ({
  ...newTask('p'),
  id,
  title: id,
  updated_at,
  workspace: { kind: 'worktree' as const, name: 'coral', path: linked.path },
  ...changes,
})
const tasks = [
  task('local', 100, { workspace: { kind: 'local' } }),
  task('newer test', 60),
  task('test', 20),
  task('archived', 200, { archived_at: 201 }),
  task('boss', 300, { boss_managed: true }),
  task('side', 300, { side_chat_of: 'test' }),
  task('pending', 300, { workspace: { kind: 'newWorktree' } }),
  task('remote', 350, { project_id: remote.projectId }),
]
function choices(page: WorktreePage, current?: string) {
  return worktreeChoices(
    page,
    [project, remote],
    [unused, main, linked],
    tasks,
    current,
    '/dev',
    'en',
    400000,
  )
}

test('worktree search scopes terminal paths by host and ranks checkouts by current then exact task activity', () => {
  const pages = initialWorktreePages([project, remote], { cwd: linked.path, hostId: 'box' }, tasks)
  expect(pages[0]?.cursor).toBe(remote.id)
  expect(pages[1]?.project).toBe(remote)
  expect(initialWorktreePages([project], {}, tasks, 'p')[1]?.project).toBe(project)
  expect(choices({ query: '' }).map((row) => row.id)).toEqual([remote.id, project.id])
  const rows = choices({ project, query: '' }, main.path)
  expect(rows.map((row) => row.id)).toEqual([main.path, linked.path, unused.path, 'back'])
  expect(rows[0]?.detail).toContain('Current')
  expect(rows[1]?.label).toBe('coral')
  expect(rows[1]?.detail).toContain('topic · ~/worktrees/repo/coral/repo · 3 tasks')
  expect(choices({ project, query: '' })[0]?.id).toBe(linked.path)
  expect(choices({ project, query: 'topic' }).map((row) => row.id)).toEqual([linked.path, 'back'])
})

test('task filters retain newest-first order and pinned actions without leaking another project checkout', () => {
  const page = { project, entry: linked, query: 'test' }
  expect(choices(page).map((row) => row.id)).toEqual(['create', 'newer test', 'test', 'archive'])
  expect(choices({ ...page, query: '', archived: true }).map((row) => row.id)).toEqual([
    'create',
    'archived',
    'newer test',
    'test',
    'archive',
  ])
  expect(choices({ ...page, query: '', entry: main }).map((row) => row.id)).toEqual([
    'create',
    'local',
    'archive',
  ])
  expect(choices({ ...page, query: '', project: remote }).map((row) => row.id)).toEqual([
    'create',
    'remote',
    'archive',
  ])
})

test('new worktree drafts verify the listed checkout and refuse a changed host or branch', async () => {
  let active = true
  let replace = false
  const client = {
    async request() {
      if (replace) active = false
      return { type: 'workspace', result: { type: 'repoWorktrees', entries: [main, linked] } }
    },
  } as unknown as WakuClient
  const owner = { ...project, client, current: () => active }
  expect(await checkedSearchWorkspace(owner, main)).toEqual({ kind: 'local' })
  expect(await checkedSearchWorkspace(owner, linked)).toMatchObject({
    kind: 'worktree',
    path: linked.path,
    name: 'coral',
    borrowed: true,
  })
  await expect(checkedSearchWorkspace(owner, { ...linked, branch: 'old' })).rejects.toThrow(
    'changed',
  )
  await expect(checkedSearchWorkspace(owner, unused)).rejects.toThrow('changed')
  replace = true
  await expect(checkedSearchWorkspace(owner, linked)).rejects.toThrow('changed')
})

test('only managed macOS checkouts match the system private path alias', () => {
  const entry = { ...linked, path: '/private/var/work/repo' }
  for (const owner of [project, remote, { ...project, daemon: 'external' }]) {
    const row = task('same', 1, {
      project_id: owner.projectId,
      workspace: { kind: 'worktree', path: '/var/work/repo', name: 'repo' },
    })
    const results = worktreeChoices(
      { project: owner, entry, query: '' },
      [owner],
      [entry],
      [row],
      null,
      null,
      'en',
      5000,
    )
    expect(results.some((choice) => choice.id === row.id)).toBe(owner === project)
  }
})
