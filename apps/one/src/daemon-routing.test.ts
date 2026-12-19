import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createDaemonRouting } from './daemon-routing'

test('offline remote ownership never falls through to the local daemon', () => {
  const local = {} as WakuClient
  const remote = {} as WakuClient
  let online = true
  const routing = createDaemonRouting({
    local: () => local,
    remote: () => (online ? remote : null),
  })
  routing.replaceLocalCatalog(['local-project'], ['local-task'])
  routing.replaceRemoteCatalog(
    'host',
    ['remote-project'],
    ['remote-task'],
    [{ id: 'draft', project_id: 'remote-project' }],
  )
  expect(routing.clientForSession('local-task')).toBe(local)
  expect(routing.clientForSession('remote-task')).toBe(remote)
  expect(routing.clientForSession('draft')).toBe(remote)
  online = false
  expect(() => routing.clientForSession('remote-task')).toThrow('remote daemon is disconnected')
  expect(() => routing.clientForProject('remote-project')).toThrow('remote daemon is disconnected')
  expect(() => routing.clientForSession('unknown')).toThrow('owner is unknown')
})

test('catalog replacement removes only its own claims and keeps a newer remote owner', () => {
  const routing = createDaemonRouting({ local: () => null, remote: () => null })
  routing.replaceLocalCatalog(['local'], ['shared', 'local-task'])
  routing.replaceRemoteCatalog('one', ['project'], ['shared', 'one-task'])
  routing.replaceRemoteCatalog('two', ['project'], ['shared', 'two-task'])
  routing.replaceRemoteCatalog('one', [], [])
  expect(routing.sessionOwner('shared')).toEqual({ kind: 'remote', hostId: 'two' })
  expect(routing.sessionOwner('one-task')).toBeUndefined()
  expect(routing.projectOwner('project')).toEqual({ kind: 'remote', hostId: 'two' })
  routing.replaceLocalCatalog([], [])
  expect(routing.sessionOwner('local-task')).toBeUndefined()
  expect(routing.sessionOwner('shared')).toEqual({ kind: 'remote', hostId: 'two' })
  routing.removeRemote('two')
  expect(routing.sessionOwner('shared')).toBeUndefined()
})

test('repointing a host fences old rows until the replacement catalog confirms ownership', () => {
  const local = {} as WakuClient
  const remote = {} as WakuClient
  const routing = createDaemonRouting({ local: () => local, remote: () => remote })
  routing.replaceRemoteCatalog(
    'host',
    ['project'],
    ['old', 'shared'],
    [{ id: 'old-draft', project_id: 'project' }],
  )
  routing.invalidateRemote('host')
  expect(() => routing.clientForSession('old')).toThrow('remote host changed')
  routing.replaceRemoteCatalog(
    'host',
    ['project'],
    ['shared'],
    [{ id: 'old-draft', project_id: 'project' }],
  )
  expect(() => routing.clientForSession('old')).toThrow('owner is unknown')
  expect(() => routing.clientForSession('old-draft')).toThrow('owner is unknown')
  routing.replaceRemoteCatalog(
    'host',
    ['project'],
    ['shared'],
    [{ id: 'old-draft', project_id: 'project' }],
  )
  expect(() => routing.clientForSession('old-draft')).toThrow('owner is unknown')
  expect(routing.clientForSession('shared')).toBe(remote)
})

test('locally retained drafts keep their owner when absent from the daemon catalog', () => {
  const local = {} as WakuClient
  const routing = createDaemonRouting({ local: () => local, remote: () => null })
  routing.replaceLocalCatalog(['project'], [], ['draft'])
  expect(routing.clientForSession('draft')).toBe(local)
})
