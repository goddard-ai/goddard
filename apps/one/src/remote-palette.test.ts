import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { remoteDateGroups } from './remote-date-groups'
import { remotePaletteTasks, remoteTaskVisit } from './remote-palette'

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

test('only ordinary archived task visits request restoration', () => {
  const identity = {}
  const row = { id: 'same', project_id: 'repo' }
  const archived = { ...row, archived_at: 123, metadata_revision: 9 }
  expect(remoteTaskVisit('east', identity, archived).archive).toEqual({ at: 123, revision: 9 })
  const inspection = remoteTaskVisit('east', identity, archived, 'inspect')
  expect(inspection.archive).toBeUndefined()
  expect(inspection.inspection).toEqual({ at: 123, revision: 9 })
  expect(remoteTaskVisit('east', identity, { ...archived, boss_managed: true })).toEqual(inspection)
  expect(remoteTaskVisit('east', identity, row, 'inspect')).toEqual(remoteTaskVisit('east', identity, row))
  for (const task of [
    row,
    { ...archived, friend_peer_id: 'peer' },
    { ...archived, side_chat_of: 'parent' },
  ]) {
    expect(remoteTaskVisit('east', identity, task)).toEqual({
      hostId: 'east', identity, sessionId: 'same', projectId: 'repo',
    })
  }
})
