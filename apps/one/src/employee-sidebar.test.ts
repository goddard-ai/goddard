import { expect, test } from 'bun:test'
import type { AgentSession, BossEmployee, BossPlan } from '@waku/client'
import { finishedGroups, rosterSections, sidebarRoster } from './employee-sidebar'

function employee(sessionId: string, createdAt: number, fields: Partial<BossEmployee> = {}) {
  return { sessionId, createdAt, expired: false, state: 'working', ...fields } as BossEmployee
}
function task(id: string, fields: Partial<AgentSession> = {}) {
  return { id, created_at: 10, turns: [], ...fields } as AgentSession
}
function plan(id: string, created_at: number, finalizedAt?: number) {
  return task(id, { created_at, planning: { idea: id, finalizedAt } as AgentSession['planning'] })
}

test('Planning follows daemon order, then local creation order and respects either finalization source', () => {
  const planning = [
    { sessionId: 'b' },
    { sessionId: 'a' },
    { sessionId: 'server', finalizedAt: 42 },
  ] as BossPlan[]
  const sessions = [
    plan('a', 1),
    plan('b', 3),
    plan('y', 4),
    plan('x', 2),
    plan('client', 7, 10),
    plan('server', 9),
    { ...plan('archived', 12), archived_at: 99 },
  ]
  const { rows, managed } = sidebarRoster({ planning, employees: [] }, sessions, new Set())
  expect(rows.map((row) => row.id)).toEqual(['b', 'a', 'x', 'y'])
  expect(managed.has('server')).toBe(true)
  expect(sidebarRoster(null, sessions, new Set()).managed.size).toBe(0)
})

test('Queue wins over purpose, live members survive dismissal, and flat lists ignore every fold', () => {
  const employees = [
    employee('old', 1, { expired: true }),
    employee('building', 2, { purpose: 'building' }),
    employee('helper', 3, { purpose: 'helping' }),
    employee('legacy', 4),
    employee('queued', 5, { state: 'queued', purpose: 'building' }),
    employee('dismissed', 6, { expired: true }),
    employee('archived', 7, { expired: true }),
  ]
  const { rows, managed } = sidebarRoster(
    { planning: [], employees },
    [plan('plan', 8), task('archived', { archived_at: 8 })],
    new Set(['helper', 'dismissed']),
  )
  expect(managed.has('archived')).toBe(true)
  const grouped = rosterSections(rows, true, new Set(['errands']), {})
  expect(grouped.map((section) => section.group)).toEqual([
    'planning',
    'outcomes',
    'errands',
    'waiting',
    'employees',
  ])
  expect(grouped.flatMap((section) => section.visible.map((row) => row.id))).toEqual([
    'plan',
    'building',
    'queued',
    'legacy',
  ])
  expect(grouped.flatMap((section) => section.hidden.map((row) => row.id))).toEqual([
    'helper',
    'old',
  ])
  const flat = rosterSections(rows, false, new Set(['planning', 'outcomes', 'errands']), {})
  expect(flat[0].visible.map((row) => row.id)).toEqual([
    'plan',
    'queued',
    'legacy',
    'helper',
    'building',
    'old',
  ])
})

test('Automatic folds span hosts, latest completed turns sort first and reveals are bounded', () => {
  const employees = Array.from({ length: 32 }, (_, i) =>
    employee(String(i), i, { expired: true, purpose: 'helping' }),
  )
  const sessions = [
    task('0', { turns: [{ completed_at: 60 }, { completed_at: 2 }] as AgentSession['turns'] }),
    task('1', { last_reply_at: 50 }),
  ]
  const { rows } = sidebarRoster({ employees, planning: [] }, sessions, new Set())
  const other = sidebarRoster(
    { employees: [employee('live', 33, { purpose: 'helping' })], planning: [] },
    [],
    new Set(),
  )
  expect(finishedGroups([rows])).toEqual(['errands'])
  expect(finishedGroups([rows, other.rows])).toEqual([])
  expect(rosterSections(rows, true, new Set(['errands']), {})[0].visible).toHaveLength(0)
  expect(rosterSections(rows, true, new Set(), {})[0].visible.map((row) => row.id)).toEqual(['0'])
  const section = rosterSections(rows, true, new Set(), { errands: 30 })[0]
  expect(section.visible.slice(0, 3).map((row) => row.id)).toEqual(['0', '1', '31'])
  expect(section.hidden).toHaveLength(2)
})

test('Former employees stay out of ordinary history groups only while Boss is enabled', () => {
  const sessions = [task('retired', { boss_managed: true }), task('ordinary')]
  expect([...sidebarRoster({ employees: [], planning: [] }, sessions, new Set()).managed]).toEqual([
    'retired',
  ])
  expect(sidebarRoster(null, sessions, new Set()).managed.size).toBe(0)
})
