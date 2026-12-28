import { expect, test } from 'bun:test'
import { WakuConnectionError, type WakuClient } from '@waku/client'
import { createDaemonConnection } from './daemon-connection'

test('enables daemon-side summary mode before loading on every supported connection', async () => {
  let listener!: (state: string) => void
  const calls: string[] = []
  const client = {
    connected: true,
    taskViewsAvailable: true,
    subscribeConnectionState: (callback: (state: string) => void) => {
      listener = callback
      return () => {}
    },
    connect: async () => {
      calls.push('connect')
    },
    request: async (command: unknown) => {
      expect(command).toEqual({
        type: 'setTaskView',
        detail: false,
        generation: 1,
        payloads: { kind: 'compact' },
      })
      calls.push('interest')
      return { type: 'ack' }
    },
    disconnect: () => {},
  } as unknown as WakuClient
  const connection = createDaemonConnection(client, {
    onStatus: () => {},
    onConnected: () => calls.push('ready'),
    onDisconnected: () => {},
    retryDelay: () => 0,
  })
  connection.start()
  await new Promise((resolve) => setTimeout(resolve, 0))
  listener('disconnected')
  await new Promise((resolve) => setTimeout(resolve, 10))
  expect(calls).toEqual(['connect', 'interest', 'ready', 'connect', 'interest', 'ready'])
  connection.stop()
})

test('retries when the connection drops during task view setup', async () => {
  let connected = false
  let setups = 0
  let ready = 0
  const client = {
    get connected() {
      return connected
    },
    taskViewsAvailable: true,
    subscribeConnectionState: () => () => {},
    connect: async () => {
      connected = true
    },
    request: async () => {
      if (++setups === 1) {
        connected = false
        throw new Error('disconnected')
      }
      return { type: 'ack' }
    },
    disconnect: () => {
      connected = false
    },
  } as unknown as WakuClient
  const connection = createDaemonConnection(client, {
    onStatus: () => {},
    onConnected: () => {
      ready++
    },
    onDisconnected: () => {},
    retryDelay: () => 0,
  })
  connection.start()
  await new Promise((resolve) => setTimeout(resolve, 10))
  expect(setups).toBe(2)
  expect(ready).toBe(1)
  connection.stop()
})

test('reconnects the same client after a drop and stops retrying after disposal', async () => {
  let listener: ((state: string) => void) | undefined
  let calls = 0
  let disconnected = 0
  const statuses: string[] = []
  const client = {
    connected: true,
    subscribeConnectionState: (callback: (state: string) => void) => {
      listener = callback
      return () => {
        listener = undefined
      }
    },
    connect: async () => {
      calls++
    },
    disconnect: () => {},
  } as unknown as WakuClient
  const connection = createDaemonConnection(client, {
    onStatus: (status) => statuses.push(status),
    onConnected: () => {},
    onDisconnected: () => {
      disconnected++
    },
    retryDelay: () => 0,
  })
  connection.start()
  await Promise.resolve()
  listener?.('disconnected')
  await new Promise((resolve) => setTimeout(resolve, 10))
  expect(calls).toBe(2)
  expect(disconnected).toBe(1)
  expect(statuses).toEqual(['connecting', 'connected', 'disconnected', 'connecting', 'connected'])
  listener?.('disconnected')
  connection.stop()
  await new Promise((resolve) => setTimeout(resolve, 10))
  expect(calls).toBe(2)
})

test('does not retry an authentication failure', async () => {
  let calls = 0
  const statuses: string[] = []
  const client = {
    subscribeConnectionState: () => () => {},
    connect: async () => {
      calls++
      throw new WakuConnectionError('rejected', 'rejected')
    },
    disconnect: () => {},
  } as unknown as WakuClient
  const connection = createDaemonConnection(client, {
    onStatus: (status) => statuses.push(status),
    onConnected: () => {},
    onDisconnected: () => {},
    retryDelay: () => 0,
  })
  connection.start()
  await new Promise((resolve) => setTimeout(resolve, 10))
  expect(calls).toBe(1)
  expect(statuses).toEqual(['connecting', 'error'])
  connection.stop()
})

test('stops after bounded transient attempts', async () => {
  let calls = 0
  const failed = Promise.withResolvers<void>()
  const retries: number[] = []
  const client = {
    subscribeConnectionState: () => () => {},
    connect: async () => {
      calls++
      throw new WakuConnectionError('unreachable', 'offline')
    },
    disconnect: () => {},
  } as unknown as WakuClient
  const connection = createDaemonConnection(client, {
    onStatus: (status) => {
      if (status === 'error') failed.resolve()
    },
    onConnected: () => {},
    onDisconnected: () => {},
    retryDelay: (attempt) => {
      retries.push(attempt)
      return 0
    },
  })
  connection.start()
  try {
    await failed.promise
    expect(calls).toBe(6)
    expect(retries).toEqual([0, 1, 2, 3, 4])
  } finally {
    connection.stop()
  }
})
