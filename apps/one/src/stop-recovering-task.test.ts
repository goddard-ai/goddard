import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { stopAttachedRuntime, stopRecoveringTask } from './stop-recovering-task'

function setup() {
  const running = {
    ...newTask('project'),
    id: 'task',
    status: 'working',
    history_generation: 2,
    metadata_revision: 3,
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as AgentSession
  const stopped = {
    ...running,
    status: 'idle',
    turns: [
      { ...running.turns[0]!, status: 'interrupted', interruption: 'you' },
    ],
  } as AgentSession
  const state = {
    session: running,
    outcome: 'ok',
    runtime: null as string | null,
    connected: true,
    disconnectOnStop: false,
    supportsCheckedCancel: true,
  }
  const calls: any[] = []
  let onConnection: ((status: string) => void) | undefined
  const client = {
    get connected() {
      return state.connected
    },
    subscribeConnectionState(listener: (status: string) => void) {
      onConnection = listener
      return () => {
        onConnection = undefined
      }
    },
    async request(command: any, sessionId?: string, runtimeId?: string) {
      calls.push({ command, sessionId, runtimeId })
      if (command.type === 'hydrateSession')
        return { type: 'session', session: state.session }
      if (command.type === 'stopLostTurn') {
        if (state.disconnectOnStop) {
          onConnection?.('disconnected')
          onConnection?.('connected')
        }
        if (state.outcome === 'lost') {
          state.session = stopped
          throw new Error('ack lost')
        }
        if (state.outcome === 'changed') {
          state.session = { ...running, history_generation: 4 }
          throw new Error('changed')
        }
        if (state.outcome === 'error')
          throw new Error('unsupported or runtime started')
        state.session = stopped
        return { type: 'session', session: stopped }
      }
      if (command.type === 'attachSession')
        return { type: 'sessionRuntime', runtimeId: state.runtime }
      if (command.type === 'cancelRecoveryTurn') {
        if (!state.supportsCheckedCancel)
          throw new Error('checked cancellation unsupported')
        return { type: 'ack' }
      }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  return {
    client,
    state,
    calls,
    running,
    stopped,
    hasListener: () => Boolean(onConnection),
  }
}

test('Stop records the exact orphaned turn before acknowledging success', async () => {
  const f = setup()
  await stopRecoveringTask(f.client, 'task', () => true)
  expect(f.calls[1]).toMatchObject({
    sessionId: 'task',
    command: {
      type: 'stopLostTurn',
      turnId: 'turn',
      historyGeneration: 2,
      metadataRevision: 3,
    },
  })
  expect(f.hasListener()).toBe(false)
})

test('a lost Stop acknowledgement is reconciled without repeating the command', async () => {
  const f = setup()
  f.state.outcome = 'lost'
  await stopRecoveringTask(f.client, 'task', () => true)
  expect(
    f.calls.filter((call) => call.command.type === 'stopLostTurn'),
  ).toHaveLength(1)
  expect(
    f.calls.some((call) => call.command.type === 'cancelRecoveryTurn'),
  ).toBe(false)
})

test('a runtime that won the race is cancelled, while an unsupported daemon cannot falsely acknowledge Stop', async () => {
  const raced = setup()
  raced.state.outcome = 'error'
  raced.state.runtime = 'runtime'
  await stopRecoveringTask(raced.client, 'task', () => true)
  expect(raced.calls.at(-1)).toMatchObject({
    command: {
      type: 'cancelRecoveryTurn',
      turnId: 'turn',
      historyGeneration: 2,
      metadataRevision: 3,
    },
    runtimeId: 'runtime',
  })
  const old = setup()
  old.state.outcome = 'error'
  await expect(
    stopRecoveringTask(old.client, 'task', () => true),
  ).rejects.toThrow('unsupported')
  expect(
    old.calls.some((call) => call.command.type === 'cancelRecoveryTurn'),
  ).toBe(false)
})

test('changed history and disconnect-reconnect prevent fallback cancellation', async () => {
  const changed = setup()
  changed.state.outcome = 'changed'
  changed.state.runtime = 'runtime'
  await expect(
    stopRecoveringTask(changed.client, 'task', () => true),
  ).rejects.toThrow('changed')
  expect(
    changed.calls.some((call) => call.command.type === 'cancelRecoveryTurn'),
  ).toBe(false)
  const stale = setup()
  stale.state.disconnectOnStop = true
  await expect(
    stopRecoveringTask(stale.client, 'task', () => true),
  ).rejects.toThrow('connection changed')
  expect(
    stale.calls.some((call) => call.command.type === 'cancelRecoveryTurn'),
  ).toBe(false)
  expect(stale.hasListener()).toBe(false)
})

test('an older daemon with a newly attached runtime does not receive an unchecked cancel', async () => {
  const f = setup()
  f.state.outcome = 'error'
  f.state.runtime = 'runtime'
  f.state.supportsCheckedCancel = false
  await expect(
    stopRecoveringTask(f.client, 'task', () => true),
  ).rejects.toThrow('checked cancellation unsupported')
  expect(
    f.calls.filter((call) => call.command.type === 'cancelRecoveryTurn'),
  ).toHaveLength(1)
  expect(f.calls.some((call) => call.command.type === 'cancel')).toBe(false)
})

test('a stalled driver cannot delay helper cancellation or redirect it to a new runtime', async () => {
  const calls: string[][] = []
  let release!: () => void
  const stalled = new Promise<void>((resolve) => { release = resolve })
  const client = {
    async request(command: { type: string }, task: string, runtime: string) {
      calls.push([command.type, task, runtime])
      if (command.type === 'cancel') await stalled
      return { type: command.type === 'cancel' ? 'ack' : 'unavailable' }
    },
  } as unknown as WakuClient
  const stopping = stopAttachedRuntime(client, 'task', 'original')
  expect(calls).toEqual([
    ['cancel', 'task', 'original'],
    ['cancelComputerUse', 'task', 'original'],
  ])
  release()
  await expect(stopping).rejects.toThrow('Computer Use')
})
