import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import type { RemoteQueue } from './remote-follow-ups'
import { restoreRemoteRewindFences } from './remote-rewind-fence'
import { createRemoteRewind } from './remote-rewind'

test('remote rewind holds follow-ups through preflight and releases them after navigation', async () => {
  let current = true
  const calls: string[] = []
  const storage = {
    getItem: () => null,
    setItem: () => {},
    removeItem: () => {},
  } as unknown as Storage
  const task = {
    id: 'task',
    project_id: 'project',
    status: 'idle',
    provider: 'codex',
    workspace: { kind: 'worktree', path: '/repo' },
    history_generation: 0,
    turns: [{ id: 'turn', turn_count: 1, status: 'completed' }],
    messages: [{ id: 'message', turn_id: 'turn', role: 'user', content: 'old' }],
  }
  const client = {
    connected: true,
    checkedRewindAvailable: true,
    subscribeConnectionState: () => () => {},
    async request(command: { type: string }) {
      calls.push(command.type)
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }], sessions: [task] }
      if (command.type === 'workspace') {
        current = false
        return { type: 'workspace', result: { type: 'bool', value: true } }
      }
      throw new Error('unexpected request')
    },
  } as unknown as WakuClient
  const drafts = {
    beginSend: (id: string, kind: string) => {
      expect([id, kind]).toEqual(['task', 'rewind'])
      calls.push('beginSend')
      return true
    },
    endSend: () => calls.push('endSend'),
  } as unknown as ReturnType<typeof createComposerDraftStore>
  const queue = {
    beginExclusive: () => {
      calls.push('beginExclusive')
      return true
    },
    endExclusive: () => calls.push('endExclusive'),
  } as unknown as RemoteQueue
  const rewind = createRemoteRewind(
    storage,
    'host',
    client,
    () => current,
    drafts,
    queue,
    async () => {},
    'remote-project',
  )
  await expect(
    rewind.execute({
      target: {
        taskId: 'task',
        messageId: 'message',
        turnId: 'turn',
        turnCount: 1,
        historyGeneration: 0,
        cwd: '/repo',
      },
      originalMessageVersion: 'version',
      text: 'edited',
    }),
  ).rejects.toThrow('selected task changed')
  expect(calls).toContain('beginExclusive')
  expect(calls).toContain('endExclusive')
  expect(calls).toContain('endSend')
  expect(calls).not.toContain('rewindSessionToMessageChecked')
})

test('rewind recovery keeps one queue fence across transcript remounts', () => {
  const calls: string[] = []
  const storage = {
    getItem: () => null,
    setItem: () => {},
    removeItem: () => {},
  } as unknown as Storage
  const client = { connected: true } as WakuClient
  const drafts = {} as ReturnType<typeof createComposerDraftStore>
  const queue = {
    beginExclusive: () => {
      calls.push('begin')
      return true
    },
    endExclusive: () => calls.push('end'),
  } as unknown as RemoteQueue
  const first = createRemoteRewind(
    storage,
    'host',
    client,
    () => true,
    drafts,
    queue,
    async () => {},
    'remote-project',
  )
  const second = createRemoteRewind(
    storage,
    'host',
    client,
    () => true,
    drafts,
    queue,
    async () => {},
    'remote-project',
  )
  expect(first.fence('task')).toBe(true)
  expect(second.fence('task')).toBe(true)
  expect(calls).toEqual(['begin'])
  second.unfence('task')
  expect(calls).toEqual(['begin', 'end'])
})

test('durable remote recovery holds background follow-ups before they are scanned', () => {
  const rows = new Map<string, string>()
  const storage = {
    getItem: (key: string) => rows.get(key) ?? null,
    setItem: (key: string, value: string) => rows.set(key, value),
    removeItem: (key: string) => rows.delete(key),
  } as unknown as Storage
  const scope = 'host'
  const key = 'goddard.one.rewind.v1:' + encodeURIComponent(scope) + ':task'
  rows.set(
    key,
    JSON.stringify({
      version: 1,
      target: {
        taskId: 'task',
        messageId: 'm',
        turnId: 't',
        turnCount: 1,
        historyGeneration: 0,
        cwd: '/repo',
      },
      prompt: 'edit',
      attachments: [],
      phase: 'rewound',
    }),
  )
  const calls: string[] = []
  const queue = {
    beginExclusive: (id: string) => {
      calls.push(id)
      return true
    },
    endExclusive: () => {},
  } as unknown as RemoteQueue
  restoreRemoteRewindFences(storage, scope, ['other', 'task'], queue)
  restoreRemoteRewindFences(storage, scope, ['task'], queue)
  expect(calls).toEqual(['task'])
})
