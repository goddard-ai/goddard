import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { createDaemonServiceRegistry } from './daemon-services'
import { createRemoteDaemons } from './remote-daemons'
import type { RemoteHost } from './remote-host-records'
import { bindRemoteDaemonServices, remoteServiceIdentity } from './remote-service-bindings'
import { remoteDraftStore } from './remote-composer'

test('remote services follow their own connection and preserve drafts across replacement', async () => {
  const host = (id: string, address: string): RemoteHost => ({
    id,
    name: id,
    transport: { kind: 'direct', address, token: '' },
  })
  const clients = new Map<string, WakuClient>()
  const requests: string[] = []
  const remotes = createRemoteDaemons(async (record) => {
    const address = record.transport.kind === 'direct' ? record.transport.address : ''
    const client = {
      connected: true,
      request: async (command: { type: string }) => {
        requests.push(`${address}:${command.type}`)
        return {
          type: 'settings',
          settings: { composer_drafts_experiment_enabled: false },
        }
      },
    } as unknown as WakuClient
    clients.set(address, client)
    return {
      client,
      close() {},
      load: async () => ({ type: 'taskState', projects: [], sessions: [] }),
      subscribe: () => () => {},
    }
  })
  const registry = createDaemonServiceRegistry({
    changed() {},
    isSelected: () => false,
    beforeDispatch: async () => {},
    checkMutation() {},
    checkpointError() {},
  })
  const stop = bindRemoteDaemonServices(remotes, registry)
  remotes.setHosts([host('a', 'old'), host('b', 'other')])
  await Promise.all([remotes.connect('a'), remotes.connect('b')])
  const a = registry.forDaemon(remoteServiceIdentity('a'))
  const b = registry.forDaemon(remoteServiceIdentity('b'))
  const task = { id: 'shared' } as AgentSession
  a.drafts.edit(task, 'first host')
  b.drafts.edit(task, 'second host')

  remotes.setHosts([host('a', 'new'), host('b', 'other')])
  await expect(a.followUps.remove('shared', 'queued')).rejects.toThrow('connection changed')
  await remotes.connect('a')
  expect(remotes.clientFor('a')).toBe(clients.get('new'))
  expect(registry.forDaemon(remoteServiceIdentity('a'))).toBe(a)
  expect(a.drafts.drafts.shared?.draft.text).toBe('first host')
  expect(b.drafts.drafts.shared?.draft.text).toBe('second host')
  expect(requests.filter((request) => request.endsWith(':getSettings')).sort()).toEqual([
    'new:getSettings',
    'new:getSettings',
    'old:getSettings',
    'old:getSettings',
    'other:getSettings',
    'other:getSettings',
  ])
  stop()
  await expect(a.followUps.remove('shared', 'queued')).rejects.toThrow('connection changed')
  expect(remotes.clientFor('a')).toBe(clients.get('new'))
  await remotes.stop()
})

test('remote composer drafts load for unopened rows and do not follow a replaced host', async () => {
  const remotes = createRemoteDaemons(async (host) => {
    const name = host.transport.kind === 'ssh' ? host.transport.destination : ''
    const client = {
      connected: true,
      request: async (command: { type: string }) =>
        command.type === 'getSettings'
          ? { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
          : { type: 'composerDrafts', drafts: { sessions: { shared: { text: name } } } },
    } as unknown as WakuClient
    return {
      client,
      close() {},
      load: async () => ({ type: 'taskState', projects: [], sessions: [] }),
      subscribe: () => () => {},
    }
  })
  const registry = createDaemonServiceRegistry({
    changed() {},
    isSelected: () => false,
    beforeDispatch: async () => {},
    checkMutation() {},
    checkpointError() {},
  })
  const stop = bindRemoteDaemonServices(remotes, registry)
  const host = (destination: string): RemoteHost => ({
    id: 'a',
    name: 'A',
    transport: { kind: 'ssh', destination },
  })
  try {
    remotes.setHosts([host('old')])
    await remotes.connect('a')
    const old = remotes.identityFor('a')!
    await remoteDraftStore(old).load()
    expect(remoteDraftStore(old).drafts.shared?.draft.text).toBe('old')
    remotes.setHosts([host('new')])
    await remotes.connect('a')
    const next = remotes.identityFor('a')!
    await remoteDraftStore(next).load()
    expect(next).not.toBe(old)
    expect(remoteDraftStore(next).drafts.shared?.draft.text).toBe('new')
    expect(remoteDraftStore(old).drafts.shared?.draft.text).toBe('old')
  } finally {
    stop()
    await remotes.stop()
  }
})
