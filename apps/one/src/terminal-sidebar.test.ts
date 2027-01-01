import { expect, test } from 'bun:test'
import {
  captureTerminalPreview,
  restoreTerminalPreview,
  sameDragGroup,
  confirmedTerminalRow,
  confirmedClosingPanes,
  moveTerminalGroupAfter,
  taskTerminalPanel,
  terminalSelection,
  terminalRows,
  terminalSidebarAge,
  withoutTerminal,
} from './terminal-sidebar'
import { joinPaneGroups, splitPane } from './terminal-panes'
const item = (id: string, pinned = false, running = false, lastExit: number | null = null) => ({
  id,
  pinned,
  shell: { running, lastExit },
})
const groups = splitPane(splitPane([], 'a', 'b', false), 'a', 'c', true)
test('terminal age uses desktop thresholds and tolerates unknown or future start times', () => {
  const start = 1_000_000
  expect(
    [0, 60, 3600, 86400].map((seconds) => terminalSidebarAge(start, start + seconds * 1000)),
  ).toEqual(['just now', '1m', '1h', '1d'])
  expect(terminalSidebarAge(start, start - 1000)).toBe('just now')
  expect(terminalSidebarAge(undefined, start)).toBeNull()
})
test('joining an older group keeps the destination as its sidebar anchor', () => {
  const items = [
    item('source'),
    item('outside'),
    item('target'),
    item('target-child'),
    item('source-child'),
  ]
  const moved = moveTerminalGroupAfter(
    items,
    ['source', 'source-child'],
    ['target', 'target-child'],
  )
  expect(moved.map((entry) => entry.id)).toEqual([
    'outside',
    'target',
    'target-child',
    'source',
    'source-child',
  ])
  const joined = joinPaneGroups(
    [
      { first: 'target', second: 'target-child', down: true },
      { first: 'source', second: 'source-child', down: false },
    ],
    'target',
    'source',
    9,
  )!
  expect(terminalRows(moved, joined).find((row) => row.members.length === 4)?.anchor.id).toBe(
    'target',
  )
  expect(moveTerminalGroupAfter(items, ['missing'], ['target'])).toBe(items)
})
test('one row per group with stable pinned ordering and aggregate shell activity', () => {
  const items = [
    item('x'),
    item('a', true),
    item('y', true),
    item('b', false, false, 7),
    item('z'),
    item('c', false, true),
  ]
  const rows = terminalRows(items, groups)
  expect(rows.map((row) => row.anchor.id)).toEqual(['a', 'y', 'x', 'z'])
  expect(rows[0].members.map((item) => item.id)).toEqual(['a', 'b', 'c'])
  expect(rows[0].running).toBe(true)
  items[5].shell.running = false
  expect(terminalRows(items, groups)[0]).toMatchObject({ running: false, lastExit: 7 })
})
test('anchor close promotes the oldest sibling into its pinned slot, independent of geometry', () => {
  const items = [item('a', true), item('x'), item('b'), item('c')]
  const members = terminalRows(items, groups)[0].members
  expect(withoutTerminal(items, members, ['a'])).toEqual([item('b', true), item('x'), item('c')])
  expect(withoutTerminal(items, members, ['c'])).toEqual(items.slice(0, 3))
  expect(withoutTerminal(items, members, ['a', 'b', 'c'])).toEqual([item('x')])
  expect(items[2].pinned).toBe(false)
})

test('group confirmation cannot remove a replacement shell or a regrouped sibling', () => {
  const rows = terminalRows([item('a'), item('b'), item('c'), item('x')], groups)
  expect(confirmedTerminalRow(rows, ['a', 'b', 'c'])).toBe(rows[0])
  expect(confirmedTerminalRow(rows, ['a', 'b', 'x'])).toBeUndefined()
  expect(confirmedTerminalRow(rows, ['a', 'b'])).toBeUndefined()
  expect(confirmedTerminalRow(rows, ['a', 'b', 'c', 'x'])).toBeUndefined()
  expect(confirmedTerminalRow(rows, ['b'])).toBe(rows[0])
  expect(confirmedTerminalRow(rows, ['gone'])).toBeUndefined()
})

test('a successful pane can supply the unread status for its group', () => {
  const rows = terminalRows(
    [{ ...item('a'), unreadCompletion: true }, item('b', false, false, 0)],
    groups,
  )
  expect(rows[0].unread).toBe(true)
  expect(
    terminalRows([{ ...item('a'), unreadCompletion: true }, item('b')], groups)[0].unread,
  ).toBe(false)
})

