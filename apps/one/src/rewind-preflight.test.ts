import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  inspectMessageRewind,
  rewindableTurns,
  watchRewindableTurns,
  type RewindTarget,
} from './rewind-preflight'

function fixture(refs: string[]) {
  const task = {
    id: 'task',
    project_id: 'project',
    status: 'idle',
    provider: 'codex',
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    history_generation: 3,
    metadata_revision: 2,
    workspace: { kind: 'worktree', path: '/work' },
    turns: [{ id: 'turn', turn_count: 2, status: 'completed', provider_turn_started: true }],
    messages: [{ id: 'prompt', turn_id: 'turn', role: 'user', content: 'start' }],
  }
  const calls: Array<Record<string, unknown>> = []
  const client = {
    request: async (command: Record<string, unknown>) => {
      calls.push(command)
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', sessions: [task], projects: [{ id: 'project', path: '/repo' }] }
      const operation = command.operation as { type: string; git_ref: string }
      if (operation.type === 'hasRef')
        return {
          type: 'workspace',
          result: { type: 'bool', value: refs.includes(operation.git_ref) },
        }
      throw new Error('Unexpected mutation')
    },
  } as unknown as WakuClient
  const target: RewindTarget = {
    taskId: 'task',
    messageId: 'prompt',
    turnId: 'turn',
    turnCount: 2,
    historyGeneration: 3,
    cwd: '/work',
  }
  return { client, task, calls, target }
}

test('preflight prefers the exact turn-start snapshot and only reads state', async () => {
  const item = fixture(['refs/waku/session-task-turn-start-2'])
  const result = await inspectMessageRewind(item.client, item.target)
  expect(result.restoreRef).toBe('refs/waku/session-task-turn-start-2')
  expect(item.calls.map((call) => call.type)).toEqual([
    'hydrateSession',
    'loadTaskState',
    'workspace',
  ])
})

test('preflight falls back to the prior checkpoint and rejects missing snapshots', async () => {
  const item = fixture(['refs/waku/session-task-turn-1'])
  expect((await inspectMessageRewind(item.client, item.target)).restoreRef).toBe(
    'refs/waku/session-task-turn-1',
  )
  await expect(inspectMessageRewind(fixture([]).client, item.target)).rejects.toThrow('checkpoint')
})

test('preflight rejects stale history, moved workspaces and follow-up messages', async () => {
  const item = fixture(['refs/waku/session-task-turn-start-2'])
  await expect(
    inspectMessageRewind(item.client, { ...item.target, historyGeneration: 2 }),
  ).rejects.toThrow('changed')
  await expect(
    inspectMessageRewind(item.client, { ...item.target, cwd: '/other' }),
  ).rejects.toThrow('changed')
  item.task.messages.unshift({ id: 'earlier', turn_id: 'turn', role: 'user', content: 'first' })
  await expect(inspectMessageRewind(item.client, item.target)).rejects.toThrow('boundary')
  expect(item.calls.some((call) => call.type === 'workspace')).toBe(false)
})

test('rewind controls include a turn-start snapshot even when the preceding checkpoint is absent', async () => {
  const calls: string[] = []
  const client = {
    request: async ({ operation }: { operation: { type: string; git_ref?: string } }) => {
      calls.push(operation.type)
      if (operation.type === 'sessionTurnRefs')
        return { type: 'workspace', result: { type: 'turnRefs', turn_counts: [0] } }
      return {
        type: 'workspace',
        result: {
          type: 'bool',
          value: operation.git_ref === 'refs/waku/session-task-turn-start-2',
        },
      }
    },
  } as unknown as WakuClient
  expect(await rewindableTurns(client, '/work', 'task', [1, 2, 3])).toEqual(new Set([1, 2]))
  expect(calls.filter((type) => type === 'hasRef')).toHaveLength(2)
})

test('rewind availability follows reconnects and ignores stale checkpoint responses', async () => {
  let listener = () => {}
  const replies: Array<(value: unknown) => void> = []
  const client = {
    connected: true,
    checkedRewindAvailable: true,
    subscribeConnectionState(callback: () => void) {
      listener = callback
      callback()
      return () => {
        listener = () => {}
      }
    },
    request: () => new Promise((resolve) => replies.push(resolve)),
  }
  const values: Array<ReadonlySet<number> | null> = []
  const stop = watchRewindableTurns(
    client as unknown as WakuClient,
    '/work',
    'task',
    [1],
    (value) => values.push(value),
  )
  client.connected = false
  listener()
  client.connected = true
  client.checkedRewindAvailable = false
  listener()
  replies[0]!({ type: 'workspace', result: { type: 'turnRefs', turn_counts: [0] } })
  await Bun.sleep(0)
  expect(values).toEqual([null, null, null])
  expect(replies).toHaveLength(1)

  client.checkedRewindAvailable = true
  listener()
  replies[1]!({ type: 'workspace', result: { type: 'turnRefs', turn_counts: [0] } })
  await Bun.sleep(0)
  expect(values.at(-1)).toEqual(new Set([1]))
  stop()
  client.connected = false
  listener()
  expect(values.at(-1)).toEqual(new Set([1]))
})
