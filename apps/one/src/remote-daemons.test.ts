import { expect, test } from 'bun:test'
import type { ResponsePayload, WakuClient } from '@waku/client'
import {
  createRemoteDaemons,
  RemoteTransportCleanupError,
  type RemoteLinkFactory,
} from './remote-daemons'
import { readRemoteHosts, type RemoteHost } from './remote-hosts'

const id = '00000000-0000-0000-0000-000000000001'
const host = (address: string): RemoteHost => ({
  id,
  name: 'Remote',
  transport: { kind: 'direct', address, token: 'secret' },
})
const catalog = (name: string) =>
  ({ type: 'taskState', projects: [{ id: name }], sessions: [] }) as unknown as Extract<
    ResponsePayload,
    { type: 'taskState' }
  >
function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => {
    resolve = done
  })
  return { promise, resolve }
}

test('reads existing direct and SSH host records without accepting invalid destinations', () => {
  const records = readRemoteHosts({
    remote_hosts: [
      { id, name: 'Direct', address: ' host:34123 ', token: 'secret' },
      {
        id: '00000000-0000-0000-0000-000000000002',
        name: 'SSH',
        ssh_destination: ' user@server ',
        address: '',
        token: '',
      },
      {
        id: '00000000-0000-0000-0000-000000000003',
        name: 'Bad',
        ssh_destination: '-oProxyCommand=bad',
      },
      { id, name: 'Duplicate', address: 'other', token: 'other' },
    ],
  })
  expect(records).toEqual([
    { id, name: 'Direct', transport: { kind: 'direct', address: 'host:34123', token: 'secret' } },
    {
      id: '00000000-0000-0000-0000-000000000002',
      name: 'SSH',
      transport: { kind: 'ssh', destination: 'user@server' },
    },
  ])
})

test('repointing a host fences a late connection and closes its old link', async () => {
  const pending = deferred<Awaited<ReturnType<RemoteLinkFactory>>>()
  const finishClose = deferred<void>()
  let closed = 0
  let opened = 0
  const oldLink = {
    client: {} as WakuClient,
    close: async () => {
      closed++
      await finishClose.promise
    },
    load: async () => catalog('old'),
    subscribe: () => () => {},
  }
  const newLink = {
    client: {} as WakuClient,
    close: () => {},
    load: async () => catalog('new'),
    subscribe: () => () => {},
  }
  const store = createRemoteDaemons(async (record) => {
    opened++
    return record.transport.kind === 'direct' && record.transport.address === 'old'
      ? pending.promise
      : newLink
  })
  store.setHosts([host('old')])
  const old = store.connect(id)
  await Promise.resolve()
  store.setHosts([host('new')])
  const replacement = store.connect(id)
  pending.resolve(oldLink)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(opened).toBe(1)
  finishClose.resolve()
  await old
  await replacement
  expect(closed).toBe(1)
  expect(store.state.hosts[id]?.catalog?.projects[0]?.id).toBe('new')
  expect(store.clientFor(id)).toBe(newLink.client)
  store.stop()
})

test('failed cleanup prevents a replacement from reusing the host transport', async () => {
  const pending = deferred<Awaited<ReturnType<RemoteLinkFactory>>>()
  let opened = 0
  const store = createRemoteDaemons(async () => {
    opened++
    return pending.promise
  })
  store.setHosts([host('old')])
  const old = store.connect(id).catch(() => {})
  await Promise.resolve()
  store.setHosts([host('new')])
  const replacement = store.connect(id)
  pending.resolve({
    client: {} as WakuClient,
    close: async () => {
      throw new Error('sensitive output')
    },
    load: async () => catalog('old'),
    subscribe: () => () => {},
  })
  await old
  await replacement
  expect(opened).toBe(1)
  expect(store.state.hosts[id]?.phase).toBe('error')
  expect(JSON.stringify(store.state)).not.toContain('sensitive output')
  await expect(store.stop()).rejects.toThrow('Could not close a remote connection.')
})

test('coalesces catalog changes and retains the last catalog when disconnected', async () => {
  const waiting = deferred<ReturnType<typeof catalog>>()
  let change!: () => void
  let disconnect!: () => void
  let loads = 0
  const link = {
    client: {} as WakuClient,
    close: () => {},
    load: async () =>
      ++loads === 1 ? catalog('first') : loads === 2 ? waiting.promise : catalog('latest'),
    subscribe: (onChange: () => void, onDisconnect: () => void) => {
      change = onChange
      disconnect = onDisconnect
      return () => {}
    },
  }
  const store = createRemoteDaemons(async () => link)
  store.setHosts([host('remote')])
  await store.connect(id)
  change()
  change()
  expect(loads).toBe(2)
  waiting.resolve(catalog('intermediate'))
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(loads).toBe(3)
  expect(store.state.hosts[id]?.catalog?.projects[0]?.id).toBe('latest')
  disconnect()
  expect(store.state.hosts[id]?.phase).toBe('offline')
  expect(store.state.hosts[id]?.catalog?.projects[0]?.id).toBe('latest')
  expect(store.clientFor(id)).toBeNull()
  store.stop()
})

test('connection errors do not expose credentials and automatic attempts stay noninteractive', async () => {
  const modes: boolean[] = []
  const store = createRemoteDaemons(async (_host, interactive) => {
    modes.push(interactive)
    throw new Error('secret')
  })
  store.setHosts([host('remote')])
  await store.connect(id)
  expect(modes).toEqual([false])
  expect(store.state.hosts[id]?.error).toBe('Could not connect to the remote host.')
  expect(JSON.stringify(store.state)).not.toContain('secret')
  store.stop()
})

test('an unconfirmed transport cleanup blocks a new connection on the same host', async () => {
  let attempts = 0
  const store = createRemoteDaemons(async () => {
    attempts++
    throw new RemoteTransportCleanupError('private')
  })
  store.setHosts([host('remote')])
  await store.connect(id)
  await store.connect(id)
  expect(attempts).toBe(1)
  expect(store.state.hosts[id]?.phase).toBe('error')
  expect(JSON.stringify(store.state)).not.toContain('private')
  await expect(store.stop()).rejects.toThrow('Could not close a remote connection.')
})

test('stopping while a connection is pending closes the late link', async () => {
  const pending = deferred<Awaited<ReturnType<RemoteLinkFactory>>>()
  let closed = 0
  const store = createRemoteDaemons(() => pending.promise)
  store.setHosts([host('remote')])
  const connecting = store.connect(id)
  await Promise.resolve()
  const stopping = store.stop()
  pending.resolve({
    client: {} as WakuClient,
    close: () => {
      closed++
    },
    load: async () => catalog('late'),
    subscribe: () => () => {},
  })
  await connecting
  await stopping
  expect(closed).toBe(1)
  expect(store.state.hosts[id]?.phase).toBe('offline')
  expect(store.state.hosts[id]?.catalog).toBeNull()
})

test('a disconnect observed during subscription retires the link and listener', async () => {
  let closed = 0
  let unsubscribed = 0
  let loaded = 0
  const store = createRemoteDaemons(async () => ({
    client: {} as WakuClient,
    close: () => {
      closed++
    },
    load: async () => {
      loaded++
      return catalog('unexpected')
    },
    subscribe: (_change, disconnected) => {
      disconnected()
      return () => {
        unsubscribed++
      }
    },
  }))
  store.setHosts([host('remote')])
  await store.connect(id)
  expect(closed).toBe(1)
  expect(unsubscribed).toBe(1)
  expect(loaded).toBe(0)
  expect(store.state.hosts[id]?.phase).toBe('offline')
  store.stop()
})
