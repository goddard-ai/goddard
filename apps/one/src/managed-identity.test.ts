import { expect, test } from 'bun:test'
import type { BossState, Command, WakuClient } from '@waku/client'
import {
  changeManagedIdentity,
  employeeRecipients,
  managedMembers,
  retryBossRotation,
} from './managed-identity'

function fixture() {
  const identity = (name: string) => ({
    id: 'id-' + name,
    name,
    avatarSeed: 'seed-' + name,
    avatarStyle: 'lineFace',
  })
  const state = {
    sessionId: 'boss',
    identity: identity('Boss'),
    counsel: { sessionId: 'counsel', identity: identity('Counsel') },
    employees: [{ sessionId: 'active', identity: identity('Alex'), jobTitle: 'Fix packaging' }],
    retiredEmployees: [{ sessionId: 'retired', identity: identity('Sam') }],
    planning: [{ sessionId: 'plan' }],
  } as unknown as BossState
  const members = managedMembers(state, true)
  const calls: Command[] = []
  const settings = { boss_experiment_enabled: true, counsel_experiment_enabled: true }
  const client = {
    connected: true,
    async request(command: Command) {
      calls.push(command)
      if (command.type === 'getSettings') return { type: 'settings', settings }
      if (command.type !== 'boss') throw Error(command.type)
      if (command.operation.type === 'counsel')
        return { type: 'boss', result: { type: 'counsel', state: state.counsel } }
      return { type: 'boss', result: { type: 'state', state } }
    },
  } as unknown as WakuClient
  return { state, members, client, calls, settings }
}

test('the header uses the active managed identity and omits retired, planning and disabled sessions', () => {
  const { members, state } = fixture()
  expect(Object.keys(members).sort()).toEqual(['active', 'boss', 'counsel'])
  expect(members.active?.jobTitle).toBe('Fix packaging')
  expect(managedMembers(state, false).counsel).toBeUndefined()
  state.counsel.identity = null
  expect(managedMembers(state, true).counsel).toBeUndefined()
})

test('rename and new face target each role using its daemon operation', async () => {
  const { members, client, calls } = fixture()
  for (const id of ['boss', 'counsel', 'active']) {
    await changeManagedIdentity(
      client,
      members[id]!,
      { type: 'rename', name: '  Sam  ' },
      () => true,
    )
    await changeManagedIdentity(client, members[id]!, { type: 'regenerateAvatar' }, () => true)
  }
  expect(
    calls.flatMap((c) => (c.type === 'boss' && c.operation.type !== 'view' ? [c.operation] : [])),
  ).toEqual([
    { type: 'rename', name: 'Sam' },
    { type: 'regenerateAvatar', sessionId: null },
    { type: 'counsel', action: { type: 'rename', name: 'Sam' } },
    { type: 'counsel', action: { type: 'regenerateAvatar' } },
    { type: 'renameEmployee', sessionId: 'active', name: 'Sam' },
    { type: 'regenerateAvatar', sessionId: 'active' },
  ])
})

test('ignore empty and unchanged names and stop after opt-out or host replacement', async () => {
  const { members, client, calls, settings } = fixture()
  for (const name of [' ', ' Boss '])
    await changeManagedIdentity(client, members.boss!, { type: 'rename', name }, () => true)
  expect(calls).toEqual([])
  settings.counsel_experiment_enabled = false
  await changeManagedIdentity(client, members.counsel!, { type: 'regenerateAvatar' }, () => true)
  settings.boss_experiment_enabled = false
  await changeManagedIdentity(client, members.active!, { type: 'rename', name: 'Lee' }, () => true)
  expect(calls.every((c) => c.type === 'getSettings')).toBe(true)
  settings.boss_experiment_enabled = true
  await changeManagedIdentity(
    client,
    members.boss!,
    { type: 'regenerateAvatar' },
    () => !calls.some((c) => c.type === 'boss'),
  )
  expect(calls.at(-1)).toEqual({ type: 'boss', operation: { type: 'view' } })
})
test('rotation, reassignment and concurrent edits invalidate stale actions', async () => {
  const { client, calls, state, members } = fixture()
  state.sessionId = 'replacement'
  state.counsel.identity = { ...state.counsel.identity!, name: 'Other' }
  state.employees[0]!.identity = { ...state.employees[0]!.identity, id: 'reassigned' }
  for (const id of ['boss', 'counsel', 'active']) {
    await expect(
      changeManagedIdentity(client, members[id]!, { type: 'rename', name: 'Lee' }, () => true),
    ).rejects.toThrow('changed')
  }
  expect(
    calls.every(
      (c) => c.type === 'getSettings' || (c.type === 'boss' && c.operation.type === 'view'),
    ),
  ).toBe(true)
})

