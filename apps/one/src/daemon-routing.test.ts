import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createDaemonRouting, type DaemonOwner } from './daemon-routing'

const local: DaemonOwner = { kind: 'local' }
const remote = (hostId: string): DaemonOwner => ({ kind: 'remote', hostId })

test('offline remote ownership never falls through to the local daemon', () => {
  const localClient = {} as WakuClient
  const remoteClient = {} as WakuClient
  let online = true
  const routing = createDaemonRouting({
    local: () => localClient,
    remote: () => (online ? remoteClient : null),
  })
  routing.replaceLocalCatalog(['local-project'], ['local-task'])
  routing.replaceRemoteCatalog(
    'host',
    ['remote-project'],
    ['remote-task'],
    [{ id: 'draft', project_id: 'remote-project' }],
  )
  expect(routing.clientForSession(local, 'local-task')).toBe(localClient)
  expect(routing.clientForSession(remote('host'), 'remote-task')).toBe(remoteClient)
  expect(routing.clientForSession(remote('host'), 'draft')).toBe(remoteClient)
  online = false
  expect(() => routing.clientForSession(remote('host'), 'remote-task')).toThrow(
    'remote daemon is disconnected',
  )
  expect(() => routing.clientForProject(remote('host'), 'remote-project')).toThrow(
    'remote daemon is disconnected',
  )
  expect(() => routing.clientForSession(local, 'unknown')).toThrow('owner is unknown')
})

test('overlapping identifiers retain separate owners across catalog changes', () => {
  const localClient = {} as WakuClient
  const one = {} as WakuClient
  const two = {} as WakuClient
  const routing = createDaemonRouting({
    local: () => localClient,
    remote: (hostId) => (hostId === 'one' ? one : two),
  })
  routing.replaceLocalCatalog(['shared'], ['shared'])
  routing.replaceRemoteCatalog('one', ['shared'], ['shared'])
  routing.replaceRemoteCatalog('two', ['shared'], ['shared'])
  for (const [owner, client] of [
    [local, localClient],
    [remote('one'), one],
    [remote('two'), two],
  ] as const) {
    expect(routing.clientForSession(owner, 'shared')).toBe(client)
    expect(routing.clientForProject(owner, 'shared')).toBe(client)
  }
  routing.invalidateRemote('one')
  expect(() => routing.clientForSession(remote('one'), 'shared')).toThrow('remote host changed')
  expect(routing.clientForSession(local, 'shared')).toBe(localClient)
  expect(routing.clientForSession(remote('two'), 'shared')).toBe(two)
  routing.replaceRemoteCatalog('one', [], [])
  expect(() => routing.clientForSession(remote('one'), 'shared')).toThrow('owner is unknown')
  expect(routing.clientForSession(local, 'shared')).toBe(localClient)
  expect(routing.clientForSession(remote('two'), 'shared')).toBe(two)
  routing.removeRemote('two')
  expect(() => routing.clientForSession(remote('two'), 'shared')).toThrow('owner is unknown')
  expect(routing.clientForSession(local, 'shared')).toBe(localClient)
})

test('repointing a host fences old rows until the replacement catalog confirms ownership', () => {
  const remoteClient = {} as WakuClient
  const routing = createDaemonRouting({ local: () => null, remote: () => remoteClient })
  const owner = remote('host')
  routing.replaceRemoteCatalog(
    'host',
    ['project'],
    ['old', 'shared'],
    [{ id: 'old-draft', project_id: 'project' }],
  )
  routing.invalidateRemote('host')
  expect(() => routing.clientForSession(owner, 'old')).toThrow('remote host changed')
  routing.replaceRemoteCatalog(
    'host',
    ['project'],
    ['shared'],
    [{ id: 'old-draft', project_id: 'project' }],
  )
  expect(() => routing.clientForSession(owner, 'old')).toThrow('owner is unknown')
  expect(() => routing.clientForSession(owner, 'old-draft')).toThrow('owner is unknown')
  routing.replaceRemoteCatalog(
    'host',
    ['project'],
    ['shared'],
    [{ id: 'old-draft', project_id: 'project' }],
  )
  expect(() => routing.clientForSession(owner, 'old-draft')).toThrow('owner is unknown')
  expect(routing.clientForSession(owner, 'shared')).toBe(remoteClient)
})

test('locally retained drafts keep their owner when absent from the daemon catalog', () => {
  const localClient = {} as WakuClient
  const routing = createDaemonRouting({ local: () => localClient, remote: () => null })
  routing.replaceLocalCatalog(['project'], [], ['draft'])
  expect(routing.clientForSession(local, 'draft')).toBe(localClient)
  expect(() => routing.clientForSession(remote('host'), 'draft')).toThrow('owner is unknown')
})
