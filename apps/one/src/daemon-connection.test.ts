import { expect, test } from 'bun:test'
import { WakuConnectionError, type WakuClient } from '@waku/client'
import { createDaemonConnection } from './daemon-connection'

test('reconnects the same client after a drop and stops retrying after disposal', async () => {
  let listener: ((state: string) => void) | undefined
  let calls = 0
  let disconnected = 0
  const statuses: string[] = []
  const client = {
    connected: true,
    subscribeConnectionState: (callback: (state: string) => void) => { listener = callback; return () => { listener = undefined } },
    connect: async () => { calls++ },
    disconnect: () => {},
  } as unknown as WakuClient
  const connection = createDaemonConnection(client, {
    onStatus: (status) => statuses.push(status), onConnected: () => {},
    onDisconnected: () => { disconnected++ }, retryDelay: () => 0,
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
    connect: async () => { calls++; throw new WakuConnectionError('rejected', 'rejected') },
    disconnect: () => {},
  } as unknown as WakuClient
  const connection = createDaemonConnection(client, {
    onStatus: (status) => statuses.push(status), onConnected: () => {}, onDisconnected: () => {}, retryDelay: () => 0,
  })
  connection.start()
  await new Promise((resolve) => setTimeout(resolve, 10))
  expect(calls).toBe(1)
  expect(statuses).toEqual(['connecting', 'error'])
  connection.stop()
})

test('stops after bounded transient attempts', async () => {
  let calls = 0
  const statuses: string[] = []
  const client = {
    subscribeConnectionState: () => () => {},
    connect: async () => { calls++; throw new WakuConnectionError('unreachable', 'offline') },
    disconnect: () => {},
  } as unknown as WakuClient
  const connection = createDaemonConnection(client, {
    onStatus: (status) => statuses.push(status), onConnected: () => {}, onDisconnected: () => {}, retryDelay: () => 0,
  })
  connection.start()
  await new Promise((resolve) => setTimeout(resolve, 30))
  expect(calls).toBe(6)
  expect(statuses.at(-1)).toBe('error')
  connection.stop()
})
