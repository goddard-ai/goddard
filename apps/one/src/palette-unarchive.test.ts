import { expect, test } from 'bun:test'
import type { AgentSession, Project, WakuClient } from '@waku/client'
import { resolvePaletteArchive, unarchiveResults, undoArchiveDetail } from './palette-unarchive'
import type { RemotePaletteTask } from './remote-palette'

function task(at: number, overrides: Partial<AgentSession> = {}) {
  return {
    id: String(at),
    title: 'New task',
    auto_title: 'Restore tests',
    project_id: 'p',
    archived_at: at,
    detail_loaded: false,
    ...overrides,
  } as AgentSession
}

test('unarchive uses archive order, excludes ineligible tasks and caps after filtering', () => {
  const tasks = Array.from({ length: 25 }, (_, i) => task(i + 1))
  tasks.push(
    task(30, { boss_managed: true }),
    task(31, { archived_at: null }),
    task(32, { side_chat_of: '1' }),
    task(33, { friend_peer_id: 'peer' }),
  )
  tasks[0] = task(1, { title: 'Unique' })
  const results = unarchiveResults('', tasks, [], new Map())
  expect(results).toHaveLength(20)
  expect(results[0]?.id).toBe('25')
  expect(results[19]?.id).toBe('6')
  expect(unarchiveResults('unique', tasks, [], new Map()).map((row) => row.id)).toEqual(['1'])
})

test('unarchive searches project and checkout metadata while preserving remote ownership', () => {
  const local = task(1)
  const other = task(2, {
    id: 'scoped',
    project_id: 'remote',
    workspace: {
      kind: 'worktree',
      name: 'Tree',
      branch: 'fix/abcdef',
      path: '/checkouts/sandbox',
    } as AgentSession['workspace'],
  })
  const remote = {
    task: other,
    project: 'Cloud',
    projectPath: '/srv/engine',
    detail: 'Cloud · East',
    target: { sessionId: '1' },
  } as RemotePaletteTask
  const search = (query: string) =>
    unarchiveResults(
      query,
      [local, other],
      [{ id: 'p', name: 'Desktop', path: '/local/goddard' } as Project],
      new Map([[other.id, remote]]),
    )
  for (const query of ['Cloud', '/srv/engine', 'fix/abcdef', 'sandbox', 'Tree']) {
    expect(search(query)[0]?.remote).toBe(remote)
  }
  expect(search('Desktop')[0]?.id).toBe('1')
  expect(search('Restore tests').map((row) => row.id)).toEqual(['scoped', '1'])
})

test('palette undo describes the last task or localized batch size', () => {
  expect(undoArchiveDetail([task(1)], 'en')).toBe('Restore tests')
  expect(undoArchiveDetail([task(1), task(2)], 'en')).toBe('2 tasks')
  expect(undoArchiveDetail([task(1), task(2)], 'ja')).toBe('2 件のタスク')
  expect(undoArchiveDetail([task(1), task(2)], 'zh-CN')).toBe('2 个任务')
})

test('palette restores the original task after remote authentication without selecting a namesake', async () => {
  const archived = task(42, { metadata_revision: 3 })
  const local = {
    tasks: [task(42, { metadata_revision: 3 })], client: {} as WakuClient,
    current: () => true, selected: () => 'active',
  }
  const source = { ...local, hostId: 'east', tasks: [archived], client: {} as WakuClient }
  const identity = {}
  const remote: RemotePaletteTask = {
    client: null, task: { ...archived, id: 'scoped', project_id: 'scoped-project' },
    detail: 'East',
    target: {
      hostId: 'east', identity, sessionId: archived.id, projectId: 'p',
      archive: { at: 42, revision: 3 },
    },
  }
  const [row] = unarchiveResults('', [remote.task], [], new Map([['scoped', remote]]))
  let connected = false
  const remotes = {
    identityFor: () => identity,
    async connect(host: string, interactive = false) {
      expect(host).toBe('east')
      expect(interactive).toBeTrue()
      connected = true
    },
  }
  const sources = () => connected ? [local, source] : [local]
  const result = await resolvePaletteArchive(row!, sources, remotes)
  expect(result.task).toBe(archived)
  expect(result.source).toBe(source)
  expect((await resolvePaletteArchive({ task: local.tasks[0]! }, sources)).source).toBe(local)
  await expect(resolvePaletteArchive(row!, () => [local], remotes)).rejects.toThrow('connection')
  await expect(resolvePaletteArchive(row!, sources, {
    identityFor: () => connected ? identity : {},
    async connect() { connected = false },
  })).rejects.toThrow('changed')
})

test('a stale palette result cannot undo a subsequent archive of the same task', async () => {
  const original = task(8, { metadata_revision: 2 })
  for (const change of [{ archived_at: null }, { archived_at: 9 }, { metadata_revision: 3 }, { project_id: 'other' }]) {
    const source = {
      tasks: [{ ...original, ...change }], client: {} as WakuClient,
      current: () => true, selected: () => null,
    }
    await expect(resolvePaletteArchive({ task: original }, () => [source])).rejects.toThrow('changed')
  }
})
