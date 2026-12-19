import { expect, test } from 'bun:test'
import type { ResponsePayload, WakuClient } from '@waku/client'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { createRemoteDaemons, type RemoteLinkFactory } from './remote-daemons'
import type { RemoteHost } from './remote-hosts'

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
  expect(catalogs.routing.clientForSession(owner, 'shared-task')).toBe(clients.get('first'))
  disconnect()
  expect(remotes.identityFor('host')).toBe(identity)
  expect(catalogs.hosts.host?.catalog?.sessions[0]?.id).toBe('shared-task')
  expect(() => catalogs.routing.clientForSession(owner, 'shared-task')).toThrow(
    'remote daemon is disconnected',
  )
  const reconnected = await catalogs.connectRemoteProject('host', 'shared-project', '/repo')
  expect(reconnected.identity).toBe(identity)
  expect(reconnected.client).toBe(clients.get('first'))
  await expect(catalogs.connectRemoteProject('host', 'shared-project', '/other')).rejects.toThrow(
    'Could not connect to this remote project',
  )
  disconnect()
  remotes.setHosts([host('second')])
  expect(remotes.identityFor('host')).not.toBe(identity)
  expect(() => catalogs.routing.clientForSession(owner, 'shared-task')).toThrow('owner is unknown')
  expect(catalogs.routing.clientForSession(local, 'shared-task')).toBe(localClient)
  await remotes.connect('host')
  expect(catalogs.routing.clientForSession(owner, 'shared-task')).toBe(clients.get('second'))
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