test('a remote group confirmation cannot close a changed group or a pane already closing', () => {
  const panes = [item('a'), item('b'), item('c'), item('other')]
  const ids = ['a', 'c', 'b']
  expect(confirmedClosingPanes(panes, groups, ids)).toEqual(panes.slice(0, 3))
  expect(confirmedClosingPanes(panes, groups, ['c'])).toEqual([panes[2]])
  expect(confirmedClosingPanes(panes, groups, ['a', 'b'])).toBeUndefined()
  expect(confirmedClosingPanes(panes, [], ids)).toBeUndefined()
  const busy = panes.map((pane) => ({ ...pane, closing: pane.id === 'b' }))
  expect(confirmedClosingPanes(busy, groups, ids)).toBeUndefined()
})

test('canceling a terminal preview returns to live split members, never a departed shell', () => {
  const rows = terminalRows(['a', 'b', 'c', 'card', 'other'].map(id => item(id)), groups)
  const origin = { selected: 'a', dock: 'card', zoom: 'b', focus: 'a' }
  const snapshot = captureTerminalPreview(rows, origin)
  expect(restoreTerminalPreview(rows, snapshot)).toEqual(origin)
  const survivors = terminalRows([item('b'), item('c'), item('other')], splitPane([], 'b', 'c', true))
  expect(restoreTerminalPreview(survivors, snapshot)).toEqual({
    selected: 'b', dock: null, zoom: 'b', focus: 'b',
  })
  expect(restoreTerminalPreview(terminalRows([item('c')], []), snapshot)).toEqual({
    selected: 'c', dock: null, zoom: null, focus: 'c',
  })
  expect(restoreTerminalPreview(terminalRows([item('other')], []), snapshot)).toEqual({
    selected: null, dock: null, zoom: null, focus: null,
  })
})

test('an interrupted drag restores the prior card and rejects changed source groups', () => {
  const rows = terminalRows([item('a'), item('b'), item('c')], groups)
  const saved = captureTerminalPreview(rows, { selected: null, dock: 'a', zoom: null, focus: 'c' })
  const remaining = terminalRows([item('b'), item('c')], splitPane([], 'b', 'c', false))
  expect(restoreTerminalPreview(remaining, saved)).toEqual({
    selected: null, dock: 'b', zoom: null, focus: 'c',
  })
  expect(sameDragGroup(rows[0], ['a', 'b', 'c'])).toBe(true)
  expect(sameDragGroup(rows[0], ['a'])).toBe(false)
  expect(sameDragGroup(rows[0], ['a', 'c', 'b'])).toBe(false)
  expect(sameDragGroup(remaining[0], ['a', 'b', 'c'])).toBe(false)
  expect(sameDragGroup(undefined, ['a'])).toBe(false)
})

test('merged task tabs follow the destination and restore member IDs to its anchor', () => {
  const a = { ...item('a'), owner: 'dest', cwd: '/dest' }
  const b = {
    ...item('b'),
    owner: 'source',
    cwd: '/source',
    legacyScrollbackId: 'old',
  }
  const rows = terminalRows([a, b], splitPane([], 'a', 'b', true))
  expect(terminalSelection(rows, b)).toEqual({ anchor: a, task: 'dest', focus: 'b' })
  expect(terminalSelection([], b)).toEqual({ anchor: b, task: 'source', focus: 'b' })
  const dest = taskTerminalPanel(rows, 'dest', '/dest')
  expect([...dest.tabs.keys()]).toEqual(['a'])
  expect(dest.restore('b', false)).toBe('a')
  expect(dest.restore('old', true)).toBe('a')
  const source = taskTerminalPanel(rows, 'source', '/source')
  expect(source.anchors.size).toBe(0)
  expect(source.restore('b', false)).toBeUndefined()
  expect(source.restore('old', true)).toBeUndefined()
  expect(taskTerminalPanel(rows, 'dest', '/other').tabs.size).toBe(0)
})

test('a fourth pane keeps the group accessible outside the task panel until it shrinks', () => {
  const panes = ['a', 'b', 'c', 'd'].map((id) => ({
    ...item(id),
    owner: 'task',
    cwd: '/',
  }))
  const four = terminalRows(panes, splitPane(groups, 'b', 'd', false))
  expect(terminalSelection(four, panes[3])).toEqual({
    anchor: panes[0],
    task: undefined,
    focus: 'd',
  })
  const panel = taskTerminalPanel(four, 'task', '/')
  expect(panel.anchors.get('a')).toBe(panes[0])
  expect(panel.rows).toHaveLength(0)
  expect(panel.restore('a', false)).toBeUndefined()
  expect(panel.restore('d', false)).toBeUndefined()
  const three = taskTerminalPanel(terminalRows(panes.slice(0, 3), groups), 'task', '/')
  expect(three.tabs.get('a')).toBe(panes[0])
  expect(three.restore('c', false)).toBe('a')
})
