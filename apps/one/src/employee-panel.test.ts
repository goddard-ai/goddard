import { expect, test } from 'bun:test'
import { createBossPanels } from './boss-panel-state'
import {
  employeeLanding,
  saveEmployeePosition,
  employeePanelTarget,
  openEmployeeTab,
  retainEmployeeTabs,
} from './employee-panel'
import { closePanelTab, ensureBossTabs } from './panel-tabs'

const panels = createBossPanels('private', 'counsel')
const identity = {
  id: panels.identity,
  name: 'Boss',
  avatarSeed: 'b',
  avatarStyle: 'gaze',
} as const
const boss = { id: 'boss', project_id: panels.identity, title: 'Boss', boss_managed: true }
const rows = [{ role: 'boss', identity, sessionId: boss.id }] as const
const employee = { id: 'employee', project_id: 'work', title: 'Build', boss_managed: true }
const sessions = [boss, employee]
const target = (message?: string, owner = panels) =>
  employeePanelTarget(true, owner, rows, sessions, employee.id, 'Jane', message)!

test('employee visits use the current Boss and retain the link destination on archived work', () => {
  const archived = { ...employee, archived_at: 1 }
  const visit = employeePanelTarget(
    true,
    panels,
    rows,
    [boss, archived],
    employee.id,
    'Jane',
    'message',
  )
  expect(visit).toMatchObject({
    bossId: 'boss',
    projectId: 'private',
    tab: { scope: panels.scope, taskId: 'employee', messageId: 'message', label: 'Jane' },
  })
  expect(archived.archived_at).toBe(1)
  expect(employeePanelTarget(false, panels, rows, sessions, employee.id)).toBeUndefined()
})

test('only redirect when a live Boss owns the panel on this connection', () => {
  expect(employeePanelTarget(true, null, rows, sessions, employee.id)).toBeUndefined()
  expect(employeePanelTarget(true, panels, [], sessions, employee.id)).toBeUndefined()
  expect(
    employeePanelTarget(true, createBossPanels('other'), rows, sessions, employee.id),
  ).toBeUndefined()
  for (const owners of [
    [],
    [{ ...boss, archived_at: 1 }],
    [{ ...boss, boss_managed: false }],
    [{ ...boss, project_id: 'other' }],
  ]) {
    expect(
      employeePanelTarget(true, panels, rows, [...owners, employee], employee.id),
    ).toBeUndefined()
  }
})

test('Boss, Counsel, side chats, plans, friend sessions and unmanaged work keep their own routes', () => {
  for (const task of [
    boss,
    { ...boss, id: 'counsel' },
    { ...boss, id: 'previous', archived_at: 1 },
    { ...employee, side_chat_of: 'parent' },
    { ...employee, friend_peer_id: 'friend' },
    { ...employee, boss_managed: false },
    { ...employee, planning: {} as NonNullable<import('@waku/client').AgentSession['planning']> },
  ]) {
    expect(employeePanelTarget(true, panels, rows, [boss, task], task.id)).toBeUndefined()
  }
})

test('revisiting moves the match without reordering tabs or changing another host selection', () => {
  const other = createBossPanels('private')
  const pinned = ensureBossTabs(
    { tabs: [], selected: {} },
    panels.scope,
    'Tasks',
    'Resources',
    'Commits',
  )
  const first = target('one').tab
  const remote = target(undefined, other).tab
  const state = openEmployeeTab(openEmployeeTab(pinned, first), remote)
  const next = target('two').tab
  const reopened = openEmployeeTab(state, next)
  expect(reopened.tabs).toEqual([...pinned.tabs, next, remote])
  expect(next.visit).not.toBe(first.visit)
  expect(reopened.selected[other.scope]).toBe(remote.id)
  expect(reopened.selected[panels.scope]).toBe(first.id)
  const closed = closePanelTab(reopened, next)
  expect(closed.tabs).toEqual([...pinned.tabs, remote])
  expect(closed.selected[panels.scope]).toBe(pinned.tabs.at(-1)!.id)
  expect(closed.selected[other.scope]).toBe(remote.id)
})

test('switching tabs resumes each reading position while a new visit honors its own match', () => {
  const tab = target('original').tab
  expect(employeeLanding(tab)).toEqual({ match: 'original' })
  const position = {
    kind: 'row',
    key: 'message-older',
    viewOffset: -10,
    tailWhileBusy: true,
  } as const
  saveEmployeePosition(tab, position)
  expect(employeeLanding(tab)).toEqual({ position })
  expect(employeeLanding(tab, 'working').position).toBeUndefined()
  expect(employeeLanding(target('second').tab)).toEqual({ match: 'second' })
  saveEmployeePosition(tab, { kind: 'tail' })
  expect(employeeLanding(tab)).toEqual({ position: { kind: 'tail' } })
})

test('deletion removes only the owning connection’s tab after a catalog refresh', () => {
  const local = target().tab
  const remote = target(undefined, createBossPanels('private')).tab
  const state = openEmployeeTab(openEmployeeTab({ tabs: [], selected: {} }, local), remote)
  expect(retainEmployeeTabs(state, local.scope, sessions)).toBe(state)
  expect(retainEmployeeTabs(state, local.scope, [boss])).toEqual({
    tabs: [remote],
    selected: { [remote.scope]: remote.id },
  })
})
