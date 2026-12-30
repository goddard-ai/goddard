import { expect, test } from 'bun:test'
import type {
  BossOutcome,
  BossEmployee,
  EmployeeChain,
  OutcomeAssignment,
  BossTaskHandoff,
} from '@waku/client'
import {
  employeeJobIcon,
  goalRows,
  goalAssignments,
  taskHandoffs,
  type GoalSession,
  type GoalRoster,
} from './boss-goals'
import { ensureBossTabs, closePanelTab } from './panel-tabs'

const now = 200000
function outcome(overrides: Partial<BossOutcome> = {}): BossOutcome {
  return {
    id: 'goal',
    outcome: 'Repair checkout',
    state: 'open',
    successCriteria: 'Done',
    createdAt: 10,
    lastActivityAt: now,
    ...overrides,
  }
}
function employee(overrides: Partial<BossEmployee> = {}): BossEmployee {
  return {
    sessionId: 'task',
    assignment: { outcomeId: 'goal' },
    identity: { name: 'Alex' },
    jobTitle: 'Developer',
    state: 'working',
    ...overrides,
  } as BossEmployee
}
const task: GoalSession = {
  id: 'task',
  project_id: 'p',
  created_at: 9,
  updated_at: now,
  status: 'working',
}
const projects = [{ id: 'p', name: 'project', label: 'Project One', path: '/project' }]
function roster(overrides: Partial<GoalRoster> = {}): GoalRoster {
  return { sessionId: 'boss', employees: [], retiredEmployees: [], outcomes: [outcome()], ...overrides }
}
const failed: OutcomeAssignment = {
  session: 'task',
  generation: 1,
  settled: { verdict: 'failed', at: 20, blocked: false },
}
const waiting = { type: 'dependency', note: 'waiting for review', recordedAt: 20 } as const
const handoff = { id: 'h', attempt: 1, assignment: 'task', intent: 'follow up', createdAt: 12 }
function first(state: GoalRoster, tasks: GoalSession[] = [task]) {
  return goalRows(state, tasks, projects, now, '')[0]?.rows[0]
}

test('Tasks only lists durable outcomes and the live assignee overrides retired blockers until settled', () => {
  expect(first(roster({ outcomes: [], employees: [employee()] }))).toBeUndefined()
  const active = roster({
    employees: [employee()],
    retiredEmployees: [employee({ state: 'expired', blocker: 'old', sessionId: 'old' })],
  })
  expect(first(active)).toMatchObject({ section: 'running', status: 'working', project: 'Project One' })
  for (const [goal, status, section] of [
    ['complete', 'finishing', 'running'],
    ['usageLimited', 'usage_limited', 'blocked'],
    ['budgetLimited', 'budget_limited', 'blocked'],
    ['paused', 'paused', 'blocked'],
  ] as const) {
    expect(first(active, [{ ...task, thread_goal: { status: goal } } as GoalSession])).toMatchObject({
      section,
      status,
    })
  }
  expect(first(active, [{ ...task, status: 'waiting' }])?.status).toBe('needs_input')
  expect(first({ ...active, outcomes: [outcome({ state: 'completed' })] })).toMatchObject({
    section: 'finished',
    status: 'complete',
  })
  expect(first({ ...active, outcomes: [outcome({ state: 'cancelled' })] })?.status).toBe('cancelled')
})

test('recorded waits cover prior failures but neither newer chain exceptions nor pending decisions', () => {
  const status = (fields: Partial<BossOutcome>, chains: EmployeeChain[] = []) =>
    first(roster({ outcomes: [outcome({ assignments: [failed], ...fields })], chains }))?.status
  expect(status({})).toBe('blocked')
  expect(status({ snoozedUntil: now + 1 })).toBe('blocked')
  expect(status({ waiting })).toBe('waiting')
  expect(status({ waiting: { ...waiting, recordedAt: 19 } })).toBe('blocked')
  expect(status({ waiting: { type: 'until', at: now, recordedAt: 21 } })).toBe('blocked')
  expect(status({ waiting, handoffs: [handoff] })).toBe('follow_up')
  const chain = {
    status: 'paused',
    request: { outcomeId: 'goal' },
    attention: { raisedAt: 21, handledAt: null },
  } as EmployeeChain
  expect(status({ waiting }, [chain])).toBe('blocked')
  expect(status({ waiting }, [{ ...chain, attention: { ...chain.attention!, handledAt: 22 } }])).toBe(
    'waiting',
  )
  expect(status({ assignments: [failed, { session: 'task', generation: 2 }] })).toBe('open')
})

test('queued admissions honor forced starts and project matches before a session exists', () => {
  const queue = (name: string, forceStart: boolean, priority: number, sequence: number) =>
    employee({
      state: 'queued',
      sessionId: name,
      ticket: { project: name, forceStart, priority, sequence } as BossEmployee['ticket'],
    })
  const state = roster({
    employees: [queue('project', false, 100, 1), queue('later', true, 2, 4), queue('first', true, 2, 3)],
  })
  expect(goalRows(state, [], projects, now, ' REPAIR ', 'p')[0]?.rows[0]).toMatchObject({
    project: 'first',
    status: 'queued',
    queuedExtra: 2,
  })
  expect(goalRows(state, [], projects, now, 'Developer')).toEqual([])
  expect(goalRows(state, [], [{ ...projects[0]!, name: 'different' }], now, '', 'p')).toEqual([])
})

