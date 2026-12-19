import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { remoteComposerActions, remoteDraftStore } from './remote-composer'

const task = {
  id: 'same',
  project_id: 'project',
  provider: 'codex',
  runtime_mode: 'full-access',
  status: 'idle',
  turns: [],
  messages: [],
  workspace: { kind: 'worktree', path: '/remote' },
} as unknown as AgentSession

test('the original remote draft survives navigation without following a repointed host', async () => {
  const identity = {}
  const store = remoteDraftStore(identity)
  store.setClient({
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient)
  await store.load()
  store.edit(task, 'private')
  store.setClient(null)
  expect(remoteDraftStore(identity).drafts.same?.draft.text).toBe('private')
  expect(remoteDraftStore({}).drafts.same).toBeUndefined()
})

test('prompt and cancellation use the selected runtime and stop after a host switch', async () => {
  const calls: string[] = []
  let current = true
  let switchAt = ''
  const client = {
    connected: true,
    async request(command: { type: string }, sessionId?: string, runtimeId?: string) {
      calls.push(command.type)
      if (command.type === switchAt) current = false
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/remote' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'workspace') return { type: 'workspace', result: { type: 'ack' } }
      expect([sessionId, runtimeId]).toEqual(['same', 'runtime'])
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const actions = remoteComposerActions(
    client,
    () => current,
    async () => {
      calls.push('observe')
    },
    () => {},
    async () => [],
  )
  await actions.send(task, 'hello', [], false)
  expect(calls.slice(-2)).toEqual(['observe', 'promptWithConfiguration'])
  await actions.stop(task)
  expect(calls.at(-1)).toBe('cancel')
  calls.length = 0
  switchAt = 'attachSession'
  await expect(actions.stop(task)).rejects.toThrow('connection changed')
  expect(calls).not.toContain('cancel')
  current = true
  await expect(actions.send(task, 'hello', [], false)).rejects.toThrow('connection changed')
  expect(calls).not.toContain('promptWithConfiguration')
})
