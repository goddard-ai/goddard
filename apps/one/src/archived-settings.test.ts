import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import {
  archivedCatalog,
  restoredTask,
  filterArchive,
  searchArchive,
  type ArchiveSource,
} from './archived-settings'

function task(id: string, archived_at: number | null, extra: Partial<AgentSession> = {}) {
  return { id, title: id, project_id: 'p', archived_at, ...extra } as AgentSession
}

function source(tasks: AgentSession[], hostId?: string): ArchiveSource {
  return {
    tasks,
    hostId,
    name: hostId,
    current: () => true,
    selected: () => null,
    client: {} as WakuClient,
  }
}

test('archive filters only eligible tasks, orders by archive time and uses per-host project labels', () => {
  const local = source([
    task('active', null),
    task('agent', 80, { boss_managed: true }),
    task('side', 70, { side_chat_of: 'one' }),
    task('friend', 60, { friend_peer_id: 'peer' }),
    task('one', 2, { title: 'New task', auto_title: 'First fix' }),
    task('two', 4),
  ])
  const remote = source([task('one', 3)], 'Laptop')
  const { rows, projects } = archivedCatalog([local, remote], (_, host) =>
    host ? 'Alpha' : 'Zeta',
  )
  expect(rows.map((row) => row.title)).toEqual(['two', 'one', 'First fix'])
  expect([...projects.values()]).toEqual(['Alpha · Laptop', 'Zeta'])
  expect(filterArchive(rows, 'laptop')).toEqual([rows[1]!])
  expect(filterArchive(rows, 'first fix')).toEqual([rows[2]!])
  expect(filterArchive(rows, 'zeta')).toEqual([rows[0]!, rows[2]!])
})

test('archive transcript results stay with the selected host and visible project even for duplicate task IDs', async () => {
  const local = source([task('same', 1)])
  const remote = source([task('same', 1), task('other', 2, { project_id: 'other' })], 'Laptop')
  const { rows } = archivedCatalog([local, remote], (id) => id)
  let request: unknown
  remote.client = {
    async request(command: unknown) {
      request = command
      return {
        type: 'sessionMessageMatches',
        matches: [
          { session_id: 'same', snippet: 'needle' },
          { session_id: 'other', snippet: 'needle' },
        ],
      }
    },
  } as unknown as WakuClient
  const selected = rows.filter((row) => row.source === remote && row.task.project_id === 'p')
  const { hits, failed } = await searchArchive(selected, 'needle')
  expect(request).toEqual({
    type: 'searchSessionMessages',
    query: 'needle',
    scope: 'archived',
    sessionIds: ['same'],
    limit: 50,
  })
  expect(failed).toBe(false)
  expect(filterArchive(rows, 'needle', hits)).toEqual(selected)
  expect(hits.size).toBe(1)
  const late = searchArchive(selected, 'needle')
  remote.current = () => false
  expect((await late).hits.size).toBe(0)
})

test('one failed transcript search keeps other hosts and metadata results', async () => {
  const local = source([task('local', 5)])
  const remote = source([task('remote', 4)], 'Laptop')
  local.client = {
    async request() {
      throw new Error('offline')
    },
  } as unknown as WakuClient
  remote.client = {
    async request() {
      return {
        type: 'sessionMessageMatches',
        matches: [{ session_id: 'remote', snippet: 'local' }],
      }
    },
  } as unknown as WakuClient
  const { rows } = archivedCatalog([local, remote], (id) => id)
  const result = await searchArchive(rows, 'local')
  expect(result.failed).toBe(true)
  expect(filterArchive(rows, 'local', result.hits)).toEqual(rows)
})

test('View now selects only the restored task on its original archive connection', () => {
  const local = source([task('same', null)])
  const remote = source([task('same', null)], 'host')
  const target = { hostId: remote.hostId, client: remote.client, taskId: 'same', projectId: 'p' }
  expect(restoredTask([local, remote], target)).toBe(remote.tasks[0])
  expect(restoredTask([local], { ...target, hostId: undefined, client: local.client })).toBe(local.tasks[0])
  expect(restoredTask([local, source(remote.tasks.slice(), 'host')], target)).toBeUndefined()
  expect(restoredTask([{ ...remote, current: () => false }], target)).toBeUndefined()
  expect(restoredTask([remote], { ...target, projectId: 'other' })).toBeUndefined()
  expect(restoredTask([{ ...remote, tasks: [task('same', 10)] }], target)).toBeUndefined()
})
