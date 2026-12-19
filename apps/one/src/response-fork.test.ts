import { expect, test } from 'bun:test'
import type { AgentSession, AgentTurn, WakuClient } from '@waku/client'
import { findRecordedFork, forkableTurns, forkResponse } from './response-fork'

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
    project_id: 'project',
    status: 'idle',
    provider: 'codex',
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    history_generation: 3,
    turns: [{ id: 'turn', turn_count: 2, status: 'completed', provider_turn_started: true }],
  }
  const target = { turnId: 'turn', turnCount: 2, historyGeneration: 3 }
  const client = {
    subscribeConnectionState: (listener: (state: string) => void) => {
      listener('connected')
      return () => {}
    },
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
    subscribeConnectionState: (listener: (state: string) => void) => {
      listener('connected')
      return () => {}
    },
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
  const checked = { ...client, checkedResponseForkAvailable: true } as WakuClient
  calls.length = 0
  await forkResponse(checked, 'source', target, () => true, '/repo')
  expect(calls[1]).toEqual([
    {
      type: 'forkSessionFromResponseChecked',
      turnCount: 2,
      turnId: 'turn',
      tipTurnId: 'turn',
      historyGeneration: 3,
      metadataRevision: 0,
      provider: 'codex',
      providerCursor: source.provider_cursor,
      projectId: 'project',
      workspace: { kind: 'local' },
      cwd: '/repo',
    },
    'source',
    undefined,
    { timeoutMs: null },
  ])
  const identified = { ...checked, responseForkReceiptsAvailable: true } as WakuClient
  calls.length = 0
  await forkResponse(identified, 'source', target, () => true, '/repo', () => 'operation-id')
  expect((calls[1] as unknown[])[0]).toMatchObject({
    type: 'forkSessionFromResponseChecked',
    operationId: 'operation-id',
  })
})

test('leaving the task while its history loads prevents a fork request', async () => {
  let release!: (value: unknown) => void
  let current = true
  const commands: string[] = []
  const client = {
    subscribeConnectionState: (listener: (state: string) => void) => {
      listener('connected')
      return () => {}
    },
    request: (command: { type: string }) => {
      commands.push(command.type)
      return new Promise((resolve) => { release = resolve })
    },
  } as unknown as WakuClient
  const pending = forkResponse(
    client,
    'source',
    { turnId: 'turn', turnCount: 1, historyGeneration: 0 },
    () => current,
  )
  current = false
  release({ type: 'session', session: { id: 'source', history_generation: 0 } })
  await expect(pending).rejects.toThrow('changed')
  expect(commands).toEqual(['hydrateSession'])
})

test('a reconnect during preflight prevents sending to the replacement connection', async () => {
  let notify!: (state: string) => void
  let release!: (value: unknown) => void
  let unsubscribed = false
  const commands: string[] = []
  const client = {
    subscribeConnectionState: (listener: (state: string) => void) => {
      notify = listener
      listener('connected')
      return () => { unsubscribed = true }
    },
    request: (command: { type: string }) => {
      commands.push(command.type)
      return new Promise((resolve) => { release = resolve })
    },
  } as unknown as WakuClient
  const pending = forkResponse(client, 'source', { turnId: 'turn', turnCount: 1, historyGeneration: 0 })
  notify('disconnected')
  notify('connected')
  release({ type: 'session', session: { id: 'source', history_generation: 0 } })
  await expect(pending).rejects.toThrow('changed')
  expect(commands).toEqual(['hydrateSession'])
  expect(unsubscribed).toBe(true)
})

test('fork lookup uses the daemon match and treats absence as inconclusive', async () => {
  let found: string | null = null
  const calls: string[] = []
  const client = {
    responseForkReceiptsAvailable: true,
    request: async (command: { type: string }) => {
      calls.push(command.type)
      return { type: 'responseForkFound', session: found ? { id: found } : null }
    },
  } as unknown as WakuClient
  expect(await findRecordedFork(client, 'source', 'operation')).toBeNull()
  found = 'child'
  expect((await findRecordedFork(client, 'source', 'operation'))?.id).toBe('child')
  found = 'source'
  await expect(findRecordedFork(client, 'source', 'operation')).rejects.toThrow('identity is invalid')
  expect(calls).toEqual(['findResponseFork', 'findResponseFork', 'findResponseFork'])
})