const paused = {
  phase: 'paused',
  since: 42,
  rotationId: 'handoff',
  generation: 2,
  cause: 'Unavailable',
} as const

test('only delayed and paused rotations surface in the active Boss transcript', async () => {
  const { state, client, calls } = fixture()
  for (const phase of ['refreshing', 'compactionIncident', 'delayed', 'paused'] as const) {
    state.rotation = { ...paused, phase }
    const members = managedMembers(state, true)
    expect(members.boss!.rotation?.phase).toBe(
      phase === 'paused' || phase === 'delayed' ? phase : undefined,
    )
    expect(members.counsel!.rotation).toBeUndefined()
    expect(members.active!.rotation).toBeUndefined()
    if (phase !== 'paused') await retryBossRotation(client, members.boss!, () => true)
  }
  expect(calls).toEqual([])
  state.rotation = null
  expect(managedMembers(state, true).boss!.rotation).toBeUndefined()
})

test('retry requests one reconciliation for the displayed paused handoff', async () => {
  const { state, client, calls } = fixture()
  state.rotation = paused
  const boss = managedMembers(state, true).boss!
  expect(await retryBossRotation(client, boss, () => true)).toBe('refreshed')
  expect(calls).toEqual([
    { type: 'getSettings' },
    { type: 'boss', operation: { type: 'view' } },
    { type: 'boss', operation: { type: 'retryRotation' } },
  ])
})

test('do not retry after automatic recovery, handoff replacement, opt-out or host changes', async () => {
  const { state, client, calls, settings } = fixture()
  state.rotation = paused
  const boss = managedMembers(state, true).boss!
  await retryBossRotation(client, boss, () => calls.length < 2)
  settings.boss_experiment_enabled = false
  await retryBossRotation(client, boss, () => true)
  settings.boss_experiment_enabled = true
  for (const rotation of [
    null,
    { ...paused, phase: 'delayed' as const },
    { ...paused, generation: 3 },
    { ...paused, since: 99 },
    { ...paused, rotationId: 'different' },
  ]) {
    state.rotation = rotation
    await retryBossRotation(client, boss, () => true)
  }
  state.rotation = paused
  state.sessionId = 'successor'
  await expect(retryBossRotation(client, boss, () => true)).rejects.toThrow('changed')
  expect(
    calls.every(
      (c) => c.type === 'getSettings' || (c.type === 'boss' && c.operation.type === 'view'),
    ),
  ).toBe(true)
})

test('retired recipients retain prompt restrictions without replacing an active identity', () => {
  const { state } = fixture()
  state.retiredEmployees.push({ ...state.retiredEmployees[0]!, sessionId: 'active' })
  state.employeePromptControls = {
    retired: { reason: 'Reassigned', successorId: 'active', resumes: false },
  }
  const recipients = employeeRecipients(state)
  expect(recipients.retired).toMatchObject({
    retired: true,
    reason: 'Reassigned',
    successorId: 'active',
  })
  expect(recipients.active).toMatchObject({ retired: false, identity: { name: 'Alex' } })
  expect(managedMembers(state, true).retired).toBeUndefined()
})
