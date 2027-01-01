import { remoteDraftStore } from './remote-composer'
import { composerDraftTarget } from './composer-drafts'
import { type LocalTaskUpdate, waitForLinkedTask } from './desktop-deep-link'
import { remotePaletteTasks, remoteTaskVisit } from './remote-palette'
import { remoteProjectGroups, visibleRemoteProjects } from './remote-sidebar-groups'
import { expect, test } from 'bun:test'
import type { ResponsePayload, WakuClient } from '@waku/client'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { createRemoteDaemons, type RemoteLinkFactory } from './remote-daemons'
import type { RemoteHost } from './remote-host-records'

test('catalog routing follows each host through disconnect, repoint and removal', async () => {
  const host = (address: string): RemoteHost => ({
    id: 'host',
    name: 'Remote',
    transport: { kind: 'direct', address, token: '' },
  })
  const localClient = {} as WakuClient
  const clients = new Map<string, WakuClient>()
  let disconnect = () => {}
  const remotes = createRemoteDaemons(async (record) => {
    const address = record.transport.kind === 'direct' ? record.transport.address : ''
    const client = {} as WakuClient
    clients.set(address, client)
    return {
      client,
      close() {},
      load: async () =>
        ({
          type: 'taskState',
          projects: [{ id: 'shared-project', path: '/repo' }],
          sessions: [{ id: 'shared-task' }],
        }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
      subscribe: (_change, onDisconnect) => {
        disconnect = onDisconnect
        return () => {}
      },
    }
  })
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => localClient)
  const owner = { kind: 'remote', hostId: 'host' } as const
  const local = { kind: 'local' } as const
  catalogs.routing.replaceLocalCatalog(['shared-project'], ['shared-task'])
  remotes.setHosts([host('first')])
  const identity = remotes.identityFor('host')
  expect(identity).not.toBeNull()
  await remotes.connect('host')
  expect(catalogs.routing.clientForSession(local, 'shared-task')).toBe(localClient)
  expect(catalogs.routing.clientForSession(owner, 'shared-task')).toBe(clients.get('first')!)
  disconnect()
  expect(remotes.identityFor('host')).toBe(identity)
  expect(catalogs.hosts.host?.catalog?.sessions[0]?.id).toBe('shared-task')
  expect(() => catalogs.routing.clientForSession(owner, 'shared-task')).toThrow(
    'remote daemon is disconnected',
  )
  const reconnected = await catalogs.connectRemoteProject('host', 'shared-project', '/repo')
  expect(reconnected.identity).toBe(identity!)
  expect(reconnected.client).toBe(clients.get('first')!)
  await expect(catalogs.connectRemoteProject('host', 'shared-project', '/other')).rejects.toThrow(
    'Could not connect to this remote project',
  )
  disconnect()
  remotes.setHosts([host('second')])
  expect(remotes.identityFor('host')).not.toBe(identity)
  expect(() => catalogs.routing.clientForSession(owner, 'shared-task')).toThrow('owner is unknown')
  expect(catalogs.routing.clientForSession(local, 'shared-task')).toBe(localClient)
  await remotes.connect('host')
  expect(catalogs.routing.clientForSession(owner, 'shared-task')).toBe(clients.get('second')!)
  remotes.setHosts([])
  expect(remotes.identityFor('host')).toBeNull()
  expect(() => catalogs.routing.clientForSession(owner, 'shared-task')).toThrow('owner is unknown')
  expect(catalogs.routing.clientForProject(local, 'shared-project')).toBe(localClient)
  catalogs.dispose()
  await remotes.stop()
})

test('a user-requested reconnect cannot select a repointed host', async () => {
  let release!: (link: Awaited<ReturnType<RemoteLinkFactory>>) => void
  const waiting = new Promise<Awaited<ReturnType<RemoteLinkFactory>>>((resolve) => {
    release = resolve
  })
  const remotes = createRemoteDaemons(async () => waiting)
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const host = (address: string): RemoteHost => ({
    id: 'host',
    name: 'Remote',
    transport: { kind: 'direct', address, token: '' },
  })
  remotes.setHosts([host('old')])
  const connecting = catalogs.connectRemoteProject('host', 'project', '/repo')
  await Promise.resolve()
  remotes.setHosts([host('new')])
  release({
    client: {} as WakuClient,
    close() {},
    load: async () =>
      ({ type: 'taskState', projects: [], sessions: [] }) as unknown as Extract<
        ResponsePayload,
        { type: 'taskState' }
      >,
    subscribe: () => () => {},
  })
  await expect(connecting).rejects.toThrow('Could not connect to this remote project')
  catalogs.dispose()
  await remotes.stop()
})

