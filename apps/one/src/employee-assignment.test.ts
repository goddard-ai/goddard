import { expect, test } from 'bun:test'
import type { BossState, Command, WakuClient } from '@waku/client'
import { managedMembers, retryPlanDelivery } from './managed-identity'
import { accessSummary } from './employee-assignment'

function fixture() {
  const binding = {
    ownerId: 'owner',
    planId: 'current',
    revisionId: 'approved',
    contentDigest: 'digest',
  }
  const employee = {
    identity: { id: 'member' },
    sessionId: 'employee',
    jobTitle: 'Build',
    personaId: 'specialist',
    permissions: {
      bucketIds: ['one', 'two'],
      integrationIds: ['repo'],
      summonEmployees: true,
      computerUse: true,
    },
    bossAuthority: true,
    planId: 'older',
    planBinding: binding,
    planReadiness: { binding, attempt: 'original', runtimeGeneration: 'runtime', phase: 'blocked' },
  }
  const state = {
    personaId: 'boss',
    employeePersonaId: 'base',
    personas: [
      { id: 'specialist', name: 'Designer', markdown: 'private' },
      { id: 'base', name: 'Employee' },
      { id: 'boss', name: 'Boss' },
    ],
    employees: [employee],
    planning: [
      { id: 'current', idea: 'New plan', sessionId: 'new', planFile: 'private' },
      { id: 'older', idea: 'Old plan', sessionId: 'old' },
    ],
  } as unknown as BossState
  const calls: Command[] = []
  const client = {
    connected: true,
    async request(command: Command) {
      calls.push(command)
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { boss_experiment_enabled: true } }
      if (command.type === 'boss' && command.operation.type === 'view')
        return { type: 'boss', result: { type: 'state', state } }
      return { type: 'boss', result: { type: 'saved' } }
    },
  } as unknown as WakuClient
  return {
    state,
    employee: state.employees[0]!,
    member: () => managedMembers(state, true).employee!,
    client,
    calls,
  }
}

test('assignment uses the bound plan, custom persona and ordered access grants', () => {
  const { member, employee } = fixture()
  const assignment = member().assignment!
  expect(assignment.plan).toEqual({ sessionId: 'new', title: 'New plan' })
  expect(assignment.persona).toBe('Designer')
  expect(JSON.stringify(assignment)).not.toContain('private')
  expect(accessSummary('en', assignment)).toBe(
    'Memory buckets: one, two\nIntegrations: repo\nMay summon employees\nComputer use\nBoss authority',
  )
  expect(accessSummary('ja', assignment)).toContain('メモリバケット: one, two')
  employee.planBinding = undefined
  expect(member().assignment?.plan?.sessionId).toBe('old')
  expect(member().blockedAttempt).toBeUndefined()
})

test('a missing bound plan never falls back to an unrelated older plan or shows default personas', () => {
  const { employee, state, member } = fixture()
  state.planning = state.planning.filter((p) => p.id !== 'current')
  employee.permissions = {
    bucketIds: [],
    integrationIds: [],
    computerUse: false,
    summonEmployees: false,
  }
  employee.bossAuthority = false
  for (const id of ['base', 'boss', 'missing']) {
    employee.personaId = id
    expect(member().assignment).toBeUndefined()
    expect(member().blockedAttempt).toBeDefined()
  }
})

test('only blocked plan deliveries submit one retry for the employee', async () => {
  const { employee, member, client, calls } = fixture()
  for (const phase of ['ready', 'preparing', 'reviewing', 'delivered'] as const) {
    employee.planReadiness!.phase = phase
    await retryPlanDelivery(client, member(), () => true)
  }
  expect(calls).toEqual([])
  employee.planReadiness!.phase = 'blocked'
  expect(await retryPlanDelivery(client, member(), () => true)).toBe(true)
  expect(calls).toEqual([
    { type: 'getSettings' },
    { type: 'boss', operation: { type: 'view' } },
    { type: 'boss', operation: { type: 'retryPlanReview', sessionId: 'employee' } },
  ])
})

test('a changed attempt, revision, active phase or host cancels stale retry', async () => {
  const { member, employee, client, calls } = fixture()
  const original = member()
  await retryPlanDelivery(client, original, () => calls.length < 2)
  for (const change of [
    () => {
      employee.planReadiness!.attempt = 'new'
    },
    () => {
      employee.planBinding!.revisionId = 'different'
    },
    () => {
      employee.planReadiness!.phase = 'delivered'
    },
  ]) {
    const previous = member()
    change()
    await expect(retryPlanDelivery(client, previous, () => true)).rejects.toThrow('changed')
  }
  expect(
    calls.every(
      (c) => c.type === 'getSettings' || (c.type === 'boss' && c.operation.type === 'view'),
    ),
  ).toBe(true)
})
