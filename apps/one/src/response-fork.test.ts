import { expect, test } from 'bun:test'
import type { AgentSession, AgentTurn, WakuClient } from '@waku/client'
import { forkableTurns, forkResponse } from './response-fork'

test('only settled supported provider turns with a matching cursor can be forked', () => {
  const task = {
    id: 'task',
    status: 'idle',
    provider: 'codex',
    provider_cursor: { provider: 'codex', threadId: 'thread' },
  } as AgentSession
  const turns = [
    { id: 'ready', turn_count: 1, status: 'completed', provider_turn_started: true },
    { id: 'local', turn_count: 2, status: 'completed', provider_turn_started: false },
    { id: 'running', turn_count: 3, status: 'running', provider_turn_started: true },
  ] as AgentTurn[]
  expect([...forkableTurns(task, task, turns)]).toEqual([['ready', 1]])
  expect(forkableTurns({ ...task, status: 'working' }, task, turns).size).toBe(0)
  expect(forkableTurns(task, { ...task, provider_cursor: null }, turns).size).toBe(0)
  expect(forkableTurns({ ...task, provider: 'goose' }, task, turns).size).toBe(0)
})

test('fork requests the daemon operation and rejects an invalid result', async () => {
  const calls: unknown[] = []
  const source = {
    id: 'source',
    status: 'idle',
    provider: 'codex',
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    history_generation: 3,
    turns: [{ id: 'turn', turn_count: 2, status: 'completed', provider_turn_started: true }],
  }
  const target = { turnId: 'turn', turnCount: 2, historyGeneration: 3 }
  const client = {
    request: async (...args: unknown[]) => {
      calls.push(args)
      if ((args[0] as { type: string }).type === 'hydrateSession')
        return { type: 'session', session: source }
      return { type: 'sessionForked', session: { id: 'fork' }, checkpointWarning: null }
    },
  } as unknown as WakuClient
  expect((await forkResponse(client, 'source', target)).session.id).toBe('fork')
  expect(calls[1]).toEqual([
    { type: 'forkSessionFromResponse', turnCount: 2 },
    'source',
    undefined,
    { timeoutMs: null },
  ])
  const invalid = {
    request: async (command: { type: string }) =>
      command.type === 'hydrateSession'
        ? { type: 'session', session: source }
        : { type: 'sessionForked', session: { id: 'source' } },
  } as unknown as WakuClient
  await expect(forkResponse(invalid, 'source', target)).rejects.toThrow('did not confirm')
  calls.length = 0
  await expect(forkResponse(client, 'source', { ...target, historyGeneration: 2 })).rejects.toThrow(
    'changed',
  )
  expect(calls).toHaveLength(1)
})
