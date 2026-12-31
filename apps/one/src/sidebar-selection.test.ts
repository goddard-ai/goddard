import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import {
  applySidebarPins,
  emptySelection,
  selectSidebarRow,
  selectedSidebarTasks,
  sidebarDormancyTargets,
} from './sidebar-selection'
const rows = ['pin', 'active', 'a', 'b', 'c']

test('command-click toggles without adding the open task, ranges include it', () => {
  const ignored = selectSidebarRow(emptySelection, 'active', 'active')
  expect(ignored.ids.size).toBe(0)
  const range = selectSidebarRow(ignored, 'b', 'active', rows)
  expect([...range.ids]).toEqual(['active', 'a', 'b'])
  const removed = selectSidebarRow(range, 'active', 'active')
  expect([...removed.ids]).toEqual(['a', 'b'])
  expect(removed.anchor).toBe('active')
  expect([...selectSidebarRow(removed, 'pin', 'active', rows).ids]).toEqual([
    'a',
    'b',
    'pin',
    'active',
  ])
  expect([...range.ids]).toEqual(['active', 'a', 'b'])
})

test('ranges grow from the last modified row, falling back to the visible active row', () => {
  const first = selectSidebarRow(emptySelection, 'c', 'active')
  const second = selectSidebarRow(first, 'b', 'active', rows)
  expect([...second.ids]).toEqual(['c', 'b'])
  const folded = selectSidebarRow(second, 'pin', 'active', rows.slice(0, 3))
  expect([...folded.ids]).toEqual(['c', 'b', 'pin', 'active'])
  const alone = selectSidebarRow(emptySelection, 'b', 'hidden', rows)
  expect([...alone.ids]).toEqual(['b'])
})

test('batch commands use visible order then folded members and omit removed sessions', () => {
  const tasks = rows.map((id) => ({ id }) as AgentSession)
  const ids = new Set(['b', 'removed', 'pin', 'a'])
  expect(selectedSidebarTasks(ids, ['pin', 'b', 'b'], tasks).map((task) => task.id)).toEqual([
    'pin',
    'b',
    'a',
  ])
})

test('mixed batches only pin missing members and only count successful changes', async () => {
  const tasks = [{ id: 'a', pinned_at: 1 }, { id: 'b' }, { id: 'c' }] as AgentSession[]
  const calls: string[] = []
  const toggle = async (task: AgentSession) => {
    calls.push(task.id)
    return task.id !== 'b'
  }
  expect(await applySidebarPins(tasks, toggle)).toEqual({ pin: true, changed: 1 })
  expect(calls).toEqual(['b', 'c'])
  expect(await applySidebarPins(tasks.slice(0, 1), toggle)).toEqual({ pin: false, changed: 1 })
  expect(calls).toEqual(['b', 'c', 'a'])
})

test('mixed selections split Dormant actions in sidebar order and skip ineligible sweeps', () => {
  const tasks = ['a', 'b', 'held', 'c', 'd'].map(id => ({ id }) as AgentSession)
  const targets = sidebarDormancyTargets(
    tasks,
    task => task.id === 'b' || task.id === 'd',
    task => task.id !== 'held',
  )
  expect(targets.sweep.map(task => task.id)).toEqual(['a', 'c'])
  expect(targets.restore.map(task => task.id)).toEqual(['b', 'd'])
  expect(sidebarDormancyTargets(tasks, () => true, () => true)).toEqual({ sweep: [], restore: tasks })
  expect(sidebarDormancyTargets(tasks, () => false, () => true)).toEqual({ sweep: tasks, restore: [] })
})
