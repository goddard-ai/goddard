import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { sidebarProjectWindow, revealNextProjectPage } from './sidebar-project-window'
import {
  remoteProjectGroups,
  remoteProjectWindows,
  visibleRemoteProjects,
} from './remote-sidebar-groups'
import { remoteDateGroups } from './remote-date-groups'

const now = 200000
const task = (id: string, fields: Partial<AgentSession> = {}) =>
  ({ id, status: 'idle', created_at: now, updated_at: now, ...fields }) as AgentSession
const live = Array.from({ length: 48 }, (_, i) => task(String(i)))
const dormant = Array.from({ length: 31 }, (_, i) => task('old' + i, { dormant_at: now }))

test('project pages reveal 16 live rows first, then 30 at a time before dormant rows', () => {
  const tasks = [...live, ...dormant]
  const page = (counts = {}) =>
    sidebarProjectWindow(tasks, now, null, false, { live: 0, dormant: 0, ...counts })
  expect(page().tasks).toEqual(live.slice(0, 16))
  const first = revealNextProjectPage({}, 'p', 'live')
  expect(page(first.p).tasks).toHaveLength(46)
  expect(page(first.p).next).toBe('live')
  const second = revealNextProjectPage(first, 'p', 'live')
  expect(page(second.p).next).toBe('dormant')
  const third = revealNextProjectPage(second, 'p', 'dormant')
  expect(page(third.p).tasks).toEqual([...live, ...dormant.slice(0, 30)])
  expect(page(revealNextProjectPage(third, 'p', 'dormant').p).next).toBeNull()
})

test('selection reveals only the needed range, grouping live families before paging and dormant ones after', () => {
  const tasks = [
    ...live,
    task('child', { spawn_group_root: '0' }),
    ...dormant,
    task('oldChild', { spawn_group_root: 'old0', dormant_at: now }),
  ]
  const page = sidebarProjectWindow(tasks, now, null, true)
  expect(page.tasks[1]?.id).toBe('child')
  const start = {}
  expect(page.revealSelection(start, 'p', 'child')).toBe(start)
  expect(page.revealSelection(start, 'p', 'gone')).toBe(start)
  const revealed = page.revealSelection(start, 'p', '16')
  expect(revealed.p).toEqual({ live: 2, dormant: 0 })
  const old = page.revealSelection(revealed, 'p', 'old1')
  const shown = sidebarProjectWindow(tasks, now, null, true, old.p)
  expect(shown.tasks.slice(-2)).toEqual(dormant.slice(0, 2))
  expect(shown.next).toBe('live')
  expect(shown.revealSelection(old, 'p', 'old0')).toBe(old)
})

test('remote fold counts and shortcuts stay scoped by host and pins outrank sweeps', () => {
  const pin = task('pinned', { pinned_at: 1, dormant_at: now })
  const rows = ['east', 'west'].flatMap((hostId) =>
    [...live, ...dormant, pin].map((task) => ({
      task,
      hostName: hostId,
      status: null,
      target: { hostId, projectId: 'same', sessionId: task.id, identity: {} },
    })),
  )
  const groups = remoteProjectGroups(rows, {}, 'last_updated')
  const initial = remoteProjectWindows(groups, now, null, false, {})
  expect(visibleRemoteProjects(initial, new Set())).toHaveLength(32)
  const east = initial[0]!
  const counts = east.revealSelection({}, east.key, 'old2')
  const next = remoteProjectWindows(groups, now, null, false, counts)
  expect(next[0]!.rows).toHaveLength(19)
  expect(next[0]!.rows.at(-1)?.target).toBe(rows[50]!.target)
  expect(next[1]!.rows).toHaveLength(16)
  expect(visibleRemoteProjects(next, new Set([east.key]))).toEqual(next[1]!.rows)
  expect(groups.flatMap((group) => group.rows).some((row) => row.task.id === pin.id)).toBe(false)
  const dates = remoteDateGroups(rows, now * 1000, 4, null, false)
  expect(dates.merge('pinned', [], 'last_created')).toHaveLength(2)
  expect(dates.merge('dormant', [], 'last_updated')).toHaveLength(62)
  expect(sidebarProjectWindow([pin], now, null, false).tasks).toEqual([])
})

test('a related remote pin cannot displace a more recent task before the age cutoff', () => {
  const rows = ['parent', 'other', 'child'].map((id, index) => ({
    task: task(id, {
      pinned_at: 1,
      created_at: 100 - index,
      spawn_group_root: index === 2 ? 'parent' : null,
    }),
    hostName: 'east',
    status: null,
    target: { hostId: 'east', projectId: 'project', identity: {}, sessionId: id },
  }))
  const dates = remoteDateGroups(rows, now * 1000, 4, null, true)
  const pins = dates.merge('pinned', [], 'last_updated')
  expect(pins.map((pin) => dates.targets.get(pin.id)?.target.sessionId)).toEqual([
    'parent',
    'other',
    'child',
  ])
})
