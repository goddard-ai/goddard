import { expect, test } from 'bun:test'
import type { AgentSession, Project } from '@waku/client'
import { unarchiveResults } from './palette-unarchive'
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
