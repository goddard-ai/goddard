import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createFollowUpStore } from './follow-up-store'

test('a transferred checkout keeps queued messages without checkpointing or steering the previous owner', async () => {
  const calls: string[] = []
  const queue = createFollowUpStore(
    () => {},
    async () => {},
    async () => {
      calls.push('checkpoint')
    },
    'remote',
  )
  let working = true
  queue.setClient({
    connected: true,
    async request(command: { type: string }) {
      calls.push(command.type)
      return {
        type: 'session',
        session: {
          id: 'old',
          status: working ? 'working' : 'idle',
          workspace: { kind: 'worktree', path: '/repo', adoptedBy: 'new' },
          messages: [],
          turns: [{ id: 'turn', status: working ? 'running' : 'completed' }],
          queued_messages: [{ id: 'next', content: 'review', durable: true }],
        },
      }
    },
  } as unknown as WakuClient)
  await expect(queue.steer('old', 'next')).rejects.toThrow('worktree belongs to another task')
  working = false
  await queue.refresh('old')
  expect(queue.queues.old?.[0]?.id).toBe('next')
  expect(queue.errors.old).toContain('remains queued')
  expect(calls.every((type) => type === 'hydrateSession')).toBe(true)
  queue.setClient(null)
})
