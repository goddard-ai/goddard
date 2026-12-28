import { expect, test } from 'bun:test'
import type { BossState, Command, WakuClient } from '@waku/client'
import { changeManagedIdentity, managedMembers } from './managed-identity'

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
