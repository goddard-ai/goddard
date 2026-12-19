import { expect, test } from 'bun:test'
import type { ThreadGoal, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { createFollowUpStore } from './follow-up-store'
import { composerGoal, goalChipLabel } from './goal-command'

const goal: ThreadGoal = {
  objective: 'ship',
  status: 'active',
  tokensUsed: 12500,
  timeUsedSeconds: 16500,
}

test('goal chip matches desktop elapsed labels and only extends active pursuit', () => {
  expect(goalChipLabel(goal, 60)).toBe('Pursuing goal (4h 36m)')
  expect(goalChipLabel({ ...goal, status: 'complete' }, 60)).toBe('Goal achieved (4h 35m)')
  expect(goalChipLabel({ ...goal, timeUsedSeconds: 0 }, 0)).toBe('Pursuing goal')
  expect(goalChipLabel({ ...goal, timeUsedSeconds: 0 }, 45)).toBe('Pursuing goal (45s)')
  expect(goalChipLabel({ ...goal, timeUsedSeconds: 93900 }, 0)).toBe('Pursuing goal (1d 2h 5m)')
})

test('budget, stalled and paused labels match desktop vocabulary', () => {
  const budget = { ...goal, tokenBudget: 50000 }
  expect(goalChipLabel(budget, 60)).toBe('Pursuing goal (12.5k / 50.0k)')
  expect(goalChipLabel({ ...budget, status: 'budgetLimited' }, 0)).toBe(
    'Goal unmet (12.5k / 50.0k)',
  )
  expect(goalChipLabel({ ...budget, status: 'complete' }, 0)).toBe('Goal achieved (12.5k / 50.0k)')
  expect(goalChipLabel({ ...budget, status: 'paused' }, 0)).toBe('Goal paused')
  expect(goalChipLabel({ ...budget, status: 'blocked' }, 0)).toBe('Goal stalled')
  expect(goalChipLabel({ ...budget, status: 'usageLimited' }, 0)).toBe('Goal hit usage limits')
})

test('native live changes respect the selected task and managed ownership', () => {
  const task = newTask('project')
  const managed = { ...goal, managedId: 'managed' }
  const live = { ...task, thread_goal: { ...goal, status: 'paused' as const } }
  expect(composerGoal(task, goal, live)).toBe(live.thread_goal)
  expect(composerGoal(task, managed, live)).toBe(managed)
  expect(composerGoal(task, goal, { ...live, id: 'different' })).toBe(goal)
  expect(composerGoal(task, goal, { ...live, thread_goal: null })).toBeNull()
  expect(composerGoal(task, null, { ...live, thread_goal: managed })).toBeNull()
})

test('hydrating an idle task exposes its goal and switching daemons drops that state', async () => {
  const task = { ...newTask('project'), thread_goal: goal }
  const store = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  store.setClient({
    request: async () => ({ type: 'session', session: task }),
  } as unknown as WakuClient)
  await store.refresh(task.id)
  expect(store.goals[task.id]).toEqual(goal)
  store.observeGoal({ ...task, thread_goal: null })
  expect(store.goals[task.id]).toBeNull()
  store.observeGoal(task)
  store.setClient(null)
  expect(store.goals[task.id]).toBeUndefined()
})
