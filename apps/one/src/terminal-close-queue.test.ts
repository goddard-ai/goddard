import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createTerminalCloseQueue } from './terminal-close-queue'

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
  queue.enqueue('terminal-id')
  queue.enqueue('terminal-id')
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