test('archive filtering follows the speaker only for pending and blocked rows', () => {
  const archived = [{ ...task, archived_at: now }]
  const state = roster({ outcomes: [outcome({ assignments: [failed] })] })
  expect(first(state, archived)).toBeUndefined()
  expect(first({ ...state, employees: [employee()] }, archived)?.status).toBe('working')
  expect(
    first({ ...state, outcomes: [outcome({ state: 'completed', assignments: [failed] })] }, archived)
      ?.section,
  ).toBe('finished')
  expect(goalRows(state, [task], projects, now, '', 'p')).toHaveLength(1)
})

test('section history keeps one old row, includes the 24 hour boundary and caps Finished at five', () => {
  const state = roster({
    outcomes: [
      outcome({ id: 'older', lastActivityAt: 1, createdAt: 2 }),
      outcome({ id: 'old', lastActivityAt: 2, createdAt: 1 }),
      ...Array.from({ length: 7 }, (_, i) =>
        outcome({ id: String(i), state: 'completed', lastActivityAt: now - i }),
      ),
    ],
  })
  const groups = goalRows(state, [], [], now, '')
  expect(groups.map((g) => g.section)).toEqual(['pending', 'finished'])
  expect(groups[0]?.recent.map((row) => row.outcome.id)).toEqual(['old'])
  expect(groups[1]?.recent.map((row) => row.outcome.id)).toEqual(['0', '1', '2', '3', '4'])
  state.outcomes[0]!.lastActivityAt = now - 86400
  expect(goalRows(state, [], [], now, '')[0]?.recent.map((row) => row.outcome.id)).toEqual(['older'])
})

test('expanded tasks keep current attempts, outstanding follow-ups and unavailable history', () => {
  const current = { session: 'task', generation: 2, assignedAt: 30 }
  const fields = { assignments: [failed, current, { session: 'missing', generation: 1 }] }
  const details = (owed: boolean) =>
    goalAssignments(
      first(
        roster({
          employees: [employee()],
          outcomes: [outcome({ ...fields, handoffs: owed ? [handoff] : [] })],
        }),
      )!,
      new Map([['task', task]]),
    )
  expect(details(false).map((row) => row.status)).toEqual(['working', 'history'])
  expect(details(true).map((row) => row.status)).toEqual(['working', 'follow_up', 'history'])
  expect(details(true)[0]?.name).toBe('Alex')
  expect(details(true).at(-1)?.task).toBeUndefined()
})

test('Needs handoff count excludes unverifiable workspaces and does not change while searching', () => {
  const rows = [
    { projectId: 'p', jobTitle: 'Fix', outcome: 'Checkout', workspaceUnavailable: false },
    { projectId: 'p', jobTitle: 'Audit', outcome: null, workspaceUnavailable: true },
    { projectId: 'other', jobTitle: 'Fix', workspaceUnavailable: false },
  ] as BossTaskHandoff[]
  expect(taskHandoffs(rows, ' audit ', 'p')).toEqual({ visible: [rows[1]!], count: 1, unverified: 0 })
  expect(taskHandoffs(rows, 'CHECKOUT')).toEqual({ visible: [rows[0]!], count: 2, unverified: -1 })
})

test('Tasks, Resources and Commits stay pinned without stealing an already-selected browser', () => {
  const browser = { kind: 'browser', scope: 'boss', id: 'web', url: 'https://example.test' } as const
  const state = ensureBossTabs(
    { tabs: [browser], selected: { boss: 'web' } },
    'boss',
    'Tasks',
    'Resources',
    'Commits',
  )
  expect(state.tabs.map((tab) => tab.kind)).toEqual([
    'bossGoals',
    'bossResources',
    'bossCommits',
    'browser',
  ])
  expect(state.selected.boss).toBe('web')
  for (const tab of state.tabs.slice(0, 3)) expect(closePanelTab(state, tab)).toBe(state)
})

test('employee icons prefer explicit choices and match complete job words in desktop priority order', () => {
  const member = employee({ icon: 'pencil', personaId: 'reviewer' })
  const icons = new Map([['reviewer', 'eye']] as const)
  expect(employeeJobIcon('QA', member, icons)).toBe('pencil')
  expect(employeeJobIcon('QA', { ...member, icon: 'bot' }, icons)).toBe('eye')
  expect(employeeJobIcon('QA_fix-release')).toBe('bug')
  expect(employeeJobIcon('Migrater suffix')).toBe('brain')
  expect(employeeJobIcon('Migrate')).toBe('terminal')
  expect(employeeJobIcon('Research')).toBe('folder_search')
})

test('unread flags only survive while a flagged expiry is newer than its last view', () => {
  function unread(member: Partial<BossEmployee>) {
    const row = first(
      roster({
        employees: [employee({ state: 'expired', needsAttention: true, expiredAt: 42, ...member })],
        outcomes: [outcome({ assignments: [failed] })],
      }),
    )!
    return goalAssignments(row, new Map())[0]!.unread
  }
  expect(unread({})).toBe(true)
  expect(unread({ attentionViewedAt: 41 })).toBe(true)
  expect(unread({ attentionViewedAt: 42 })).toBe(false)
  expect(unread({ state: 'working' })).toBe(false)
  expect(unread({ needsAttention: false })).toBe(false)
})
