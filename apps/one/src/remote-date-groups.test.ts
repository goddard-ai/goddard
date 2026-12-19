import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { remoteDateGroups } from './remote-date-groups'

test('date rows share local boundaries and ordering without merging identical remote roots', () => {
  const now = new Date(2026, 10, 5, 5).getTime()
  const task = (id: string, hours: number) =>
    ({
      id,
      created_at: now / 1000 - hours * 3600,
      updated_at: 1,
      status: 'idle',
    }) as AgentSession
  const row = (hostId: string, task: AgentSession) => ({
    task,
    hostName: hostId,
    status: null,
    target: { hostId, projectId: 'project', sessionId: task.id, identity: {} },
  })
  const groups = remoteDateGroups(
    [
      row('a', task('same', 2)),
      row('a', { ...task('child', 1), spawn_group_root: 'same' }),
      row('b', task('same', 2)),
      row('a', { ...task('pin', 1), pinned_at: 1 }),
      row('b', { ...task('old', 2), dormant_at: 2 }),
    ],
    now,
    4,
    null,
    true,
  )
  const ids = (key: string) =>
    groups
      .merge(key, [task('same', 0)], 'last_updated')
      .map((item) => groups.targets.get(item.id)?.target.hostId ?? 'local')
  expect(ids('date:0')).toEqual(['local', 'a', 'a'])
  expect(ids('date:1')).toEqual(['local', 'b'])
  expect(ids('pinned')).toEqual(['local', 'a'])
  expect(ids('dormant')).toEqual(['local', 'b'])
})