test('selecting an offline SSH project requests interactive authentication', async () => {
  const modes: boolean[] = []
  const remotes = createRemoteDaemons(async (_host, interactive) => {
    modes.push(interactive)
    throw new Error('cancelled')
  })
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'host', name: 'Host', transport: { kind: 'ssh', destination: 'host' } }])
  await expect(catalogs.connectRemoteProject('host', 'project', '/repo')).rejects.toThrow(
    'Could not connect',
  )
  expect(modes).toEqual([true])
  catalogs.dispose()
  await remotes.stop()
})

test('remote sidebar keeps disconnected tasks and revalidates their owner and visibility on use', async () => {
  let disconnect = () => {}
  let archived = false
  const modes: boolean[] = []
  const client = {} as WakuClient
  const remotes = createRemoteDaemons(async (_, interactive) => {
    modes.push(interactive)
    const task = { id: 'same', project_id: 'project', detail_loaded: false }
    return {
      client,
      close() {},
      subscribe: (_, closed) => {
        disconnect = closed
        return () => {}
      },
      load: async () =>
        ({
          type: 'taskState',
          projects: [{ id: 'project' }, { id: 'friends', kind: 'friends' }],
          sessions: [
            { ...task, archived_at: archived ? 1 : null },
            { ...task, id: 'chat', project_id: 'friends' },
            { ...task, id: 'side', side_chat_of: 'same' },
          ],
        }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    }
  })
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const host = (destination: string): RemoteHost => ({
    id: 'host',
    name: 'Remote',
    transport: { kind: 'ssh', destination },
  })
  remotes.setHosts([host('first')])
  await remotes.connect('host')
  const rows = catalogs.remoteSidebarTasks()
  expect(rows.map((row) => row.task.id)).toEqual(['same'])
  const target = rows[0]!.target
  disconnect()
  expect(catalogs.remoteSidebarTasks()[0]?.status).toBe('Offline')
  expect((await catalogs.connectRemoteTask(target)).client).toBe(client)
  expect(modes).toEqual([false, true])
  disconnect()
  archived = true
  await expect(catalogs.connectRemoteTask(target)).rejects.toThrow('remote task')
  expect(catalogs.remoteSidebarTasks()).toEqual([])
  remotes.setHosts([host('second')])
  await expect(catalogs.connectRemoteTask(target)).rejects.toThrow('host has changed')
  expect(modes).toEqual([false, true, true])
  catalogs.dispose()
  await remotes.stop()
})

test('remote selection fences late reconnects and reopens only the selected host transcript', async () => {
  const reads: string[] = []
  const drops = new Map<string, () => void>()
  let resume!: () => void
  const waiting = new Promise<void>((resolve) => {
    resume = resolve
  })
  const remotes = createRemoteDaemons(async ({ id }, interactive) => {
    if (id === 'a' && interactive) await waiting
    return {
      client: {
        transcriptWindowsAvailable: false,
        request: async () => {
          reads.push(id)
          return { type: 'session', session: { id: 'same' } }
        },
      } as unknown as WakuClient,
      close() {},
      subscribe: (_, closed) => {
        drops.set(id, closed)
        return () => {}
      },
      load: async () =>
        ({
          type: 'taskState',
          projects: [{ id: 'project', name: 'Repo' }],
          sessions: [{ id: 'same', project_id: 'project', detail_loaded: false }],
        }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    }
  })
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const { selection } = catalogs
  const hosts = ['a', 'b'].map((id) => ({
    id,
    name: id,
    transport: { kind: 'ssh' as const, destination: id },
  }))
  remotes.setHosts(hosts)
  await remotes.connect('a')
  await remotes.connect('b')
  const [a, b] = catalogs.remoteSidebarTasks()
  drops.get('a')!()
  const groups = remoteProjectGroups(catalogs.remoteSidebarTasks(), catalogs.hosts, 'last_updated')
  expect(groups.map(({ name, status }) => [name, status])).toEqual([
    ['Repo · a', 'Offline'],
    ['Repo · b', null],
  ])
  expect(groups[0]!.key).not.toBe(groups[1]!.key)
  const visible = visibleRemoteProjects(groups, new Set([groups[0]!.key]))
  expect(visible.map((row) => row.target.hostId)).toEqual(['b'])
  const pending = selection.select(a!.target)
  expect(await selection.select(b!.target)).toBe(true)
  resume()
  expect(await pending).toBe(false)
  expect(selection.state.hostId).toBe('b')
  expect(catalogs.selectedRemoteProject()?.identity).toBe(remotes.identityFor('b')!)
  expect(reads).toEqual(['b'])
  drops.get('b')!()
  expect(selection.state.offline).toBe(true)
  expect(selection.transcript.taskId).toBeNull()
  await remotes.connect('b')
  expect(selection.transcript.taskId).toBe('same')
  expect(reads).toEqual(['b', 'b'])
  remotes.setHosts([hosts[0]!])
  expect(selection.state.sessionId).toBeNull()
  expect(selection.transcript.taskId).toBeNull()
  const late = selection.select(a!.target)
  selection.clear()
  expect(await late).toBe(false)
  expect(reads).toEqual(['b', 'b'])
  catalogs.dispose()
  await remotes.stop()
})

test('sidebar rename and directory copy stay with the original host even when task IDs match', async () => {
  const calls: unknown[] = []
  const remotes = createRemoteDaemons(async (host) => {
    const session = {
      id: 'same',
      project_id: 'project',
      detail_loaded: false,
      workspace: { kind: 'worktree', path: '/' + host.id + '/linked' },
    }
    return {
      client: {
        connected: true,
        async request(command: unknown) {
          calls.push([host.id, command])
          return { type: 'taskStateSaved', sessions: [session] }
        },
      } as unknown as WakuClient,
      load: async () =>
        ({
          type: 'taskState',
          projects: [{ id: 'project', path: '/primary' }],
          sessions: [session],
        }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
      close() {},
      subscribe: () => () => {},
    }
  })
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const hosts = ['a', 'b'].map((id) => ({
    id,
    name: id,
    transport: { kind: 'ssh' as const, destination: id },
  }))
  remotes.setHosts(hosts)
  await remotes.connect('a')
  await remotes.connect('b')
  const target = catalogs.remoteSidebarTasks().find((row) => row.target.hostId === 'b')!.target
  expect(catalogs.remoteTaskDirectory(target)).toBe('/b/linked')
  await catalogs.renameRemoteTask(target, 'Fix tests')
  expect(calls).toEqual([
    [
      'b',
      {
        type: 'updateTaskMetadata',
        updates: [{ session_id: 'same', edit: { type: 'rename', title: 'Fix tests' } }],
      },
    ],
  ])
  remotes.setHosts([
    hosts[0]!,
    { ...hosts[1]!, transport: { kind: 'ssh', destination: 'replacement' } },
  ])
  await remotes.connect('b')
  expect(catalogs.remoteTaskDirectory(target)).toBeNull()
  await expect(catalogs.renameRemoteTask(target, 'stale')).rejects.toThrow('unavailable')
  expect(calls).toHaveLength(1)
  catalogs.dispose()
  await remotes.stop()
})

test('remote pins preserve placement, move out of project rows and reject stale actions', async () => {
  const calls: unknown[] = []
  let revision = 4
  let pinned: number | null = null
  const remotes = createRemoteDaemons(async () => ({
    client: {
      connected: true,
      async request(command: { intent: { edit: { edit: { pinned_at: number | null } } } }) {
        calls.push(command)
        pinned = command.intent.edit.edit.pinned_at
        revision++
        return { type: 'sidebarIntent', result: { type: 'task' } }
      },
    } as unknown as WakuClient,
    load: async () =>
      ({
        type: 'taskState',
        projects: [{ id: 'p', path: '/p' }],
        sessions: [
          {
            id: 't',
            project_id: 'p',
            detail_loaded: false,
            metadata_revision: revision,
            pinned_at: pinned,
            dormant_exempt_until: 101,
            updated_at: 100,
            created_at: 100,
          },
        ],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([
    { id: 'host', name: 'Remote', transport: { kind: 'ssh', destination: 'host' } },
  ])
  await remotes.connect('host')
  const target = catalogs.remoteSidebarTasks()[0]!.target
  const projects = () =>
    visibleRemoteProjects(
      remoteProjectGroups(catalogs.remoteSidebarTasks(), catalogs.hosts, 'last_updated'),
      new Set(),
    )
  expect(projects()).toHaveLength(1)
  const outcomes = await Promise.all([
    catalogs.changeRemotePlacement(target, 4, { kind: 'pin' }),
    catalogs.changeRemotePlacement(target, 4, { kind: 'pin' }),
  ])
  expect(outcomes).toEqual(['pinned', undefined])
  expect(calls).toHaveLength(1)
  expect(calls[0]).toMatchObject({
    type: 'applySidebarIntent',
    intent: {
      expected_revision: 4,
      expected: { id: 't', edit: { pinned_at: null } },
      edit: { id: 't', edit: { pinned_at: expect.any(Number), dormant_exempt_until: 101 } },
    },
  })
  expect(projects()).toHaveLength(0)
  await expect(catalogs.changeRemotePlacement(target, 4, { kind: 'pin' })).rejects.toThrow(
    'changed',
  )
  expect(await catalogs.changeRemotePlacement(target, 5, { kind: 'pin' })).toBe('unpinned')
  expect(calls).toHaveLength(2)
  expect(projects()).toHaveLength(1)
  catalogs.dispose()
  await remotes.stop()
})

test('remote restore checks the latest task before repairing its checkout and clearing dormancy', async () => {
  let revision = 2
  const commands: any[] = []
  const catalog = () =>
    ({
      type: 'taskState',
      projects: [{ id: 'project', path: '/primary' }],
      sessions: [
        {
          id: 'old',
          project_id: 'project',
          metadata_revision: revision,
          detail_loaded: false,
          updated_at: 10,
          dormant_at: 11,
          pinned_at: 8,
          workspace: { kind: 'worktree', path: '/linked', branch: 'feature' },
        },
      ],
    }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>
  const remotes = createRemoteDaemons(async () => ({
    client: {
      connected: true,
      async request(command: any) {
        commands.push(command)
        if (command.type === 'loadTaskState') return catalog()
        if (command.operation?.type === 'hasRef')
          return { type: 'workspace', result: { type: 'bool', value: true } }
        if (command.operation?.type === 'ensureWorktree')
          return { type: 'workspace', result: { type: 'worktreeEnsured', created: false } }
        if (command.type === 'applySidebarIntent')
          return { type: 'sidebarIntent', result: {
            type: 'task', session: { ...catalog().sessions[0], dormant_at: null },
          } }
        throw new Error('unexpected request')
      },
    } as unknown as WakuClient,
    load: async () => catalog(),
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([
    { id: 'host', name: 'Remote', transport: { kind: 'ssh', destination: 'host' } },
  ])
  await remotes.connect('host')
  const target = catalogs.remoteSidebarTasks()[0]!.target
  const restore = (expected: number) =>
    catalogs.changeRemotePlacement(target, expected, { kind: 'restore', days: 7 })
  revision++
  await expect(restore(2)).rejects.toThrow('changed elsewhere')
  expect(commands).toEqual([{ type: 'loadTaskState' }])
  const now = Math.floor(Date.now() / 1000)
  await restore(3)
  expect(commands.map((c) => c.operation?.type ?? c.type)).toEqual([
    'loadTaskState',
    'loadTaskState',
    'hasRef',
    'ensureWorktree',
    'applySidebarIntent',
  ])
  expect(commands[3].operation).toMatchObject({
    path: '/linked',
    project_path: '/primary',
    base_ref: 'refs/waku/session-old-archive',
  })
  expect(commands[4].intent).toMatchObject({
    expected_revision: 3,
    edit: { id: 'old', edit: { dormant_at: null, pinned_at: 8 } },
  })
  expect(commands[4].intent.edit.edit.dormant_exempt_until).toBeGreaterThanOrEqual(now + 7 * 86400)
  catalogs.dispose()
  await remotes.stop()
})

test('remote reply watermarks follow host identity across refreshes without leaking to replacement hosts', async () => {
  let reply = 12
  const remotes = createRemoteDaemons(async () => ({
    client: {} as WakuClient,
    load: async () =>
      ({
        type: 'taskState',
        projects: [{ id: 'p' }],
        sessions: [{ id: 'same', project_id: 'p', detail_loaded: false, last_reply_at: reply }],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const hosts = ['a', 'b'].map((id) => ({
    id,
    name: id,
    transport: { kind: 'ssh' as const, destination: id },
  }))
  remotes.setHosts(hosts)
  await remotes.connect('a')
  await remotes.connect('b')
  const store = (id: string) => catalogs.repliesFor(remotes.identityFor(id)!)!
  const first = store('a')
  expect(first.watermarks.same).toBe(12)
  first.markUnread({ id: 'same' } as import('@waku/client').AgentSession)
  expect(store('b').watermarks.same).toBe(12)
  reply = 15
  await remotes.connect('a')
  expect(store('a').watermarks.same).toBe(-1)
  remotes.setHosts([
    { ...hosts[0]!, transport: { kind: 'ssh', destination: 'replacement' } },
    hosts[1]!,
  ])
  await remotes.connect('a')
  expect(store('a')).not.toBe(first)
  expect(store('a').watermarks.same).toBe(15)
  expect(store('b').watermarks.same).toBe(12)
  catalogs.dispose()
  await remotes.stop()
})

test('archived palette selection restores on the original host only after revision validation', async () => {
  let task = {
    id: 'same',
    project_id: 'repo',
    archived_at: 123 as number | null,
    metadata_revision: 3,
    detail_loaded: false,
  }
  const load = async () =>
    ({
      type: 'taskState',
      projects: [{ id: 'repo', path: '/repo' }],
      sessions: [task],
    }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>
  const calls: string[] = []
  const client = {
    connected: true,
    async request(command: any) {
      calls.push(command.type)
      if (command.type === 'loadTaskState') return load()
      expect(command.intent.edit).toEqual({
        type: 'task',
        id: 'same',
        edit: { type: 'archive', archived_at: null },
      })
      expect(command.intent.expected_revision).toBe(4)
      task = { ...task, archived_at: null, metadata_revision: 5 }
      return { type: 'sidebarIntent', result: { type: 'task', session: task } }
    },
  } as unknown as WakuClient
  const remotes = createRemoteDaemons(async () => ({
    client,
    load,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'east', name: 'East', transport: { kind: 'ssh', destination: 'east' } }])
  await remotes.connect('east')
  const result = () => [...remotePaletteTasks(catalogs, new Map()).values()][0]!
  const stale = result()
  expect(stale.task.archived_at).toBe(123)
  expect(catalogs.remoteSidebarTasks()).toEqual([])
  expect(calls).toEqual([])
  const inspection = remoteTaskVisit('east', stale.target.identity, task, 'inspect')
  const location = { kind: 'remote' as const, hostId: 'east', identity: inspection.identity, id: task.id }
  const archived = { ...location, inspection: { projectId: task.project_id, ...inspection.inspection! } }
  expect(catalogs.remoteHistoryTarget(location)).toBeNull()
  expect(catalogs.remoteHistoryTarget(archived)).toEqual(inspection)
  expect(catalogs.remoteHistoryTarget({ ...archived, identity: {} })).toBeNull()
  expect(catalogs.remoteHistoryTarget({ ...archived, inspection: { ...archived.inspection, projectId: 'other' } })).toBeNull()
  expect(inspection.archive).toBeUndefined()
  expect((await catalogs.connectRemoteTask(inspection)).client).toBe(client)
  expect(catalogs.remoteTaskDirectory(inspection)).toBeNull()
  await expect(catalogs.connectRemoteTask({ ...inspection, identity: {} })).rejects.toThrow('host has changed')
  await expect(catalogs.connectRemoteTask({ ...inspection, projectId: 'another' })).rejects.toThrow()
  await expect(catalogs.connectRemoteTask({ ...inspection, ...stale.target })).rejects.toThrow()
  task = { ...task, metadata_revision: 4 }
  expect(calls).toEqual([])
  await expect(catalogs.connectRemoteTask(stale.target)).rejects.toThrow('changed elsewhere')
  await expect(catalogs.connectRemoteTask(inspection)).rejects.toThrow()
  expect(catalogs.remoteHistoryTarget(archived)).toBeNull()
  expect(calls).toEqual(['loadTaskState'])
  const fresh = remoteTaskVisit('east', stale.target.identity, task)
  expect(fresh).toEqual(result().target)
  expect((await catalogs.connectRemoteTask(fresh)).client).toBe(client)
  expect(calls).toEqual(['loadTaskState', 'loadTaskState', 'applySidebarIntent'])
  expect(catalogs.remoteSidebarTasks()[0]?.task.id).toBe('same')
  expect(result()).toBeUndefined()
  expect(catalogs.remoteHistoryTarget(location)?.sessionId).toBe(task.id)
  expect(catalogs.remoteHistoryTarget(archived)).toBeNull()
  catalogs.dispose()
  await remotes.stop()
})

test('empty remote projects open unsent drafts without borrowing local IDs or following a repointed host', async () => {
  const host = (destination: string): RemoteHost => ({
    id: 'remote',
    name: 'Box',
    transport: { kind: 'ssh', destination },
  })
  const remotes = createRemoteDaemons(async () => ({
    client: {} as WakuClient,
    close() {},
    subscribe: () => () => {},
    load: async () =>
      ({
        type: 'taskState',
        projects: [
          { id: 'project', path: '/repo', name: 'Repo' },
          { id: 'friends', path: '/friends', name: 'Friends', kind: 'friends' },
        ],
        sessions: [],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  try {
    remotes.setHosts([host('first')])
    await remotes.connect('remote')
    const identity = remotes.identityFor('remote')!
    const groups = remoteProjectGroups(
      catalogs.remoteSidebarTasks(),
      catalogs.hosts,
      'last_updated',
    )
    expect(groups.map((group) => group.name)).toEqual(['Repo · Box'])
    expect(visibleRemoteProjects(groups, new Set())).toEqual([])
    expect(catalogs.startRemoteDraft('remote', identity, 'friends')).toBe(false)
    expect(catalogs.startRemoteDraft('remote', identity, 'project')).toBe(true)
    expect(catalogs.selection.state.draftProjectId).toBe('project')
    expect(catalogs.selectedRemoteProject()?.identity).toBe(identity)
    const checkout = { kind: 'worktree' as const, path: '/linked', name: 'linked', borrowed: true }
    expect(catalogs.startRemoteDraft('remote', identity, 'project', { checkout })).toBe(true)
    expect(catalogs.selection.state.draftWorktree).toEqual(checkout)
    expect(catalogs.startRemoteDraft('remote', identity, 'project', { checkout: { kind: 'local' } })).toBe(true)
    expect(catalogs.selection.state.draftWorktree).toEqual({ kind: 'local' })
    expect(catalogs.startRemoteDraft('remote', identity, 'project', { incognito: true })).toBe(true)
    expect(catalogs.selection.state.draftIncognitoId).toBeTruthy()
    expect(catalogs.selection.state.draftWorktree).toBeNull()
    const visit = catalogs.selection.captureDraft()
    remotes.setHosts([host('second')])
    expect(visit()).toBe(false)
    expect(catalogs.selectedRemoteProject()).toBeNull()
    expect(catalogs.selection.state.draftProjectId).toBeNull()
    await remotes.connect('remote')
    expect(catalogs.startRemoteDraft('remote', identity, 'project')).toBe(false)
  } finally {
    catalogs.dispose()
    await remotes.stop()
  }
})

test('a same-worktree remote draft expires if the source checkout is adopted away', async () => {
  const checkout = { kind: 'worktree', path: '/checkout', name: 'checkout' } as const
  let adoptedBy: string | undefined
  const remotes = createRemoteDaemons(async () => ({
    client: {} as WakuClient,
    close() {},
    subscribe: () => () => {},
    load: async () => ({
      type: 'taskState',
      projects: [{ id: 'project', path: '/repo' }],
      sessions: [{ id: 'source', project_id: 'project', status: 'idle', detail_loaded: false, workspace: { ...checkout, adoptedBy } }],
    }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  try {
    remotes.setHosts([{ id: 'host', name: 'Box', transport: { kind: 'ssh', destination: 'box' } }])
    await remotes.connect('host')
    const identity = remotes.identityFor('host')!
    const source = { sessionId: 'source', path: checkout.path }
    expect(catalogs.startRemoteDraft('host', identity, 'project', { source: { ...source, path: '/other' } })).toBe(false)
    expect(catalogs.startRemoteDraft('host', identity, 'project', { source })).toBe(true)
    expect(catalogs.selection.state.draftWorktree?.path).toBe(checkout.path)
    expect(catalogs.selection.state.draftIncognitoId).toBeNull()
    expect(catalogs.startRemoteDraft('host', identity, 'project', { source, incognito: true })).toBe(true)
    const privateId = catalogs.selection.state.draftIncognitoId
    expect(privateId).toBeTruthy()
    expect(catalogs.startRemoteDraft('host', identity, 'project', { source, incognito: true })).toBe(true)
    expect(catalogs.selection.state.draftIncognitoId).not.toBe(privateId)
    const visit = catalogs.selection.captureDraft()
    adoptedBy = 'new-owner'
    await remotes.connect('host')
    expect(visit()).toBe(false)
    expect(catalogs.selection.state.draftWorktree).toBeNull()
    expect(catalogs.selection.state.draftIncognitoId).toBeNull()
  } finally {
    catalogs.dispose()
    await remotes.stop()
  }
})

test('a linked remote task opens as soon as its catalog arrives while other hosts still connect', async () => {
  const gates = new Map<string, () => void>()
  const remotes = createRemoteDaemons(async (host) => {
    await new Promise<void>((resolve) => gates.set(host.id, resolve))
    return {
      client: {} as WakuClient,
      close() {},
      load: async () => ({
        type: 'taskState',
        projects: [],
        sessions: [{ id: host.id }],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
      subscribe: () => () => {},
    }
  })
  remotes.setHosts(['other', 'target', 'slow'].map((id) => ({
    id, name: id, transport: { kind: 'direct', address: id, token: '' },
  })))
  remotes.start()
  let landed = false
  const updates = new Set<LocalTaskUpdate>()
  const lookup = waitForLinkedTask(remotes, 'target', undefined, updates).then(() => { landed = true })
  const missing = waitForLinkedTask(remotes, 'missing', undefined, updates)
  expect(updates.size).toBe(2)
  try {
    const controller = new AbortController()
    const superseded = waitForLinkedTask(remotes, 'slow', controller.signal)
    controller.abort()
    await superseded
    expect(remotes.state.hosts.slow?.phase).toBe('connecting')
    gates.get('other')!()
    await remotes.connect('other')
    expect(landed).toBe(false)
    gates.get('target')!()
    await remotes.connect('target')
    await lookup
    expect(updates.size).toBe(1)
    expect(remotes.state.hosts.slow?.phase).toBe('connecting')
    expect(landed).toBe(true)
    gates.get('slow')!()
    await missing
    expect(updates.size).toBe(0)
    expect(remotes.state.hosts.slow?.phase).toBe('connected')
  } finally {
    for (const release of gates.values()) release()
    await remotes.stop()
  }
})

test('linked prompts append to the selected host’s saved draft and leave private text alone', async () => {
  const writes: unknown[] = []
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { new_sessions: { repo: { text: 'Existing' } } } }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const remotes = createRemoteDaemons(async () => ({
    client,
    close() {},
    subscribe: () => () => {},
    load: async () => ({
      type: 'taskState',
      projects: [{ id: 'repo', path: '/repo' }],
      sessions: [],
    }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  try {
    remotes.setHosts([{ id: 'box', name: 'Box', transport: { kind: 'ssh', destination: 'box' } }])
    await remotes.connect('box')
    const identity = remotes.identityFor('box')!
    const drafts = remoteDraftStore(identity)
    drafts.setClient(client)
    const open = (linkedPrompt: string) =>
      catalogs.startRemoteDraft('box', identity, 'repo', { linkedPrompt })
    expect(open('too early')).toBe(false)
    await drafts.load()
    expect(catalogs.startRemoteDraft('box', identity, 'repo', { incognito: true })).toBe(true)
    const id = catalogs.selection.state.draftIncognitoId!
    const privateTarget = composerDraftTarget({ id, incognito: true }, 'repo')
    drafts.edit(privateTarget, 'Private')
    expect(open('First')).toBe(true)
    const current = catalogs.selection.captureDraft()
    expect(open('Second')).toBe(true)
    expect(current()).toBe(true)
    expect(catalogs.selection.state.draftIncognitoId).toBeNull()
    expect(drafts.drafts[privateTarget.id]?.draft.text).toBe('Private')
    await drafts.save(composerDraftTarget({ id: 'draft' }, 'repo'))
    expect(drafts.drafts['new:repo']?.draft.text).toBe('Existing\n\nFirst\n\nSecond')
    expect(writes.at(-1)).toEqual({
      type: 'applyComposerDraftChanges',
      changes: [{
        target: { type: 'newSession', projectId: 'repo' },
        draft: { text: 'Existing\n\nFirst\n\nSecond' },
      }],
    })
    expect(JSON.stringify(writes)).not.toContain('Private')
    const github = { prompt: 'Fix PR 47', fixBranch: 'waku/pr-47/test' }
    expect(catalogs.startRemoteDraft('box', {}, 'repo', { github })).toBe(false)
    expect(catalogs.startRemoteDraft('box', identity, 'repo', { github })).toBe(true)
    expect(catalogs.selection.state.draftWorktree).toEqual({ kind: 'newWorktree', baseBranch: github.fixBranch })
    expect(drafts.drafts['new:repo']?.draft.text).toBe('Fix PR 47\n\nExisting\n\nFirst\n\nSecond')
    expect(drafts.drafts[privateTarget.id]?.draft.text).toBe('Private')
    await drafts.save(composerDraftTarget({ id: 'draft' }, 'repo'))
  } finally {
    catalogs.dispose()
    await remotes.stop()
  }
})

test('a live catalog refresh resolves a task link while an unrelated SSH host is starting', async () => {
  let release!: () => void
  const slow = new Promise<void>((resolve) => { release = resolve })
  let sessions: { id: string }[] = []
  const remotes = createRemoteDaemons(async (host) => {
    if (host.id === 'slow') await slow
    const replacement = host.transport.kind === 'ssh' && host.transport.destination === 'replacement'
    return {
      client: {} as WakuClient,
      close() {},
      load: async () => ({
        type: 'taskState',
        projects: [],
        sessions: replacement ? [{ id: 'target' }] : host.id === 'live' ? sessions : [],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
      subscribe: () => () => {},
    }
  })
  const hosts = (destination: string): RemoteHost[] =>
    ['live', 'slow', 'edited'].map((id) => ({
      id, name: id, transport: { kind: 'ssh', destination: id === 'edited' ? destination : id },
    }))
  remotes.setHosts(hosts('original'))
  remotes.start()
  const controller = new AbortController()
  try {
    await remotes.connect('live')
    await remotes.connect('edited')
    let landed = false
    const lookup = waitForLinkedTask(remotes, 'target', controller.signal).then(() => { landed = true })
    sessions = [{ id: 'unrelated' }]
    await remotes.connect('live')
    await Bun.sleep(0)
    expect(landed).toBe(false)
    remotes.setHosts(hosts('replacement'))
    await remotes.connect('edited')
    await Bun.sleep(0)
    expect(remotes.state.hosts.edited?.catalog?.sessions[0]?.id).toBe('target')
    expect(landed).toBe(false)
    sessions = [{ id: 'target' }]
    await remotes.connect('live')
    await Bun.sleep(0)
    expect(remotes.state.hosts.slow?.phase).toBe('connecting')
    expect(landed).toBe(true)
    await lookup
  } finally {
    controller.abort()
    release()
    await remotes.stop()
  }
})

test('a local catalog update releases only matching links during SSH startup', async () => {
  let release!: () => void
  const slow = new Promise<void>((resolve) => { release = resolve })
  const remotes = createRemoteDaemons(async () => {
    await slow
    throw new Error('offline')
  })
  remotes.setHosts([{ id: 'slow', name: 'Slow', transport: { kind: 'ssh', destination: 'slow' } }])
  remotes.start()
  const updates = new Set<LocalTaskUpdate>()
  const controller = new AbortController()
  try {
    const lookup = waitForLinkedTask(remotes, 'local', controller.signal, updates)
    const other = waitForLinkedTask(remotes, 'other', controller.signal, updates)
    const open = async () => ({ store: {}, projectId: 'local-project' })
    for (const update of updates) update([{ id: 'unrelated' }], open)
    expect(updates.size).toBe(2)
    for (const update of updates) update([{ id: 'local' }], open)
    expect(updates.size).toBe(1)
    expect(await lookup).toBe(open)
    expect(remotes.state.hosts.slow?.phase).toBe('connecting')
    controller.abort()
    expect(await other).toBeUndefined()
    expect(updates.size).toBe(0)
  } finally {
    controller.abort()
    release()
    await remotes.stop()
  }
})

test('remote unread marks survive restart only under the original profile and transport', async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const data = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => data.get(key) ?? null,
      setItem: (key: string, value: string) => data.set(key, value),
    },
  })
  async function visit(draftOwner: string, mark = false) {
    const task = { id: 'same', project_id: 'project', last_reply_at: 20 } as import('@waku/client').AgentSession
    const remotes = createRemoteDaemons(async () => ({
      client: {} as WakuClient,
      load: async () => ({
        type: 'taskState', projects: [{ id: 'project' }], sessions: [task],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
      close() {},
      subscribe: () => () => {},
    }))
    const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
    try {
      remotes.setHosts([{ id: 'host', name: 'Remote', draftOwner, transport: { kind: 'ssh', destination: 'alias' } }])
      await remotes.connect('host')
      const store = catalogs.repliesFor(remotes.identityFor('host')!)!
      if (mark) store.markUnread(task)
      return store.watermarks.same
    } finally {
      catalogs.dispose()
      await remotes.stop()
    }
  }
  try {
    expect(await visit('original', true)).toBe(-1)
    expect(await visit('replacement')).toBe(20)
    expect(await visit('original')).toBe(-1)
  } finally {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})
