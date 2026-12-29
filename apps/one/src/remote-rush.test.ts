import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { remoteDateGroups } from './remote-date-groups'
import { remoteRushIds, remoteRushKey, promoteRemoteRush } from './remote-rush'
import { stopTaskRecovery } from './recovery-stop'
import type { RemoteWorkspace } from './remote-workspace-mount'

function row(hostId: string) {
  const task = { ...newTask('project'), id: 'same', pinned_at: 4, dormant_at: 5 }
  return {
    task,
    status: null,
    hostName: hostId,
    target: { hostId, identity: {}, projectId: 'project', sessionId: task.id },
  }
}

test('Rush distinguishes identical local, remote and replaced host tasks before pin and dormancy grouping', () => {
  const east = row('east'),
    west = row('west')
  const key = remoteRushKey(east.target)
  const owners = new Map([[key, east.target.identity]])
  const rows = [east, west]
  const rushed = remoteRushIds(rows, owners)
  const groups = remoteDateGroups(rows, Date.now(), 4, 1, true, undefined, rushed)
  expect(groups.merge('rushed', [newTask('local')], 'last_updated')).toHaveLength(2)
  expect(groups.merge('rushed', [], 'last_created').map((t) => t.id)).toEqual([key])
  expect(groups.merge('pinned', [], 'last_created').map((t) => t.id)).toEqual([
    remoteRushKey(west.target),
  ])
  expect(groups.merge('dormant', [], 'last_updated')).toEqual([])
  expect(groups.targets.get(key)).toBe(east)
  expect(remoteRushIds([row('east'), west], owners).size).toBe(0)
})

function fixture() {
  const { task, target } = row('east')
  const latest = {
    ...task,
    status: 'working',
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as AgentSession
  const state = {
    identity: target.identity,
    visiting: true,
    allowed: true,
    changedAt: '',
    stoppedAt: '',
  }
  const calls: { type: string; id?: string; runtime?: string; request: any }[] = []
  const client = {
    connected: true,
    subscribeConnectionState: () => () => {},
    async request(request: any, id?: string, runtime?: string) {
      const type = request.type
      calls.push({ type, id, runtime, request })
      if (state.changedAt === type) state.identity = {}
      if (state.stoppedAt === type) stopTaskRecovery(client, task.id)
      switch (type) {
        case 'getSettings':
          return { type: 'settings', settings: {} }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: { models: [{ id: 'm', is_default: true, service_tiers: [{ id: 'fast' }] }] },
          }
        case 'hydrateSession':
          return { type: 'session', session: structuredClone(latest) }
        case 'updateTaskMetadata':
          latest.service_tier = request.updates[0].edit.configuration.options.serviceTier
          return { type: 'taskStateSaved', sessions: [latest] }
        case 'cancelRecoveryTurn':
          latest.status = 'idle'
          Object.assign(latest.turns[0], { status: 'interrupted', interruption: 'you' })
          return { type: 'ack' }
        case 'loadTaskState':
          return { type: 'taskState', projects: [{ id: 'project', path: '/remote' }] }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'east-runtime' }
        case 'workspace':
        case 'promptWithConfiguration':
          return { type: 'ack' }
        default:
          throw Error(type)
      }
    },
  } as unknown as WakuClient
  const workspace = {
    catalogs: {
      clientFor: () => client,
      identityFor: () => state.identity,
      selection: {
        captureVisit: () => () => state.visiting,
        live: {
          taskId: task.id,
          runtimeId: 'east-runtime',
          live: { session: latest },
          open: async () => {},
        },
        transcript: { retry: async () => {} },
      },
      followUps: { watchReady: async () => ({ allowsComposerSend: () => state.allowed }) },
    },
    remotes: { connect: async () => {} },
  } as unknown as RemoteWorkspace
  return {
    state,
    calls,
    run: () =>
      promoteRemoteRush(
        workspace,
        target,
        task,
        () => true,
        () => true,
      ),
  }
}

test('remote Rush sends one hidden fast continuation on the original host runtime', async () => {
  const { calls, run } = fixture()
  await run()
  expect(
    calls.filter((c) => c.type === 'cancelRecoveryTurn').map((c) => [c.id, c.runtime]),
  ).toEqual([['same', 'east-runtime']])
  const prompts = calls.filter((c) => c.type === 'promptWithConfiguration')
  expect(prompts).toHaveLength(1)
  expect(prompts[0]).toMatchObject({
    id: 'same',
    runtime: 'east-runtime',
    request: { hidden: true, configuration: { options: { serviceTier: 'fast' } } },
  })
})

test('remote Rush checks ownership before writing and again before resuming', async () => {
  for (const changedAt of ['probeProvider', 'updateTaskMetadata', 'cancelRecoveryTurn']) {
    const { state, calls, run } = fixture()
    state.changedAt = changedAt
    await run()
    if (changedAt === 'cancelRecoveryTurn') expect(calls.at(-1)?.type).toBe(changedAt)
    if (changedAt === 'probeProvider')
      expect(calls.some((c) => c.type === 'updateTaskMetadata')).toBe(false)
    if (changedAt !== 'cancelRecoveryTurn')
      expect(calls.some((c) => c.type === 'cancelRecoveryTurn')).toBe(false)
    expect(calls.some((c) => c.type === 'promptWithConfiguration')).toBe(false)
  }
})

test('background rows, exclusive queue work and Stop prevent remote interruptions', async () => {
  for (const patch of [{ visiting: false }, { allowed: false }, { stoppedAt: 'probeProvider' }]) {
    const { state, calls, run } = fixture()
    Object.assign(state, patch)
    await run()
    expect(calls.some((c) => c.type === 'cancelRecoveryTurn')).toBe(false)
  }
})
