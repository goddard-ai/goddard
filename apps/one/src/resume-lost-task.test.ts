import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { resumeLostTask } from './resume-lost-task'

function setup() {
  const settled = {
    ...newTask('project'),
    id: 'task',
    incognito: true,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [
      {
        id: 'old-turn',
        status: 'interrupted',
        interruption: 'daemon',
        provider_turn_started: true,
      },
    ],
  } as unknown as AgentSession
  const state = {
    session: settled,
    connected: true,
    changeAfterStart: false,
    losePrompt: false,
  }
  const calls: any[] = []
  const client = {
    async request(command: any, sessionId?: string, runtimeId?: string) {
      calls.push({ command, sessionId, runtimeId })
      switch (command.type) {
        case 'hydrateSession':
          return { type: 'session', session: state.session }
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [{ id: 'project', path: '/repo' }],
            sessions: [state.session],
          }
        case 'getSettings':
          return {
            type: 'settings',
            settings: { provider_binary_overrides: {} },
          }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: { installed: true, path: '/provider' },
          }
        case 'startIfAbsent':
          if (state.changeAfterStart)
            state.session = { ...settled, metadata_revision: 1 }
          return { type: 'started' }
        case 'resumeLostTurnPrompt':
          if (state.losePrompt) throw new Error('acknowledgement lost')
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  return { settled, state, calls, client }
}

test('resumes a confirmed interrupted task with guarded startup and checked hidden delivery', async () => {
  const f = setup()
  await resumeLostTask(f.client, f.settled, () => f.state.connected)
  expect(f.calls.map((call) => call.command.type)).toEqual([
    'hydrateSession',
    'loadTaskState',
    'getSettings',
    'probeProvider',
    'startIfAbsent',
    'hydrateSession',
    'resumeLostTurnPrompt',
  ])
  const start = f.calls.find((call) => call.command.type === 'startIfAbsent')!
  const prompt = f.calls.at(-1)!
  expect(prompt.runtimeId).toBe(start.runtimeId)
  expect(prompt.command).toMatchObject({
    expectedTurns: ['old-turn'],
    projectId: 'project',
    cwd: '/repo',
    providerCursor: f.settled.provider_cursor,
  })
  expect(prompt.command.turnId).not.toBe(prompt.command.messageId)
})

test('changed task or connection never receives a continuation prompt', async () => {
  for (const kind of ['before', 'after', 'disconnect']) {
    const f = setup()
    if (kind === 'before')
      f.state.session = { ...f.settled, history_generation: 1 }
    if (kind === 'after') f.state.changeAfterStart = true
    if (kind === 'disconnect') f.state.connected = false
    await expect(
      resumeLostTask(f.client, f.settled, () => f.state.connected),
    ).rejects.toThrow()
    expect(
      f.calls.some((call) => call.command.type === 'resumeLostTurnPrompt'),
    ).toBe(false)
    if (kind !== 'after')
      expect(
        f.calls.some((call) => call.command.type === 'startIfAbsent'),
      ).toBe(false)
  }
})

test('an uncertain continuation acknowledgement is never replayed by the helper', async () => {
  const f = setup()
  f.state.losePrompt = true
  await expect(
    resumeLostTask(f.client, f.settled, () => f.state.connected),
  ).rejects.toThrow('acknowledgement lost')
  expect(
    f.calls.filter((call) => call.command.type === 'resumeLostTurnPrompt'),
  ).toHaveLength(1)
  expect(
    f.calls.some((call) => call.command.type === 'promptWithConfiguration'),
  ).toBe(false)
})
