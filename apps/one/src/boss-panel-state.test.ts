import { expect, test } from 'bun:test'
import { snapshot } from 'onyxia/valtio'
import type { AgentSession } from '@waku/client'
import { bossPanelOwner, createBossPanels, toggleGoalGroup } from './boss-panel-state'
import { ensureBossTabs, openPanelTab } from './panel-tabs'

const project = 'boss-project'
const before = { id: 'before', project_id: project, boss_managed: true }
const after = { ...before, id: 'after' }
const rows = [
  { role: 'boss', sessionId: 'before' },
  { role: 'counsel', sessionId: 'counsel' },
] as const
const rotated = [{ role: 'boss', sessionId: 'after' }] as const

test('both orders of a Boss rotation resolve to one scope, including a temporarily missing task', () => {
  const owner = createBossPanels(project)
  expect(bossPanelOwner(owner, 'before', rows, [])).toBe(owner)
  expect(bossPanelOwner(owner, 'after', rows, [after])).toBe(owner)
  expect(bossPanelOwner(owner, 'before', rotated, [before])).toBe(owner)
  expect(bossPanelOwner(owner, 'after', rotated, [])).toBe(owner)
  const tabs = ensureBossTabs({ tabs: [], selected: {} }, owner.scope, 'Tasks', 'Resources', 'Commits')
  const selected = openPanelTab(tabs, tabs.tabs[2]!)
  const next = bossPanelOwner(owner, 'after', rotated, [after])!
  expect(ensureBossTabs(selected, next.scope, 'Tasks', 'Resources', 'Commits')).toBe(selected)
  expect(selected.selected[next.scope]).toBe(tabs.tabs[2]!.id)
})

test('the private project fallback excludes Counsel, plans and ordinary sessions', () => {
  const owner = createBossPanels(project, 'counsel')
  expect(bossPanelOwner(owner, 'counsel', rotated, [{ ...before, id: 'counsel' }])).toBeNull()
  expect(bossPanelOwner(owner, 'counsel', rows, [{ ...before, id: 'counsel' }])).toBeNull()
  expect(
    bossPanelOwner(owner, 'after', rows, [{ ...after, planning: {} as AgentSession['planning'] }]),
  ).toBeNull()
  expect(bossPanelOwner(owner, 'after', rows, [{ ...after, boss_managed: false }])).toBeNull()
  expect(bossPanelOwner(owner, 'after', rows, [{ ...after, project_id: 'other' }])).toBeNull()
  expect(bossPanelOwner(owner, 'after', rows, [])).toBeNull()
  expect(bossPanelOwner(null, 'before', rows, [before])).toBeNull()
  expect(bossPanelOwner(owner, null, rows, [before])).toBeNull()
})

test('task search, disclosure, handoff, resource and commit controls survive a source task visit only on their owning daemon', () => {
  const owner = createBossPanels(project)
  const tasks = owner.tasks
  const initial = snapshot(tasks)
  expect(initial.collapsed.has('pending')).toBe(true)
  tasks.query = 'review'
  tasks.filter = 'p'
  tasks.handoffs = true
  toggleGoalGroup(tasks, 'collapsed', 'pending', false)
  toggleGoalGroup(tasks, 'expanded', 'outcome')
  toggleGoalGroup(tasks, 'older', 'finished')
  owner.resources.native_builds = false
  owner.commits.query = 'fix'
  owner.commits.project = { key: 'project-id', label: 'Project' }
  expect(bossPanelOwner(owner, 'source', rows, [])).toBeNull()
  const back = bossPanelOwner(owner, 'before', rows, [before])!
  const view = snapshot(back.tasks)
  expect(initial.collapsed.has('pending')).toBe(true)
  expect(view.collapsed.has('pending')).toBe(false)
  expect(view.expanded.has('outcome')).toBe(true)
  expect(view.older.has('finished')).toBe(true)
  expect(view).toMatchObject({ query: 'review', filter: 'p', handoffs: true })
  expect(snapshot(back.resources).native_builds).toBe(false)
  expect(snapshot(back.commits)).toMatchObject({ query: 'fix', project: { key: 'project-id' } })
  const other = createBossPanels(project)
  expect(other.scope).not.toBe(owner.scope)
  expect(other.tasks.query).toBe('')
  expect(other.tasks.collapsed.has('pending')).toBe(true)
  expect(other.resources.native_builds).toBeUndefined()
  expect(other.commits.project).toBeUndefined()
})
