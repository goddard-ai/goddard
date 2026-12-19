import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createTerminalCloseQueue } from './terminal-close-queue'

function memoryStorage(): Storage {
  const values = new Map<string, string>()
  return {
    get length() {
      return values.size
    },
    clear() {
      values.clear()
    },
    getItem(key) {
      return values.get(key) ?? null
    },
    key(index) {
      return [...values.keys()][index] ?? null
    },
    removeItem(key) {
      values.delete(key)
    },
    setItem(key, value) {
      values.set(key, value)
    },
  }
}

test('reports an unreadable close journal so layout recovery can retry safely', () => {
  const broken = {
    get length(): number { throw new Error('storage unavailable') },
  } as Storage
  const queue = createTerminalCloseQueue()
  queue.restore(broken, 'daemon')
  expect(queue.isDurable()).toBe(false)
  queue.dispose()
  const recovered = createTerminalCloseQueue()
  recovered.restore(memoryStorage(), 'daemon')
  expect(recovered.isDurable()).toBe(true)
  recovered.dispose()
})

test('a staged close survives restart and is scoped to its daemon endpoint', async () => {
  const storage = memoryStorage()
  const id = 'ed55618b-4a31-4f4c-81d7-ff98b920cf1f'
  const first = createTerminalCloseQueue()
  first.restore(storage, 'daemon-a')
  expect(first.stage(id)).toBe(true)
  first.dispose()

  const calls: string[] = []
  const client = {
    connected: true,
    request: async (_command: unknown, terminal: string) => {
      calls.push(terminal)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const other = createTerminalCloseQueue()
  other.restore(storage, 'daemon-b')
  other.setClient(client)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(calls).toEqual([])
  other.dispose()

  const restored = createTerminalCloseQueue()
  restored.restore(storage, 'daemon-a')
  restored.setClient(client)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(calls).toEqual([id])
  expect(storage.length).toBe(0)
  restored.dispose()
})

test('an intent stays staged until its renderer has finished closing', async () => {
  const storage = memoryStorage()
  const id = '76bb94c0-c1d2-4820-9de8-80e79a17f875'
  const calls: string[] = []
  const client = {
    connected: true,
    request: async (_command: unknown, terminal: string) => {
      calls.push(terminal)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const queue = createTerminalCloseQueue()
  queue.restore(storage, 'daemon')
  queue.setClient(client)
  expect(queue.stage(id)).toBe(true)
  expect(calls).toEqual([])
  queue.release(id)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(calls).toEqual([id])
  expect(storage.length).toBe(0)
  queue.dispose()
})

test('failed terminal closes are retried on reconnect with the original terminal identity', async () => {
  const calls: Array<{ id: string; runtime: string; type: string }> = []
  let fail!: (cause: Error) => void
  const first = {
    connected: true,
    request: (command: { type: string }, id: string, runtime: string) => {
      calls.push({ id, runtime, type: command.type })
      return new Promise((_resolve, reject) => {
        fail = reject
      })
    },
  } as unknown as WakuClient
  const second = {
    connected: true,
    request: async (command: { type: string }, id: string, runtime: string) => {
      calls.push({ id, runtime, type: command.type })
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const queue = createTerminalCloseQueue()
  queue.setClient(first)
  queue.stage('terminal-id')
  queue.release('terminal-id')
  queue.stage('terminal-id')
  queue.release('terminal-id')
  queue.setClient(null)
  queue.setClient(second)
  fail(new Error('connection lost'))
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(calls).toEqual([
    { type: 'closeTerminal', id: 'terminal-id', runtime: 'terminal-id' },
    { type: 'closeTerminal', id: 'terminal-id', runtime: 'terminal-id' },
  ])
  queue.setClient(null)
  queue.setClient(second)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(calls).toHaveLength(2)
  queue.dispose()
})
