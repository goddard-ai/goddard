import { expect, test } from 'bun:test'
import { PROTOCOL_VERSION, type WakuClient } from '@waku/client'
import { createRemoteDaemons } from './remote-daemons'
import type { RemoteHost } from './remote-host-records'
import { createSshRemoteFactory, type SshMaster } from './ssh-transport'

const host: RemoteHost = {
  id: 'host',
  name: 'Remote',
  transport: { kind: 'ssh', destination: 'user@host' },
}
const resource = { version: '0.18.0', script: 'version=%VERSION% protocol=%PROTOCOL%' }

test('provisions, uploads only on missing release, forwards and closes in ownership order', async () => {
  const calls: string[] = []
  let runs = 0
  const master: SshMaster = {
    run: async (script) => {
      calls.push(`run:${script}`)
      return ++runs === 1
        ? { status: 8, stdout: '' }
        : { status: 0, stdout: `token\n4567\n${PROTOCOL_VERSION}\n` }
    },
    uploadDaemon: async (version) => {
      calls.push(`upload:${version}`)
    },
    forward: async (port) => {
      calls.push(`forward:${port}`)
      return {
        port: 8000,
        close: () => {
          calls.push('close-forward')
        },
      }
    },
    close: () => {
      calls.push('close-master')
    },
  }
  const factory = createSshRemoteFactory(
    {
      start: async (destination, interactive) => {
        calls.push(`start:${destination}:${interactive}`)
        return master
      },
    },
    async () => resource,
    async (remote) => {
      expect(remote.transport).toEqual({
        kind: 'direct',
        address: '127.0.0.1:8000',
        token: 'token',
      })
      return {
        client: {} as WakuClient,
        load: async () => ({ type: 'taskState', projects: [], sessions: [] }) as never,
        subscribe: () => () => {},
        close: () => {
          calls.push('close-client')
        },
      }
    },
  )
  const link = await factory(host, true, new AbortController().signal)
  await link.close()
  expect(calls).toEqual([
    'start:user@host:true',
    `run:version=0.18.0 protocol=${PROTOCOL_VERSION}`,
    'upload:0.18.0',
    `run:version=0.18.0 protocol=${PROTOCOL_VERSION}`,
    'forward:4567',
    'close-client',
    'close-forward',
    'close-master',
  ])
})

test('protocol mismatch closes the master without leaking remote output', async () => {
  let closed = 0
  const factory = createSshRemoteFactory(
    {
      start: async () => ({
        run: async () => ({
          status: 0,
          stdout: `sensitive-token\n4567\n${PROTOCOL_VERSION + 1}\n`,
        }),
        uploadDaemon: async () => {},
        forward: async () => {
          throw new Error('unexpected')
        },
        close: () => {
          closed++
        },
      }),
    },
    async () => resource,
  )
  const store = createRemoteDaemons(factory)
  store.setHosts([host])
  await store.connect(host.id)
  expect(store.state.hosts[host.id]?.error).toContain('protocol does not match')
  expect(JSON.stringify(store.state)).not.toContain('sensitive-token')
  store.stop()
  expect(closed).toBe(1)
})

test('cancellation after a forward is created releases the forward and master', async () => {
  const controller = new AbortController()
  const closed: string[] = []
  const factory = createSshRemoteFactory(
    {
      start: async () => ({
        run: async () => ({ status: 0, stdout: `token\n4567\n${PROTOCOL_VERSION}\n` }),
        uploadDaemon: async () => {},
        forward: async () => {
          controller.abort()
          return {
            port: 8000,
            close: () => {
              closed.push('forward')
            },
          }
        },
        close: () => {
          closed.push('master')
        },
      }),
    },
    async () => resource,
  )
  await expect(factory(host, false, controller.signal)).rejects.toThrow('Could not connect')
  expect(closed).toEqual(['forward', 'master'])
})

test('cancellation during provisioning prevents the daemon upload fallback', async () => {
  const controller = new AbortController()
  let uploads = 0
  let closed = 0
  const factory = createSshRemoteFactory(
    {
      start: async () => ({
        run: async () => {
          controller.abort()
          return { status: 8, stdout: '' }
        },
        uploadDaemon: async () => {
          uploads++
        },
        forward: async () => {
          throw new Error('unexpected')
        },
        close: () => {
          closed++
        },
      }),
    },
    async () => resource,
  )
  await expect(factory(host, false, controller.signal)).rejects.toThrow('Could not connect')
  expect(uploads).toBe(0)
  expect(closed).toBe(1)
})

test('rejects an option-like destination before starting SSH', async () => {
  let starts = 0
  const factory = createSshRemoteFactory(
    {
      start: async () => {
        starts++
        throw new Error('unexpected')
      },
    },
    async () => resource,
  )
  await expect(
    factory(
      { ...host, transport: { kind: 'ssh', destination: '-oProxyCommand=bad' } },
      false,
      new AbortController().signal,
    ),
  ).rejects.toThrow('SSH destination is invalid')
  expect(starts).toBe(0)
})

test('cleanup attempts every owned resource and reports a generic failure', async () => {
  const closed: string[] = []
  const factory = createSshRemoteFactory(
    {
      start: async () => ({
        run: async () => ({ status: 0, stdout: 'token\n4567\n' }),
        uploadDaemon: async () => {},
        forward: async () => ({
          port: 8000,
          close: () => {
            closed.push('forward')
            throw new Error('secret')
          },
        }),
        close: () => {
          closed.push('master')
        },
      }),
    },
    async () => resource,
    async () => ({
      client: {} as WakuClient,
      load: async () => ({ type: 'taskState' }) as never,
      subscribe: () => () => {},
      close: () => {
        closed.push('client')
      },
    }),
  )
  const link = await factory(host, false, new AbortController().signal)
  await expect(link.close()).rejects.toThrow('Could not close the SSH connection.')
  expect(closed).toEqual(['client', 'forward', 'master'])
})
