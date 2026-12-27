import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { remoteDateGroups } from './remote-date-groups'
import { remotePaletteTasks } from './remote-palette'

test('palette results distinguish matching remote titles and route by original host identity', () => {
  const task = {
    id: 'same',
    project_id: 'p',
    title: 'Fix tests',
    status: 'idle',
    created_at: 1,
  } as AgentSession
  const rows = ['east', 'west'].map((hostId) => ({
    task,
    hostName: hostId,
    status: hostId === 'east' ? null : 'Offline',
    target: { identity: {}, hostId, projectId: 'p', sessionId: 'same' },
  }))
  const identities = new Map(rows.map(({ target }) => [target.hostId, target.identity]))
  const catalogs = {
    hosts: Object.fromEntries(
      rows.map((row) => [row.hostName, { catalog: { projects: [{ id: 'p', name: 'Repo' }] } }]),
    ),
    remoteSidebarTasks: () => [],
    clientFor: () => null,
    identityFor: (host: string) => identities.get(host),
  } as unknown as WorkspaceCatalogs
  const { targets } = remoteDateGroups(rows, Date.now(), 4, null, false)
  const palette = remotePaletteTasks(catalogs, targets, (id, host) =>
    id === 'p' && host === 'west' ? 'team/Repo' : undefined,
  )
  expect(palette.size).toBe(2)
  expect(palette.has(task.id)).toBe(false)
  const [east, west] = [...palette.values()]
  expect(east!.detail).toBe('Repo · east')
  expect(west!.detail).toBe('team/Repo · west · Offline')
  expect(west!.project).toBe('Repo')
  expect(east!.task.project_id).not.toBe(west!.task.project_id)
  expect(west!.target).toBe(rows[1]!.target)
  expect(west!.target.sessionId).toBe(task.id)
  identities.set('west', {})
  expect(remotePaletteTasks(catalogs, targets).has(west!.task.id)).toBe(false)
})
