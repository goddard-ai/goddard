import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import type { RemoteWorkspace } from './remote-workspace'
import { remoteFileScope, remoteFinderCurrent, remoteFinderEditorOwner } from './remote-file-finder'

test('remote finder scopes local, worktree and planned task files to their owner', () => {
  const projects = [{ id: 'p', path: '/project' }]
  const task = { project_id: 'p', archived_at: null } as AgentSession
  expect(remoteFileScope(task, projects)).toMatchObject({ cwd: '/project', baseRef: undefined })
  expect(
    remoteFileScope(
      { ...task, workspace: { kind: 'newWorktree', baseBranch: 'feature' } },
      projects,
    ),
  ).toMatchObject({ cwd: '/project', baseRef: 'feature' })
  expect(remoteFileScope({ ...task, workspace: { kind: 'newWorktree' } }, projects)).toMatchObject({
    cwd: '/project',
    baseRef: null,
  })
  expect(
    remoteFileScope({ ...task, workspace: { kind: 'worktree', path: '/wt' } }, projects),
  ).toMatchObject({ cwd: '/wt', baseRef: undefined })
  expect(
    remoteFileScope(
      { ...task, workspace: { kind: 'worktree', path: '/wt', adoptedBy: 'other' } },
      projects,
    ),
  ).toBeNull()
  expect(remoteFileScope({ ...task, archived_at: 1 }, projects)).toBeNull()
  expect(remoteFileScope(task, [])).toBeNull()
})

test('remote finder rejects changed visits, host identities, clients, privacy and checkout', () => {
  const identity = {}
  let currentIdentity = identity
  const client = { connected: true } as WakuClient
  let currentClient = client
  let visit = true
  const task = {
    id: 't',
    project_id: 'p',
    archived_at: null,
    workspace: { kind: 'local' },
  } as AgentSession
  const host = {
    phase: 'connected',
    catalog: { type: 'taskState', sessions: [task], projects: [{ id: 'p', path: '/repo' }] },
  }
  const workspace = {
    remotes: {
      identityFor: () => currentIdentity,
      clientFor: () => currentClient,
      state: { hosts: { host } },
    },
  } as unknown as RemoteWorkspace
  const scope = remoteFileScope(task, host.catalog.projects)!.key
  const current = () =>
    remoteFinderCurrent(workspace, 'host', 't', identity, client, scope, () => visit)
  expect(current()).toBe(true)
  visit = false
  expect(current()).toBe(false)
  visit = true
  currentIdentity = {}
  expect(current()).toBe(false)
  currentIdentity = identity
  currentClient = { connected: true } as WakuClient
  expect(current()).toBe(false)
  currentClient = client
  host.catalog.projects[0]!.path = '/other'
  expect(current()).toBe(false)
  host.catalog.projects[0]!.path = '/repo'
  task.incognito = true
  expect(current()).toBe(false)
  task.incognito = false
  expect(remoteFinderEditorOwner(identity)).toBe(remoteFinderEditorOwner(identity))
  expect(remoteFinderEditorOwner(identity)).not.toBe(remoteFinderEditorOwner({}))
})
