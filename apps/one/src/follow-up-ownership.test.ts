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

test('attaching a runtime cannot retarget a saved steer or send a removed prompt', async () => {
  const turn = { id: 'turn', status: 'running', provider_turn_started: true }
  const message = { id: 'next', content: 'review', durable: true }
  const task = {
    id: 'task',
    status: 'working',
    workspace: { kind: 'worktree', path: '/repo' },
    messages: [],
    turns: [turn],
    queued_messages: [message],
  }
  for (const [change, reason] of [
    [{ turns: [{ ...turn, id: 'replacement' }] }, 'active turn changed'],
    [{ workspace: { ...task.workspace, adoptedBy: 'new' } }, 'cannot be resumed'],
    [{ workspace: { ...task.workspace, path: '/other' } }, 'workspace changed'],
    [{ history_generation: 1 }, 'history changed'],
    [{ queued_messages: [] }, 'follow-up changed'],
    [{ queued_messages: [{ ...message, durable: false }] }, 'follow-up changed'],
    [{ queued_messages: [{ ...message, source: { agent: { sentBy: 'another' } } }] }, 'follow-up changed'],
    [{ queued_messages: [{ ...message, hidden: true }] }, 'follow-up changed'],
    [{ queued_messages: [{ ...message, content: 'edited' }] }, 'follow-up changed'],
    [{ messages: [{ role: 'assistant', streaming: true }] }, 'cannot accept a steer'],
  ] as const) {
    const calls: string[] = []
    let attached = false
    const queue = createFollowUpStore(() => {}, async () => {}, async () => {})
    queue.setClient({
      connected: true,
      async request(command: { type: string }) {
        calls.push(command.type)
        if (command.type === 'hydrateSession')
          return { type: 'session', session: attached ? { ...task, ...change } : task }
        if (command.type === 'attachSession') {
          attached = true
          return { type: 'sessionRuntime', runtimeId: 'runtime', supportsSteer: true }
        }
        throw new Error(command.type)
      },
    } as unknown as WakuClient)
    await expect(queue.steer(task.id, message.id)).rejects.toThrow(reason)
    expect(calls).toEqual(['hydrateSession', 'attachSession', 'hydrateSession'])
    expect(queue.steering[message.id]).toBeUndefined()
    queue.setClient(null)
  }
})
