import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { continuePrompt } from './continue-turn'
import { newTask } from './new-task'
import { stopTaskRecovery } from './recovery-stop'
import { resumeRush } from './rush-resume'

function setup() {
  const task = {
    ...newTask('project'),
    status: 'working',
    service_tier: 'fast',
    history_generation: 5,
    metadata_revision: 3,
    turns: [{ id: 'original', status: 'running', provider_turn_started: true }],
  } as AgentSession
  const calls: unknown[] = []
  const sent: string[] = []
  let disconnect = () => {}
  const state = {
    latest: structuredClone(task),
    enabled: true,
    current: true,
    afterCancel: () => {},
    beforePrompt: () => {},
    afterRead: () => {},
  }
  const client = {
    connected: true,
    subscribeConnectionState(handler: (s: string) => void) {
      disconnect = () => handler('disconnected')
      return () => {
        disconnect = () => {}
      }
    },
    async request(req: any, id?: string, runtimeId?: string) {
      if (req.type === 'hydrateSession') {
        state.afterRead()
        return { type: 'session', session: structuredClone(state.latest) }
      }
      calls.push([req, id, runtimeId])
      if (req.type !== 'cancelRecoveryTurn') throw new Error(req.type)
      state.latest.status = 'idle'
      Object.assign(state.latest.turns[0], { status: 'interrupted', interruption: 'you' })
      state.afterCancel()
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const run = () =>
    resumeRush(
      client,
      task,
      {
        runtimeId: 'runtime',
        turnId: 'original',
        current: () => state.current,
        async resume(session, check) {
          state.beforePrompt()
          check()
          sent.push(session.id)
        },
      },
      () => state.enabled,
    )
  return { task, calls, sent, state, client, run, disconnect: () => disconnect() }
}

test('Rush interrupts the confirmed runtime and resumes once even after leaving the task', async () => {
  const { task, calls, sent, state, run } = setup()
  state.latest.metadata_revision = 7
  state.afterCancel = () => {
    state.current = false
    state.enabled = false
  }
  await run()
  expect(calls).toEqual([
    [
      { type: 'cancelRecoveryTurn', turnId: 'original', historyGeneration: 5, metadataRevision: 7 },
      task.id,
      'runtime',
    ],
  ])
  expect(sent).toEqual([task.id])
})

test('a changed runtime, unconfirmed provider or replacement turn cannot be interrupted', async () => {
  for (const change of ['runtime', 'provider', 'turn', 'tier', 'history', 'disabled']) {
    const { calls, state, run } = setup()
    state.afterRead = () => {
      if (change === 'runtime') state.current = false
      if (change === 'provider') state.latest.turns[0].provider_turn_started = false
      if (change === 'turn') state.latest.turns[0].id = 'other'
      if (change === 'tier') state.latest.service_tier = 'default'
      if (change === 'history') state.latest.history_generation = 6
      if (change === 'disabled') state.enabled = false
    }
    await run()
    expect(calls).toEqual([])
  }
})

test('manual Stop and disconnect invalidate Rush through final prompt dispatch', async () => {
  for (const stage of ['afterRead', 'afterCancel', 'beforePrompt'] as const) {
    for (const action of ['stop', 'disconnect']) {
      const { task, state, client, sent, run, disconnect } = setup()
      state[stage] = () => {
        if (action === 'stop') stopTaskRecovery(client, task.id)
        else disconnect()
      }
      await run()
      expect(sent).toEqual([])
    }
  }
})

test('Rush leaves a queued Continue alone and ignores new turns or another interruption cause', async () => {
  for (const change of ['queue', 'new', 'daemon', 'finished']) {
    const { state, sent, run } = setup()
    state.afterCancel = () => {
      if (change === 'queue')
        state.latest.queued_messages = [
          { id: 'queued', hidden: true, content: continuePrompt } as any,
        ]
      if (change === 'new') state.latest.turns[0].id = 'replacement'
      if (change === 'daemon') state.latest.turns[0].interruption = 'daemon'
      if (change === 'finished') state.latest.turns[0].status = 'completed'
    }
    await run()
    expect(sent).toEqual([])
  }
})

test('Rush leaves an existing queued Continue running and never resumes in another checkout', async () => {
  const queued = setup()
  queued.state.latest.queued_messages = [
    { id: 'queued', hidden: true, content: continuePrompt } as any,
  ]
  await queued.run()
  expect(queued.calls).toEqual([])
  expect(queued.sent).toEqual([])

  const moved = setup()
  moved.state.afterCancel = () => {
    moved.state.latest.workspace = { kind: 'worktree', path: '/other', name: 'other', branch: 'other' }
  }
  await moved.run()
  expect(moved.calls).toHaveLength(1)
  expect(moved.sent).toEqual([])
})
